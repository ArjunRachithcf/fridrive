import 'dart:math';

import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';

import '../agent/wire.dart';
import '../look/tokens.dart';
import 'file_parts.dart';

/// A File's Versions as sheets one behind the other: the one picked in front,
/// older ones behind and above it, newer ones gone past the eye. Dragging down
/// or scrolling back goes to older ones. The line of time does the same by
/// keyboard, and says it to a screen reader.
class Deck extends StatefulWidget {
  const Deck({
    super.key,
    required this.versions,
    required this.at,
    required this.says,
    required this.onPick,
    this.faded = false,
  });

  final List<VersionEntry> versions;

  /// Which is picked.
  final int at;

  /// What the sheet of one says under its name.
  final String Function(VersionEntry version) says;
  final void Function(int at) onPick;

  /// Whether the File is in the Trash.
  final bool faded;

  static const height = 352.0;
  static const _width = 208.0;

  /// How far off the eye is, and how much further each older sheet lies.
  static const _eye = 900.0;
  static const _step = 120.0;

  @override
  State<Deck> createState() => _DeckState();
}

class _DeckState extends State<Deck> {
  /// Where a drag began, and what was picked then.
  double? _from;
  var _fromAt = 0;
  var _scrolled = 0.0;

  int get _last => widget.versions.length - 1;

  void _go(int to) {
    final at = to.clamp(0, _last);
    if (at != widget.at) widget.onPick(at);
  }

  void _wheel(PointerSignalEvent event) {
    if (event is! PointerScrollEvent) return;
    final by = event.scrollDelta.dy;
    // At either end the page scrolls on.
    if (by == 0 || (by > 0 ? widget.at == 0 : widget.at == _last)) return;
    GestureBinding.instance.pointerSignalResolver.register(event, (_) {
      if (by.sign != _scrolled.sign) _scrolled = 0;
      _scrolled += by;
      if (_scrolled.abs() < 40) return;
      _scrolled = 0;
      _go(widget.at - by.sign.toInt());
    });
  }

  @override
  Widget build(BuildContext context) => ExcludeSemantics(
    child: Listener(
      onPointerSignal: _wheel,
      child: MouseRegion(
        cursor: _last > 0 ? SystemMouseCursors.resizeUpDown : MouseCursor.defer,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onVerticalDragStart: _last == 0
              ? null
              : (drag) {
                  _from = drag.localPosition.dy;
                  _fromAt = widget.at;
                },
          onVerticalDragUpdate: _last == 0
              ? null
              : (drag) => _go(
                  _fromAt - ((drag.localPosition.dy - _from!) / 34).round(),
                ),
          child: SizedBox(
            height: Deck.height,
            child: MediaQuery.withClampedTextScaling(
              maxScaleFactor: 1.4,
              child: TweenAnimationBuilder(
                tween: Tween<double>(end: widget.at.toDouble()),
                duration: MediaQuery.disableAnimationsOf(context)
                    ? Duration.zero
                    : Motion.move,
                curve: Motion.out,
                builder: (context, at, _) => LayoutBuilder(
                  builder: (context, room) => Stack(
                    clipBehavior: Clip.none,
                    children: [
                      // The furthest first, as the nearer hide it.
                      for (
                        var n = max(0, (at - 4.99).ceil());
                        n <= min(_last, (at + 0.99).floor());
                        n++
                      )
                        _sheet(n, n - at, room.maxWidth),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    ),
  );

  /// The one at [n], [off] from the one in front.
  Widget _sheet(int n, double off, double room) {
    final version = widget.versions[n];
    final (down, near, opacity) = off <= 0
        ? (off * 26, off * Deck._step, 1 + off * 0.2)
        : (off * 90, off * 220, 1 - off);
    final width = min(Deck._width, room);
    final height = width / 0.74;
    final scale = Deck._eye / (Deck._eye - near);
    // As seen by an eye over the middle of the deck, a third down.
    const over = Deck.height * 0.3;
    final top = Deck.height - 18 - height + down;
    return Positioned(
      key: ValueKey(version.id),
      left: (room - width) / 2,
      top: over + (top - over) * scale,
      child: Transform.scale(
        scale: scale,
        alignment: Alignment.topCenter,
        child: Opacity(
          opacity: opacity.clamp(0, 1),
          child: GestureDetector(
            onTap: () => _go(n),
            child: Sheet(
              version.path,
              width: width,
              says: widget.says(version),
              faded: widget.faded,
            ),
          ),
        ),
      ),
    );
  }
}
