/// Wire DTOs and error helpers matching `erp-sdk@4f8a044b08d4` and `aifina@455fb1e0a33e`.
library;

typedef Json = Map<String, Object?>;
typedef GridCall = Future<Json> Function(Json request);

const int kGridWindowLimit = 80;
const int kMaxResidentWindows = 3;
const String kSortKeyV1Null = 'v1:n';
const String kSortKeyV1PresentPrefix = 'v1:p:';

const Set<String> _wireGridFilterKeys = <String>{
  'bookCode',
  'currency',
  'period',
  'accountId',
};

/// RFC 9457 ProblemDetails wire representation matching `aifina-sdk-contracts`.
final class ProblemDetails {
  const ProblemDetails({
    required this.type,
    required this.code,
    required this.status,
    required this.title,
    required this.detail,
  });

  factory ProblemDetails.fromJson(Json json) => ProblemDetails(
    type: (json['type'] as String?) ?? 'about:blank',
    code: (json['code'] as String?) ?? '',
    status: (json['status'] as int?) ?? 0,
    title: (json['title'] as String?) ?? '',
    detail: (json['detail'] as String?) ?? '',
  );

  final String type;
  final String code;
  final int status;
  final String title;
  final String detail;

  Json toJson() => <String, Object?>{
    'type': type,
    'code': code,
    'status': status,
    'title': title,
    'detail': detail,
  };

  @override
  String toString() => 'ProblemDetails($status, $code: $detail)';
}

/// Exception carrying a structured [ProblemDetails] payload from the transport.
final class GridProblemException implements Exception {
  const GridProblemException(this.problem);

  final ProblemDetails problem;

  @override
  String toString() => problem.toString();
}

/// Explicit ordering rule for a grid snapshot matching `GridSortSpec`.
final class GridSortSpec {
  const GridSortSpec({
    this.field,
    this.descending = false,
    this.nullsFirst = false,
  });

  final String? field;
  final bool descending;
  final bool nullsFirst;

  Json toJson() => <String, Object?>{
    if (field != null) 'field': field,
    'direction': descending ? 'desc' : 'asc',
    'nulls': nullsFirst ? 'first' : 'last',
  };

  @override
  bool operator ==(Object other) =>
      other is GridSortSpec &&
      other.field == field &&
      other.descending == descending &&
      other.nullsFirst == nullsFirst;

  @override
  int get hashCode => Object.hash(field, descending, nullsFirst);
}

/// Compares composite `(sortKey, ulid)` cursors according to [sort].
int compareSortKeys(Json left, Json right, GridSortSpec? sort) {
  final lKey = left['sortKey'] as String?;
  final rKey = right['sortKey'] as String?;
  final lUlid = left['ulid'] as String?;
  final rUlid = right['ulid'] as String?;
  if (lKey == null || rKey == null || lUlid == null || rUlid == null) {
    throw const FormatException('Invalid grid cursor key');
  }
  final int valueOrder;
  if (sort == null) {
    valueOrder = lKey.compareTo(rKey);
  } else {
    final lNull = lKey == kSortKeyV1Null;
    final rNull = rKey == kSortKeyV1Null;
    if (lNull && rNull) {
      valueOrder = 0;
    } else if (lNull) {
      valueOrder = sort.nullsFirst ? -1 : 1;
    } else if (rNull) {
      valueOrder = sort.nullsFirst ? 1 : -1;
    } else {
      final lVal = lKey.startsWith(kSortKeyV1PresentPrefix)
          ? lKey.substring(kSortKeyV1PresentPrefix.length)
          : lKey;
      final rVal = rKey.startsWith(kSortKeyV1PresentPrefix)
          ? rKey.substring(kSortKeyV1PresentPrefix.length)
          : rKey;
      valueOrder = sort.descending ? rVal.compareTo(lVal) : lVal.compareTo(rVal);
    }
  }
  return valueOrder != 0 ? valueOrder : lUlid.compareTo(rUlid);
}

bool sameCursor(Object? a, Object? b) {
  if (a is! Json || b is! Json) return false;
  return a['sortKey'] == b['sortKey'] && a['ulid'] == b['ulid'];
}

/// Strips UI-only and forbidden keys so the wire payload matches Rust
/// `GridFilters` (`deny_unknown_fields`: `bookCode`, `currency`, `period`, `accountId`).
Json wireGridFilters(Json raw) {
  final out = <String, Object?>{};
  for (final key in _wireGridFilterKeys) {
    if (!raw.containsKey(key)) continue;
    final value = raw[key];
    if (key == 'period' && value is Map<Object?, Object?>) {
      out[key] = <String, Object?>{
        if (value.containsKey('start')) 'start': value['start'],
        if (value.containsKey('end')) 'end': value['end'],
      };
    } else {
      out[key] = value;
    }
  }
  return out;
}

