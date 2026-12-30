# AiFina SDK Developer Guide

This guide covers building, testing, extending, replacing, and sandboxing applied ERP modules on top of **`erp-sdk` (Layer 1)** and **`aifina-sdk` (Layer 2)** running inside the **`aifina` (Layer 3)** Dual-DB host runtime.

The pure applied engines powering `aifina` itself now live directly in `aifina-sdk` (zero duplicate mini-versions, zero DB/HTTP/Tokio): `aifina-sdk-ledger`, `aifina-sdk-accounting` (assets + lease discounting), `aifina-sdk-documents`, `aifina-sdk-treasury`, `aifina-sdk-tax-core`, and `aifina-sdk-reporting`.

Every type, method, route, slot, and event topic below matches the actual API surface in this repository.

---

## 1. Quick Start (15 Minutes)

Add `aifina-sdk` (and `aifina-sdk-testing` for tests) to your crate `Cargo.toml`. Pure modules depend on **zero** DB, HTTP, or Tokio crates:

```toml
[dependencies]
aifina-sdk = { git = "https://github.com/axiomasoft/aifina-sdk.git", rev = "<sha>" }
serde_json = "1"

[dev-dependencies]
aifina-sdk-testing = { git = "https://github.com/axiomasoft/aifina-sdk.git", rev = "<sha>" }
```

Create a minimal module using `AifinaModuleBuilder` and test it in-memory with `TestHost`:

```rust
#![forbid(unsafe_code)]

use std::sync::Arc;
use aifina_sdk::prelude::*;
use aifina_sdk_testing::{TestActorBuilder, TestHost, assert_metadata_valid, seed_standard_erp_world};

fn build_module() -> Result<Arc<BuiltAifinaModule>, ProblemDetails> {
    let customer = CatalogBuilder::new("acme.customer", "Customers")
        .hierarchical()
        .field(field_text("title", "Title", 160, true))
        .build()?;

    let module = AifinaModuleBuilder::new("vendor.acme", "1.0.0")
        .name("Acme Solution")
        .trust_tier(TrustTier::Verified)
        .ability(
            "acme.read",
            AbilityWriteTier::Read,
            AbilitySensitivity::Internal,
            false,
            false,
            "Read Acme records",
        )
        .catalog(customer)
        .nav_item(
            "acme.customers",
            AifinaNavGroup::Operations,
            "Customers",
            "/ext/vendor.acme/acme.customer",
            Some("users"),
            10,
            AccessRequirement::authenticated(),
        )
        .build()?;
    Ok(Arc::new(module))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (ctx, snap) = TestActorBuilder::owner().with_ability("acme.read").build_pair();
    let host = TestHost::builder(snap).with_aifina_module(build_module()?).build_and_boot()?;
    seed_standard_erp_world(&host, &ctx);
    let digest = assert_metadata_valid(&host)?;
    println!("validated metadata digest: {digest}");
    Ok(())
}
```

See full working examples:
- `crates/sdk/examples/mini_erp.rs` (`cargo run --example mini_erp`)
- `crates/sdk/examples/procurement_solution.rs` (`cargo run --example procurement_solution`)
- `crates/sdk/examples/credit_limit_module.rs` (`cargo run --example credit_limit_module`)

---

## 2. Metadata, Dual-DB DDL & `DomainTx`

Declare your data model once using `aifina_sdk_metadata` builders:

| Builder | Purpose | Dual-DB Output |
| --- | --- | --- |
| `CatalogBuilder` | Flat, hierarchical (`GroupsAndItems` / `ItemsOnly`), or subordinate (`owner_catalog`) reference books | PG19 `ENABLE + FORCE ROW LEVEL SECURITY` + SQLite 3.54 `STRICT` |
| `DocumentBuilder` | Headers, numbering series (`NumberResetScope`), tabular sections (`MetadataTabularBuilder`), `posts_to_ledger()`, target registers, print templates | Header + line tables, CAS version column, lifecycle status |
| `AccumulationRegisterBuilder` | Balances (`ForbidNegative` guard) and/or turnovers with money/qty resources | Signed delta log + running balance index |
| `InfoRegisterBuilder` | Bitemporal effective-dated records (`slice_last`, `slice_first`, `history`) | Period + dimension composite index |
| `CalculationRegisterBuilder` | Action/base periods, recalculation and reversal entries | Period overlap query index |

