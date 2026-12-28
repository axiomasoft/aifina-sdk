import 'dart:collection';
import 'dart:convert';

import 'package:aifina_flutter_grid/src/grid_models.dart';

/// Cursor-only windowed grid source matching `aifina`'s `AxWindowedGridSource`.
///
/// Guarantees:
/// - Window size is fixed at [kGridWindowLimit] (80).
/// - At most [kMaxResidentWindows] (3) decoded windows stay in the LRU cache.
/// - Old prefetches (stale `queryEpoch`, `cancelGen`, `pinnedWatermark`, or footer mismatch)
///   are discarded silently and increment [discardedPrefetches].
/// - Editor draft, selection identity, and absence reason live outside the LRU cache.
class AxWindowedGridSource {
  AxWindowedGridSource(this.fetch);

  final GridCall fetch;
  final LinkedHashMap<int, Json> _pages = LinkedHashMap<int, Json>();
  final Map<int, Object?> _anchors = <int, Object?>{};
  final Map<int, Future<Json?>> _pending = <int, Future<Json?>>{};
  final Map<int, Future<Json?>> _pendingPrefetch = <int, Future<Json?>>{};

  Json filters = <String, Object?>{};
  GridSortSpec? sortSpec;
  String? _pin;
  String? _previousPin;
  String? _footerJson;
  int epoch = 0;
  int _cancelGen = 0;
  int _requested = 0;
  int maxResidentWindowsSeen = 0;
  int discardedPrefetches = 0;
  int discardedStalePages = 0;
  int totalRequestsSent = 0;

  String? selectedRowId;
  String? selectedColKey;
  GridSavedEditor? savedEditor;
  final List<int> navigationHistory = <int>[];

  int get residentWindows => _pages.length;

  int get residentRows => _pages.values.fold<int>(
    0,
    (count, page) => count + (page['rows'] as List<Object?>).length,
  );

  int get lastKnownAnchor => _anchors.length;
  int get requestedWindow => _requested;
  String? get pinnedWatermark => _pin;
  String? get previousWatermark => _previousPin;
  List<int> get cachedWindowIndices => List<int>.unmodifiable(_pages.keys);

  static String? rowIdOf(Object? entry) => entry is Json
      ? ((entry['key'] as Json?)?['ulid'] ?? entry['rowId']) as String?
      : null;

  static String? displayKeyOf(Object? entry) {
    if (entry is! Json) return null;
    final cells = entry['cells'] as Json?;
    final keyCell = cells?['code'] as Json?;
    final text = keyCell?['text'];
    if (text is String) return text;
    final id = rowIdOf(entry);
    if (id != null && id.length >= 5) return id.substring(id.length - 5);
    return id;
  }

  static String? rowRevisionOf(Object? entry, String? windowWatermark) {
    if (entry is Json) {
      final raw = entry['revision'] ?? entry['rowVersion'];
      if (raw is String && raw.isNotEmpty) return raw;
      if (raw is int) return raw.toString();
    }
    return (windowWatermark != null && windowWatermark.isNotEmpty)
        ? windowWatermark
        : null;
  }

  void saveEditor(GridSavedEditor editor) {
    savedEditor = editor;
    selectedRowId = editor.rowId;
    selectedColKey = editor.column;
  }

  void clearEditor() {
    savedEditor = null;
  }

  /// Clears context-scoped editor, cache, cursors, and selection on org/role switch.
  void clearContext() {
    cancelPending();
    _pages.clear();
    _anchors.clear();
    _pin = null;
    _previousPin = null;
    _footerJson = null;
    savedEditor = null;
    selectedRowId = null;
    selectedColKey = null;
    navigationHistory.clear();
  }

  /// Cancels all in-flight page and prefetch requests without altering the active window.
  void cancelPending() {
    _cancelGen++;
    _pending.clear();
    _pendingPrefetch.clear();
  }

