//! Document lifecycle invariants across the host, workflow and atomic sandbox.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use aifina_sdk::prelude::*;
use aifina_sdk_testing::{TestActorBuilder, TestHost};
use erp_sdk_runtime::block_on_sync;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const KIND: &str = "stock.receipt";
const ILLEGAL: &str = "axioma.workflow.illegal_transition";
const CONFLICT: &str = "aifina.concurrency.version_conflict";

fn fixture() -> TestResult<(TestHost, TenantCtx, DocumentRecord)> {
    let (ctx, snapshot) = TestActorBuilder::owner().build_pair();
    let host = TestHost::builder(snapshot).build_and_boot()?;
    let draft = DocumentDraft {
        id: None,
        expected_version: None,
        doc_kind: KIND.into(),
        economic_date: BusinessDate::new(2026, 6, 1)?,
        party_id: None,
        currency: CurrencyCode::USD,
        total: Money::new(100, CurrencyCode::USD)?,
        required_capability: None,
        header: serde_json::json!({}),
        lines: vec![],
    };
    let doc = block_on_sync(host.documents.save_draft(&ctx, draft))?;
    Ok((host, ctx, doc))
}

fn rejected<T>(result: Result<T, ProblemDetails>, status: u16, code: &str) {
    let error = result.err();
    assert_eq!(
        error.as_ref().map(|e| (e.status, e.code.as_str())),
        Some((status, code))
    );
}

#[test]
fn approval_route_and_host_clock_govern_lifecycle_events() -> TestResult {
    use DocumentStatus::*;
    let (sandbox, ctx, doc) = fixture()?;
    let route = ApprovalGraph::new(vec![ApprovalNode {
        id: "manager".into(),
        approver_role: "manager".into(),
        sla_ms: 60_000,
        next: vec![],
        escalate_to: None,
    }])?;
    let module = AifinaModuleBuilder::new("ext.stock", "1.0.0")
        .name("Stock")
        .document(DocumentBuilder::new(KIND, "Receipt").build()?)
        .approval_route(KIND, route)
        .build()?;
    let now = 1_798_876_800_123;
    let host = AifinaHost::builder()
        .with_clock(Arc::new(move || now))
        .with_aifina_module(Arc::new(module))
        .with_outbox(sandbox.outbox.clone())
        .with_inbox(sandbox.inbox.clone())
        .build()?;
    let di = host.services();
    di.register_default::<dyn DocumentStorePort>("domain.documents", sandbox.documents.clone())?;
    di.register_default::<dyn DocumentDerivationPort>(
        "domain.derivations",
        sandbox.derivations.clone(),
    )?;
    di.register_default::<dyn DomainTxManagerPort>(
        "domain.tx_manager",
        sandbox.tx_manager.clone(),
    )?;
    host.event_bus()
        .register_subscriber(None, sandbox.spy_events.clone())?;
    let engine = host.lifecycle_engine()?.with_expected_doc_kind(KIND);
    assert!(engine.approval_route_for(KIND).is_some());
    assert!(engine.approval_route_for("stock.issue").is_none());
    let id = &doc.id;
    block_on_sync(async {
        rejected(
            engine.post_document(&ctx, id, 1, "post").await,
            409,
            "aifina.workflow.approval_required",
        );
        rejected(engine.submit_for_approval(&ctx, id, 1).await, 409, ILLEGAL);
        rejected(engine.approve_document(&ctx, id, 1).await, 409, ILLEGAL);
        rejected(engine.return_to_draft(&ctx, id, 1).await, 409, ILLEGAL);
        let validated = engine.validate_document(&ctx, id, 1).await?;
        assert_eq!((validated.status, validated.version), (Validated, 2));
        rejected(engine.validate_document(&ctx, id, 2).await, 409, ILLEGAL);
        rejected(
            engine.post_document(&ctx, id, 2, "post").await,
            409,
            "aifina.workflow.approval_required",
        );
        let submitted = engine.submit_for_approval(&ctx, id, 2).await?;
        assert_eq!((submitted.status, submitted.version), (InApproval, 3));
        rejected(engine.archive_document(&ctx, id, 3).await, 409, ILLEGAL);
        let draft = engine.return_to_draft(&ctx, id, 3).await?;
        assert_eq!((draft.status, draft.version), (Draft, 4));
        engine.validate_document(&ctx, id, 4).await?;
        engine.submit_for_approval(&ctx, id, 5).await?;
        let approved = engine.approve_document(&ctx, id, 6).await?;
        assert_eq!((approved.status, approved.version), (Approved, 7));
        let posted = engine.post_document(&ctx, id, 7, "post").await?;
        assert_eq!(posted.document.status, Posted);
        // Reversal fails closed when DocumentDerivationPort is absent.
        let no_deriv =
            DocumentLifecycleEngine::new(sandbox.documents.clone(), sandbox.tx_manager.clone());
        rejected(
            no_deriv
                .reverse_document(&ctx, id, 8, doc.economic_date, "no-deriv")
                .await,
            503,
            "aifina.sdk.port_missing",
        );
        let reversed = engine
            .reverse_document(&ctx, id, 8, doc.economic_date, "reverse")
            .await?;
        assert_eq!(reversed.document.status, Reversed);
        let archived = engine.archive_document(&ctx, id, 9).await?;
        assert_eq!((archived.status, archived.version), (Archived, 10));
        Ok::<_, ProblemDetails>(())
    })?;
    let events = sandbox.outbox_publisher.events_for(&ctx);
    assert!(
        sandbox.outbox.events().is_empty(),
        "lifecycle engine must enqueue through the domain tx outbox only once"
    );
    assert!(sandbox.spy_events.captured().is_empty());
    let expected = [
        "validated",
        "submitted_for_approval",
        "returned_to_draft",
        "validated",
        "submitted_for_approval",
        "approved",
        "posted",
        "reversed",
        "archived",
    ];
    assert_eq!(events.len(), expected.len());
    for (event, name) in events.iter().zip(expected) {
        assert_eq!(event.meta.event_type, format!("aifina.document.{name}"));
        assert_eq!(event.meta.occurred_at_utc_ms, now);
        assert_eq!(event.payload["documentId"], id.to_string());
    }
    Ok(())
}

