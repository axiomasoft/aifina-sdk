//! Extensible priority-ordered accounting period-close pipeline with precheck predicates
//! and atomic veto rollback.

use std::sync::Arc;

use erp_sdk_core::{BusinessDate, ProblemDetails, TenantCtx};
use erp_sdk_ports::BoxFuture;
use serde::{Deserialize, Serialize};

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
