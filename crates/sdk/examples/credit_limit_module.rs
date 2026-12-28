//! Living reference mini-module demonstrating the complete `aifina-sdk` developer cycle:
//! command -> exact Money -> quota reserve/commit -> domain/integration events -> inbox dedup
//! -> notification + billing (including unknown-outcome reconciliation) -> menu/route/search
//! -> UI slot -> DI override -> test assertions.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use aifina_sdk::prelude::*;
use aifina_sdk::{BuiltAifinaModule, ExtensionPoint};
use erp_sdk_core::{EventEnvelope, ModuleId, UiSlotContribution};
use erp_sdk_ports::{
    BillingAccountRef, BillingChargeRequest, NotificationChannel, NotificationPriority,
    NotificationRecipient, NotificationRequest, QuotaReservationRequest, QuotaSettlementRequest,
};
use erp_sdk_runtime::{ServiceContainer, block_on_sync};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Extension point trait allowing deployments or plugins to override credit-risk scoring.
pub trait CreditRiskScorer: Send + Sync {
    /// Returns the implementation name for diagnostics.
    fn name(&self) -> &'static str;
    /// Evaluates whether `requested` exposure exceeds the policy ceiling `current_limit`.
    fn is_breached(&self, current_limit: Money, requested: Money) -> Result<bool, ProblemDetails>;
}

/// Default conservative scorer: flags exposure strictly greater than the credit limit.
pub struct ConservativeRiskScorer;

impl CreditRiskScorer for ConservativeRiskScorer {
    fn name(&self) -> &'static str {
        "conservative"
    }

    fn is_breached(&self, current_limit: Money, requested: Money) -> Result<bool, ProblemDetails> {
        let diff = requested
            .checked_sub(current_limit)
            .map_err(|e| aifina_problem("aifina.validation.money_error", 422, e.to_string()))?;
        Ok(diff.is_positive())
    }
}

/// Strict enterprise override scorer: flags exposure once it reaches >= 80% of limit.
pub struct StrictEnterpriseRiskScorer;

impl CreditRiskScorer for StrictEnterpriseRiskScorer {
    fn name(&self) -> &'static str {
        "strict_enterprise"
    }

    fn is_breached(&self, current_limit: Money, requested: Money) -> Result<bool, ProblemDetails> {
        let lhs = requested
            .checked_mul_i64(100)
            .map_err(|e| aifina_problem("aifina.validation.money_error", 422, e.to_string()))?;
        let rhs = current_limit
            .checked_mul_i64(80)
            .map_err(|e| aifina_problem("aifina.validation.money_error", 422, e.to_string()))?;
        let diff = lhs
            .checked_sub(rhs)
            .map_err(|e| aifina_problem("aifina.validation.money_error", 422, e.to_string()))?;
        Ok(!diff.is_negative())
    }
}