  /// Resets the cursor sequence for a new filter, sort order, or snapshot refresh.
  void reset(Json value, {bool preserveEditor = false, GridSortSpec? sort}) {
    epoch++;
    _cancelGen++;
    _previousPin = _pin;
    _pin = null;
    _footerJson = null;
    filters = Map<String, Object?>.of(value);
    sortSpec = sort;
    _pages.clear();
    _pending.clear();
    _pendingPrefetch.clear();
    _anchors.clear();
    _requested = 0;
    if (!preserveEditor) {
      savedEditor = null;
      selectedRowId = null;
      selectedColKey = null;
    }
  }

  /// Reads the currently cached cursor for a window index, if known.
  Json? anchorForWindow(int index) {
    final raw = _anchors[index];
    return raw is Json ? Map<String, Object?>.of(raw) : null;
  }

  /// Returns a cached row without hitting the transport.
  Json? findCachedRow(String rowId) {
    for (final page in _pages.values) {
      final rows = page['rows'] as List<Object?>? ?? const <Object?>[];
      for (final item in rows) {
        if (rowIdOf(item) == rowId && item is Json) return item;
      }
    }
    return null;
  }

  String? _validateWindowConsistency(
    Json window, {
    required int revision,
    required Json? requestCursor,
    required String? expectedPin,
    required GridSortSpec? sort,
  }) {
    if (window['queryEpoch'] != revision) return 'Window snapshot changed';
    final nextPin = window['pinnedWatermark'] as String?;
    if (expectedPin != null && nextPin != expectedPin) {
      return 'Window snapshot changed';
    }
    final footerEpoch = window['footerEpoch'] ?? window['summaryEpoch'];
    if (footerEpoch != null && footerEpoch != revision) {
      return 'Window totals version mismatch';
    }
    final footerPin = window['footerWatermark'] ?? window['summaryWatermark'];
    if (footerPin != null && nextPin != null && footerPin.toString() != nextPin) {
      return 'Window totals version mismatch';
    }
    final rows = window['rows'] as List<Object?>;
    if (rows.length > kGridWindowLimit) return 'Oversized window';
    Json? prevKey;
    for (final entry in rows) {
      if (entry is! Json) return 'Invalid grid row key';
      if (entry['key'] is! Json) return 'Invalid grid row key';
      final currentKey = entry['key'] as Json;
      try {
        if (prevKey == null &&
            requestCursor != null &&
            compareSortKeys(requestCursor, currentKey, sort) >= 0) {
          return 'Window overlaps continuation cursor';
        }
        if (prevKey != null && compareSortKeys(prevKey, currentKey, sort) >= 0) {
          return 'Invalid keyset order';
        }
      } on FormatException {
        return 'Invalid grid cursor key';
      }
      prevKey = currentKey;
    }
    final cursor = window['cursor'];
    if (cursor != null && (prevKey == null || !sameCursor(cursor, prevKey))) {
      return 'Cursor does not match last row';
    }
    if (window.containsKey('pinnedFooterRows') && window['pinnedFooterRows'] != null) {
      final encoded = jsonEncode(window['pinnedFooterRows']);
      if (_footerJson != null && encoded != _footerJson) {
        return 'Window totals changed within pinned snapshot';
      }
    }
    return null;
  }

  bool _isStale(int revision, int gen) => revision != epoch || gen != _cancelGen;

  void _evictOverflow() {
    while (_pages.length > kMaxResidentWindows) {
      final victim = _pages.keys.firstWhere(
        (k) => k != _requested,
        orElse: () => _pages.keys.first,
      );
      _pages.remove(victim);
    }
    if (_pages.length > maxResidentWindowsSeen) {
      maxResidentWindowsSeen = _pages.length;
    }
  }

  void _recordHistory(int index) {
    if (navigationHistory.isEmpty || navigationHistory.last != index) {
      navigationHistory.add(index);
    }
  }

  Future<Json?> page(int index, {bool recordHistory = true}) {
    _requested = index;
    final hit = _pages.remove(index);
    if (hit != null) {
      _pages[index] = hit;
      if (recordHistory) _recordHistory(index);
      return Future<Json?>.value(hit);
    }
    if (index != 0 && !_anchors.containsKey(index)) {
      throw StateError('Unknown cursor for window $index');
    }
    final revision = epoch;
    final gen = _cancelGen;
    return _pending.putIfAbsent(
      index,
      () => _load(index, revision, gen, recordHistory: recordHistory),
    );
  }

