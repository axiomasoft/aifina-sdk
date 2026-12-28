//! G23d — Guard forbidding empty-DTO guesses when OpenAPI omits `content`.
//!
//! Verified counts from `aifina/contracts/openapi/aifina-v1.openapi.json`:
//! - Baseline `455fb1e0a33e`: `118` 2xx responses total, `111` missing `content` (`7` typed).
//! - Inspected HEAD `8a98cd04`: `151` 2xx responses total, `139` missing `content` (`12` typed).
//!
//! Rule: an absent OpenAPI `content` field is NEVER treated as a proven empty success body.

use crate::{ClientError, HttpResponse};

/// Total `2xx` responses recorded in `aifina@455fb1e0a33e:contracts/openapi/aifina-v1.openapi.json`.
pub const BASELINE_OPENAPI_2XX_TOTAL: usize = 118;

/// `2xx` responses missing `content` in `aifina@455fb1e0a33e:contracts/openapi/aifina-v1.openapi.json`.
pub const BASELINE_OPENAPI_2XX_MISSING_CONTENT: usize = 111;

/// Total `2xx` responses recorded in `aifina@8a98cd04:contracts/openapi/aifina-v1.openapi.json`.
pub const HEAD_OPENAPI_2XX_TOTAL: usize = 151;

/// `2xx` responses missing `content` in `aifina@8a98cd04:contracts/openapi/aifina-v1.openapi.json`.
pub const HEAD_OPENAPI_2XX_MISSING_CONTENT: usize = 139;

/// Provenance classification for an HTTP operation's `2xx` response body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyContentStatus {
    /// OpenAPI declares `content` and handler emits that typed schema.
    ProvenTypedBody {
        /// Handler source reference confirming the body.
        source_ref: &'static str,
        /// Media type declared in OpenAPI.
        content_type: &'static str,
    },
    /// Source handler explicitly proves an empty body for this status.
    /// Unexpected non-empty bodies MUST still fail closed before emitting success.
    ProvenEmpty {
        /// Handler or fixture reference proving the empty body contract.
        source_ref: &'static str,
    },
    /// OpenAPI omits `content`, while the live handler actually emits a non-empty payload.
    /// Listed explicitly in limitations; NEVER decoded as an empty success.
    HandlerGap {
        /// Live handler file and line range.
        handler_ref: &'static str,
        /// Reason the OpenAPI spec has not yet been updated.
        reason: &'static str,
    },
    /// Neither OpenAPI nor a verified handler source confirms the body contract.
    /// Client MUST fail closed before returning any success DTO.
    UnknownNoSource,
}

/// Registry entry mapping a `(method, path, status)` operation to its [`EmptyContentStatus`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperationContentRule {
    /// OpenAPI `operationId`.
    pub operation_id: &'static str,
    /// HTTP method (`GET`, `POST`, ...).
    pub method: &'static str,
    /// Route template path.
    pub path: &'static str,
    /// HTTP `2xx` status code.
    pub status: u16,
    /// Provenance classification.
    pub content_status: EmptyContentStatus,
}

/// Canonical G23 classification table for operations referenced by G23a–G23d.
#[must_use]
pub fn aifina_g23_content_rules() -> Vec<OperationContentRule> {
    vec![
        OperationContentRule {
            operation_id: "ui_screen_get",
            method: "GET",
            path: "/api/v1/ui/screens/{screen_key}",
            status: 200,
            content_status: EmptyContentStatus::HandlerGap {
                handler_ref: "crates/aifina-api/src/routes/ui_schema.rs:138-145; crates/aifina-studio/src/adapters/persona.rs:220-255",
                reason: "OpenAPI 200 omits content; handler emits JSON screen + drafts",
            },
        },
        OperationContentRule {
            operation_id: "primary_doc_create",
            method: "POST",
            path: "/api/v1/docs/primary",
            status: 201,
            content_status: EmptyContentStatus::HandlerGap {
                handler_ref: "crates/aifina-api/src/routes/primary_docs.rs:137-149; crates/aifina-api/src/router/command_dispatch.rs:130-150",
                reason: "OpenAPI 201 omits content; handler emits SuccessEnvelope{data.aggregateId, meta}",
            },
        },
        OperationContentRule {
            operation_id: "pdf",
            method: "POST",
            path: "/api/v1/reports/export/pdf",
            status: 200,
            content_status: EmptyContentStatus::HandlerGap {
                handler_ref: "crates/aifina-api/src/routes/reports.rs:55-68; crates/aifina-api/src/router/export.rs:298-323",
                reason: "OpenAPI 200 omits content; handler streams application/pdf or application/zip",
            },
        },
        OperationContentRule {
            operation_id: "pdf",
            method: "POST",
            path: "/api/v1/reports/export/pdf",
            status: 206,
            content_status: EmptyContentStatus::HandlerGap {
                handler_ref: "crates/aifina-api/src/router/export.rs:312-372",
                reason: "OpenAPI 206 omits content; handler streams byte range with Content-Range",
            },
        },
        OperationContentRule {
            operation_id: "shell",
            method: "GET",
            path: "/api/v1/ui/shell",
            status: 200,
            content_status: EmptyContentStatus::ProvenTypedBody {
                source_ref: "crates/aifina-api/src/routes/ui_schema.rs:79-90 (added after 455fb1e0a33e)",
                content_type: "application/json",
            },
        },
        OperationContentRule {
            operation_id: "render",
            method: "POST",
            path: "/api/v1/docs/primary/{docId}/render-pdf",
            status: 200,
            content_status: EmptyContentStatus::ProvenTypedBody {
                source_ref: "crates/aifina-api/src/routes/primary_docs.rs",
                content_type: "application/pdf",
            },
        },
    ]
}

/// Validates an HTTP response against its [`OperationContentRule`], failing closed before
/// constructing any success DTO when:
/// - the rule is [`EmptyContentStatus::UnknownNoSource`] (even if HTTP status is `200`/`204`),
/// - the rule is [`EmptyContentStatus::HandlerGap`] and the server returned an empty body
///   (never pretend a handler gap is an empty success), or
/// - the rule is [`EmptyContentStatus::ProvenEmpty`] and the server returned an unexpected
///   non-empty body.
pub fn guard_content_response(
    rule: &OperationContentRule,
    resp: &HttpResponse,
) -> Result<(), ClientError> {
    if resp.status != rule.status {
        return Err(ClientError::UnexpectedStatus {
            status: resp.status,
            reason: format!(
                "expected status {} for {} {}",
                rule.status, rule.method, rule.path
            ),
        });
    }
    match rule.content_status {
        EmptyContentStatus::UnknownNoSource => Err(ClientError::EmptyContentUnproven {
            method: rule.method,
            path: rule.path,
            status: rule.status,
        }),
        EmptyContentStatus::ProvenEmpty { .. } => {
            if !resp.body.is_empty() {
                return Err(ClientError::UnexpectedNonEmptyBody {
                    method: rule.method,
                    path: rule.path,
                    status: rule.status,
                    len: resp.body.len(),
                });
            }
            Ok(())
        }
        EmptyContentStatus::HandlerGap { .. } | EmptyContentStatus::ProvenTypedBody { .. } => {
            if resp.body.is_empty() {
                return Err(ClientError::UnexpectedPayload(format!(
                    "empty body received for {} {} ({}), which requires a typed response body",
                    rule.method, rule.path, rule.status
                )));
            }
            Ok(())
        }
    }
}