/// DI extension point for [`CreditRiskScorer`].
pub const RISK_SCORER_EXT: ExtensionPoint<dyn CreditRiskScorer> =
    ExtensionPoint::new("vendor.credit_limit.risk_scorer");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreditLimitRecord {
    party_id: PartyId,
    limit: Money,
    exposure: Money,
    breached: bool,
    scorer_used: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetCreditLimitCmd {
    party_id: PartyId,
    limit: Money,
    requested_exposure: Money,
}

impl Command for SetCreditLimitCmd {
    const KEY: &'static str = "credit_limit.set";
    const REQUIRED_ABILITY: Option<&'static str> = Some("credit_limit.policy.write");
    type Output = CreditLimitRecord;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetCreditLimitQuery {
    party_id: PartyId,
}

impl Query for GetCreditLimitQuery {
    const KEY: &'static str = "credit_limit.get";
    const REQUIRED_ABILITY: Option<&'static str> = Some("credit_limit.policy.read");
    type Output = Option<CreditLimitRecord>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreditLimitUpdatedEvent {
    party_id: PartyId,
    limit: Money,
}

impl DomainEvent for CreditLimitUpdatedEvent {
    const EVENT_TYPE: &'static str = "vendor.credit_limit.updated";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreditLimitBreachedEvent {
    party_id: PartyId,
    limit: Money,
    requested_exposure: Money,
    overage: Money,
}

impl IntegrationEvent for CreditLimitBreachedEvent {
    const EVENT_TYPE: &'static str = "vendor.credit_limit.breached";
}

struct SetCreditLimitHandler {
    store: Arc<Mutex<BTreeMap<String, CreditLimitRecord>>>,
    services: Arc<ServiceContainer>,
    events: Arc<dyn EventPublisher>,
    quotas: Option<AifinaQuotaFacade>,
}

impl CommandHandler<SetCreditLimitCmd> for SetCreditLimitHandler {
    fn handle<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        idempotency_key: &'a str,
        cmd: SetCreditLimitCmd,
    ) -> BoxFuture<'a, Result<CreditLimitRecord, ProblemDetails>> {
        let idem = idempotency_key.to_owned();
        Box::pin(async move {
            let scorer = RISK_SCORER_EXT.resolve_required(&self.services)?;
            let breached = scorer.is_breached(cmd.limit, cmd.requested_exposure)?;

            let reservation = if let Some(q) = &self.quotas {
                Some(
                    q.reserve(
                        ctx,
                        QuotaReservationRequest {
                            quota_key: "credit_limit.checks".to_owned(),
                            idempotency_key: idem.clone(),
                            amount: 1,
                            ttl_secs: 60,
                        },
                    )
                    .await?,
                )
            } else {
                None
            };

            let record = CreditLimitRecord {
                party_id: cmd.party_id.clone(),
                limit: cmd.limit,
                exposure: cmd.requested_exposure,
                breached,
                scorer_used: scorer.name().to_owned(),
            };
            self.store
                .lock()
                .map_err(|_| aifina_problem("aifina.infra.lock", 500, "store poisoned"))?
                .insert(cmd.party_id.to_string(), record.clone());

            if let (Some(q), Some(rsv)) = (&self.quotas, reservation) {
                let _ = q
                    .commit(
                        ctx,
                        QuotaSettlementRequest {
                            reservation_id: rsv.reservation_id,
                            actual_consumed: 1,
                        },
                    )
                    .await?;
            }

            let updated = CreditLimitUpdatedEvent {
                party_id: cmd.party_id.clone(),
                limit: cmd.limit,
            }
            .to_envelope(ctx, "vendor.credit_limit", 1_700_000_000_000)?;
            self.events.publish(ctx, updated).await?;

            if breached {
                let overage = cmd
                    .requested_exposure
                    .checked_sub(cmd.limit)
                    .unwrap_or(Money::zero(cmd.limit.currency));
                let mut breach_meta = EventMetadata::from_tenant_ctx(
                    ctx,
                    CreditLimitBreachedEvent::EVENT_TYPE,
                    1,
                    EventKind::Integration,
                    "vendor.credit_limit",
                    1_700_000_000_001,
                )
                .with_idempotency_key(format!("breach_{idem}"));
                breach_meta.partition_key = Some(cmd.party_id.to_string());
                let env = EventEnvelope::new_from_typed(
                    breach_meta,
                    &CreditLimitBreachedEvent {
                        party_id: cmd.party_id,
                        limit: cmd.limit,
                        requested_exposure: cmd.requested_exposure,
                        overage,
                    },
                )?;
                self.events.publish(ctx, env).await?;
            }
            Ok(record)
        })
    }
}

struct GetCreditLimitHandler {
    store: Arc<Mutex<BTreeMap<String, CreditLimitRecord>>>,
}

impl QueryHandler<GetCreditLimitQuery> for GetCreditLimitHandler {
    fn handle<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        query: GetCreditLimitQuery,
    ) -> BoxFuture<'a, Result<Option<CreditLimitRecord>, ProblemDetails>> {
        Box::pin(async move {
            let map = self
                .store
                .lock()
                .map_err(|_| aifina_problem("aifina.infra.lock", 500, "store poisoned"))?;
            Ok(map.get(query.party_id.as_str()).cloned())
        })
    }
}

struct BreachActionSubscriber {
    patterns: Vec<String>,
    notifications: AifinaNotificationFacade,
    billing: AifinaBillingFacade,
}

impl EventSubscriber for BreachActionSubscriber {
    fn subscriber_id(&self) -> &str {
        "vendor.credit_limit.breach_handler"
    }

    fn topic_patterns(&self) -> &[String] {
        &self.patterns
    }

