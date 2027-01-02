//! Single-entry fluent module builder (`AifinaModuleBuilder`) producing a validated [`BuiltAifinaModule`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use aifina_sdk_forms::{BuiltDashboard, BuiltDocumentJournal, BuiltForm, BuiltListView};
use aifina_sdk_metadata::{
    AccumulationRegisterSpec, CalculationRegisterSpec, CatalogSpec, DocumentSpec, InfoRegisterSpec,
    MetadataBundle, MetadataExtensionPatch, ModuleLinkSpec, PrintTemplateSpec, ReportSpec,
};
use aifina_sdk_workflow::{
    ApprovalGraph, DocumentPostingHook, PeriodCloseHook, ScheduledJobHandler,
};
use erp_sdk_core::{
    AccessRequirement, FeatureFlagSpec, MenuGroupDescriptor, ModuleDependency, ModuleId,
    ModuleManifest, ModuleSettingSpec, NavigationItemDescriptor, NotificationTemplateDescriptor,
    ProblemDetails, RouteDescriptor, SearchSourceDescriptor, TrustTier, UiSlotContribution,
    UiSlotDeclaration, validate_slot_id, validate_ui_contribution_schema,
};
use erp_sdk_ports::{
    AbilityDeclaration, AbilitySensitivity, AbilityWriteTier, BoxFuture, Command, CommandHandler,
    CommandMiddleware, ErasedCommandHandler, ErasedQueryHandler, ErpModule, EventMiddleware,
    EventSubscriber, ModuleLifecycleCtx, ModuleRegistrar, Query, QueryHandler, QueryMiddleware,
    SearchSourcePort, TypedCommandAdapter, TypedQueryAdapter,
};
use serde_json::Value;

use crate::taxonomy::{AifinaEntitlementSlot, AifinaNavGroup, AifinaSlot};

type LifecycleHook =
    Arc<dyn Fn(&ModuleLifecycleCtx) -> BoxFuture<'_, Result<(), ProblemDetails>> + Send + Sync>;

/// Metadata, forms, list views, journals, dashboards, extension patches, reports, print templates,
/// approvals, posting hooks, and jobs bundled with a [`BuiltAifinaModule`].
#[derive(Clone, Default)]
pub struct AifinaModuleArtifacts {
    /// Declarative catalogs, documents, registers, and module links.
    pub metadata: MetadataBundle,
    /// Non-invasive additive patches targeting foreign entities.
    pub metadata_patches: Vec<MetadataExtensionPatch>,
    /// Validated forms contributed by this module.
    pub forms: Vec<BuiltForm>,
    /// Validated form patch payloads keyed by target `schema_id`.
    pub form_patches: BTreeMap<String, Vec<Value>>,
    /// Declarative dynamic list views.
    pub list_views: Vec<BuiltListView>,
    /// Declarative multi-kind document journals.
    pub journals: Vec<BuiltDocumentJournal>,
    /// Declarative dashboards.
    pub dashboards: Vec<BuiltDashboard>,
    /// Declarative print form templates.
    pub print_templates: Vec<PrintTemplateSpec>,
    /// Declarative analytical reports.
    pub reports: Vec<ReportSpec>,
    /// Acyclic approval graphs keyed by document kind.
    pub approval_routes: BTreeMap<String, ApprovalGraph>,
    /// Document posting hooks participating in `DocumentLifecycleEngine`.
    pub posting_hooks: Vec<Arc<dyn DocumentPostingHook>>,
    /// Scheduled or manual background job handlers.
    pub scheduled_jobs: Vec<Arc<dyn ScheduledJobHandler>>,
    /// Accounting period-close validation and seal hooks.
    pub period_close_hooks: Vec<Arc<dyn PeriodCloseHook>>,
    /// Explicit DI service overrides declared by this module `(service_key, impl_name)`.
    pub service_overrides: Vec<(String, String)>,
    /// Declarative MCP tools exposed to AI assistants behind fail-closed authz.
    pub mcp_tools: Vec<aifina_sdk_domain::McpToolSpec>,
    /// Module-contributed global search providers for command palette integration.
    pub ecosystem_search_providers: Vec<Arc<dyn aifina_sdk_domain::SearchProviderPort>>,
    /// Inbound webhook handlers verified by HMAC + idempotency.
    pub inbound_webhooks: Vec<Arc<dyn aifina_sdk_domain::InboundWebhookHandler>>,
    /// Holding intercompany consolidation hooks.
    pub consolidation_hooks: Vec<Arc<dyn aifina_sdk_domain::ConsolidationHook>>,
    /// AI assistant/copilot context providers filtered by caller permissions and FLS.
    pub assistant_context_providers: Vec<Arc<dyn aifina_sdk_domain::AssistantContextProviderPort>>,
    /// External data import source connectors feeding the migration wizard and ETL.
    pub data_import_sources: Vec<Arc<dyn aifina_sdk_domain::DataImportSourcePort>>,
}

