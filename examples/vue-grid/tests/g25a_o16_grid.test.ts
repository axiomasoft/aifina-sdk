import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { createApp, h, nextTick } from 'vue';
import { afterEach, describe, expect, it } from 'vitest';
import GridWorkbench from '../src/GridWorkbench.vue';
import {
  cellTextOf,
  displayKeyOf,
  GridProblemError,
  type GridRow,
  type JsonObject,
  WIRE_GRID_FILTER_KEYS,
  WIRE_WINDOW_REQUEST_KEYS,
} from '../src/gridModels';
import { O16SimulatedServer, rowIdForPosition } from '../src/o16Dataset';
import { GridEditorStore, WindowedGridSource } from '../src/windowedGridSource';

const BASE_FILTERS: Record<string, unknown> = {
  bookCode: 'MGMT',
  currency: 'RUB',
  period: { start: '2026-01-01', end: '2026-12-31' },
  accountId: 'acc_01J00000000000000000000016',
  orgId: 'org-should-be-stripped',
};

function assertStrictWireRequest(req: JsonObject): void {
  const allowedTop = new Set<string>(WIRE_WINDOW_REQUEST_KEYS);
  expect(Object.keys(req).sort()).toEqual([...allowedTop].sort());
  expect(req).not.toHaveProperty('offset');
  expect(req).not.toHaveProperty('sort');
  expect(req['limit']).toBe(80);
  const filters = req['filters'] as Record<string, unknown>;
  expect(Object.keys(filters).sort()).toEqual([...WIRE_GRID_FILTER_KEYS].sort());
  expect(filters).not.toHaveProperty('orgId');
  const period = filters['period'] as Record<string, unknown>;
  expect(Object.keys(period).sort()).toEqual(['end', 'start']);
}

async function flush(turns = 8): Promise<void> {
  for (let i = 0; i < turns; i += 1) {
    await Promise.resolve();
  }
  await nextTick();
}

const mountedCleanups: Array<() => void> = [];
afterEach(() => {
  while (mountedCleanups.length > 0) {
    mountedCleanups.pop()?.();
  }
});

function mountWorkbench(server: O16SimulatedServer, editorStore: GridEditorStore, initialOrgId = 'org-alpha') {
  const host = document.createElement('div');
  document.body.append(host);
  let exposed: InstanceType<typeof GridWorkbench> | null = null;
  const app = createApp({
    render() {
      return h(GridWorkbench, {
        server,
        editorStore,
        initialOrgId,
        ref: (el: unknown) => {
          exposed = el as InstanceType<typeof GridWorkbench> | null;
        },
      });
    },
  });
  app.mount(host);
  const cleanup = () => {
    app.unmount();
    host.remove();
  };
  mountedCleanups.push(cleanup);
  return { host, app, cleanup, getExposed: () => exposed! };
}

