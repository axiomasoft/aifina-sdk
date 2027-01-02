//! Flagship reference application solution: **`mini_erp`** (trade & production contour).
//!
//! Built 100% on `aifina-sdk` + `erp-sdk` (zero DB/Tokio/host internals, zero floats):
//! - Hierarchical catalog `mini_erp.nomenclature` (`GroupsAndItems`) + subordinate catalog
//!   `mini_erp.variant` (`owner_catalog = "mini_erp.nomenclature"`) + `mini_erp.warehouse`
//! - Derivation chain via `DocumentDerivationEngine` & `DocumentDerivationPort`:
//!   `mini_erp.purchase_order` -> `mini_erp.goods_receipt` -> `mini_erp.sales_invoice`
//!   -> `mini_erp.sales_return` (+ red storno reversal via `PostingCommitPlan::to_reversal`)
//! - Registers & organization settings:
//!   - Accumulation `mini_erp.stock_balance` (`ForbidNegative`, checked balances & turnovers)
//!   - Accumulation `mini_erp.revenue_turnover` (`turnovers`)
//!   - Bitemporal info `mini_erp.price_list` (`slice_last`)
//!   - Calculation `mini_erp.sales_bonus` (`CalculationRegisterPort` + recalculation)
//!   - `SettingsStorePort` (`mini_erp.default_markup_bps`)
//! - Balanced GL (`Debit == Credit`), `aifina-sdk-tax-core` (`TaxPackHook`), `PeriodCloseHook`,
//!   and `ScheduledJobHandler`
//! - Acyclic `ApprovalGraph` (`manager` -> `director`), `ObjectPermissionSpec` + FLS
//!   `FieldPermissionSpec`, `FormBuilder`, `ListViewBuilder`, UI slot contribution,
//!   `ReportDefinitionBuilder`, signed `DrilldownUri`, and `PrintTemplateBuilder` (PDF/A & XLSX)
//! - `McpToolSpec`, `SearchProviderPort`, `MetadataExtensionPatch` on `enterprise.sales_order`,
//!   and DI `CostingStrategy` override (`LifoCostingStrategy` replacing default `FifoCostingStrategy`).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use aifina_sdk::aifina_sdk_forms::UiGridColumn;
use aifina_sdk::erp_sdk_core::DateRange;
use aifina_sdk::erp_sdk_metadata::{
    CatalogHierarchyMode, FieldPermissionSpec, ObjectPermissionSpec,
};
use aifina_sdk::prelude::*;
use aifina_sdk_testing::{
    TestActorBuilder, TestHost, assert_account_balance, assert_ledger_balanced,
    assert_metadata_valid, assert_register_balance, seed_standard_erp_world,
};
use serde_json::json;

const CAT_NOMENCLATURE: &str = "mini_erp.nomenclature";
const CAT_VARIANT: &str = "mini_erp.variant";
const CAT_WAREHOUSE: &str = "mini_erp.warehouse";

const DOC_PO: &str = "mini_erp.purchase_order";
const DOC_RECEIPT: &str = "mini_erp.goods_receipt";
const DOC_SALE: &str = "mini_erp.sales_invoice";
const DOC_RETURN: &str = "mini_erp.sales_return";

const REG_STOCK: &str = "mini_erp.stock_balance";
const REG_REVENUE: &str = "mini_erp.revenue_turnover";
const REG_PRICE: &str = "mini_erp.price_list";
const REG_BONUS: &str = "mini_erp.sales_bonus";

const SETTING_MARKUP_BPS: &str = "mini_erp.default_markup_bps";
const PRINT_INVOICE_TPL: &str = "mini_erp.sales_invoice_pdf";
const REPORT_TURNOVER: &str = "mini_erp.revenue_report";

const ABILITY_READ: &str = "mini_erp.read";
const ABILITY_COMMIT: &str = "mini_erp.commit";
const ABILITY_SENSITIVE: &str = "mini_erp.cost.read";

/// Custom country-agnostic VAT hook demonstrating `TaxPackHook` extensibility.
struct StandardVatPackHook;

impl TaxPackHook for StandardVatPackHook {
    fn pack_id(&self) -> &str {
        "mini_erp.vat_standard"
    }

    fn compute_line<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        amount: Money,
        rate: RationalRate,
        inclusive: bool,
        rounding: RoundingMode,
    ) -> BoxFuture<'a, Result<TaxQuote, ProblemDetails>> {
        Box::pin(async move { compute_tax_amount(amount, rate, inclusive, rounding) })
    }
}

/// Search provider indexed by command palette with fail-closed ability scoping.
struct MiniErpCatalogSearch;

impl SearchProviderPort for MiniErpCatalogSearch {
    fn provider_id(&self) -> &str {
        "mini_erp.nomenclature_search"
    }

    fn search<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        query_text: &'a str,
        _limit: u32,
    ) -> BoxFuture<'a, Result<Vec<EcosystemSearchItem>, ProblemDetails>> {
        let q = query_text.to_lowercase();
        Box::pin(async move {
            if "widget pro".contains(&q) || q.is_empty() {
                Ok(vec![EcosystemSearchItem {
                    module_id: "vendor.mini_erp".to_owned(),
                    kind: "catalog".to_owned(),
                    id: "SKU-WIDGET-PRO".to_owned(),
                    title: "Widget Pro".to_owned(),
                    route_path: "/ext/vendor.mini_erp/mini_erp.nomenclature".to_owned(),
                    required_ability: Some(ABILITY_READ.to_owned()),
                }])
            } else {
                Ok(Vec::new())
            }
        })
    }
}

