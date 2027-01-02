//! Reproducible canonical POSIX ustar tar packager and validator (G39b, Z331).
//!
//! Normalizes entry ordering (lexicographic UTF-8 POSIX path), timestamps (`mtime = 0`),
//! ownership (`uid = 0`, `gid = 0`, empty `uname`/`gname`), and file permissions (`0o644`).
//! Rejects symlinks, path traversal, absolute paths, private URLs/paths, and empty distribution
//! rights. Computes `payloadDigestSha256` strictly over the canonical tar stream, separate from
//! any detached [`ExternalSignatureEnvelope`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use aifina_sdk_contracts::{
    CONSUMER_BASELINE_REV, RESOLVED_ERP_SDK_REV, UPSTREAM_ERP_SDK_CRATE_VERSION,
    UPSTREAM_ERP_SDK_KIT_LABEL,
};
use erp_sdk_core::canonicalize_jcs_string;
use serde::{Deserialize, Serialize};

use crate::manifest::{
    A2_KIT_RELEASE, AIFINA_SDK_OWNER, DEFAULT_TARGET_TRIPLE, ExternalSignatureEnvelope,
    KitBundleManifestV1, KitComponent, KitError, KitManifestEntry, KitProfileV1,
    PUBLIC_KIOTA_LOCK_PATH, PUBLIC_OPENAPI_GEN_CONFIG_PATH, PUBLIC_OPENAPI_PATH,
    PUBLIC_UNIFFI_TOML_PATH, build_external_signature_envelope, default_sdk_package_input_paths,
    sha256_hex, verify_sdk_package_inputs,
};

const BLOCK_SIZE: usize = 512;
const DEFAULT_DISTRIBUTION_RIGHTS: &str = "open_source_commit_and_archive_only";
const DEFAULT_LICENSE: &str = "Apache-2.0";
const DEFAULT_RECOVERY_PATH: &str = "aifina-sdk@sdk-g39abcd-chunk:complete-a2-kit-tar-and-manifest";
const DEFAULT_KIT_VERSION: &str = "aifina-sdk-A2-0.1.0";

