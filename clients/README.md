# clients

External HTTP client slices and strict response decoders for `aifina-sdk` (`publish = false`).

- `aifina-sdk-client/` — G23a+G23b+G23c+G23d contract-matched Rust HTTP client/decoder slice:
  - `ui_screen` (G23a): `GET /api/v1/ui/screens/{screen_key}?after={cursor}`, cursor deduplication, `WireMoney` canary exactness (`"9007199254740993"` RUB), and refusal vs empty-end separation.
  - `draft_write` (G23b): `POST /api/v1/docs/primary` (`Idempotency-Key` validation, replay vs conflict `422`/`409`), and `GET /api/v1/actions/{attemptKey}/result` recovery with revocation withholding (`403`).
  - `export_range` (G23c): `POST /api/v1/reports/export/pdf` (`200`/`206` binary stream range assembly, overlapping retry deduplication, object-change abort, SHA-256 verification, zero JSON decoding).
  - `empty_content` (G23d): strict guard preventing empty-DTO guessing when OpenAPI omits `content`.

Note: `kiota` (1.36.1) and `openapi-generator` (`typescript-fetch` 7.28.0) binaries are not installed in this offline environment, and upstream `aifina-v1.openapi.json` omits `content` on 111/118 2xx responses at `455fb1e0a33e` (139/151 at `8a98cd04`). See the G23 proof reports for the exact pin verification and gap list.