  /// Navigates sequentially via exclusive cursors (never sends `offset`) up to [targetWindow].
  /// Keeps at most [kMaxResidentWindows] (3) decoded windows resident at every step.
  Future<Json?> seekToWindow(int targetWindow) async {
    if (targetWindow < 0) throw RangeError.value(targetWindow, 'targetWindow');
    if (targetWindow == 0 || _pages.containsKey(targetWindow) || _anchors.containsKey(targetWindow)) {
      return page(targetWindow);
    }
    var idx = _anchors.isEmpty ? 0 : _anchors.keys.reduce((a, b) => a > b ? a : b);
    Json? lastWindow;
    while (idx <= targetWindow) {
      if (idx != 0 && !_anchors.containsKey(idx)) return lastWindow;
      final win = await page(idx, recordHistory: idx == targetWindow);
      if (win == null) return null;
      lastWindow = win;
      if (idx == targetWindow || win['cursor'] == null) break;
      idx++;
    }
    return lastWindow;
  }

  /// Speculatively fetches an adjacent window without moving the active position.
  /// Stale, mismatched, oversized, or failing prefetches are discarded silently.
  Future<Json?> prefetch(int index) {
    if (index != 0 && !_anchors.containsKey(index)) {
      return Future<Json?>.value(null);
    }
    if (_pages.containsKey(index)) {
      return Future<Json?>.value(_pages[index]);
    }
    if (_pending.containsKey(index)) {
      return Future<Json?>.value(null);
    }
    final revision = epoch;
    final gen = _cancelGen;
    return _pendingPrefetch.putIfAbsent(
      index,
      () => _loadPrefetch(index, revision, gen),
    );
  }

  Future<Json?> _load(
    int index,
    int revision,
    int gen, {
    required bool recordHistory,
  }) async {
    try {
      final requestCursor = _anchors[index] as Json?;
      final sort = sortSpec;
      totalRequestsSent++;
      final window = await Future<Json>.sync(
        () => fetch(<String, Object?>{
          'cursor': requestCursor,
          'filters': wireGridFilters(filters),
          'pinnedWatermark': _pin,
          'limit': kGridWindowLimit,
          'queryEpoch': revision,
          if (sort != null) 'sort': sort.toJson(),
        }),
      );
      if (_isStale(revision, gen)) {
        discardedStalePages++;
        return null;
      }
      final error = _validateWindowConsistency(
        window,
        revision: revision,
        requestCursor: requestCursor,
        expectedPin: _pin,
        sort: sort,
      );
      if (error != null) throw FormatException(error);
      if (_requested != index) {
        discardedStalePages++;
        return window;
      }
      _pin = window['pinnedWatermark'] as String?;
      if (window.containsKey('pinnedFooterRows') && window['pinnedFooterRows'] != null) {
        _footerJson ??= jsonEncode(window['pinnedFooterRows']);
      }
      _pages[index] = window;
      _evictOverflow();
      if (window['cursor'] != null) {
        _anchors[index + 1] = window['cursor'];
      }
      if (recordHistory) _recordHistory(index);
      return window;
    } catch (_) {
      if (_isStale(revision, gen)) {
        discardedStalePages++;
        return null;
      }
      rethrow;
    } finally {
      if (!_isStale(revision, gen)) {
        _pending.removeWhere((key, _) => key == index);
      }
    }
  }

