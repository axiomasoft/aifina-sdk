//! Six realistic end-to-end 1C user journeys exercising the entire Layer 1 (`erp-sdk`) +
//! Layer 2 (`aifina-sdk`) stack through `TestHost` with zero database and zero HTTP dependencies.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use aifina_sdk::prelude::*;
use aifina_sdk_testing::{
    TestActorBuilder, TestHost, assert_account_balance, assert_ledger_balanced,
    assert_metadata_valid, assert_register_balance,
};
use erp_sdk_core::PrefixedUlid;
use erp_sdk_metadata::{
    AggregateSpec, CompareOp, FieldRef, FilterExpr, FilterValue, QueryAggregateOp, QuerySourceSpec,
    VirtualTableKind,
};
use erp_sdk_runtime::block_on_sync;
use serde_json::json;

const STOCK_REG: &str = "erp.stock";
const PRICE_REG: &str = "erp.prices";
const DOC_PO: &str = "erp.purchase_order";
const DOC_GR: &str = "erp.goods_receipt";
const DOC_SALE: &str = "erp.sales_invoice";

struct GoodsReceiptHook;

impl DocumentPostingHook for GoodsReceiptHook {
    fn hook_id(&self) -> &str {
        "erp.gr.hook"
    }

    fn doc_kinds(&self) -> &[String] {
        static KINDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        KINDS.get_or_init(|| vec![DOC_GR.to_owned()])
    }

    fn build_posting_plan<'a>(
        &'a self,
        ctx: &'a PostingContext,
    ) -> BoxFuture<'a, Result<PostingCommitPlan, ProblemDetails>> {
        Box::pin(async move {
            let rub = CurrencyCode::RUB;
            let gross_minor = ctx.payload["total"]["minor"]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or_else(|| aifina_problem("bad_total", 422, "missing total.minor"))?;
            let gross = Money::new(gross_minor, rub)
                .map_err(|e| aifina_problem("bad_money", 422, e.to_string()))?;
            let tax_q = compute_tax_amount(
                gross,
                RationalRate::new(20, 100)
                    .map_err(|e| aifina_problem("bad_rate", 422, e.to_string()))?,
                true,
                RoundingMode::HalfUp,
            )?;
            let qty_raw = ctx.payload["lines"][0]["qty_micro"]
                .as_i64()
                .unwrap_or(QtyMicro::SCALE);
            let sku = ctx.payload["lines"][0]["sku"]
                .as_str()
                .unwrap_or("SKU-1")
                .to_owned();
            let dims = BTreeMap::from([("item".to_owned(), sku)]);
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
                        amount: tax_q.net,
                        memo: "Goods received".to_owned(),
                        dimensions: dims.clone(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 2)
                            .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                        account_code: "19.03".to_owned(),
                        side: PostingSide::Debit,
                        amount: tax_q.tax,
                        memo: "Input VAT".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 3)
                            .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                        account_code: "60.01".to_owned(),
                        side: PostingSide::Credit,
                        amount: tax_q.gross,
                        memo: "Supplier payable".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                ],
                accumulation_deltas: vec![AccumulationDelta {
                    register_key: STOCK_REG.to_owned(),
                    sign: RegisterSign::Receipt,
                    dimensions: dims.clone(),
                    money_deltas: BTreeMap::from([("cost".to_owned(), tax_q.net)]),
                    qty_deltas: BTreeMap::from([("qty".to_owned(), QtyMicro(qty_raw))]),
                }],
                info_writes: vec![InfoRegisterWrite {
                    register_key: PRICE_REG.to_owned(),
                    valid_from: ctx.economic_date,
                    dimensions: dims,
                    values: BTreeMap::from([("unit_price".to_owned(), json!(tax_q.net.minor))]),
                }],
                document_links: vec![],
            })
        })
    }
}

struct SalesInvoiceHook;

impl DocumentPostingHook for SalesInvoiceHook {
    fn hook_id(&self) -> &str {
        "erp.sale.hook"
    }

    fn doc_kinds(&self) -> &[String] {
        static KINDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        KINDS.get_or_init(|| vec![DOC_SALE.to_owned()])
    }

