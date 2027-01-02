//! High-level document lifecycle orchestration over domain ports and atomic `DomainTx`.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use aifina_sdk_documents::{DocumentDerivationEngine, check_period_open};
use aifina_sdk_domain::SettingsStorePort;
use aifina_sdk_domain::ids::JournalEntryId;
use aifina_sdk_domain::{
    DocumentDerivationPort, DocumentRecord, DocumentStatusTransition, DocumentStorePort,
    DomainTxManagerPort, PostingTransaction,
};
use erp_sdk_core::{
    BusinessDate, DocumentId, EventEnvelope, EventKind, EventMetadata, ProblemDetails, TenantCtx,
};
use erp_sdk_metadata::{NumberSequenceTracker, NumberingSeriesSpec};
use erp_sdk_workflow::{
    ApprovalGraph, DocumentPostingHook, DocumentStatus, OptionalCapabilityGuard,
};
use serde_json::json;

mod derivation;
mod posting;

const PERIOD_LOCKED_THROUGH_KEY: &str = "accounting.period_locked_through";

pub use posting::PostedDocumentReceipt;
use posting::{build_posting_plan, posting_ctx, posting_transaction};

fn missing_receipt_document() -> ProblemDetails {
    ProblemDetails::from_code(
        "aifina.sdk.missing_tx_receipt_document",
        "transaction receipt omitted the transitioned document",
    )
    .with_status(500)
}

/// Orchestrates document validation, approval, posting and reversal.
/// Each transition commits the document, ledger, registers, links and outbox
/// atomically through [`DomainTxManagerPort`].
pub struct DocumentLifecycleEngine {
    documents: Arc<dyn DocumentStorePort>,
    tx_manager: Arc<dyn DomainTxManagerPort>,
    derivations: Option<Arc<dyn DocumentDerivationPort>>,
    settings: Option<Arc<dyn SettingsStorePort>>,
    numbering_specs: BTreeMap<String, NumberingSeriesSpec>,
    number_tracker: RwLock<NumberSequenceTracker>,
    derivation_engine: Option<Arc<DocumentDerivationEngine>>,
    approval_routes: BTreeMap<String, ApprovalGraph>,
    expected_doc_kind: Option<String>,
    capability_guard: Option<Arc<RwLock<OptionalCapabilityGuard>>>,
    clock_fn: Arc<dyn Fn() -> i64 + Send + Sync>,
    hooks: RwLock<Vec<Arc<dyn DocumentPostingHook>>>,
}

impl DocumentLifecycleEngine {
    /// Constructs a lifecycle engine backed by an atomic [`DomainTxManagerPort`].
    /// Lifecycle events are enqueued exactly once through the transaction's durable outbox.
    #[must_use]
    pub fn new(
        documents: Arc<dyn DocumentStorePort>,
        tx_manager: Arc<dyn DomainTxManagerPort>,
    ) -> Self {
        Self {
            documents,
            tx_manager,
            derivations: None,
            settings: None,
            numbering_specs: BTreeMap::new(),
            number_tracker: RwLock::new(NumberSequenceTracker::new()),
            derivation_engine: None,
            approval_routes: BTreeMap::new(),
            expected_doc_kind: None,
            capability_guard: None,
            clock_fn: Arc::new(|| 0),
            hooks: RwLock::new(Vec::new()),
        }
    }

    /// Replaces the atomic [`DomainTxManagerPort`] used for posting and reversal.
    #[must_use]
    pub fn with_tx_manager(mut self, tx_manager: Arc<dyn DomainTxManagerPort>) -> Self {
        self.tx_manager = tx_manager;
        self
    }

    /// Attaches a [`SettingsStorePort`] used to enforce `accounting.period_locked_through`.
    #[must_use]
    pub fn with_settings(mut self, settings: Arc<dyn SettingsStorePort>) -> Self {
        self.settings = Some(settings);
        self
    }

    /// Attaches metadata [`NumberingSeriesSpec`] definitions keyed by document kind.
    #[must_use]
    pub fn with_numbering(mut self, specs: BTreeMap<String, NumberingSeriesSpec>) -> Self {
        self.numbering_specs = specs;
        self
    }

    /// Attaches a [`DocumentDerivationEngine`] enabling [`Self::derive_document`].
    #[must_use]
    pub fn with_derivation_engine(mut self, engine: Arc<DocumentDerivationEngine>) -> Self {
        self.derivation_engine = Some(engine);
        self
    }

