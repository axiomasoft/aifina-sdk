//! Tenant-isolated in-memory sandbox implementations of `aifina-sdk-domain::ecosystem` ports.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use aifina_sdk_domain::{
    AssistantContextProviderPort, ConsolidationHook, EcosystemSearchItem, EliminationAdjustment,
    HitlApprovalPort, HitlApprovalReceipt, HitlApprovalRequest, OpeningBalanceImportReceipt,
    OpeningBalanceLine, OpeningBalanceLoaderPort, OutboundWebhookMessage, OutboundWebhookPort,
    PartnerContext, PartnerContextPort, PiiVaultPort, PiiVaultToken, RealtimeIntentPort,
    SearchProviderPort, WormArchivePort, WormArchiveReceipt,
};
use erp_sdk_core::{BusinessDate, ProblemDetails, TenantCtx};
use erp_sdk_ports::BoxFuture;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn lock_err() -> ProblemDetails {
    ProblemDetails::from_code(
        "INTERNAL_ERROR",
        "In-memory ecosystem sandbox lock was poisoned",
    )
}

fn seq_err(what: &str) -> ProblemDetails {
    ProblemDetails::from_code("INTERNAL_ERROR", what)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

// -----------------------------------------------------------------------------
// HITL Approval Store
// -----------------------------------------------------------------------------

/// In-memory tenant-isolated [`HitlApprovalPort`] for module tests.
#[derive(Debug, Default, Clone)]
pub struct InMemoryHitlApprovalStore {
    next_id: Arc<RwLock<u64>>,
    rows: Arc<RwLock<BTreeMap<(String, String), HitlApprovalReceipt>>>,
}

impl HitlApprovalPort for InMemoryHitlApprovalStore {
    fn create_request<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request: HitlApprovalRequest,
    ) -> BoxFuture<'a, Result<HitlApprovalReceipt, ProblemDetails>> {
        Box::pin(async move {
            let mut seq = self.next_id.write().map_err(|_| lock_err())?;
            *seq = seq
                .checked_add(1)
                .ok_or_else(|| seq_err("HITL request ID sequence overflow"))?;
            let request_id = format!("hitl_{:08}", *seq);
            let receipt = HitlApprovalReceipt {
                request_id: request_id.clone(),
                status: "pending".to_owned(),
                target_id: request.target_id,
            };
            self.rows.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.as_str().to_owned(), request_id),
                receipt.clone(),
            );
            Ok(receipt)
        })
    }

    fn get_status<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        request_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<HitlApprovalReceipt>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .rows
                .read()
                .map_err(|_| lock_err())?
                .get(&(ctx.org_id.as_str().to_owned(), request_id.to_owned()))
                .cloned())
        })
    }
}

// -----------------------------------------------------------------------------
// PII Vault
// -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SealedPiiRecord {
    subject_id: String,
    plaintext: Option<String>,
}

/// In-memory tenant-isolated [`PiiVaultPort`] for module tests.
#[derive(Debug, Default, Clone)]
pub struct InMemoryPiiVault {
    next_id: Arc<RwLock<u64>>,
    rows: Arc<RwLock<BTreeMap<(String, String), SealedPiiRecord>>>,
}

impl InMemoryPiiVault {
    fn compute_blind_index(org_id: &str, field_name: &str, value: &str) -> String {
        let mut h = Sha256::new();
        h.update(org_id.as_bytes());
        h.update([0]);
        h.update(field_name.as_bytes());
        h.update([0]);
        h.update(value.as_bytes());
        hex::encode(h.finalize())
    }
}

