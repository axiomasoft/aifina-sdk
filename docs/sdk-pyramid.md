# AiFina SDK Pyramid Developer Guide (`docs/sdk-pyramid.md`)

`aifina-sdk` is Layer 2 of the Axioma ERP SDK Pyramid, built strictly on top of Layer 1 (`erp-sdk-{core,ports,authz,runtime,metadata,workflow}`), with **zero** database, PG, SQLite, Axum, Tokio, or `aifina` dependencies.

It gives external and first-party developers a complete **1C:Enterprise-grade application SDK** to build full verticals (catalogs, documents, tabular parts, accumulation & bitemporal info registers, multi-leg balanced GL postings, Managed Forms 2.0, reports, print forms, approval DAGs, capability guards, and scheduled jobs) without touching host internals.

## Crates (9 Workspace Members)

| Crate | Path | Purpose |
|---|---|---|
| `aifina-sdk-metadata` | `crates/metadata` | Fluent builders for catalogs, documents, accumulation/info/calculation registers, tabular sections, numbering series, module links, and `MetadataRegistry`. |
| `aifina-sdk-domain` | `crates/domain` | Typed IDs and 15 tenant-scoped, fail-closed domain ports (`OrgDirectoryPort`, `PartyDirectoryPort`, `StockCatalogPort`, `AccountPlanPort`, `CurrencyRatePort`, `CustomCatalogPort`, `DocumentStorePort`, `LedgerPostingPort`, `AccumulationRegisterPort`, `InfoRegisterPort`, `TaxCalculationPort`, `TreasuryPort`, `AssetDirectoryPort`, `ReportQueryPort`, `PrintFormPort`). |
| `aifina-sdk-forms` | `crates/forms` | Strongly-typed Managed Forms 2.0 (`axioma.ui/v2`) builders (`FormBuilder`, `SectionBuilder`, `FieldBuilder`, `TabularSectionBuilder`, `DataGridBuilder`, `ToolbarBuilder`), plus `ReportDefinitionBuilder` and `PrintTemplateBuilder`. |
| `aifina-sdk-workflow` | `crates/workflow` | `DocumentLifecycleEngine` orchestrating validation, priority-ordered `DocumentPostingHook`s, multi-leg balanced GL postings, accumulation/info register updates, document links, events, and exact reversals; re-exports `ApprovalGraph`, `ApprovalInstance`, `OptionalCapabilityGuard`, `ScheduledJobHandler`, `PeriodCloseHook`. |
| `aifina-sdk` | `crates/sdk` | Single-entry facade: `AifinaModuleBuilder`, `AifinaHost` (`metadata_snapshot`, `lifecycle_engine`, typed DI accessors for all 15 domain ports + 6 bridge facades), `prelude`, canonical `AifinaSlot` / `AifinaNavGroup` / `AifinaPersona` / `AifinaEntitlementSlot`, DI `ExtensionPoint<T>` & `AifinaRuntimeConfig`. |
| `aifina-sdk-testing` | `crates/testing` | Full in-memory 1C sandbox implementing all 15 domain ports (checked `Debit == Credit` GL, `BalanceGuard` negative-stock rejection, bitemporal `slice_last`/`slice_first`), `TestHost`, `seed_standard_erp_world`, and conformance assertions. |
| `aifina-sdk-contracts` | `crates/contracts` | Autonomous versioned DTO contracts & docs/MCP index validators. |
| `aifina-sdk-client` | `clients/aifina-sdk-client` | Contract-matched HTTP client decoders. |
| `aifina-sdk-kit` | `crates/kit` | Reproducible kit packager, staged installer, and rollback CLI. |

## Reference Examples

```bash
# Compact extension module example
cargo run -p aifina-sdk --example credit_limit_module

# Flagship 1C-grade vertical: catalog -> document -> approval DAG -> VAT -> Dt 41.01 + Dt 19.03 = Ct 60.01 -> stock & price registers -> print PDF -> red-storno
cargo run -p aifina-sdk --example procurement_solution

# End-to-end 1C sandbox & conformance test suite
cargo test -p aifina-sdk-testing
```

## Non-Negotiable Rules

- Use `Money` with checked arithmetic only (`0` floats, `0` `saturating_add`/`saturating_sub`).
- Never accept `org_id`, `tenant_id`, `actor_id`, or `policy_epoch` in command payloads or UI contribution schemas.
- Bind every navigation item, route, search source, report, print template, and UI slot contribution to explicit `AccessRequirement` rules.
- Treat `OutcomeState::UnknownOutcome` as mandatory reconciliation via receipt lookup, never blind retry.
