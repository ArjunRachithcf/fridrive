import 'dart:math';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/tokens.dart';

/// How long ago a Version may be at most to lie in a band, oldest band first.
/// All Versions are kept, so the bands say when, not how many are.
const _bands = <(String, int share)>[
  ('Older', 15),
  ('Last 30 days', 20),
  ('Last 7 days', 30),
  ('Today', 35),
];

int _bandOf(int ms, DateTime now) {
  final date = DateTime.fromMillisecondsSinceEpoch(ms);
  final days = DateTime.utc(
    now.year,
    now.month,
    now.day,
  ).difference(DateTime.utc(date.year, date.month, date.day)).inDays;
  return days <= 0
      ? 3
      : days < 7
      ? 2
      : days < 30
      ? 1
      : 0;
}

/// A File's Versions as dots on a line, oldest first: a slider to the
/// keyboard and to a screen reader.
class TimeLine extends StatefulWidget {
  const TimeLine({
    super.key,
    required this.versions,
    required this.at,
    required this.now,
    required this.words,
    required this.onPick,
    required this.onEnter,
  });

  final List<VersionEntry> versions;

  /// Which is picked.
  final int at;
  final DateTime now;

  /// What a screen reader says of the one at this place.
  final String Function(int at) words;
  final void Function(int at) onPick;
  final VoidCallback onEnter;

  @override
  State<TimeLine> createState() => _TimeLineState();
}