impl PiiVaultPort for InMemoryPiiVault {
    fn seal_field<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        subject_id: &'a str,
        field_name: &'a str,
        plaintext: &'a str,
    ) -> BoxFuture<'a, Result<PiiVaultToken, ProblemDetails>> {
        Box::pin(async move {
            let mut seq = self.next_id.write().map_err(|_| lock_err())?;
            *seq = seq
                .checked_add(1)
                .ok_or_else(|| seq_err("PII token sequence overflow"))?;
            let token_id = format!("pii_{:08}", *seq);
            let blind_index_hex =
                Self::compute_blind_index(ctx.org_id.as_str(), field_name, plaintext);
            self.rows.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.as_str().to_owned(), token_id.clone()),
                SealedPiiRecord {
                    subject_id: subject_id.to_owned(),
                    plaintext: Some(plaintext.to_owned()),
                },
            );
            Ok(PiiVaultToken {
                token_id,
                subject_id: subject_id.to_owned(),
                blind_index_hex,
            })
        })
    }

    fn unseal_field<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        token_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, ProblemDetails>> {
        Box::pin(async move {
            let rows = self.rows.read().map_err(|_| lock_err())?;
            Ok(rows
                .get(&(ctx.org_id.as_str().to_owned(), token_id.to_owned()))
                .and_then(|rec| rec.plaintext.clone()))
        })
    }

    fn blind_index<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        field_name: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<String, ProblemDetails>> {
        Box::pin(async move {
            Ok(Self::compute_blind_index(
                ctx.org_id.as_str(),
                field_name,
                value,
            ))
        })
    }

    fn shred_subject<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        subject_id: &'a str,
    ) -> BoxFuture<'a, Result<u64, ProblemDetails>> {
        Box::pin(async move {
            let mut rows = self.rows.write().map_err(|_| lock_err())?;
            let mut count = 0_u64;
            for ((org, _), rec) in rows.iter_mut() {
                if org == ctx.org_id.as_str()
                    && rec.subject_id == subject_id
                    && rec.plaintext.is_some()
                {
                    rec.plaintext = None;
                    count = count.checked_add(1).ok_or_else(lock_err)?;
                }
            }
            Ok(count)
        })
    }
}

// -----------------------------------------------------------------------------
// WORM Archive
// -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct WormEntry {
    sha256_hex: String,
}

/// In-memory tenant-isolated [`WormArchivePort`] for module tests.
#[derive(Debug, Default, Clone)]
pub struct InMemoryWormArchive {
    next_id: Arc<RwLock<u64>>,
    rows: Arc<RwLock<BTreeMap<(String, String), WormEntry>>>,
}

impl WormArchivePort for InMemoryWormArchive {
    fn seal_package<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        package_key: &'a str,
        payload_bytes: Vec<u8>,
        retain_until: BusinessDate,
    ) -> BoxFuture<'a, Result<WormArchiveReceipt, ProblemDetails>> {
        Box::pin(async move {
            let mut seq = self.next_id.write().map_err(|_| lock_err())?;
            *seq = seq.checked_add(1).ok_or_else(lock_err)?;
            let archive_id = format!("worm_{package_key}_{:08}", *seq);
            let digest = sha256_hex(&payload_bytes);
            let size_bytes = u64::try_from(payload_bytes.len()).map_err(|_| lock_err())?;
            self.rows.write().map_err(|_| lock_err())?.insert(
                (ctx.org_id.as_str().to_owned(), archive_id.clone()),
                WormEntry {
                    sha256_hex: digest.clone(),
                },
            );
            Ok(WormArchiveReceipt {
                archive_id,
                sha256_hex: digest,
                retain_until,
                size_bytes,
            })
        })
    }

    fn verify_package<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        archive_id: &'a str,
        expected_sha256_hex: &'a str,
    ) -> BoxFuture<'a, Result<bool, ProblemDetails>> {
        Box::pin(async move {
            let rows = self.rows.read().map_err(|_| lock_err())?;
            Ok(rows
                .get(&(ctx.org_id.as_str().to_owned(), archive_id.to_owned()))
                .is_some_and(|e| e.sha256_hex == expected_sha256_hex))
        })
    }
}

// -----------------------------------------------------------------------------
// Opening Balance Loader
// -----------------------------------------------------------------------------

type BatchMap = BTreeMap<(String, String), Vec<OpeningBalanceLine>>;

/// In-memory tenant-isolated [`OpeningBalanceLoaderPort`] for module tests.
#[derive(Debug, Default, Clone)]
pub struct InMemoryOpeningBalanceLoader {
    batches: Arc<RwLock<BatchMap>>,
}

impl InMemoryOpeningBalanceLoader {
    /// Returns loaded lines for `(org_id, batch_id)`.
    pub fn lines_for(
        &self,
        org_id: &str,
        batch_id: &str,
    ) -> Result<Vec<OpeningBalanceLine>, ProblemDetails> {
        Ok(self
            .batches
            .read()
            .map_err(|_| lock_err())?
            .get(&(org_id.to_owned(), batch_id.to_owned()))
            .cloned()
            .unwrap_or_default())
    }
}

