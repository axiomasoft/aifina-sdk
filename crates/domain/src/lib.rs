//! Typed domain IDs, DTOs, transactional unit-of-work (`DomainTx`), and 19 fail-closed
//! tenant-scoped ports for AiFina modules (`#![forbid(unsafe_code)]`, zero DB/PG/SQLite/Axum/Tokio).

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod accounting;
pub mod catalogs;
pub mod documents;
pub mod ecosystem;
pub mod extended;
pub mod ids;
pub mod operations;
mod optional;
pub use optional::OPTIONAL_DOMAIN_METHODS;
pub mod problem;

pub use ecosystem::{
    AssistantContextProviderPort, ConsolidationHook, DataImportSourcePort, EcosystemSearchItem,
    EliminationAdjustment, HitlApprovalPort, HitlApprovalReceipt, HitlApprovalRequest,
    InboundWebhookHandler, InboundWebhookReceipt, InboundWebhookRequest, McpToolSpec,
    OcrExtractionEvent, OpeningBalanceImportReceipt, OpeningBalanceLine, OpeningBalanceLoaderPort,
    OutboundWebhookMessage, OutboundWebhookPort, PartnerContext, PartnerContextPort, PiiVaultPort,
    PiiVaultToken, RealtimeIntentPort, SearchProviderPort, WormArchivePort, WormArchiveReceipt,
};

pub use accounting::{
    AccumulationBalanceQuery, AccumulationBalanceRow, AccumulationBalanceTurnoverRow,
    AccumulationRegisterPort, AccumulationTurnoverQuery, AccumulationTurnoverRow,
    InfoRegisterEntry, InfoRegisterPort, InfoRegisterQuery, JournalEntrySummary,
    JournalPostReceipt, JournalPostRequest, LedgerPostingPort, TrialBalanceRow,
};
pub use catalogs::{
    AccountKind, AccountPlanPort, AccountRecord, CatalogEntry, CatalogQuery, ContractRecord,
    CurrencyRatePort, CurrencyRateRecord, CustomCatalogPort, DirectionRecord, OrgBankAccount,
    OrgDirectoryPort, OrgRecord, OrgSigner, PartyDirectoryPort, PartyKind, PartyRecord,
    StockBalanceRow, StockCatalogPort, StockItemRecord, WarehouseRecord,
};
pub use documents::{
    DocumentDraft, DocumentLinkRecord, DocumentQuery, DocumentRecord, DocumentStatusTransition,
    DocumentStorePort,
};
pub use extended::{
    CalculationRegisterPort, CalculationRegisterRecord, DocumentDerivationLink,
    DocumentDerivationPort, DomainTx, DomainTxManagerPort, DomainTxReceipt, OutboxPublisherPort,
    PostingTransaction, SettingRecord, SettingsStorePort,
};
pub use operations::{
    AssetDirectoryPort, AssetRecord, BudgetLimitSnapshot, PaymentRequestDraft,
    PaymentRequestRecord, PrintFormPort, PrintRenderReceipt, PrintRenderRequest, ReportCellValue,
    ReportQueryPort, ReportQueryRequest, ReportResultRow, ReportResultSet, TaxCalculationPort,
    TaxLineInput, TaxLineResult, TaxRegimeSnapshot, TreasuryPort,
};
