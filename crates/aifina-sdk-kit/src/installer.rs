//! Staged verification and atomic active-version installer (G39c, Z331).
//!
//! Verifies publisher trust anchor, detached signature envelope binding, target profile
//! compatibility, manifest integrity, and every extracted file inside a temporary staging
//! directory before switching the active version pointer. On any failure, the staging directory
//! is discarded and the previously installed version remains completely untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use axioma_core::canonicalize_jcs_string;
use serde::{Deserialize, Serialize};

use crate::manifest::{
    ExternalSignatureEnvelope, KitBundleManifestV1, KitError, compute_signature_binding, sha256_hex,
};
use crate::packer::extract_and_verify_canonical_tar;

const ACTIVE_POINTER_FILE: &str = "active.json";
const INSTALL_LOG_FILE: &str = "install-index.json";

/// Trust and compatibility policy enforced prior to activating any candidate kit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallerPolicy {
    /// Allowed publisher identifiers.
    pub trusted_publishers: BTreeSet<String>,
    /// Required product identifier (e.g. `aifina-sdk`).
    pub expected_product: String,
    /// Required SDK release label (e.g. `A2`).
    pub expected_sdk_release: String,
    /// Required Rust target triple (e.g. `x86_64-unknown-linux-gnu`).
    pub expected_target_triple: String,
    /// Required primary language (e.g. `rust`).
    pub expected_language: String,
}

/// Active version pointer stored atomically at `<state_dir>/active.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveKitPointer {
    /// Active immutable kit version string.
    pub kit_version: String,
    /// Relative directory name under `<state_dir>/versions/`.
    pub active_slot: String,
    /// SHA-256 of the verified canonical tar payload.
    pub payload_digest_sha256: String,
    /// SHA-256 of the verified canonical `manifest.json` bytes.
    pub manifest_sha256: String,
    /// Verified publisher identifier.
    pub publisher_id: String,
    /// Previous verified slot retained for rollback, if any.
    pub previous_slot: Option<String>,
    /// Previous verified version string retained for rollback, if any.
    pub previous_version: Option<String>,
}

/// Persistent installation index ledger preventing duplicate installations on retry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallIndexLedger {
    /// Total number of committed version switches.
    pub install_count: u64,
    /// Unique `(kit_version, payload_digest_sha256)` records committed.
    pub entries: Vec<String>,
}

/// Result returned by [`stage_and_install`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// Candidate passed all checks in staging and atomically became the active version.
    Installed(ActiveKitPointer),
    /// Exact same `(kit_version, payload_digest_sha256, manifest_sha256)` was already active.
    AlreadyInstalled(ActiveKitPointer),
}

fn verify_trust_and_envelope(
    manifest_bytes: &[u8],
    manifest: &KitBundleManifestV1,
    envelope: &ExternalSignatureEnvelope,
    policy: &InstallerPolicy,
) -> Result<String, KitError> {
    if !policy.trusted_publishers.contains(&envelope.publisher_id) {
        return Err(KitError::new(
            "aifina.kit.untrusted_publisher",
            "trust_anchor",
            "signature.json",
            &manifest.owner,
            format!("publisher '{}' is not in allowlist", envelope.publisher_id),
            &manifest.recovery_supply_path,
        ));
    }
    let manifest_sha256 = sha256_hex(manifest_bytes);
    if envelope.manifest_sha256 != manifest_sha256 {
        return Err(KitError::new(
            "aifina.kit.manifest_signature_mismatch",
            "trust_anchor",
            "signature.json",
            &manifest.owner,
            "detached envelope manifestSha256 does not match manifest.json",
            &manifest.recovery_supply_path,
        ));
    }
    if envelope.payload_digest_sha256 != manifest.payload_digest_sha256 {
        return Err(KitError::new(
            "aifina.kit.payload_signature_mismatch",
            "trust_anchor",
            "signature.json",
            &manifest.owner,
            "detached envelope payloadDigestSha256 does not match manifest.json",
            &manifest.recovery_supply_path,
        ));
    }
    let expected_binding = compute_signature_binding(
        &envelope.publisher_id,
        &envelope.signature_label,
        &manifest_sha256,
        &manifest.payload_digest_sha256,
    );
    if envelope.signature_binding != expected_binding {
        return Err(KitError::new(
            "aifina.kit.invalid_signature_binding",
            "trust_anchor",
            "signature.json",
            &manifest.owner,
            "detached envelope signatureBinding verification failed",
            &manifest.recovery_supply_path,
        ));
    }
    Ok(manifest_sha256)
}

