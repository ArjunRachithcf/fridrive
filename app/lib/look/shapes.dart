/// The design's drawn shapes: the mark, the icons, the herd and the chalet.
library;

import 'package:flutter/widgets.dart';

import 'tokens.dart';

/// The path written as [d], as in an SVG file, with only the absolute M, L, C
/// and Z.
Path _drawn(String d) {
  final path = Path();
  for (final step in RegExp('([MLCZ])([^MLCZ]*)').allMatches(d)) {
    final at = [
      for (final n in step[2]!.trim().split(' '))
        if (n.isNotEmpty) double.parse(n),
    ];
    switch (step[1]) {
      case 'M':
        path.moveTo(at[0], at[1]);
      case 'L':
        path.lineTo(at[0], at[1]);
      case 'C':
        path.cubicTo(at[0], at[1], at[2], at[3], at[4], at[5]);
      default:
        path.close();
    }
  }
  return path;
}

void _circle(Path path, double x, double y, double radius) =>
    path.addOval(Rect.fromCircle(center: Offset(x, y), radius: radius));

/// Icons, stroked in a box of 18.
abstract final class Shapes {
  static final week = _drawn(
    'M2.5 8.5L9 3L15.5 8.5M4.5 7.5L4.5 15L13.5 15L13.5 7.5M7.5 15L7.5 11.5'
    'L10.5 11.5L10.5 15',
  );
  static final files = _drawn(
    'M5 2.5L10.5 2.5L14 6L14 15.5L5 15.5L5 2.5ZM10.5 2.5L10.5 6L14 6',
  );
  static final questions = _drawn(
    'M7 7.2C6.98 6.23 7.67 5.38 8.63 5.2C9.59 5.02 10.54 5.56 10.88 6.47'
    'C11.21 7.39 10.84 8.41 10 8.9C9.4 9.3 9 9.7 9 10.5M9 12.7L9 12.8',
  )..addOval(const Rect.fromLTRB(2, 2, 16, 16));
  static final places = Path()
    ..addRRect(_bar(3))
    ..addRRect(_bar(7.5))
    ..addRRect(_bar(12));
  static RRect _bar(double top) =>
      RRect.fromLTRBR(2.5, top, 15.5, top + 3.5, const Radius.circular(1));
  static final rules =
      _drawn('M2.5 5L8.5 5M12.5 5L15.5 5M2.5 13L5.5 13M9.5 13L15.5 13')
        ..addOval(const Rect.fromLTRB(8.5, 3, 12.5, 7))
        ..addOval(const Rect.fromLTRB(5.5, 11, 9.5, 15));
  static final search = _drawn('M12 12L15.5 15.5')
    ..addOval(const Rect.fromLTRB(3, 3, 13, 13));
  static final left = _drawn('M11 3.5L5.5 9L11 14.5');
  static final cross = _drawn('M4.5 4.5L13.5 13.5M13.5 4.5L4.5 13.5');
  static final plus = _drawn('M9 3.5L9 14.5M3.5 9L14.5 9');
  static final go = _drawn('M3.5 9L13.5 9M9.5 4.5L14 9L9.5 13.5');
  static final check = _drawn('M4 9.5L7.5 13L14 5.5');
  static final down = _drawn('M9 3L9 15M4.5 10.5L9 15L13.5 10.5');
  static final warning = _drawn('M9 4L9 10.5M9 13.7L9 13.9');

  /// Two of a kind, one behind the other.
  static final pair = _drawn(
    'M6 6L14.5 6L14.5 14.5L6 14.5ZM3.5 12L3.5 3.5L12 3.5',
  );
  static final history = _drawn('M9 5.5L9 9L11.5 10.5')
    ..addOval(const Rect.fromLTRB(2, 2, 16, 16));
  static final device = _drawn('M4 4.5L14 4.5L14 11.5L4 11.5ZM2.5 14L15.5 14');
  static final disk = _drawn(
    'M3 4.5L15 4.5L15 13.5L3 13.5ZM3 9.8L15 9.8M12 11.7L12.4 11.7',
  );
  static final folder = _drawn('M2.5 5L7 5L8.5 6.5L15.5 6.5L15.5 14L2.5 14Z');
  static final cloud = _drawn(
    'M5.2 13.5L12.8 13.5C14.5 13.5 15.8 12.2 15.8 10.5C15.8 8.9 14.6 7.7 13.1 '
    '7.5C12.7 5.4 11 4 9 4C6.8 4 5 5.5 4.6 7.6C3.2 7.9 2.2 9.1 2.2 10.5'
    'C2.2 12.2 3.5 13.5 5.2 13.5Z',
  );

  /// Taken back.
  static final back = _drawn(
    'M6.5 10.5L3 7L6.5 3.5M3 7L10.5 7C12.7 7 14.5 8.8 14.5 11C14.5 13.2 12.7 '
    '15 10.5 15L8 15',
  );
}

