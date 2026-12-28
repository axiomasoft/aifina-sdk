# examples/flutter-grid

Standalone Flutter example demonstrating AiFina SDK wire contracts without sibling path dependencies (`publish_to: none`).

- **G24a / Z318 (O16):** 10,000-row cursor-windowed grid (`limit = 80`, max 3 decoded LRU windows), strict `GridFilters` wire shape matching `erp-sdk@4f8a044b08d4`, stale prefetch discarding, snapshot-expiry recovery, external row-key editor anchoring (`00081`), comparison panel, `FocusNode` restoration, and untouched neighbor (`00080`).
- **G24b / Z319 (O11):** Atomic 200-row typed spreadsheet paste matching `aifina-api`'s `/api/v1/ui/form-preview` (`PasteTsvRange` / `PasteRejection`), legacy 80-row limit rejection without chunking, exact `BigInt` minor-unit money (`2000000` kopecks = `20000,00 ₽`), addressed error jump (`row 147`, `qty`), new `clientOpId` after correction, lost-response `unknownOutcome` preservation outside widgets, and idempotent replay with the same key (`replayed = true`, single commit).

## Verification

```bash
cd examples/flutter-grid
flutter analyze --fatal-infos --fatal-warnings
flutter test
```
