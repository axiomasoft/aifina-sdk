//! Versioned documentation index and verified source fragment extraction for `aifina-sdk` (G36a).
//!
//! Aligns with `erp-sdk`'s `shared-index-v1.json` (G35a) and keeps code fragments, schema links,
//! workflow transitions ("Заказ → добавить поле"), and known placement limitations pinned inside a
//! single release. On version drift, `main`-branch pollution, or broken schema links, publication
//! fails closed and retains the previous agreed snapshot with a link to a compatible example.

use std::collections::{BTreeMap, BTreeSet};

use erp_sdk_core::jcs_sha256_hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Canonical compatible example URI for A2 RU `ent.order.save`.
pub const COMPATIBLE_A2_RU_ORDER_URI: &str = "docs://aifina/A2/ru/ent.order.save/v1.1.0";

/// Known command key that must never receive an invented HTTP binding.
pub const ENT_ORDER_SAVE_COMMAND: &str = "ent.order.save";

/// Required ability for `ent.order.save` (`configs/enterprise/src/lib.rs:64-73`).
pub const ENT_ORDER_SAVE_ABILITY: &str = "doc.primary.draft";

/// Lower-case mutable ref tokens forbidden in versioned documentation snapshots.
const FORBIDDEN_MUTABLE_REFS: [&str; 4] = ["latest", "main", "master", "head"];

/// Computes lower-case SHA-256 hex digest for raw bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Verified upstream `erp-sdk` reference pinned by a documentation snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsUpstreamErpSdkRef {
    /// Upstream repository URL.
    pub repository: String,
    /// Full pinned `erp-sdk` commit SHA (`E`).
    pub rev: String,
    /// Crate version paired with `rev`.
    pub crate_version: String,
    /// Kit label paired with `rev`.
    pub kit_label: String,
    /// `erp-sdk` revision containing `contracts/shared-index-v1.json` (G35a).
    pub shared_index_rev: String,
    /// SHA-256 of `contracts/shared-index-v1.json` at `shared_index_rev`.
    pub shared_index_sha256: String,
}

/// Pinned consumer (`aifina`) baseline references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsConsumerBaselineRef {
    /// Consumer repository URL.
    pub repository: String,
    /// Full pinned A2 baseline commit SHA (`455fb1e0a33e...`).
    pub rev: String,
    /// Full previous A1 baseline commit SHA (`b0fef2880506...`).
    pub previous_rev: String,
    /// Separate revision where G16/G29 enhancements were verified (never substituted into A2).
    pub reference_enhancements_rev: String,
}

/// Verified line range inside an archived source file with both full-file and fragment SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifiedSourceFragment {
    /// Stable source identifier inside the snapshot.
    pub id: String,
    /// Full archive Git commit SHA.
    pub git_rev: String,
    /// Repository-relative path inside the archived product repo.
    pub path: String,
    /// 1-based inclusive start line.
    pub line_start: usize,
    /// 1-based inclusive end line.
    pub line_end: usize,
    /// Total number of lines in the full source file.
    pub total_lines: usize,
    /// SHA-256 hex digest of the full file bytes.
    pub full_file_sha256: String,
    /// SHA-256 hex digest of the extracted line-range slice bytes.
    pub fragment_sha256: String,
}

/// Sample П v4 metadata linked from "Заказ → добавить поле" (Z323).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SamplePMetadata {
    /// Sample identifier.
    pub id: String,
    /// Initial failing label tested in Z323.
    pub original_label: String,
    /// Fixed label after slot placement correction.
    pub fixed_label: String,
    /// Sample value reread in isolated sandbox.
    pub sample_value: String,
    /// Isolation scope (`isolated_sandbox_only`).
    pub storage_scope: String,
    /// Separate verification key for package P installation.
    pub separate_from_package_p: String,
    /// Separate `aifina` commit SHA where G29a/G29b verified Z323.
    pub verified_at_aifina_rev: String,
}

/// CLI profile metadata and A2 limitation note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CliProfileMetadata {
    /// CLI binary name (`aifina-cli`).
    pub binary: String,
    /// Relevant developer CLI commands.
    pub commands: Vec<String>,
    /// Explicit A2 limitation description for `aifina_inspect_sdk`.
    pub inspect_limitation_a2: String,
}

