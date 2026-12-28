import 'dart:convert';
import 'dart:io';

import 'package:aifina_flutter_grid/src/grid_models.dart';
import 'package:aifina_flutter_grid/src/paste_workbench.dart';
import 'package:aifina_flutter_grid/src/typed_paste.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('Z319 full protocol: legacy block, 422 on row 147, new key + drop + replay => 200 rows, 20000,00 RUB once', () async {
    final server = O11SimulatedPasteServer();
    final controller = PasteFormController(server: server);
    addTearDown(controller.dispose);

    final badTsv = buildO11Tsv(rowCount: 200, row147Qty: '12,x');
    controller.stageTsv(badTsv);

    // 1. Legacy profile blocks 200 rows with 0 server requests (no 80+80+40 chunking).
    controller.setCapability(PasteCapability.legacy);
    await controller.submitPaste();
    expect(controller.status, PasteOutcomeStatus.legacyLimitBlocked);
    expect(controller.statusMessage, contains('80'));
    expect(server.capturedRequests, isEmpty);
    expect(server.revisionOf(O11SimulatedPasteServer.docAId), 0);
    expect(server.commitCountOf(O11SimulatedPasteServer.docAId), 0);

    // 2. Extended profile rejects row 147 ("12,x") atomically: appliedRows=0, rev=0, rawTsv preserved.
    controller.setCapability(PasteCapability.extended);
    await controller.submitPaste();
    final op1 = controller.attemptedOpIds.single;
    expect(controller.status, PasteOutcomeStatus.validationRejected);
    expect(controller.lastRejection?.rowIndex, 147);
    expect(controller.lastRejection?.columnIndex, 1);
    expect(controller.lastRejection?.column, 'qty');
    expect(controller.lastRejection?.rawCell, '12,x');
    expect(controller.lastRejection?.appliedRows, 0);
    expect(controller.lastRejection?.revision, 0);
    expect(controller.lastRejection?.rawTsv, badTsv);
    expect(controller.rawTsvBuffer, badTsv);
    expect(server.revisionOf(O11SimulatedPasteServer.docAId), 0);
    expect(server.committedRowCountOf(O11SimulatedPasteServer.docAId), 0);

    // 3. Fix row 147 -> "1" and submit with a NEW clientOpId; drop response after server commit.
    controller.applyCellCorrection('1');
    server.dropNextResponseAfterCommit = true;
    await controller.submitPaste();
    final op2 = controller.attemptedOpIds.last;
    expect(op2, isNot(equals(op1)));
    expect(controller.status, PasteOutcomeStatus.unknownOutcome);
    expect(controller.pendingClientOpId, op2);
    expect(server.commitCountOf(O11SimulatedPasteServer.docAId), 1);
    expect(server.revisionOf(O11SimulatedPasteServer.docAId), 1);

    // 4. Replay with the SAME op2 returns cached receipt (replayed=true), commitCount stays 1.
    await controller.submitPaste(reusePendingOp: true);
    expect(controller.attemptedOpIds.last, op2);
    expect(controller.status, PasteOutcomeStatus.applied);
    expect(controller.lastReplayed, isTrue);
    expect(controller.appliedRows, 200);
    expect(controller.knownRevision, 1);
    expect(controller.committedTotal.minor, BigInt.from(2000000));
    expect(controller.committedTotal.currency, 'RUB');
    expect(controller.committedTotal.formatRub(), '20000,00 ₽');
    expect(controller.pendingClientOpId, isNull);

    // Independent read confirms exact state and single commit.
    final instance = server.readInstance(O11SimulatedPasteServer.docAId, 'tab-o11');
    expect(instance['revision'], 1);
    expect(instance['appliedRows'], 200);
    expect(instance['commitCount'], 1);
    expect((instance['total'] as Json)['minor'], '2000000');
    expect((instance['total'] as Json)['currency'], 'RUB');

    final metricsPath = Platform.environment['G24B_METRICS_PATH'];
    if (metricsPath != null && metricsPath.isNotEmpty) {
      final metrics = <String, Object?>{
        'scenario': 'Z319-O11',
        'rowCount': 200,
        'legacyMaxRows': kLegacyMaxPasteRows,
        'legacyBlockedRequests': 0,
        'rejectedOpId': op1,
        'rejectedRowIndex': 147,
        'rejectedColumn': 'qty',
        'rejectedRawCell': '12,x',
        'rejectedAppliedRows': 0,
        'rejectedRevision': 0,
        'commitOpId': op2,
        'replayUsedSameOpId': true,
        'replayed': controller.lastReplayed,
        'serverCommitCount': server.commitCountOf(O11SimulatedPasteServer.docAId),
        'finalAppliedRows': instance['appliedRows'],
        'finalRevision': instance['revision'],
        'totalMinor': (instance['total'] as Json)['minor'],
        'totalCurrency': (instance['total'] as Json)['currency'],
        'totalFormatted': controller.committedTotal.formatRub(),
      };
      File(metricsPath)
        ..parent.createSync(recursive: true)
        ..writeAsStringSync(const JsonEncoder.withIndent('  ').convert(metrics));
    }
  });

  test('Negative O12 cases: 409 conflict, foreign row key, duplicate row, ragged row, closed column, >1MiB', () async {
    final server = O11SimulatedPasteServer();
    final rowsA = server.docRows[O11SimulatedPasteServer.docAId]!;
    final goodTsv = buildO11Tsv(rowCount: 200, row147Qty: '1');

    // Commit valid 200-row paste on doc A.
    final ok = await server.postFormPreview(<String, Object?>{
      'kind': 'PasteTsvRange',
      'documentId': O11SimulatedPasteServer.docAId,
      'instanceId': 'tab-a',
      'schemaId': 'docs.goods_receipt',
      'clientOpId': 'cmd_00000000000000000000000010',
      'currency': 'RUB',
      'expectedRevision': 0,
      'capability': 'extended',
      'rows': rowsA,
      'columns': const <String>['qty', 'price'],
      'tsv': goodTsv,
    });
    expect(ok['revision'], 1);

    // 409 idempotency_conflict: same clientOpId, different payload.
    await expectLater(
      server.postFormPreview(<String, Object?>{
        'kind': 'PasteTsvRange',
        'documentId': O11SimulatedPasteServer.docAId,
        'instanceId': 'tab-a',
        'schemaId': 'docs.goods_receipt',
        'clientOpId': 'cmd_00000000000000000000000010',
        'currency': 'RUB',
        'expectedRevision': 0,
        'capability': 'extended',
        'rows': rowsA,
        'columns': const <String>['qty', 'price'],
        'tsv': buildO11Tsv(rowCount: 200, row147Qty: '2'),
      }),
      throwsA(
        isA<GridProblemException>()
            .having((e) => e.problem.status, 'status', 409)
            .having((e) => e.problem.code, 'code', 'aifina.studio.idempotency_conflict'),
      ),
    );

    // 422 foreign_row_key: doc A row keys submitted to doc B.
    await expectLater(
      server.postFormPreview(<String, Object?>{
        'kind': 'PasteTsvRange',
        'documentId': O11SimulatedPasteServer.docBId,
        'instanceId': 'tab-b',
        'schemaId': 'docs.goods_receipt',
        'clientOpId': 'cmd_00000000000000000000000011',
        'currency': 'RUB',
        'expectedRevision': 0,
        'capability': 'extended',
        'rows': rowsA,
        'columns': const <String>['qty', 'price'],
        'tsv': goodTsv,
      }),
      throwsA(
        isA<GridProblemException>()
            .having((e) => e.problem.status, 'status', 422)
            .having((e) => e.problem.code, 'code', 'aifina.studio.foreign_row_key'),
      ),
    );

    // Duplicate row key rejected.
    final rowsB = server.docRows[O11SimulatedPasteServer.docBId]!;
    await expectLater(
      server.postFormPreview(<String, Object?>{
        'kind': 'PasteTsvRange',
        'documentId': O11SimulatedPasteServer.docBId,
        'instanceId': 'tab-b',
        'schemaId': 'docs.goods_receipt',
        'clientOpId': 'cmd_00000000000000000000000012',
        'currency': 'RUB',
        'expectedRevision': 0,
        'capability': 'extended',
        'rows': <String>[rowsB[0], rowsB[0]],
        'columns': const <String>['qty', 'price'],
        'tsv': '1\t100,00\n1\t100,00',
      }),
      throwsA(isA<PasteRejectionException>()),
    );

    // Ragged row rejected.
    await expectLater(
      server.postFormPreview(<String, Object?>{
        'kind': 'PasteTsvRange',
        'documentId': O11SimulatedPasteServer.docBId,
        'instanceId': 'tab-b',
        'schemaId': 'docs.goods_receipt',
        'clientOpId': 'cmd_00000000000000000000000013',
        'currency': 'RUB',
        'expectedRevision': 0,
        'capability': 'extended',
        'rows': <String>[rowsB[0]],
        'columns': const <String>['qty', 'price'],
        'tsv': '1',
      }),
      throwsA(isA<PasteRejectionException>()),
    );

    // Closed/disallowed column rejected.
    await expectLater(
      server.postFormPreview(<String, Object?>{
        'kind': 'PasteTsvRange',
        'documentId': O11SimulatedPasteServer.docBId,
        'instanceId': 'tab-b',
        'schemaId': 'docs.goods_receipt',
        'clientOpId': 'cmd_00000000000000000000000014',
        'currency': 'RUB',
        'expectedRevision': 0,
        'capability': 'extended',
        'rows': <String>[rowsB[0]],
        'columns': const <String>['qty', 'internalTotal'],
        'tsv': '1\t100,00',
      }),
      throwsA(isA<PasteRejectionException>()),
    );

    // Oversized TSV (> 1 MiB) rejected.
    await expectLater(
      server.postFormPreview(<String, Object?>{
        'kind': 'PasteTsvRange',
        'documentId': O11SimulatedPasteServer.docBId,
        'instanceId': 'tab-b',
        'schemaId': 'docs.goods_receipt',
        'clientOpId': 'cmd_00000000000000000000000015',
        'currency': 'RUB',
        'expectedRevision': 0,
        'capability': 'extended',
        'rows': <String>[rowsB[0]],
        'columns': const <String>['qty', 'price'],
        'tsv': '1\t${'1' * (kMaxPasteBytes + 1)}',
      }),
      throwsA(isA<PasteRejectionException>()),
    );

    // Verify doc B remained completely clean.
    expect(server.revisionOf(O11SimulatedPasteServer.docBId), 0);
    expect(server.commitCountOf(O11SimulatedPasteServer.docBId), 0);
  });

  testWidgets('Widget lifecycle: jump to row 147, resize preserves unknownOutcome, replay, 403/503, org switch', (tester) async {
    Widget wrap(Widget child) => Directionality(
      textDirection: TextDirection.ltr,
      child: child,
    );

    final server = O11SimulatedPasteServer();
    final controller = PasteFormController(server: server);
    addTearDown(controller.dispose);
    controller.stageTsv(buildO11Tsv(rowCount: 200, row147Qty: '12,x'));

    await tester.pumpWidget(wrap(PasteWorkbench(controller: controller)));
    await tester.pumpAndSettle();

    // 403 before submit clears buffer and blocks mutation.
    server.denyWith403 = true;
    await tester.tap(find.byKey(const ValueKey<String>('btn-submit-paste')));
    await tester.pumpAndSettle();
    expect(controller.status, PasteOutcomeStatus.forbidden);
    expect(controller.rawTsvBuffer, isEmpty);

    // Re-stage bad TSV, submit, verify rejection panel and jump-to-cell focus.
    server.denyWith403 = false;
    controller.stageTsv(buildO11Tsv(rowCount: 200, row147Qty: '12,x'));
    await tester.tap(find.byKey(const ValueKey<String>('btn-submit-paste')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey<String>('paste-rejection-panel')), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey<String>('btn-jump-rejected-cell')));
    await tester.pumpAndSettle();
    expect(controller.cellFixFocusNode.hasFocus, isTrue);

    await tester.enterText(
      find.byKey(const ValueKey<String>('paste-cell-fix-input')),
      '1',
    );
    await tester.pumpAndSettle();

    // 503 preserves corrected buffer cleanly.
    server.failWith503 = true;
    await tester.tap(find.byKey(const ValueKey<String>('btn-submit-paste')));
    await tester.pumpAndSettle();
    expect(controller.status, PasteOutcomeStatus.unavailable);
    expect(find.textContaining('503 Unavailable'), findsOneWidget);

    // Drop response after server commit -> unknownOutcome.
    server.failWith503 = false;
    server.dropNextResponseAfterCommit = true;
    await tester.tap(find.byKey(const ValueKey<String>('btn-submit-paste')));
    await tester.pumpAndSettle();
    expect(controller.status, PasteOutcomeStatus.unknownOutcome);
    expect(find.byKey(const ValueKey<String>('btn-replay-pending')), findsOneWidget);
    final pendingOp = controller.pendingClientOpId;

    // Tear down & resize widget subtree: unknownOutcome and pendingClientOpId survive!
    await tester.binding.setSurfaceSize(const Size(500, 400));
    await tester.pumpWidget(wrap(const SizedBox()));
    await tester.pumpAndSettle();
    await tester.binding.setSurfaceSize(const Size(1280, 800));
    await tester.pumpWidget(wrap(PasteWorkbench(controller: controller)));
    await tester.pumpAndSettle();
    expect(controller.status, PasteOutcomeStatus.unknownOutcome);
    expect(controller.pendingClientOpId, pendingOp);
    expect(find.byKey(const ValueKey<String>('btn-replay-pending')), findsOneWidget);

    // Tap replay -> applied with 200 rows, 20000,00 RUB, single commit!
    await tester.tap(find.byKey(const ValueKey<String>('btn-replay-pending')));
    await tester.pumpAndSettle();
    expect(controller.status, PasteOutcomeStatus.applied);
    expect(find.textContaining('20000,00 ₽'), findsWidgets);
    expect(server.commitCountOf(O11SimulatedPasteServer.docAId), 1);

    // Switch org clears all state.
    controller.switchOrg('org-beta');
    await tester.pumpAndSettle();
    expect(find.textContaining('org=org-beta'), findsOneWidget);
    expect(controller.appliedRows, 0);
    expect(controller.rawTsvBuffer, isEmpty);
  });
}
