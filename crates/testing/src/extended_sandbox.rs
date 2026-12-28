//! In-memory implementations of `CalculationRegisterPort`, `SettingsStorePort`,
//! `DocumentDerivationPort`, `OutboxPublisherPort`, and atomic `DomainTxManagerPort`
//! (with full snapshot/rollback on any mid-transaction failure).

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use aifina_sdk_domain::ids::JournalEntryId;
use aifina_sdk_domain::{
    AccumulationRegisterPort, CalculationRegisterPort, CalculationRegisterRecord,
    DocumentDerivationLink, DocumentDerivationPort, DocumentStorePort, DomainTxManagerPort,
    DomainTxReceipt, InfoRegisterPort, JournalPostRequest, LedgerPostingPort, OutboxPublisherPort,
    PostingTransaction, SettingRecord, SettingsStorePort,
};
use erp_sdk_core::{BusinessDate, DocumentId, EventEnvelope, Money, ProblemDetails, TenantCtx};
use erp_sdk_ports::BoxFuture;
use serde_json::Value;

use crate::sandbox::{
    InMemoryAccumulationRegister, InMemoryDocumentStore, InMemoryInfoRegister, InMemoryLedgerStore,
};

fn lock_err() -> ProblemDetails {
    ProblemDetails::from_code("aifina.infra.lock_poisoned", "sandbox lock poisoned")
        .with_status(500)
}

fn scope_key(ctx: &TenantCtx) -> String {
    format!("{}:{}", ctx.tenant_id.as_str(), ctx.org_id.as_str())
}

// -----------------------------------------------------------------------------
// Calculation Register
// -----------------------------------------------------------------------------

/// In-memory calculation register supporting action/base periods, displacement, and reversal.
#[derive(Default)]
pub struct InMemoryCalculationRegister {
    records: RwLock<Vec<(String, CalculationRegisterRecord)>>,
}

impl InMemoryCalculationRegister {
    pub(crate) fn snapshot(
        &self,
    ) -> Result<Vec<(String, CalculationRegisterRecord)>, ProblemDetails> {
        Ok(self.records.read().map_err(|_| lock_err())?.clone())
    }

    pub(crate) fn restore(
        &self,
        snap: Vec<(String, CalculationRegisterRecord)>,
    ) -> Result<(), ProblemDetails> {
        *self.records.write().map_err(|_| lock_err())? = snap;
        Ok(())
    }
}

impl CalculationRegisterPort for InMemoryCalculationRegister {
    fn write_calculation<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        record: CalculationRegisterRecord,
    ) -> BoxFuture<'a, Result<CalculationRegisterRecord, ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.records.write().map_err(|_| lock_err())?;
            g.push((scope_key(ctx), record.clone()));
            Ok(record)
        })
    }

    fn query_calculations<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        register_key: &'a str,
        from_date: BusinessDate,
        to_date: BusinessDate,
        dimension_filter: BTreeMap<String, String>,
    ) -> BoxFuture<'a, Result<Vec<CalculationRegisterRecord>, ProblemDetails>> {
        Box::pin(async move {
            let sk = scope_key(ctx);
            Ok(self
                .records
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|(s, r)| {
                    s == &sk
                        && r.register_key == register_key
                        && r.action_period_start <= to_date
                        && r.action_period_end >= from_date
                        && dimension_filter
                            .iter()
                            .all(|(k, v)| r.dimensions.get(k) == Some(v))
                })
                .map(|(_, r)| r.clone())
                .collect())
        })
    }

    fn reverse_calculations<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        register_key: &'a str,
        source_document_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<CalculationRegisterRecord>, ProblemDetails>> {
        Box::pin(async move {
            let sk = scope_key(ctx);
            let mut g = self.records.write().map_err(|_| lock_err())?;
            let mut reversals = Vec::new();
            for (s, r) in g.iter() {
                if s == &sk
                    && r.register_key == register_key
                    && r.source_document_id == *source_document_id
                    && !r.is_reversal
                {
                    let negated = Money::new(
                        r.amount.minor.checked_neg().ok_or_else(|| {
                            ProblemDetails::from_code(
                                "aifina.register.overflow",
                                "cannot negate i64::MIN",
                            )
                            .with_status(422)
                        })?,
                        r.amount.currency,
                    )
                    .map_err(|e| {
                        ProblemDetails::from_code("aifina.register.invalid_money", e.to_string())
                            .with_status(422)
                    })?;
                    reversals.push(CalculationRegisterRecord {
                        record_id: format!("rev_{}", r.record_id),
                        register_key: r.register_key.clone(),
                        source_document_id: r.source_document_id.clone(),
                        calc_kind: r.calc_kind.clone(),
                        action_period_start: r.action_period_start,
                        action_period_end: r.action_period_end,
                        base_period_start: r.base_period_start,
                        base_period_end: r.base_period_end,
                        is_reversal: true,
                        dimensions: r.dimensions.clone(),
                        amount: negated,
                    });
                }
            }
            for rev in &reversals {
                g.push((sk.clone(), rev.clone()));
            }
            Ok(reversals)
        })
    }
}

