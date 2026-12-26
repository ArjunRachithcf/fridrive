import 'dart:async';
import 'dart:math';

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../look/surface.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'operations.dart';

/// What was asked for and how it goes, over the bottom of whichever section
/// is shown. Each stays until it is put away or something else is asked for,
/// but one that [Told.passes]: that goes by itself once it could be read.
class ToldPills extends StatefulWidget {
  const ToldPills(
    this.operations, {
    super.key,
    required this.room,
    required this.covered,
  });
  final Operations operations;

  /// Whether something lies over the window, and them.
  final bool covered;

  /// Set to how much of the bottom they cover, for a page to leave free.
  final ValueNotifier<double> room;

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

  /// Once they are laid out, as their words may take many lines.
  void _measure() => WidgetsBinding.instance.addPostFrameCallback((_) {
    if (!mounted) return;
    final high = context.size!.height;
    widget.room.value = high == 0 ? 0 : high + 36;
  });

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.operations,
    builder: (context, _) => LayoutBuilder(
      builder: (context, _) {
        // Again in another window or with other text.
        MediaQuery.of(context);
        _measure();
        return Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            for (final told in widget.operations.told)
              Padding(
                key: ObjectKey(told),
                padding: const EdgeInsets.only(top: 8),
                child: _Passing(
                  passes: told.passes && !widget.covered,
                  onPassed: () => widget.operations.putAway(told),
                  child: _Pill(
                    told,
                    () => widget.operations.putAway(told),
                    byKeys: told == widget.operations.last,
                  ),
                ),
              ),
          ],
        );
      },
    ),
  );
}

/// Tells that [child] may go, after a while in which the window was used and
/// neither the pointer nor the focus was on it. The while starts anew after
/// each of these, so that nothing goes from under a hand or unseen.
class _Passing extends StatefulWidget {
  const _Passing({
    required this.passes,
    required this.onPassed,
    required this.child,
  });
  final bool passes;
  final VoidCallback onPassed;
  final Widget child;

  @override
  State<_Passing> createState() => _PassingState();
}

class _PassingState extends State<_Passing> with WidgetsBindingObserver {
  static const _usual = Duration(seconds: 8);

  /// With a screen reader, which may still be reading something else. Always
  /// so on Linux, where Flutter does not tell whether there is one.
  static const _readOut = Duration(seconds: 20);

  Timer? _timer;
  var _over = false;
  var _focused = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _look();
  }

  @override
  void didUpdateWidget(_Passing old) {
    super.didUpdateWidget(old);
    _look();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) => _look();

  void _look() {
    final binding = WidgetsBinding.instance;
    final used = switch (binding.lifecycleState) {
      null || AppLifecycleState.resumed => true,
      _ => false,
    };
    if (!widget.passes || !used || _over || _focused) {
      _timer?.cancel();
      _timer = null;
    } else {
      _timer ??= Timer(
        binding.semanticsEnabled ? _readOut : _usual,
        widget.onPassed,
      );
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => MouseRegion(
    onEnter: (_) {
      _over = true;
      _look();
    },
    onExit: (_) {
      _over = false;
      _look();
    },
    child: Focus(
      canRequestFocus: false,
      skipTraversal: true,
      onFocusChange: (focused) {
        _focused = focused;
        _look();
      },
      child: widget.child,
    ),
  );
}

/// On the face of a drive, dark in either look.
class _Pill extends StatelessWidget {
  const _Pill(this.told, this.putAway, {required this.byKeys});
  final Told told;
  final VoidCallback putAway;

  /// Whether it is the one [undoKeys] take back.
  final bool byKeys;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return _Rise(
      child: ConstrainedBox(
        constraints: BoxConstraints(
          maxWidth: MediaQuery.textScalerOf(context).scale(640),
        ),
        child: Slab(
          radius: 24,
          high: true,
          padding: const EdgeInsets.fromLTRB(18, 10, 10, 10),
          child: _sides(told.cancel == null && told.next == null, [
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
                        Text(
                          told.text,
                          style: Type.strong.copyWith(color: palette.onSlab),
                        ),
                        for (final detail in told.details)
                          Text(
                            detail,
                            style: Type.small.copyWith(
                              color: palette.onSlabMuted,
                            ),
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
                if (told.next case (final what, final go)?)
                  _Button(what, go, keys: byKeys ? undoKeys : null),
                if (told.stage != Stage.going) ...[
                  const SizedBox(width: 6),
                  Pressable(
                    label: 'Put this message away',
                    radius: 15,
                    onPress: putAway,
                    child: SizedBox.square(
                      dimension: MediaQuery.textScalerOf(context).scale(30),
                      child: Center(
                        child: ShapeIcon(
                          Shapes.cross,
                          size: 16,
                          color: palette.onSlabMuted,
                        ),
                      ),
                    ),
                  ),
                ],
              ],
            ),
          ]),
        ),
      ),
    );
  }
}

/// What is said and what goes with it: that under the words where both do not
/// fit, but not when it is [only] the way to put the words away.
Widget _sides(bool only, List<Widget> parts) => only
    ? Row(
        mainAxisSize: MainAxisSize.min,
        spacing: 12,
        children: [
          Flexible(child: parts.first),
          parts.last,
        ],
      )
    : Wrap(
        spacing: 12,
        runSpacing: 6,
        alignment: WrapAlignment.end,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: parts,
      );

/// The keys that take back what was just done.
String get undoKeys => isMac ? '⌘Z' : 'Ctrl Z';

class _Button extends StatelessWidget {
  const _Button(this.text, this.onPress, {this.keys});
  final String text;
  final VoidCallback onPress;
  final String? keys;

  @override
  Widget build(BuildContext context) {
    final color = Look.of(context).palette.onSlab;
    return Pressable(
      label: text,
      radius: 17,
      fill: const Color.fromRGBO(255, 255, 255, 0.14),
      hover: const Color.fromRGBO(255, 255, 255, 0.24),
      onPress: onPress,
      child: Container(
        constraints: const BoxConstraints(minHeight: 34),
        padding: EdgeInsets.fromLTRB(16, 4, keys == null ? 16 : 8, 4),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Flexible(
              child: Text(text, style: Type.strong.copyWith(color: color)),
            ),
            if (keys case final keys?) ...[
              const SizedBox(width: 10),
              Keys(keys, on: color),
            ],
          ],
        ),
      ),
    );
  }
}

/// Well, not well, or how far it is.
class _Sign extends StatelessWidget {
  const _Sign(this.told);
  final Told told;

  @override
  Widget build(BuildContext context) => switch (told.stage) {
    Stage.done => ShapeIcon(Shapes.check, size: 16, color: Palette.dark.good),
    Stage.failed => ShapeIcon(
      Shapes.warning,
      size: 16,
      color: Palette.dark.bad,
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
  late final _turn = AnimationController(vsync: this, duration: Motion.travel);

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
          duration: Motion.move,
          curve: Motion.spring,
          builder: (context, t, child) => Transform.translate(
            offset: Offset(0, 16 * (1 - t)),
            child: Transform.scale(scale: 0.97 + 0.03 * t, child: child),
          ),
          child: child,
        );
}
