//! In-memory synchronous test host wrapping [`AifinaHost`] with stub ports and spy subscribers.

use std::sync::{Arc, Mutex, RwLock};

use aifina_sdk::{AifinaHost, AifinaRuntimeConfig, BuiltAifinaModule};
use aifina_sdk_domain::{
    AccountPlanPort, AccumulationRegisterPort, AssetDirectoryPort, CalculationRegisterPort,
    CurrencyRatePort, CustomCatalogPort, DocumentDerivationPort, DocumentStorePort,
    DomainTxManagerPort, InfoRegisterPort, LedgerPostingPort, OrgDirectoryPort,
    OutboxPublisherPort, PartyDirectoryPort, PrintFormPort, ReportQueryPort, SettingsStorePort,
    StockCatalogPort, TaxCalculationPort, TreasuryPort,
};
use aifina_sdk_workflow::DocumentLifecycleEngine;
use erp_sdk_authz::{PolicySnapshotProvider, ScopePolicySnapshot};
use erp_sdk_core::{
    EventEnvelope, ModuleEpochRecord, ProblemDetails, TenantCtx, UiSlotContribution,
};
use erp_sdk_ports::{
    BillingPort, BoxFuture, Command, CommandReceipt, ErpModule, EventPublisher, EventSubscriber,
    FederationBridgePort, FileCustodyPort, NotificationPort, OutboxEvent, Query, QuotaMeteringPort,
    SearchHit, SearchQuery, TypedCommandBusExt, TypedSemanticQueryExt, WebhookIngressPort,
};
use erp_sdk_runtime::{
    InMemoryBillingPort, InMemoryFederationBridgePort, InMemoryFileCustodyPort,
    InMemoryIdempotencyStore, InMemoryInboxPort, InMemoryNotificationPort, InMemoryOutboxPort,
    InMemoryQuotaMeteringPort, InMemoryWebhookIngressPort, ResolvedNavigation, block_on_sync,
};

use crate::extended_sandbox::{
    InMemoryCalculationRegister, InMemoryDocumentDerivationStore, InMemoryDomainTxManager,
    InMemoryOutboxPublisher, InMemorySettingsStore,
};
use crate::sandbox::{
    InMemoryAccountPlan, InMemoryAccumulationRegister, InMemoryAssetDirectory,
    InMemoryCurrencyRates, InMemoryCustomCatalogStore, InMemoryDocumentStore, InMemoryInfoRegister,
    InMemoryLedgerStore, InMemoryOrgDirectory, InMemoryPartyDirectory, InMemoryPrintRenderer,
    InMemoryReportEngine, InMemoryStockCatalog, InMemoryTaxCalculator, InMemoryTreasuryStore,
};

/// Mutable policy provider used inside [`TestHost`] to swap active snapshots between assertions.
pub struct MutablePolicyProvider {
    snapshot: RwLock<ScopePolicySnapshot>,
}

impl MutablePolicyProvider {
    fn new(snapshot: ScopePolicySnapshot) -> Self {
        Self {
            snapshot: RwLock::new(snapshot),
        }
    }

    /// Replaces the authoritative policy snapshot returned to middlewares.
    pub fn set_snapshot(&self, snapshot: ScopePolicySnapshot) {
        if let Ok(mut g) = self.snapshot.write() {
            *g = snapshot;
        }
    }
}

impl PolicySnapshotProvider for MutablePolicyProvider {
    fn resolve_snapshot<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<ScopePolicySnapshot, ProblemDetails>> {
        Box::pin(async move {
            self.snapshot.read().map(|g| g.clone()).map_err(|_| {
                ProblemDetails::from_code(
                    "axioma.infra.upstream_unavailable",
                    "test policy lock poisoned",
                )
                .with_status(500)
            })
        })
    }
}

/// Spy event subscriber capturing every delivered [`EventEnvelope`].
pub struct SpyEventSubscriber {
    id: String,
    patterns: Vec<String>,
    captured: Arc<Mutex<Vec<EventEnvelope>>>,
}

