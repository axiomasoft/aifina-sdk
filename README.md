# aifina-sdk

Autonomous contract and DTO kit for AiFina (`publish = false`, source commit and verified archive only; registry publication decision is open).

## Ownership and Pins

- **Contract schema owner:** `aifina-sdk` (`contracts/sales-order-v1.contract.json`, `crates/aifina-sdk-contracts`).
- **Base type source (single owner):** `axioma-core` (`BusinessDate`, `QtyScaled11`, `QtyMicro`, `PrefixedUlid`) pinned to `https://github.com/axiomasoft/erp-sdk.git` rev `4f8a044b08d43077ac7f4514da4ce864873b2046` (`default-features = false`).
- **Consumer baseline (unchanged in G20a):** `https://github.com/axiomasoft/aifina.git` rev `455fb1e0a33e6ef9c99574444cbfaa47f9718092` (`Cargo.lock` SHA-256 `df9211c0adbcc096adae968c4793fd78c68b76ab7973d1af53f645b71d0faa2a`).
- **No app server, no DB engine, no PG/SQLite driver, no path dependency to sibling repos.**
- **Compatibility axes:** `versions.toml` (independent from `erp-sdk`; kit manifest schema verified in `erp-sdk@a1710bb2b8c401313eff983d3a1bdef016c19c2a`).

## Layout

- `contracts/` — canonical versioned contract descriptors (`sales-order-v1.contract.json`).
- `crates/aifina-sdk-contracts/` — pure DTO & descriptor crate re-exporting `axioma-core` types.
- `clients/` — reserved for generated HTTP clients (G23+).
- `cli/` — reserved for authoring CLI helpers (G26+).
- `templates/` — reserved for extension templates.
- `examples/` — valid and invalid JSON payloads demonstrating `economicDate` without timezone shift.
- `docs/` — reserved for versioned SDK reference (G36+).

## Verification

```bash
cargo metadata --locked --format-version 1
cargo tree --locked -e features
cargo test --locked
cargo run --locked --example read_sales_order
```
