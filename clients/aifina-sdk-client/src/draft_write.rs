//! G23b — `POST /api/v1/docs/primary` (`primary_doc_create`) and recovery via
//! `GET /api/v1/actions/{attemptKey}/result` (B38 / G13 idempotency contract).
//!
//! Wire shapes verified directly against:
//! - `aifina/crates/aifina-api/src/routes/primary_docs.rs` (`create`, status `201`, `aggregateId`)
//! - `aifina/crates/aifina-api/src/router/command_dispatch.rs` (`SuccessEnvelope`, frozen JCS body,
//!   `X-Idempotency-Replayed: true|false`)
//! - `aifina/crates/aifina-api/src/idempotency/fingerprint.rs` (`^[\x21-\x7E]{16,128}$`)
//! - `aifina/crates/aifina-api/src/middleware/authorized.rs` (`422 fingerprint_mismatch`)
//! - `aifina/crates/aifina-api/src/routes/action_results.rs` (`403 permission_revoked`,
//!   `409 payload_mismatch`, `action_result` envelope)

use erp_sdk_core::{
    CommandReceiptId, DocumentId, OrgId, ProblemDetails, canonicalize_jcs_bytes, jcs_sha256_hex,
    scan_json_strict,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ClientError, HttpRequest, HttpResponse, JSON_MEDIA_TYPE, SUPPORTED_API_VERSION,
    SUPPORTED_CLIENT_CONTRACT_VERSION, content_type_matches, decode_problem_response, headers_from,
    percent_encode,
};

/// Route for `primary_doc_create`.
pub const DRAFT_CREATE_PATH: &str = "/api/v1/docs/primary";

/// Route prefix for B38 read-only recovery by `attemptKey`.
pub const ACTION_RESULT_PATH_PREFIX: &str = "/api/v1/actions/";

/// Validates `Idempotency-Key` strictly against `^[\x21-\x7E]{16,128}$`
/// (matching `aifina/crates/aifina-api/src/idempotency/fingerprint.rs:5-19`).
pub fn validate_idempotency_key(key: &str) -> Result<&str, ClientError> {
    if !(16..=128).contains(&key.len()) {
        return Err(ClientError::InvalidIdempotencyKey(format!(
            "length {} outside 16..=128",
            key.len()
        )));
    }
    if !key.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
        return Err(ClientError::InvalidIdempotencyKey(
            "contains non-printable ASCII or whitespace".to_owned(),
        ));
    }
    Ok(key)
}

/// Computes canonical RFC 8785 JCS SHA-256 `intentDigest` matching `action_results.rs`.
pub fn compute_intent_digest(payload: &Value) -> Result<String, ClientError> {
    jcs_sha256_hex(payload).map_err(|e| ClientError::UnexpectedPayload(format!("JCS error: {e}")))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateDraftData {
    aggregate_id: DocumentId,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResponseMetaWire {
    request_id: CommandReceiptId,
    cmd_receipt_id: CommandReceiptId,
    idempotency_replayed: bool,
    policy_epoch: u64,
    next_cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SuccessEnvelopeWire<T> {
    data: T,
    meta: ResponseMetaWire,
}

/// Parsed receipt returned by `POST /api/v1/docs/primary` (`201 Created`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftWriteReceipt {
    /// Identifier of the single created primary document (`doc_...`).
    pub aggregate_id: DocumentId,
    /// Per-request correlation ULID (`cmd_...`).
    pub request_id: CommandReceiptId,
    /// Persistent command receipt ULID (`cmd_...`).
    pub cmd_receipt_id: CommandReceiptId,
    /// `true` when served as an idempotent replay (via `X-Idempotency-Replayed: true` header
    /// or `meta.idempotencyReplayed`). Note: `command_dispatch.rs` freezes the JCS body with
    /// `meta.idempotencyReplayed: false` and sets `X-Idempotency-Replayed: true` on replay.
    pub replayed: bool,
    /// Policy epoch at commit time.
    pub policy_epoch: u64,
    /// Optional continuation cursor (always `None` on create).
    pub next_cursor: Option<String>,
}

/// Outcome of decoding a `POST /api/v1/docs/primary` response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftWriteOutcome {
    /// Confirmed creation or byte-identical idempotent replay (`201`).
    Created(DraftWriteReceipt),
    /// Key conflict (`422 aifina.idempotency.fingerprint_mismatch` or `409 command_in_progress`).
    Conflict {
        /// HTTP status code (`409` or `422`).
        status: u16,
        /// Decoded RFC 9457 Problem Details.
        problem: ProblemDetails,
    },
    /// Authorization refusal (`401`/`403`); status and document identity withheld.
    Forbidden {
        /// HTTP status code (`401` or `403`).
        status: u16,
        /// Decoded RFC 9457 Problem Details.
        problem: ProblemDetails,
    },
    /// Outcome is unknown (e.g. `5xx` or empty/truncated `201`); caller MUST recover via
    /// `GET /api/v1/actions/{attemptKey}/result` before issuing a new attempt.
    UnknownOutcome {
        /// Attempt key (`Idempotency-Key`) to query for recovery.
        attempt_key: String,
        /// Diagnostic reason without leaking secrets.
        reason: String,
    },
}

/// Execution state reported by `GET /api/v1/actions/{attemptKey}/result`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionResultState {
    /// Committed single effect.
    Accepted,
    /// Queued in flight (`InProgress`).
    Queued,
    /// Unknown outcome (`Committing`/`Ambiguous` or missing receipt) — do not mint a new key.
    UnknownOutcome,
    /// Explicitly rejected with zero business effects.
    RejectedNoEffect,
    /// Other domain-specific state (kept opaque rather than misclassified).
    #[serde(other)]
    Other,
}

