//! Extensible priority-ordered accounting period-close pipeline with precheck predicates
//! and atomic veto rollback.

use std::sync::Arc;

use erp_sdk_core::{BusinessDate, ProblemDetails, TenantCtx, jcs_sha256_hex};
use erp_sdk_ports::BoxFuture;
use serde::{Deserialize, Serialize};

/// Canonical settings key storing the closed-period cutoff date (`YYYY-MM-DD`).
pub const PERIOD_LOCKED_THROUGH_SETTING_KEY: &str = "accounting.period_locked_through";

/// Severity of a pre-close readiness finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    /// Non-waivable error blocking period close.
    Blocker,
    /// Waivable advisory warning requiring explicit digest-bound acknowledgement.
    Warning,
}

/// Single diagnostic item evaluated prior to closing an accounting period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadinessFinding {
    /// Stable machine code identifying the finding.
    pub code: String,
    /// Finding severity (`Blocker` or `Warning`).
    pub severity: FindingSeverity,
    /// Entity kind (`"document"`, `"ledger"`, `"register"`, etc.).
    pub entity_kind: String,
    /// Affected entity ID or key.
    pub entity_id: String,
    /// Operator-readable diagnostic explanation.
    pub message: String,
}

/// Digest-pinned Period-Close Readiness v2 snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodCloseReadinessReport {
    /// Period key (e.g. `"2026-05"`).
    pub period_key: String,
    /// Inclusive cutoff date that will be locked on close.
    pub cutoff_date: BusinessDate,
    /// Findings sorted deterministically by `(severity, code, entity_id)`.
    pub findings: Vec<ReadinessFinding>,
    /// `true` strictly when zero `Blocker` findings remain.
    pub ready_to_close: bool,
    /// Canonical RFC 8785 JCS SHA-256 hex digest of the readiness inputs.
    pub readiness_digest_sha256: String,
}

fn compute_readiness_digest(
    period_key: &str,
    cutoff_date: BusinessDate,
    findings: &[ReadinessFinding],
) -> Result<String, ProblemDetails> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct DigestInput<'a> {
        period_key: &'a str,
        cutoff_date: BusinessDate,
        findings: &'a [ReadinessFinding],
    }
    jcs_sha256_hex(&DigestInput {
        period_key,
        cutoff_date,
        findings,
    })
    .map_err(|e| {
        ProblemDetails::from_code("aifina.accounting.invalid_readiness", e.to_string())
            .with_status(422)
    })
}

/// Evaluates readiness findings into a deterministic, digest-pinned [`PeriodCloseReadinessReport`].
pub fn evaluate_readiness(
    period_key: impl Into<String>,
    cutoff_date: BusinessDate,
    mut findings: Vec<ReadinessFinding>,
) -> Result<PeriodCloseReadinessReport, ProblemDetails> {
    let period_key = period_key.into();
    findings.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.entity_id.cmp(&b.entity_id))
    });
    let ready_to_close = findings
        .iter()
        .all(|f| f.severity != FindingSeverity::Blocker);
    let readiness_digest_sha256 = compute_readiness_digest(&period_key, cutoff_date, &findings)?;
    Ok(PeriodCloseReadinessReport {
        period_key,
        cutoff_date,
        findings,
        ready_to_close,
        readiness_digest_sha256,
    })
}

/// Acknowledges and removes a `Warning` finding only when `expected_digest` matches exactly.
///
/// Rejects stale digests with `409 Conflict` and refuses to waive `Blocker` findings with `422`.
pub fn acknowledge_warning(
    report: &PeriodCloseReadinessReport,
    finding_code: &str,
    expected_digest: &str,
) -> Result<PeriodCloseReadinessReport, ProblemDetails> {
    if report.readiness_digest_sha256 != expected_digest {
        return Err(ProblemDetails::from_code(
            "aifina.accounting.stale_readiness_digest",
            "readiness snapshot changed; refresh preflight before acknowledging warnings",
        )
        .with_status(409));
    }
    if report
        .findings
        .iter()
        .any(|f| f.code == finding_code && f.severity == FindingSeverity::Blocker)
    {
        return Err(ProblemDetails::from_code(
            "aifina.accounting.cannot_waive_blocker",
            format!("blocker finding `{finding_code}` cannot be waived"),
        )
        .with_status(422));
    }
    let remaining: Vec<ReadinessFinding> = report
        .findings
        .iter()
        .filter(|f| !(f.code == finding_code && f.severity == FindingSeverity::Warning))
        .cloned()
        .collect();
    evaluate_readiness(report.period_key.clone(), report.cutoff_date, remaining)
}

/// Shared period-close execution context passed to every registered step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodCloseContext {
    /// Inclusive start date of the closing period.
    pub period_start: BusinessDate,
    /// Inclusive end date of the closing period.
    pub period_end: BusinessDate,
    /// Monotonic close attempt identifier.
    pub close_run_id: String,
    /// Whether this execution is a dry-run simulation.
    pub dry_run: bool,
}

/// Outcome report emitted by a single executed [`PeriodCloseStep`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodCloseStepReport {
    /// Unique step identifier.
    pub step_id: String,
    /// Optional summary emitted by the step.
    pub summary: String,
    /// Number of adjustment entries generated.
    pub entries_emitted: u64,
}

/// Pluggable step participating in the extensible period-close DAG pipeline.
pub trait PeriodCloseStep: Send + Sync {
    /// Stable step identifier.
    fn step_id(&self) -> &str;
    /// Priority (lower runs first).
    fn priority(&self) -> i32;
    /// Optional precheck predicate; returning `Err` vetoes the entire period close.
    fn precheck<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        _period: &'a PeriodCloseContext,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>> {
        Box::pin(async { Ok(()) })
    }
    /// Executes the step inside the caller's atomic close transaction boundary.
    fn execute<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        period: &'a PeriodCloseContext,
    ) -> BoxFuture<'a, Result<PeriodCloseStepReport, ProblemDetails>>;
}

/// Ordered runner executing all prechecks first, then all steps (fail-closed veto).
#[derive(Default)]
pub struct PeriodClosePipeline {
    steps: Vec<Arc<dyn PeriodCloseStep>>,
}

impl PeriodClosePipeline {
    /// Creates an empty pipeline.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a step, rejecting duplicate IDs and keeping deterministic `(priority, step_id)` order.
    pub fn register(&mut self, step: Arc<dyn PeriodCloseStep>) -> Result<(), ProblemDetails> {
        if self.steps.iter().any(|s| s.step_id() == step.step_id()) {
            return Err(ProblemDetails::from_code(
                "aifina.accounting.duplicate_close_step",
                format!("period-close step `{}` already registered", step.step_id()),
            )
            .with_status(409));
        }
        self.steps.push(step);
        self.steps.sort_by(|a, b| {
            a.priority()
                .cmp(&b.priority())
                .then_with(|| a.step_id().cmp(b.step_id()))
        });
        Ok(())
    }

    /// Executes all prechecks first; only if every precheck passes does it execute steps in order.
    pub async fn run(
        &self,
        ctx: &TenantCtx,
        period: &PeriodCloseContext,
    ) -> Result<Vec<PeriodCloseStepReport>, ProblemDetails> {
        for step in &self.steps {
            step.precheck(ctx, period).await?;
        }
        let mut reports = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            reports.push(step.execute(ctx, period).await?);
        }
        Ok(reports)
    }
}
