//! Full thread-safe in-memory ERP sandbox implementing all 15 `aifina-sdk-domain` ports
//! (zero Tokio, zero DB, checked integer money, `BalanceGuard`, bitemporal slices).

use std::collections::BTreeMap;
use std::sync::{RwLock, RwLockWriteGuard};

use aifina_sdk_domain::ids::{
    AccountId, AssetId, CatalogEntryId, ContractId, ItemSkuId, JournalEntryId, PaymentRequestId,
    WarehouseId,
};
use aifina_sdk_domain::{
    AccountPlanPort, AccountRecord, AccumulationBalanceQuery, AccumulationBalanceRow,
    AccumulationRegisterPort, AccumulationTurnoverQuery, AccumulationTurnoverRow,
    AssetDirectoryPort, AssetRecord, BudgetLimitSnapshot, CatalogEntry, CatalogQuery,
    ContractRecord, CurrencyRatePort, CurrencyRateRecord, CustomCatalogPort, DirectionRecord,
    DocumentDraft, DocumentLinkRecord, DocumentQuery, DocumentRecord, DocumentStatusTransition,
    DocumentStorePort, InfoRegisterEntry, InfoRegisterPort, InfoRegisterQuery, JournalPostReceipt,
    JournalPostRequest, LedgerPostingPort, OrgDirectoryPort, OrgRecord, PartyDirectoryPort,
    PartyRecord, PaymentRequestDraft, PaymentRequestRecord, PrintFormPort, PrintRenderReceipt,
    PrintRenderRequest, ReportCellValue, ReportQueryPort, ReportQueryRequest, ReportResultRow,
    ReportResultSet, StockBalanceRow, StockCatalogPort, StockItemRecord, TaxCalculationPort,
    TaxLineInput, TaxLineResult, TaxRegimeSnapshot, TreasuryPort, TrialBalanceRow, WarehouseRecord,
};
use erp_sdk_core::{
    BusinessDate, CurrencyCode, DocumentId, Money, OrgId, PageInfo, PageRequest, PageResponse,
    PartyId, ProblemDetails, QtyMicro, RationalRate, RoundingMode, TenantCtx, apply_rational_rate,
};
use erp_sdk_metadata::BalanceGuardMode;
use erp_sdk_ports::BoxFuture;
use erp_sdk_workflow::{
    AccumulationDelta, DocumentStatus, InfoRegisterWrite, LedgerLeg, PostingSide, RegisterSign,
};
use sha2::{Digest, Sha256};

fn lock_err() -> ProblemDetails {
    ProblemDetails::from_code(
        "aifina.infra.lock_poisoned",
        "in-memory sandbox lock poisoned",
    )
    .with_status(500)
}

fn checked_money_add(a: Money, b: Money) -> Result<Money, ProblemDetails> {
    if a.currency != b.currency {
        return Err(ProblemDetails::from_code(
            "aifina.money.currency_mismatch",
            format!("currency mismatch: {} vs {}", a.currency, b.currency),
        )
        .with_status(422));
    }
    a.checked_add(b).map_err(|e| {
        ProblemDetails::from_code("aifina.money.overflow", format!("money overflow: {e}"))
            .with_status(422)
    })
}

fn checked_money_sub(a: Money, b: Money) -> Result<Money, ProblemDetails> {
    if a.currency != b.currency {
        return Err(ProblemDetails::from_code(
            "aifina.money.currency_mismatch",
            format!("currency mismatch: {} vs {}", a.currency, b.currency),
        )
        .with_status(422));
    }
    a.checked_sub(b).map_err(|e| {
        ProblemDetails::from_code("aifina.money.overflow", format!("money underflow: {e}"))
            .with_status(422)
    })
}

fn checked_qty_add(a: QtyMicro, b: QtyMicro) -> Result<QtyMicro, ProblemDetails> {
    a.raw().checked_add(b.raw()).map(QtyMicro).ok_or_else(|| {
        ProblemDetails::from_code("aifina.stock.qty_overflow", "quantity overflow").with_status(422)
    })
}

fn checked_qty_sub(a: QtyMicro, b: QtyMicro) -> Result<QtyMicro, ProblemDetails> {
    a.raw().checked_sub(b.raw()).map(QtyMicro).ok_or_else(|| {
        ProblemDetails::from_code("aifina.stock.qty_overflow", "quantity underflow")
            .with_status(422)
    })
}

fn dim_key(dims: &BTreeMap<String, String>) -> String {
    dims.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("|")
}

fn matches_filter(dims: &BTreeMap<String, String>, filter: &BTreeMap<String, String>) -> bool {
    filter.iter().all(|(k, v)| dims.get(k) == Some(v))
}

fn simple_page<T: Clone>(items: Vec<T>, limit: u32) -> PageResponse<T> {
    let take = usize::try_from(limit.max(1)).unwrap_or(50);
    let has_more = items.len() > take;
    let total = u64::try_from(items.len()).unwrap_or(0);
    let page_items = items.into_iter().take(take).collect();
    PageResponse {
        items: page_items,
        page: PageInfo {
            next_cursor: None,
            prev_cursor: None,
            has_more,
            total_estimate: Some(total),
        },
    }
}

// -----------------------------------------------------------------------------
// Org Directory
// -----------------------------------------------------------------------------

/// In-memory organization and direction directory.
#[derive(Default)]
pub struct InMemoryOrgDirectory {
    orgs: RwLock<BTreeMap<(String, String), OrgRecord>>,
    directions: RwLock<BTreeMap<String, Vec<DirectionRecord>>>,
}

impl InMemoryOrgDirectory {
    /// Seeds an organization record under `tenant_id`.
    pub fn seed_org(&self, tenant_id: &str, org: OrgRecord) {
        if let Ok(mut g) = self.orgs.write() {
            g.insert((tenant_id.to_owned(), org.org_id.to_string()), org);
        }
    }

    /// Seeds a direction under `org_id`.
    pub fn seed_direction(&self, org_id: &str, direction: DirectionRecord) {
        if let Ok(mut g) = self.directions.write() {
            g.entry(org_id.to_owned()).or_default().push(direction);
        }
    }
}

impl OrgDirectoryPort for InMemoryOrgDirectory {
    fn get_org<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        org_id: &'a OrgId,
    ) -> BoxFuture<'a, Result<Option<OrgRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .orgs
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.tenant_id.to_string(), org_id.to_string()))
                .cloned())
        })
    }

    fn list_orgs<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<OrgRecord>, ProblemDetails>> {
        Box::pin(async move {
            let tid = ctx.tenant_id.to_string();
            Ok(self
                .orgs
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((t, _), _)| t == &tid)
                .map(|(_, v)| v.clone())
                .collect())
        })
    }

    fn list_directions<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<DirectionRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .directions
                .read()
                .map_err(|_| lock_err())?
                .get(ctx.org_id.as_str())
                .cloned()
                .unwrap_or_default())
        })
    }

    fn upsert_org<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        mut org: OrgRecord,
    ) -> BoxFuture<'a, Result<OrgRecord, ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.orgs.write().map_err(|_| lock_err())?;
            let key = (ctx.tenant_id.to_string(), org.org_id.to_string());
            let next_ver = g
                .get(&key)
                .map(|prev| prev.version)
                .unwrap_or(0)
                .saturating_add(1);
            org.version = next_ver;
            g.insert(key, org.clone());
            Ok(org)
        })
    }

    fn upsert_direction<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        direction: DirectionRecord,
    ) -> BoxFuture<'a, Result<DirectionRecord, ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.directions.write().map_err(|_| lock_err())?;
            let list = g.entry(ctx.org_id.as_str().to_owned()).or_default();
            if let Some(pos) = list
                .iter()
                .position(|d| d.direction_id == direction.direction_id)
            {
                list[pos] = direction.clone();
            } else {
                list.push(direction.clone());
            }
            Ok(direction)
        })
    }
}

// -----------------------------------------------------------------------------
// Party & Contract Directory
// -----------------------------------------------------------------------------

/// In-memory counterparty and contract directory.
#[derive(Default)]
pub struct InMemoryPartyDirectory {
    parties: RwLock<BTreeMap<(String, String), PartyRecord>>,
    contracts: RwLock<BTreeMap<(String, String), ContractRecord>>,
}

impl InMemoryPartyDirectory {
    /// Seeds a party scoped to `org_id`.
    pub fn seed_party(&self, org_id: &str, party: PartyRecord) {
        if let Ok(mut g) = self.parties.write() {
            g.insert((org_id.to_owned(), party.party_id.to_string()), party);
        }
    }

    /// Seeds a contract scoped to `org_id`.
    pub fn seed_contract(&self, org_id: &str, contract: ContractRecord) {
        if let Ok(mut g) = self.contracts.write() {
            g.insert(
                (org_id.to_owned(), contract.contract_id.to_string()),
                contract,
            );
        }
    }
}

impl PartyDirectoryPort for InMemoryPartyDirectory {
    fn get_party<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party_id: &'a PartyId,
    ) -> BoxFuture<'a, Result<Option<PartyRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .parties
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.org_id.to_string(), party_id.to_string()))
                .cloned())
        })
    }

    fn search_parties<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: &'a str,
        page: erp_sdk_core::PageRequest,
    ) -> BoxFuture<'a, Result<PageResponse<PartyRecord>, ProblemDetails>> {
        let needle = query.to_lowercase();
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            let hits = self
                .parties
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, _), p)| {
                    o == &oid && (needle.is_empty() || p.name.to_lowercase().contains(&needle))
                })
                .map(|(_, p)| p.clone())
                .collect();
            Ok(simple_page(hits, page.limit))
        })
    }

    fn get_contract<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        contract_id: &'a ContractId,
    ) -> BoxFuture<'a, Result<Option<ContractRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .contracts
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.org_id.to_string(), contract_id.to_string()))
                .cloned())
        })
    }

    fn list_contracts<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party_id: &'a PartyId,
    ) -> BoxFuture<'a, Result<Vec<ContractRecord>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            Ok(self
                .contracts
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, _), c)| o == &oid && &c.party_id == party_id)
                .map(|(_, c)| c.clone())
                .collect())
        })
    }

    fn upsert_party<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party: PartyRecord,
    ) -> BoxFuture<'a, Result<PartyRecord, ProblemDetails>> {
        Box::pin(async move {
            self.parties.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.to_string(), party.party_id.to_string()),
                party.clone(),
            );
            Ok(party)
        })
    }

    fn upsert_contract<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        contract: ContractRecord,
    ) -> BoxFuture<'a, Result<ContractRecord, ProblemDetails>> {
        Box::pin(async move {
            self.contracts.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.to_string(), contract.contract_id.to_string()),
                contract.clone(),
            );
            Ok(contract)
        })
    }

    fn archive_party<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party_id: &'a PartyId,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.parties.write().map_err(|_| lock_err())?;
            let key = (ctx.org_id.to_string(), party_id.to_string());
            let party = g.get_mut(&key).ok_or_else(|| {
                ProblemDetails::from_code("aifina.party.not_found", "party not found")
                    .with_status(404)
            })?;
            party.active = false;
            Ok(())
        })
    }
}

// -----------------------------------------------------------------------------
// Stock Catalog
// -----------------------------------------------------------------------------

/// In-memory inventory item, warehouse, and balance catalog.
#[derive(Default)]
pub struct InMemoryStockCatalog {
    items: RwLock<BTreeMap<(String, String), StockItemRecord>>,
    warehouses: RwLock<BTreeMap<(String, String), WarehouseRecord>>,
    balances: RwLock<BTreeMap<(String, String, String), StockBalanceRow>>,
}

