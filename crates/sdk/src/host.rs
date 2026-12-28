//! High-level AiFina host wrapper configuring built-in slots, nav groups, middlewares, and facades.

use std::sync::{Arc, RwLock};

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

use crate::contracts::{
    AifinaBillingFacade, AifinaFederationFacade, AifinaNotificationFacade, AifinaQuotaFacade,
    AifinaStorageFacade, AifinaWebhookFacade,
};
use crate::di::AifinaRuntimeConfig;
use crate::taxonomy::{AifinaNavGroup, AifinaSlot};

/// Managed AiFina extension host wrapping [`ModuleHost`] with AiFina conventions.
pub struct AifinaHost {
    inner: ModuleHost,
}

/// Fluent builder constructing an [`AifinaHost`].
pub struct AifinaHostBuilder {
    sdk_version: Version,
    config: RuntimeConfig,
    delivery_mode: DeliveryMode,
    policy_provider: Option<Arc<dyn PolicySnapshotProvider>>,
    idempotency_store: Option<Arc<dyn IdempotencyStorePort>>,
    outbox: Option<Arc<dyn OutboxPort>>,
    inbox: Option<Arc<dyn InboxPort>>,
    fallback_command_bus: Option<Arc<dyn CommandBus>>,
    fallback_query_bus: Option<Arc<dyn SemanticQuery>>,
    modules: Vec<Arc<dyn ErpModule>>,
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
            sdk_version: Version::new(0, 2, 0),
            config: RuntimeConfig::default(),
            delivery_mode: DeliveryMode::StrictFailClosed,
            policy_provider: None,
            idempotency_store: None,
            outbox: None,
            inbox: None,
            fallback_command_bus: None,
            fallback_query_bus: None,
            modules: Vec::new(),
            enable_default_middleware: true,
            query_max_limit: erp_sdk_core::MAX_PAGE_LIMIT,
        }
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

    /// Adds a module to be validated, topologically sorted, and registered.
    #[must_use]
    pub fn with_module(mut self, module: Arc<dyn ErpModule>) -> Self {
        self.modules.push(module);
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

        if !self.modules.is_empty() {
            inner.register_batch(self.modules)?;
        }

        Ok(AifinaHost { inner })
    }
}

impl AifinaHost {
    /// Returns a new [`AifinaHostBuilder`].
    #[must_use]
    pub fn builder() -> AifinaHostBuilder {
        AifinaHostBuilder::new()
    }

    /// Registers one additional module dynamically.
    pub fn register_module(
        &self,
        module: Arc<dyn ErpModule>,
    ) -> Result<Vec<ModuleId>, ProblemDetails> {
        self.inner.register_batch(vec![module])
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
}