/// Conditional pointers to accepted HTTP/Flutter/Vue examples.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConditionalExamplesRef {
    /// Accepted HTTP client crate path (G23).
    pub http_client_g23: String,
    /// Accepted Flutter grid example path (G24).
    pub flutter_window_g24: String,
    /// Accepted Vue grid example path (G25).
    pub vue_window_g25: String,
}

/// Navigation contract for the "Заказ → добавить поле" developer guide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrderAddFieldWorkflow {
    /// Display title.
    pub title: String,
    /// Target document entity key.
    pub target_entity: String,
    /// Command key (`ent.order.save`).
    pub command_key: String,
    /// Required host ability (`doc.primary.draft`).
    pub required_ability: String,
    /// Role key declared in `enterprise-config.v2.yaml`.
    pub role_key: String,
    /// Persona binding for the role.
    pub persona_binding: String,
    /// Confirmed host placement slots.
    pub confirmed_slots: Vec<String>,
    /// Fallback slot for optional/compact placement.
    pub fallback_slot: String,
    /// Slots permanently banned for 3rd-party extensions.
    pub forbidden_third_party_slots: Vec<String>,
    /// Sample П v4 linkage (Z323).
    pub sample_p: SamplePMetadata,
    /// CLI profile linkage and A2 limitations.
    pub cli_profile: CliProfileMetadata,
    /// Explicit list of known placement and publication limitations.
    pub placement_limitations: Vec<String>,
    /// Conditional HTTP/Flutter/Vue example links.
    pub conditional_examples: ConditionalExamplesRef,
}

/// Versioned article reference inside a docs index entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsArticleLink {
    /// Canonical immutable URI (`docs://aifina/A2/ru/ent.order.save/v1.1.0`).
    pub canonical_uri: String,
    /// Repo-relative markdown path.
    pub path: String,
    /// SHA-256 hex digest of the markdown file bytes.
    pub content_sha256: String,
}

/// Schema reference pinned inside a docs index entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsSchemaLink {
    /// Repo-relative schema path.
    pub path: String,
    /// Expected SHA-256 hex digest of the schema file.
    pub sha256: String,
}

/// Source example reference pinned inside a docs index entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsExampleLink {
    /// Full archive Git SHA.
    pub git_rev: String,
    /// Repo-relative source path in the archived product repo.
    pub path: String,
    /// 1-based inclusive start line.
    pub line_start: usize,
    /// 1-based inclusive end line.
    pub line_end: usize,
    /// SHA-256 hex digest of the full file.
    pub full_file_sha256: String,
    /// SHA-256 hex digest of the extracted slice.
    pub fragment_sha256: String,
}

/// Single versioned documentation index entry aligned with G35a `uniquenessScope`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsIndexEntry {
    /// Stable entry ID.
    pub entry_id: String,
    /// Stable operation key (`ent.order.save`).
    pub operation_key: String,
    /// Owning kit (`aifina-sdk`).
    pub owner: String,
    /// Product key (`aifina`).
    pub product: String,
    /// Installed SDK release (`A1`, `A2`).
    pub sdk_release: String,
    /// Target host profile identifier.
    pub host_profile: String,
    /// Documentation language (`ru`, `en`).
    pub language: String,
    /// Access scope (`partner_sandbox`).
    pub access_scope: String,
    /// Article revision (`1.0.0`, `1.1.0`).
    pub article_version: String,
    /// Local search keywords (e.g., `"Куратор"`, `"ent.order.save"`).
    pub keywords: Vec<String>,
    /// Article file pointer and content digest.
    pub article: DocsArticleLink,
    /// Bound schema pointer and digest.
    pub schema_ref: DocsSchemaLink,
    /// Verified archive source excerpt reference.
    pub example_ref: DocsExampleLink,
    /// Optional HTTP binding (`None` for command keys like `ent.order.save`).
    pub http_binding: Option<String>,
    /// Explicit explanation when `http_binding` is `None`.
    pub http_na_reason: Option<String>,
    /// Required host ability for the documented command.
    pub required_ability: String,
    /// Support status (`deprecated`, `experiment`, etc.).
    pub support_state: String,
    /// Optional replacement entry ID (never auto-followed).
    pub replacement: Option<String>,
    /// Immutable source Git URI.
    pub source_ref: String,
    /// Full pinned `erp-sdk` commit SHA for this entry.
    pub erp_sdk_rev: String,
    /// Full pinned consumer (`aifina`) commit SHA for this entry.
    pub consumer_rev: String,
}

