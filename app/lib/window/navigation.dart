import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../look/glass.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'section.dart';
import 'status_line.dart';

/// The glass navigation: the mark, the sections, and how the Agent is.
class Navigation extends StatelessWidget {
  const Navigation({
    super.key,
    required this.section,
    required this.status,
    required this.onPick,
    required this.windowButtons,
    required this.flows,
  });

  final Section section;
  final StatusLine status;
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
    child: Glass(
      radius: Corner.navigation,
      padding: const EdgeInsets.symmetric(vertical: 14, horizontal: 10),
      // Scrolls where large text leaves no room; the status then follows the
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
      if (windowButtons) const SizedBox(height: 12 + 18),
      const Padding(
        padding: EdgeInsets.symmetric(horizontal: 6),
        child: _Wordmark(),
      ),
      const SizedBox(height: 18),
      for (final each in Section.values) ...[
        if (each == Section.devices) const SizedBox(height: 12),
        _Row(
          section: each,
          selected: each == section,
          onPick: () => onPick(each),
        ),
        const SizedBox(height: 1),
      ],
      const SizedBox(height: 18),
      ...space,
      _Status(status, onPick: () => onPick(Section.week)),
    ],
  );
}

class _Wordmark extends StatelessWidget {
  const _Wordmark();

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
            style: Type.wordmark,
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
    required this.onPick,
  });

  final Section section;
  final bool selected;
  final VoidCallback onPick;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final built = section.until == null;
    return Pressable(
      label: built ? section.label : '${section.label}, not built yet',
      selected: selected,
      onPress: onPick,
      child: AnimatedContainer(
        duration: MediaQuery.disableAnimationsOf(context)
            ? Duration.zero
            : Motion.quick,
        constraints: const BoxConstraints(minHeight: 34),
        padding: const EdgeInsets.symmetric(horizontal: 10),
        decoration: BoxDecoration(
          color: selected
              ? palette.accentSoft
              : palette.accentSoft.withValues(alpha: 0),
          borderRadius: BorderRadius.circular(Corner.row),
        ),
        child: Row(
          children: [
            ShapeIcon(section.icon),
            const SizedBox(width: 9),
            Expanded(
              child: Text(
                section.label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: selected ? Type.strong : null,
              ),
            ),
            if (!built)
              Text(
                'not yet',
                // The quietest is too quiet on a picked row.
                style: Type.smallest.copyWith(
                  color: selected ? palette.fg2 : palette.fg3,
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _Status extends StatefulWidget {
  const _Status(this.status, {required this.onPick});

  final StatusLine status;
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
              StatusDot(status.tone),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  status.short,
                  style: Type.small.copyWith(
                    color: Look.of(context).palette.fg3,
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