impl OpeningBalanceLoaderPort for InMemoryOpeningBalanceLoader {
    fn load_opening_balances<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        batch_id: &'a str,
        as_of: BusinessDate,
        lines: Vec<OpeningBalanceLine>,
    ) -> BoxFuture<'a, Result<OpeningBalanceImportReceipt, ProblemDetails>> {
        Box::pin(async move {
            let line_count = lines.len();
            self.batches
                .write()
                .map_err(|_| lock_err())?
                .insert((ctx.org_id.as_str().to_owned(), batch_id.to_owned()), lines);
            Ok(OpeningBalanceImportReceipt {
                batch_id: batch_id.to_owned(),
                line_count,
                as_of,
            })
        })
    }
}

// -----------------------------------------------------------------------------
// Outbound Webhooks
// -----------------------------------------------------------------------------

/// In-memory [`OutboundWebhookPort`] recording enqueued messages per org.
#[derive(Debug, Default, Clone)]
pub struct InMemoryOutboundWebhookQueue {
    messages: Arc<RwLock<Vec<(String, OutboundWebhookMessage)>>>,
}

impl InMemoryOutboundWebhookQueue {
    /// Returns all queued messages across orgs for test inspection.
    pub fn messages(&self) -> Result<Vec<(String, OutboundWebhookMessage)>, ProblemDetails> {
        Ok(self.messages.read().map_err(|_| lock_err())?.clone())
    }
}

impl OutboundWebhookPort for InMemoryOutboundWebhookQueue {
    fn enqueue_webhook<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        message: OutboundWebhookMessage,
    ) -> BoxFuture<'a, Result<String, ProblemDetails>> {
        Box::pin(async move {
            let mut msgs = self.messages.write().map_err(|_| lock_err())?;
            let seq = msgs
                .len()
                .checked_add(1)
                .ok_or_else(|| seq_err("Webhook sequence overflow"))?;
            let id = format!("wh_{seq:08}");
            msgs.push((ctx.org_id.as_str().to_owned(), message));
            Ok(id)
        })
    }
}

// -----------------------------------------------------------------------------
// Realtime Intent Hub
// -----------------------------------------------------------------------------

/// Recorded real-time WebSocket intent emitted in tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedIntent {
    /// Target org ID.
    pub org_id: String,
    /// Channel name.
    pub channel: String,
    /// Event type name.
    pub event_type: String,
    /// JSON payload.
    pub payload: Value,
}

/// In-memory [`RealtimeIntentPort`] for module tests.
#[derive(Debug, Default, Clone)]
pub struct InMemoryRealtimeIntentHub {
    events: Arc<RwLock<Vec<RecordedIntent>>>,
}

impl InMemoryRealtimeIntentHub {
    /// Returns all emitted intents.
    pub fn events(&self) -> Result<Vec<RecordedIntent>, ProblemDetails> {
        Ok(self.events.read().map_err(|_| lock_err())?.clone())
    }
}

impl RealtimeIntentPort for InMemoryRealtimeIntentHub {
    fn emit_intent<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        channel: &'a str,
        event_type: &'a str,
        payload: Value,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            self.events
                .write()
                .map_err(|_| lock_err())?
                .push(RecordedIntent {
                    org_id: ctx.org_id.as_str().to_owned(),
                    channel: channel.to_owned(),
                    event_type: event_type.to_owned(),
                    payload,
                });
            Ok(())
        })
    }
}

// -----------------------------------------------------------------------------
// Partner Context, Assistant Context, Search & Consolidation helpers
// -----------------------------------------------------------------------------

/// In-memory [`PartnerContextPort`] keyed by `org_id`.
#[derive(Debug, Default, Clone)]
pub struct InMemoryPartnerContextStore {
    contexts: Arc<RwLock<BTreeMap<String, PartnerContext>>>,
}

impl InMemoryPartnerContextStore {
    /// Associates `partner` with `org_id`.
    pub fn set(
        &self,
        org_id: impl Into<String>,
        partner: PartnerContext,
    ) -> Result<(), ProblemDetails> {
        self.contexts
            .write()
            .map_err(|_| lock_err())?
            .insert(org_id.into(), partner);
        Ok(())
    }
}