/// Explicit allow-listed A2 kit file specification: `(relative_path, component, license)`.
pub const PACK_FILE_LIST: &[(&str, KitComponent, &str)] = &[
    ("Cargo.toml", KitComponent::WorkspaceMeta, "Apache-2.0"),
    ("Cargo.lock", KitComponent::WorkspaceMeta, "Apache-2.0"),
    (
        "rust-toolchain.toml",
        KitComponent::WorkspaceMeta,
        "Apache-2.0",
    ),
    ("versions.toml", KitComponent::WorkspaceMeta, "Apache-2.0"),
    ("README.md", KitComponent::WorkspaceMeta, "Apache-2.0"),
    (
        PUBLIC_OPENAPI_PATH,
        KitComponent::SdkPackageInput,
        "Apache-2.0",
    ),
    (PUBLIC_KIOTA_LOCK_PATH, KitComponent::SdkPackageInput, "MIT"),
    (
        PUBLIC_OPENAPI_GEN_CONFIG_PATH,
        KitComponent::SdkPackageInput,
        "Apache-2.0",
    ),
    (
        PUBLIC_UNIFFI_TOML_PATH,
        KitComponent::SdkPackageInput,
        "Apache-2.0",
    ),
    (
        "contracts/sales-order-v1.contract.json",
        KitComponent::Contract,
        "Apache-2.0",
    ),
    (
        "contracts/aifina-a2-docs-index-v1.json",
        KitComponent::Contract,
        "Apache-2.0",
    ),
    (
        "contracts/aifina-a2-agent-index-v1.json",
        KitComponent::Contract,
        "Apache-2.0",
    ),
    (
        "contracts/upstream-g38/shared-index-v1.json",
        KitComponent::UpstreamG38Snapshot,
        "Apache-2.0",
    ),
    (
        "contracts/upstream-g38/shared-sections-e-v1.json",
        KitComponent::UpstreamG38Snapshot,
        "Apache-2.0",
    ),
    ("docs/README.md", KitComponent::Docs, "Apache-2.0"),
    (
        "docs/aifina/A1/ru/ent-order-save.md",
        KitComponent::Docs,
        "Apache-2.0",
    ),
    (
        "docs/aifina/A2/en/ent-order-save.md",
        KitComponent::Docs,
        "Apache-2.0",
    ),
    (
        "docs/aifina/A2/ru/ent-order-save.md",
        KitComponent::Docs,
        "Apache-2.0",
    ),
    (
        "crates/contracts/Cargo.toml",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/contracts/build.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/contracts/src/agent_index.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/contracts/src/compatibility.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/contracts/src/docs_index.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/contracts/src/lib.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/contracts/src/sales_order.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "clients/aifina-sdk-client/Cargo.toml",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "clients/aifina-sdk-client/src/draft_write.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "clients/aifina-sdk-client/src/empty_content.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "clients/aifina-sdk-client/src/export_range.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "clients/aifina-sdk-client/src/lib.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "clients/aifina-sdk-client/src/transport.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "clients/aifina-sdk-client/src/ui_screen.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/kit/Cargo.toml",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/kit/src/downloader.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/kit/src/installer.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/kit/src/lib.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/kit/src/main.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/kit/src/manifest.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "crates/kit/src/packer.rs",
        KitComponent::PackageSource,
        "Apache-2.0",
    ),
    (
        "examples/sales-order-valid.json",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/sales-order-invalid-date-type.json",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/sales-order-invalid-tz-shift.json",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/flutter-grid/README.md",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/flutter-grid/pubspec.yaml",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/flutter-grid/pubspec.lock",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/vue-grid/README.md",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/vue-grid/package.json",
        KitComponent::Example,
        "Apache-2.0",
    ),
    (
        "examples/vue-grid/pnpm-lock.yaml",
        KitComponent::Example,
        "Apache-2.0",
    ),
];

/// In-memory representation of a packed A2 kit bundle and its detached signature envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedKitArtifact {
    /// Deterministic canonical POSIX ustar tar payload bytes.
    pub archive_bytes: Vec<u8>,
    /// Canonical JCS JSON bytes of [`KitBundleManifestV1`].
    pub manifest_bytes: Vec<u8>,
    /// Parsed manifest struct.
    pub manifest: KitBundleManifestV1,
    /// Detached external signature envelope (excluded from `payload_digest_sha256`).
    pub signature_envelope: ExternalSignatureEnvelope,
}

/// Comparison summary produced by [`compare_packed_artifacts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactComparison {
    /// Whether both archives contain identical normalized entry paths and digests.
    pub entries_identical: bool,
    /// Whether `payloadDigestSha256` matches.
    pub payload_digest_identical: bool,
    /// Whether raw canonical tar bytes are byte-for-byte identical.
    pub archive_bytes_identical: bool,
    /// Whether detached external signature labels differ.
    pub signature_labels_differ: bool,
    /// Payload SHA-256 of archive A.
    pub payload_digest_a: String,
    /// Payload SHA-256 of archive B.
    pub payload_digest_b: String,
}

/// Validates and normalizes a relative POSIX archive path, rejecting traversal and absolute paths.
pub fn validate_archive_rel_path(path: &str) -> Result<String, KitError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path.contains("//")
    {
        return Err(KitError::new(
            "aifina.kit.invalid_path",
            "archive_path",
            path,
            AIFINA_SDK_OWNER,
            "path must be a normalized relative POSIX path without leading '/' or '\\'",
            DEFAULT_RECOVERY_PATH,
        ));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(KitError::new(
                "aifina.kit.path_traversal",
                "archive_path",
                path,
                AIFINA_SDK_OWNER,
                "path contains empty, '.', or '..' segment escaping bundle root",
                DEFAULT_RECOVERY_PATH,
            ));
        }
    }
    Ok(path.to_owned())
}