fn verify_profile_compatibility(
    manifest: &KitBundleManifestV1,
    policy: &InstallerPolicy,
) -> Result<(), KitError> {
    let p = &manifest.profile;
    if p.product != policy.expected_product
        || p.sdk_release != policy.expected_sdk_release
        || p.target_triple != policy.expected_target_triple
        || p.language != policy.expected_language
    {
        return Err(KitError::new(
            "aifina.kit.incompatible_profile",
            "profile",
            "manifest.json",
            &manifest.owner,
            format!(
                "profile mismatch: got {}/{}/{}/{} expected {}/{}/{}/{}",
                p.product,
                p.sdk_release,
                p.target_triple,
                p.language,
                policy.expected_product,
                policy.expected_sdk_release,
                policy.expected_target_triple,
                policy.expected_language
            ),
            &manifest.recovery_supply_path,
        ));
    }
    if p.license.trim().is_empty() || p.distribution_rights.trim().is_empty() {
        return Err(KitError::new(
            "aifina.kit.empty_distribution_rights",
            "profile",
            "manifest.json",
            &manifest.owner,
            "empty distribution rights or license",
            &manifest.recovery_supply_path,
        ));
    }
    Ok(())
}

/// Verifies a canonical tar archive against a manifest, checking payload digest, exact entry set,
/// byte sizes, SHA-256 digests, and absence of missing or extra files.
pub fn verify_archive_against_manifest(
    archive_bytes: &[u8],
    manifest: &KitBundleManifestV1,
) -> Result<BTreeMap<String, Vec<u8>>, KitError> {
    if manifest.manifest_schema_version != 1 {
        return Err(KitError::new(
            "aifina.kit.unsupported_manifest_version",
            "manifest",
            "manifest.json",
            &manifest.owner,
            format!(
                "unsupported manifestSchemaVersion {}",
                manifest.manifest_schema_version
            ),
            &manifest.recovery_supply_path,
        ));
    }
    let files = extract_and_verify_canonical_tar(archive_bytes)?;

    if manifest.entry_count != manifest.entries.len() {
        return Err(KitError::new(
            "aifina.kit.manifest_entry_count_mismatch",
            "manifest",
            "manifest.json",
            &manifest.owner,
            format!(
                "entryCount={} != entries.len()={}",
                manifest.entry_count,
                manifest.entries.len()
            ),
            &manifest.recovery_supply_path,
        ));
    }

    let mut expected_paths = BTreeSet::new();
    for entry in &manifest.entries {
        expected_paths.insert(entry.path.as_str());
        let Some(data) = files.get(&entry.path) else {
            return Err(KitError::new(
                "aifina.kit.missing_archive_entry",
                format!("{:?}", entry.component),
                &entry.path,
                &entry.owner,
                "required file listed in manifest is missing from archive",
                &manifest.recovery_supply_path,
            ));
        };
        if data.len() as u64 != entry.size {
            return Err(KitError::new(
                "aifina.kit.entry_size_mismatch",
                format!("{:?}", entry.component),
                &entry.path,
                &entry.owner,
                format!("expected {} bytes, got {}", entry.size, data.len()),
                &manifest.recovery_supply_path,
            ));
        }
        let actual_sha = sha256_hex(data);
        if actual_sha != entry.sha256 {
            return Err(KitError::new(
                "aifina.kit.entry_digest_mismatch",
                format!("{:?}", entry.component),
                &entry.path,
                &entry.owner,
                format!("expected sha256 {}, got {actual_sha}", entry.sha256),
                &manifest.recovery_supply_path,
            ));
        }
    }

    for actual_path in files.keys() {
        if !expected_paths.contains(actual_path.as_str()) {
            return Err(KitError::new(
                "aifina.kit.unexpected_archive_entry",
                "archive_inventory",
                actual_path,
                &manifest.owner,
                "archive contains file not declared in manifest",
                &manifest.recovery_supply_path,
            ));
        }
    }

    let actual_payload_sha = sha256_hex(archive_bytes);
    if actual_payload_sha != manifest.payload_digest_sha256 {
        return Err(KitError::new(
            "aifina.kit.payload_digest_mismatch",
            "archive_payload",
            "archive.tar",
            &manifest.owner,
            format!(
                "expected payloadDigestSha256 {}, got {actual_payload_sha}",
                manifest.payload_digest_sha256
            ),
            &manifest.recovery_supply_path,
        ));
    }
    if archive_bytes.len() as u64 != manifest.payload_size_bytes {
        return Err(KitError::new(
            "aifina.kit.payload_size_mismatch",
            "archive_payload",
            "archive.tar",
            &manifest.owner,
            format!(
                "expected {} bytes, got {}",
                manifest.payload_size_bytes,
                archive_bytes.len()
            ),
            &manifest.recovery_supply_path,
        ));
    }

    Ok(files)
}

