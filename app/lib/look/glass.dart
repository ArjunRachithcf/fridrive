/// The backdrop and the glass surfaces on it.
///
/// Nothing is blurred while the window is drawn. The backdrop never moves
/// and nothing slides under the glass, so both are drawn once a theme, small,
/// as what they show is soft: the backdrop, and the same as it looks through
/// glass. A frame then only copies them, which even a computer without a
/// graphics card does fast. A surface that opens over moving content will
/// need a blur of its own.
library;

import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';

import 'tokens.dart';

/// The design draws the backdrop 1200 by 800 and covers the window with it;
/// here it is this much smaller.
const _scale = 1 / 4;
const _size = Size(1200 * _scale, 800 * _scale);

final _hills = Path()
  ..moveTo(-100 * _scale, 860 * _scale)
  ..lineTo(320 * _scale, 520 * _scale)
  ..lineTo(540 * _scale, 640 * _scale)
  ..lineTo(840 * _scale, 290 * _scale)
  ..lineTo(1320 * _scale, 860 * _scale)
  ..close();

/// How saturated the backdrop is through glass, as CSS `saturate(1.8)`.
const _saturate = ColorFilter.matrix([
  1.6296, -0.572, -0.0576, 0, 0, //
  -0.1704, 1.228, -0.0576, 0, 0, //
  -0.1704, -0.572, 1.7424, 0, 0, //
  0, 0, 0, 1, 0, //
]);

ui.Image _draw(void Function(Canvas canvas) paint) {
  final recorder = ui.PictureRecorder();
  paint(Canvas(recorder));
  final picture = recorder.endRecording();
  final image = picture.toImageSync(_size.width.toInt(), _size.height.toInt());
  picture.dispose();
  return image;
}

/// [palette]'s backdrop: its window with the hills and two suns, blurred.
ui.Image _drawBackdrop(Palette palette) => _draw((canvas) {
  final all = Offset.zero & _size;
  canvas.drawRect(all, Paint()..color = palette.window);
  canvas.saveLayer(
    null,
    Paint()
      ..color = palette.window.withValues(alpha: palette.artOpacity)
      ..imageFilter = ui.ImageFilter.blur(
        sigmaX: 80 * _scale,
        sigmaY: 80 * _scale,
        tileMode: TileMode.decal,
      ),
  );
  canvas.clipRect(all);
  canvas.drawPath(_hills, Paint()..color = palette.art2);
  void sun(Offset center, double radius, double alpha) => canvas.drawCircle(
    center * _scale,
    radius * _scale,
    Paint()..color = palette.art1.withValues(alpha: alpha),
  );
  sun(const Offset(1000, 150), 170, 1);
  sun(const Offset(120, 90), 120, 0.6);
  canvas.restore();
});

/// [backdrop] as it looks through glass: more saturated. The design blurs it
/// again too, which on something this soft does not show.
ui.Image _drawBehindGlass(ui.Image backdrop) => _draw(
  (canvas) =>
      canvas.drawImage(backdrop, Offset.zero, Paint()..colorFilter = _saturate),
);

/// The window's backdrop, with [child] on it and every [Glass] under it
/// showing the backdrop through.
class Backdrop extends StatefulWidget {
  const Backdrop({super.key, required this.child});
  final Widget child;

  @override
  State<Backdrop> createState() => _BackdropState();
}

class _BackdropState extends State<Backdrop> {
  Palette? _palette;
  ui.Image? _image;
  ui.Image? _behindGlass;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final look = Look.of(context);
    final palette = look.plain ? null : look.palette;
    if (palette == _palette) return;
    _drop();
    _palette = palette;
    if (palette == null) return;
    final image = _image = _drawBackdrop(palette);
    _behindGlass = _drawBehindGlass(image);
  }

  void _drop() {
    _image?.dispose();
    _behindGlass?.dispose();
    _image = _behindGlass = null;
  }

  @override
  void dispose() {
    _drop();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => _BehindGlass(
    image: _behindGlass,
    child: DecoratedBox(
      decoration: BoxDecoration(color: Look.of(context).palette.window),
      child: Stack(
        fit: StackFit.expand,
        children: [
          if (_image case final image?)
            RepaintBoundary(
              child: RawImage(
                image: image,
                fit: BoxFit.cover,
                filterQuality: FilterQuality.medium,
              ),
            ),
          widget.child,
        ],
      ),
    ),
  );
}

