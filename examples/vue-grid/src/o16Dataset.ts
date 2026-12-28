/**
 * Local simulated O16 server enforcing exact `erp-sdk@4f8a044b08d4` `WindowRequest` /
 * `GridFilters` wire rules (`deny_unknown_fields`, no `offset`, no `orgId`, no `sort` on wire).
 */

import {
  compareSortKeys,
  defaultO16Sort,
  GRID_WINDOW_LIMIT,
  GridProblemError,
  SORT_KEY_V1_NULL,
  SORT_KEY_V1_PRESENT_PREFIX,
  WIRE_GRID_FILTER_KEYS,
  WIRE_WINDOW_REQUEST_KEYS,
  type GridCursor,
  type GridSortSpec,
  type JsonObject,
} from './gridModels';

export interface O16Record {
  readonly index: number;
  readonly ulid: string;
  readonly code: string;
  value: string | null;
  revision: string;
  deleted: boolean;
}

export type O16ViewScope = 'all_rows' | 'only_value_two' | 'empty_set';

export interface DeferredGate {
  promise: Promise<void>;
  release: () => void;
}

export function createDeferredGate(): DeferredGate {
  let releaseFn: () => void = () => undefined;
  const promise = new Promise<void>((resolve) => {
    releaseFn = resolve;
  });
  return { promise, release: releaseFn };
}

export function rowIdForPosition(pos: number): string {
  return `row_${String(pos).padStart(26, '0')}`;
}

export function codeForPosition(pos: number): string {
  return String(pos).padStart(5, '0');
}

function sortKeyForValue(value: string | null): string {
  return value === null ? SORT_KEY_V1_NULL : `${SORT_KEY_V1_PRESENT_PREFIX}${value}`;
}

export class O16SimulatedServer {
  readonly totalRows: number;
  readonly initialWatermark: number;
  watermark: number;
  activeOrgId = 'org-alpha';
  denyWith403 = false;
  failWith503 = false;
  enforceStrictWire = true;
  viewScope: O16ViewScope = 'all_rows';
  sortSpec: GridSortSpec = defaultO16Sort();
  writeCount = 0;

  readonly capturedRequests: JsonObject[] = [];
  private readonly records: O16Record[];
  private readonly gates = new Map<string, DeferredGate>();
  private cachedSortKey: string | null = null;
  private cachedEligible: O16Record[] = [];

  constructor(options?: { totalRows?: number; initialWatermark?: number }) {
    this.totalRows = options?.totalRows ?? 10000;
    this.initialWatermark = options?.initialWatermark ?? 100;
    this.watermark = this.initialWatermark;
    this.records = Array.from({ length: this.totalRows }, (_, i) => {
      const pos = i + 1;
      const value = pos <= 81 ? '1' : pos <= 9998 ? '2' : null;
      return {
        index: pos,
        ulid: rowIdForPosition(pos),
        code: codeForPosition(pos),
        value,
        revision: 'rev-1',
        deleted: false,
      };
    });
  }

  recordByPosition(pos: number): O16Record {
    const rec = this.records[pos - 1];
    if (!rec) throw new RangeError(`O16 position out of range: ${pos}`);
    return rec;
  }

  setSortView(sort: GridSortSpec): void {
    this.sortSpec = { ...sort };
    this.cachedSortKey = null;
  }

  setViewScope(scope: O16ViewScope): void {
    this.viewScope = scope;
    this.cachedSortKey = null;
  }

  holdRequest(epoch: number, cursorUlid: string | null): DeferredGate {
    const gate = createDeferredGate();
    this.gates.set(`epoch:${epoch}:cursor:${cursorUlid ?? 'null'}`, gate);
    return gate;
  }

  releaseAllGates(): void {
    for (const gate of this.gates.values()) {
      gate.release();
    }
    this.gates.clear();
  }

  rotateSnapshot(options?: { updateRow00081Value?: string }): void {
    this.watermark += 1;
    if (options?.updateRow00081Value !== undefined) {
      const target = this.recordByPosition(81);
      target.value = options.updateRow00081Value;
      target.revision = `rev-${this.watermark - this.initialWatermark + 1}`;
    }
    this.cachedSortKey = null;
  }

  deleteRowOnNewSnapshot(pos: number): void {
    this.watermark += 1;
    this.recordByPosition(pos).deleted = true;
    this.cachedSortKey = null;
  }