/// Immutable, validated module built by [`AifinaModuleBuilder`].
pub struct BuiltAifinaModule {
    manifest: ModuleManifest,
    abilities: Vec<AbilityDeclaration>,
    commands: Vec<Arc<dyn ErasedCommandHandler>>,
    command_middlewares: Vec<Arc<dyn CommandMiddleware>>,
    queries: Vec<Arc<dyn ErasedQueryHandler>>,
    query_middlewares: Vec<Arc<dyn QueryMiddleware>>,
    event_subscribers: Vec<Arc<dyn EventSubscriber>>,
    event_middlewares: Vec<Arc<dyn EventMiddleware>>,
    menu_groups: Vec<MenuGroupDescriptor>,
    nav_items: Vec<NavigationItemDescriptor>,
    routes: Vec<RouteDescriptor>,
    search_sources: Vec<(SearchSourceDescriptor, Arc<dyn SearchSourcePort>)>,
    notification_templates: Vec<NotificationTemplateDescriptor>,
    slot_declarations: Vec<UiSlotDeclaration>,
    slot_contributions: Vec<UiSlotContribution>,
    artifacts: AifinaModuleArtifacts,
    on_boot: Option<LifecycleHook>,
    on_ready: Option<LifecycleHook>,
    on_shutdown: Option<LifecycleHook>,
    on_uninstall: Option<LifecycleHook>,
}

impl BuiltAifinaModule {
    /// Returns the ERP-grade metadata, forms, reports, workflows, and hooks declared by this module.
    #[must_use]
    pub const fn artifacts(&self) -> &AifinaModuleArtifacts {
        &self.artifacts
    }
}

impl ErpModule for BuiltAifinaModule {
    fn manifest(&self) -> &ModuleManifest {
        &self.manifest
    }

    fn register(&self, registrar: &mut dyn ModuleRegistrar) -> Result<(), ProblemDetails> {
        for ability in &self.abilities {
            registrar.register_ability(ability.clone())?;
        }
        for cmd in &self.commands {
            registrar.register_command(Arc::clone(cmd))?;
        }
        for mw in &self.command_middlewares {
            registrar.register_command_middleware(Arc::clone(mw));
        }
        for qry in &self.queries {
            registrar.register_query(Arc::clone(qry))?;
        }
        for mw in &self.query_middlewares {
            registrar.register_query_middleware(Arc::clone(mw));
        }
        for sub in &self.event_subscribers {
            registrar.register_event_subscriber(Arc::clone(sub))?;
        }
        for mw in &self.event_middlewares {
            registrar.register_event_middleware(Arc::clone(mw));
        }
        for group in &self.menu_groups {
            registrar.register_menu_group(group.clone())?;
        }
        for item in &self.nav_items {
            registrar.register_nav_item(item.clone())?;
        }
        for route in &self.routes {
            registrar.register_route(route.clone())?;
        }
        for (desc, src) in &self.search_sources {
            registrar.register_search_source(desc.clone(), Arc::clone(src))?;
        }
        for tpl in &self.notification_templates {
            registrar.register_notification_template(tpl.clone())?;
        }
        for decl in &self.slot_declarations {
            registrar.register_ui_slot_declaration(decl.clone())?;
        }
        for contrib in &self.slot_contributions {
            registrar.register_ui_slot_contribution(contrib.clone())?;
        }
        Ok(())
    }