#[derive(Default)]
struct StockHook {
    fail_at: Option<&'static str>,
    calls: AtomicUsize,
    reversal_barrier: Option<Barrier>,
}

impl StockHook {
    fn check(&self, stage: &str) -> Result<(), ProblemDetails> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.fail_at == Some(stage) {
            return Err(aifina_problem(stage, 422, "hook rejected document"));
        }
        Ok(())
    }
}

impl DocumentPostingHook for StockHook {
    fn hook_id(&self) -> &str {
        "stock.receipt.posting"
    }

    fn doc_kinds(&self) -> &[String] {
        static KINDS: std::sync::LazyLock<[String; 1]> = std::sync::LazyLock::new(|| [KIND.into()]);
        &*KINDS
    }

    fn before_validate<'a>(
        &'a self,
        _: &'a PostingContext,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async { self.check("before_validate") })
    }

    fn on_unpost<'a>(&'a self, _: &'a PostingContext) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async {
            if let Some(barrier) = &self.reversal_barrier {
                barrier.wait();
            }
            self.check("on_unpost")
        })
    }

    fn build_posting_plan<'a>(
        &'a self,
        ctx: &'a PostingContext,
    ) -> BoxFuture<'a, Result<PostingCommitPlan, ProblemDetails>> {
        Box::pin(async move {
            self.check("build_posting_plan")?;
            let leg = |seq, account: &str, side| -> Result<_, ProblemDetails> {
                Ok(LedgerLeg {
                    line_id: PrefixedUlid::from_parts("jln", 1, 0, seq)
                        .map_err(|e| aifina_problem("id", 422, e.to_string()))?,
                    account_code: account.into(),
                    side,
                    amount: Money::new(100, CurrencyCode::USD)
                        .map_err(|e| aifina_problem("amount", 422, e.to_string()))?,
                    memo: "Receipt".into(),
                    dimensions: BTreeMap::new(),
                })
            };
            Ok(PostingCommitPlan {
                document_id: ctx.document_id.clone(),
                doc_kind: ctx.doc_kind.clone(),
                economic_date: ctx.economic_date,
                ledger_legs: vec![
                    leg(1, "41", PostingSide::Debit)?,
                    leg(2, "60", PostingSide::Credit)?,
                ],
                accumulation_deltas: vec![AccumulationDelta {
                    register_key: "stock".into(),
                    sign: RegisterSign::Receipt,
                    dimensions: BTreeMap::new(),
                    money_deltas: BTreeMap::new(),
                    qty_deltas: BTreeMap::from([("qty".into(), QtyMicro(7))]),
                }],
                info_writes: vec![InfoRegisterWrite {
                    register_key: "prices".into(),
                    valid_from: ctx.economic_date,
                    dimensions: BTreeMap::new(),
                    values: BTreeMap::from([("price".into(), 100.into())]),
                }],
                document_links: vec![],
            })
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct State {
    document: Option<DocumentRecord>,
    ledger: Vec<TrialBalanceRow>,
    stock: Vec<AccumulationTurnoverRow>,
    prices: Vec<InfoRegisterEntry>,
    outbox: Vec<EventEnvelope>,
    published: Vec<EventEnvelope>,
}

fn state(host: &TestHost, ctx: &TenantCtx, doc: &DocumentRecord) -> TestResult<State> {
    let date = doc.economic_date;
    let stock = AccumulationTurnoverQuery {
        register_key: "stock".into(),
        from_date: date,
        to_date: date,
        dimension_filter: BTreeMap::new(),
    };
    let prices = InfoRegisterQuery {
        register_key: "prices".into(),
        as_of: date,
        dimension_filter: BTreeMap::new(),
    };
    Ok(State {
        document: block_on_sync(host.documents.get_document(ctx, &doc.id))?,
        ledger: block_on_sync(host.ledger.get_trial_balance(ctx, date, date))?,
        stock: block_on_sync(host.accumulation_registers.query_turnovers(ctx, stock))?,
        prices: block_on_sync(host.info_registers.slice_last(ctx, prices))?,
        outbox: host.outbox_publisher.events_for(ctx),
        published: host.spy_events.captured(),
    })
}

#[test]
fn kind_and_version_checks_precede_hooks_and_writes() -> TestResult {
    let (host, ctx, doc) = fixture()?;
    let hook = Arc::new(StockHook::default());
    let engine = host.lifecycle_engine()?;
    engine.register_hook(hook.clone())?;
    let before = state(&host, &ctx, &doc)?;
    let validate = |v| block_on_sync(engine.validate_document(&ctx, &doc.id, v));
    rejected(validate(0), 422, "aifina.validation.invalid_version");
    rejected(validate(2), 409, CONFLICT);
    let other = engine.with_expected_doc_kind("stock.issue");
    for version in [1, 2] {
        rejected(
            block_on_sync(other.validate_document(&ctx, &doc.id, version)),
            404,
            "aifina.document.not_found",
        );
    }
    assert_eq!(hook.calls.load(Ordering::Relaxed), 0);
    assert_eq!(state(&host, &ctx, &doc)?, before);
    Ok(())
}

#[test]
fn hook_failures_preserve_all_committed_state() -> TestResult {
    let (host, ctx, doc) = fixture()?;
    let id = &doc.id;
    let engine = host.lifecycle_engine()?;
    engine.register_hook(Arc::new(StockHook::default()))?;
    let failing = |stage| -> TestResult<_> {
        let engine = host.lifecycle_engine()?;
        engine.register_hook(Arc::new(StockHook {
            fail_at: Some(stage),
            ..StockHook::default()
        }))?;
        Ok(engine)
    };
    let before = state(&host, &ctx, &doc)?;
    let invalid = failing("before_validate")?;
    rejected(
        block_on_sync(invalid.validate_document(&ctx, id, 1)),
        422,
        "before_validate",
    );
    assert_eq!(state(&host, &ctx, &doc)?, before);
    block_on_sync(engine.validate_document(&ctx, id, 1))?;
    let before = state(&host, &ctx, &doc)?;
    for stage in ["before_validate", "build_posting_plan"] {
        rejected(
            block_on_sync(failing(stage)?.post_document(&ctx, id, 2, "post")),
            422,
            stage,
        );
        assert_eq!(state(&host, &ctx, &doc)?, before);
    }
    block_on_sync(engine.post_document(&ctx, id, 2, "post"))?;
    let before = state(&host, &ctx, &doc)?;
    let blocked = failing("on_unpost")?;
    rejected(
        block_on_sync(blocked.reverse_document(&ctx, id, 3, doc.economic_date, "rev")),
        422,
        "on_unpost",
    );
    assert_eq!(state(&host, &ctx, &doc)?, before);
    Ok(())
}

#[test]
fn concurrent_reversals_compensate_journal_and_stock_exactly_once() -> TestResult {
    let (host, ctx, doc) = fixture()?;
    let id = &doc.id;
    let date = doc.economic_date;
    let engine = host.lifecycle_engine()?.with_expected_doc_kind(KIND);
    engine.register_hook(Arc::new(StockHook {
        reversal_barrier: Some(Barrier::new(2)),
        ..StockHook::default()
    }))?;
    block_on_sync(engine.validate_document(&ctx, id, 1))?;
    let posted = block_on_sync(engine.post_document(&ctx, id, 2, "shared"))?;
    assert!(posted.journal_entry_id.is_some());
    // Both calls have read Posted v3 when they meet inside on_unpost.
    let reverse = |key| block_on_sync(engine.reverse_document(&ctx, id, 3, date, key));
    let (a, b) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| reverse("shared"));
        let b = reverse("shared");
        (worker.join(), b)
    });
    let winner = match (a.map_err(|_| "reversal thread panicked")?, b) {
        (Ok(w), Err(e)) | (Err(e), Ok(w)) if e.status == 409 && e.code == CONFLICT => w,
        other => return Err(format!("unexpected reversal results {other:?}").into()),
    };
    assert!(winner.journal_entry_id.is_some());
    assert_ne!(winner.journal_entry_id, posted.journal_entry_id);
    assert_eq!(
        (winner.document.status, winner.document.version),
        (DocumentStatus::Reversed, 4)
    );
    let retry = host.lifecycle_engine()?;
    rejected(
        block_on_sync(retry.reverse_document(&ctx, id, 3, date, "shared")),
        409,
        CONFLICT,
    );
    rejected(
        block_on_sync(retry.reverse_document(&ctx, id, 4, date, "again")),
        409,
        ILLEGAL,
    );
    let after = state(&host, &ctx, &doc)?;
    assert_eq!(after.document, Some(winner.document));
    assert_eq!(after.ledger.len(), 2);
    for row in after.ledger {
        assert_eq!(
            (row.debit_turnover.minor, row.credit_turnover.minor),
            (100, 100)
        );
    }
    assert_eq!(after.stock.len(), 1);
    assert_eq!(after.stock[0].qty_receipts["qty"], QtyMicro(7));
    assert_eq!(after.stock[0].qty_expenses["qty"], QtyMicro(7));
    assert_eq!(after.outbox.len(), 3);
    assert_eq!(after.outbox[2].meta.event_type, "aifina.document.reversed");
    assert!(host.outbox.events().is_empty());
    assert!(after.published.is_empty());
    Ok(())
}