/// Verifies an extracted directory tree on disk against `manifest`.
pub fn verify_directory_against_manifest(
    dir: &Path,
    manifest: &KitBundleManifestV1,
) -> Result<(), KitError> {
    for entry in &manifest.entries {
        let full = dir.join(&entry.path);
        let data = fs::read(&full).map_err(|e| {
            KitError::new(
                "aifina.kit.missing_installed_file",
                format!("{:?}", entry.component),
                &entry.path,
                &entry.owner,
                format!("cannot read installed file: {e}"),
                &manifest.recovery_supply_path,
            )
        })?;
        if data.len() as u64 != entry.size || sha256_hex(&data) != entry.sha256 {
            return Err(KitError::new(
                "aifina.kit.installed_file_corrupt",
                format!("{:?}", entry.component),
                &entry.path,
                &entry.owner,
                "installed file size or sha256 does not match manifest",
                &manifest.recovery_supply_path,
            ));
        }
    }
    Ok(())
}

/// Reads the current active pointer, if installed.
pub fn read_active_pointer(state_dir: &Path) -> Result<Option<ActiveKitPointer>, KitError> {
    let ptr_path = state_dir.join(ACTIVE_POINTER_FILE);
    if !ptr_path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(&ptr_path).map_err(|e| {
        KitError::new(
            "aifina.kit.state_read_failed",
            "installer_state",
            ACTIVE_POINTER_FILE,
            "aifina-sdk",
            e.to_string(),
            "Inspect installer state directory permissions",
        )
    })?;
    let ptr = serde_json::from_slice::<ActiveKitPointer>(&bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.state_corrupt",
            "installer_state",
            ACTIVE_POINTER_FILE,
            "aifina-sdk",
            e.to_string(),
            "Restore valid active.json pointer",
        )
    })?;
    Ok(Some(ptr))
}

/// Reads the current installation ledger (defaults to zero installs if absent).
pub fn read_install_ledger(state_dir: &Path) -> Result<InstallIndexLedger, KitError> {
    let path = state_dir.join(INSTALL_LOG_FILE);
    if !path.exists() {
        return Ok(InstallIndexLedger::default());
    }
    let bytes = fs::read(&path).map_err(|e| {
        KitError::new(
            "aifina.kit.ledger_read_failed",
            "installer_state",
            INSTALL_LOG_FILE,
            "aifina-sdk",
            e.to_string(),
            "Inspect installer state directory permissions",
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.ledger_corrupt",
            "installer_state",
            INSTALL_LOG_FILE,
            "aifina-sdk",
            e.to_string(),
            "Restore valid install-index.json ledger",
        )
    })
}

