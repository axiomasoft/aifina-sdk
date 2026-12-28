/**
 * Atomic typed spreadsheet paste contracts and local simulated `/api/v1/ui/form-preview` server
 * matching `aifina/crates/aifina-api/src/routes/analytics.rs` and
 * `aifina/crates/aifina-studio/src/adapters/spreadsheet.rs`.
 */

import { GridProblemError, type JsonObject, type ProblemDetails } from './gridModels';

export const LEGACY_MAX_PASTE_ROWS = 80;
export const EXTENDED_MAX_PASTE_ROWS = 1000;
export const MAX_PASTE_COLUMNS = 128;
export const MAX_PASTE_BYTES = 1_048_576;

export type PasteCapability = 'legacy' | 'extended';

export type PasteOutcomeStatus =
  | 'idle'
  | 'applied'
  | 'validation_rejected'
  | 'legacy_limit_blocked'
  | 'idempotency_conflict'
  | 'revision_conflict'
  | 'forbidden'
  | 'unavailable'
  | 'unknown_outcome';

const CURRENCY_DECIMALS: Record<string, number> = {
  JPY: 0,
  RUB: 2,
  USD: 2,
  EUR: 2,
  KWD: 3,
};

/** Exact integer money value in minor units (zero floating-point arithmetic). */
export interface ExactMoney {
  minor: bigint;
  currency: string;
}

export function formatExactMoney(money: ExactMoney): string {
  const decimals = CURRENCY_DECIMALS[money.currency] ?? 2;
  const factor = 10n ** BigInt(decimals);
  const abs = money.minor < 0n ? -money.minor : money.minor;
  const whole = abs / factor;
  const frac = decimals > 0 ? String(abs % factor).padStart(decimals, '0') : '';
  const sign = money.minor < 0n ? '-' : '';
  const symbol = money.currency === 'RUB' ? '₽' : money.currency;
  return decimals > 0 ? `${sign}${whole},${frac} ${symbol}` : `${sign}${whole} ${symbol}`;
}

/** Addressed paste rejection matching Rust `PasteRejection` (`camelCase`). */
export interface PasteRejection {
  problem: ProblemDetails;
  rowIndex: number | null;
  rowId: string | null;
  columnIndex: number | null;
  column: string | null;
  rawCell: string | null;
  rawTsv: string;
  appliedRows: number;
  revision: number;
  clientOpId: string;
}

export class PasteRejectionError extends Error {
  readonly rejection: PasteRejection;

  constructor(rejection: PasteRejection) {
    super(`PasteRejection(${rejection.problem.status}, ${rejection.problem.code}): ${rejection.problem.detail}`);
    this.name = 'PasteRejectionError';
    this.rejection = rejection;
  }
}

export class TransportDroppedAfterCommitError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'TransportDroppedAfterCommitError';
  }
}

export interface PasteReceipt {
  ackClientOpId: string;
  documentId: string;
  instanceId: string;
  schemaId: string;
  sequence: number;
  revision: number;
  appliedRows: number;
  replayed: boolean;
  cascadeGen: number;
  total: ExactMoney;
}

/** Parse primary-document quantity at scale 10^11 using pure integer math (zero floats). */
export function parseQtyScaled11(raw: string): bigint | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const match = /^([0-9]+)(?:[.,]([0-9]+))?$/.exec(trimmed);
  if (!match) return null;
  const intPart = match[1]!;
  const fracPart = match[2] ?? '';
  if (fracPart.length > 11) return null;
  const scaledFrac = fracPart.padEnd(11, '0');
  const val = BigInt(intPart) * 100_000_000_000n + BigInt(scaledFrac);
  return val;
}

/** Parse monetary unit price into minor units using pure integer math (zero floats). */
export function parseMoneyMinor(raw: string, currency: string): bigint | null {
  const decimals = CURRENCY_DECIMALS[currency];
  if (decimals === undefined) return null;
  const trimmed = raw.trim().replace(/\s+/g, '');
  if (!trimmed) return null;
  const match = /^([0-9]+)(?:[.,]([0-9]+))?$/.exec(trimmed);
  if (!match) return null;
  const intPart = match[1]!;
  const fracPart = match[2] ?? '';
  if (fracPart.length > decimals) return null;
  const scaledFrac = fracPart.padEnd(decimals, '0');
  const factor = 10n ** BigInt(decimals);
  return BigInt(intPart) * factor + (decimals > 0 ? BigInt(scaledFrac) : 0n);
}

