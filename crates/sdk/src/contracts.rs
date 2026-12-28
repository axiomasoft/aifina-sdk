//! Typed domain/integration contracts and bridge facades for AiFina modules.

use std::sync::Arc;

use erp_sdk_core::{
    BusinessDate, DocumentId, EventEnvelope, FencingToken, Money, OrgId, OutcomeState, PageRequest,
    PageResponse, ProblemDetails, QtyMicro, RetryPolicy, TenantCtx,
};
use erp_sdk_ports::{
    BillingAccountRef, BillingChargeReceipt, BillingChargeRequest, BillingPort,
    BillingSettlementFact, BillingSubscriptionSnapshot, BillingUsageRecord, CustodyBlobRef,
    CustodyHoldMode, CustodyHoldReceipt, CustodyIntegrityVerdict, CustodyPutReceipt, DomainEvent,
    FederationBridgePort, FederationReadRequest, FederationReadResponse, FileCustodyPort,
    InboundWebhookEnvelope, IntegrationEvent, NotificationDeliveryReceipt, NotificationPort,
    NotificationRequest, QuotaBalanceSnapshot, QuotaMeteringPort, QuotaReservationReceipt,
    QuotaReservationRequest, QuotaSettlementRequest, VerifiedWebhookEvent, WebhookIngressPort,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{AccountId, JournalEntryId};

// -----------------------------------------------------------------------------
// Domain Contracts (Documents, Ledger, Reports, Jobs, Federation Events)
// -----------------------------------------------------------------------------

/// Lightweight reference to an AiFina primary document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrimaryDocumentRef {
    /// Document identifier (`doc_...`).
    pub document_id: DocumentId,
    /// Document kind slug (e.g. `"sales_invoice"`, `"waybill"`).
    pub doc_kind: String,
    /// Economic calendar date without timezone shift.
    pub economic_date: BusinessDate,
    /// Exact document total.
    pub total: Money,
}

/// Emitted when a primary document draft is created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCreatedEvent {
    /// Created document reference.
    pub document: PrimaryDocumentRef,
}

impl DomainEvent for DocumentCreatedEvent {
    const EVENT_TYPE: &'static str = "aifina.document.created";
}

/// Emitted when a primary document is posted to the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentPostedEvent {
    /// Posted document reference.
    pub document: PrimaryDocumentRef,
    /// Resulting journal entry identifier (`jrn_...`).
    pub journal_entry_id: JournalEntryId,
}

impl IntegrationEvent for DocumentPostedEvent {
    const EVENT_TYPE: &'static str = "aifina.document.posted";
}

/// Emitted when a posted primary document is reversed (red storno).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentReversedEvent {
    /// Reversed document identifier.
    pub document_id: DocumentId,
    /// Reversal journal entry identifier.
    pub reversal_entry_id: JournalEntryId,
    /// Exact reversed amount.
    pub reversed_amount: Money,
}

impl IntegrationEvent for DocumentReversedEvent {
    const EVENT_TYPE: &'static str = "aifina.document.reversed";
}

/// Balanced ledger posting line using exact [`Money`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalLineDto {
    /// Debit account identifier.
    pub debit_account: AccountId,
    /// Credit account identifier.
    pub credit_account: AccountId,
    /// Exact posted amount (strictly checked integer minor units).
    pub amount: Money,
    /// Short posting memo.
    pub memo: String,
}

/// Command request to post a balanced manual journal memo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostJournalMemoCommand {
    /// Economic posting date.
    pub economic_date: BusinessDate,
    /// Posting lines.
    pub lines: Vec<JournalLineDto>,
}

/// Emitted after a journal entry is committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalPostedEvent {
    /// Journal entry identifier.
    pub journal_entry_id: JournalEntryId,
    /// Economic posting date.
    pub economic_date: BusinessDate,
    /// Total posted debit amount.
    pub total_amount: Money,
}

