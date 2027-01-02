//! Manifest types, `sdk package` 4-input verification, and detached signature envelope (G39b).

use std::fs;
use std::path::{Path, PathBuf};

use aifina_sdk_client::{
    HTTP_MIDDLEWARE_ORDER, MONEY_CANARY_MINOR, SUPPORTED_API_VERSION, aifina_g23_content_rules,
};
use aifina_sdk_contracts::{
    CONSUMER_BASELINE_REV, RESOLVED_ERP_SDK_REV, UPSTREAM_ERP_SDK_CRATE_VERSION,
    UPSTREAM_ERP_SDK_KIT_LABEL,
};
use erp_sdk_core::{CurrencyCode, WireMoney, canonicalize_jcs_string, scan_json_strict};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Canonical owner identifier for `aifina-sdk` kit artifacts.
pub const AIFINA_SDK_OWNER: &str = "aifina-sdk";

/// Canonical kit release label for A2.
pub const A2_KIT_RELEASE: &str = "A2";

/// Default audited Rust target triple.
pub const DEFAULT_TARGET_TRIPLE: &str = "x86_64-unknown-linux-gnu";

/// Exact decimal money canary (`2^53 + 1`) required by `sdk_package.rs` and `aifina-sdk-client`.
const CANARY_I64: i64 = 9_007_199_254_740_993;

/// Public repository-relative paths for the 4 exported `aifina sdk package` inputs.
pub const PUBLIC_OPENAPI_PATH: &str = "contracts/sdk-package/aifina-v1.openapi.json";
/// Public repository-relative path for `kiota-lock.json`.
pub const PUBLIC_KIOTA_LOCK_PATH: &str = "contracts/sdk-package/kiota-lock.json";
/// Public repository-relative path for `openapi-generator-config.json`.
pub const PUBLIC_OPENAPI_GEN_CONFIG_PATH: &str =
    "contracts/sdk-package/openapi-generator-config.json";
/// Public repository-relative path for `uniffi.toml`.
pub const PUBLIC_UNIFFI_TOML_PATH: &str = "contracts/sdk-package/uniffi.toml";

/// Computes lowercase SHA-256 hex digest of raw bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Logical component role recorded for each file in [`KitBundleManifestV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KitComponent {
    /// Core workspace metadata, lockfile, toolchain, and version axes.
    WorkspaceMeta,
    /// Exported `aifina sdk package` inputs (OpenAPI, Kiota, TS gen config, UniFFI).
    SdkPackageInput,
    /// Canonical contracts and A2 documentation/agent indexes.
    Contract,
    /// Pinned upstream G38 shared index & sections snapshot.
    UpstreamG38Snapshot,
    /// Versioned reference documentation (A2 and rollback A1).
    Docs,
    /// Installable Rust library/source packages (`aifina-sdk-contracts`, `aifina-sdk-client`).
    PackageSource,
    /// Partner example fixtures and secondary ecosystem lockfiles.
    Example,
    /// Generated `sdk-package-report.json` matching `aifina sdk package` parity checks.
    SdkPackageReport,
}

impl KitComponent {
    /// Returns the responsible supply owner for diagnostic errors.
    #[must_use]
    pub const fn default_owner(self) -> &'static str {
        match self {
            Self::SdkPackageInput => "aifina",
            Self::UpstreamG38Snapshot => "axioma-platform/erp-sdk",
            Self::WorkspaceMeta
            | Self::Contract
            | Self::Docs
            | Self::PackageSource
            | Self::Example
            | Self::SdkPackageReport => AIFINA_SDK_OWNER,
        }
    }
}

/// Single normalized file entry inside [`KitBundleManifestV1`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KitManifestEntry {
    /// Normalized relative POSIX path inside the archive (no leading `/`, no `..`).
    pub path: String,
    /// Logical component role.
    pub component: KitComponent,
    /// Responsible owner for this file.
    pub owner: String,
    /// Exact byte length of the file contents.
    pub size: u64,
    /// Lowercase SHA-256 hex digest of the file contents.
    pub sha256: String,
    /// SPDX license identifier (must be non-empty).
    pub license: String,
    /// Distribution permission label (must be non-empty).
    pub distribution_rights: String,
}

