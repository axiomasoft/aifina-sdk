//! High-level document posting and reversal orchestrator over domain ports and atomic `DomainTx`.

use std::sync::{Arc, RwLock};

use aifina_sdk_domain::ids::JournalEntryId;
use aifina_sdk_domain::{
    AccumulationRegisterPort, DocumentDerivationLink, DocumentDerivationPort, DocumentLinkRecord,
    DocumentRecord, DocumentStorePort, DomainTxManagerPort, InfoRegisterPort, JournalPostRequest,
    LedgerPostingPort, PostingTransaction,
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
/// When wired with [`DomainTxManagerPort`] via [`Self::with_tx_manager`], posting and reversal
/// execute strictly atomically (document + GL + registers + links + outbox event).
pub struct DocumentLifecycleEngine {
    documents: Arc<dyn DocumentStorePort>,
    ledger: Arc<dyn LedgerPostingPort>,
    accumulation: Arc<dyn AccumulationRegisterPort>,
    info_registers: Arc<dyn InfoRegisterPort>,
    events: Arc<dyn EventPublisher>,
    tx_manager: Option<Arc<dyn DomainTxManagerPort>>,
    derivations: Option<Arc<dyn DocumentDerivationPort>>,
    capability_guard: Option<Arc<RwLock<OptionalCapabilityGuard>>>,
    clock_fn: Arc<dyn Fn() -> i64 + Send + Sync>,
    hooks: RwLock<Vec<Arc<dyn DocumentPostingHook>>>,
}

impl DocumentLifecycleEngine {
    /// Constructs a new lifecycle engine wired to the host's typed domain ports.
    #[must_use]
    pub fn new(
        documents: Arc<dyn DocumentStorePort>,
        ledger: Arc<dyn LedgerPostingPort>,
        accumulation: Arc<dyn AccumulationRegisterPort>,
        info_registers: Arc<dyn InfoRegisterPort>,
        events: Arc<dyn EventPublisher>,
    ) -> Self {
        Self {
            documents,
            ledger,
            accumulation,
            info_registers,
            events,
            tx_manager: None,
            derivations: None,
            capability_guard: None,
            clock_fn: Arc::new(|| 0),
            hooks: RwLock::new(Vec::new()),
        }
    }

    /// Attaches an atomic [`DomainTxManagerPort`] so posting/reversal commit or roll back as one unit.
    #[must_use]
    pub fn with_tx_manager(mut self, tx_manager: Arc<dyn DomainTxManagerPort>) -> Self {
        self.tx_manager = Some(tx_manager);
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

        if !doc.status.can_transition_to(DocumentStatus::Posted) {
            return Err(ProblemDetails::from_code(
                "aifina.workflow.illegal_transition",
                format!(
                    "document `{document_id}` in status `{:?}` cannot be posted",
                    doc.status
                ),
            )
            .with_status(409));
        }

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

        if let Some(tx_mgr) = &self.tx_manager {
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
                transition_status: Some((doc.id.clone(), DocumentStatus::Posted)),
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
            let receipt = tx_mgr.commit_atomic(ctx, tx).await?;
            let updated = receipt.document.unwrap_or_else(|| {
                let mut d = doc.clone();
                d.status = DocumentStatus::Posted;
                d
            });
            // Best-effort live bus broadcast after atomic commit succeeds.
            let _ = self.events.publish(ctx, event_env).await;
            return Ok(PostedDocumentReceipt {
                document: updated,
                journal_entry_id: receipt.journal_entry_id,
                accumulation_delta_count,
                info_write_count,
                link_count,
            });
        }

        // Legacy multi-port fallback when no DomainTxManagerPort is attached.
        let journal_entry_id = if !combined.ledger_legs.is_empty() {
            let receipt = self
                .ledger
                .post_journal(
                    ctx,
                    JournalPostRequest {
                        idempotency_key: idempotency_key.to_owned(),
                        source_document_id: doc.id.clone(),
                        economic_date: doc.economic_date,
                        legs: combined.ledger_legs.clone(),
                    },
                )
                .await?;
            if let Some(deriv) = &self.derivations {
                deriv
                    .record_derivation(
                        ctx,
                        DocumentDerivationLink {
                            parent_doc_id: doc.id.clone(),
                            child_doc_id: doc.id.clone(),
                            relation: "journal_entry".to_owned(),
                            target_ref: Some(receipt.journal_entry_id.to_string()),
                        },
                    )
                    .await?;
            }
            Some(receipt.journal_entry_id)
        } else {
            None
        };

        if accumulation_delta_count > 0 {
            self.accumulation
                .record_deltas(
                    ctx,
                    &doc.id,
                    doc.economic_date,
                    combined.accumulation_deltas,
                )
                .await?;
        }
        for write in combined.info_writes {
            self.info_registers.write_record(ctx, write).await?;
        }
        for link in combined.document_links {
            self.documents
                .link_documents(
                    ctx,
                    DocumentLinkRecord {
                        source_id: doc.id.clone(),
                        link_name: link.link_name,
                        target_entity: link.target_entity,
                        target_id: link.target_id,
                    },
                )
                .await?;
        }
        let updated = self
            .documents
            .transition_status(ctx, &doc.id, DocumentStatus::Posted)
            .await?;

        let meta = EventMetadata::from_tenant_ctx(
            ctx,
            "aifina.document.posted",
            1,
            EventKind::Integration,
            "aifina-sdk-workflow",
            now_ms,
        );
        let env = EventEnvelope::new_from_typed(
            meta,
            &json!({
                "documentId": updated.id,
                "docKind": updated.doc_kind,
                "journalEntryId": journal_entry_id,
                "total": updated.total,
            }),
        )?;
        self.events.publish(ctx, env).await?;

        Ok(PostedDocumentReceipt {
            document: updated,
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

        if doc.status != DocumentStatus::Posted {
            return Err(ProblemDetails::from_code(
                "aifina.workflow.illegal_transition",
                format!(
                    "only Posted documents can be reversed; current status `{:?}`",
                    doc.status
                ),
            )
            .with_status(409));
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

        if let Some(tx_mgr) = &self.tx_manager {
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
                transition_status: Some((doc.id.clone(), DocumentStatus::Reversed)),
                journal_reversal: original_journal
                    .map(|orig_id| (orig_id, reversal_date, idempotency_key.to_owned())),
                accumulation_reversals: vec![(doc.id.clone(), reversal_date)],
                outbox_events: vec![event_env.clone()],
                ..PostingTransaction::default()
            };
            let receipt = tx_mgr.commit_atomic(ctx, tx).await?;
            let updated = receipt.document.unwrap_or_else(|| {
                let mut d = doc.clone();
                d.status = DocumentStatus::Reversed;
                d
            });
            let _ = self.events.publish(ctx, event_env).await;
            return Ok(PostedDocumentReceipt {
                document: updated,
                journal_entry_id: receipt.journal_entry_id,
                accumulation_delta_count: 0,
                info_write_count: 0,
                link_count: 0,
            });
        }

        let reversal_entry_id = if let Some(orig_id) = original_journal {
            Some(
                self.ledger
                    .reverse_journal(ctx, &orig_id, reversal_date, idempotency_key)
                    .await?
                    .journal_entry_id,
            )
        } else {
            None
        };

        self.accumulation
            .reverse_deltas(ctx, &doc.id, reversal_date)
            .await?;

        let updated = self
            .documents
            .transition_status(ctx, &doc.id, DocumentStatus::Reversed)
            .await?;

        let meta = EventMetadata::from_tenant_ctx(
            ctx,
            "aifina.document.reversed",
            1,
            EventKind::Integration,
            "aifina-sdk-workflow",
            now_ms,
        );
        let env = EventEnvelope::new_from_typed(
            meta,
            &json!({
                "documentId": updated.id,
                "reversalEntryId": reversal_entry_id,
                "reversalDate": reversal_date,
            }),
        )?;
        self.events.publish(ctx, env).await?;

        Ok(PostedDocumentReceipt {
            document: updated,
            journal_entry_id: reversal_entry_id,
            accumulation_delta_count: 0,
            info_write_count: 0,
            link_count: 0,
        })
    }
}