impl IntegrationEvent for JournalPostedEvent {
    const EVENT_TYPE: &'static str = "aifina.ledger.journal_posted";
}

/// Emitted when an accounting period closes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodClosedEvent {
    /// Period identifier (`"YYYY-MM"`).
    pub period: String,
    /// `true` when hard-sealed (irreversible).
    pub hard_seal: bool,
}

impl IntegrationEvent for PeriodClosedEvent {
    const EVENT_TYPE: &'static str = "aifina.ledger.period_closed";
}

/// Report generation request DTO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRequestDto {
    /// Logical report template key.
    pub report_key: String,
    /// Inclusive start date.
    pub from_date: BusinessDate,
    /// Inclusive end date.
    pub to_date: BusinessDate,
    /// Output format (`"pdf"`, `"xlsx"`, `"json"`).
    pub format: String,
    /// Additional boundary-free filter parameters.
    pub params: Value,
}

/// Receipt returned after producing an exported report artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportExportReceipt {
    /// Content-addressed artifact storage reference.
    pub blob_ref: String,
    /// SHA-256 hex digest.
    pub sha256_hex: String,
    /// Byte size.
    pub size_bytes: u64,
}

/// Declarative specification for a fenced, idempotent background job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundJobSpec {
    /// Job type key (e.g. `"reports.monthly_pack"`).
    pub job_key: String,
    /// Deduplication idempotency key.
    pub idempotency_key: String,
    /// Active fencing token protecting exclusive execution.
    pub fencing: FencingToken,
    /// Checked integer retry policy.
    pub retry_policy: RetryPolicy,
    /// Boundary-free JSON job payload.
    pub payload: Value,
}

/// Emitted when a background job is enqueued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundJobDispatchedEvent {
    /// Job specification.
    pub job: BackgroundJobSpec,
}

impl IntegrationEvent for BackgroundJobDispatchedEvent {
    const EVENT_TYPE: &'static str = "aifina.jobs.dispatched";
}

/// Emitted when a background job completes or parks with unknown outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundJobCompletedEvent {
    /// Job type key.
    pub job_key: String,
    /// Idempotency key.
    pub idempotency_key: String,
    /// Final or reconciliation-required outcome state.
    pub outcome: OutcomeState,
}

impl IntegrationEvent for BackgroundJobCompletedEvent {
    const EVENT_TYPE: &'static str = "aifina.jobs.completed";
}

/// Sibling integration event: CRM deal milestone reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiblingDealMilestoneEvent {
    /// Source sibling peer identifier.
    pub peer_id: String,
    /// External deal identifier.
    pub deal_ref: String,
    /// Exact deal amount.
    pub amount: Money,
}

impl IntegrationEvent for SiblingDealMilestoneEvent {
    const EVENT_TYPE: &'static str = "aifina.sibling.deal_milestone";
}

/// Sibling integration event: operational shift closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationalShiftClosedEvent {
    /// Source sibling peer identifier.
    pub peer_id: String,
    /// External shift identifier.
    pub shift_ref: String,
    /// Shift business date.
    pub business_date: BusinessDate,
    /// Exact gross revenue total.
    pub gross_total: Money,
}

impl IntegrationEvent for OperationalShiftClosedEvent {
    const EVENT_TYPE: &'static str = "aifina.sibling.shift_closed";
}

/// Sibling integration event: inventory consumption committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryConsumptionEvent {
    /// Source sibling peer identifier.
    pub peer_id: String,
    /// External batch identifier.
    pub batch_ref: String,
    /// Exact consumed quantity (`10^6` micro units).
    pub qty_micro: QtyMicro,
}

impl IntegrationEvent for InventoryConsumptionEvent {
    const EVENT_TYPE: &'static str = "aifina.sibling.inventory_consumed";
}

// -----------------------------------------------------------------------------
// Ergonomic Typed Bridge Facades Over Layer 1 Ports
// -----------------------------------------------------------------------------