  Future<Json?> _loadPrefetch(int index, int revision, int gen) async {
    try {
      final pinSnapshot = _pin;
      final requestCursor = _anchors[index] as Json?;
      final sort = sortSpec;
      totalRequestsSent++;
      final window = await Future<Json>.sync(
        () => fetch(<String, Object?>{
          'cursor': requestCursor,
          'filters': wireGridFilters(filters),
          'pinnedWatermark': pinSnapshot,
          'limit': kGridWindowLimit,
          'queryEpoch': revision,
          if (sort != null) 'sort': sort.toJson(),
        }),
      );
      if (_isStale(revision, gen)) {
        discardedPrefetches++;
        return null;
      }
      if (_pin == null) {
        discardedPrefetches++;
        return null;
      }
      final error = _validateWindowConsistency(
        window,
        revision: revision,
        requestCursor: requestCursor,
        expectedPin: pinSnapshot ?? _pin,
        sort: sort,
      );
      if (error != null) {
        discardedPrefetches++;
        return null;
      }
      if (window.containsKey('pinnedFooterRows') && window['pinnedFooterRows'] != null) {
        final encoded = jsonEncode(window['pinnedFooterRows']);
        if (_footerJson != null && encoded != _footerJson) {
          discardedPrefetches++;
          return null;
        }
      }
      _pages[index] = window;
      _evictOverflow();
      if (window['cursor'] != null) {
        _anchors[index + 1] = window['cursor'];
      }
      return window;
    } catch (_) {
      discardedPrefetches++;
      return null;
    } finally {
      if (!_isStale(revision, gen)) {
        _pendingPrefetch.removeWhere((key, _) => key == index);
      }
    }
  }

