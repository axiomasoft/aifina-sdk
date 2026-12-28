//! Ecosystem integration contracts exposed to AiFina SDK modules (strictly zero DB/HTTP/Tokio):
//! AI/MCP tools & HITL, PII Vault, WORM archive, data import & opening balances, external
//! OCR/EDO/bank hooks, inbound/outbound webhooks, search, real-time WS intents, holding
//! consolidation, and delegated partner context.

use std::collections::BTreeMap;

use erp_sdk_core::{BusinessDate, Money, ProblemDetails, TenantCtx};
use erp_sdk_ports::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// -----------------------------------------------------------------------------
// 1. AI / MCP Tools, Assistant Context & HITL Approvals
// -----------------------------------------------------------------------------

/// Declarative MCP tool definition contributed by an SDK module to the host MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolSpec {
    /// Unique tool name (e.g. `"acme.credit.check"`).
    pub name: String,
    /// Human- and model-readable description.
    pub description: String,
    /// JSON Schema describing accepted arguments.
    pub input_schema: Value,
    /// Optional JSON Schema describing output payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// Required fail-closed ability key.
    pub ability: String,
    /// `true` for side-effect-free read tools; `false` for mutating tools.
    pub read_only: bool,
    /// Whether execution requires human-in-the-loop confirmation proof.
    #[serde(default)]
    pub requires_human_proof: bool,
    /// Backing command or query key registered on the host bus.
    pub target_key: String,
}

/// Supplies structured, permission- & FLS-filtered context snippets to AI assistants/copilots.
pub trait AssistantContextProviderPort: Send + Sync {
    /// Stable provider identifier.
    fn provider_id(&self) -> &str;

    /// Returns structured context JSON visible to `ctx`.
    fn provide_context<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Value, ProblemDetails>>;
}

/// Draft HITL approval request submitted by a module or AI workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitlApprovalRequest {
    /// Target entity or document key.
    pub target_kind: String,
    /// Target record identifier.
    pub target_id: String,
    /// Human-readable summary shown in the approval drawer.
    pub summary: String,
    /// Risk tier (`"low"`, `"medium"`, `"high"`).
    pub risk_tier: String,
    /// Structured preview payload.
    pub preview_payload: Value,
}

/// Receipt emitted after persisting a HITL approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitlApprovalReceipt {
    /// Unique approval request ID.
    pub request_id: String,
    /// Lifecycle status (`"pending"`, `"approved"`, `"rejected"`).
    pub status: String,
    /// Target record identifier.
    pub target_id: String,
}

/// Host bridge creating and inspecting human-in-the-loop approval requests.
pub trait HitlApprovalPort: Send + Sync {
    /// Enqueues a pending HITL approval request scoped to `ctx.org_id`.
    fn create_request<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: HitlApprovalRequest,
    ) -> BoxFuture<'a, Result<HitlApprovalReceipt, ProblemDetails>>;

    /// Reads the current status of `request_id` scoped to `ctx.org_id`.
    fn get_status<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<HitlApprovalReceipt>, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// 2. PII Vault & WORM Evidence Archive
// -----------------------------------------------------------------------------

/// Opaque token referencing a sealed PII secret inside the host vault (zero key exposure).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiiVaultToken {
    /// Opaque vault record ID.
    pub token_id: String,
    /// Subject identifier owning the sensitive field.
    pub subject_id: String,
    /// Deterministic blind-index hex digest for exact equality search.
    pub blind_index_hex: String,
}

/// Keyless tenant-isolated PII Vault port implemented by host cryptography runtime.
pub trait PiiVaultPort: Send + Sync {
    /// Seals `plaintext` for `(ctx.org_id, subject_id, field_name)` returning an opaque token.
    fn seal_field<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        subject_id: &'a str,
        field_name: &'a str,
        plaintext: &'a str,
    ) -> BoxFuture<'a, Result<PiiVaultToken, ProblemDetails>>;

    /// Retrieves plaintext for `token_id` strictly within `ctx.org_id` (fail-closed across tenants).
    fn unseal_field<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        token_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, ProblemDetails>>;

    /// Computes a deterministic tenant-scoped blind-index hex digest without exposing keys.
    fn blind_index<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        field_name: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<String, ProblemDetails>>;

    /// Marks all sensitive fields for `subject_id` as shredded/purged per retention policy.
    fn shred_subject<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        subject_id: &'a str,
    ) -> BoxFuture<'a, Result<u64, ProblemDetails>>;
}

