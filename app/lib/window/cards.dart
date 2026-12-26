/// The cards of a page, and how they stand together.
library;

import 'package:flutter/widgets.dart';

import '../look/balanced.dart';
import '../look/tokens.dart';
import 'notice.dart';
import 'status_line.dart';

/// Whether there is no room for two cards beside each other.
bool stacked(BuildContext context, BoxConstraints room) =>
    room.maxWidth < MediaQuery.textScalerOf(context).scale(700);

/// Words that matter, on a ground of their [tone].
class Callout extends StatelessWidget {
  const Callout(this.tone, this.child, {super.key});
  final Tone tone;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Container(
      margin: const EdgeInsets.only(bottom: 10),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: tone == Tone.trouble ? palette.badSoft : palette.warnSoft,
        borderRadius: BorderRadius.circular(Corner.control),
      ),
      child: Marked(tone, child: child),
    );
  }
}

/// The rounded box of a pill.
class PillBox extends StatelessWidget {
  const PillBox({super.key, required this.color, required this.child});
  final Color color;
  final Widget child;

  @override
  Widget build(BuildContext context) => Container(
    constraints: const BoxConstraints(minHeight: 36),
    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
    decoration: BoxDecoration(
      color: color,
      borderRadius: BorderRadius.circular(Corner.pill),
      border: Border.all(color: Look.of(context).palette.panelEdge),
    ),
    child: Align(widthFactor: 1, heightFactor: 1, child: child),
  );
}

/// The large line that leads a field.
class BigLine extends StatelessWidget {
  const BigLine(this.text, {super.key, this.small = 330});
  final String text;

  /// It is smaller in less room than this.
  final double small;

  @override
  Widget build(BuildContext context) => Semantics(
    header: true,
    child: LayoutBuilder(
      builder: (context, room) => Balanced(
        text,
        style: room.maxWidth < small
            ? Type.big.copyWith(fontSize: 34, letterSpacing: 34 * -0.038)
            : Type.big,
      ),
    ),
  );
}
