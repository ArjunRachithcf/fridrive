import 'dart:math';

import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/surface.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'notice.dart';
import 'places.dart';

/// The picture of the Library: the Devices on one side, the other places with
/// Copies on the other, and lines between. It says the same as the lists
/// under it, and is left out where it would be too narrow to read.
class DevicesMap extends StatefulWidget {
  const DevicesMap(this.live, this.places, {super.key, required this.asking});
  final Live live;

  /// How many Devices ask to join.
  final int asking;

  /// Every Device and Store.
  final List<Place> places;

  @override
  State<DevicesMap> createState() => _DevicesMapState();
}

/// How a line looks, and the circle at its end.
enum _Line {
  well,

  /// Something goes along it now.
  moving,

  /// Not used now, and nothing is wrong.
  still,
  waiting,
  down,

  /// Of a Device that only asks to join.
  asking,
}

class _Node {
  const _Node(this.icon, this.name, this.says, this.line);
  final Path icon;
  final String name;
  final String says;
  final _Line line;
}

class _DevicesMapState extends State<DevicesMap>
    with SingleTickerProviderStateMixin {
  late final _flow = AnimationController(vsync: this, duration: Motion.travel);

  @override
  void dispose() {
    _flow.dispose();
    super.dispose();
  }

  /// Left and right of it in its card.
  static const _inset = 14.0;

  static _Line _line(Place place) => switch (place) {
    Place(moving: true) => _Line.moving,
    Place(tone: Tone.good) => _Line.well,
    Place(tone: Tone.waiting) => _Line.waiting,
    Place(tone: Tone.trouble) => _Line.down,
    _ => _Line.still,
  };

  @override
  Widget build(BuildContext context) {
    final names = Names(widget.live);
    final self = widget.live.self;
    final devices = [
      for (final place in widget.places)
        if (place.device case final key?)
          _Node(
            Shapes.device,
            names.called(key),
            key == self ? 'this device' : place.short,
            _line(place),
          ),
      for (var n = 0; n < widget.asking; n++)
        _Node(Shapes.device, 'A device', 'asks to join', _Line.asking),
    ];
    final stores = [
      for (final place in widget.places)
        if (place.device == null)
          _Node(
            place.store?.kind == StoreKind.localDisk
                ? Shapes.disk
                : Shapes.cloud,
            place.name,
            place.short,
            _line(place),
          ),
      if (widget.places.every((p) => p.device != null))
        _Node(
          Shapes.folder,
          'No other place yet',
          'a disk or Proton Drive',
          _Line.asking,
        ),
    ];
    final flows =
        [...devices, ...stores].any((n) => n.line == _Line.moving) &&
        !MediaQuery.disableAnimationsOf(context);
    if (flows != _flow.isAnimating) flows ? _flow.repeat() : _flow.reset();

    String all(List<_Node> nodes) =>
        nodes.map((n) => '${n.name}, ${n.says}').join('; ');
    return LayoutBuilder(
      builder: (context, room) {
        final size = _Size(
          room.maxWidth - (_inset + 1) * 2,
          MediaQuery.textScalerOf(context),
          devices.length,
          stores.length,
        );
        if (size.tooNarrow) return const SizedBox.shrink();
        return Padding(
          padding: const EdgeInsets.only(top: 16),
          child: Surface(
            radius: Corner.panel,
            padding: const EdgeInsets.symmetric(
              vertical: 10,
              horizontal: _inset,
            ),
            child: Semantics(
              image: true,
              label: 'Devices: ${all(devices)}. Other places: ${all(stores)}.',
              excludeSemantics: true,
              child: SizedBox(
                height: size.height,
                child: Stack(
                  children: [
                    Positioned.fill(
                      child: RepaintBoundary(
                        child: CustomPaint(
                          painter: _LinesPainter(
                            _flow,
                            Look.of(context).palette,
                            size,
                            [for (final n in devices) n.line],
                            [for (final n in stores) n.line],
                          ),
                        ),
                      ),
                    ),
                    Positioned.fromRect(
                      rect: Rect.fromCircle(
                        center: size.hub,
                        radius: size.hubRadius,
                      ),
                      child: _Hub(size.hubRadius),
                    ),
                    for (final (i, node) in devices.indexed)
                      ..._node(size, size.device(i), node, right: false),
                    for (final (i, node) in stores.indexed)
                      ..._node(size, size.store(i), node, right: true),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }

  List<Widget> _node(_Size size, Offset at, _Node node, {required bool right}) {
    final under = !right && !size.small;
    final r = size.radius;
    return [
      Positioned.fromRect(
        rect: Rect.fromCircle(center: at, radius: r),
        child: _Circle(node, r),
      ),
      if (under)
        Positioned(
          left: 0,
          width: at.dx * 2,
          top: at.dy + r + 6,
          child: _Label(node, TextAlign.center),
        )
      else
        Positioned(
          left: right ? at.dx + r + 10 : 0,
          right: right ? 0 : size.width - at.dx + r + 10,
          top: at.dy - size.words / 2,
          height: size.words,
          child: _Label(node, right ? TextAlign.left : TextAlign.right),
        ),
    ];
  }
}

/// Where everything is, in a picture [width] wide.
class _Size {
  _Size(this.width, TextScaler text, this.devices, this.stores)
    : words = text.scale(12.5) * 1.45 + text.scale(11.5) * 1.45 + 2,
      small = devices > 4 || stores > 4 || width < text.scale(700),
      tooNarrow = width < text.scale(460);

  final double width;
  final int devices;
  final int stores;

  /// The height of a name and what is said under it.
  final double words;

  /// Whether there are too many, or too little room, for the circles of the
  /// design.
  final bool small;
  final bool tooNarrow;

  double get radius => small ? 16 : 31;
  double get hubRadius => small ? 34 : 46;

  double get _deviceStep => small ? _smallStep : max(100, words + 62 + 16);
  double get _storeStep => small ? _smallStep : max(82, words + 10);
  double get _smallStep => max(42, words + 8);

  late final height = max(
    max(devices * _deviceStep, stores * _storeStep),
    hubRadius * 2 + 20,
  );

  Offset get hub => Offset(width / 2, height / 2);

  /// As far from the edge as its words need.
  double get _words => small ? width * 0.27 : 140;

  Offset device(int i) => Offset(
    _words,
    height / 2 +
        (i - (devices - 1) / 2) * _deviceStep -
        (small ? 0 : words / 2),
  );

  Offset store(int i) => Offset(
    width - (small ? _words : max(width * 0.24, 200)),
    height / 2 + (i - (stores - 1) / 2) * _storeStep,
  );
}

class _LinesPainter extends CustomPainter {
  _LinesPainter(this.flow, this.palette, this.size, this.devices, this.stores)
    : super(repaint: flow);
  final Animation<double> flow;
  final Palette palette;
  final _Size size;
  final List<_Line> devices;
  final List<_Line> stores;

  @override
  void paint(Canvas canvas, Size _) {
    for (final (i, line) in devices.indexed) {
      _draw(canvas, size.device(i), line, 1);
    }
    for (final (i, line) in stores.indexed) {
      _draw(canvas, size.store(i), line, -1);
    }
  }

  /// From the circle at [end], [way] to the middle.
  void _draw(Canvas canvas, Offset end, _Line line, int way) {
    final from = end + Offset(way * (size.radius + 3), 0);
    final to = size.hub - Offset(way * size.hubRadius, 0);
    final middle = (from.dx + to.dx) / 2;
    final path = Path()
      ..moveTo(from.dx, from.dy)
      ..cubicTo(middle, from.dy, middle, to.dy, to.dx, to.dy);
    final (on, off) = switch (line) {
      _Line.well || _Line.moving => (4.0, 8.0),
      _Line.waiting || _Line.down => (3.0, 7.0),
      _Line.still || _Line.asking => (2.0, 6.0),
    };
    final paint = Paint()
      ..color = _colour(palette, line)
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2
      ..strokeCap = StrokeCap.round;
    for (final metric in path.computeMetrics()) {
      // Towards the middle from a Device, and out from it to a Store.
      final moved = line == _Line.moving ? way * flow.value * (on + off) : 0;
      for (var at = moved - (on + off); at < metric.length; at += on + off) {
        if (at + on <= 0) continue;
        canvas.drawPath(
          metric.extractPath(max(0, at.toDouble()), at + on),
          paint,
        );
      }
    }
  }

  @override
  bool shouldRepaint(_LinesPainter old) => true;
}

Color _colour(Palette palette, _Line line) => switch (line) {
  _Line.well => palette.good,
  _Line.moving => palette.accent,
  _Line.waiting => palette.warn,
  _Line.down => palette.bad,
  _Line.still || _Line.asking => palette.muted,
};

class _Hub extends StatelessWidget {
  const _Hub(this.radius);
  final double radius;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return DecoratedBox(
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        color: palette.panelSolid,
        border: Border.all(color: palette.edge),
      ),
      child: Center(child: Mark(size: radius * 60 / 46)),
    );
  }
}

class _Circle extends StatelessWidget {
  const _Circle(this.node, this.radius);
  final _Node node;
  final double radius;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return CustomPaint(
      painter: _CirclePainter(
        palette.panelSolid,
        _colour(palette, node.line),
        dashed: node.line == _Line.asking,
      ),
      child: Center(
        child: ShapeIcon(
          node.icon,
          size: radius > 20 ? 24 : 16,
          color: node.line == _Line.asking ? palette.muted : palette.text,
        ),
      ),
    );
  }
}

class _CirclePainter extends CustomPainter {
  _CirclePainter(this.fill, this.ring, {required this.dashed});
  final Color fill;
  final Color ring;
  final bool dashed;

  @override
  void paint(Canvas canvas, Size size) {
    final all = Offset.zero & size;
    canvas.drawOval(all, Paint()..color = fill);
    final paint = Paint()
      ..color = ring
      ..style = PaintingStyle.stroke
      ..strokeWidth = dashed
          ? 1
          : size.width > 40
          ? 3
          : 2;
    if (!dashed) return canvas.drawOval(all, paint);
    const step = 9.0;
    final turn = 2 * pi / (size.width / 2 * 2 * pi / step).round();
    for (var at = 0.0; at < 2 * pi - 0.01; at += turn) {
      canvas.drawArc(all, at, turn * 4 / step, false, paint);
    }
  }

  @override
  bool shouldRepaint(_CirclePainter old) =>
      fill != old.fill || ring != old.ring || dashed != old.dashed;
}

class _Label extends StatelessWidget {
  const _Label(this.node, this.align);
  final _Node node;
  final TextAlign align;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final grave = node.line == _Line.down;
    return Column(
      mainAxisSize: MainAxisSize.min,
      mainAxisAlignment: MainAxisAlignment.center,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          node.name,
          textAlign: align,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: Type.small.copyWith(color: palette.muted),
        ),
        Text(
          node.says,
          textAlign: align,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: TextStyle(
            fontSize: 11.5,
            color: grave ? palette.bad : palette.muted,
            fontWeight: grave ? FontWeight.w600 : null,
          ),
        ),
      ],
    );
  }
}
