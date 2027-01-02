use super::{DocumentLifecycleEngine, missing_receipt_document};
use aifina_sdk_domain::{
    DocumentDerivationLink, DocumentDraft, DocumentRecord, PostingTransaction,
};
use erp_sdk_core::{BusinessDate, DocumentId, ProblemDetails, QtyMicro, TenantCtx};

impl DocumentLifecycleEngine {
    /// Derives a new target draft document from `source_id` using the attached
    /// [`DocumentDerivationEngine`] and persists a [`DocumentDerivationLink`].
    pub async fn derive_document(
        &self,
        ctx: &TenantCtx,
        source_id: &DocumentId,
        target_kind: &str,
        economic_date: BusinessDate,
        already_closed_qty: &[QtyMicro],
    ) -> Result<DocumentRecord, ProblemDetails> {
        let engine = self.derivation_engine.as_ref().ok_or_else(|| {
            ProblemDetails::from_code(
                "aifina.documents.derivation_engine_missing",
                "no DocumentDerivationEngine attached to DocumentLifecycleEngine",
            )
            .with_status(501)
        })?;
        let source = self.scoped_document(ctx, source_id).await?;
        self.check_capability(&source)?;
        let derived = engine.derive(
            source.id.as_str(),
            &source.doc_kind,
            target_kind,
            &source.header,
            &source.lines,
            already_closed_qty,
        )?;
        let child = DocumentId::generate();
        let tx = PostingTransaction {
            upsert_document: Some(DocumentDraft {
                id: Some(child.clone()),
                expected_version: None,
                doc_kind: target_kind.to_owned(),
                economic_date,
                party_id: source.party_id,
                currency: source.currency,
                total: source.total,
                required_capability: source.required_capability,
                header: derived.header,
                lines: derived.lines,
            }),
            derivation_links: vec![DocumentDerivationLink {
                parent_doc_id: source.id,
                child_doc_id: child,
                relation: "derived_from".to_owned(),
                target_ref: None,
            }],
            ..PostingTransaction::default()
        };
        self.tx_manager
            .commit_atomic(ctx, tx)
            .await?
            .document
            .ok_or_else(missing_receipt_document)
    }
}