impl InMemoryStockCatalog {
    /// Seeds a stock item.
    pub fn seed_item(&self, org_id: &str, item: StockItemRecord) {
        if let Ok(mut g) = self.items.write() {
            g.insert((org_id.to_owned(), item.item_id.to_string()), item);
        }
    }

    /// Seeds a warehouse.
    pub fn seed_warehouse(&self, org_id: &str, wh: WarehouseRecord) {
        if let Ok(mut g) = self.warehouses.write() {
            g.insert((org_id.to_owned(), wh.warehouse_id.to_string()), wh);
        }
    }

    /// Seeds a stock balance row.
    pub fn seed_balance(&self, org_id: &str, row: StockBalanceRow) {
        if let Ok(mut g) = self.balances.write() {
            g.insert(
                (
                    org_id.to_owned(),
                    row.warehouse_id.to_string(),
                    row.item_id.to_string(),
                ),
                row,
            );
        }
    }
}

impl StockCatalogPort for InMemoryStockCatalog {
    fn get_item<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        item_id: &'a ItemSkuId,
    ) -> BoxFuture<'a, Result<Option<StockItemRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .items
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.org_id.to_string(), item_id.to_string()))
                .cloned())
        })
    }

    fn search_items<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: &'a str,
        page: erp_sdk_core::PageRequest,
    ) -> BoxFuture<'a, Result<PageResponse<StockItemRecord>, ProblemDetails>> {
        let needle = query.to_lowercase();
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            let hits = self
                .items
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, _), i)| {
                    o == &oid
                        && (needle.is_empty()
                            || i.sku.to_lowercase().contains(&needle)
                            || i.title.to_lowercase().contains(&needle))
                })
                .map(|(_, i)| i.clone())
                .collect();
            Ok(simple_page(hits, page.limit))
        })
    }

    fn get_warehouse<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        warehouse_id: &'a WarehouseId,
    ) -> BoxFuture<'a, Result<Option<WarehouseRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .warehouses
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.org_id.to_string(), warehouse_id.to_string()))
                .cloned())
        })
    }

    fn list_warehouses<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<WarehouseRecord>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            Ok(self
                .warehouses
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, _), _)| o == &oid)
                .map(|(_, w)| w.clone())
                .collect())
        })
    }

    fn get_stock_balance<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        warehouse_id: &'a WarehouseId,
        item_id: &'a ItemSkuId,
        _as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<StockBalanceRow, ProblemDetails>> {
        Box::pin(async move {
            let key = (
                ctx.org_id.to_string(),
                warehouse_id.to_string(),
                item_id.to_string(),
            );
            Ok(self
                .balances
                .read()
                .map_err(|_| lock_err())?
                .get(&key)
                .cloned()
                .unwrap_or_else(|| StockBalanceRow {
                    warehouse_id: warehouse_id.clone(),
                    item_id: item_id.clone(),
                    qty: QtyMicro(0),
                    cost: Money::zero(CurrencyCode::RUB),
                }))
        })
    }

    fn upsert_item<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        item: StockItemRecord,
    ) -> BoxFuture<'a, Result<StockItemRecord, ProblemDetails>> {
        Box::pin(async move {
            self.items.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.to_string(), item.item_id.to_string()),
                item.clone(),
            );
            Ok(item)
        })
    }

    fn upsert_warehouse<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        warehouse: WarehouseRecord,
    ) -> BoxFuture<'a, Result<WarehouseRecord, ProblemDetails>> {
        Box::pin(async move {
            self.warehouses.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.to_string(), warehouse.warehouse_id.to_string()),
                warehouse.clone(),
            );
            Ok(warehouse)
        })
    }
}

// -----------------------------------------------------------------------------
// Chart of Accounts
// -----------------------------------------------------------------------------

/// In-memory chart of accounts.
#[derive(Default)]
pub struct InMemoryAccountPlan {
    accounts: RwLock<BTreeMap<(String, String), AccountRecord>>,
}

impl InMemoryAccountPlan {
    /// Seeds an account scoped to `org_id`.
    pub fn seed_account(&self, org_id: &str, account: AccountRecord) {
        if let Ok(mut g) = self.accounts.write() {
            g.insert((org_id.to_owned(), account.account_id.to_string()), account);
        }
    }
}

impl AccountPlanPort for InMemoryAccountPlan {
    fn get_account<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        account_id: &'a AccountId,
    ) -> BoxFuture<'a, Result<Option<AccountRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .accounts
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.org_id.to_string(), account_id.to_string()))
                .cloned())
        })
    }

    fn find_by_code<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountRecord>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            Ok(self
                .accounts
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .find(|((o, _), a)| o == &oid && a.code == code)
                .map(|(_, a)| a.clone()))
        })
    }

    fn list_accounts<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<AccountRecord>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            Ok(self
                .accounts
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, _), _)| o == &oid)
                .map(|(_, a)| a.clone())
                .collect())
        })
    }

    fn upsert_account<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        account: AccountRecord,
    ) -> BoxFuture<'a, Result<AccountRecord, ProblemDetails>> {
        Box::pin(async move {
            self.accounts.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.to_string(), account.account_id.to_string()),
                account.clone(),
            );
            Ok(account)
        })
    }
}

// -----------------------------------------------------------------------------
// Currency Rates
// -----------------------------------------------------------------------------

/// In-memory effective-dated exchange rate table.
#[derive(Default)]
pub struct InMemoryCurrencyRates {
    rates: RwLock<Vec<CurrencyRateRecord>>,
}

impl InMemoryCurrencyRates {
    /// Seeds a rational FX rate.
    pub fn seed_rate(&self, record: CurrencyRateRecord) {
        if let Ok(mut g) = self.rates.write() {
            g.push(record);
        }
    }
}

impl CurrencyRatePort for InMemoryCurrencyRates {
    fn get_rate_on<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        base: CurrencyCode,
        quote: CurrencyCode,
        date: BusinessDate,
    ) -> BoxFuture<'a, Result<Option<CurrencyRateRecord>, ProblemDetails>> {
        Box::pin(async move {
            if base == quote {
                let one = RationalRate::new(1, 1).map_err(|e| {
                    ProblemDetails::from_code("aifina.money.invalid_rate", e.to_string())
                })?;
                return Ok(Some(CurrencyRateRecord {
                    base_currency: base,
                    quote_currency: quote,
                    effective_date: date,
                    rate: one,
                }));
            }
            Ok(self
                .rates
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|r| {
                    r.base_currency == base && r.quote_currency == quote && r.effective_date <= date
                })
                .max_by_key(|r| r.effective_date)
                .cloned())
        })
    }

    fn set_rate<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        rate: CurrencyRateRecord,
    ) -> BoxFuture<'a, Result<CurrencyRateRecord, ProblemDetails>> {
        Box::pin(async move {
            self.rates
                .write()
                .map_err(|_| lock_err())?
                .push(rate.clone());
            Ok(rate)
        })
    }
}

// -----------------------------------------------------------------------------
// Custom Catalogs
// -----------------------------------------------------------------------------

/// In-memory custom 1C catalog store.
#[derive(Default)]
pub struct InMemoryCustomCatalogStore {
    entries: RwLock<BTreeMap<(String, String, String), CatalogEntry>>,
}

impl CustomCatalogPort for InMemoryCustomCatalogStore {
    fn get_entry<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        id: &'a CatalogEntryId,
    ) -> BoxFuture<'a, Result<Option<CatalogEntry>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .entries
                .read()
                .map_err(|_| lock_err())?
                .get(&(
                    ctx.org_id.to_string(),
                    catalog_key.to_owned(),
                    id.to_string(),
                ))
                .cloned())
        })
    }

    fn upsert_entry<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        entry: CatalogEntry,
    ) -> BoxFuture<'a, Result<CatalogEntry, ProblemDetails>> {
        Box::pin(async move {
            let key = (
                ctx.org_id.to_string(),
                entry.catalog_key.clone(),
                entry.id.to_string(),
            );
            self.entries
                .write()
                .map_err(|_| lock_err())?
                .insert(key, entry.clone());
            Ok(entry)
        })
    }

    fn query_entries<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: CatalogQuery,
    ) -> BoxFuture<'a, Result<PageResponse<CatalogEntry>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            let needle = query.search.unwrap_or_default().to_lowercase();
            let hits = self
                .entries
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, ck, _), e)| {
                    o == &oid
                        && ck == &query.catalog_key
                        && (query.include_inactive || e.active)
                        && (query.parent_id.is_none() || e.parent_id == query.parent_id)
                        && (query.owner_id.is_none() || e.owner_id == query.owner_id)
                        && (needle.is_empty()
                            || e.title.to_lowercase().contains(&needle)
                            || e.code.to_lowercase().contains(&needle))
                })
                .map(|(_, e)| e.clone())
                .collect();
            Ok(simple_page(hits, query.page.limit))
        })
    }

    fn children_of<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        parent_id: Option<&'a CatalogEntryId>,
    ) -> BoxFuture<'a, Result<Vec<CatalogEntry>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            Ok(self
                .entries
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, ck, _), e)| {
                    o == &oid && ck == catalog_key && e.parent_id.as_ref() == parent_id
                })
                .map(|(_, e)| e.clone())
                .collect())
        })
    }

    fn ancestors_of<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        id: &'a CatalogEntryId,
    ) -> BoxFuture<'a, Result<Vec<CatalogEntry>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            let map = self.entries.read().map_err(|_| lock_err())?;
            let mut chain = Vec::new();
            let mut cur = map
                .get(&(oid.clone(), catalog_key.to_owned(), id.to_string()))
                .and_then(|e| e.parent_id.clone());
            let mut guard = 0usize;
            while let Some(pid) = cur {
                if guard > 64 {
                    break;
                }
                guard += 1;
                if let Some(parent) =
                    map.get(&(oid.clone(), catalog_key.to_owned(), pid.to_string()))
                {
                    cur = parent.parent_id.clone();
                    chain.push(parent.clone());
                } else {
                    break;
                }
            }
            chain.reverse();
            Ok(chain)
        })
    }

    fn by_owner<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        owner_id: &'a CatalogEntryId,
    ) -> BoxFuture<'a, Result<Vec<CatalogEntry>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            Ok(self
                .entries
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, ck, _), e)| {
                    o == &oid && ck == catalog_key && e.owner_id.as_ref() == Some(owner_id)
                })
                .map(|(_, e)| e.clone())
                .collect())
        })
    }
}

// -----------------------------------------------------------------------------
// Document Store
// -----------------------------------------------------------------------------

#[derive(Clone, Default)]
pub(crate) struct DocStoreInner {
    seq: u64,
    docs: BTreeMap<(String, String), DocumentRecord>,
    links: BTreeMap<(String, String), Vec<DocumentLinkRecord>>,
}

/// In-memory transactional business document & link store.
#[derive(Default)]
pub struct InMemoryDocumentStore {
    inner: RwLock<DocStoreInner>,
}

fn document_not_found() -> ProblemDetails {
    ProblemDetails::from_code("aifina.document.not_found", "document not found").with_status(404)
}

fn document_conflict(doc: &DocumentRecord, reason: &str) -> ProblemDetails {
    ProblemDetails::from_code(
        "aifina.concurrency.version_conflict",
        format!(
            "{reason} for {}, actual status {:?}, version {}",
            doc.id, doc.status, doc.version
        ),
    )
    .with_status(409)
}

fn next_version(doc: &DocumentRecord) -> Result<u32, ProblemDetails> {
    doc.version.checked_add(1).ok_or_else(|| {
        ProblemDetails::from_code("aifina.doc.version_overflow", "version overflow")
            .with_status(422)
    })
}

