/**
 * Strict wire DTOs and helpers matching `erp-sdk@4f8a044b08d4` (`WindowRequest`, `GridFilters`,
 * `GridWindowDto`) and `aifina@8b2edf27` (`ProblemDetails`, `PasteRejection`).
 */

export type JsonObject = Record<string, unknown>;
export type GridCall = (request: JsonObject) => Promise<JsonObject>;

export const GRID_WINDOW_LIMIT = 80;
export const MAX_RESIDENT_WINDOWS = 3;
export const SORT_KEY_V1_NULL = 'v1:n';
export const SORT_KEY_V1_PRESENT_PREFIX = 'v1:p:';

export const WIRE_GRID_FILTER_KEYS = [
  'bookCode',
  'currency',
  'period',
  'accountId',
] as const;

export const WIRE_WINDOW_REQUEST_KEYS = [
  'queryEpoch',
  'filters',
  'cursor',
  'pinnedWatermark',
  'limit',
] as const;

export interface DateRange {
  start: string;
  end: string;
}

export interface GridFilters {
  bookCode: string;
  currency: string;
  period: DateRange;
  accountId: string;
}

export interface GridCursor {
  sortKey: string;
  ulid: string;
}

export interface GridCellText {
  text: string;
}

export interface GridCellMoney {
  minor: string;
  currency: string;
}

export type GridCellValue = GridCellText | GridCellMoney;

export interface GridRow {
  key: GridCursor;
  revision?: string;
  cells: Record<string, GridCellValue>;
}

export interface GridWindowDto {
  queryEpoch: number;
  pinnedWatermark: string;
  cursor: GridCursor | null;
  pinnedFooterRows: Record<string, GridCellValue>[];
  rows: GridRow[];
}

export interface ProblemDetails {
  type: string;
  code: string;
  status: number;
  title: string;
  detail: string;
}

export class GridProblemError extends Error {
  readonly problem: ProblemDetails;

  constructor(problem: ProblemDetails) {
    super(`ProblemDetails(${problem.status}, ${problem.code}: ${problem.detail})`);
    this.name = 'GridProblemError';
    this.problem = problem;
  }
}

/**
 * Local view sort specification.
 *
 * NOTE: At pinned `erp-sdk@4f8a044b08d4`, Rust `WindowRequest` (`deny_unknown_fields`) does
 * NOT include a `sort` field on the wire. Therefore `sort` is kept outside the strict wire
 * payload and applied via the server view binding / local cursor comparator.
 */
export interface GridSortSpec {
  field: string;
  descending: boolean;
  nullsFirst: boolean;
}

export function defaultO16Sort(): GridSortSpec {
  return { field: 'value', descending: false, nullsFirst: false };
}

export function compareSortKeys(
  left: GridCursor,
  right: GridCursor,
  sort: GridSortSpec | null,
): number {
  let valueOrder: number;
  if (sort === null) {
    valueOrder = left.sortKey < right.sortKey ? -1 : left.sortKey > right.sortKey ? 1 : 0;
  } else {
    const lNull = left.sortKey === SORT_KEY_V1_NULL;
    const rNull = right.sortKey === SORT_KEY_V1_NULL;
    if (lNull && rNull) {
      valueOrder = 0;
    } else if (lNull) {
      valueOrder = sort.nullsFirst ? -1 : 1;
    } else if (rNull) {
      valueOrder = sort.nullsFirst ? 1 : -1;
    } else {
      const lVal = left.sortKey.startsWith(SORT_KEY_V1_PRESENT_PREFIX)
        ? left.sortKey.slice(SORT_KEY_V1_PRESENT_PREFIX.length)
        : left.sortKey;
      const rVal = right.sortKey.startsWith(SORT_KEY_V1_PRESENT_PREFIX)
        ? right.sortKey.slice(SORT_KEY_V1_PRESENT_PREFIX.length)
        : right.sortKey;
      const cmp = lVal < rVal ? -1 : lVal > rVal ? 1 : 0;
      valueOrder = sort.descending ? -cmp : cmp;
    }
  }
  if (valueOrder !== 0) return valueOrder;
  return left.ulid < right.ulid ? -1 : left.ulid > right.ulid ? 1 : 0;
}

export function sameCursor(a: GridCursor | null | undefined, b: GridCursor | null | undefined): boolean {
  if (!a || !b) return false;
  return a.sortKey === b.sortKey && a.ulid === b.ulid;
}

