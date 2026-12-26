/// The places as an alp: a terrace for each, widest at the foot, with the
/// cables between them, the chalet at the top, and the herd on its way there.
///
/// It knows nothing of the Agent. What stands on a terrace is given to it.
library;

import 'dart:math';
import 'dart:ui' show lerpDouble;

import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import 'shapes.dart';
import 'surface.dart';
import 'tokens.dart';

/// One terrace, and the cable that comes up into it.
class Terrace {
  const Terrace(
    this.child, {
    this.open = true,
    this.waits = false,
    this.flows = false,
  });

  final Widget child;

  /// Whether the herd can pass it.
  final bool open;

  /// Whether something is on its way into it, seen as dots in its cable, and
  /// whether it is moving just now.
  final bool waits;
  final bool flows;
}

/// Where the herd is.
class Herd {
  const Herd(this.cows, {this.climbed = 0, this.says, this.wrong = false});

  /// At the chalet.
  const Herd.home(this.cows, {this.says}) : climbed = 1, wrong = false;

  /// How many cows it shows, of the few there is room for.
  final int cows;

  /// How far up it is, from 0 at the foot to 1 at the chalet.
  final double climbed;

  /// What is written beside it.
  final String? says;

  /// Whether that is of something wrong, and not only on its way.
  final bool wrong;

  bool get isHome => climbed >= 1;

  @override
  bool operator ==(Object other) =>
      other is Herd &&
      cows == other.cows &&
      climbed == other.climbed &&
      says == other.says &&
      wrong == other.wrong;

  @override
  int get hashCode => Object.hash(cows, climbed, says, wrong);
}

/// The alp of [terraces], the lowest first. When [herd] changes, it walks to
/// where it is then. On its way it never gets past a terrace that is not
/// open; home it is at the chalet, whatever became of a terrace since. It hops
/// once when it comes home, and its first cow nods once when it is home as
/// the alp is first seen. Nothing moves otherwise, but the dots in a cable
/// while something flows there.
class Alp extends StatefulWidget {
  const Alp({super.key, required this.terraces, required this.herd});

  final List<Terrace> terraces;
  final Herd herd;

  /// Whether terraces and herd are smaller, so that more of them fit.
  static bool tall(int terraces) => terraces > 6;

  @override
  State<Alp> createState() => _AlpState();
}

class _AlpState extends State<Alp> with SingleTickerProviderStateMixin {
  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return RepaintBoundary(
      child: _Alp(
        vsync: this,
        still: MediaQuery.disableAnimationsOf(context),
        herd: widget.herd,
        cables: [
          for (final terrace in widget.terraces)
            (open: terrace.open, waits: terrace.waits, flows: terrace.flows),
        ],
        ink: palette.ink,
        light: palette.slabLight,
        children: [
          for (final terrace in widget.terraces)
            // Not painted again while the herd walks over it.
            RepaintBoundary(
              // Stays with it when one below is gone.
              key: switch (terrace.child.key) {
                final key? => ValueKey(key),
                null => null,
              },
              child: terrace.child,
            ),
          _Says(widget.herd.says, wrong: widget.herd.wrong),
        ],
      ),
    );
  }
}

/// The words that walk with the herd.
class _Says extends StatelessWidget {
  const _Says(this.text, {required this.wrong});
  final String? text;
  final bool wrong;

  @override
  Widget build(BuildContext context) {
    final text = this.text;
    if (text == null) return const SizedBox.shrink();
    final bad = Look.of(context).palette.bad;
    return Semantics(
      container: true,
      // Before the terraces, wherever the herd is.
      sortKey: const OrdinalSortKey(-1),
      child: Surface(
        radius: Corner.control,
        solid: true,
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
        child: Text.rich(
          TextSpan(
            children: [
              if (wrong)
                WidgetSpan(
                  alignment: PlaceholderAlignment.middle,
                  child: Padding(
                    padding: const EdgeInsets.only(right: 4),
                    // The text makes what is in it larger itself.
                    child: MediaQuery.withNoTextScaling(
                      child: ShapeIcon(Shapes.trouble, size: 14, color: bad),
                    ),
                  ),
                ),
              TextSpan(text: text),
            ],
          ),
          style: Type.small.copyWith(
            fontWeight: FontWeight.w600,
            color: wrong ? bad : null,
          ),
          maxLines: 1,
          softWrap: false,
        ),
      ),
    );
  }
}