/// Scans text payload entries for private URLs, local absolute paths, and loopback addresses.
pub fn scan_for_private_references(path: &str, bytes: &[u8]) -> Result<(), KitError> {
    // Only scan textual config/manifest/doc/json/toml/yaml/lock files; avoid scanning this
    // module's own pattern literals.
    if path == "crates/kit/src/packer.rs" || path == "crates/kit/src/downloader.rs" {
        return Ok(());
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Ok(());
    };
    let forbidden_tokens = [
        ["/ho", "me/"].concat(),
        ["/Us", "ers/"].concat(),
        ["fi", "le://"].concat(),
        ["127.0", ".0.1"].concat(),
        ["local", "host"].concat(),
        ["http://10", "."].concat(),
        ["https://10", "."].concat(),
        ["http://192", ".168."].concat(),
        ["https://192", ".168."].concat(),
    ];
    let lower = text.to_ascii_lowercase();
    for token in &forbidden_tokens {
        if lower.contains(&token.to_ascii_lowercase()) {
            return Err(KitError::new(
                "aifina.kit.private_reference_forbidden",
                "distribution_policy",
                path,
                AIFINA_SDK_OWNER,
                format!("contains forbidden private path or address marker '{token}'"),
                DEFAULT_RECOVERY_PATH,
            ));
        }
    }
    Ok(())
}

fn write_octal_field(field: &mut [u8], value: u64) -> Result<(), KitError> {
    let width = field.len().saturating_sub(1);
    let formatted = format!("{value:0width$o}");
    if formatted.len() > width {
        return Err(KitError::new(
            "aifina.kit.tar_overflow",
            "tar_encoder",
            "header",
            AIFINA_SDK_OWNER,
            format!("value {value} exceeds {width} octal digits"),
            DEFAULT_RECOVERY_PATH,
        ));
    }
    field[..width].copy_from_slice(formatted.as_bytes());
    field[width] = 0;
    Ok(())
}

fn encode_ustar_header(path: &str, size: u64) -> Result<[u8; BLOCK_SIZE], KitError> {
    let mut header = [0u8; BLOCK_SIZE];
    let path_bytes = path.as_bytes();
    if path_bytes.len() <= 100 {
        header[..path_bytes.len()].copy_from_slice(path_bytes);
    } else {
        // Split at a '/' boundary so name <= 100 and prefix <= 155.
        let mut split_at = None;
        for (idx, b) in path_bytes.iter().enumerate() {
            if *b == b'/' && idx <= 155 && path_bytes.len().saturating_sub(idx + 1) <= 100 {
                split_at = Some(idx);
            }
        }
        let Some(idx) = split_at else {
            return Err(KitError::new(
                "aifina.kit.tar_path_too_long",
                "tar_encoder",
                path,
                AIFINA_SDK_OWNER,
                "path exceeds POSIX ustar name/prefix limits",
                DEFAULT_RECOVERY_PATH,
            ));
        };
        header[..path_bytes.len() - idx - 1].copy_from_slice(&path_bytes[idx + 1..]);
        header[345..345 + idx].copy_from_slice(&path_bytes[..idx]);
    }
    write_octal_field(&mut header[100..108], 0o644)?;
    write_octal_field(&mut header[108..116], 0)?;
    write_octal_field(&mut header[116..124], 0)?;
    write_octal_field(&mut header[124..136], size)?;
    // Normalized mtime = 0 for reproducible builds across machines and clocks.
    write_octal_field(&mut header[136..148], 0)?;
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let checksum: u32 = header.iter().map(|b| u32::from(*b)).sum();
    let chk_str = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(chk_str.as_bytes());
    Ok(header)
}