export function buildO11Tsv(options?: {
  rowCount?: number;
  row147Qty?: string;
  priceText?: string;
}): string {
  const rowCount = options?.rowCount ?? 200;
  const row147Qty = options?.row147Qty ?? '12,x';
  const priceText = options?.priceText ?? '100,00';
  const lines: string[] = [];
  for (let i = 1; i <= rowCount; i += 1) {
    const qty = i === 147 ? row147Qty : '1';
    lines.push(`${qty}\t${priceText}`);
  }
  return lines.join('\n');
}

export function replaceTsvCell(rawTsv: string, rowIndex1Based: number, colIndex1Based: number, nextValue: string): string {
  const lines = rawTsv.split('\n');
  const r = rowIndex1Based - 1;
  const c = colIndex1Based - 1;
  if (r < 0 || r >= lines.length) return rawTsv;
  const cells = lines[r]!.split('\t');
  if (c < 0 || c >= cells.length) return rawTsv;
  cells[c] = nextValue;
  lines[r] = cells.join('\t');
  return lines.join('\n');
}

export function countTsvRows(rawTsv: string): number {
  const trimmed = rawTsv.trim();
  if (!trimmed) return 0;
  return trimmed.split('\n').length;
}

interface StoredPasteCommit {
  fingerprint: string;
  receipt: PasteReceipt;
  policyEpoch: number;
  staffEpoch: number;
}

interface DocInstanceState {
  schemaId: string;
  currency: string;
  orgId: string;
  revision: number;
  sequence: number;
  rangeKeys: string[];
  appliedRows: number;
  total: ExactMoney;
  commitCount: number;
}

/**
 * Local simulated `/api/v1/ui/form-preview` server implementing `ResolveRangeKeys`,
 * `PasteTsvRange`, and `QueryAttemptOutcome` with exact `PasteRejection` wire semantics.
 */
export class O11SimulatedPasteServer {
  static readonly docAId = 'doc_01J000000000000000000000A1';
  static readonly defaultInstanceId = 'tab-o11';
  static readonly defaultSchemaId = 'docs.goods_receipt';

  activeOrgId = 'org-alpha';
  policyEpoch = 1;
  staffEpoch = 1;
  denyWith403 = false;
  failWith503 = false;
  dropNextResponseAfterCommit = false;
  allowedColumns = new Set(['qty', 'price']);

  readonly capturedRequests: JsonObject[] = [];
  private readonly instances = new Map<string, DocInstanceState>();
  private readonly commits = new Map<string, StoredPasteCommit>();

  private instanceKey(orgId: string, documentId: string, instanceId: string): string {
    return `${orgId}::${documentId}::${instanceId}`;
  }

  private commitKey(orgId: string, documentId: string, clientOpId: string): string {
    return `${orgId}::${documentId}::${clientOpId}`;
  }

  private getOrCreateInstance(orgId: string, documentId: string, instanceId: string, schemaId: string, currency: string): DocInstanceState {
    const key = this.instanceKey(orgId, documentId, instanceId);
    let inst = this.instances.get(key);
    if (!inst) {
      inst = {
        schemaId,
        currency,
        orgId,
        revision: 0,
        sequence: 0,
        rangeKeys: [],
        appliedRows: 0,
        total: { minor: 0n, currency },
        commitCount: 0,
      };
      this.instances.set(key, inst);
    }
    return inst;
  }

  readInstance(documentId: string, instanceId: string, orgId = this.activeOrgId): {
    revision: number;
    appliedRows: number;
    commitCount: number;
    total: { minor: string; currency: string };
  } {
    const inst = this.instances.get(this.instanceKey(orgId, documentId, instanceId));
    if (!inst) {
      return { revision: 0, appliedRows: 0, commitCount: 0, total: { minor: '0', currency: 'RUB' } };
    }
    return {
      revision: inst.revision,
      appliedRows: inst.appliedRows,
      commitCount: inst.commitCount,
      total: { minor: inst.total.minor.toString(), currency: inst.total.currency },
    };
  }

