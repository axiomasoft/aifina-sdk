/**
 * Cursor-windowed grid data source with strict LRU cap (`<= 3` decoded windows), epoch/watermark
 * stale-response rejection, snapshot-expiry recovery, and external row-key editor anchoring.
 */

import {
  buildWireWindowRequest,
  cellTextOf,
  displayKeyOf,
  GRID_WINDOW_LIMIT,
  GridProblemError,
  isGridSnapshotExpiredError,
  isServiceUnavailableError,
  isUnauthorizedError,
  MAX_RESIDENT_WINDOWS,
  wireGridFilters,
  type GridCall,
  type GridCursor,
  type GridFilters,
  type GridLocateResult,
  type GridRow,
  type GridSavedEditor,
  type GridSortSpec,
  type GridWindowDto,
  type JsonObject,
} from './gridModels';

export interface GridEditorStoreSnapshot {
  scopeKey: string;
  savedEditor: GridSavedEditor | null;
  focusTargetRowId: string | null;
}

/**
 * External store living outside destroyable Vue components and the 3-window LRU cache.
 * Keyed strictly by `${orgId}::${scopeKey}` so switching organizations never leaks drafts.
 */
export class GridEditorStore {
  private readonly entries = new Map<string, GridEditorStoreSnapshot>();

  private key(orgId: string, scopeKey: string): string {
    return `${orgId}::${scopeKey}`;
  }

  get(orgId: string, scopeKey: string): GridEditorStoreSnapshot | null {
    const found = this.entries.get(this.key(orgId, scopeKey));
    if (!found) return null;
    return {
      scopeKey: found.scopeKey,
      savedEditor: found.savedEditor ? { ...found.savedEditor } : null,
      focusTargetRowId: found.focusTargetRowId,
    };
  }

  save(orgId: string, snapshot: GridEditorStoreSnapshot): void {
    this.entries.set(this.key(orgId, snapshot.scopeKey), {
      scopeKey: snapshot.scopeKey,
      savedEditor: snapshot.savedEditor ? { ...snapshot.savedEditor } : null,
      focusTargetRowId: snapshot.focusTargetRowId,
    });
  }

  clearScope(orgId: string, scopeKey: string): void {
    this.entries.delete(this.key(orgId, scopeKey));
  }

  clearOrg(orgId: string): void {
    const prefix = `${orgId}::`;
    for (const k of [...this.entries.keys()]) {
      if (k.startsWith(prefix)) this.entries.delete(k);
    }
  }
}

function decodeWindowDto(raw: JsonObject): GridWindowDto {
  const queryEpoch = raw['queryEpoch'];
  const pinnedWatermark = raw['pinnedWatermark'];
  const rowsRaw = raw['rows'];
  if (
    typeof queryEpoch !== 'number' ||
    typeof pinnedWatermark !== 'string' ||
    !Array.isArray(rowsRaw)
  ) {
    throw new Error('Malformed GridWindowDto response');
  }
  const cursorRaw = raw['cursor'];
  let cursor: GridCursor | null = null;
  if (cursorRaw !== null && cursorRaw !== undefined) {
    if (
      typeof cursorRaw !== 'object' ||
      typeof (cursorRaw as Record<string, unknown>)['sortKey'] !== 'string' ||
      typeof (cursorRaw as Record<string, unknown>)['ulid'] !== 'string'
    ) {
      throw new Error('Malformed GridCursor in GridWindowDto');
    }
    cursor = {
      sortKey: String((cursorRaw as Record<string, unknown>)['sortKey']),
      ulid: String((cursorRaw as Record<string, unknown>)['ulid']),
    };
  }
  const rows: GridRow[] = rowsRaw.map((item) => {
    const r = item as Record<string, unknown>;
    const key = r['key'] as Record<string, unknown>;
    const row: GridRow = {
      key: { sortKey: String(key['sortKey']), ulid: String(key['ulid']) },
      cells: (r['cells'] ?? {}) as GridRow['cells'],
    };
    if (typeof r['revision'] === 'string') {
      row.revision = r['revision'];
    }
    return row;
  });
  return {
    queryEpoch,
    pinnedWatermark,
    cursor,
    pinnedFooterRows: Array.isArray(raw['pinnedFooterRows'])
      ? (raw['pinnedFooterRows'] as GridWindowDto['pinnedFooterRows'])
      : [],
    rows,
  };
}