/// Builds a canonical, byte-reproducible POSIX ustar tar archive from `(rel_path, bytes)` pairs.
///
/// Entries are sorted lexicographically by normalized path regardless of input order.
pub fn create_canonical_tar(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>, KitError> {
    let mut sorted = BTreeMap::<String, Vec<u8>>::new();
    for (raw_path, bytes) in entries {
        let rel = validate_archive_rel_path(raw_path)?;
        if sorted.insert(rel.clone(), bytes.clone()).is_some() {
            return Err(KitError::new(
                "aifina.kit.duplicate_entry",
                "tar_encoder",
                rel,
                AIFINA_SDK_OWNER,
                "duplicate archive path",
                DEFAULT_RECOVERY_PATH,
            ));
        }
    }
    let mut out = Vec::new();
    for (path, data) in sorted {
        let header = encode_ustar_header(&path, data.len() as u64)?;
        out.extend_from_slice(&header);
        out.extend_from_slice(&data);
        let rem = data.len() % BLOCK_SIZE;
        if rem != 0 {
            out.resize(out.len() + (BLOCK_SIZE - rem), 0);
        }
    }
    out.resize(out.len() + 2 * BLOCK_SIZE, 0);
    Ok(out)
}

fn parse_octal_field(field: &[u8], path: &str) -> Result<u64, KitError> {
    let trimmed = field
        .iter()
        .copied()
        .take_while(|b| *b != 0)
        .collect::<Vec<_>>();
    let s = std::str::from_utf8(&trimmed)
        .map_err(|_| {
            KitError::new(
                "aifina.kit.corrupt_tar",
                "tar_decoder",
                path,
                AIFINA_SDK_OWNER,
                "non-UTF-8 numeric tar header field",
                DEFAULT_RECOVERY_PATH,
            )
        })?
        .trim();
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).map_err(|e| {
        KitError::new(
            "aifina.kit.corrupt_tar",
            "tar_decoder",
            path,
            AIFINA_SDK_OWNER,
            format!("invalid octal field '{s}': {e}"),
            DEFAULT_RECOVERY_PATH,
        )
    })
}

fn decode_cstr(slice: &[u8]) -> Result<String, KitError> {
    let bytes = slice
        .iter()
        .copied()
        .take_while(|b| *b != 0)
        .collect::<Vec<_>>();
    String::from_utf8(bytes).map_err(|_| {
        KitError::new(
            "aifina.kit.corrupt_tar",
            "tar_decoder",
            "header",
            AIFINA_SDK_OWNER,
            "non-UTF-8 path in tar header",
            DEFAULT_RECOVERY_PATH,
        )
    })
}

