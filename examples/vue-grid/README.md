# examples/vue-grid

Standalone Vue 3 + TypeScript example demonstrating AiFina SDK wire contracts without sibling path dependencies (`private: true`).

- **G25a / Z318 (O16):** 10,000-row cursor-windowed grid (`limit = 80`, max 3 decoded LRU windows), strict `WindowRequest`/`GridFilters` wire shape matching `erp-sdk@4f8a044b08d4` (`deny_unknown_fields`, no `offset`/`orgId`/`sort` on the strict wire), stale prefetch discarding, snapshot-expiry recovery, external row-key editor anchoring (`00081`), comparison panel, DOM focus restoration, and untouched neighbor (`00080`).
- **G25b / Z319 (O11):** Atomic 200-row typed spreadsheet paste matching `aifina-api`'s `/api/v1/ui/form-preview` (`ResolveRangeKeys`, `PasteTsvRange`, `QueryAttemptOutcome`, `PasteRejection`), legacy 80-row limit rejection without chunking, exact `BigInt` minor-unit money (`2000000` kopecks = `20000,00 ₽`), addressed error jump (`row 147`, `qty`), new `clientOpId` after correction, lost-response `unknown_outcome` preservation outside components, and idempotent replay with the same key (`replayed = true`, single commit).

## Verification

```bash
cd examples/vue-grid
npm run typecheck
npm test
```
