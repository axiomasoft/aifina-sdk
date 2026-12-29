//! Pure general-ledger domain primitives, Chart of Accounts types, hybrid analytical
//! dimensions, journal structures, settlement enums, and period-close input models.
//!
//! Strictly `#![forbid(unsafe_code)]`, zero floating-point arithmetic, zero DB/HTTP/Tokio deps,
//! and zero country-specific rule hardcodes.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod application;
pub mod coa;
pub mod dimensions;
pub mod domain;
pub mod journal;
pub mod month_close;
pub mod ports;
pub mod settlement;

pub use coa::{
    AccountClass, AccountKind, AccountVersion, BookScope, FxRevalMode, LegInput, LegSide,
    ReportingRole,
};
pub use dimensions::{
    CanonicalDimensionSet, DimCode, DimensionRegistry, DimensionSchema, ExtraDimTypeCode,
    HotDimensionSlots, HotSlotCode, InternedDimensionSet, MAX_EXTRA_DIMENSIONS,
    canonicalize_extra_dimensions, verify_conflict_bytes_match, verify_dimension_set_bijection,
};
pub use journal::ReconBridgeCode;
pub use month_close::{
    AssetScheduleInput, BalanceNature, DeferredTaxObjectInput, TaxRecognitionChannel,
};
pub use settlement::{
    AllocationMode, FxSettlementMode, OpenItemKind, OpenItemStatus, PeriodLockState, ReclassPolicy,
    SettlementBatchKind, SettlementLegRole, SettlementSide, TaxPeriodLockState, VatSheetKind,
};
