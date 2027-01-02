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
pub use aifina_sdk_accounting::{
    AccountKindSpec, AccountPlanEntry, AssetDepreciationMethod, AssetDepreciationPeriodEntry,
    AssetScheduleInput, BalancedJournalDraft, ChartOfAccountsProfile, DimensionTuple,
    FxConversionResult, FxRevaluationEntry, JournalLineSpec, LeaseCashFlow, PeriodCloseContext,
    PeriodClosePipeline, PeriodCloseStep, PeriodCloseStepReport, PostingTemplate,
    build_reversal_legs, canonical_dimension_digest_hex, convert_currency, depreciate_period,
    present_value_act365, revalue_monetary_balance, validate_balanced_legs,
};
pub use aifina_sdk_documents::{
    DerivationRule, DerivedDocumentDraft, DocumentDerivationEngine, DocumentFlowGraph,
    DocumentHookPipeline, DocumentHookStage, DocumentLifecycleState, DocumentStageHook, FlowEdge,
    check_period_open,
};
pub use aifina_sdk_domain::{
    AccountKind, AccountPlanPort, AccountRecord, AccumulationBalanceQuery, AccumulationBalanceRow,
    AccumulationBalanceTurnoverRow, AccumulationRegisterPort, AccumulationTurnoverQuery,
    AccumulationTurnoverRow, AssetDirectoryPort, AssetRecord, AssistantContextProviderPort,
    BudgetLimitSnapshot, CalculationRegisterPort, CalculationRegisterRecord, CatalogEntry,
    CatalogQuery, ConsolidationHook, ContractRecord, CurrencyRatePort, CurrencyRateRecord,
    CustomCatalogPort, DataImportSourcePort, DirectionRecord, DocumentDerivationLink,
    DocumentDerivationPort, DocumentDraft, DocumentLinkRecord, DocumentQuery, DocumentRecord,
    DocumentStatusTransition, DocumentStorePort, DomainTx, DomainTxManagerPort, DomainTxReceipt,
    EcosystemSearchItem, EliminationAdjustment, HitlApprovalPort, HitlApprovalReceipt,
    HitlApprovalRequest, InboundWebhookHandler, InboundWebhookReceipt, InboundWebhookRequest,
    InfoRegisterEntry, InfoRegisterPort, InfoRegisterQuery, JournalPostReceipt, JournalPostRequest,
    LedgerPostingPort, McpToolSpec, OcrExtractionEvent, OpeningBalanceImportReceipt,
    OpeningBalanceLine, OpeningBalanceLoaderPort, OrgDirectoryPort, OrgRecord,
    OutboundWebhookMessage, OutboundWebhookPort, OutboxPublisherPort, PartnerContext,
    PartnerContextPort, PartyDirectoryPort, PartyKind, PartyRecord, PaymentRequestDraft,
    PaymentRequestRecord, PiiVaultPort, PiiVaultToken, PostingTransaction, PrintFormPort,
    PrintRenderReceipt, PrintRenderRequest, RealtimeIntentPort, ReportCellValue, ReportQueryPort,
    ReportQueryRequest, ReportResultRow, ReportResultSet, SearchProviderPort, SettingRecord,
    SettingsStorePort, StockBalanceRow, StockCatalogPort, StockItemRecord, TaxCalculationPort,
    TaxLineInput, TaxLineResult, TaxRegimeSnapshot, TreasuryPort, TrialBalanceRow, WarehouseRecord,
    WormArchivePort, WormArchiveReceipt,
};
pub use aifina_sdk_forms::{
    BuiltDashboard, BuiltDocumentJournal, BuiltForm, BuiltListView, DashboardBuilder,
    DashboardWidgetSpec, DataGridBuilder, DocumentJournalBuilder, FieldBuilder, FormBuilder,
    ListViewBuilder, LookupPickerSpec, PrintOutputFormat, PrintTemplateBuilder, PrintTemplateSpec,
    ReportAggregate, ReportDefinitionBuilder, ReportSpec, SectionBuilder, TabularSectionBuilder,
    ToolbarBuilder, UiFieldKind, UiRuleExpr,
};
pub use aifina_sdk_inventory::{
    CostingAllocation, CostingStrategy, FifoCostingStrategy, LifoCostingStrategy,
    SpecificLotCostingStrategy, StockLot, StockReservation, StocktakeLineVariance, TrackingUnit,
    WeightedAverageCostingStrategy, compute_stocktake_variances, enforce_stocktake_sod,
};
pub use aifina_sdk_metadata::{
    AccumulationKind, AccumulationRegisterBuilder, AccumulationRegisterSpec, BalanceGuardMode,
    CalculationRegisterBuilder, CalculationRegisterSpec, CatalogBuilder, CatalogHierarchyMode,
    CatalogSpec, DeleteBehavior, DocumentBuilder, DocumentMovementsSpec, DocumentSpec,
    FieldPermissionSpec, InfoRegisterBuilder, InfoRegisterSpec, MetadataBundle, MetadataDiff,
    MetadataExtensionPatch, MetadataRegistry, ModuleLinkSpec, NumberCollisionPolicy,
    NumberResetScope, ObjectOperation, ObjectPermissionSpec, QueryDslSpec, ReferenceSpec,
    SchemaEvolutionPlan, TabularSectionBuilder as MetadataTabularBuilder, apply_extension_patches,
    diff_bundles, field_bool, field_date, field_enum, field_int, field_money, field_qty, field_ref,
    field_text, plan_evolution,
};
pub use aifina_sdk_reporting::{
    ConditionalFormatRule, DrilldownPayload, DrilldownScope, DrilldownUri, PrintTemplateContract,
    ReportSchema, WhatIfOverlay,
};
pub use aifina_sdk_tax_core::{
    AmendedPeriodDelta, DefaultTaxCalculator, TaxCalculator, TaxPackHook, TaxQuote, TaxRateBracket,
    TaxRegimeDefinition, TaxRegisterEntry, aggregate_document_taxes, compute_amendment_delta,
    compute_tax_amount,
};
pub use aifina_sdk_treasury::{
    BddsBudgetGuard, BddsGuardPolicy, BoundedSubsetSumMatcher, BudgetLimitPolicy,
    BudgetOverrunPolicy, BudgetReservationOutcome, CalendarDeferralDecision,
    CategorizationRuleEngine, DefaultBudgetLimitPolicy, DefaultCategorizationEngine,
    ReconciliationMatcher, StatementCategory, StatementRuleFacts, compute_calendar_deferral,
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
