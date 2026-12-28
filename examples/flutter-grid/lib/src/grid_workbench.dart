import 'package:aifina_flutter_grid/src/grid_models.dart';
import 'package:aifina_flutter_grid/src/o16_dataset.dart';
import 'package:aifina_flutter_grid/src/windowed_grid_source.dart';
import 'package:flutter/widgets.dart';

/// External controller holding grid state, editor draft, and focus anchor
/// OUTSIDE destroyable widget subtrees so layout resize or panel teardown
/// never drops pending edits or draft text.
class GridSessionController extends ChangeNotifier {
  GridSessionController({
    required this.server,
    this.orgId = 'org-alpha',
  }) : source = AxWindowedGridSource(server.fetch);

  final O16SimulatedServer server;
  final AxWindowedGridSource source;
  String orgId;

  bool filterValueTwo = false;
  bool sortDescending = false;
  bool loading = false;
  int activeWindowIndex = 0;
  List<Json> visibleRows = <Json>[];
  String? errorMessage;
  GridRowAbsenceReason errorReason = GridRowAbsenceReason.none;
  final FocusNode editorFocusNode = FocusNode(debugLabel: 'o16-row-editor');
  final TextEditingController editorTextController = TextEditingController();

  Json _activeFilters() => <String, Object?>{
    'bookCode': filterValueTwo ? 'VAL2' : 'MGMT',
    'currency': 'RUB',
    'period': const <String, Object?>{
      'start': '2026-01-01',
      'end': '2026-12-31',
    },
    'accountId': 'acc_01J00000000000000000000016',
    // Stripped by wireGridFilters before sending to server:
    'orgId': orgId,
  };

  GridSortSpec get _activeSort => GridSortSpec(
    field: 'value',
    descending: sortDescending,
    nullsFirst: false,
  );

  Future<void> initialize() async {
    source.reset(_activeFilters(), preserveEditor: false, sort: _activeSort);
    await loadWindow(0);
  }

  Future<void> loadWindow(int windowIndex) async {
    loading = true;
    errorMessage = null;
    errorReason = GridRowAbsenceReason.none;
    notifyListeners();
    try {
      final win = await source.seekToWindow(windowIndex);
      if (win != null) {
        activeWindowIndex = windowIndex;
        visibleRows = List<Json>.from(win['rows'] as List<Object?>);
      }
    } catch (error) {
      _captureError(error);
    } finally {
      loading = false;
      notifyListeners();
    }
  }

  Future<void> beginEditRow(String rowId) async {
    final row = source.findCachedRow(rowId);
    if (row == null) return;
    final code = AxWindowedGridSource.displayKeyOf(row) ?? rowId;
    final valueText =
        ((row['cells'] as Json?)?['value'] as Json?)?['text'] as String? ?? '';
    final rev = AxWindowedGridSource.rowRevisionOf(row, source.pinnedWatermark);
    source.saveEditor(
      GridSavedEditor(
        rowId: rowId,
        displayKey: code,
        column: 'value',
        baseRevision: rev,
        baseValue: valueText,
        draft: valueText,
        dirty: false,
      ),
    );
    editorTextController.text = valueText;
    editorFocusNode.requestFocus();
    notifyListeners();
  }

  void updateDraft(String text) {
    final editor = source.savedEditor;
    if (editor == null) return;
    source.saveEditor(editor.copyWith(draft: text, dirty: true));
    if (editorTextController.text != text) {
      editorTextController.value = TextEditingValue(
        text: text,
        selection: TextSelection.collapsed(offset: text.length),
      );
    }
    notifyListeners();
  }

  Future<void> applyFilter({required bool onlyValueTwo}) async {
    filterValueTwo = onlyValueTwo;
    source.reset(_activeFilters(), preserveEditor: true, sort: _activeSort);
    await loadWindow(0);
    final editor = source.savedEditor;
    if (editor != null && onlyValueTwo) {
      await source.locateRowByKey(editor.rowId, filtered: true);
    }
    notifyListeners();
  }

  Future<void> toggleSortDescending(bool descending) async {
    sortDescending = descending;
    source.reset(_activeFilters(), preserveEditor: true, sort: _activeSort);
    await loadWindow(0);
  }

