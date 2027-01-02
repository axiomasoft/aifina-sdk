//! High-level AiFina host wrapper configuring built-in slots, nav groups, middlewares,
//! ERP metadata/workflow registries, and typed DI facades for all domain & bridge ports.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use aifina_sdk_domain::{
    AccountPlanPort, AccumulationRegisterPort, AssetDirectoryPort, CalculationRegisterPort,
    CurrencyRatePort, CustomCatalogPort, DocumentDerivationPort, DocumentStorePort,
    DomainTxManagerPort, InfoRegisterPort, LedgerPostingPort, OrgDirectoryPort,
    OutboxPublisherPort, PartyDirectoryPort, PrintFormPort, ReportQueryPort, SettingsStorePort,
    StockCatalogPort, TaxCalculationPort, TreasuryPort,
};
use aifina_sdk_forms::{BuiltDashboard, BuiltDocumentJournal, BuiltForm, BuiltListView};
use aifina_sdk_metadata::{
    MetadataBundle, MetadataExtensionPatch, MetadataRegistry, PrintTemplateSpec, ReportSpec,
    apply_extension_patches,
};
use aifina_sdk_workflow::{
    ApprovalGraph, DocumentLifecycleEngine, DocumentPostingHook, PeriodCloseHook,
    ScheduledJobHandler, ScheduledJobSpec,
};
use erp_sdk_authz::{ModularAbilityRegistry, PolicySnapshotProvider};
use erp_sdk_core::{ModuleId, ModuleLifecycleState, ProblemDetails};
use erp_sdk_ports::{
    BillingPort, CommandBus, ErpModule, FederationBridgePort, FileCustodyPort,
    IdempotencyStorePort, InboxPort, NotificationPort, OutboxPort, QuotaMeteringPort,
    SemanticQuery, WebhookIngressPort,
};
use erp_sdk_runtime::{
    AuthzScopeMiddleware, BoundaryValidationMiddleware, DeliveryMode, IdempotencyMiddleware,
    ModularCommandBus, ModularEventBus, ModularQueryBus, ModuleHealthEntry, ModuleHost,
    QueryAuthzMiddleware, QueryLimitGuardMiddleware, RuntimeConfig, ServiceContainer,
    TracingCommandMiddleware, UiExtensionRegistry,
};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::builder::{AifinaModuleArtifacts, BuiltAifinaModule};
use crate::contracts::{
    AifinaBillingFacade, AifinaFederationFacade, AifinaNotificationFacade, AifinaQuotaFacade,
    AifinaStorageFacade, AifinaWebhookFacade,
};
use crate::di::AifinaRuntimeConfig;
use crate::taxonomy::{AifinaNavGroup, AifinaSlot};

/// Serializable snapshot of all metadata, extension patches, forms, lists, journals, dashboards,
/// reports, print templates, scheduled jobs, and approval routes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AifinaMetadataSnapshot {
    /// Deterministic RFC 8785 JCS SHA-256 digest of the merged metadata bundle.
    pub digest_sha256: String,
    /// Merged catalogs, documents, registers, and module links (after patches).
    pub bundle: MetadataBundle,
    /// Applied additive metadata extension patches.
    #[serde(default)]
    pub metadata_patches: Vec<MetadataExtensionPatch>,
    /// Validated forms.
    pub forms: Vec<BuiltForm>,
    /// Validated dynamic list views.
    #[serde(default)]
    pub list_views: Vec<BuiltListView>,
    /// Validated multi-kind document journals.
    #[serde(default)]
    pub journals: Vec<BuiltDocumentJournal>,
    /// Validated dashboards.
    #[serde(default)]
    pub dashboards: Vec<BuiltDashboard>,
    /// Declarative print form templates.
    pub print_templates: Vec<PrintTemplateSpec>,
    /// Declarative analytical reports.
    pub reports: Vec<ReportSpec>,
    /// Registered scheduled/manual background job specs.
    pub scheduled_jobs: Vec<ScheduledJobSpec>,
    /// Registered approval route graphs keyed by document kind.
    pub approval_routes: BTreeMap<String, ApprovalGraph>,
}

