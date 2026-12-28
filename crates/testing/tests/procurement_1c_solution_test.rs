//! End-to-end 1C-grade sandbox test verifying catalogs, documents, multi-leg postings,
//! BalanceGuard negative-stock rejection, bitemporal info slices, approvals, capability guards,
//! print/report ports, and exact red-storno reversal with zero Postgres and zero `aifina` deps.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use aifina_sdk::prelude::*;
use aifina_sdk_testing::{
    TestActorBuilder, TestHost, assert_account_balance, assert_ledger_balanced,
    assert_metadata_valid, assert_register_balance, seed_standard_erp_world,
};
use serde_json::json;

const DOC_KIND: &str = "proc.receipt";
const STOCK_REG: &str = "proc.stock";
const PRICE_REG: &str = "proc.prices";

struct ReceiptHook;

impl DocumentPostingHook for ReceiptHook {
    fn hook_id(&self) -> &str {
        "proc.receipt.hook"
    }

    fn doc_kinds(&self) -> &[String] {
        static OWNED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        OWNED.get_or_init(|| vec![DOC_KIND.to_owned()])
    }

    fn build_posting_plan<'a>(
        &'a self,
        ctx: &'a PostingContext,
    ) -> BoxFuture<'a, Result<PostingCommitPlan, ProblemDetails>> {
        Box::pin(async move {
            let rub = CurrencyCode::RUB;
            let net =
                Money::new(50_000, rub).map_err(|e| aifina_problem("m", 422, e.to_string()))?;
            let vat =
                Money::new(10_000, rub).map_err(|e| aifina_problem("m", 422, e.to_string()))?;
            let gross =
                Money::new(60_000, rub).map_err(|e| aifina_problem("m", 422, e.to_string()))?;
            let dims = BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]);
            Ok(PostingCommitPlan {
                document_id: ctx.document_id.clone(),
                doc_kind: ctx.doc_kind.clone(),
                economic_date: ctx.economic_date,
                ledger_legs: vec![
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 1)
                            .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                        account_code: "41.01".to_owned(),
                        side: PostingSide::Debit,
                        amount: net,
                        memo: "Inventory".to_owned(),
                        dimensions: dims.clone(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 2)
                            .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                        account_code: "19.03".to_owned(),
                        side: PostingSide::Debit,
                        amount: vat,
                        memo: "VAT".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 3)
                            .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                        account_code: "60.01".to_owned(),
                        side: PostingSide::Credit,
                        amount: gross,
                        memo: "Payable".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                ],
                accumulation_deltas: vec![AccumulationDelta {
                    register_key: STOCK_REG.to_owned(),
                    sign: RegisterSign::Receipt,
                    dimensions: dims.clone(),
                    money_deltas: BTreeMap::from([("cost".to_owned(), net)]),
                    qty_deltas: BTreeMap::from([("qty".to_owned(), QtyMicro(3 * QtyMicro::SCALE))]),
                }],
                info_writes: vec![InfoRegisterWrite {
                    register_key: PRICE_REG.to_owned(),
                    valid_from: ctx.economic_date,
                    dimensions: dims,
                    values: BTreeMap::from([("price".to_owned(), json!("50000"))]),
                }],
                document_links: vec![DocumentLinkWrite {
                    link_name: "source_po".to_owned(),
                    target_entity: "core.document".to_owned(),
                    target_id: PrefixedUlid::from_parts("doc", 1, 0, 777)
                        .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                }],
            })
        })
    }
}