describe('G25a / Z318 (O16) Vue cursor-windowed grid', () => {
  it('verifies ascending/descending order across 10,000 rows, boundary positions, and strict wire rules', async () => {
    const server = new O16SimulatedServer();
    const store = new GridEditorStore();
    const source = new WindowedGridSource({
      call: (req) => server.fetch(req),
      editorStore: store,
      orgId: 'org-alpha',
    });

    // Ascending: 00001..00081 = "1", 00082..09998 = "2", 09999..10000 = ""
    server.setSortView({ field: 'value', descending: false, nullsFirst: false });
    source.reset(BASE_FILTERS, { sort: { field: 'value', descending: false, nullsFirst: false } });
    const w0 = (await source.page(0))!;
    expect(w0.rows).toHaveLength(80);
    expect(displayKeyOf(w0.rows[0]!)).toBe('00001');
    expect(cellTextOf(w0.rows[0]!, 'value')).toBe('1');
    expect(displayKeyOf(w0.rows[79]!)).toBe('00080');
    expect(cellTextOf(w0.rows[79]!, 'value')).toBe('1');

    const w1 = (await source.page(1))!;
    expect(displayKeyOf(w1.rows[0]!)).toBe('00081');
    expect(cellTextOf(w1.rows[0]!, 'value')).toBe('1');
    expect(displayKeyOf(w1.rows[1]!)).toBe('00082');
    expect(cellTextOf(w1.rows[1]!, 'value')).toBe('2');

    // Seek to 8001 (window 100, row 0) via cursors only.
    const w100 = (await source.seekToWindow(100))!;
    expect(displayKeyOf(w100.rows[0]!)).toBe('08001');
    expect(cellTextOf(w100.rows[0]!, 'value')).toBe('2');

    // Seek to 9999 and 10000 (window 124, empty values last).
    const w124 = (await source.seekToWindow(124))!;
    expect(w124.cursor).toBeNull();
    expect(displayKeyOf(w124.rows[78]!)).toBe('09999');
    expect(cellTextOf(w124.rows[78]!, 'value')).toBe('');
    expect(displayKeyOf(w124.rows[79]!)).toBe('10000');
    expect(cellTextOf(w124.rows[79]!, 'value')).toBe('');

    expect(source.maxResidentWindowsSeen).toBeLessThanOrEqual(3);
    expect(source.residentWindows).toBeLessThanOrEqual(3);

    // Descending (nulls last, tie-break by ulid ASC): first 00082, last 10000.
    const descSort = { field: 'value', descending: true, nullsFirst: false };
    server.setSortView(descSort);
    source.reset(BASE_FILTERS, { sort: descSort });
    const descFirst = (await source.page(0))!;
    expect(displayKeyOf(descFirst.rows[0]!)).toBe('00082');
    expect(cellTextOf(descFirst.rows[0]!, 'value')).toBe('2');

    const descLast = (await source.seekToWindow(124))!;
    expect(displayKeyOf(descLast.rows[78]!)).toBe('09999');
    expect(cellTextOf(descLast.rows[78]!, 'value')).toBe('');
    expect(displayKeyOf(descLast.rows[79]!)).toBe('10000');
    expect(cellTextOf(descLast.rows[79]!, 'value')).toBe('');
    expect(descLast.cursor).toBeNull();

    expect(source.maxResidentWindowsSeen).toBeLessThanOrEqual(3);
    for (const req of server.capturedRequests) {
      assertStrictWireRequest(req);
    }

    // Negative wire checks: offset, extra orgId, sort key, and invalid limit MUST be rejected (422).
    await expect(
      server.fetch({
        queryEpoch: 1,
        filters: {
          bookCode: 'MGMT',
          currency: 'RUB',
          period: { start: '2026-01-01', end: '2026-12-31' },
          accountId: 'acc_01J00000000000000000000016',
        },
        cursor: null,
        pinnedWatermark: null,
        limit: 80,
        offset: 80,
      }),
    ).rejects.toMatchObject({ name: 'GridProblemError', problem: { status: 422 } });

    await expect(
      server.fetch({
        queryEpoch: 1,
        filters: {
          bookCode: 'MGMT',
          currency: 'RUB',
          period: { start: '2026-01-01', end: '2026-12-31' },
          accountId: 'acc_01J00000000000000000000016',
          orgId: 'org-leak',
        },
        cursor: null,
        pinnedWatermark: null,
        limit: 80,
      }),
    ).rejects.toMatchObject({ name: 'GridProblemError', problem: { status: 422 } });

    await expect(
      server.fetch({
        queryEpoch: 1,
        filters: {
          bookCode: 'MGMT',
          currency: 'RUB',
          period: { start: '2026-01-01', end: '2026-12-31' },
          accountId: 'acc_01J00000000000000000000016',
        },
        cursor: null,
        pinnedWatermark: null,
        limit: 80,
        sort: { field: 'value', direction: 'desc' },
      }),
    ).rejects.toMatchObject({ name: 'GridProblemError', problem: { status: 422 } });

    await expect(
      server.fetch({
        queryEpoch: 1,
        filters: {
          bookCode: 'MGMT',
          currency: 'RUB',
          period: { start: '2026-01-01', end: '2026-12-31' },
          accountId: 'acc_01J00000000000000000000016',
        },
        cursor: null,
        pinnedWatermark: null,
        limit: 40,
      }),
    ).rejects.toMatchObject({ name: 'GridProblemError', problem: { status: 422 } });
  });

  it('executes full Z318 protocol in Vue DOM: draft 00081, filter, sort DESC, seek 8001, stale prefetch drop, snapshot expiry recovery, focus return, untouched 00080', async () => {
    const server = new O16SimulatedServer();
    const store = new GridEditorStore();
    const { host, getExposed } = mountWorkbench(server, store);
    await flush();

    // 1. Initial window 0 shows 00001..00080.
    expect(host.querySelector('[data-testid="row-00080"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="val-00080"]')?.textContent).toBe('1');
    const initialEpoch = getExposed().source.currentEpoch;
    const initialWatermark = getExposed().source.currentWatermark;
    const w0 = (await getExposed().source.page(0))!;
    const initialCursor = w0.cursor;
    expect(initialCursor).toEqual({
      sortKey: 'v1:p:1',
      ulid: rowIdForPosition(80),
    });

    // 2. Anchor edit to row 00081 (outside window 0).
    const w1 = (await getExposed().source.page(1))!;
    const row00081 = w1.rows[0]!;
    expect(displayKeyOf(row00081)).toBe('00081');
    getExposed().beginEditRow(row00081, '1-draft-00081');
    await flush();
    expect(host.querySelector('[data-testid="tracked-editor-panel"]')?.getAttribute('data-row-key')).toBe('00081');

    // Hold a prefetch for epoch 1 cursor=row160 (window 2) BEFORE changing filter/sort.
    const heldGate = server.holdRequest(initialEpoch, w1.cursor!.ulid);
    const pendingOldPrefetch = getExposed().source.prefetchInBackground(2);

    // 3. Filter to VAL2 -> hides 00081, preserves draft outside virtual rows.
    await getExposed().applyFilter('VAL2');
    await flush();
    const panelFiltered = host.querySelector('[data-testid="tracked-editor-panel"]')!;
    expect(panelFiltered.getAttribute('data-reason')).toBe('hidden_by_filter');
    expect((host.querySelector('[data-testid="editor-input-00081"]') as HTMLInputElement).value).toBe('1-draft-00081');

    // 4. Switch sort to DESC and seek to 8001 (window 100) via cursors only.
    await getExposed().toggleSortDirection();
    await flush();
    expect(host.querySelector('[data-testid="row-00082"]')).not.toBeNull();
    await getExposed().loadWindow(100);
    await flush();
    expect(getExposed().source.maxResidentWindowsSeen).toBeLessThanOrEqual(3);
    expect(getExposed().source.residentWindows).toBeLessThanOrEqual(3);

    // 5. Deliver the stale prefetch from epoch 1 -> MUST be discarded!
    const discardedBefore = getExposed().source.discardedPrefetches;
    heldGate.release();
    await pendingOldPrefetch;
    await flush();
    getExposed().syncCounters();
    await flush();
    expect(getExposed().source.discardedPrefetches).toBeGreaterThanOrEqual(discardedBefore + 1);

    // 6. Rotate snapshot (expires previous watermark) and update row 00081 to rev-2 on server.
    server.rotateSnapshot({ updateRow00081Value: '1-server-rev2' });
    const finalEpochBeforeRecover = getExposed().source.currentEpoch;
    expect(finalEpochBeforeRecover).toBeGreaterThan(initialEpoch);

    // 7. Clear filter and recover row 00081 by key across snapshot expiry.
    await getExposed().clearFilterAndRecover();
    await flush();

    const recoveredPanel = host.querySelector('[data-testid="tracked-editor-panel"]')!;
    expect(recoveredPanel.getAttribute('data-reason')).toBe('none');
    expect(recoveredPanel.getAttribute('data-conflict')).toBe('true');

    const inputEl = host.querySelector('[data-testid="editor-input-00081"]') as HTMLInputElement;
    expect(inputEl.value).toBe('1-draft-00081');
    expect(document.activeElement).toBe(inputEl);
    expect(host.querySelector('[data-testid="tracked-comparison"]')?.textContent).toContain('1-draft-00081');
    expect(host.querySelector('[data-testid="tracked-comparison"]')?.textContent).toContain('1-server-rev2');

    // 8. Verify neighbor 00080 and server writeCount remain untouched.
    const row00080 = server.recordByPosition(80);
    expect(row00080.value).toBe('1');
    expect(row00080.revision).toBe('rev-1');
    expect(server.writeCount).toBe(0);
    expect(getExposed().source.maxResidentWindowsSeen).toBeLessThanOrEqual(3);

    for (const req of server.capturedRequests) {
      assertStrictWireRequest(req);
    }

    const metricsPath = process.env['G25A_METRICS_PATH'];
    if (metricsPath) {
      const metrics = {
        scenario: 'Z318-O16',
        totalRows: server.totalRows,
        windowLimit: 80,
        maxResidentWindowsCap: 3,
        maxResidentWindowsSeen: getExposed().source.maxResidentWindowsSeen,
        initialEpoch,
        initialWatermark,
        initialCursor,
        finalEpoch: getExposed().source.currentEpoch,
        finalWatermark: getExposed().source.currentWatermark,
        discardedPrefetches: getExposed().source.discardedPrefetches,
        totalRequestsSent: server.capturedRequests.length,
        serverWriteCount: server.writeCount,
        row00081Recovered: true,
        row00081Draft: inputEl.value,
        row00081BaseRevision: getExposed().source.savedEditor?.baseRevision,
        row00081ServerRevision: getExposed().source.savedEditor?.serverRevision,
        row00081ServerValue: getExposed().source.savedEditor?.serverValue,
        row00080Value: row00080.value,
        row00080Revision: row00080.revision,
        strictFilterCheckPassed: true,
        focusRestoredInDom: document.activeElement === inputEl,
      };
      mkdirSync(dirname(metricsPath), { recursive: true });
      writeFileSync(metricsPath, JSON.stringify(metrics, null, 2));
    }
  });

  it('handles 403/503 before and after load, org switch isolation, deleted row without substitution, and unmount/remount persistence', async () => {
    // 403 before load hides table and shows error banner
    const server403 = new O16SimulatedServer();
    server403.denyWith403 = true;
    const store403 = new GridEditorStore();
    const m403 = mountWorkbench(server403, store403);
    await flush();
    expect(m403.host.querySelector('[data-testid="grid-error-banner"]')?.getAttribute('data-status')).toBe('403');
    expect(m403.host.querySelector('[data-testid="o16-table"]')).toBeNull();
    m403.cleanup();

    // 503 before load -> recover after retry
    const server503 = new O16SimulatedServer();
    server503.failWith503 = true;
    const store503 = new GridEditorStore();
    const m503 = mountWorkbench(server503, store503);
    await flush();
    expect(m503.host.querySelector('[data-testid="grid-error-banner"]')?.getAttribute('data-status')).toBe('503');
    server503.failWith503 = false;
    await m503.getExposed().reloadFromStart();
    await flush();
    expect(m503.host.querySelector('[data-testid="grid-error-banner"]')).toBeNull();
    expect(m503.host.querySelector('[data-testid="row-00001"]')).not.toBeNull();
    m503.cleanup();

    // Org switch isolation, deleted row no substitution, and remount persistence
    const server = new O16SimulatedServer();
    const sharedStore = new GridEditorStore();
    const first = mountWorkbench(server, sharedStore, 'org-alpha');
    await flush();
    const w1 = (await first.getExposed().source.page(1))!;
    const row81: GridRow = w1.rows[0]!;
    first.getExposed().beginEditRow(row81, 'alpha-only-draft');
    await flush();

    // Switch to org-beta -> zero leak of org-alpha draft
    await first.getExposed().switchOrganization('org-beta');
    await flush();
    expect(first.host.querySelector('[data-testid="tracked-editor-panel"]')).toBeNull();

    // Unmount and remount back in org-alpha -> draft persists and focus returns
    first.cleanup();
    const second = mountWorkbench(server, sharedStore, 'org-alpha');
    await flush();
    const remountedInput = second.host.querySelector('[data-testid="editor-input-00081"]') as HTMLInputElement;
    expect(remountedInput.value).toBe('alpha-only-draft');
    expect(document.activeElement).toBe(remountedInput);

    // 503 after load keeps draft and shows retryable banner
    server.failWith503 = true;
    await second.getExposed().reloadFromStart();
    await flush();
    expect(second.host.querySelector('[data-testid="grid-error-banner"]')?.getAttribute('data-status')).toBe('503');
    expect((second.host.querySelector('[data-testid="editor-input-00081"]') as HTMLInputElement).value).toBe('alpha-only-draft');
    server.failWith503 = false;

    // 403 after load clears table
    server.denyWith403 = true;
    await second.getExposed().reloadFromStart();
    await flush();
    expect(second.host.querySelector('[data-testid="grid-error-banner"]')?.getAttribute('data-status')).toBe('403');
    expect(second.host.querySelector('[data-testid="o16-table"]')).toBeNull();

    // Deleted row on new snapshot NEVER substitutes neighbor 00080 or 00082
    server.denyWith403 = false;
    server.deleteRowOnNewSnapshot(81);
    await second.getExposed().clearFilterAndRecover();
    await flush();
    expect(second.host.querySelector('[data-testid="tracked-editor-panel"]')?.getAttribute('data-reason')).toBe('deleted');
    expect(second.getExposed().source.savedEditor?.rowId).toBe(rowIdForPosition(81));
    expect(second.getExposed().source.savedEditor?.serverValue).toBeNull();
  });
});
