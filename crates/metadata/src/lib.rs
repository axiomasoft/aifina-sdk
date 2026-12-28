//! Fluent 1C-grade metadata builders and registry for AiFina solutions (`#![forbid(unsafe_code)]`).
//!
//! Wraps `erp-sdk-metadata` with ergonomic builders for catalogs, business documents,
//! accumulation/info/calculation registers, tabular sections, numbering series, and module links.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod builders;
pub mod registry;

pub use builders::{
    AccumulationRegisterBuilder, CalculationRegisterBuilder, CatalogBuilder, DocumentBuilder,
    InfoRegisterBuilder, TabularSectionBuilder, field_bool, field_date, field_enum, field_int,
    field_money, field_qty, field_ref, field_text,
};
pub use erp_sdk_metadata;
pub use erp_sdk_metadata::{
    AccumulationKind, AccumulationRegisterSpec, BalanceGuardMode, CalculationRegisterSpec,
    CatalogSpec, DocumentSpec, FieldSpec, FieldType, InfoRegisterSpec, MetadataBundle,
    MetadataKind, ModuleLinkSpec, NumberResetScope, NumberingSeriesSpec, PrintOutputFormat,
    PrintTemplateSpec, ReportAggregate, ReportFilterSpec, ReportMeasureSpec, ReportSpec,
    TabularSectionSpec,
};
pub use registry::MetadataRegistry;
