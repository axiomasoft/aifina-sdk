//! End-to-end conformance and integration test suite using `aifina-sdk-testing`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use aifina_sdk::prelude::*;
use aifina_sdk::{BuiltAifinaModule, ExtensionPoint};
use aifina_sdk_testing::{
    TestActorBuilder, TestHost, assert_event_contract_conformance, assert_fail_closed_authz,
    assert_idempotency_conformance, assert_manifest_conformance, assert_ui_slot_security,
};
use erp_sdk_core::EventEnvelope;
use erp_sdk_ports::{
    BillingAccountRef, BillingChargeRequest, NotificationChannel, NotificationPriority,
    NotificationRecipient, NotificationRequest, QuotaReservationRequest, QuotaSettlementRequest,
};
use erp_sdk_runtime::ServiceContainer;
use serde::{Deserialize, Serialize};
use serde_json::json;

trait RiskScorer: Send + Sync {
    fn is_breached(&self, limit: Money, exposure: Money) -> Result<bool, ProblemDetails>;
    fn label(&self) -> &'static str;
}

struct DefaultScorer;
impl RiskScorer for DefaultScorer {
    fn is_breached(&self, limit: Money, exposure: Money) -> Result<bool, ProblemDetails> {
        Ok(exposure
            .checked_sub(limit)
            .map_err(|e| aifina_problem("aifina.validation.money", 422, e.to_string()))?
            .is_positive())
    }
    fn label(&self) -> &'static str {
        "default"
    }
}

struct StrictScorer;
impl RiskScorer for StrictScorer {
    fn is_breached(&self, limit: Money, exposure: Money) -> Result<bool, ProblemDetails> {
        let lhs = exposure
            .checked_mul_i64(100)
            .map_err(|e| aifina_problem("aifina.validation.money", 422, e.to_string()))?;
        let rhs = limit
            .checked_mul_i64(80)
            .map_err(|e| aifina_problem("aifina.validation.money", 422, e.to_string()))?;
        Ok(!lhs
            .checked_sub(rhs)
            .map_err(|e| aifina_problem("aifina.validation.money", 422, e.to_string()))?
            .is_negative())
    }
    fn label(&self) -> &'static str {
        "strict"
    }
}

const SCORER: ExtensionPoint<dyn RiskScorer> = ExtensionPoint::new("vendor.credit.scorer");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetLimitCmd {
    party: PartyId,
    limit: Money,
    exposure: Money,
}

impl Command for SetLimitCmd {
    const KEY: &'static str = "credit.set";
    const REQUIRED_ABILITY: Option<&'static str> = Some("credit.write");
    type Output = String;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetLimitQuery {
    party: PartyId,
}

impl Query for GetLimitQuery {
    const KEY: &'static str = "credit.get";
    const REQUIRED_ABILITY: Option<&'static str> = Some("credit.read");
    type Output = Option<String>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BreachEvent {
    party: PartyId,
    amount: Money,
}

impl IntegrationEvent for BreachEvent {
    const EVENT_TYPE: &'static str = "credit.breached";
}

struct SetLimitHandler {
    store: Arc<Mutex<BTreeMap<String, String>>>,
    services: Arc<ServiceContainer>,
    events: Arc<dyn EventPublisher>,
    quotas: AifinaQuotaFacade,
}

impl CommandHandler<SetLimitCmd> for SetLimitHandler {
    fn handle<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        idem: &'a str,
        cmd: SetLimitCmd,
    ) -> BoxFuture<'a, Result<String, ProblemDetails>> {
        let key = idem.to_owned();
        Box::pin(async move {
            let scorer = SCORER.resolve_required(&self.services)?;
            let rsv = self
                .quotas
                .reserve(
                    ctx,
                    QuotaReservationRequest {
                        quota_key: "credit.checks".to_owned(),
                        idempotency_key: key.clone(),
                        amount: 1,
                        ttl_secs: 60,
                    },
                )
                .await?;
            let breached = scorer.is_breached(cmd.limit, cmd.exposure)?;
            let status = format!("{}:{}", scorer.label(), breached);
            self.store
                .lock()
                .map_err(|_| aifina_problem("aifina.infra.lock", 500, "lock"))?
                .insert(cmd.party.to_string(), status.clone());
            self.quotas
                .commit(
                    ctx,
                    QuotaSettlementRequest {
                        reservation_id: rsv.reservation_id,
                        actual_consumed: 1,
                    },
                )
                .await?;
            if breached {
                let env = BreachEvent {
                    party: cmd.party,
                    amount: cmd.exposure,
                }
                .to_envelope(ctx, "vendor.credit", 1_700_000_000_000)?;
                self.events.publish(ctx, env).await?;
            }
            Ok(status)
        })
    }
}