    fn build_posting_plan<'a>(
        &'a self,
        ctx: &'a PostingContext,
    ) -> BoxFuture<'a, Result<PostingCommitPlan, ProblemDetails>> {
        Box::pin(async move {
            let rub = CurrencyCode::RUB;
            let gross_minor = ctx.payload["total"]["minor"]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or_else(|| aifina_problem("bad_total", 422, "missing total.minor"))?;
            let cogs_minor = ctx.payload["header"]["cogsMinor"].as_i64().unwrap_or(0);
            let qty_raw = ctx.payload["lines"][0]["qty_micro"]
                .as_i64()
                .unwrap_or(QtyMicro::SCALE);
            let sku = ctx.payload["lines"][0]["sku"]
                .as_str()
                .unwrap_or("SKU-1")
                .to_owned();
            let revenue = Money::new(gross_minor, rub)
                .map_err(|e| aifina_problem("bad_money", 422, e.to_string()))?;
            let cogs = Money::new(cogs_minor, rub)
                .map_err(|e| aifina_problem("bad_money", 422, e.to_string()))?;
            let dims = BTreeMap::from([("item".to_owned(), sku)]);
            let mut legs = vec![
                LedgerLeg {
                    line_id: PrefixedUlid::from_parts("jln", 2, 0, 1)
                        .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                    account_code: "62.01".to_owned(),
                    side: PostingSide::Debit,
                    amount: revenue,
                    memo: "Customer receivable".to_owned(),
                    dimensions: BTreeMap::new(),
                },
                LedgerLeg {
                    line_id: PrefixedUlid::from_parts("jln", 2, 0, 2)
                        .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                    account_code: "90.01".to_owned(),
                    side: PostingSide::Credit,
                    amount: revenue,
                    memo: "Sales revenue".to_owned(),
                    dimensions: BTreeMap::new(),
                },
            ];
            if cogs_minor > 0 {
                legs.push(LedgerLeg {
                    line_id: PrefixedUlid::from_parts("jln", 2, 0, 3)
                        .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                    account_code: "90.02".to_owned(),
                    side: PostingSide::Debit,
                    amount: cogs,
                    memo: "COGS".to_owned(),
                    dimensions: dims.clone(),
                });
                legs.push(LedgerLeg {
                    line_id: PrefixedUlid::from_parts("jln", 2, 0, 4)
                        .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                    account_code: "41.01".to_owned(),
                    side: PostingSide::Credit,
                    amount: cogs,
                    memo: "Inventory issued".to_owned(),
                    dimensions: dims.clone(),
                });
            }
            Ok(PostingCommitPlan {
                document_id: ctx.document_id.clone(),
                doc_kind: ctx.doc_kind.clone(),
                economic_date: ctx.economic_date,
                ledger_legs: legs,
                accumulation_deltas: vec![AccumulationDelta {
                    register_key: STOCK_REG.to_owned(),
                    sign: RegisterSign::Expense,
                    dimensions: dims,
                    money_deltas: BTreeMap::from([("cost".to_owned(), cogs)]),
                    qty_deltas: BTreeMap::from([("qty".to_owned(), QtyMicro(qty_raw))]),
                }],
                info_writes: vec![],
                document_links: vec![],
            })
        })
    }
}

fn build_erp_module(
    with_patch: bool,
) -> Result<Arc<BuiltAifinaModule>, Box<dyn std::error::Error>> {
    let mut b = AifinaModuleBuilder::new("erp.core_journeys", "1.0.0")
        .name("Core 1C Journeys")
        .trust_tier(TrustTier::FirstParty)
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
                .attribute(field_money("unit_price", "Price", true))
                .build()?,
        )
        .document(
            DocumentBuilder::new(DOC_PO, "Purchase Order")
                .numbering("PO-", true, NumberResetScope::Yearly, 5)
                .build()?,
        )
        .document(
            DocumentBuilder::new(DOC_GR, "Goods Receipt")
                .numbering("GR-", true, NumberResetScope::Yearly, 5)
                .posts_to_ledger()
                .target_register(STOCK_REG)
                .target_register(PRICE_REG)
                .build()?,
        )
        .document(
            DocumentBuilder::new(DOC_SALE, "Sales Invoice")
                .numbering("SI-", true, NumberResetScope::Yearly, 5)
                .posts_to_ledger()
                .target_register(STOCK_REG)
                .build()?,
        )
        .approval_route(
            DOC_PO,
            ApprovalGraph::new(vec![
                ApprovalNode {
                    id: "buyer".to_owned(),
                    approver_role: "buyer".to_owned(),
                    sla_ms: 3_600_000,
                    next: vec!["cfo".to_owned()],
                    escalate_to: None,
                },
                ApprovalNode {
                    id: "cfo".to_owned(),
                    approver_role: "cfo".to_owned(),
                    sla_ms: 3_600_000,
                    next: vec![],
                    escalate_to: None,
                },
            ])?,
        )
        .posting_hook(Arc::new(GoodsReceiptHook))
        .posting_hook(Arc::new(SalesInvoiceHook))
        .nav_item(
            "erp.sales_nav",
            AifinaNavGroup::Operations,
            "Sales",
            "/sales",
            Some("receipt"),
            10,
            AccessRequirement::require_ability("doc.primary.read"),
        )
        .ui_slot_contribution(
            "erp.sale_badge",
            AifinaSlot::DocSalesInvoiceHeaderRight,
            10,
            "Sale Badge",
            json!({"component": "AfSection", "title": "ERP Core"}),
            AccessRequirement::require_ability("doc.primary.read"),
        );

    if with_patch {
        b = b.patch_metadata(MetadataExtensionPatch {
            patch_id: "ext.sale_note".to_owned(),
            owner_module: "erp.core_journeys".to_owned(),
            target_entity: DOC_SALE.to_owned(),
            priority: 1,
            add_fields: vec![field_text("delivery_note", "Delivery Note", 120, false)],
            ..MetadataExtensionPatch::default()
        });
    }
    Ok(Arc::new(b.build()?))
}

