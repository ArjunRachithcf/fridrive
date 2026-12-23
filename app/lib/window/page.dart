import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../look/glass.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'notice.dart';
import 'section.dart';
import 'status_line.dart';
import 'this_week.dart';

/// The page of a section. Those not built yet say so.
class SectionPage extends StatelessWidget {
  const SectionPage({
    super.key,
    required this.section,
    required this.state,
    required this.line,
    required this.now,
    required this.readShort,
  });

  final Section section;
  final AgentState state;
  final StatusLine line;
  final DateTime now;
  final ReadShort readShort;

  @override
  Widget build(BuildContext context) {
    final until = section.until;
    // As in the design, the place that cannot be used stands at the top.
    final away = until == null
        ? line.notices.where((n) => n.place != null).firstOrNull
        : null;
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 22, 30, 40),
      child: Column(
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
          if (until == null)
            ThisWeek(state: state, line: line, now: now, readShort: readShort)
          else
            Glass(
              radius: Corner.mainCard,
              padding: const EdgeInsets.fromLTRB(24, 22, 24, 12),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Text(
                    '${section.label} is not in this app yet',
                    style: Type.headline,
                  ),
                  const SizedBox(height: 4),
                  Text(
                    until,
                    style: TextStyle(color: Look.of(context).palette.fg2),
                  ),
                  const SizedBox(height: 4),
                  Herd(key: ValueKey(section), home: 2),
                ],
              ),
            ),
        ],
      ),
    );
  }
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
