import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/glass.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'devices.dart';
import 'history.dart';
import 'notice.dart';
import 'search.dart';
import 'review.dart';
import 'section.dart';
import 'status_line.dart';
import 'this_week.dart';
import 'work.dart';

/// The page of a section. Those not built yet say so.
class SectionPage extends StatelessWidget {
  const SectionPage({
    super.key,
    required this.section,
    required this.state,
    required this.line,
    required this.now,
    required this.calls,
    required this.work,
    this.fills = false,
    this.below = 40,
  });

  final Section section;
  final AgentState state;
  final StatusLine line;
  final DateTime now;
  final AgentCalls calls;
  final Work work;

  /// Whether it is as high as the window, and does not scroll as a whole.
  final bool fills;

  /// The room left under it.
  final double below;

  @override
  Widget build(BuildContext context) => Padding(
    padding: EdgeInsets.fromLTRB(20, 22, 30, below),
    child: switch ((section, usable(state))) {
      (Section.search, final live?) => SearchPage(
        work: work,
        live: live,
        now: now,
        fills: fills,
      ),
      (Section.history, final live?) => HistoryPage(
        work: work,
        live: live,
        now: now,
      ),
      (Section.review, final live?) => ReviewScreen(
        work: work,
        live: live,
        now: now,
      ),
      (Section.devices, final live?) => DevicesPage(
        work: work,
        live: live,
        now: now,
      ),
      _ => _titled(context),
    },
  );

  /// What is live with a Library whose Files can be looked at.
  static Live? usable(AgentState state) => switch (state) {
    final Live live
        when live.status.health != Health.noLibrary &&
            live.status.health != Health.stopped =>
      live,
    _ => null,
  };

  Widget _titled(BuildContext context) {
    // As in the design, the place that cannot be used stands at the top.
    final away = section == Section.week
        ? line.notices.where((n) => n.place != null).firstOrNull
        : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Wrap(
          alignment: WrapAlignment.spaceBetween,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 10,
          runSpacing: 8,
          children: [
            Semantics(
              header: true,
              child: Text(section.label, style: Type.title),
            ),
            if (away != null) _Away(away),
          ],
        ),
        const SizedBox(height: 16),
        if (section == Section.week)
          ThisWeek(
            state: state,
            line: line,
            now: now,
            calls: calls,
            onPick: work.showHistory,
            onGo: work.go,
          )
        else
          // Not built yet, or nothing to show while the Agent is not there.
          _Words(
            key: ValueKey(section),
            section.until == null
                ? line.headline
                : '${section.label} is not in this app yet',
            [?section.until, if (section.until == null) ...line.details],
          ),
      ],
    );
  }
}

class _Words extends StatelessWidget {
  const _Words(this.title, this.details, {super.key});
  final String title;
  final List<String> details;

  @override
  Widget build(BuildContext context) => Glass(
    radius: Corner.mainCard,
    padding: const EdgeInsets.fromLTRB(24, 22, 24, 12),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(title, style: Type.headline),
        for (final detail in details) ...[
          const SizedBox(height: 4),
          Text(detail, style: TextStyle(color: Look.of(context).palette.fg2)),
        ],
        const SizedBox(height: 4),
        const Herd(home: 2),
      ],
    ),
  );
}

class _Away extends StatelessWidget {
  const _Away(this.notice);
  final Notice notice;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final trouble = notice.tone == Tone.trouble;
    return Semantics(
      label: '${notice.place} cannot be used',
      excludeSemantics: true,
      child: PillBox(
        color: trouble ? palette.redSoft : palette.amberSoft,
        height: 32,
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            StatusDot(notice.tone),
            const SizedBox(width: 8),
            Flexible(
              child: Text(
                notice.place!,
                style: Type.note.copyWith(
                  color: palette.of(notice.tone),
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