### Security & Permissions
Attach `ObjectPermissionSpec` (object-level `read`/`create`/`update`/`delete`/`post`/`unpost`/`export`) and `FieldPermissionSpec` (FLS `visible`/`editable`/`masked` + `read_sensitive_ability`) directly onto metadata specs. The host enforces them across all universal routes (`/api/v1/sdk/objects/{key}`, `/api/v1/sdk/documents/{doc}/{id}/{post|unpost|derive}`, `/api/v1/sdk/forms/{key}/{kind}`, `/api/v1/sdk/lists/{key}`).

### Atomic Transactions (`DomainTx` / `PostingTransaction`)
Mutations spanning document upsert, status transition, balanced GL posting (`Debit == Credit`), accumulation deltas/reversals, info/calculation writes, derivation links, and outbox events commit atomically inside **`DomainTxManagerPort::commit_atomic(&ctx, PostingTransaction { ... })`**. Any error triggers a full DB rollback (zero phantom ledger lines or outbox events).

### Money & Arithmetic Rules
- Zero `f32` / `f64` anywhere in SDK or WASM plugins.
- Use `Money` (checked minor units + ISO currency), `QtyMicro` (`10^6` scale), and `RationalRate`.
- Never use `saturating_add` / `saturating_sub` on monetary amounts — always use checked operations (`checked_add`, `checked_sub`, `checked_mul_i64`, `checked_sum`).

---

## 3. Applied Pure Domain Engines

All engines live once in `aifina-sdk` with zero DB/IO coupling:

- **`aifina-sdk-accounting`**: `ChartOfAccountsProfile`, `DimensionTuple`, `convert_currency`, `revalue_monetary_balance`, `PostingTemplate`, `validate_balanced_legs`, `build_reversal_legs`, `PeriodClosePipeline`, `depreciate_period`, `present_value_act365`.
- **`aifina-sdk-inventory`**: `StockLot`, `StockReservation`, `TrackingUnit`, `compute_stocktake_variances`, `enforce_stocktake_sod`, pluggable `CostingStrategy` (`FifoCostingStrategy`, `LifoCostingStrategy`, `WeightedAverageCostingStrategy`, `SpecificLotCostingStrategy`).
- **`aifina-sdk-documents`**: `DocumentLifecycleState`, `check_period_open`, `DocumentDerivationEngine`, `DerivationRule`, `DocumentFlowGraph`, `DocumentHookPipeline`.
- **`aifina-sdk-treasury`**: `BudgetLimitPolicy`, `BddsGuardPolicy`, `compute_calendar_deferral`, `CategorizationRuleEngine`, `ReconciliationMatcher`, `BoundedSubsetSumMatcher`.
- **`aifina-sdk-tax-core`**: `TaxRegimeDefinition`, `TaxRateBracket`, `TaxPackHook`, `DefaultTaxCalculator`, `compute_tax_amount`, `aggregate_document_taxes`, `compute_amendment_delta`.
- **`aifina-sdk-reporting`**: `ReportSchema`, `ConditionalFormatRule`, `WhatIfOverlay`, `PrintTemplateContract`, HMAC-SHA256 signed `DrilldownUri` (`encode_and_sign` / `verify_and_decode`).

---

## 4. Forms, Lists, Dashboards, Reports & Print Forms

Build declarative `axioma.ui/v2` definitions consumed directly by `apps/aifina-web`:

- `FormBuilder::document_form(...)` — header sections, `FieldBuilder`, `TabularSectionBuilder` with footer totals, `ToolbarBuilder`, approval banners, status badges, and `UiRuleExpr` conditional rules.
- `ListViewBuilder::new(...)` — dynamic `@tanstack/vue-table` + `@tanstack/vue-virtual` lists with `.tree_mode()` for hierarchical catalogs, cursor pagination, and server filters.
- `DocumentJournalBuilder` & `DashboardBuilder` — combined operational journals and KPI dashboards.
- `ReportDefinitionBuilder` — dimensions, measures (`ReportAggregate`), output formats (`json`, `xlsx`, `pdf`), and signed `DrilldownUri` drill-through links.
- `PrintTemplateBuilder` — Typst PDF/A-2u and XLSX output rendered by `aifina-render` via `PrintFormPort` (`"domain.print_forms"`).

---

## 5. Ecosystem APIs (AI/MCP, Security, Integrations, Search, Holdings)