// -----------------------------------------------------------------------------
// Settings Store
// -----------------------------------------------------------------------------

/// In-memory versioned organization settings store enforcing optimistic CAS.
#[derive(Default)]
pub struct InMemorySettingsStore {
    values: RwLock<BTreeMap<(String, String), SettingRecord>>,
}

impl SettingsStorePort for InMemorySettingsStore {
    fn get_setting<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SettingRecord>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .values
                .read()
                .map_err(|_| lock_err())?
                .get(&(scope_key(ctx), key.to_owned()))
                .cloned())
        })
    }

    fn set_setting<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        key: &'a str,
        value: Value,
        expected_version: Option<u64>,
        now_ms: i64,
    ) -> BoxFuture<'a, Result<SettingRecord, ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.values.write().map_err(|_| lock_err())?;
            let k = (scope_key(ctx), key.to_owned());
            let current_ver = g.get(&k).map(|r| r.version).unwrap_or(0);
            if let Some(exp) = expected_version
                && exp != current_ver
            {
                return Err(ProblemDetails::from_code(
                    "aifina.conflict.revision_mismatch",
                    format!(
                        "setting `{key}` version mismatch: expected {exp}, actual {current_ver}"
                    ),
                )
                .with_status(409));
            }
            let rec = SettingRecord {
                key: key.to_owned(),
                value,
                version: current_ver.checked_add(1).unwrap_or(current_ver),
                write_ability: g.get(&k).and_then(|r| r.write_ability.clone()),
                updated_at_ms: now_ms,
            };
            g.insert(k, rec.clone());
            Ok(rec)
        })
    }

    fn list_settings<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        prefix: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SettingRecord>, ProblemDetails>> {
        Box::pin(async move {
            let sk = scope_key(ctx);
            Ok(self
                .values
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|((s, k), _)| s == &sk && k.starts_with(prefix))
                .map(|(_, v)| v.clone())
                .collect())
        })
    }
}

// -----------------------------------------------------------------------------
// Document Derivation Store
// -----------------------------------------------------------------------------

/// In-memory store tracking document derivation trees and persistent document-to-journal links.
#[derive(Default)]
pub struct InMemoryDocumentDerivationStore {
    links: RwLock<Vec<(String, DocumentDerivationLink)>>,
}

impl InMemoryDocumentDerivationStore {
    pub(crate) fn snapshot(&self) -> Result<Vec<(String, DocumentDerivationLink)>, ProblemDetails> {
        Ok(self.links.read().map_err(|_| lock_err())?.clone())
    }

    pub(crate) fn restore(
        &self,
        snap: Vec<(String, DocumentDerivationLink)>,
    ) -> Result<(), ProblemDetails> {
        *self.links.write().map_err(|_| lock_err())? = snap;
        Ok(())
    }
}

