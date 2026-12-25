import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'notice.dart';
import 'places.dart';
import 'section.dart';
import 'status_line.dart';

/// The floating sidebar: the mark, the sections, and how the Agent is.
class Navigation extends StatelessWidget {
  const Navigation({
    super.key,
    required this.section,
    required this.status,
    required this.questions,
    required this.places,
    required this.asking,
    required this.onPick,
    required this.windowButtons,
    required this.flows,
  });

  final Section section;
  final StatusLine status;

  /// How many wait to be answered.
  final int questions;

  /// Those with Copies, and how many Devices ask to join them.
  final List<Place> places;
  final int asking;
  final void Function(Section) onPick;

  /// Whether the window's own buttons lie on top, as on a Mac.
  final bool windowButtons;

  /// Whether it is as high as what it holds, in a page that scrolls, and not
  /// as high as the window.
  final bool flows;

  @override
  Widget build(BuildContext context) => Semantics(
    container: true,
    explicitChildNodes: true,
    label: 'FriDrive sections',
    child: Surface(
      padding: const EdgeInsets.fromLTRB(12, 18, 12, 12),
      // Scrolls where large text leaves no room; the state then follows the
      // sections instead of lying at the bottom.
      child: flows
          ? _rows(const [])
          : CustomScrollView(
              slivers: [
                SliverFillRemaining(
                  hasScrollBody: false,
                  child: _rows(const [Spacer()]),
                ),
              ],
            ),
    ),
  );

  Widget _rows(List<Widget> space) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      if (windowButtons) const SizedBox(height: 26),
      const Padding(
        padding: EdgeInsets.symmetric(horizontal: 8),
        child: _Name(),
      ),
      const SizedBox(height: 18),
      for (final each in Section.values) ...[
        _Row(
          section: each,
          selected: each == section,
          waiting: each == Section.questions ? questions : 0,
          onPick: () => onPick(each),
        ),
        const SizedBox(height: 2),
      ],
      const SizedBox(height: 16),
      ...space,
      _Status(status, places, asking, onPick: () => onPick(Section.week)),
    ],
  );
}

class _Name extends StatelessWidget {
  const _Name();

  @override
  Widget build(BuildContext context) => Semantics(
    label: 'FriDrive',
    excludeSemantics: true,
    child: const Row(
      children: [
        Mark(),
        SizedBox(width: 10),
        Flexible(
          child: Text.rich(
            TextSpan(
              children: [
                TextSpan(
                  text: 'Fri',
                  style: TextStyle(fontWeight: FontWeight.w700),
                ),
                TextSpan(text: 'Drive'),
              ],
            ),
            style: Type.name,
            maxLines: 1,
            softWrap: false,
            overflow: TextOverflow.fade,
          ),
        ),
      ],
    ),
  );
}

class _Row extends StatelessWidget {
  const _Row({
    required this.section,
    required this.selected,
    required this.waiting,
    required this.onPick,
  });

  final Section section;
  final bool selected;