/**
 * Strips any UI-only or forbidden keys (`orgId`, `sort`, `offset`, etc.) so the wire payload
 * matches Rust `GridFilters` (`deny_unknown_fields`: `bookCode`, `currency`, `period`, `accountId`).
 */
export function wireGridFilters(raw: Record<string, unknown>): GridFilters {
  const periodRaw = raw['period'];
  const periodObj =
    periodRaw && typeof periodRaw === 'object' ? (periodRaw as Record<string, unknown>) : {};
  return {
    bookCode: String(raw['bookCode'] ?? ''),
    currency: String(raw['currency'] ?? ''),
    period: {
      start: String(periodObj['start'] ?? ''),
      end: String(periodObj['end'] ?? ''),
    },
    accountId: String(raw['accountId'] ?? ''),
  };
}

/**
 * Builds a strict wire `WindowRequest` payload matching `erp-sdk@4f8a044b08d4`
 * (`deny_unknown_fields`: `queryEpoch`, `filters`, `cursor`, `pinnedWatermark`, `limit`).
 */
export function buildWireWindowRequest(params: {
  queryEpoch: number;
  filters: Record<string, unknown>;
  cursor: GridCursor | null;
  pinnedWatermark: string | null;
  limit: number;
}): JsonObject {
  return {
    queryEpoch: params.queryEpoch,
    filters: wireGridFilters(params.filters),
    cursor: params.cursor ? { sortKey: params.cursor.sortKey, ulid: params.cursor.ulid } : null,
    pinnedWatermark: params.pinnedWatermark,
    limit: params.limit,
  };
}

export type GridRowAbsenceReason =
  | 'none'
  | 'hidden_by_filter'
  | 'deleted'
  | 'snapshot_expired'
  | 'search_incomplete'
  | 'unauthorized'
  | 'unavailable';

export function isGridSnapshotExpiredError(error: unknown): boolean {
  if (error instanceof GridProblemError) {
    const code = error.problem.code.toLowerCase();
    const detail = error.problem.detail.toLowerCase();
    return (
      error.problem.status === 422 &&
      (code === 'aifina.studio.invalid_session' ||
        code === 'axioma.analytics.invalid_grid_window') &&
      (detail.includes('snapshot changed') ||
        detail.includes('snapshot mismatch') ||
        detail.includes('watermark mismatch') ||
        detail.includes('stale epoch') ||
        detail.includes('superseded grid read') ||
        detail.includes('changed filters'))
    );
  }
  if (error instanceof Error) {
    const msg = error.message.toLowerCase();
    return (
      msg.includes('snapshot changed') ||
      msg.includes('snapshot mismatch') ||
      msg.includes('watermark mismatch') ||
      msg.includes('stale epoch')
    );
  }
  return false;
}

export function isUnauthorizedError(error: unknown): boolean {
  return error instanceof GridProblemError && error.problem.status === 403;
}

export function isServiceUnavailableError(error: unknown): boolean {
  return error instanceof GridProblemError && error.problem.status === 503;
}

export function displayKeyOf(row: GridRow): string {
  const cell = row.cells['code'];
  if (cell && 'text' in cell) return cell.text;
  return '';
}

export function cellTextOf(row: GridRow, column: string): string {
  const cell = row.cells[column];
  if (!cell) return '';
  if ('text' in cell) return cell.text;
  return cell.minor;
}

export interface GridSavedEditor {
  rowId: string;
  displayKey: string;
  column: string;
  draft: string;
  baseRevision: string | null;
  baseValue: string | null;
  dirty: boolean;
  reason: GridRowAbsenceReason;
  serverRevision: string | null;
  serverValue: string | null;
  needsRecalculation: boolean;
  message: string;
}

export interface GridLocateResult {
  found: boolean;
  windowIndex: number | null;
  rowIndex: number | null;
  row: GridRow | null;
  rowRevision: string | null;
  reason: GridRowAbsenceReason;
  snapshotChanged: boolean;
  versionChanged: boolean;
  exhausted: boolean;
  nextWindowIndex: number | null;
  windowsScanned: number;
  message: string;
}

export function hasVersionConflict(editor: GridSavedEditor | null): boolean {
  return (
    editor !== null &&
    editor.serverRevision !== null &&
    editor.baseRevision !== null &&
    editor.serverRevision !== editor.baseRevision
  );
}