impl DocumentDerivationPort for InMemoryDocumentDerivationStore {
    fn record_derivation<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        link: DocumentDerivationLink,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            self.links
                .write()
                .map_err(|_| lock_err())?
                .push((scope_key(ctx), link));
            Ok(())
        })
    }

    fn list_children<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        parent_doc_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<DocumentDerivationLink>, ProblemDetails>> {
        Box::pin(async move {
            let sk = scope_key(ctx);
            Ok(self
                .links
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|(s, l)| s == &sk && l.parent_doc_id == *parent_doc_id)
                .map(|(_, l)| l.clone())
                .collect())
        })
    }

    fn list_parents<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        child_doc_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Vec<DocumentDerivationLink>, ProblemDetails>> {
        Box::pin(async move {
            let sk = scope_key(ctx);
            Ok(self
                .links
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .filter(|(s, l)| s == &sk && l.child_doc_id == *child_doc_id)
                .map(|(_, l)| l.clone())
                .collect())
        })
    }

    fn find_journal_for_document<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        document_id: &'a DocumentId,
    ) -> BoxFuture<'a, Result<Option<JournalEntryId>, ProblemDetails>> {
        Box::pin(async move {
            let sk = scope_key(ctx);
            let found = self
                .links
                .read()
                .map_err(|_| lock_err())?
                .iter()
                .rev()
                .find(|(s, l)| {
                    s == &sk && l.parent_doc_id == *document_id && l.relation == "journal_entry"
                })
                .and_then(|(_, l)| l.target_ref.as_deref())
                .and_then(|raw| raw.parse::<JournalEntryId>().ok());
            Ok(found)
        })
    }
}

// -----------------------------------------------------------------------------
// Outbox Publisher
// -----------------------------------------------------------------------------

/// In-memory transactional outbox publisher used in tests and rollback simulations.
#[derive(Default)]
pub struct InMemoryOutboxPublisher {
    events: RwLock<Vec<(String, EventEnvelope)>>,
}

impl InMemoryOutboxPublisher {
    /// Returns all committed outbox envelopes visible to `ctx`.
    #[must_use]
    pub fn events_for(&self, ctx: &TenantCtx) -> Vec<EventEnvelope> {
        let sk = scope_key(ctx);
        self.events
            .read()
            .map(|g| {
                g.iter()
                    .filter(|(s, _)| s == &sk)
                    .map(|(_, e)| e.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn snapshot(&self) -> Result<Vec<(String, EventEnvelope)>, ProblemDetails> {
        Ok(self.events.read().map_err(|_| lock_err())?.clone())
    }

    pub(crate) fn restore(&self, snap: Vec<(String, EventEnvelope)>) -> Result<(), ProblemDetails> {
        *self.events.write().map_err(|_| lock_err())? = snap;
        Ok(())
    }
}

impl OutboxPublisherPort for InMemoryOutboxPublisher {
    fn enqueue_outbox<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        event: EventEnvelope,
    ) -> BoxFuture<'a, Result<String, ProblemDetails>> {
        Box::pin(async move {
            let mut g = self.events.write().map_err(|_| lock_err())?;
            let id = format!("obx_{}", g.len() + 1);
            g.push((scope_key(ctx), event));
            Ok(id)
        })
    }
}

// -----------------------------------------------------------------------------
// Atomic DomainTxManager (Full Snapshot + Rollback)
// -----------------------------------------------------------------------------

/// Atomic in-memory unit-of-work manager snapshotting all participating stores and rolling back
/// completely on any mid-transaction failure.
pub struct InMemoryDomainTxManager {
    documents: Arc<InMemoryDocumentStore>,
    ledger: Arc<InMemoryLedgerStore>,
    accumulation: Arc<InMemoryAccumulationRegister>,
    info: Arc<InMemoryInfoRegister>,
    calculations: Arc<InMemoryCalculationRegister>,
    derivations: Arc<InMemoryDocumentDerivationStore>,
    outbox: Arc<InMemoryOutboxPublisher>,
}

impl InMemoryDomainTxManager {
    /// Creates a new atomic manager spanning all writable sandbox stores.
    #[must_use]
    pub fn new(
        documents: Arc<InMemoryDocumentStore>,
        ledger: Arc<InMemoryLedgerStore>,
        accumulation: Arc<InMemoryAccumulationRegister>,
        info: Arc<InMemoryInfoRegister>,
        calculations: Arc<InMemoryCalculationRegister>,
        derivations: Arc<InMemoryDocumentDerivationStore>,
        outbox: Arc<InMemoryOutboxPublisher>,
    ) -> Self {
        Self {
            documents,
            ledger,
            accumulation,
            info,
            calculations,
            derivations,
            outbox,
        }
    }
}

impl DomainTxManagerPort for InMemoryDomainTxManager {
    fn commit_atomic<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        tx: PostingTransaction,
    ) -> BoxFuture<'a, Result<DomainTxReceipt, ProblemDetails>> {
        Box::pin(async move {
            let doc_snap = self.documents.snapshot()?;
            let led_snap = self.ledger.snapshot()?;
            let acc_snap = self.accumulation.snapshot()?;
            let info_snap = self.info.snapshot()?;
            let calc_snap = self.calculations.snapshot()?;
            let deriv_snap = self.derivations.snapshot()?;
            let outbox_snap = self.outbox.snapshot()?;

            let result = self.apply_inner(ctx, tx).await;
            if result.is_err() {
                self.documents.restore(doc_snap)?;
                self.ledger.restore(led_snap)?;
                self.accumulation.restore(acc_snap)?;
                self.info.restore(info_snap)?;
                self.calculations.restore(calc_snap)?;
                self.derivations.restore(deriv_snap)?;
                self.outbox.restore(outbox_snap)?;
            }
            result
        })
    }
}

