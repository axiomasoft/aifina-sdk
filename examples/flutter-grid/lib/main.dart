import 'dart:async';

import 'package:aifina_flutter_grid/src/grid_workbench.dart';
import 'package:aifina_flutter_grid/src/o16_dataset.dart';
import 'package:aifina_flutter_grid/src/paste_workbench.dart';
import 'package:aifina_flutter_grid/src/typed_paste.dart';
import 'package:flutter/widgets.dart';

void main() {
  runApp(const AifinaGridExampleApp());
}

class AifinaGridExampleApp extends StatefulWidget {
  const AifinaGridExampleApp({super.key});

  @override
  State<AifinaGridExampleApp> createState() => _AifinaGridExampleAppState();
}

class _AifinaGridExampleAppState extends State<AifinaGridExampleApp> {
  late final O16SimulatedServer _gridServer;
  late final GridSessionController _gridController;
  late final O11SimulatedPasteServer _pasteServer;
  late final PasteFormController _pasteController;
  bool _showPaste = false;

  @override
  void initState() {
    super.initState();
    _gridServer = O16SimulatedServer();
    _gridController = GridSessionController(server: _gridServer);
    unawaited(_gridController.initialize());
    _pasteServer = O11SimulatedPasteServer();
    _pasteController = PasteFormController(server: _pasteServer);
  }

  @override
  void dispose() {
    _gridController.dispose();
    _pasteController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return WidgetsApp(
      title: 'AiFina SDK Flutter Grid Example',
      color: const Color(0xFF102A43),
      textStyle: const TextStyle(color: Color(0xFF102A43), fontSize: 14),
      pageRouteBuilder: <T>(settings, builder) => PageRouteBuilder<T>(
        settings: settings,
        pageBuilder: (context, animation, secondaryAnimation) =>
            builder(context),
      ),
      home: Column(
        children: [
          ColoredBox(
            color: const Color(0xFF102A43),
            child: Padding(
              padding: const EdgeInsets.all(8),
              child: Row(
                children: [
                  GestureDetector(
                    onTap: () => setState(() => _showPaste = false),
                    child: const Text(
                      'G24a: O16 Grid',
                      style: TextStyle(color: Color(0xFFFFFFFF), fontSize: 14),
                    ),
                  ),
                  const SizedBox(width: 24),
                  GestureDetector(
                    onTap: () => setState(() => _showPaste = true),
                    child: const Text(
                      'G24b: O11 Paste',
                      style: TextStyle(color: Color(0xFFFFFFFF), fontSize: 14),
                    ),
                  ),
                ],
              ),
            ),
          ),
          Expanded(
            child: _showPaste
                ? PasteWorkbench(controller: _pasteController)
                : GridWorkbench(controller: _gridController),
          ),
        ],
      ),
    );
  }
}
