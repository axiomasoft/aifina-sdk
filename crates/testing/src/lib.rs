//! Testing harness, full in-memory 1C sandbox, fixtures, and contract conformance assertions
//! for `aifina-sdk` modules.

#![forbid(unsafe_code)]

pub mod assertions;
pub mod fixtures;
pub mod harness;
pub mod sandbox;

pub use assertions::{
    assert_account_balance, assert_event_contract_conformance, assert_fail_closed_authz,
    assert_idempotency_conformance, assert_ledger_balanced, assert_manifest_conformance,
    assert_metadata_valid, assert_register_balance, assert_ui_slot_security,
};
pub use fixtures::{TestActorBuilder, seed_standard_erp_world};
pub use harness::{SpyEventSubscriber, TestHost, TestHostBuilder};
pub use sandbox::{
    InMemoryAccountPlan, InMemoryAccumulationRegister, InMemoryAssetDirectory,
    InMemoryCurrencyRates, InMemoryCustomCatalogStore, InMemoryDocumentStore, InMemoryInfoRegister,
    InMemoryLedgerStore, InMemoryOrgDirectory, InMemoryPartyDirectory, InMemoryPrintRenderer,
    InMemoryReportEngine, InMemoryStockCatalog, InMemoryTaxCalculator, InMemoryTreasuryStore,
};
