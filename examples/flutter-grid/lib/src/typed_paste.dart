import 'dart:convert';

import 'package:aifina_flutter_grid/src/grid_models.dart';
import 'package:flutter/widgets.dart';

const int kLegacyMaxPasteRows = 80;
const int kExtendedMaxPasteRows = 1000;
const int kMaxPasteColumns = 128;
const int kMaxPasteBytes = 1048576;

/// Capability tier matching Rust `PasteCapability` in `aifina-studio`.
enum PasteCapability {
  legacy,
  extended,
}

/// Outcome status tracked externally from destroyable widget subtrees.
enum PasteOutcomeStatus {
  idle,
  applied,
  validationRejected,
  legacyLimitBlocked,
  idempotencyConflict,
  forbidden,
  unavailable,
  unknownOutcome,
}

/// Exact integer money value in minor units (zero floating-point arithmetic).
final class ExactMoney {
  const ExactMoney({required this.minor, required this.currency});

  factory ExactMoney.fromJson(Json json) => ExactMoney(
    minor: BigInt.parse(json['minor']! as String),
    currency: json['currency']! as String,
  );

  final BigInt minor;
  final String currency;

  String formatRub() {
    final abs = minor.abs();
    final rubles = abs ~/ BigInt.from(100);
    final kopecks = (abs % BigInt.from(100)).toString().padLeft(2, '0');
    final sign = minor.isNegative ? '-' : '';
    final symbol = currency == 'RUB' ? '₽' : currency;
    return '$sign$rubles,$kopecks $symbol';
  }

  Json toJson() => <String, Object?>{
    'minor': minor.toString(),
    'currency': currency,
  };
}

/// Addressed paste rejection matching Rust `PasteRejection` (`rename_all = "camelCase"`).
final class PasteRejection {
  const PasteRejection({
    required this.problem,
    required this.rawTsv,
    required this.appliedRows,
    required this.revision,
    required this.clientOpId,
    this.rowIndex,
    this.rowId,
    this.columnIndex,
    this.column,
    this.rawCell,
  });

  factory PasteRejection.fromJson(Json json) => PasteRejection(
    problem: ProblemDetails.fromJson(json['problem']! as Json),
    rowIndex: json['rowIndex'] as int?,
    rowId: json['rowId'] as String?,
    columnIndex: json['columnIndex'] as int?,
    column: json['column'] as String?,
    rawCell: json['rawCell'] as String?,
    rawTsv: json['rawTsv']! as String,
    appliedRows: json['appliedRows']! as int,
    revision: json['revision']! as int,
    clientOpId: json['clientOpId']! as String,
  );

  final ProblemDetails problem;
  final int? rowIndex;
  final String? rowId;
  final int? columnIndex;
  final String? column;
  final String? rawCell;
  final String rawTsv;
  final int appliedRows;
  final int revision;
  final String clientOpId;
}

/// Committed paste receipt matching `aifina-api`'s `/api/v1/ui/form-preview`.
final class PasteReceipt {
  const PasteReceipt({
    required this.ackClientOpId,
    required this.documentId,
    required this.instanceId,
    required this.schemaId,
    required this.sequence,
    required this.revision,
    required this.appliedRows,
    required this.replayed,
    required this.total,
  });

  factory PasteReceipt.fromJson(Json json) => PasteReceipt(
    ackClientOpId: json['ackClientOpId']! as String,
    documentId: json['documentId']! as String,
    instanceId: json['instanceId']! as String,
    schemaId: json['schemaId']! as String,
    sequence: json['sequence']! as int,
    revision: json['revision']! as int,
    appliedRows: json['appliedRows']! as int,
    replayed: json['replayed']! as bool,
    total: ExactMoney.fromJson(json['total']! as Json),
  );

  final String ackClientOpId;
  final String documentId;
  final String instanceId;
  final String schemaId;
  final int sequence;
  final int revision;
  final int appliedRows;
  final bool replayed;
  final ExactMoney total;
}

/// Exception returned for HTTP 422 `PasteRejection`.
final class PasteRejectionException implements Exception {
  const PasteRejectionException(this.rejection);

