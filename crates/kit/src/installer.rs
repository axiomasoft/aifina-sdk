//! Staged verification and atomic active-version installer with docs/index binding and rollback
//! (G39c, G39e, Z331–Z333).
//!
//! Verifies publisher trust anchor, detached signature envelope binding, target profile
//! compatibility, manifest integrity, docs/agent index version consistency, and every extracted
//! file inside a temporary staging directory before switching the active version pointer in a
//! single atomic rename. On any failure or abort, the staging directory is discarded (never
//! selected) and the previously installed version remains untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use aifina_sdk_contracts::agent_index::{AgentIndexSnapshot, validate_agent_index_snapshot};
use aifina_sdk_contracts::docs_index::DocsIndexSnapshot;
use erp_sdk_core::canonicalize_jcs_string;
use serde::{Deserialize, Serialize};

use crate::manifest::{
    AIFINA_SDK_OWNER, ExternalSignatureEnvelope, KitBundleManifestV1, KitError,
    compute_signature_binding, sha256_hex,
};
use crate::packer::extract_and_verify_canonical_tar;

const ACTIVE_POINTER_FILE: &str = "active.json";
const INSTALL_LOG_FILE: &str = "install-index.json";

/// Canonical archive-relative path for the versioned documentation index.
pub const DOCS_INDEX_PATH: &str = "contracts/aifina-a2-docs-index-v1.json";

/// Canonical archive-relative path for the read-only agent/MCP index.
pub const AGENT_INDEX_PATH: &str = "contracts/aifina-a2-agent-index-v1.json";

/// Fault-injection hook used to verify crash safety during unpack and post-switch recovery (G39e).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallFaultHook {
    /// Normal installation without injected interruptions.
    #[default]
    None,
    /// Abort mid-extraction inside the temporary staging area before touching `active.json`.
    AbortDuringUnpack,
    /// Abort immediately after atomically switching `active.json`, simulating a lost response.
    AbortAfterSwitchBeforeResponse,
}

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
///
/// Switching this single file commits both the installed SDK bundle and its paired docs/agent
/// index snapshot in one atomic rename operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveKitPointer {
    /// Active immutable kit version string.
    pub kit_version: String,
    /// Active SDK release label bound to the paired docs/agent indexes (e.g. `A2`).
    #[serde(default)]
    pub sdk_release: Option<String>,
    /// Relative directory name under `<state_dir>/versions/`.
    pub active_slot: String,
    /// SHA-256 of the verified canonical tar payload.
    pub payload_digest_sha256: String,
    /// SHA-256 of the verified canonical `manifest.json` bytes.
    pub manifest_sha256: String,
    /// Paired documentation index snapshot ID switched atomically with the kit.
    #[serde(default)]
    pub docs_snapshot_id: Option<String>,
    /// SHA-256 of the paired documentation index file.
    #[serde(default)]
    pub docs_index_sha256: Option<String>,
    /// SHA-256 of the paired agent/MCP index file.
    #[serde(default)]
    pub agent_index_sha256: Option<String>,
    /// Verified publisher identifier.
    pub publisher_id: String,
    /// Previous verified slot retained for rollback, if any.
    pub previous_slot: Option<String>,
    /// Previous verified version string retained for rollback, if any.
    pub previous_version: Option<String>,
    /// Previous verified SDK release label retained for rollback, if any.
    #[serde(default)]
    pub previous_sdk_release: Option<String>,
    /// Previous verified docs snapshot ID retained for rollback, if any.
    #[serde(default)]
    pub previous_docs_snapshot_id: Option<String>,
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

/// Result returned by [`stage_and_install`] and [`stage_and_install_with_hook`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// Candidate passed all checks in staging and atomically became the active version.
    Installed(ActiveKitPointer),
    /// Exact same `(kit_version, payload_digest_sha256, manifest_sha256)` was already active.
    AlreadyInstalled(ActiveKitPointer),
}

/// Verification summary returned by [`verify_active_installation`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveVerificationReport {
    /// Verified active pointer from `active.json`.
    pub pointer: ActiveKitPointer,
    /// Manifest entry count verified on disk.
    pub verified_entry_count: usize,
    /// Whether docs/agent index bindings match `manifest.profile.sdk_release`.
    pub index_version_matches_sdk: bool,
    /// Whether the retained previous version slot is present and intact.
    pub previous_slot_intact: Option<bool>,
    /// Total committed unique entries in `install-index.json`.
    pub install_ledger_count: u64,
    /// Any lingering `staging-*` directories observed (never selected as active).
    pub staging_dirs_present: Vec<String>,
}

