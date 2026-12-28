//! Reusable contract conformance assertions for AiFina modules.

use aifina_sdk::taxonomy::AifinaSlot;
use erp_sdk_authz::{CapabilitySet, ScopePolicySnapshot};
use erp_sdk_core::{
    ActorKind, EventEnvelope, ModuleEpochRecord, ModuleEpochStatus, ModuleId, ProblemDetails,
    TenantCtx,
};
use erp_sdk_ports::{Command, ErpModule};

use crate::harness::TestHost;

/// Verifies manifest SemVer validity, non-empty metadata, and SDK compatibility (`0.2.0`).
pub fn assert_manifest_conformance(module: &dyn ErpModule) -> Result<(), ProblemDetails> {
    let manifest = module.manifest();
    manifest.validate()?;
    let sdk_ver = semver::Version::new(0, 2, 0);
    if !manifest.is_compatible_with_sdk(&sdk_ver)? {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.manifest_incompatible",
            format!(
                "module `{}` sdk_version_req `{}` is incompatible with host `{sdk_ver}`",
                manifest.id, manifest.sdk_version_req
            ),
        )
        .with_status(422));
    }
    Ok(())
}

/// Verifies event envelope metadata, strict I-JSON compliance, and canonical JCS hashing.
pub fn assert_event_contract_conformance(event: &EventEnvelope) -> Result<(), ProblemDetails> {
    event.validate()?;
    let digest = event.payload_sha256()?;
    if digest.len() != 64 {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.event_invalid",
            "expected 64-char SHA-256 hex digest",
        )
        .with_status(422));
    }
    Ok(())
}

/// Verifies a command fails closed on stale `policy_epoch` (409), stale `staff_epoch` (403),
/// missing capability (403), and AI actor (403 when `ai_forbidden == true`).
pub fn assert_fail_closed_authz<C: Command + Clone>(
    host: &TestHost,
    base_ctx: &TenantCtx,
    base_snap: &ScopePolicySnapshot,
    cmd: C,
    ai_forbidden: bool,
) -> Result<(), ProblemDetails> {
    host.set_snapshot(base_snap.clone());

    let mut stale_policy = base_ctx.clone();
    stale_policy.policy_epoch = stale_policy.policy_epoch.saturating_add(1);
    let err = host
        .dispatch_sync(&stale_policy, "conformance_stale_policy_01", cmd.clone())
        .err()
        .ok_or_else(|| {
            ProblemDetails::from_code(
                "aifina.sdk.authz_failure",
                "stale policy_epoch must be rejected",
            )
        })?;
    if err.status != 409 {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.authz_failure",
            format!("expected 409 for stale policy_epoch, got {}", err.status),
        ));
    }

    let mut stale_staff = base_ctx.clone();
    stale_staff.staff_epoch = stale_staff.staff_epoch.saturating_add(1);
    let err = host
        .dispatch_sync(&stale_staff, "conformance_stale_staff_01", cmd.clone())
        .err()
        .ok_or_else(|| {
            ProblemDetails::from_code(
                "aifina.sdk.authz_failure",
                "stale staff_epoch must be rejected",
            )
        })?;
    if err.status != 403 {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.authz_failure",
            format!("expected 403 for stale staff_epoch, got {}", err.status),
        ));
    }

    let mut no_caps = base_snap.clone();
    no_caps.granted_abilities = CapabilitySet::empty();
    host.set_snapshot(no_caps);
    let err = host
        .dispatch_sync(base_ctx, "conformance_no_caps_0001", cmd.clone())
        .err()
        .ok_or_else(|| {
            ProblemDetails::from_code(
                "aifina.sdk.authz_failure",
                "missing capability must be rejected",
            )
        })?;
    if err.status != 403 {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.authz_failure",
            format!("expected 403 for missing capability, got {}", err.status),
        ));
    }

    host.set_snapshot(base_snap.clone());
    if ai_forbidden {
        let mut ai_ctx = base_ctx.clone();
        ai_ctx.actor_kind = ActorKind::Ai;
        let err = host
            .dispatch_sync(&ai_ctx, "conformance_ai_actor_0001", cmd)
            .err()
            .ok_or_else(|| {
                ProblemDetails::from_code(
                    "aifina.sdk.authz_failure",
                    "AI actor must be rejected on ai_forbidden command",
                )
            })?;
        if err.status != 403 {
            return Err(ProblemDetails::from_code(
                "aifina.sdk.authz_failure",
                format!("expected 403 for AI actor, got {}", err.status),
            ));
        }
    }
    Ok(())
}

/// Verifies idempotent replay returns `idempotency_replayed == true` and payload mutation fails with 422.
pub fn assert_idempotency_conformance<C: Command + Clone>(
    host: &TestHost,
    ctx: &TenantCtx,
    snap: &ScopePolicySnapshot,
    idempotency_key: &str,
    cmd_original: C,
    cmd_mutated: C,
) -> Result<(), ProblemDetails> {
    host.set_snapshot(snap.clone());
    let (r1, _) = host.dispatch_sync(ctx, idempotency_key, cmd_original.clone())?;
    if r1.idempotency_replayed {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.idempotency_failure",
            "first call must not report idempotency_replayed=true",
        ));
    }
    let (r2, _) = host.dispatch_sync(ctx, idempotency_key, cmd_original)?;
    if !r2.idempotency_replayed {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.idempotency_failure",
            "second identical call must report idempotency_replayed=true",
        ));
    }
    let err = host
        .dispatch_sync(ctx, idempotency_key, cmd_mutated)
        .err()
        .ok_or_else(|| {
            ProblemDetails::from_code(
                "aifina.sdk.idempotency_failure",
                "reused idempotency key with mutated payload must fail with 422",
            )
        })?;
    if err.status != 422 {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.idempotency_failure",
            format!("expected 422 for payload mismatch, got {}", err.status),
        ));
    }
    Ok(())
}

/// Verifies UI slot visibility for authorized vs unauthorized callers and sticky kill-switch revocation.
pub fn assert_ui_slot_security(
    host: &TestHost,
    authorized_ctx: &TenantCtx,
    authorized_snap: &ScopePolicySnapshot,
    unauthorized_ctx: &TenantCtx,
    unauthorized_snap: &ScopePolicySnapshot,
    slot: &AifinaSlot,
    module_id: &ModuleId,
) -> Result<(), ProblemDetails> {
    let slot_id = slot.as_str();
    if host
        .resolve_slot(slot_id, authorized_ctx, authorized_snap)
        .is_empty()
    {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.slot_security_failure",
            format!("authorized caller did not see slot `{slot_id}`"),
        ));
    }
    if !host
        .resolve_slot(slot_id, unauthorized_ctx, unauthorized_snap)
        .is_empty()
    {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.slot_security_failure",
            format!("unauthorized caller unexpectedly saw slot `{slot_id}`"),
        ));
    }
    host.apply_module_epoch(ModuleEpochRecord {
        module_id: module_id.clone(),
        generation: 10,
        status: ModuleEpochStatus::SecurityRevoked,
    })?;
    if !host
        .resolve_slot(slot_id, authorized_ctx, authorized_snap)
        .is_empty()
    {
        return Err(ProblemDetails::from_code(
            "aifina.sdk.slot_security_failure",
            format!("kill-switch failed to remove slot `{slot_id}`"),
        ));
    }
    Ok(())
}
