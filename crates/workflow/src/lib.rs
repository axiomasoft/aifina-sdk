//! Document lifecycle orchestration, posting engine, approval DAGs, capability guards,
//! and scheduled job contracts for AiFina modules (`#![forbid(unsafe_code)]`, zero DB/Tokio).

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod engine;

pub use engine::{DocumentLifecycleEngine, PostedDocumentReceipt};
pub use erp_sdk_workflow;
pub use erp_sdk_workflow::{
    AccumulationDelta, ApprovalGraph, ApprovalInstance, ApprovalNode, DocumentLinkWrite,
    DocumentPostingHook, DocumentStatus, EscalationEvent, InfoRegisterWrite, JobExecutionReceipt,
    JobSchedule, LedgerLeg, OptionalCapabilityGuard, PeriodCloseHook, PostingCommitPlan,
    PostingContext, PostingSide, RegisterSign, ScheduledJobHandler, ScheduledJobSpec, StepState,
    TransitionOutcome, VersionedRecord,
};
