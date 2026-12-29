//! Transactional business document storage and cross-document link ports.

use erp_sdk_core::{
    BusinessDate, CurrencyCode, DocumentId, Money, PageRequest, PageResponse, PartyId,
    PrefixedUlid, ProblemDetails, TenantCtx,
};
use erp_sdk_ports::BoxFuture;
use erp_sdk_workflow::DocumentStatus;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Persisted transactional business document record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRecord {
    /// Document identifier (`doc_...`).
    pub id: DocumentId,
    /// Metadata document kind key (e.g. `"procurement.goods_receipt"`).
    pub doc_kind: String,
    /// Assigned document number.
    pub number: String,
    /// Economic calendar date.
    pub economic_date: BusinessDate,
    /// Lifecycle status.
    pub status: DocumentStatus,
    /// Optional counterparty reference.
    pub party_id: Option<PartyId>,
    /// Document currency.
    pub currency: CurrencyCode,
    /// Exact gross total.
    pub total: Money,
    /// Optional capability tag required for creating new revisions.
    pub required_capability: Option<String>,
    /// Header attributes.
    pub header: Value,
    /// Tabular line rows.
    pub lines: Vec<Value>,
    /// Optimistic revision number.
    pub version: u32,
}

/// Input payload for creating or updating a draft document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentDraft {
    /// Optional existing document ID when updating a draft.
    pub id: Option<DocumentId>,
    /// Metadata document kind key.
    pub doc_kind: String,
    /// Economic calendar date.
    pub economic_date: BusinessDate,
    /// Optional counterparty reference.
    pub party_id: Option<PartyId>,
    /// Document currency.
    pub currency: CurrencyCode,
    /// Exact gross total.
    pub total: Money,
    /// Optional capability tag.
    pub required_capability: Option<String>,
    /// Header payload.
    pub header: Value,
    /// Tabular line rows.
    pub lines: Vec<Value>,
}

/// Filter/pagination query for listing documents.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentQuery {
    /// Optional document kind filter.
    pub doc_kind: Option<String>,
    /// Optional status filter.
    pub status: Option<DocumentStatus>,
    /// Optional inclusive start date.
    pub from_date: Option<BusinessDate>,
    /// Optional inclusive end date.
    pub to_date: Option<BusinessDate>,
    /// Optional counterparty filter.
    pub party_id: Option<PartyId>,
    /// Pagination request.
    pub page: PageRequest,
}

/// Cross-document traceability relation (`module_link`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentLinkRecord {
    /// Source document identifier.
    pub source_id: DocumentId,
    /// Named relation (e.g. `"purchase_order"`, `"payment"`).
    pub link_name: String,
    /// Target entity key.
    pub target_entity: String,
    /// Target row identifier.
    pub target_id: PrefixedUlid,
}

/// Port over transactional business documents and links scoped to `ctx.org_id`.
pub trait DocumentStorePort: Send + Sync {
    /// Fetches a document by ID.
    fn get_document<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Option<DocumentRecord>, ProblemDetails>>;

    /// Creates or updates a draft document.
    fn save_draft<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        draft: DocumentDraft,
    ) -> BoxFuture<'a, Result<DocumentRecord, ProblemDetails>>;

    /// Transitions a document's status using checked lifecycle rules.
    fn transition_status<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        id: &'a DocumentId,
        next_status: DocumentStatus,
    ) -> BoxFuture<'a, Result<DocumentRecord, ProblemDetails>>;

    /// Queries documents with pagination.
    fn query_documents<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query: DocumentQuery,
    ) -> BoxFuture<'a, Result<PageResponse<DocumentRecord>, ProblemDetails>>;

    /// Records an additive traceability link from `source_id`.
    fn link_documents<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        link: DocumentLinkRecord,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>>;

    /// Lists traceability links originating from `source_id`.
    fn list_links<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        source_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<DocumentLinkRecord>, ProblemDetails>>;

    /// Archives/deletes an unposted draft document, enforcing `DeleteBehavior::Restrict`
    /// (`409 aifina.document.referenced` when posted or referenced by links/derivations).
    fn archive_draft<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        let _ = (ctx, id);
        Box::pin(async {
            Err(ProblemDetails::from_code(
                "aifina.document.archive_unsupported",
                "this DocumentStorePort backend does not implement archive_draft",
            )
            .with_status(501))
        })
    }
}