impl DocStoreInner {
    pub(crate) fn check_expected_kind(
        &self,
        ctx: &TenantCtx,
        transition: &DocumentStatusTransition,
    ) -> Result<(), ProblemDetails> {
        if let Some(kind) = transition.expected_doc_kind.as_deref()
            && let Some(existing) = self
                .docs
                .get(&(ctx.org_id.to_string(), transition.document_id.to_string()))
            && existing.doc_kind != kind
        {
            return Err(document_not_found());
        }
        Ok(())
    }

    pub(crate) fn save_draft(
        &mut self,
        ctx: &TenantCtx,
        draft: DocumentDraft,
    ) -> Result<DocumentRecord, ProblemDetails> {
        let (doc_id, number, version) = match draft.expected_version {
            Some(0) => {
                return Err(ProblemDetails::from_code(
                    "aifina.validation.invalid_version",
                    "expectedVersion must be greater than zero",
                )
                .with_status(422));
            }
            Some(expected) => {
                let id = draft.id.ok_or_else(|| {
                    ProblemDetails::from_code(
                        "aifina.validation.invalid_payload",
                        "id is required when expectedVersion is supplied",
                    )
                    .with_status(422)
                })?;
                let prev = self
                    .docs
                    .get(&(ctx.org_id.to_string(), id.to_string()))
                    .ok_or_else(document_not_found)?;
                if prev.status != DocumentStatus::Draft
                    || prev.version != expected
                    || prev.doc_kind != draft.doc_kind
                {
                    return Err(document_conflict(prev, "draft update rejected"));
                }
                (id, prev.number.clone(), next_version(prev)?)
            }
            None => {
                let mut seq = self.seq;
                let id = loop {
                    seq = seq.checked_add(1).ok_or_else(|| {
                        ProblemDetails::from_code(
                            "aifina.doc.seq_overflow",
                            "document sequence overflow",
                        )
                    })?;
                    let id = draft
                        .id
                        .clone()
                        .unwrap_or_else(|| DocumentId::from_parts(1_700_000_000_000, 0, seq));
                    let Some(prev) = self.docs.get(&(ctx.org_id.to_string(), id.to_string()))
                    else {
                        break id;
                    };
                    if draft.id.is_some() {
                        return Err(document_conflict(prev, "document already exists"));
                    }
                    // An explicit ID may have reserved this generated ID.
                };
                self.seq = seq;
                (id, format!("DOC-{seq:06}"), 1)
            }
        };
        let key = (ctx.org_id.to_string(), doc_id.to_string());
        let record = DocumentRecord {
            id: doc_id,
            doc_kind: draft.doc_kind,
            number,
            economic_date: draft.economic_date,
            status: DocumentStatus::Draft,
            party_id: draft.party_id,
            currency: draft.currency,
            total: draft.total,
            required_capability: draft.required_capability,
            header: draft.header,
            lines: draft.lines,
            version,
        };
        self.docs.insert(key, record.clone());
        Ok(record)
    }

    pub(crate) fn transition_status(
        &mut self,
        ctx: &TenantCtx,
        transition: DocumentStatusTransition,
    ) -> Result<DocumentRecord, ProblemDetails> {
        transition.validate()?;
        let key = (ctx.org_id.to_string(), transition.document_id.to_string());
        let doc = self
            .docs
            .get_mut(&key)
            .filter(|doc| {
                transition
                    .expected_doc_kind
                    .as_deref()
                    .is_none_or(|k| doc.doc_kind == k)
            })
            .ok_or_else(document_not_found)?;
        if doc.status != transition.expected_status || doc.version != transition.expected_version {
            return Err(document_conflict(doc, "transition precondition failed"));
        }
        let next_ver = next_version(doc)?;
        doc.status = transition.next_status;
        doc.version = next_ver;
        Ok(doc.clone())
    }

    pub(crate) fn link_documents(&mut self, ctx: &TenantCtx, link: DocumentLinkRecord) {
        self.links
            .entry((ctx.org_id.to_string(), link.source_id.to_string()))
            .or_default()
            .push(link);
    }
}

impl InMemoryDocumentStore {
    pub(crate) fn write(&self) -> Result<RwLockWriteGuard<'_, DocStoreInner>, ProblemDetails> {
        self.inner.write().map_err(|_| lock_err())
    }
}

impl DocumentStorePort for InMemoryDocumentStore {
    fn get_document<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Option<DocumentRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .inner
                .read()
                .map_err(|_| lock_err())?
                .docs
                .get(&(ctx.org_id.to_string(), id.to_string()))
                .cloned())
        })
    }

    fn save_draft<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        draft: DocumentDraft,
    ) -> BoxFuture<'a, Result<DocumentRecord, ProblemDetails>> {
        Box::pin(async move { self.write()?.save_draft(ctx, draft) })
    }

    fn transition_status<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        transition: DocumentStatusTransition,
    ) -> BoxFuture<'a, Result<DocumentRecord, ProblemDetails>> {
        Box::pin(async move { self.write()?.transition_status(ctx, transition) })
    }

    fn query_documents<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: DocumentQuery,
    ) -> BoxFuture<'a, Result<PageResponse<DocumentRecord>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            let hits = self
                .inner
                .read()
                .map_err(|_| lock_err())?
                .docs
                .iter()
                .filter(|((o, _), d)| {
                    o == &oid
                        && query.doc_kind.as_deref().is_none_or(|k| d.doc_kind == k)
                        && query.status.is_none_or(|s| d.status == s)
                        && query.from_date.is_none_or(|f| d.economic_date >= f)
                        && query.to_date.is_none_or(|t| d.economic_date <= t)
                        && query
                            .party_id
                            .as_ref()
                            .is_none_or(|p| d.party_id.as_ref() == Some(p))
                })
                .map(|(_, d)| d.clone())
                .collect();
            Ok(simple_page(hits, query.page.limit))
        })
    }

    fn link_documents<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        link: DocumentLinkRecord,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            self.write()?.link_documents(ctx, link);
            Ok(())
        })
    }

    fn list_links<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        source_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<DocumentLinkRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .inner
                .read()
                .map_err(|_| lock_err())?
                .links
                .get(&(ctx.org_id.to_string(), source_id.to_string()))
                .cloned()
                .unwrap_or_default())
        })
    }

    fn archive_draft<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.inner.write().map_err(|_| lock_err())?;
            let oid = ctx.org_id.to_string();
            let id_str = id.to_string();
            let key = (oid.clone(), id_str.clone());
            let doc = g.docs.get(&key).ok_or_else(|| {
                ProblemDetails::from_code("aifina.document.not_found", "document not found")
                    .with_status(404)
            })?;
            if doc.status != DocumentStatus::Draft {
                return Err(ProblemDetails::from_code(
                    "aifina.document.referenced",
                    "cannot archive non-draft document",
                )
                .with_status(409));
            }
            let referenced = g.links.iter().any(|((lo, _), list)| {
                lo == &oid && list.iter().any(|l| l.target_id.as_str() == id_str)
            }) || g.links.get(&key).is_some_and(|l| !l.is_empty());
            if referenced {
                return Err(ProblemDetails::from_code(
                    "aifina.document.referenced",
                    "cannot archive document referenced by links",
                )
                .with_status(409));
            }
            g.docs.remove(&key);
            Ok(())
        })
    }
}

// -----------------------------------------------------------------------------
// General Ledger Store
// -----------------------------------------------------------------------------

#[derive(Clone)]
struct StoredJournalEntry {
    journal_entry_id: JournalEntryId,
    org_id: String,
    source_document_id: DocumentId,
    economic_date: BusinessDate,
    reversal_of: Option<JournalEntryId>,
    legs: Vec<LedgerLeg>,
}

#[derive(Clone, Default)]
pub(crate) struct LedgerInner {
    seq: u64,
    by_idem: BTreeMap<(String, String), JournalPostReceipt>,
    entries: BTreeMap<String, StoredJournalEntry>,
}

/// In-memory general ledger enforcing strict checked `i128` Debit == Credit balance per currency.
#[derive(Default)]
pub struct InMemoryLedgerStore {
    inner: RwLock<LedgerInner>,
}

impl LedgerInner {
    pub(crate) fn post_journal(
        &mut self,
        ctx: &TenantCtx,
        request: JournalPostRequest,
    ) -> Result<JournalPostReceipt, ProblemDetails> {
        let debit_totals = validate_and_sum_legs(&request.legs)?;
        let idem_key = (ctx.org_id.to_string(), request.idempotency_key);
        if let Some(prev) = self.by_idem.get(&idem_key) {
            return Ok(prev.clone());
        }
        self.seq = self.seq.checked_add(1).ok_or_else(|| {
            ProblemDetails::from_code("aifina.ledger.seq_overflow", "journal seq overflow")
        })?;
        let jid = JournalEntryId::from_parts(1_700_000_000_000, 0, self.seq);
        let receipt = JournalPostReceipt {
            journal_entry_id: jid.clone(),
            economic_date: request.economic_date,
            leg_count: request.legs.len(),
            debit_totals,
        };
        self.entries.insert(
            jid.to_string(),
            StoredJournalEntry {
                journal_entry_id: jid.clone(),
                source_document_id: request.source_document_id,
                reversal_of: None,
                org_id: ctx.org_id.to_string(),
                economic_date: request.economic_date,
                legs: request.legs,
            },
        );
        self.by_idem.insert(idem_key, receipt.clone());
        Ok(receipt)
    }

    pub(crate) fn reverse_journal(
        &mut self,
        ctx: &TenantCtx,
        journal_entry_id: &JournalEntryId,
        reversal_date: BusinessDate,
        idempotency_key: &str,
    ) -> Result<JournalPostReceipt, ProblemDetails> {
        if let Some(prev) = self
            .by_idem
            .get(&(ctx.org_id.to_string(), idempotency_key.to_owned()))
        {
            if self
                .entries
                .get(prev.journal_entry_id.as_str())
                .and_then(|e| e.reversal_of.as_ref())
                != Some(journal_entry_id)
            {
                return Err(ProblemDetails::from_code(
                    "aifina.ledger.idempotency_conflict",
                    "reversal key reused for another entry",
                )
                .with_status(409));
            }
            return Ok(prev.clone());
        }
        let orig = self
            .entries
            .get(&journal_entry_id.to_string())
            .filter(|e| e.org_id == ctx.org_id.as_str())
            .cloned()
            .ok_or_else(|| {
                ProblemDetails::from_code("aifina.ledger.not_found", "journal entry not found")
                    .with_status(404)
            })?;
        let reversed_legs: Vec<LedgerLeg> = orig
            .legs
            .into_iter()
            .map(|mut leg| {
                leg.side = leg.side.opposite();
                leg.memo = format!("REVERSAL: {}", leg.memo);
                leg
            })
            .collect();
        let receipt = self.post_journal(
            ctx,
            JournalPostRequest {
                idempotency_key: idempotency_key.to_owned(),
                source_document_id: orig.source_document_id,
                economic_date: reversal_date,
                legs: reversed_legs,
            },
        )?;
        if let Some(reversal) = self.entries.get_mut(receipt.journal_entry_id.as_str()) {
            reversal.reversal_of = Some(journal_entry_id.clone());
        }
        Ok(receipt)
    }
}

impl InMemoryLedgerStore {
    pub(crate) fn write(&self) -> Result<RwLockWriteGuard<'_, LedgerInner>, ProblemDetails> {
        self.inner.write().map_err(|_| lock_err())
    }
}

