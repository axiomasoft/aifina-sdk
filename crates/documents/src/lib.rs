//! Pure document lifecycle state-machine, declarative derivation engine (`SourceDoc -> TargetDoc`),
//! `DocumentFlowGraph`, and ordered `DocumentHookPipeline`. Strictly zero DB/HTTP/Tokio deps.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod archive;
pub mod handoff;
pub mod model;
pub mod ocr;
pub mod posting;
pub mod scaled_qty_price;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use erp_sdk_core::{BusinessDate, ProblemDetails, QtyMicro, TenantCtx};
use erp_sdk_ports::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Canonical extended lifecycle state for business documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentLifecycleState {
    /// Editable draft.
    Draft,
    /// Submitted to approval workflow.
    InApproval,
    /// Approved and ready to post.
    Approved,
    /// Posted to ledger/registers.
    Posted,
    /// Cancelled before posting.
    Cancelled,
    /// Reversed after posting.
    Reversed,
    /// Superseded by an amended revision.
    Superseded,
}

impl DocumentLifecycleState {
    /// Returns `true` if transitioning from `self` to `next` is valid.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Draft,
                Self::InApproval | Self::Approved | Self::Posted | Self::Cancelled
            ) | (
                Self::InApproval,
                Self::Approved | Self::Draft | Self::Cancelled
            ) | (Self::Approved, Self::Posted | Self::Draft | Self::Cancelled)
                | (Self::Posted, Self::Reversed | Self::Superseded)
        )
    }

    /// Performs a checked state transition.
    pub fn transition(self, next: Self) -> Result<Self, ProblemDetails> {
        if !self.can_transition_to(next) {
            return Err(ProblemDetails::from_code(
                "aifina.documents.illegal_transition",
                format!("illegal document transition {self:?} -> {next:?}"),
            )
            .with_status(409));
        }
        Ok(next)
    }
}

/// Checks whether `economic_date` falls strictly after a closed-period cutoff date.
pub fn check_period_open(
    economic_date: BusinessDate,
    closed_through: Option<BusinessDate>,
) -> Result<(), ProblemDetails> {
    if let Some(cutoff) = closed_through
        && economic_date <= cutoff
    {
        return Err(ProblemDetails::from_code(
            "aifina.documents.period_closed",
            format!("document date {economic_date} falls in closed period (<= {cutoff})"),
        )
        .with_status(409));
    }
    Ok(())
}

/// Declarative mapping rule deriving a target document from a source document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivationRule {
    /// Source document kind (e.g. `"mini_erp.purchase_order"`).
    pub source_kind: String,
    /// Target document kind (e.g. `"mini_erp.goods_receipt"`).
    pub target_kind: String,
    /// Header field mappings `(source_field, target_field)`.
    pub header_map: Vec<(String, String)>,
    /// Line field mappings `(source_col, target_col)`.
    pub line_map: Vec<(String, String)>,
    /// Quantity column key used for partial/full close tracking.
    pub qty_field: String,
}

/// Derived line item paired with remaining open quantity tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivedDocumentDraft {
    /// Originating source document ID.
    pub source_id: String,
    /// Originating source document kind.
    pub source_kind: String,
    /// Target document kind.
    pub target_kind: String,
    /// Mapped header object.
    pub header: Value,
    /// Mapped line items.
    pub lines: Vec<Value>,
}

/// Directed edge inside a [`DocumentFlowGraph`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowEdge {
    /// Source document ID.
    pub from_id: String,
    /// Source document kind.
    pub from_kind: String,
    /// Derived target document ID.
    pub to_id: String,
    /// Target document kind.
    pub to_kind: String,
    /// Relation name (e.g. `"derived_from"`).
    pub relation: String,
}

/// Acyclic traceability graph across chains of derived documents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentFlowGraph {
    /// Directed parent-to-child edges.
    pub edges: Vec<FlowEdge>,
}

impl DocumentFlowGraph {
    /// Adds a directed edge, rejecting self-loops and cycles.
    pub fn add_edge(&mut self, edge: FlowEdge) -> Result<(), ProblemDetails> {
        if edge.from_id == edge.to_id {
            return Err(invalid("document flow self-loop is forbidden"));
        }
        if self.is_reachable(&edge.to_id, &edge.from_id) {
            return Err(invalid(format!(
                "adding flow edge {} -> {} would create a cycle",
                edge.from_id, edge.to_id
            )));
        }
        if !self.edges.contains(&edge) {
            self.edges.push(edge);
        }
        Ok(())
    }