| Capability | SDK Contract / Builder Method | Host Integration |
| --- | --- | --- |
| AI / MCP tools | `McpToolSpec`, `.mcp_tool(...)` | Auto-registered into MCP catalog; fail-closed `403` without ability |
| Copilot context | `AssistantContextProviderPort`, `.assistant_context_provider(...)` | FLS & permission-filtered JSON snippets |
| Human-in-the-loop | `HitlApprovalPort` | Compatible with `AfHitlApprovalDrawer.vue` |
| PII Vault | `PiiVaultPort` | XChaCha20-Poly1305 encryption, blind-index search, crypto-shredding |
| WORM Evidence Archive | `WormArchivePort` | Immutable evidence bundles with integrity & retention holds |
| Import & Opening Balances | `DataImportSourcePort`, `OpeningBalanceLoaderPort`, `.data_import_source(...)` | `MigrationWizardSlot.tsx` & transactional ledger import |
| Webhooks | `InboundWebhookHandler`, `.inbound_webhook(...)`, `OutboundWebhookPort` | HMAC verification, `InboxDeduplicationPort` dedup, TX2 outbox delivery |
| Command Palette Search | `SearchProviderPort`, `.ecosystem_search_provider(...)` | `/api/v1/ui/command-palette/search` filtered by caller abilities |
| Real-Time WebSocket | `RealtimeIntentPort` | Bridges to `WsIntentHub` (including live `SECURITY_REVOKED` eviction) |
| Holdings & Consolidation | `ConsolidationHook`, `.consolidation_hook(...)` | Eliminations & intercompany scope (`visible_direction_ids`, `operational_unit_id`) |
| Partner / White-label | `PartnerContextPort` | Delegated context without bypassing tenant/RLS boundaries |

---

## 6. Extending vs. Replacing Base Solutions

### Non-invasive Extension (`ExtensionPatch` & Hooks)
- **Metadata**: attach `MetadataExtensionPatch` via `.patch_metadata(patch)` to add fields, tabular sections, dimensions, validation rules, or commands to another module's entity (e.g. `enterprise.sales_order`).
- **Forms**: `.patch_form(target_schema_id, added_node)` injects tabs/fields without modifying core schema code.
- **Lifecycle**: `.posting_hook(...)`, `.period_close_hook(...)`, `.scheduled_job(...)`, `.on_event(...)`, `.override_command(...)`.

### Declarative Replacement (`CompositionConfig` & DI)
Without recompiling `aifina`, configure `CompositionConfig` (JSON file via `CompositionConfig::from_file(path)` or environment variables):

| Field | Env Var | Effect |
| --- | --- | --- |
| `disabled_base_modules` | `AIFINA_DISABLED_BASE_MODULES` | Unmounts a built-in module (exact ID or alias, e.g. `"enterprise"` → `"aifina.config.enterprise"`). Fail-closed `400 aifina.composition.disabled_dependency_conflict` if another active module depends on it. |
| `service_overrides` | `AIFINA_SERVICE_OVERRIDES` | Selects an alternative named DI implementation for e.g. `inventory.costing_strategy`, `treasury.budget_limit_policy`, `domain.print_forms`. Fail-closed `400 aifina.composition.unknown_service_override` if unknown. |
| `module_priority` | `AIFINA_MODULE_PRIORITY` | Deterministic `(priority, module_id)` ordering for `ExtensionPatch` and interceptor chains. |

---

## 7. Dynamic Zero-Float WASM Plugins

Third-party extensions can ship as sandboxed WebAssembly components without rebuilding `aifina`:

1. Depend on `aifina-sdk-wasm-guest` (`#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`) implementing `AifinaWasmPlugin`.
2. Target WIT contract `contracts/wit/aifina-sdk-plugin-1.0.wit` (`package aifina:sdk@1.0.0;`, no FS/net/clock/random, zero floats).
3. Build with `wasm32-wasip2 --release` (see `examples/wasm_posting_plugin/`).
4. Load into a running host via `POST /api/v1/sdk/plugins/wasm`.

Host security guarantees (`crates/wasm-host/src/plugin_bridge.rs` + `crates/api/src/wasm_bridge.rs`):
- Strict `wasmparser` zero-float gate → rejects `f32`/`f64` opcodes with **`422 WASM_FLOAT_FORBIDDEN`**.
- Fuel & memory limits → converts runaway loops into **`422 aifina.wasm.fuel_exhausted`**.
- Live `FourBarrierKillSwitchCoordinator` binding → `SECURITY_REVOKED` immediately blocks commands and posting hooks with **`403 aifina.wasm.module_revoked`**.

---

## 8. Reference Tables