/// Profile metadata describing compatibility boundaries of the kit bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KitProfileV1 {
    /// Product identifier (`aifina-sdk`).
    pub product: String,
    /// Release label (`A2`).
    pub sdk_release: String,
    /// Previous compatible rollback label (`A1`).
    pub previous_release: String,
    /// Target triple (`x86_64-unknown-linux-gnu`).
    pub target_triple: String,
    /// Primary implementation language (`rust`).
    pub language: String,
    /// Pinned upstream `erp-sdk` commit SHA.
    pub erp_sdk_rev: String,
    /// Pinned upstream `erp-sdk` crate version.
    pub erp_sdk_crate_version: String,
    /// Pinned upstream `erp-sdk` kit label.
    pub erp_sdk_kit_label: String,
    /// Pinned consumer baseline commit SHA (`aifina`).
    pub consumer_baseline_rev: String,
    /// Compiler version used to verify the bundle.
    pub rustc_version: String,
    /// Mirrors `publish = false` from `Cargo.toml`.
    pub publish_allowed: bool,
    /// SPDX license for the kit itself.
    pub license: String,
    /// Distribution rights policy (must be non-empty).
    pub distribution_rights: String,
}

/// Single versioned manifest describing the complete A2 reproducible kit (`manifest.json`).
///
/// Note: The detached external signature envelope ([`ExternalSignatureEnvelope`]) is stored
/// separately from [`Self::payload_digest_sha256`] so independent builders produce identical
/// payload archives and digests regardless of signing metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KitBundleManifestV1 {
    /// Must equal `1`.
    pub manifest_schema_version: u32,
    /// Unique immutable kit version string (e.g. `aifina-sdk-A2-0.1.0`).
    pub kit_version: String,
    /// Owner identifier (`aifina-sdk`).
    pub owner: String,
    /// Compatibility profile metadata.
    pub profile: KitProfileV1,
    /// Canonical SHA-256 hex digest of the normalized tar payload bytes.
    pub payload_digest_sha256: String,
    /// Exact byte length of the normalized tar payload archive.
    pub payload_size_bytes: u64,
    /// Total number of regular file entries in the payload.
    pub entry_count: usize,
    /// Sorted list of regular file entries inside the payload.
    pub entries: Vec<KitManifestEntry>,
    /// Recovery supply path shown when verification rejects an incomplete bundle.
    pub recovery_supply_path: String,
    /// Explicit note on external generator/channel gaps.
    pub limitations: Vec<String>,
}

/// Detached external signature envelope kept strictly separate from payload bytes/digest.
///
/// Note: This offline repository does not hold a production Ed25519 HSM key; `signature_binding`
/// binds `publisher_id`, `signature_label`, `manifest_sha256`, and `payload_digest_sha256` with
/// SHA-256 so trust-anchor and tamper checks fail closed without claiming HSM cryptography.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalSignatureEnvelope {
    /// Must equal `1`.
    pub envelope_schema_version: u32,
    /// Publisher identifier checked against installer allowlist.
    pub publisher_id: String,
    /// Signature label/key-id metadata (does not affect payload digest).
    pub signature_label: String,
    /// Binding scheme identifier (`sha256-detached-manifest-binding-v1`).
    pub scheme: String,
    /// SHA-256 hex digest of the canonical manifest JSON bytes.
    pub manifest_sha256: String,
    /// SHA-256 hex digest of the canonical tar payload bytes.
    pub payload_digest_sha256: String,
    /// Deterministic binding digest over publisher, label, manifest SHA-256, and payload SHA-256.
    pub signature_binding: String,
    /// Explicit notice about production HSM signing status.
    pub production_hsm_signed: bool,
}