struct GetLimitHandler(Arc<Mutex<BTreeMap<String, String>>>);
impl QueryHandler<GetLimitQuery> for GetLimitHandler {
    fn handle<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        query: GetLimitQuery,
    ) -> BoxFuture<'a, Result<Option<String>, ProblemDetails>> {
        Box::pin(async move {
            Ok(self
                .0
                .lock()
                .map_err(|_| aifina_problem("aifina.infra.lock", 500, "lock"))?
                .get(query.party.as_str())
                .cloned())
        })
    }
}

struct BreachSub {
    patterns: Vec<String>,
    billing: AifinaBillingFacade,
    notifications: AifinaNotificationFacade,
}

impl EventSubscriber for BreachSub {
    fn subscriber_id(&self) -> &str {
        "vendor.credit.sub"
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
            let ev: BreachEvent = event.deserialize_payload()?;
            let _ = self
                .billing
                .record_charge(
                    ctx,
                    BillingChargeRequest {
                        account: BillingAccountRef {
                            account_id: "acct_test".to_owned(),
                            external_ref: None,
                        },
                        idempotency_key: format!("chg_idem_{}", event.meta.event_id),
                        amount: ev.amount,
                        line_code: "alert".to_owned(),
                        description: "alert".to_owned(),
                        metadata: BTreeMap::new(),
                    },
                )
                .await?;
            let _ = self
                .notifications
                .send(
                    ctx,
                    NotificationRequest {
                        idempotency_key: format!("ntf_idem_{}", event.meta.event_id),
                        template_key: "credit.breach".to_owned(),
                        channel: NotificationChannel::InApp,
                        priority: NotificationPriority::High,
                        recipient: NotificationRecipient {
                            actor_id: Some(ctx.actor_id.to_string()),
                            address: None,
                        },
                        title: "Breach".to_owned(),
                        body: format!("{} exceeded limit", ev.party),
                        vars: BTreeMap::new(),
                    },
                )
                .await?;
            Ok(())
        })
    }
}

struct DummySearch;
impl SearchSourcePort for DummySearch {
    fn source_id(&self) -> &str {
        "vendor.credit.search"
    }
    fn search<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        query: &'a SearchQuery,
    ) -> BoxFuture<'a, Result<Vec<SearchHit>, ProblemDetails>> {
        let hit = SearchHit {
            kind: "entity".to_owned(),
            key: "credit_1".to_owned(),
            label: format!("Credit {}", query.text),
            target: "/treasury/credit".to_owned(),
            screen_id: None,
            rank: 10,
        };
        Box::pin(async move { Ok(vec![hit]) })
    }
}

fn make_module(
    services: Arc<ServiceContainer>,
    events: Arc<dyn EventPublisher>,
    quotas: AifinaQuotaFacade,
    billing: AifinaBillingFacade,
    notifications: AifinaNotificationFacade,
) -> Result<BuiltAifinaModule, ProblemDetails> {
    let store = Arc::new(Mutex::new(BTreeMap::new()));
    AifinaModuleBuilder::new("vendor.credit", "1.0.0")
        .name("Credit Control")
        .trust_tier(TrustTier::Verified)
        .requires_entitlement(AifinaEntitlementSlot::ConfEnterprise)
        .ability(
            "credit.read",
            AbilityWriteTier::Read,
            AbilitySensitivity::Internal,
            false,
            false,
            "read",
        )
        .ability(
            "credit.write",
            AbilityWriteTier::CommitWrite,
            AbilitySensitivity::Confidential,
            true,
            false,
            "write",
        )
        .command(SetLimitHandler {
            store: Arc::clone(&store),
            services,
            events,
            quotas,
        })
        .query(GetLimitHandler(store))
        .on_event(Arc::new(BreachSub {
            patterns: vec!["credit.*".to_owned()],
            billing,
            notifications,
        }))
        .nav_item(
            "nav_credit",
            AifinaNavGroup::Treasury,
            "Credit",
            "/treasury/credit",
            None,
            10,
            AccessRequirement::require_ability("credit.read")
                .with_entitlement_slot(AifinaEntitlementSlot::ConfEnterprise.as_str()),
        )
        .search_source(
            "vendor.credit.search",
            "Credit",
            vec!["entity".to_owned()],
            AccessRequirement::require_ability("credit.read"),
            Arc::new(DummySearch),
        )
        .ui_slot_contribution(
            "slot_credit",
            AifinaSlot::DocSalesInvoiceHeaderRight,
            1,
            "Credit",
            json!({"component": "AfSection"}),
            AccessRequirement::require_ability("credit.read")
                .with_entitlement_slot(AifinaEntitlementSlot::ConfEnterprise.as_str()),
        )
        .build()
}