Paint _stroke(Color color, double width) => Paint()
  ..color = color
  ..style = PaintingStyle.stroke
  ..strokeWidth = width
  ..strokeCap = StrokeCap.round
  ..strokeJoin = StrokeJoin.round;

class ShapeIcon extends StatelessWidget {
  const ShapeIcon(this.shape, {super.key, this.size = 18, this.color});

  final Path shape;
  final double size;

  /// That of the text unless given.
  final Color? color;

  @override
  Widget build(BuildContext context) => CustomPaint(
    size: Size.square(size),
    painter: _IconPainter(shape, color ?? Look.of(context).palette.text),
  );
}

class _IconPainter extends CustomPainter {
  _IconPainter(this.shape, this.color);
  final Path shape;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 18);
    canvas.drawPath(shape, _stroke(color, 1.6));
  }

  @override
  bool shouldRepaint(_IconPainter old) =>
      shape != old.shape || color != old.color;
}

/// The cow of the mark, in a box of [_cowBox] that starts at 14, 14.
const _cowBox = Size(176, 128);
final _cow = _drawn(
  'M30 33C55 30 95 33 126 30C138 29 148 29 156 30C163 31 168 35 172 41'
  'L182 55C185 59 187 63 186 67C185 71 180 73 175 71C170 69 166 66 163 61'
  'C161 67 158 75 156 82C155 86 153 89 151 91L147 112C147 116 146 120 145 124'
  'L144 131L147 140L134 140L135 131L135 122C135 118 135 114 136 110L134 93'
  'C120 97 98 98 84 93C85 100 79 105 72 103C66 101 63 97 63 92L58 101'
  'C54 107 50 112 48 118L46 131L49 140L36 140L37 131L37 122C36 116 33 111 30 '
  '106C28 98 27 88 27 76C26 60 25 46 26 39C26 35 27 33 30 33Z'
  'M96 37C108 34 118 38 119 49C120 60 113 67 115 77C116 86 105 91 96 88'
  'C87 85 89 74 85 66C81 56 84 40 96 37Z'
  'M41 41C49 38 58 41 58 49C58 56 51 59 47 66C43 73 36 70 35 60'
  'C34 52 34 44 41 41Z',
)..fillType = PathFillType.evenOdd;

/// Its legs further off, its horns and ears, and the end of its tail.
final _cowMore = _drawn(
  'M143 86L154 86L162 108L168 124L170 131L175 140L162 140L160 131L158 124'
  'L151 108ZM64 88L78 88L77 104L74 116L74 131L77 140L64 140L65 131L65 118'
  'L66 104ZM156 31C154 26 155 20 160 16C159 21 160 26 163 31Z'
  'M165 32C165 27 168 23 173 21C171 25 170 29 171 35Z'
  'M157 32C151 26 145 26 140 28C144 33 150 37 157 37Z',
)..addOval(const Rect.fromLTRB(13.6, 90, 22.4, 110));
final _cowTail = _drawn('M28 36C19 39 16 60 18 92');

void _drawCow(Canvas canvas, Color ink) => canvas
  ..drawPath(_cow, Paint()..color = ink)
  ..drawPath(_cowMore, Paint()..color = ink)
  ..drawPath(_cowTail, _stroke(ink, 4.2));

final _chaletRoof = _drawn(
  'M-40 -16.8L-17.6 -40L17.6 -40L40 -16.8ZM6.4 -46.4L12.8 -46.4L12.8 -37.4'
  'L6.4 -37.4Z',
);
final _chaletWalls = _drawn(
  'M-32 -17.6L32 -17.6L32 0L-32 0ZM-24.8 -12.4L-24.8 -7.2L-16 -7.2L-16 -12.4Z'
  'M16 -12.4L16 -7.2L24.8 -7.2L24.8 -12.4ZM-4 0L-4 -7C-4 -9.21 -2.21 -11 0 '
  '-11C2.21 -11 4 -9.21 4 -7L4 0Z',
)..fillType = PathFillType.evenOdd;

/// The chalet, 80 wide and 46 high around where it stands, at the origin.
void drawChalet(Canvas canvas, Color ink) => canvas
  ..drawPath(_chaletRoof, Paint()..color = ink)
  ..drawPath(_chaletWalls, Paint()..color = ink);

/// The herd on its way to the chalet: a cow for each File that is [home], as
/// many as there is room for, walking in from the left, and one [behind] if
/// some are not. It says nothing, so a screen reader passes over it.
class Herd extends StatefulWidget {
  const Herd({super.key, required this.home, this.behind});

  final int home;

  /// The colour of the dot over the one behind.
  final Color? behind;

  /// Its width by its height.
  static const shape = 960 / 110;

  /// Where the middle of [cows] is, from 0 at the left to 1.
  static double middle(int cows) {
    final last = _at[cows.clamp(1, _at.length) - 1];
    return (_at.first.$1 + _width(0) + last.$1) / 2 / 960;
  }

