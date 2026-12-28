//! Canonical typed identifiers for AiFina modules (re-exports Layer 1 IDs + accounting IDs).

pub use erp_sdk_core::{
    ActorId, CommandReceiptId, CustomRecordId, DecisionRefId, DeviceId, DocumentId, EventId,
    ExtensionId, LeaseId, OrgId, PartyId, PaymentId, PrefixedUlid, SessionId, StockId, TenantId,
    UlidError, define_typed_id,
};

define_typed_id!(
    /// General-ledger account identifier (`acc_...`).
    AccountId,
    "acc"
);
define_typed_id!(
    /// Fixed/intangible asset identifier (`ast_...`).
    AssetId,
    "ast"
);
define_typed_id!(
    /// Journal entry identifier (`jrn_...`).
    JournalEntryId,
    "jrn"
);
define_typed_id!(
    /// Tax rule/declaration identifier (`tax_...`).
    TaxId,
    "tax"
);
define_typed_id!(
    /// Enterprise sales order identifier (`ord_...`).
    SalesOrderId,
    "ord"
);
define_typed_id!(
    /// Workflow stage identifier (`csg_...`).
    StageId,
    "csg"
);
define_typed_id!(
    /// Inventory SKU identifier (`sku_...`).
    ItemSkuId,
    "sku"
);
