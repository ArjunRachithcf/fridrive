import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'tokens.dart';

/// Something to press, by pointer or, once focused, by Enter or Space. It
/// shows its focus and that it is pointed at as the design does, and gives a
/// little when pressed.
class Pressable extends StatefulWidget {
  const Pressable({
    super.key,
    required this.label,
    required this.onPress,
    required this.child,
    this.selected,
    this.radius = Corner.control,
    this.fill,
    this.hover,
    this.lifts = false,
    this.off = false,
    this.focus,
  });

  /// What a screen reader says in place of what [child] shows.
  final String label;
  final VoidCallback onPress;
  final bool? selected;

  /// Of [child]'s corners, which the ring follows.
  final double radius;

  /// What it is filled with, and while it is pointed at.
  final Color? fill;
  final Color? hover;

  /// Whether it comes up a little, instead, while it is pointed at.
  final bool lifts;

  /// Whether a press does nothing just now. It can have the focus all the
  /// same, so that nobody loses their place, and [onPress] may say why.
  final bool off;
  final FocusNode? focus;
  final Widget child;

  @override
  State<Pressable> createState() => _PressableState();
}

class _PressableState extends State<Pressable> {
  /// The keys that press it. Held down, a key presses once: what it started
  /// may have put something else in this place.
  static final _once = {
    for (final key in const [
      LogicalKeyboardKey.enter,
      LogicalKeyboardKey.numpadEnter,
      LogicalKeyboardKey.space,
      LogicalKeyboardKey.select,
      LogicalKeyboardKey.gameButtonA,
    ]) ...{
      SingleActivator(key, includeRepeats: false): const ActivateIntent(),
      SingleActivator(key): const DoNothingIntent(),
    },
  };

  var _focused = false;
  var _pressed = false;
  var _hovered = false;

  void _focus(bool shown) {
    setState(() => _focused = shown);
    if (!shown) return;
    // Going round from the last to the first, and back, Flutter leaves it
    // out of sight.
    for (final policy in const [
      ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
      ScrollPositionAlignmentPolicy.keepVisibleAtStart,
    ]) {
      Scrollable.ensureVisible(context, alignmentPolicy: policy);
    }
  }

  void _press(bool pressed) => setState(() => _pressed = pressed);

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final hover = widget.hover ?? palette.hover;
    final still = MediaQuery.disableAnimationsOf(context);
    return Semantics(
      button: true,
      enabled: !widget.off,
      label: widget.label,
      selected: widget.selected,
      onTap: widget.onPress,
      excludeSemantics: true,
      child: FocusableActionDetector(
        focusNode: widget.focus,
        mouseCursor: SystemMouseCursors.click,
        onShowFocusHighlight: _focus,
        onShowHoverHighlight: (shown) => setState(() => _hovered = shown),
        shortcuts: _once,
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
            duration: still ? Duration.zero : Motion.press,
            curve: Motion.out,
            child: CustomPaint(
              foregroundPainter: _focused
                  ? FocusRing(palette.accent, radius: widget.radius)
                  : null,
              child: AnimatedContainer(
                duration: still ? Duration.zero : Motion.quick,
                curve: Motion.out,
                transform: widget.lifts
                    ? Matrix4.translationValues(0, _hovered ? -3 : 0, 0)
                    : null,
                decoration: BoxDecoration(
                  color: _hovered && !widget.lifts
                      ? hover
                      : widget.fill ?? hover.withValues(alpha: 0),
                  borderRadius: BorderRadius.circular(widget.radius),
                ),
                child: widget.child,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The ring around what has the focus: 2 wide, 2 away, or just [inside] what
/// fills the window.
class FocusRing extends CustomPainter {
  FocusRing(this.color, {this.radius = Corner.control, this.inside = false});
  final Color color;
  final double radius;
  final bool inside;

  @override
  void paint(Canvas canvas, Size size) => canvas.drawRRect(
    RRect.fromRectAndRadius(
      (Offset.zero & size).inflate(inside ? -3 : 3),
      Radius.circular(radius + 3),
    ),
    Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2,
  );

  @override
  bool shouldRepaint(FocusRing old) => color != old.color;
}

/// The soft band around what is picked or typed in, [width] wide, outside
/// it.
class Halo extends CustomPainter {
  Halo(this.color, {required this.radius, required this.width});
  final Color color;
  final double radius;
  final double width;

  @override
  void paint(Canvas canvas, Size size) => canvas.drawRRect(
    RRect.fromRectAndRadius(
      (Offset.zero & size).inflate(width / 2),
      Radius.circular(radius + width / 2),
    ),
    Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = width,
  );

  @override
  bool shouldRepaint(Halo old) => color != old.color;
}