impl PartnerContextPort for InMemoryPartnerContextStore {
    fn resolve_partner_context<'a>(
        &'a self,
        ctx: &'a TenantCtx,
    ) -> BoxFuture<'a, Result<Option<PartnerContext>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .contexts
                .read()
                .map_err(|_| lock_err())?
                .get(ctx.org_id.as_str())
                .cloned())
        })
    }
}

/// Static in-memory [`AssistantContextProviderPort`] for tests.
#[derive(Debug, Clone)]
pub struct InMemoryAssistantContextProvider {
    id: String,
    payload: Value,
}

impl InMemoryAssistantContextProvider {
    /// Creates a provider returning `payload` for every caller.
    #[must_use]
    pub fn new(id: impl Into<String>, payload: Value) -> Self {
        Self {
            id: id.into(),
            payload,
        }
    }
}

impl AssistantContextProviderPort for InMemoryAssistantContextProvider {
    fn provider_id(&self) -> &str {
        &self.id
    }

    fn provide_context<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        _topic: &'a str,
    ) -> BoxFuture<'a, Result<Value, ProblemDetails>> {
        let out = self.payload.clone();
        Box::pin(async move { Ok(out) })
    }
}

/// Static in-memory [`SearchProviderPort`] for command palette tests.
#[derive(Debug, Clone)]
pub struct InMemorySearchProvider {
    id: String,
    items: Vec<EcosystemSearchItem>,
}

impl InMemorySearchProvider {
    /// Creates a provider returning matching `items`.
    #[must_use]
    pub fn new(id: impl Into<String>, items: Vec<EcosystemSearchItem>) -> Self {
        Self {
            id: id.into(),
            items,
        }
    }
}

impl SearchProviderPort for InMemorySearchProvider {
    fn provider_id(&self) -> &str {
        &self.id
    }

    fn search<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        query_text: &'a str,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<EcosystemSearchItem>, ProblemDetails>> {
        let needle = query_text.to_ascii_lowercase();
        let hits = self
            .items
            .iter()
            .filter(|item| item.title.to_ascii_lowercase().contains(&needle))
            .take(usize::try_from(limit).unwrap_or(50))
            .cloned()
            .collect();
        Box::pin(async move { Ok(hits) })
    }
}

/// Static in-memory [`ConsolidationHook`] for holding tests.
#[derive(Debug, Clone)]
pub struct InMemoryConsolidationHook {
    id: String,
    adjustments: Vec<EliminationAdjustment>,
}

impl InMemoryConsolidationHook {
    /// Creates a hook returning fixed `adjustments`.
    #[must_use]
    pub fn new(id: impl Into<String>, adjustments: Vec<EliminationAdjustment>) -> Self {
        Self {
            id: id.into(),
            adjustments,
        }
    }
}

impl ConsolidationHook for InMemoryConsolidationHook {
    fn hook_id(&self) -> &str {
        &self.id
    }