  revisionOf(documentId: string, instanceId = O11SimulatedPasteServer.defaultInstanceId): number {
    return this.readInstance(documentId, instanceId).revision;
  }

  commitCountOf(documentId: string, instanceId = O11SimulatedPasteServer.defaultInstanceId): number {
    return this.readInstance(documentId, instanceId).commitCount;
  }

  committedRowCountOf(documentId: string, instanceId = O11SimulatedPasteServer.defaultInstanceId): number {
    return this.readInstance(documentId, instanceId).appliedRows;
  }

  private makeRejection(params: {
    status?: number;
    code: string;
    title: string;
    detail: string;
    rawTsv: string;
    revision: number;
    clientOpId: string;
    rowIndex?: number | null;
    rowId?: string | null;
    columnIndex?: number | null;
    column?: string | null;
    rawCell?: string | null;
  }): PasteRejectionError {
    return new PasteRejectionError({
      problem: {
        type: `urn:aifina:problem:${params.code}`,
        code: params.code,
        status: params.status ?? 422,
        title: params.title,
        detail: params.detail,
      },
      rowIndex: params.rowIndex ?? null,
      rowId: params.rowId ?? null,
      columnIndex: params.columnIndex ?? null,
      column: params.column ?? null,
      rawCell: params.rawCell ?? null,
      rawTsv: params.rawTsv,
      appliedRows: 0,
      revision: params.revision,
      clientOpId: params.clientOpId,
    });
  }