    fn boot<'a>(
        &'a self,
        ctx: &'a ModuleLifecycleCtx,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        match &self.on_boot {
            Some(hook) => hook(ctx),
            None => Box::pin(async { Ok(()) }),
        }
    }

    fn ready<'a>(
        &'a self,
        ctx: &'a ModuleLifecycleCtx,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        match &self.on_ready {
            Some(hook) => hook(ctx),
            None => Box::pin(async { Ok(()) }),
        }
    }

    fn shutdown<'a>(
        &'a self,
        ctx: &'a ModuleLifecycleCtx,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        match &self.on_shutdown {
            Some(hook) => hook(ctx),
            None => Box::pin(async { Ok(()) }),
        }
    }

    fn uninstall<'a>(
        &'a self,
        ctx: &'a ModuleLifecycleCtx,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        match &self.on_uninstall {
            Some(hook) => hook(ctx),
            None => Box::pin(async { Ok(()) }),
        }
    }
}

struct PendingNavItem {
    id: String,
    group_id: String,
    title: String,
    route_path: String,
    icon: Option<String>,
    order: i32,
    access: AccessRequirement,
}

struct PendingSearchSource {
    id: String,
    label: String,
    kinds: Vec<String>,
    access: AccessRequirement,
    source: Arc<dyn SearchSourcePort>,
}

/// Fluent single-entry builder for authoring AiFina modules.
pub struct AifinaModuleBuilder {
    id: String,
    version: String,
    name: String,
    description: String,
    sdk_version_req: String,
    trust_tier: TrustTier,
    dependencies: Vec<(String, String, bool)>,
    capabilities: BTreeSet<String>,
    feature_flags: Vec<FeatureFlagSpec>,
    settings: Vec<ModuleSettingSpec>,
    required_entitlement_slots: Vec<String>,
    abilities: Vec<(
        String,
        AbilityWriteTier,
        AbilitySensitivity,
        bool,
        bool,
        String,
    )>,
    commands: Vec<Arc<dyn ErasedCommandHandler>>,
    command_middlewares: Vec<Arc<dyn CommandMiddleware>>,
    queries: Vec<Arc<dyn ErasedQueryHandler>>,
    query_middlewares: Vec<Arc<dyn QueryMiddleware>>,
    event_subscribers: Vec<Arc<dyn EventSubscriber>>,
    event_middlewares: Vec<Arc<dyn EventMiddleware>>,
    menu_groups: Vec<MenuGroupDescriptor>,
    nav_items: Vec<PendingNavItem>,
    routes: Vec<(String, String, String, String, AccessRequirement)>,
    search_sources: Vec<PendingSearchSource>,
    notification_templates: Vec<(String, Vec<String>, String, String, AccessRequirement)>,
    slot_declarations: Vec<UiSlotDeclaration>,
    slot_contributions: Vec<(String, String, i32, String, Value, AccessRequirement)>,
    artifacts: AifinaModuleArtifacts,
    on_boot: Option<LifecycleHook>,
    on_ready: Option<LifecycleHook>,
    on_shutdown: Option<LifecycleHook>,
    on_uninstall: Option<LifecycleHook>,
}

