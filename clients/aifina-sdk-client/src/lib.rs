//! Contract-matched Rust HTTP client requests, strict response decoders, and guards for AiFina
//! (N25a G23a–G23d).
//!
//! All base scalar types (`BusinessDate`, `CommandReceiptId`, `DocumentId`, `OrgId`,
//! `ProblemDetails`, `WireMoney`, `scan_json_strict`, `jcs_sha256_hex`) are reused directly from
//! the single upstream owner [`erp_sdk_core`]. This crate contains zero unsafe code, zero floats,
//! zero database drivers, and zero runtime/async framework dependencies.
//!
//! Generator provenance: neither Microsoft Kiota (`1.36.1`) nor OpenAPI Generator
//! (`typescript-fetch` `7.28.0`) is installed in the offline build environment, and upstream
//! `aifina-v1.openapi.json` omits `content` on `111/118` 2xx responses at baseline `455fb1e0a33e`
//! (`139/151` at `8a98cd04`). Therefore this crate implements the exact wire contracts read from
//! the `aifina` backend handlers and fails closed on unproven empty-content responses.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod draft_write;
pub mod empty_content;
pub mod export_range;
pub mod transport;
pub mod ui_screen;

use std::collections::BTreeMap;

use erp_sdk_core::{ProblemDetails, WireMoney, scan_json_strict};
use thiserror::Error;

pub use draft_write::{
    ACTION_RESULT_PATH_PREFIX, ActionResultEnvelope, ActionResultOutcome, ActionResultState,
    DRAFT_CREATE_PATH, DraftWriteOutcome, DraftWriteReceipt, build_action_result_request,
    build_create_draft_request, compute_intent_digest, decode_action_result_response,
    decode_draft_write_response, validate_idempotency_key,
};
pub use empty_content::{
    BASELINE_OPENAPI_2XX_MISSING_CONTENT, BASELINE_OPENAPI_2XX_TOTAL, EmptyContentStatus,
    HEAD_OPENAPI_2XX_MISSING_CONTENT, HEAD_OPENAPI_2XX_TOTAL, OperationContentRule,
    aifina_g23_content_rules, guard_content_response,
};
pub use export_range::{
    ByteRange, EXPORT_PDF_PATH, ExportChunkKind, ExportStep, RangeAssembler, VerifiedExport,
    build_export_pdf_request, parse_content_range,
};
pub use transport::{HttpRequest, HttpResponse, send_http_request};
pub use ui_screen::{
    UI_SCREEN_PATH_PREFIX, UiScreenCollection, UiScreenDraftItem, UiScreenDraftLine,
    UiScreenOutcome, UiScreenPage, build_ui_screen_request, collect_screen_pages,
    decode_ui_screen_response,
};

/// Pinned upstream `aifina` baseline commit SHA from `aifina-sdk/versions.toml`.
pub const AIFINA_BASELINE_REV: &str = "455fb1e0a33e6ef9c99574444cbfaa47f9718092";

/// Upstream `aifina` HEAD commit SHA observed when verifying live handler contracts.
pub const AIFINA_INSPECTED_HEAD_REV: &str = "8a98cd04c7d13d4624927587486f2544b3bea43b";

/// SHA-256 of `contracts/openapi/aifina-v1.openapi.json` at [`AIFINA_BASELINE_REV`].
pub const AIFINA_OPENAPI_SHA256_BASELINE: &str =
    "e2ba83cb7a2a93896bdddf09da84ab6506c11479edc20ba1231f1db07f4c8220";

/// SHA-256 of `contracts/openapi/aifina-v1.openapi.json` at [`AIFINA_INSPECTED_HEAD_REV`].
pub const AIFINA_OPENAPI_SHA256_HEAD: &str =
    "d6640b9c8723d647a8c42a791e3d2006075f57706a49a4ec7c53d54ae60c2839";

