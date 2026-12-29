//! Developer-facing AiFina Application SDK built on `erp-sdk` (`#![forbid(unsafe_code)]`).
//!
//! Provides a single ergonomic entrypoint for building complete ERP solutions without touching
//! host internals:
//! - Typed IDs ([`ids`]) and canonical AiFina UI slots / nav groups / personas / entitlements ([`taxonomy`])
//! - Declarative metadata builders & registry ([`aifina_sdk_metadata`])
//! - Typed tenant-scoped domain ports + atomic `DomainTx` ([`aifina_sdk_domain`])
//! - Pure applied engines: [`aifina_sdk_accounting`], [`aifina_sdk_inventory`],
//!   [`aifina_sdk_documents`], [`aifina_sdk_treasury`], [`aifina_sdk_tax_core`],
//!   [`aifina_sdk_reporting`]
//! - Strongly-typed forms, list views, journals, dashboards & print builders ([`aifina_sdk_forms`])
//! - Document lifecycle engine, posting hooks, approval DAGs, capability guards &
//!   scheduled jobs ([`aifina_sdk_workflow`])
//! - Bridge communication contracts and typed facades ([`contracts`])
//! - Dependency injection override config ([`di`])
//! - Fluent single-entry [`AifinaModuleBuilder`] & managed [`AifinaHost`]
//! - Zero DB / PG / SQLite / Axum / Tokio dependencies.

#![forbid(unsafe_code)]

pub mod builder;
pub mod contracts;
pub mod di;
pub mod host;
pub mod ids;
pub mod prelude;
pub mod taxonomy;

pub use builder::{AifinaModuleArtifacts, AifinaModuleBuilder, BuiltAifinaModule};
pub use contracts::{
    AifinaBillingFacade, AifinaFederationFacade, AifinaNotificationFacade, AifinaQuotaFacade,
    AifinaStorageFacade, AifinaWebhookFacade, BackgroundJobCompletedEvent,
    BackgroundJobDispatchedEvent, BackgroundJobSpec, DocumentCreatedEvent, DocumentPostedEvent,
    DocumentReversedEvent, InventoryConsumptionEvent, JournalLineDto, JournalPostedEvent,
    OperationalShiftClosedEvent, PeriodClosedEvent, PostJournalMemoCommand, PrimaryDocumentRef,
    ReportExportReceipt, ReportRequestDto, SiblingDealMilestoneEvent,
};
pub use di::{AifinaRuntimeConfig, ExtensionPoint};
pub use host::{AifinaHost, AifinaHostBuilder, AifinaMetadataSnapshot};
pub use taxonomy::{
    AIFINA_SDK_VERSION, AifinaEntitlementSlot, AifinaNavGroup, AifinaPersona, AifinaSlot,
    aifina_problem,
};

/// Re-exported Layer 2 crates for single-import ergonomics.
pub use aifina_sdk_accounting;
pub use aifina_sdk_contracts;
pub use aifina_sdk_documents;
pub use aifina_sdk_domain;
pub use aifina_sdk_forms;
pub use aifina_sdk_inventory;
pub use aifina_sdk_ledger;
pub use aifina_sdk_metadata;
pub use aifina_sdk_reporting;
pub use aifina_sdk_tax_core;
pub use aifina_sdk_treasury;
pub use aifina_sdk_workflow;

/// Re-exported Layer 1 pure crates for single-import ergonomics.
pub use erp_sdk_authz;
pub use erp_sdk_core;
pub use erp_sdk_metadata;
pub use erp_sdk_ports;
pub use erp_sdk_runtime;
pub use erp_sdk_workflow;