  /// Clears filter, refreshes snapshot, locates the saved row by key, and restores focus/draft.
  Future<GridLocateResult?> clearFilterAndReturnToDraft() async {
    filterValueTwo = false;
    source.reset(_activeFilters(), preserveEditor: true, sort: _activeSort);
    await loadWindow(0);
    final editor = source.savedEditor;
    if (editor == null) return null;
    try {
      final result = await source.locateRowByKey(editor.rowId);
      if (result.found && result.windowIndex != null) {
        final win = await source.page(result.windowIndex!);
        if (win != null) {
          activeWindowIndex = result.windowIndex!;
          visibleRows = List<Json>.from(win['rows'] as List<Object?>);
        }
        editorTextController.text = source.savedEditor?.draft ?? editor.draft;
        editorFocusNode.requestFocus();
      }
      notifyListeners();
      return result;
    } catch (error) {
      _captureError(error);
      notifyListeners();
      return null;
    }
  }

  Future<void> goBackInHistory() async {
    if (source.navigationHistory.length < 2) return;
    source.navigationHistory.removeLast();
    final previous = source.navigationHistory.last;
    await loadWindow(previous);
    final editor = source.savedEditor;
    if (editor != null && source.findCachedRow(editor.rowId) != null) {
      editorTextController.text = editor.draft;
      editorFocusNode.requestFocus();
      notifyListeners();
    }
  }

  /// Switches organization context and strictly wipes cached data, draft, and errors.
  Future<void> switchOrg(String nextOrgId) async {
    orgId = nextOrgId;
    filterValueTwo = false;
    sortDescending = false;
    visibleRows = <Json>[];
    errorMessage = null;
    errorReason = GridRowAbsenceReason.none;
    editorTextController.clear();
    source.clearContext();
    source.reset(_activeFilters(), preserveEditor: false, sort: _activeSort);
    await loadWindow(0);
  }

  void _captureError(Object error) {
    if (isUnauthorizedError(error)) {
      visibleRows = <Json>[];
      source.clearContext();
      editorTextController.clear();
      errorReason = GridRowAbsenceReason.unauthorized;
      errorMessage = '403 Forbidden: доступ к списку отклонён.';
    } else if (isServiceUnavailableError(error)) {
      errorReason = GridRowAbsenceReason.unavailable;
      errorMessage =
          '503 Unavailable: сервис временно недоступен. Черновик сохранён.';
    } else if (isGridSnapshotExpiredError(error)) {
      errorReason = GridRowAbsenceReason.snapshotExpired;
      errorMessage = 'Снимок устарел (422). Обновите снимок для продолжения.';
    } else {
      errorReason = GridRowAbsenceReason.none;
      errorMessage = error.toString();
    }
  }

  @override
  void dispose() {
    editorFocusNode.dispose();
    editorTextController.dispose();
    super.dispose();
  }
}

class _ActionButton extends StatelessWidget {
  const _ActionButton({
    required this.label,
    required this.onTap,
    super.key,
  });

  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      onTap: onTap,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
        decoration: BoxDecoration(
          color: const Color(0xFFE8EEF5),
          border: Border.all(color: const Color(0xFF8CA0B3)),
          borderRadius: BorderRadius.circular(4),
        ),
        child: Text(
          label,
          style: const TextStyle(color: Color(0xFF102A43), fontSize: 13),
        ),
      ),
    );
  }
}

/// Interactive Flutter widget for the O16 10,000-row windowed grid.
class GridWorkbench extends StatefulWidget {
  const GridWorkbench({required this.controller, super.key});

  final GridSessionController controller;

  @override
  State<GridWorkbench> createState() => _GridWorkbenchState();
}

