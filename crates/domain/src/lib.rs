//! Typed 1C-grade domain IDs, DTOs, and fail-closed tenant-scoped ports for AiFina modules
//! (`#![forbid(unsafe_code)]`, zero DB/PG/SQLite/Axum/Tokio dependencies).

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod accounting;
pub mod catalogs;
pub mod documents;
pub mod ids;
pub mod operations;

pub use accounting::{
    AccumulationBalanceQuery, AccumulationBalanceRow, AccumulationRegisterPort,
    AccumulationTurnoverQuery, AccumulationTurnoverRow, InfoRegisterEntry, InfoRegisterPort,
    InfoRegisterQuery, JournalPostReceipt, JournalPostRequest, LedgerPostingPort, TrialBalanceRow,
};
pub use catalogs::{
    AccountKind, AccountPlanPort, AccountRecord, CatalogEntry, CatalogQuery, ContractRecord,
    CurrencyRatePort, CurrencyRateRecord, CustomCatalogPort, DirectionRecord, OrgDirectoryPort,
    OrgRecord, PartyDirectoryPort, PartyKind, PartyRecord, StockBalanceRow, StockCatalogPort,
    StockItemRecord, WarehouseRecord,
};
pub use documents::{
    DocumentDraft, DocumentLinkRecord, DocumentQuery, DocumentRecord, DocumentStorePort,
};
pub use operations::{
    AssetDirectoryPort, AssetRecord, BudgetLimitSnapshot, PaymentRequestDraft,
    PaymentRequestRecord, PrintFormPort, PrintRenderReceipt, PrintRenderRequest, ReportCellValue,
    ReportQueryPort, ReportQueryRequest, ReportResultRow, ReportResultSet, TaxCalculationPort,
    TaxLineInput, TaxLineResult, TaxRegimeSnapshot, TreasuryPort,
};
