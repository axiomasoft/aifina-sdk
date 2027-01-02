//! High-level document posting and reversal orchestrator over domain ports and atomic `DomainTx`.

use std::sync::{Arc, RwLock};

use aifina_sdk_domain::ids::JournalEntryId;
use aifina_sdk_domain::{
    DocumentDerivationPort, DocumentLinkRecord, DocumentRecord, DocumentStatusTransition,
    DocumentStorePort, DomainTxManagerPort, PostingTransaction,
};
use erp_sdk_core::{
    BusinessDate, DocumentId, EventEnvelope, EventKind, EventMetadata, ProblemDetails, TenantCtx,
};
use erp_sdk_ports::EventPublisher;
use erp_sdk_workflow::{
    DocumentPostingHook, DocumentStatus, OptionalCapabilityGuard, PostingCommitPlan, PostingContext,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

fn missing_receipt_document() -> ProblemDetails {
    ProblemDetails::from_code(
        "aifina.sdk.missing_tx_receipt_document",
        "transaction receipt omitted the transitioned document",
    )
    .with_status(500)
}

/// Receipt produced by [`DocumentLifecycleEngine::post_document`] or `reverse_document`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostedDocumentReceipt {
    /// Updated document record.
    pub document: DocumentRecord,
    /// Committed journal entry ID (if the plan emitted ledger legs).
    pub journal_entry_id: Option<JournalEntryId>,
    /// Number of accumulation register deltas recorded.
    pub accumulation_delta_count: usize,
    /// Number of info register writes recorded.
    pub info_write_count: usize,
    /// Number of cross-document links recorded.
    pub link_count: usize,
}

/// Orchestrates document validation, hook-driven posting plans, balanced GL entries,
/// accumulation/info register updates, document links, lifecycle events, and reversals.
///
/// Posting and reversal execute atomically through the required [`DomainTxManagerPort`],
/// committing document, GL, registers, links and outbox as one unit.
pub struct DocumentLifecycleEngine {
    documents: Arc<dyn DocumentStorePort>,
    tx_manager: Arc<dyn DomainTxManagerPort>,
    events: Arc<dyn EventPublisher>,
    derivations: Option<Arc<dyn DocumentDerivationPort>>,
    capability_guard: Option<Arc<RwLock<OptionalCapabilityGuard>>>,
    clock_fn: Arc<dyn Fn() -> i64 + Send + Sync>,
    hooks: RwLock<Vec<Arc<dyn DocumentPostingHook>>>,
}