  final PasteRejection rejection;

  @override
  String toString() => rejection.problem.toString();
}

/// Exception simulated when transport drops the HTTP response AFTER server commit.
final class TransportDroppedAfterCommitException implements Exception {
  const TransportDroppedAfterCommitException(this.message);

  final String message;

  @override
  String toString() => 'TransportDroppedAfterCommitException: $message';
}

/// Strict decimal parser yielding scaled integers without floating point.
/// Accepts `"1"`, `"12,5"`, `"100,00"`, `"100.00"` and rejects `"12,x"`, `""`, NaN, etc.
BigInt? parseExactDecimalScaled(String raw, int scale) {
  final trimmed = raw.trim().replaceAll(RegExp(r'[ \u00A0\u2009\u202F]'), '');
  if (trimmed.isEmpty) return null;
  final normalized = trimmed.replaceAll(',', '.');
  if (!RegExp(r'^[0-9]+(\.[0-9]+)?$').hasMatch(normalized)) return null;
  final parts = normalized.split('.');
  final whole = parts[0];
  final frac = parts.length == 2 ? parts[1] : '';
  if (frac.length > scale) return null;
  final paddedFrac = frac.padRight(scale, '0');
  return BigInt.parse('$whole$paddedFrac');
}

/// Generates a 200-row O11 TSV payload (100,00 RUB price, qty `"1"`, optional override on row 147).
String buildO11Tsv({int rowCount = 200, String row147Qty = '1'}) =>
    List<String>.generate(
      rowCount,
      (i) => '${i == 146 ? row147Qty : '1'}\t100,00',
      growable: false,
    ).join('\n');

/// Generates deterministic stable row keys scoped to a document tag.
List<String> allocateO11RowKeys(String docPrefix, int count) =>
    List<String>.generate(
      count,
      (i) => '${docPrefix}_${(i + 1).toString().padLeft(26, '0')}',
      growable: false,
    );

final class _CommittedPaste {
  const _CommittedPaste({required this.fingerprint, required this.receiptJson});

  final String fingerprint;
  final Json receiptJson;
}

final class _DocState {
  _DocState(this.allowedRows);

  final Set<String> allowedRows;
  int revision = 0;
  int sequence = 0;
  int commitCount = 0;
  ExactMoney total = ExactMoney(minor: BigInt.zero, currency: 'RUB');
  final Map<String, _CommittedPaste> receiptsByOp = <String, _CommittedPaste>{};
  final Map<String, (BigInt, BigInt)> committedRows = <String, (BigInt, BigInt)>{};
}

/// Local simulated server matching `aifina-api`'s `/api/v1/ui/form-preview`
/// `PasteTsvRange` / `PasteRejection` wire contract (`aifina@8b2edf272de9`).
class O11SimulatedPasteServer {
  O11SimulatedPasteServer() {
    docRows[docAId] = allocateO11RowKeys('rwa', 200);
    docRows[docBId] = allocateO11RowKeys('rwb', 200);
    _docs[docAId] = _DocState(docRows[docAId]!.toSet());
    _docs[docBId] = _DocState(docRows[docBId]!.toSet());
  }

  static const String docAId = 'doc_01J0000000000000000000000A';
  static const String docBId = 'doc_01J0000000000000000000000B';
  static const List<String> allowedEditableColumns = <String>['qty', 'price'];

  final Map<String, List<String>> docRows = <String, List<String>>{};
  final Map<String, _DocState> _docs = <String, _DocState>{};
  final List<Json> capturedRequests = <Json>[];

  bool denyWith403 = false;
  bool failWith503 = false;
  bool dropNextResponseAfterCommit = false;

  int revisionOf(String docId) => _docs[docId]?.revision ?? 0;
  int commitCountOf(String docId) => _docs[docId]?.commitCount ?? 0;
  int committedRowCountOf(String docId) => _docs[docId]?.committedRows.length ?? 0;
  ExactMoney totalOf(String docId) =>
      _docs[docId]?.total ?? ExactMoney(minor: BigInt.zero, currency: 'RUB');