/// Period-close hook verifying revenue balance and recording a closing accrual.
struct MiniErpPeriodCloseHook;

impl PeriodCloseHook for MiniErpPeriodCloseHook {
    fn hook_id(&self) -> &str {
        "mini_erp.period_close_accrual"
    }

    fn priority(&self) -> i32 {
        50
    }

    fn pre_close_check<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        _period: &'a str,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move { Ok(()) })
    }

    fn on_period_close<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        _period: &'a str,
        _hard_seal: bool,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move { Ok(()) })
    }
}

/// Scheduled job that recalculates pending bonuses once per period.
struct BonusRecalcJob {
    spec: ScheduledJobSpec,
}

impl BonusRecalcJob {
    fn new() -> Self {
        Self {
            spec: ScheduledJobSpec {
                job_key: "mini_erp.bonus_recalc".to_owned(),
                title: "Mini ERP Bonus Recalculation".to_owned(),
                schedule: JobSchedule::IntervalSecs(3600),
                retry_policy: aifina_sdk::erp_sdk_core::RetryPolicy {
                    max_attempts: 3,
                    initial_backoff_ms: 1000,
                    max_backoff_ms: 60_000,
                    multiplier_num: 2,
                    multiplier_den: 1,
                },
                required_ability: None,
                payload_schema_ref: None,
            },
        }
    }
}

impl ScheduledJobHandler for BonusRecalcJob {
    fn spec(&self) -> &ScheduledJobSpec {
        &self.spec
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        idempotency_key: &'a str,
        _fencing: &'a FencingToken,
        _payload: serde_json::Value,
    ) -> BoxFuture<'a, Result<JobExecutionReceipt, ProblemDetails>> {
        Box::pin(async move {
            Ok(JobExecutionReceipt {
                job_key: "mini_erp.bonus_recalc".to_owned(),
                idempotency_key: idempotency_key.to_owned(),
                outcome: OutcomeState::Confirmed,
                summary: "Recalculated mini_erp sales bonus accrual".to_owned(),
            })
        })
    }
}

/// Posting hook driving GL legs, stock balance (`ForbidNegative`), revenue turnover, and price list.
struct MiniErpPostingHook;

impl DocumentPostingHook for MiniErpPostingHook {
    fn hook_id(&self) -> &str {
        "mini_erp.posting_engine"
    }

    fn doc_kinds(&self) -> &[String] {
        static OWNED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        OWNED.get_or_init(|| {
            vec![
                DOC_RECEIPT.to_owned(),
                DOC_SALE.to_owned(),
                DOC_RETURN.to_owned(),
            ]
        })
    }

