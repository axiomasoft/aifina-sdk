import 'dart:async';

import 'package:aifina_flutter_grid/src/grid_models.dart';

/// Deterministic O16 dataset record.
final class O16Record {
  O16Record({
    required this.index,
    required this.ulid,
    required this.code,
    required this.value,
    required this.revision,
    this.deleted = false,
  });

  final int index;
  final String ulid;
  final String code;
  String? value;
  String revision;
  bool deleted;

  String get sortKey =>
      value == null ? kSortKeyV1Null : '$kSortKeyV1PresentPrefix$value';
}

/// Filter scope used by the local O16 simulated transport.
/// Note: on the strict `erp-sdk` wire, `GridFilters` only carries
/// `bookCode`, `currency`, `period`, and `accountId` (no `orgId` or extra keys).
enum O16ViewScope {
  allRows,
  onlyValueTwo,
  emptySet,
}

/// Local simulated O16 server implementing `WindowRequest` -> `GridWindowDto`
/// wire semantics for standalone `examples/flutter-grid` execution and Z318 tests.
class O16SimulatedServer {
  O16SimulatedServer({
    this.totalRows = 10000,
    this.initialWatermark = 100,
  }) : watermark = initialWatermark,
       _records = List<O16Record>.generate(
         totalRows,
         (i) {
           final pos = i + 1;
           final value = pos <= 81
               ? '1'
               : pos <= 9998
               ? '2'
               : null;
           return O16Record(
             index: pos,
             ulid: rowIdForPosition(pos),
             code: codeForPosition(pos),
             value: value,
             revision: 'rev-1',
           );
         },
       );

  final int totalRows;
  final int initialWatermark;
  int watermark;
  String activeOrgId = 'org-alpha';
  bool denyWith403 = false;
  bool failWith503 = false;
  bool enforceStrictFilters = true;
  O16ViewScope viewScope = O16ViewScope.allRows;

  final List<O16Record> _records;
  final List<Json> capturedRequests = <Json>[];
  final Map<String, Completer<void>> _gates = <String, Completer<void>>{};
  String? _cachedSortKey;
  List<O16Record> _cachedEligible = const <O16Record>[];
  int writeCount = 0;

  /// If set, incoming requests matching the epoch/window await this gate before responding.
  void holdRequest(String tag, Completer<void> gate) {
    _gates[tag] = gate;
  }

  void releaseAllGates() {
    for (final gate in _gates.values) {
      if (!gate.isCompleted) gate.complete();
    }
    _gates.clear();
  }

  static String rowIdForPosition(int pos) =>
      'row_${pos.toString().padLeft(26, '0')}';

  static String codeForPosition(int pos) => pos.toString().padLeft(5, '0');

  O16Record recordByPosition(int pos) => _records[pos - 1];

  /// Advances snapshot watermark (simulating snapshot rotation / expiry).
  void rotateSnapshot({String? updateRow00081Value}) {
    watermark++;
    if (updateRow00081Value != null) {
      final target = recordByPosition(81);
      target.value = updateRow00081Value;
      target.revision = 'rev-${watermark - initialWatermark + 1}';
    }
  }

  /// Marks a row as deleted on a new snapshot watermark.
  void deleteRowOnNewSnapshot(int pos) {
    watermark++;
    recordByPosition(pos).deleted = true;
  }

