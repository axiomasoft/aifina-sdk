# Zero-Duplication Extraction Matrix (`aifina` → `erp-sdk` / `aifina-sdk`)

> **Physical Deduplication Completed (`feat/sdk-platform-overhaul`):**
> - `axiomasoft/erp-sdk` final SHA: `566fd3b2f120630af99c66054b5a91832f04d136` (Stage 1 extracted universal `authz`, `org/pii_vault`, `render`, `schema-gen`, `studio`; Stage 7 confirmed 0 breaking changes for `airesto`/`airesto-sdk`).
> - **Total physically deleted from 11 target `aifina` crates:** `152,596` → `76,272` `src/` LOC (`git diff --numstat 92833322..HEAD`: `+1,845 / -78,143`, net **`-76,298` LOC**).
> - Zero fake `pub use aifina_sdk_* as sdk_*;` re-exports remain in `aifina/crates/`.
> - **Summary per crate:** `authz` (`-1,389`), `org` (`-3,164`), `render` (`-2,679`), `schema-gen` (`-2,249`), `studio` (`-6,407`), `assets` (`-2,236`), `analytics` (`-5,551`), `treasury` (`-8,853`), `tax` (`-7,453`), `ledger` (`-34,842`), `docs` (`-1,475`).
>
> Baseline `origin/main` SHAs captured at Section 0 start:
> - `axiomasoft/erp-sdk`: `96b3dfade4f550abc475748fdf01e7e0c582e63c`
> - `axiomasoft/aifina-sdk`: `fc1adb70d93bf3b885bfe82588930d4fafab7ea0`
> - `axiomasoft/aifina`: `011f3596000739f30a6fa3241135d65f6f625ee3`

## Classification Buckets

- **Bucket A (`erp-sdk`)**: Universal, product-agnostic, jurisdiction-agnostic platform foundation shared by `aifina` and `airesto` (zero product/country tokens, zero DB/HTTP/Tokio in pure crates).
- **Bucket B (`aifina-sdk`)**: Pure applied ERP/accounting/inventory/documents/treasury/tax-core/reporting/ecosystem engines and contracts (zero DB/PG/SQLite/Axum/Tokio/country code, `#![forbid(unsafe_code)]`, checked integer/rational money).
- **Bucket C (keep in `aifina`)**: Host runtime, Dual-DB SQL/RLS/SQLite storage, HTTP/MCP/WS servers, Typst/Arrow runtimes, GOST/SKZI cryptography, country packs (`packs/{ru,ae}`), desktop/OEM/CLI packaging, CI/qualification/chaos tooling.

---

## 1. Core Domain Crates (`aifina/crates/*` → Bucket B / C)

