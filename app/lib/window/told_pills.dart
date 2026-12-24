import 'dart:math';
import 'dart:ui' as ui;

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../look/glass.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'operations.dart';

/// What was asked for and how it goes, over the bottom of whichever section
/// is shown. Each stays until it is put away or something else is asked for,
/// so that one that ends while nobody looks is still told.
class ToldPills extends StatefulWidget {
  const ToldPills(this.operations, {super.key});
  final Operations operations;

  /// How much of the bottom it covers, for a page to leave free.
  static const room = 120.0;

  @override
  State<ToldPills> createState() => _ToldPillsState();
}

class _ToldPillsState extends State<ToldPills> {
  /// How each was when it was last read out.
  final _read = Expando<Stage>();

  @override
  void initState() {
    super.initState();
    widget.operations.addListener(_announce);
  }

  @override
  void dispose() {
    widget.operations.removeListener(_announce);
    super.dispose();
  }

  void _announce() {
    for (final told in widget.operations.told) {
      if (_read[told] == told.stage) continue;
      _read[told] = told.stage;
      // One that failed at once is read out as such only.
      SemanticsService.sendAnnouncement(
        View.of(context),
        [told.text, ...told.details].join('. '),
        TextDirection.ltr,
      );
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.operations,
    builder: (context, _) => Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final told in widget.operations.told)
          Padding(
            key: ObjectKey(told),
            padding: const EdgeInsets.only(top: 8),
            child: _Pill(told, () => widget.operations.putAway(told)),
          ),
      ],
    ),
  );
}

/// On its own dark glass in either theme, as in the design.
class _Pill extends StatelessWidget {
  const _Pill(this.told, this.putAway);
  final Told told;
  final VoidCallback putAway;

  static const _radius = 24.0;

  @override
  Widget build(BuildContext context) {
    final plain = Look.of(context).plain;
    final ground = plain ? _dark.withValues(alpha: 1) : _dark;
    final pill = DecoratedBox(
      decoration: BoxDecoration(
        color: ground,
        borderRadius: BorderRadius.circular(_radius),
        border: Border.all(
          color: Color.fromRGBO(255, 255, 255, plain ? 0.5 : 0.14),
        ),
      ),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 8, 8, 8),
        child: Wrap(
          spacing: 12,
          runSpacing: 6,
          alignment: WrapAlignment.end,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Semantics(
              container: true,
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  _Sign(told),
                  const SizedBox(width: 12),
                  Flexible(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(told.text, style: const TextStyle(color: _text)),
                        for (final detail in told.details)
                          Text(
                            detail,
                            style: Type.note.copyWith(color: _quiet),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (told.cancel case final cancel?) _Button('Cancel', cancel),
                if (told.next case (final what, final go)?) _Button(what, go),
                if (told.stage != Stage.going) ...[
                  const SizedBox(width: 6),
                  Pressable(
                    label: 'Put this message away',
                    radius: 15,
                    onPress: putAway,
                    child: const SizedBox.square(
                      dimension: 30,
                      child: Center(child: _Cross()),
                    ),
                  ),
                ],
              ],
            ),
          ],
        ),
      ),
    );
    return _Rise(
      child: ConstrainedBox(
        constraints: BoxConstraints(
          maxWidth: MediaQuery.textScalerOf(context).scale(560),
        ),
        child: CustomPaint(
          painter: const _ShadowPainter(_radius),
          child: plain
              ? pill
              : ClipRRect(
                  borderRadius: BorderRadius.circular(_radius),
                  // The page moves under it, unlike under any other glass.
                  child: BackdropFilter(
                    filter: ui.ImageFilter.blur(sigmaX: 30, sigmaY: 30),
                    child: pill,
                  ),
                ),
        ),
      ),
    );
  }
}

class _ShadowPainter extends CustomPainter {
  const _ShadowPainter(this.radius);
  final double radius;

