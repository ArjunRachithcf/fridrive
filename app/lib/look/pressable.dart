import 'package:flutter/widgets.dart';

import 'tokens.dart';

/// Something to press, by pointer or, once focused, by Enter or Space. It
/// shows its focus as the design does, and gives a little when pressed.
class Pressable extends StatefulWidget {
  const Pressable({
    super.key,
    required this.label,
    required this.onPress,
    required this.child,
    this.selected,
  });

  /// What a screen reader says in place of what [child] shows.
  final String label;
  final VoidCallback onPress;
  final bool? selected;
  final Widget child;

  @override
  State<Pressable> createState() => _PressableState();
}

class _PressableState extends State<Pressable> {
  var _focused = false;
  var _pressed = false;

  void _press(bool pressed) => setState(() => _pressed = pressed);

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: widget.label,
    selected: widget.selected,
    onTap: widget.onPress,
    excludeSemantics: true,
    child: FocusableActionDetector(
      mouseCursor: SystemMouseCursors.click,
      onShowFocusHighlight: (shown) => setState(() => _focused = shown),
      actions: {
        ActivateIntent: CallbackAction<ActivateIntent>(
          onInvoke: (_) => widget.onPress(),
        ),
      },
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onPress,
        onTapDown: (_) => _press(true),
        onTapUp: (_) => _press(false),
        onTapCancel: () => _press(false),
        child: AnimatedScale(
          scale: _pressed ? 0.97 : 1,
          duration: MediaQuery.disableAnimationsOf(context)
              ? Duration.zero
              : Motion.press,
          curve: Motion.curve,
          child: CustomPaint(
            foregroundPainter: _focused
                ? FocusRing(Look.of(context).palette.accent)
                : null,
            child: widget.child,
          ),
        ),
      ),
    ),
  );
}

/// The ring around what has the focus: 2 wide, 2 away.
class FocusRing extends CustomPainter {
  FocusRing(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) => canvas.drawRRect(
    RRect.fromRectAndRadius(
      (Offset.zero & size).inflate(3),
      const Radius.circular(Corner.row + 3),
    ),
    Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2,
  );

  @override
  bool shouldRepaint(FocusRing old) => color != old.color;
}