struct HostExtensionsState {
    base_metadata: MetadataRegistry,
    metadata: MetadataRegistry,
    metadata_patches: Vec<MetadataExtensionPatch>,
    digest_sha256: String,
    forms: Vec<BuiltForm>,
    form_patches: BTreeMap<String, Vec<serde_json::Value>>,
    list_views: Vec<BuiltListView>,
    journals: Vec<BuiltDocumentJournal>,
    dashboards: Vec<BuiltDashboard>,
    print_templates: Vec<PrintTemplateSpec>,
    reports: Vec<ReportSpec>,
    approval_routes: BTreeMap<String, ApprovalGraph>,
    posting_hooks: Vec<Arc<dyn DocumentPostingHook>>,
    scheduled_jobs: Vec<Arc<dyn ScheduledJobHandler>>,
    period_close_hooks: Vec<Arc<dyn PeriodCloseHook>>,
    mcp_tools: Vec<aifina_sdk_domain::McpToolSpec>,
    ecosystem_search_providers: Vec<Arc<dyn aifina_sdk_domain::SearchProviderPort>>,
    inbound_webhooks: Vec<Arc<dyn aifina_sdk_domain::InboundWebhookHandler>>,
    consolidation_hooks: Vec<Arc<dyn aifina_sdk_domain::ConsolidationHook>>,
    assistant_context_providers: Vec<Arc<dyn aifina_sdk_domain::AssistantContextProviderPort>>,
    data_import_sources: Vec<Arc<dyn aifina_sdk_domain::DataImportSourcePort>>,
}

impl Default for HostExtensionsState {
    fn default() -> Self {
        Self {
            base_metadata: MetadataRegistry::new(),
            metadata: MetadataRegistry::new(),
            metadata_patches: Vec::new(),
            digest_sha256: String::new(),
            forms: Vec::new(),
            form_patches: BTreeMap::new(),
            list_views: Vec::new(),
            journals: Vec::new(),
            dashboards: Vec::new(),
            print_templates: Vec::new(),
            reports: Vec::new(),
            approval_routes: BTreeMap::new(),
            posting_hooks: Vec::new(),
            scheduled_jobs: Vec::new(),
            period_close_hooks: Vec::new(),
            mcp_tools: Vec::new(),
            ecosystem_search_providers: Vec::new(),
            inbound_webhooks: Vec::new(),
            consolidation_hooks: Vec::new(),
            assistant_context_providers: Vec::new(),
            data_import_sources: Vec::new(),
        }
    }
}

/// Managed AiFina extension host wrapping [`ModuleHost`] with AiFina ERP-grade conventions.
pub struct AifinaHost {
    inner: ModuleHost,
    clock_fn: Arc<dyn Fn() -> i64 + Send + Sync>,
    extensions: RwLock<HostExtensionsState>,
}

/// Fluent builder constructing an [`AifinaHost`].
pub struct AifinaHostBuilder {
    sdk_version: Version,
    clock_fn: Arc<dyn Fn() -> i64 + Send + Sync>,
    config: RuntimeConfig,
    delivery_mode: DeliveryMode,
    policy_provider: Option<Arc<dyn PolicySnapshotProvider>>,
    idempotency_store: Option<Arc<dyn IdempotencyStorePort>>,
    outbox: Option<Arc<dyn OutboxPort>>,
    inbox: Option<Arc<dyn InboxPort>>,
    fallback_command_bus: Option<Arc<dyn CommandBus>>,
    fallback_query_bus: Option<Arc<dyn SemanticQuery>>,
    modules: Vec<Arc<dyn ErpModule>>,
    aifina_modules: Vec<Arc<BuiltAifinaModule>>,
    enable_default_middleware: bool,
    query_max_limit: u32,
}

