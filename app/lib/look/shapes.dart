/// The design's drawn shapes: the icons, the file-cow and the alp.
library;

import 'package:flutter/widgets.dart';

import 'tokens.dart';

/// Icons, stroked in a box of 24.
abstract final class Shapes {
  static final week = Path()
    ..addRect(const Rect.fromLTRB(4, 6, 20, 20))
    ..moveTo(4, 10)
    ..lineTo(20, 10)
    ..moveTo(9, 3)
    ..lineTo(9, 7)
    ..moveTo(15, 3)
    ..lineTo(15, 7);

  static final search = Path()
    ..addOval(Rect.fromCircle(center: const Offset(11, 11), radius: 7))
    ..moveTo(16.5, 16.5)
    ..lineTo(21, 21);

  static final review = Path()
    ..moveTo(4, 13)
    ..lineTo(6, 5)
    ..lineTo(18, 5)
    ..lineTo(20, 13)
    ..moveTo(4, 13)
    ..lineTo(4, 19)
    ..lineTo(20, 19)
    ..lineTo(20, 13)
    ..moveTo(4, 13)
    ..lineTo(9, 13)
    ..lineTo(10, 15)
    ..lineTo(14, 15)
    ..lineTo(15, 13)
    ..lineTo(20, 13);

  static final history = Path()
    ..moveTo(3, 12)
    ..arcToPoint(
      const Offset(6, 5.3),
      radius: const Radius.circular(9),
      largeArc: true,
      clockwise: false,
    )
    ..moveTo(3, 4)
    ..lineTo(3, 8)
    ..lineTo(7, 8)
    ..moveTo(12, 7)
    ..lineTo(12, 12)
    ..lineTo(15, 14);

  static final devices = Path()
    ..addRect(const Rect.fromLTRB(5, 6, 19, 15))
    ..moveTo(3, 18)
    ..lineTo(21, 18);

  static final rules = Path()
    ..moveTo(4, 7)
    ..lineTo(13, 7)
    ..moveTo(17, 7)
    ..lineTo(20, 7)
    ..moveTo(15, 5)
    ..lineTo(15, 9)
    ..moveTo(4, 17)
    ..lineTo(7, 17)
    ..moveTo(11, 17)
    ..lineTo(20, 17)
    ..moveTo(9, 15)
    ..lineTo(9, 19);
}

Paint _stroke(Color color, double width) => Paint()
  ..color = color
  ..style = PaintingStyle.stroke
  ..strokeWidth = width
  ..strokeCap = StrokeCap.round
  ..strokeJoin = StrokeJoin.round;

class ShapeIcon extends StatelessWidget {
  const ShapeIcon(this.shape, {super.key, this.size = 17});

  final Path shape;
  final double size;

  @override
  Widget build(BuildContext context) => CustomPaint(
    size: Size.square(size),
    painter: _IconPainter(shape, Look.of(context).palette.accent),
  );
}

class _IconPainter extends CustomPainter {
  _IconPainter(this.shape, this.color);
  final Path shape;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 24);
    canvas.drawPath(shape, _stroke(color, 1.8));
  }

  @override
  bool shouldRepaint(_IconPainter old) =>
      shape != old.shape || color != old.color;
}

const _black = Color(0xFF141414);
const _white = Color(0xFFFFFFFF);

final _body = Path()
  ..moveTo(0, 3)
  ..quadraticBezierTo(0, 0, 3, 0)
  ..lineTo(22, 0)
  ..lineTo(30, 8)
  ..lineTo(30, 17)
  ..quadraticBezierTo(30, 20, 27, 20)
  ..lineTo(3, 20)
  ..quadraticBezierTo(0, 20, 0, 17)
  ..close();

final _fold = Path()
  ..moveTo(22, 0)
  ..lineTo(22, 8)
  ..lineTo(30, 8);

final _legs = Path()
  ..moveTo(6, 20)
  ..lineTo(6, 25)
  ..moveTo(11, 20)
  ..lineTo(11, 25)
  ..moveTo(20, 20)
  ..lineTo(20, 25)
  ..moveTo(25, 20)
  ..lineTo(25, 25);