#[test]
fn malformed_cutoff_never_unlocks_an_organization() -> TestResult {
    let (host, ctx, doc) = fixture()?;
    let engine = host.lifecycle_engine()?;
    let validated = block_on_sync(engine.validate_document(&ctx, &doc.id, doc.version))?;
    block_on_sync(host.settings.set_setting(
        &ctx,
        "accounting.period_locked_through",
        serde_json::json!(true),
        None,
        42,
    ))?;
    rejected(
        block_on_sync(engine.post_document(&ctx, &doc.id, validated.version, "malformed-cutoff")),
        500,
        "aifina.documents.invalid_period_lock",
    );
    assert_eq!(
        block_on_sync(host.documents.get_document(&ctx, &doc.id))?,
        Some(validated)
    );
    Ok(())
}

#[test]
fn derivation_submits_both_writes_to_one_commit() -> TestResult {
    struct RejectLink;
    impl DomainTxManagerPort for RejectLink {
        fn commit_atomic<'a>(
            &'a self,
            _: &'a TenantCtx,
            tx: PostingTransaction,
        ) -> BoxFuture<'a, Result<DomainTxReceipt, ProblemDetails>> {
            Box::pin(async move {
                assert_eq!(tx.derivation_links.len(), 1);
                let link = &tx.derivation_links[0];
                assert_eq!(link.relation, "derived_from");
                assert_eq!(
                    tx.upsert_document.and_then(|draft| draft.id),
                    Some(link.child_doc_id.clone())
                );
                Err(
                    ProblemDetails::from_code("test.link_conflict", "link rejected")
                        .with_status(409),
                )
            })
        }
    }
    let (host, ctx, doc) = fixture()?;
    let source = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            expected_version: None,
            doc_kind: KIND.into(),
            economic_date: doc.economic_date,
            currency: doc.currency,
            party_id: None,
            required_capability: None,
            total: doc.total,
            header: doc.header,
            lines: vec![serde_json::json!({"qty":1})],
        },
    ))?;
    let mut rules = DocumentDerivationEngine::new();
    rules.register_rule(DerivationRule {
        source_kind: KIND.into(),
        target_kind: "stock.return".into(),
        header_map: vec![],
        line_map: vec![],
        qty_field: "qty".into(),
    })?;
    let engine = DocumentLifecycleEngine::new(host.documents.clone(), Arc::new(RejectLink))
        .with_derivation_engine(Arc::new(rules));
    rejected(
        block_on_sync(engine.derive_document(
            &ctx,
            &source.id,
            "stock.return",
            source.economic_date,
            &[],
        )),
        409,
        "test.link_conflict",
    );
    let restricted = engine.with_expected_doc_kind("stock.issue");
    rejected(
        block_on_sync(restricted.derive_document(
            &ctx,
            &source.id,
            "stock.return",
            source.economic_date,
            &[],
        )),
        404,
        "aifina.document.not_found",
    );
    assert!(block_on_sync(host.derivations.list_children(&ctx, &source.id))?.is_empty());
    Ok(())
}