  Json readInstance(String docId, String instanceId) {
    final doc = _docs[docId];
    if (doc == null) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:aifina:problem:studio:invalid_session',
          code: 'aifina.studio.invalid_session',
          status: 404,
          title: 'Unknown document',
          detail: 'Document not found',
        ),
      );
    }
    return <String, Object?>{
      'documentId': docId,
      'instanceId': instanceId,
      'revision': doc.revision,
      'sequence': doc.sequence,
      'appliedRows': doc.committedRows.length,
      'commitCount': doc.commitCount,
      'total': doc.total.toJson(),
    };
  }

  Future<Json> postFormPreview(Json body) async {
    capturedRequests.add(Map<String, Object?>.of(body));
    if (denyWith403) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:aifina:problem:auth:permission_denied',
          code: 'aifina.auth.permission_denied',
          status: 403,
          title: 'Forbidden',
          detail: 'Paste permission denied for active role/organization',
        ),
      );
    }
    if (failWith503) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:aifina:problem:studio:grid_busy',
          code: 'aifina.studio.grid_busy',
          status: 503,
          title: 'Service Unavailable',
          detail: 'Form preview temporarily unavailable',
        ),
      );
    }

    final docId = body['documentId'] as String? ?? '';
    final instanceId = body['instanceId'] as String? ?? '';
    final schemaId = body['schemaId'] as String? ?? 'docs.goods_receipt';
    final opId = body['clientOpId'] as String? ?? '';
    final currency = body['currency'] as String? ?? 'RUB';
    final expectedRev = body['expectedRevision'] as int? ?? 0;
    final capability = body['capability'] as String? ?? 'extended';
    final tsv = body['tsv'] as String? ?? '';
    final rows = List<String>.from(body['rows'] as List<Object?>? ?? const <Object?>[]);
    final cols = List<String>.from(body['columns'] as List<Object?>? ?? const <Object?>[]);

    final doc = _docs[docId];
    if (doc == null) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:aifina:problem:studio:invalid_session',
          code: 'aifina.studio.invalid_session',
          status: 422,
          title: 'Invalid document',
          detail: 'Unknown documentId',
        ),
      );
    }

    // Ownership check BEFORE mutating state (matches aifina-api verify_owned_row).
    for (final rid in rows) {
      if (!doc.allowedRows.contains(rid)) {
        throw GridProblemException(
          ProblemDetails(
            type: 'urn:aifina:problem:studio:foreign_row_key',
            code: 'aifina.studio.foreign_row_key',
            status: 422,
            title: 'Foreign row key',
            detail: 'Row $rid does not belong to document $docId',
          ),
        );
      }
    }

    // Check idempotency receipt BEFORE applying new paste.
    final fingerprint = jsonEncode(<String, Object?>{
      'doc': docId,
      'rev': expectedRev,
      'currency': currency,
      'cap': capability,
      'rows': rows,
      'cols': cols,
      'tsv': tsv,
    });
    final existing = doc.receiptsByOp[opId];
    if (existing != null) {
      if (existing.fingerprint != fingerprint) {
        throw const GridProblemException(
          ProblemDetails(
            type: 'urn:aifina:problem:studio:idempotency_conflict',
            code: 'aifina.studio.idempotency_conflict',
            status: 409,
            title: 'Idempotency conflict',
            detail: 'clientOpId reused with a different paste payload',
          ),
        );
      }
      final replay = Map<String, Object?>.of(existing.receiptJson);
      replay['replayed'] = true;
      return replay;
    }

    Never reject({
      required String code,
      required String detail,
      int? rowIndex,
      String? rowId,
      int? columnIndex,
      String? column,
      String? rawCell,
    }) {
      throw PasteRejectionException(
        PasteRejection(
          problem: ProblemDetails(
            type: 'urn:aifina:problem:$code',
            code: code,
            status: 422,
            title: code,
            detail: detail,
          ),
          rowIndex: rowIndex,
          rowId: rowId,
          columnIndex: columnIndex,
          column: column,
          rawCell: rawCell,
          rawTsv: tsv,
          appliedRows: 0,
          revision: doc.revision,
          clientOpId: opId,
        ),
      );
    }

    final maxRows =
        capability == 'legacy' ? kLegacyMaxPasteRows : kExtendedMaxPasteRows;
    if (utf8.encode(tsv).length > kMaxPasteBytes) {
      reject(
        code: 'aifina.studio.invalid_range',
        detail: 'TSV byte size exceeds $kMaxPasteBytes bytes',
      );
    }
    if (rows.length > maxRows) {
      reject(
        code: 'aifina.studio.invalid_range',
        detail: 'Paste row count ${rows.length} exceeds $capability limit $maxRows',
      );
    }
    if (cols.length > kMaxPasteColumns) {
      reject(
        code: 'aifina.studio.invalid_range',
        detail: 'Paste column count exceeds $kMaxPasteColumns',
      );
    }
    if (rows.toSet().length != rows.length) {
      reject(
        code: 'aifina.studio.invalid_range',
        detail: 'Duplicate row key in paste range',
      );
    }
    for (final col in cols) {
      if (!allowedEditableColumns.contains(col)) {
        reject(
          code: 'aifina.studio.invalid_range',
          detail: "column '$col' is not allowed for spreadsheet paste",
          column: col,
        );
      }
    }
    if (expectedRev != doc.revision) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:aifina:problem:studio:revision_conflict',
          code: 'aifina.studio.revision_conflict',
          status: 409,
          title: 'Revision conflict',
          detail: 'Expected revision does not match current document revision',
        ),
      );
    }

    // Atomic full-range staging: validate EVERY cell before touching doc state.
    final lines = tsv.split('\n');
    if (lines.length != rows.length) {
      reject(
        code: 'aifina.studio.invalid_range',
        detail: 'TSV line count ${lines.length} != row count ${rows.length}',
      );
    }

    final staged = <String, (BigInt, BigInt)>{};
    var stagedTotalMinor = BigInt.zero;
    final qtyScale = BigInt.from(10).pow(11);
    for (var i = 0; i < lines.length; i++) {
      final cells = lines[i].split('\t');
      if (cells.length != cols.length) {
        reject(
          code: 'aifina.studio.invalid_range',
          detail: 'Ragged TSV row at line ${i + 1}',
          rowIndex: i + 1,
          rowId: rows[i],
        );
      }
      final qtyRaw = cells[0];
      final priceRaw = cells[1];
      final qtyScaled = parseExactDecimalScaled(qtyRaw, 11);
      if (qtyScaled == null) {
        reject(
          code: 'aifina.studio.invalid_cell',
          detail: 'Invalid quantity "$qtyRaw" at row ${i + 1}, column qty',
          rowIndex: i + 1,
          rowId: rows[i],
          columnIndex: 1,
          column: 'qty',
          rawCell: qtyRaw,
        );
      }
      final priceMinor = parseExactDecimalScaled(priceRaw, 2);
      if (priceMinor == null) {
        reject(
          code: 'aifina.studio.invalid_cell',
          detail: 'Invalid money amount "$priceRaw" at row ${i + 1}, column price',
          rowIndex: i + 1,
          rowId: rows[i],
          columnIndex: 2,
          column: 'price',
          rawCell: priceRaw,
        );
      }
      staged[rows[i]] = (qtyScaled, priceMinor);
      final lineTotalMinor = (qtyScaled * priceMinor) ~/ qtyScale;
      stagedTotalMinor += lineTotalMinor;
    }

    // Atomic commit (single revision transition).
    doc.committedRows
      ..clear()
      ..addAll(staged);
    doc.revision++;
    doc.sequence++;
    doc.commitCount++;
    doc.total = ExactMoney(minor: stagedTotalMinor, currency: currency);

    final receipt = <String, Object?>{
      'ackClientOpId': opId,
      'documentId': docId,
      'instanceId': instanceId,
      'schemaId': schemaId,
      'sequence': doc.sequence,
      'revision': doc.revision,
      'appliedRows': staged.length,
      'replayed': false,
      'cascadeGen': doc.sequence,
      'total': doc.total.toJson(),
    };
    doc.receiptsByOp[opId] = _CommittedPaste(
      fingerprint: fingerprint,
      receiptJson: receipt,
    );

    if (dropNextResponseAfterCommit) {
      dropNextResponseAfterCommit = false;
      throw const TransportDroppedAfterCommitException(
        'Response lost after atomic server commit',
      );
    }
    return receipt;
  }
}

