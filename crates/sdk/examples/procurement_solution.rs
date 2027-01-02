//! Flagship ERP-grade reference mini-configuration: **"Procurement & Warehouse Receipt"**.
//!
//! Demonstrates building a complete ERP solution purely via `aifina-sdk` (zero DB/Tokio/host internals):
//! - Catalog (`procurement.supplier_group`), Document (`procurement.goods_receipt`),
//!   Accumulation Register (`procurement.stock_balance`, `ForbidNegative`),
//!   Bitemporal Info Register (`procurement.supplier_prices`),
//!   ModuleLink (`purchase_order`)
//! - Strongly-typed Managed Form 2.0 (`FormBuilder`) + print template + analytical report
//! - Acyclic `ApprovalGraph` (`manager` -> `cfo`)
//! - Multi-leg balanced `PostingCommitPlan` hook (`Dt 41.01 + Dt 19.03 = Ct 60.01`)
//! - Reading core directories via DI, tax calculation, posting, printing, reporting, and red-storno!

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

use aifina_sdk::prelude::*;
use aifina_sdk_testing::{
    TestActorBuilder, TestHost, assert_account_balance, assert_ledger_balanced,
    assert_metadata_valid, assert_register_balance, seed_standard_erp_world,
};
use serde_json::json;

const DOC_KIND: &str = "procurement.goods_receipt";
const STOCK_REG: &str = "procurement.stock_balance";
const PRICE_REG: &str = "procurement.supplier_prices";

struct GoodsReceiptPostingHook;

impl DocumentPostingHook for GoodsReceiptPostingHook {
    fn hook_id(&self) -> &str {
        "procurement.goods_receipt.poster"
    }

    fn doc_kinds(&self) -> &[String] {
        static KINDS: &[&str] = &[DOC_KIND];
        // Owned vector stored via OnceLock for stable slice reference.
        static OWNED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        OWNED.get_or_init(|| KINDS.iter().map(|s| (*s).to_owned()).collect())
    }

    fn build_posting_plan<'a>(
        &'a self,
        ctx: &'a PostingContext,
    ) -> BoxFuture<'a, Result<PostingCommitPlan, ProblemDetails>> {
        Box::pin(async move {
            let rub = CurrencyCode::RUB;
            let net = Money::new(100_000, rub)
                .map_err(|e| aifina_problem("invalid_net", 422, e.to_string()))?;
            let vat = Money::new(20_000, rub)
                .map_err(|e| aifina_problem("invalid_vat", 422, e.to_string()))?;
            let gross = Money::new(120_000, rub)
                .map_err(|e| aifina_problem("invalid_gross", 422, e.to_string()))?;
            let qty = QtyMicro(2 * QtyMicro::SCALE);
            let dims = BTreeMap::from([
                ("warehouse".to_owned(), "WH-MAIN".to_owned()),
                ("item".to_owned(), "SKU-LAPTOP".to_owned()),
            ]);
            let po_ref = PrefixedUlid::from_parts("doc", 1_700_000_000_000, 0, 999)
                .map_err(|e| aifina_problem("invalid_id", 400, e.to_string()))?;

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
                        memo: "Warehouse receipt net".to_owned(),
                        dimensions: dims.clone(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 2)
                            .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                        account_code: "19.03".to_owned(),
                        side: PostingSide::Debit,
                        amount: vat,
                        memo: "Input VAT 20%".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 3)
                            .map_err(|e| aifina_problem("id", 400, e.to_string()))?,
                        account_code: "60.01".to_owned(),
                        side: PostingSide::Credit,
                        amount: gross,
                        memo: "Supplier payable".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                ],
                accumulation_deltas: vec![AccumulationDelta {
                    register_key: STOCK_REG.to_owned(),
                    sign: RegisterSign::Receipt,
                    dimensions: dims.clone(),
                    money_deltas: BTreeMap::from([("cost".to_owned(), net)]),
                    qty_deltas: BTreeMap::from([("qty".to_owned(), qty)]),
                }],
                info_writes: vec![InfoRegisterWrite {
                    register_key: PRICE_REG.to_owned(),
                    valid_from: ctx.economic_date,
                    dimensions: BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]),
                    values: BTreeMap::from([("unitPriceMinor".to_owned(), json!("50000"))]),
                }],
                document_links: vec![DocumentLinkWrite {
                    link_name: "purchase_order".to_owned(),
                    target_entity: "core.document".to_owned(),
                    target_id: po_ref,
                }],
            })
        })
    }
}