impl InMemoryDomainTxManager {
    async fn apply_inner(
        &self,
        ctx: &TenantCtx,
        tx: PostingTransaction,
    ) -> Result<DomainTxReceipt, ProblemDetails> {
        let mut receipt = DomainTxReceipt::default();

        if let Some(draft) = tx.upsert_document {
            receipt.document = Some(self.documents.save_draft(ctx, draft).await?);
        }
        if let Some((idem_key, doc_id, econ_date, legs)) = tx.journal_posting {
            let jr = self
                .ledger
                .post_journal(
                    ctx,
                    JournalPostRequest {
                        idempotency_key: idem_key,
                        source_document_id: doc_id.clone(),
                        economic_date: econ_date,
                        legs,
                    },
                )
                .await?;
            self.derivations
                .record_derivation(
                    ctx,
                    DocumentDerivationLink {
                        parent_doc_id: doc_id.clone(),
                        child_doc_id: doc_id,
                        relation: "journal_entry".to_owned(),
                        target_ref: Some(jr.journal_entry_id.to_string()),
                    },
                )
                .await?;
            receipt.journal_entry_id = Some(jr.journal_entry_id);
        }
        if let Some((orig_jrn, rev_date, idem_key)) = tx.journal_reversal {
            let jr = self
                .ledger
                .reverse_journal(ctx, &orig_jrn, rev_date, &idem_key)
                .await?;
            receipt.journal_entry_id = Some(jr.journal_entry_id);
        }
        for (doc_id, econ_date, deltas) in tx.accumulation_deltas {
            self.accumulation
                .record_deltas(ctx, &doc_id, econ_date, deltas)
                .await?;
            receipt.accumulation_batches += 1;
        }
        for (doc_id, rev_date) in tx.accumulation_reversals {
            self.accumulation
                .reverse_deltas(ctx, &doc_id, rev_date)
                .await?;
        }
        for write in tx.info_writes {
            self.info.write_record(ctx, write).await?;
            receipt.info_written += 1;
        }
        for calc in tx.calculation_writes {
            self.calculations.write_calculation(ctx, calc).await?;
            receipt.calculations_written += 1;
        }
        for link in tx.document_links {
            self.documents.link_documents(ctx, link).await?;
        }
        for dlink in tx.derivation_links {
            self.derivations.record_derivation(ctx, dlink).await?;
        }
        if let Some((doc_id, next_status)) = tx.transition_status {
            receipt.document = Some(
                self.documents
                    .transition_status(ctx, &doc_id, next_status)
                    .await?,
            );
        }
        for event in tx.outbox_events {
            self.outbox.enqueue_outbox(ctx, event).await?;
            receipt.outbox_enqueued += 1;
        }
        Ok(receipt)
    }
}
