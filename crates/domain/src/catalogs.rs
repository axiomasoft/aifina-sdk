//! Master-data directory and catalog read/write ports (orgs, parties, stock, CoA, rates, custom).

use std::collections::BTreeMap;

use erp_sdk_core::{
    BusinessDate, CurrencyCode, Money, OrgId, PageRequest, PageResponse, PartyId, ProblemDetails,
    QtyMicro, RationalRate, TenantCtx,
};
use erp_sdk_ports::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{AccountId, CatalogEntryId, ContractId, ItemSkuId, WarehouseId};

/// Bank account record attached to an organization profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgBankAccount {
    /// Bank account identifier.
    pub account_id: String,
    /// Bank legal/display name.
    pub bank_name: String,
    /// Bank routing / clearing code.
    pub bank_code: String,
    /// Account number string.
    pub account_number: String,
    /// Account currency.
    pub currency: CurrencyCode,
    /// Whether this account is the default settlement account.
    #[serde(default)]
    pub is_default: bool,
}

/// Authorized signatory attached to an organization profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgSigner {
    /// Role title (e.g. `"director"`, `"chief_accountant"`).
    pub role_title: String,
    /// Signatory display name.
    pub full_name: String,
    /// Active flag.
    #[serde(default = "default_true_bool")]
    pub active: bool,
}

const fn default_true_bool() -> bool {
    true
}

/// Organization entity record inside a tenant hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgRecord {
    /// Organization identifier.
    pub org_id: OrgId,
    /// Legal or display name.
    pub name: String,
    /// Functional reporting currency.
    pub base_currency: CurrencyCode,
    /// Optional parent organization in a holding hierarchy.
    pub parent_org_id: Option<OrgId>,
    /// Whether the organization accepts new postings.
    pub active: bool,
    /// Optional jurisdiction-neutral tax identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_code: Option<String>,
    /// Optional registered legal address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legal_address: Option<String>,
    /// Optional active tax regime code (e.g. `"standard_vat"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_regime_code: Option<String>,
    /// Accounting policy key-value configuration (zero floats).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accounting_policy: BTreeMap<String, Value>,
    /// Bank accounts owned by the organization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bank_accounts: Vec<OrgBankAccount>,
    /// Authorized signatories for print forms and statutory filings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signers: Vec<OrgSigner>,
    /// Monotonic optimistic revision number.
    #[serde(default)]
    pub version: u64,
    /// `true` when this organization belongs to an isolated demo sandbox.
    #[serde(default)]
    pub is_demo: bool,
}

/// Business direction / cost-center / segment record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectionRecord {
    /// Direction code or ULID string.
    pub direction_id: String,
    /// Human-readable title.
    pub title: String,
    /// Active flag.
    pub active: bool,
}

/// Read port over the host organization and direction directories.
pub trait OrgDirectoryPort: Send + Sync {
    /// Fetches an organization record scoped to `ctx.tenant_id`.
    fn get_org<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        org_id: &'a OrgId,
    ) -> BoxFuture<'a, Result<Option<OrgRecord>, ProblemDetails>>;

    /// Lists organizations accessible to `ctx`.
    fn list_orgs<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<OrgRecord>, ProblemDetails>>;

    /// Lists business directions for `ctx.org_id`.
    fn list_directions<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<DirectionRecord>, ProblemDetails>>;

    /// Creates or updates an organization profile scoped to `ctx.tenant_id`.
    fn upsert_org<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        org: OrgRecord,
    ) -> BoxFuture<'a, Result<OrgRecord, ProblemDetails>> {
        let _ = (ctx, org);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.org.write_unsupported",
                "this OrgDirectoryPort backend does not implement upsert_org",
            )
            .with_status(501))
        })
    }

    /// Creates or updates a business direction scoped to `ctx.org_id`.
    fn upsert_direction<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        direction: DirectionRecord,
    ) -> BoxFuture<'a, Result<DirectionRecord, ProblemDetails>> {
        let _ = (ctx, direction);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.org.write_unsupported",
                "this OrgDirectoryPort backend does not implement upsert_direction",
            )
            .with_status(501))
        })
    }
}

/// Counterparty legal classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartyKind {
    /// Legal entity / company.
    Organization,
    /// Natural person (display name MUST be masked in ledger lines).
    Person,
    /// Sole proprietor / individual entrepreneur.
    Entrepreneur,
}

