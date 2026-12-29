//! Generic RFC 9457 problem helpers for pure Layer 2 SDK domain engines.

pub use erp_sdk_core::{ProblemCodeSpec, ProblemDetails, ProblemKind, ProblemViolation};

/// Canonical generic problem codes emitted by pure Layer 2 domain engines.
pub const GENERIC_DOMAIN_PROBLEM_CODES: [(&str, u16, ProblemKind); 6] = [
    (
        "validation.invalid_payload",
        422,
        ProblemKind::ValidationFailure,
    ),
    (
        "validation.invariant_failed",
        422,
        ProblemKind::ValidationFailure,
    ),
    ("resource.not_found", 404, ProblemKind::NotFoundFailure),
    (
        "conflict.revision_mismatch",
        409,
        ProblemKind::ConflictFailure,
    ),
    (
        "auth.permission_denied",
        403,
        ProblemKind::PermissionFailure,
    ),
    ("infra.amount_overflow", 422, ProblemKind::InfraFailure),
];

/// Builds a validation [`ProblemDetails`] (`HTTP 422`).
#[must_use]
pub fn invalid(code: &str, detail: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code(code, detail.into()).with_status(422)
}

/// Builds a conflict [`ProblemDetails`] (`HTTP 409`).
#[must_use]
pub fn conflict(code: &str, detail: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code(code, detail.into()).with_status(409)
}

/// Builds a not-found [`ProblemDetails`] (`HTTP 404`).
#[must_use]
pub fn not_found(code: &str, detail: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code(code, detail.into()).with_status(404)
}

/// Builds an arithmetic overflow [`ProblemDetails`] (`HTTP 422`).
#[must_use]
pub fn overflow(code: &str, detail: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code(code, detail.into()).with_status(422)
}

/// Builds a forbidden [`ProblemDetails`] (`HTTP 403`).
#[must_use]
pub fn forbidden(code: &str, detail: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code(code, detail.into()).with_status(403)
}