| Source Path in `aifina` | Target Crate / Module | Type | Rationale / Dependencies |
| --- | --- | --- | --- |
| `crates/ledger/src/application/coa_profile_loader.rs` | `aifina-sdk-accounting::coa` | `move` | Pure JCS Chart of Accounts loader, zero SQL/Tokio |
| `crates/ledger/src/application/intern_dimension_set.rs` | `aifina-sdk-accounting::dimensions` | `move` | Pure BLAKE3 dimension set interning |
| `crates/ledger/src/application/fx_{conversion,posting,revaluation,settlement}.rs` | `aifina-sdk-accounting::fx` | `move` | Pure exact-rational FX conversion & revaluation |
| `crates/ledger/src/application/month_close_{admission,dag,post}.rs` | `aifina-sdk-accounting::period_close` | `split` | Extract extensible `PeriodClosePipeline` DAG; keep PG/SQLite orchestration in `aifina` |
| `crates/ledger/src/domain/{balanced_posting,balance,posting,registers,account_determination,sequence}.rs` | `aifina-sdk-accounting::posting` | `move` | Balanced `Debit == Credit` posting generator & register math (strip any RU/RSBU labels) |
| `crates/ledger/src/application/red_storno_*.rs`, `settlement_*.rs` | `aifina-sdk-accounting::{reversal,settlement}` | `move` | Pure reversal/settlement allocation engines |
| `crates/ledger/src/adapters/*` | `aifina/crates/ledger/src/adapters/*` | `keep` | Host repository adapter layer & re-exports |
| `crates/assets/src/depreciation_engine.rs`, `capex_and_commissioning.rs`, `temporal_revision.rs`, `model.rs` | `aifina-sdk-accounting::assets` | `move` | Pure fixed-asset depreciation & lifecycle math |
| `crates/assets/src/lease/{discounting_engine,fixed_discount_math,lifecycle_service}.rs` | `aifina-sdk-accounting::lease` | `move` | Pure i128 18-dp ln/exp/XIRR lease discounting math |
| `crates/assets/src/bfo_balancer/*` | `aifina/crates/assets/src/bfo_balancer/*` | `keep` | Country/reporting-specific balancer stays in host |
| `crates/assets/src/adapters/sql/*` | `aifina/crates/assets/src/adapters/sql/*` | `keep` | Dual-DB SQL adapter over SDK asset engine |
| `crates/stock/src/*` | `erp-sdk-stock` (already facade) + `aifina-sdk-inventory` | `port` | Keep thin facade; add DI `CostingStrategy`, lots, reserves, transfers, stocktake in `aifina-sdk-inventory` |
| `configs/trade/crates/aifina-config-trade/src/{stocktake,procurement}.rs` | `aifina-sdk-inventory::{stocktake,procurement}` | `split` | Extract pure country-agnostic stocktake/regrade/procurement rules; keep GS1/marking specifics out |
| `crates/docs/src/{model,scaled_qty_price,posting,handoff}.rs` | `aifina-sdk-documents::{lifecycle,derivation,hooks}` | `move` | Pure document state-machine, derivation graph & hook pipeline |
| `crates/docs/src/storage/*`, `transaction.rs`, `workbench.rs`, `posting_pipeline.rs` | `aifina/crates/docs/src/*` | `keep` | SQL/Tx/I/O host adapters |
| `crates/docs/src/application/primary_print.rs` | `aifina/crates/docs/src/application/primary_print.rs` | `keep` | Uses `aifina-render` + `tokio` |
| `crates/docs/src/archive/*` | `aifina-sdk::ecosystem::archive` (`WormArchivePort`) + host impl in `aifina/crates/docs/src/archive/` | `port` | Pure contract in SDK; custody/retention storage stays in host |
| `crates/docs/src/ocr/*` | `aifina-sdk::ecosystem::ocr` (events/hooks) + host impl in `aifina/crates/docs/src/ocr/` | `port` | Event/hook contract in SDK; raster/XPIA/tokio stays in host |
| `crates/docs/src/posting_sandbox/*` | `aifina/crates/docs/src/posting_sandbox/*` | `keep` | Wasmtime sandbox host glue |
| `crates/docs/src/adapters/hitl.rs` | `aifina-sdk::ecosystem::hitl` (`HitlApprovalPort`) + host impl in `aifina/crates/docs/src/adapters/hitl.rs` | `port` | Contract in SDK; HTTP/Tokio adapter in host |
| `crates/docs/src/adapters/legal_evidence.rs`, `legal_rag/*` | `aifina/crates/docs/src/*` | `keep` | Host legal evidence & RAG guard |
| `crates/treasury/src/{bdds_guard,budget_limits,execution_limit_guard,calendar_deferral,calendar_deferral_decision,escalation_decision,payment_request,models}.rs` | `aifina-sdk-treasury` | `move` | Pure payment requests, calendar deferral, checked budget/BDDS guards (zero `saturating_*`) |
| `crates/treasury/src/categorizer/{rule_engine,tainted_ai}.rs` | `aifina-sdk-treasury::categorizer` | `move` | Pure rule engine trait & categorization logic |
| `crates/treasury/src/acquiring/*` | `aifina-sdk-treasury::reconciliation` | `move` | Pure reconciliation matcher & subset-sum solver (delegates primitive solver to `erp-sdk-banking`) |
| `crates/treasury/src/forecast/*`, `dedup/*`, `payments/*` | `aifina-sdk-treasury` (selective) / `keep` | `split` | Pure contracts/math extractable; I/O sync worker stays in host |
| `crates/treasury/src/adapters/sql/*` | `aifina/crates/treasury/src/adapters/sql/*` | `keep` | 12k LOC SQL/Tokio adapter |
| `crates/tax/src/domain/*` (excl. country-specific `return_inputs.rs` details) | `aifina-sdk-tax-core::domain` | `move` | Country-independent tax regime, intervals, quotes, rounding, posting rules, amendments |
| `crates/tax/src/application/{engine,activation,evidence,trust}.rs` | `aifina-sdk-tax-core::engine` | `move` | Tax calculator & `TaxPackHook` extension point |
| `crates/tax/src/ports/*`, `adapters/*`, `bin/tax_watch_polygon.rs` | `aifina/crates/tax/src/*` | `keep` | WASI pack runner & SQL/Tokio persistence |
| `crates/analytics/src/drilldown/uri_codec.rs` | `aifina-sdk-reporting::drilldown` | `move` | Pure HMAC-SHA256 JCS `DrilldownUri` codec |
| `crates/analytics/src/cfo_whatif/*` | `aifina-sdk-reporting::what_if` | `move` | Pure `WhatIfOverlay` contracts & ephemeral delta overlay |
| `crates/analytics/src/consolidation.rs`, `consolidation_snapshot/*` | `aifina-sdk::ecosystem::consolidation` (`ConsolidationHook`) + host engine | `port` | Pure elimination/intercompany hook contract in SDK |
| `crates/analytics/src/reports/*`, `planner/*`, `turnover.rs`, `month_close/*` | `aifina-sdk-reporting` (schemas/contracts) / `keep` | `split` | `ReportSchema`/`QueryDslSpec` in SDK; heavy product SQL/predicates stay in host |
| `crates/analytics/src/{adapters,statements}/*` | `aifina/crates/analytics/src/*` | `keep` | SQL & Tokio statement execution |