class _GridWorkbenchState extends State<GridWorkbench> {
  GridSessionController get _c => widget.controller;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: _c,
      builder: (context, _) {
        final editor = _c.source.savedEditor;
        return ColoredBox(
          color: const Color(0xFFFFFFFF),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.all(8),
                child: Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    Text(
                      'org=${_c.orgId} epoch=${_c.source.epoch} '
                      'wm=${_c.source.pinnedWatermark ?? '-'} '
                      'win=${_c.activeWindowIndex} '
                      'lru=${_c.source.residentWindows}/$kMaxResidentWindows',
                      key: const ValueKey<String>('grid-status-bar'),
                      style: const TextStyle(
                        color: Color(0xFF102A43),
                        fontSize: 13,
                      ),
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-win-0'),
                      onTap: () => _c.loadWindow(0),
                      label: '00080 (win 0)',
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-win-1'),
                      onTap: () => _c.loadWindow(1),
                      label: '00081 (win 1)',
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-win-100'),
                      onTap: () => _c.loadWindow(100),
                      label: '8001 (win 100)',
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-win-124'),
                      onTap: () => _c.loadWindow(124),
                      label: '9999/10000',
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-filter-val2'),
                      onTap: () =>
                          _c.applyFilter(onlyValueTwo: !_c.filterValueTwo),
                      label: _c.filterValueTwo
                          ? 'Снять фильтр'
                          : 'Фильтр value=2',
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-sort-toggle'),
                      onTap: () => _c.toggleSortDescending(!_c.sortDescending),
                      label: _c.sortDescending ? 'Сорт: ASC' : 'Сорт: DESC',
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-return-draft'),
                      onTap: () => _c.clearFilterAndReturnToDraft(),
                      label: 'К черновику',
                    ),
                    _ActionButton(
                      key: const ValueKey<String>('btn-back'),
                      onTap: () => _c.goBackInHistory(),
                      label: 'Назад',
                    ),
                  ],
                ),
              ),
              if (_c.errorMessage != null)
                Container(
                  key: const ValueKey<String>('grid-error-banner'),
                  color: const Color(0xFFFFEBEE),
                  padding: const EdgeInsets.all(8),
                  child: Text(
                    _c.errorMessage!,
                    style: const TextStyle(color: Color(0xFFB71C1C)),
                  ),
                ),
              if (editor != null)
                Container(
                  key: const ValueKey<String>('grid-editor-panel'),
                  color: const Color(0xFFFFF8E1),
                  padding: const EdgeInsets.all(8),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Черновик ${editor.displayKey} (${editor.rowId}) '
                        'base=${editor.baseRevision ?? '-'} '
                        'reason=${editor.reason.name}',
                        key: const ValueKey<String>('grid-editor-header'),
                        style: const TextStyle(color: Color(0xFF4A3600)),
                      ),
                      if (editor.hasVersionConflict)
                        Text(
                          'Сравнение: черновик="${editor.draft}" '
                          'vs сервер(${editor.serverRevision})="${editor.serverValue}"',
                          key: const ValueKey<String>('grid-conflict-banner'),
                          style: const TextStyle(color: Color(0xFF7A2E0E)),
                        ),
                      if (editor.message.isNotEmpty)
                        Text(
                          editor.message,
                          key: const ValueKey<String>('grid-editor-message'),
                          style: const TextStyle(color: Color(0xFF4A3600)),
                        ),
                      Container(
                        margin: const EdgeInsets.only(top: 6),
                        padding: const EdgeInsets.all(6),
                        decoration: BoxDecoration(
                          color: const Color(0xFFFFFFFF),
                          border: Border.all(color: const Color(0xFF8CA0B3)),
                        ),
                        child: EditableText(
                          key: const ValueKey<String>('grid-editor-input'),
                          focusNode: _c.editorFocusNode,
                          controller: _c.editorTextController,
                          style: const TextStyle(
                            color: Color(0xFF102A43),
                            fontSize: 14,
                          ),
                          cursorColor: const Color(0xFF102A43),
                          backgroundCursorColor: const Color(0xFFCCCCCC),
                          onChanged: _c.updateDraft,
                        ),
                      ),
                    ],
                  ),
                ),
              Expanded(
                child: _c.loading
                    ? const Center(
                        child: Text(
                          'Загрузка...',
                          style: TextStyle(color: Color(0xFF102A43)),
                        ),
                      )
                    : ListView.builder(
                        key: ValueKey<String>(
                          'grid-rows-list-${_c.source.epoch}-${_c.activeWindowIndex}',
                        ),
                        itemCount: _c.visibleRows.length,
                        itemExtent: 32,
                        itemBuilder: (context, index) {
                          final row = _c.visibleRows[index];
                          final rowId = AxWindowedGridSource.rowIdOf(row) ?? '';
                          final code =
                              AxWindowedGridSource.displayKeyOf(row) ?? '';
                          final cells =
                              row['cells'] as Json? ?? const <String, Object?>{};
                          final value =
                              (cells['value'] as Json?)?['text'] as String? ??
                              '';
                          final rev = row['revision'] as String? ?? '-';
                          final selected = _c.source.selectedRowId == rowId;
                          return GestureDetector(
                            key: ValueKey<String>('row-$code'),
                            onTap: () => _c.beginEditRow(rowId),
                            child: Container(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 10,
                                vertical: 6,
                              ),
                              color: selected
                                  ? const Color(0xFFD9E8F5)
                                  : const Color(0xFFFFFFFF),
                              child: Text(
                                '$code  |  val=${value.isEmpty ? "<empty>" : value}  |  $rev',
                                style: const TextStyle(
                                  color: Color(0xFF102A43),
                                  fontSize: 13,
                                ),
                              ),
                            ),
                          );
                        },
                      ),
              ),
            ],
          ),
        );
      },
    );
  }
}
