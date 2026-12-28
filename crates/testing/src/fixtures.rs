//! Deterministic tenant, actor, and `ScopePolicySnapshot` builders for module tests.

use std::collections::{BTreeMap, BTreeSet};

use aifina_sdk::taxonomy::{AifinaEntitlementSlot, AifinaPersona};
use erp_sdk_authz::{CapabilitySet, ScopePolicySnapshot};
use erp_sdk_core::{ActorId, ActorKind, CommandReceiptId, OrgId, SessionId, TenantCtx, TenantId};

/// Fluent builder producing matched `(TenantCtx, ScopePolicySnapshot)` test pairs.
#[derive(Debug, Clone)]
pub struct TestActorBuilder {
    tenant_id: TenantId,
    org_id: OrgId,
    actor_id: ActorId,
    actor_kind: ActorKind,
    role: String,
    policy_epoch: u64,
    staff_epoch: u64,
    abilities: BTreeSet<String>,
    entitlements: BTreeSet<String>,
    feature_flags: BTreeSet<String>,
    human_proof_verified: bool,
    operational_unit_id: Option<String>,
}

impl Default for TestActorBuilder {
    fn default() -> Self {
        Self::owner()
    }
}

impl TestActorBuilder {
    /// Default owner actor in tenant 1 / org 1 with policy_epoch=1, staff_epoch=1.
    #[must_use]
    pub fn owner() -> Self {
        Self {
            tenant_id: TenantId::from_parts(1_700_000_000_000, 0, 1),
            org_id: OrgId::from_parts(1_700_000_000_000, 0, 1),
            actor_id: ActorId::from_parts(1_700_000_000_000, 0, 1),
            actor_kind: ActorKind::Human,
            role: AifinaPersona::Owner.as_str().to_owned(),
            policy_epoch: 1,
            staff_epoch: 1,
            abilities: BTreeSet::new(),
            entitlements: BTreeSet::from([AifinaEntitlementSlot::AppCore.as_str().to_owned()]),
            feature_flags: BTreeSet::new(),
            human_proof_verified: true,
            operational_unit_id: None,
        }
    }

    /// Read-only auditor actor with no write abilities.
    #[must_use]
    pub fn auditor() -> Self {
        Self::owner()
            .with_persona(AifinaPersona::Auditor)
            .with_actor_suffix(2)
            .with_human_proof(false)
    }

    /// AI agent actor (`ActorKind::Ai`, `human_proof_verified = false`).
    #[must_use]
    pub fn ai_agent() -> Self {
        Self {
            actor_kind: ActorKind::Ai,
            human_proof_verified: false,
            actor_id: ActorId::from_parts(1_700_000_000_000, 0, 99),
            ..Self::owner()
        }
    }

    /// Overrides the tenant ID suffix.
    #[must_use]
    pub fn with_tenant_suffix(mut self, suffix: u64) -> Self {
        self.tenant_id = TenantId::from_parts(1_700_000_000_000, 0, suffix);
        self
    }

    /// Overrides the organization ID suffix.
    #[must_use]
    pub fn with_org_suffix(mut self, suffix: u64) -> Self {
        self.org_id = OrgId::from_parts(1_700_000_000_000, 0, suffix);
        self
    }

    /// Overrides the actor ID suffix.
    #[must_use]
    pub fn with_actor_suffix(mut self, suffix: u64) -> Self {
        self.actor_id = ActorId::from_parts(1_700_000_000_000, 0, suffix);
        self
    }

    /// Sets the active persona.
    #[must_use]
    pub fn with_persona(mut self, persona: AifinaPersona) -> Self {
        self.role = persona.as_str().to_owned();
        self
    }

    /// Sets `(policy_epoch, staff_epoch)`.
    #[must_use]
    pub const fn with_epochs(mut self, policy_epoch: u64, staff_epoch: u64) -> Self {
        self.policy_epoch = policy_epoch;
        self.staff_epoch = staff_epoch;
        self
    }

    /// Grants an ability key.
    #[must_use]
    pub fn with_ability(mut self, ability: impl Into<String>) -> Self {
        self.abilities.insert(ability.into());
        self
    }

    /// Grants multiple ability keys.
    #[must_use]
    pub fn with_abilities<I, S>(mut self, abilities: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for a in abilities {
            self.abilities.insert(a.into());
        }
        self
    }

    /// Grants a commercial entitlement slot.
    #[must_use]
    pub fn with_entitlement(mut self, slot: AifinaEntitlementSlot) -> Self {
        self.entitlements.insert(slot.as_str().to_owned());
        self
    }

    /// Enables a runtime feature flag.
    #[must_use]
    pub fn with_feature_flag(mut self, flag: impl Into<String>) -> Self {
        self.feature_flags.insert(flag.into());
        self
    }

    /// Sets whether a verified `HumanActorProof` is present.
    #[must_use]
    pub const fn with_human_proof(mut self, verified: bool) -> Self {
        self.human_proof_verified = verified;
        self
    }

    /// Sets an active operational unit ID.
    #[must_use]
    pub fn with_operational_unit(mut self, unit: impl Into<String>) -> Self {
        self.operational_unit_id = Some(unit.into());
        self
    }

    /// Builds the [`TenantCtx`] value.
    #[must_use]
    pub fn build_ctx(&self) -> TenantCtx {
        TenantCtx {
            tenant_id: self.tenant_id.clone(),
            org_id: self.org_id.clone(),
            actor_id: self.actor_id.clone(),
            actor_kind: self.actor_kind,
            session_id: SessionId::from_parts(1_700_000_000_000, 0, 1),
            active_role_id: self.role.clone(),
            policy_epoch: self.policy_epoch,
            staff_epoch: self.staff_epoch,
            correlation_id: CommandReceiptId::generate(),
            visible_direction_ids: String::new(),
            read_sensitive: false,
            operational_unit_id: self.operational_unit_id.clone(),
            scope_attrs: BTreeMap::new(),
        }
    }

    /// Builds the matching authoritative [`ScopePolicySnapshot`].
    #[must_use]
    pub fn build_snapshot(&self) -> ScopePolicySnapshot {
        ScopePolicySnapshot {
            tenant_id: self.tenant_id.clone(),
            org_id: self.org_id.clone(),
            expected_policy_epoch: self.policy_epoch,
            expected_staff_epoch: self.staff_epoch,
            granted_abilities: CapabilitySet::from_keys(self.abilities.iter().cloned()),
            active_entitlement_slots: self.entitlements.clone(),
            enabled_feature_flags: self.feature_flags.clone(),
            allowed_operational_units: BTreeSet::new(),
            active_contour: Some("cloud".to_owned()),
            human_proof_verified: self.human_proof_verified,
        }
    }

    /// Builds both `(TenantCtx, ScopePolicySnapshot)` together.
    #[must_use]
    pub fn build_pair(&self) -> (TenantCtx, ScopePolicySnapshot) {
        (self.build_ctx(), self.build_snapshot())
    }
}
