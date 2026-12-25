import 'package:flutter/widgets.dart';

import '../look/shapes.dart';
import '../look/tokens.dart';
import 'notice.dart';
import 'places.dart';
import 'status_line.dart';

/// The design's square for an icon.
class IconSquare extends StatelessWidget {
  const IconSquare(
    this.shape, {
    super.key,
    required this.size,
    required this.color,
    required this.ink,
  });
  final Path shape;
  final double size;
  final Color color;
  final Color ink;

  @override
  Widget build(BuildContext context) => Container(
    width: size,
    height: size,
    decoration: BoxDecoration(
      color: color,
      borderRadius: BorderRadius.circular(size * 0.28),
    ),
    child: Center(
      child: ShapeIcon(shape, size: size / 2, color: ink),
    ),
  );
}

/// A Device or a Store in a list: how it is, what is wrong with it, and what
/// can be done.
class PlaceRow extends StatelessWidget {
  const PlaceRow({
    super.key,
    required this.icon,
    required this.name,
    this.what,
    required this.place,
    required this.trouble,
    required this.buttons,
  });

  final Path icon;
  final String name;

  /// More to tell it from others by.
  final String? what;
  final Place place;
  final List<Notice> trouble;
  final List<Widget> buttons;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final quiet = Type.small.copyWith(color: palette.muted);
    final words = MergeSemantics(
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          IconSquare(
            icon,
            size: 34,
            color: palette.button,
            ink: palette.onButton,
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(name, style: Type.strong),
                if (what case final what?) Text(what, style: quiet),
                Marked(
                  place.tone,
                  style: quiet,
                  child: Text(place.says, style: quiet),
                ),
                for (final trouble in trouble) ...[
                  const SizedBox(height: 4),
                  Text(
                    trouble.title,
                    style: Type.small.copyWith(fontWeight: FontWeight.w600),
                  ),
                  for (final detail in trouble.details)
                    Text(detail, style: quiet),
                ],
              ],
            ),
          ),
        ],
      ),
    );
    final all = Wrap(spacing: 6, runSpacing: 6, children: buttons);
    return LayoutBuilder(
      builder: (context, room) =>
          room.maxWidth < MediaQuery.textScalerOf(context).scale(460)
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                words,
                if (buttons.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(left: 34, top: 2),
                    child: all,
                  ),
              ],
            )
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(child: words),
                const SizedBox(width: 12),
                all,
              ],
            ),
    );
  }
}