/// Receipt emitted after sealing a legally significant bundle into WORM storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WormArchiveReceipt {
    /// Immutable archive package identifier.
    pub archive_id: String,
    /// SHA-256 hex digest over archived payload bytes.
    pub sha256_hex: String,
    /// Retention expiry date (inclusive).
    pub retain_until: BusinessDate,
    /// Verified byte length.
    pub size_bytes: u64,
}

/// Immutable Write-Once-Read-Many evidence archive port.
pub trait WormArchivePort: Send + Sync {
    /// Seals `payload_bytes` with retention guarantee until `retain_until`.
    fn seal_package<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        package_key: &'a str,
        payload_bytes: Vec<u8>,
        retain_until: BusinessDate,
    ) -> BoxFuture<'a, Result<WormArchiveReceipt, ProblemDetails>>;

    /// Verifies presence and SHA-256 integrity of `archive_id` within `ctx.org_id`.
    fn verify_package<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        archive_id: &'a str,
        expected_sha256_hex: &'a str,
    ) -> BoxFuture<'a, Result<bool, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// 3. Data Import, Migrations & Opening Balances
// -----------------------------------------------------------------------------

/// Normalized opening balance row loaded during tenant onboarding or migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpeningBalanceLine {
    /// Account code (e.g. `"41.01"`, `"60.01"`).
    pub account_code: String,
    /// Signed opening debit (`positive`) or credit (`negative`) amount.
    pub signed_amount: Money,
    /// Optional analytical dimension map.
    #[serde(default)]
    pub dimensions: BTreeMap<String, String>,
}

/// Receipt summarizing an opening-balance batch import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpeningBalanceImportReceipt {
    /// Batch identifier.
    pub batch_id: String,
    /// Number of imported lines.
    pub line_count: usize,
    /// Cutover effective date.
    pub as_of: BusinessDate,
}

/// Pluggable external data import source connector (feeds migration wizard & ETL).
pub trait DataImportSourcePort: Send + Sync {
    /// Unique connector key (e.g. `"csv.opening_balances"`).
    fn source_id(&self) -> &str;

    /// Parses raw external bytes into structured opening balance lines.
    fn parse_opening_balances<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        payload: &'a [u8],
    ) -> BoxFuture<'a, Result<Vec<OpeningBalanceLine>, ProblemDetails>>;
}

/// Transactional loader persisting validated opening balance batches.
pub trait OpeningBalanceLoaderPort: Send + Sync {
    /// Atomically loads `lines` as of `as_of` under `batch_id`.
    fn load_opening_balances<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        batch_id: &'a str,
        as_of: BusinessDate,
        lines: Vec<OpeningBalanceLine>,
    ) -> BoxFuture<'a, Result<OpeningBalanceImportReceipt, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// 4. External Transports, OCR, EDO, Banking & Webhooks
// -----------------------------------------------------------------------------

/// Normalized event emitted after OCR extraction completes on an uploaded artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrExtractionEvent {
    /// Source document or custody artifact ID.
    pub artifact_id: String,
    /// Extracted structured JSON fields (zero floats).
    pub extracted: Value,
    /// Overall confidence score in basis points (`0..=10_000`).
    pub confidence_bps: u16,
}

/// Inbound webhook payload verified before handing to a module handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboundWebhookRequest {
    /// Owning module ID.
    pub module_id: String,
    /// Hook key within the module.
    pub hook_key: String,
    /// Idempotency/delivery ID supplied by the sender.
    pub delivery_id: String,
    /// Raw request body bytes used for HMAC verification.
    pub raw_body: Vec<u8>,
    /// Hex-encoded HMAC-SHA256 signature header.
    pub signature_hex: String,
}