#[test]
fn scenario_1_onboarding_master_data_and_opening_balances() -> Result<(), Box<dyn std::error::Error>>
{
    let (ctx, snap) = TestActorBuilder::owner().build_pair();
    let host = TestHost::builder(snap)
        .with_aifina_module(build_erp_module(false)?)
        .build_and_boot()?;
    assert_metadata_valid(&host)?;

    let rub = CurrencyCode::RUB;
    let d_open = BusinessDate::new(2026, 1, 1)?;

    // 1. Fill org profile + bank account + signer + direction.
    let org = block_on_sync(host.orgs.upsert_org(
        &ctx,
        OrgRecord {
            org_id: ctx.org_id.clone(),
            name: "Horizon Retail LLC".to_owned(),
            base_currency: rub,
            parent_org_id: None,
            active: true,
            tax_code: Some("7701234567".to_owned()),
            legal_address: Some("100 Market Ave".to_owned()),
            tax_regime_code: Some("standard_vat".to_owned()),
            accounting_policy: BTreeMap::from([("costing".to_owned(), json!("fifo"))]),
            bank_accounts: vec![OrgBankAccount {
                account_id: "ba_1".to_owned(),
                bank_name: "Central Bank".to_owned(),
                bank_code: "044525225".to_owned(),
                account_number: "40702810000000000001".to_owned(),
                currency: rub,
                is_default: true,
            }],
            signers: vec![OrgSigner {
                role_title: "director".to_owned(),
                full_name: "Ada Director".to_owned(),
                active: true,
            }],
            version: 0,
            is_demo: false,
        },
    ))?;
    assert_eq!(org.version, 1);
    assert_eq!(org.bank_accounts.len(), 1);
    block_on_sync(host.orgs.upsert_direction(
        &ctx,
        DirectionRecord {
            direction_id: "dir_retail".to_owned(),
            title: "Retail".to_owned(),
            active: true,
        },
    ))?;

    // 2. Seed CoA, supplier, contract, SKU, warehouse, and tax regime.
    for (seq, code, title, kind) in [
        (1, "51", "Bank", AccountKind::Asset),
        (2, "41.01", "Merchandise", AccountKind::Asset),
        (3, "60.01", "Payables", AccountKind::Liability),
        (4, "000", "Opening Bridge", AccountKind::Equity),
    ] {
        block_on_sync(host.accounts.upsert_account(
            &ctx,
            AccountRecord {
                account_id: AccountId::from_parts(1, 0, seq),
                code: code.to_owned(),
                title: title.to_owned(),
                kind,
                dimension_keys: vec![],
                postable: true,
            },
        ))?;
    }
    block_on_sync(host.tax.set_active_regime(
        &ctx,
        TaxRegimeSnapshot {
            regime_code: "standard_vat".to_owned(),
            effective_from: d_open,
            default_rate: RationalRate::new(20, 100)?,
            currency: rub,
        },
    ))?;

    // 3. Load unbalanced opening entries -> bridge account "000" auto-balances cleanly.
    let legs = build_opening_balance_legs(
        &[
            OpeningBalanceItem {
                account_code: "51".to_owned(),
                side: PostingSide::Debit,
                amount: Money::new(1_000_000, rub)?,
                dimensions: BTreeMap::new(),
            },
            OpeningBalanceItem {
                account_code: "60.01".to_owned(),
                side: PostingSide::Credit,
                amount: Money::new(250_000, rub)?,
                dimensions: BTreeMap::new(),
            },
        ],
        "000",
        rub,
    )?;
    block_on_sync(host.ledger.post_journal(
        &ctx,
        JournalPostRequest {
            idempotency_key: "open-bal-001".to_owned(),
            source_document_id: DocumentId::from_parts(1, 0, 1),
            economic_date: d_open,
            legs,
        },
    ))?;
    assert_account_balance(&host, &ctx, "51", d_open, Money::new(1_000_000, rub)?)?;
    assert_account_balance(&host, &ctx, "000", d_open, Money::new(-750_000, rub)?)?;
    ThreeGateOpeningRecon::verify_osv_parity(
        &BTreeMap::from([
            ("51".to_owned(), 1_000_000),
            ("60.01".to_owned(), -250_000),
            ("000".to_owned(), -750_000),
        ]),
        &BTreeMap::from([
            ("51".to_owned(), 1_000_000),
            ("60.01".to_owned(), -250_000),
            ("000".to_owned(), -750_000),
        ]),
    )?;
    assert_ledger_balanced(&host, &ctx, d_open, d_open)?;
    Ok(())
}

