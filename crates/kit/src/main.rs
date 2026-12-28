//! Thin CLI entry point for `aifina-sdk-kit`
//! (`pack`, `verify`, `install`, `install-media`, `status`, `verify-active`, `rollback`, `compare`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use aifina_sdk_kit::installer::{
    InstallFaultHook, InstallOutcome, InstallerPolicy, VerifyOrRollbackOutcome,
    install_from_media_dir_with_hook, read_active_pointer, read_install_ledger,
    rollback_to_previous, stage_and_install_with_hook, verify_active_installation,
    verify_or_rollback_to_previous,
};
use aifina_sdk_kit::manifest::{
    A2_KIT_RELEASE, AIFINA_SDK_OWNER, DEFAULT_TARGET_TRIPLE, ExternalSignatureEnvelope,
    KitBundleManifestV1,
};
use aifina_sdk_kit::packer::{PackedKitArtifact, compare_packed_artifacts, pack_a2_kit_from_repo};
use aifina_sdk_kit::verify_archive_against_manifest;
use erp_sdk_core::canonicalize_jcs_string;
use serde_json::json;

fn parse_flags(args: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    let mut i = 0usize;
    while i < args.len() {
        let key = &args[i];
        if !key.starts_with("--") {
            return Err(format!("unexpected positional argument: {key}"));
        }
        if key == "--on-mismatch" {
            map.insert(key.clone(), "true".to_owned());
            i += 1;
            continue;
        }
        let val = args
            .get(i + 1)
            .ok_or_else(|| format!("missing value for flag {key}"))?;
        map.insert(key.clone(), val.clone());
        i += 2;
    }
    Ok(map)
}

fn require_flag<'a>(flags: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str, String> {
    flags
        .get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("missing required flag {key}"))
}

fn parse_fault_hook(flags: &BTreeMap<String, String>) -> Result<InstallFaultHook, String> {
    match flags.get("--fault").map(String::as_str) {
        None | Some("none") => Ok(InstallFaultHook::None),
        Some("abort-unpack") => Ok(InstallFaultHook::AbortDuringUnpack),
        Some("abort-after-switch") => Ok(InstallFaultHook::AbortAfterSwitchBeforeResponse),
        Some(other) => Err(format!("unknown --fault mode: {other}")),
    }
}

fn default_policy(trusted_publisher: &str, target_triple: &str) -> InstallerPolicy {
    let mut trusted = BTreeSet::new();
    trusted.insert(trusted_publisher.to_owned());
    InstallerPolicy {
        trusted_publishers: trusted,
        expected_product: AIFINA_SDK_OWNER.to_owned(),
        expected_sdk_release: A2_KIT_RELEASE.to_owned(),
        expected_target_triple: target_triple.to_owned(),
        expected_language: "rust".to_owned(),
    }
}

fn load_artifact(
    archive_path: &str,
    manifest_path: &str,
    sig_path: &str,
) -> Result<PackedKitArtifact, String> {
    let archive_bytes =
        fs::read(archive_path).map_err(|e| format!("read archive '{archive_path}': {e}"))?;
    let manifest_bytes =
        fs::read(manifest_path).map_err(|e| format!("read manifest '{manifest_path}': {e}"))?;
    let sig_bytes = fs::read(sig_path).map_err(|e| format!("read signature '{sig_path}': {e}"))?;
    let manifest: KitBundleManifestV1 =
        serde_json::from_slice(&manifest_bytes).map_err(|e| format!("parse manifest: {e}"))?;
    let signature_envelope: ExternalSignatureEnvelope =
        serde_json::from_slice(&sig_bytes).map_err(|e| format!("parse signature: {e}"))?;
    Ok(PackedKitArtifact {
        archive_bytes,
        manifest_bytes,
        manifest,
        signature_envelope,
    })
}

