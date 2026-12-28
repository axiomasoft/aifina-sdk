import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:aifina_flutter_grid/src/grid_models.dart';
import 'package:aifina_flutter_grid/src/grid_workbench.dart';
import 'package:aifina_flutter_grid/src/o16_dataset.dart';
import 'package:aifina_flutter_grid/src/windowed_grid_source.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

const Json _baseFilters = <String, Object?>{
  'bookCode': 'MGMT',
  'currency': 'RUB',
  'period': <String, Object?>{'start': '2026-01-01', 'end': '2026-12-31'},
  'accountId': 'acc_01J00000000000000000000016',
  'orgId': 'org-should-be-stripped',
};

String _rowCode(Json row) => AxWindowedGridSource.displayKeyOf(row) ?? '';
String _rowValue(Json row) =>
    ((row['cells'] as Json?)?['value'] as Json?)?['text'] as String? ?? '';

void _assertStrictWireRequest(Json req) {
  expect(req.containsKey('offset'), isFalse, reason: 'offset is forbidden');
  expect(req['limit'], equals(80));
  final filters = req['filters'] as Json;
  expect(
    filters.keys.toSet(),
    equals(<String>{'bookCode', 'currency', 'period', 'accountId'}),
    reason: 'GridFilters matches Rust deny_unknown_fields without orgId',
  );
  final period = filters['period'] as Json;
  expect(period.keys.toSet(), equals(<String>{'start', 'end'}));
}