impl Default for AifinaHostBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl AifinaHostBuilder {
    /// Creates a builder preconfigured for the current `erp-sdk` version (`0.2.0`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            sdk_version: erp_sdk_runtime::sdk_version(),
            clock_fn: Arc::new(|| 0),
            config: RuntimeConfig::default(),
            delivery_mode: DeliveryMode::StrictFailClosed,
            policy_provider: None,
            idempotency_store: None,
            outbox: None,
            inbox: None,
            fallback_command_bus: None,
            fallback_query_bus: None,
            modules: Vec::new(),
            aifina_modules: Vec::new(),
            enable_default_middleware: true,
            query_max_limit: erp_sdk_core::MAX_PAGE_LIMIT,
        }
    }

    /// Supplies UTC epoch milliseconds for document lifecycle events.
    #[must_use]
    pub fn with_clock(mut self, clock_fn: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.clock_fn = clock_fn;
        self
    }

    /// Sets the host SDK version checked against module `sdk_version_req`.
    #[must_use]
    pub fn with_sdk_version(mut self, version: Version) -> Self {
        self.sdk_version = version;
        self
    }

    /// Applies deployment/runtime configuration (feature flags, settings, DI overrides).
    #[must_use]
    pub fn with_runtime_config(mut self, config: AifinaRuntimeConfig) -> Self {
        self.config = config.into();
        self
    }

    /// Sets event bus delivery error policy.
    #[must_use]
    pub const fn with_event_delivery_mode(mut self, mode: DeliveryMode) -> Self {
        self.delivery_mode = mode;
        self
    }

    /// Supplies the authoritative fail-closed [`PolicySnapshotProvider`].
    #[must_use]
    pub fn with_policy_resolver(mut self, resolver: Arc<dyn PolicySnapshotProvider>) -> Self {
        self.policy_provider = Some(resolver);
        self
    }

    /// Supplies the command idempotency store used by `IdempotencyMiddleware`.
    #[must_use]
    pub fn with_idempotency_store(mut self, store: Arc<dyn IdempotencyStorePort>) -> Self {
        self.idempotency_store = Some(store);
        self
    }

    /// Supplies the transactional outbox receiving all `Integration` events.
    #[must_use]
    pub fn with_outbox(mut self, outbox: Arc<dyn OutboxPort>) -> Self {
        self.outbox = Some(outbox);
        self
    }

    /// Supplies the consumer inbox used for per-subscriber deduplication.
    #[must_use]
    pub fn with_inbox(mut self, inbox: Arc<dyn InboxPort>) -> Self {
        self.inbox = Some(inbox);
        self
    }

    /// Supplies a legacy/host fallback [`CommandBus`] for unregistered command keys.
    #[must_use]
    pub fn with_fallback_command_bus(mut self, bus: Arc<dyn CommandBus>) -> Self {
        self.fallback_command_bus = Some(bus);
        self
    }

    /// Supplies a legacy/host fallback [`SemanticQuery`] for unregistered view keys.
    #[must_use]
    pub fn with_fallback_query_bus(mut self, query: Arc<dyn SemanticQuery>) -> Self {
        self.fallback_query_bus = Some(query);
        self
    }

    /// Enables or disables automatic mounting of standard command/query middlewares.
    #[must_use]
    pub const fn with_default_middleware(mut self, enabled: bool) -> Self {
        self.enable_default_middleware = enabled;
        self
    }

    /// Adds a generic [`ErpModule`] to be validated, topologically sorted, and registered.
    #[must_use]
    pub fn with_module(mut self, module: Arc<dyn ErpModule>) -> Self {
        self.modules.push(module);
        self
    }

    /// Adds a full [`BuiltAifinaModule`] registering both runtime handlers and ERP artifacts.
    #[must_use]
    pub fn with_aifina_module(mut self, module: Arc<BuiltAifinaModule>) -> Self {
        self.aifina_modules.push(module);
        self
    }

    /// Builds the configured [`AifinaHost`].
    pub fn build(self) -> Result<AifinaHost, ProblemDetails> {
        let mut builder = ModuleHost::builder(self.sdk_version)
            .with_config(self.config)
            .with_event_delivery_mode(self.delivery_mode);
        for slot in AifinaSlot::builtin_declarations() {
            builder = builder.with_slot_declaration(slot);
        }
        let inner = builder.build()?;

        let ui = inner.ui_registry();
        for group in AifinaNavGroup::builtins() {
            ui.register_menu_group(None, group)?;
        }

        let cmd_bus = inner.command_bus();
        let qry_bus = inner.query_bus();
        let evt_bus = inner.event_bus();

        if let Some(fb) = self.fallback_command_bus {
            cmd_bus.set_fallback(fb)?;
        }
        if let Some(fb) = self.fallback_query_bus {
            qry_bus.set_fallback(fb)?;
        }
        if let Some(outbox) = self.outbox {
            evt_bus.set_outbox(outbox);
        }
        if let Some(inbox) = self.inbox {
            evt_bus.set_inbox(inbox);
        }

        if self.enable_default_middleware {
            cmd_bus.add_middleware(Arc::new(BoundaryValidationMiddleware));
            if let Some(policy) = &self.policy_provider {
                cmd_bus.add_middleware(Arc::new(AuthzScopeMiddleware::new(
                    Arc::clone(&cmd_bus),
                    inner.ability_registry(),
                    Arc::clone(policy),
                )));
                qry_bus.add_middleware(Arc::new(QueryAuthzMiddleware::new(
                    Arc::clone(&qry_bus),
                    inner.ability_registry(),
                    Arc::clone(policy),
                )));
            }
            if let Some(store) = self.idempotency_store {
                cmd_bus.add_middleware(Arc::new(IdempotencyMiddleware::new(store)));
            }
            cmd_bus.add_middleware(Arc::new(TracingCommandMiddleware));
            qry_bus.add_middleware(Arc::new(QueryLimitGuardMiddleware::new(
                self.query_max_limit,
            )));
        }

        let mut all_modules = self.modules;
        let pending_artifacts: Vec<AifinaModuleArtifacts> = self
            .aifina_modules
            .iter()
            .map(|m| m.artifacts().clone())
            .collect();
        for m in self.aifina_modules {
            all_modules.push(m as Arc<dyn ErpModule>);
        }
        if !all_modules.is_empty() {
            inner.register_batch(all_modules)?;
        }

        let host = AifinaHost {
            inner,
            clock_fn: self.clock_fn,
            extensions: RwLock::new(HostExtensionsState::default()),
        };
        for artifacts in pending_artifacts {
            host.ingest_artifacts(artifacts)?;
        }
        Ok(host)
    }
}