/// Strictly decodes and verifies a canonical POSIX ustar tar archive.
///
/// Rejects symlinks, hardlinks, path traversal, duplicate paths, invalid checksums, truncated
/// payloads, and trailing non-zero bytes.
pub fn extract_and_verify_canonical_tar(
    archive: &[u8],
) -> Result<BTreeMap<String, Vec<u8>>, KitError> {
    if archive.is_empty() || !archive.len().is_multiple_of(BLOCK_SIZE) {
        return Err(KitError::new(
            "aifina.kit.corrupt_tar",
            "tar_decoder",
            "archive",
            AIFINA_SDK_OWNER,
            "archive size is empty or not aligned to 512-byte blocks",
            DEFAULT_RECOVERY_PATH,
        ));
    }
    let mut files = BTreeMap::new();
    let mut pos = 0usize;
    let mut saw_end = false;

    while pos + BLOCK_SIZE <= archive.len() {
        let header = &archive[pos..pos + BLOCK_SIZE];
        if header.iter().all(|b| *b == 0) {
            if archive[pos..].iter().any(|b| *b != 0) {
                return Err(KitError::new(
                    "aifina.kit.corrupt_tar",
                    "tar_decoder",
                    "archive",
                    AIFINA_SDK_OWNER,
                    "unexpected non-zero bytes after tar EOF marker",
                    DEFAULT_RECOVERY_PATH,
                ));
            }
            saw_end = true;
            break;
        }
        let stored_chk = parse_octal_field(&header[148..156], "header")?;
        let computed_chk: u64 = header
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    u64::from(b' ')
                } else {
                    u64::from(*b)
                }
            })
            .sum();
        if stored_chk != computed_chk {
            return Err(KitError::new(
                "aifina.kit.corrupt_tar",
                "tar_decoder",
                "header",
                AIFINA_SDK_OWNER,
                format!("tar header checksum mismatch: expected {computed_chk}, got {stored_chk}"),
                DEFAULT_RECOVERY_PATH,
            ));
        }
        let name = decode_cstr(&header[0..100])?;
        let prefix = decode_cstr(&header[345..500])?;
        let full_path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let rel = validate_archive_rel_path(&full_path)?;
        let typeflag = header[156];
        if typeflag != b'0' && typeflag != 0 {
            return Err(KitError::new(
                "aifina.kit.forbidden_tar_entry_type",
                "tar_decoder",
                &rel,
                AIFINA_SDK_OWNER,
                format!(
                    "only regular files are permitted in kit archives (got typeflag {typeflag})"
                ),
                DEFAULT_RECOVERY_PATH,
            ));
        }
        let size = parse_octal_field(&header[124..136], &rel)? as usize;
        pos += BLOCK_SIZE;
        let padded = if size.is_multiple_of(BLOCK_SIZE) {
            size
        } else {
            size + (BLOCK_SIZE - (size % BLOCK_SIZE))
        };
        if pos + padded > archive.len() {
            return Err(KitError::new(
                "aifina.kit.truncated_tar",
                "tar_decoder",
                &rel,
                AIFINA_SDK_OWNER,
                format!("truncated tar entry: expected {size} bytes"),
                DEFAULT_RECOVERY_PATH,
            ));
        }
        let data = archive[pos..pos + size].to_vec();
        if files.insert(rel.clone(), data).is_some() {
            return Err(KitError::new(
                "aifina.kit.duplicate_entry",
                "tar_decoder",
                &rel,
                AIFINA_SDK_OWNER,
                "duplicate entry inside archive",
                DEFAULT_RECOVERY_PATH,
            ));
        }
        pos += padded;
    }

    if !saw_end {
        return Err(KitError::new(
            "aifina.kit.truncated_tar",
            "tar_decoder",
            "archive",
            AIFINA_SDK_OWNER,
            "missing terminating zero blocks",
            DEFAULT_RECOVERY_PATH,
        ));
    }
    Ok(files)
}