/// Result returned by [`rollback_to_previous`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackOutcome {
    /// Restored active pointer pointing at the verified previous version.
    pub restored: ActiveKitPointer,
    /// Version string that was active prior to rollback.
    pub rolled_back_from_version: String,
    /// Slot directory retained on disk for post-mortem inspection (not deleted).
    pub retained_failed_slot: String,
}

/// Result returned by [`verify_or_rollback_to_previous`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyOrRollbackOutcome {
    /// Active installation passed all integrity and index-version checks.
    Verified(ActiveVerificationReport),
    /// Active installation failed verification and was atomically rolled back.
    RolledBack {
        /// Diagnostic description of the detected mismatch or corruption.
        failure: String,
        /// Restored previous version details.
        outcome: RollbackOutcome,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct IndexBinding {
    docs_snapshot_id: Option<String>,
    docs_index_sha256: Option<String>,
    agent_index_sha256: Option<String>,
}

fn validate_slot_name(slot: &str, owner: &str, recovery: &str) -> Result<(), KitError> {
    if slot.is_empty()
        || slot == "."
        || slot == ".."
        || slot.contains('/')
        || slot.contains('\\')
        || slot.contains('\0')
    {
        return Err(KitError::new(
            "aifina.kit.invalid_slot_name",
            "installer_state",
            slot,
            owner,
            "slot name must be a single path segment without separators or traversal",
            recovery,
        ));
    }
    Ok(())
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

fn verify_index_binding_from_bytes(
    docs_bytes: Option<&[u8]>,
    agent_bytes: Option<&[u8]>,
    manifest: &KitBundleManifestV1,
) -> Result<IndexBinding, KitError> {
    let expected_release = &manifest.profile.sdk_release;
    let parsed_docs = if let Some(bytes) = docs_bytes {
        let docs: DocsIndexSnapshot = serde_json::from_slice(bytes).map_err(|e| {
            KitError::new(
                "aifina.kit.invalid_docs_index",
                "docs_index",
                DOCS_INDEX_PATH,
                &manifest.owner,
                format!("cannot parse docs index JSON: {e}"),
                &manifest.recovery_supply_path,
            )
        })?;
        if &docs.sdk_release != expected_release {
            return Err(KitError::new(
                "aifina.kit.index_version_mismatch",
                "docs_index",
                DOCS_INDEX_PATH,
                &manifest.owner,
                format!(
                    "docs index sdkRelease '{}' does not match kit sdkRelease '{}'",
                    docs.sdk_release, expected_release
                ),
                &manifest.recovery_supply_path,
            ));
        }
        Some((docs, sha256_hex(bytes)))
    } else {
        None
    };

    let parsed_agent = if let Some(bytes) = agent_bytes {
        let agent: AgentIndexSnapshot = serde_json::from_slice(bytes).map_err(|e| {
            KitError::new(
                "aifina.kit.invalid_agent_index",
                "agent_index",
                AGENT_INDEX_PATH,
                &manifest.owner,
                format!("cannot parse agent index JSON: {e}"),
                &manifest.recovery_supply_path,
            )
        })?;
        if &agent.sdk_release != expected_release {
            return Err(KitError::new(
                "aifina.kit.index_version_mismatch",
                "agent_index",
                AGENT_INDEX_PATH,
                &manifest.owner,
                format!(
                    "agent index sdkRelease '{}' does not match kit sdkRelease '{}'",
                    agent.sdk_release, expected_release
                ),
                &manifest.recovery_supply_path,
            ));
        }
        if let Some((ref docs, _)) = parsed_docs {
            if agent.derived_from_docs_snapshot != docs.snapshot_id {
                return Err(KitError::new(
                    "aifina.kit.index_version_mismatch",
                    "agent_index",
                    AGENT_INDEX_PATH,
                    &manifest.owner,
                    format!(
                        "agent index derivedFromDocsSnapshot '{}' does not match docs snapshotId '{}'",
                        agent.derived_from_docs_snapshot, docs.snapshot_id
                    ),
                    &manifest.recovery_supply_path,
                ));
            }
            validate_agent_index_snapshot(&agent, &agent.installed_mcp_catalog).map_err(|e| {
                KitError::new(
                    "aifina.kit.invalid_agent_index",
                    "agent_index",
                    AGENT_INDEX_PATH,
                    &manifest.owner,
                    format!("agent index validation failed against catalog: {e}"),
                    &manifest.recovery_supply_path,
                )
            })?;
        }
        Some(sha256_hex(bytes))
    } else {
        None
    };

    Ok(IndexBinding {
        docs_snapshot_id: parsed_docs.as_ref().map(|(d, _)| d.snapshot_id.clone()),
        docs_index_sha256: parsed_docs.map(|(_, h)| h),
        agent_index_sha256: parsed_agent,
    })
}

fn verify_index_binding_from_dir(
    dir: &Path,
    manifest: &KitBundleManifestV1,
) -> Result<IndexBinding, KitError> {
    let has_docs = manifest.entries.iter().any(|e| e.path == DOCS_INDEX_PATH);
    let has_agent = manifest.entries.iter().any(|e| e.path == AGENT_INDEX_PATH);

    let docs_bytes = if has_docs {
        Some(fs::read(dir.join(DOCS_INDEX_PATH)).map_err(|e| {
            KitError::new(
                "aifina.kit.missing_installed_file",
                "docs_index",
                DOCS_INDEX_PATH,
                &manifest.owner,
                format!("cannot read installed docs index: {e}"),
                &manifest.recovery_supply_path,
            )
        })?)
    } else {
        None
    };
    let agent_bytes = if has_agent {
        Some(fs::read(dir.join(AGENT_INDEX_PATH)).map_err(|e| {
            KitError::new(
                "aifina.kit.missing_installed_file",
                "agent_index",
                AGENT_INDEX_PATH,
                &manifest.owner,
                format!("cannot read installed agent index: {e}"),
                &manifest.recovery_supply_path,
            )
        })?)
    } else {
        None
    };

    verify_index_binding_from_bytes(docs_bytes.as_deref(), agent_bytes.as_deref(), manifest)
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
///
/// Only reads `<state_dir>/active.json`; temporary `staging-*` or `*.tmp` files are ignored.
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
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Inspect installer state directory permissions",
        )
    })?;
    let ptr = serde_json::from_slice::<ActiveKitPointer>(&bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.state_corrupt",
            "installer_state",
            ACTIVE_POINTER_FILE,
            AIFINA_SDK_OWNER,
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
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Inspect installer state directory permissions",
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.ledger_corrupt",
            "installer_state",
            INSTALL_LOG_FILE,
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Restore valid install-index.json ledger",
        )
    })
}