  /// Handles a wire `WindowRequest` matching `erp-sdk@4f8a044b08d4`.
  Future<Json> fetch(Json request) async {
    capturedRequests.add(Map<String, Object?>.of(request));
    if (request.containsKey('offset')) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:axioma:problem:analytics:invalid_grid_window',
          code: 'axioma.analytics.invalid_grid_window',
          status: 422,
          title: 'Invalid window request',
          detail: 'offset is forbidden; use exclusive cursor',
        ),
      );
    }
    if (enforceStrictFilters) {
      final filters = request['filters'];
      const allowed = <String>{'bookCode', 'currency', 'period', 'accountId'};
      if (filters is! Json || !filters.keys.every(allowed.contains)) {
        throw const GridProblemException(
          ProblemDetails(
            type: 'urn:axioma:problem:analytics:invalid_grid_window',
            code: 'axioma.analytics.invalid_grid_window',
            status: 422,
            title: 'Invalid filters',
            detail: 'GridFilters forbids unknown keys and orgId on the wire',
          ),
        );
      }
    }
    if (denyWith403) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:aifina:problem:auth:permission_denied',
          code: 'aifina.auth.permission_denied',
          status: 403,
          title: 'Forbidden',
          detail: 'Report scope denied for active organization/role',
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
          detail: 'Grid window backend temporarily unavailable',
        ),
      );
    }

    final limit = request['limit'] as int? ?? kGridWindowLimit;
    if (limit < 80 || limit > 200) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:axioma:problem:analytics:invalid_grid_window',
          code: 'axioma.analytics.invalid_grid_window',
          status: 422,
          title: 'Invalid window limit',
          detail: 'window limit must be 80..200',
        ),
      );
    }

    final epoch = request['queryEpoch'] as int? ?? 0;
    final cursor = request['cursor'] as Json?;
    final gateKey = 'epoch:$epoch:cursor:${cursor?['ulid'] ?? 'null'}';
    final gate = _gates.remove(gateKey);
    if (gate != null) {
      await gate.future;
    }

    final reqPin = request['pinnedWatermark'] as String?;
    final currentPin = watermark.toString();
    if (reqPin != null && reqPin != currentPin) {
      throw const GridProblemException(
        ProblemDetails(
          type: 'urn:aifina:problem:studio:invalid_session',
          code: 'aifina.studio.invalid_session',
          status: 422,
          title: 'Snapshot changed',
          detail: 'Window snapshot changed: watermark mismatch',
        ),
      );
    }

    final sortRaw = request['sort'] as Json?;
    final sort = sortRaw == null
        ? const GridSortSpec(field: 'value', descending: false, nullsFirst: false)
        : GridSortSpec(
            field: sortRaw['field'] as String?,
            descending: sortRaw['direction'] == 'desc',
            nullsFirst: sortRaw['nulls'] == 'first',
          );

    // Derive server-side scope from the strict GridFilters `bookCode` or local scope.
    final filters = request['filters'] as Json? ?? const <String, Object?>{};
    final bookCode = filters['bookCode'] as String?;
    final effectiveScope = switch (bookCode) {
      'VAL2' => O16ViewScope.onlyValueTwo,
      'EMPTY' => O16ViewScope.emptySet,
      _ => viewScope,
    };

    final cacheKey =
        '$watermark|${effectiveScope.name}|${sort.field}|${sort.descending}|${sort.nullsFirst}';
    final List<O16Record> eligible;
    if (_cachedSortKey == cacheKey) {
      eligible = _cachedEligible;
    } else {
      eligible = _records.where((r) {
        if (r.deleted) return false;
        return switch (effectiveScope) {
          O16ViewScope.allRows => true,
          O16ViewScope.onlyValueTwo => r.value == '2',
          O16ViewScope.emptySet => false,
        };
      }).toList()
        ..sort((a, b) => compareSortKeys(
          <String, Object?>{'sortKey': a.sortKey, 'ulid': a.ulid},
          <String, Object?>{'sortKey': b.sortKey, 'ulid': b.ulid},
          sort,
        ));
      _cachedSortKey = cacheKey;
      _cachedEligible = eligible;
    }

    var startIndex = 0;
    if (cursor != null) {
      for (var i = 0; i < eligible.length; i++) {
        final key = <String, Object?>{
          'sortKey': eligible[i].sortKey,
          'ulid': eligible[i].ulid,
        };
        if (compareSortKeys(cursor, key, sort) < 0) {
          startIndex = i;
          break;
        }
        startIndex = eligible.length;
      }
    }

    final endIndex = (startIndex + limit < eligible.length)
        ? startIndex + limit
        : eligible.length;
    final slice = eligible.sublist(startIndex, endIndex);
    final hasMore = endIndex < eligible.length;
    final nextCursor = (hasMore && slice.isNotEmpty)
        ? <String, Object?>{
            'sortKey': slice.last.sortKey,
            'ulid': slice.last.ulid,
          }
        : null;

    return <String, Object?>{
      'queryEpoch': epoch,
      'pinnedWatermark': currentPin,
      'cursor': nextCursor,
      'pinnedFooterRows': <Json>[
        <String, Object?>{
          'code': <String, Object?>{'text': 'TOTAL'},
          'value': <String, Object?>{'text': '${eligible.length}'},
          'amount': <String, Object?>{
            'minor': '${eligible.length * 100}',
            'currency': 'RUB',
          },
        },
      ],
      'rows': <Json>[
        for (final r in slice)
          <String, Object?>{
            'key': <String, Object?>{
              'sortKey': r.sortKey,
              'ulid': r.ulid,
            },
            'revision': r.revision,
            'cells': <String, Object?>{
              'code': <String, Object?>{'text': r.code},
              'value': <String, Object?>{'text': r.value ?? ''},
            },
          },
      ],
    };
  }
}