/// Counterparty master-data record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyRecord {
    /// Counterparty identifier.
    pub party_id: PartyId,
    /// Legal classification.
    pub kind: PartyKind,
    /// Official name.
    pub name: String,
    /// Optional jurisdiction-neutral tax identifier.
    pub tax_code: Option<String>,
    /// Default settlement currency.
    pub default_currency: CurrencyCode,
    /// Active flag.
    pub active: bool,
}

impl PartyRecord {
    /// Returns a privacy-safe ledger surrogate name for natural persons.
    #[must_use]
    pub fn ledger_display_name(&self) -> String {
        match self.kind {
            PartyKind::Person => format!("Person #{}", self.party_id),
            PartyKind::Organization | PartyKind::Entrepreneur => self.name.clone(),
        }
    }
}

/// Master contract record linking an organization and a counterparty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContractRecord {
    /// Contract identifier.
    pub contract_id: ContractId,
    /// Counterparty identifier.
    pub party_id: PartyId,
    /// Contract number / code.
    pub number: String,
    /// Contract title.
    pub title: String,
    /// Settlement currency.
    pub currency: CurrencyCode,
    /// Effective start date.
    pub valid_from: BusinessDate,
    /// Optional credit limit.
    pub credit_limit: Option<Money>,
    /// Monotonic version number.
    pub version: u32,
}

/// Read port over counterparties and contracts.
pub trait PartyDirectoryPort: Send + Sync {
    /// Fetches a party by ID within `ctx.org_id`.
    fn get_party<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party_id: &'a PartyId,
    ) -> BoxFuture<'a, Result<Option<PartyRecord>, ProblemDetails>>;

    /// Searches counterparties by normalized text query.
    fn search_parties<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: &'a str,
        page: PageRequest,
    ) -> BoxFuture<'a, Result<PageResponse<PartyRecord>, ProblemDetails>>;

    /// Fetches a contract by ID within `ctx.org_id`.
    fn get_contract<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        contract_id: &'a ContractId,
    ) -> BoxFuture<'a, Result<Option<ContractRecord>, ProblemDetails>>;

    /// Lists contracts belonging to `party_id`.
    fn list_contracts<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party_id: &'a PartyId,
    ) -> BoxFuture<'a, Result<Vec<ContractRecord>, ProblemDetails>>;

    /// Creates or updates a counterparty inside `ctx.org_id`.
    fn upsert_party<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party: PartyRecord,
    ) -> BoxFuture<'a, Result<PartyRecord, ProblemDetails>> {
        let _ = (ctx, party);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.party.write_unsupported",
                "this PartyDirectoryPort backend does not implement upsert_party",
            )
            .with_status(501))
        })
    }

    /// Creates or updates a contract inside `ctx.org_id`.
    fn upsert_contract<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        contract: ContractRecord,
    ) -> BoxFuture<'a, Result<ContractRecord, ProblemDetails>> {
        let _ = (ctx, contract);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.party.write_unsupported",
                "this PartyDirectoryPort backend does not implement upsert_contract",
            )
            .with_status(501))
        })
    }

    /// Soft-archives a counterparty (`active = false`) inside `ctx.org_id`.
    fn archive_party<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        party_id: &'a PartyId,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        let _ = (ctx, party_id);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.party.write_unsupported",
                "this PartyDirectoryPort backend does not implement archive_party",
            )
            .with_status(501))
        })
    }
}

/// Inventory item / SKU master record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StockItemRecord {
    /// SKU identifier.
    pub item_id: ItemSkuId,
    /// Human-readable SKU code.
    pub sku: String,
    /// Item title.
    pub title: String,
    /// Base unit of measure (e.g. `"pcs"`, `"kg"`).
    pub uom: String,
    /// Whether this item tracks warehouse quantity balances.
    pub is_stocked: bool,
    /// Default accounting inventory account code (e.g. `"41.01"`).
    pub default_account_code: String,
}

/// Warehouse location master record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WarehouseRecord {
    /// Warehouse identifier.
    pub warehouse_id: WarehouseId,
    /// Short code.
    pub code: String,
    /// Display name.
    pub title: String,
    /// Active flag.
    pub active: bool,
}

