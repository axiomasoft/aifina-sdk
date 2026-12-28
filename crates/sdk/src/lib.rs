//! Industrial developer-facing AiFina SDK built on `erp-sdk` (`#![forbid(unsafe_code)]`).
//!
//! Provides a single ergonomic entrypoint for building, wiring, configuring, and running
//! AiFina modules without touching host internals:
//! - Typed IDs ([`ids`]) and canonical AiFina UI slots / nav groups / personas / entitlements ([`taxonomy`])
//! - Domain & bridge communication contracts and typed facades ([`contracts`])
//! - Dependency injection override config ([`di`])
//! - Fluent single-entry [`AifinaModuleBuilder`]
//! - Managed [`AifinaHost`] wrapping `erp_sdk_runtime::ModuleHost`
//! - Zero DB / PG / SQLite / Axum / Tokio dependencies.

#![forbid(unsafe_code)]

pub mod builder;
pub mod contracts;
pub mod di;
pub mod host;
pub mod ids;
pub mod prelude;
pub mod taxonomy;

pub use builder::{AifinaModuleBuilder, BuiltAifinaModule};
pub use contracts::{
    AifinaBillingFacade, AifinaFederationFacade, AifinaNotificationFacade, AifinaQuotaFacade,
    AifinaStorageFacade, AifinaWebhookFacade, BackgroundJobCompletedEvent,
    BackgroundJobDispatchedEvent, BackgroundJobSpec, DocumentCreatedEvent, DocumentPostedEvent,
    DocumentReversedEvent, InventoryConsumptionEvent, JournalLineDto, JournalPostedEvent,
    OperationalShiftClosedEvent, PeriodClosedEvent, PostJournalMemoCommand, PrimaryDocumentRef,
    ReportExportReceipt, ReportRequestDto, SiblingDealMilestoneEvent,
};
pub use di::{AifinaRuntimeConfig, ExtensionPoint};
pub use host::{AifinaHost, AifinaHostBuilder};
pub use taxonomy::{
    AIFINA_SDK_VERSION, AifinaEntitlementSlot, AifinaNavGroup, AifinaPersona, AifinaSlot,
    aifina_problem,
};

/// Re-exported Layer 1 crates for single-import ergonomics.
pub use aifina_sdk_contracts;
pub use erp_sdk_authz;
pub use erp_sdk_core;
pub use erp_sdk_ports;
pub use erp_sdk_runtime;