/// Complete `aifina-sdk` documentation index snapshot (`contracts/aifina-a2-docs-index-v1.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsIndexSnapshot {
    /// Index schema version (`1`).
    pub index_schema_version: u32,
    /// Snapshot identifier.
    pub snapshot_id: String,
    /// Index owner (`aifina-sdk`).
    pub owner: String,
    /// Product key (`aifina`).
    pub product: String,
    /// Active SDK release (`A2`).
    pub sdk_release: String,
    /// Previous release kept for rollback (`A1`).
    pub previous_release: String,
    /// Whether registry publication is allowed (`false`).
    pub publish_allowed: bool,
    /// Open-source distribution policy label.
    pub registry_decision: String,
    /// Upstream `erp-sdk` reference.
    pub upstream_erp_sdk: DocsUpstreamErpSdkRef,
    /// Consumer (`aifina`) baseline references.
    pub consumer_baseline: DocsConsumerBaselineRef,
    /// Supported documentation languages.
    pub supported_doc_languages: Vec<String>,
    /// 7-tuple uniqueness keys matching G35a.
    pub uniqueness_scope: Vec<String>,
    /// Forbidden mutable Git ref tokens.
    pub forbidden_mutable_refs: Vec<String>,
    /// Compatible fallback URI surfaced on failure.
    pub compatible_fallback_uri: String,
    /// Verified archive source fragments.
    pub verified_sources: Vec<VerifiedSourceFragment>,
    /// Structured "Заказ → добавить поле" workflow linkage.
    pub order_add_field_workflow: OrderAddFieldWorkflow,
    /// Indexed documentation entries.
    pub entries: Vec<DocsIndexEntry>,
}

/// Validation and extraction error for G36a docs index operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DocsIndexError {
    /// Line bounds are invalid for the archive file.
    #[error("invalid line range {line_start}..={line_end} for {total_lines} lines")]
    InvalidLineRange {
        /// Requested 1-based start line.
        line_start: usize,
        /// Requested 1-based end line.
        line_end: usize,
        /// Total lines in the source file.
        total_lines: usize,
    },
    /// Full archive file digest mismatch.
    #[error("archive file digest mismatch: expected {expected}, actual {actual}")]
    ArchiveDigestMismatch {
        /// Expected SHA-256 hex digest.
        expected: String,
        /// Computed SHA-256 hex digest.
        actual: String,
    },
    /// Extracted fragment slice digest mismatch.
    #[error("fragment digest mismatch: expected {expected}, actual {actual}")]
    FragmentDigestMismatch {
        /// Expected SHA-256 hex digest.
        expected: String,
        /// Computed SHA-256 hex digest.
        actual: String,
    },
    /// Mutable ref (`latest`, `main`, `master`, `head`) found in a versioned entry.
    #[error("mutable ref '{value}' forbidden in {field}; compatible example: {compatible_example}")]
    MainBranchDriftForbidden {
        /// Field containing the forbidden mutable ref.
        field: &'static str,
        /// Offending value.
        value: String,
        /// Verified compatible example URI.
        compatible_example: String,
    },
    /// Same-named operation comes from a different release or commit SHA than the active snapshot.
    #[error(
        "same-named example '{operation_key}' version mismatch on {axis}: expected {expected}, actual {actual}; compatible example: {compatible_example}"
    )]
    SameNameVersionMismatch {
        /// Colliding operation key.
        operation_key: String,
        /// Mismatched axis name.
        axis: &'static str,
        /// Expected snapshot value.
        expected: String,
        /// Actual candidate value.
        actual: String,
        /// Verified compatible example URI.
        compatible_example: String,
    },
    /// Schema link digest or target path is broken.
    #[error(
        "broken schema link '{path}': expected sha256 {expected}, actual {actual}; compatible example: {compatible_example}"
    )]
    BrokenSchemaLink {
        /// Schema path.
        path: String,
        /// Expected schema SHA-256.
        expected: String,
        /// Actual schema SHA-256.
        actual: String,
        /// Verified compatible example URI.
        compatible_example: String,
    },
    /// Article markdown digest does not match the indexed digest.
    #[error(
        "article digest mismatch for '{path}': expected {expected}, actual {actual}; compatible example: {compatible_example}"
    )]
    ArticleDigestMismatch {
        /// Article path.
        path: String,
        /// Expected article SHA-256.
        expected: String,
        /// Actual article SHA-256.
        actual: String,
        /// Verified compatible example URI.
        compatible_example: String,
    },
    /// Command key `ent.order.save` illegally received an invented HTTP binding.
    #[error(
        "command '{operation_key}' must not declare an HTTP binding; compatible example: {compatible_example}"
    )]
    InventedHttpBinding {
        /// Operation key.
        operation_key: String,
        /// Verified compatible example URI.
        compatible_example: String,
    },
    /// Duplicate 7-tuple entry key inside the same snapshot.
    #[error("ambiguous duplicate docs entry key: {key}; compatible example: {compatible_example}")]
    AmbiguousEntry {
        /// Colliding uniqueness tuple.
        key: String,
        /// Verified compatible example URI.
        compatible_example: String,
    },
    /// Unsupported publication flag (`publishAllowed = true`).
    #[error("publishAllowed=true is forbidden while registry decision is open")]
    PublishForbidden,
    /// JSON or JCS canonicalization failure.
    #[error("serialization error: {0}")]
    Serialization(String),
}

