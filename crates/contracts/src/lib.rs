//! Autonomous contract descriptors and DTOs for AiFina (`#![forbid(unsafe_code)]`, 0 DB, 0 I/O).
//!
//! Ownership boundaries:
//! - Contract schema owner: `aifina-sdk` (`contracts/sales-order-v1.contract.json`).
//! - Base type source: [`erp_sdk_core`] at [`RESOLVED_ERP_SDK_REV`].
//!
//! This crate intentionally defines no second copy of `BusinessDate`, `QtyScaled11`, `QtyMicro`,
//! or `PrefixedUlid`, and contains no application server, PostgreSQL driver, or SQLite driver.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod agent_index;
pub mod compatibility;
pub mod docs_index;
pub mod sales_order;

// Re-export base types directly from the single upstream owner (`axioma-core`).
pub use erp_sdk_core::{BusinessDate, PrefixedUlid, QtyMicro, QtyScaled11};

pub use agent_index::{
    AgentArticleRef, AgentDeclaredTool, AgentIndexEntry, AgentIndexError, AgentIndexSnapshot,
    AgentInvocationLog, AgentPermittedAction, AgentSearchRequest, AgentSearchResponse,
    AgentToolStatus, DEFAULT_INSPECT_TOOL_NAME, McpToolCatalog, build_agent_index_from_docs,
    evaluate_agent_record, search_agent_index, validate_agent_index_entry,
    validate_agent_index_snapshot,
};
pub use compatibility::{CompatibilityDecision, CompatibilityPair, evaluate_compatibility_pair};
pub use docs_index::{
    COMPATIBLE_A2_RU_ORDER_URI, CliProfileMetadata, ConditionalExamplesRef, DocsArticleLink,
    DocsConsumerBaselineRef, DocsExampleLink, DocsIndexEntry, DocsIndexError,
    DocsIndexPublishRejection, DocsIndexSnapshot, DocsSchemaLink, DocsUpstreamErpSdkRef,
    ENT_ORDER_SAVE_ABILITY, ENT_ORDER_SAVE_COMMAND, OrderAddFieldWorkflow, SamplePMetadata,
    VerifiedSourceFragment, canonical_docs_snapshot_sha256, extract_verified_snippet,
    publish_docs_candidate, search_docs_entries, sha256_hex, validate_docs_index_entry,
};
pub use sales_order::{
    ContractError, ECONOMIC_DATE_DESCRIPTOR, EconomicDateFieldDescriptor, MAX_SALES_ORDER_LINES,
    SALES_ORDER_CONTRACT_DESCRIPTOR, SALES_ORDER_MAX_YEAR, SALES_ORDER_MIN_YEAR,
    SalesOrderContractDescriptor, SalesOrderDraftDto, SalesOrderLineDto, ValidatedSalesOrderDraft,
    exact_qty_micro, validate_economic_date,
};

/// Owner of the contract descriptors and DTO shapes in this repository.
pub const CONTRACT_OWNER: &str = "aifina-sdk";

/// Single owner of the underlying scalar types (`BusinessDate`, `QtyScaled11`, `PrefixedUlid`).
pub const BASE_TYPE_OWNER: &str = "axioma-core";

/// Effective upstream revision checked against Cargo.toml, Cargo.lock and versions.toml.
pub const RESOLVED_ERP_SDK_REV: &str = env!("ERP_SDK_REV");

/// Frozen sales-order v1 compatibility fixture used by [`evaluate_compatibility_pair`].
pub const UPSTREAM_ERP_SDK_REV: &str = "4f8a044b08d43077ac7f4514da4ce864873b2046";

/// Upstream `erp-sdk` crate version paired with [`UPSTREAM_ERP_SDK_REV`].
pub const UPSTREAM_ERP_SDK_CRATE_VERSION: &str = "0.2.0";

/// Upstream `erp-sdk` release-train BoM label (`versions.toml`).
pub const UPSTREAM_ERP_SDK_KIT_LABEL: &str = "0.2.0-dev";

/// Upstream `erp-sdk` `versions.toml` SHA-256 verified against `erp-sdk@4f8a044b08d4` and `a1710bb`.
pub const UPSTREAM_VERSIONS_TOML_SHA256: &str =
    "ffdc1fed9f72cec1d47b686305247ce709a147e9eadd738ff66d0f0590799ac2";

/// Upstream `erp-sdk` manifest kit revision accepted in G19a+G19b.
pub const UPSTREAM_MANIFEST_KIT_REV: &str = "a1710bb2b8c401313eff983d3a1bdef016c19c2a";

/// Unchanged reference consumer commit SHA (`aifina`).
pub const CONSUMER_BASELINE_REV: &str = "455fb1e0a33e6ef9c99574444cbfaa47f9718092";

/// Unchanged reference consumer `Cargo.lock` SHA-256 (`aifina@455fb1e0a33e`).
pub const CONSUMER_BASELINE_LOCK_SHA256: &str =
    "df9211c0adbcc096adae968c4793fd78c68b76ab7973d1af53f645b71d0faa2a";

/// Contract schema version for `ent_sales_order`.
pub const SALES_ORDER_CONTRACT_VERSION: u32 = 1;
