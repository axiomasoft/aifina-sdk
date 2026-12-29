//! Tax calculation, treasury, fixed assets, analytical report query, and print rendering ports.

use std::collections::BTreeMap;

use erp_sdk_core::{
    BusinessDate, CurrencyCode, DocumentId, Money, ProblemDetails, QtyMicro, RationalRate,
    RoundingMode, TenantCtx,
};
use erp_sdk_metadata::PrintOutputFormat;
use erp_sdk_ports::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{AssetId, PartyId, PaymentRequestId};

// -----------------------------------------------------------------------------
// Tax Calculation
// -----------------------------------------------------------------------------

/// Input for computing tax on a single document line with exact arithmetic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxLineInput {
    /// Line base amount (net or gross depending on `inclusive`).
    pub amount: Money,
    /// Exact rational tax rate (e.g. `20/100`, `5/100`, `0/100`).
    pub rate: RationalRate,
    /// `true` when `amount` already includes tax.
    pub inclusive: bool,
    /// Explicit rounding rule (zero hidden defaults).
    pub rounding: RoundingMode,
}

/// Exact computed net/tax/gross decomposition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxLineResult {
    /// Amount excluding tax.
    pub net: Money,
    /// Calculated tax amount.
    pub tax: Money,
    /// Amount including tax (`net + tax`).
    pub gross: Money,
}

/// Active tax regime snapshot for an organization on a given date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxRegimeSnapshot {
    /// Regime identifier (e.g. `"standard_vat"`, `"simplified_tax"`).
    pub regime_code: String,
    /// Effective date.
    pub effective_from: BusinessDate,
    /// Default VAT/sales tax rate.
    pub default_rate: RationalRate,
    /// Functional currency.
    pub currency: CurrencyCode,
}

/// Jurisdiction-neutral tax calculation port.
pub trait TaxCalculationPort: Send + Sync {
    /// Computes net, tax, and gross using checked integer arithmetic.
    fn compute_line_tax<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        input: TaxLineInput,
    ) -> BoxFuture<'a, Result<TaxLineResult, ProblemDetails>>;

    /// Reads the active tax regime snapshot on `as_of`.
    fn get_active_regime<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<TaxRegimeSnapshot, ProblemDetails>>;

    /// Persists an effective-dated tax regime snapshot for `ctx.org_id`.
    fn set_active_regime<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        regime: TaxRegimeSnapshot,
    ) -> BoxFuture<'a, Result<TaxRegimeSnapshot, ProblemDetails>> {
        let _ = (ctx, regime);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.tax.write_unsupported",
                "this TaxCalculationPort backend does not implement set_active_regime",
            )
            .with_status(501))
        })
    }
}

// -----------------------------------------------------------------------------
// Treasury
// -----------------------------------------------------------------------------

/// Draft payment request submitted to treasury workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentRequestDraft {
    /// Optional source document ID.
    pub source_document_id: Option<DocumentId>,
    /// Beneficiary counterparty ID.
    pub party_id: PartyId,
    /// Exact requested amount.
    pub amount: Money,
    /// Requested payment date.
    pub due_date: BusinessDate,
    /// Budget category code.
    pub budget_code: String,
    /// Payment purpose description.
    pub purpose: String,
}

/// Persisted payment request record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentRequestRecord {
    /// Payment request ID (`prq_...`).
    pub id: PaymentRequestId,
    /// Optional source document.
    pub source_document_id: Option<DocumentId>,
    /// Beneficiary counterparty.
    pub party_id: PartyId,
    /// Exact amount.
    pub amount: Money,
    /// Due date.
    pub due_date: BusinessDate,
    /// Budget category code.
    pub budget_code: String,
    /// Status string (e.g. `"draft"`, `"approved"`, `"paid"`).
    pub status: String,
    /// Payment purpose.
    pub purpose: String,
}

/// Budget limit snapshot for preflight checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetLimitSnapshot {
    /// Budget category code.
    pub budget_code: String,
    /// Period (`"YYYY-MM"`).
    pub period: String,
    /// Approved ceiling.
    pub limit_amount: Money,
    /// Already committed/spent amount.
    pub consumed_amount: Money,
    /// Remaining available amount (`limit_amount - consumed_amount`).
    pub remaining_amount: Money,
}

/// Treasury & budget control port.
pub trait TreasuryPort: Send + Sync {
    /// Creates a draft payment request (checks budget limits fail-closed).
    fn create_payment_request<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        draft: PaymentRequestDraft,
    ) -> BoxFuture<'a, Result<PaymentRequestRecord, ProblemDetails>>;

    /// Reads budget limit availability for `(budget_code, period)`.
    fn get_budget_limit<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        budget_code: &'a str,
        period: &'a str,
    ) -> BoxFuture<'a, Result<Option<BudgetLimitSnapshot>, ProblemDetails>>;

    /// Lists payment requests for `ctx.org_id`.
    fn list_payment_requests<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<PaymentRequestRecord>, ProblemDetails>>;

    /// Configures or updates a budget limit snapshot for `ctx.org_id`.
    fn set_budget_limit<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        snapshot: BudgetLimitSnapshot,
    ) -> BoxFuture<'a, Result<BudgetLimitSnapshot, ProblemDetails>> {
        let _ = (ctx, snapshot);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.treasury.write_unsupported",
                "this TreasuryPort backend does not implement set_budget_limit",
            )
            .with_status(501))
        })
    }

    /// Transitions a payment request status (e.g. `"draft" -> "approved" -> "paid"`).
    fn transition_payment_request<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        id: &'a PaymentRequestId,
        next_status: &'a str,
    ) -> BoxFuture<'a, Result<PaymentRequestRecord, ProblemDetails>> {
        let _ = (ctx, id, next_status);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.treasury.write_unsupported",
                "this TreasuryPort backend does not implement transition_payment_request",
            )
            .with_status(501))
        })
    }
}

