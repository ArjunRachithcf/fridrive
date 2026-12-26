/// The scene a section opens on: the sky with its light, and the mountains.
library;

import 'dart:math';

import 'package:flutter/widgets.dart';

import 'shapes.dart';
import 'surface.dart';
import 'tokens.dart';

/// The mountains, in a box of 1000 by 300 that is stretched over the foot of
/// the stage: a far range with snow, and a near slope with firs.
final _far = drawn(
  'M0 300L0 214L58 190L108 206L168 150L204 166L250 110L276 128L302 94'
  'L330 58L346 74L366 36L394 72L412 62L452 122L482 106L522 162'
  'L562 140L602 176L652 150L702 110L732 126L762 80L792 102L816 70'
  'L852 116L882 100L932 152L962 140L1000 172L1000 300Z',
);
final _snow = drawn(
  'M330 58L346 74L366 36L394 72L412 62L430 90L408 82L396 100L380 78'
  'L366 96L350 84L336 98L318 76ZM762 80L792 102L816 70L838 98L820 92'
  'L808 108L794 112L778 98L760 102L748 96ZM250 110L276 128L264 136'
  'L252 126L240 134L232 126ZM168 150L204 166L190 170L178 162L166 168'
  'L158 160Z',
);
final _near = drawn(
  'M0 300L0 252C80 226 150 236 230 254C320 272 380 232 470 240'
  'C560 248 620 276 720 258C820 240 900 232 1000 250L1000 300Z',
);
final _firs = drawn(
  'M96 236L103 214L110 236ZM118 238L124 220L130 238ZM402 244L409 222'
  'L416 244ZM424 242L430 224L436 242ZM446 244L451 229L456 244Z'
  'M868 240L875 218L882 240ZM890 238L896 220L902 238Z',
);

/// A framed scene, with [child] standing in it: clear by day, dark blue by
/// night, and grey under a cloud when something is wrong. For those who ask
/// for plain surfaces it is one.
class Stage extends StatelessWidget {
  const Stage({
    super.key,
    this.alp = true,
    this.open = false,
    this.firs = true,
    required this.child,
  });

  /// Whether the mountains and the sun show, and not only their light: they
  /// would stand behind words.
  final bool alp;

  /// Whether nothing stands in its corner, so that the sun has its room there
  /// on a small stage too.
  final bool open;

  /// Whether firs stand at its foot: not where words do.
  final bool firs;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final look = Look.of(context);
    final palette = look.palette;
    if (look.plain) return Surface(radius: Corner.stage, child: child);
    return TweenAnimationBuilder(
      tween: Tween<double>(end: look.overcast ? 1 : 0),
      duration: MediaQuery.disableAnimationsOf(context)
          ? Duration.zero
          : Motion.settle,
      curve: Motion.out,
      builder: (context, cloud, child) => Stack(
        children: [
          Positioned.fill(
            child: RepaintBoundary(
              child: CustomPaint(
                painter: _StagePainter(palette, cloud, alp, open, firs),
              ),
            ),
          ),
          child!,
        ],
      ),
      child: child,
    );
  }
}

class _StagePainter extends CustomPainter {
  const _StagePainter(this.palette, this.cloud, this.alp, this.open, this.firs);
  final Palette palette;

  /// How far the cloud has come, from 0 to 1.
  final double cloud;
  final bool alp;
  final bool open;
  final bool firs;

  static const _unit = Rect.fromLTWH(0, 0, 1, 1);

  @override
  void paint(Canvas canvas, Size size) {
    final sky = Sky.lerp(palette.clear, palette.overcast, cloud);
    final all = Offset.zero & size;
    final shape = RRect.fromRectAndRadius(
      all,
      const Radius.circular(Corner.stage),
    );
    paintShadows(canvas, shape, palette.shadowLow);
    canvas
      ..save()
      ..clipRRect(shape)
      ..save()
      // The light is drawn one unit large: over more than some 250 pixels a
      // graphics card that counts in small numbers ends it half way down, at
      // an edge.
      ..scale(size.width, size.height)
      ..drawRect(
        _unit,
        Paint()
          ..shader = LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            colors: [sky.top, sky.far],
            stops: const [0, 0.78],
          ).createShader(_unit),
      )
      ..restore();
    if (alp) _alp(canvas, size, sky);
    canvas
      ..restore()
      ..drawRRect(
        shape.deflate(0.5),
        Paint()
          ..color = palette.panelEdge
          ..style = PaintingStyle.stroke,
      );
    paintShine(canvas, shape.deflate(1), palette.panelShine);
  }

  void _alp(Canvas canvas, Size size, Sky sky) {
    _sun(canvas, size, sky);
    canvas
      ..save()
      ..translate(0, size.height * 0.2)
      // On a stage higher than wide only a part of them is seen, so that they
      // stay mountains and do not turn into needles.
      ..scale(
        max(size.width, size.height * 1.3) / 1000,
        size.height * 0.8 / 300,
      )
      ..drawPath(_far, Paint()..color = sky.ridge)
      ..drawPath(_snow, Paint()..color = sky.snow)
      ..drawPath(_near, Paint()..color = sky.ridgeNear);
    if (firs) {
      canvas.drawPath(
        _firs,
        Paint()
          ..color = Color.lerp(sky.ridgeNear, const Color(0xFF000000), 0.1)!,
      );
    }
    canvas.restore();
    if (cloud > 0) _cloud(canvas, size, sky);
  }

  /// Whether what stands in it leaves the corner of the sun little room.
  bool _small(Size size) => !open && size.width < 940;

  void _sun(Canvas canvas, Size size, Sky sky) {
    final small = _small(size);
    final radius = small ? 14.0 : 19.0;
    final at = small
        ? Offset(size.width - 24 - radius, 20 + radius)
        : Offset(size.width * 0.91 - radius, 34 + radius);
    double less(double clear, double grey) => clear + (grey - clear) * cloud;
    canvas
      ..drawCircle(
        at,
        radius + less(26, 10),
        Paint()
          ..color = sky.sun.withValues(alpha: less(0.55, 0.18))
          ..maskFilter = MaskFilter.blur(BlurStyle.normal, less(35, 20)),
      )
      ..drawCircle(
        at,
        radius + 10,
        Paint()..color = sky.sun.withValues(alpha: less(0.22, 0.12)),
      )
      ..drawCircle(at, radius, Paint()..color = sky.sun);
  }

  void _cloud(Canvas canvas, Size size, Sky sky) {
    final small = _small(size);
    final scale = small ? 0.7 : 1.0;
    final right = small ? 22.0 : (size.width * 0.09 - 40).clamp(48, 400);
    canvas
      ..save()
      ..translate(size.width - right + 40 * (1 - cloud), small ? 16 : 30)
      ..scale(scale);
    final paint = Paint()..color = sky.cloud.withValues(alpha: 0.92 * cloud);
    const middle = Rect.fromLTWH(-132, 0, 132, 30);
    final path = Path();
    for (final part in [
      middle,
      middle.shift(const Offset(-52, 17)).deflate(2),
      middle.shift(const Offset(38, 19)).deflate(5),
    ]) {
      path.addRRect(
        RRect.fromRectAndRadius(part, Radius.circular(part.height / 2)),
      );
    }
    canvas
      ..drawPath(path, paint)
      ..restore();
  }

  @override
  bool shouldRepaint(_StagePainter old) =>
      palette != old.palette ||
      cloud != old.cloud ||
      alp != old.alp ||
      open != old.open ||
      firs != old.firs;
}
