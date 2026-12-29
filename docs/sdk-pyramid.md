# AiFina SDK Pyramid Developer Guide (`docs/sdk-pyramid.md`)

`aifina-sdk` is Layer 2 of the Axioma ERP SDK Pyramid, built strictly on top of Layer 1 (`erp-sdk-{core,ports,authz,runtime,metadata,workflow}`), with **zero** database, PG, SQLite, Axum, Tokio, or `aifina` dependencies.

It gives external and first-party developers a complete **ERP-grade application SDK** to build full verticals (catalogs, documents, tabular parts, accumulation & bitemporal info registers, multi-leg balanced GL postings, Managed Forms 2.0, analytical reports, print forms, approval DAGs, capability guards, and scheduled jobs) without touching host internals.

## Crates (17 Workspace Members)

| Crate | Path | Purpose |
|---|---|---|
| `aifina-sdk-contracts` | `crates/contracts` | Autonomous versioned DTO contracts & docs/MCP index validators. |
| `aifina-sdk-metadata` | `crates/metadata` | Fluent builders for catalogs, documents, accumulation/info/calculation registers, tabular sections, numbering series, module links, and `MetadataRegistry`. |
| `aifina-sdk-domain` | `crates/domain` | Typed IDs (`AccountId`, `AssetId`, `JournalEntryId`, `TaxId`), shared problem codes, and 15 tenant-scoped fail-closed domain ports. |
| `aifina-sdk-ledger` | `crates/ledger` | Full pure general-ledger engine moved from `aifina/crates/ledger` (~33k LOC: `domain`, `application`, `ports`, CoA profiles, BLAKE3 dimensions, FX, settlement, period close DAG, late posting). |
| `aifina-sdk-accounting` | `crates/accounting` | Pure fixed-asset depreciation & `i128` 18-dp lease discounting engines moved from `aifina/crates/assets`, plus unified re-export of `aifina_sdk_ledger::{application,domain,ports}`. |
| `aifina-sdk-inventory` | `crates/inventory` | Pure FIFO/LIFO/weighted-average costing, lots, reserves, stocktake, and procurement rules. |
| `aifina-sdk-documents` | `crates/documents` | Pure document lifecycle state-machine, derivation engine, flow graph, hook pipeline, plus moved pure `model`, `scaled_qty_price`, `posting`, `handoff`, `archive::retention_policy`, and pure `ocr/*` helpers. |
| `aifina-sdk-treasury` | `crates/treasury` | Full pure treasury engine moved from `aifina/crates/treasury` (~8.9k LOC: `bdds_guard`, `budget_limits`, `execution_limit_guard`, `calendar_deferral`, `forecast/*`, `financial_contracts`, `reconciler`, `statement_import`) with unified checked `BddsBudgetGuard`. |
| `aifina-sdk-tax-core` | `crates/tax-core` | Full pure jurisdiction-agnostic tax engine moved from `aifina/crates/tax` (~7.5k LOC: `domain`, `application`, `ports`, bounded CEL via `default-features = false`, TUF trust, `TaxPackHook`). |
| `aifina-sdk-reporting` | `crates/reporting` | Pure analytical reporting engine moved from `aifina/crates/analytics` (~5.5k LOC: `cfo_whatif`, `consolidation*`, `drilldown`, `osv_before_after_simulator`, `planner`, `reports`, `rollup`, `security`, `turnover`). |
| `aifina-sdk-forms` | `crates/forms` | Strongly-typed Managed Forms 2.0 (`axioma.ui/v2`) builders, plus `ReportDefinitionBuilder` and `PrintTemplateBuilder`. |
| `aifina-sdk-workflow` | `crates/workflow` | `DocumentLifecycleEngine`, approval DAGs, capability guards, scheduled jobs, and period-close hooks. |
| `aifina-sdk-wasm-guest` | `crates/wasm-guest` | `#![no_std]` + `alloc` zero-float guest SDK for `.wasm` posting plugins (`aifina:sdk@1.0.0`). |
| `aifina-sdk` | `crates/sdk` | Single-entry facade: `AifinaModuleBuilder`, `AifinaHost`, `prelude`, canonical slots/nav/persona/entitlement catalogs, DI `ExtensionPoint<T>`. |
| `aifina-sdk-testing` | `crates/testing` | Full in-memory ERP sandbox implementing all 15 domain ports, `TestHost`, `seed_standard_erp_world`, and conformance assertions. |
| `aifina-sdk-client` | `clients/aifina-sdk-client` | Contract-matched HTTP client decoders. |
| `aifina-sdk-kit` | `crates/kit` | Reproducible kit packager, staged installer, and rollback CLI. |

## Reference Examples

```bash
# Compact extension module example
cargo run -p aifina-sdk --example credit_limit_module

# Flagship ERP vertical: catalog -> document -> approval DAG -> VAT -> balanced GL -> stock & price registers -> print PDF -> red-storno
cargo run -p aifina-sdk --example procurement_solution

# Mini-ERP vertical exercised end-to-end across SQLite and PG19 FORCE RLS
cargo run -p aifina-sdk --example mini_erp

# End-to-end ERP sandbox & conformance test suite
cargo test -p aifina-sdk-testing
```

## Non-Negotiable Rules

- Use `Money` with checked arithmetic only (`0` floats, `0` `saturating_add`/`saturating_sub`).
- Never accept `org_id`, `tenant_id`, `actor_id`, or `policy_epoch` in command payloads or UI contribution schemas.
- Bind every navigation item, route, search source, report, print template, and UI slot contribution to explicit `AccessRequirement` rules.
- Treat `OutcomeState::UnknownOutcome` as mandatory reconciliation via receipt lookup, never blind retry.