/// Typed facade for provider-agnostic billing operations.
#[derive(Clone)]
pub struct AifinaBillingFacade {
    port: Arc<dyn BillingPort>,
}

impl AifinaBillingFacade {
    /// Wraps a [`BillingPort`] implementation.
    #[must_use]
    pub fn new(port: Arc<dyn BillingPort>) -> Self {
        Self { port }
    }

    /// Records an idempotent monetary charge (may return `OutcomeState::UnknownOutcome`).
    pub async fn record_charge(
        &self,
        ctx: &TenantCtx,
        request: BillingChargeRequest,
    ) -> Result<BillingChargeReceipt, ProblemDetails> {
        self.port.record_charge(ctx, request).await
    }

    /// Looks up a previous charge outcome for safe reconciliation.
    pub async fn lookup_charge_outcome(
        &self,
        ctx: &TenantCtx,
        idempotency_key: &str,
    ) -> Result<Option<BillingChargeReceipt>, ProblemDetails> {
        self.port.lookup_charge_outcome(ctx, idempotency_key).await
    }

    /// Reports metered usage units.
    pub async fn record_usage(
        &self,
        ctx: &TenantCtx,
        record: BillingUsageRecord,
    ) -> Result<(), ProblemDetails> {
        self.port.record_usage(ctx, record).await
    }

    /// Reads subscription snapshot.
    pub async fn get_subscription(
        &self,
        ctx: &TenantCtx,
        account: &BillingAccountRef,
    ) -> Result<BillingSubscriptionSnapshot, ProblemDetails> {
        self.port.get_subscription(ctx, account).await
    }

    /// Lists paginated settlement facts for accounting reconciliation.
    pub async fn list_settlement_facts(
        &self,
        ctx: &TenantCtx,
        page: PageRequest,
    ) -> Result<PageResponse<BillingSettlementFact>, ProblemDetails> {
        self.port.list_settlement_facts(ctx, page).await
    }
}

/// Typed facade for quota reservation, commit, and release.
#[derive(Clone)]
pub struct AifinaQuotaFacade {
    port: Arc<dyn QuotaMeteringPort>,
}

impl AifinaQuotaFacade {
    /// Wraps a [`QuotaMeteringPort`] implementation.
    #[must_use]
    pub fn new(port: Arc<dyn QuotaMeteringPort>) -> Self {
        Self { port }
    }

    /// Reads the checked balance snapshot for `quota_key`.
    pub async fn balance(
        &self,
        ctx: &TenantCtx,
        quota_key: &str,
    ) -> Result<QuotaBalanceSnapshot, ProblemDetails> {
        self.port.get_balance(ctx, quota_key).await
    }

    /// Atomically reserves quota units.
    pub async fn reserve(
        &self,
        ctx: &TenantCtx,
        request: QuotaReservationRequest,
    ) -> Result<QuotaReservationReceipt, ProblemDetails> {
        self.port.reserve(ctx, request).await
    }

    /// Commits actual consumed quota units.
    pub async fn commit(
        &self,
        ctx: &TenantCtx,
        request: QuotaSettlementRequest,
    ) -> Result<QuotaBalanceSnapshot, ProblemDetails> {
        self.port.commit(ctx, request).await
    }

    /// Releases an unused reservation.
    pub async fn release(
        &self,
        ctx: &TenantCtx,
        reservation_id: &str,
    ) -> Result<QuotaBalanceSnapshot, ProblemDetails> {
        self.port.release(ctx, reservation_id).await
    }
}

/// Typed facade for multi-channel notifications.
#[derive(Clone)]
pub struct AifinaNotificationFacade {
    port: Arc<dyn NotificationPort>,
}

impl AifinaNotificationFacade {
    /// Wraps a [`NotificationPort`] implementation.
    #[must_use]
    pub fn new(port: Arc<dyn NotificationPort>) -> Self {
        Self { port }
    }