    async fn check_org_period_open(
        &self,
        ctx: &TenantCtx,
        economic_date: BusinessDate,
    ) -> Result<(), ProblemDetails> {
        let Some(settings) = &self.settings else {
            return Ok(());
        };
        let Some(rec) = settings.get_setting(ctx, PERIOD_LOCKED_THROUGH_KEY).await? else {
            return Ok(());
        };
        let cutoff_str = rec.value.as_str().ok_or_else(|| {
            ProblemDetails::from_code(
                "aifina.documents.invalid_period_lock",
                "period lock must be a date string",
            )
            .with_status(500)
        })?;
        let cutoff = BusinessDate::parse(cutoff_str).map_err(|e| {
            ProblemDetails::from_code(
                "aifina.documents.invalid_period_lock",
                format!("invalid `{PERIOD_LOCKED_THROUGH_KEY}` value: {e}"),
            )
            .with_status(500)
        })?;
        check_period_open(economic_date, Some(cutoff))
    }

    /// Allocate a number in this engine for a non-persistent document series.
    /// Persistent numbering remains the responsibility of the transactional store.
    pub fn allocate_doc_number(
        &self,
        ctx: &TenantCtx,
        doc_kind: &str,
        economic_date: BusinessDate,
    ) -> Result<Option<String>, ProblemDetails> {
        let Some(spec) = self.numbering_specs.get(doc_kind) else {
            return Ok(None);
        };
        let mut tracker = self.number_tracker.write().map_err(|_| {
            ProblemDetails::from_code("aifina.infra.lock_poisoned", "numbering lock poisoned")
                .with_status(500)
        })?;
        tracker
            .allocate_next(ctx.org_id.as_str(), doc_kind, spec, economic_date)
            .map(Some)
    }

    /// Attaches a persistent [`DocumentDerivationPort`] for restart-safe document-to-journal lookup.
    #[must_use]
    pub fn with_derivations(mut self, derivations: Arc<dyn DocumentDerivationPort>) -> Self {
        self.derivations = Some(derivations);
        self
    }

    /// Requires approval before posting documents of the configured kinds.
    #[must_use]
    pub fn with_approval_routes(mut self, routes: BTreeMap<String, ApprovalGraph>) -> Self {
        self.approval_routes = routes;
        self
    }

    /// Returns the approval graph registered for a document kind.
    #[must_use]
    pub fn approval_route_for(&self, doc_kind: &str) -> Option<&ApprovalGraph> {
        self.approval_routes.get(doc_kind)
    }

    /// Restricts both document reads and atomic transitions to one document kind.
    #[must_use]
    pub fn with_expected_doc_kind(mut self, doc_kind: impl Into<String>) -> Self {
        self.expected_doc_kind = Some(doc_kind.into());
        self
    }

    /// Supplies UTC epoch milliseconds for lifecycle events.
    #[must_use]
    pub fn with_clock(mut self, clock_fn: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.clock_fn = clock_fn;
        self
    }

    /// Attaches an optional capability guard enforced before posting new documents.
    #[must_use]
    pub fn with_capability_guard(mut self, guard: Arc<RwLock<OptionalCapabilityGuard>>) -> Self {
        self.capability_guard = Some(guard);
        self
    }

    /// Registers a [`DocumentPostingHook`] (automatically sorted by priority, then hook_id).
    pub fn register_hook(&self, hook: Arc<dyn DocumentPostingHook>) -> Result<(), ProblemDetails> {
        let mut hooks = self.hooks.write().map_err(|_| {
            ProblemDetails::from_code("aifina.infra.lock_poisoned", "posting hook lock poisoned")
                .with_status(500)
        })?;
        if hooks.iter().any(|h| h.hook_id() == hook.hook_id()) {
            return Err(ProblemDetails::from_code(
                "aifina.workflow.duplicate_hook",
                format!("posting hook `{}` is already registered", hook.hook_id()),
            )
            .with_status(409));
        }
        hooks.push(hook);
        hooks.sort_by(|a, b| (a.priority(), a.hook_id()).cmp(&(b.priority(), b.hook_id())));
        Ok(())
    }

    async fn scoped_document(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
    ) -> Result<DocumentRecord, ProblemDetails> {
        let kind = self.expected_doc_kind.as_deref();
        let doc = self
            .documents
            .get_document(ctx, document_id)
            .await?
            .filter(|doc| kind.is_none_or(|k| doc.doc_kind == k))
            .ok_or_else(|| {
                ProblemDetails::from_code("aifina.document.not_found", "document not found")
                    .with_status(404)
            })?;
        Ok(doc)
    }