    fn on_event<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        event: &'a EventEnvelope,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async move {
            let payload: CreditLimitBreachedEvent = event.deserialize_payload()?;
            let fee = Money::new(50_00, payload.limit.currency)
                .map_err(|e| aifina_problem("aifina.validation.money_error", 422, e.to_string()))?;
            let charge_key = format!("chg_{}", event.meta.event_id);
            let receipt = self
                .billing
                .record_charge(
                    ctx,
                    BillingChargeRequest {
                        account: BillingAccountRef {
                            account_id: "acct_default".to_owned(),
                            external_ref: None,
                        },
                        idempotency_key: charge_key.clone(),
                        amount: fee,
                        line_code: "credit_limit.alert_fee".to_owned(),
                        description: format!("Credit breach alert for {}", payload.party_id),
                        metadata: BTreeMap::new(),
                    },
                )
                .await?;
            if receipt.outcome.requires_reconciliation() {
                let _ = self.billing.lookup_charge_outcome(ctx, &charge_key).await?;
            }
            let _ = self
                .notifications
                .send(
                    ctx,
                    NotificationRequest {
                        idempotency_key: format!("ntf_{}", event.meta.event_id),
                        template_key: "credit_limit.breached.v1".to_owned(),
                        channel: NotificationChannel::InApp,
                        priority: NotificationPriority::High,
                        recipient: NotificationRecipient {
                            actor_id: Some(ctx.actor_id.to_string()),
                            address: None,
                        },
                        title: "Credit limit exceeded".to_owned(),
                        body: format!("Counterparty {} breached credit limit", payload.party_id),
                        vars: BTreeMap::new(),
                    },
                )
                .await?;
            Ok(())
        })
    }
}

struct CreditLimitSearchSource {
    store: Arc<Mutex<BTreeMap<String, CreditLimitRecord>>>,
}

impl SearchSourcePort for CreditLimitSearchSource {
    fn source_id(&self) -> &str {
        "vendor.credit_limit.search"
    }

    fn search<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        query: &'a SearchQuery,
    ) -> BoxFuture<'a, Result<Vec<SearchHit>, ProblemDetails>> {
        let needle = query.text.to_lowercase();
        Box::pin(async move {
            let map = self
                .store
                .lock()
                .map_err(|_| aifina_problem("aifina.infra.lock", 500, "store poisoned"))?;
            Ok(map
                .values()
                .filter(|r| r.party_id.as_str().to_lowercase().contains(&needle))
                .map(|r| SearchHit {
                    kind: "entity".to_owned(),
                    key: r.party_id.to_string(),
                    label: format!("Credit limit {}", r.party_id),
                    target: "/treasury/credit-limits".to_owned(),
                    screen_id: Some("credit_limit.list".to_owned()),
                    rank: 100,
                })
                .collect())
        })
    }
}