void main() {
  test('O16 ascending and descending order across 10,000 rows with max 3 LRU windows', () async {
    final server = O16SimulatedServer();
    final source = AxWindowedGridSource(server.fetch);

    // Ascending: 00001..00081 = "1", 00082..09998 = "2", 09999..10000 = ""
    source.reset(
      _baseFilters,
      sort: const GridSortSpec(field: 'value', descending: false, nullsFirst: false),
    );
    final w0 = (await source.page(0))!;
    final w0Rows = w0['rows'] as List<Object?>;
    expect(w0Rows.length, 80);
    expect(_rowCode(w0Rows.first as Json), '00001');
    expect(_rowValue(w0Rows.first as Json), '1');
    expect(_rowCode(w0Rows[79] as Json), '00080');
    expect(_rowValue(w0Rows[79] as Json), '1');

    final w1 = (await source.page(1))!;
    final w1Rows = w1['rows'] as List<Object?>;
    expect(_rowCode(w1Rows.first as Json), '00081');
    expect(_rowValue(w1Rows.first as Json), '1');
    expect(_rowCode(w1Rows[1] as Json), '00082');
    expect(_rowValue(w1Rows[1] as Json), '2');

    // Seek to 8001 (window 100, row index 0) via cursors only.
    final w100 = (await source.seekToWindow(100))!;
    final w100Rows = w100['rows'] as List<Object?>;
    expect(_rowCode(w100Rows.first as Json), '08001');
    expect(_rowValue(w100Rows.first as Json), '2');

    // Seek to 9999 and 10000 (window 124, last two rows, empty values).
    final w124 = (await source.seekToWindow(124))!;
    final w124Rows = w124['rows'] as List<Object?>;
    expect(w124['cursor'], isNull);
    expect(_rowCode(w124Rows[78] as Json), '09999');
    expect(_rowValue(w124Rows[78] as Json), '');
    expect(_rowCode(w124Rows[79] as Json), '10000');
    expect(_rowValue(w124Rows[79] as Json), '');

    expect(source.maxResidentWindowsSeen, lessThanOrEqualTo(3));
    expect(source.residentWindows, lessThanOrEqualTo(3));

    // Descending (nulls last, tie-break by ulid ASC): first 00082, last 10000.
    source.reset(
      _baseFilters,
      sort: const GridSortSpec(field: 'value', descending: true, nullsFirst: false),
    );
    final descFirst = (await source.page(0))!;
    final descFirstRow = (descFirst['rows'] as List<Object?>).first as Json;
    expect(_rowCode(descFirstRow), '00082');
    expect(_rowValue(descFirstRow), '2');

    final descLast = (await source.seekToWindow(124))!;
    final descLastRows = descLast['rows'] as List<Object?>;
    expect(_rowCode(descLastRows[78] as Json), '09999');
    expect(_rowValue(descLastRows[78] as Json), '');
    expect(_rowCode(descLastRows[79] as Json), '10000');
    expect(_rowValue(descLastRows[79] as Json), '');
    expect(descLast['cursor'], isNull);

    expect(source.maxResidentWindowsSeen, lessThanOrEqualTo(3));
    for (final req in server.capturedRequests) {
      _assertStrictWireRequest(req);
    }
  });

  test('Z318 full protocol: stale prefetch discard, snapshot loss, conflict comparison, 00080 untouched', () async {
    final server = O16SimulatedServer();
    final source = AxWindowedGridSource(server.fetch);
    final row00080Id = O16SimulatedServer.rowIdForPosition(80);
    final row00081Id = O16SimulatedServer.rowIdForPosition(81);

    // 1. Open 00080 (window 0), record initial revision/cursor/epoch/watermark.
    source.reset(
      _baseFilters,
      sort: const GridSortSpec(field: 'value', descending: false, nullsFirst: false),
    );
    final initialWin0 = (await source.page(0))!;
    final initialEpoch = source.epoch;
    final initialWatermark = source.pinnedWatermark;
    final initialCursor = initialWin0['cursor'] as Json;
    final initialRow80 = (initialWin0['rows'] as List<Object?>)[79] as Json;
    expect(AxWindowedGridSource.displayKeyOf(initialRow80), '00080');
    expect(AxWindowedGridSource.rowRevisionOf(initialRow80, initialWatermark), 'rev-1');

    // Open window 1 (00081), start edit anchored by row key (outside window 0).
    final initialWin1 = (await source.page(1))!;
    final initialRow81 = (initialWin1['rows'] as List<Object?>).first as Json;
    expect(AxWindowedGridSource.displayKeyOf(initialRow81), '00081');
    final anchor81 = GridSavedEditor(
      rowId: row00081Id,
      displayKey: '00081',
      column: 'value',
      baseRevision: AxWindowedGridSource.rowRevisionOf(initialRow81, initialWatermark),
      baseValue: '1',
      draft: '1-draft-00081',
      dirty: true,
    );
    source.saveEditor(anchor81);

    // Start an in-flight prefetch on epoch 1, window 2, held by a gate.
    final prefetchGate = Completer<void>();
    final win1Cursor = initialWin1['cursor'] as Json;
    server.holdRequest('epoch:$initialEpoch:cursor:${win1Cursor['ulid']}', prefetchGate);
    final oldPrefetch = source.prefetch(2);

    // 2. Filter out 00081 (bookCode = VAL2), preserve editor draft.
    final filteredMap = Map<String, Object?>.of(_baseFilters)..['bookCode'] = 'VAL2';
    source.reset(
      filteredMap,
      preserveEditor: true,
      sort: const GridSortSpec(field: 'value', descending: false, nullsFirst: false),
    );
    final filteredWin0 = (await source.page(0))!;
    expect(_rowCode((filteredWin0['rows'] as List<Object?>).first as Json), '00082');
    final hiddenLocate = await source.locateRowByKey(row00081Id, filtered: true);
    expect(hiddenLocate.found, isFalse);
    expect(hiddenLocate.reason, GridRowAbsenceReason.hiddenByFilter);
    expect(source.savedEditor?.draft, '1-draft-00081');
    expect(source.savedEditor?.rowId, row00081Id);

    // 3. Switch to descending sort and navigate to 8001 (window 100).
    source.reset(
      filteredMap,
      preserveEditor: true,
      sort: const GridSortSpec(field: 'value', descending: true, nullsFirst: false),
    );
    final seekDescWin = (await source.seekToWindow(100))!;
    expect(seekDescWin['queryEpoch'], source.epoch);

    // Deliver the old prefetch from epoch 1 — MUST be discarded without altering cache!
    prefetchGate.complete();
    final prefetchOutcome = await oldPrefetch;
    expect(prefetchOutcome, isNull);
    expect(source.discardedPrefetches, greaterThanOrEqualTo(1));
    expect(source.residentWindows, lessThanOrEqualTo(3));

    // 4. Simulate snapshot loss (422 watermark mismatch) and server update to row 00081.
    server.rotateSnapshot(updateRow00081Value: '1-server-rev2');
    final staleLocate = await source.locateRowByKey(row00081Id);
    expect(staleLocate.found, isFalse);
    expect(staleLocate.reason, GridRowAbsenceReason.snapshotExpired);
    expect(source.savedEditor?.draft, '1-draft-00081');

    // 5. Clear filter on fresh snapshot, locate 00081 by key -> version conflict shown (both revisions).
    source.reset(
      _baseFilters,
      preserveEditor: true,
      sort: const GridSortSpec(field: 'value', descending: false, nullsFirst: false),
    );
    final recovered = await source.locateRowByKey(row00081Id);
    expect(recovered.found, isTrue);
    expect(recovered.windowIndex, 1);
    expect(recovered.versionChanged, isTrue);
    expect(recovered.snapshotChanged, isTrue);
    expect(source.savedEditor?.rowId, row00081Id);
    expect(source.savedEditor?.draft, '1-draft-00081');
    expect(source.savedEditor?.baseRevision, 'rev-1');
    expect(source.savedEditor?.serverRevision, 'rev-2');
    expect(source.savedEditor?.hasVersionConflict, isTrue);
    expect(source.savedEditor?.needsRecalculation, isTrue);
    expect(
      (source.savedEditor?.serverValue as Json?)?['text'],
      '1-server-rev2',
    );

    // 6. Verify neighbor 00080 is completely untouched.
    final freshWin0 = (await source.page(0))!;
    final freshRow80 = (freshWin0['rows'] as List<Object?>)[79] as Json;
    expect(AxWindowedGridSource.rowIdOf(freshRow80), row00080Id);
    expect(_rowCode(freshRow80), '00080');
    expect(_rowValue(freshRow80), '1');
    expect(AxWindowedGridSource.rowRevisionOf(freshRow80, source.pinnedWatermark), 'rev-1');

    // Verify 0 writes were executed on the server and LRU ceiling held throughout.
    expect(server.writeCount, 0);
    expect(source.maxResidentWindowsSeen, lessThanOrEqualTo(3));

    // Optional structured JSON proof output for proof/G24a/metrics.json.
    final metricsPath = Platform.environment['G24A_METRICS_PATH'];
    if (metricsPath != null && metricsPath.isNotEmpty) {
      final metrics = <String, Object?>{
        'scenario': 'Z318-O16',
        'totalRows': server.totalRows,
        'windowLimit': kGridWindowLimit,
        'maxResidentWindowsCap': kMaxResidentWindows,
        'maxResidentWindowsSeen': source.maxResidentWindowsSeen,
        'initialEpoch': initialEpoch,
        'initialWatermark': initialWatermark,
        'initialCursor': initialCursor,
        'finalEpoch': source.epoch,
        'finalWatermark': source.pinnedWatermark,
        'discardedPrefetches': source.discardedPrefetches,
        'totalRequestsSent': source.totalRequestsSent,
        'serverWriteCount': server.writeCount,
        'row00081Recovered': recovered.found,
        'row00081Draft': source.savedEditor?.draft,
        'row00081BaseRevision': source.savedEditor?.baseRevision,
        'row00081ServerRevision': source.savedEditor?.serverRevision,
        'row00081ServerValue': (source.savedEditor?.serverValue as Json?)?['text'],
        'row00080Value': _rowValue(freshRow80),
        'row00080Revision': AxWindowedGridSource.rowRevisionOf(freshRow80, source.pinnedWatermark),
        'strictFilterCheckPassed': true,
      };
      File(metricsPath)
        ..parent.createSync(recursive: true)
        ..writeAsStringSync(const JsonEncoder.withIndent('  ').convert(metrics));
    }
  });

  test('Negative: deleted row never substitutes neighbor, empty list works, strict filters reject orgId', () async {
    final server = O16SimulatedServer();
    // Server directly rejects wire requests with orgId or offset.
    await expectLater(
      server.fetch(<String, Object?>{
        'queryEpoch': 1,
        'filters': <String, Object?>{'bookCode': 'MGMT', 'orgId': 'org-x'},
        'cursor': null,
        'pinnedWatermark': null,
        'limit': 80,
      }),
      throwsA(isA<GridProblemException>()),
    );
    await expectLater(
      server.fetch(<String, Object?>{
        'queryEpoch': 1,
        'filters': const <String, Object?>{
          'bookCode': 'MGMT',
          'currency': 'RUB',
          'period': <String, Object?>{'start': '2026-01-01', 'end': '2026-12-31'},
          'accountId': 'acc_01J00000000000000000000016',
        },
        'offset': 80,
        'limit': 80,
      }),
      throwsA(isA<GridProblemException>()),
    );

    // Empty dataset works cleanly.
    const defaultSort = GridSortSpec(
      field: 'value',
      descending: false,
      nullsFirst: false,
    );
    final source = AxWindowedGridSource(server.fetch);
    final emptyFilters = Map<String, Object?>.of(_baseFilters)..['bookCode'] = 'EMPTY';
    source.reset(emptyFilters, sort: defaultSort);
    final emptyWin = (await source.page(0))!;
    expect((emptyWin['rows'] as List<Object?>), isEmpty);
    expect(emptyWin['cursor'], isNull);

    // Deleted row 00081 never binds or mutates neighbor 00080.
    source.reset(_baseFilters, sort: defaultSort);
    await source.page(0);
    await source.page(1);
    final row81Id = O16SimulatedServer.rowIdForPosition(81);
    source.saveEditor(
      GridSavedEditor(
        rowId: row81Id,
        displayKey: '00081',
        column: 'value',
        baseRevision: 'rev-1',
        baseValue: '1',
        draft: 'keep-me',
        dirty: true,
      ),
    );
    server.deleteRowOnNewSnapshot(81);
    source.reset(_baseFilters, preserveEditor: true, sort: defaultSort);
    final deletedLocate = await source.locateRowByKey(row81Id);
    expect(deletedLocate.found, isFalse);
    expect(deletedLocate.reason, GridRowAbsenceReason.deleted);
    expect(source.savedEditor?.rowId, row81Id);
    expect(source.savedEditor?.draft, 'keep-me');
    expect(source.selectedRowId, row81Id);
    expect(server.recordByPosition(80).value, '1');
    expect(server.recordByPosition(80).revision, 'rev-1');
  });

  Widget wrapApp(Widget child) => Directionality(
    textDirection: TextDirection.ltr,
    child: child,
  );

  testWidgets('Widget lifecycle: focus return, conflict banner, resize rebuild, 403/503, org switch, history back', (tester) async {
    final server = O16SimulatedServer();
    final controller = GridSessionController(server: server);
    addTearDown(controller.dispose);

    // 403 before entry: no rows leaked.
    server.denyWith403 = true;
    await controller.initialize();
    await tester.pumpWidget(
      wrapApp(GridWorkbench(controller: controller)),
    );
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey<String>('grid-error-banner')), findsOneWidget);
    expect(controller.visibleRows, isEmpty);

    // Recover and load window 0 -> verify row 00080 after scrolling lazy list.
    server.denyWith403 = false;
    await controller.initialize();
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.byKey(const ValueKey<String>('row-00080')),
      200,
      scrollable: find.byType(Scrollable),
    );
    expect(find.byKey(const ValueKey<String>('row-00080')), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey<String>('btn-win-1')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey<String>('row-00081')));
    await tester.pumpAndSettle();
    await tester.enterText(
      find.byKey(const ValueKey<String>('grid-editor-input')),
      '1-draft-00081',
    );
    await tester.pumpAndSettle();
    expect(controller.source.savedEditor?.draft, '1-draft-00081');

    // Simulate resize / subtree teardown and remount using the external controller.
    await tester.binding.setSurfaceSize(const Size(600, 500));
    await tester.pumpWidget(wrapApp(const SizedBox()));
    await tester.pumpAndSettle();
    await tester.binding.setSurfaceSize(const Size(1280, 800));
    await tester.pumpWidget(
      wrapApp(GridWorkbench(controller: controller)),
    );
    await tester.pumpAndSettle();
    expect(controller.source.savedEditor?.draft, '1-draft-00081');
    expect(find.byKey(const ValueKey<String>('grid-editor-panel')), findsOneWidget);

    // Filter out 00081, sort desc, jump to 8001, simulate 503 then recover with snapshot rotation.
    await tester.tap(find.byKey(const ValueKey<String>('btn-filter-val2')));
    await tester.pumpAndSettle();
    expect(find.textContaining('hiddenByFilter'), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey<String>('btn-sort-toggle')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey<String>('row-00082')), findsOneWidget);

    server.failWith503 = true;
    await tester.tap(find.byKey(const ValueKey<String>('btn-win-100')));
    await tester.pumpAndSettle();
    expect(find.textContaining('503 Unavailable'), findsOneWidget);
    expect(controller.source.savedEditor?.draft, '1-draft-00081');

    server.failWith503 = false;
    server.rotateSnapshot(updateRow00081Value: '1-server-rev2');
    await tester.tap(find.byKey(const ValueKey<String>('btn-return-draft')));
    await tester.pumpAndSettle();

    // Draft and focus returned to 00081 (value "1-server-rev2" in DESC sort => window 123),
    // conflict comparison visible.
    expect(find.byKey(const ValueKey<String>('grid-conflict-banner')), findsOneWidget);
    expect(controller.editorTextController.text, '1-draft-00081');
    expect(controller.editorFocusNode.hasFocus, isTrue);
    expect(controller.activeWindowIndex, 123);
    expect(controller.source.maxResidentWindowsSeen, lessThanOrEqualTo(3));

    // Switch back to ASC, check window 1 (00081) and window 0 (untouched 00080), then Back.
    await tester.tap(find.byKey(const ValueKey<String>('btn-sort-toggle')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey<String>('btn-win-1')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey<String>('btn-win-0')));
    await tester.pumpAndSettle();
    expect(controller.activeWindowIndex, 0);
    expect(controller.loading, isFalse);
    await tester.scrollUntilVisible(
      find.textContaining('00080  |  val=1  |  rev-1'),
      200,
      scrollable: find.byType(Scrollable).last,
    );
    expect(find.textContaining('00080  |  val=1  |  rev-1'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey<String>('btn-back')));
    await tester.pumpAndSettle();
    expect(controller.activeWindowIndex, 1);
    expect(controller.editorFocusNode.hasFocus, isTrue);

    // 403 after entry (loading uncached window 100) wipes visible data and saved draft.
    server.denyWith403 = true;
    await controller.loadWindow(100);
    await tester.pumpAndSettle();
    expect(controller.errorReason, GridRowAbsenceReason.unauthorized);
    expect(controller.visibleRows, isEmpty);
    expect(controller.source.savedEditor, isNull);

    // Org switch clears prior context completely.
    server.denyWith403 = false;
    await controller.switchOrg('org-beta');
    await tester.pumpAndSettle();
    expect(find.textContaining('org=org-beta'), findsOneWidget);
    expect(controller.source.savedEditor, isNull);
  });
}