impl DocsIndexError {
    /// Returns the compatible fallback URI carried by entry/snapshot rejections, when applicable.
    #[must_use]
    pub fn compatible_example(&self) -> Option<&str> {
        match self {
            Self::MainBranchDriftForbidden {
                compatible_example, ..
            }
            | Self::SameNameVersionMismatch {
                compatible_example, ..
            }
            | Self::BrokenSchemaLink {
                compatible_example, ..
            }
            | Self::ArticleDigestMismatch {
                compatible_example, ..
            }
            | Self::InventedHttpBinding {
                compatible_example, ..
            }
            | Self::AmbiguousEntry {
                compatible_example, ..
            } => Some(compatible_example.as_str()),
            Self::InvalidLineRange { .. }
            | Self::ArchiveDigestMismatch { .. }
            | Self::FragmentDigestMismatch { .. }
            | Self::PublishForbidden
            | Self::Serialization(_) => None,
        }
    }
}

/// Result returned when stable publication of a candidate snapshot is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsIndexPublishRejection {
    /// First failing validation error.
    pub error: DocsIndexError,
    /// Verified compatible example URI for developer recovery.
    pub compatible_example_uri: String,
    /// Unchanged previously agreed active snapshot retained after rollback.
    pub retained_snapshot: DocsIndexSnapshot,
}

/// Extracts a 1-based inclusive line range from `source` after verifying both full-file and slice
/// SHA-256 digests.
pub fn extract_verified_snippet(
    source: &str,
    line_start: usize,
    line_end: usize,
    expected_full_sha256: &str,
    expected_fragment_sha256: &str,
) -> Result<String, DocsIndexError> {
    let actual_full = sha256_hex(source.as_bytes());
    if actual_full != expected_full_sha256 {
        return Err(DocsIndexError::ArchiveDigestMismatch {
            expected: expected_full_sha256.to_owned(),
            actual: actual_full,
        });
    }
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    if line_start == 0 || line_end < line_start || line_end > lines.len() {
        return Err(DocsIndexError::InvalidLineRange {
            line_start,
            line_end,
            total_lines: lines.len(),
        });
    }
    let snippet: String = lines[line_start - 1..line_end].concat();
    let actual_fragment = sha256_hex(snippet.as_bytes());
    if actual_fragment != expected_fragment_sha256 {
        return Err(DocsIndexError::FragmentDigestMismatch {
            expected: expected_fragment_sha256.to_owned(),
            actual: actual_fragment,
        });
    }
    Ok(snippet)
}