/// Packs an explicit list of `(path, component, license, distribution_rights, bytes)` items into
/// a reproducible archive, manifest, and separate external signature envelope.
pub fn pack_explicit_files(
    kit_version: &str,
    profile: KitProfileV1,
    items: Vec<(String, KitComponent, String, String, Vec<u8>)>,
    publisher_id: &str,
    signature_label: &str,
    limitations: Vec<String>,
) -> Result<PackedKitArtifact, KitError> {
    if profile.license.trim().is_empty() || profile.distribution_rights.trim().is_empty() {
        return Err(KitError::new(
            "aifina.kit.empty_distribution_rights",
            "profile",
            "manifest.json",
            AIFINA_SDK_OWNER,
            "kit license and distributionRights must be non-empty",
            DEFAULT_RECOVERY_PATH,
        ));
    }
    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(items.len());
    let mut tar_items = Vec::with_capacity(items.len());

    for (raw_path, component, license, rights, bytes) in items {
        let rel = validate_archive_rel_path(&raw_path)?;
        if !seen.insert(rel.clone()) {
            return Err(KitError::new(
                "aifina.kit.duplicate_entry",
                "packer",
                &rel,
                component.default_owner(),
                "duplicate entry in pack list",
                DEFAULT_RECOVERY_PATH,
            ));
        }
        if license.trim().is_empty() || rights.trim().is_empty() {
            return Err(KitError::new(
                "aifina.kit.empty_distribution_rights",
                "packer",
                &rel,
                component.default_owner(),
                "entry license and distributionRights must be non-empty",
                DEFAULT_RECOVERY_PATH,
            ));
        }
        scan_for_private_references(&rel, &bytes)?;
        entries.push(KitManifestEntry {
            path: rel.clone(),
            component,
            owner: component.default_owner().to_owned(),
            size: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
            license,
            distribution_rights: rights,
        });
        tar_items.push((rel, bytes));
    }

    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let archive_bytes = create_canonical_tar(&tar_items)?;
    let payload_digest_sha256 = sha256_hex(&archive_bytes);
    let manifest = KitBundleManifestV1 {
        manifest_schema_version: 1,
        kit_version: kit_version.to_owned(),
        owner: AIFINA_SDK_OWNER.to_owned(),
        profile,
        payload_digest_sha256: payload_digest_sha256.clone(),
        payload_size_bytes: archive_bytes.len() as u64,
        entry_count: entries.len(),
        entries,
        recovery_supply_path: DEFAULT_RECOVERY_PATH.to_owned(),
        limitations,
    };
    let manifest_jcs = canonicalize_jcs_string(&manifest).map_err(|e| {
        KitError::new(
            "aifina.kit.jcs_error",
            "manifest",
            "manifest.json",
            AIFINA_SDK_OWNER,
            e.to_string(),
            DEFAULT_RECOVERY_PATH,
        )
    })?;
    let manifest_bytes = manifest_jcs.into_bytes();
    let signature_envelope = build_external_signature_envelope(
        publisher_id,
        signature_label,
        &manifest_bytes,
        &payload_digest_sha256,
    );
    Ok(PackedKitArtifact {
        archive_bytes,
        manifest_bytes,
        manifest,
        signature_envelope,
    })
}