/// Decoded B38 `action_result` recovery envelope (`action_results.rs:420-762`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResultEnvelope {
    /// B38 contract version (`"1"`).
    pub contract_version: String,
    /// Envelope kind (`"action_result"`).
    pub envelope_kind: String,
    /// Organization scope (`org_...`).
    pub org_id: OrgId,
    /// Active role bound to the attempt.
    pub role: String,
    /// Policy epoch of the recorded attempt.
    pub policy_epoch: u64,
    /// Attempt key (`Idempotency-Key`).
    pub attempt_key: String,
    /// Canonical JCS SHA-256 of the request intent.
    pub intent_digest: String,
    /// Committed receipt ID (`None` while `queued` or `unknown_outcome`).
    pub receipt_id: Option<CommandReceiptId>,
    /// Created/target object ID (`doc_...`), if known.
    pub object_id: Option<DocumentId>,
    /// Committed outcome state.
    pub result: ActionResultState,
    /// Number of business effects (`0` or `1`).
    pub effects: u64,
    /// Whether this read reflects an already-committed receipt replay.
    pub idempotency_replayed: bool,
}

/// Strictly separated outcome of reading `GET /api/v1/actions/{attemptKey}/result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionResultOutcome {
    /// Verified outcome matching the caller's `org_id`, `role`, `attempt_key`, and `intent_digest`.
    Found(ActionResultEnvelope),
    /// Scope access revoked or role/actor mismatch (`403`); status, receipt, and object ID withheld.
    Withheld {
        /// HTTP status code (`403`).
        status: u16,
        /// Decoded RFC 9457 Problem Details.
        problem: ProblemDetails,
    },
    /// Attempt key bound to a different command or `intentDigest` (`409 payload_mismatch`).
    Conflict {
        /// HTTP status code (`409`).
        status: u16,
        /// Decoded RFC 9457 Problem Details.
        problem: ProblemDetails,
    },
    /// Attempt key not recorded in the current organization (`404`).
    NotFound {
        /// Decoded RFC 9457 Problem Details.
        problem: ProblemDetails,
    },
    /// Client/core contract version incompatible (`426`).
    IncompatibleVersion {
        /// Decoded RFC 9457 Problem Details.
        problem: ProblemDetails,
    },
}

