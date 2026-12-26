/// The cards of a page, and how they stand together.
library;

import 'package:flutter/widgets.dart';

import '../look/balanced.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'notice.dart';
import 'status_line.dart';

/// Two cards side by side as the design has them, or one under the other
/// where there is no room.
class Beside extends StatelessWidget {
  const Beside({
    super.key,
    required this.first,
    required this.second,
    this.wide = false,
  });
  final Widget? first;
  final Widget second;

  /// Whether it is [second] that is the wider one.
  final bool wide;

  /// Whether there is no room for them beside each other.
  static bool stacked(BuildContext context, BoxConstraints room) =>
      room.maxWidth < MediaQuery.textScalerOf(context).scale(700);

  @override
  Widget build(BuildContext context) {
    final first = this.first;
    if (first == null) return second;
    return LayoutBuilder(
      builder: (context, room) => stacked(context, room)
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [first, const SizedBox(height: 16), second],
            )
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(flex: wide ? 2 : 3, child: first),
                const SizedBox(width: 16),
                Expanded(flex: wide ? 3 : 2, child: second),
              ],
            ),
    );
  }
}

/// A card of a page, with its title.
class PageCard extends StatelessWidget {
  const PageCard({
    super.key,
    required this.title,
    this.inset = 20,
    required this.children,
  });
  final String title;

  /// Left and right of [children].
  final double inset;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Surface(
    padding: EdgeInsets.symmetric(vertical: 18, horizontal: inset),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          // Where the words below start, whatever is around those.
          padding: EdgeInsets.symmetric(horizontal: 20 - inset),
          child: Semantics(
            header: true,
            child: Text(title, style: Type.heading),
          ),
        ),
        for (final child in children) ...[const SizedBox(height: 12), child],
      ],
    ),
  );
}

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

/// The rounded box of a pill or a button.
class PillBox extends StatelessWidget {
  const PillBox({
    super.key,
    required this.color,
    this.height = 36,
    required this.child,
  });
  final Color color;

  /// The least it is high.
  final double height;
  final Widget child;

  @override
  Widget build(BuildContext context) => Container(
    constraints: BoxConstraints(minHeight: height),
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