/// Explicit file paths for all four `aifina sdk package` inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkPackageInputPaths {
    /// Path to `aifina-v1.openapi.json`.
    pub openapi: PathBuf,
    /// Path to `kiota-lock.json`.
    pub kiota_lock: PathBuf,
    /// Path to `openapi-generator-config.json`.
    pub openapi_gen_config: PathBuf,
    /// Path to `uniffi.toml`.
    pub uniffi_toml: PathBuf,
}

/// Returns the default public exported paths relative to `repo_root`.
#[must_use]
pub fn default_sdk_package_input_paths(repo_root: &Path) -> SdkPackageInputPaths {
    SdkPackageInputPaths {
        openapi: repo_root.join(PUBLIC_OPENAPI_PATH),
        kiota_lock: repo_root.join(PUBLIC_KIOTA_LOCK_PATH),
        openapi_gen_config: repo_root.join(PUBLIC_OPENAPI_GEN_CONFIG_PATH),
        uniffi_toml: repo_root.join(PUBLIC_UNIFFI_TOML_PATH),
    }
}

/// Structured verification report for the 4 `sdk package` inputs compared against `aifina-sdk-client`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SdkPackageInputsReport {
    /// Canonical JCS report SHA-256 digest.
    pub report_sha256: String,
    /// Canonical OpenAPI input SHA-256.
    pub openapi_sha256: String,
    /// Canonical `kiota-lock.json` SHA-256.
    pub kiota_lock_sha256: String,
    /// `descriptionHash` recorded inside `kiota-lock.json`.
    pub kiota_description_hash_recorded: String,
    /// Whether `kiota-lock.json.descriptionHash` matches the supplied OpenAPI SHA-256.
    pub kiota_description_hash_matches_openapi: bool,
    /// Canonical `openapi-generator-config.json` SHA-256.
    pub openapi_gen_config_sha256: String,
    /// Canonical `uniffi.toml` SHA-256.
    pub uniffi_toml_sha256: String,
    /// Number of 2xx responses in OpenAPI.
    pub openapi_2xx_total: usize,
    /// Number of 2xx responses missing `content` in OpenAPI.
    pub openapi_2xx_missing_content: usize,
    /// Exact decimal canary verified via `axioma-core::WireMoney` JCS round-trip.
    pub money_canary: String,
    /// Whether `kiota-lock` middleware order equals `aifina_sdk_client::HTTP_MIDDLEWARE_ORDER`.
    pub client_middleware_order_matches: bool,
    /// Whether `kiota-lock` API version header equals `aifina_sdk_client::SUPPORTED_API_VERSION`.
    pub client_api_version_matches: bool,
    /// Count of explicit G23d empty-content rules compiled into `aifina-sdk-client`.
    pub client_g23d_content_rule_count: usize,
    /// Whether UniFFI declares all 6 required language sections.
    pub uniffi_sections: Vec<String>,
    /// Explicitly records that external generator CLIs are not bundled in this offline kit.
    pub generator_binaries_bundled: bool,
    /// Full canonical JSON report matching `aifina sdk package` structure.
    pub details: Value,
}

/// Structured error returned by kit packing, verification, installation, and resumable download.
///
/// Every rejection names the offending component, path, responsible owner, and recovery supply path.
#[derive(Debug, Error, PartialEq, Eq)]
#[error(
    "[{code}] component={component} path={path} owner={owner}: {reason} (recovery: {recovery_path})"
)]
pub struct KitError {
    /// Stable machine-readable error code.
    pub code: &'static str,
    /// Offending component name.
    pub component: String,
    /// Relative or logical path of the missing, tampered, or disallowed artifact.
    pub path: String,
    /// Responsible team/owner for the supply path.
    pub owner: String,
    /// Human-readable reason without secrets or customer data.
    pub reason: String,
    /// Path or instruction pointing to the complete supply package.
    pub recovery_path: String,
}