/// Reason why a tracked or edited row is absent from the active window.
enum GridRowAbsenceReason {
  none,
  hiddenByFilter,
  deleted,
  snapshotExpired,
  searchIncomplete,
  unauthorized,
  unavailable,
}

/// Detects snapshot-expiry / mismatch errors across live HTTP 422 ProblemDetails
/// (`aifina.studio.invalid_session`, `axioma.analytics.invalid_grid_window`) and FormatException.
bool isGridSnapshotExpiredError(Object error) {
  if (error is FormatException) {
    final msg = error.message.toLowerCase();
    return msg.contains('snapshot changed') ||
        msg.contains('snapshot mismatch') ||
        msg.contains('watermark mismatch') ||
        msg.contains('stale epoch') ||
        msg.contains('superseded grid read');
  }
  final ProblemDetails? problem = switch (error) {
    GridProblemException(:final problem) => problem,
    ProblemDetails() => error,
    _ => null,
  };
  if (problem != null) {
    final code = problem.code.toLowerCase();
    final detail = problem.detail.toLowerCase();
    return problem.status == 422 &&
        (code == 'aifina.studio.invalid_session' ||
            code == 'axioma.analytics.invalid_grid_window') &&
        (detail.contains('snapshot changed') ||
            detail.contains('snapshot mismatch') ||
            detail.contains('watermark mismatch') ||
            detail.contains('stale epoch') ||
            detail.contains('superseded grid read') ||
            detail.contains('changed filters'));
  }
  return false;
}

/// Detects HTTP 403 authorization failures.
bool isUnauthorizedError(Object error) => switch (error) {
  GridProblemException(:final problem) => problem.status == 403,
  ProblemDetails() => error.status == 403,
  _ => false,
};

/// Detects HTTP 503 temporary service unavailability failures.
bool isServiceUnavailableError(Object error) => switch (error) {
  GridProblemException(:final problem) => problem.status == 503,
  ProblemDetails() => error.status == 503,
  _ => false,
};

/// Editor draft anchored to a stable row key and base revision outside the LRU cache and widget tree.
final class GridSavedEditor {
  const GridSavedEditor({
    required this.rowId,
    required this.displayKey,
    required this.column,
    required this.draft,
    this.baseRevision,
    this.baseValue,
    this.dirty = false,
    this.reason = GridRowAbsenceReason.none,
    this.serverRevision,
    this.serverValue,
    this.needsRecalculation = false,
    this.message = '',
  });

  final String rowId;
  final String displayKey;
  final String column;
  final String? baseRevision;
  final Object? baseValue;
  final String draft;
  final bool dirty;
  final GridRowAbsenceReason reason;
  final String? serverRevision;
  final Object? serverValue;
  final bool needsRecalculation;
  final String message;

  bool get hasVersionConflict =>
      serverRevision != null &&
      baseRevision != null &&
      serverRevision != baseRevision;

  GridSavedEditor copyWith({
    String? baseRevision,
    Object? baseValue,
    bool clearBaseValue = false,
    String? draft,
    bool? dirty,
    GridRowAbsenceReason? reason,
    String? serverRevision,
    bool clearServerRevision = false,
    Object? serverValue,
    bool clearServerValue = false,
    bool? needsRecalculation,
    String? message,
  }) => GridSavedEditor(
    rowId: rowId,
    displayKey: displayKey,
    column: column,
    baseRevision: baseRevision ?? this.baseRevision,
    baseValue: clearBaseValue ? null : (baseValue ?? this.baseValue),
    draft: draft ?? this.draft,
    dirty: dirty ?? this.dirty,
    reason: reason ?? this.reason,
    serverRevision: clearServerRevision
        ? null
        : (serverRevision ?? this.serverRevision),
    serverValue: clearServerValue ? null : (serverValue ?? this.serverValue),
    needsRecalculation: needsRecalculation ?? this.needsRecalculation,
    message: message ?? this.message,
  );
}

/// Outcome of locating a row by its stable key without substituting a neighbor row.
final class GridLocateResult {
  const GridLocateResult({
    required this.found,
    this.windowIndex,
    this.rowIndex,
    this.row,
    this.rowRevision,
    this.reason = GridRowAbsenceReason.none,
    this.snapshotChanged = false,
    this.versionChanged = false,
    this.exhausted = true,
    this.nextWindowIndex,
    this.windowsScanned = 0,
    this.message = '',
  });

  final bool found;
  final int? windowIndex;
  final int? rowIndex;
  final Json? row;
  final String? rowRevision;
  final GridRowAbsenceReason reason;
  final bool snapshotChanged;
  final bool versionChanged;
  final bool exhausted;
  final int? nextWindowIndex;
  final int windowsScanned;
  final String message;
}