/// The file-cow: a sheet with its corner folded, a spot and four legs.
/// Drawn in the box the design gives it at [at], [width] wide; [lead] is the
/// one in front, all in that colour.
void _drawCow(
  Canvas canvas,
  Offset at,
  double width, {
  required Color ink,
  Color? lead,
}) {
  canvas.save();
  canvas.translate(at.dx, at.dy);
  canvas.scale(width / 33);
  canvas.translate(1.5, 1.5);
  canvas.drawPath(_body, Paint()..color = lead ?? _white);
  canvas.drawPath(_body, _stroke(lead ?? _black, 2));
  canvas.drawPath(_fold, _stroke(lead == null ? _black : _white, 2));
  canvas.drawPath(_legs, _stroke(lead ?? ink, 2));
  canvas.drawOval(
    Rect.fromCenter(
      center: Offset(lead == null ? 10 : 11, 10.5),
      width: 10,
      height: 8,
    ),
    Paint()..color = lead == null ? _black : _white,
  );
  canvas.restore();
}

/// Two file-cows walking in from the left on their way up the alp. It says
/// nothing, so a screen reader passes over it.
class Herd extends StatefulWidget {
  const Herd({super.key});

  @override
  State<Herd> createState() => _HerdState();
}

class _HerdState extends State<Herd> with SingleTickerProviderStateMixin {
  static final all = Motion.walk + Motion.walkApart;

  late final _walk = AnimationController(vsync: this, duration: all);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (MediaQuery.disableAnimationsOf(context)) {
      _walk.value = 1;
    } else if (_walk.isDismissed) {
      _walk.forward();
    }
  }

  @override
  void dispose() {
    _walk.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AspectRatio(
    aspectRatio: 960 / 156,
    child: CustomPaint(painter: _HerdPainter(_walk, Look.of(context).palette)),
  );
}

class _HerdPainter extends CustomPainter {
  _HerdPainter(this.walk, this.palette) : super(repaint: walk);
  final Animation<double> walk;
  final Palette palette;

  static final _alp = Path()
    ..moveTo(650, 150)
    ..lineTo(770, 58)
    ..lineTo(810, 94)
    ..lineTo(842, 72)
    ..lineTo(950, 150);
  static final _ground = Path()
    ..moveTo(14, 150)
    ..lineTo(650, 150);

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 960);
    canvas.drawPath(_alp, Paint()..color = palette.art2.withValues(alpha: 0.3));
    canvas.drawPath(
      Path()
        ..addPath(_ground, Offset.zero)
        ..extendWithPath(_alp, Offset.zero),
      _stroke(palette.fg, 2.5),
    );
    canvas.drawCircle(const Offset(906, 34), 9, Paint()..color = palette.fg);
    for (final (behind, x) in const [600.0, 552.0].indexed) {
      final now = _HerdState.all * walk.value - Motion.walkApart * behind;
      final t = Motion.curve.transform(
        (now.inMicroseconds / Motion.walk.inMicroseconds).clamp(0, 1),
      );
      if (t == 0) continue;
      final at = Offset(x - 36 * (1 - t), 114);
      final fades = t < 1;
      if (fades) {
        canvas.saveLayer(
          at & const Size(43, 37),
          Paint()..color = _black.withValues(alpha: t),
        );
      }
      _drawCow(
        canvas,
        at,
        42.4,
        ink: palette.ink,
        lead: behind == 0 ? palette.lead : null,
      );
      if (fades) canvas.restore();
    }
  }

  @override
  bool shouldRepaint(_HerdPainter old) => palette != old.palette;
}

/// The mark of FriDrive: the two file-cows on the alp, the same in either
/// theme.
class Mark extends StatelessWidget {
  const Mark({super.key});

  @override
  Widget build(BuildContext context) =>
      const CustomPaint(size: Size.square(28), painter: _MarkPainter());
}

class _MarkPainter extends CustomPainter {
  const _MarkPainter();

  static final _alp = Path()
    ..moveTo(22, 192)
    ..lineTo(96, 192)
    ..lineTo(120, 152)
    ..lineTo(176, 152)
    ..lineTo(198, 88)
    ..lineTo(220, 192);

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 240);
    final sheet = RRect.fromRectAndRadius(
      const Rect.fromLTWH(4, 4, 232, 232),
      const Radius.circular(54),
    );
    canvas.drawRRect(sheet, Paint()..color = _white);
    canvas.drawRRect(sheet, _stroke(_black, 10));
    canvas.drawPath(_alp, _stroke(_black, 9));
    _drawCow(canvas, const Offset(29, 141.6), 62.7, ink: _black);
    _drawCow(
      canvas,
      const Offset(116, 101.6),
      62.7,
      ink: _black,
      lead: Palette.light.lead,
    );
    canvas.drawCircle(const Offset(64, 62), 16, Paint()..color = _black);
  }

  @override
  bool shouldRepaint(_MarkPainter old) => false;
}
