//! Extended unit-of-work transaction boundary (`DomainTx` / `PostingTransaction`) and
//! additional application ports: `CalculationRegisterPort`, `SettingsStorePort`,
//! `DocumentDerivationPort`, and `OutboxPublisherPort`.

use std::collections::BTreeMap;

use erp_sdk_core::{BusinessDate, DocumentId, EventEnvelope, Money, ProblemDetails, TenantCtx};
use erp_sdk_ports::BoxFuture;
use erp_sdk_workflow::{AccumulationDelta, InfoRegisterWrite, LedgerLeg};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::documents::{
    DocumentDraft, DocumentLinkRecord, DocumentRecord, DocumentStatusTransition,
};
use crate::ids::JournalEntryId;

// -----------------------------------------------------------------------------
// Calculation Register Port
// -----------------------------------------------------------------------------

/// Single entry inside a period-based calculation register (supporting displacement & reversal).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalculationRegisterRecord {
    /// Unique record identifier.
    pub record_id: String,
    /// Calculation register key.
    pub register_key: String,
    /// Originating document ID.
    pub source_document_id: DocumentId,
    /// Calculation kind identifier (e.g. `"bonus"`, `"commission"`).
    pub calc_kind: String,
    /// Action period start (inclusive).
    pub action_period_start: BusinessDate,
    /// Action period end (inclusive).
    pub action_period_end: BusinessDate,
    /// Optional base period start used for percentage/base recalculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_period_start: Option<BusinessDate>,
    /// Optional base period end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_period_end: Option<BusinessDate>,
    /// Whether this record is a reversal/recalculation entry.
    #[serde(default)]
    pub is_reversal: bool,
    /// Grouping dimensions (e.g. employee, seller, contract).
    pub dimensions: BTreeMap<String, String>,
    /// Calculated monetary result.
    pub amount: Money,
}

/// Port over calculation registers supporting action/base periods, displacement, and reversal.
pub trait CalculationRegisterPort: Send + Sync {
    /// Records a calculation entry inside `ctx.org_id`.
    fn write_calculation<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        record: CalculationRegisterRecord,
    ) -> BoxFuture<'a, Result<CalculationRegisterRecord, ProblemDetails>>;

    /// Queries calculation entries overlapping `[from_date, to_date]`.
    fn query_calculations<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        register_key: &'a str,
        from_date: BusinessDate,
        to_date: BusinessDate,
        dimension_filter: BTreeMap<String, String>,
    ) -> BoxFuture<'a, Result<Vec<CalculationRegisterRecord>, ProblemDetails>>;

    /// Emits reversing entries for all active records originating from `source_document_id`.
    fn reverse_calculations<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        register_key: &'a str,
        source_document_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<CalculationRegisterRecord>, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// Settings / Constants Store Port
// -----------------------------------------------------------------------------

/// Versioned organization/tenant parameter or constant record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingRecord {
    /// Dotted setting key (e.g. `"inventory.costing_method"`).
    pub key: String,
    /// Validated JSON value (zero floats).
    pub value: Value,
    /// Monotonic optimistic version number.
    pub version: u64,
    /// Optional required ability to modify this setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_ability: Option<String>,
    /// Update timestamp in epoch milliseconds.
    pub updated_at_ms: i64,
}

/// Versioned parameters & constants store scoped to tenant/organization.
pub trait SettingsStorePort: Send + Sync {
    /// Reads the current value of `key` for `ctx.org_id`.
    fn get_setting<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SettingRecord>, ProblemDetails>>;

    /// Sets `key` using optimistic CAS (`expected_version: Option<u64>`).
    fn set_setting<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        key: &'a str,
        value: Value,
        expected_version: Option<u64>,
        now_ms: i64,
    ) -> BoxFuture<'a, Result<SettingRecord, ProblemDetails>>;

    /// Lists all settings visible under `prefix` within `ctx.org_id`.
    fn list_settings<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        prefix: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SettingRecord>, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// Document Derivation Port
// -----------------------------------------------------------------------------

/// Persisted derivation/parent-child relation between two documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentDerivationLink {
    /// Source parent document ID.
    pub parent_doc_id: DocumentId,
    /// Derived child document ID.
    pub child_doc_id: DocumentId,
    /// Relation key (e.g. `"derived_from"`, `"journal_entry"`).
    pub relation: String,
    /// Optional opaque target reference (e.g. `jrn_...` journal entry ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
}

/// Port tracking document derivation trees and persistent document-to-journal references.
pub trait DocumentDerivationPort: Send + Sync {
    /// Persists a derivation or auxiliary relation link.
    fn record_derivation<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        link: DocumentDerivationLink,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>>;

