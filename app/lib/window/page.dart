import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import 'file_parts.dart';
import 'files_page.dart';
import 'places_page.dart';
import 'questions.dart';
import 'rules.dart';
import 'section.dart';
import 'status_line.dart';
import 'this_week.dart';
import 'window_state.dart';
import 'work.dart';

/// The page of a section.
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
  });

  final Section section;
  final AgentState state;
  final StatusLine line;
  final DateTime now;
  final AgentCalls calls;
  final Work work;

  /// Whether it is as high as the window, and does not scroll as a whole.
  final bool fills;

  @override
  Widget build(BuildContext context) => SwapIn(
    key: ValueKey(section),
    child: switch ((section, usable(state))) {
      (Section.files, final live?) => FilesPage(
        work: work,
        live: live,
        now: now,
        fills: fills,
      ),
      (Section.questions, final live?) => QuestionsPage(
        work: work,
        live: live,
        now: now,
      ),
      (Section.places, final live?) => PlacesPage(
        work: work,
        live: live,
        now: now,
      ),
      (Section.rules, final live?) => RulesPage(
        work: work,
        live: live,
        now: now,
      ),
      (Section.week, final live?) => ThisWeek(
        live: live,
        line: line,
        now: now,
        calls: calls,
        onPick: work.showHistory,
        onGo: work.go,
        onPlace: work.showPlace,
        onUnreached: () => work.showFiles(FilesView.unreached),
      ),
      // There is nothing to show while the Agent or the Library is not there.
      _ => WindowState(state: state, line: line),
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
}