  async handle(request: JsonObject): Promise<JsonObject> {
    this.capturedRequests.push(structuredClone(request));

    if (this.denyWith403) {
      throw new GridProblemError({
        type: 'urn:aifina:problem:auth:permission_denied',
        code: 'aifina.auth.permission_denied',
        status: 403,
        title: 'Forbidden',
        detail: 'Access denied for current role or organization',
      });
    }

    if (this.failWith503) {
      throw new GridProblemError({
        type: 'urn:aifina:problem:studio:unavailable',
        code: 'aifina.studio.unavailable',
        status: 503,
        title: 'Service Unavailable',
        detail: 'Form preview service temporarily unavailable',
      });
    }

    const kind = String(request['kind'] ?? '');
    const documentId = String(request['documentId'] ?? O11SimulatedPasteServer.docAId);
    const instanceId = String(request['instanceId'] ?? O11SimulatedPasteServer.defaultInstanceId);

    if (kind === 'ResolveRangeKeys') {
      const schemaId = String(request['schemaId'] ?? O11SimulatedPasteServer.defaultSchemaId);
      const currency = String(request['currency'] ?? 'RUB');
      const count = Number(request['count'] ?? 0);
      const allocate = Boolean(request['allocate'] ?? false);
      if (!Number.isInteger(count) || count <= 0 || count > EXTENDED_MAX_PASTE_ROWS) {
        throw new GridProblemError({
          type: 'urn:aifina:problem:validation:invalid_count',
          code: 'aifina.validation.invalid_payload',
          status: 422,
          title: 'Invalid count',
          detail: 'count out of supported range',
        });
      }
      const inst = this.getOrCreateInstance(this.activeOrgId, documentId, instanceId, schemaId, currency);
      if (allocate) {
        while (inst.rangeKeys.length < count) {
          const next = inst.rangeKeys.length + 1;
          inst.rangeKeys.push(`row_${String(next).padStart(26, '0')}`);
        }
      }
      return {
        documentId,
        instanceId,
        schemaId: inst.schemaId,
        revision: inst.revision,
        rowKeys: inst.rangeKeys.slice(0, count),
      };
    }

    if (kind === 'QueryAttemptOutcome') {
      const clientOpId = String(request['clientOpId'] ?? '');
      const stored = this.commits.get(this.commitKey(this.activeOrgId, documentId, clientOpId));
      if (!stored) {
        return {
          status: 'unknown',
          ackClientOpId: clientOpId,
          documentId,
        };
      }
      if (stored.policyEpoch !== this.policyEpoch || stored.staffEpoch !== this.staffEpoch) {
        throw new GridProblemError({
          type: 'urn:aifina:problem:auth:permission_denied',
          code: 'aifina.auth.permission_denied',
          status: 403,
          title: 'Forbidden',
          detail: 'Access revoked after attempt; receipt hidden',
        });
      }
      return {
        status: 'applied',
        ackClientOpId: stored.receipt.ackClientOpId,
        documentId: stored.receipt.documentId,
        instanceId: stored.receipt.instanceId,
        schemaId: stored.receipt.schemaId,
        sequence: stored.receipt.sequence,
        revision: stored.receipt.revision,
        appliedRows: stored.receipt.appliedRows,
        replayed: true,
        cascadeGen: stored.receipt.cascadeGen,
        total: {
          minor: stored.receipt.total.minor.toString(),
          currency: stored.receipt.total.currency,
        },
      };
    }

    if (kind === 'PasteTsvRange') {
      const schemaId = String(request['schemaId'] ?? O11SimulatedPasteServer.defaultSchemaId);
      const currency = String(request['currency'] ?? 'RUB');
      const clientOpId = String(request['clientOpId'] ?? '');
      const capability = String(request['capability'] ?? 'extended') as PasteCapability;
      const tsv = String(request['tsv'] ?? '');
      const rows = Array.isArray(request['rows']) ? (request['rows'] as string[]) : [];
      const columns = Array.isArray(request['columns']) ? (request['columns'] as string[]) : [];
      const expectedRevisionRaw = request['expectedRevision'];
      const expectedRevision = expectedRevisionRaw === undefined || expectedRevisionRaw === null ? null : Number(expectedRevisionRaw);

      const inst = this.getOrCreateInstance(this.activeOrgId, documentId, instanceId, schemaId, currency);
      const maxRows = capability === 'legacy' ? LEGACY_MAX_PASTE_ROWS : EXTENDED_MAX_PASTE_ROWS;
      const fingerprint = JSON.stringify({ documentId, currency, capability, rows, columns, tsv, expectedRevision });

      const existing = this.commits.get(this.commitKey(this.activeOrgId, documentId, clientOpId));
      if (existing) {
        if (existing.policyEpoch !== this.policyEpoch || existing.staffEpoch !== this.staffEpoch) {
          throw new GridProblemError({
            type: 'urn:aifina:problem:auth:permission_denied',
            code: 'aifina.auth.permission_denied',
            status: 403,
            title: 'Forbidden',
            detail: 'Access revoked; receipt hidden',
          });
        }
        if (existing.fingerprint !== fingerprint) {
          throw this.makeRejection({
            status: 409,
            code: 'aifina.studio.idempotency_conflict',
            title: 'Idempotency conflict',
            detail: 'Same clientOpId reused with a different paste payload',
            rawTsv: tsv,
            revision: inst.revision,
            clientOpId,
          });
        }
        return {
          ackClientOpId: existing.receipt.ackClientOpId,
          documentId: existing.receipt.documentId,
          instanceId: existing.receipt.instanceId,
          schemaId: existing.receipt.schemaId,
          sequence: existing.receipt.sequence,
          revision: existing.receipt.revision,
          appliedRows: existing.receipt.appliedRows,
          replayed: true,
          cascadeGen: existing.receipt.cascadeGen,
          total: {
            minor: existing.receipt.total.minor.toString(),
            currency: existing.receipt.total.currency,
          },
        };
      }

      if (expectedRevision !== null && expectedRevision !== inst.revision) {
        throw this.makeRejection({
          status: 409,
          code: 'aifina.studio.stale_edit',
          title: 'Revision conflict',
          detail: `Expected revision ${expectedRevision}, current revision is ${inst.revision}`,
          rawTsv: tsv,
          revision: inst.revision,
          clientOpId,
        });
      }

      if (!(currency in CURRENCY_DECIMALS) || currency !== inst.currency) {
        throw this.makeRejection({
          code: 'aifina.studio.unsupported_currency',
          title: 'Unsupported currency',
          detail: `currency '${currency}' is blocked or mismatches document currency '${inst.currency}'`,
          rawTsv: tsv,
          revision: inst.revision,
          clientOpId,
        });
      }

      const tsvBytes = new TextEncoder().encode(tsv).byteLength;
      if (tsvBytes > MAX_PASTE_BYTES) {
        throw this.makeRejection({
          code: 'aifina.studio.paste_too_large',
          title: 'Paste exceeds byte limit',
          detail: `TSV size ${tsvBytes} exceeds ${MAX_PASTE_BYTES} bytes`,
          rawTsv: tsv,
          revision: inst.revision,
          clientOpId,
        });
      }

      if (columns.length === 0 || columns.length > MAX_PASTE_COLUMNS) {
        throw this.makeRejection({
          code: 'aifina.studio.invalid_range',
          title: 'Invalid columns',
          detail: 'Column count out of range',
          rawTsv: tsv,
          revision: inst.revision,
          clientOpId,
        });
      }
      for (let c = 0; c < columns.length; c += 1) {
        const col = columns[c]!;
        if (!this.allowedColumns.has(col)) {
          throw this.makeRejection({
            code: 'aifina.studio.closed_column',
            title: 'Closed or forbidden column',
            detail: `Column '${col}' cannot be pasted`,
            rawTsv: tsv,
            revision: inst.revision,
            clientOpId,
            columnIndex: c + 1,
            column: col,
          });
        }
      }

      // Duplicate row key guard
      const seenRows = new Set<string>();
      for (let r = 0; r < rows.length; r += 1) {
        const rid = rows[r]!;
        if (seenRows.has(rid)) {
          throw this.makeRejection({
            code: 'aifina.studio.duplicate_row',
            title: 'Duplicate row key',
            detail: `Row key '${rid}' appears more than once`,
            rawTsv: tsv,
            revision: inst.revision,
            clientOpId,
            rowIndex: r + 1,
            rowId: rid,
          });
        }
        seenRows.add(rid);
      }

      const lines = tsv.split('\n');
      if (lines.length > maxRows || rows.length > maxRows) {
        throw this.makeRejection({
          code: 'aifina.studio.paste_row_limit',
          title: 'Paste exceeds row limit',
          detail: `Row count exceeds ${capability} limit of ${maxRows} rows`,
          rawTsv: tsv,
          revision: inst.revision,
          clientOpId,
        });
      }

      if (lines.length !== rows.length) {
        throw this.makeRejection({
          code: 'aifina.studio.ragged_range',
          title: 'Row count mismatch',
          detail: `TSV has ${lines.length} rows, expected ${rows.length}`,
          rawTsv: tsv,
          revision: inst.revision,
          clientOpId,
        });
      }

      let grandTotalMinor = 0n;
      for (let r = 0; r < lines.length; r += 1) {
        const cells = lines[r]!.split('\t');
        const rowId = rows[r]!;
        if (cells.length !== columns.length) {
          throw this.makeRejection({
            code: 'aifina.studio.ragged_range',
            title: 'Ragged TSV row',
            detail: `Row ${r + 1} has ${cells.length} cells, expected ${columns.length}`,
            rawTsv: tsv,
            revision: inst.revision,
            clientOpId,
            rowIndex: r + 1,
            rowId,
          });
        }
        let rowQtyScaled = 100_000_000_000n;
        let rowPriceMinor = 0n;
        for (let c = 0; c < columns.length; c += 1) {
          const col = columns[c]!;
          const rawCell = cells[c]!;
          if (col === 'qty') {
            const parsed = parseQtyScaled11(rawCell);
            if (parsed === null || parsed <= 0n) {
              throw this.makeRejection({
                code: 'aifina.studio.invalid_cell',
                title: 'Invalid quantity',
                detail: `Invalid quantity '${rawCell}' at row ${r + 1}, column '${col}'`,
                rawTsv: tsv,
                revision: inst.revision,
                clientOpId,
                rowIndex: r + 1,
                rowId,
                columnIndex: c + 1,
                column: col,
                rawCell,
              });
            }
            rowQtyScaled = parsed;
          } else if (col === 'price') {
            const parsed = parseMoneyMinor(rawCell, currency);
            if (parsed === null || parsed < 0n) {
              throw this.makeRejection({
                code: 'aifina.studio.invalid_cell',
                title: 'Invalid money amount',
                detail: `Invalid money '${rawCell}' at row ${r + 1}, column '${col}'`,
                rawTsv: tsv,
                revision: inst.revision,
                clientOpId,
                rowIndex: r + 1,
                rowId,
                columnIndex: c + 1,
                column: col,
                rawCell,
              });
            }
            rowPriceMinor = parsed;
          }
        }
        grandTotalMinor += (rowQtyScaled * rowPriceMinor) / 100_000_000_000n;
      }

      // Atomic commit after ALL cells pass validation
      inst.revision += 1;
      inst.sequence += 1;
      inst.appliedRows = lines.length;
      inst.total = { minor: grandTotalMinor, currency };
      inst.commitCount += 1;

      const receipt: PasteReceipt = {
        ackClientOpId: clientOpId,
        documentId,
        instanceId,
        schemaId: inst.schemaId,
        sequence: inst.sequence,
        revision: inst.revision,
        appliedRows: inst.appliedRows,
        replayed: false,
        cascadeGen: inst.sequence,
        total: inst.total,
      };
      this.commits.set(this.commitKey(this.activeOrgId, documentId, clientOpId), {
        fingerprint,
        receipt,
        policyEpoch: this.policyEpoch,
        staffEpoch: this.staffEpoch,
      });

      if (this.dropNextResponseAfterCommit) {
        this.dropNextResponseAfterCommit = false;
        throw new TransportDroppedAfterCommitError('HTTP response lost after server commit');
      }

      return {
        ackClientOpId: receipt.ackClientOpId,
        documentId: receipt.documentId,
        instanceId: receipt.instanceId,
        schemaId: receipt.schemaId,
        sequence: receipt.sequence,
        revision: receipt.revision,
        appliedRows: receipt.appliedRows,
        replayed: false,
        cascadeGen: receipt.cascadeGen,
        total: {
          minor: receipt.total.minor.toString(),
          currency: receipt.total.currency,
        },
      };
    }

    throw new GridProblemError({
      type: 'urn:aifina:problem:validation:unknown_kind',
      code: 'aifina.validation.invalid_payload',
      status: 422,
      title: 'Unknown request kind',
      detail: `Unsupported kind '${kind}'`,
    });
  }
}