typedef _Cable = ({bool open, bool waits, bool flows});

class _Alp extends MultiChildRenderObjectWidget {
  const _Alp({
    required this.vsync,
    required this.still,
    required this.herd,
    required this.cables,
    required this.ink,
    required this.light,
    required super.children,
  });

  final TickerProvider vsync;
  final bool still;
  final Herd herd;
  final List<_Cable> cables;
  final Color ink;
  final Color light;

  @override
  _RenderAlp createRenderObject(BuildContext context) =>
      _RenderAlp(vsync, still, herd, cables, ink, light);

  @override
  void updateRenderObject(BuildContext context, _RenderAlp alp) => alp
    ..still = still
    ..herd = herd
    ..cables = cables
    ..colours = (ink, light);
}

class _Child extends ContainerBoxParentData<RenderBox> {}

/// A place on the trail, [at] along it; [hop] if it is reached by one, up the
/// right end of a terrace (1) or the left one (-1), else 0.
typedef _Point = ({Offset spot, double at, int hop});

class _RenderAlp extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, _Child>,
        RenderBoxContainerDefaultsMixin<RenderBox, _Child> {
  _RenderAlp(
    TickerProvider vsync,
    this._still,
    this._herd,
    this._cables,
    this._ink,
    this._light,
  ) {
    _ticker = vsync.createTicker(_tick);
  }

  late final Ticker _ticker;

  bool _still;
  set still(bool still) {
    if (still == _still) return;
    _still = still;
    _arrive();
    _go();
  }

  Herd _herd;
  set herd(Herd herd) {
    if (herd == _herd) return;
    _herd = herd;
    markNeedsLayout();
  }

  List<_Cable> _cables;
  set cables(List<_Cable> cables) {
    final same =
        cables.length == _cables.length &&
        cables.indexed.every((c) => c.$2 == _cables[c.$1]);
    if (same) return;
    _cables = cables;
    markNeedsLayout();
  }

  Color _ink, _light;
  set colours((Color, Color) colours) {
    if (colours == (_ink, _light)) return;
    _ink = colours.$1;
    _light = colours.$2;
    markNeedsPaint();
  }

  // ---- Where things stand, as of the last layout.

  static const _side = 38.0;
  static const _between = 40.0;

  late List<Rect> _slabs;
  late List<_Point> _trail;

  /// How far along the trail each terrace ends.
  late List<double> _ends;
  late Offset _chalet;
  double _target = 0;

  bool get _tall => Alp.tall(_slabs.length);

  // ---- How things move.

  /// How far along the trail the leader is; none before the first layout.
  double? _at;

  _Cheer? _cheer;
  Duration _cheered = Duration.zero;
  Duration _last = Duration.zero;
  double _flow = 0;

  bool get _walking => _at != null && (_target - _at!).abs() >= 0.5;

  /// Whether dots move in a cable; none comes up into the lowest terrace.
  bool get _flowing =>
      !_still && _cables.skip(1).any((c) => c.waits && c.flows);

  /// Stands where it is to be at once.
  void _arrive() {
    if (_at != null) _at = _target;
    _cheer = null;
    markNeedsPaint();
  }

  /// Draws frames for as long as something moves.
  void _go() {
    final moves = !_still && (_walking || _cheer != null || _flowing);
    if (moves && attached && !_ticker.isActive) {
      _last = Duration.zero;
      _ticker.start();
    } else if (!moves && _ticker.isActive) {
      _ticker.stop();
    }
  }

  void _tick(Duration now) {
    final passed = now - _last;
    _last = now;
    if (_walking) {
      final gap = _target - _at!;
      // Not a leap after a frame that came late.
      final seconds = min(passed.inMicroseconds, 50000) / 1e6;
      final speed = max(46, gap.abs() / 2.2);
      _at = _at! + gap.sign * min(gap.abs(), speed * seconds);
      if (!_walking) {
        _at = _target;
        if (_herd.isHome) _cheerNow(_Cheer.hop);
      }
    } else if (_cheer case final cheer?) {
      _cheered += passed;
      if (_cheered >= cheer.length) _cheer = null;
    }
    _flow = now.inMicroseconds / Motion.travel.inMicroseconds % 1;
    markNeedsPaint();
    _go();
  }

  void _cheerNow(_Cheer cheer) {
    _cheer = cheer;
    _cheered = Duration.zero;
  }

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    _go();
  }

  @override
  void detach() {
    _ticker.stop();
    super.detach();
  }

  @override
  void dispose() {
    _ticker.dispose();
    super.dispose();
  }

  // ---- Layout.

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! _Child) child.parentData = _Child();
  }

  @override
  bool get sizedByParent => false;

  /// How wide each terrace is and how high all are, from the lowest; each
  /// is laid out by [layout].
  (List<Rect>, Size) _place(
    double width,
    Size Function(RenderBox, BoxConstraints) layout,
  ) {
    final says = layout(lastChild!, BoxConstraints(maxWidth: width)).height;
    final count = _cables.length;
    final tall = Alp.tall(count);
    final inner = width - 2 * _side;
    // As the picture wants where there is room, less with many places or
    // little room, so that the top one still holds its words.
    final step = ((inner - 290) / (2 * max(1, count - 1))).clamp(
      0.0,
      inner < 440 ? 22.0 : 38.0,
    );
    final sizes = <Size>[];
    var child = firstChild;
    for (var n = 0; n < count; n++) {
      sizes.add(
        layout(
          child!,
          BoxConstraints.tightFor(width: max(0, inner - 2 * n * step)),
        ),
      );
      child = childAfter(child);
    }
    var y = (tall ? 52.0 : 70.0) + _more(says);
    final slabs = List.filled(count, Rect.zero);
    for (var n = count - 1; n >= 0; n--) {
      slabs[n] = Offset(_side + n * step, y) & sizes[n];
      y += sizes[n].height + (tall ? 22 : 36);
    }
    return (slabs, Size(width, count == 0 ? 0 : y - (tall ? 22 : 36)));
  }

  /// How much higher the words of the herd are, [says], than at the usual
  /// size of text.
  static double _more(double says) => max(0, says - 23);

  @override
  Size computeDryLayout(BoxConstraints constraints) => constraints.constrain(
    _place(
      constraints.maxWidth,
      (child, constraints) => child.getDryLayout(constraints),
    ).$2,
  );

  @override
  void performLayout() {
    final (slabs, all) = _place(constraints.maxWidth, (child, constraints) {
      child.layout(constraints, parentUsesSize: true);
      return child.size;
    });
    // In a window of another size the herd just stands where it is to be; a
    // slab that got a line more is no reason not to walk.
    final resized = hasSize && size.width != constraints.maxWidth;
    _slabs = slabs;
    size = constraints.constrain(all);
    var child = firstChild;
    for (final slab in slabs) {
      (child!.parentData! as _Child).offset = slab.topLeft;
      child = childAfter(child);
    }
    if (slabs.isEmpty) return;
    _survey();
    _target = _aim();
    if (_at == null) {
      _at = _target;
      if (_herd.isHome && _herd.cows > 0 && !_still) _cheerNow(_Cheer.nod);
    } else if (resized || _still) {
      _arrive();
    }
    _go();
  }

  /// The trail: along each terrace, up at its end to the next, and to the
  /// chalet on the top one.
  void _survey() {
    _trail = [];
    _ends = [];
    void add(double x, double y, {int hop = 0}) {
      final spot = Offset(x, y);
      final last = _trail.lastOrNull;
      _trail.add((
        spot: spot,
        at: last == null ? 0 : last.at + (spot - last.spot).distance,
        hop: hop,
      ));
    }

    for (final (n, slab) in _slabs.indexed) {
      final right = n.isEven;
      if (n == 0) add(slab.left + 26, slab.top);
      if (n + 1 < _slabs.length) {
        final up = _slabs[n + 1];
        add(right ? slab.right - 14 : slab.left + 14, slab.top);
        _ends.add(_trail.last.at);
        add(right ? up.right - 12 : up.left + 12, up.top, hop: right ? 1 : -1);
      } else {
        _chalet = Offset(right ? slab.right - 50 : slab.left + 50, slab.top);
        add(_chalet.dx + (right ? -58 : 58), slab.top);
        _ends.add(_trail.last.at);
      }
    }
  }

  double get _length => _trail.last.at;

  /// Where on the trail the leader is to be.
  double _aim() {
    if (_herd.isHome) return _length;
    final start = min(_length, max(0, _herd.cows - 1) * _between + 6);
    var to = start + (_length - start) * 0.82 * _herd.climbed;
    final shut = _cables.indexWhere((c) => !c.open);
    if (shut > 0) to = min(to, _ends[shut - 1] - 4);
    return max(start, to);
  }

  // ---- Paint.

  /// Where on the alp [at] along the trail is, and whether one goes to the
  /// right there.
  (Offset, bool) _spot(double at) {
    final to = at.clamp(0.0, _length);
    var n = _trail.indexWhere((p) => p.at >= to);
    if (n < 1) n = min(1, _trail.length - 1);
    final a = _trail[max(0, n - 1)], b = _trail[n];
    final part = b.at == a.at ? 0.0 : (to - a.at) / (b.at - a.at);
    if (b.hop == 0) {
      return (Offset.lerp(a.spot, b.spot, part)!, b.spot.dx >= a.spot.dx);
    }
    // Out, up beside the end of the next terrace, and only then onto it, so
    // that no cow is before it. Out as fast as it walks, and not at all where
    // the one below ends far enough out.
    final next = _trail.elementAtOrNull(n + 1);
    final from = (a.spot.dx - b.spot.dx) * b.hop;
    final beside = max(from, _beside);
    final up = min(0.3, (beside - from) / (b.at - a.at));
    final x = part < up
        ? lerpDouble(from, beside, part / up)!
        : part < 0.6
        ? beside
        : beside * (1 - (part - 0.6) / 0.4);
    const over = 6.0;
    final high = a.spot.dy - b.spot.dy + over;
    final y = part < up
        ? 0.0
        : part < 0.6
        ? high * Motion.out.transform((part - up) / (0.6 - up))
        : high - over * Motion.drop.transform((part - 0.6) / 0.4);
    return (
      Offset(b.spot.dx + x * b.hop, a.spot.dy - y),
      next == null || next.spot.dx >= b.spot.dx,
    );
  }

  /// How far the middle of a cow stays from where it lands on a terrace for
  /// all of it to be beside its end.
  double get _beside => 12 + (_tall ? 16 : 24);

  double get _gap {
    if (!_herd.isHome) return _between;
    // On a short top terrace it stands closer, so that none hangs in the
    // air; it closes up over the last steps.
    final below = _slabs.length < 2 ? 0.0 : _ends[_slabs.length - 2];
    final close = min(_between, (_length - below - 16) / max(1, _herd.cows));
    final left = ((_length - _at!) / 80).clamp(0.0, 1.0);
    return close + (_between - close) * left;
  }

  Offset _saysAt(RenderBox says) {
    final (lead, right) = _spot(_at!);
    final wide = says.size.width;
    double x, y;
    if (_herd.isHome && !_walking) {
      x = _chalet.dx - wide / 2;
      y = _chalet.dy - (_tall ? 56 : 64) - _more(says.size.height);
    } else {
      final (tail, _) = _spot(_at! - (_herd.cows - 1) * _between);
      // Ahead of the leader, or behind the last if there is more room.
      final before = min(lead.dx, tail.dx) - 34 - wide;
      final after = max(lead.dx, tail.dx) + 34;
      final (ahead, behind) = right ? (after, before) : (before, after);
      double over(double x) => max(0, max(-x, x + wide - size.width));
      x = over(ahead) <= over(behind) ? ahead : behind;
      // Above the terrace the leader is on, or hops up to, and so never over
      // the words of one.
      y =
          _trail.firstWhere((p) => p.at >= _at!.clamp(0, _length)).spot.dy -
          29 -
          min(7, _more(says.size.height));
    }
    return Offset(x.clamp(0, max(0, size.width - wide)), y);
  }

  @override
  void applyPaintTransform(RenderBox child, Matrix4 transform) {
    final at = child == lastChild && _slabs.isNotEmpty
        ? _saysAt(child)
        : (child.parentData! as _Child).offset;
    transform.translateByDouble(at.dx, at.dy, 0, 1);
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    if (_slabs.isEmpty) return;
    _paintCables(context.canvas, offset);
    RenderBox? child = firstChild;
    while (child != null && child != lastChild) {
      context.paintChild(child, offset + (child.parentData! as _Child).offset);
      child = childAfter(child);
    }
    final canvas = context.canvas;
    canvas
      ..save()
      ..translate(offset.dx + _chalet.dx, offset.dy + _chalet.dy + 1)
      ..scale((_tall ? 46 : 66) / 84);
    drawChalet(canvas, _ink);
    canvas.restore();
    for (var n = 0; n < _herd.cows; n++) {
      _paintCow(canvas, offset, n);
    }
    // It says that it is home once it is there.
    if (_herd.isHome && _walking) return;
    context.paintChild(lastChild!, offset + _saysAt(lastChild!));
  }

  /// The cable from one terrace up to the next, on alternating sides.
  void _paintCables(Canvas canvas, Offset offset) {
    for (var n = 0; n + 1 < _slabs.length; n++) {
      final from = _slabs[n].shift(offset), to = _slabs[n + 1].shift(offset);
      final right = n.isEven;
      final out = right ? 1 : -1;
      final start = right ? from.centerRight : from.centerLeft;
      final end = right ? to.centerRight : to.centerLeft;
      final far = start.dx + 27 * out;
      const bend = Radius.circular(14);
      final line = Path()
        ..moveTo(start.dx, start.dy)
        ..lineTo(far - 14 * out, start.dy)
        ..arcToPoint(
          Offset(far, start.dy - 14),
          radius: bend,
          clockwise: !right,
        )
        ..lineTo(far, end.dy + 14)
        ..arcToPoint(
          Offset(far - 14 * out, end.dy),
          radius: bend,
          clockwise: !right,
        )
        ..lineTo(end.dx, end.dy);
      canvas.drawPath(line, stroke(_ink, 6));
      final cable = _cables[n + 1];
      if (!cable.waits) continue;
      canvas.drawPath(
        dashed(line, 2, 12, by: cable.flows ? _flow * 28 % 14 : 0),
        stroke(_light, 3),
      );
    }
  }

  void _paintCow(Canvas canvas, Offset offset, int n) {
    final at = _at! - n * _gap;
    final (spot, right) = _spot(at);
    final step = _walking ? sin(at / 7).abs() * 1.6 : 0;
    final wide = switch ((_tall, n.isEven)) {
      (false, true) => 46.0,
      (false, false) => 36.0,
      (true, true) => 30.0,
      (true, false) => 24.0,
    };
    canvas
      ..save()
      ..translate(offset.dx + spot.dx, offset.dy + spot.dy + 1 - step)
      ..scale(right ? 1 : -1, 1);
    _cheer?.pose(canvas, n, _cheered);
    drawCow(canvas, _ink, wide);
    canvas.restore();
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) =>
      defaultHitTestChildren(result, position: position);
}