  /// How many questions wait there.
  final int waiting;
  final VoidCallback onPick;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Pressable(
      label: [
        section.label,
        if (waiting > 0) counted(waiting, 'question'),
      ].join(', '),
      selected: selected,
      onPress: onPick,
      fill: selected ? palette.selected : null,
      hover: selected ? palette.selected : null,
      child: Container(
        constraints: const BoxConstraints(minHeight: 38),
        padding: const EdgeInsets.symmetric(horizontal: 10),
        child: Row(
          children: [
            ShapeIcon(section.icon, color: selected ? palette.accent : null),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                section.label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: selected ? Type.strong : null,
              ),
            ),
            if (waiting > 0)
              Container(
                constraints: const BoxConstraints(minWidth: 20, minHeight: 20),
                padding: const EdgeInsets.symmetric(horizontal: 6),
                decoration: BoxDecoration(
                  color: palette.accent,
                  borderRadius: BorderRadius.circular(Corner.pill),
                ),
                child: Center(
                  widthFactor: 1,
                  heightFactor: 1,
                  child: Text(
                    grouped(waiting),
                    style: Type.tiny.copyWith(
                      color: palette.onAccent,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _Status extends StatefulWidget {
  const _Status(this.status, this.places, this.asking, {required this.onPick});

  final StatusLine status;
  final List<Place> places;
  final int asking;
  final VoidCallback onPick;

  @override
  State<_Status> createState() => _StatusState();
}

class _StatusState extends State<_Status> {
  @override
  void didUpdateWidget(_Status old) {
    super.didUpdateWidget(old);
    // Read out when it changes, wherever the person is. Said outright, as
    // Flutter's engine takes no live region on Linux.
    if (widget.status.short != old.status.short) {
      SemanticsService.sendAnnouncement(
        View.of(context),
        widget.status.short,
        TextDirection.ltr,
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final status = widget.status;
    return Semantics(
      container: true,
      child: Pressable(
        label: 'State: ${status.short}',
        onPress: widget.onPick,
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 8, horizontal: 10),
          child: Row(
            children: [
              if (widget.places.isNotEmpty) ...[
                _Stack(widget.places, widget.asking),
                const SizedBox(width: 10),
              ],
              ToneMark(status.tone, size: 14),
              const SizedBox(width: 6),
              Expanded(
                child: Text(
                  status.short,
                  style: Type.small.copyWith(
                    fontWeight: FontWeight.w600,
                    height: 1.3,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// The places as a small stack of drives with the chalet on top: filled when
/// FriDrive can use it now, with a blue light while it has Copies to make,
/// hollow when it cannot, and dashed when it only asks to join. The words
/// beside it say what matters of that.
class _Stack extends StatelessWidget {
  const _Stack(this.places, this.asking);
  final List<Place> places;
  final int asking;

  /// The most there is room for.
  static const _most = 6;

  @override
  Widget build(BuildContext context) {
    final drives = [
      for (final place in places)
        !place.usable
            ? _Drive.out
            : place.toMake > 0
            ? _Drive.busy
            : _Drive.on,
      for (var n = 0; n < asking; n++) _Drive.asks,
    ].take(_most).toList();
    return CustomPaint(
      size: Size(28, (12 + drives.length * 10) * 0.7),
      painter: _StackPainter(drives, Look.of(context).palette),
    );
  }
}

enum _Drive { on, busy, out, asks }

class _StackPainter extends CustomPainter {
  const _StackPainter(this.drives, this.palette);
  final List<_Drive> drives;
  final Palette palette;

  @override
  void paint(Canvas canvas, Size size) {
    final ink = palette.ink;
    canvas.scale(size.width / 40);
    canvas
      ..save()
      ..translate(20, 11.5)
      ..scale(0.25);
    drawChalet(canvas, ink);
    canvas.restore();
    final edge = Paint()
      ..color = ink
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.5;
    for (final (n, drive) in drives.indexed) {
      final top = 12.0 + n * 10;
      final box = RRect.fromLTRBR(
        1,
        top,
        39,
        top + 7,
        const Radius.circular(2.5),
      );
      final filled = drive == _Drive.on || drive == _Drive.busy;
      if (filled) canvas.drawRRect(box, Paint()..color = ink);
      if (drive == _Drive.asks) {
        for (final line in (Path()..addRRect(box)).computeMetrics()) {
          for (var at = 0.0; at < line.length; at += 5) {
            canvas.drawPath(line.extractPath(at, at + 3), edge);
          }
        }
      } else {
        canvas.drawRRect(box, edge);
      }
      canvas.drawCircle(
        Offset(5.5, top + 3.5),
        1.5,
        Paint()
          ..color = drive == _Drive.busy
              ? palette.slabLight
              : filled
              ? palette.window
              : ink,
      );
    }
  }

  @override
  bool shouldRepaint(_StackPainter old) => true;
}