export interface PasteAttemptState {
  capability: PasteCapability;
  rawTsv: string;
  currency: string;
  columns: string[];
  rowKeys: string[];
  status: PasteOutcomeStatus;
  statusMessage: string;
  knownRevision: number;
  appliedRows: number;
  committedTotal: ExactMoney;
  lastReplayed: boolean;
  pendingClientOpId: string | null;
  lastRejection: PasteRejection | null;
  attemptedOpIds: string[];
  focusTargetCell: { rowIndex: number; column: string } | null;
}

/**
 * External store keeping `unknown_outcome`, `pendingClientOpId`, `rawTsv`, and receipts
 * outside destroyable Vue component instances, strictly scoped by `${orgId}::${documentId}::${instanceId}`.
 */
export class PasteAttemptStore {
  private readonly states = new Map<string, PasteAttemptState>();

  private key(orgId: string, documentId: string, instanceId: string): string {
    return `${orgId}::${documentId}::${instanceId}`;
  }

  getOrCreate(orgId: string, documentId: string, instanceId: string): PasteAttemptState {
    const k = this.key(orgId, documentId, instanceId);
    let s = this.states.get(k);
    if (!s) {
      s = {
        capability: 'extended',
        rawTsv: '',
        currency: 'RUB',
        columns: ['qty', 'price'],
        rowKeys: [],
        status: 'idle',
        statusMessage: 'Чистая форма готова к вставке.',
        knownRevision: 0,
        appliedRows: 0,
        committedTotal: { minor: 0n, currency: 'RUB' },
        lastReplayed: false,
        pendingClientOpId: null,
        lastRejection: null,
        attemptedOpIds: [],
        focusTargetCell: null,
      };
      this.states.set(k, s);
    }
    return s;
  }