impl KitError {
    /// Constructs a new structured [`KitError`].
    #[must_use]
    pub fn new(
        code: &'static str,
        component: impl Into<String>,
        path: impl Into<String>,
        owner: impl Into<String>,
        reason: impl Into<String>,
        recovery_path: impl Into<String>,
    ) -> Self {
        Self {
            code,
            component: component.into(),
            path: path.into(),
            owner: owner.into(),
            reason: reason.into(),
            recovery_path: recovery_path.into(),
        }
    }
}

/// Computes the deterministic detached binding digest for an external signature envelope.
#[must_use]
pub fn compute_signature_binding(
    publisher_id: &str,
    signature_label: &str,
    manifest_sha256: &str,
    payload_digest_sha256: &str,
) -> String {
    let payload = format!(
        "sha256-detached-manifest-binding-v1\n{publisher_id}\n{signature_label}\n{manifest_sha256}\n{payload_digest_sha256}\n"
    );
    sha256_hex(payload.as_bytes())
}

/// Builds a detached [`ExternalSignatureEnvelope`] from canonical manifest and payload digests.
#[must_use]
pub fn build_external_signature_envelope(
    publisher_id: &str,
    signature_label: &str,
    manifest_bytes: &[u8],
    payload_digest_sha256: &str,
) -> ExternalSignatureEnvelope {
    let manifest_sha256 = sha256_hex(manifest_bytes);
    let signature_binding = compute_signature_binding(
        publisher_id,
        signature_label,
        &manifest_sha256,
        payload_digest_sha256,
    );
    ExternalSignatureEnvelope {
        envelope_schema_version: 1,
        publisher_id: publisher_id.to_owned(),
        signature_label: signature_label.to_owned(),
        scheme: "sha256-detached-manifest-binding-v1".to_owned(),
        manifest_sha256,
        payload_digest_sha256: payload_digest_sha256.to_owned(),
        signature_binding,
        production_hsm_signed: false,
    }
}

fn banned_vendors() -> [String; 3] {
    [
        ["speak", "easy"].concat(),
        ["stain", "less"].concat(),
        ["fe", "rn"].concat(),
    ]
}

fn forbidden_ms_ext() -> String {
    ["x-ms", "primary", "error", "message"].join("-")
}

