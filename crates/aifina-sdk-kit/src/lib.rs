//! Reproducible A2 kit packaging, staged installation rejection, and resumable download
//! verification for `aifina-sdk` (N25a/N25b G39b–G39d, Z331–Z332).
//!
//! All base scalar types (`CurrencyCode`, `WireMoney`, `canonicalize_jcs_string`,
//! `jcs_sha256_hex`, `scan_json_strict`) and client contract constants are reused directly from
//! `axioma-core`, `aifina-sdk-contracts`, and `aifina-sdk-client`. Zero unsafe code, zero floats,
//! zero new external crates, and zero sibling-repository path dependencies.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]
#![allow(clippy::result_large_err)]

pub mod downloader;
pub mod installer;
pub mod manifest;
pub mod packer;

pub use downloader::{
    DownloadOutcome, DownloadState, ResumableDownloadRequest, download_and_install,
};
pub use installer::{
    AGENT_INDEX_PATH, ActiveKitPointer, ActiveVerificationReport, DOCS_INDEX_PATH,
    InstallFaultHook, InstallOutcome, InstallerPolicy, RollbackOutcome, VerifyOrRollbackOutcome,
    install_from_media_dir, install_from_media_dir_with_hook, rollback_to_previous,
    stage_and_install, stage_and_install_with_hook, verify_active_installation,
    verify_archive_against_manifest, verify_directory_against_manifest,
    verify_or_rollback_to_previous,
};
pub use manifest::{
    A2_KIT_RELEASE, AIFINA_SDK_OWNER, DEFAULT_TARGET_TRIPLE, ExternalSignatureEnvelope,
    KitBundleManifestV1, KitComponent, KitError, KitManifestEntry, KitProfileV1,
    SdkPackageInputPaths, SdkPackageInputsReport, build_external_signature_envelope,
    compute_signature_binding, default_sdk_package_input_paths, sha256_hex,
    verify_sdk_package_inputs,
};
pub use packer::{
    PACK_FILE_LIST, PackedKitArtifact, compare_packed_artifacts, create_canonical_tar,
    extract_and_verify_canonical_tar, pack_a2_kit_from_repo, pack_explicit_files,
};