    /// Returns direct children derived from `doc_id`.
    #[must_use]
    pub fn children_of(&self, doc_id: &str) -> Vec<&FlowEdge> {
        self.edges.iter().filter(|e| e.from_id == doc_id).collect()
    }

    /// Returns direct parents from which `doc_id` was derived.
    #[must_use]
    pub fn parents_of(&self, doc_id: &str) -> Vec<&FlowEdge> {
        self.edges.iter().filter(|e| e.to_id == doc_id).collect()
    }

    fn is_reachable(&self, start: &str, goal: &str) -> bool {
        let mut stack = vec![start];
        let mut visited = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if cur == goal {
                return true;
            }
            if !visited.insert(cur) {
                continue;
            }
            for e in self.edges.iter().filter(|e| e.from_id == cur) {
                stack.push(e.to_id.as_str());
            }
        }
        false
    }
}

/// Stateless engine deriving target document drafts from source documents using [`DerivationRule`]s.
#[derive(Debug, Default)]
pub struct DocumentDerivationEngine {
    rules: BTreeMap<(String, String), DerivationRule>,
}

impl DocumentDerivationEngine {
    /// Creates an empty derivation engine.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a derivation mapping rule.
    pub fn register_rule(&mut self, rule: DerivationRule) -> Result<(), ProblemDetails> {
        if rule.source_kind.trim().is_empty() || rule.target_kind.trim().is_empty() {
            return Err(invalid(
                "derivation source_kind and target_kind must be non-empty",
            ));
        }
        self.rules
            .insert((rule.source_kind.clone(), rule.target_kind.clone()), rule);
        Ok(())
    }

    /// Derives a target draft from `source_header` and `source_lines` using optional partial close quantities.
    pub fn derive(
        &self,
        source_id: &str,
        source_kind: &str,
        target_kind: &str,
        source_header: &Value,
        source_lines: &[Value],
        already_closed_qty: &[QtyMicro],
    ) -> Result<DerivedDocumentDraft, ProblemDetails> {
        let rule = self
            .rules
            .get(&(source_kind.to_owned(), target_kind.to_owned()))
            .ok_or_else(|| {
                ProblemDetails::from_code(
                    "aifina.documents.no_derivation_rule",
                    format!("no derivation rule registered for {source_kind} -> {target_kind}"),
                )
                .with_status(404)
            })?;
        let mut header_map = serde_json::Map::new();
        if let Some(obj) = source_header.as_object() {
            for (src, dst) in &rule.header_map {
                if let Some(v) = obj.get(src) {
                    header_map.insert(dst.clone(), v.clone());
                }
            }
        }
        let mut out_lines = Vec::new();
        for (idx, line) in source_lines.iter().enumerate() {
            let Some(obj) = line.as_object() else {
                continue;
            };
            let src_qty = obj
                .get(&rule.qty_field)
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let closed = already_closed_qty
                .get(idx)
                .copied()
                .unwrap_or(QtyMicro(0))
                .raw();
            let remaining = src_qty
                .checked_sub(closed)
                .ok_or_else(|| invalid("partial close quantity overflow"))?;
            if remaining <= 0 {
                continue;
            }
            let mut dst_obj = serde_json::Map::new();
            for (src, dst) in &rule.line_map {
                if let Some(v) = obj.get(src) {
                    dst_obj.insert(dst.clone(), v.clone());
                }
            }
            dst_obj.insert(rule.qty_field.clone(), Value::from(remaining));
            out_lines.push(Value::Object(dst_obj));
        }
        if out_lines.is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.documents.already_fully_derived",
                format!("all lines of `{source_id}` are already closed"),
            )
            .with_status(409));
        }
        Ok(DerivedDocumentDraft {
            source_id: source_id.to_owned(),
            source_kind: source_kind.to_owned(),
            target_kind: target_kind.to_owned(),
            header: Value::Object(header_map),
            lines: out_lines,
        })
    }
}

/// Ordered hook phase executed during document validation, posting, and unposting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DocumentHookStage {
    /// Before field validation.
    BeforeValidate,
    /// Before ledger/register posting.
    BeforePost,
    /// Movement synthesis stage.
    BuildMovements,
    /// After successful posting commit.
    AfterPost,
    /// Before reversal/unposting.
    BeforeUnpost,
}