/// Result of processing an inbound webhook delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboundWebhookReceipt {
    /// Delivery identifier.
    pub delivery_id: String,
    /// `true` if this delivery was deduplicated (already processed previously).
    pub deduplicated: bool,
    /// Optional module-defined acknowledgment payload.
    pub response: Value,
}

/// Inbound webhook handler enforcing mandatory HMAC verification and idempotency.
pub trait InboundWebhookHandler: Send + Sync {
    /// Owning module ID.
    fn module_id(&self) -> &str;
    /// Hook key.
    fn hook_key(&self) -> &str;
    /// Handles a verified, deduplicated inbound webhook payload under resolved `ctx`.
    fn handle<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        req: &'a InboundWebhookRequest,
    ) -> BoxFuture<'a, Result<Value, ProblemDetails>>;
}

/// Outbound webhook delivery queued through the durable outbox with retry and DLQ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboundWebhookMessage {
    /// Logical subscription/endpoint key (resolved by host allowlist).
    pub endpoint_key: String,
    /// Event type name.
    pub event_type: String,
    /// Canonical JCS JSON payload string.
    pub payload_jcs: String,
    /// Idempotency key.
    pub idempotency_key: String,
}

/// Durable outbound webhook queue port.
pub trait OutboundWebhookPort: Send + Sync {
    /// Enqueues an outbound webhook delivery durably inside `ctx.org_id`.
    fn enqueue_webhook<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        message: OutboundWebhookMessage,
    ) -> BoxFuture<'a, Result<String, ProblemDetails>>;
}

// -----------------------------------------------------------------------------
// 5. Global Search, Real-Time WebSocket & Holdings / Partner Context
// -----------------------------------------------------------------------------

/// Single module search hit returned to the global command palette.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EcosystemSearchItem {
    /// Owning module ID.
    pub module_id: String,
    /// Entity or command kind (`"document"`, `"catalog"`, `"command"`).
    pub kind: String,
    /// Unique record/action ID.
    pub id: String,
    /// Primary display title.
    pub title: String,
    /// Navigation route path (must start with `/`).
    pub route_path: String,
    /// Required ability checked fail-closed before returning to caller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_ability: Option<String>,
}

/// Module-contributed search provider plugged into the host command palette.
pub trait SearchProviderPort: Send + Sync {
    /// Unique provider ID.
    fn provider_id(&self) -> &str;
    /// Returns candidate hits matching `query_text` visible under `ctx`.
    fn search<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        query_text: &'a str,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<EcosystemSearchItem>, ProblemDetails>>;
}

/// Real-time WebSocket intent broadcaster bridging module updates to connected clients.
pub trait RealtimeIntentPort: Send + Sync {
    /// Publishes an org-scoped intent event to `WsIntentHub`.
    fn emit_intent<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        channel: &'a str,
        event_type: &'a str,
        payload: Value,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>>;
}

/// Elimination adjustment emitted by a [`ConsolidationHook`] during holding close.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EliminationAdjustment {
    /// Elimination rule ID.
    pub rule_id: String,
    /// Account code adjusted in the consolidated reporting layer.
    pub account_code: String,
    /// Signed elimination delta.
    pub delta: Money,
    /// Explanation memo.
    pub memo: String,
}

/// Hook allowing holding configurations to emit intercompany elimination entries.
pub trait ConsolidationHook: Send + Sync {
    /// Unique hook identifier.
    fn hook_id(&self) -> &str;
    /// Computes elimination entries for `as_of` across the caller's holding group.
    fn compute_eliminations<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<Vec<EliminationAdjustment>, ProblemDetails>>;
}

/// Delegated partner / white-label context exposed read-only to modules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerContext {
    /// Partner identifier, if operating under delegated partner management.
    pub partner_id: String,
    /// White-label brand slug.
    pub brand_slug: String,
    /// Active delegated staff revocation epoch.
    pub staff_epoch: u64,
    /// Whether read-only delegated inspection mode is enforced.
    pub delegated_read_only: bool,
}

/// Read-only port exposing delegated partner context without bypassing host authz boundaries.
pub trait PartnerContextPort: Send + Sync {
    /// Resolves the active partner context for `ctx`, if any.
    fn resolve_partner_context<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Option<PartnerContext>, ProblemDetails>>;
}