  @override
  void paint(Canvas canvas, Size size) => paintShadow(
    canvas,
    RRect.fromRectAndRadius(Offset.zero & size, Radius.circular(radius)),
    Palette.dark.shadow,
  );

  @override
  bool shouldRepaint(_ShadowPainter old) => false;
}

const _dark = Color.fromRGBO(30, 30, 34, 0.72);
const _text = Color(0xFFF5F5F7);
const _quiet = Color(0xFFDCDCE2);

class _Cross extends StatelessWidget {
  const _Cross();
  @override
  Widget build(BuildContext context) =>
      ShapeIcon(Shapes.cross, size: 14, color: _text);
}

class _Button extends StatelessWidget {
  const _Button(this.text, this.onPress);
  final String text;
  final VoidCallback onPress;

  @override
  Widget build(BuildContext context) => Pressable(
    label: text,
    radius: Corner.pill,
    onPress: onPress,
    child: Container(
      constraints: const BoxConstraints(minHeight: 30),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
      decoration: BoxDecoration(
        color: const Color.fromRGBO(255, 255, 255, 0.14),
        borderRadius: BorderRadius.circular(Corner.pill),
      ),
      child: Center(
        widthFactor: 1,
        heightFactor: 1,
        child: Text(
          text,
          style: Type.note.copyWith(
            color: const Color(0xFFFFFFFF),
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
    ),
  );
}

/// Well, not well, or how far it is.
class _Sign extends StatelessWidget {
  const _Sign(this.told);
  final Told told;

  @override
  Widget build(BuildContext context) => switch (told.stage) {
    Stage.done => ShapeIcon(Shapes.check, size: 16, color: Palette.dark.green),
    Stage.failed => ShapeIcon(
      Shapes.warning,
      size: 16,
      color: Palette.dark.red,
    ),
    Stage.going => switch (told.done) {
      final done? => Semantics(
        value: '${(done * 100).round()} percent',
        child: CustomPaint(
          size: const Size.square(16),
          painter: _RingPainter(0, done),
        ),
      ),
      null => const _Turning(),
    },
  };
}

class _Turning extends StatefulWidget {
  const _Turning();
  @override
  State<_Turning> createState() => _TurningState();
}

class _TurningState extends State<_Turning>
    with SingleTickerProviderStateMixin {
  late final _turn = AnimationController(vsync: this, duration: Motion.pulse);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final still = MediaQuery.disableAnimationsOf(context);
    if (still == !_turn.isAnimating) return;
    still ? _turn.stop() : _turn.repeat();
  }

  @override
  void dispose() {
    _turn.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => RepaintBoundary(
    child: AnimatedBuilder(
      animation: _turn,
      builder: (context, _) => CustomPaint(
        size: const Size.square(16),
        painter: _RingPainter(_turn.value, 0.3),
      ),
    ),
  );
}

class _RingPainter extends CustomPainter {
  _RingPainter(this.from, this.part);
  final double from;
  final double part;

  @override
  void paint(Canvas canvas, Size size) {
    final ring = (Offset.zero & size).deflate(1.5);
    final paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 3
      ..color = const Color.fromRGBO(255, 255, 255, 0.2);
    canvas
      ..drawOval(ring, paint)
      ..drawArc(
        ring,
        (from - 0.25) * 2 * pi,
        part * 2 * pi,
        false,
        paint..color = Palette.dark.accent,
      );
  }

  @override
  bool shouldRepaint(_RingPainter old) => from != old.from || part != old.part;
}

/// Comes up from below, a little past its place.
class _Rise extends StatelessWidget {
  const _Rise({required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => MediaQuery.disableAnimationsOf(context)
      ? child
      : TweenAnimationBuilder(
          tween: Tween(begin: 0.0, end: 1.0),
          duration: Motion.hud,
          curve: Motion.hudCurve,
          builder: (context, t, child) => Transform.translate(
            offset: Offset(0, 24 * (1 - t)),
            child: Transform.scale(scale: 0.92 + 0.08 * t, child: child),
          ),
          child: child,
        );
}
