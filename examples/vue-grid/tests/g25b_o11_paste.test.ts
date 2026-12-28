import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { createApp, h, nextTick } from 'vue';
import { afterEach, describe, expect, it } from 'vitest';
import PasteWorkbench from '../src/PasteWorkbench.vue';
import {
  buildO11Tsv,
  formatExactMoney,
  LEGACY_MAX_PASTE_ROWS,
  MAX_PASTE_BYTES,
  O11SimulatedPasteServer,
  PasteAttemptStore,
} from '../src/typedPaste';

async function flush(turns = 6): Promise<void> {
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

function mountPaste(server: O11SimulatedPasteServer, store: PasteAttemptStore, initialOrgId = 'org-alpha') {
  const host = document.createElement('div');
  document.body.append(host);
  let exposed: InstanceType<typeof PasteWorkbench> | null = null;
  const app = createApp({
    render() {
      return h(PasteWorkbench, {
        server,
        store,
        initialOrgId,
        ref: (el: unknown) => {
          exposed = el as InstanceType<typeof PasteWorkbench> | null;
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

describe('G25b / Z319 (O11) Vue atomic typed spreadsheet paste', () => {
  it('executes full Z319 protocol in Vue DOM: legacy block, 422 row 147 jump & focus, new key + dropped response + replay => 200 rows, 20000,00 RUB once', async () => {
    const server = new O11SimulatedPasteServer();
    const store = new PasteAttemptStore();
    const { host, getExposed, cleanup } = mountPaste(server, store);
    await flush();

    const badTsv = buildO11Tsv({ rowCount: 200, row147Qty: '12,x', priceText: '100,00' });
    getExposed().controller.stageTsv(badTsv);
    getExposed().refresh();
    await flush();

    // 1. Legacy capability blocks 200 rows with 0 server requests (no 80+80+40 chunking).
    getExposed().setCapability('legacy');
    await getExposed().submit();
    await flush();
    expect(host.querySelector('[data-testid="o11-status"]')?.textContent).toBe('legacy_limit_blocked');
    expect(host.querySelector('[data-testid="o11-message"]')?.textContent).toContain('80');
    expect(server.capturedRequests).toHaveLength(0);
    expect(server.revisionOf(O11SimulatedPasteServer.docAId)).toBe(0);
    expect(server.commitCountOf(O11SimulatedPasteServer.docAId)).toBe(0);

    // 2. Extended capability rejects row 147 ("12,x") atomically: appliedRows=0, rev=0, rawTsv preserved.
    getExposed().setCapability('extended');
    await getExposed().submit();
    await flush();
    const op1 = getExposed().controller.state.attemptedOpIds[0]!;
    expect(host.querySelector('[data-testid="o11-status"]')?.textContent).toBe('validation_rejected');
    expect(getExposed().controller.state.lastRejection?.rowIndex).toBe(147);
    expect(getExposed().controller.state.lastRejection?.columnIndex).toBe(1);
    expect(getExposed().controller.state.lastRejection?.column).toBe('qty');
    expect(getExposed().controller.state.lastRejection?.rawCell).toBe('12,x');
    expect(getExposed().controller.state.lastRejection?.appliedRows).toBe(0);
    expect(getExposed().controller.state.lastRejection?.revision).toBe(0);
    expect(getExposed().controller.state.lastRejection?.rawTsv).toBe(badTsv);
    expect((host.querySelector('[data-testid="o11-tsv-buffer"]') as HTMLTextAreaElement).value).toBe(badTsv);
    expect(server.committedRowCountOf(O11SimulatedPasteServer.docAId)).toBe(0);
    expect(server.revisionOf(O11SimulatedPasteServer.docAId)).toBe(0);

    // 3. Jump from error message to row 147 qty input and verify DOM focus.
    await getExposed().jumpToErrorCell();
    await flush();
    const cellInput = host.querySelector('[data-testid="input-error-cell"]') as HTMLInputElement;
    expect(cellInput.value).toBe('12,x');
    expect(document.activeElement).toBe(cellInput);

    // 4. Correct row 147 -> "1", submit with NEW clientOpId, and drop response after server commit.
    getExposed().controller.applyCellCorrection(147, 1, '1');
    server.dropNextResponseAfterCommit = true;
    await getExposed().submit();
    await flush();
    const op2 = getExposed().controller.state.attemptedOpIds.at(-1)!;
    expect(op2).not.toBe(op1);
    expect(host.querySelector('[data-testid="o11-status"]')?.textContent).toBe('unknown_outcome');
    expect(getExposed().controller.state.pendingClientOpId).toBe(op2);
    expect(server.commitCountOf(O11SimulatedPasteServer.docAId)).toBe(1);
    expect(server.revisionOf(O11SimulatedPasteServer.docAId)).toBe(1);

    // Unmount and remount while in unknown_outcome -> pending op & raw buffer persist!
    cleanup();
    const remounted = mountPaste(server, store);
    await flush();
    expect(remounted.host.querySelector('[data-testid="o11-status"]')?.textContent).toBe('unknown_outcome');
    expect(remounted.getExposed().controller.state.pendingClientOpId).toBe(op2);

    // 5. Replay with the SAME op2 -> cached receipt (replayed=true), commitCount stays 1!
    await remounted.getExposed().replayPending();
    await flush();
    expect(remounted.getExposed().controller.state.attemptedOpIds.at(-1)).toBe(op2);
    expect(remounted.host.querySelector('[data-testid="o11-status"]')?.textContent).toBe('applied');
    expect(remounted.host.querySelector('[data-testid="o11-replayed"]')).not.toBeNull();
    expect(remounted.host.querySelector('[data-testid="o11-applied-rows"]')?.textContent).toBe('rows=200');
    expect(remounted.host.querySelector('[data-testid="o11-revision"]')?.textContent).toBe('rev=1');
    expect(remounted.host.querySelector('[data-testid="o11-total"]')?.textContent).toBe('20000,00 ₽');
    expect(remounted.getExposed().controller.state.pendingClientOpId).toBeNull();

    // Independent server read confirms single commit and exact minor-unit total.
    const inst = server.readInstance(O11SimulatedPasteServer.docAId, O11SimulatedPasteServer.defaultInstanceId);
    expect(inst.revision).toBe(1);
    expect(inst.appliedRows).toBe(200);
    expect(inst.commitCount).toBe(1);
    expect(inst.total).toEqual({ minor: '2000000', currency: 'RUB' });
    expect(formatExactMoney({ minor: BigInt(inst.total.minor), currency: inst.total.currency })).toBe('20000,00 ₽');

    const metricsPath = process.env['G25B_METRICS_PATH'];
    if (metricsPath) {
      const metrics = {
        scenario: 'Z319-O11',
        rowCount: 200,
        legacyMaxRows: LEGACY_MAX_PASTE_ROWS,
        legacyBlockedRequests: 0,
        rejectedOpId: op1,
        rejectedRowIndex: 147,
        rejectedColumn: 'qty',
        rejectedRawCell: '12,x',
        rejectedAppliedRows: 0,
        rejectedRevision: 0,
        commitOpId: op2,
        replayUsedSameOpId: true,
        replayed: remounted.getExposed().controller.state.lastReplayed,
        serverCommitCount: inst.commitCount,
        finalAppliedRows: inst.appliedRows,
        finalRevision: inst.revision,
        totalMinor: inst.total.minor,
        totalCurrency: inst.total.currency,
        totalFormatted: '20000,00 ₽',
        remountPreservedUnknownOutcome: true,
      };
      mkdirSync(dirname(metricsPath), { recursive: true });
      writeFileSync(metricsPath, JSON.stringify(metrics, null, 2));
    }
  });

  it('rejects duplicate/ragged/closed/over-limit/bad-currency, 409 conflicts, 403/503, policy revocation, and isolates org switch', async () => {
    const server = new O11SimulatedPasteServer();
    const store = new PasteAttemptStore();
    const { host, getExposed } = mountPaste(server, store);
    await flush();

    // Closed column -> 422, appliedRows 0
    getExposed().controller.stageTsv('1\t100,00');
    await getExposed().controller.submitPaste({ overrideColumns: ['qty', 'forbidden_col'] });
    expect(getExposed().controller.state.status).toBe('validation_rejected');
    expect(server.commitCountOf(O11SimulatedPasteServer.docAId)).toBe(0);

    // Unsupported currency CLF -> 422, appliedRows 0
    await getExposed().controller.submitPaste({ overrideCurrency: 'CLF' });
    expect(getExposed().controller.state.status).toBe('validation_rejected');
    expect(server.commitCountOf(O11SimulatedPasteServer.docAId)).toBe(0);

    // Ragged TSV -> 422
    getExposed().controller.stageTsv('1\t100,00\n2');
    await getExposed().controller.submitPaste();
    expect(getExposed().controller.state.status).toBe('validation_rejected');

    // Byte limit + 1 -> 422
    getExposed().controller.stageTsv(`${'1'.repeat(MAX_PASTE_BYTES)}\t1`);
    await getExposed().controller.submitPaste();
    expect(getExposed().controller.state.status).toBe('validation_rejected');

    // Duplicate row key -> 422
    await expect(
      server.handle({
        kind: 'PasteTsvRange',
        documentId: O11SimulatedPasteServer.docAId,
        instanceId: O11SimulatedPasteServer.defaultInstanceId,
        clientOpId: 'cmd_dup_row_key_00000000001',
        currency: 'RUB',
        capability: 'extended',
        rows: ['row_00000000000000000000000001', 'row_00000000000000000000000001'],
        columns: ['qty', 'price'],
        tsv: '1\t100,00\n1\t100,00',
      }),
    ).rejects.toMatchObject({ name: 'PasteRejectionError', rejection: { problem: { status: 422 } } });

    // Valid commit then 409 idempotency conflict (same opId, different payload)
    getExposed().controller.stageTsv('1\t100,00');
    await getExposed().controller.submitPaste({ overrideOpId: 'cmd_valid_0000000000000000001' });
    expect(getExposed().controller.state.status).toBe('applied');
    getExposed().controller.stageTsv('2\t100,00');
    await getExposed().controller.submitPaste({ overrideOpId: 'cmd_valid_0000000000000000001' });
    expect(getExposed().controller.state.status).toBe('idempotency_conflict');

    // 409 stale expectedRevision
    await getExposed().controller.submitPaste({ overrideExpectedRevision: 0 });
    expect(getExposed().controller.state.status).toBe('revision_conflict');

    // 503 preserves pending op
    server.failWith503 = true;
    await getExposed().controller.submitPaste();
    expect(getExposed().controller.state.status).toBe('unavailable');
    expect(getExposed().controller.state.pendingClientOpId).not.toBeNull();
    server.failWith503 = false;

    // Policy epoch revocation hides receipt on QueryAttemptOutcome (403)
    getExposed().controller.state.pendingClientOpId = 'cmd_valid_0000000000000000001';
    server.policyEpoch = 2;
    await getExposed().checkOutcome();
    await flush();
    expect(getExposed().controller.state.status).toBe('forbidden');
    expect(host.querySelector('[data-testid="o11-applied-rows"]')?.textContent).toBe('rows=0');

    // 403 before submit
    server.denyWith403 = true;
    await getExposed().submit();
    expect(getExposed().controller.state.status).toBe('forbidden');
    server.denyWith403 = false;

    // Org switch isolates state completely
    getExposed().switchOrganization('org-beta');
    await flush();
    expect(host.querySelector('[data-testid="o11-org"]')?.textContent).toBe('org-beta');
    expect(host.querySelector('[data-testid="o11-status"]')?.textContent).toBe('idle');
    expect(host.querySelector('[data-testid="o11-applied-rows"]')?.textContent).toBe('rows=0');
  });
});