#[test]
fn scenario_2_procure_to_pay_approval_derivation_budget_and_settlement()
-> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner().build_pair();
    let host = TestHost::builder(snap)
        .with_aifina_module(build_erp_module(false)?)
        .build_and_boot()?;

    let rub = CurrencyCode::RUB;
    let d1 = BusinessDate::new(2026, 5, 1)?;
    let d2 = BusinessDate::new(2026, 5, 5)?;

    let mut deriv_engine = DocumentDerivationEngine::new();
    deriv_engine.register_rule(DerivationRule {
        source_kind: DOC_PO.to_owned(),
        target_kind: DOC_GR.to_owned(),
        header_map: vec![("warehouse".to_owned(), "warehouse".to_owned())],
        line_map: vec![("sku".to_owned(), "sku".to_owned())],
        qty_field: "qty_micro".to_owned(),
    })?;
    let engine = host
        .lifecycle_engine()?
        .with_derivation_engine(Arc::new(deriv_engine));

    // 1. Validate line sums & save PO draft, check handoff + approval graph.
    let po_total = Money::new(120_000, rub)?;
    validate_line_amounts(
        &[DocumentLineAmountInput {
            line_ref: "L1".to_owned(),
            net: Money::new(100_000, rub)?,
            tax: Money::new(20_000, rub)?,
        }],
        po_total,
    )?;
    let po = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            expected_version: None,
            id: None,
            doc_kind: DOC_PO.to_owned(),
            economic_date: d1,
            party_id: Some(PartyId::from_parts(1, 0, 10)),
            currency: rub,
            total: po_total,
            required_capability: None,
            header: json!({"warehouse": "WH-1"}),
            lines: vec![json!({"sku": "SKU-LAP", "qty_micro": 5_000_000})],
        },
    ))?;
    let handoff = DraftHandoffState::Draft.submit(po.version)?;
    let _accepted = handoff.accept(po.version)?;

    let route = engine
        .approval_route_for(DOC_PO)
        .ok_or("missing PO route")?;
    assert_eq!(
        route
            .ready_nodes(&BTreeSet::new())
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        vec!["buyer"]
    );
    assert_eq!(
        route
            .ready_nodes(&BTreeSet::from(["buyer".to_owned()]))
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        vec!["cfo"]
    );

    // 2. Partial derivation PO -> GR (2 of 5 already closed -> GR gets 3).
    let gr =
        block_on_sync(engine.derive_document(&ctx, &po.id, DOC_GR, d2, &[QtyMicro(2_000_000)]))?;
    assert_eq!(gr.lines[0]["qty_micro"], 3_000_000);
    assert_eq!(
        block_on_sync(host.derivations.list_children(&ctx, &po.id))?.len(),
        1
    );

    // 3. Post GR -> Dt 41.01 1000.00 + Dt 19.03 200.00 = Ct 60.01 1200.00 + stock 3 pcs.
    let gr = block_on_sync(engine.validate_document(&ctx, &gr.id, gr.version))?;
    block_on_sync(engine.post_document(&ctx, &gr.id, gr.version, "post-gr-001"))?;
    assert_account_balance(&host, &ctx, "41.01", d2, Money::new(100_000, rub)?)?;
    assert_account_balance(&host, &ctx, "19.03", d2, Money::new(20_000, rub)?)?;
    assert_account_balance(&host, &ctx, "60.01", d2, Money::new(-120_000, rub)?)?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAP".to_owned())]),
        d2,
        QtyMicro(3_000_000),
    )?;

    // 4. Budget pool check + payment request + FIFO settlement allocation.
    block_on_sync(host.treasury.set_budget_limit(
        &ctx,
        BudgetLimitSnapshot {
            budget_code: "PROC".to_owned(),
            period: "2026-05".to_owned(),
            limit_amount: Money::new(150_000, rub)?,
            consumed_amount: Money::zero(rub),
            remaining_amount: Money::new(150_000, rub)?,
        },
    ))?;
    // Over-budget rejected.
    assert!(
        block_on_sync(host.treasury.create_payment_request(
            &ctx,
            PaymentRequestDraft {
                source_document_id: Some(gr.id.clone()),
                party_id: PartyId::from_parts(1, 0, 10),
                amount: Money::new(200_000, rub)?,
                due_date: d2,
                budget_code: "PROC".to_owned(),
                purpose: "Too big".to_owned(),
            },
        ))
        .is_err()
    );
    let pr = block_on_sync(host.treasury.create_payment_request(
        &ctx,
        PaymentRequestDraft {
            source_document_id: Some(gr.id),
            party_id: PartyId::from_parts(1, 0, 10),
            amount: Money::new(120_000, rub)?,
            due_date: d2,
            budget_code: "PROC".to_owned(),
            purpose: "Pay GR".to_owned(),
        },
    ))?;
    let paid = block_on_sync(
        host.treasury
            .transition_payment_request(&ctx, &pr.id, "paid"),
    )?;
    assert_eq!(paid.status, "paid");

    let (allocs, adv) = allocate_fifo(
        &[OpenItem {
            item_id: "oi_1".to_owned(),
            party_id: "pty_1".to_owned(),
            contract_id: None,
            document_id: "gr_1".to_owned(),
            due_date: d2,
            original_amount: Money::new(120_000, rub)?,
            open_amount: Money::new(120_000, rub)?,
        }],
        Money::new(120_000, rub)?,
    )?;
    assert_eq!(allocs[0].remaining_after.minor, 0);
    assert_eq!(adv.minor, 0);
    Ok(())
}