fn format_install_outcome(outcome: InstallOutcome) -> serde_json::Value {
    match outcome {
        InstallOutcome::Installed(p) => json!({
            "status": "installed",
            "kitVersion": p.kit_version,
            "sdkRelease": p.sdk_release,
            "activeSlot": p.active_slot,
            "payloadDigestSha256": p.payload_digest_sha256,
            "docsSnapshotId": p.docs_snapshot_id,
            "docsIndexSha256": p.docs_index_sha256,
            "agentIndexSha256": p.agent_index_sha256,
            "previousVersion": p.previous_version,
        }),
        InstallOutcome::AlreadyInstalled(p) => json!({
            "status": "already_installed",
            "kitVersion": p.kit_version,
            "sdkRelease": p.sdk_release,
            "activeSlot": p.active_slot,
            "payloadDigestSha256": p.payload_digest_sha256,
            "docsSnapshotId": p.docs_snapshot_id,
            "docsIndexSha256": p.docs_index_sha256,
            "agentIndexSha256": p.agent_index_sha256,
            "previousVersion": p.previous_version,
        }),
    }
}

fn run(args: &[String]) -> Result<serde_json::Value, String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(
            "usage: aifina-sdk-kit <pack|verify|install|install-media|status|verify-active|rollback|compare> [flags]"
                .to_owned(),
        );
    };
    let flags = parse_flags(&args[1..])?;
    match cmd {
        "pack" => {
            let repo_root = PathBuf::from(require_flag(&flags, "--repo-root")?);
            let out_dir = PathBuf::from(require_flag(&flags, "--out")?);
            let publisher = flags
                .get("--publisher")
                .map(String::as_str)
                .unwrap_or("axioma-release-signer");
            let sig_label = flags
                .get("--signature-label")
                .map(String::as_str)
                .unwrap_or("dev-sig-v1");
            let rustc_version = flags
                .get("--rustc-version")
                .map(String::as_str)
                .unwrap_or("1.99.1");
            let artifact = pack_a2_kit_from_repo(&repo_root, publisher, sig_label, rustc_version)
                .map_err(|e| e.to_string())?;
            fs::create_dir_all(&out_dir).map_err(|e| format!("create out dir: {e}"))?;
            fs::write(out_dir.join("aifina-sdk-a2.tar"), &artifact.archive_bytes)
                .map_err(|e| format!("write archive: {e}"))?;
            fs::write(out_dir.join("manifest.json"), &artifact.manifest_bytes)
                .map_err(|e| format!("write manifest: {e}"))?;
            let sig_json = canonicalize_jcs_string(&artifact.signature_envelope)
                .map_err(|e| format!("canonicalize signature: {e}"))?;
            fs::write(out_dir.join("signature.json"), sig_json.as_bytes())
                .map_err(|e| format!("write signature: {e}"))?;
            Ok(json!({
                "status": "packed",
                "kitVersion": artifact.manifest.kit_version,
                "entryCount": artifact.manifest.entry_count,
                "payloadSizeBytes": artifact.manifest.payload_size_bytes,
                "payloadDigestSha256": artifact.manifest.payload_digest_sha256,
                "signatureLabel": artifact.signature_envelope.signature_label,
                "signatureBinding": artifact.signature_envelope.signature_binding,
            }))
        }
        "verify" => {
            let archive_path = require_flag(&flags, "--archive")?;
            let manifest_path = require_flag(&flags, "--manifest")?;
            let archive_bytes = fs::read(archive_path)
                .map_err(|e| format!("read archive '{archive_path}': {e}"))?;
            let manifest_bytes = fs::read(manifest_path)
                .map_err(|e| format!("read manifest '{manifest_path}': {e}"))?;
            let manifest: KitBundleManifestV1 = serde_json::from_slice(&manifest_bytes)
                .map_err(|e| format!("parse manifest: {e}"))?;
            let files = verify_archive_against_manifest(&archive_bytes, &manifest)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "verified",
                "kitVersion": manifest.kit_version,
                "entryCount": files.len(),
                "payloadDigestSha256": manifest.payload_digest_sha256,
            }))
        }
        "install" => {
            let archive_path = require_flag(&flags, "--archive")?;
            let manifest_path = require_flag(&flags, "--manifest")?;
            let sig_path = require_flag(&flags, "--signature")?;
            let state_dir = PathBuf::from(require_flag(&flags, "--state-dir")?);
            let publisher = require_flag(&flags, "--trusted-publisher")?;
            let target = flags
                .get("--target-triple")
                .map(String::as_str)
                .unwrap_or(DEFAULT_TARGET_TRIPLE);
            let hook = parse_fault_hook(&flags)?;
            let artifact = load_artifact(archive_path, manifest_path, sig_path)?;
            let policy = default_policy(publisher, target);
            let outcome = stage_and_install_with_hook(
                &state_dir,
                &artifact.archive_bytes,
                &artifact.manifest_bytes,
                &artifact.signature_envelope,
                &policy,
                hook,
            )
            .map_err(|e| e.to_string())?;
            Ok(format_install_outcome(outcome))
        }
        "install-media" => {
            let media_dir = PathBuf::from(require_flag(&flags, "--media-dir")?);
            let state_dir = PathBuf::from(require_flag(&flags, "--state-dir")?);
            let publisher = require_flag(&flags, "--trusted-publisher")?;
            let target = flags
                .get("--target-triple")
                .map(String::as_str)
                .unwrap_or(DEFAULT_TARGET_TRIPLE);
            let hook = parse_fault_hook(&flags)?;
            let policy = default_policy(publisher, target);
            let outcome = install_from_media_dir_with_hook(&media_dir, &state_dir, &policy, hook)
                .map_err(|e| e.to_string())?;
            Ok(format_install_outcome(outcome))
        }
        "status" => {
            let state_dir = PathBuf::from(require_flag(&flags, "--state-dir")?);
            let pointer = read_active_pointer(&state_dir).map_err(|e| e.to_string())?;
            let ledger = read_install_ledger(&state_dir).map_err(|e| e.to_string())?;
            match pointer {
                Some(p) => Ok(json!({
                    "status": "installed",
                    "installLedgerCount": ledger.install_count,
                    "pointer": p,
                })),
                None => Ok(json!({
                    "status": "not_installed",
                    "installLedgerCount": ledger.install_count,
                })),
            }
        }
        "verify-active" => {
            let state_dir = PathBuf::from(require_flag(&flags, "--state-dir")?);
            let report = verify_active_installation(&state_dir).map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "rollback" => {
            let state_dir = PathBuf::from(require_flag(&flags, "--state-dir")?);
            if flags.contains_key("--on-mismatch") {
                match verify_or_rollback_to_previous(&state_dir).map_err(|e| e.to_string())? {
                    VerifyOrRollbackOutcome::Verified(report) => Ok(json!({
                        "status": "verified",
                        "report": report,
                    })),
                    VerifyOrRollbackOutcome::RolledBack { failure, outcome } => Ok(json!({
                        "status": "rolled_back",
                        "failure": failure,
                        "outcome": outcome,
                    })),
                }
            } else {
                let outcome = rollback_to_previous(&state_dir).map_err(|e| e.to_string())?;
                Ok(json!({
                    "status": "rolled_back",
                    "outcome": outcome,
                }))
            }
        }
        "compare" => {
            let a = load_artifact(
                require_flag(&flags, "--archive-a")?,
                require_flag(&flags, "--manifest-a")?,
                require_flag(&flags, "--signature-a")?,
            )?;
            let b = load_artifact(
                require_flag(&flags, "--archive-b")?,
                require_flag(&flags, "--manifest-b")?,
                require_flag(&flags, "--signature-b")?,
            )?;
            let cmp = compare_packed_artifacts(&a, &b);
            serde_json::to_value(cmp).map_err(|e| e.to_string())
        }
        other => Err(format!("unknown subcommand: {other}")),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(val) => {
            println!("{val}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(2)
        }
    }
}
