//! Verifies the backend-agnostic domain ports compliance suite on the in-memory sandbox.

use std::sync::Arc;

use aifina_sdk::erp_sdk_core::OrgId;
use aifina_sdk::erp_sdk_runtime::block_on_sync;
use aifina_sdk_testing::{
    ComplianceSuitePorts, TestActorBuilder, TestHost, run_domain_ports_compliance_suite,
};

#[test]
fn compliance_suite_passes_on_in_memory_sandbox() -> Result<(), Box<dyn std::error::Error>> {
    let (mut ctx_a, snap_a) = TestActorBuilder::owner().build_pair();
    ctx_a.org_id = OrgId::from_parts(1_700_000_000_000, 0, 1);
    let (mut ctx_b, _snap_b) = TestActorBuilder::owner().build_pair();
    ctx_b.org_id = OrgId::from_parts(1_700_000_000_000, 0, 2);
    let harness = TestHost::builder(snap_a).build_and_boot()?;

    let ports = ComplianceSuitePorts {
        custom_catalogs: Arc::clone(&harness.custom_catalogs) as _,
        documents: Arc::clone(&harness.documents) as _,
        ledger: Arc::clone(&harness.ledger) as _,
        accumulation_registers: Arc::clone(&harness.accumulation_registers) as _,
        info_registers: Arc::clone(&harness.info_registers) as _,
        calculation_registers: Arc::clone(&harness.calculation_registers) as _,
        settings: Arc::clone(&harness.settings) as _,
        derivations: Arc::clone(&harness.derivations) as _,
        outbox: Arc::clone(&harness.outbox_publisher) as _,
        tx_manager: Arc::clone(&harness.tx_manager) as _,
        ctx_org_a: ctx_a,
        ctx_org_b: ctx_b,
    };

    block_on_sync(run_domain_ports_compliance_suite(&ports))?;
    Ok(())
}
