# AiFina SDK Pyramid Developer Guide (`docs/sdk-pyramid.md`)

`aifina-sdk` is Layer 2 of the Axioma ERP SDK Pyramid, built strictly on top of Layer 1 (`erp-sdk-{core,ports,authz,runtime}`), with ZERO database, PG, SQLite, Axum, Tokio, or `aifina` dependencies.

## Crates

| Crate | Path | Purpose |
|---|---|---|
| `aifina-sdk` | `crates/sdk` | Single-entry `AifinaModuleBuilder`, `AifinaHost`, typed IDs, canonical `AifinaSlot` / `AifinaNavGroup` / `AifinaPersona` / `AifinaEntitlementSlot`, typed domain/bridge facades, DI `ExtensionPoint<T>` & `AifinaRuntimeConfig`. |
| `aifina-sdk-testing` | `crates/testing` | `TestHost`, `TestActorBuilder`, spy event subscriber, and reusable conformance assertions (`assert_manifest_conformance`, `assert_event_contract_conformance`, `assert_fail_closed_authz`, `assert_idempotency_conformance`, `assert_ui_slot_security`). |
| `aifina-sdk-contracts` | `crates/contracts` | Autonomous versioned DTO contracts & docs/MCP index validators. |
| `aifina-sdk-client` | `clients/aifina-sdk-client` | Contract-matched HTTP client decoders. |
| `aifina-sdk-kit` | `crates/kit` | Reproducible kit packager, staged installer, and rollback CLI. |

## Reference Example

Run the complete reference module (command -> exact `Money` -> quota -> domain/integration event -> outbox/inbox -> billing + notification -> menu/route/search -> UI slot -> DI override):

```bash
cargo run -p aifina-sdk --example credit_limit_module
cargo test -p aifina-sdk-testing
```

## Design Rules

- Use `Money` with checked arithmetic only (`0` floats, `0` `saturating_add`/`saturating_sub`).
- Never accept `org_id`, `tenant_id`, `actor_id`, or `policy_epoch` in command payloads or UI contribution schemas.
- Bind every navigation item, route, search source, and UI slot contribution to explicit `AccessRequirement` rules.
- Treat `OutcomeState::UnknownOutcome` as mandatory reconciliation via receipt lookup, never blind retry.
