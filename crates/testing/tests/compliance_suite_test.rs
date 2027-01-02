//! Verifies the backend-agnostic domain ports compliance suite on the in-memory sandbox.

#![forbid(unsafe_code)]

use std::sync::Arc;

use aifina_sdk::erp_sdk_core::OrgId;
use aifina_sdk::erp_sdk_runtime::block_on_sync;
use aifina_sdk_testing::{
    ComplianceSuitePorts, ExtendedSuitePorts, TestActorBuilder, TestHost,
    run_extended_compliance_suite,
};

#[test]
fn compliance_suite_passes_on_in_memory_sandbox() -> Result<(), Box<dyn std::error::Error>> {
    let (mut ctx_a, snap_a) = TestActorBuilder::owner().build_pair();
    ctx_a.org_id = OrgId::from_parts(1_700_000_000_000, 0, 1);
    let (mut ctx_b, _snap_b) = TestActorBuilder::owner().build_pair();
    ctx_b.org_id = OrgId::from_parts(1_700_000_000_000, 0, 2);
    let harness = TestHost::builder(snap_a).build_and_boot()?;
    let outbox = Arc::clone(&harness.outbox_publisher);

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
        outbox_count: Arc::new(move |ctx| {
            let count = outbox.events_for(ctx).len() as u64;
            Box::pin(async move { Ok(count) })
        }),
        tx_manager: Arc::clone(&harness.tx_manager) as _,
        ctx_org_a: ctx_a,
        ctx_org_b: ctx_b,
    };

    let extra = ExtendedSuitePorts {
        orgs: Arc::clone(&harness.orgs) as _,
        parties: Arc::clone(&harness.parties) as _,
        stock: Arc::clone(&harness.stock) as _,
        accounts: Arc::clone(&harness.accounts) as _,
        currency_rates: Arc::clone(&harness.currency_rates) as _,
        reports: Arc::clone(&harness.reports) as _,
        print_forms: Arc::clone(&harness.print_forms) as _,
    };
    block_on_sync(run_extended_compliance_suite(&extra, &ports))?;
    Ok(())
}

#[test]
fn failed_transaction_preserves_concurrent_writes() -> Result<(), Box<dyn std::error::Error>> {
    use std::collections::BTreeMap;
    use std::sync::Barrier;

    use aifina_sdk::prelude::*;

    let (ctx, snapshot) = TestActorBuilder::owner().build_pair();
    let host = TestHost::builder(snapshot).build_and_boot()?;
    let docs = &host.documents;
    let manager = &host.tx_manager;
    let date = BusinessDate::new(2026, 3, 1)?;
    let draft = DocumentDraft {
        id: None,
        expected_version: None,
        doc_kind: "comp.test_doc".to_owned(),
        economic_date: date,
        party_id: None,
        currency: CurrencyCode::USD,
        total: Money::new(100, CurrencyCode::USD)?,
        required_capability: None,
        header: serde_json::json!({}),
        lines: vec![],
    };
    let original = block_on_sync(docs.save_draft(&ctx, draft.clone()))?;
    let failing = PostingTransaction {
        transition_status: Some(DocumentStatusTransition::new(
            original.id.clone(),
            original.status,
            original.version,
            DocumentStatus::Validated,
        )),
        accumulation_deltas: vec![(
            original.id.clone(),
            date,
            vec![AccumulationDelta {
                register_key: "comp.stock".to_owned(),
                sign: RegisterSign::Expense,
                dimensions: BTreeMap::new(),
                money_deltas: BTreeMap::new(),
                qty_deltas: BTreeMap::from([("qty".to_owned(), QtyMicro(1))]),
            }],
        )],
        ..PostingTransaction::default()
    };

    // Sandbox futures complete in one poll. Use separate threads to exercise
    // overlapping execution, including the standalone port and a second commit.
    let start = Barrier::new(3);
    let (failed, standalone, committed) = std::thread::scope(|scope| {
        let abort = scope.spawn(|| {
            start.wait();
            block_on_sync(manager.commit_atomic(&ctx, failing))
        });
        let save = scope.spawn(|| {
            start.wait();
            block_on_sync(docs.save_draft(&ctx, draft.clone()))
        });
        start.wait();
        let other = block_on_sync(manager.commit_atomic(
            &ctx,
            PostingTransaction {
                upsert_document: Some(draft.clone()),
                ..PostingTransaction::default()
            },
        ));
        (abort.join(), save.join(), other)
    });
    let failure = failed
        .map_err(|_| "transaction thread panicked")?
        .err()
        .ok_or("expected rollback")?;
    assert_eq!(
        (failure.status, failure.code.as_str()),
        (409, "aifina.register.negative_balance")
    );
    let standalone = standalone.map_err(|_| "save thread panicked")??;
    let committed = committed?.document.ok_or("missing committed document")?;
    assert_ne!(standalone.id, committed.id);
    for expected in [original, standalone, committed] {
        assert_eq!(
            block_on_sync(docs.get_document(&ctx, &expected.id))?,
            Some(expected)
        );
    }

    // Barrier-synchronized two-thread race on the SAME Validated v2 document.
    let race_draft = block_on_sync(docs.save_draft(&ctx, draft))?;
    let validated = block_on_sync(docs.transition_status(
        &ctx,
        DocumentStatusTransition::new(
            race_draft.id.clone(),
            DocumentStatus::Draft,
            race_draft.version,
            DocumentStatus::Validated,
        ),
    ))?;
    let post = DocumentStatusTransition::new(
        validated.id.clone(),
        DocumentStatus::Validated,
        validated.version,
        DocumentStatus::Posted,
    );
    let race_barrier = Barrier::new(2);
    let (r1, r2) = std::thread::scope(|scope| {
        let t1 = scope.spawn(|| {
            race_barrier.wait();
            block_on_sync(docs.transition_status(&ctx, post.clone()))
        });
        race_barrier.wait();
        let r2 = block_on_sync(docs.transition_status(&ctx, post.clone()));
        (t1.join(), r2)
    });
    let r1 = r1.map_err(|_| "cas race thread panicked")?;
    let winner = match (r1, r2) {
        (Ok(w), Err(l)) | (Err(l), Ok(w))
            if l.status == 409 && l.code == "aifina.concurrency.version_conflict" =>
        {
            w
        }
        other => return Err(format!("expected 1 winner + 1 409 conflict, got {other:?}").into()),
    };
    assert_eq!((winner.status, winner.version), (DocumentStatus::Posted, 3));
    assert_eq!(
        block_on_sync(docs.get_document(&ctx, &winner.id))?.as_ref(),
        Some(&winner)
    );
    Ok(())
}
