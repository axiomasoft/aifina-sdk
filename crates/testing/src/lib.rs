//! Testing harness, fixtures, and contract conformance assertions for `aifina-sdk` modules.

#![forbid(unsafe_code)]

pub mod assertions;
pub mod fixtures;
pub mod harness;

pub use assertions::{
    assert_event_contract_conformance, assert_fail_closed_authz, assert_idempotency_conformance,
    assert_manifest_conformance, assert_ui_slot_security,
};
pub use fixtures::TestActorBuilder;
pub use harness::{SpyEventSubscriber, TestHost, TestHostBuilder};