/// SHA-256 of `contracts/sdk/kiota-lock.json` at [`AIFINA_BASELINE_REV`].
pub const KIOTA_LOCK_SHA256_BASELINE: &str =
    "6b4551318cd24930aa4c5f879d92ce5ac56e0c7d7792090b300e4684ecbffe0a";

/// `descriptionHash` recorded inside `contracts/sdk/kiota-lock.json` (diverges from current OpenAPI).
pub const KIOTA_LOCK_RECORDED_DESCRIPTION_HASH: &str =
    "5665f42fa90a1b1a0b41e99ab28308bf9276622a24b62b8be6c444568a748ecc";

/// SHA-256 of `contracts/sdk/openapi-generator-config.json` at [`AIFINA_BASELINE_REV`].
pub const OPENAPI_GEN_CONFIG_SHA256_BASELINE: &str =
    "49ff8ecc5f7dc3469a8ef551a97816806138b0abf63a5fb9de2515944658b4e2";

/// SHA-256 of `crates/aifina-oem-uniffi/uniffi.toml` at [`AIFINA_BASELINE_REV`].
pub const UNIFFI_TOML_SHA256_BASELINE: &str =
    "4e5f37a35a60ef7fd752ca7ec4b30dcf540c2620a67296c50978661d865fb777";

/// Required HTTP API version header (`AiFina-Version`).
pub const SUPPORTED_API_VERSION: &str = "2026-10-01";

/// Required B38 client contract version header (`X-Aifina-Client-Version`).
pub const SUPPORTED_CLIENT_CONTRACT_VERSION: &str = "1";

/// Exact decimal string canary (`2^53 + 1`) required by `sdk_package.rs` and Z316.
pub const MONEY_CANARY_MINOR: &str = "9007199254740993";

/// Canonical middleware ordering from `contracts/sdk/kiota-lock.json` and `sdk_package.rs`.
pub const HTTP_MIDDLEWARE_ORDER: [&str; 4] = [
    "AiFinaVersionHandler",
    "IdempotencyKeyHandler",
    "RetryHandler",
    "RedirectHandler",
];

/// Canonical JSON media type prefix.
pub const JSON_MEDIA_TYPE: &str = "application/json";

/// Canonical RFC 9457 Problem Details media type prefix.
pub const PROBLEM_JSON_MEDIA_TYPE: &str = "application/problem+json";

/// Errors emitted by strict client request builders, response decoders, and guards.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ClientError {
    /// Invalid `Idempotency-Key` format or length (`^[\x21-\x7E]{16,128}$`).
    #[error("invalid Idempotency-Key: {0}")]
    InvalidIdempotencyKey(String),
    /// Invalid request parameter or header value.
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// Unexpected HTTP status code for the operation contract.
    #[error("unexpected HTTP status {status}: {reason}")]
    UnexpectedStatus {
        /// HTTP status code received.
        status: u16,
        /// Explanation of why it violates the operation contract.
        reason: String,
    },
    /// Unexpected or missing `Content-Type` header.
    #[error("unexpected content-type: {0}")]
    UnexpectedContentType(String),
    /// Payload failed lexical I-JSON validation (e.g. unsafe integer literal or duplicate key).
    #[error("lexical I-JSON error: {0}")]
    UnsafeJson(String),
    /// Payload failed strict DTO decoding or contained unknown/missing fields.
    #[error("unexpected payload: {0}")]
    UnexpectedPayload(String),
    /// Pagination cursor repeated without advancing.
    #[error("cursor stalled or repeated: {0}")]
    CursorStall(String),
    /// Returned binding fields did not match the caller's original request.
    #[error("binding mismatch on {field}: expected {expected}, actual {actual}")]
    BindingMismatch {
        /// Binding field name.
        field: &'static str,
        /// Caller's expected value.
        expected: String,
        /// Server's returned value.
        actual: String,
    },
    /// Malformed or inconsistent `Content-Range` or `Content-Length` header.
    #[error("invalid byte range: {0}")]
    InvalidRange(String),
    /// Underlying export object changed mid-download; partial buffer was discarded.
    #[error("export object changed on {axis}: expected {expected}, actual {actual}")]
    ObjectChanged {
        /// Attribute that changed (`sha256`, `watermark`, `length`, `contentType`, or `overlapBytes`).
        axis: &'static str,
        /// Value pinned from the first accepted response.
        expected: String,
        /// Conflicting value observed in the retry chunk.
        actual: String,
    },
    /// Export stream is incomplete or failed final SHA-256 verification.
    #[error("incomplete or corrupted export: {0}")]
    ExportIntegrity(String),
    /// Operation has no proven source contract for an empty response body (G23d fail-closed).
    #[error("unproven empty content for {method} {path} ({status})")]
    EmptyContentUnproven {
        /// HTTP method.
        method: &'static str,
        /// Route template path.
        path: &'static str,
        /// HTTP status code.
        status: u16,
    },
    /// Operation has a proven empty body contract, but server returned unexpected bytes (G23d).
    #[error("unexpected non-empty body ({len} bytes) for proven-empty {method} {path} ({status})")]
    UnexpectedNonEmptyBody {
        /// HTTP method.
        method: &'static str,
        /// Route template path.
        path: &'static str,
        /// HTTP status code.
        status: u16,
        /// Number of unexpected bytes received.
        len: usize,
    },
    /// Low-level HTTP transport or framing failure.
    #[error("transport error: {0}")]
    Transport(String),
}