    fn check_capability(&self, doc: &DocumentRecord) -> Result<(), ProblemDetails> {
        if let Some(guard) = &self.capability_guard {
            let guard_read = guard.read().map_err(|_| {
                ProblemDetails::from_code("aifina.infra.lock_poisoned", "capability lock poisoned")
                    .with_status(500)
            })?;
            guard_read.check_create(doc.required_capability.as_deref())?;
        }

        Ok(())
    }

    async fn load_checked_doc(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
        next_status: DocumentStatus,
        check_approval_before_matrix: bool,
    ) -> Result<DocumentRecord, ProblemDetails> {
        if expected_version == 0 {
            return Err(ProblemDetails::from_code(
                "aifina.validation.invalid_version",
                "expectedVersion must be greater than zero",
            )
            .with_status(422));
        }
        let doc = self.scoped_document(ctx, document_id).await?;
        if doc.version != expected_version {
            return Err(ProblemDetails::from_code(
                "aifina.concurrency.version_conflict",
                "document version changed",
            )
            .with_status(409));
        }
        if check_approval_before_matrix
            && next_status == DocumentStatus::Posted
            && self.approval_routes.contains_key(&doc.doc_kind)
            && doc.status != DocumentStatus::Approved
        {
            return Err(ProblemDetails::from_code(
                "aifina.workflow.approval_required",
                "document must be approved before posting",
            )
            .with_status(409));
        }
        doc.status.transition_to(next_status)?;
        Ok(doc)
    }

    fn matching_hooks(
        &self,
        doc_kind: &str,
    ) -> Result<Vec<Arc<dyn DocumentPostingHook>>, ProblemDetails> {
        let hooks = self.hooks.read().map_err(|_| {
            ProblemDetails::from_code("aifina.infra.lock_poisoned", "posting hook lock poisoned")
                .with_status(500)
        })?;
        Ok(hooks
            .iter()
            .filter(|h| h.doc_kinds().iter().any(|k| k == doc_kind))
            .cloned()
            .collect())
    }

    fn status_transition(
        &self,
        doc: &DocumentRecord,
        version: u32,
        next: DocumentStatus,
    ) -> DocumentStatusTransition {
        let mut transition =
            DocumentStatusTransition::new(doc.id.clone(), doc.status, version, next);
        transition.expected_doc_kind = self.expected_doc_kind.clone();
        transition
    }

    async fn commit_transition(
        &self,
        ctx: &TenantCtx,
        transition: DocumentStatusTransition,
        event_type: &str,
        payload: serde_json::Value,
        mut tx: PostingTransaction,
    ) -> Result<(DocumentRecord, Option<JournalEntryId>), ProblemDetails> {
        let meta = EventMetadata::from_tenant_ctx(
            ctx,
            event_type,
            1,
            EventKind::Integration,
            "aifina-sdk-workflow",
            (self.clock_fn)(),
        );
        let event_env = EventEnvelope::new_from_typed(meta, &payload)?;
        tx.transition_status = Some(transition);
        tx.outbox_events.push(event_env);
        let receipt = self.tx_manager.commit_atomic(ctx, tx).await?;
        let updated = receipt.document.ok_or_else(missing_receipt_document)?;
        Ok((updated, receipt.journal_entry_id))
    }

    async fn transition_simple(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
        next_status: DocumentStatus,
        event_type: &str,
        run_before_validate: bool,
    ) -> Result<DocumentRecord, ProblemDetails> {
        let doc = self
            .load_checked_doc(ctx, document_id, expected_version, next_status, false)
            .await?;
        if run_before_validate {
            let posting_ctx = posting_ctx(ctx, &doc);
            for hook in self.matching_hooks(&doc.doc_kind)? {
                hook.before_validate(&posting_ctx).await?;
            }
        }
        let (updated, _) = self
            .commit_transition(
                ctx,
                self.status_transition(&doc, expected_version, next_status),
                event_type,
                json!({"documentId": doc.id, "docKind": doc.doc_kind}),
                PostingTransaction::default(),
            )
            .await?;
        Ok(updated)
    }

    /// Runs validation hooks and marks a draft as validated.
    pub async fn validate_document(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
    ) -> Result<DocumentRecord, ProblemDetails> {
        self.transition_simple(
            ctx,
            document_id,
            expected_version,
            DocumentStatus::Validated,
            "aifina.document.validated",
            true,
        )
        .await
    }