#[test]
fn scenario_3_order_to_cash_fifo_costing_oversell_guard_and_red_storno()
-> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner().build_pair();
    let host = TestHost::builder(snap)
        .with_aifina_module(build_erp_module(false)?)
        .build_and_boot()?;
    let engine = host.lifecycle_engine()?;
    let rub = CurrencyCode::RUB;
    let d1 = BusinessDate::new(2026, 6, 1)?;
    let d2 = BusinessDate::new(2026, 6, 2)?;
    let d3 = BusinessDate::new(2026, 6, 3)?;

    // Receive 5 units for 600.00 gross (500.00 net cost).
    let gr = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            expected_version: None,
            id: None,
            doc_kind: DOC_GR.to_owned(),
            economic_date: d1,
            party_id: None,
            currency: rub,
            total: Money::new(60_000, rub)?,
            required_capability: None,
            header: json!({}),
            lines: vec![json!({"sku": "SKU-LAP", "qty_micro": 5_000_000})],
        },
    ))?;
    let gr = block_on_sync(engine.validate_document(&ctx, &gr.id, gr.version))?;
    block_on_sync(engine.post_document(&ctx, &gr.id, gr.version, "s3-gr-1"))?;

    // FIFO costing picks older lot first.
    let alloc = FifoCostingStrategy.allocate_issue(
        &[StockLot {
            lot_id: "lot_old".to_owned(),
            item_id: "SKU-LAP".to_owned(),
            warehouse_id: "WH-1".to_owned(),
            received_on: d1,
            remaining_qty: QtyMicro(5_000_000),
            remaining_cost: Money::new(50_000, rub)?,
            tracking: None,
        }],
        QtyMicro(2_000_000),
        rub,
        None,
    )?;
    assert_eq!(alloc.total_cost.minor, 20_000);

    // Oversell attempt (10 > 5) must fail atomically via DomainTx rollback!
    let bad_sale = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            expected_version: None,
            id: None,
            doc_kind: DOC_SALE.to_owned(),
            economic_date: d2,
            party_id: None,
            currency: rub,
            total: Money::new(100_000, rub)?,
            required_capability: None,
            header: json!({"cogsMinor": 20_000}),
            lines: vec![json!({"sku": "SKU-LAP", "qty_micro": 10_000_000})],
        },
    ))?;
    let bad_sale = block_on_sync(engine.validate_document(&ctx, &bad_sale.id, bad_sale.version))?;
    assert!(
        block_on_sync(engine.post_document(&ctx, &bad_sale.id, bad_sale.version, "s3-bad-sale"))
            .is_err()
    );
    // Stock unchanged at 5, AR 62.01 unchanged at 0!
    assert_account_balance(&host, &ctx, "62.01", d2, Money::zero(rub))?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAP".to_owned())]),
        d2,
        QtyMicro(5_000_000),
    )?;

    // Valid sale of 2 units, then red-storno reversal restores stock back to 5.
    let sale = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            expected_version: None,
            id: None,
            doc_kind: DOC_SALE.to_owned(),
            economic_date: d2,
            party_id: None,
            currency: rub,
            total: Money::new(40_000, rub)?,
            required_capability: None,
            header: json!({"cogsMinor": alloc.total_cost.minor}),
            lines: vec![json!({"sku": "SKU-LAP", "qty_micro": 2_000_000})],
        },
    ))?;
    let sale = block_on_sync(engine.validate_document(&ctx, &sale.id, sale.version))?;
    let posted = block_on_sync(engine.post_document(&ctx, &sale.id, sale.version, "s3-sale-1"))?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAP".to_owned())]),
        d2,
        QtyMicro(3_000_000),
    )?;
    block_on_sync(engine.reverse_document(
        &ctx,
        &sale.id,
        posted.document.version,
        d3,
        "s3-rev-sale-1",
    ))?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAP".to_owned())]),
        d3,
        QtyMicro(5_000_000),
    )?;
    assert_ledger_balanced(&host, &ctx, d1, d3)?;
    Ok(())
}