### Core Domain Ports (`aifina-sdk-domain`)
| Port Trait | DI Service Key / Role |
| --- | --- |
| `OrgDirectoryPort` | Organizations & directions |
| `PartyDirectoryPort` | Counterparties & contracts |
| `StockCatalogPort` | Items, warehouses, stock lookups |
| `AccountPlanPort` | Chart of accounts |
| `CurrencyRatePort` | Exact `RationalRate` FX rates |
| `CustomCatalogPort` | Hierarchical & `owner_catalog` CRUD + `children_of`/`ancestors_of`/`by_owner` |
| `DocumentStorePort` | Document draft/status/query persistence |
| `DocumentDerivationPort` | Parent-child document traceability links |
| `LedgerPostingPort` | Balanced GL posting, reversal, trial balance |
| `AccumulationRegisterPort` | `record_deltas`, `reverse_deltas`, `query_balances`, `query_turnovers`, `query_balances_and_turnovers` |
| `InfoRegisterPort` | Bitemporal `slice_last`, `slice_first`, `history` |
| `CalculationRegisterPort` | Action/base period calculations & reversals |
| `SettingsStorePort` | Versioned CAS org-scoped constants |
| `TaxCalculationPort` | Country-agnostic line/document tax calculation |
| `TreasuryPort` | Payment requests & budget snapshots |
| `AssetDirectoryPort` | Fixed assets directory |
| `ReportQueryPort` | Safe parameterized `QueryDslSpec` execution |
| `PrintFormPort` | Registered under `"domain.print_forms"` (Typst PDF/A-2u & XLSX) |
| `DomainTxManagerPort` | Atomic `PostingTransaction` unit of work |
| `OutboxPublisherPort` | TX-scoped durable event enqueue |

### Canonical UI Slots (`AifinaSlot`)
| Variant | Slot Key | Notes |
| --- | --- | --- |
| `DocSalesInvoiceHeaderRight` | `doc.sales_invoice.header.right` | Header badge/actions |
| `DocSalesInvoiceTabs` | `doc.sales_invoice.tabs` | Extra document tab |
| `DocSalesInvoiceToolbar` | `doc.sales_invoice.toolbar` | Command toolbar button |
| `DocWaybillHeaderRight` | `doc.waybill.header.right` | Waybill header |
| `DocWaybillTabs` | `doc.waybill.tabs` | Waybill tab |
| `DocCommonExtraAttributes` | `doc.common.extra_attributes` | Fallback slot for unknown targets |
| `NavExtensionsHub` | `nav.extensions.hub` | Extension console hub |
| `NavSidebarAfter` | `nav.sidebar.after` | Restricted to `first_party` modules |
| `DashboardTop` | `dashboard.top` | Dashboard KPI strip |
| `HeaderActions` | `header.actions` | Global header action |

### Canonical Navigation Groups (`AifinaNavGroup`)
`operations`, `ledger`, `treasury`, `tax`, `documents`, `analytics`, `extensions`, `admin`.

### Canonical Personas (`AifinaPersona`)
`owner`, `chief_accountant`, `primary_accountant`, `org_admin`, `instance_admin`, `treasury_operator`, `payroll_specialist`, `auditor`.

### Entitlement Slots (`AifinaEntitlementSlot`)
`app:aifina_core`, `conf:enterprise`, `conf:trade`, `conf:payroll`, `conf:construction`, `conf:holding`, `conf:marketplaces`, `mod:ai_assistant`, `mod:studio`.

### Canonical Kernel Event Topics (TX2 Durable Outbox)
- Documents: `doc.created`, `doc.updated`, `doc.posted`, `doc.reversed`
- Ledger: `ledger.journal.posted`, `ledger.journal.reversed`, `ledger.period.closed`, `ledger.period.reopened`
- Parties: `party.created`, `party.updated`
- Registers: `register.movement.recorded`
- Treasury: `treasury.payment.requested`, `treasury.payment.approved`, `treasury.payment.settled`
- Tax: `tax.return.compiled`, `tax.regime.changed`
- Authz: `authz.policy_epoch.bumped`

### Key RFC 9457 Error Codes
| HTTP | Code | Meaning |
| --- | --- | --- |
| `400` | `aifina.composition.disabled_dependency_conflict` | Disabled base module still required by another module |
| `400` | `aifina.composition.unknown_service_override` | `service_overrides` references unregistered implementation |
| `403` | `aifina.wasm.module_revoked` | WASM module revoked via `SECURITY_REVOKED` kill-switch |
| `403` | (ability denial) | Missing required object/command/MCP ability |
| `409` | (version / `policy_epoch` mismatch) | Stale optimistic CAS version or `policy_epoch` |
| `422` | `WASM_FLOAT_FORBIDDEN` | `.wasm` contains forbidden `f32`/`f64` opcodes |
| `422` | `aifina.wasm.fuel_exhausted` | WASM execution exceeded fuel budget |