/// Builds a `POST /api/v1/docs/primary` request canonicalized as RFC 8785 JCS.
pub fn build_create_draft_request(
    idempotency_key: &str,
    payload: &Value,
) -> Result<HttpRequest, ClientError> {
    let key = validate_idempotency_key(idempotency_key)?;
    if !payload.is_object() {
        return Err(ClientError::InvalidRequest(
            "primary_doc_create body must be a JSON object".to_owned(),
        ));
    }
    let body = canonicalize_jcs_bytes(payload)
        .map_err(|e| ClientError::UnexpectedPayload(format!("JCS canonicalization failed: {e}")))?;
    Ok(HttpRequest {
        method: "POST",
        target: DRAFT_CREATE_PATH.to_owned(),
        headers: headers_from(&[
            ("accept", JSON_MEDIA_TYPE),
            ("content-type", "application/json; charset=utf-8"),
            ("idempotency-key", key),
            ("aifina-version", SUPPORTED_API_VERSION),
            ("x-aifina-client-version", SUPPORTED_CLIENT_CONTRACT_VERSION),
        ]),
        body,
    })
}

/// Builds a `GET /api/v1/actions/{attemptKey}/result` recovery request.
pub fn build_action_result_request(
    attempt_key: &str,
    command_key: Option<&str>,
    intent_digest: Option<&str>,
    expected_policy_epoch: Option<u64>,
) -> Result<HttpRequest, ClientError> {
    let key = validate_idempotency_key(attempt_key)?;
    let mut target = format!("{ACTION_RESULT_PATH_PREFIX}{}/result", percent_encode(key));
    let mut params = Vec::new();
    if let Some(cmd) = command_key {
        params.push(format!("commandKey={}", percent_encode(cmd)));
    }
    if let Some(digest) = intent_digest {
        params.push(format!("intentDigest={}", percent_encode(digest)));
    }
    if let Some(epoch) = expected_policy_epoch {
        params.push(format!("expectedPolicyEpoch={epoch}"));
    }
    if !params.is_empty() {
        target.push('?');
        target.push_str(&params.join("&"));
    }
    Ok(HttpRequest {
        method: "GET",
        target,
        headers: headers_from(&[
            ("accept", JSON_MEDIA_TYPE),
            ("aifina-version", SUPPORTED_API_VERSION),
            ("x-aifina-client-version", SUPPORTED_CLIENT_CONTRACT_VERSION),
        ]),
        body: Vec::new(),
    })
}

/// Decodes a `POST /api/v1/docs/primary` response strictly.
pub fn decode_draft_write_response(
    attempt_key: &str,
    resp: &HttpResponse,
) -> Result<DraftWriteOutcome, ClientError> {
    match resp.status {
        201 => {
            if resp.body.is_empty() {
                return Ok(DraftWriteOutcome::UnknownOutcome {
                    attempt_key: attempt_key.to_owned(),
                    reason: "empty 201 body; query action result before retrying".to_owned(),
                });
            }
            if !content_type_matches(resp.header("content-type"), JSON_MEDIA_TYPE) {
                return Err(ClientError::UnexpectedContentType(format!(
                    "primary_doc_create 201 requires {JSON_MEDIA_TYPE}, got {:?}",
                    resp.header("content-type")
                )));
            }
            scan_json_strict(&resp.body).map_err(|e| ClientError::UnsafeJson(e.to_string()))?;
            let env = serde_json::from_slice::<SuccessEnvelopeWire<CreateDraftData>>(&resp.body)
                .map_err(|e| {
                    ClientError::UnexpectedPayload(format!("invalid create draft envelope: {e}"))
                })?;
            let header_replayed = match resp.header("x-idempotency-replayed") {
                Some("true") => true,
                Some("false") | None => false,
                Some(other) => {
                    return Err(ClientError::UnexpectedPayload(format!(
                        "invalid X-Idempotency-Replayed header: {other}"
                    )));
                }
            };
            Ok(DraftWriteOutcome::Created(DraftWriteReceipt {
                aggregate_id: env.data.aggregate_id,
                request_id: env.meta.request_id,
                cmd_receipt_id: env.meta.cmd_receipt_id,
                replayed: header_replayed || env.meta.idempotency_replayed,
                policy_epoch: env.meta.policy_epoch,
                next_cursor: env.meta.next_cursor,
            }))
        }
        409 | 422 => {
            let problem = decode_problem_response(resp)?;
            Ok(DraftWriteOutcome::Conflict {
                status: resp.status,
                problem,
            })
        }
        401 | 403 => {
            let problem = decode_problem_response(resp)?;
            Ok(DraftWriteOutcome::Forbidden {
                status: resp.status,
                problem,
            })
        }
        500..=599 => Ok(DraftWriteOutcome::UnknownOutcome {
            attempt_key: attempt_key.to_owned(),
            reason: format!(
                "server returned HTTP {}; recover by attemptKey",
                resp.status
            ),
        }),
        other => Err(ClientError::UnexpectedStatus {
            status: other,
            reason: "primary_doc_create allows 201, 401/403, 409/422, or 5xx".to_owned(),
        }),
    }
}

