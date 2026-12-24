import 'package:flutter/widgets.dart';

import 'tokens.dart';

/// A line to type in, without a box of its own. It looks as the text around
/// it.
class Field extends StatefulWidget {
  const Field({
    super.key,
    required this.label,
    required this.text,
    required this.focus,
    this.first = false,
    this.onDone,
  });

  /// What a screen reader calls it.
  final String label;
  final TextEditingController text;
  final FocusNode focus;

  /// Whether it has the focus from the start.
  final bool first;

  /// Told when Enter is pressed. What is typed can go on.
  final VoidCallback? onDone;

  @override
  State<Field> createState() => _FieldState();
}

class _FieldState extends State<Field>
    implements TextSelectionGestureDetectorBuilderDelegate {
  @override
  final editableTextKey = GlobalKey<EditableTextState>();
  @override
  bool get forcePressEnabled => false;
  @override
  bool get selectionEnabled => true;

  late final _gestures = TextSelectionGestureDetectorBuilder(delegate: this);

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Semantics(
      label: widget.label,
      child: _gestures.buildGestureDetector(
        behavior: HitTestBehavior.translucent,
        child: EditableText(
          key: editableTextKey,
          controller: widget.text,
          focusNode: widget.focus,
          autofocus: widget.first,
          style: DefaultTextStyle.of(context).style,
          cursorColor: palette.accent,
          backgroundCursorColor: palette.fg3,
          selectionColor: palette.accentBg.withValues(alpha: 0.4),
          rendererIgnoresPointer: true,
          autocorrect: false,
          enableSuggestions: false,
          onEditingComplete: () => widget.onDone?.call(),
        ),
      ),
    );
  }
}