export class WindowedGridSource {
  private readonly call: GridCall;
  private readonly limit: number;
  private readonly maxResidentWindows: number;
  private readonly editorStore: GridEditorStore;
  readonly scopeKey: string;

  private orgId: string;
  private filters: GridFilters | null = null;
  private sort: GridSortSpec | null = null;
  private queryEpoch = 0;
  private pinnedWatermark: string | null = null;
  private lastKnownRevision: string | null = null;
  private hasMoreKnown = true;
  private maxKnownWindowIndex = -1;

  /**
   * Compact cursor anchors ONLY (no row data) so sequential cursor navigation can reach
   * window 100 (`08001`) without exceeding `maxResidentWindows = 3` decoded windows.
   */
  private readonly nextCursors = new Map<number, GridCursor | null>();

  /** Decoded LRU cache capped strictly at `maxResidentWindows` (3). */
  private readonly lru = new Map<number, GridWindowDto>();

  maxResidentWindowsSeen = 0;
  discardedPrefetches = 0;
  lastError: GridProblemError | null = null;
  accessDenied = false;
  serviceUnavailable = false;
  snapshotExpiredNotice = false;

  constructor(options: {
    call: GridCall;
    editorStore: GridEditorStore;
    orgId: string;
    scopeKey?: string;
    limit?: number;
    maxResidentWindows?: number;
  }) {
    this.call = options.call;
    this.editorStore = options.editorStore;
    this.orgId = options.orgId;
    this.scopeKey = options.scopeKey ?? 'o16-list';
    this.limit = options.limit ?? GRID_WINDOW_LIMIT;
    this.maxResidentWindows = Math.min(options.maxResidentWindows ?? MAX_RESIDENT_WINDOWS, MAX_RESIDENT_WINDOWS);
  }

  get currentOrgId(): string {
    return this.orgId;
  }

  get currentEpoch(): number {
    return this.queryEpoch;
  }

  get currentWatermark(): string | null {
    return this.pinnedWatermark;
  }

  get currentFilters(): GridFilters | null {
    return this.filters ? wireGridFilters(this.filters as unknown as Record<string, unknown>) : null;
  }

  get currentSort(): GridSortSpec | null {
    return this.sort ? { ...this.sort } : null;
  }

  get residentWindows(): number {
    return this.lru.size;
  }

  get savedEditor(): GridSavedEditor | null {
    return this.editorStore.get(this.orgId, this.scopeKey)?.savedEditor ?? null;
  }

  get focusTargetRowId(): string | null {
    return this.editorStore.get(this.orgId, this.scopeKey)?.focusTargetRowId ?? null;
  }

  switchOrg(newOrgId: string): void {
    if (this.orgId === newOrgId) return;
    this.orgId = newOrgId;
    this.queryEpoch += 1;
    this.pinnedWatermark = null;
    this.lru.clear();
    this.nextCursors.clear();
    this.hasMoreKnown = true;
    this.maxKnownWindowIndex = -1;
    this.lastError = null;
    this.accessDenied = false;
    this.serviceUnavailable = false;
    this.snapshotExpiredNotice = false;
  }

  reset(filters: Record<string, unknown>, options?: { sort?: GridSortSpec; clearWatermark?: boolean }): number {
    this.queryEpoch += 1;
    this.filters = wireGridFilters(filters);
    if (options?.sort) this.sort = { ...options.sort };
    if (options?.clearWatermark ?? true) {
      this.pinnedWatermark = null;
    }
    this.lru.clear();
    this.nextCursors.clear();
    this.hasMoreKnown = true;
    this.maxKnownWindowIndex = -1;
    this.lastError = null;
    this.accessDenied = false;
    this.serviceUnavailable = false;
    this.snapshotExpiredNotice = false;
    return this.queryEpoch;
  }