    /// Sends a notification idempotently.
    pub async fn send(
        &self,
        ctx: &TenantCtx,
        request: NotificationRequest,
    ) -> Result<NotificationDeliveryReceipt, ProblemDetails> {
        self.port.send(ctx, request).await
    }
}

/// Typed facade for immutable WORM/CAS file custody.
#[derive(Clone)]
pub struct AifinaStorageFacade {
    port: Arc<dyn FileCustodyPort>,
}

impl AifinaStorageFacade {
    /// Wraps a [`FileCustodyPort`] implementation.
    #[must_use]
    pub fn new(port: Arc<dyn FileCustodyPort>) -> Self {
        Self { port }
    }

    /// Stores an immutable blob scoped to `org_id`.
    pub async fn put_blob(
        &self,
        org_id: &OrgId,
        bytes: &[u8],
        content_type: &str,
        idempotency_key: &str,
    ) -> Result<CustodyPutReceipt, ProblemDetails> {
        self.port
            .put_immutable_blob(org_id, bytes, content_type, idempotency_key)
            .await
    }

    /// Fetches a full or ranged byte slice from custody.
    pub async fn get_blob(
        &self,
        org_id: &OrgId,
        blob_ref: &CustodyBlobRef,
    ) -> Result<Vec<u8>, ProblemDetails> {
        self.port
            .get_blob_stream(org_id, blob_ref, None, None)
            .await
    }

    /// Applies a WORM or legal hold.
    pub async fn hold(
        &self,
        org_id: &OrgId,
        blob_ref: &CustodyBlobRef,
        mode: CustodyHoldMode,
        retain_until_epoch_seconds: i64,
    ) -> Result<CustodyHoldReceipt, ProblemDetails> {
        self.port
            .apply_retention_hold(org_id, blob_ref, mode, retain_until_epoch_seconds)
            .await
    }

    /// Verifies cryptographic digest integrity.
    pub async fn verify(
        &self,
        org_id: &OrgId,
        blob_ref: &CustodyBlobRef,
    ) -> Result<CustodyIntegrityVerdict, ProblemDetails> {
        self.port.verify_custody_integrity(org_id, blob_ref).await
    }
}

/// Typed facade for inbound signed webhook verification.
#[derive(Clone)]
pub struct AifinaWebhookFacade {
    port: Arc<dyn WebhookIngressPort>,
}

impl AifinaWebhookFacade {
    /// Wraps a [`WebhookIngressPort`] implementation.
    #[must_use]
    pub fn new(port: Arc<dyn WebhookIngressPort>) -> Self {
        Self { port }
    }

    /// Verifies signature, skew, and replay uniqueness fail-closed.
    pub async fn verify_and_admit(
        &self,
        envelope: InboundWebhookEnvelope,
    ) -> Result<VerifiedWebhookEvent, ProblemDetails> {
        self.port.verify_and_admit(envelope).await
    }
}

/// Typed facade for sibling/federation cross-product communication.
#[derive(Clone)]
pub struct AifinaFederationFacade {
    port: Arc<dyn FederationBridgePort>,
}

impl AifinaFederationFacade {
    /// Wraps a [`FederationBridgePort`] implementation.
    #[must_use]
    pub fn new(port: Arc<dyn FederationBridgePort>) -> Self {
        Self { port }
    }

    /// Dispatches a validated integration event to a sibling peer.
    pub async fn dispatch_event(
        &self,
        ctx: &TenantCtx,
        peer_id: &str,
        event: EventEnvelope,
    ) -> Result<OutcomeState, ProblemDetails> {
        self.port.dispatch_event(ctx, peer_id, event).await
    }

    /// Executes a scoped read against a sibling peer.
    pub async fn read_peer(
        &self,
        ctx: &TenantCtx,
        request: FederationReadRequest,
    ) -> Result<FederationReadResponse, ProblemDetails> {
        self.port.read_peer(ctx, request).await
    }
}
