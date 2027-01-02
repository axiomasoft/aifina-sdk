//! Maps a document and its posting hooks to an atomic transaction.

use std::sync::Arc;

use aifina_sdk_domain::ids::JournalEntryId;
use aifina_sdk_domain::{DocumentLinkRecord, DocumentRecord, PostingTransaction};
use erp_sdk_core::{ProblemDetails, TenantCtx};
use erp_sdk_workflow::{DocumentPostingHook, PostingCommitPlan, PostingContext};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Receipt produced by [`super::DocumentLifecycleEngine::post_document`] or `reverse_document`.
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

pub(super) fn posting_ctx(ctx: &TenantCtx, doc: &DocumentRecord) -> PostingContext {
    PostingContext {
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
    }
}

pub(super) async fn build_posting_plan(
    ctx: &TenantCtx,
    doc: &DocumentRecord,
    hooks: Vec<Arc<dyn DocumentPostingHook>>,
) -> Result<PostingCommitPlan, ProblemDetails> {
    let posting_ctx = posting_ctx(ctx, doc);
    let mut combined = PostingCommitPlan {
        document_id: doc.id.clone(),
        doc_kind: doc.doc_kind.clone(),
        economic_date: doc.economic_date,
        ledger_legs: Vec::new(),
        accumulation_deltas: Vec::new(),
        info_writes: Vec::new(),
        document_links: Vec::new(),
    };

    for hook in hooks {
        hook.before_validate(&posting_ctx).await?;
        let delta = hook.build_posting_plan(&posting_ctx).await?;
        combined.merge_from(delta)?;
    }
    combined.validate()?;

    Ok(combined)
}

pub(super) fn posting_transaction(
    doc: &DocumentRecord,
    plan: PostingCommitPlan,
    expected_version: u32,
    idempotency_key: &str,
) -> PostingTransaction {
    PostingTransaction {
        journal_posting: (!plan.ledger_legs.is_empty()).then(|| {
            (
                format!("post:{}:v{}:{idempotency_key}", doc.id, expected_version),
                doc.id.clone(),
                doc.economic_date,
                plan.ledger_legs,
            )
        }),
        accumulation_deltas: if !plan.accumulation_deltas.is_empty() {
            vec![(doc.id.clone(), doc.economic_date, plan.accumulation_deltas)]
        } else {
            vec![]
        },
        info_writes: plan.info_writes,
        document_links: plan
            .document_links
            .into_iter()
            .map(|l| DocumentLinkRecord {
                source_id: doc.id.clone(),
                link_name: l.link_name,
                target_entity: l.target_entity,
                target_id: l.target_id,
            })
            .collect(),
        ..PostingTransaction::default()
    }
}