fn list_staging_dirs(state_dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(state_dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("staging-") && entry.file_type().is_ok_and(|t| t.is_dir()) {
            dirs.push(name);
        }
    }
    dirs.sort();
    dirs
}

fn write_atomic_json<T: Serialize>(path: &Path, value: &T) -> Result<(), KitError> {
    let canonical = canonicalize_jcs_string(value).map_err(|e| {
        KitError::new(
            "aifina.kit.jcs_error",
            "installer_state",
            path.display().to_string(),
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Fix non-canonical installer state",
        )
    })?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = File::create(&tmp).map_err(|e| {
            KitError::new(
                "aifina.kit.state_write_failed",
                "installer_state",
                tmp.display().to_string(),
                AIFINA_SDK_OWNER,
                e.to_string(),
                "Check disk space and permissions",
            )
        })?;
        use std::io::Write;
        f.write_all(canonical.as_bytes()).map_err(|e| {
            KitError::new(
                "aifina.kit.state_write_failed",
                "installer_state",
                tmp.display().to_string(),
                AIFINA_SDK_OWNER,
                e.to_string(),
                "Check disk space and permissions",
            )
        })?;
        let _ = f.sync_all();
    }
    fs::rename(&tmp, path).map_err(|e| {
        KitError::new(
            "aifina.kit.state_rename_failed",
            "installer_state",
            path.display().to_string(),
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Check disk space and permissions",
        )
    })?;
    if let Some(parent) = path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn reconcile_install_ledger(state_dir: &Path, pointer: &ActiveKitPointer) -> Result<(), KitError> {
    let mut ledger = read_install_ledger(state_dir)?;
    let ledger_key = format!("{}@{}", pointer.kit_version, pointer.payload_digest_sha256);
    if !ledger.entries.contains(&ledger_key) {
        ledger.install_count = ledger.install_count.saturating_add(1);
        ledger.entries.push(ledger_key);
        write_atomic_json(&state_dir.join(INSTALL_LOG_FILE), &ledger)?;
    }
    Ok(())
}