/// External controller holding paste draft, pending/unknownOutcome state, and
/// FocusNode OUTSIDE destroyable widget subtrees.
class PasteFormController extends ChangeNotifier {
  PasteFormController({
    required this.server,
    this.orgId = 'org-alpha',
    this.documentId = O11SimulatedPasteServer.docAId,
    this.instanceId = 'tab-o11',
  }) : rowKeys = List<String>.from(server.docRows[documentId]!);

  final O11SimulatedPasteServer server;
  String orgId;
  final String documentId;
  final String instanceId;
  final List<String> rowKeys;

  PasteCapability capability = PasteCapability.extended;
  PasteOutcomeStatus status = PasteOutcomeStatus.idle;
  String rawTsvBuffer = '';
  int knownRevision = 0;
  ExactMoney committedTotal = ExactMoney(minor: BigInt.zero, currency: 'RUB');
  int appliedRows = 0;
  bool lastReplayed = false;
  int _opSeq = 0;
  String? pendingClientOpId;
  int? pendingExpectedRevision;
  PasteRejection? lastRejection;
  String statusMessage = '';
  final List<String> attemptedOpIds = <String>[];
  final FocusNode cellFixFocusNode = FocusNode(debugLabel: 'o11-cell-fix');
  final TextEditingController cellFixController = TextEditingController();

