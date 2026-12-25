/// The light behind everything, and the surfaces that float on it.
///
/// Nothing is blurred: the light is three soft gradients, and a surface is a
/// see-through colour with an edge, a shine along its top and a shadow.
library;

import 'package:flutter/widgets.dart';

import 'shapes.dart';
import 'tokens.dart';

/// The window's ground: the light of the sky, with [child] on it.
class Light extends StatelessWidget {
  const Light({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final look = Look.of(context);
    return ColoredBox(
      color: look.palette.window,
      child: Stack(
        fit: StackFit.expand,
        children: [
          if (!look.plain)
            RepaintBoundary(
              child: CustomPaint(painter: _LightPainter(look.sky)),
            ),
          child,
        ],
      ),
    );
  }
}

class _LightPainter extends CustomPainter {
  const _LightPainter(this.sky);
  final Sky sky;

  @override
  void paint(Canvas canvas, Size size) {
    /// A soft light around [at], [reach] far, both in parts of the window,
    /// gone at [end] of that.
    void light(Offset at, Size reach, double end, Color color) {
      canvas.save();
      canvas.translate(at.dx * size.width, at.dy * size.height);
      canvas.scale(reach.width * size.width, reach.height * size.height);
      canvas.drawCircle(
        Offset.zero,
        1,
        Paint()
          ..shader = RadialGradient(
            colors: [color, color.withValues(alpha: 0)],
            stops: [0, end],
          ).createShader(Rect.fromCircle(center: Offset.zero, radius: 1)),
      );
      canvas.restore();
    }

    canvas.clipRect(Offset.zero & size);
    light(const Offset(0.06, 1.04), const Size(0.55, 0.5), 0.7, sky.far);
    light(const Offset(0.64, 1.08), const Size(0.6, 0.46), 0.72, sky.glow);
    light(const Offset(0.82, -0.06), const Size(0.7, 0.62), 0.72, sky.top);
  }

  @override
  bool shouldRepaint(_LightPainter old) => sky != old.sky;
}

/// A surface that floats on the light; [solid] where it must hide what is
/// under it.
class Surface extends StatelessWidget {
  const Surface({
    super.key,
    this.radius = Corner.panel,
    this.solid = false,
    this.edge,
    this.padding = EdgeInsets.zero,
    required this.child,
  });

  final double radius;
  final bool solid;

  /// Stronger than usual around something to type in.
  final Color? edge;
  final EdgeInsets padding;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final look = Look.of(context);
    final palette = look.palette;
    return CustomPaint(
      painter: _SurfacePainter(
        radius,
        fill: solid || look.plain ? palette.panelSolid : palette.panel,
        edge: edge ?? (look.plain ? palette.edge : palette.panelEdge),
        shine: palette.panelShine,
        shadows: solid ? palette.shadowHigh : palette.shadowLow,
      ),
      child: Padding(padding: padding, child: child),
    );
  }
}

class _SurfacePainter extends CustomPainter {
  const _SurfacePainter(
    this.radius, {
    required this.fill,
    required this.edge,
    required this.shine,
    required this.shadows,
  });

  final double radius;
  final Color fill;
  final Color edge;
  final Color shine;
  final List<BoxShadow> shadows;

  @override
  void paint(Canvas canvas, Size size) {
    final shape = RRect.fromRectAndRadius(
      Offset.zero & size,
      Radius.circular(radius),
    ).scaleRadii();
    paintShadows(canvas, shape, shadows);
    canvas
      ..drawRRect(shape, Paint()..color = fill)
      ..drawRRect(
        shape.deflate(0.5),
        Paint()
          ..color = edge
          ..style = PaintingStyle.stroke,
      );
    paintShine(canvas, shape.deflate(1), shine);
  }

  @override
  bool shouldRepaint(_SurfacePainter old) =>
      radius != old.radius ||
      fill != old.fill ||
      edge != old.edge ||
      shine != old.shine ||
      shadows != old.shadows;
}

/// The light along the top edge of [shape]: what is left of it without itself
/// one lower.
void paintShine(Canvas canvas, RRect shape, Color color) => canvas.drawDRRect(
  shape,
  // As high as the shape, so that only its top is left.
  RRect.fromRectAndCorners(
    Rect.fromLTRB(shape.left, shape.top + 1, shape.right, shape.bottom),
    topLeft: shape.tlRadius,
    topRight: shape.trRadius,
    bottomLeft: shape.blRadius,
    bottomRight: shape.brRadius,
  ).scaleRadii(),
  Paint()..color = color,
);