  async fetch(request: JsonObject): Promise<JsonObject> {
    this.capturedRequests.push(structuredClone(request));

    if (this.enforceStrictWire) {
      const allowedTop = new Set<string>(WIRE_WINDOW_REQUEST_KEYS);
      for (const key of Object.keys(request)) {
        if (!allowedTop.has(key)) {
          throw new GridProblemError({
            type: 'urn:axioma:problem:analytics:invalid_grid_window',
            code: 'axioma.analytics.invalid_grid_window',
            status: 422,
            title: 'Invalid window request',
            detail: `unknown field '${key}' rejected by WindowRequest deny_unknown_fields`,
          });
        }
      }
      const filters = request['filters'];
      if (!filters || typeof filters !== 'object' || Array.isArray(filters)) {
        throw new GridProblemError({
          type: 'urn:axioma:problem:analytics:invalid_grid_window',
          code: 'axioma.analytics.invalid_grid_window',
          status: 422,
          title: 'Invalid filters',
          detail: 'filters must be an object',
        });
      }
      const allowedFilters = new Set<string>(WIRE_GRID_FILTER_KEYS);
      for (const key of Object.keys(filters as JsonObject)) {
        if (!allowedFilters.has(key)) {
          throw new GridProblemError({
            type: 'urn:axioma:problem:analytics:invalid_grid_window',
            code: 'axioma.analytics.invalid_grid_window',
            status: 422,
            title: 'Invalid filters',
            detail: `unknown filter field '${key}' rejected by GridFilters deny_unknown_fields`,
          });
        }
      }
    }

    if (this.denyWith403) {
      throw new GridProblemError({
        type: 'urn:aifina:problem:auth:permission_denied',
        code: 'aifina.auth.permission_denied',
        status: 403,
        title: 'Forbidden',
        detail: 'Report scope denied for active organization/role',
      });
    }

    if (this.failWith503) {
      throw new GridProblemError({
        type: 'urn:aifina:problem:studio:grid_busy',
        code: 'aifina.studio.grid_busy',
        status: 503,
        title: 'Service Unavailable',
        detail: 'Grid window backend temporarily unavailable',
      });
    }

    const limitRaw = request['limit'];
    const limit = typeof limitRaw === 'number' ? limitRaw : GRID_WINDOW_LIMIT;
    if (!Number.isInteger(limit) || limit < 80 || limit > 200) {
      throw new GridProblemError({
        type: 'urn:axioma:problem:analytics:invalid_grid_window',
        code: 'axioma.analytics.invalid_grid_window',
        status: 422,
        title: 'Invalid window limit',
        detail: 'window limit must be 80..200',
      });
    }

    const epoch = typeof request['queryEpoch'] === 'number' ? request['queryEpoch'] : 0;
    const cursorRaw = request['cursor'] as GridCursor | null | undefined;
    const cursor: GridCursor | null =
      cursorRaw && typeof cursorRaw === 'object'
        ? { sortKey: String(cursorRaw.sortKey), ulid: String(cursorRaw.ulid) }
        : null;

    const gateKey = `epoch:${epoch}:cursor:${cursor?.ulid ?? 'null'}`;
    const gate = this.gates.get(gateKey);
    if (gate) {
      this.gates.delete(gateKey);
      await gate.promise;
    }

    const reqPin = request['pinnedWatermark'];
    const currentPin = String(this.watermark);
    if (reqPin !== null && reqPin !== undefined && String(reqPin) !== currentPin) {
      throw new GridProblemError({
        type: 'urn:aifina:problem:studio:invalid_session',
        code: 'aifina.studio.invalid_session',
        status: 422,
        title: 'Snapshot changed',
        detail: 'Window snapshot changed: watermark mismatch',
      });
    }

    const filters = request['filters'] as JsonObject;
    const bookCode = String(filters['bookCode'] ?? '');
    const effectiveScope: O16ViewScope =
      bookCode === 'VAL2'
        ? 'only_value_two'
        : bookCode === 'EMPTY'
          ? 'empty_set'
          : this.viewScope;

    const sort = this.sortSpec;
    const cacheKey = `${this.watermark}|${effectiveScope}|${sort.field}|${sort.descending}|${sort.nullsFirst}`;
    let eligible: O16Record[];
    if (this.cachedSortKey === cacheKey) {
      eligible = this.cachedEligible;
    } else {
      eligible = this.records
        .filter((r) => {
          if (r.deleted) return false;
          if (effectiveScope === 'only_value_two') return r.value === '2';
          if (effectiveScope === 'empty_set') return false;
          return true;
        })
        .sort((a, b) =>
          compareSortKeys(
            { sortKey: sortKeyForValue(a.value), ulid: a.ulid },
            { sortKey: sortKeyForValue(b.value), ulid: b.ulid },
            sort,
          ),
        );
      this.cachedSortKey = cacheKey;
      this.cachedEligible = eligible;
    }

    let startIndex = 0;
    if (cursor !== null) {
      startIndex = eligible.length;
      for (let i = 0; i < eligible.length; i += 1) {
        const candidate = eligible[i]!;
        const key: GridCursor = { sortKey: sortKeyForValue(candidate.value), ulid: candidate.ulid };
        if (compareSortKeys(cursor, key, sort) < 0) {
          startIndex = i;
          break;
        }
      }
    }

    const endIndex = Math.min(startIndex + limit, eligible.length);
    const slice = eligible.slice(startIndex, endIndex);
    const hasMore = endIndex < eligible.length;
    const last = slice.at(-1);
    const nextCursor: GridCursor | null =
      hasMore && last ? { sortKey: sortKeyForValue(last.value), ulid: last.ulid } : null;

    return {
      queryEpoch: epoch,
      pinnedWatermark: currentPin,
      cursor: nextCursor,
      pinnedFooterRows: [
        {
          code: { text: 'TOTAL' },
          value: { text: String(eligible.length) },
          amount: { minor: String(eligible.length * 100), currency: 'RUB' },
        },
      ],
      rows: slice.map((r) => ({
        key: { sortKey: sortKeyForValue(r.value), ulid: r.ulid },
        revision: r.revision,
        cells: {
          code: { text: r.code },
          value: { text: r.value ?? '' },
        },
      })),
    };
  }
}