  private touchLru(index: number, page: GridWindowDto): void {
    if (this.lru.has(index)) {
      this.lru.delete(index);
    }
    this.lru.set(index, page);
    while (this.lru.size > this.maxResidentWindows) {
      const oldestKey = this.lru.keys().next().value;
      if (oldestKey === undefined) break;
      this.lru.delete(oldestKey);
    }
    if (this.lru.size > this.maxResidentWindowsSeen) {
      this.maxResidentWindowsSeen = this.lru.size;
    }
  }

  private cursorBeforeWindow(windowIndex: number): GridCursor | null {
    if (windowIndex === 0) return null;
    return this.nextCursors.get(windowIndex - 1) ?? null;
  }

  async page(windowIndex: number): Promise<GridWindowDto | null> {
    if (!this.filters) throw new Error('Grid filters not initialized; call reset() first');
    const cached = this.lru.get(windowIndex);
    if (cached) {
      this.touchLru(windowIndex, cached);
      return cached;
    }
    if (windowIndex > 0 && !this.nextCursors.has(windowIndex - 1)) {
      return null;
    }
    if (windowIndex > 0 && this.nextCursors.get(windowIndex - 1) === null) {
      return null;
    }

    const requestEpoch = this.queryEpoch;
    const requestWatermark = this.pinnedWatermark;
    const requestOrg = this.orgId;
    const requestCursor = this.cursorBeforeWindow(windowIndex);

    const payload = buildWireWindowRequest({
      queryEpoch: requestEpoch,
      filters: this.filters as unknown as Record<string, unknown>,
      cursor: requestCursor,
      pinnedWatermark: requestWatermark,
      limit: this.limit,
    });

    let raw: JsonObject;
    try {
      raw = await this.call(payload);
    } catch (error) {
      // Discard errors belonging to a superseded epoch or org switch.
      if (requestEpoch !== this.queryEpoch || requestOrg !== this.orgId) {
        this.discardedPrefetches += 1;
        return null;
      }
      if (isUnauthorizedError(error)) {
        this.lru.clear();
        this.nextCursors.clear();
        this.accessDenied = true;
        this.serviceUnavailable = false;
        this.lastError = error instanceof GridProblemError ? error : null;
        throw error;
      }
      if (isServiceUnavailableError(error)) {
        this.serviceUnavailable = true;
        this.accessDenied = false;
        this.lastError = error instanceof GridProblemError ? error : null;
        throw error;
      }
      if (isGridSnapshotExpiredError(error)) {
        this.snapshotExpiredNotice = true;
        this.lastError = error instanceof GridProblemError ? error : null;
        throw error;
      }
      this.lastError = error instanceof GridProblemError ? error : null;
      throw error;
    }

    const dto = decodeWindowDto(raw);

    // Discard stale responses from prior epochs, orgs, or watermarks.
    if (
      requestEpoch !== this.queryEpoch ||
      requestOrg !== this.orgId ||
      dto.queryEpoch !== this.queryEpoch ||
      (this.pinnedWatermark !== null && dto.pinnedWatermark !== this.pinnedWatermark)
    ) {
      this.discardedPrefetches += 1;
      return null;
    }

    this.pinnedWatermark = dto.pinnedWatermark;
    this.lastKnownRevision = dto.pinnedWatermark;
    this.accessDenied = false;
    this.serviceUnavailable = false;
    this.lastError = null;
    this.nextCursors.set(windowIndex, dto.cursor);
    if (windowIndex > this.maxKnownWindowIndex) {
      this.maxKnownWindowIndex = windowIndex;
    }
    this.hasMoreKnown = dto.cursor !== null;
    this.touchLru(windowIndex, dto);
    return dto;
  }

  /**
   * Fires a prefetch that is intentionally allowed to finish later (e.g. after epoch/sort/org change)
   * so tests and UI can verify stale prefetch discarding.
   */
  prefetchInBackground(windowIndex: number): Promise<GridWindowDto | null> {
    return this.page(windowIndex).catch(() => null);
  }