impl AifinaHost {
    /// Returns a new [`AifinaHostBuilder`].
    #[must_use]
    pub fn builder() -> AifinaHostBuilder {
        AifinaHostBuilder::new()
    }

    fn validate_and_merge_artifacts(
        &self,
        artifacts: &AifinaModuleArtifacts,
    ) -> Result<
        (
            MetadataRegistry,
            MetadataRegistry,
            Vec<MetadataExtensionPatch>,
            String,
        ),
        ProblemDetails,
    > {
        let ext = self.extensions.read().map_err(|_| {
            ProblemDetails::from_code("aifina.infra.lock_poisoned", "extensions lock poisoned")
                .with_status(500)
        })?;
        let mut next_base = ext.base_metadata.clone();
        next_base.merge_and_validate(artifacts.metadata.clone())?;
        let mut next_patches = ext.metadata_patches.clone();
        next_patches.extend(artifacts.metadata_patches.clone());
        let patched_bundle = apply_extension_patches(next_base.bundle(), &next_patches)?;
        let digest = patched_bundle.validate()?;
        let mut next_effective = MetadataRegistry::new();
        next_effective.merge_and_validate(patched_bundle)?;
        Ok((next_base, next_effective, next_patches, digest))
    }

    fn ingest_artifacts(&self, artifacts: AifinaModuleArtifacts) -> Result<(), ProblemDetails> {
        let (next_base, next_effective, next_patches, digest) =
            self.validate_and_merge_artifacts(&artifacts)?;
        for (svc_key, impl_name) in &artifacts.service_overrides {
            self.inner
                .services()
                .select_override(svc_key.clone(), impl_name.clone())?;
        }
        let mut ext = self.extensions.write().map_err(|_| {
            ProblemDetails::from_code("aifina.infra.lock_poisoned", "extensions lock poisoned")
                .with_status(500)
        })?;
        ext.base_metadata = next_base;
        ext.metadata = next_effective;
        ext.metadata_patches = next_patches;
        ext.digest_sha256 = digest;
        ext.forms.extend(artifacts.forms);
        for (schema_id, nodes) in artifacts.form_patches {
            ext.form_patches.entry(schema_id).or_default().extend(nodes);
        }
        ext.list_views.extend(artifacts.list_views);
        ext.journals.extend(artifacts.journals);
        ext.dashboards.extend(artifacts.dashboards);
        ext.print_templates.extend(artifacts.print_templates);
        ext.reports.extend(artifacts.reports);
        ext.approval_routes.extend(artifacts.approval_routes);
        ext.posting_hooks.extend(artifacts.posting_hooks);
        ext.posting_hooks
            .sort_by(|a, b| (a.priority(), a.hook_id()).cmp(&(b.priority(), b.hook_id())));
        ext.scheduled_jobs.extend(artifacts.scheduled_jobs);
        ext.period_close_hooks.extend(artifacts.period_close_hooks);
        ext.period_close_hooks
            .sort_by(|a, b| (a.priority(), a.hook_id()).cmp(&(b.priority(), b.hook_id())));
        ext.mcp_tools.extend(artifacts.mcp_tools);
        ext.ecosystem_search_providers
            .extend(artifacts.ecosystem_search_providers);
        ext.inbound_webhooks.extend(artifacts.inbound_webhooks);
        ext.consolidation_hooks
            .extend(artifacts.consolidation_hooks);
        ext.assistant_context_providers
            .extend(artifacts.assistant_context_providers);
        ext.data_import_sources
            .extend(artifacts.data_import_sources);
        Ok(())
    }