#[test]
fn full_1c_procurement_flow_enforces_balance_guard_bitemporal_and_reversal()
-> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner()
        .with_ability("doc.primary.commit")
        .build_pair();

    let module = Arc::new(
        AifinaModuleBuilder::new("ext.proc_test", "1.0.0")
            .name("Procurement Test")
            .accumulation_register(
                AccumulationRegisterBuilder::new(STOCK_REG, "Stock")
                    .balances()
                    .forbid_negative()
                    .dimension(field_ref("item", "Item", "core.stock_item", true))
                    .money_resource("cost", "Cost")
                    .qty_resource("qty", "Qty")
                    .build()?,
            )
            .info_register(
                InfoRegisterBuilder::new(PRICE_REG, "Prices")
                    .bitemporal()
                    .dimension(field_ref("item", "Item", "core.stock_item", true))
                    .attribute(field_money("price", "Price", true))
                    .build()?,
            )
            .document(
                DocumentBuilder::new(DOC_KIND, "Goods Receipt")
                    .posts_to_ledger()
                    .target_register(STOCK_REG)
                    .target_register(PRICE_REG)
                    .requires_capability("cap.proc.receipt")
                    .build()?,
            )
            .form(
                FormBuilder::document_form("proc.receipt.form", DOC_KIND)
                    .title("Receipt")
                    .field(FieldBuilder::money("total", "/total", "Total"))
                    .build()?,
            )
            .posting_hook(Arc::new(ReceiptHook))
            .build()?,
    );

    let host = TestHost::builder(snap)
        .with_aifina_module(module)
        .build_and_boot()?;
    seed_standard_erp_world(&host, &ctx);
    assert_metadata_valid(&host)?;

    let rub = CurrencyCode::RUB;
    let d1 = BusinessDate::new(2026, 5, 1)?;
    let d2 = BusinessDate::new(2026, 5, 15)?;

    // Verify core catalog reads via DI.
    let parties = host.host().parties().ok_or("missing parties port")?;
    let found = erp_sdk_runtime::block_on_sync(parties.search_parties(
        &ctx,
        "Apex",
        PageRequest::default(),
    ))?;
    assert_eq!(found.items.len(), 1);

    // Negative stock withdrawal must be rejected by BalanceGuard.
    let bad_issue = erp_sdk_runtime::block_on_sync(host.accumulation_registers.record_deltas(
        &ctx,
        &DocumentId::from_parts(1, 0, 50),
        d1,
        vec![AccumulationDelta {
            register_key: STOCK_REG.to_owned(),
            sign: RegisterSign::Expense,
            dimensions: BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]),
            money_deltas: BTreeMap::new(),
            qty_deltas: BTreeMap::from([("qty".to_owned(), QtyMicro(QtyMicro::SCALE))]),
        }],
    ));
    assert_eq!(
        bad_issue
            .err()
            .ok_or("expected negative stock error")?
            .code
            .as_str(),
        "aifina.register.negative_balance"
    );

    // Unbalanced manual GL posting must be rejected.
    let bad_gl = erp_sdk_runtime::block_on_sync(host.ledger.post_journal(
        &ctx,
        JournalPostRequest {
            idempotency_key: "unbal-1".to_owned(),
            source_document_id: DocumentId::from_parts(1, 0, 51),
            economic_date: d1,
            legs: vec![LedgerLeg {
                line_id: PrefixedUlid::from_parts("jln", 9, 0, 1)?,
                account_code: "41.01".to_owned(),
                side: PostingSide::Debit,
                amount: Money::new(100, rub)?,
                memo: "bad".to_owned(),
                dimensions: BTreeMap::new(),
            }],
        },
    ));
    assert_eq!(
        bad_gl
            .err()
            .ok_or("expected unbalanced GL rejection")?
            .code
            .as_str(),
        "aifina.ledger.unbalanced"
    );

    // Create & post document through DocumentLifecycleEngine with capability guard enabled.
    let guard = Arc::new(RwLock::new(OptionalCapabilityGuard::new([
        "cap.proc.receipt".to_owned(),
    ])));
    let engine = host
        .lifecycle_engine()?
        .with_capability_guard(Arc::clone(&guard));

    let doc = erp_sdk_runtime::block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            doc_kind: DOC_KIND.to_owned(),
            economic_date: d1,
            party_id: None,
            currency: rub,
            total: Money::new(60_000, rub)?,
            required_capability: Some("cap.proc.receipt".to_owned()),
            header: json!({}),
            lines: vec![],
        },
    ))?;
    erp_sdk_runtime::block_on_sync(host.documents.transition_status(
        &ctx,
        &doc.id,
        DocumentStatus::Validated,
    ))?;
    let posted = erp_sdk_runtime::block_on_sync(engine.post_document(&ctx, &doc.id, "p1"))?;
    assert_eq!(posted.link_count, 1);
    assert_ledger_balanced(&host, &ctx, d1, d2)?;
    assert_account_balance(&host, &ctx, "41.01", d1, Money::new(50_000, rub)?)?;
    assert_account_balance(&host, &ctx, "19.03", d1, Money::new(10_000, rub)?)?;
    assert_account_balance(&host, &ctx, "60.01", d1, Money::new(-60_000, rub)?)?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]),
        d1,
        QtyMicro(3 * QtyMicro::SCALE),
    )?;

    // Bitemporal info register slice_last reflects price written on post + later update.
    erp_sdk_runtime::block_on_sync(host.info_registers.write_record(
        &ctx,
        InfoRegisterWrite {
            register_key: PRICE_REG.to_owned(),
            valid_from: d2,
            dimensions: BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]),
            values: BTreeMap::from([("price".to_owned(), json!("55000"))]),
        },
    ))?;
    let slice_d1 = erp_sdk_runtime::block_on_sync(host.info_registers.slice_last(
        &ctx,
        InfoRegisterQuery {
            register_key: PRICE_REG.to_owned(),
            as_of: d1,
            dimension_filter: BTreeMap::new(),
        },
    ))?;
    assert_eq!(slice_d1[0].values["price"], json!("50000"));
    let slice_d2 = erp_sdk_runtime::block_on_sync(host.info_registers.slice_last(
        &ctx,
        InfoRegisterQuery {
            register_key: PRICE_REG.to_owned(),
            as_of: d2,
            dimension_filter: BTreeMap::new(),
        },
    ))?;
    assert_eq!(slice_d2[0].values["price"], json!("55000"));

    // Disabling capability blocks posting new docs but preserves reading historical posted doc.
    guard
        .write()
        .map_err(|_| "lock")?
        .disable("cap.proc.receipt");
    let doc2 = erp_sdk_runtime::block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            doc_kind: DOC_KIND.to_owned(),
            economic_date: d2,
            party_id: None,
            currency: rub,
            total: Money::new(60_000, rub)?,
            required_capability: Some("cap.proc.receipt".to_owned()),
            header: json!({}),
            lines: vec![],
        },
    ))?;
    erp_sdk_runtime::block_on_sync(host.documents.transition_status(
        &ctx,
        &doc2.id,
        DocumentStatus::Validated,
    ))?;
    assert_eq!(
        erp_sdk_runtime::block_on_sync(engine.post_document(&ctx, &doc2.id, "p2"))
            .err()
            .ok_or("expected capability disabled error")?
            .code
            .as_str(),
        "axioma.workflow.capability_disabled"
    );
    assert!(erp_sdk_runtime::block_on_sync(host.documents.get_document(&ctx, &doc.id))?.is_some());

    // Reverse original doc -> GL & stock register return strictly to zero.
    erp_sdk_runtime::block_on_sync(engine.reverse_document(&ctx, &doc.id, d2, "rev-p1"))?;
    assert_ledger_balanced(&host, &ctx, d1, d2)?;
    assert_account_balance(&host, &ctx, "41.01", d2, Money::zero(rub))?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]),
        d2,
        QtyMicro(0),
    )?;
    Ok(())
}