fn write_atomic_json<T: Serialize>(path: &Path, value: &T) -> Result<(), KitError> {
    let canonical = canonicalize_jcs_string(value).map_err(|e| {
        KitError::new(
            "aifina.kit.jcs_error",
            "installer_state",
            path.display().to_string(),
            "aifina-sdk",
            e.to_string(),
            "Fix non-canonical installer state",
        )
    })?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, canonical.as_bytes()).map_err(|e| {
        KitError::new(
            "aifina.kit.state_write_failed",
            "installer_state",
            tmp.display().to_string(),
            "aifina-sdk",
            e.to_string(),
            "Check disk space and permissions",
        )
    })?;
    fs::rename(&tmp, path).map_err(|e| {
        KitError::new(
            "aifina.kit.state_rename_failed",
            "installer_state",
            path.display().to_string(),
            "aifina-sdk",
            e.to_string(),
            "Check disk space and permissions",
        )
    })?;
    Ok(())
}

fn write_staged_files(
    staging_dir: &Path,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), KitError> {
    for (rel, data) in files {
        let dest = staging_dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                KitError::new(
                    "aifina.kit.staging_io_failed",
                    "staging",
                    rel,
                    "aifina-sdk",
                    e.to_string(),
                    "Check staging directory permissions",
                )
            })?;
        }
        fs::write(&dest, data).map_err(|e| {
            KitError::new(
                "aifina.kit.staging_io_failed",
                "staging",
                rel,
                "aifina-sdk",
                e.to_string(),
                "Check staging directory permissions",
            )
        })?;
    }
    Ok(())
}