  /**
   * Navigates strictly via exclusive cursors (zero `offset`) to `targetWindowIndex`, keeping
   * at most `maxResidentWindows` (3) decoded windows resident at every step.
   */
  async seekToWindow(targetWindowIndex: number): Promise<GridWindowDto | null> {
    for (let idx = 0; idx <= targetWindowIndex; idx += 1) {
      if (idx > 0 && !this.nextCursors.has(idx - 1)) {
        return null;
      }
      if (idx > 0 && this.nextCursors.get(idx - 1) === null) {
        return null;
      }
      const win = await this.page(idx);
      if (!win) return null;
      if (idx === targetWindowIndex) return win;
    }
    return null;
  }

  /**
   * Anchors an in-progress edit to a stable row key and base revision outside the LRU cache.
   */
  startEdit(params: {
    row: GridRow;
    column: string;
    draft: string;
    dirty?: boolean;
  }): GridSavedEditor {
    const editor: GridSavedEditor = {
      rowId: params.row.key.ulid,
      displayKey: displayKeyOf(params.row),
      column: params.column,
      draft: params.draft,
      baseRevision: params.row.revision ?? this.lastKnownRevision,
      baseValue: cellTextOf(params.row, params.column),
      dirty: params.dirty ?? true,
      reason: 'none',
      serverRevision: null,
      serverValue: null,
      needsRecalculation: false,
      message: '',
    };
    this.editorStore.save(this.orgId, {
      scopeKey: this.scopeKey,
      savedEditor: editor,
      focusTargetRowId: editor.rowId,
    });
    return editor;
  }

  updateDraft(draft: string): GridSavedEditor | null {
    const current = this.savedEditor;
    if (!current) return null;
    const updated: GridSavedEditor = { ...current, draft, dirty: true };
    this.editorStore.save(this.orgId, {
      scopeKey: this.scopeKey,
      savedEditor: updated,
      focusTargetRowId: updated.rowId,
    });
    return updated;
  }

  markTrackedRowHidden(reason: GridSavedEditor['reason'], message: string): void {
    const current = this.savedEditor;
    if (!current) return;
    this.editorStore.save(this.orgId, {
      scopeKey: this.scopeKey,
      savedEditor: { ...current, reason, message },
      focusTargetRowId: current.rowId,
    });
  }

