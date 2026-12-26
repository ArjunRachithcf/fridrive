import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/tokens.dart';

const _day = Duration.millisecondsPerDay;

/// The bands of the line, oldest first. All Versions are kept, so they say
/// when it was, and not how many are.
const _bands = ['Older', 'Last 30 days', 'Last 24 hours'];

/// The band of a Version saved [age] ago, and how far along it that is, from
/// 0 to 1.
(int, double) _placeOf(int age) {
  if (age <= _day) return (2, 1 - max(0, age) / _day);
  if (age <= 30 * _day) return (1, 1 - (age - _day) / (29 * _day));
  // Months and years take less and less room.
  return (0, 1 - min(1, log(age / (30 * _day)) / log(30)));
}

/// A File's Versions as marks on a line, oldest first, with a knob on the one
/// picked: a slider to the keyboard and to a screen reader.
class TimeLine extends StatefulWidget {
  const TimeLine({
    super.key,
    required this.versions,
    required this.at,
    required this.now,
    required this.words,
    required this.onPick,
    required this.onEnter,
    this.focus,
  });

  final List<VersionEntry> versions;

  /// Which is picked.
  final int at;
  final DateTime now;

  /// What a screen reader says of the one at this place.
  final String Function(int at) words;
  final void Function(int at) onPick;
  final VoidCallback onEnter;
  final FocusNode? focus;

  @override
  State<TimeLine> createState() => _TimeLineState();
}

class _TimeLineState extends State<TimeLine> {
  final _scroll = ScrollController();
  var _focused = false;
  var _dragging = false;
  var _places = const <double>[];
  var _starts = const <double>[];

  /// What they were laid out for: as a File can have thousands of Versions,
  /// not again for each one gone to.
  (List<VersionEntry>, DateTime, double, double)? _laidFor;

  /// The least room of a mark, so that each can be told apart and hit.
  static const _each = 22.0;

  /// Between the ends of the track and the first and last mark.
  static const _inset = 24.0;
  static const _high = 48.0;

  @override
  void initState() {
    super.initState();
    _reveal();
  }

  @override
  void didUpdateWidget(TimeLine old) {
    super.didUpdateWidget(old);
    if (old.at != widget.at || old.versions.length != widget.versions.length) {
      _reveal();
    }
  }