fn validate_and_sum_legs(
    legs: &[LedgerLeg],
) -> Result<BTreeMap<CurrencyCode, Money>, ProblemDetails> {
    if legs.is_empty() {
        return Err(ProblemDetails::from_code(
            "aifina.ledger.empty_entry",
            "journal entry must contain at least one leg",
        )
        .with_status(422));
    }
    let mut nets: BTreeMap<CurrencyCode, i128> = BTreeMap::new();
    let mut debits: BTreeMap<CurrencyCode, i128> = BTreeMap::new();
    for leg in legs {
        if leg.amount.minor <= 0 {
            return Err(ProblemDetails::from_code(
                "aifina.ledger.invalid_amount",
                "ledger leg amount must be strictly positive",
            )
            .with_status(422));
        }
        let amt = i128::from(leg.amount.minor);
        match leg.side {
            PostingSide::Debit => {
                let n = nets.entry(leg.amount.currency).or_insert(0);
                *n = n.checked_add(amt).ok_or_else(|| {
                    ProblemDetails::from_code("aifina.money.overflow", "net overflow")
                })?;
                let d = debits.entry(leg.amount.currency).or_insert(0);
                *d = d.checked_add(amt).ok_or_else(|| {
                    ProblemDetails::from_code("aifina.money.overflow", "debit overflow")
                })?;
            }
            PostingSide::Credit => {
                let neg = amt.checked_neg().ok_or_else(|| {
                    ProblemDetails::from_code("aifina.money.overflow", "negation overflow")
                })?;
                let n = nets.entry(leg.amount.currency).or_insert(0);
                *n = n.checked_add(neg).ok_or_else(|| {
                    ProblemDetails::from_code("aifina.money.overflow", "net overflow")
                })?;
            }
        }
    }
    for (cur, net) in nets {
        if net != 0 {
            return Err(ProblemDetails::from_code(
                "aifina.ledger.unbalanced",
                format!("unbalanced journal entry for {cur}: net={net}"),
            )
            .with_status(422));
        }
    }
    let mut out = BTreeMap::new();
    for (cur, d) in debits {
        let minor = i64::try_from(d).map_err(|_| {
            ProblemDetails::from_code("aifina.money.overflow", "debit total exceeds i64")
        })?;
        out.insert(
            cur,
            Money::new(minor, cur)
                .map_err(|e| ProblemDetails::from_code("aifina.money.overflow", e.to_string()))?,
        );
    }
    Ok(out)
}

impl LedgerPostingPort for InMemoryLedgerStore {
    fn post_journal<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: JournalPostRequest,
    ) -> BoxFuture<'a, Result<JournalPostReceipt, ProblemDetails>> {
        Box::pin(async move { self.write()?.post_journal(ctx, request) })
    }

    fn reverse_journal<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        journal_entry_id: &'a JournalEntryId,
        reversal_date: BusinessDate,
        idempotency_key: &'a str,
    ) -> BoxFuture<'a, Result<JournalPostReceipt, ProblemDetails>> {
        Box::pin(async move {
            self.write()?
                .reverse_journal(ctx, journal_entry_id, reversal_date, idempotency_key)
        })
    }

    fn get_trial_balance<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        from_date: BusinessDate,
        to_date: BusinessDate,
    ) -> BoxFuture<'a, Result<Vec<TrialBalanceRow>, ProblemDetails>> {
        Box::pin(async move {
            let g = self.inner.read().map_err(|_| lock_err())?;
            let mut acc: BTreeMap<(String, CurrencyCode), (Money, Money)> = BTreeMap::new();
            for entry in g.entries.values() {
                if entry.org_id != ctx.org_id.as_str()
                    || entry.economic_date < from_date
                    || entry.economic_date > to_date
                {
                    continue;
                }
                for leg in &entry.legs {
                    let slot = acc
                        .entry((leg.account_code.clone(), leg.amount.currency))
                        .or_insert_with(|| {
                            (
                                Money::zero(leg.amount.currency),
                                Money::zero(leg.amount.currency),
                            )
                        });
                    match leg.side {
                        PostingSide::Debit => slot.0 = checked_money_add(slot.0, leg.amount)?,
                        PostingSide::Credit => slot.1 = checked_money_add(slot.1, leg.amount)?,
                    }
                }
            }
            let mut rows = Vec::with_capacity(acc.len());
            for ((account_code, currency), (debit_turnover, credit_turnover)) in acc {
                let net_balance = checked_money_sub(debit_turnover, credit_turnover)?;
                rows.push(TrialBalanceRow {
                    account_code,
                    currency,
                    debit_turnover,
                    credit_turnover,
                    net_balance,
                });
            }
            Ok(rows)
        })
    }

    fn get_account_balance<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        account_code: &'a str,
        currency: CurrencyCode,
        as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<Money, ProblemDetails>> {
        Box::pin(async move {
            let g = self.inner.read().map_err(|_| lock_err())?;
            let mut net = Money::zero(currency);
            for entry in g.entries.values() {
                if entry.org_id != ctx.org_id.as_str() || entry.economic_date > as_of {
                    continue;
                }
                for leg in &entry.legs {
                    if leg.account_code == account_code && leg.amount.currency == currency {
                        net = match leg.side {
                            PostingSide::Debit => checked_money_add(net, leg.amount)?,
                            PostingSide::Credit => checked_money_sub(net, leg.amount)?,
                        };
                    }
                }
            }
            Ok(net)
        })
    }

    fn list_journal_entries<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        from_date: BusinessDate,
        to_date: BusinessDate,
        account_code: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<aifina_sdk_domain::JournalEntrySummary>, ProblemDetails>> {
        Box::pin(async move {
            let g = self.inner.read().map_err(|_| lock_err())?;
            let mut out: Vec<aifina_sdk_domain::JournalEntrySummary> = g
                .entries
                .values()
                .filter(|e| {
                    e.org_id == ctx.org_id.as_str()
                        && e.economic_date >= from_date
                        && e.economic_date <= to_date
                        && account_code
                            .is_none_or(|code| e.legs.iter().any(|l| l.account_code == code))
                })
                .map(|e| aifina_sdk_domain::JournalEntrySummary {
                    journal_entry_id: e.journal_entry_id.clone(),
                    source_document_id: e.source_document_id.clone(),
                    economic_date: e.economic_date,
                    reversal_of: e.reversal_of.clone(),
                    legs: e.legs.clone(),
                })
                .collect();
            out.sort_by(|a, b| {
                a.economic_date
                    .cmp(&b.economic_date)
                    .then_with(|| a.journal_entry_id.as_str().cmp(b.journal_entry_id.as_str()))
            });
            Ok(out)
        })
    }
}

// -----------------------------------------------------------------------------
// Accumulation Register Store
// -----------------------------------------------------------------------------

#[derive(Clone)]
struct StoredDelta {
    org_id: String,
    source_doc_id: String,
    economic_date: BusinessDate,
    delta: AccumulationDelta,
}

#[derive(Clone, Default)]
pub(crate) struct AccumInner {
    guard_modes: BTreeMap<String, BalanceGuardMode>,
    movements: Vec<StoredDelta>,
}

/// In-memory accumulation register engine enforcing [`BalanceGuardMode::ForbidNegative`].
#[derive(Default)]
pub struct InMemoryAccumulationRegister {
    inner: RwLock<AccumInner>,
}

impl AccumInner {
    pub(crate) fn record_deltas(
        &mut self,
        ctx: &TenantCtx,
        source_document_id: &DocumentId,
        economic_date: BusinessDate,
        deltas: Vec<AccumulationDelta>,
    ) -> Result<(), ProblemDetails> {
        let mut candidate = self.movements.clone();
        let touched_regs: Vec<String> = deltas.iter().map(|d| d.register_key.clone()).collect();
        for delta in deltas {
            candidate.push(StoredDelta {
                org_id: ctx.org_id.to_string(),
                source_doc_id: source_document_id.to_string(),
                economic_date,
                delta,
            });
        }
        for reg in touched_regs {
            let mode = self
                .guard_modes
                .get(&reg)
                .copied()
                .unwrap_or(BalanceGuardMode::ForbidNegative);
            if mode == BalanceGuardMode::ForbidNegative {
                let bal = apply_deltas_to_balance_map(&candidate, ctx.org_id.as_str(), &reg, None)?;
                for row in bal.values() {
                    for (res, money) in &row.money_balances {
                        if money.minor < 0 {
                            return Err(ProblemDetails::from_code(
                                "aifina.register.negative_balance",
                                format!("negative money balance forbidden in `{reg}.{res}`"),
                            )
                            .with_status(409));
                        }
                    }
                    for (res, qty) in &row.qty_balances {
                        if qty.raw() < 0 {
                            return Err(ProblemDetails::from_code(
                                "aifina.register.negative_balance",
                                format!("negative qty balance forbidden in `{reg}.{res}`"),
                            )
                            .with_status(409));
                        }
                    }
                }
            }
        }
        self.movements = candidate;
        Ok(())
    }

    pub(crate) fn reverse_deltas(
        &mut self,
        ctx: &TenantCtx,
        source_document_id: &DocumentId,
        reversal_date: BusinessDate,
    ) -> Result<(), ProblemDetails> {
        let to_reverse: Vec<AccumulationDelta> = self
            .movements
            .iter()
            .filter(|m| {
                m.org_id == ctx.org_id.as_str() && m.source_doc_id == source_document_id.as_str()
            })
            .map(|m| {
                let mut rev = m.delta.clone();
                rev.sign = rev.sign.opposite();
                rev
            })
            .collect();
        if to_reverse.is_empty() {
            return Ok(());
        }
        self.record_deltas(ctx, source_document_id, reversal_date, to_reverse)
    }
}

impl InMemoryAccumulationRegister {
    pub(crate) fn write(&self) -> Result<RwLockWriteGuard<'_, AccumInner>, ProblemDetails> {
        self.inner.write().map_err(|_| lock_err())
    }

    /// Configures the negative-balance guard mode for `register_key`.
    pub fn set_balance_guard(&self, register_key: impl Into<String>, mode: BalanceGuardMode) {
        if let Ok(mut g) = self.inner.write() {
            g.guard_modes.insert(register_key.into(), mode);
        }
    }
}

fn apply_deltas_to_balance_map(
    movements: &[StoredDelta],
    org_id: &str,
    register_key: &str,
    as_of: Option<BusinessDate>,
) -> Result<BTreeMap<String, AccumulationBalanceRow>, ProblemDetails> {
    let mut rows: BTreeMap<String, AccumulationBalanceRow> = BTreeMap::new();
    for m in movements {
        if m.org_id != org_id
            || m.delta.register_key != register_key
            || as_of.is_some_and(|cutoff| m.economic_date > cutoff)
        {
            continue;
        }
        let dk = dim_key(&m.delta.dimensions);
        let row = rows.entry(dk).or_insert_with(|| AccumulationBalanceRow {
            dimensions: m.delta.dimensions.clone(),
            money_balances: BTreeMap::new(),
            qty_balances: BTreeMap::new(),
        });
        for (res, amt) in &m.delta.money_deltas {
            let cur = row
                .money_balances
                .get(res)
                .copied()
                .unwrap_or_else(|| Money::zero(amt.currency));
            let next = match m.delta.sign {
                RegisterSign::Receipt => checked_money_add(cur, *amt)?,
                RegisterSign::Expense => checked_money_sub(cur, *amt)?,
            };
            row.money_balances.insert(res.clone(), next);
        }
        for (res, qty) in &m.delta.qty_deltas {
            let cur = row.qty_balances.get(res).copied().unwrap_or(QtyMicro(0));
            let next = match m.delta.sign {
                RegisterSign::Receipt => checked_qty_add(cur, *qty)?,
                RegisterSign::Expense => checked_qty_sub(cur, *qty)?,
            };
            row.qty_balances.insert(res.clone(), next);
        }
    }
    Ok(rows)
}