impl SpyEventSubscriber {
    /// Creates a new spy subscriber listening on `patterns`.
    #[must_use]
    pub fn new(id: impl Into<String>, patterns: Vec<String>) -> Self {
        Self {
            id: id.into(),
            patterns,
            captured: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Returns a snapshot of all captured envelopes.
    #[must_use]
    pub fn captured(&self) -> Vec<EventEnvelope> {
        self.captured.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl EventSubscriber for SpyEventSubscriber {
    fn subscriber_id(&self) -> &str {
        &self.id
    }

    fn topic_patterns(&self) -> &[String] {
        &self.patterns
    }

    fn on_event<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        event: &'a EventEnvelope,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        let cloned = event.clone();
        let captured = Arc::clone(&self.captured);
        Box::pin(async move {
            captured
                .lock()
                .map_err(|_| {
                    ProblemDetails::from_code("axioma.infra.upstream_unavailable", "spy poisoned")
                        .with_status(500)
                })?
                .push(cloned);
            Ok(())
        })
    }
}

/// Ergonomic in-memory host harness for unit & conformance testing of AiFina modules.
pub struct TestHost {
    host: AifinaHost,
    policy: Arc<MutablePolicyProvider>,
    /// Recorded transactional outbox events.
    pub outbox: Arc<InMemoryOutboxPort>,
    /// In-memory inbox deduplication store.
    pub inbox: Arc<InMemoryInboxPort>,
    /// In-memory billing stub (supports `inject_unknown_outcome_for`).
    pub billing: Arc<InMemoryBillingPort>,
    /// In-memory quota metering stub.
    pub quotas: Arc<InMemoryQuotaMeteringPort>,
    /// In-memory notification sink.
    pub notifications: Arc<InMemoryNotificationPort>,
    /// In-memory WORM custody store.
    pub storage: Arc<InMemoryFileCustodyPort>,
    /// In-memory webhook ingress stub.
    pub webhooks: Arc<InMemoryWebhookIngressPort>,
    /// In-memory federation bridge stub.
    pub federation: Arc<InMemoryFederationBridgePort>,
    /// Spy capturing all published events (`"*"`).
    pub spy_events: Arc<SpyEventSubscriber>,
    /// In-memory organization directory.
    pub orgs: Arc<InMemoryOrgDirectory>,
    /// In-memory counterparty & contract directory.
    pub parties: Arc<InMemoryPartyDirectory>,
    /// In-memory stock items, warehouses & balances.
    pub stock: Arc<InMemoryStockCatalog>,
    /// In-memory chart of accounts.
    pub accounts: Arc<InMemoryAccountPlan>,
    /// In-memory currency rates.
    pub currency_rates: Arc<InMemoryCurrencyRates>,
    /// In-memory custom catalog store.
    pub custom_catalogs: Arc<InMemoryCustomCatalogStore>,
    /// In-memory document store & links.
    pub documents: Arc<InMemoryDocumentStore>,
    /// In-memory general ledger with strict Debit==Credit enforcement.
    pub ledger: Arc<InMemoryLedgerStore>,
    /// In-memory accumulation registers with `BalanceGuard`.
    pub accumulation_registers: Arc<InMemoryAccumulationRegister>,
    /// In-memory bitemporal info registers.
    pub info_registers: Arc<InMemoryInfoRegister>,
    /// In-memory exact tax calculator.
    pub tax: Arc<InMemoryTaxCalculator>,
    /// In-memory treasury & budget store.
    pub treasury: Arc<InMemoryTreasuryStore>,
    /// In-memory fixed asset directory.
    pub assets: Arc<InMemoryAssetDirectory>,
    /// In-memory analytical report engine.
    pub reports: Arc<InMemoryReportEngine>,
    /// In-memory print form renderer.
    pub print_forms: Arc<InMemoryPrintRenderer>,
    /// In-memory calculation register.
    pub calculation_registers: Arc<InMemoryCalculationRegister>,
    /// In-memory versioned settings store.
    pub settings: Arc<InMemorySettingsStore>,
    /// In-memory document derivation & journal-link store.
    pub derivations: Arc<InMemoryDocumentDerivationStore>,
    /// In-memory durable outbox publisher.
    pub outbox_publisher: Arc<InMemoryOutboxPublisher>,
    /// Atomic unit-of-work transaction manager (snapshot + rollback).
    pub tx_manager: Arc<InMemoryDomainTxManager>,
}

/// Builder for [`TestHost`].
pub struct TestHostBuilder {
    config: AifinaRuntimeConfig,
    modules: Vec<Arc<dyn ErpModule>>,
    aifina_modules: Vec<Arc<BuiltAifinaModule>>,
    initial_snapshot: ScopePolicySnapshot,
}

impl TestHostBuilder {
    /// Creates a new builder anchored to `initial_snapshot`.
    #[must_use]
    pub fn new(initial_snapshot: ScopePolicySnapshot) -> Self {
        Self {
            config: AifinaRuntimeConfig::default(),
            modules: Vec::new(),
            aifina_modules: Vec::new(),
            initial_snapshot,
        }
    }

    /// Supplies runtime config overrides (feature flags, settings, DI overrides).
    #[must_use]
    pub fn with_config(mut self, config: AifinaRuntimeConfig) -> Self {
        self.config = config;
        self
    }

    /// Registers a generic module under test.
    #[must_use]
    pub fn with_module(mut self, module: Arc<dyn ErpModule>) -> Self {
        self.modules.push(module);
        self
    }

    /// Registers a full ERP-grade [`BuiltAifinaModule`] under test.
    #[must_use]
    pub fn with_aifina_module(mut self, module: Arc<BuiltAifinaModule>) -> Self {
        self.aifina_modules.push(module);
        self
    }

    /// Builds, boots, and readies the test host synchronously with all 15 domain sandbox stores.
    pub fn build_and_boot(self) -> Result<TestHost, ProblemDetails> {
        let policy = Arc::new(MutablePolicyProvider::new(self.initial_snapshot));
        let outbox = Arc::new(InMemoryOutboxPort::default());
        let inbox = Arc::new(InMemoryInboxPort::default());
        let billing = Arc::new(InMemoryBillingPort::default());
        let quotas = Arc::new(InMemoryQuotaMeteringPort::default());
        let notifications = Arc::new(InMemoryNotificationPort::default());
        let storage = Arc::new(InMemoryFileCustodyPort::default());
        let webhooks = Arc::new(InMemoryWebhookIngressPort::default());
        let federation = Arc::new(InMemoryFederationBridgePort::default());
        let spy_events = Arc::new(SpyEventSubscriber::new("testing.spy", vec!["*".to_owned()]));

        let orgs = Arc::new(InMemoryOrgDirectory::default());
        let parties = Arc::new(InMemoryPartyDirectory::default());
        let stock = Arc::new(InMemoryStockCatalog::default());
        let accounts = Arc::new(InMemoryAccountPlan::default());
        let currency_rates = Arc::new(InMemoryCurrencyRates::default());
        let custom_catalogs = Arc::new(InMemoryCustomCatalogStore::default());
        let documents = Arc::new(InMemoryDocumentStore::default());
        let ledger = Arc::new(InMemoryLedgerStore::default());
        let accumulation_registers = Arc::new(InMemoryAccumulationRegister::default());
        let info_registers = Arc::new(InMemoryInfoRegister::default());
        let tax = Arc::new(InMemoryTaxCalculator::default());
        let treasury = Arc::new(InMemoryTreasuryStore::default());
        let assets = Arc::new(InMemoryAssetDirectory::default());
        let reports = Arc::new(InMemoryReportEngine::with_stores(
            Arc::clone(&ledger),
            Arc::clone(&accounts),
            Arc::clone(&accumulation_registers),
            Arc::clone(&custom_catalogs),
        ));
        let print_forms = Arc::new(InMemoryPrintRenderer::with_documents(Arc::clone(&documents)));
        let calculation_registers = Arc::new(InMemoryCalculationRegister::default());
        let settings = Arc::new(InMemorySettingsStore::default());
        let derivations = Arc::new(InMemoryDocumentDerivationStore::default());
        let outbox_publisher = Arc::new(InMemoryOutboxPublisher::default());
        let tx_manager = Arc::new(InMemoryDomainTxManager::new(
            Arc::clone(&documents),
            Arc::clone(&ledger),
            Arc::clone(&accumulation_registers),
            Arc::clone(&info_registers),
            Arc::clone(&calculation_registers),
            Arc::clone(&derivations),
            Arc::clone(&outbox_publisher),
        ));

        let mut builder = AifinaHost::builder()
            .with_runtime_config(self.config)
            .with_policy_resolver(Arc::clone(&policy) as Arc<dyn PolicySnapshotProvider>)
            .with_idempotency_store(Arc::new(InMemoryIdempotencyStore::default()))
            .with_outbox(Arc::clone(&outbox) as _)
            .with_inbox(Arc::clone(&inbox) as _);
        for module in self.modules {
            builder = builder.with_module(module);
        }
        for module in self.aifina_modules {
            builder = builder.with_aifina_module(module);
        }
        let host = builder.build()?;

        let di = host.services();
        di.register_default::<dyn BillingPort>("billing.port", Arc::clone(&billing) as _)?;
        di.register_default::<dyn QuotaMeteringPort>("quota.port", Arc::clone(&quotas) as _)?;
        di.register_default::<dyn NotificationPort>(
            "notification.port",
            Arc::clone(&notifications) as _,
        )?;
        di.register_default::<dyn FileCustodyPort>("storage.port", Arc::clone(&storage) as _)?;
        di.register_default::<dyn WebhookIngressPort>(
            "webhook.ingress.port",
            Arc::clone(&webhooks) as _,
        )?;
        di.register_default::<dyn FederationBridgePort>(
            "federation.bridge.port",
            Arc::clone(&federation) as _,
        )?;

        di.register_default::<dyn OrgDirectoryPort>("domain.orgs", Arc::clone(&orgs) as _)?;
        di.register_default::<dyn PartyDirectoryPort>("domain.parties", Arc::clone(&parties) as _)?;
        di.register_default::<dyn StockCatalogPort>("domain.stock", Arc::clone(&stock) as _)?;
        di.register_default::<dyn AccountPlanPort>("domain.accounts", Arc::clone(&accounts) as _)?;
        di.register_default::<dyn CurrencyRatePort>(
            "domain.currency_rates",
            Arc::clone(&currency_rates) as _,
        )?;
        di.register_default::<dyn CustomCatalogPort>(
            "domain.custom_catalogs",
            Arc::clone(&custom_catalogs) as _,
        )?;
        di.register_default::<dyn DocumentStorePort>(
            "domain.documents",
            Arc::clone(&documents) as _,
        )?;
        di.register_default::<dyn LedgerPostingPort>("domain.ledger", Arc::clone(&ledger) as _)?;
        di.register_default::<dyn AccumulationRegisterPort>(
            "domain.accumulation_registers",
            Arc::clone(&accumulation_registers) as _,
        )?;
        di.register_default::<dyn InfoRegisterPort>(
            "domain.info_registers",
            Arc::clone(&info_registers) as _,
        )?;
        di.register_default::<dyn TaxCalculationPort>("domain.tax", Arc::clone(&tax) as _)?;
        di.register_default::<dyn TreasuryPort>("domain.treasury", Arc::clone(&treasury) as _)?;
        di.register_default::<dyn AssetDirectoryPort>("domain.assets", Arc::clone(&assets) as _)?;
        di.register_default::<dyn ReportQueryPort>("domain.reports", Arc::clone(&reports) as _)?;
        di.register_default::<dyn PrintFormPort>(
            "domain.print_forms",
            Arc::clone(&print_forms) as _,
        )?;
        di.register_default::<dyn CalculationRegisterPort>(
            "domain.calculation_registers",
            Arc::clone(&calculation_registers) as _,
        )?;
        di.register_default::<dyn SettingsStorePort>(
            "domain.settings",
            Arc::clone(&settings) as _,
        )?;
        di.register_default::<dyn DocumentDerivationPort>(
            "domain.derivations",
            Arc::clone(&derivations) as _,
        )?;
        di.register_default::<dyn OutboxPublisherPort>(
            "domain.outbox",
            Arc::clone(&outbox_publisher) as _,
        )?;
        di.register_default::<dyn DomainTxManagerPort>(
            "domain.tx_manager",
            Arc::clone(&tx_manager) as _,
        )?;

        host.event_bus()
            .register_subscriber(None, Arc::clone(&spy_events) as _)?;

        block_on_sync(host.boot_all())?;
        block_on_sync(host.ready_all())?;

        Ok(TestHost {
            host,
            policy,
            outbox,
            inbox,
            billing,
            quotas,
            notifications,
            storage,
            webhooks,
            federation,
            spy_events,
            orgs,
            parties,
            stock,
            accounts,
            currency_rates,
            custom_catalogs,
            documents,
            ledger,
            accumulation_registers,
            info_registers,
            tax,
            treasury,
            assets,
            reports,
            print_forms,
            calculation_registers,
            settings,
            derivations,
            outbox_publisher,
            tx_manager,
        })
    }
}

impl TestHost {
    /// Creates a [`TestHostBuilder`] initialized with `initial_snapshot`.
    #[must_use]
    pub fn builder(initial_snapshot: ScopePolicySnapshot) -> TestHostBuilder {
        TestHostBuilder::new(initial_snapshot)
    }

    /// Returns the underlying [`AifinaHost`].
    #[must_use]
    pub const fn host(&self) -> &AifinaHost {
        &self.host
    }

    /// Updates the authoritative policy snapshot used by command/query middlewares.
    pub fn set_snapshot(&self, snapshot: ScopePolicySnapshot) {
        self.policy.set_snapshot(snapshot);
    }

    /// Dispatches a typed command synchronously.
    pub fn dispatch_sync<C: Command>(
        &self,
        ctx: &TenantCtx,
        idempotency_key: &str,
        cmd: C,
    ) -> Result<(CommandReceipt, C::Output), ProblemDetails> {
        block_on_sync(
            self.host
                .command_bus()
                .dispatch_typed(ctx, idempotency_key, cmd),
        )
    }

    /// Executes a typed query synchronously.
    pub fn query_sync<Q: Query>(
        &self,
        ctx: &TenantCtx,
        query: Q,
    ) -> Result<Q::Output, ProblemDetails> {
        block_on_sync(self.host.query_bus().execute_typed(ctx, query))
    }

    /// Publishes an event envelope synchronously.
    pub fn publish_sync(
        &self,
        ctx: &TenantCtx,
        event: EventEnvelope,
    ) -> Result<(), ProblemDetails> {
        block_on_sync(self.host.event_bus().publish(ctx, event))
    }

    /// Resolves authorized navigation for `ctx` and `snapshot`.
    #[must_use]
    pub fn resolve_navigation(
        &self,
        ctx: &TenantCtx,
        snapshot: &ScopePolicySnapshot,
    ) -> ResolvedNavigation {
        self.host.ui_registry().resolve_navigation(ctx, snapshot)
    }

    /// Resolves authorized UI slot contributions for `slot_id`.
    #[must_use]
    pub fn resolve_slot(
        &self,
        slot_id: &str,
        ctx: &TenantCtx,
        snapshot: &ScopePolicySnapshot,
    ) -> Vec<UiSlotContribution> {
        self.host.ui_registry().resolve_slot(slot_id, ctx, snapshot)
    }

    /// Runs authorized global search across registered module search sources.
    pub fn search_sync(
        &self,
        ctx: &TenantCtx,
        snapshot: &ScopePolicySnapshot,
        query: &SearchQuery,
    ) -> Result<Vec<SearchHit>, ProblemDetails> {
        block_on_sync(self.host.ui_registry().search(ctx, snapshot, query))
    }

    /// Applies a live module epoch update (e.g. kill-switch revocation).
    pub fn apply_module_epoch(&self, record: ModuleEpochRecord) -> Result<(), ProblemDetails> {
        self.host.ui_registry().apply_module_epoch(record)
    }

    /// Returns all outbox events recorded so far.
    #[must_use]
    pub fn outbox_events(&self) -> Vec<OutboxEvent> {
        self.outbox.events()
    }

    /// Constructs a [`DocumentLifecycleEngine`] wired to this sandbox and all registered hooks.
    pub fn lifecycle_engine(&self) -> Result<DocumentLifecycleEngine, ProblemDetails> {
        self.host.lifecycle_engine()
    }
}