  String _nextClientOpId() {
    _opSeq++;
    return 'cmd_${_opSeq.toString().padLeft(26, '0')}';
  }

  void setCapability(PasteCapability next) {
    capability = next;
    notifyListeners();
  }

  void stageTsv(String tsv) {
    rawTsvBuffer = tsv;
    notifyListeners();
  }

  /// Submits the staged TSV. Legacy profile blocks >80 rows client-side with 0 requests
  /// (never chunks 80+80+40).
  Future<void> submitPaste({bool reusePendingOp = false}) async {
    if (reusePendingOp && pendingClientOpId == null) return;
    final lines = rawTsvBuffer.isEmpty ? const <String>[] : rawTsvBuffer.split('\n');

    if (capability == PasteCapability.legacy && lines.length > kLegacyMaxPasteRows) {
      status = PasteOutcomeStatus.legacyLimitBlocked;
      lastRejection = null;
      statusMessage =
          'Старый профиль ограничивает вставку $kLegacyMaxPasteRows строками '
          '(передано ${lines.length}). Запрос не отправлен, дробление запрещено.';
      notifyListeners();
      return;
    }

    final opId = reusePendingOp ? pendingClientOpId! : _nextClientOpId();
    final expectedRev =
        reusePendingOp ? (pendingExpectedRevision ?? knownRevision) : knownRevision;
    pendingClientOpId = opId;
    pendingExpectedRevision = expectedRev;
    attemptedOpIds.add(opId);

    try {
      final resp = await server.postFormPreview(<String, Object?>{
        'kind': 'PasteTsvRange',
        'documentId': documentId,
        'instanceId': instanceId,
        'schemaId': 'docs.goods_receipt',
        'clientOpId': opId,
        'currency': 'RUB',
        'expectedRevision': expectedRev,
        'capability': capability == PasteCapability.legacy ? 'legacy' : 'extended',
        'rows': rowKeys.take(lines.length).toList(),
        'columns': const <String>['qty', 'price'],
        'tsv': rawTsvBuffer,
      });
      final receipt = PasteReceipt.fromJson(resp);
      status = PasteOutcomeStatus.applied;
      lastRejection = null;
      knownRevision = receipt.revision;
      appliedRows = receipt.appliedRows;
      committedTotal = receipt.total;
      lastReplayed = receipt.replayed;
      pendingClientOpId = null;
      pendingExpectedRevision = null;
      statusMessage = receipt.replayed
          ? 'Повтор подтверждён ($opId): ${receipt.appliedRows} строк, '
              'итог ${receipt.total.formatRub()}, rev=${receipt.revision} (без дубля).'
          : 'Принято ($opId): ${receipt.appliedRows} строк, '
              'итог ${receipt.total.formatRub()}, rev=${receipt.revision}.';
    } on PasteRejectionException catch (e) {
      status = PasteOutcomeStatus.validationRejected;
      lastRejection = e.rejection;
      rawTsvBuffer = e.rejection.rawTsv;
      knownRevision = e.rejection.revision;
      appliedRows = 0;
      pendingClientOpId = null;
      pendingExpectedRevision = null;
      statusMessage =
          'Отказ: строка ${e.rejection.rowIndex ?? "-"}, колонка '
          '${e.rejection.column ?? "-"} ("${e.rejection.rawCell ?? ""}"). '
          'Принято: 0, rev=${e.rejection.revision}.';
    } on TransportDroppedAfterCommitException catch (_) {
      // Keep pendingClientOpId & pendingExpectedRevision so retry replays safely!
      status = PasteOutcomeStatus.unknownOutcome;
      statusMessage =
          'Обрыв ответа после отправки ($opId). Повторите попытку с тем же ключом.';
    } on GridProblemException catch (e) {
      if (e.problem.status == 403) {
        status = PasteOutcomeStatus.forbidden;
        rawTsvBuffer = '';
        pendingClientOpId = null;
        pendingExpectedRevision = null;
        lastRejection = null;
        cellFixController.clear();
        statusMessage = '403 Forbidden: нет прав на вставку.';
      } else if (e.problem.status == 503) {
        status = PasteOutcomeStatus.unavailable;
        statusMessage = '503 Unavailable: сервис недоступен. Буфер сохранён.';
      } else if (e.problem.status == 409) {
        status = PasteOutcomeStatus.idempotencyConflict;
        statusMessage = '409 Conflict: ${e.problem.detail}';
      } else {
        status = PasteOutcomeStatus.validationRejected;
        statusMessage = '${e.problem.status} ${e.problem.code}: ${e.problem.detail}';
      }
    }
    notifyListeners();
  }