  clearOrg(orgId: string): void {
    const prefix = `${orgId}::`;
    for (const k of [...this.states.keys()]) {
      if (k.startsWith(prefix)) this.states.delete(k);
    }
  }
}

function decodeReceipt(raw: JsonObject): PasteReceipt {
  const totalObj = raw['total'] as JsonObject | undefined;
  return {
    ackClientOpId: String(raw['ackClientOpId'] ?? ''),
    documentId: String(raw['documentId'] ?? ''),
    instanceId: String(raw['instanceId'] ?? ''),
    schemaId: String(raw['schemaId'] ?? ''),
    sequence: Number(raw['sequence'] ?? 0),
    revision: Number(raw['revision'] ?? 0),
    appliedRows: Number(raw['appliedRows'] ?? 0),
    replayed: Boolean(raw['replayed'] ?? false),
    cascadeGen: Number(raw['cascadeGen'] ?? 0),
    total: {
      minor: BigInt(String(totalObj?.['minor'] ?? '0')),
      currency: String(totalObj?.['currency'] ?? 'RUB'),
    },
  };
}

export class PasteFormController {
  readonly server: O11SimulatedPasteServer;
  readonly store: PasteAttemptStore;
  readonly documentId: string;
  readonly instanceId: string;
  orgId: string;
  private nextOpSeq = 1;

