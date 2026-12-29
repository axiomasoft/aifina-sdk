//! General ledger posting, accumulation register, and bitemporal info register ports.

use std::collections::BTreeMap;

use erp_sdk_core::{
    BusinessDate, CurrencyCode, DocumentId, Money, ProblemDetails, QtyMicro, TenantCtx,
};
use erp_sdk_ports::BoxFuture;
use erp_sdk_workflow::{AccumulationDelta, InfoRegisterWrite, LedgerLeg};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::JournalEntryId;

/// Balanced multi-leg general ledger posting request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalPostRequest {
    /// Idempotency key preventing duplicate postings.
    pub idempotency_key: String,
    /// Originating document ID.
    pub source_document_id: DocumentId,
    /// Economic posting date.
    pub economic_date: BusinessDate,
    /// Compound double-entry legs (`sum(Debit) == sum(Credit)` per currency).
    pub legs: Vec<LedgerLeg>,
}

/// Receipt returned after committing a balanced journal entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalPostReceipt {
    /// Assigned journal entry identifier (`jrn_...`).
    pub journal_entry_id: JournalEntryId,
    /// Economic posting date.
    pub economic_date: BusinessDate,
    /// Number of committed legs.
    pub leg_count: usize,
    /// Total debit amount per currency.
    pub debit_totals: BTreeMap<CurrencyCode, Money>,
}

/// Single account row in a trial balance query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialBalanceRow {
    /// Account code.
    pub account_code: String,
    /// Currency.
    pub currency: CurrencyCode,
    /// Total debits posted up to end date.
    pub debit_turnover: Money,
    /// Total credits posted up to end date.
    pub credit_turnover: Money,
    /// Signed net balance (`debits - credits`).
    pub net_balance: Money,
}

/// Committed journal entry header and legs returned for account cards, general ledger, and drilldown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntrySummary {
    /// Journal entry identifier (`jrn_...`).
    pub journal_entry_id: JournalEntryId,
    /// Originating business document identifier.
    pub source_document_id: DocumentId,
    /// Economic posting date.
    pub economic_date: BusinessDate,
    /// Optional original journal entry ID if this entry is a reversal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reversal_of: Option<JournalEntryId>,
    /// Committed balanced legs.
    pub legs: Vec<LedgerLeg>,
}

/// General ledger posting and balance query port.
pub trait LedgerPostingPort: Send + Sync {
    /// Atomically validates double-entry balance and commits `request`.
    fn post_journal<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: JournalPostRequest,
    ) -> BoxFuture<'a, Result<JournalPostReceipt, ProblemDetails>>;

    /// Reverses a committed journal entry via exact opposite legs on `reversal_date`.
    fn reverse_journal<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        journal_entry_id: &'a JournalEntryId,
        reversal_date: BusinessDate,
        idempotency_key: &'a str,
    ) -> BoxFuture<'a, Result<JournalPostReceipt, ProblemDetails>>;

    /// Computes trial balance rows over `[from_date, to_date]`.
    fn get_trial_balance<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        from_date: BusinessDate,
        to_date: BusinessDate,
    ) -> BoxFuture<'a, Result<Vec<TrialBalanceRow>, ProblemDetails>>;

    /// Computes the signed net balance (`debits - credits`) for one account as of `as_of`.
    fn get_account_balance<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        account_code: &'a str,
        currency: CurrencyCode,
        as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<Money, ProblemDetails>>;

    /// Lists committed journal entries in `[from_date, to_date]`, optionally filtered by `account_code`.
    fn list_journal_entries<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        from_date: BusinessDate,
        to_date: BusinessDate,
        account_code: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<JournalEntrySummary>, ProblemDetails>> {
        let _ = (ctx, from_date, to_date, account_code);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.ledger.list_unsupported",
                "this LedgerPostingPort backend does not implement list_journal_entries",
            )
            .with_status(501))
        })
    }
}

/// Point-in-time balance query over an accumulation register.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccumulationBalanceQuery {
    /// Register key.
    pub register_key: String,
    /// Inclusive cutoff date.
    pub as_of: BusinessDate,
    /// Exact-match dimension filter.
    pub dimension_filter: BTreeMap<String, String>,
}

/// Period turnover query over an accumulation register.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccumulationTurnoverQuery {
    /// Register key.
    pub register_key: String,
    /// Inclusive start date.
    pub from_date: BusinessDate,
    /// Inclusive end date.
    pub to_date: BusinessDate,
    /// Exact-match dimension filter.
    pub dimension_filter: BTreeMap<String, String>,
}

/// Running balance slice row returned by an accumulation register.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccumulationBalanceRow {
    /// Grouping dimensions.
    pub dimensions: BTreeMap<String, String>,
    /// Monetary balances.
    pub money_balances: BTreeMap<String, Money>,
    /// Quantity balances.
    pub qty_balances: BTreeMap<String, QtyMicro>,
}