  @override
  void dispose() {
    _scroll.dispose();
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
      case LogicalKeyboardKey.arrowLeft || LogicalKeyboardKey.arrowDown:
        _go(widget.at - 1);
      case LogicalKeyboardKey.arrowRight || LogicalKeyboardKey.arrowUp:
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

  void _drag(bool dragging) => setState(() => _dragging = dragging);

  /// Where the bands start and the marks lie, in [room]: by when each was
  /// saved, but no two so near that one hides the other.
  (List<double>, List<double>) _lay(double room, double least) {
    // Never back to an older band: the clocks of two Devices may differ.
    var band = 0;
    final now = widget.now.millisecondsSinceEpoch;
    final marks = [
      for (final version in widget.versions)
        switch (_placeOf(now - version.recordedMs)) {
          (final its, final part) when its >= band => (band = its, part),
          _ => (band, 0.0),
        },
    ];
    final widths = [
      for (var b = 0; b < _bands.length; b++)
        max(
          max(least, (room - 2 * _inset) / _bands.length),
          (marks.where((mark) => mark.$1 == b).length + 1) * _each,
        ),
    ];
    final starts = [_inset];
    for (final width in widths) {
      starts.add(starts.last + width);
    }
    final places = List.filled(marks.length, 0.0);
    for (final (b, width) in widths.indexed) {
      final from = marks.indexWhere((mark) => mark.$1 == b);
      if (from < 0) continue;
      final to = marks.lastIndexWhere((mark) => mark.$1 == b);
      var least = starts[b] + _each / 2;
      for (var i = from; i <= to; i++) {
        final its = starts[b] + _each / 2 + marks[i].$2 * (width - _each);
        places[i] = max(least, its);
        least = places[i] + _each;
      }
      var most = starts[b + 1] - _each / 2;
      for (var i = to; i >= from && places[i] > most; i--) {
        places[i] = most;
        most -= _each;
      }
    }
    return (starts, places);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final scaler = MediaQuery.textScalerOf(context);
    final still = MediaQuery.disableAnimationsOf(context);
    final last = widget.versions.length - 1;
    return LayoutBuilder(
      builder: (context, room) {
        final laid = (
          widget.versions,
          widget.now,
          room.maxWidth,
          scaler.scale(96),
        );
        if (laid != _laidFor) {
          _laidFor = laid;
          final (starts, places) = _lay(laid.$3, laid.$4);
          _starts = starts;
          _places = places;
        }
        final starts = _starts, places = _places;
        final ring =
            _focused &&
            FocusManager.instance.highlightMode ==
                FocusHighlightMode.traditional;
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
            focusNode: widget.focus,
            onKeyEvent: _key,
            onFocusChange: (focused) => setState(() => _focused = focused),
            child: SingleChildScrollView(
              controller: _scroll,
              scrollDirection: Axis.horizontal,
              // So that the light of the knob is not cut off.
              clipBehavior: starts.last + _inset > room.maxWidth + 1
                  ? Clip.hardEdge
                  : Clip.none,
              child: SizedBox(
                width: starts.last + _inset,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Padding(
                      padding: const EdgeInsets.only(left: _inset),
                      child: IntrinsicHeight(
                        child: Row(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            for (final (b, label) in _bands.indexed)
                              Container(
                                width: starts[b + 1] - starts[b],
                                padding: const EdgeInsets.fromLTRB(6, 0, 4, 8),
                                decoration: BoxDecoration(
                                  border: Border(
                                    left: BorderSide(color: palette.panelEdge),
                                  ),
                                ),
                                child: Text(
                                  label,
                                  style: Type.tiny.copyWith(
                                    color: palette.muted,
                                    fontWeight: FontWeight.w400,
                                  ),
                                ),
                              ),
                          ],
                        ),
                      ),
                    ),
                    MouseRegion(
                      cursor: _dragging
                          ? SystemMouseCursors.grabbing
                          : SystemMouseCursors.click,
                      child: GestureDetector(
                        behavior: HitTestBehavior.opaque,
                        onTapDown: (tap) => _pickNear(tap.localPosition.dx),
                        onHorizontalDragStart: (drag) {
                          _drag(true);
                          _pickNear(drag.localPosition.dx);
                        },
                        onHorizontalDragUpdate: (drag) =>
                            _pickNear(drag.localPosition.dx),
                        onHorizontalDragEnd: (_) => _drag(false),
                        onHorizontalDragCancel: () => _drag(false),
                        child: SizedBox(
                          height: _high,
                          child: Stack(
                            clipBehavior: Clip.none,
                            children: [
                              Positioned.fill(
                                child: CustomPaint(
                                  painter: _TrackPainter(palette, places),
                                ),
                              ),
                              AnimatedPositioned(
                                duration: still ? Duration.zero : Motion.quick,
                                curve: Motion.out,
                                left: places[widget.at] - 18,
                                top: _high / 2 - 18,
                                child: AnimatedScale(
                                  scale: _dragging ? 1.12 : 1,
                                  duration: still
                                      ? Duration.zero
                                      : Motion.quick,
                                  curve: Motion.spring,
                                  child: CustomPaint(
                                    size: const Size.square(36),
                                    painter: _KnobPainter(palette),
                                    foregroundPainter: ring
                                        ? FocusRing(palette.text, radius: 18)
                                        : null,
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}

class _TrackPainter extends CustomPainter {
  const _TrackPainter(this.palette, this.places);
  final Palette palette;
  final List<double> places;

  @override
  void paint(Canvas canvas, Size size) {
    final track = RRect.fromRectAndRadius(
      Offset.zero & size,
      Radius.circular(size.height / 2),
    );
    canvas
      ..drawRRect(track, Paint()..color = palette.well)
      ..drawRRect(
        track.deflate(0.5),
        Paint()
          ..color = palette.edge
          ..style = PaintingStyle.stroke,
      );
    // Only those in sight, of what may be thousands.
    final seen = canvas.getLocalClipBounds();
    for (final x in places) {
      if (x < seen.left - 9 || x > seen.right + 9) continue;
      final center = Offset(x, size.height / 2);
      canvas
        ..drawCircle(center, 9, Paint()..color = palette.panelSolid)
        ..drawCircle(center, 6, Paint()..color = palette.text);
    }
  }

  @override
  bool shouldRepaint(_TrackPainter old) =>
      palette != old.palette || !listEquals(places, old.places);
}

class _KnobPainter extends CustomPainter {
  const _KnobPainter(this.palette);
  final Palette palette;

  @override
  void paint(Canvas canvas, Size size) {
    final center = size.center(Offset.zero);
    canvas
      ..drawCircle(
        center + const Offset(0, 6),
        18,
        Paint()
          ..color = palette.accent.withValues(alpha: 0.4)
          ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 7),
      )
      ..drawCircle(
        center,
        22,
        Paint()..color = palette.accent.withValues(alpha: 0.24),
      )
      ..drawCircle(center, 18, Paint()..color = palette.accent)
      ..drawCircle(center, 6, Paint()..color = palette.onAccent);
  }

  @override
  bool shouldRepaint(_KnobPainter old) => palette != old.palette;
}