    /// Registers one generic [`ErpModule`] dynamically.
    pub fn register_module(
        &self,
        module: Arc<dyn ErpModule>,
    ) -> Result<Vec<ModuleId>, ProblemDetails> {
        self.inner.register_batch(vec![module])
    }

    /// Registers a full [`BuiltAifinaModule`] dynamically (validates metadata/patches BEFORE
    /// mutating inner host buses so failed merges leave zero orphan handlers).
    pub fn register_aifina_module(
        &self,
        module: Arc<BuiltAifinaModule>,
    ) -> Result<Vec<ModuleId>, ProblemDetails> {
        let artifacts = module.artifacts().clone();
        let _ = self.validate_and_merge_artifacts(&artifacts)?;
        let ids = self
            .inner
            .register_batch(vec![module as Arc<dyn ErpModule>])?;
        self.ingest_artifacts(artifacts)?;
        Ok(ids)
    }

    /// Registers a batch of modules atomically in topological order.
    pub fn register_batch(
        &self,
        modules: Vec<Arc<dyn ErpModule>>,
    ) -> Result<Vec<ModuleId>, ProblemDetails> {
        self.inner.register_batch(modules)
    }

    /// Boots all registered modules in dependency order.
    pub async fn boot_all(&self) -> Result<(), ProblemDetails> {
        self.inner.boot_all().await
    }

    /// Marks all booted modules ready in dependency order.
    pub async fn ready_all(&self) -> Result<(), ProblemDetails> {
        self.inner.ready_all().await
    }

    /// Gracefully shuts down all running modules in reverse dependency order.
    pub async fn shutdown_all(&self) -> Result<(), ProblemDetails> {
        self.inner.shutdown_all().await
    }

    /// Uninstalls a stopped module when no active dependents remain.
    pub async fn uninstall(&self, module_id: &ModuleId) -> Result<(), ProblemDetails> {
        self.inner.uninstall(module_id).await
    }

    /// Returns a serializable snapshot of all registered ERP metadata, forms, reports, templates,
    /// scheduled jobs, and approval routes.
    #[must_use]
    pub fn metadata_snapshot(&self) -> AifinaMetadataSnapshot {
        self.extensions
            .read()
            .map(|ext| AifinaMetadataSnapshot {
                digest_sha256: ext.digest_sha256.clone(),
                bundle: ext.metadata.bundle().clone(),
                metadata_patches: ext.metadata_patches.clone(),
                forms: ext.forms.clone(),
                list_views: ext.list_views.clone(),
                journals: ext.journals.clone(),
                dashboards: ext.dashboards.clone(),
                print_templates: ext.print_templates.clone(),
                reports: ext.reports.clone(),
                scheduled_jobs: ext
                    .scheduled_jobs
                    .iter()
                    .map(|j| j.spec().clone())
                    .collect(),
                approval_routes: ext.approval_routes.clone(),
            })
            .unwrap_or_default()
    }