impl AccumulationRegisterPort for InMemoryAccumulationRegister {
    fn record_deltas<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        source_document_id: &'a DocumentId,
        economic_date: BusinessDate,
        deltas: Vec<AccumulationDelta>,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            self.write()?
                .record_deltas(ctx, source_document_id, economic_date, deltas)
        })
    }

    fn reverse_deltas<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        source_document_id: &'a DocumentId,
        reversal_date: BusinessDate,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            self.write()?
                .reverse_deltas(ctx, source_document_id, reversal_date)
        })
    }

    fn query_balances<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: AccumulationBalanceQuery,
    ) -> BoxFuture<'a, Result<Vec<AccumulationBalanceRow>, ProblemDetails>> {
        Box::pin(async move {
            let g = self.inner.read().map_err(|_| lock_err())?;
            let all = apply_deltas_to_balance_map(
                &g.movements,
                ctx.org_id.as_str(),
                &query.register_key,
                Some(query.as_of),
            )?;
            Ok(all
                .into_values()
                .filter(|r| matches_filter(&r.dimensions, &query.dimension_filter))
                .collect())
        })
    }

    fn query_turnovers<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: AccumulationTurnoverQuery,
    ) -> BoxFuture<'a, Result<Vec<AccumulationTurnoverRow>, ProblemDetails>> {
        Box::pin(async move {
            let g = self.inner.read().map_err(|_| lock_err())?;
            let mut rows: BTreeMap<String, AccumulationTurnoverRow> = BTreeMap::new();
            for m in &g.movements {
                if m.org_id != ctx.org_id.as_str()
                    || m.delta.register_key != query.register_key
                    || m.economic_date < query.from_date
                    || m.economic_date > query.to_date
                    || !matches_filter(&m.delta.dimensions, &query.dimension_filter)
                {
                    continue;
                }
                let dk = dim_key(&m.delta.dimensions);
                let row = rows.entry(dk).or_insert_with(|| AccumulationTurnoverRow {
                    dimensions: m.delta.dimensions.clone(),
                    money_receipts: BTreeMap::new(),
                    money_expenses: BTreeMap::new(),
                    qty_receipts: BTreeMap::new(),
                    qty_expenses: BTreeMap::new(),
                });
                for (res, amt) in &m.delta.money_deltas {
                    let target = match m.delta.sign {
                        RegisterSign::Receipt => &mut row.money_receipts,
                        RegisterSign::Expense => &mut row.money_expenses,
                    };
                    let cur = target
                        .get(res)
                        .copied()
                        .unwrap_or_else(|| Money::zero(amt.currency));
                    target.insert(res.clone(), checked_money_add(cur, *amt)?);
                }
                for (res, qty) in &m.delta.qty_deltas {
                    let target = match m.delta.sign {
                        RegisterSign::Receipt => &mut row.qty_receipts,
                        RegisterSign::Expense => &mut row.qty_expenses,
                    };
                    let cur = target.get(res).copied().unwrap_or(QtyMicro(0));
                    target.insert(res.clone(), checked_qty_add(cur, *qty)?);
                }
            }
            Ok(rows.into_values().collect())
        })
    }

    fn query_balances_and_turnovers<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: AccumulationTurnoverQuery,
    ) -> BoxFuture<'a, Result<Vec<aifina_sdk_domain::AccumulationBalanceTurnoverRow>, ProblemDetails>>
    {
        Box::pin(async move {
            let before_date = query.from_date.checked_add_days(-1).map_err(|e| {
                ProblemDetails::from_code("aifina.register.invalid_date", e.to_string())
            })?;
            let opening_rows = self
                .query_balances(
                    ctx,
                    AccumulationBalanceQuery {
                        register_key: query.register_key.clone(),
                        as_of: before_date,
                        dimension_filter: query.dimension_filter.clone(),
                    },
                )
                .await?;
            let turnover_rows = self.query_turnovers(ctx, query.clone()).await?;
            let closing_rows = self
                .query_balances(
                    ctx,
                    AccumulationBalanceQuery {
                        register_key: query.register_key,
                        as_of: query.to_date,
                        dimension_filter: query.dimension_filter,
                    },
                )
                .await?;

            let mut map: BTreeMap<String, aifina_sdk_domain::AccumulationBalanceTurnoverRow> =
                BTreeMap::new();
            for r in opening_rows {
                let dk = dim_key(&r.dimensions);
                let entry = map.entry(dk).or_insert_with(|| {
                    aifina_sdk_domain::AccumulationBalanceTurnoverRow {
                        dimensions: r.dimensions,
                        opening_money: BTreeMap::new(),
                        receipt_money: BTreeMap::new(),
                        expense_money: BTreeMap::new(),
                        closing_money: BTreeMap::new(),
                        opening_qty: BTreeMap::new(),
                        receipt_qty: BTreeMap::new(),
                        expense_qty: BTreeMap::new(),
                        closing_qty: BTreeMap::new(),
                    }
                });
                entry.opening_money = r.money_balances;
                entry.opening_qty = r.qty_balances;
            }
            for r in turnover_rows {
                let dk = dim_key(&r.dimensions);
                let entry = map.entry(dk).or_insert_with(|| {
                    aifina_sdk_domain::AccumulationBalanceTurnoverRow {
                        dimensions: r.dimensions,
                        opening_money: BTreeMap::new(),
                        receipt_money: BTreeMap::new(),
                        expense_money: BTreeMap::new(),
                        closing_money: BTreeMap::new(),
                        opening_qty: BTreeMap::new(),
                        receipt_qty: BTreeMap::new(),
                        expense_qty: BTreeMap::new(),
                        closing_qty: BTreeMap::new(),
                    }
                });
                entry.receipt_money = r.money_receipts;
                entry.expense_money = r.money_expenses;
                entry.receipt_qty = r.qty_receipts;
                entry.expense_qty = r.qty_expenses;
            }
            for r in closing_rows {
                let dk = dim_key(&r.dimensions);
                let entry = map.entry(dk).or_insert_with(|| {
                    aifina_sdk_domain::AccumulationBalanceTurnoverRow {
                        dimensions: r.dimensions,
                        opening_money: BTreeMap::new(),
                        receipt_money: BTreeMap::new(),
                        expense_money: BTreeMap::new(),
                        closing_money: BTreeMap::new(),
                        opening_qty: BTreeMap::new(),
                        receipt_qty: BTreeMap::new(),
                        expense_qty: BTreeMap::new(),
                        closing_qty: BTreeMap::new(),
                    }
                });
                entry.closing_money = r.money_balances;
                entry.closing_qty = r.qty_balances;
            }
            Ok(map.into_values().collect())
        })
    }
}

// -----------------------------------------------------------------------------
// Bitemporal Info Register
// -----------------------------------------------------------------------------

#[derive(Clone, Default)]
pub(crate) struct InfoInner {
    seq: i64,
    entries: Vec<(String, InfoRegisterEntry)>,
}

/// In-memory bitemporal information register (`slice_last`, `slice_first`, `query_history`).
#[derive(Default)]
pub struct InMemoryInfoRegister {
    inner: RwLock<InfoInner>,
}

impl InfoInner {
    pub(crate) fn write_record(
        &mut self,
        ctx: &TenantCtx,
        record: InfoRegisterWrite,
    ) -> Result<InfoRegisterEntry, ProblemDetails> {
        self.seq = self.seq.checked_add(1).ok_or_else(|| {
            ProblemDetails::from_code("aifina.register.seq_overflow", "info seq overflow")
        })?;
        let entry = InfoRegisterEntry {
            register_key: record.register_key,
            valid_from: record.valid_from,
            known_at_ms: 1_700_000_000_000_i64
                .checked_add(self.seq)
                .ok_or_else(lock_err)?,
            dimensions: record.dimensions,
            values: record.values,
        };
        self.entries.push((ctx.org_id.to_string(), entry.clone()));
        Ok(entry)
    }
}

impl InMemoryInfoRegister {
    pub(crate) fn write(&self) -> Result<RwLockWriteGuard<'_, InfoInner>, ProblemDetails> {
        self.inner.write().map_err(|_| lock_err())
    }
}

impl InfoRegisterPort for InMemoryInfoRegister {
    fn write_record<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        record: InfoRegisterWrite,
    ) -> BoxFuture<'a, Result<InfoRegisterEntry, ProblemDetails>> {
        Box::pin(async move { self.write()?.write_record(ctx, record) })
    }

    fn slice_last<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: InfoRegisterQuery,
    ) -> BoxFuture<'a, Result<Vec<InfoRegisterEntry>, ProblemDetails>> {
        Box::pin(async move {
            let g = self.inner.read().map_err(|_| lock_err())?;
            let mut best: BTreeMap<String, InfoRegisterEntry> = BTreeMap::new();
            for (oid, entry) in &g.entries {
                if oid != ctx.org_id.as_str()
                    || entry.register_key != query.register_key
                    || entry.valid_from > query.as_of
                    || !matches_filter(&entry.dimensions, &query.dimension_filter)
                {
                    continue;
                }
                let dk = dim_key(&entry.dimensions);
                let replace = best.get(&dk).is_none_or(|cur| {
                    (entry.valid_from, entry.known_at_ms) >= (cur.valid_from, cur.known_at_ms)
                });
                if replace {
                    best.insert(dk, entry.clone());
                }
            }
            Ok(best.into_values().collect())
        })
    }

    fn slice_first<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: InfoRegisterQuery,
    ) -> BoxFuture<'a, Result<Vec<InfoRegisterEntry>, ProblemDetails>> {
        Box::pin(async move {
            let g = self.inner.read().map_err(|_| lock_err())?;
            let mut best: BTreeMap<String, InfoRegisterEntry> = BTreeMap::new();
            for (oid, entry) in &g.entries {
                if oid != ctx.org_id.as_str()
                    || entry.register_key != query.register_key
                    || entry.valid_from < query.as_of
                    || !matches_filter(&entry.dimensions, &query.dimension_filter)
                {
                    continue;
                }
                let dk = dim_key(&entry.dimensions);
                let replace = best.get(&dk).is_none_or(|cur| {
                    entry.valid_from < cur.valid_from
                        || (entry.valid_from == cur.valid_from
                            && entry.known_at_ms >= cur.known_at_ms)
                });
                if replace {
                    best.insert(dk, entry.clone());
                }
            }
            Ok(best.into_values().collect())
        })
    }

    fn query_history<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        register_key: &'a str,
        dimension_filter: BTreeMap<String, String>,
    ) -> BoxFuture<'a, Result<Vec<InfoRegisterEntry>, ProblemDetails>> {
        Box::pin(async move {
            let mut out: Vec<InfoRegisterEntry> = self
                .inner
                .read()
                .map_err(|_| lock_err())?
                .entries
                .iter()
                .filter(|(oid, e)| {
                    oid == ctx.org_id.as_str()
                        && e.register_key == register_key
                        && matches_filter(&e.dimensions, &dimension_filter)
                })
                .map(|(_, e)| e.clone())
                .collect();
            out.sort_by_key(|e| (e.valid_from, e.known_at_ms));
            Ok(out)
        })
    }
}

// -----------------------------------------------------------------------------
// Tax, Treasury, Assets, Reports, Print Forms
// -----------------------------------------------------------------------------

/// In-memory exact-arithmetic tax calculator (zero floats).
#[derive(Default)]
pub struct InMemoryTaxCalculator {
    regime: RwLock<Option<TaxRegimeSnapshot>>,
}

impl InMemoryTaxCalculator {
    /// Overrides the active tax regime snapshot.
    pub fn set_regime(&self, regime: TaxRegimeSnapshot) {
        if let Ok(mut g) = self.regime.write() {
            *g = Some(regime);
        }
    }
}

