//! Convenient prelude re-exporting the most commonly used `aifina-sdk` items.

pub use crate::builder::{AifinaModuleArtifacts, AifinaModuleBuilder, BuiltAifinaModule};
pub use crate::contracts::{
    AifinaBillingFacade, AifinaFederationFacade, AifinaNotificationFacade, AifinaQuotaFacade,
    AifinaStorageFacade, AifinaWebhookFacade,
};
pub use crate::di::{AifinaRuntimeConfig, ExtensionPoint};
pub use crate::host::{AifinaHost, AifinaHostBuilder, AifinaMetadataSnapshot};
pub use crate::ids::*;
pub use crate::taxonomy::{
    AifinaEntitlementSlot, AifinaNavGroup, AifinaPersona, AifinaSlot, aifina_problem,
};
pub use aifina_sdk_domain::{
    AccountKind, AccountPlanPort, AccountRecord, AccumulationBalanceQuery, AccumulationBalanceRow,
    AccumulationRegisterPort, AccumulationTurnoverQuery, AccumulationTurnoverRow,
    AssetDirectoryPort, AssetRecord, BudgetLimitSnapshot, CatalogEntry, CatalogQuery,
    ContractRecord, CurrencyRatePort, CurrencyRateRecord, CustomCatalogPort, DirectionRecord,
    DocumentDraft, DocumentLinkRecord, DocumentQuery, DocumentRecord, DocumentStorePort,
    InfoRegisterEntry, InfoRegisterPort, InfoRegisterQuery, JournalPostReceipt, JournalPostRequest,
    LedgerPostingPort, OrgDirectoryPort, OrgRecord, PartyDirectoryPort, PartyKind, PartyRecord,
    PaymentRequestDraft, PaymentRequestRecord, PrintFormPort, PrintRenderReceipt,
    PrintRenderRequest, ReportCellValue, ReportQueryPort, ReportQueryRequest, ReportResultRow,
    ReportResultSet, StockBalanceRow, StockCatalogPort, StockItemRecord, TaxCalculationPort,
    TaxLineInput, TaxLineResult, TaxRegimeSnapshot, TreasuryPort, TrialBalanceRow, WarehouseRecord,
};
pub use aifina_sdk_forms::{
    BuiltForm, DataGridBuilder, FieldBuilder, FormBuilder, PrintOutputFormat, PrintTemplateBuilder,
    PrintTemplateSpec, ReportAggregate, ReportDefinitionBuilder, ReportSpec, SectionBuilder,
    TabularSectionBuilder, ToolbarBuilder, UiFieldKind,
};
pub use aifina_sdk_metadata::{
    AccumulationKind, AccumulationRegisterBuilder, AccumulationRegisterSpec, BalanceGuardMode,
    CalculationRegisterBuilder, CalculationRegisterSpec, CatalogBuilder, CatalogSpec,
    DocumentBuilder, DocumentSpec, InfoRegisterBuilder, InfoRegisterSpec, MetadataBundle,
    MetadataRegistry, ModuleLinkSpec, NumberResetScope,
    TabularSectionBuilder as MetadataTabularBuilder, field_bool, field_date, field_enum, field_int,
    field_money, field_qty, field_ref, field_text,
};
pub use aifina_sdk_workflow::{
    AccumulationDelta, ApprovalGraph, ApprovalInstance, ApprovalNode, DocumentLifecycleEngine,
    DocumentLinkWrite, DocumentPostingHook, DocumentStatus, EscalationEvent, InfoRegisterWrite,
    JobExecutionReceipt, JobSchedule, LedgerLeg, OptionalCapabilityGuard, PeriodCloseHook,
    PostedDocumentReceipt, PostingCommitPlan, PostingContext, PostingSide, RegisterSign,
    ScheduledJobHandler, ScheduledJobSpec, StepState, TransitionOutcome, VersionedRecord,
};
pub use erp_sdk_authz::{CapabilitySet, PolicySnapshotProvider, ScopeGuard, ScopePolicySnapshot};
pub use erp_sdk_core::{
    AccessRequirement, ActorKind, BusinessDate, CurrencyCode, CursorToken, EventEnvelope,
    EventKind, EventMetadata, FencingToken, ModuleEpochRecord, ModuleEpochStatus, ModuleId,
    ModuleLifecycleState, ModuleManifest, Money, OutcomeState, PageInfo, PageRequest, PageResponse,
    ProblemDetails, QtyMicro, RationalRate, RoundingMode, TenantCtx, TrustTier,
};
pub use erp_sdk_ports::{
    AbilitySensitivity, AbilityWriteTier, BoxFuture, Command, CommandHandler, DomainEvent,
    ErpModule, EventBus, EventPublisher, EventSubscriber, IntegrationEvent, Query, QueryHandler,
    SearchHit, SearchQuery, SearchSourcePort, TypedCommandBusExt, TypedSemanticQueryExt,
};