#[test]
fn scenario_4_fixed_assets_stocktake_sod_and_period_close_lock()
-> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner().build_pair();
    let host = TestHost::builder(snap)
        .with_aifina_module(build_erp_module(false)?)
        .build_and_boot()?;
    let engine = host.lifecycle_engine()?;
    let rub = CurrencyCode::RUB;
    let d_may = BusinessDate::new(2026, 5, 15)?;
    let d_lock = BusinessDate::new(2026, 5, 31)?;
    let d_jun = BusinessDate::new(2026, 6, 1)?;

    // Fixed asset straight-line depreciation check.
    let dep = depreciate_period(
        &AssetScheduleInput {
            asset_id: "ast_1".to_owned(),
            start_date: BusinessDate::new(2026, 1, 1)?,
            opening_basis: Money::new(120_000, rub)?,
            salvage_value: Money::zero(rub),
            useful_life_months: 12,
            method: AssetDepreciationMethod::Linear,
        },
        BusinessDate::new(2026, 1, 31)?,
        0,
        0,
    )?;
    assert_eq!(dep.charge.minor, 10_000);
    assert_eq!(dep.closing_nbv.minor, 110_000);

    // Stocktake variance & SoD enforcement.
    let vars = compute_stocktake_variances(
        &BTreeMap::from([("SKU-LAP".to_owned(), QtyMicro(5_000_000))]),
        &BTreeMap::from([("SKU-LAP".to_owned(), QtyMicro(4_000_000))]),
    )?;
    assert_eq!(vars[0].variance_qty, QtyMicro(-1_000_000));
    assert!(enforce_stocktake_sod("usr_counter", "usr_counter").is_err());
    assert!(enforce_stocktake_sod("usr_counter", "usr_chief").is_ok());

    // Period-close readiness v2: blocker cannot be waived; warning requires exact digest.
    let report = evaluate_readiness(
        "2026-05",
        d_lock,
        vec![
            ReadinessFinding {
                code: "unposted_draft".to_owned(),
                severity: FindingSeverity::Warning,
                entity_kind: "document".to_owned(),
                entity_id: "doc_w".to_owned(),
                message: "draft pending".to_owned(),
            },
            ReadinessFinding {
                code: "ledger_unbalanced".to_owned(),
                severity: FindingSeverity::Blocker,
                entity_kind: "ledger".to_owned(),
                entity_id: "2026-05".to_owned(),
                message: "imbalance".to_owned(),
            },
        ],
    )?;
    assert!(!report.ready_to_close);
    assert!(
        acknowledge_warning(
            &report,
            "ledger_unbalanced",
            &report.readiness_digest_sha256
        )
        .is_err()
    );
    assert!(acknowledge_warning(&report, "unposted_draft", "bad_digest").is_err());

    // Close May via SettingsStorePort.
    block_on_sync(host.settings.set_setting(
        &ctx,
        PERIOD_LOCKED_THROUGH_SETTING_KEY,
        json!("2026-05-31"),
        Some(0),
        1_700_000_000_000,
    ))?;
    let locked_doc = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            expected_version: None,
            id: None,
            doc_kind: DOC_GR.to_owned(),
            economic_date: d_may,
            party_id: None,
            currency: rub,
            total: Money::new(12_000, rub)?,
            required_capability: None,
            header: json!({}),
            lines: vec![json!({"sku": "SKU-LAP", "qty_micro": 1_000_000})],
        },
    ))?;
    let locked_doc =
        block_on_sync(engine.validate_document(&ctx, &locked_doc.id, locked_doc.version))?;
    assert_eq!(
        block_on_sync(engine.post_document(&ctx, &locked_doc.id, locked_doc.version, "s4-locked"))
            .err()
            .map(|e| e.code),
        Some("aifina.documents.period_closed".to_owned())
    );

    // Open June document posts cleanly.
    let open_doc = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            expected_version: None,
            id: None,
            doc_kind: DOC_GR.to_owned(),
            economic_date: d_jun,
            party_id: None,
            currency: rub,
            total: Money::new(12_000, rub)?,
            required_capability: None,
            header: json!({}),
            lines: vec![json!({"sku": "SKU-LAP", "qty_micro": 1_000_000})],
        },
    ))?;
    let open_doc = block_on_sync(engine.validate_document(&ctx, &open_doc.id, open_doc.version))?;
    block_on_sync(engine.post_document(&ctx, &open_doc.id, open_doc.version, "s4-open"))?;
    Ok(())
}