/// Decodes a canonical RFC 9457 `ProblemDetails` response body strictly via `scan_json_strict`.
pub fn decode_problem_response(resp: &HttpResponse) -> Result<ProblemDetails, ClientError> {
    if !content_type_matches(resp.header("content-type"), PROBLEM_JSON_MEDIA_TYPE) {
        return Err(ClientError::UnexpectedContentType(format!(
            "expected {PROBLEM_JSON_MEDIA_TYPE}, got {:?}",
            resp.header("content-type")
        )));
    }
    scan_json_strict(&resp.body).map_err(|e| ClientError::UnsafeJson(e.to_string()))?;
    // `aifina::wire::jcs_problem_response` may add an extra top-level `reason` field,
    // which `ProblemDetails` tolerates on deserialization.
    serde_json::from_slice::<ProblemDetails>(&resp.body)
        .map_err(|e| ClientError::UnexpectedPayload(format!("invalid ProblemDetails: {e}")))
}

/// Decodes a standalone [`WireMoney`] JSON payload after strict lexical I-JSON checking.
///
/// Rejects unquoted numbers exceeding `±(2^53 - 1)` (such as numeric `9007199254740993`),
/// leading zeros, `-0`, floats, and unknown fields.
pub fn decode_money_dto(raw: &[u8]) -> Result<WireMoney, ClientError> {
    scan_json_strict(raw).map_err(|e| ClientError::UnsafeJson(e.to_string()))?;
    serde_json::from_slice::<WireMoney>(raw)
        .map_err(|e| ClientError::UnexpectedPayload(format!("invalid WireMoney: {e}")))
}

/// Checks whether a `Content-Type` header value matches an expected media type prefix
/// (case-insensitive, ignoring parameters such as `; charset=utf-8`).
#[must_use]
pub fn content_type_matches(header_value: Option<&str>, expected_media_type: &str) -> bool {
    let Some(raw) = header_value else {
        return false;
    };
    let media = raw
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    media == expected_media_type.to_ascii_lowercase()
}

/// Builds a lowercase header map from key-value pairs.
#[must_use]
pub fn headers_from(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (k, v) in pairs {
        map.insert(k.to_ascii_lowercase(), (*v).to_owned());
    }
    map
}

/// Minimal RFC 3986 percent-encoder for query parameters and path segments.
pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Computes lowercase SHA-256 hex digest of raw bytes using `sha2` + `hex`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    hex::encode(digest)
}