/// Callback participating in [`DocumentHookPipeline`].
pub trait DocumentStageHook: Send + Sync {
    /// Stable hook ID.
    fn hook_id(&self) -> &str;
    /// Stage executed at.
    fn stage(&self) -> DocumentHookStage;
    /// Priority (lower runs first).
    fn priority(&self) -> i32;
    /// Document kind pattern (`"*"` or exact kind).
    fn doc_kind(&self) -> &str;
    /// Executes the hook against `doc_payload`.
    fn execute<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        doc_payload: &'a mut Value,
    ) -> BoxFuture<'a, Result<(), ProblemDetails>>;
}

/// Deterministic ordered pipeline invoking [`DocumentStageHook`]s for a lifecycle stage.
#[derive(Default)]
pub struct DocumentHookPipeline {
    hooks: Vec<Arc<dyn DocumentStageHook>>,
}

impl DocumentHookPipeline {
    /// Creates an empty pipeline.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a hook sorted by `(stage, priority, hook_id)`.
    pub fn register(&mut self, hook: Arc<dyn DocumentStageHook>) -> Result<(), ProblemDetails> {
        if self.hooks.iter().any(|h| h.hook_id() == hook.hook_id()) {
            return Err(ProblemDetails::from_code(
                "aifina.documents.duplicate_hook",
                format!("hook `{}` already registered", hook.hook_id()),
            )
            .with_status(409));
        }
        self.hooks.push(hook);
        self.hooks.sort_by(|a, b| {
            a.stage()
                .cmp(&b.stage())
                .then_with(|| a.priority().cmp(&b.priority()))
                .then_with(|| a.hook_id().cmp(b.hook_id()))
        });
        Ok(())
    }

    /// Runs all hooks registered for `stage` matching `doc_kind`.
    pub async fn run_stage(
        &self,
        stage: DocumentHookStage,
        doc_kind: &str,
        ctx: &TenantCtx,
        doc_payload: &mut Value,
    ) -> Result<(), ProblemDetails> {
        for hook in &self.hooks {
            if hook.stage() == stage && (hook.doc_kind() == "*" || hook.doc_kind() == doc_kind) {
                hook.execute(ctx, doc_payload).await?;
            }
        }
        Ok(())
    }
}

fn invalid(msg: impl ToString) -> ProblemDetails {
    ProblemDetails::from_code("aifina.validation.invalid_payload", msg.to_string()).with_status(400)
}

/// Monetary line input validated against document header total using checked arithmetic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentLineAmountInput {
    /// Line identifier or index tag.
    pub line_ref: String,
    /// Net amount excluding tax.
    pub net: erp_sdk_core::Money,
    /// Tax amount for this line.
    pub tax: erp_sdk_core::Money,
}

/// Sums line `(net + tax)` amounts with strict currency parity and confirms equality with `expected_total`.
pub fn validate_line_amounts(
    lines: &[DocumentLineAmountInput],
    expected_total: erp_sdk_core::Money,
) -> Result<erp_sdk_core::Money, ProblemDetails> {
    if lines.is_empty() {
        return Err(invalid("document must contain at least one line"));
    }
    let mut sum = erp_sdk_core::Money::zero(expected_total.currency);
    for line in lines {
        if line.net.currency != expected_total.currency
            || line.tax.currency != expected_total.currency
        {
            return Err(ProblemDetails::from_code(
                "aifina.money.currency_mismatch",
                format!("line `{}` currency does not match document total currency", line.line_ref),
            )
            .with_status(422));
        }
        let line_gross = line
            .net
            .checked_add(line.tax)
            .map_err(|e| invalid(format!("line `{}` overflow: {e}", line.line_ref)))?;
        sum = sum
            .checked_add(line_gross)
            .map_err(|e| invalid(format!("document total overflow: {e}")))?;
    }
    if sum != expected_total {
        return Err(ProblemDetails::from_code(
            "aifina.documents.total_mismatch",
            format!(
                "sum of lines ({}) does not equal document header total ({})",
                sum.minor, expected_total.minor
            ),
        )
        .with_status(422));
    }
    Ok(sum)
}