  /// Locates a row by its stable key without ever falling back to a neighbor index.
  Future<GridLocateResult> locateRowByKey(
    String targetRowId, {
    String? column,
    int maxWindows = 130,
    int startWindowIndex = 0,
    String? expectedRevision,
    bool filtered = false,
    bool snapshotChanged = false,
  }) async {
    final startEpoch = epoch;
    final startGen = _cancelGen;
    final scanned = <int>{};
    final activeEditor = savedEditor?.rowId == targetRowId ? savedEditor : null;
    final baseRev = expectedRevision ?? activeEditor?.baseRevision;
    final colKey = column ?? activeEditor?.column;

    GridLocateResult foundIn(
      int winIdx,
      Json window,
      int rowIdx,
      Json row,
      int walked,
    ) {
      final watermark = window['pinnedWatermark'] as String?;
      final actualRev = rowRevisionOf(row, watermark);
      final versionChanged =
          baseRev != null && actualRev != null && actualRev != baseRev;
      final serverCell = colKey == null
          ? null
          : (row['cells'] as Json?)?[colKey];
      final didSnapshotChange =
          snapshotChanged ||
          (_previousPin != null &&
              watermark != null &&
              _previousPin != watermark);
      final msg = versionChanged
          ? 'Версия строки $targetRowId изменилась ($baseRev → $actualRev). Проверьте сравнение.'
          : didSnapshotChange
          ? 'Строка $targetRowId найдена на новом снимке ($watermark).'
          : '';
      if (activeEditor != null) {
        saveEditor(
          activeEditor.copyWith(
            reason: GridRowAbsenceReason.none,
            serverRevision: actualRev,
            serverValue: serverCell,
            clearServerValue: serverCell == null,
            needsRecalculation: versionChanged || didSnapshotChange,
            message: msg,
          ),
        );
      } else {
        selectedRowId = targetRowId;
        if (colKey != null) selectedColKey = colKey;
      }
      return GridLocateResult(
        found: true,
        windowIndex: winIdx,
        rowIndex: rowIdx,
        row: row,
        rowRevision: actualRev,
        reason: GridRowAbsenceReason.none,
        snapshotChanged: didSnapshotChange,
        versionChanged: versionChanged,
        exhausted: true,
        windowsScanned: walked,
        message: msg,
      );
    }

    int? searchRows(Json window) {
      final rows = window['rows'] as List<Object?>? ?? const <Object?>[];
      for (final (idx, item) in rows.indexed) {
        if (rowIdOf(item) == targetRowId) return idx;
      }
      return null;
    }

    final cachedOrder = <int>[
      if (_pages.containsKey(_requested)) _requested,
      for (final k in _pages.keys)
        if (k != _requested) k,
    ];
    for (final winIdx in cachedOrder) {
      scanned.add(winIdx);
      final window = _pages[winIdx]!;
      final rowIdx = searchRows(window);
      if (rowIdx != null) {
        final row = (window['rows'] as List<Object?>)[rowIdx] as Json;
        return foundIn(winIdx, window, rowIdx, row, 0);
      }
    }

    var walked = 0;
    var reachedEnd = false;
    int? lastCursorWindow;
    var winIdx = startWindowIndex < 0 ? 0 : startWindowIndex;
    for (; walked < maxWindows; winIdx++) {
      if (_isStale(startEpoch, startGen)) {
        return GridLocateResult(
          found: false,
          reason: GridRowAbsenceReason.snapshotExpired,
          snapshotChanged: true,
          exhausted: false,
          windowsScanned: walked,
          message: 'Поиск отменён: выборка обновилась.',
        );
      }
      if (winIdx != 0 && !_anchors.containsKey(winIdx)) {
        if (lastCursorWindow == null && startWindowIndex == 0) {
          reachedEnd = true;
        }
        break;
      }
      if (scanned.contains(winIdx)) {
        final cached = _pages[winIdx];
        if (cached != null) {
          if (cached['cursor'] == null) {
            reachedEnd = true;
            lastCursorWindow = null;
            break;
          }
          lastCursorWindow = winIdx + 1;
        }
        continue;
      }
      walked++;
      final Json? window;
      try {
        window = await page(winIdx, recordHistory: false);
      } catch (error) {
        if (isGridSnapshotExpiredError(error)) {
          final msg =
              'Снимок устарел при поиске $targetRowId. Обновите снимок и повторите поиск.';
          if (activeEditor != null) {
            saveEditor(
              activeEditor.copyWith(
                reason: GridRowAbsenceReason.snapshotExpired,
                needsRecalculation: true,
                message: msg,
              ),
            );
          }
          return GridLocateResult(
            found: false,
            reason: GridRowAbsenceReason.snapshotExpired,
            snapshotChanged: true,
            exhausted: false,
            windowsScanned: walked,
            message: msg,
          );
        }
        rethrow;
      }
      if (window == null || _isStale(startEpoch, startGen)) {
        return GridLocateResult(
          found: false,
          reason: GridRowAbsenceReason.snapshotExpired,
          snapshotChanged: true,
          exhausted: false,
          windowsScanned: walked,
          message: 'Поиск отменён: выборка обновилась.',
        );
      }
      scanned.add(winIdx);
      final rowIdx = searchRows(window);
      if (rowIdx != null) {
        final row = (window['rows'] as List<Object?>)[rowIdx] as Json;
        return foundIn(winIdx, window, rowIdx, row, walked);
      }
      if (window['cursor'] == null) {
        reachedEnd = true;
        lastCursorWindow = null;
        break;
      }
      lastCursorWindow = winIdx + 1;
    }

    if (!reachedEnd &&
        lastCursorWindow != null &&
        _anchors.containsKey(lastCursorWindow)) {
      final msg =
          'Строка $targetRowId не найдена среди $walked окон. Запись в соседнюю строку запрещена.';
      if (activeEditor != null) {
        saveEditor(
          activeEditor.copyWith(
            reason: GridRowAbsenceReason.searchIncomplete,
            clearServerValue: true,
            clearServerRevision: true,
            needsRecalculation: true,
            message: msg,
          ),
        );
      }
      return GridLocateResult(
        found: false,
        reason: GridRowAbsenceReason.searchIncomplete,
        snapshotChanged: snapshotChanged,
        exhausted: false,
        nextWindowIndex: lastCursorWindow,
        windowsScanned: walked,
        message: msg,
      );
    }

    final reason = filtered
        ? GridRowAbsenceReason.hiddenByFilter
        : GridRowAbsenceReason.deleted;
    final msg = filtered
        ? 'Строка $targetRowId скрыта активным фильтром. Ввод сохранён.'
        : 'Строка $targetRowId удалена. Ввод сохранён для сравнения; соседняя строка не изменена.';
    if (activeEditor != null) {
      saveEditor(
        activeEditor.copyWith(
          reason: reason,
          clearServerValue: true,
          clearServerRevision: true,
          needsRecalculation: true,
          message: msg,
        ),
      );
    }
    return GridLocateResult(
      found: false,
      reason: reason,
      snapshotChanged: snapshotChanged,
      exhausted: true,
      windowsScanned: walked,
      message: msg,
    );
  }
}