impl TaxCalculationPort for InMemoryTaxCalculator {
    fn compute_line_tax<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        input: TaxLineInput,
    ) -> BoxFuture<'a, Result<TaxLineResult, ProblemDetails>> {
        Box::pin(async move {
            let (net, tax, gross) = if input.inclusive {
                // net = gross * den / (num + den), tax = gross - net
                let denom_sum =
                    input
                        .rate
                        .den()
                        .checked_add(input.rate.num())
                        .ok_or_else(|| {
                            ProblemDetails::from_code(
                                "aifina.tax.overflow",
                                "tax denominator overflow",
                            )
                        })?;
                let inv_rate = RationalRate::new(input.rate.den(), denom_sum).map_err(|e| {
                    ProblemDetails::from_code("aifina.tax.invalid_rate", e.to_string())
                })?;
                let net_minor = apply_rational_rate(input.amount.minor, inv_rate, input.rounding)
                    .map_err(|e| {
                    ProblemDetails::from_code("aifina.tax.calc_failed", e.to_string())
                })?;
                let net = Money::new(net_minor, input.amount.currency).map_err(|e| {
                    ProblemDetails::from_code("aifina.tax.calc_failed", e.to_string())
                })?;
                let tax = checked_money_sub(input.amount, net)?;
                (net, tax, input.amount)
            } else {
                let tax_minor = apply_rational_rate(input.amount.minor, input.rate, input.rounding)
                    .map_err(|e| {
                        ProblemDetails::from_code("aifina.tax.calc_failed", e.to_string())
                    })?;
                let tax = Money::new(tax_minor, input.amount.currency).map_err(|e| {
                    ProblemDetails::from_code("aifina.tax.calc_failed", e.to_string())
                })?;
                let gross = checked_money_add(input.amount, tax)?;
                (input.amount, tax, gross)
            };
            let _ = RoundingMode::HalfUp;
            Ok(TaxLineResult { net, tax, gross })
        })
    }

    fn get_active_regime<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        _as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<TaxRegimeSnapshot, ProblemDetails>> {
        Box::pin(async move {
            if let Some(regime) = self.regime.read().map_err(|_| lock_err())?.clone() {
                return Ok(regime);
            }
            let default_rate = RationalRate::new(20, 100)
                .map_err(|e| ProblemDetails::from_code("aifina.tax.invalid_rate", e.to_string()))?;
            let effective_from = BusinessDate::new(2026, 1, 1)
                .map_err(|e| ProblemDetails::from_code("aifina.tax.invalid_date", e.to_string()))?;
            Ok(TaxRegimeSnapshot {
                regime_code: "standard_vat".to_owned(),
                effective_from,
                default_rate,
                currency: CurrencyCode::RUB,
            })
        })
    }

    fn set_active_regime<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        regime: TaxRegimeSnapshot,
    ) -> BoxFuture<'a, Result<TaxRegimeSnapshot, ProblemDetails>> {
        Box::pin(async move {
            *self.regime.write().map_err(|_| lock_err())? = Some(regime.clone());
            Ok(regime)
        })
    }
}

/// In-memory treasury & budget control store.
#[derive(Default)]
pub struct InMemoryTreasuryStore {
    seq: RwLock<u64>,
    limits: RwLock<BTreeMap<(String, String, String), BudgetLimitSnapshot>>,
    requests: RwLock<BTreeMap<String, Vec<PaymentRequestRecord>>>,
}

impl InMemoryTreasuryStore {
    /// Seeds a budget limit for `(org_id, budget_code, period)`.
    pub fn seed_limit(&self, org_id: &str, snapshot: BudgetLimitSnapshot) {
        if let Ok(mut g) = self.limits.write() {
            g.insert(
                (
                    org_id.to_owned(),
                    snapshot.budget_code.clone(),
                    snapshot.period.clone(),
                ),
                snapshot,
            );
        }
    }
}

impl TreasuryPort for InMemoryTreasuryStore {
    fn create_payment_request<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        draft: PaymentRequestDraft,
    ) -> BoxFuture<'a, Result<PaymentRequestRecord, ProblemDetails>> {
        Box::pin(async move {
            let period = format!(
                "{:04}-{:02}",
                draft.due_date.inner().year(),
                draft.due_date.inner().month()
            );
            if let Some(limit) = self.limits.write().map_err(|_| lock_err())?.get_mut(&(
                ctx.org_id.to_string(),
                draft.budget_code.clone(),
                period,
            )) {
                if draft.amount.minor > limit.remaining_amount.minor {
                    return Err(ProblemDetails::from_code(
                        "aifina.treasury.budget_exceeded",
                        "payment request exceeds remaining budget limit",
                    )
                    .with_status(409));
                }
                limit.consumed_amount = checked_money_add(limit.consumed_amount, draft.amount)?;
                limit.remaining_amount = checked_money_sub(limit.remaining_amount, draft.amount)?;
            }
            let seq = {
                let mut s = self.seq.write().map_err(|_| lock_err())?;
                *s = s.checked_add(1).ok_or_else(lock_err)?;
                *s
            };
            let rec = PaymentRequestRecord {
                id: PaymentRequestId::from_parts(1_700_000_000_000, 0, seq),
                source_document_id: draft.source_document_id,
                party_id: draft.party_id,
                amount: draft.amount,
                due_date: draft.due_date,
                budget_code: draft.budget_code,
                status: "draft".to_owned(),
                purpose: draft.purpose,
            };
            self.requests
                .write()
                .map_err(|_| lock_err())?
                .entry(ctx.org_id.to_string())
                .or_default()
                .push(rec.clone());
            Ok(rec)
        })
    }

    fn get_budget_limit<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        budget_code: &'a str,
        period: &'a str,
    ) -> BoxFuture<'a, Result<Option<BudgetLimitSnapshot>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .limits
                .read()
                .map_err(|_| lock_err())?
                .get(&(
                    ctx.org_id.to_string(),
                    budget_code.to_owned(),
                    period.to_owned(),
                ))
                .cloned())
        })
    }

    fn list_payment_requests<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<PaymentRequestRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .requests
                .read()
                .map_err(|_| lock_err())?
                .get(ctx.org_id.as_str())
                .cloned()
                .unwrap_or_default())
        })
    }

    fn set_budget_limit<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        snapshot: BudgetLimitSnapshot,
    ) -> BoxFuture<'a, Result<BudgetLimitSnapshot, ProblemDetails>> {
        Box::pin(async move {
            self.limits.write().map_err(|_| lock_err())?.insert(
                (
                    ctx.org_id.to_string(),
                    snapshot.budget_code.clone(),
                    snapshot.period.clone(),
                ),
                snapshot.clone(),
            );
            Ok(snapshot)
        })
    }

    fn transition_payment_request<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        id: &'a PaymentRequestId,
        next_status: &'a str,
    ) -> BoxFuture<'a, Result<PaymentRequestRecord, ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.requests.write().map_err(|_| lock_err())?;
            let list = g.get_mut(ctx.org_id.as_str()).ok_or_else(|| {
                ProblemDetails::from_code("aifina.treasury.not_found", "payment request not found")
                    .with_status(404)
            })?;
            let rec = list.iter_mut().find(|r| &r.id == id).ok_or_else(|| {
                ProblemDetails::from_code("aifina.treasury.not_found", "payment request not found")
                    .with_status(404)
            })?;
            rec.status = next_status.to_owned();
            Ok(rec.clone())
        })
    }
}

/// In-memory fixed/intangible asset directory.
#[derive(Default)]
pub struct InMemoryAssetDirectory {
    assets: RwLock<BTreeMap<(String, String), AssetRecord>>,
}

impl InMemoryAssetDirectory {
    /// Seeds an asset record scoped to `org_id`.
    pub fn seed_asset(&self, org_id: &str, asset: AssetRecord) {
        if let Ok(mut g) = self.assets.write() {
            g.insert((org_id.to_owned(), asset.asset_id.to_string()), asset);
        }
    }
}

impl AssetDirectoryPort for InMemoryAssetDirectory {
    fn get_asset<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        asset_id: &'a AssetId,
    ) -> BoxFuture<'a, Result<Option<AssetRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .assets
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.org_id.to_string(), asset_id.to_string()))
                .cloned())
        })
    }

    fn list_assets<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<AssetRecord>, ProblemDetails>> {
        Box::pin(async move {
            let oid = ctx.org_id.to_string();
            Ok(self
                .assets
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((o, _), _)| o == &oid)
                .map(|(_, a)| a.clone())
                .collect())
        })
    }

    fn upsert_asset<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        asset: AssetRecord,
    ) -> BoxFuture<'a, Result<AssetRecord, ProblemDetails>> {
        Box::pin(async move {
            self.assets.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.to_string(), asset.asset_id.to_string()),
                asset.clone(),
            );
            Ok(asset)
        })
    }
}

/// In-memory SKD report execution engine computing real OSV, Account Card, P&L, and stock balances.
#[derive(Default)]
pub struct InMemoryReportEngine {
    canned: RwLock<BTreeMap<String, ReportResultSet>>,
    ledger: Option<std::sync::Arc<InMemoryLedgerStore>>,
    accounts: Option<std::sync::Arc<InMemoryAccountPlan>>,
    accum: Option<std::sync::Arc<InMemoryAccumulationRegister>>,
    custom_catalogs: Option<std::sync::Arc<InMemoryCustomCatalogStore>>,
}

impl InMemoryReportEngine {
    /// Connects this report engine to live in-memory stores for real report computation.
    #[must_use]
    pub fn with_stores(
        ledger: std::sync::Arc<InMemoryLedgerStore>,
        accounts: std::sync::Arc<InMemoryAccountPlan>,
        accum: std::sync::Arc<InMemoryAccumulationRegister>,
        custom_catalogs: std::sync::Arc<InMemoryCustomCatalogStore>,
    ) -> Self {
        Self {
            canned: RwLock::new(BTreeMap::new()),
            ledger: Some(ledger),
            accounts: Some(accounts),
            accum: Some(accum),
            custom_catalogs: Some(custom_catalogs),
        }
    }

    /// Seeds a deterministic report output for `report_key`.
    pub fn seed_result(&self, result: ReportResultSet) {
        if let Ok(mut g) = self.canned.write() {
            g.insert(result.report_key.clone(), result);
        }
    }
}

