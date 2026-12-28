//! Convenient prelude re-exporting the most commonly used `aifina-sdk` items.

pub use crate::builder::{AifinaModuleBuilder, BuiltAifinaModule};
pub use crate::contracts::{
    AifinaBillingFacade, AifinaFederationFacade, AifinaNotificationFacade, AifinaQuotaFacade,
    AifinaStorageFacade, AifinaWebhookFacade,
};
pub use crate::di::{AifinaRuntimeConfig, ExtensionPoint};
pub use crate::host::{AifinaHost, AifinaHostBuilder};
pub use crate::ids::*;
pub use crate::taxonomy::{
    AifinaEntitlementSlot, AifinaNavGroup, AifinaPersona, AifinaSlot, aifina_problem,
};
pub use erp_sdk_authz::{CapabilitySet, PolicySnapshotProvider, ScopeGuard, ScopePolicySnapshot};
pub use erp_sdk_core::{
    AccessRequirement, ActorKind, BusinessDate, CurrencyCode, CursorToken, EventEnvelope,
    EventKind, EventMetadata, FencingToken, ModuleEpochRecord, ModuleEpochStatus, ModuleId,
    ModuleLifecycleState, ModuleManifest, Money, OutcomeState, PageInfo, PageRequest, PageResponse,
    ProblemDetails, TenantCtx, TrustTier,
};
pub use erp_sdk_ports::{
    AbilitySensitivity, AbilityWriteTier, BoxFuture, Command, CommandHandler, DomainEvent,
    ErpModule, EventBus, EventPublisher, EventSubscriber, IntegrationEvent, Query, QueryHandler,
    SearchHit, SearchQuery, SearchSourcePort, TypedCommandBusExt, TypedSemanticQueryExt,
};
