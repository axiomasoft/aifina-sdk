//! Pure accounting, chart-of-accounts, analytical dimension interning, exact-rational FX,
//! balanced double-entry posting, reversal, extensible period-close pipeline, fixed-asset
//! depreciation, and `i128` 18-decimal-place lease discounting engines.
//! Strictly zero DB/HTTP/Tokio dependencies and zero floating-point arithmetic.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub use aifina_sdk_ledger;
pub use aifina_sdk_ledger::{application, domain, ports};
pub mod assets;
pub mod coa;
pub mod fx;
pub mod lease;
pub mod period_close;
pub mod posting;

pub use assets::{
    AssetDepreciationMethod, AssetDepreciationPeriodEntry, AssetScheduleInput, FIXED_SCALE_18,
    LeaseCashFlow, depreciate_period, mul_div_i128, present_value_act365,
};
pub use coa::{
    AccountKindSpec, AccountPlanEntry, ChartOfAccountsProfile, DimensionTuple,
    canonical_dimension_digest_hex,
};
pub use fx::{FxConversionResult, FxRevaluationEntry, convert_currency, revalue_monetary_balance};
pub use period_close::{
    PeriodCloseContext, PeriodClosePipeline, PeriodCloseStep, PeriodCloseStepReport,
};
pub use posting::{
    BalancedJournalDraft, JournalLineSpec, PostingTemplate, build_reversal_legs,
    validate_balanced_legs,
};