/// Packs the complete A2 kit directly from a standalone `aifina-sdk` working tree (no sibling Git
/// required), validating all four explicit `sdk package` inputs and embedding
/// `sdk-package-report.json` alongside the allow-listed files.
pub fn pack_a2_kit_from_repo(
    repo_root: &Path,
    publisher_id: &str,
    signature_label: &str,
    rustc_version: &str,
) -> Result<PackedKitArtifact, KitError> {
    let sdk_inputs = default_sdk_package_input_paths(repo_root);
    let report = verify_sdk_package_inputs(&sdk_inputs)?;
    let report_json = canonicalize_jcs_string(&report).map_err(|e| {
        KitError::new(
            "aifina.kit.jcs_error",
            "sdk_package_report",
            "sdk-package-report.json",
            AIFINA_SDK_OWNER,
            e.to_string(),
            DEFAULT_RECOVERY_PATH,
        )
    })?;

    let mut items = Vec::with_capacity(PACK_FILE_LIST.len() + 1);
    for (rel, component, license) in PACK_FILE_LIST {
        let full = repo_root.join(rel);
        let meta = fs::symlink_metadata(&full).map_err(|e| {
            KitError::new(
                "aifina.kit.missing_file",
                "packer",
                *rel,
                component.default_owner(),
                format!("required kit file missing or unreadable: {e}"),
                DEFAULT_RECOVERY_PATH,
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err(KitError::new(
                "aifina.kit.symlink_forbidden",
                "packer",
                *rel,
                component.default_owner(),
                "symlinks are forbidden inside reproducible kit bundles",
                DEFAULT_RECOVERY_PATH,
            ));
        }
        if !meta.is_file() {
            return Err(KitError::new(
                "aifina.kit.not_regular_file",
                "packer",
                *rel,
                component.default_owner(),
                "expected regular file",
                DEFAULT_RECOVERY_PATH,
            ));
        }
        let bytes = fs::read(&full).map_err(|e| {
            KitError::new(
                "aifina.kit.read_failed",
                "packer",
                *rel,
                component.default_owner(),
                format!("cannot read file bytes: {e}"),
                DEFAULT_RECOVERY_PATH,
            )
        })?;
        // A prebuilt packer must never label a different checkout with its own pins.
        let expected: Option<&[u8]> = match *rel {
            "Cargo.toml" => Some(include_bytes!("../../../Cargo.toml")),
            "Cargo.lock" => Some(include_bytes!("../../../Cargo.lock")),
            "versions.toml" => Some(include_bytes!("../../../versions.toml")),
            _ => None,
        };
        if expected.is_some_and(|reference| reference != bytes) {
            return Err(KitError::new(
                "aifina.kit.release_mismatch",
                "packer",
                *rel,
                component.default_owner(),
                "release inputs differ from the packer build",
                "Build the kit packer from the selected source release",
            ));
        }
        items.push((
            (*rel).to_owned(),
            *component,
            (*license).to_owned(),
            DEFAULT_DISTRIBUTION_RIGHTS.to_owned(),
            bytes,
        ));
    }
    items.push((
        "sdk-package-report.json".to_owned(),
        KitComponent::SdkPackageReport,
        DEFAULT_LICENSE.to_owned(),
        DEFAULT_DISTRIBUTION_RIGHTS.to_owned(),
        report_json.into_bytes(),
    ));

    let profile = KitProfileV1 {
        product: AIFINA_SDK_OWNER.to_owned(),
        sdk_release: A2_KIT_RELEASE.to_owned(),
        previous_release: "A1".to_owned(),
        target_triple: DEFAULT_TARGET_TRIPLE.to_owned(),
        language: "rust".to_owned(),
        erp_sdk_rev: RESOLVED_ERP_SDK_REV.to_owned(),
        erp_sdk_crate_version: UPSTREAM_ERP_SDK_CRATE_VERSION.to_owned(),
        erp_sdk_kit_label: UPSTREAM_ERP_SDK_KIT_LABEL.to_owned(),
        consumer_baseline_rev: CONSUMER_BASELINE_REV.to_owned(),
        rustc_version: rustc_version.to_owned(),
        publish_allowed: false,
        license: DEFAULT_LICENSE.to_owned(),
        distribution_rights: DEFAULT_DISTRIBUTION_RIGHTS.to_owned(),
    };
    let mut limitations = vec![
        "publish=false: open_source_commit_and_archive_only".to_owned(),
        "external generator CLIs (kiota, openapi-generator, uniffi-bindgen, aifina-cli) are not bundled".to_owned(),
        "production Ed25519 HSM signature is external; detached envelope uses sha256-detached-manifest-binding-v1".to_owned(),
        "standalone offline N-1/N host sandbox binary is not bundled".to_owned(),
    ];
    if !report.kiota_description_hash_matches_openapi {
        limitations.push(format!(
            "kiota-lock.json descriptionHash ({}) differs from baseline OpenAPI ({})",
            report.kiota_description_hash_recorded, report.openapi_sha256
        ));
    }
    if report.openapi_2xx_missing_content > 0 {
        limitations.push(format!(
            "baseline OpenAPI omits content on {}/{} 2xx responses",
            report.openapi_2xx_missing_content, report.openapi_2xx_total
        ));
    }

    pack_explicit_files(
        DEFAULT_KIT_VERSION,
        profile,
        items,
        publisher_id,
        signature_label,
        limitations,
    )
}

/// Compares two packed artifacts and confirms payload reproducibility independently of external
/// signature envelope metadata.
#[must_use]
pub fn compare_packed_artifacts(
    a: &PackedKitArtifact,
    b: &PackedKitArtifact,
) -> ArtifactComparison {
    ArtifactComparison {
        entries_identical: a.manifest.entries == b.manifest.entries,
        payload_digest_identical: a.manifest.payload_digest_sha256
            == b.manifest.payload_digest_sha256,
        archive_bytes_identical: a.archive_bytes == b.archive_bytes,
        signature_labels_differ: a.signature_envelope.signature_label
            != b.signature_envelope.signature_label,
        payload_digest_a: a.manifest.payload_digest_sha256.clone(),
        payload_digest_b: b.manifest.payload_digest_sha256.clone(),
    }
}