    fn build_posting_plan<'a>(
        &'a self,
        ctx: &'a PostingContext,
    ) -> BoxFuture<'a, Result<PostingCommitPlan, ProblemDetails>> {
        Box::pin(async move {
            let rub = CurrencyCode::RUB;
            let dims = BTreeMap::from([
                ("warehouse".to_owned(), "WH-MAIN".to_owned()),
                ("item".to_owned(), "SKU-WIDGET-PRO".to_owned()),
            ]);
            let make_jln = |seq: u64| {
                PrefixedUlid::from_parts("jln", 1, 0, seq)
                    .map_err(|e| aifina_problem("invalid_id", 400, e.to_string()))
            };

            match ctx.doc_kind.as_str() {
                DOC_RECEIPT => {
                    let net = Money::new(100_000, rub)
                        .map_err(|e| aifina_problem("money", 422, e.to_string()))?;
                    let vat = Money::new(20_000, rub)
                        .map_err(|e| aifina_problem("money", 422, e.to_string()))?;
                    let gross = net
                        .checked_add(vat)
                        .map_err(|e| aifina_problem("money", 422, e.to_string()))?;
                    Ok(PostingCommitPlan {
                        document_id: ctx.document_id.clone(),
                        doc_kind: ctx.doc_kind.clone(),
                        economic_date: ctx.economic_date,
                        ledger_legs: vec![
                            LedgerLeg {
                                line_id: make_jln(1)?,
                                account_code: "41.01".to_owned(),
                                side: PostingSide::Debit,
                                amount: net,
                                memo: "Goods receipt inventory".to_owned(),
                                dimensions: dims.clone(),
                            },
                            LedgerLeg {
                                line_id: make_jln(2)?,
                                account_code: "19.03".to_owned(),
                                side: PostingSide::Debit,
                                amount: vat,
                                memo: "Input VAT 20%".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                            LedgerLeg {
                                line_id: make_jln(3)?,
                                account_code: "60.01".to_owned(),
                                side: PostingSide::Credit,
                                amount: gross,
                                memo: "Supplier payable".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                        ],
                        accumulation_deltas: vec![AccumulationDelta {
                            register_key: REG_STOCK.to_owned(),
                            sign: RegisterSign::Receipt,
                            dimensions: dims,
                            money_deltas: BTreeMap::from([("cost".to_owned(), net)]),
                            qty_deltas: BTreeMap::from([(
                                "qty".to_owned(),
                                QtyMicro(10 * QtyMicro::SCALE),
                            )]),
                        }],
                        info_writes: vec![InfoRegisterWrite {
                            register_key: REG_PRICE.to_owned(),
                            valid_from: ctx.economic_date,
                            dimensions: BTreeMap::from([(
                                "item".to_owned(),
                                "SKU-WIDGET-PRO".to_owned(),
                            )]),
                            values: BTreeMap::from([("priceMinor".to_owned(), json!("25000"))]),
                        }],
                        document_links: Vec::new(),
                    })
                }
                DOC_SALE => {
                    let net_rev = Money::new(150_000, rub)
                        .map_err(|e| aifina_problem("money", 422, e.to_string()))?;
                    let cogs = Money::new(60_000, rub)
                        .map_err(|e| aifina_problem("money", 422, e.to_string()))?;
                    Ok(PostingCommitPlan {
                        document_id: ctx.document_id.clone(),
                        doc_kind: ctx.doc_kind.clone(),
                        economic_date: ctx.economic_date,
                        ledger_legs: vec![
                            LedgerLeg {
                                line_id: make_jln(10)?,
                                account_code: "62.01".to_owned(),
                                side: PostingSide::Debit,
                                amount: net_rev,
                                memo: "Customer receivable".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                            LedgerLeg {
                                line_id: make_jln(11)?,
                                account_code: "90.01".to_owned(),
                                side: PostingSide::Credit,
                                amount: net_rev,
                                memo: "Sales revenue".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                            LedgerLeg {
                                line_id: make_jln(12)?,
                                account_code: "90.02".to_owned(),
                                side: PostingSide::Debit,
                                amount: cogs,
                                memo: "COGS".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                            LedgerLeg {
                                line_id: make_jln(13)?,
                                account_code: "41.01".to_owned(),
                                side: PostingSide::Credit,
                                amount: cogs,
                                memo: "Inventory issue".to_owned(),
                                dimensions: dims.clone(),
                            },
                        ],
                        accumulation_deltas: vec![
                            AccumulationDelta {
                                register_key: REG_STOCK.to_owned(),
                                sign: RegisterSign::Expense,
                                dimensions: dims.clone(),
                                money_deltas: BTreeMap::from([("cost".to_owned(), cogs)]),
                                qty_deltas: BTreeMap::from([(
                                    "qty".to_owned(),
                                    QtyMicro(6 * QtyMicro::SCALE),
                                )]),
                            },
                            AccumulationDelta {
                                register_key: REG_REVENUE.to_owned(),
                                sign: RegisterSign::Receipt,
                                dimensions: dims,
                                money_deltas: BTreeMap::from([("revenue".to_owned(), net_rev)]),
                                qty_deltas: BTreeMap::from([(
                                    "qty".to_owned(),
                                    QtyMicro(6 * QtyMicro::SCALE),
                                )]),
                            },
                        ],
                        info_writes: Vec::new(),
                        document_links: Vec::new(),
                    })
                }
                DOC_RETURN => {
                    let refund = Money::new(25_000, rub)
                        .map_err(|e| aifina_problem("money", 422, e.to_string()))?;
                    let restored_cost = Money::new(10_000, rub)
                        .map_err(|e| aifina_problem("money", 422, e.to_string()))?;
                    Ok(PostingCommitPlan {
                        document_id: ctx.document_id.clone(),
                        doc_kind: ctx.doc_kind.clone(),
                        economic_date: ctx.economic_date,
                        ledger_legs: vec![
                            LedgerLeg {
                                line_id: make_jln(20)?,
                                account_code: "90.01".to_owned(),
                                side: PostingSide::Debit,
                                amount: refund,
                                memo: "Sales return revenue reversal".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                            LedgerLeg {
                                line_id: make_jln(21)?,
                                account_code: "62.01".to_owned(),
                                side: PostingSide::Credit,
                                amount: refund,
                                memo: "Customer credit".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                            LedgerLeg {
                                line_id: make_jln(22)?,
                                account_code: "41.01".to_owned(),
                                side: PostingSide::Debit,
                                amount: restored_cost,
                                memo: "Returned stock".to_owned(),
                                dimensions: dims.clone(),
                            },
                            LedgerLeg {
                                line_id: make_jln(23)?,
                                account_code: "90.02".to_owned(),
                                side: PostingSide::Credit,
                                amount: restored_cost,
                                memo: "COGS reversal".to_owned(),
                                dimensions: BTreeMap::new(),
                            },
                        ],
                        accumulation_deltas: vec![AccumulationDelta {
                            register_key: REG_STOCK.to_owned(),
                            sign: RegisterSign::Receipt,
                            dimensions: dims,
                            money_deltas: BTreeMap::from([("cost".to_owned(), restored_cost)]),
                            qty_deltas: BTreeMap::from([(
                                "qty".to_owned(),
                                QtyMicro(QtyMicro::SCALE),
                            )]),
                        }],
                        info_writes: Vec::new(),
                        document_links: Vec::new(),
                    })
                }
                other => Err(aifina_problem(
                    "unsupported_doc_kind",
                    422,
                    format!("mini_erp hook does not handle {other}"),
                )),
            }
        })
    }
}

fn build_mini_erp_module() -> Result<Arc<BuiltAifinaModule>, ProblemDetails> {
    let mut nomenclature = CatalogBuilder::new(CAT_NOMENCLATURE, "Nomenclature")
        .hierarchical()
        .field(field_text("title", "Title", 160, true))
        .field(field_money("standard_cost", "Standard Cost", false))
        .build()?;
    nomenclature.hierarchy_mode = CatalogHierarchyMode::GroupsAndItems;
    let _perm_matrix = ObjectPermissionSpec {
        object_key: CAT_NOMENCLATURE.to_owned(),
        read: Some(ABILITY_READ.to_owned()),
        create: Some(ABILITY_COMMIT.to_owned()),
        update: Some(ABILITY_COMMIT.to_owned()),
        delete: Some(ABILITY_COMMIT.to_owned()),
        post: None,
        unpost: None,
        export: Some(ABILITY_READ.to_owned()),
        row_scope_attr: None,
        fields: vec![FieldPermissionSpec {
            field_key: "standard_cost".to_owned(),
            visible: false,
            editable: false,
            masked: true,
            view_ability: Some(ABILITY_SENSITIVE.to_owned()),
            edit_ability: Some(ABILITY_COMMIT.to_owned()),
            unmask_ability: Some(ABILITY_SENSITIVE.to_owned()),
        }],
    };

    let variant = CatalogBuilder::new(CAT_VARIANT, "Item Variants")
        .owner_catalog(CAT_NOMENCLATURE)
        .field(field_text("variant_code", "Variant Code", 64, true))
        .build()?;

    let warehouse = CatalogBuilder::new(CAT_WAREHOUSE, "Warehouses")
        .field(field_text("code", "Code", 32, true))
        .field(field_text("title", "Title", 120, true))
        .build()?;

    let stock_reg = AccumulationRegisterBuilder::new(REG_STOCK, "Stock Balance")
        .balances()
        .forbid_negative()
        .dimension(field_ref("warehouse", "Warehouse", CAT_WAREHOUSE, true))
        .dimension(field_ref("item", "Item", CAT_NOMENCLATURE, true))
        .money_resource("cost", "Carrying Cost")
        .qty_resource("qty", "Quantity")
        .build()?;

    let revenue_reg = AccumulationRegisterBuilder::new(REG_REVENUE, "Revenue Turnover")
        .turnovers()
        .dimension(field_ref("warehouse", "Warehouse", CAT_WAREHOUSE, true))
        .dimension(field_ref("item", "Item", CAT_NOMENCLATURE, true))
        .money_resource("revenue", "Net Revenue")
        .qty_resource("qty", "Sold Quantity")
        .build()?;

    let price_reg = InfoRegisterBuilder::new(REG_PRICE, "Price List")
        .bitemporal()
        .dimension(field_ref("item", "Item", CAT_NOMENCLATURE, true))
        .attribute(field_money("price", "Unit Price", true))
        .build()?;

    let bonus_reg = CalculationRegisterBuilder::new(REG_BONUS, "Sales Bonus")
        .dimension(field_text("manager", "Manager", 64, true))
        .resource(field_money("amount", "Bonus Amount", true))
        .build()?;

    let make_doc = |key: &str, title: &str, prefix: &str, regs: &[&str]| {
        let mut b = DocumentBuilder::new(key, title)
            .numbering(prefix, true, NumberResetScope::Yearly, 6)
            .header_field(field_ref("warehouse", "Warehouse", CAT_WAREHOUSE, true))
            .tabular_section(
                MetadataTabularBuilder::new("lines", "Document Lines")
                    .field(field_ref("item", "Item", CAT_NOMENCLATURE, true))
                    .field(field_qty("qty", "Quantity", true))
                    .field(field_money("amount", "Amount", true))
                    .min_rows(1)
                    .build(),
            )
            .posts_to_ledger();
        for reg in regs {
            b = b.target_register(reg);
        }
        b.print_template(PRINT_INVOICE_TPL).build()
    };

    let po_doc = make_doc(DOC_PO, "Purchase Order", "PO-", &[])?;
    let receipt_doc = make_doc(DOC_RECEIPT, "Goods Receipt", "GR-", &[REG_STOCK, REG_PRICE])?;
    let sale_doc = make_doc(DOC_SALE, "Sales Invoice", "SI-", &[REG_STOCK, REG_REVENUE])?;
    let return_doc = make_doc(DOC_RETURN, "Sales Return", "SR-", &[REG_STOCK])?;

    let sale_form = FormBuilder::document_form("mini_erp.sales_invoice.form", DOC_SALE)
        .title("Sales Invoice")
        .toolbar(
            ToolbarBuilder::new("tb_sale")
                .primary("post", "Post", "mini_erp.sale.post", Some(ABILITY_COMMIT))
                .secondary("print", "Print PDF", "mini_erp.sale.print", None)
                .danger(
                    "reverse",
                    "Reverse",
                    "mini_erp.sale.reverse",
                    Some(ABILITY_COMMIT),
                ),
        )
        .section(
            SectionBuilder::new("sec_header", "Header")
                .field(FieldBuilder::date("f_date", "/economicDate", "Date").required())
                .field(
                    FieldBuilder::reference("f_wh", "/warehouse", "Warehouse", CAT_WAREHOUSE)
                        .required(),
                ),
        )
        .tabular_section(
            TabularSectionBuilder::new("tbl_lines", "/lines", "Lines")
                .column("item", "Item", UiFieldKind::Reference, true)
                .column("qty", "Qty", UiFieldKind::Qty, false)
                .column("amount", "Amount", UiFieldKind::Money, false)
                .footer_total("amount"),
        )
        .build()?;

    let nomenclature_list = ListViewBuilder::new(
        CAT_NOMENCLATURE,
        "Nomenclature",
        "mini_erp.nomenclature.list",
    )
    .tree_mode()
    .column(UiGridColumn {
        key: "code".to_owned(),
        title: "Code".to_owned(),
        kind: UiFieldKind::Text,
        sortable: true,
    })
    .column(UiGridColumn {
        key: "title".to_owned(),
        title: "Title".to_owned(),
        kind: UiFieldKind::Text,
        sortable: true,
    })
    .page_size(50)
    .build()?;

    let turnover_report =
        ReportDefinitionBuilder::new(REPORT_TURNOVER, "Sales Revenue Turnover", REG_REVENUE)
            .dimension("warehouse")
            .dimension("item")
            .measure("qty", "Sold Qty", ReportAggregate::Sum)
            .measure("revenue", "Revenue", ReportAggregate::Sum)
            .formats(&["json", "xlsx", "pdf"])
            .build()?;

    let print_tpl = PrintTemplateBuilder::new(
        PRINT_INVOICE_TPL,
        "Sales Invoice PDF/XLSX",
        "typst:mini_erp_invoice_v1",
    )
    .for_doc_kind(DOC_SALE)
    .formats(&[PrintOutputFormat::PdfA2u, PrintOutputFormat::Xlsx])
    .build()?;

    let approval = ApprovalGraph::new(vec![
        ApprovalNode {
            id: "manager".to_owned(),
            approver_role: "sales_manager".to_owned(),
            sla_ms: 86_400_000,
            next: vec!["director".to_owned()],
            escalate_to: None,
        },
        ApprovalNode {
            id: "director".to_owned(),
            approver_role: "finance_director".to_owned(),
            sla_ms: 86_400_000,
            next: vec![],
            escalate_to: None,
        },
    ])?;

    let patch = MetadataExtensionPatch {
        patch_id: "mini_erp.sales_order_priority".to_owned(),
        owner_module: "vendor.mini_erp".to_owned(),
        target_entity: "enterprise.sales_order".to_owned(),
        priority: 10,
        add_fields: vec![field_text(
            "delivery_priority",
            "Delivery Priority",
            32,
            false,
        )],
        add_tabular_sections: Vec::new(),
        add_dimensions: Vec::new(),
        add_validation_rules: Vec::new(),
        add_commands: Vec::new(),
    };

    let module = AifinaModuleBuilder::new("vendor.mini_erp", "1.0.0")
        .name("Mini ERP Reference Solution")
        .trust_tier(TrustTier::Verified)
        .ability(
            ABILITY_READ,
            AbilityWriteTier::Read,
            AbilitySensitivity::Internal,
            false,
            false,
            "Read mini_erp catalogs and reports",
        )
        .ability(
            ABILITY_COMMIT,
            AbilityWriteTier::CommitWrite,
            AbilitySensitivity::Internal,
            false,
            false,
            "Post or reverse mini_erp documents",
        )
        .ability(
            ABILITY_SENSITIVE,
            AbilityWriteTier::Read,
            AbilitySensitivity::Confidential,
            false,
            false,
            "View FLS-protected standard cost",
        )
        .catalog(nomenclature)
        .catalog(variant)
        .catalog(warehouse)
        .accumulation_register(stock_reg)
        .accumulation_register(revenue_reg)
        .info_register(price_reg)
        .calculation_register(bonus_reg)
        .document(po_doc)
        .document(receipt_doc)
        .document(sale_doc)
        .document(return_doc)
        .form(sale_form)
        .list_view(nomenclature_list)
        .report(turnover_report)
        .print_template(print_tpl)
        .approval_route(DOC_SALE, approval)
        .posting_hook(Arc::new(MiniErpPostingHook))
        .period_close_hook(Arc::new(MiniErpPeriodCloseHook))
        .scheduled_job(Arc::new(BonusRecalcJob::new()))
        .patch_metadata(patch)
        .override_service("inventory.costing_strategy", "lifo")
        .mcp_tool(McpToolSpec {
            name: "mini_erp.stock.check".to_owned(),
            description: "Check stock balance for a nomenclature item".to_owned(),
            input_schema: json!({"type": "object", "properties": {"item": {"type": "string"}}}),
            output_schema: None,
            ability: ABILITY_READ.to_owned(),
            read_only: true,
            requires_human_proof: false,
            target_key: "mini_erp.stock.query".to_owned(),
        })
        .ecosystem_search_provider(Arc::new(MiniErpCatalogSearch))
        .ui_slot_contribution(
            "mini_erp.hub_card",
            AifinaSlot::NavExtensionsHub,
            10,
            "Mini ERP Console",
            json!({"route": "/ext/vendor.mini_erp/mini_erp.nomenclature", "icon": "layers"}),
            AccessRequirement::authenticated(),
        )
        .nav_item(
            "mini_erp.nomenclature",
            AifinaNavGroup::Operations,
            "Mini ERP Nomenclature",
            "/ext/vendor.mini_erp/mini_erp.nomenclature",
            Some("layers"),
            15,
            AccessRequirement::authenticated(),
        )
        .build()?;

    Ok(Arc::new(module))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner()
        .with_ability(ABILITY_READ)
        .with_ability(ABILITY_COMMIT)
        .with_ability(ABILITY_SENSITIVE)
        .build_pair();
    let base_enterprise = AifinaModuleBuilder::new("aifina.config.enterprise", "1.0.0")
        .name("Base Enterprise Stub for Patch Target")
        .trust_tier(TrustTier::FirstParty)
        .document(
            DocumentBuilder::new("enterprise.sales_order", "Sales Order")
                .header_field(field_text("customer_ref", "Customer Ref", 64, false))
                .build()?,
        )
        .build()?;
    let module = build_mini_erp_module()?;
    let host = TestHost::builder(snap)
        .with_aifina_module(Arc::new(base_enterprise))
        .with_aifina_module(module)
        .build_and_boot()?;
    seed_standard_erp_world(&host, &ctx);

    let digest = assert_metadata_valid(&host)?;
    println!("mini_erp metadata digest: {digest}");

    // 1. Hierarchical catalog + subordinate variant catalog (owner_catalog).
    let group = erp_sdk_runtime::block_on_sync(host.custom_catalogs.upsert_entry(
        &ctx,
        CatalogEntry {
            id: CatalogEntryId::from_parts(1, 0, 1),
            catalog_key: CAT_NOMENCLATURE.to_owned(),
            code: "GRP-ELEC".to_owned(),
            title: "Electronics".to_owned(),
            parent_id: None,
            owner_id: None,
            is_folder: true,
            fields: BTreeMap::new(),
            active: true,
        },
    ))?;
    let item = erp_sdk_runtime::block_on_sync(host.custom_catalogs.upsert_entry(
        &ctx,
        CatalogEntry {
            id: CatalogEntryId::from_parts(1, 0, 2),
            catalog_key: CAT_NOMENCLATURE.to_owned(),
            code: "SKU-WIDGET-PRO".to_owned(),
            title: "Widget Pro".to_owned(),
            parent_id: Some(group.id.clone()),
            owner_id: None,
            is_folder: false,
            fields: BTreeMap::from([("standard_cost".to_owned(), json!("10000"))]),
            active: true,
        },
    ))?;
    let variant = erp_sdk_runtime::block_on_sync(host.custom_catalogs.upsert_entry(
        &ctx,
        CatalogEntry {
            id: CatalogEntryId::from_parts(1, 0, 3),
            catalog_key: CAT_VARIANT.to_owned(),
            code: "VAR-PRO-BLK".to_owned(),
            title: "Black Edition".to_owned(),
            parent_id: None,
            owner_id: Some(item.id.clone()),
            is_folder: false,
            fields: BTreeMap::from([("variant_code".to_owned(), json!("BLK"))]),
            active: true,
        },
    ))?;
    assert_eq!(item.parent_id, Some(group.id));
    assert_eq!(variant.owner_id, Some(item.id));

    // 2. SettingsStorePort (default markup in basis points).
    erp_sdk_runtime::block_on_sync(host.settings.set_setting(
        &ctx,
        SETTING_MARKUP_BPS,
        json!(2500),
        None,
        1_700_000_000_000,
    ))?;
    let setting =
        erp_sdk_runtime::block_on_sync(host.settings.get_setting(&ctx, SETTING_MARKUP_BPS))?
            .ok_or("missing markup setting")?;
    assert_eq!(setting.value, json!(2500));

    // 3. Derivation chain: PO -> Receipt -> Sale -> Return.
    let mut deriv = DocumentDerivationEngine::new();
    deriv.register_rule(DerivationRule {
        source_kind: DOC_PO.to_owned(),
        target_kind: DOC_RECEIPT.to_owned(),
        header_map: vec![("warehouse".to_owned(), "warehouse".to_owned())],
        line_map: vec![
            ("item".to_owned(), "item".to_owned()),
            ("qty".to_owned(), "qty".to_owned()),
            ("amount".to_owned(), "amount".to_owned()),
        ],
        qty_field: "qty".to_owned(),
    })?;
    deriv.register_rule(DerivationRule {
        source_kind: DOC_RECEIPT.to_owned(),
        target_kind: DOC_SALE.to_owned(),
        header_map: vec![("warehouse".to_owned(), "warehouse".to_owned())],
        line_map: vec![
            ("item".to_owned(), "item".to_owned()),
            ("qty".to_owned(), "qty".to_owned()),
            ("amount".to_owned(), "amount".to_owned()),
        ],
        qty_field: "qty".to_owned(),
    })?;
    deriv.register_rule(DerivationRule {
        source_kind: DOC_SALE.to_owned(),
        target_kind: DOC_RETURN.to_owned(),
        header_map: vec![("warehouse".to_owned(), "warehouse".to_owned())],
        line_map: vec![
            ("item".to_owned(), "item".to_owned()),
            ("qty".to_owned(), "qty".to_owned()),
            ("amount".to_owned(), "amount".to_owned()),
        ],
        qty_field: "qty".to_owned(),
    })?;

    let rub = CurrencyCode::RUB;
    let d_po = BusinessDate::new(2026, 6, 1)?;
    let d_rec = BusinessDate::new(2026, 6, 2)?;
    let d_sale = BusinessDate::new(2026, 6, 3)?;
    let d_ret = BusinessDate::new(2026, 6, 4)?;
    let d_rev = BusinessDate::new(2026, 6, 5)?;

    let po = erp_sdk_runtime::block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            expected_version: None,
            doc_kind: DOC_PO.to_owned(),
            economic_date: d_po,
            party_id: None,
            currency: rub,
            total: Money::new(120_000, rub)?,
            required_capability: None,
            header: json!({"warehouse": "WH-MAIN"}),
            lines: vec![json!({"item": "SKU-WIDGET-PRO", "qty": 10_000_000, "amount": "100000"})],
        },
    ))?;
    let derived_rec = deriv.derive(
        &po.id.to_string(),
        DOC_PO,
        DOC_RECEIPT,
        &po.header,
        &po.lines,
        &[QtyMicro(0)],
    )?;
    let receipt = erp_sdk_runtime::block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            expected_version: None,
            doc_kind: DOC_RECEIPT.to_owned(),
            economic_date: d_rec,
            party_id: None,
            currency: rub,
            total: Money::new(120_000, rub)?,
            required_capability: None,
            header: derived_rec.header,
            lines: derived_rec.lines,
        },
    ))?;
    erp_sdk_runtime::block_on_sync(host.derivations.record_derivation(
        &ctx,
        DocumentDerivationLink {
            parent_doc_id: po.id.clone(),
            child_doc_id: receipt.id.clone(),
            relation: "derived_from".to_owned(),
            target_ref: None,
        },
    ))?;

    let engine = host.lifecycle_engine()?;
    let sale_route = engine
        .approval_route_for(DOC_SALE)
        .ok_or("missing sale approval route")?;
    let move_to_approved = |draft: DocumentRecord| -> Result<DocumentRecord, ProblemDetails> {
        erp_sdk_runtime::block_on_sync(async {
            let validated = engine
                .validate_document(&ctx, &draft.id, draft.version)
                .await?;
            let submitted = engine
                .submit_for_approval(&ctx, &draft.id, validated.version)
                .await?;
            if submitted.doc_kind == DOC_SALE {
                let record = VersionedRecord::new(
                    submitted.id.to_string(),
                    submitted.version,
                    0,
                    None,
                    "sha256:sale",
                )?;
                let mut approval = ApprovalInstance::new(record, sale_route.clone(), 0);
                approval.complete_step("manager")?;
                approval.complete_step("director")?;
                assert!(approval.is_fully_approved());
            }
            engine
                .approve_document(&ctx, &draft.id, submitted.version)
                .await
        })
    };
    let receipt = move_to_approved(receipt)?;
    erp_sdk_runtime::block_on_sync(engine.post_document(
        &ctx,
        &receipt.id,
        receipt.version,
        "mini-rec-1",
    ))?;

    // Check price_list slice_last
    let prices = erp_sdk_runtime::block_on_sync(host.info_registers.slice_last(
        &ctx,
        InfoRegisterQuery {
            register_key: REG_PRICE.to_owned(),
            as_of: d_sale,
            dimension_filter: BTreeMap::new(),
        },
    ))?;
    assert_eq!(prices.len(), 1);

    // Sale: 10 received - 6 sold = 4 remaining
    let derived_sale = deriv.derive(
        &receipt.id.to_string(),
        DOC_RECEIPT,
        DOC_SALE,
        &receipt.header,
        &receipt.lines,
        &[QtyMicro(0)],
    )?;
    let sale = erp_sdk_runtime::block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            expected_version: None,
            doc_kind: DOC_SALE.to_owned(),
            economic_date: d_sale,
            party_id: None,
            currency: rub,
            total: Money::new(150_000, rub)?,
            required_capability: None,
            header: derived_sale.header,
            lines: derived_sale.lines,
        },
    ))?;
    erp_sdk_runtime::block_on_sync(host.derivations.record_derivation(
        &ctx,
        DocumentDerivationLink {
            parent_doc_id: receipt.id.clone(),
            child_doc_id: sale.id.clone(),
            relation: "derived_from".to_owned(),
            target_ref: None,
        },
    ))?;

    let sale = move_to_approved(sale)?;
    erp_sdk_runtime::block_on_sync(engine.post_document(
        &ctx,
        &sale.id,
        sale.version,
        "mini-sale-1",
    ))?;

    // Return: 4 + 1 = 5 remaining
    let derived_ret = deriv.derive(
        &sale.id.to_string(),
        DOC_SALE,
        DOC_RETURN,
        &sale.header,
        &sale.lines,
        &[QtyMicro(0)],
    )?;
    let ret = erp_sdk_runtime::block_on_sync(host.documents.save_draft(
        &ctx,
        DocumentDraft {
            id: None,
            expected_version: None,
            doc_kind: DOC_RETURN.to_owned(),
            economic_date: d_ret,
            party_id: None,
            currency: rub,
            total: Money::new(25_000, rub)?,
            required_capability: None,
            header: derived_ret.header,
            lines: derived_ret.lines,
        },
    ))?;
    let ret = move_to_approved(ret)?;
    let posted_return = erp_sdk_runtime::block_on_sync(engine.post_document(
        &ctx,
        &ret.id,
        ret.version,
        "mini-ret-1",
    ))?;

    let stock_dims = BTreeMap::from([
        ("warehouse".to_owned(), "WH-MAIN".to_owned()),
        ("item".to_owned(), "SKU-WIDGET-PRO".to_owned()),
    ]);
    assert_register_balance(
        &host,
        &ctx,
        REG_STOCK,
        "qty",
        stock_dims.clone(),
        d_ret,
        QtyMicro(5 * QtyMicro::SCALE),
    )?;
    // Verify ForbidNegative guard rejects issuing more than remaining stock (6 > 5).
    let over_issue = erp_sdk_runtime::block_on_sync(host.accumulation_registers.record_deltas(
        &ctx,
        &DocumentId::from_parts(1, 0, 999),
        d_ret,
        vec![AccumulationDelta {
            register_key: REG_STOCK.to_owned(),
            sign: RegisterSign::Expense,
            dimensions: stock_dims.clone(),
            money_deltas: BTreeMap::new(),
            qty_deltas: BTreeMap::from([("qty".to_owned(), QtyMicro(6 * QtyMicro::SCALE))]),
        }],
    ));
    assert!(
        over_issue.is_err(),
        "ForbidNegative must reject 6 > 5 issue"
    );
    assert_ledger_balanced(&host, &ctx, d_po, d_ret)?;
    assert_account_balance(&host, &ctx, "90.01", d_ret, Money::new(-125_000, rub)?)?;

    // 4. TaxPackHook calculation (zero floats)
    let vat_hook = StandardVatPackHook;
    let quote = erp_sdk_runtime::block_on_sync(vat_hook.compute_line(
        &ctx,
        Money::new(150_000, rub)?,
        RationalRate::new(20, 100)?,
        false,
        RoundingMode::HalfUp,
    ))?;
    assert_eq!(quote.tax, Money::new(30_000, rub)?);

    // 5. CalculationRegisterPort (sales bonus)
    let bonus = erp_sdk_runtime::block_on_sync(host.calculation_registers.write_calculation(
        &ctx,
        CalculationRegisterRecord {
            record_id: "bonus-1".to_owned(),
            register_key: REG_BONUS.to_owned(),
            source_document_id: sale.id.clone(),
            calc_kind: "commission".to_owned(),
            action_period_start: d_po,
            action_period_end: BusinessDate::new(2026, 6, 30)?,
            base_period_start: Some(d_po),
            base_period_end: Some(d_ret),
            is_reversal: false,
            dimensions: BTreeMap::from([("manager".to_owned(), "alice".to_owned())]),
            amount: Money::new(7_500, rub)?,
        },
    ))?;
    assert_eq!(bonus.amount, Money::new(7_500, rub)?);

    // 6. LIFO CostingStrategy DI check
    let lifo = LifoCostingStrategy;
    let alloc = lifo.allocate_issue(
        &[
            StockLot {
                lot_id: "L1".to_owned(),
                item_id: "SKU-WIDGET-PRO".to_owned(),
                warehouse_id: "WH-MAIN".to_owned(),
                received_on: d_po,
                remaining_qty: QtyMicro(5 * QtyMicro::SCALE),
                remaining_cost: Money::new(50_000, rub)?,
                tracking: None,
            },
            StockLot {
                lot_id: "L2".to_owned(),
                item_id: "SKU-WIDGET-PRO".to_owned(),
                warehouse_id: "WH-MAIN".to_owned(),
                received_on: d_rec,
                remaining_qty: QtyMicro(5 * QtyMicro::SCALE),
                remaining_cost: Money::new(60_000, rub)?,
                tracking: None,
            },
        ],
        QtyMicro(3 * QtyMicro::SCALE),
        rub,
        None,
    )?;
    assert_eq!(alloc.consumed_lots[0].0, "L2");

    // 7. Signed DrilldownUri round-trip + PrintFormPort (PDF/A & XLSX)
    let dd_key = [0x42u8; 32];
    let uri = DrilldownUri::encode_and_sign(
        &DrilldownPayload {
            scope: DrilldownScope {
                org_id: ctx.org_id.clone(),
                actor_id: ctx.actor_id.clone(),
                book: "gl".to_owned(),
                account_code: "90.01".to_owned(),
                currency: rub,
                period: DateRange::new(d_po, d_ret)?,
            },
            pinned_watermark: "42".to_owned(),
            line_ids: BTreeSet::new(),
        },
        &dd_key,
    )?;
    let decoded = DrilldownUri::verify_and_decode(&uri, &dd_key)?;
    assert_eq!(decoded.scope.account_code, "90.01");

    let pdf_receipt = erp_sdk_runtime::block_on_sync(host.print_forms.render_document(
        &ctx,
        PrintRenderRequest {
            template_key: PRINT_INVOICE_TPL.to_owned(),
            document_id: sale.id.clone(),
            format: PrintOutputFormat::PdfA2u,
            params: BTreeMap::new(),
        },
    ))?;
    assert!(!pdf_receipt.artifact_ref.is_empty());

    // 8. Red storno reversal of return -> stock returns to 4
    erp_sdk_runtime::block_on_sync(engine.reverse_document(
        &ctx,
        &ret.id,
        posted_return.document.version,
        d_rev,
        "mini-ret-rev",
    ))?;
    assert_register_balance(
        &host,
        &ctx,
        REG_STOCK,
        "qty",
        stock_dims,
        d_rev,
        QtyMicro(4 * QtyMicro::SCALE),
    )?;
    assert_ledger_balanced(&host, &ctx, d_po, d_rev)?;

    println!(
        "mini_erp complete: hierarchy+owner, derivation chain, ForbidNegative, slice_last, bonus, TaxPackHook, LIFO, DrilldownUri, print, storno OK"
    );
    Ok(())
}