#[test]
fn scenario_5_osv_account_card_signed_drilldown_whatif_and_sanitized_export()
-> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner().build_pair();
    let host = TestHost::builder(snap)
        .with_aifina_module(build_erp_module(false)?)
        .build_and_boot()?;
    let engine = host.lifecycle_engine()?;
    let rub = CurrencyCode::RUB;
    let d1 = BusinessDate::new(2026, 7, 1)?;
    let d2 = BusinessDate::new(2026, 7, 31)?;

    let gr = block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            expected_version: None,
            id: None,
            doc_kind: DOC_GR.to_owned(),
            economic_date: d1,
            party_id: None,
            currency: rub,
            total: Money::new(120_000, rub)?,
            required_capability: None,
            header: json!({}),
            lines: vec![json!({"sku": "SKU-LAP", "qty_micro": 4_000_000})],
        },
    ))?;
    let gr = block_on_sync(engine.validate_document(&ctx, &gr.id, gr.version))?;
    block_on_sync(engine.post_document(&ctx, &gr.id, gr.version, "s5-gr-1"))?;

    let osv = block_on_sync(host.reports.run_report(
        &ctx,
        ReportQueryRequest {
            report_key: "standard.osv".to_owned(),
            from_date: d1,
            to_date: d2,
            filters: BTreeMap::from([("currency".to_owned(), json!("RUB"))]),
        },
    ))?;
    assert_eq!(
        osv.totals.get("isBalanced"),
        Some(&ReportCellValue::Bool(true))
    );

    let entries = block_on_sync(
        host.ledger
            .list_journal_entries(&ctx, d1, d2, Some("41.01")),
    )?;
    let key = [77u8; 32];
    let card = build_account_card(
        &entries,
        "41.01",
        d1,
        d2,
        rub,
        Some(&DrilldownSigningContext {
            org_id: ctx.org_id.clone(),
            actor_id: ctx.actor_id.clone(),
            book: "statutory",
            signing_key: &key,
        }),
    )?;
    let uri = card.lines[0]
        .drilldown_uri
        .as_deref()
        .ok_or("missing uri")?;
    let payload = DrilldownUri::verify_and_decode(uri, &key)?;
    assert_eq!(payload.scope.account_code, "41.01");
    assert!(DrilldownUri::verify_and_decode(uri, &[78u8; 32]).is_err());

    // What-if overlay doesn't mutate base balances.
    let base = BTreeMap::from([("41.01".to_owned(), Money::new(100_000, rub)?)]);
    let overlay = WhatIfOverlay {
        scenario_id: "upside".to_owned(),
        account_adjustments: BTreeMap::from([("41.01".to_owned(), Money::new(25_000, rub)?)]),
    };
    assert_eq!(overlay.apply_onto(&base)?["41.01"].minor, 125_000);
    assert_eq!(base["41.01"].minor, 100_000);

    // Export sanitizer blocks formula injection and formats exact decimal strings.
    assert_eq!(
        sanitize_spreadsheet_cell("=HYPERLINK(\"http://x\")"),
        "'=HYPERLINK(\"http://x\")"
    );
    assert_eq!(format_minor_decimal(Money::new(100_000, rub)?), "1000.00");

    // Typed QueryDslSpec execution over live accumulation register & custom catalog.
    let cat_id = CatalogEntryId::from_parts(1_700_000_000_000, 0, 1);
    block_on_sync(host.custom_catalogs.upsert_entry(
        &ctx,
        CatalogEntry {
            id: cat_id,
            catalog_key: "erp.project".to_owned(),
            code: "PRJ-1".to_owned(),
            title: "Alpha".to_owned(),
            parent_id: None,
            owner_id: None,
            is_folder: false,
            active: true,
            fields: BTreeMap::from([
                ("region".to_owned(), json!("north")),
                ("budget".to_owned(), json!(500_000)),
            ]),
        },
    ))?;
    let dsl_spec = QueryDslSpec {
        query_key: "erp.project_budget".to_owned(),
        primary: QuerySourceSpec {
            alias: "p".to_owned(),
            entity_key: "erp.project".to_owned(),
            virtual_table: VirtualTableKind::Base,
            from_param: None,
            as_of_param: None,
        },
        joins: vec![],
        filter: Some(FilterExpr::Compare {
            field: FieldRef {
                alias: "p".to_owned(),
                field: "region".to_owned(),
            },
            cmp: CompareOp::Eq,
            values: vec![FilterValue::Param("region".to_owned())],
        }),
        group_by: vec![FieldRef {
            alias: "p".to_owned(),
            field: "region".to_owned(),
        }],
        aggregates: vec![
            AggregateSpec {
                output_key: "total_budget".to_owned(),
                op: QueryAggregateOp::Sum,
                field: FieldRef {
                    alias: "p".to_owned(),
                    field: "budget".to_owned(),
                },
            },
            AggregateSpec {
                output_key: "cnt".to_owned(),
                op: QueryAggregateOp::Count,
                field: FieldRef {
                    alias: "p".to_owned(),
                    field: "code".to_owned(),
                },
            },
        ],
        order_by: vec![],
        max_rows: 10,
        enforce_scope_attrs: vec![],
        drilldown: None,
    };
    let dsl_res = block_on_sync(host.reports.run_query_dsl(
        &ctx,
        &dsl_spec,
        BTreeMap::from([("region".to_owned(), json!("north"))]),
    ))?;
    assert_eq!(dsl_res.rows.len(), 1);
    assert_eq!(
        dsl_res.rows[0].cells.get("total_budget"),
        Some(&ReportCellValue::Int(500_000))
    );
    assert_eq!(
        dsl_res.rows[0].cells.get("cnt"),
        Some(&ReportCellValue::Int(1))
    );

    let stock_dsl = QueryDslSpec {
        query_key: "erp.stock_sum".to_owned(),
        primary: QuerySourceSpec {
            alias: "s".to_owned(),
            entity_key: STOCK_REG.to_owned(),
            virtual_table: VirtualTableKind::Balances,
            from_param: None,
            as_of_param: Some("as_of".to_owned()),
        },
        joins: vec![],
        filter: None,
        group_by: vec![FieldRef {
            alias: "s".to_owned(),
            field: "item".to_owned(),
        }],
        aggregates: vec![AggregateSpec {
            output_key: "total_qty".to_owned(),
            op: QueryAggregateOp::Sum,
            field: FieldRef {
                alias: "s".to_owned(),
                field: "qty".to_owned(),
            },
        }],
        order_by: vec![],
        max_rows: 10,
        enforce_scope_attrs: vec![],
        drilldown: None,
    };
    let stock_res = block_on_sync(host.reports.run_query_dsl(
        &ctx,
        &stock_dsl,
        BTreeMap::from([("as_of".to_owned(), json!(d2.to_string()))]),
    ))?;
    assert_eq!(stock_res.rows.len(), 1);
    assert_eq!(
        stock_res.rows[0].cells.get("total_qty"),
        Some(&ReportCellValue::Int(4_000_000))
    );
    Ok(())
}