---

## 2. Platform, Infrastructure & Ecosystem Crates (`aifina/crates/*` → Bucket A / B / C)

| Source Path in `aifina` | Target Crate / Module | Type | Rationale |
| --- | --- | --- | --- |
| `crates/core` | `erp-sdk-core` (already facade) | `keep` | Thin product facade |
| `crates/ports` | `erp-sdk-ports` (already facade) | `keep` | Thin product port bindings |
| `crates/authz` | `erp-sdk-authz` (already facade) | `keep` | Product ability catalog & `ZeroTtlSnapshotCache` |
| `crates/schema-gen` | `erp-sdk-schema-gen` (Bucket A compiler) + `aifina/crates/schema-gen` (product table specs) | `split` | Generic owned `MetadataBundle → DualDbTableSpec` + evolution compiler in `erp-sdk-schema-gen`; product tables stay in `aifina` |
| `crates/studio` | `erp-sdk-studio` (Bucket A compiler) + `aifina/crates/studio` (product shells/search) | `split` | Generic `MetadataBundle + FormSpec + ListSpec + ReportSpec + ExtensionPatch → UiSchemaV2` compiler in `erp-sdk-studio`; palette search & persona shells stay in `aifina` |
| `crates/wasm-host` | `erp-sdk-wasm-host` (Bucket A) + `aifina-sdk-wasm-guest` (Bucket B opt) + `aifina/crates/wasm-host` (`WasmModuleBridge`) | `split` | `erp-sdk:plugin@1.0.0` world & 0-float validator in `erp-sdk-wasm-host`; guest helper crate in `aifina-sdk`; hot-load bridge in `aifina` |
| `crates/org` (`pii_vault/`) | `aifina-sdk::ecosystem::pii_vault` (`PiiVaultPort`) + `aifina/crates/org` | `port` | Keyless port in SDK; XChaCha20-Poly1305/blind-index/152-FZ vault stays in host |
| `crates/parties` | `erp-sdk-parties` + `aifina-sdk-domain::PartyDirectoryPort` | `keep` | Host facade + Dual-DB adapter |
| `crates/olap` | `erp-sdk-olap` (already facade) | `keep` | Arrow IPC / Parquet ZSTD host runtime |
| `crates/render` | `erp-sdk-render` + `aifina-sdk-reporting::print` (`PrintTemplateSpec`) + `aifina/crates/render` | `split` | Declarative template specs in SDK; Typst/XLSX/barcode runtime in host (decouple hardcoded `packs/ru` asset include) |
| `crates/app-mcp`, `crates/cloud-mcp` | `aifina-sdk::ecosystem::mcp` (`McpToolSpec`, `AssistantContextProviderPort`) + `aifina/crates/{app-mcp,cloud-mcp,api/src/mcp}` | `port` | Pure MCP tool spec in SDK; `rmcp` HTTP server & dispatcher stay in host |
| `crates/migration` | `aifina-sdk::ecosystem::import` (`DataImportSourcePort`, `OpeningBalanceLoaderPort`) + `aifina/crates/migration` | `port` | Pure ETL/opening-balance ports in SDK; staging SQL & render stay in host |
| `crates/bridges` | `erp-sdk-ports` / `aifina-sdk` (`BillingPort`, `FederationBridgePort`) + `aifina/crates/bridges` | `port` | Replace in-memory `Mutex` stubs with real store-backed adapters in host |
| `crates/licensing` | `erp-sdk-licensing` + `aifina-sdk` (`QuotaMeteringPort`) + `aifina/crates/licensing` | `port` | Replace in-memory `Mutex` stub with `PgEntitlementStore`/`SqliteEntitlementStore` |
| `crates/partners` | `erp-sdk-partners` + `aifina-sdk::ecosystem::partners` (`PartnerContextPort`) + `aifina/crates/partners` | `port` | Delegated/white-label context port in SDK; brand compiler/epoch cache in host |
| `crates/reghub` | `erp-sdk-marketplace` + `aifina/crates/reghub` | `keep` | Kill-switch coordinator, TUF delivery & Dual-DB persistence |
| `crates/store-pg` | `aifina/crates/store-pg` (+ new `src/sdk_adapters/`) | `keep` | PG19 8-GUC + FORCE RLS implementations of all 19 SDK domain ports + `DomainTx` + outbox/inbox/scheduler |
| `crates/store-sqlite` | `aifina/crates/store-sqlite` (+ new `src/sdk_adapters/`) | `keep` | SQLite 3.54 STRICT implementations of all 19 SDK domain ports + `DomainTx` + outbox/inbox/scheduler |
| `crates/api` | `aifina/crates/api` (remove in-memory `sdk_domain_adapters.rs` stubs) | `keep` | 9-barrier HTTP/MCP/WS host, signed Ed25519 UI catalogue, dynamic CRUD endpoints |
| `crates/server` | `aifina/crates/server` (`OutboxRelayWorker`, `ScheduledJobsWorker`, `CompositionConfig`) | `keep` | Composition root, background workers, graceful shutdown |
| `crates/launcher` | `aifina/crates/launcher` | `keep` | TUF desktop launcher |
| `crates/client-bridge` | `aifina/crates/client-bridge` | `keep` | Flutter Rust Bridge native ABI |
| `crates/oem-uniffi` | `aifina/crates/oem-uniffi` | `keep` | UniFFI mobile/OEM bindings |
| `crates/host-deployer` | `aifina/crates/host-deployer` | `keep` | Deployment automation |
| `crates/parser-sandbox` | `aifina/crates/parser-sandbox` | `keep` | OS bubblewrap/seccomp sandbox |
| `crates/parser-worker` | `aifina/crates/parser-worker` | `keep` | Isolated parser worker |
| `crates/tax-host` | `aifina/crates/tax-host` | `keep` | Tax WASI pack execution host |
| `crates/xml-xsd` | `aifina/crates/xml-xsd` | `keep` | XML/XSD validation runtime |
| `crates/crypto-gost` | `aifina/crates/crypto-gost` | `keep` | GOST / PKCS#11 / 63-FZ cryptography |
| `crates/axioma-content-watch-worker` | `aifina/crates/axioma-content-watch-worker` | `keep` | Content-watch background worker |
| `crates/ci`, `crates/qualification`, `crates/release-gate`, `crates/ctx`, `crates/cli`, `crates/vopr`, `crates/chaos`, `crates/testkit` | `aifina/crates/*` | `keep` | CI gates, qualification, deterministic simulation, test harnesses |