/// What the herd does once, and not in a loop.
enum _Cheer {
  /// It comes home: one cow after the other.
  hop(Duration(milliseconds: 620 + 4 * 90)),

  /// It is home as one looks in: only the first cow.
  nod(Duration(milliseconds: 500 + 900));

  const _Cheer(this.length);
  final Duration length;

  /// Moves cow [n], which stands on the origin, [since] it began.
  void pose(Canvas canvas, int n, Duration since) {
    final ms = since.inMicroseconds / 1000;
    switch (this) {
      case hop:
        final t = (ms - n * 90) / 620;
        if (t <= 0 || t >= 1) return;
        final (up, flat) = t < 0.35
            ? (Motion.drop.transform(t / 0.35), 0.0)
            : t < 0.7
            ? (
                1 - Motion.drop.transform((t - 0.35) / 0.35),
                Motion.drop.transform((t - 0.35) / 0.35),
              )
            : (0.0, 1 - Motion.drop.transform((t - 0.7) / 0.3));
        canvas
          ..translate(0, -14 * up)
          ..rotate(-5 * up * pi / 180)
          ..scale(1, 1 - 0.08 * flat);
      case nod:
        final t = (ms - 500) / 900;
        if (n > 0 || t <= 0 || t >= 1) return;
        final turned = t < 0.3
            ? 7 * Motion.out.transform(t / 0.3)
            : t < 0.6
            ? 7 - 10 * Motion.out.transform((t - 0.3) / 0.3)
            : -3 * (1 - Motion.out.transform((t - 0.6) / 0.4));
        canvas.rotate(turned * pi / 180);
    }
  }
}