// -----------------------------------------------------------------------------
// Fixed Assets
// -----------------------------------------------------------------------------

/// Fixed or intangible asset summary record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetRecord {
    /// Asset identifier (`ast_...`).
    pub asset_id: AssetId,
    /// Inventory number.
    pub inventory_number: String,
    /// Asset title.
    pub title: String,
    /// Initial capitalized cost.
    pub initial_cost: Money,
    /// Accumulated depreciation.
    pub accumulated_depreciation: Money,
    /// Residual carrying amount.
    pub net_book_value: Money,
    /// Commissioning date.
    pub commissioned_on: BusinessDate,
}

/// Read port over the fixed/intangible asset directory.
pub trait AssetDirectoryPort: Send + Sync {
    /// Fetches an asset by ID.
    fn get_asset<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        asset_id: &'a AssetId,
    ) -> BoxFuture<'a, Result<Option<AssetRecord>, ProblemDetails>>;

    /// Lists all assets in `ctx.org_id`.
    fn list_assets<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Vec<AssetRecord>, ProblemDetails>>;

    /// Creates or updates a fixed/intangible asset record in `ctx.org_id`.
    fn upsert_asset<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        asset: AssetRecord,
    ) -> BoxFuture<'a, Result<AssetRecord, ProblemDetails>> {
        let _ = (ctx, asset);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.assets.write_unsupported",
                "this AssetDirectoryPort backend does not implement upsert_asset",
            )
            .with_status(501))
        })
    }
}

// -----------------------------------------------------------------------------
// Analytical Reports & Print Rendering
// -----------------------------------------------------------------------------

/// Strongly-typed cell value inside a report result set (zero floats).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ReportCellValue {
    /// UTF-8 text.
    Text(String),
    /// Exact minor-unit money.
    Money(Money),
    /// Fixed-scale quantity.
    Qty(QtyMicro),
    /// Calendar date.
    Date(BusinessDate),
    /// Exact integer.
    Int(i64),
    /// Boolean value.
    Bool(bool),
    /// Null / absent value.
    Null,
}

/// Execution request for a registered [`ReportSpec`](erp_sdk_metadata::ReportSpec).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportQueryRequest {
    /// Dotted report key.
    pub report_key: String,
    /// Inclusive start date.
    pub from_date: BusinessDate,
    /// Inclusive end date.
    pub to_date: BusinessDate,
    /// Parameter values.
    pub filters: BTreeMap<String, Value>,
}

/// Single output row of a report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportResultRow {
    /// Column key to typed cell value mapping.
    pub cells: BTreeMap<String, ReportCellValue>,
}

/// Tabular result set returned by [`ReportQueryPort`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportResultSet {
    /// Report key.
    pub report_key: String,
    /// Ordered column keys.
    pub columns: Vec<String>,
    /// Data rows.
    pub rows: Vec<ReportResultRow>,
    /// Optional summary totals row.
    pub totals: BTreeMap<String, ReportCellValue>,
}

/// Analytical report execution port supporting declarative reports and typed [`QueryDslSpec`].
pub trait ReportQueryPort: Send + Sync {
    /// Executes a declarative report scoped to `ctx.org_id`.
    fn run_report<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: ReportQueryRequest,
    ) -> BoxFuture<'a, Result<ReportResultSet, ProblemDetails>>;

    /// Executes a validated typed [`erp_sdk_metadata::QueryDslSpec`] with bound parameters.
    fn run_query_dsl<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        spec: &'a erp_sdk_metadata::QueryDslSpec,
        params: BTreeMap<String, Value>,
    ) -> BoxFuture<'a, Result<ReportResultSet, ProblemDetails>> {
        let _ = (ctx, spec, params);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.reporting.query_dsl_unsupported",
                "this ReportQueryPort backend does not implement QueryDslSpec execution",
            )
            .with_status(501))
        })
    }
}

/// Request to render a printable form for a business document.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintRenderRequest {
    /// Registered template key.
    pub template_key: String,
    /// Target document identifier.
    pub document_id: DocumentId,
    /// Output format (`PdfA2u`, `PdfA3u`, `Xlsx`).
    pub format: PrintOutputFormat,
    /// Additional render parameters.
    pub params: BTreeMap<String, Value>,
}

/// Artifact receipt returned after rendering a printable form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintRenderReceipt {
    /// Content-addressed artifact identifier or storage ref.
    pub artifact_ref: String,
    /// Rendered format.
    pub format: PrintOutputFormat,
    /// SHA-256 hex digest of rendered bytes.
    pub sha256_hex: String,
    /// Byte length of rendered artifact.
    pub size_bytes: u64,
}

/// Printable document rendering port (Typst PDF/A & streaming XLSX).
pub trait PrintFormPort: Send + Sync {
    /// Renders `request` under `ctx.org_id` isolation.
    fn render_document<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: PrintRenderRequest,
    ) -> BoxFuture<'a, Result<PrintRenderReceipt, ProblemDetails>>;
}