#[test]
fn reference_module_passes_all_conformance_security_di_and_billing_checks()
-> Result<(), ProblemDetails> {
    let (owner_ctx, owner_snap) = TestActorBuilder::owner()
        .with_abilities(["credit.read", "credit.write"])
        .with_entitlement(AifinaEntitlementSlot::ConfEnterprise)
        .build_pair();
    let (auditor_ctx, auditor_snap) = TestActorBuilder::auditor().build_pair();

    let host = TestHost::builder(owner_snap.clone()).build_and_boot()?;
    host.quotas.set_limit("credit.checks", 20);
    SCORER.register_default(&host.host().services(), Arc::new(DefaultScorer))?;
    SCORER.register_config_override(&host.host().services(), "strict", Arc::new(StrictScorer))?;

    let module = Arc::new(make_module(
        host.host().services(),
        host.host().event_bus(),
        AifinaQuotaFacade::new(Arc::clone(&host.quotas) as _),
        AifinaBillingFacade::new(Arc::clone(&host.billing) as _),
        AifinaNotificationFacade::new(Arc::clone(&host.notifications) as _),
    )?);
    assert_manifest_conformance(module.as_ref())?;
    host.host().register_module(module)?;

    let party = PartyId::from_parts(1_700_000_000_000, 0, 7);
    let cmd_breach = SetLimitCmd {
        party: party.clone(),
        limit: Money::new(100_000, CurrencyCode::RUB)
            .map_err(|e| aifina_problem("aifina.money", 422, e.to_string()))?,
        exposure: Money::new(85_000, CurrencyCode::RUB)
            .map_err(|e| aifina_problem("aifina.money", 422, e.to_string()))?,
    };
    let cmd_ok = SetLimitCmd {
        exposure: Money::new(50_000, CurrencyCode::RUB)
            .map_err(|e| aifina_problem("aifina.money", 422, e.to_string()))?,
        ..cmd_breach.clone()
    };

    assert_fail_closed_authz(&host, &owner_ctx, &owner_snap, cmd_breach.clone(), true)?;
    assert_idempotency_conformance(
        &host,
        &owner_ctx,
        &owner_snap,
        "idem_credit_ref_0001",
        cmd_breach,
        cmd_ok,
    )?;

    let val = host.query_sync(&owner_ctx, GetLimitQuery { party })?;
    assert_eq!(val.as_deref(), Some("strict:true"));
    assert_eq!(host.outbox_events().len(), 1);
    assert_eq!(host.notifications.sent().len(), 1);
    assert_eq!(host.billing.charges().len(), 1);
    for ev in host.spy_events.captured() {
        assert_event_contract_conformance(&ev)?;
    }

    let nav = host.resolve_navigation(&owner_ctx, &owner_snap);
    assert_eq!(nav.items.len(), 1);
    assert!(
        host.resolve_navigation(&auditor_ctx, &auditor_snap)
            .items
            .is_empty()
    );
    let hits = host.search_sync(
        &owner_ctx,
        &owner_snap,
        &SearchQuery {
            text: "acme".to_owned(),
            kinds: vec![],
            limit: 10,
        },
    )?;
    assert_eq!(hits.len(), 1);

    assert_ui_slot_security(
        &host,
        &owner_ctx,
        &owner_snap,
        &auditor_ctx,
        &auditor_snap,
        &AifinaSlot::DocSalesInvoiceHeaderRight,
        &ModuleId::parse("vendor.credit")?,
    )?;
    Ok(())
}