fn build_module(
    services: Arc<ServiceContainer>,
    events: Arc<dyn EventPublisher>,
    quotas: Option<AifinaQuotaFacade>,
    notifications: AifinaNotificationFacade,
    billing: AifinaBillingFacade,
) -> Result<BuiltAifinaModule, ProblemDetails> {
    let store = Arc::new(Mutex::new(BTreeMap::new()));
    AifinaModuleBuilder::new("vendor.credit_limit", "1.0.0")
        .name("Credit Limit Control")
        .description("Reference module demonstrating the complete aifina-sdk pyramid")
        .trust_tier(TrustTier::Verified)
        .requires_entitlement(AifinaEntitlementSlot::ConfEnterprise)
        .capability("credit_limit.control")
        .ability(
            "credit_limit.policy.read",
            AbilityWriteTier::Read,
            AbilitySensitivity::Confidential,
            false,
            false,
            "Read counterparty credit limits",
        )
        .ability(
            "credit_limit.policy.write",
            AbilityWriteTier::CommitWrite,
            AbilitySensitivity::Confidential,
            true,
            false,
            "Update counterparty credit limits",
        )
        .command(SetCreditLimitHandler {
            store: Arc::clone(&store),
            services,
            events,
            quotas,
        })
        .query(GetCreditLimitHandler {
            store: Arc::clone(&store),
        })
        .on_event(Arc::new(BreachActionSubscriber {
            patterns: vec!["vendor.credit_limit.breached".to_owned()],
            notifications,
            billing,
        }))
        .nav_item(
            "credit_limit.nav",
            AifinaNavGroup::Treasury,
            "Credit Limits",
            "/treasury/credit-limits",
            Some("shield"),
            50,
            AccessRequirement::require_ability("credit_limit.policy.read")
                .with_entitlement_slot(AifinaEntitlementSlot::ConfEnterprise.as_str()),
        )
        .route(
            "credit_limit.route",
            "/treasury/credit-limits",
            "credit_limit.list",
            "Credit Limits",
            AccessRequirement::require_ability("credit_limit.policy.read"),
        )
        .search_source(
            "vendor.credit_limit.search",
            "Credit Limits",
            vec!["entity".to_owned()],
            AccessRequirement::require_ability("credit_limit.policy.read"),
            Arc::new(CreditLimitSearchSource { store }),
        )
        .ui_slot_contribution(
            "credit_limit.invoice_badge",
            AifinaSlot::DocSalesInvoiceHeaderRight,
            10,
            "Credit Risk Badge",
            json!({
                "component": "AfSection",
                "title": "Credit Limit Status",
                "children": [{"component": "AfField", "bind": "creditLimitStatus"}]
            }),
            AccessRequirement::require_ability("credit_limit.policy.read")
                .with_entitlement_slot(AifinaEntitlementSlot::ConfEnterprise.as_str()),
        )
        .build()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let services = Arc::new(ServiceContainer::new());
    RISK_SCORER_EXT.register_default(&services, Arc::new(ConservativeRiskScorer))?;
    RISK_SCORER_EXT.register_config_override(
        &services,
        "strict_enterprise",
        Arc::new(StrictEnterpriseRiskScorer),
    )?;

    let outbox = Arc::new(erp_sdk_runtime::InMemoryOutboxPort::default());
    let billing = Arc::new(erp_sdk_runtime::InMemoryBillingPort::default());
    let quotas = Arc::new(erp_sdk_runtime::InMemoryQuotaMeteringPort::default());
    quotas.set_limit("credit_limit.checks", 10);
    let notifications = Arc::new(erp_sdk_runtime::InMemoryNotificationPort::default());

    let host = AifinaHost::builder()
        .with_outbox(Arc::clone(&outbox) as _)
        .with_inbox(Arc::new(erp_sdk_runtime::InMemoryInboxPort::default()))
        .with_idempotency_store(Arc::new(
            erp_sdk_runtime::InMemoryIdempotencyStore::default(),
        ))
        .build()?;
    let module = build_module(
        services,
        host.event_bus(),
        Some(AifinaQuotaFacade::new(Arc::clone(&quotas) as _)),
        AifinaNotificationFacade::new(Arc::clone(&notifications) as _),
        AifinaBillingFacade::new(Arc::clone(&billing) as _),
    )?;
    host.register_module(Arc::new(module))?;
    block_on_sync(host.boot_all())?;
    block_on_sync(host.ready_all())?;

    let ctx = TenantCtx {
        tenant_id: TenantId::from_parts(1_700_000_000_000, 0, 1),
        org_id: OrgId::from_parts(1_700_000_000_000, 0, 1),
        actor_id: ActorId::from_parts(1_700_000_000_000, 0, 1),
        actor_kind: ActorKind::Human,
        session_id: SessionId::from_parts(1_700_000_000_000, 0, 1),
        active_role_id: AifinaPersona::Owner.as_str().to_owned(),
        policy_epoch: 1,
        staff_epoch: 1,
        correlation_id: CommandReceiptId::generate(),
        visible_direction_ids: String::new(),
        read_sensitive: false,
        operational_unit_id: None,
        scope_attrs: BTreeMap::new(),
    };
    let party = PartyId::from_parts(1_700_000_000_000, 0, 42);
    let (_receipt, rec) = block_on_sync(host.command_bus().dispatch_typed(
        &ctx,
        "demo_credit_limit_0001",
        SetCreditLimitCmd {
            party_id: party.clone(),
            limit: Money::new(100_000, CurrencyCode::RUB)?,
            requested_exposure: Money::new(85_000, CurrencyCode::RUB)?,
        },
    ))?;
    let loaded = block_on_sync(
        host.query_bus()
            .execute_typed(&ctx, GetCreditLimitQuery { party_id: party }),
    )?;
    let slot_count: Vec<UiSlotContribution> = host.ui_registry().resolve_slot(
        AifinaSlot::DocSalesInvoiceHeaderRight.as_str(),
        &ctx,
        &ScopePolicySnapshot {
            tenant_id: ctx.tenant_id.clone(),
            org_id: ctx.org_id.clone(),
            expected_policy_epoch: 1,
            expected_staff_epoch: 1,
            granted_abilities: CapabilitySet::from_keys([
                "credit_limit.policy.read",
                "credit_limit.policy.write",
            ]),
            active_entitlement_slots: [AifinaEntitlementSlot::ConfEnterprise.as_str().to_owned()]
                .into_iter()
                .collect(),
            enabled_feature_flags: Default::default(),
            allowed_operational_units: Default::default(),
            active_contour: Some("cloud".to_owned()),
            human_proof_verified: true,
        },
    );
    let _ = ModuleId::parse("vendor.credit_limit")?;
    println!(
        "OK: scorer={} breached={} loaded={} outbox={} notifications={} charges={} slots={}",
        rec.scorer_used,
        rec.breached,
        loaded.is_some(),
        outbox.events().len(),
        notifications.sent().len(),
        billing.charges().len(),
        slot_count.len(),
    );
    Ok(())
}