/// Revision-pinned review handoff state between preparer and approver/chief accountant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DraftHandoffState {
    /// Editable draft not yet submitted.
    Draft,
    /// Submitted for review at pinned `revision`.
    SubmittedForReview {
        /// Document revision pinned at submit time.
        revision: u32,
    },
    /// Returned for correction with an explicit reason at pinned `revision`.
    ReturnedForFix {
        /// Document revision that was reviewed.
        revision: u32,
        /// Reviewer explanation.
        reason: String,
    },
    /// Accepted for posting at pinned `revision`.
    Accepted {
        /// Accepted document revision.
        revision: u32,
    },
}

impl DraftHandoffState {
    /// Submits a draft at `revision` for review.
    pub fn submit(self, revision: u32) -> Result<Self, ProblemDetails> {
        match self {
            Self::Draft | Self::ReturnedForFix { .. } => Ok(Self::SubmittedForReview { revision }),
            _ => Err(ProblemDetails::from_code(
                "aifina.documents.illegal_handoff",
                "only Draft or ReturnedForFix documents may be submitted for review",
            )
            .with_status(409)),
        }
    }

    /// Returns a submitted document for fix, enforcing exact revision match.
    pub fn return_for_fix(
        self,
        expected_revision: u32,
        reason: impl Into<String>,
    ) -> Result<Self, ProblemDetails> {
        match self {
            Self::SubmittedForReview { revision } if revision == expected_revision => {
                Ok(Self::ReturnedForFix {
                    revision,
                    reason: reason.into(),
                })
            }
            Self::SubmittedForReview { .. } => Err(ProblemDetails::from_code(
                "aifina.conflict.revision_mismatch",
                "draft revision changed since submission",
            )
            .with_status(409)),
            _ => Err(ProblemDetails::from_code(
                "aifina.documents.illegal_handoff",
                "only SubmittedForReview documents may be returned for fix",
            )
            .with_status(409)),
        }
    }

    /// Accepts a submitted document for posting, enforcing exact revision match.
    pub fn accept(self, expected_revision: u32) -> Result<Self, ProblemDetails> {
        match self {
            Self::SubmittedForReview { revision } if revision == expected_revision => {
                Ok(Self::Accepted { revision })
            }
            Self::SubmittedForReview { .. } => Err(ProblemDetails::from_code(
                "aifina.conflict.revision_mismatch",
                "draft revision changed since submission",
            )
            .with_status(409)),
            _ => Err(ProblemDetails::from_code(
                "aifina.documents.illegal_handoff",
                "only SubmittedForReview documents may be accepted",
            )
            .with_status(409)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lifecycle_derivation_and_cycle_free_flow_graph() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            DocumentLifecycleState::Draft.transition(DocumentLifecycleState::Posted)?,
            DocumentLifecycleState::Posted
        );
        assert!(
            DocumentLifecycleState::Posted
                .transition(DocumentLifecycleState::Draft)
                .is_err()
        );

        let mut engine = DocumentDerivationEngine::new();
        engine.register_rule(DerivationRule {
            source_kind: "po".to_owned(),
            target_kind: "gr".to_owned(),
            header_map: vec![("supplier".to_owned(), "supplier".to_owned())],
            line_map: vec![("sku".to_owned(), "sku".to_owned())],
            qty_field: "qty_micro".to_owned(),
        })?;
        let derived = engine.derive(
            "doc_1",
            "po",
            "gr",
            &json!({"supplier": "pty_1"}),
            &[json!({"sku": "A", "qty_micro": 10_000_000})],
            &[QtyMicro(4_000_000)],
        )?;
        assert_eq!(derived.lines[0]["qty_micro"], 6_000_000);

        let mut graph = DocumentFlowGraph::default();
        graph.add_edge(FlowEdge {
            from_id: "d1".to_owned(),
            from_kind: "po".to_owned(),
            to_id: "d2".to_owned(),
            to_kind: "gr".to_owned(),
            relation: "derived_from".to_owned(),
        })?;
        assert!(
            graph
                .add_edge(FlowEdge {
                    from_id: "d2".to_owned(),
                    from_kind: "gr".to_owned(),
                    to_id: "d1".to_owned(),
                    to_kind: "po".to_owned(),
                    relation: "cycle".to_owned(),
                })
                .is_err()
        );
        Ok(())
    }
}