impl ReportQueryPort for InMemoryReportEngine {
    fn run_report<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: ReportQueryRequest,
    ) -> BoxFuture<'a, Result<ReportResultSet, ProblemDetails>> {
        Box::pin(async move {
            if let Some(canned) = self
                .canned
                .read()
                .map_err(|_| lock_err())?
                .get(&request.report_key)
                .cloned()
            {
                return Ok(canned);
            }
            let currency = request
                .filters
                .get("currency")
                .and_then(|v| v.as_str())
                .and_then(|s| CurrencyCode::parse(s).ok())
                .unwrap_or(CurrencyCode::RUB);
            match request.report_key.as_str() {
                "standard.osv" if self.ledger.is_some() => {
                    let ledger = self.ledger.as_ref().ok_or_else(lock_err)?;
                    let epoch_start = BusinessDate::new(1970, 1, 1).map_err(|e| {
                        ProblemDetails::from_code("aifina.reporting.invalid", e.to_string())
                    })?;
                    let entries = ledger
                        .list_journal_entries(ctx, epoch_start, request.to_date, None)
                        .await?;
                    let osv = aifina_sdk_reporting::build_trial_balance_osv(
                        &entries,
                        request.from_date,
                        request.to_date,
                        currency,
                    )?;
                    let rows = osv
                        .rows
                        .into_iter()
                        .map(|r| ReportResultRow {
                            cells: BTreeMap::from([
                                (
                                    "accountCode".to_owned(),
                                    ReportCellValue::Text(r.account_code),
                                ),
                                (
                                    "openingDebit".to_owned(),
                                    ReportCellValue::Money(r.opening_debit),
                                ),
                                (
                                    "openingCredit".to_owned(),
                                    ReportCellValue::Money(r.opening_credit),
                                ),
                                (
                                    "periodDebit".to_owned(),
                                    ReportCellValue::Money(r.period_debit),
                                ),
                                (
                                    "periodCredit".to_owned(),
                                    ReportCellValue::Money(r.period_credit),
                                ),
                                (
                                    "closingDebit".to_owned(),
                                    ReportCellValue::Money(r.closing_debit),
                                ),
                                (
                                    "closingCredit".to_owned(),
                                    ReportCellValue::Money(r.closing_credit),
                                ),
                            ]),
                        })
                        .collect();
                    let totals = BTreeMap::from([
                        (
                            "openingDebit".to_owned(),
                            ReportCellValue::Money(osv.total_opening_debit),
                        ),
                        (
                            "openingCredit".to_owned(),
                            ReportCellValue::Money(osv.total_opening_credit),
                        ),
                        (
                            "periodDebit".to_owned(),
                            ReportCellValue::Money(osv.total_period_debit),
                        ),
                        (
                            "periodCredit".to_owned(),
                            ReportCellValue::Money(osv.total_period_credit),
                        ),
                        (
                            "closingDebit".to_owned(),
                            ReportCellValue::Money(osv.total_closing_debit),
                        ),
                        (
                            "closingCredit".to_owned(),
                            ReportCellValue::Money(osv.total_closing_credit),
                        ),
                        (
                            "isBalanced".to_owned(),
                            ReportCellValue::Bool(osv.is_balanced),
                        ),
                    ]);
                    return Ok(ReportResultSet {
                        report_key: request.report_key,
                        columns: vec![
                            "accountCode".to_owned(),
                            "openingDebit".to_owned(),
                            "openingCredit".to_owned(),
                            "periodDebit".to_owned(),
                            "periodCredit".to_owned(),
                            "closingDebit".to_owned(),
                            "closingCredit".to_owned(),
                        ],
                        rows,
                        totals,
                    });
                }
                "standard.account_card" if self.ledger.is_some() => {
                    let ledger = self.ledger.as_ref().ok_or_else(lock_err)?;
                    let account_code = request
                        .filters
                        .get("accountCode")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            ProblemDetails::from_code(
                                "aifina.reporting.missing_filter",
                                "standard.account_card requires filters.accountCode",
                            )
                            .with_status(422)
                        })?;
                    let epoch_start = BusinessDate::new(1970, 1, 1).map_err(|e| {
                        ProblemDetails::from_code("aifina.reporting.invalid", e.to_string())
                    })?;
                    let entries = ledger
                        .list_journal_entries(ctx, epoch_start, request.to_date, Some(account_code))
                        .await?;
                    let card = aifina_sdk_reporting::build_account_card(
                        &entries,
                        account_code,
                        request.from_date,
                        request.to_date,
                        currency,
                        None,
                    )?;
                    let rows = card
                        .lines
                        .into_iter()
                        .map(|l| ReportResultRow {
                            cells: BTreeMap::from([
                                (
                                    "economicDate".to_owned(),
                                    ReportCellValue::Date(l.economic_date),
                                ),
                                (
                                    "journalEntryId".to_owned(),
                                    ReportCellValue::Text(l.journal_entry_id),
                                ),
                                (
                                    "sourceDocumentId".to_owned(),
                                    ReportCellValue::Text(l.source_document_id.to_string()),
                                ),
                                ("debit".to_owned(), ReportCellValue::Money(l.debit)),
                                ("credit".to_owned(), ReportCellValue::Money(l.credit)),
                                (
                                    "runningBalance".to_owned(),
                                    ReportCellValue::Money(l.running_balance),
                                ),
                                ("memo".to_owned(), ReportCellValue::Text(l.memo)),
                            ]),
                        })
                        .collect();
                    let totals = BTreeMap::from([
                        (
                            "openingBalance".to_owned(),
                            ReportCellValue::Money(card.opening_balance),
                        ),
                        (
                            "closingBalance".to_owned(),
                            ReportCellValue::Money(card.closing_balance),
                        ),
                    ]);
                    return Ok(ReportResultSet {
                        report_key: request.report_key,
                        columns: vec![
                            "economicDate".to_owned(),
                            "journalEntryId".to_owned(),
                            "sourceDocumentId".to_owned(),
                            "debit".to_owned(),
                            "credit".to_owned(),
                            "runningBalance".to_owned(),
                            "memo".to_owned(),
                        ],
                        rows,
                        totals,
                    });
                }
                "standard.pnl" if self.ledger.is_some() && self.accounts.is_some() => {
                    let ledger = self.ledger.as_ref().ok_or_else(lock_err)?;
                    let accounts = self.accounts.as_ref().ok_or_else(lock_err)?;
                    let acc_list = accounts.list_accounts(ctx).await?;
                    let entries = ledger
                        .list_journal_entries(ctx, request.from_date, request.to_date, None)
                        .await?;
                    let pnl = aifina_sdk_reporting::build_pnl_summary(
                        &acc_list,
                        &entries,
                        request.from_date,
                        request.to_date,
                        currency,
                    )?;
                    return Ok(ReportResultSet {
                        report_key: request.report_key,
                        columns: vec![
                            "revenue".to_owned(),
                            "expenses".to_owned(),
                            "netIncome".to_owned(),
                        ],
                        rows: vec![ReportResultRow {
                            cells: BTreeMap::from([
                                ("revenue".to_owned(), ReportCellValue::Money(pnl.revenue)),
                                ("expenses".to_owned(), ReportCellValue::Money(pnl.expenses)),
                                (
                                    "netIncome".to_owned(),
                                    ReportCellValue::Money(pnl.net_income),
                                ),
                            ]),
                        }],
                        totals: BTreeMap::from([
                            ("revenue".to_owned(), ReportCellValue::Money(pnl.revenue)),
                            ("expenses".to_owned(), ReportCellValue::Money(pnl.expenses)),
                            (
                                "netIncome".to_owned(),
                                ReportCellValue::Money(pnl.net_income),
                            ),
                        ]),
                    });
                }
                "standard.stock_balances" if self.accum.is_some() => {
                    let accum = self.accum.as_ref().ok_or_else(lock_err)?;
                    let register_key = request
                        .filters
                        .get("registerKey")
                        .and_then(|v| v.as_str())
                        .unwrap_or("proc.stock")
                        .to_owned();
                    let balances = accum
                        .query_balances(
                            ctx,
                            AccumulationBalanceQuery {
                                register_key,
                                as_of: request.to_date,
                                dimension_filter: BTreeMap::new(),
                            },
                        )
                        .await?;
                    let rows = balances
                        .into_iter()
                        .map(|b| {
                            let mut cells = BTreeMap::new();
                            for (k, v) in b.dimensions {
                                cells.insert(k, ReportCellValue::Text(v));
                            }
                            for (k, v) in b.qty_balances {
                                cells.insert(k, ReportCellValue::Qty(v));
                            }
                            for (k, v) in b.money_balances {
                                cells.insert(k, ReportCellValue::Money(v));
                            }
                            ReportResultRow { cells }
                        })
                        .collect();
                    return Ok(ReportResultSet {
                        report_key: request.report_key,
                        columns: vec!["item".to_owned(), "qty".to_owned(), "cost".to_owned()],
                        rows,
                        totals: BTreeMap::new(),
                    });
                }
                _ => {}
            }
            Ok(ReportResultSet {
                report_key: request.report_key,
                columns: vec!["period".to_owned()],
                rows: vec![ReportResultRow {
                    cells: BTreeMap::from([(
                        "period".to_owned(),
                        ReportCellValue::Text(format!(
                            "{}..{}",
                            request.from_date, request.to_date
                        )),
                    )]),
                }],
                totals: BTreeMap::new(),
            })
        })
    }

    fn run_query_dsl<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        spec: &'a erp_sdk_metadata::QueryDslSpec,
        params: BTreeMap<String, serde_json::Value>,
    ) -> BoxFuture<'a, Result<ReportResultSet, ProblemDetails>> {
        Box::pin(async move {
            spec.validate()?;
            let mut rows: Vec<BTreeMap<String, ReportCellValue>> = Vec::new();
            let entity = spec.primary.entity_key.as_str();

            if let Some(catalogs) = &self.custom_catalogs {
                let page = catalogs
                    .query_entries(
                        ctx,
                        CatalogQuery {
                            catalog_key: entity.to_owned(),
                            search: None,
                            parent_id: None,
                            owner_id: None,
                            include_inactive: true,
                            page: PageRequest {
                                limit: 10_000,
                                cursor: None,
                                sort: Vec::new(),
                            },
                        },
                    )
                    .await?;
                for entry in page.items {
                    let mut map = BTreeMap::new();
                    map.insert("id".to_owned(), ReportCellValue::Text(entry.id.to_string()));
                    map.insert("code".to_owned(), ReportCellValue::Text(entry.code));
                    map.insert("title".to_owned(), ReportCellValue::Text(entry.title));
                    map.insert("active".to_owned(), ReportCellValue::Bool(entry.active));
                    for (k, v) in entry.fields {
                        map.insert(k, json_to_report_cell(&v));
                    }
                    rows.push(map);
                }
            }

            if rows.is_empty()
                && let Some(accum) = &self.accum
            {
                let as_of = match spec
                    .primary
                    .as_of_param
                    .as_deref()
                    .and_then(|k| params.get(k))
                    .and_then(|v| v.as_str())
                    .map(BusinessDate::parse)
                {
                    Some(Ok(d)) => d,
                    Some(Err(e)) => {
                        return Err(ProblemDetails::from_code(
                            "aifina.reporting.invalid_date",
                            e.to_string(),
                        )
                        .with_status(422));
                    }
                    None => BusinessDate::new(2099, 12, 31).map_err(|e| {
                        ProblemDetails::from_code("aifina.reporting.invalid_date", e.to_string())
                    })?,
                };
                let balances = accum
                    .query_balances(
                        ctx,
                        AccumulationBalanceQuery {
                            register_key: entity.to_owned(),
                            as_of,
                            dimension_filter: BTreeMap::new(),
                        },
                    )
                    .await?;
                for b in balances {
                    let mut map = BTreeMap::new();
                    for (k, v) in b.dimensions {
                        map.insert(k, ReportCellValue::Text(v));
                    }
                    for (k, v) in b.qty_balances {
                        map.insert(k, ReportCellValue::Int(v.raw()));
                    }
                    for (k, v) in b.money_balances {
                        map.insert(k, ReportCellValue::Int(v.minor));
                    }
                    rows.push(map);
                }
            }

            if let Some(filter) = &spec.filter {
                rows.retain(|r| eval_dsl_filter(filter, r, &params));
            }

            let mut columns: Vec<String> = Vec::new();
            for g in &spec.group_by {
                if !columns.contains(&g.field) {
                    columns.push(g.field.clone());
                }
            }
            for a in &spec.aggregates {
                if !columns.contains(&a.output_key) {
                    columns.push(a.output_key.clone());
                }
            }

            let mut out_rows: Vec<ReportResultRow> =
                if !spec.group_by.is_empty() || !spec.aggregates.is_empty() {
                    let mut groups: BTreeMap<Vec<String>, Vec<&BTreeMap<String, ReportCellValue>>> =
                        BTreeMap::new();
                    for r in &rows {
                        let key: Vec<String> = spec
                            .group_by
                            .iter()
                            .map(|g| cell_sort_key(r.get(&g.field)))
                            .collect();
                        groups.entry(key).or_default().push(r);
                    }
                    let mut grouped = Vec::with_capacity(groups.len());
                    for items in groups.into_values() {
                        let Some(first) = items.first() else {
                            continue;
                        };
                        let mut cells = BTreeMap::new();
                        for g in &spec.group_by {
                            cells.insert(
                                g.field.clone(),
                                first
                                    .get(&g.field)
                                    .cloned()
                                    .unwrap_or(ReportCellValue::Null),
                            );
                        }
                        for agg in &spec.aggregates {
                            let val = compute_dsl_aggregate(agg, &items)?;
                            cells.insert(agg.output_key.clone(), val);
                        }
                        grouped.push(ReportResultRow { cells });
                    }
                    grouped
                } else {
                    rows.into_iter()
                        .map(|cells| ReportResultRow { cells })
                        .collect()
                };

            let limit = usize::try_from(spec.max_rows.max(1)).unwrap_or(500);
            out_rows.truncate(limit);

            Ok(ReportResultSet {
                report_key: spec.query_key.clone(),
                columns,
                rows: out_rows,
                totals: BTreeMap::new(),
            })
        })
    }
}

