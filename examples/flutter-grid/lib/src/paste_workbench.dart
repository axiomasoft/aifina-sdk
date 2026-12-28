import 'package:aifina_flutter_grid/src/typed_paste.dart';
import 'package:flutter/widgets.dart';

class _PasteButton extends StatelessWidget {
  const _PasteButton({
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

/// Interactive Flutter widget for the O11 200-row atomic typed paste form (G24b / Z319).
class PasteWorkbench extends StatefulWidget {
  const PasteWorkbench({required this.controller, super.key});

  final PasteFormController controller;

  @override
  State<PasteWorkbench> createState() => _PasteWorkbenchState();
}

class _PasteWorkbenchState extends State<PasteWorkbench> {
  PasteFormController get _c => widget.controller;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: _c,
      builder: (context, _) {
        final rej = _c.lastRejection;
        return ColoredBox(
          color: const Color(0xFFFFFFFF),
          child: Padding(
            padding: const EdgeInsets.all(12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(
                  'org=${_c.orgId} cap=${_c.capability.name} '
                  'status=${_c.status.name} rev=${_c.knownRevision} '
                  'applied=${_c.appliedRows} total=${_c.committedTotal.formatRub()}',
                  key: const ValueKey<String>('paste-status-bar'),
                  style: const TextStyle(color: Color(0xFF102A43), fontSize: 13),
                ),
                const SizedBox(height: 8),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    _PasteButton(
                      key: const ValueKey<String>('btn-toggle-cap'),
                      label: _c.capability == PasteCapability.legacy
                          ? 'Профиль: legacy (80)'
                          : 'Профиль: extended (1000)',
                      onTap: () => _c.setCapability(
                        _c.capability == PasteCapability.legacy
                            ? PasteCapability.extended
                            : PasteCapability.legacy,
                      ),
                    ),
                    _PasteButton(
                      key: const ValueKey<String>('btn-submit-paste'),
                      label: 'Вставить диапазон',
                      onTap: () => _c.submitPaste(),
                    ),
                    if (_c.status == PasteOutcomeStatus.unknownOutcome)
                      _PasteButton(
                        key: const ValueKey<String>('btn-replay-pending'),
                        label: 'Повторить попытку (${_c.pendingClientOpId})',
                        onTap: () => _c.submitPaste(reusePendingOp: true),
                      ),
                  ],
                ),
                if (_c.statusMessage.isNotEmpty)
                  Container(
                    key: const ValueKey<String>('paste-message-banner'),
                    margin: const EdgeInsets.only(top: 10),
                    padding: const EdgeInsets.all(8),
                    color: _c.status == PasteOutcomeStatus.applied
                        ? const Color(0xFFE8F5E9)
                        : const Color(0xFFFFEBEE),
                    child: Text(
                      _c.statusMessage,
                      style: const TextStyle(color: Color(0xFF102A43)),
                    ),
                  ),
                if (rej != null)
                  Container(
                    key: const ValueKey<String>('paste-rejection-panel'),
                    margin: const EdgeInsets.only(top: 10),
                    padding: const EdgeInsets.all(8),
                    color: const Color(0xFFFFF8E1),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        _PasteButton(
                          key: const ValueKey<String>('btn-jump-rejected-cell'),
                          label:
                              'Перейти к строке ${rej.rowIndex}, колонке ${rej.column}',
                          onTap: _c.focusRejectedCell,
                        ),
                        const SizedBox(height: 6),
                        Container(
                          padding: const EdgeInsets.all(6),
                          decoration: BoxDecoration(
                            color: const Color(0xFFFFFFFF),
                            border: Border.all(color: const Color(0xFF8CA0B3)),
                          ),
                          child: EditableText(
                            key: const ValueKey<String>('paste-cell-fix-input'),
                            focusNode: _c.cellFixFocusNode,
                            controller: _c.cellFixController,
                            style: const TextStyle(
                              color: Color(0xFF102A43),
                              fontSize: 14,
                            ),
                            cursorColor: const Color(0xFF102A43),
                            backgroundCursorColor: const Color(0xFFCCCCCC),
                            onChanged: _c.applyCellCorrection,
                          ),
                        ),
                      ],
                    ),
                  ),
              ],
            ),
          ),
        );
      },
    );
  }
}