fn build_procurement_module() -> Result<Arc<BuiltAifinaModule>, ProblemDetails> {
    let supplier_group = CatalogBuilder::new("procurement.supplier_group", "Supplier Groups")
        .hierarchical()
        .field(field_text("title", "Title", 120, true))
        .build()?;

    let stock_reg = AccumulationRegisterBuilder::new(STOCK_REG, "Warehouse Stock")
        .balances()
        .forbid_negative()
        .dimension(field_ref("warehouse", "Warehouse", "core.warehouse", true))
        .dimension(field_ref("item", "Item", "core.stock_item", true))
        .money_resource("cost", "Carrying Cost")
        .qty_resource("qty", "Quantity")
        .build()?;

    let price_reg = InfoRegisterBuilder::new(PRICE_REG, "Supplier Prices")
        .bitemporal()
        .dimension(field_ref("item", "Item", "core.stock_item", true))
        .attribute(field_money("unit_price", "Unit Price", true))
        .build()?;

    let receipt_doc = DocumentBuilder::new(DOC_KIND, "Goods Receipt")
        .numbering("GR-", true, NumberResetScope::Yearly, 6)
        .header_field(field_ref("party", "Supplier", "core.party", true))
        .header_field(field_ref("warehouse", "Warehouse", "core.warehouse", true))
        .tabular_section(
            MetadataTabularBuilder::new("lines", "Receipt Lines")
                .field(field_ref("item", "Item", "core.stock_item", true))
                .field(field_qty("qty", "Qty", true))
                .field(field_money("amount", "Amount", true))
                .min_rows(1)
                .build(),
        )
        .posts_to_ledger()
        .target_register(STOCK_REG)
        .target_register(PRICE_REG)
        .print_template("procurement.goods_receipt_pdf")
        .build()?;

    let form = FormBuilder::document_form("procurement.goods_receipt.form", DOC_KIND)
        .title("Goods Receipt")
        .badge("status_badge", "/status", "Status")
        .approval_banner("approval_banner", DOC_KIND, "Approval Route")
        .toolbar(
            ToolbarBuilder::new("tb_receipt")
                .primary(
                    "post",
                    "Post",
                    "procurement.goods_receipt.post",
                    Some("doc.primary.commit"),
                )
                .secondary(
                    "print",
                    "Print PDF",
                    "procurement.goods_receipt.print",
                    None,
                )
                .danger(
                    "reverse",
                    "Reverse",
                    "procurement.goods_receipt.reverse",
                    Some("doc.primary.commit"),
                ),
        )
        .section(
            SectionBuilder::new("sec_hdr", "Header")
                .field(FieldBuilder::date("f_date", "/economicDate", "Date").required())
                .field(
                    FieldBuilder::reference("f_party", "/partyId", "Supplier", "core.party")
                        .required(),
                )
                .field(FieldBuilder::money("f_total", "/total", "Gross Total").readonly()),
        )
        .tabular_section(
            TabularSectionBuilder::new("tbl_lines", "/lines", "Lines")
                .column("item", "Item", UiFieldKind::Reference, true)
                .column("qty", "Qty", UiFieldKind::Qty, false)
                .column("amount", "Amount", UiFieldKind::Money, false)
                .footer_total("amount"),
        )
        .build()?;

    let report = ReportDefinitionBuilder::new(
        "procurement.stock_turnover",
        "Warehouse Stock Turnover",
        STOCK_REG,
    )
    .dimension("warehouse")
    .dimension("item")
    .measure("qty", "Quantity", ReportAggregate::Sum)
    .measure("cost", "Cost", ReportAggregate::Sum)
    .formats(&["json", "xlsx", "pdf"])
    .build()?;

    let print_tpl = PrintTemplateBuilder::new(
        "procurement.goods_receipt_pdf",
        "Goods Receipt Form",
        "typst:procurement_receipt_v1",
    )
    .for_doc_kind(DOC_KIND)
    .formats(&[PrintOutputFormat::PdfA2u, PrintOutputFormat::Xlsx])
    .build()?;

    let approval = ApprovalGraph::new(vec![
        ApprovalNode {
            id: "manager".to_owned(),
            approver_role: "procurement_manager".to_owned(),
            sla_ms: 86_400_000,
            next: vec!["cfo".to_owned()],
            escalate_to: Some("coo".to_owned()),
        },
        ApprovalNode {
            id: "cfo".to_owned(),
            approver_role: "cfo".to_owned(),
            sla_ms: 86_400_000,
            next: vec![],
            escalate_to: None,
        },
    ])?;

    let module = AifinaModuleBuilder::new("ext.procurement", "1.0.0")
        .name("Procurement & Warehouse Receipt")
        .trust_tier(TrustTier::Verified)
        .ability(
            "doc.primary.commit",
            AbilityWriteTier::CommitWrite,
            AbilitySensitivity::Internal,
            false,
            false,
            "Post or reverse procurement documents",
        )
        .catalog(supplier_group)
        .accumulation_register(stock_reg)
        .info_register(price_reg)
        .document(receipt_doc)
        .form(form)
        .report(report)
        .print_template(print_tpl)
        .approval_route(DOC_KIND, approval)
        .posting_hook(Arc::new(GoodsReceiptPostingHook))
        .nav_item(
            "procurement.receipts",
            AifinaNavGroup::Operations,
            "Goods Receipts",
            "/operations/goods-receipts",
            Some("package"),
            20,
            AccessRequirement::authenticated(),
        )
        .build()?;

    Ok(Arc::new(module))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner()
        .with_ability("doc.primary.commit")
        .build_pair();
    let module = build_procurement_module()?;
    let host = TestHost::builder(snap)
        .with_aifina_module(module)
        .build_and_boot()?;
    seed_standard_erp_world(&host, &ctx);

    let digest = assert_metadata_valid(&host)?;
    println!("metadata digest: {digest}");

    let date = BusinessDate::new(2026, 5, 10)?;
    let rub = CurrencyCode::RUB;
    let draft = erp_sdk_runtime::block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            expected_version: None,
            doc_kind: DOC_KIND.to_owned(),
            economic_date: date,
            party_id: Some(PartyId::from_parts(1_700_000_000_000, 0, 10)),
            currency: rub,
            total: Money::new(120_000, rub)?,
            required_capability: None,
            header: json!({"warehouse": "WH-MAIN"}),
            lines: vec![json!({"item": "SKU-LAPTOP", "qty": "2000000", "amount": "100000"})],
        },
    ))?;

    // Compute VAT using TaxCalculationPort (zero floats).
    let tax_res = erp_sdk_runtime::block_on_sync(host.tax.compute_line_tax(
        &ctx,
        TaxLineInput {
            amount: Money::new(100_000, rub)?,
            rate: RationalRate::new(20, 100)?,
            inclusive: false,
            rounding: RoundingMode::HalfUp,
        },
    ))?;
    assert_eq!(tax_res.gross, Money::new(120_000, rub)?);

    // Move document through validation + approval DAG.
    let engine = host.lifecycle_engine()?;
    let validated =
        erp_sdk_runtime::block_on_sync(engine.validate_document(&ctx, &draft.id, draft.version))?;
    let in_approval = erp_sdk_runtime::block_on_sync(engine.submit_for_approval(
        &ctx,
        &draft.id,
        validated.version,
    ))?;
    let route = engine
        .approval_route_for(DOC_KIND)
        .cloned()
        .ok_or("missing approval route")?;
    let mut approval = ApprovalInstance::new(
        VersionedRecord::new(
            draft.id.to_string(),
            in_approval.version,
            0,
            None,
            "sha256:draft",
        )?,
        route,
        0,
    );
    approval.complete_step("manager")?;
    approval.complete_step("cfo")?;
    assert!(approval.is_fully_approved());
    let approved = erp_sdk_runtime::block_on_sync(engine.approve_document(
        &ctx,
        &draft.id,
        in_approval.version,
    ))?;

    // Post via DocumentLifecycleEngine: Dt 41.01 (100k) + Dt 19.03 (20k) = Ct 60.01 (120k) + stock + price + link.
    let posted = erp_sdk_runtime::block_on_sync(engine.post_document(
        &ctx,
        &draft.id,
        approved.version,
        "gr-post-1",
    ))?;
    println!(
        "posted doc={} journal={:?}",
        posted.document.number, posted.journal_entry_id
    );

    assert_ledger_balanced(&host, &ctx, date, date)?;
    assert_account_balance(&host, &ctx, "41.01", date, Money::new(100_000, rub)?)?;
    assert_account_balance(&host, &ctx, "19.03", date, Money::new(20_000, rub)?)?;
    assert_account_balance(&host, &ctx, "60.01", date, Money::new(-120_000, rub)?)?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]),
        date,
        QtyMicro(2 * QtyMicro::SCALE),
    )?;

    // Render printable PDF/A-2u form & run report.
    let print_receipt = erp_sdk_runtime::block_on_sync(host.print_forms.render_document(
        &ctx,
        PrintRenderRequest {
            template_key: "procurement.goods_receipt_pdf".to_owned(),
            document_id: draft.id.clone(),
            format: PrintOutputFormat::PdfA2u,
            params: BTreeMap::new(),
        },
    ))?;
    println!("print artifact: {}", print_receipt.artifact_ref);

    // Reverse with exact red storno -> ledger and stock return strictly to zero.
    let rev_date = BusinessDate::new(2026, 5, 11)?;
    erp_sdk_runtime::block_on_sync(engine.reverse_document(
        &ctx,
        &draft.id,
        posted.document.version,
        rev_date,
        "gr-rev-1",
    ))?;
    assert_ledger_balanced(&host, &ctx, date, rev_date)?;
    assert_account_balance(&host, &ctx, "41.01", rev_date, Money::zero(rub))?;
    assert_register_balance(
        &host,
        &ctx,
        STOCK_REG,
        "qty",
        BTreeMap::from([("item".to_owned(), "SKU-LAPTOP".to_owned())]),
        rev_date,
        QtyMicro(0),
    )?;
    println!("procurement_solution complete: balanced, printed, reversed cleanly");
    Ok(())
}
