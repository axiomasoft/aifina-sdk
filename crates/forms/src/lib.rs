//! Strongly-typed Managed Forms 2.0 (`axioma.ui/v2`), report, and print template builders
//! for AiFina modules (`#![forbid(unsafe_code)]`, zero DB/Axum/Tokio dependencies).

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod builders;
pub mod reporting;
pub mod views;

pub use builders::{
    BuiltForm, DataGridBuilder, FieldBuilder, FormBuilder, SectionBuilder, TabularSectionBuilder,
    ToolbarBuilder,
};
pub use erp_sdk_metadata::forms::{
    UiActionEmphasis, UiActionSpec, UiFieldKind, UiFormDocument, UiGridColumn, UiNode,
};
pub use erp_sdk_metadata::reporting::{
    PrintOutputFormat, PrintTemplateSpec, ReportAggregate, ReportFilterSpec, ReportMeasureSpec,
    ReportSpec,
};
pub use reporting::{PrintTemplateBuilder, ReportDefinitionBuilder};
pub use views::{
    BuiltDashboard, BuiltDocumentJournal, BuiltListView, DashboardBuilder, DashboardWidgetSpec,
    DocumentJournalBuilder, ListViewBuilder, LookupPickerSpec, UiRuleExpr,
};