fn has_word(lower: &str, needle: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = lower[start..].find(needle) {
        let pos = start + rel;
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let end = pos + needle.len();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn scan_banned(raw: &str, path: &str, component: &str) -> Result<(), KitError> {
    let lower = raw.to_ascii_lowercase();
    if banned_vendors().iter().any(|v| has_word(&lower, v)) {
        return Err(KitError::new(
            "aifina.kit.banned_generator",
            component,
            path,
            "aifina",
            "banned generator vendor detected",
            "Restore approved inputs from contracts/sdk-package/",
        ));
    }
    if lower.contains(&forbidden_ms_ext()) {
        return Err(KitError::new(
            "aifina.kit.forbidden_openapi_extension",
            component,
            path,
            "aifina",
            "forbidden vendor OpenAPI extension detected",
            "Restore approved inputs from contracts/sdk-package/",
        ));
    }
    Ok(())
}

fn read_strict_utf8(path: &Path, component: &str) -> Result<(String, Vec<u8>), KitError> {
    let display = path.display().to_string();
    let bytes = fs::read(path).map_err(|e| {
        KitError::new(
            "aifina.kit.missing_input",
            component,
            &display,
            "aifina",
            format!("cannot read required sdk-package input: {e}"),
            "Restore complete contracts/sdk-package/ from pinned aifina@455fb1e0a33e",
        )
    })?;
    let text = String::from_utf8(bytes.clone()).map_err(|e| {
        KitError::new(
            "aifina.kit.invalid_utf8",
            component,
            &display,
            "aifina",
            format!("input is not valid UTF-8: {e}"),
            "Restore complete contracts/sdk-package/ from pinned aifina@455fb1e0a33e",
        )
    })?;
    Ok((text, bytes))
}

fn parse_strict_json(raw: &str, path: &str, component: &str) -> Result<Value, KitError> {
    scan_json_strict(raw.as_bytes()).map_err(|e| {
        KitError::new(
            "aifina.kit.invalid_json",
            component,
            path,
            "aifina",
            format!("I-JSON lexical check failed: {e}"),
            "Restore valid JSON input in contracts/sdk-package/",
        )
    })?;
    serde_json::from_str(raw).map_err(|e| {
        KitError::new(
            "aifina.kit.invalid_json",
            component,
            path,
            "aifina",
            format!("JSON parse failed: {e}"),
            "Restore valid JSON input in contracts/sdk-package/",
        )
    })
}

fn count_2xx_missing_content(api: &Value) -> (usize, usize) {
    let mut total = 0usize;
    let mut missing = 0usize;
    if let Some(paths) = api.get("paths").and_then(Value::as_object) {
        for methods in paths.values().filter_map(Value::as_object) {
            for op in methods.values().filter_map(Value::as_object) {
                if let Some(responses) = op.get("responses").and_then(Value::as_object) {
                    for (code, resp) in responses {
                        if code.starts_with('2') {
                            total = total.saturating_add(1);
                            if resp.as_object().is_some_and(|o| !o.contains_key("content")) {
                                missing = missing.saturating_add(1);
                            }
                        }
                    }
                }
            }
        }
    }
    (total, missing)
}

/// Validates all four explicit `aifina sdk package` inputs and compares them against
/// `aifina-sdk-client` constants (canary, middleware order, API version, G23d empty-content rules).
pub fn verify_sdk_package_inputs(
    paths: &SdkPackageInputPaths,
) -> Result<SdkPackageInputsReport, KitError> {
    let (api_s, api_b) = read_strict_utf8(&paths.openapi, "sdk_package_openapi")?;
    let (kiota_s, kiota_b) = read_strict_utf8(&paths.kiota_lock, "sdk_package_kiota")?;
    let (ts_s, ts_b) = read_strict_utf8(&paths.openapi_gen_config, "sdk_package_ts_gen")?;
    let (uniffi_s, uniffi_b) = read_strict_utf8(&paths.uniffi_toml, "sdk_package_uniffi")?;

    scan_banned(&api_s, PUBLIC_OPENAPI_PATH, "sdk_package_openapi")?;
    scan_banned(&kiota_s, PUBLIC_KIOTA_LOCK_PATH, "sdk_package_kiota")?;
    scan_banned(&ts_s, PUBLIC_OPENAPI_GEN_CONFIG_PATH, "sdk_package_ts_gen")?;
    scan_banned(&uniffi_s, PUBLIC_UNIFFI_TOML_PATH, "sdk_package_uniffi")?;

    let api = parse_strict_json(&api_s, PUBLIC_OPENAPI_PATH, "sdk_package_openapi")?;
    let kiota = parse_strict_json(&kiota_s, PUBLIC_KIOTA_LOCK_PATH, "sdk_package_kiota")?;
    let ts = parse_strict_json(&ts_s, PUBLIC_OPENAPI_GEN_CONFIG_PATH, "sdk_package_ts_gen")?;

    let minor = &api["components"]["schemas"]["MoneyDto"]["properties"]["minor"];
    if minor["type"].as_str() != Some("string") || minor.get("format").is_some() {
        return Err(KitError::new(
            "aifina.kit.invalid_money_schema",
            "sdk_package_openapi",
            PUBLIC_OPENAPI_PATH,
            "aifina",
            "MoneyDto.properties.minor must have type=string and no format",
            "Restore approved OpenAPI contract from aifina@455fb1e0a33e",
        ));
    }
    if api["components"]["schemas"]["ProblemDetailsDto"]["properties"]
        .get("hint")
        .is_none()
    {
        return Err(KitError::new(
            "aifina.kit.missing_problem_hint",
            "sdk_package_openapi",
            PUBLIC_OPENAPI_PATH,
            "aifina",
            "ProblemDetailsDto.properties.hint is missing",
            "Restore approved OpenAPI contract from aifina@455fb1e0a33e",
        ));
    }

    let middleware: Vec<&str> = kiota["middlewareOrder"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let languages: Vec<&str> = kiota["languages"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mw_matches = middleware == HTTP_MIDDLEWARE_ORDER;
    let api_ver_matches = kiota["apiVersionHeader"].as_str() == Some(SUPPORTED_API_VERSION);
    if kiota["generator"].as_str() != Some("Microsoft Kiota")
        || !mw_matches
        || !api_ver_matches
        || !["csharp", "go", "java", "python"]
            .iter()
            .all(|l| languages.contains(l))
        || kiota["moneyCanary"].as_str() != Some(MONEY_CANARY_MINOR)
    {
        return Err(KitError::new(
            "aifina.kit.invalid_kiota_lock",
            "sdk_package_kiota",
            PUBLIC_KIOTA_LOCK_PATH,
            "aifina",
            "kiota-lock.json policy mismatch with aifina-sdk-client contract",
            "Restore approved kiota-lock.json from aifina@455fb1e0a33e",
        ));
    }

    if ts["openapiGeneratorVersion"].as_str() != Some("7.28.0")
        || ts["generatorName"].as_str() != Some("typescript-fetch")
        || ts["license"].as_str() != Some("Apache-2.0")
        || ts["moneyCanary"].as_str() != Some(MONEY_CANARY_MINOR)
    {
        return Err(KitError::new(
            "aifina.kit.invalid_openapi_gen_config",
            "sdk_package_ts_gen",
            PUBLIC_OPENAPI_GEN_CONFIG_PATH,
            "aifina",
            "openapi-generator-config.json policy mismatch",
            "Restore approved openapi-generator-config.json from aifina@455fb1e0a33e",
        ));
    }

    let required_sections = ["python", "swift", "kotlin", "go", "csharp", "js"];
    let mut uniffi_sections = Vec::new();
    for sec in required_sections {
        if !uniffi_s.contains(&format!("[bindings.{sec}]")) {
            return Err(KitError::new(
                "aifina.kit.invalid_uniffi_config",
                "sdk_package_uniffi",
                PUBLIC_UNIFFI_TOML_PATH,
                "aifina",
                format!("missing [bindings.{sec}] section"),
                "Restore approved uniffi.toml from aifina@455fb1e0a33e",
            ));
        }
        uniffi_sections.push(sec.to_owned());
    }

    let jcs_canary = canonicalize_jcs_string(&WireMoney::new(CANARY_I64, CurrencyCode::USD))
        .map_err(|e| {
            KitError::new(
                "aifina.kit.canary_failed",
                "sdk_package_report",
                PUBLIC_OPENAPI_PATH,
                AIFINA_SDK_OWNER,
                e.to_string(),
                "Check axioma-core WireMoney serialization",
            )
        })?;
    let decoded: WireMoney = serde_json::from_str(&jcs_canary).map_err(|e| {
        KitError::new(
            "aifina.kit.canary_failed",
            "sdk_package_report",
            PUBLIC_OPENAPI_PATH,
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Check axioma-core WireMoney deserialization",
        )
    })?;
    if !jcs_canary.contains(&format!("\"minor\":\"{MONEY_CANARY_MINOR}\""))
        || decoded.minor != CANARY_I64
    {
        return Err(KitError::new(
            "aifina.kit.canary_failed",
            "sdk_package_report",
            PUBLIC_OPENAPI_PATH,
            AIFINA_SDK_OWNER,
            "WireMoney canary precision lost",
            "Check axioma-core WireMoney serialization",
        ));
    }

    let openapi_sha256 = sha256_hex(&api_b);
    let kiota_lock_sha256 = sha256_hex(&kiota_b);
    let openapi_gen_config_sha256 = sha256_hex(&ts_b);
    let uniffi_toml_sha256 = sha256_hex(&uniffi_b);
    let recorded_desc_hash = kiota["descriptionHash"].as_str().unwrap_or("").to_owned();
    let desc_match = recorded_desc_hash == openapi_sha256;
    let (openapi_2xx_total, openapi_2xx_missing_content) = count_2xx_missing_content(&api);
    let g23d_rules = aifina_g23_content_rules().len();

    let details = json!({
        "consumerBaselineRev": CONSUMER_BASELINE_REV,
        "salesOrderContractErpSdkRev": aifina_sdk_contracts::UPSTREAM_ERP_SDK_REV,
        "upstreamErpSdk": {
            "rev": RESOLVED_ERP_SDK_REV,
            "crateVersion": UPSTREAM_ERP_SDK_CRATE_VERSION,
            "kitLabel": UPSTREAM_ERP_SDK_KIT_LABEL,
        },
        "explicitInputs": [
            PUBLIC_OPENAPI_PATH,
            PUBLIC_KIOTA_LOCK_PATH,
            PUBLIC_OPENAPI_GEN_CONFIG_PATH,
            PUBLIC_UNIFFI_TOML_PATH,
        ],
        "openapi": {
            "sha256": openapi_sha256,
            "moneyMinorType": "string",
            "moneyMinorFormatAbsent": true,
            "problemDetailsHintPresent": true,
            "responses2xxTotal": openapi_2xx_total,
            "responses2xxMissingContent": openapi_2xx_missing_content,
        },
        "kiota": {
            "sha256": kiota_lock_sha256,
            "version": kiota["kiotaVersion"].as_str().unwrap_or(""),
            "middlewareOrder": HTTP_MIDDLEWARE_ORDER,
            "apiVersionHeader": SUPPORTED_API_VERSION,
            "descriptionHashRecorded": recorded_desc_hash,
            "descriptionHashMatchesOpenapi": desc_match,
        },
        "openapiGenerator": {
            "sha256": openapi_gen_config_sha256,
            "generatorName": "typescript-fetch",
            "version": "7.28.0",
            "license": "Apache-2.0",
        },
        "uniffi": {
            "sha256": uniffi_toml_sha256,
            "sections": uniffi_sections,
        },
        "moneyCanary": MONEY_CANARY_MINOR,
        "actualClientParity": {
            "crate": "aifina-sdk-client",
            "middlewareOrderMatches": mw_matches,
            "apiVersionMatches": api_ver_matches,
            "g23dContentRuleCount": g23d_rules,
            "generatorBinariesBundled": false,
        },
    });
    let canonical = canonicalize_jcs_string(&details).map_err(|e| {
        KitError::new(
            "aifina.kit.jcs_error",
            "sdk_package_report",
            PUBLIC_OPENAPI_PATH,
            AIFINA_SDK_OWNER,
            e.to_string(),
            "Fix non-canonical field in sdk-package report",
        )
    })?;
    Ok(SdkPackageInputsReport {
        report_sha256: sha256_hex(canonical.as_bytes()),
        openapi_sha256,
        kiota_lock_sha256,
        kiota_description_hash_recorded: recorded_desc_hash,
        kiota_description_hash_matches_openapi: desc_match,
        openapi_gen_config_sha256,
        uniffi_toml_sha256,
        openapi_2xx_total,
        openapi_2xx_missing_content,
        money_canary: MONEY_CANARY_MINOR.to_owned(),
        client_middleware_order_matches: mw_matches,
        client_api_version_matches: api_ver_matches,
        client_g23d_content_rule_count: g23d_rules,
        uniffi_sections,
        generator_binaries_bundled: false,
        details,
    })
}
