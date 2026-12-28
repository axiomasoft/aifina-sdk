# aifina-sdk

Autonomous contract and DTO kit for AiFina (`publish = false`, source commit and verified archive only; registry publication decision is open).

## Ownership and Pins

- **Contract schema owner:** `aifina-sdk` (`contracts/sales-order-v1.contract.json`, `crates/contracts`).
- **Base type source (single owner):** `axioma-core` (`BusinessDate`, `QtyScaled11`, `QtyMicro`, `PrefixedUlid`) pinned to `https://github.com/axiomasoft/erp-sdk.git` rev `4f8a044b08d43077ac7f4514da4ce864873b2046` (`default-features = false`).
- **Consumer baseline (unchanged in G20a):** `https://github.com/axiomasoft/aifina.git` rev `455fb1e0a33e6ef9c99574444cbfaa47f9718092` (`Cargo.lock` SHA-256 `df9211c0adbcc096adae968c4793fd78c68b76ab7973d1af53f645b71d0faa2a`).
- **No app server, no DB engine, no PG/SQLite driver, no path dependency to sibling repos.**
- **Compatibility axes:** `versions.toml` (independent from `erp-sdk`; kit manifest schema verified in `erp-sdk@a1710bb2b8c401313eff983d3a1bdef016c19c2a`).

## Layout

See [docs/sdk-pyramid.md](docs/sdk-pyramid.md) for the full Layer 2 developer guide.

- `crates/sdk/` — developer-facing `aifina-sdk` (`AifinaModuleBuilder`, `AifinaHost`, canonical slots/nav/personas/entitlements, typed domain & bridge facades, DI `ExtensionPoint<T>`).
- `crates/testing/` — `aifina-sdk-testing` (`TestHost`, `TestActorBuilder`, spy event subscriber, manifest/event/authz/idempotency/slot conformance assertions).
- `crates/contracts/` — pure DTO & descriptor crate re-exporting `erp-sdk-core` types.
- `crates/kit/` — reproducible kit packager, staged installer, and rollback CLI.
- `clients/` — contract-matched HTTP clients (`aifina-sdk-client`).

## Verification

```bash
cargo metadata --locked --format-version 1
cargo tree --locked -e features
cargo test --locked
cargo run --locked --example read_sales_order
```