impl AifinaModuleBuilder {
    /// Starts building a module with canonical slug `id` and SemVer `version`.
    #[must_use]
    pub fn new(id: impl Into<String>, version: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
            version: version.into(),
            description: String::new(),
            sdk_version_req: erp_sdk_runtime::DEFAULT_SDK_REQUIREMENT.to_owned(),
            trust_tier: TrustTier::Verified,
            dependencies: Vec::new(),
            capabilities: BTreeSet::new(),
            feature_flags: Vec::new(),
            settings: Vec::new(),
            required_entitlement_slots: Vec::new(),
            abilities: Vec::new(),
            commands: Vec::new(),
            command_middlewares: Vec::new(),
            queries: Vec::new(),
            query_middlewares: Vec::new(),
            event_subscribers: Vec::new(),
            event_middlewares: Vec::new(),
            menu_groups: Vec::new(),
            nav_items: Vec::new(),
            routes: Vec::new(),
            search_sources: Vec::new(),
            notification_templates: Vec::new(),
            slot_declarations: Vec::new(),
            slot_contributions: Vec::new(),
            artifacts: AifinaModuleArtifacts::default(),
            on_boot: None,
            on_ready: None,
            on_shutdown: None,
            on_uninstall: None,
        }
    }

    /// Sets the display name.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Sets the operator-facing description.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Sets the compatible host SDK SemVer requirement.
    #[must_use]
    pub fn sdk_compat(mut self, req: impl Into<String>) -> Self {
        self.sdk_version_req = req.into();
        self
    }

    /// Sets the extension trust tier.
    #[must_use]
    pub const fn trust_tier(mut self, tier: TrustTier) -> Self {
        self.trust_tier = tier;
        self
    }

    /// Adds a required module dependency.
    #[must_use]
    pub fn depends_on(
        mut self,
        module_id: impl Into<String>,
        version_req: impl Into<String>,
    ) -> Self {
        self.dependencies
            .push((module_id.into(), version_req.into(), false));
        self
    }

    /// Adds an optional module dependency.
    #[must_use]
    pub fn optional_depends_on(
        mut self,
        module_id: impl Into<String>,
        version_req: impl Into<String>,
    ) -> Self {
        self.dependencies
            .push((module_id.into(), version_req.into(), true));
        self
    }

    /// Adds a capability key advertised by this module.
    #[must_use]
    pub fn capability(mut self, key: impl Into<String>) -> Self {
        self.capabilities.insert(key.into());
        self
    }

    /// Adds a commercial entitlement slot required to enable this module.
    #[must_use]
    pub fn requires_entitlement(mut self, slot: AifinaEntitlementSlot) -> Self {
        self.required_entitlement_slots
            .push(slot.as_str().to_owned());
        self
    }

    /// Declares a module feature flag.
    #[must_use]
    pub fn feature_flag(
        mut self,
        key: impl Into<String>,
        default_enabled: bool,
        description: impl Into<String>,
    ) -> Self {
        self.feature_flags.push(FeatureFlagSpec {
            key: key.into(),
            default_enabled,
            description: description.into(),
        });
        self
    }

    /// Declares a typed configuration setting.
    #[must_use]
    pub fn setting(mut self, spec: ModuleSettingSpec) -> Self {
        self.settings.push(spec);
        self
    }

    /// Declares a module-owned authorization ability.
    #[must_use]
    pub fn ability(
        mut self,
        key: impl Into<String>,
        write_tier: AbilityWriteTier,
        sensitivity: AbilitySensitivity,
        ai_forbidden: bool,
        requires_human_proof: bool,
        description: impl Into<String>,
    ) -> Self {
        self.abilities.push((
            key.into(),
            write_tier,
            sensitivity,
            ai_forbidden,
            requires_human_proof,
            description.into(),
        ));
        self
    }

    /// Registers a strongly-typed [`CommandHandler`].
    #[must_use]
    pub fn command<C: Command, H: CommandHandler<C> + 'static>(mut self, handler: H) -> Self {
        self.commands
            .push(Arc::new(TypedCommandAdapter::new(handler)));
        self
    }

    /// Registers an already-erased command handler.
    #[must_use]
    pub fn erased_command(mut self, handler: Arc<dyn ErasedCommandHandler>) -> Self {
        self.commands.push(handler);
        self
    }

    /// Registers a command middleware.
    #[must_use]
    pub fn command_middleware(mut self, mw: Arc<dyn CommandMiddleware>) -> Self {
        self.command_middlewares.push(mw);
        self
    }

    /// Registers a strongly-typed [`QueryHandler`].
    #[must_use]
    pub fn query<Q: Query, H: QueryHandler<Q> + 'static>(mut self, handler: H) -> Self {
        self.queries.push(Arc::new(TypedQueryAdapter::new(handler)));
        self
    }

    /// Registers an already-erased query handler.
    #[must_use]
    pub fn erased_query(mut self, handler: Arc<dyn ErasedQueryHandler>) -> Self {
        self.queries.push(handler);
        self
    }

    /// Registers a query middleware.
    #[must_use]
    pub fn query_middleware(mut self, mw: Arc<dyn QueryMiddleware>) -> Self {
        self.query_middlewares.push(mw);
        self
    }

    /// Registers an event subscriber.
    #[must_use]
    pub fn on_event(mut self, subscriber: Arc<dyn EventSubscriber>) -> Self {
        self.event_subscribers.push(subscriber);
        self
    }

    /// Registers an event bus middleware.
    #[must_use]
    pub fn event_middleware(mut self, mw: Arc<dyn EventMiddleware>) -> Self {
        self.event_middlewares.push(mw);
        self
    }

    /// Registers a custom menu group.
    #[must_use]
    pub fn menu_group(mut self, group: MenuGroupDescriptor) -> Self {
        self.menu_groups.push(group);
        self
    }

    /// Registers a navigation item inside a canonical [`AifinaNavGroup`].
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn nav_item(
        mut self,
        id: impl Into<String>,
        group: AifinaNavGroup,
        title: impl Into<String>,
        route_path: impl Into<String>,
        icon: Option<&str>,
        order: i32,
        access: AccessRequirement,
    ) -> Self {
        self.nav_items.push(PendingNavItem {
            id: id.into(),
            group_id: group.as_str().to_owned(),
            title: title.into(),
            route_path: route_path.into(),
            icon: icon.map(ToOwned::to_owned),
            order,
            access,
        });
        self
    }

    /// Registers a client route descriptor bound to a screen key.
    #[must_use]
    pub fn route(
        mut self,
        id: impl Into<String>,
        path: impl Into<String>,
        screen_key: impl Into<String>,
        title: impl Into<String>,
        access: AccessRequirement,
    ) -> Self {
        self.routes.push((
            id.into(),
            path.into(),
            screen_key.into(),
            title.into(),
            access,
        ));
        self
    }

    /// Registers a global command-palette search source.
    #[must_use]
    pub fn search_source(
        mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        kinds: Vec<String>,
        access: AccessRequirement,
        source: Arc<dyn SearchSourcePort>,
    ) -> Self {
        self.search_sources.push(PendingSearchSource {
            id: id.into(),
            label: label.into(),
            kinds,
            access,
            source,
        });
        self
    }

    /// Registers a notification template descriptor.
    #[must_use]
    pub fn notification_template(
        mut self,
        key: impl Into<String>,
        channels: Vec<String>,
        title_template: impl Into<String>,
        body_template: impl Into<String>,
        access: AccessRequirement,
    ) -> Self {
        self.notification_templates.push((
            key.into(),
            channels,
            title_template.into(),
            body_template.into(),
            access,
        ));
        self
    }

    /// Declares a new UI slot owned by this module.
    #[must_use]
    pub fn ui_slot_declaration(mut self, declaration: UiSlotDeclaration) -> Self {
        self.slot_declarations.push(declaration);
        self
    }

    /// Mounts a declarative UI contribution into an [`AifinaSlot`].
    #[must_use]
    pub fn ui_slot_contribution(
        mut self,
        id: impl Into<String>,
        slot: AifinaSlot,
        priority: i32,
        title: impl Into<String>,
        ui_schema: Value,
        access: AccessRequirement,
    ) -> Self {
        self.slot_contributions.push((
            id.into(),
            slot.as_str().to_owned(),
            priority,
            title.into(),
            ui_schema,
            access,
        ));
        self
    }

    /// Mounts a strongly-typed [`BuiltForm`] fragment into an [`AifinaSlot`].
    pub fn ui_slot_fragment(
        mut self,
        id: impl Into<String>,
        slot: AifinaSlot,
        priority: i32,
        title: impl Into<String>,
        fragment: &BuiltForm,
        access: AccessRequirement,
    ) -> Result<Self, ProblemDetails> {
        let payload = fragment.as_slot_payload()?;
        self.slot_contributions.push((
            id.into(),
            slot.as_str().to_owned(),
            priority,
            title.into(),
            payload,
            access,
        ));
        Ok(self)
    }

    /// Declares a ERP-style master-data catalog specification.
    #[must_use]
    pub fn catalog(mut self, spec: CatalogSpec) -> Self {
        self.artifacts.metadata.catalogs.push(spec);
        self
    }

    /// Declares a transactional business document specification.
    #[must_use]
    pub fn document(mut self, spec: DocumentSpec) -> Self {
        self.artifacts.metadata.documents.push(spec);
        self
    }

    /// Declares an accumulation register specification.
    #[must_use]
    pub fn accumulation_register(mut self, spec: AccumulationRegisterSpec) -> Self {
        self.artifacts.metadata.accumulation_registers.push(spec);
        self
    }

    /// Declares an information register specification.
    #[must_use]
    pub fn info_register(mut self, spec: InfoRegisterSpec) -> Self {
        self.artifacts.metadata.info_registers.push(spec);
        self
    }

    /// Declares a period-based calculation register specification.
    #[must_use]
    pub fn calculation_register(mut self, spec: CalculationRegisterSpec) -> Self {
        self.artifacts.metadata.calculation_registers.push(spec);
        self
    }

    /// Declares an additive cross-entity module link specification.
    #[must_use]
    pub fn module_link(mut self, spec: ModuleLinkSpec) -> Self {
        self.artifacts.metadata.module_links.push(spec);
        self
    }

    /// Registers a validated Managed Forms 2.0 screen schema.
    #[must_use]
    pub fn form(mut self, form: BuiltForm) -> Self {
        self.artifacts.forms.push(form);
        self
    }

    /// Registers a declarative printable form template specification.
    #[must_use]
    pub fn print_template(mut self, spec: PrintTemplateSpec) -> Self {
        self.artifacts.print_templates.push(spec);
        self
    }

    /// Registers a declarative analytical report specification.
    #[must_use]
    pub fn report(mut self, spec: ReportSpec) -> Self {
        self.artifacts.reports.push(spec);
        self
    }

    /// Attaches an acyclic [`ApprovalGraph`] for `doc_kind`.
    #[must_use]
    pub fn approval_route(mut self, doc_kind: impl Into<String>, graph: ApprovalGraph) -> Self {
        self.artifacts
            .approval_routes
            .insert(doc_kind.into(), graph);
        self
    }

    /// Registers a document posting hook participating in `DocumentLifecycleEngine`.
    #[must_use]
    pub fn posting_hook(mut self, hook: Arc<dyn DocumentPostingHook>) -> Self {
        self.artifacts.posting_hooks.push(hook);
        self
    }

    /// Registers a scheduled or manual background job handler.
    #[must_use]
    pub fn scheduled_job(mut self, handler: Arc<dyn ScheduledJobHandler>) -> Self {
        self.artifacts.scheduled_jobs.push(handler);
        self
    }

    /// Registers an accounting period-close validation/seal hook.
    #[must_use]
    pub fn period_close_hook(mut self, hook: Arc<dyn PeriodCloseHook>) -> Self {
        self.artifacts.period_close_hooks.push(hook);
        self
    }

    /// Installs a `boot` lifecycle callback.
    #[must_use]
    pub fn on_boot<F>(mut self, hook: F) -> Self
    where
        F: Fn(&ModuleLifecycleCtx) -> BoxFuture<'_, Result<(), ProblemDetails>>
            + Send
            + Sync
            + 'static,
    {
        self.on_boot = Some(Arc::new(hook));
        self
    }

    /// Installs a `ready` lifecycle callback.
    #[must_use]
    pub fn on_ready<F>(mut self, hook: F) -> Self
    where
        F: Fn(&ModuleLifecycleCtx) -> BoxFuture<'_, Result<(), ProblemDetails>>
            + Send
            + Sync
            + 'static,
    {
        self.on_ready = Some(Arc::new(hook));
        self
    }

    /// Installs a `shutdown` lifecycle callback.
    #[must_use]
    pub fn on_shutdown<F>(mut self, hook: F) -> Self
    where
        F: Fn(&ModuleLifecycleCtx) -> BoxFuture<'_, Result<(), ProblemDetails>>
            + Send
            + Sync
            + 'static,
    {
        self.on_shutdown = Some(Arc::new(hook));
        self
    }

    /// Installs an `uninstall` lifecycle callback.
    #[must_use]
    pub fn on_uninstall<F>(mut self, hook: F) -> Self
    where
        F: Fn(&ModuleLifecycleCtx) -> BoxFuture<'_, Result<(), ProblemDetails>>
            + Send
            + Sync
            + 'static,
    {
        self.on_uninstall = Some(Arc::new(hook));
        self
    }

    /// Attaches a non-invasive [`MetadataExtensionPatch`] extending another module's entity.
    #[must_use]
    pub fn patch_metadata(mut self, patch: MetadataExtensionPatch) -> Self {
        self.artifacts.metadata_patches.push(patch);
        self
    }

    /// Attaches additive JSON patch nodes to another module's form schema (`target_schema_id`).
    #[must_use]
    pub fn patch_form(mut self, target_schema_id: &str, added_node: Value) -> Self {
        self.artifacts
            .form_patches
            .entry(target_schema_id.to_owned())
            .or_default()
            .push(added_node);
        self
    }

    /// Registers a dynamic list view definition.
    #[must_use]
    pub fn list_view(mut self, view: BuiltListView) -> Self {
        self.artifacts.list_views.push(view);
        self
    }

    /// Registers a multi-kind document journal.
    #[must_use]
    pub fn journal(mut self, journal: BuiltDocumentJournal) -> Self {
        self.artifacts.journals.push(journal);
        self
    }

    /// Registers a declarative dashboard.
    #[must_use]
    pub fn dashboard(mut self, dashboard: BuiltDashboard) -> Self {
        self.artifacts.dashboards.push(dashboard);
        self
    }

    /// Declares a DI service override `(service_key -> impl_name)` applied when the module boots.
    #[must_use]
    pub fn override_service(mut self, service_key: &str, impl_name: &str) -> Self {
        self.artifacts
            .service_overrides
            .push((service_key.to_owned(), impl_name.to_owned()));
        self
    }

    /// Replaces or registers a typed command handler (explicit override ergonomics).
    #[must_use]
    pub fn override_command<C, H>(self, handler: H) -> Self
    where
        C: Command,
        H: CommandHandler<C> + 'static,
    {
        self.command(handler)
    }

    /// Declares an AI / MCP tool exposed through the host `/mcp/v1` registry.
    #[must_use]
    pub fn mcp_tool(mut self, tool: aifina_sdk_domain::McpToolSpec) -> Self {
        self.artifacts.mcp_tools.push(tool);
        self
    }

    /// Registers a module search provider for the host command palette.
    #[must_use]
    pub fn ecosystem_search_provider(
        mut self,
        provider: Arc<dyn aifina_sdk_domain::SearchProviderPort>,
    ) -> Self {
        self.artifacts.ecosystem_search_providers.push(provider);
        self
    }

    /// Registers an HMAC-verified inbound webhook handler.
    #[must_use]
    pub fn inbound_webhook(
        mut self,
        handler: Arc<dyn aifina_sdk_domain::InboundWebhookHandler>,
    ) -> Self {
        self.artifacts.inbound_webhooks.push(handler);
        self
    }

    /// Registers a holding intercompany consolidation hook.
    #[must_use]
    pub fn consolidation_hook(
        mut self,
        hook: Arc<dyn aifina_sdk_domain::ConsolidationHook>,
    ) -> Self {
        self.artifacts.consolidation_hooks.push(hook);
        self
    }

    /// Registers an AI assistant/copilot context provider.
    #[must_use]
    pub fn assistant_context_provider(
        mut self,
        provider: Arc<dyn aifina_sdk_domain::AssistantContextProviderPort>,
    ) -> Self {
        self.artifacts.assistant_context_providers.push(provider);
        self
    }

    /// Registers an external data import source connector.
    #[must_use]
    pub fn data_import_source(
        mut self,
        source: Arc<dyn aifina_sdk_domain::DataImportSourcePort>,
    ) -> Self {
        self.artifacts.data_import_sources.push(source);
        self
    }

    /// Validates the manifest and every declarative UI schema, returning [`BuiltAifinaModule`].
    pub fn build(self) -> Result<BuiltAifinaModule, ProblemDetails> {
        let module_id = ModuleId::parse(&self.id)?;
        let dependencies = self
            .dependencies
            .into_iter()
            .map(|(dep_id, version_req, optional)| {
                Ok(ModuleDependency {
                    module_id: ModuleId::parse(&dep_id)?,
                    version_req,
                    optional,
                })
            })
            .collect::<Result<Vec<_>, ProblemDetails>>()?;
        let declared_abilities = self
            .abilities
            .iter()
            .map(|(key, ..)| key.clone())
            .collect::<Vec<_>>();
        let manifest = ModuleManifest {
            id: module_id.clone(),
            name: self.name,
            version: self.version,
            sdk_version_req: self.sdk_version_req,
            description: self.description,
            trust_tier: self.trust_tier,
            dependencies,
            capabilities: self.capabilities,
            feature_flags: self.feature_flags,
            settings: self.settings,
            declared_abilities,
            required_entitlement_slots: self.required_entitlement_slots,
        };
        manifest.validate()?;

        for decl in &self.slot_declarations {
            validate_slot_id(&decl.slot_id)?;
        }
        let mut slot_contributions = Vec::with_capacity(self.slot_contributions.len());
        for (id, slot_id, priority, title, ui_schema, access) in self.slot_contributions {
            validate_slot_id(&slot_id)?;
            validate_ui_contribution_schema(&ui_schema)?;
            slot_contributions.push(UiSlotContribution {
                id,
                module_id: module_id.clone(),
                slot_id,
                trust_tier: self.trust_tier,
                priority,
                title,
                ui_schema,
                access,
            });
        }

        let abilities = self
            .abilities
            .into_iter()
            .map(
                |(
                    key,
                    write_tier,
                    sensitivity,
                    ai_forbidden,
                    requires_human_proof,
                    description,
                )| {
                    AbilityDeclaration {
                        key,
                        module_id: module_id.clone(),
                        write_tier,
                        sensitivity,
                        ai_forbidden,
                        requires_human_proof,
                        description,
                    }
                },
            )
            .collect();
        let nav_items = self
            .nav_items
            .into_iter()
            .map(|p| NavigationItemDescriptor {
                id: p.id,
                module_id: module_id.clone(),
                group_id: p.group_id,
                title: p.title,
                route_path: p.route_path,
                icon: p.icon,
                order: p.order,
                access: p.access,
            })
            .collect();
        let routes = self
            .routes
            .into_iter()
            .map(|(id, path, screen_key, title, access)| RouteDescriptor {
                id,
                module_id: module_id.clone(),
                path,
                screen_key,
                title,
                access,
            })
            .collect();
        let search_sources = self
            .search_sources
            .into_iter()
            .map(|p| {
                (
                    SearchSourceDescriptor {
                        id: p.id,
                        module_id: module_id.clone(),
                        label: p.label,
                        kinds: p.kinds,
                        access: p.access,
                    },
                    p.source,
                )
            })
            .collect();
        let notification_templates = self
            .notification_templates
            .into_iter()
            .map(|(key, channels, title_template, body_template, access)| {
                NotificationTemplateDescriptor {
                    key,
                    module_id: module_id.clone(),
                    channels,
                    title_template,
                    body_template,
                    access,
                }
            })
            .collect();

        let _metadata_digest = self.artifacts.metadata.validate()?;

        Ok(BuiltAifinaModule {
            manifest,
            abilities,
            commands: self.commands,
            command_middlewares: self.command_middlewares,
            queries: self.queries,
            query_middlewares: self.query_middlewares,
            event_subscribers: self.event_subscribers,
            event_middlewares: self.event_middlewares,
            menu_groups: self.menu_groups,
            nav_items,
            routes,
            search_sources,
            notification_templates,
            slot_declarations: self.slot_declarations,
            slot_contributions,
            artifacts: self.artifacts,
            on_boot: self.on_boot,
            on_ready: self.on_ready,
            on_shutdown: self.on_shutdown,
            on_uninstall: self.on_uninstall,
        })
    }
}