/// What lies behind the glass, for the window as a whole; none when plain.
class _BehindGlass extends InheritedWidget {
  const _BehindGlass({required this.image, required super.child});
  final ui.Image? image;

  @override
  bool updateShouldNotify(_BehindGlass old) => image != old.image;
}

/// A glass surface: the navigation, and the main card of a page, or, when
/// [quiet], one of the lighter cards under that. Under a [Backdrop] that
/// fills the window.
class Glass extends StatelessWidget {
  const Glass({
    super.key,
    required this.radius,
    required this.padding,
    this.quiet = false,
    required this.child,
  });

  final double radius;
  final EdgeInsets padding;
  final bool quiet;
  final Widget child;

  @override
  Widget build(BuildContext context) => CustomPaint(
    painter: _GlassPainter(
      context,
      Look.of(context).palette,
      context.dependOnInheritedWidgetOfExactType<_BehindGlass>()!.image,
      radius,
      MediaQuery.sizeOf(context),
      quiet,
    ),
    // Inside the edge, which is 1 wide.
    child: Padding(padding: padding + const EdgeInsets.all(1), child: child),
  );
}

class _GlassPainter extends CustomPainter {
  _GlassPainter(
    this.context,
    this.palette,
    this.behind,
    this.radius,
    this.window,
    this.quiet,
  );

  /// Where the surface is in the window is only known as it is painted.
  final BuildContext context;
  final Palette palette;
  final ui.Image? behind;
  final double radius;
  final Size window;
  final bool quiet;

  @override
  void paint(Canvas canvas, Size size) {
    final shape = RRect.fromRectAndRadius(
      Offset.zero & size,
      Radius.circular(radius),
    );
    if (!quiet) paintShadow(canvas, shape, palette.shadow);

    canvas.save();
    canvas.clipRRect(shape);
    if (behind case final image?) {
      final at = (context.findRenderObject()! as RenderBox).localToGlobal(
        Offset.zero,
      );
      paintImage(
        canvas: canvas,
        rect: -at & window,
        image: image,
        fit: BoxFit.cover,
        filterQuality: FilterQuality.medium,
      );
    } else {
      canvas.drawColor(palette.window, BlendMode.src);
    }
    canvas.drawColor(quiet ? palette.card : palette.glass, BlendMode.srcOver);
    // The light along the top edge: what is left of the shape without itself
    // one lower.
    canvas.drawPath(
      Path.combine(
        PathOperation.difference,
        Path()..addRRect(shape.deflate(1)),
        Path()..addRRect(shape.deflate(1).shift(const Offset(0, 1))),
      ),
      Paint()..color = palette.hi,
    );
    canvas.restore();
    canvas.drawRRect(
      shape.deflate(0.5),
      Paint()
        ..color = behind == null ? palette.line2 : palette.line
        ..style = PaintingStyle.stroke,
    );
  }

  @override
  bool shouldRepaint(_GlassPainter old) =>
      palette != old.palette ||
      behind != old.behind ||
      radius != old.radius ||
      window != old.window ||
      quiet != old.quiet;
}

/// The shadow of something at [shape]. It falls outside only, as what casts
/// it lets light through.
void paintShadow(Canvas canvas, RRect shape, Color color) {
  canvas.save();
  canvas.clipPath(
    Path()
      ..fillType = PathFillType.evenOdd
      ..addRect(shape.outerRect.inflate(120))
      ..addRRect(shape),
  );
  canvas.drawRRect(
    shape.shift(const Offset(0, 18)),
    Paint()
      ..color = color
      ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 25),
  );
  canvas.restore();
}