  /**
   * Scans cursor windows to locate a row by its stable ULID without substituting a neighbor row.
   * Recovers cleanly from snapshot expiry by resetting the watermark once and re-scanning.
   */
  async locateRowByKey(
    rowId: string,
    options?: { maxWindows?: number; allowSnapshotRetry?: boolean },
  ): Promise<GridLocateResult> {
    const maxWindows = options?.maxWindows ?? 200;
    const allowSnapshotRetry = options?.allowSnapshotRetry ?? true;
    const tracked = this.savedEditor;
    let snapshotChanged = false;
    let windowsScanned = 0;

    for (let idx = 0; idx < maxWindows; idx += 1) {
      let win: GridWindowDto | null;
      try {
        win = await this.page(idx);
      } catch (error) {
        if (isUnauthorizedError(error)) {
          this.markTrackedRowHidden('unauthorized', 'Нет доступа к строке в текущей роли/организации.');
          return {
            found: false,
            windowIndex: null,
            rowIndex: null,
            row: null,
            rowRevision: null,
            reason: 'unauthorized',
            snapshotChanged,
            versionChanged: false,
            exhausted: true,
            nextWindowIndex: null,
            windowsScanned,
            message: 'Доступ запрещён (403). Данные скрыты.',
          };
        }
        if (isServiceUnavailableError(error)) {
          this.markTrackedRowHidden('unavailable', 'Сервис временно недоступен (503). Черновик сохранён.');
          return {
            found: false,
            windowIndex: null,
            rowIndex: null,
            row: null,
            rowRevision: null,
            reason: 'unavailable',
            snapshotChanged,
            versionChanged: false,
            exhausted: false,
            nextWindowIndex: idx,
            windowsScanned,
            message: 'Сервис недоступен (503). Повторите попытку позже.',
          };
        }
        if (isGridSnapshotExpiredError(error)) {
          if (allowSnapshotRetry && this.filters) {
            snapshotChanged = true;
            this.reset(this.filters as unknown as Record<string, unknown>, {
              clearWatermark: true,
            });
            return this.locateRowByKey(rowId, {
              maxWindows,
              allowSnapshotRetry: false,
            }).then((res) => ({ ...res, snapshotChanged: true }));
          }
          this.markTrackedRowHidden('snapshot_expired', 'Снимок данных истёк. Черновик сохранён.');
          return {
            found: false,
            windowIndex: null,
            rowIndex: null,
            row: null,
            rowRevision: null,
            reason: 'snapshot_expired',
            snapshotChanged: true,
            versionChanged: false,
            exhausted: true,
            nextWindowIndex: null,
            windowsScanned,
            message: 'Снимок истёк и не может быть повторно прочитан.',
          };
        }
        throw error;
      }

      if (!win) {
        const isFilteredOut = this.filters !== null && this.filters.bookCode !== 'MGMT';
        const reason = isFilteredOut ? 'hidden_by_filter' : 'deleted';
        const message = isFilteredOut
          ? 'Строка скрыта текущим фильтром. Черновик сохранён.'
          : 'Строка удалена в новом снимке. Соседняя строка не подставляется.';
        this.markTrackedRowHidden(reason, message);
        return {
          found: false,
          windowIndex: null,
          rowIndex: null,
          row: null,
          rowRevision: null,
          reason,
          snapshotChanged,
          versionChanged: false,
          exhausted: true,
          nextWindowIndex: null,
          windowsScanned,
          message,
        };
      }

      windowsScanned += 1;
      const rowIndex = win.rows.findIndex((r) => r.key.ulid === rowId);
      if (rowIndex !== -1) {
        const foundRow = win.rows[rowIndex]!;
        const serverRevision = foundRow.revision ?? win.pinnedWatermark;
        const versionChanged =
          tracked !== null &&
          tracked.rowId === rowId &&
          tracked.baseRevision !== null &&
          serverRevision !== tracked.baseRevision;
        if (tracked && tracked.rowId === rowId) {
          const updated: GridSavedEditor = {
            ...tracked,
            reason: 'none',
            serverRevision,
            serverValue: cellTextOf(foundRow, tracked.column),
            needsRecalculation: versionChanged,
            message: versionChanged
              ? `Обнаружена новая редакция (${tracked.baseRevision} → ${serverRevision}). Сравните оба значения.`
              : 'Строка найдена. Фокус и ввод возвращены по ключу.',
          };
          this.editorStore.save(this.orgId, {
            scopeKey: this.scopeKey,
            savedEditor: updated,
            focusTargetRowId: rowId,
          });
        }
        return {
          found: true,
          windowIndex: idx,
          rowIndex,
          row: foundRow,
          rowRevision: serverRevision,
          reason: 'none',
          snapshotChanged,
          versionChanged,
          exhausted: true,
          nextWindowIndex: null,
          windowsScanned,
          message: versionChanged
            ? 'Найдена обновлённая версия строки.'
            : 'Строка найдена по стабильному ключу.',
        };
      }

      if (win.cursor === null) {
        const isFilteredOut = this.filters !== null && this.filters.bookCode !== 'MGMT';
        const reason = isFilteredOut ? 'hidden_by_filter' : 'deleted';
        const message = isFilteredOut
          ? 'Строка скрыта текущим фильтром. Черновик сохранён.'
          : 'Строка удалена в новом снимке. Соседняя строка не подставляется.';
        this.markTrackedRowHidden(reason, message);
        return {
          found: false,
          windowIndex: null,
          rowIndex: null,
          row: null,
          rowRevision: null,
          reason,
          snapshotChanged,
          versionChanged: false,
          exhausted: true,
          nextWindowIndex: null,
          windowsScanned,
          message,
        };
      }
    }

    this.markTrackedRowHidden('search_incomplete', 'Достигнут лимит сканирования окон.');
    return {
      found: false,
      windowIndex: null,
      rowIndex: null,
      row: null,
      rowRevision: null,
      reason: 'search_incomplete',
      snapshotChanged,
      versionChanged: false,
      exhausted: false,
      nextWindowIndex: maxWindows,
      windowsScanned,
      message: `Прервано после ${windowsScanned} окон.`,
    };
  }
}