fn has_mutable_ref(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    FORBIDDEN_MUTABLE_REFS.iter().any(|tok| {
        lower == *tok
            || lower.contains(&format!("/{tok}/"))
            || lower.contains(&format!("rev={tok}"))
            || lower.ends_with(&format!("/{tok}"))
    })
}

fn uniqueness_key(entry: &DocsIndexEntry) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}",
        entry.product,
        entry.sdk_release,
        entry.host_profile,
        entry.language,
        entry.access_scope,
        entry.operation_key,
        entry.article_version
    )
}

/// Computes the deterministic RFC 8785 JCS SHA-256 digest of a [`DocsIndexSnapshot`].
pub fn canonical_docs_snapshot_sha256(
    snapshot: &DocsIndexSnapshot,
) -> Result<String, DocsIndexError> {
    let value = serde_json::to_value(snapshot)
        .map_err(|err| DocsIndexError::Serialization(err.to_string()))?;
    jcs_sha256_hex(&value).map_err(|err| DocsIndexError::Serialization(err.to_string()))
}

/// Validates a single [`DocsIndexEntry`] inside `snapshot` against expected schema and article
/// digests, forbidding mutable refs, version drift, invented HTTP routes, and broken schema links.
pub fn validate_docs_index_entry(
    entry: &DocsIndexEntry,
    snapshot: &DocsIndexSnapshot,
    expected_schema_sha256: &str,
    expected_article_sha256: &str,
) -> Result<(), DocsIndexError> {
    let compat = snapshot.compatible_fallback_uri.clone();
    for (field, value) in [
        ("sourceRef", entry.source_ref.as_str()),
        ("exampleRef.gitRev", entry.example_ref.git_rev.as_str()),
        ("consumerRev", entry.consumer_rev.as_str()),
        ("erpSdkRev", entry.erp_sdk_rev.as_str()),
        ("article.canonicalUri", entry.article.canonical_uri.as_str()),
        ("sdkRelease", entry.sdk_release.as_str()),
    ] {
        if has_mutable_ref(value) {
            return Err(DocsIndexError::MainBranchDriftForbidden {
                field,
                value: value.to_owned(),
                compatible_example: compat,
            });
        }
    }

    if entry.operation_key == ENT_ORDER_SAVE_COMMAND && entry.http_binding.is_some() {
        return Err(DocsIndexError::InventedHttpBinding {
            operation_key: entry.operation_key.clone(),
            compatible_example: compat,
        });
    }

    if entry.schema_ref.sha256 != expected_schema_sha256 {
        return Err(DocsIndexError::BrokenSchemaLink {
            path: entry.schema_ref.path.clone(),
            expected: expected_schema_sha256.to_owned(),
            actual: entry.schema_ref.sha256.clone(),
            compatible_example: compat,
        });
    }

    if entry.article.content_sha256 != expected_article_sha256 {
        return Err(DocsIndexError::ArticleDigestMismatch {
            path: entry.article.path.clone(),
            expected: expected_article_sha256.to_owned(),
            actual: entry.article.content_sha256.clone(),
            compatible_example: compat,
        });
    }

    // Active-release entries must match the snapshot's pinned consumer & ERP SDK commits.
    if entry.sdk_release == snapshot.sdk_release {
        if entry.consumer_rev != snapshot.consumer_baseline.rev {
            return Err(DocsIndexError::SameNameVersionMismatch {
                operation_key: entry.operation_key.clone(),
                axis: "consumerRev",
                expected: snapshot.consumer_baseline.rev.clone(),
                actual: entry.consumer_rev.clone(),
                compatible_example: compat,
            });
        }
        if entry.example_ref.git_rev != snapshot.consumer_baseline.rev {
            return Err(DocsIndexError::SameNameVersionMismatch {
                operation_key: entry.operation_key.clone(),
                axis: "exampleRef.gitRev",
                expected: snapshot.consumer_baseline.rev.clone(),
                actual: entry.example_ref.git_rev.clone(),
                compatible_example: compat,
            });
        }
        if entry.erp_sdk_rev != snapshot.upstream_erp_sdk.rev {
            return Err(DocsIndexError::SameNameVersionMismatch {
                operation_key: entry.operation_key.clone(),
                axis: "erpSdkRev",
                expected: snapshot.upstream_erp_sdk.rev.clone(),
                actual: entry.erp_sdk_rev.clone(),
                compatible_example: compat,
            });
        }
    } else if entry.sdk_release != snapshot.previous_release {
        return Err(DocsIndexError::SameNameVersionMismatch {
            operation_key: entry.operation_key.clone(),
            axis: "sdkRelease",
            expected: snapshot.sdk_release.clone(),
            actual: entry.sdk_release.clone(),
            compatible_example: compat,
        });
    }

    Ok(())
}