fn write_staged_files(
    staging_dir: &Path,
    files: &BTreeMap<String, Vec<u8>>,
    abort_midway: bool,
    recovery_path: &str,
) -> Result<(), KitError> {
    let total = files.len();
    let abort_at = if abort_midway {
        (total / 2).max(1)
    } else {
        usize::MAX
    };
    for (idx, (rel, data)) in files.iter().enumerate() {
        if idx == abort_at {
            return Err(KitError::new(
                "aifina.kit.unpack_interrupted",
                "staging",
                rel,
                AIFINA_SDK_OWNER,
                format!(
                    "extraction interrupted after {idx}/{total} entries; active version unchanged"
                ),
                recovery_path,
            ));
        }
        let dest = staging_dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                KitError::new(
                    "aifina.kit.staging_io_failed",
                    "staging",
                    rel,
                    AIFINA_SDK_OWNER,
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
                AIFINA_SDK_OWNER,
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

fn load_and_verify_slot(
    state_dir: &Path,
    slot: &str,
    expected_version: Option<&str>,
    expected_payload_sha: Option<&str>,
    expected_manifest_sha: Option<&str>,
) -> Result<(KitBundleManifestV1, String, IndexBinding), KitError> {
    validate_slot_name(slot, AIFINA_SDK_OWNER, "Inspect active.json slot name")?;
    let slot_dir = state_dir.join("versions").join(slot);
    let manifest_path = slot_dir.join("manifest.json");
    let manifest_bytes = fs::read(&manifest_path).map_err(|e| {
        KitError::new(
            "aifina.kit.missing_slot_manifest",
            "installer_state",
            format!("versions/{slot}/manifest.json"),
            AIFINA_SDK_OWNER,
            format!("cannot read slot manifest: {e}"),
            "Restore complete kit archive from trusted supply package",
        )
    })?;
    let actual_manifest_sha = sha256_hex(&manifest_bytes);
    if let Some(exp) = expected_manifest_sha
        && actual_manifest_sha != exp
    {
        return Err(KitError::new(
            "aifina.kit.slot_manifest_mismatch",
            "installer_state",
            format!("versions/{slot}/manifest.json"),
            AIFINA_SDK_OWNER,
            format!("expected manifestSha256 {exp}, got {actual_manifest_sha}"),
            "Rollback to previous verified version or reinstall complete kit",
        ));
    }
    let manifest: KitBundleManifestV1 = serde_json::from_slice(&manifest_bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.invalid_manifest_json",
            "manifest",
            format!("versions/{slot}/manifest.json"),
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Rollback to previous verified version or reinstall complete kit",
        )
    })?;
    if let Some(exp) = expected_version
        && manifest.kit_version != exp
    {
        return Err(KitError::new(
            "aifina.kit.slot_version_mismatch",
            "installer_state",
            format!("versions/{slot}/manifest.json"),
            &manifest.owner,
            format!(
                "expected kitVersion '{exp}', got '{}'",
                manifest.kit_version
            ),
            &manifest.recovery_supply_path,
        ));
    }
    if let Some(exp) = expected_payload_sha
        && manifest.payload_digest_sha256 != exp
    {
        return Err(KitError::new(
            "aifina.kit.payload_digest_mismatch",
            "installer_state",
            format!("versions/{slot}/manifest.json"),
            &manifest.owner,
            format!(
                "expected payloadDigestSha256 {exp}, got {}",
                manifest.payload_digest_sha256
            ),
            &manifest.recovery_supply_path,
        ));
    }
    verify_directory_against_manifest(&slot_dir, &manifest)?;
    let binding = verify_index_binding_from_dir(&slot_dir, &manifest)?;
    Ok((manifest, actual_manifest_sha, binding))
}

/// Verifies trust, profile, manifest, archive contents, and docs/agent index version parity in a
/// temporary staging area before atomically switching the active kit pointer.
pub fn stage_and_install(
    state_dir: &Path,
    archive_bytes: &[u8],
    manifest_bytes: &[u8],
    envelope: &ExternalSignatureEnvelope,
    policy: &InstallerPolicy,
) -> Result<InstallOutcome, KitError> {
    stage_and_install_with_hook(
        state_dir,
        archive_bytes,
        manifest_bytes,
        envelope,
        policy,
        InstallFaultHook::None,
    )
}

/// Same as [`stage_and_install`], with optional [`InstallFaultHook`] to verify interruption and
/// crash-recovery behavior without leaving mixed or duplicate installations.
pub fn stage_and_install_with_hook(
    state_dir: &Path,
    archive_bytes: &[u8],
    manifest_bytes: &[u8],
    envelope: &ExternalSignatureEnvelope,
    policy: &InstallerPolicy,
    hook: InstallFaultHook,
) -> Result<InstallOutcome, KitError> {
    let manifest: KitBundleManifestV1 = serde_json::from_slice(manifest_bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.invalid_manifest_json",
            "manifest",
            "manifest.json",
            AIFINA_SDK_OWNER,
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
            AIFINA_SDK_OWNER,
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
            if validate_slot_name(
                &active.active_slot,
                &manifest.owner,
                &manifest.recovery_supply_path,
            )
            .is_ok()
                && verify_directory_against_manifest(&active_dir, &manifest).is_ok()
                && verify_index_binding_from_dir(&active_dir, &manifest).is_ok()
            {
                reconcile_install_ledger(state_dir, active)?;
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

    // 3. Stage extraction & verify every entry AND index-version binding BEFORE switching pointer.
    let short_digest =
        &manifest.payload_digest_sha256[..12.min(manifest.payload_digest_sha256.len())];
    let slot_name = format!("{}-{short_digest}", manifest.kit_version);
    validate_slot_name(&slot_name, &manifest.owner, &manifest.recovery_supply_path)?;
    let staging_dir: PathBuf =
        state_dir.join(format!("staging-{}-{short_digest}", std::process::id()));
    remove_dir_best_effort(&staging_dir);

    let files = verify_archive_against_manifest(archive_bytes, &manifest)?;
    let index_binding = verify_index_binding_from_bytes(
        files.get(DOCS_INDEX_PATH).map(Vec::as_slice),
        files.get(AGENT_INDEX_PATH).map(Vec::as_slice),
        &manifest,
    )?;

    let write_res = write_staged_files(
        &staging_dir,
        &files,
        hook == InstallFaultHook::AbortDuringUnpack,
        &manifest.recovery_supply_path,
    )
    .and_then(|()| {
        fs::write(staging_dir.join("manifest.json"), manifest_bytes).map_err(|e| {
            KitError::new(
                "aifina.kit.staging_io_failed",
                "staging",
                "manifest.json",
                AIFINA_SDK_OWNER,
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

    // 4. Move verified staging dir into immutable version slot.
    let target_slot_dir = state_dir.join("versions").join(&slot_name);
    if target_slot_dir.exists() {
        let existing_ok = verify_directory_against_manifest(&target_slot_dir, &manifest).is_ok()
            && verify_index_binding_from_dir(&target_slot_dir, &manifest).is_ok();
        if existing_ok {
            remove_dir_best_effort(&staging_dir);
        } else {
            let backup_dir = state_dir
                .join("versions")
                .join(format!("{slot_name}.corrupt-{}", std::process::id()));
            let _ = fs::rename(&target_slot_dir, &backup_dir);
            if let Err(e) = fs::rename(&staging_dir, &target_slot_dir) {
                remove_dir_best_effort(&staging_dir);
                return Err(KitError::new(
                    "aifina.kit.slot_commit_failed",
                    "installer_state",
                    slot_name,
                    AIFINA_SDK_OWNER,
                    e.to_string(),
                    &manifest.recovery_supply_path,
                ));
            }
            remove_dir_best_effort(&backup_dir);
        }
    } else if let Err(e) = fs::rename(&staging_dir, &target_slot_dir) {
        remove_dir_best_effort(&staging_dir);
        return Err(KitError::new(
            "aifina.kit.slot_commit_failed",
            "installer_state",
            slot_name,
            AIFINA_SDK_OWNER,
            e.to_string(),
            &manifest.recovery_supply_path,
        ));
    }

    let next_pointer = ActiveKitPointer {
        kit_version: manifest.kit_version.clone(),
        sdk_release: Some(manifest.profile.sdk_release.clone()),
        active_slot: slot_name,
        payload_digest_sha256: manifest.payload_digest_sha256.clone(),
        manifest_sha256,
        docs_snapshot_id: index_binding.docs_snapshot_id,
        docs_index_sha256: index_binding.docs_index_sha256,
        agent_index_sha256: index_binding.agent_index_sha256,
        publisher_id: envelope.publisher_id.clone(),
        previous_slot: current.as_ref().map(|c| c.active_slot.clone()),
        previous_version: current.as_ref().map(|c| c.kit_version.clone()),
        previous_sdk_release: current.as_ref().and_then(|c| c.sdk_release.clone()),
        previous_docs_snapshot_id: current.as_ref().and_then(|c| c.docs_snapshot_id.clone()),
    };

    // 5. Commit single atomic pointer binding BOTH kit and docs/agent index, THEN reconcile ledger.
    write_atomic_json(&state_dir.join(ACTIVE_POINTER_FILE), &next_pointer)?;
    reconcile_install_ledger(state_dir, &next_pointer)?;

    if hook == InstallFaultHook::AbortAfterSwitchBeforeResponse {
        return Err(KitError::new(
            "aifina.kit.interrupted_after_switch",
            "installer_state",
            ACTIVE_POINTER_FILE,
            &manifest.owner,
            "simulated crash or lost response after atomic active.json switch",
            &manifest.recovery_supply_path,
        ));
    }

    Ok(InstallOutcome::Installed(next_pointer))
}

/// Installs an A2 kit purely from an offline local media directory (`aifina-sdk-a2.tar`,
/// `manifest.json`, `signature.json`) with zero network calls (Z333).
pub fn install_from_media_dir(
    media_dir: &Path,
    state_dir: &Path,
    policy: &InstallerPolicy,
) -> Result<InstallOutcome, KitError> {
    install_from_media_dir_with_hook(media_dir, state_dir, policy, InstallFaultHook::None)
}

/// Same as [`install_from_media_dir`], with optional [`InstallFaultHook`].
pub fn install_from_media_dir_with_hook(
    media_dir: &Path,
    state_dir: &Path,
    policy: &InstallerPolicy,
    hook: InstallFaultHook,
) -> Result<InstallOutcome, KitError> {
    let read_media_file = |name: &str| -> Result<Vec<u8>, KitError> {
        let path = media_dir.join(name);
        fs::read(&path).map_err(|e| {
            KitError::new(
                "aifina.kit.missing_media_file",
                "offline_media",
                name,
                AIFINA_SDK_OWNER,
                format!("cannot read '{name}' from offline media: {e}"),
                "Restore complete offline media directory containing aifina-sdk-a2.tar, manifest.json, and signature.json",
            )
        })
    };
    let archive_bytes = read_media_file("aifina-sdk-a2.tar")?;
    let manifest_bytes = read_media_file("manifest.json")?;
    let sig_bytes = read_media_file("signature.json")?;
    let envelope: ExternalSignatureEnvelope = serde_json::from_slice(&sig_bytes).map_err(|e| {
        KitError::new(
            "aifina.kit.invalid_signature_json",
            "offline_media",
            "signature.json",
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Restore valid signature.json on offline media",
        )
    })?;
    stage_and_install_with_hook(
        state_dir,
        &archive_bytes,
        &manifest_bytes,
        &envelope,
        policy,
        hook,
    )
}

/// Re-verifies the currently active installation (pointer, slot manifest, every file on disk,
/// docs/agent index version consistency with SDK, and retained previous version directory).
pub fn verify_active_installation(state_dir: &Path) -> Result<ActiveVerificationReport, KitError> {
    let Some(pointer) = read_active_pointer(state_dir)? else {
        return Err(KitError::new(
            "aifina.kit.not_installed",
            "installer_state",
            ACTIVE_POINTER_FILE,
            AIFINA_SDK_OWNER,
            "no active kit is installed",
            "Install a verified A2 kit archive from channel or offline media",
        ));
    };
    let (manifest, _, binding) = load_and_verify_slot(
        state_dir,
        &pointer.active_slot,
        Some(&pointer.kit_version),
        Some(&pointer.payload_digest_sha256),
        Some(&pointer.manifest_sha256),
    )?;
    if let Some(ref rel) = pointer.sdk_release
        && rel != &manifest.profile.sdk_release
    {
        return Err(KitError::new(
            "aifina.kit.index_version_mismatch",
            "installer_state",
            ACTIVE_POINTER_FILE,
            &manifest.owner,
            format!(
                "active pointer sdkRelease '{rel}' does not match manifest '{}'",
                manifest.profile.sdk_release
            ),
            &manifest.recovery_supply_path,
        ));
    }
    if pointer.docs_index_sha256 != binding.docs_index_sha256
        || pointer.agent_index_sha256 != binding.agent_index_sha256
        || pointer.docs_snapshot_id != binding.docs_snapshot_id
    {
        return Err(KitError::new(
            "aifina.kit.index_version_mismatch",
            "installer_state",
            ACTIVE_POINTER_FILE,
            &manifest.owner,
            "active pointer docs/agent index binding does not match installed slot",
            &manifest.recovery_supply_path,
        ));
    }
    let previous_slot_intact = pointer
        .previous_slot
        .as_deref()
        .map(|prev| load_and_verify_slot(state_dir, prev, None, None, None).is_ok());
    let ledger = read_install_ledger(state_dir)?;
    Ok(ActiveVerificationReport {
        pointer,
        verified_entry_count: manifest.entry_count,
        index_version_matches_sdk: true,
        previous_slot_intact,
        install_ledger_count: ledger.install_count,
        staging_dirs_present: list_staging_dirs(state_dir),
    })
}

/// Atomically rolls `active.json` back to the retained verified previous version slot.
///
/// The previous slot is completely verified (manifest, all files, docs/agent index version)
/// before switching; the failed slot directory is kept intact on disk for inspection.
pub fn rollback_to_previous(state_dir: &Path) -> Result<RollbackOutcome, KitError> {
    let Some(current) = read_active_pointer(state_dir)? else {
        return Err(KitError::new(
            "aifina.kit.not_installed",
            "installer_state",
            ACTIVE_POINTER_FILE,
            AIFINA_SDK_OWNER,
            "cannot rollback: no active kit is installed",
            "Install a verified kit version first",
        ));
    };
    let Some(prev_slot) = current.previous_slot.clone() else {
        return Err(KitError::new(
            "aifina.kit.no_previous_version",
            "installer_state",
            ACTIVE_POINTER_FILE,
            AIFINA_SDK_OWNER,
            "cannot rollback: no previous verified version recorded",
            "Reinstall a verified kit archive from channel or offline media",
        ));
    };
    let (prev_manifest, prev_manifest_sha, prev_binding) = load_and_verify_slot(
        state_dir,
        &prev_slot,
        current.previous_version.as_deref(),
        None,
        None,
    )?;
    let restored = ActiveKitPointer {
        kit_version: prev_manifest.kit_version,
        sdk_release: Some(prev_manifest.profile.sdk_release),
        active_slot: prev_slot,
        payload_digest_sha256: prev_manifest.payload_digest_sha256,
        manifest_sha256: prev_manifest_sha,
        docs_snapshot_id: prev_binding.docs_snapshot_id,
        docs_index_sha256: prev_binding.docs_index_sha256,
        agent_index_sha256: prev_binding.agent_index_sha256,
        publisher_id: current.publisher_id,
        previous_slot: None,
        previous_version: None,
        previous_sdk_release: None,
        previous_docs_snapshot_id: None,
    };
    write_atomic_json(&state_dir.join(ACTIVE_POINTER_FILE), &restored)?;
    Ok(RollbackOutcome {
        restored,
        rolled_back_from_version: current.kit_version,
        retained_failed_slot: current.active_slot,
    })
}

/// Verifies the active installation; if verification fails with a mismatch or corruption,
/// automatically attempts an atomic rollback to the last verified previous version (G39e).
pub fn verify_or_rollback_to_previous(
    state_dir: &Path,
) -> Result<VerifyOrRollbackOutcome, KitError> {
    match verify_active_installation(state_dir) {
        Ok(report) => Ok(VerifyOrRollbackOutcome::Verified(report)),
        Err(verify_err) => match rollback_to_previous(state_dir) {
            Ok(outcome) => Ok(VerifyOrRollbackOutcome::RolledBack {
                failure: verify_err.to_string(),
                outcome,
            }),
            Err(_) => Err(verify_err),
        },
    }
}