  constructor(options: {
    server: O11SimulatedPasteServer;
    store: PasteAttemptStore;
    orgId?: string;
    documentId?: string;
    instanceId?: string;
  }) {
    this.server = options.server;
    this.store = options.store;
    this.orgId = options.orgId ?? 'org-alpha';
    this.documentId = options.documentId ?? O11SimulatedPasteServer.docAId;
    this.instanceId = options.instanceId ?? O11SimulatedPasteServer.defaultInstanceId;
  }

  get state(): PasteAttemptState {
    return this.store.getOrCreate(this.orgId, this.documentId, this.instanceId);
  }

  private allocateClientOpId(): string {
    const id = `cmd_${String(this.nextOpSeq).padStart(26, '0')}`;
    this.nextOpSeq += 1;
    return id;
  }

  switchOrg(nextOrgId: string): void {
    this.orgId = nextOrgId;
    this.server.activeOrgId = nextOrgId;
  }

  setCapability(cap: PasteCapability): void {
    this.state.capability = cap;
  }

  stageTsv(rawTsv: string): void {
    this.state.rawTsv = rawTsv;
  }

  applyCellCorrection(rowIndex1Based: number, colIndex1Based: number, nextValue: string): void {
    this.state.rawTsv = replaceTsvCell(this.state.rawTsv, rowIndex1Based, colIndex1Based, nextValue);
  }