    /// Returns registered document posting hooks matching `doc_kind` in deterministic priority order.
    #[must_use]
    pub fn posting_hooks_for(&self, doc_kind: &str) -> Vec<Arc<dyn DocumentPostingHook>> {
        self.extensions
            .read()
            .map(|ext| {
                ext.posting_hooks
                    .iter()
                    .filter(|h| h.doc_kinds().iter().any(|k| k == doc_kind))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Looks up the registered acyclic [`ApprovalGraph`] for `doc_kind`.
    #[must_use]
    pub fn approval_route(&self, doc_kind: &str) -> Option<ApprovalGraph> {
        self.extensions
            .read()
            .ok()
            .and_then(|ext| ext.approval_routes.get(doc_kind).cloned())
    }

    /// Returns all registered scheduled background job handlers.
    #[must_use]
    pub fn scheduled_jobs(&self) -> Vec<Arc<dyn ScheduledJobHandler>> {
        self.extensions
            .read()
            .map(|ext| ext.scheduled_jobs.clone())
            .unwrap_or_default()
    }

    /// Returns all registered accounting period-close hooks in priority order.
    #[must_use]
    pub fn period_close_hooks(&self) -> Vec<Arc<dyn PeriodCloseHook>> {
        self.extensions
            .read()
            .map(|ext| ext.period_close_hooks.clone())
            .unwrap_or_default()
    }

    /// Constructs a [`DocumentLifecycleEngine`] wired to the host's DI domain ports and all
    /// registered posting hooks, approval routes and clock.
    pub fn lifecycle_engine(&self) -> Result<DocumentLifecycleEngine, ProblemDetails> {
        let di = self.inner.services();
        let mut engine = DocumentLifecycleEngine::new(
            di.resolve_required::<dyn DocumentStorePort>("domain.documents")?,
            di.resolve_required::<dyn DomainTxManagerPort>("domain.tx_manager")?,
        )
        .with_clock(Arc::clone(&self.clock_fn));
        if let Some(deriv) = di.resolve::<dyn DocumentDerivationPort>() {
            engine = engine.with_derivations(deriv);
        }
        if let Some(settings) = di.resolve::<dyn SettingsStorePort>() {
            engine = engine.with_settings(settings);
        }
        let ext = self.extensions.read().map_err(|_| {
            ProblemDetails::from_code("aifina.infra.lock_poisoned", "extensions lock poisoned")
                .with_status(500)
        })?;
        let mut numbering = BTreeMap::new();
        for doc in &ext.metadata.bundle().documents {
            if let Some(spec) = &doc.numbering {
                numbering.insert(doc.key.clone(), spec.clone());
            }
        }
        if !numbering.is_empty() {
            engine = engine.with_numbering(numbering);
        }
        if !ext.approval_routes.is_empty() {
            engine = engine.with_approval_routes(ext.approval_routes.clone());
        }
        for hook in &ext.posting_hooks {
            engine.register_hook(Arc::clone(hook))?;
        }
        Ok(engine)
    }

    /// Runtime compatibility version used for module registration.
    #[must_use]
    pub fn sdk_version(&self) -> &Version {
        self.inner.sdk_version()
    }

    /// Returns the underlying modular command bus.
    #[must_use]
    pub fn command_bus(&self) -> Arc<ModularCommandBus> {
        self.inner.command_bus()
    }

    /// Returns the underlying modular query bus.
    #[must_use]
    pub fn query_bus(&self) -> Arc<ModularQueryBus> {
        self.inner.query_bus()
    }

    /// Returns the underlying modular event bus.
    #[must_use]
    pub fn event_bus(&self) -> Arc<ModularEventBus> {
        self.inner.event_bus()
    }

    /// Returns the shared UI extension registry.
    #[must_use]
    pub fn ui_registry(&self) -> Arc<UiExtensionRegistry> {
        self.inner.ui_registry()
    }

    /// Returns the shared modular ability registry.
    #[must_use]
    pub fn ability_registry(&self) -> Arc<RwLock<ModularAbilityRegistry>> {
        self.inner.ability_registry()
    }

    /// Returns the DI service container.
    #[must_use]
    pub fn services(&self) -> Arc<ServiceContainer> {
        self.inner.services()
    }

    /// Returns the lifecycle state for `module_id`.
    #[must_use]
    pub fn module_state(&self, module_id: &ModuleId) -> Option<ModuleLifecycleState> {
        self.inner.module_state(module_id)
    }

    /// Returns health/lifecycle status for all managed modules.
    #[must_use]
    pub fn health_report(&self) -> Vec<ModuleHealthEntry> {
        self.inner.health_report()
    }

    // -------------------------------------------------------------------------
    // Typed Bridge Facade Accessors
    // -------------------------------------------------------------------------

    /// Resolves the typed billing facade from the DI container, if registered.
    #[must_use]
    pub fn billing(&self) -> Option<AifinaBillingFacade> {
        self.inner
            .services()
            .resolve::<dyn BillingPort>()
            .map(AifinaBillingFacade::new)
    }

    /// Resolves the typed quota facade from the DI container, if registered.
    #[must_use]
    pub fn quotas(&self) -> Option<AifinaQuotaFacade> {
        self.inner
            .services()
            .resolve::<dyn QuotaMeteringPort>()
            .map(AifinaQuotaFacade::new)
    }

    /// Resolves the typed notification facade from the DI container, if registered.
    #[must_use]
    pub fn notifications(&self) -> Option<AifinaNotificationFacade> {
        self.inner
            .services()
            .resolve::<dyn NotificationPort>()
            .map(AifinaNotificationFacade::new)
    }

    /// Resolves the typed storage custody facade from the DI container, if registered.
    #[must_use]
    pub fn storage(&self) -> Option<AifinaStorageFacade> {
        self.inner
            .services()
            .resolve::<dyn FileCustodyPort>()
            .map(AifinaStorageFacade::new)
    }

    /// Resolves the typed webhook ingress facade from the DI container, if registered.
    #[must_use]
    pub fn webhooks(&self) -> Option<AifinaWebhookFacade> {
        self.inner
            .services()
            .resolve::<dyn WebhookIngressPort>()
            .map(AifinaWebhookFacade::new)
    }

    /// Resolves the typed federation bridge facade from the DI container, if registered.
    #[must_use]
    pub fn federation(&self) -> Option<AifinaFederationFacade> {
        self.inner
            .services()
            .resolve::<dyn FederationBridgePort>()
            .map(AifinaFederationFacade::new)
    }

    // -------------------------------------------------------------------------
    // Typed ERP Domain Port Accessors
    // -------------------------------------------------------------------------

    /// Resolves the organization directory port.
    #[must_use]
    pub fn orgs(&self) -> Option<Arc<dyn OrgDirectoryPort>> {
        self.inner.services().resolve::<dyn OrgDirectoryPort>()
    }

    /// Resolves the counterparty & contracts directory port.
    #[must_use]
    pub fn parties(&self) -> Option<Arc<dyn PartyDirectoryPort>> {
        self.inner.services().resolve::<dyn PartyDirectoryPort>()
    }

    /// Resolves the inventory items & warehouses catalog port.
    #[must_use]
    pub fn stock(&self) -> Option<Arc<dyn StockCatalogPort>> {
        self.inner.services().resolve::<dyn StockCatalogPort>()
    }

    /// Resolves the chart of accounts port.
    #[must_use]
    pub fn accounts(&self) -> Option<Arc<dyn AccountPlanPort>> {
        self.inner.services().resolve::<dyn AccountPlanPort>()
    }

    /// Resolves the effective-dated currency exchange rate port.
    #[must_use]
    pub fn currency_rates(&self) -> Option<Arc<dyn CurrencyRatePort>> {
        self.inner.services().resolve::<dyn CurrencyRatePort>()
    }

    /// Resolves the custom catalog read/write port.
    #[must_use]
    pub fn custom_catalogs(&self) -> Option<Arc<dyn CustomCatalogPort>> {
        self.inner.services().resolve::<dyn CustomCatalogPort>()
    }

    /// Resolves the transactional document store port.
    #[must_use]
    pub fn documents(&self) -> Option<Arc<dyn DocumentStorePort>> {
        self.inner.services().resolve::<dyn DocumentStorePort>()
    }

    /// Resolves the general ledger posting port.
    #[must_use]
    pub fn ledger(&self) -> Option<Arc<dyn LedgerPostingPort>> {
        self.inner.services().resolve::<dyn LedgerPostingPort>()
    }

    /// Resolves the accumulation register port.
    #[must_use]
    pub fn accumulation_registers(&self) -> Option<Arc<dyn AccumulationRegisterPort>> {
        self.inner
            .services()
            .resolve::<dyn AccumulationRegisterPort>()
    }

    /// Resolves the bitemporal information register port.
    #[must_use]
    pub fn info_registers(&self) -> Option<Arc<dyn InfoRegisterPort>> {
        self.inner.services().resolve::<dyn InfoRegisterPort>()
    }

    /// Resolves the tax calculation port.
    #[must_use]
    pub fn tax(&self) -> Option<Arc<dyn TaxCalculationPort>> {
        self.inner.services().resolve::<dyn TaxCalculationPort>()
    }

    /// Resolves the treasury & budget control port.
    #[must_use]
    pub fn treasury(&self) -> Option<Arc<dyn TreasuryPort>> {
        self.inner.services().resolve::<dyn TreasuryPort>()
    }

    /// Resolves the fixed/intangible asset directory port.
    #[must_use]
    pub fn assets(&self) -> Option<Arc<dyn AssetDirectoryPort>> {
        self.inner.services().resolve::<dyn AssetDirectoryPort>()
    }

    /// Resolves the analytical report query port.
    #[must_use]
    pub fn reports(&self) -> Option<Arc<dyn ReportQueryPort>> {
        self.inner.services().resolve::<dyn ReportQueryPort>()
    }

    /// Resolves the printable document rendering port.
    #[must_use]
    pub fn print_forms(&self) -> Option<Arc<dyn PrintFormPort>> {
        self.inner.services().resolve::<dyn PrintFormPort>()
    }

    /// Resolves the calculation register port.
    #[must_use]
    pub fn calculation_registers(&self) -> Option<Arc<dyn CalculationRegisterPort>> {
        self.inner
            .services()
            .resolve::<dyn CalculationRegisterPort>()
    }

    /// Resolves the versioned settings/constants store port.
    #[must_use]
    pub fn settings(&self) -> Option<Arc<dyn SettingsStorePort>> {
        self.inner.services().resolve::<dyn SettingsStorePort>()
    }

    /// Resolves the document derivation & journal-link port.
    #[must_use]
    pub fn derivations(&self) -> Option<Arc<dyn DocumentDerivationPort>> {
        self.inner
            .services()
            .resolve::<dyn DocumentDerivationPort>()
    }

    /// Resolves the durable outbox publisher port.
    #[must_use]
    pub fn outbox_publisher(&self) -> Option<Arc<dyn OutboxPublisherPort>> {
        self.inner.services().resolve::<dyn OutboxPublisherPort>()
    }

    /// Resolves the atomic unit-of-work transaction manager port.
    #[must_use]
    pub fn tx_manager(&self) -> Option<Arc<dyn DomainTxManagerPort>> {
        self.inner.services().resolve::<dyn DomainTxManagerPort>()
    }

    /// Returns all MCP tools contributed by registered SDK modules.
    #[must_use]
    pub fn mcp_tools(&self) -> Vec<aifina_sdk_domain::McpToolSpec> {
        self.extensions
            .read()
            .map(|ext| ext.mcp_tools.clone())
            .unwrap_or_default()
    }

    /// Returns all module-contributed ecosystem search providers.
    #[must_use]
    pub fn ecosystem_search_providers(
        &self,
    ) -> Vec<Arc<dyn aifina_sdk_domain::SearchProviderPort>> {
        self.extensions
            .read()
            .map(|ext| ext.ecosystem_search_providers.clone())
            .unwrap_or_default()
    }

    /// Looks up a registered inbound webhook handler by `(module_id, hook_key)`.
    #[must_use]
    pub fn inbound_webhook_handler(
        &self,
        module_id: &str,
        hook_key: &str,
    ) -> Option<Arc<dyn aifina_sdk_domain::InboundWebhookHandler>> {
        self.extensions.read().ok().and_then(|ext| {
            ext.inbound_webhooks
                .iter()
                .find(|h| h.module_id() == module_id && h.hook_key() == hook_key)
                .cloned()
        })
    }

    /// Returns all registered holding consolidation hooks.
    #[must_use]
    pub fn consolidation_hooks(&self) -> Vec<Arc<dyn aifina_sdk_domain::ConsolidationHook>> {
        self.extensions
            .read()
            .map(|ext| ext.consolidation_hooks.clone())
            .unwrap_or_default()
    }

    /// Returns all registered AI assistant/copilot context providers.
    #[must_use]
    pub fn assistant_context_providers(
        &self,
    ) -> Vec<Arc<dyn aifina_sdk_domain::AssistantContextProviderPort>> {
        self.extensions
            .read()
            .map(|ext| ext.assistant_context_providers.clone())
            .unwrap_or_default()
    }

    /// Returns all registered external data import source connectors.
    #[must_use]
    pub fn data_import_sources(&self) -> Vec<Arc<dyn aifina_sdk_domain::DataImportSourcePort>> {
        self.extensions
            .read()
            .map(|ext| ext.data_import_sources.clone())
            .unwrap_or_default()
    }
}