---

## 3. Configurations & Country Packs (`aifina/configs/*`, `aifina/packs/*`)

| Source Path in `aifina` | Target | Type | Notes |
| --- | --- | --- | --- |
| `configs/enterprise` (+ `hooks/`) | Pure `aifina-sdk` module (`aifina.config.enterprise`) | `move/port` | Drop direct deps on `aifina-{docs,ledger,schema-gen,studio,store-sqlite,tax,wasm-host}` |
| `configs/trade/crates/aifina-config-trade` | Pure `aifina-sdk` module (`aifina.config.trade`) | `move/port` | Drop direct deps on `aifina-{ledger,tax,authz}`; move pure stocktake/procurement to `aifina-sdk-inventory` |
| `configs/marketplaces/crates/aifina-config-marketplaces` | Pure `aifina-sdk` module (`aifina.config.marketplaces`) | `move/port` | Sellers/orders catalogs, commissions register, reconciliation report & forms on `aifina-sdk` |
| `configs/construction` | `aifina-sdk` module manifest/metadata/commands/nav/events | `port` | Migrate SDK surface; document any remaining host seam |
| `configs/holding` | `aifina-sdk` module + `ConsolidationHook` | `port` | Migrate SDK surface & intercompany elimination hook |
| `configs/payroll` | `aifina-sdk` module manifest/metadata/commands/nav/events | `port` | Migrate SDK surface; keep XML/crypto/statutory egress in host |
| `packs/common/wasm`, `packs/ru/*`, `packs/ae/*` | `aifina/packs/*` | `keep` | Country-specific rules & transports wired via `TaxPackHook` / transport registries |

---

## 4. Layer 1 Enhancements Targeted in `erp-sdk` (Bucket A)