  async submitPaste(options?: { reusePendingOp?: boolean; overrideOpId?: string; overrideExpectedRevision?: number; overrideColumns?: string[]; overrideCurrency?: string }): Promise<void> {
    const st = this.state;
    const rowCount = countTsvRows(st.rawTsv);

    // Legacy capability stops BEFORE sending any request (zero 80+80+40 chunking).
    if (st.capability === 'legacy' && rowCount > LEGACY_MAX_PASTE_ROWS) {
      st.status = 'legacy_limit_blocked';
      st.statusMessage = `Старый профиль ограничивает вставку пределом ${LEGACY_MAX_PASTE_ROWS} строк (передано ${rowCount}). Разбиение запрещено; запрос не отправлен.`;
      return;
    }

    const opId =
      options?.overrideOpId ??
      (options?.reusePendingOp && st.pendingClientOpId ? st.pendingClientOpId : this.allocateClientOpId());

    st.attemptedOpIds.push(opId);

    try {
      // Ensure authoritative row keys are allocated via ResolveRangeKeys when needed.
      if (st.rowKeys.length < rowCount) {
        const keyResp = await this.server.handle({
          kind: 'ResolveRangeKeys',
          documentId: this.documentId,
          instanceId: this.instanceId,
          schemaId: O11SimulatedPasteServer.defaultSchemaId,
          currency: options?.overrideCurrency ?? st.currency,
          count: Math.max(rowCount, 1),
          allocate: true,
        });
        st.rowKeys = Array.isArray(keyResp['rowKeys']) ? (keyResp['rowKeys'] as string[]) : [];
      }

      const rawResp = await this.server.handle({
        kind: 'PasteTsvRange',
        documentId: this.documentId,
        instanceId: this.instanceId,
        schemaId: O11SimulatedPasteServer.defaultSchemaId,
        clientOpId: opId,
        currency: options?.overrideCurrency ?? st.currency,
        capability: st.capability,
        expectedRevision: options?.overrideExpectedRevision ?? st.knownRevision,
        rows: st.rowKeys.slice(0, rowCount),
        columns: options?.overrideColumns ?? st.columns,
        tsv: st.rawTsv,
      });

      const receipt = decodeReceipt(rawResp);
      st.status = 'applied';
      st.statusMessage = receipt.replayed
        ? `Повтор подтверждён (${receipt.appliedRows} строк, ${formatExactMoney(receipt.total)}, без дублирования).`
        : `Принято ${receipt.appliedRows} строк на ${formatExactMoney(receipt.total)}.`;
      st.knownRevision = receipt.revision;
      st.appliedRows = receipt.appliedRows;
      st.committedTotal = receipt.total;
      st.lastReplayed = receipt.replayed;
      st.pendingClientOpId = null;
      st.lastRejection = null;
      st.focusTargetCell = null;
    } catch (err) {
      if (err instanceof TransportDroppedAfterCommitError) {
        st.status = 'unknown_outcome';
        st.pendingClientOpId = opId;
        st.statusMessage = `Ответ потерян после отправки (ключ ${opId}). Не создавайте новый ключ — повторите проверку исхода.`;
        return;
      }
      if (err instanceof PasteRejectionError) {
        const rej = err.rejection;
        st.lastRejection = rej;
        st.rawTsv = rej.rawTsv;
        st.knownRevision = rej.revision;
        if (rej.problem.status === 409) {
          st.status =
            rej.problem.code === 'aifina.studio.idempotency_conflict'
              ? 'idempotency_conflict'
              : 'revision_conflict';
          st.statusMessage = `${rej.problem.status}: ${rej.problem.detail}`;
        } else {
          st.status = 'validation_rejected';
          st.statusMessage = rej.rowIndex !== null
            ? `Ошибка в строке ${rej.rowIndex}, колонка ${rej.column ?? '?'}: «${rej.rawCell ?? ''}». Принято 0 строк.`
            : `Отказ: ${rej.problem.detail}. Принято 0 строк.`;
          if (rej.rowIndex !== null && rej.column !== null) {
            st.focusTargetCell = { rowIndex: rej.rowIndex, column: rej.column };
          }
        }
        return;
      }
      if (err instanceof GridProblemError) {
        if (err.problem.status === 403) {
          st.status = 'forbidden';
          st.statusMessage = '403: доступ запрещён. Квитанция и данные скрыты.';
          st.appliedRows = 0;
          st.committedTotal = { minor: 0n, currency: st.currency };
          return;
        }
        if (err.problem.status === 503) {
          st.status = 'unavailable';
          st.statusMessage = '503: сервис временно недоступен. Черновик и ключ сохранены.';
          if (!st.pendingClientOpId) {
            st.pendingClientOpId = opId;
          }
          return;
        }
      }
      throw err;
    }
  }

  async queryPendingOutcome(): Promise<void> {
    const st = this.state;
    if (!st.pendingClientOpId) return;
    try {
      const resp = await this.server.handle({
        kind: 'QueryAttemptOutcome',
        documentId: this.documentId,
        instanceId: this.instanceId,
        clientOpId: st.pendingClientOpId,
      });
      if (resp['status'] === 'applied') {
        const receipt = decodeReceipt(resp);
        st.status = 'applied';
        st.knownRevision = receipt.revision;
        st.appliedRows = receipt.appliedRows;
        st.committedTotal = receipt.total;
        st.lastReplayed = true;
        st.pendingClientOpId = null;
        st.statusMessage = `Исход подтверждён по ключу ${receipt.ackClientOpId}: ${receipt.appliedRows} строк на ${formatExactMoney(receipt.total)}.`;
      }
    } catch (err) {
      if (err instanceof GridProblemError && err.problem.status === 403) {
        st.status = 'forbidden';
        st.appliedRows = 0;
        st.committedTotal = { minor: 0n, currency: st.currency };
        st.statusMessage = '403: доступ отозван; квитанция скрыта.';
        return;
      }
      if (err instanceof GridProblemError && err.problem.status === 503) {
        st.status = 'unavailable';
        st.statusMessage = '503: проверка исхода временно недоступна.';
        return;
      }
      throw err;
    }
  }
}