    /// Submits a validated document for approval.
    pub async fn submit_for_approval(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
    ) -> Result<DocumentRecord, ProblemDetails> {
        self.transition_simple(
            ctx,
            document_id,
            expected_version,
            DocumentStatus::InApproval,
            "aifina.document.submitted_for_approval",
            false,
        )
        .await
    }

    /// Records approval of a submitted document.
    pub async fn approve_document(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
    ) -> Result<DocumentRecord, ProblemDetails> {
        self.transition_simple(
            ctx,
            document_id,
            expected_version,
            DocumentStatus::Approved,
            "aifina.document.approved",
            false,
        )
        .await
    }

    /// Returns a document to draft for editing.
    pub async fn return_to_draft(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
    ) -> Result<DocumentRecord, ProblemDetails> {
        self.transition_simple(
            ctx,
            document_id,
            expected_version,
            DocumentStatus::Draft,
            "aifina.document.returned_to_draft",
            false,
        )
        .await
    }

    /// Archives a document as a read-only record.
    pub async fn archive_document(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
    ) -> Result<DocumentRecord, ProblemDetails> {
        self.transition_simple(
            ctx,
            document_id,
            expected_version,
            DocumentStatus::Archived,
            "aifina.document.archived",
            false,
        )
        .await
    }

    /// Commits the validated posting plan and the document status atomically.
    pub async fn post_document(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
        idempotency_key: &str,
    ) -> Result<PostedDocumentReceipt, ProblemDetails> {
        let next_status = DocumentStatus::Posted;
        let doc = self
            .load_checked_doc(ctx, document_id, expected_version, next_status, true)
            .await?;

        self.check_org_period_open(ctx, doc.economic_date).await?;
        self.check_capability(&doc)?;
        let hooks = self.matching_hooks(&doc.doc_kind)?;
        let combined = build_posting_plan(ctx, &doc, hooks).await?;
        let accumulation_delta_count = combined.accumulation_deltas.len();
        let info_write_count = combined.info_writes.len();
        let link_count = combined.document_links.len();
        let tx = posting_transaction(&doc, combined, expected_version, idempotency_key);
        let (document, journal_entry_id) = self
            .commit_transition(
                ctx,
                self.status_transition(&doc, expected_version, next_status),
                "aifina.document.posted",
                json!({"documentId": doc.id, "docKind": doc.doc_kind, "total": doc.total}),
                tx,
            )
            .await?;
        Ok(PostedDocumentReceipt {
            document,
            journal_entry_id,
            accumulation_delta_count,
            info_write_count,
            link_count,
        })
    }

    /// Reverses a posted document using exact compensating GL entries and register deltas.
    pub async fn reverse_document(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        expected_version: u32,
        reversal_date: BusinessDate,
        idempotency_key: &str,
    ) -> Result<PostedDocumentReceipt, ProblemDetails> {
        let next_status = DocumentStatus::Reversed;
        let doc = self
            .load_checked_doc(ctx, document_id, expected_version, next_status, false)
            .await?;
        self.check_org_period_open(ctx, reversal_date).await?;
        let mut posting_ctx = posting_ctx(ctx, &doc);
        posting_ctx.economic_date = reversal_date;
        for hook in self.matching_hooks(&doc.doc_kind)? {
            hook.on_unpost(&posting_ctx).await?;
        }

        let deriv = self.derivations.as_ref().ok_or_else(|| {
            ProblemDetails::from_code(
                "aifina.sdk.port_missing",
                "DocumentDerivationPort is required to reverse a document safely",
            )
            .with_status(503)
        })?;
        let original_journal = deriv.find_journal_for_document(ctx, &doc.id).await?;
        let tx = PostingTransaction {
            journal_reversal: original_journal.map(|id| {
                (
                    id,
                    reversal_date,
                    format!("reverse:{}:v{}:{idempotency_key}", doc.id, expected_version),
                )
            }),
            accumulation_reversals: vec![(doc.id.clone(), reversal_date)],
            ..PostingTransaction::default()
        };
        let (document, journal_entry_id) = self
            .commit_transition(
                ctx,
                self.status_transition(&doc, expected_version, next_status),
                "aifina.document.reversed",
                json!({"documentId": doc.id, "reversalDate": reversal_date}),
                tx,
            )
            .await?;
        Ok(PostedDocumentReceipt {
            document,
            journal_entry_id,
            accumulation_delta_count: 0,
            info_write_count: 0,
            link_count: 0,
        })
    }
}
