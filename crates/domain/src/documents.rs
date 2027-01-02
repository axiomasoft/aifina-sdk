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

/// Checked compare-and-swap transition request for a document's lifecycle status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentStatusTransition {
    /// Document in the caller's organization.
    pub document_id: DocumentId,
    /// Lifecycle status observed by the caller.
    pub expected_status: DocumentStatus,
    /// Revision observed by the caller.
    pub expected_version: u32,
    /// Optional metadata document kind bound atomically inside the SQL `UPDATE ... WHERE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_doc_kind: Option<String>,
    /// Requested lifecycle status.
    pub next_status: DocumentStatus,
}

impl DocumentStatusTransition {
    /// Compares the observed status and revision before applying the next status.
    #[must_use]
    pub const fn new(
        document_id: DocumentId,
        expected_status: DocumentStatus,
        expected_version: u32,
        next_status: DocumentStatus,
    ) -> Self {
        Self {
            document_id,
            expected_status,
            expected_version,
            expected_doc_kind: None,
            next_status,
        }
    }

    /// Restricts the transition to a single metadata document kind.
    #[must_use]
    pub fn with_expected_doc_kind(mut self, doc_kind: impl Into<String>) -> Self {
        self.expected_doc_kind = Some(doc_kind.into());
        self
    }

    /// Validates non-zero version first (`422`), then delegates matrix check to `erp-sdk` (`409`).
    pub fn validate(&self) -> Result<(), ProblemDetails> {
        if self.expected_version == 0 {
            return Err(ProblemDetails::from_code(
                "aifina.validation.invalid_version",
                "expectedVersion must be greater than zero",
            )
            .with_status(422));
        }
        self.expected_status.transition_to(self.next_status)?;
        Ok(())
    }
}

/// Input payload for creating or updating a draft document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentDraft {
    /// Optional caller-supplied ID on creation, required on update.
    pub id: Option<DocumentId>,
    /// `None` creates a `Draft` at version 1. An ID already present in this organization
    /// returns `409 aifina.concurrency.version_conflict`.
    /// `Some(v)` updates an existing `Draft` only. Requires an ID and `v >= 1` (`422`).
    /// A missing document returns `404`. A non-Draft status, different `doc_kind` or
    /// version mismatch returns `409`. Success increments the version with `checked_add(1)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<u32>,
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

    /// Atomically checks kind, status and version before incrementing the version.
    /// Missing documents and kind mismatches return `404`. Status or version conflicts return `409`.
    fn transition_status<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        transition: DocumentStatusTransition,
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