/// Decodes `GET /api/v1/actions/{attemptKey}/result` and enforces original binding equality.
pub fn decode_action_result_response(
    resp: &HttpResponse,
    expected_attempt_key: &str,
    expected_org_id: &str,
    expected_role: &str,
    expected_intent_digest: &str,
) -> Result<ActionResultOutcome, ClientError> {
    match resp.status {
        200 => {
            if !content_type_matches(resp.header("content-type"), JSON_MEDIA_TYPE) {
                return Err(ClientError::UnexpectedContentType(format!(
                    "action_result 200 requires {JSON_MEDIA_TYPE}, got {:?}",
                    resp.header("content-type")
                )));
            }
            if resp.body.is_empty() {
                return Err(ClientError::UnexpectedPayload(
                    "empty action_result 200 body".to_owned(),
                ));
            }
            scan_json_strict(&resp.body).map_err(|e| ClientError::UnsafeJson(e.to_string()))?;
            let env = serde_json::from_slice::<ActionResultEnvelope>(&resp.body).map_err(|e| {
                ClientError::UnexpectedPayload(format!("invalid ActionResultEnvelope: {e}"))
            })?;
            if env.contract_version != SUPPORTED_CLIENT_CONTRACT_VERSION {
                return Err(ClientError::BindingMismatch {
                    field: "contractVersion",
                    expected: SUPPORTED_CLIENT_CONTRACT_VERSION.to_owned(),
                    actual: env.contract_version,
                });
            }
            if env.envelope_kind != "action_result" {
                return Err(ClientError::BindingMismatch {
                    field: "envelopeKind",
                    expected: "action_result".to_owned(),
                    actual: env.envelope_kind,
                });
            }
            if env.attempt_key != expected_attempt_key {
                return Err(ClientError::BindingMismatch {
                    field: "attemptKey",
                    expected: expected_attempt_key.to_owned(),
                    actual: env.attempt_key,
                });
            }
            if env.org_id.as_str() != expected_org_id {
                return Err(ClientError::BindingMismatch {
                    field: "orgId",
                    expected: expected_org_id.to_owned(),
                    actual: env.org_id.as_str().to_owned(),
                });
            }
            if env.role != expected_role {
                return Err(ClientError::BindingMismatch {
                    field: "role",
                    expected: expected_role.to_owned(),
                    actual: env.role,
                });
            }
            if env.intent_digest != expected_intent_digest {
                return Err(ClientError::BindingMismatch {
                    field: "intentDigest",
                    expected: expected_intent_digest.to_owned(),
                    actual: env.intent_digest,
                });
            }
            Ok(ActionResultOutcome::Found(env))
        }
        403 => Ok(ActionResultOutcome::Withheld {
            status: 403,
            problem: decode_problem_response(resp)?,
        }),
        409 => Ok(ActionResultOutcome::Conflict {
            status: 409,
            problem: decode_problem_response(resp)?,
        }),
        404 => Ok(ActionResultOutcome::NotFound {
            problem: decode_problem_response(resp)?,
        }),
        426 => Ok(ActionResultOutcome::IncompatibleVersion {
            problem: decode_problem_response(resp)?,
        }),
        other => Err(ClientError::UnexpectedStatus {
            status: other,
            reason: "action_result allows 200, 403, 404, 409, or 426".to_owned(),
        }),
    }
}