/// Period turnover row returned by an accumulation register.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccumulationTurnoverRow {
    /// Grouping dimensions.
    pub dimensions: BTreeMap<String, String>,
    /// Receipt money totals.
    pub money_receipts: BTreeMap<String, Money>,
    /// Expense money totals.
    pub money_expenses: BTreeMap<String, Money>,
    /// Receipt quantity totals.
    pub qty_receipts: BTreeMap<String, QtyMicro>,
    /// Expense quantity totals.
    pub qty_expenses: BTreeMap<String, QtyMicro>,
}

/// Combined opening balance, period turnovers, and closing balance row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccumulationBalanceTurnoverRow {
    /// Grouping dimensions.
    pub dimensions: BTreeMap<String, String>,
    /// Opening money balances strictly before `from_date`.
    pub opening_money: BTreeMap<String, Money>,
    /// Money receipts during `[from_date, to_date]`.
    pub receipt_money: BTreeMap<String, Money>,
    /// Money expenses during `[from_date, to_date]`.
    pub expense_money: BTreeMap<String, Money>,
    /// Closing money balances as of `to_date`.
    pub closing_money: BTreeMap<String, Money>,
    /// Opening qty balances strictly before `from_date`.
    pub opening_qty: BTreeMap<String, QtyMicro>,
    /// Qty receipts during `[from_date, to_date]`.
    pub receipt_qty: BTreeMap<String, QtyMicro>,
    /// Qty expenses during `[from_date, to_date]`.
    pub expense_qty: BTreeMap<String, QtyMicro>,
    /// Closing qty balances as of `to_date`.
    pub closing_qty: BTreeMap<String, QtyMicro>,
}

/// Read/write port over accumulation registers (with `BalanceGuard` enforcement).
pub trait AccumulationRegisterPort: Send + Sync {
    /// Appends signed deltas emitted by `source_document_id`, rejecting forbidden negative balances.
    fn record_deltas<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        source_document_id: &'a DocumentId,
        economic_date: BusinessDate,
        deltas: Vec<AccumulationDelta>,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>>;

    /// Reverses previously appended deltas for `source_document_id` on `reversal_date`.
    fn reverse_deltas<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        source_document_id: &'a DocumentId,
        reversal_date: BusinessDate,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>>;

    /// Queries point-in-time running balances.
    fn query_balances<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: AccumulationBalanceQuery,
    ) -> BoxFuture<'a, Result<Vec<AccumulationBalanceRow>, ProblemDetails>>;

    /// Queries period receipt/expense turnovers.
    fn query_turnovers<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: AccumulationTurnoverQuery,
    ) -> BoxFuture<'a, Result<Vec<AccumulationTurnoverRow>, ProblemDetails>>;

    /// Queries combined opening balance, period turnovers, and closing balance.
    fn query_balances_and_turnovers<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: AccumulationTurnoverQuery,
    ) -> BoxFuture<'a, Result<Vec<AccumulationBalanceTurnoverRow>, ProblemDetails>>;
}

/// Query over an effective-dated / bitemporal information register.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoRegisterQuery {
    /// Register key.
    pub register_key: String,
    /// Cutoff valid date.
    pub as_of: BusinessDate,
    /// Optional exact-match dimension filter.
    pub dimension_filter: BTreeMap<String, String>,
}

/// Single effective-dated record returned by an information register.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoRegisterEntry {
    /// Register key.
    pub register_key: String,
    /// Effective valid-from business date.
    pub valid_from: BusinessDate,
    /// Monotonic recording timestamp (`known_at`) in Unix epoch ms.
    pub known_at_ms: i64,
    /// Slice dimensions.
    pub dimensions: BTreeMap<String, String>,
    /// Stored attribute values.
    pub values: BTreeMap<String, Value>,
}

/// Read/write port over bitemporal information registers (`slice_last`, `slice_first`, history).
pub trait InfoRegisterPort: Send + Sync {
    /// Appends an effective-dated record.
    fn write_record<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        record: InfoRegisterWrite,
    ) -> BoxFuture<'a, Result<InfoRegisterEntry, ProblemDetails>>;

    /// Returns the latest entry per dimension tuple with `valid_from <= query.as_of`.
    fn slice_last<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: InfoRegisterQuery,
    ) -> BoxFuture<'a, Result<Vec<InfoRegisterEntry>, ProblemDetails>>;

    /// Returns the earliest entry per dimension tuple with `valid_from >= query.as_of`.
    fn slice_first<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: InfoRegisterQuery,
    ) -> BoxFuture<'a, Result<Vec<InfoRegisterEntry>, ProblemDetails>>;

    /// Returns complete chronological history matching `dimension_filter`.
    fn query_history<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        register_key: &'a str,
        dimension_filter: BTreeMap<String, String>,
    ) -> BoxFuture<'a, Result<Vec<InfoRegisterEntry>, ProblemDetails>>;
}