class _TimeLineState extends State<TimeLine>
    with SingleTickerProviderStateMixin {
  final _scroll = ScrollController();
  late final _grow = AnimationController(
    vsync: this,
    duration: Motion.spring,
    value: 1,
  );
  var _focused = false;
  var _places = const <double>[];

  /// The least room of a dot, so that each can be told apart and hit.
  static const _each = 22.0;

  @override
  void initState() {
    super.initState();
    _reveal();
  }

  @override
  void didUpdateWidget(TimeLine old) {
    super.didUpdateWidget(old);
    if (old.at == widget.at && old.versions.length == widget.versions.length) {
      return;
    }
    MediaQuery.disableAnimationsOf(context)
        ? _grow.value = 1
        : _grow.forward(from: 0);
    _reveal();
  }

  @override
  void dispose() {
    _scroll.dispose();
    _grow.dispose();
    super.dispose();
  }

  /// Brings the one picked into sight, where not all fit.
  void _reveal() => WidgetsBinding.instance.addPostFrameCallback((_) {
    if (!mounted || !_scroll.hasClients || widget.at >= _places.length) return;
    final view = _scroll.position;
    final x = _places[widget.at];
    if (x < view.pixels + _each ||
        x > view.pixels + view.viewportDimension - _each) {
      _scroll.jumpTo(
        (x - view.viewportDimension / 2).clamp(0, view.maxScrollExtent),
      );
    }
  });

  void _go(int to) {
    if (to >= 0 && to < widget.versions.length && to != widget.at) {
      widget.onPick(to);
    }
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent) return KeyEventResult.ignored;
    switch (event.logicalKey) {
      case LogicalKeyboardKey.arrowLeft:
        _go(widget.at - 1);
      case LogicalKeyboardKey.arrowRight:
        _go(widget.at + 1);
      case LogicalKeyboardKey.home:
        _go(0);
      case LogicalKeyboardKey.end:
        _go(widget.versions.length - 1);
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is KeyDownEvent) widget.onEnter();
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  void _pickNear(double x) {
    var near = 0;
    for (var i = 1; i < _places.length; i++) {
      if ((_places[i] - x).abs() < (_places[near] - x).abs()) near = i;
    }
    _go(near);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final scaler = MediaQuery.textScalerOf(context);
    final last = widget.versions.length - 1;
    final style = Type.smallest.copyWith(fontSize: 11.5, color: palette.fg3);
    return LayoutBuilder(
      builder: (context, room) {
        const gap = 4.0;
        // Never back to an older band: the clocks of two Devices may differ.
        var band = 0;
        final inBand = [
          for (final version in widget.versions)
            band = max(band, _bandOf(version.recordedMs, widget.now)),
        ];
        final counts = [
          for (var b = 0; b < _bands.length; b++)
            inBand.where((other) => other == b).length,
        ];
        final least = [
          for (final count in counts) max(count * _each, scaler.scale(76)),
        ];
        final rest = max(
          0.0,
          room.maxWidth -
              gap * (_bands.length - 1) -
              least.reduce((a, b) => a + b),
        );
        final widths = [
          for (final (b, (_, share)) in _bands.indexed)
            least[b] + rest * share / 100,
        ];
        final starts = [0.0];
        for (final width in widths) {
          starts.add(starts.last + width + gap);
        }
        final reached = List.filled(_bands.length, 0);
        _places = [
          for (final b in inBand)
            starts[b] + widths[b] * (reached[b]++ + 0.5) / counts[b],
        ];
        final whole = starts.last - gap;
        return Semantics(
          slider: true,
          label: 'Versions',
          value: widget.words(widget.at),
          increasedValue: widget.at < last ? widget.words(widget.at + 1) : null,
          decreasedValue: widget.at > 0 ? widget.words(widget.at - 1) : null,
          onIncrease: widget.at < last ? () => _go(widget.at + 1) : null,
          onDecrease: widget.at > 0 ? () => _go(widget.at - 1) : null,
          excludeSemantics: true,
          child: Focus(
            autofocus: true,
            onKeyEvent: _key,
            onFocusChange: (focused) => setState(() => _focused = focused),
            child: CustomPaint(
              foregroundPainter:
                  _focused &&
                      FocusManager.instance.highlightMode ==
                          FocusHighlightMode.traditional
                  ? FocusRing(palette.accent)
                  : null,
              child: SingleChildScrollView(
                controller: _scroll,
                scrollDirection: Axis.horizontal,
                child: SizedBox(
                  width: max(whole, room.maxWidth),
                  child: Column(
                    children: [
                      MouseRegion(
                        cursor: SystemMouseCursors.click,
                        child: GestureDetector(
                          behavior: HitTestBehavior.opaque,
                          onTapUp: (tap) => _pickNear(tap.localPosition.dx),
                          child: CustomPaint(
                            size: const Size(double.infinity, 40),
                            painter: _LinePainter(
                              _grow,
                              palette,
                              starts,
                              widths,
                              _places,
                              widget.at,
                            ),
                          ),
                        ),
                      ),
                      const SizedBox(height: 8),
                      Row(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          for (final (b, (label, _)) in _bands.indexed) ...[
                            if (b > 0) const SizedBox(width: gap),
                            SizedBox(
                              width: widths[b],
                              child: Center(
                                child: Text(
                                  label,
                                  textAlign: TextAlign.center,
                                  style: style,
                                ),
                              ),
                            ),
                          ],
                        ],
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}

class _LinePainter extends CustomPainter {
  _LinePainter(
    this.grow,
    this.palette,
    this.starts,
    this.widths,
    this.places,
    this.at,
  ) : super(repaint: grow);

  final Animation<double> grow;
  final Palette palette;
  final List<double> starts;
  final List<double> widths;
  final List<double> places;
  final int at;

  @override
  void paint(Canvas canvas, Size size) {
    final colors = [
      palette.track,
      palette.track,
      palette.cardHi,
      palette.accentSoft,
    ];
    for (final (b, width) in widths.indexed) {
      canvas.drawRRect(
        RRect.fromRectAndRadius(
          Rect.fromLTWH(starts[b], 18, width, 4),
          const Radius.circular(2),
        ),
        Paint()..color = colors[b],
      );
    }
    void dot(int i, double across, Color color) {
      final center = Offset(places[i], 20);
      canvas
        ..drawCircle(center, across / 2, Paint()..color = palette.window)
        ..drawCircle(center, across / 2 - 2, Paint()..color = color);
    }

    for (var i = 0; i < places.length; i++) {
      if (i != at) {
        dot(i, 14, i == places.length - 1 ? palette.green : palette.fg2);
      }
    }
    if (at >= places.length) return;
    final across = 14 + 10 * Motion.over.transform(grow.value);
    canvas.drawCircle(
      Offset(places[at], 20),
      across / 2 + 4,
      Paint()..color = palette.accentSoft,
    );
    dot(at, across, at == places.length - 1 ? palette.green : palette.accentBg);
  }

  @override
  bool shouldRepaint(_LinePainter old) => true;
}