/// The shadows of something at [shape]. They fall outside only, as what casts
/// them lets light through.
void paintShadows(Canvas canvas, RRect shape, List<BoxShadow> shadows) {
  canvas.save();
  canvas.clipPath(
    Path()
      ..fillType = PathFillType.evenOdd
      ..addRect(shape.outerRect.inflate(120))
      ..addRRect(shape),
  );
  for (final shadow in shadows) {
    canvas.drawRRect(
      shape.shift(shadow.offset),
      // Not by `toPaint`, which leaves the blur out in tests.
      Paint()
        ..color = shadow.color
        ..maskFilter = MaskFilter.blur(BlurStyle.normal, shadow.blurSigma),
    );
  }
  canvas.restore();
}

/// How the face of a drive looks: lit from above and black in either look,
/// or only its outline, or that in dashes.
enum SlabFace { filled, hollow, dashed }

/// The face of a drive, for a place and for what is told over the window.
class Slab extends StatelessWidget {
  const Slab({
    super.key,
    this.radius = Corner.slab,
    this.face = SlabFace.filled,
    this.high = false,
    required this.padding,
    required this.child,
  });

  final double radius;
  final SlabFace face;

  /// Whether it floats over everything else.
  final bool high;
  final EdgeInsets padding;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final look = Look.of(context);
    return CustomPaint(
      painter: SlabPainter(
        look.palette,
        radius,
        face: face,
        high: high,
        plain: look.plain,
      ),
      child: Padding(padding: padding, child: child),
    );
  }
}

class SlabPainter extends CustomPainter {
  const SlabPainter(
    this.palette,
    this.radius, {
    required this.face,
    this.high = false,
    required this.plain,
  });
  final Palette palette;
  final double radius;
  final SlabFace face;
  final bool high;
  final bool plain;

  @override
  void paint(Canvas canvas, Size size) {
    final all = Offset.zero & size;
    final shape = RRect.fromRectAndRadius(
      all,
      Radius.circular(radius),
    ).scaleRadii();
    switch (face) {
      case SlabFace.hollow:
        canvas
          ..drawRRect(
            shape,
            Paint()
              ..color = palette.panelSolid.withValues(alpha: plain ? 1 : 0.55),
          )
          ..drawRRect(shape.deflate(1), stroke(palette.ink, 2));
        return;
      case SlabFace.dashed:
        canvas.drawPath(
          dashed(Path()..addRRect(shape.deflate(1)), 5, 5),
          stroke(palette.edge, 2)..strokeCap = StrokeCap.butt,
        );
        return;
      case SlabFace.filled:
    }
    paintShadows(canvas, shape, high ? palette.shadowHigh : palette.shadowSlab);
    canvas.drawRRect(
      shape,
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [palette.slabTop, palette.slab],
          stops: const [0, 0.7],
        ).createShader(all),
    );
    canvas.drawRRect(
      shape.deflate(0.5),
      Paint()
        ..color = plain ? palette.edge : palette.slabEdge
        ..style = PaintingStyle.stroke,
    );
    paintShine(canvas, shape, palette.slabShine);
  }

  @override
  bool shouldRepaint(SlabPainter old) =>
      palette != old.palette ||
      radius != old.radius ||
      face != old.face ||
      high != old.high ||
      plain != old.plain;
}

/// A large flat field whose tone says what it is of. What is on it takes its
/// colours from [Look] as anywhere.
class FieldBox extends StatelessWidget {
  const FieldBox({
    super.key,
    required this.ground,
    required this.ink,
    this.loud = false,
    required this.child,
  });

  final Color ground;
  final Color ink;

  /// Whether it is so strong that nothing on it is blue.
  final bool loud;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final look = Look.of(context);
    return Look(
      palette: look.palette.on(ground, ink, loud: loud),
      plain: look.plain,
      overcast: look.overcast,
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: ground,
          borderRadius: BorderRadius.circular(Corner.field),
          border: look.plain ? Border.all(color: look.palette.edge) : null,
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(28, 26, 28, 28),
          child: DefaultTextStyle.merge(
            style: TextStyle(color: ink),
            child: child,
          ),
        ),
      ),
    );
  }
}
