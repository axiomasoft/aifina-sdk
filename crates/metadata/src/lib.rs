//! Fluent ERP metadata builders and registry for AiFina solutions (`#![forbid(unsafe_code)]`).
//!
//! Wraps `erp-sdk-metadata` with ergonomic builders for catalogs, business documents,
//! accumulation/info/calculation registers, tabular sections, numbering series, permissions,
//! extension patches, Query DSL, schema evolution, and module links.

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
    AccumulationKind, AccumulationRegisterSpec, AggregateSpec, BalanceGuardMode,
    CalculationRegisterSpec, CatalogHierarchyMode, CatalogSpec, CompareOp, DeleteBehavior,
    DiffEntityKind, DocumentMovementsSpec, DocumentSpec, DrilldownTarget, FieldPermissionSpec,
    FieldRef, FieldSpec, FieldType, FilterExpr, FilterValue, InfoRegisterSpec, JoinKind, JoinSpec,
    MetadataBundle, MetadataDiff, MetadataExtensionPatch, MetadataKind, ModuleLinkSpec,
    NumberCollisionPolicy, NumberResetScope, NumberingSeriesSpec, ObjectOperation,
    ObjectPermissionSpec, OrderBySpec, PatchCommandSpec, PatchValidationRule, PrintOutputFormat,
    PrintTemplateSpec, QueryAggregateOp, QueryDslSpec, QuerySourceSpec, ReferenceSpec,
    ReportAggregate, ReportFilterSpec, ReportMeasureSpec, ReportSpec, SchemaChange,
    SchemaEvolutionPlan, SortDirection, TabularSectionSpec, VirtualTableKind,
    apply_extension_patches, diff_bundles, plan_evolution,
};
pub use registry::MetadataRegistry;