  /// Navigates from the rejection banner directly into the offending cell editor with focus.
  void focusRejectedCell() {
    final rej = lastRejection;
    if (rej == null) return;
    cellFixController.text = rej.rawCell ?? '';
    cellFixFocusNode.requestFocus();
    notifyListeners();
  }

  /// Updates the rejected cell inside [rawTsvBuffer] verbatim without dropping valid rows.
  void applyCellCorrection(String replacement) {
    final rej = lastRejection;
    if (rej == null || rej.rowIndex == null || rej.columnIndex == null) return;
    final lines = rawTsvBuffer.split('\n');
    final rIdx = rej.rowIndex! - 1;
    final cIdx = rej.columnIndex! - 1;
    if (rIdx < 0 || rIdx >= lines.length) return;
    final cells = lines[rIdx].split('\t');
    if (cIdx < 0 || cIdx >= cells.length) return;
    cells[cIdx] = replacement;
    lines[rIdx] = cells.join('\t');
    rawTsvBuffer = lines.join('\n');
    cellFixController.text = replacement;
    notifyListeners();
  }

  /// Switches organization context and strictly clears buffered TSV, rejections, and pending ops.
  void switchOrg(String nextOrgId) {
    orgId = nextOrgId;
    status = PasteOutcomeStatus.idle;
    rawTsvBuffer = '';
    knownRevision = 0;
    appliedRows = 0;
    committedTotal = ExactMoney(minor: BigInt.zero, currency: 'RUB');
    pendingClientOpId = null;
    pendingExpectedRevision = null;
    lastRejection = null;
    lastReplayed = false;
    statusMessage = '';
    cellFixController.clear();
    notifyListeners();
  }

  @override
  void dispose() {
    cellFixFocusNode.dispose();
    cellFixController.dispose();
    super.dispose();
  }
}