fn remove_dir_best_effort(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

/// Verifies trust, profile, manifest, and archive contents in a temporary staging area before
/// atomically switching the active kit pointer.
///
/// Guarantees:
/// - Any validation failure cleans up staging and leaves `active.json` and the previous version
///   directory untouched.
/// - Retrying with the exact same `(kit_version, payload_digest_sha256, manifest_sha256)` is
///   idempotent and returns [`InstallOutcome::AlreadyInstalled`] without incrementing install count.
/// - Presenting a different payload digest under an already-active `kit_version` fails closed.
pub fn stage_and_install(
    state_dir: &Path,
    archive_bytes: &[u8],
    manifest_bytes: &[u8],
    envelope: &ExternalSignatureEnvelope,
    policy: &InstallerPolicy,
) -> Result<InstallOutcome, KitError> {
    let manifest: KitBundleManifestV1 = serde_json::from_slice(manifest_bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.invalid_manifest_json",
            "manifest",
            "manifest.json",
            "aifina-sdk",
            e.to_string(),
            "Restore valid manifest.json from complete supply package",
        )
    })?;

    // 1. Trust anchor, signature envelope, and profile compatibility checks (before touching disk).
    let manifest_sha256 = verify_trust_and_envelope(manifest_bytes, &manifest, envelope, policy)?;
    verify_profile_compatibility(&manifest, policy)?;

    fs::create_dir_all(state_dir.join("versions")).map_err(|e| {
        KitError::new(
            "aifina.kit.state_init_failed",
            "installer_state",
            state_dir.display().to_string(),
            "aifina-sdk",
            e.to_string(),
            "Check installer state directory permissions",
        )
    })?;

    // 2. Check idempotency / same-version-different-content against active pointer.
    let current = read_active_pointer(state_dir)?;
    if let Some(ref active) = current
        && active.kit_version == manifest.kit_version
    {
        if active.payload_digest_sha256 == manifest.payload_digest_sha256
            && active.manifest_sha256 == manifest_sha256
        {
            if sha256_hex(archive_bytes) != manifest.payload_digest_sha256 {
                return Err(KitError::new(
                    "aifina.kit.payload_digest_mismatch",
                    "archive_payload",
                    "archive.tar",
                    &manifest.owner,
                    "candidate archive digest does not match active manifest payloadDigestSha256",
                    &manifest.recovery_supply_path,
                ));
            }
            let active_dir = state_dir.join("versions").join(&active.active_slot);
            if verify_directory_against_manifest(&active_dir, &manifest).is_ok() {
                return Ok(InstallOutcome::AlreadyInstalled(active.clone()));
            }
        } else {
            return Err(KitError::new(
                "aifina.kit.same_version_different_content",
                "version_guard",
                "manifest.json",
                &manifest.owner,
                format!(
                    "kit version '{}' is already installed with different payload digest {}",
                    manifest.kit_version, active.payload_digest_sha256
                ),
                &manifest.recovery_supply_path,
            ));
        }
    }

    // 3. Stage extraction & verify every single entry BEFORE switching active pointer.
    let short_digest =
        &manifest.payload_digest_sha256[..12.min(manifest.payload_digest_sha256.len())];
    let slot_name = format!("{}-{short_digest}", manifest.kit_version);
    let staging_dir: PathBuf =
        state_dir.join(format!("staging-{}-{short_digest}", std::process::id()));
    remove_dir_best_effort(&staging_dir);

    let files = verify_archive_against_manifest(archive_bytes, &manifest)?;
    let write_res = write_staged_files(&staging_dir, &files)
        .and_then(|()| {
            fs::write(staging_dir.join("manifest.json"), manifest_bytes).map_err(|e| {
                KitError::new(
                    "aifina.kit.staging_io_failed",
                    "staging",
                    "manifest.json",
                    "aifina-sdk",
                    e.to_string(),
                    &manifest.recovery_supply_path,
                )
            })
        })
        .and_then(|()| verify_directory_against_manifest(&staging_dir, &manifest));

    if let Err(err) = write_res {
        remove_dir_best_effort(&staging_dir);
        return Err(err);
    }

    // 4. Move verified staging dir into immutable version slot & atomically switch active.json.
    let target_slot_dir = state_dir.join("versions").join(&slot_name);
    if target_slot_dir.exists() {
        remove_dir_best_effort(&staging_dir);
    } else if let Err(e) = fs::rename(&staging_dir, &target_slot_dir) {
        remove_dir_best_effort(&staging_dir);
        return Err(KitError::new(
            "aifina.kit.slot_commit_failed",
            "installer_state",
            slot_name,
            "aifina-sdk",
            e.to_string(),
            &manifest.recovery_supply_path,
        ));
    }

    let next_pointer = ActiveKitPointer {
        kit_version: manifest.kit_version.clone(),
        active_slot: slot_name,
        payload_digest_sha256: manifest.payload_digest_sha256.clone(),
        manifest_sha256,
        publisher_id: envelope.publisher_id.clone(),
        previous_slot: current.as_ref().map(|c| c.active_slot.clone()),
        previous_version: current.as_ref().map(|c| c.kit_version.clone()),
    };

    let mut ledger = read_install_ledger(state_dir)?;
    let ledger_key = format!(
        "{}@{}",
        manifest.kit_version, manifest.payload_digest_sha256
    );
    if !ledger.entries.contains(&ledger_key) {
        ledger.install_count = ledger.install_count.saturating_add(1);
        ledger.entries.push(ledger_key);
    }
    write_atomic_json(&state_dir.join(INSTALL_LOG_FILE), &ledger)?;
    write_atomic_json(&state_dir.join(ACTIVE_POINTER_FILE), &next_pointer)?;

    Ok(InstallOutcome::Installed(next_pointer))
}