/// Validates and atomically promotes `candidate` over `active`.
///
/// On any failure (same-name release mismatch, `main` drift, broken schema link, article digest
/// mismatch, duplicate 7-tuple key, or `publishAllowed=true`), returns the unchanged `active`
/// snapshot alongside the failure reason and compatible example URI.
pub fn publish_docs_candidate(
    active: &DocsIndexSnapshot,
    candidate: &DocsIndexSnapshot,
    expected_schema_sha256: &str,
    article_digests: &BTreeMap<String, String>,
) -> Result<DocsIndexSnapshot, Box<DocsIndexPublishRejection>> {
    let reject = |error: DocsIndexError| {
        Box::new(DocsIndexPublishRejection {
            compatible_example_uri: active.compatible_fallback_uri.clone(),
            error,
            retained_snapshot: active.clone(),
        })
    };

    if candidate.publish_allowed {
        return Err(reject(DocsIndexError::PublishForbidden));
    }
    if candidate.sdk_release != active.sdk_release {
        return Err(reject(DocsIndexError::SameNameVersionMismatch {
            operation_key: ENT_ORDER_SAVE_COMMAND.to_owned(),
            axis: "sdkRelease",
            expected: active.sdk_release.clone(),
            actual: candidate.sdk_release.clone(),
            compatible_example: active.compatible_fallback_uri.clone(),
        }));
    }
    if candidate.consumer_baseline.rev != active.consumer_baseline.rev {
        return Err(reject(DocsIndexError::SameNameVersionMismatch {
            operation_key: ENT_ORDER_SAVE_COMMAND.to_owned(),
            axis: "consumerRev",
            expected: active.consumer_baseline.rev.clone(),
            actual: candidate.consumer_baseline.rev.clone(),
            compatible_example: active.compatible_fallback_uri.clone(),
        }));
    }
    if candidate.upstream_erp_sdk.rev != active.upstream_erp_sdk.rev {
        return Err(reject(DocsIndexError::SameNameVersionMismatch {
            operation_key: ENT_ORDER_SAVE_COMMAND.to_owned(),
            axis: "erpSdkRev",
            expected: active.upstream_erp_sdk.rev.clone(),
            actual: candidate.upstream_erp_sdk.rev.clone(),
            compatible_example: active.compatible_fallback_uri.clone(),
        }));
    }

    let mut seen = BTreeSet::new();
    for entry in &candidate.entries {
        let key = uniqueness_key(entry);
        if !seen.insert(key.clone()) {
            return Err(reject(DocsIndexError::AmbiguousEntry {
                key,
                compatible_example: active.compatible_fallback_uri.clone(),
            }));
        }
        let expected_article = article_digests
            .get(&entry.article.path)
            .map(String::as_str)
            .unwrap_or("");
        if let Err(err) =
            validate_docs_index_entry(entry, candidate, expected_schema_sha256, expected_article)
        {
            return Err(reject(err));
        }
    }

    Ok(candidate.clone())
}

/// Searches docs entries strictly scoped to `sdk_release` and `language` (case-insensitive substring
/// match over operation key and keywords). Never silently switches to another release or `latest`.
#[must_use]
pub fn search_docs_entries<'a>(
    snapshot: &'a DocsIndexSnapshot,
    sdk_release: &str,
    language: &str,
    query: &str,
) -> Vec<&'a DocsIndexEntry> {
    let needle = query.to_lowercase();
    snapshot
        .entries
        .iter()
        .filter(|entry| entry.sdk_release == sdk_release && entry.language == language)
        .filter(|entry| {
            entry.operation_key.to_lowercase().contains(&needle)
                || entry
                    .keywords
                    .iter()
                    .any(|kw| kw.to_lowercase().contains(&needle))
        })
        .collect()
}