/// The alp where there is nothing to show: empty terraces, and the herd
/// waiting at their foot.
class EmptyAlp extends StatelessWidget {
  const EmptyAlp({super.key, required this.face});

  /// Of its terraces.
  final SlabFace face;

  @override
  Widget build(BuildContext context) {
    final look = Look.of(context);
    return CustomPaint(
      size: const Size(380, 236),
      painter: _EmptyPainter(look.palette, face, plain: look.plain),
    );
  }
}

class _EmptyPainter extends CustomPainter {
  const _EmptyPainter(this.palette, this.face, {required this.plain});
  final Palette palette;
  final SlabFace face;
  final bool plain;

  @override
  void paint(Canvas canvas, Size size) {
    const high = 44.0, gap = 14.0, top = 34.0;
    final slab = SlabPainter(palette, Corner.slab, face: face, plain: plain);
    final light = stroke(palette.ink, 2);
    for (var n = 0; n < 3; n++) {
      final in_ = (2 - n) * 30.0;
      canvas
        ..save()
        ..translate(in_, top + n * (high + gap));
      slab.paint(canvas, Size(size.width - 2 * in_, high));
      for (final x in const [22.5, 37.5]) {
        canvas.drawCircle(Offset(x, high / 2), 3.5, light);
      }
      canvas.restore();
    }
    canvas
      ..save()
      ..translate(114, top + 1)
      ..scale(60 / 84);
    drawChalet(canvas, palette.ink.withValues(alpha: 0.5));
    canvas.restore();
    for (final (x, wide) in const [(27.0, 42.0), (69.0, 34.0), (111.0, 42.0)]) {
      canvas
        ..save()
        ..translate(x, size.height - 1);
      drawCow(canvas, palette.ink, wide);
      canvas.restore();
    }
  }

  @override
  bool shouldRepaint(_EmptyPainter old) =>
      palette != old.palette || face != old.face || plain != old.plain;
}