  /// Where each stands and when it sets off, in ms, the one that leads
  /// first; every second one is small.
  static const _at = <(double, int)>[
    (742, 0),
    (686, 90),
    (610, 180),
    (554, 270),
    (478, 360),
    (422, 450),
    (346, 540),
    (290, 630),
    (214, 720),
    (158, 810),
  ];
  static double _width(int n) => n.isEven ? 72 : 56;

  @override
  State<Herd> createState() => _HerdState();
}

class _HerdState extends State<Herd> with SingleTickerProviderStateMixin {
  late final _walk = AnimationController(
    vsync: this,
    duration: _HerdPainter.all,
  );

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
    aspectRatio: Herd.shape,
    child: CustomPaint(
      painter: _HerdPainter(
        _walk,
        Look.of(context).palette.ink,
        widget.home,
        widget.behind,
      ),
    ),
  );
}

class _HerdPainter extends CustomPainter {
  _HerdPainter(this.walk, this.ink, this.home, this.behind)
    : super(repaint: walk);
  final Animation<double> walk;
  final Color ink;
  final int home;
  final Color? behind;

  /// The one behind sets off last.
  static const _late = Duration(milliseconds: 900);
  static final all = _late + Motion.travel;
  static const _ground = 102.0;

  /// How far one that sets off at [start] is, from 0 to 1.
  double _far(Duration start) =>
      ((all * walk.value - start).inMicroseconds / Motion.travel.inMicroseconds)
          .clamp(0, 1)
          .toDouble();

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 960);
    canvas.drawRRect(
      RRect.fromLTRBR(8, _ground, 952, _ground + 7, const Radius.circular(3.5)),
      Paint()..color = ink,
    );
    canvas
      ..save()
      ..translate(884, _ground + 1)
      ..scale(1.5);
    drawChalet(canvas, ink);
    canvas.restore();
    for (final (i, (x, start)) in Herd._at.take(home).indexed) {
      final t = Motion.out.transform(_far(Duration(milliseconds: start)));
      _cowAt(canvas, x - 36 * (1 - t), Herd._width(i), t);
    }
    if (behind case final color?) {
      final t = Curves.ease.transform(_far(_late));
      _cowAt(canvas, 24, 56, t);
      canvas.drawCircle(
        const Offset(52, _ground - 56),
        6,
        Paint()..color = color.withValues(alpha: color.a * t),
      );
    }
  }

  void _cowAt(Canvas canvas, double x, double width, double shown) {
    if (shown == 0) return;
    final scale = width / _cowBox.width;
    final top = _ground + 1 - _cowBox.height * scale;
    canvas
      ..save()
      ..translate(x, top)
      ..scale(scale)
      ..translate(-14, -14);
    if (shown < 1) {
      canvas.saveLayer(
        const Rect.fromLTWH(0, 0, 200, 160),
        Paint()..color = ink.withValues(alpha: shown),
      );
    }
    _drawCow(canvas, ink);
    if (shown < 1) canvas.restore();
    canvas.restore();
  }

  @override
  bool shouldRepaint(_HerdPainter old) =>
      ink != old.ink || home != old.home || behind != old.behind;
}

final _mark = _markLights(
  _drawn(
      'M80 64.68L104.96 33.5L135.68 33.5L135.68 22.74L145.28 22.74L145.28 33.5'
      'L151.04 33.5L176 64.68L164.48 64.68L164.48 87.26L133.29 87.26'
      'C134.95 85.79 136 83.65 136 81.26L136 73.26C136 68.84 132.42 65.26 128 '
      '65.26C123.58 65.26 120 68.84 120 73.26L120 81.26C120 83.65 121.05 85.79 '
      '122.71 87.26L91.52 87.26L91.52 64.68Z',
    )
    ..addRRect(_drive(68, 97.26))
    ..addRRect(_drive(44, 145.26))
    ..addRRect(_drive(20, 193.26))
    ..fillType = PathFillType.evenOdd,
);

RRect _drive(double left, double top) =>
    RRect.fromLTRBR(left, top, 256 - left, top + 38, const Radius.circular(12));

/// [path] with the light of each drive in it.
Path _markLights(Path path) {
  _circle(path, 89, 116.26, 7.5);
  _circle(path, 65, 164.26, 7.5);
  _circle(path, 41, 212.26, 7.5);
  return path;
}

/// The mark of FriDrive, as it is drawn small: the stack of drives with the
/// chalet on top.
class Mark extends StatelessWidget {
  const Mark({super.key, this.size = 30});
  final double size;

  @override
  Widget build(BuildContext context) => CustomPaint(
    size: Size.square(size),
    painter: _MarkPainter(Look.of(context).palette),
  );
}

class _MarkPainter extends CustomPainter {
  const _MarkPainter(this.palette);
  final Palette palette;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 256);
    canvas
      ..drawPath(_mark, Paint()..color = palette.ink)
      ..drawPath(_markLights(Path()), Paint()..color = palette.accent);
  }

  @override
  bool shouldRepaint(_MarkPainter old) => palette != old.palette;
}