impl DocumentLifecycleEngine {
    /// Constructs a lifecycle engine backed by an atomic [`DomainTxManagerPort`].
    #[must_use]
    pub fn new(
        documents: Arc<dyn DocumentStorePort>,
        tx_manager: Arc<dyn DomainTxManagerPort>,
        events: Arc<dyn EventPublisher>,
    ) -> Self {
        Self {
            documents,
            tx_manager,
            events,
            derivations: None,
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

    /// Attaches a persistent [`DocumentDerivationPort`] for restart-safe document-to-journal lookup.
    #[must_use]
    pub fn with_derivations(mut self, derivations: Arc<dyn DocumentDerivationPort>) -> Self {
        self.derivations = Some(derivations);
        self
    }

    /// Injects a monotonic wall-clock function for event timestamps (epoch milliseconds).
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

    /// Validates, executes matching posting hooks, commits balanced GL + registers + links,
    /// transitions document to `Posted`, and publishes `aifina.document.posted`.
    pub async fn post_document(
        &self,
        ctx: &TenantCtx,
        document_id: &DocumentId,
        idempotency_key: &str,
    ) -> Result<PostedDocumentReceipt, ProblemDetails> {
        let doc = self
            .documents
            .get_document(ctx, document_id)
            .await?
            .ok_or_else(|| {
                ProblemDetails::from_code(
                    "aifina.document.not_found",
                    format!("document `{document_id}` not found"),
                )
                .with_status(404)
            })?;

        doc.status.transition_to(DocumentStatus::Posted)?;

        if let Some(guard) = &self.capability_guard {
            let guard_read = guard.read().map_err(|_| {
                ProblemDetails::from_code("aifina.infra.lock_poisoned", "capability lock poisoned")
                    .with_status(500)
            })?;
            guard_read.check_create(doc.required_capability.as_deref())?;
        }

        let matching_hooks = self
            .hooks
            .read()
            .map_err(|_| {
                ProblemDetails::from_code("aifina.infra.lock_poisoned", "hook lock poisoned")
                    .with_status(500)
            })?
            .iter()
            .filter(|h| h.doc_kinds().iter().any(|k| k == &doc.doc_kind))
            .cloned()
            .collect::<Vec<_>>();

        let posting_ctx = PostingContext {
            tenant_ctx: ctx.clone(),
            document_id: doc.id.clone(),
            doc_kind: doc.doc_kind.clone(),
            economic_date: doc.economic_date,
            payload: json!({
                "header": doc.header,
                "lines": doc.lines,
                "partyId": doc.party_id,
                "currency": doc.currency,
                "total": doc.total,
            }),
        };

        let mut combined = PostingCommitPlan {
            document_id: doc.id.clone(),
            doc_kind: doc.doc_kind.clone(),
            economic_date: doc.economic_date,
            ledger_legs: Vec::new(),
            accumulation_deltas: Vec::new(),
            info_writes: Vec::new(),
            document_links: Vec::new(),
        };

        for hook in &matching_hooks {
            hook.before_validate(&posting_ctx).await?;
            let delta = hook.build_posting_plan(&posting_ctx).await?;
            combined.merge_from(delta)?;
        }
        combined.validate()?;

        let accumulation_delta_count = combined.accumulation_deltas.len();
        let info_write_count = combined.info_writes.len();
        let link_count = combined.document_links.len();
        let now_ms = (self.clock_fn)();

        let meta = EventMetadata::from_tenant_ctx(
            ctx,
            "aifina.document.posted",
            1,
            EventKind::Integration,
            "aifina-sdk-workflow",
            now_ms,
        );
        let event_env = EventEnvelope::new_from_typed(
            meta,
            &json!({
                "documentId": doc.id,
                "docKind": doc.doc_kind,
                "total": doc.total,
            }),
        )?;
        let tx = PostingTransaction {
            upsert_document: None,
            transition_status: Some(DocumentStatusTransition {
                document_id: doc.id.clone(),
                expected_status: doc.status,
                expected_version: doc.version,
                next_status: DocumentStatus::Posted,
            }),
            journal_posting: if combined.ledger_legs.is_empty() {
                None
            } else {
                Some((
                    idempotency_key.to_owned(),
                    doc.id.clone(),
                    doc.economic_date,
                    combined.ledger_legs,
                ))
            },
            journal_reversal: None,
            accumulation_deltas: if accumulation_delta_count > 0 {
                vec![(
                    doc.id.clone(),
                    doc.economic_date,
                    combined.accumulation_deltas,
                )]
            } else {
                vec![]
            },
            accumulation_reversals: vec![],
            info_writes: combined.info_writes,
            calculation_writes: vec![],
            document_links: combined
                .document_links
                .into_iter()
                .map(|l| DocumentLinkRecord {
                    source_id: doc.id.clone(),
                    link_name: l.link_name,
                    target_entity: l.target_entity,
                    target_id: l.target_id,
                })
                .collect(),
            derivation_links: vec![],
            outbox_events: vec![event_env.clone()],
        };
        let receipt = self.tx_manager.commit_atomic(ctx, tx).await?;
        let updated = receipt.document.ok_or_else(missing_receipt_document)?;
        let _ = self.events.publish(ctx, event_env).await;
        Ok(PostedDocumentReceipt {
            document: updated,
            journal_entry_id: receipt.journal_entry_id,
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
        reversal_date: BusinessDate,
        idempotency_key: &str,
    ) -> Result<PostedDocumentReceipt, ProblemDetails> {
        let doc = self
            .documents
            .get_document(ctx, document_id)
            .await?
            .ok_or_else(|| {
                ProblemDetails::from_code(
                    "aifina.document.not_found",
                    format!("document `{document_id}` not found"),
                )
                .with_status(404)
            })?;

        doc.status.transition_to(DocumentStatus::Reversed)?;

        let matching_hooks = self
            .hooks
            .read()
            .map_err(|_| {
                ProblemDetails::from_code("aifina.infra.lock_poisoned", "hook lock poisoned")
                    .with_status(500)
            })?
            .iter()
            .filter(|h| h.doc_kinds().iter().any(|k| k == &doc.doc_kind))
            .cloned()
            .collect::<Vec<_>>();

        let posting_ctx = PostingContext {
            tenant_ctx: ctx.clone(),
            document_id: doc.id.clone(),
            doc_kind: doc.doc_kind.clone(),
            economic_date: reversal_date,
            payload: json!({
                "header": doc.header,
                "lines": doc.lines,
                "partyId": doc.party_id,
                "currency": doc.currency,
                "total": doc.total,
            }),
        };
        for hook in &matching_hooks {
            hook.on_unpost(&posting_ctx).await?;
        }

        let original_journal = if let Some(deriv) = &self.derivations {
            deriv.find_journal_for_document(ctx, &doc.id).await?
        } else {
            None
        };
        let now_ms = (self.clock_fn)();

        let meta = EventMetadata::from_tenant_ctx(
            ctx,
            "aifina.document.reversed",
            1,
            EventKind::Integration,
            "aifina-sdk-workflow",
            now_ms,
        );
        let event_env = EventEnvelope::new_from_typed(
            meta,
            &json!({
                "documentId": doc.id,
                "reversalDate": reversal_date,
            }),
        )?;
        let tx = PostingTransaction {
            transition_status: Some(DocumentStatusTransition {
                document_id: doc.id.clone(),
                expected_status: doc.status,
                expected_version: doc.version,
                next_status: DocumentStatus::Reversed,
            }),
            journal_reversal: original_journal
                .map(|orig_id| (orig_id, reversal_date, idempotency_key.to_owned())),
            accumulation_reversals: vec![(doc.id.clone(), reversal_date)],
            outbox_events: vec![event_env.clone()],
            ..PostingTransaction::default()
        };
        let receipt = self.tx_manager.commit_atomic(ctx, tx).await?;
        let updated = receipt.document.ok_or_else(missing_receipt_document)?;
        let _ = self.events.publish(ctx, event_env).await;
        Ok(PostedDocumentReceipt {
            document: updated,
            journal_entry_id: receipt.journal_entry_id,
            accumulation_delta_count: 0,
            info_write_count: 0,
            link_count: 0,
        })
    }
}