    /// Lists derived children of `parent_doc_id`.
    fn list_children<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        parent_doc_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<DocumentDerivationLink>, ProblemDetails>>;

    /// Lists parent links for `child_doc_id`.
    fn list_parents<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        child_doc_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<DocumentDerivationLink>, ProblemDetails>>;

    /// Looks up the latest committed journal entry ID linked to `document_id`.
    fn find_journal_for_document<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        document_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Option<JournalEntryId>, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// Transactional Outbox Publisher Port
// -----------------------------------------------------------------------------

/// Durable outbox enqueue port bound strictly inside business transaction boundaries.
pub trait OutboxPublisherPort: Send + Sync {
    /// Enqueues an [`EventEnvelope`] durably inside the caller's organization scope.
    fn enqueue_outbox<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        event: EventEnvelope,
    ) -> BoxFuture<'a, Result<String, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// Atomic Unit-of-Work (`DomainTx` / `PostingTransaction`)
// -----------------------------------------------------------------------------

/// Atomic mutation bundle executed inside a single DB transaction (`DomainTx` / `PostingTransaction`).
/// Either ALL operations commit together (document + GL + registers + links + outbox) or ALL roll back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostingTransaction {
    /// Optional document draft to upsert before status transition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upsert_document: Option<DocumentDraft>,
    /// Optional transition checked against the state immediately after saving the draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_status: Option<DocumentStatusTransition>,
    /// Optional idempotency key + economic date + balanced ledger legs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_posting: Option<(String, DocumentId, BusinessDate, Vec<LedgerLeg>)>,
    /// Optional reversal target `(journal_entry_id, reversal_date, idempotency_key)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_reversal: Option<(JournalEntryId, BusinessDate, String)>,
    /// Accumulation deltas appended atomically `(source_doc_id, economic_date, deltas)`.
    #[serde(default)]
    pub accumulation_deltas: Vec<(DocumentId, BusinessDate, Vec<AccumulationDelta>)>,
    /// Accumulation reversals executed atomically `(source_doc_id, reversal_date)`.
    #[serde(default)]
    pub accumulation_reversals: Vec<(DocumentId, BusinessDate)>,
    /// Bitemporal info register records written atomically.
    #[serde(default)]
    pub info_writes: Vec<InfoRegisterWrite>,
    /// Calculation register records written atomically.
    #[serde(default)]
    pub calculation_writes: Vec<CalculationRegisterRecord>,
    /// Traceability links persisted atomically.
    #[serde(default)]
    pub document_links: Vec<DocumentLinkRecord>,
    /// Derivation / journal links persisted atomically.
    #[serde(default)]
    pub derivation_links: Vec<DocumentDerivationLink>,
    /// Integration/domain events enqueued into durable outbox inside the SAME transaction.
    #[serde(default)]
    pub outbox_events: Vec<EventEnvelope>,
}

impl PostingTransaction {
    /// Checks document identity and lifecycle rules before applying any writes.
    pub fn validate_document_ops(&self) -> Result<(), ProblemDetails> {
        if let Some(tr) = &self.transition_status {
            if let Some(draft) = &self.upsert_document
                && draft.id.as_ref() != Some(&tr.document_id)
            {
                return Err(ProblemDetails::from_code(
                    "aifina.validation.invalid_payload",
                    "transition_status.document_id must match upsert_document.id",
                )
                .with_status(422));
            }
            tr.validate()?;
        }
        Ok(())
    }
}

/// Receipt returned after an atomic [`PostingTransaction`] commits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainTxReceipt {
    /// Updated or created document record, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<DocumentRecord>,
    /// Committed journal entry ID, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<JournalEntryId>,
    /// Number of outbox events durably enqueued inside the same transaction.
    pub outbox_enqueued: usize,
    /// Number of accumulation delta batches written.
    pub accumulation_batches: usize,
    /// Number of info register records written.
    pub info_written: usize,
    /// Number of calculation register records written.
    pub calculations_written: usize,
}

/// Ergonomic alias for [`PostingTransaction`].
pub type DomainTx = PostingTransaction;

/// Transactional unit-of-work coordinator implemented identically by testing sandbox, SQLite, and PG19.
pub trait DomainTxManagerPort: Send + Sync {
    /// Executes `tx` strictly atomically under `ctx`. Any error rolls back ALL writes in `tx`.
    fn commit_atomic<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        tx: PostingTransaction,
    ) -> BoxFuture<'a, Result<DomainTxReceipt, ProblemDetails>>;
}
