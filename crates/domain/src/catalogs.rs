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