#[test]
fn scenario_6_multi_role_security_extension_patch_and_kill_switch()
-> Result<(), Box<dyn std::error::Error>> {
    let (owner_ctx, owner_snap) = TestActorBuilder::owner()
        .with_ability("doc.primary.read")
        .build_pair();
    let (viewer_ctx, viewer_snap) = TestActorBuilder::auditor().build_pair();
    let host = TestHost::builder(owner_snap.clone())
        .with_aifina_module(build_erp_module(true)?)
        .build_and_boot()?;

    // Extension patch added deliveryNote to erp.sales_invoice.
    let snap_meta = host.host().metadata_snapshot();
    let sale_doc = snap_meta
        .bundle
        .documents
        .iter()
        .find(|d| d.key == DOC_SALE)
        .ok_or("missing sales_invoice doc")?;
    assert!(
        sale_doc
            .header_fields
            .iter()
            .any(|f| f.key == "delivery_note")
    );

    // Owner sees slot contribution; viewer without doc.primary.read sees empty.
    assert!(
        !host
            .resolve_slot(
                AifinaSlot::DocSalesInvoiceHeaderRight.as_str(),
                &owner_ctx,
                &owner_snap,
            )
            .is_empty()
    );
    assert!(
        host.resolve_slot(
            AifinaSlot::DocSalesInvoiceHeaderRight.as_str(),
            &viewer_ctx,
            &viewer_snap,
        )
        .is_empty()
    );

    // Sticky kill-switch revokes slot contribution immediately.
    host.apply_module_epoch(ModuleEpochRecord {
        module_id: ModuleId::parse("erp.core_journeys")?,
        generation: 10,
        status: ModuleEpochStatus::SecurityRevoked,
    })?;
    assert!(
        host.resolve_slot(
            AifinaSlot::DocSalesInvoiceHeaderRight.as_str(),
            &owner_ctx,
            &owner_snap,
        )
        .is_empty()
    );
    Ok(())
}