fn json_to_report_cell(v: &serde_json::Value) -> ReportCellValue {
    match v {
        serde_json::Value::Null => ReportCellValue::Null,
        serde_json::Value::Bool(b) => ReportCellValue::Bool(*b),
        serde_json::Value::Number(n) => n.as_i64().map_or_else(
            || ReportCellValue::Text(n.to_string()),
            ReportCellValue::Int,
        ),
        serde_json::Value::String(s) => ReportCellValue::Text(s.clone()),
        other => ReportCellValue::Text(other.to_string()),
    }
}

fn cell_sort_key(cell: Option<&ReportCellValue>) -> String {
    match cell {
        Some(ReportCellValue::Text(s)) => s.clone(),
        Some(ReportCellValue::Int(i)) => i.to_string(),
        Some(ReportCellValue::Bool(b)) => b.to_string(),
        Some(ReportCellValue::Date(d)) => d.to_string(),
        Some(ReportCellValue::Money(m)) => m.minor.to_string(),
        Some(ReportCellValue::Qty(q)) => q.raw().to_string(),
        Some(ReportCellValue::Null) | None => String::new(),
    }
}

fn cell_as_i128(cell: Option<&ReportCellValue>) -> Option<i128> {
    match cell {
        Some(ReportCellValue::Int(i)) => Some(i128::from(*i)),
        Some(ReportCellValue::Money(m)) => Some(i128::from(m.minor)),
        Some(ReportCellValue::Qty(q)) => Some(i128::from(q.raw())),
        _ => None,
    }
}

fn resolve_filter_value(
    fv: &erp_sdk_metadata::FilterValue,
    params: &BTreeMap<String, serde_json::Value>,
) -> ReportCellValue {
    match fv {
        erp_sdk_metadata::FilterValue::Text(s) => ReportCellValue::Text(s.clone()),
        erp_sdk_metadata::FilterValue::Int64(i) => ReportCellValue::Int(*i),
        erp_sdk_metadata::FilterValue::Bool(b) => ReportCellValue::Bool(*b),
        erp_sdk_metadata::FilterValue::Date(d) => ReportCellValue::Date(*d),
        erp_sdk_metadata::FilterValue::Param(name) => params
            .get(name)
            .map_or(ReportCellValue::Null, json_to_report_cell),
        erp_sdk_metadata::FilterValue::Null => ReportCellValue::Null,
    }
}

fn eval_dsl_filter(
    expr: &erp_sdk_metadata::FilterExpr,
    row: &BTreeMap<String, ReportCellValue>,
    params: &BTreeMap<String, serde_json::Value>,
) -> bool {
    use erp_sdk_metadata::{CompareOp, FilterExpr};
    match expr {
        FilterExpr::And { items } => items.iter().all(|i| eval_dsl_filter(i, row, params)),
        FilterExpr::Or { items } => items.iter().any(|i| eval_dsl_filter(i, row, params)),
        FilterExpr::Not { item } => !eval_dsl_filter(item, row, params),
        FilterExpr::Compare { field, cmp, values } => {
            let lhs = row.get(&field.field).unwrap_or(&ReportCellValue::Null);
            match cmp {
                CompareOp::IsNull => matches!(lhs, ReportCellValue::Null),
                CompareOp::IsNotNull => !matches!(lhs, ReportCellValue::Null),
                CompareOp::Eq => values
                    .first()
                    .is_some_and(|v| lhs == &resolve_filter_value(v, params)),
                CompareOp::Ne => values
                    .first()
                    .is_some_and(|v| lhs != &resolve_filter_value(v, params)),
                CompareOp::In => values
                    .iter()
                    .any(|v| lhs == &resolve_filter_value(v, params)),
                CompareOp::Contains => values.first().is_some_and(|v| {
                    let rhs = resolve_filter_value(v, params);
                    cell_sort_key(Some(lhs))
                        .to_lowercase()
                        .contains(&cell_sort_key(Some(&rhs)).to_lowercase())
                }),
                CompareOp::Lt | CompareOp::Lte | CompareOp::Gt | CompareOp::Gte => {
                    let Some(v) = values.first() else {
                        return false;
                    };
                    let rhs = resolve_filter_value(v, params);
                    let ord = match (cell_as_i128(Some(lhs)), cell_as_i128(Some(&rhs))) {
                        (Some(a), Some(b)) => a.cmp(&b),
                        _ => cell_sort_key(Some(lhs)).cmp(&cell_sort_key(Some(&rhs))),
                    };
                    match cmp {
                        CompareOp::Lt => ord.is_lt(),
                        CompareOp::Lte => ord.is_le(),
                        CompareOp::Gt => ord.is_gt(),
                        CompareOp::Gte => ord.is_ge(),
                        _ => false,
                    }
                }
            }
        }
    }
}

fn compute_dsl_aggregate(
    agg: &erp_sdk_metadata::AggregateSpec,
    rows: &[&BTreeMap<String, ReportCellValue>],
) -> Result<ReportCellValue, ProblemDetails> {
    use erp_sdk_metadata::QueryAggregateOp;
    match agg.op {
        QueryAggregateOp::Count => {
            let cnt = i64::try_from(rows.len()).map_err(|_| {
                ProblemDetails::from_code("aifina.reporting.overflow", "count overflow")
            })?;
            Ok(ReportCellValue::Int(cnt))
        }
        QueryAggregateOp::Sum => {
            let mut sum: i128 = 0;
            for r in rows {
                if let Some(v) = cell_as_i128(r.get(&agg.field.field)) {
                    sum = sum.checked_add(v).ok_or_else(|| {
                        ProblemDetails::from_code("aifina.reporting.overflow", "sum overflow")
                    })?;
                }
            }
            let out = i64::try_from(sum).map_err(|_| {
                ProblemDetails::from_code("aifina.reporting.overflow", "sum exceeds i64")
            })?;
            Ok(ReportCellValue::Int(out))
        }
        QueryAggregateOp::Min => {
            let mut min: Option<i128> = None;
            for r in rows {
                if let Some(v) = cell_as_i128(r.get(&agg.field.field)) {
                    min = Some(min.map_or(v, |m| m.min(v)));
                }
            }
            match min {
                Some(v) => Ok(ReportCellValue::Int(i64::try_from(v).map_err(|_| {
                    ProblemDetails::from_code("aifina.reporting.overflow", "min exceeds i64")
                })?)),
                None => Ok(ReportCellValue::Null),
            }
        }
        QueryAggregateOp::Max => {
            let mut max: Option<i128> = None;
            for r in rows {
                if let Some(v) = cell_as_i128(r.get(&agg.field.field)) {
                    max = Some(max.map_or(v, |m| m.max(v)));
                }
            }
            match max {
                Some(v) => Ok(ReportCellValue::Int(i64::try_from(v).map_err(|_| {
                    ProblemDetails::from_code("aifina.reporting.overflow", "max exceeds i64")
                })?)),
                None => Ok(ReportCellValue::Null),
            }
        }
    }
}

/// In-memory printable document renderer verifying document presence and emitting SHA-256 receipts.
#[derive(Default)]
pub struct InMemoryPrintRenderer {
    documents: Option<std::sync::Arc<InMemoryDocumentStore>>,
    rendered: RwLock<Vec<PrintRenderReceipt>>,
}

impl InMemoryPrintRenderer {
    /// Connects this renderer to `documents` so missing/cross-org documents fail with 404.
    #[must_use]
    pub fn with_documents(documents: std::sync::Arc<InMemoryDocumentStore>) -> Self {
        Self {
            documents: Some(documents),
            rendered: RwLock::new(Vec::new()),
        }
    }

    /// Returns all print receipts emitted so far.
    #[must_use]
    pub fn rendered(&self) -> Vec<PrintRenderReceipt> {
        self.rendered.read().map(|g| g.clone()).unwrap_or_default()
    }
}

impl PrintFormPort for InMemoryPrintRenderer {
    fn render_document<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: PrintRenderRequest,
    ) -> BoxFuture<'a, Result<PrintRenderReceipt, ProblemDetails>> {
        Box::pin(async move {
            let doc_summary = if let Some(docs) = &self.documents {
                let doc = docs
                    .get_document(ctx, &request.document_id)
                    .await?
                    .ok_or_else(|| {
                        ProblemDetails::from_code(
                            "aifina.document.not_found",
                            format!("document `{}` not found for printing", request.document_id),
                        )
                        .with_status(404)
                    })?;
                format!("{}|{}|{}", doc.number, doc.doc_kind, doc.total.minor)
            } else {
                request.document_id.to_string()
            };
            let payload = format!(
                "{}|{}|{}|{:?}",
                ctx.org_id, request.template_key, doc_summary, request.format
            );
            let digest = hex::encode(Sha256::digest(payload.as_bytes()));
            let receipt = PrintRenderReceipt {
                artifact_ref: format!("print://{}/{}", request.template_key, request.document_id),
                format: request.format,
                sha256_hex: digest,
                size_bytes: u64::try_from(payload.len()).unwrap_or(0),
            };
            self.rendered
                .write()
                .map_err(|_| lock_err())?
                .push(receipt.clone());
            Ok(receipt)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestActorBuilder;

    #[test]
    fn version_overflow_leaves_draft_intact() -> Result<(), Box<dyn std::error::Error>> {
        let (ctx, _) = TestActorBuilder::owner().build_pair();
        let mut store = DocStoreInner::default();
        let mut draft = DocumentDraft {
            id: None,
            expected_version: None,
            doc_kind: "comp.test_doc".to_owned(),
            economic_date: BusinessDate::new(2026, 3, 1)?,
            party_id: None,
            currency: CurrencyCode::USD,
            total: Money::new(100, CurrencyCode::USD)?,
            required_capability: None,
            header: serde_json::json!({}),
            lines: vec![],
        };
        let mut original = store.save_draft(&ctx, draft.clone())?;
        original.version = u32::MAX;
        let key = (ctx.org_id.to_string(), original.id.to_string());
        store.docs.insert(key.clone(), original.clone());

        draft.id = Some(original.id.clone());
        draft.expected_version = Some(u32::MAX);
        draft.header = serde_json::json!({"changed": true});
        assert!(store.save_draft(&ctx, draft).is_err());
        assert_eq!(store.docs.get(&key), Some(&original));

        let transition = DocumentStatusTransition::new(
            original.id.clone(),
            original.status,
            original.version,
            DocumentStatus::Validated,
        );
        assert!(store.transition_status(&ctx, transition).is_err());
        assert_eq!(store.docs.get(&key), Some(&original));
        Ok(())
    }
}