| `erp-sdk` Crate | New Capability |
| --- | --- |
| `platform/metadata` (`erp-sdk-metadata`) | `CatalogHierarchyMode`, `owner_catalog`, `ReferenceSpec` (`DeleteBehavior` + cycle check), extended `NumberingSeriesSpec`, `DocumentMovementsSpec`, declared cross-module refs, `MetadataDiff`/`SchemaEvolutionPlan`, `QueryDslSpec`, `ObjectPermissionSpec`/`FieldPermissionSpec`, `MetadataExtensionPatch`, valid `axioma.ui/v2` emitter |
| `kernel/schema-gen` (`erp-sdk-schema-gen`) | Owned `DualDbTableSpec`/`SqlMigrationStep` compiler (`compile_metadata_to_tables`, `compile_evolution_plan`) for PG19 FORCE RLS & SQLite STRICT (0 float/REAL/DOUBLE, safe evolution) |
| `platform/studio` (`erp-sdk-studio`) | `MetadataBundle + FormSpec + ListSpec + ReportSpec + MetadataExtensionPatch → UiSchemaV2` compiler with `CatalogGuard` & budget checks |
| `kernel/runtime` (`erp-sdk-runtime`) | `OverrideChain`/`InterceptorPipeline`, `ModuleEpochRecord` enforcement across command/query/event buses, `DurableOutboxPort`/`InboxDeduplicationPort`/`EventRelayEngine`, `SchedulerPort`/`SchedulerRuntime` |
| `kernel/wasm-host` (`erp-sdk-wasm-host`) | `erp-sdk:plugin@1.0.0` WIT world, `validate_posting_hook_module` (`422 WASM_FLOAT_FORBIDDEN`), capability-gated callbacks, `ModuleEpoch` kill-switch |
| `tooling/ci` (`erp-sdk-ci`) | Fix `clean_core_gate.rs` to inspect `[package].name` (`erp-sdk-*` + `axioma-*`), ban product/country tokens, add `erp-sdk-runtime` & `erp-sdk-schema-gen` to `PURE_PORTS_CRATES` |

---

## 5. Planned Layer 2 Crate Layout (`aifina-sdk`)

1. `crates/contracts` (`aifina-sdk-contracts`) — contract descriptors & docs/agent indices
2. `crates/metadata` (`aifina-sdk-metadata`) — builders & `MetadataRegistry` over `erp-sdk-metadata`
3. `crates/domain` (`aifina-sdk-domain`) — 19 typed domain ports + `DomainTx` / `PostingTransaction` + `QueryDslSpec` calls
4. `crates/accounting` (`aifina-sdk-accounting`) — **NEW** CoA, dimensions, FX, balanced posting, storno, `PeriodClosePipeline`, assets & lease math
5. `crates/inventory` (`aifina-sdk-inventory`) — **NEW** `CostingStrategy`, lots, reserves, transfers, stocktake, `TrackingUnit`
6. `crates/documents` (`aifina-sdk-documents`) — **NEW** lifecycle state-machine, `DocumentDerivationEngine`, `DocumentHookPipeline`
7. `crates/treasury` (`aifina-sdk-treasury`) — **NEW** payment requests, calendar deferral, checked budget/BDDS guards, categorizer, reconciliation
8. `crates/tax-core` (`aifina-sdk-tax-core`) — **NEW** country-independent tax regimes, brackets, registers, amendments, `TaxPackHook`
9. `crates/reporting` (`aifina-sdk-reporting`) — **NEW** `ReportSchema`, `DrilldownUri` codec, `WhatIfOverlay`, `PrintTemplateSpec`
10. `crates/forms` (`aifina-sdk-forms`) — typed forms, `ListViewBuilder`, `DocumentJournalBuilder`, `LookupPickerSpec`, `DashboardBuilder`, `UiRuleExpr`
11. `crates/workflow` (`aifina-sdk-workflow`) — `DocumentLifecycleEngine` over atomic `DomainTx`, approval DAG with prerequisite enforcement
12. `crates/sdk` (`aifina-sdk`) — unified facade, `AifinaModuleBuilder` + `ExtensionPatch` + overrides, ecosystem contracts (MCP/HITL/PII/WORM/import/webhooks/search/WS/consolidation/partners), `prelude`
13. `crates/testing` (`aifina-sdk-testing`) — faithful in-memory Dual-DB sandbox + reusable `run_domain_ports_compliance_suite`
14. `crates/kit` (`aifina-sdk-kit`) — SDK packaging & installation kit
15. `clients/aifina-sdk-client` (`aifina-sdk-client`) — headless client SDK
16. `crates/wasm-guest` (`aifina-sdk-wasm-guest`) — **NEW** (Section 9) optional `no_std`/0-float guest SDK for dynamic `.wasm` plugins