/// Point-in-time inventory balance snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StockBalanceRow {
    /// Warehouse identifier.
    pub warehouse_id: WarehouseId,
    /// Item identifier.
    pub item_id: ItemSkuId,
    /// On-hand quantity (`10^-6`).
    pub qty: QtyMicro,
    /// Carrying cost in base currency.
    pub cost: Money,
}

/// Read port over items, warehouses, and stock balances.
pub trait StockCatalogPort: Send + Sync {
    /// Fetches an item by ID.
    fn get_item<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        item_id: &'a ItemSkuId,
    ) -> BoxFuture<'a, Result<Option<StockItemRecord>, ProblemDetails>>;

    /// Searches items by SKU or title.
    fn search_items<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: &'a str,
        page: PageRequest,
    ) -> BoxFuture<'a, Result<PageResponse<StockItemRecord>, ProblemDetails>>;

    /// Fetches a warehouse by ID.
    fn get_warehouse<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        warehouse_id: &'a WarehouseId,
    ) -> BoxFuture<'a, Result<Option<WarehouseRecord>, ProblemDetails>>;

    /// Lists warehouses in `ctx.org_id`.
    fn list_warehouses<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<WarehouseRecord>, ProblemDetails>>;

    /// Reads current warehouse balance for `(warehouse_id, item_id)` as of `as_of`.
    fn get_stock_balance<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        warehouse_id: &'a WarehouseId,
        item_id: &'a ItemSkuId,
        as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<StockBalanceRow, ProblemDetails>>;

    /// Creates or updates an inventory item inside `ctx.org_id`.
    fn upsert_item<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        item: StockItemRecord,
    ) -> BoxFuture<'a, Result<StockItemRecord, ProblemDetails>> {
        let _ = (ctx, item);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.stock.write_unsupported",
                "this StockCatalogPort backend does not implement upsert_item",
            )
            .with_status(501))
        })
    }

    /// Creates or updates a warehouse inside `ctx.org_id`.
    fn upsert_warehouse<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        warehouse: WarehouseRecord,
    ) -> BoxFuture<'a, Result<WarehouseRecord, ProblemDetails>> {
        let _ = (ctx, warehouse);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.stock.write_unsupported",
                "this StockCatalogPort backend does not implement upsert_warehouse",
            )
            .with_status(501))
        })
    }
}

/// Standard accounting balance-sheet classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    /// Asset account.
    Asset,
    /// Liability account.
    Liability,
    /// Equity account.
    Equity,
    /// Revenue account.
    Revenue,
    /// Expense account.
    Expense,
    /// Off-balance memorandum account.
    OffBalance,
}

/// Chart of accounts entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    /// Account identifier (`acc_...`).
    pub account_id: AccountId,
    /// Canonical dotted account code (e.g. `"41.01"`, `"60.01"`).
    pub code: String,
    /// Display title.
    pub title: String,
    /// Account kind.
    pub kind: AccountKind,
    /// Required analytical dimension keys (subconto).
    pub dimension_keys: Vec<String>,
    /// Allows direct postings (`false` for summary/group accounts).
    pub postable: bool,
}

/// Read port over the host chart of accounts.
pub trait AccountPlanPort: Send + Sync {
    /// Fetches an account by typed ID.
    fn get_account<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        account_id: &'a AccountId,
    ) -> BoxFuture<'a, Result<Option<AccountRecord>, ProblemDetails>>;

    /// Resolves an account by canonical code (e.g. `"41.01"`).
    fn find_by_code<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountRecord>, ProblemDetails>>;

    /// Lists all chart-of-accounts entries in `ctx.org_id`.
    fn list_accounts<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<AccountRecord>, ProblemDetails>>;

    /// Creates or updates a chart-of-accounts entry inside `ctx.org_id`.
    fn upsert_account<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        account: AccountRecord,
    ) -> BoxFuture<'a, Result<AccountRecord, ProblemDetails>> {
        let _ = (ctx, account);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.accounts.write_unsupported",
                "this AccountPlanPort backend does not implement upsert_account",
            )
            .with_status(501))
        })
    }
}

/// Exact rational currency exchange rate record (zero floats).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrencyRateRecord {
    /// Base currency.
    pub base_currency: CurrencyCode,
    /// Quote currency.
    pub quote_currency: CurrencyCode,
    /// Effective calendar date.
    pub effective_date: BusinessDate,
    /// Exact rational rate (`quote / base`).
    pub rate: RationalRate,
}