    fn compute_eliminations<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        _as_of: BusinessDate,
    ) -> BoxFuture<'a, Result<Vec<EliminationAdjustment>, ProblemDetails>> {
        let out = self.adjustments.clone();
        Box::pin(async move { Ok(out) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestActorBuilder;
    use erp_sdk_core::{CurrencyCode, Money};
    use erp_sdk_runtime::block_on_sync;
    use serde_json::json;

    #[test]
    fn ecosystem_sandbox_enforces_tenant_isolation() -> Result<(), ProblemDetails> {
        let org_a = TestActorBuilder::owner().with_org_suffix(1).build_ctx();
        let org_b = TestActorBuilder::owner().with_org_suffix(2).build_ctx();

        // PII Vault
        let vault = InMemoryPiiVault::default();
        let token = block_on_sync(vault.seal_field(&org_a, "subj_1", "tax_id", "1234567890"))?;
        assert_eq!(
            block_on_sync(vault.unseal_field(&org_a, &token.token_id))?,
            Some("1234567890".to_owned())
        );
        assert_eq!(
            block_on_sync(vault.unseal_field(&org_b, &token.token_id))?,
            None
        );
        let idx_a = block_on_sync(vault.blind_index(&org_a, "tax_id", "1234567890"))?;
        let idx_b = block_on_sync(vault.blind_index(&org_b, "tax_id", "1234567890"))?;
        assert_eq!(idx_a, token.blind_index_hex);
        assert_ne!(idx_a, idx_b);
        assert_eq!(block_on_sync(vault.shred_subject(&org_a, "subj_1"))?, 1);
        assert_eq!(
            block_on_sync(vault.unseal_field(&org_a, &token.token_id))?,
            None
        );

        // WORM Archive
        let worm = InMemoryWormArchive::default();
        let date = BusinessDate::new(2030, 12, 31)
            .map_err(|e| ProblemDetails::from_code("VALIDATION_ERROR", e.to_string()))?;
        let receipt = block_on_sync(worm.seal_package(&org_a, "dossier", b"bytes".to_vec(), date))?;
        assert!(block_on_sync(worm.verify_package(
            &org_a,
            &receipt.archive_id,
            &receipt.sha256_hex
        ))?);
        assert!(!block_on_sync(worm.verify_package(
            &org_b,
            &receipt.archive_id,
            &receipt.sha256_hex
        ))?);
        assert!(!block_on_sync(worm.verify_package(
            &org_a,
            &receipt.archive_id,
            "0000"
        ))?);

        // HITL
        let hitl = InMemoryHitlApprovalStore::default();
        let req = block_on_sync(hitl.create_request(
            &org_a,
            HitlApprovalRequest {
                target_kind: "doc.payment".to_owned(),
                target_id: "pay_1".to_owned(),
                summary: "Approve payment".to_owned(),
                risk_tier: "high".to_owned(),
                preview_payload: json!({"amount": 1000}),
            },
        ))?;
        assert!(block_on_sync(hitl.get_status(&org_a, &req.request_id))?.is_some());
        assert!(block_on_sync(hitl.get_status(&org_b, &req.request_id))?.is_none());

        // Opening Balance Loader
        let loader = InMemoryOpeningBalanceLoader::default();
        let rub = CurrencyCode::parse("RUB")
            .map_err(|e| ProblemDetails::from_code("VALIDATION_ERROR", e.to_string()))?;
        let amount = Money::new(50_000, rub)
            .map_err(|e| ProblemDetails::from_code("VALIDATION_ERROR", e.to_string()))?;
        let batch = block_on_sync(loader.load_opening_balances(
            &org_a,
            "batch_1",
            date,
            vec![OpeningBalanceLine {
                account_code: "41.01".to_owned(),
                signed_amount: amount,
                dimensions: BTreeMap::new(),
            }],
        ))?;
        assert_eq!(batch.line_count, 1);
        assert_eq!(loader.lines_for(org_a.org_id.as_str(), "batch_1")?.len(), 1);
        assert!(
            loader
                .lines_for(org_b.org_id.as_str(), "batch_1")?
                .is_empty()
        );

        // Outbound Webhook Queue
        let wh = InMemoryOutboundWebhookQueue::default();
        let id = block_on_sync(wh.enqueue_webhook(
            &org_a,
            OutboundWebhookMessage {
                endpoint_key: "erp.sync".to_owned(),
                event_type: "doc.posted".to_owned(),
                payload_jcs: "{}".to_owned(),
                idempotency_key: "idem_1".to_owned(),
            },
        ))?;
        assert_eq!(id, "wh_00000001");
        assert_eq!(wh.messages()?.len(), 1);

        // Realtime Intent Hub
        let hub = InMemoryRealtimeIntentHub::default();
        block_on_sync(hub.emit_intent(&org_a, "ch", "ev", json!({"ok": true})))?;
        assert_eq!(hub.events()?.len(), 1);

        // Partner Context
        let partners = InMemoryPartnerContextStore::default();
        partners.set(
            org_a.org_id.as_str(),
            PartnerContext {
                partner_id: "ptr_1".to_owned(),
                brand_slug: "acme".to_owned(),
                staff_epoch: 3,
                delegated_read_only: true,
            },
        )?;
        assert!(block_on_sync(partners.resolve_partner_context(&org_a))?.is_some());
        assert!(block_on_sync(partners.resolve_partner_context(&org_b))?.is_none());

        Ok(())
    }
}
