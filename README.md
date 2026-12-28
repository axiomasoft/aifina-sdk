# aifina-sdk

Applied ERP Application SDK for the AiFina ecosystem (`publish = false`, `#![forbid(unsafe_code)]`, zero DB/PG/SQLite/Axum/Tokio runtime dependencies).

## Architecture & Pins

- **Layer 1 base:** [`axiomasoft/erp-sdk`](https://github.com/axiomasoft/erp-sdk) pinned in `Cargo.toml` (`default-features = false`).
- **Layer 3 host runtime:** [`axiomasoft/aifina`](https://github.com/axiomasoft/aifina) (Dual-DB PG19 `FORCE RLS` + encrypted SQLite 3.54 `STRICT`, 9-barrier HTTP/MCP/WS pipeline, Typst/XLSX renderer, Wasmtime host, Vue UI).
- **Zero-duplication & purity invariants:** no `sqlx`, `rusqlite`, `axum`, `tokio`, `aifina-*`, or `airesto-*` dependencies in the SDK crates; zero `f32`/`f64` floats; checked integer/rational money arithmetic (`Money`, `QtyMicro`, `RationalRate`).

## Workspace Layout (16 crates)

| Crate | Path | Purpose |
| --- | --- | --- |
| `aifina-sdk-contracts` | `crates/contracts/` | Pure DTOs & contract schemas re-exporting `erp-sdk-core` |
| `aifina-sdk-metadata` | `crates/metadata/` | Fluent builders for catalogs (hierarchy, `owner_catalog`), documents, accumulation/info/calculation registers, `MetadataExtensionPatch`, `MetadataRegistry` |
| `aifina-sdk-domain` | `crates/domain/` | Tenant-scoped domain ports, atomic `DomainTx` / `PostingTransaction`, ecosystem ports (MCP, HITL, PII Vault, WORM, import, webhooks, search, WS, holdings) |
| `aifina-sdk-accounting` | `crates/accounting/` | Chart of accounts, dimension interning, FX conversion/revaluation, balanced posting templates, `PeriodClosePipeline`, asset depreciation & lease math |
| `aifina-sdk-inventory` | `crates/inventory/` | Lots, reservations, stocktake variance/SoD, pluggable `CostingStrategy` (`FIFO`, `LIFO`, `WeightedAverage`, `SpecificLot`) |
| `aifina-sdk-documents` | `crates/documents/` | Document lifecycle state machine, `DocumentDerivationEngine`, `DocumentFlowGraph`, `DocumentHookPipeline` |
| `aifina-sdk-treasury` | `crates/treasury/` | Budget limit & BDDS guard policies, calendar deferral, categorization rule engine, bounded subset-sum reconciliation matcher |
| `aifina-sdk-tax-core` | `crates/tax-core/` | Country-agnostic tax regimes, brackets, `TaxPackHook`, tax registers & amendment deltas |
| `aifina-sdk-reporting` | `crates/reporting/` | Analytical `ReportSchema`, HMAC-signed `DrilldownUri`, `WhatIfOverlay`, `PrintTemplateContract` |
| `aifina-sdk-forms` | `crates/forms/` | Typed UI builders (`FormBuilder`, `ListViewBuilder`, `DocumentJournalBuilder`, `DashboardBuilder`, `PrintTemplateBuilder`, `ReportDefinitionBuilder`, `UiRuleExpr`) |
| `aifina-sdk-workflow` | `crates/workflow/` | `DocumentLifecycleEngine`, `PostingCommitPlan`, acyclic `ApprovalGraph`, `ScheduledJobHandler`, `PeriodCloseHook` |
| `aifina-sdk` | `crates/sdk/` | Single developer facade (`AifinaModuleBuilder`, `AifinaHost`, `prelude`, canonical slots/nav/personas/entitlements, DI overrides) |
| `aifina-sdk-testing` | `crates/testing/` | In-memory sandbox, `TestHost`, fixtures, conformance assertions, backend-agnostic `run_domain_ports_compliance_suite` |
| `aifina-sdk-kit` | `crates/kit/` | Reproducible kit packager, staged installer & rollback CLI |
| `aifina-sdk-wasm-guest` | `crates/wasm-guest/` | `#![no_std]` + `alloc` helper crate for zero-float `aifina:sdk/plugin@1.0.0` WASM plugins |
| `aifina-sdk-client` | `clients/aifina-sdk-client/` | Contract-matched HTTP client |

## Reference Examples

- `crates/sdk/examples/mini_erp.rs` — full trade & production reference solution (`cargo run --example mini_erp`)
- `crates/sdk/examples/procurement_solution.rs` — procurement & warehouse receipt (`cargo run --example procurement_solution`)
- `crates/sdk/examples/credit_limit_module.rs` — credit limit extension (`cargo run --example credit_limit_module`)
- `examples/wasm_posting_plugin/` — standalone `wasm32-wasip2` zero-float posting hook plugin (excluded from workspace)

## Documentation

- [Developer Guide](docs/developer-guide.md) — complete guide from 15-minute quick start to WASM plugins & reference tables
- [Extraction Matrix](docs/extraction-matrix.md) — module-by-module ownership map across `erp-sdk`, `aifina-sdk`, and `aifina`
- [SDK Pyramid](docs/sdk-pyramid.md) — Layer 2 architecture overview

## Verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo run --example mini_erp
cargo run --example procurement_solution
cargo run --example credit_limit_module
cargo test --workspace --exclude aifina-sdk-contracts
cargo test -p aifina-sdk-contracts --lib
```