/// Read port over effective-dated FX exchange rates.
pub trait CurrencyRatePort: Send + Sync {
    /// Looks up the active exchange rate on or before `date`.
    fn get_rate_on<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        base: CurrencyCode,
        quote: CurrencyCode,
        date: BusinessDate,
    ) -> BoxFuture<'a, Result<Option<CurrencyRateRecord>, ProblemDetails>>;

    /// Records an effective-dated FX rate inside `ctx.org_id`.
    fn set_rate<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        rate: CurrencyRateRecord,
    ) -> BoxFuture<'a, Result<CurrencyRateRecord, ProblemDetails>> {
        let _ = (ctx, rate);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.currency_rates.write_unsupported",
                "this CurrencyRatePort backend does not implement set_rate",
            )
            .with_status(501))
        })
    }
}

/// Entry stored inside a module-defined custom catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    /// Entry identifier (`cat_...`).
    pub id: CatalogEntryId,
    /// Owning catalog metadata key (e.g. `"enterprise.project"`).
    pub catalog_key: String,
    /// Unique code within org and catalog.
    pub code: String,
    /// Display title.
    pub title: String,
    /// Optional parent folder ID for hierarchical catalogs.
    pub parent_id: Option<CatalogEntryId>,
    /// Optional owning entry ID for subordinate catalogs (`owner_catalog`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<CatalogEntryId>,
    /// Whether this entry is a folder/group.
    pub is_folder: bool,
    /// Validated attribute map.
    pub fields: BTreeMap<String, Value>,
    /// Active flag.
    pub active: bool,
}

/// Filter/pagination query over a custom catalog.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogQuery {
    /// Target catalog metadata key.
    pub catalog_key: String,
    /// Optional substring filter matching code or title.
    pub search: Option<String>,
    /// Optional parent folder filter.
    pub parent_id: Option<CatalogEntryId>,
    /// Optional owner entry filter for subordinate catalogs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<CatalogEntryId>,
    /// Include inactive/archived entries.
    pub include_inactive: bool,
    /// Pagination request.
    pub page: PageRequest,
}

/// Read/write port over module-defined custom catalogs (including hierarchy & owner queries).
pub trait CustomCatalogPort: Send + Sync {
    /// Fetches a single catalog entry.
    fn get_entry<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        id: &'a CatalogEntryId,
    ) -> BoxFuture<'a, Result<Option<CatalogEntry>, ProblemDetails>>;

    /// Creates or updates a catalog entry inside `ctx.org_id`.
    fn upsert_entry<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        entry: CatalogEntry,
    ) -> BoxFuture<'a, Result<CatalogEntry, ProblemDetails>>;

    /// Queries entries with deterministic pagination.
    fn query_entries<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: CatalogQuery,
    ) -> BoxFuture<'a, Result<PageResponse<CatalogEntry>, ProblemDetails>>;

    /// Lists direct children of `parent_id` (`None` returns root entries).
    fn children_of<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        parent_id: Option<&'a CatalogEntryId>,
    ) -> BoxFuture<'a, Result<Vec<CatalogEntry>, ProblemDetails>>;

    /// Returns ordered ancestor chain from root down to parent of `id`.
    fn ancestors_of<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        id: &'a CatalogEntryId,
    ) -> BoxFuture<'a, Result<Vec<CatalogEntry>, ProblemDetails>>;

    /// Lists subordinate catalog entries owned by `owner_id`.
    fn by_owner<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        catalog_key: &'a str,
        owner_id: &'a CatalogEntryId,
    ) -> BoxFuture<'a, Result<Vec<CatalogEntry>, ProblemDetails>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn person_party_masks_name_for_ledger_display() {
        let person = PartyRecord {
            party_id: PartyId::from_parts(1, 0, 7),
            kind: PartyKind::Person,
            name: "Alice Secret".to_owned(),
            tax_code: None,
            default_currency: CurrencyCode::EUR,
            active: true,
        };
        assert!(!person.ledger_display_name().contains("Alice"));

        let corp = PartyRecord {
            party_id: PartyId::from_parts(1, 0, 8),
            kind: PartyKind::Organization,
            name: "Northwind Supply LLC".to_owned(),
            tax_code: Some("123456".to_owned()),
            default_currency: CurrencyCode::EUR,
            active: true,
        };
        assert_eq!(corp.ledger_display_name(), "Northwind Supply LLC");
    }
}
