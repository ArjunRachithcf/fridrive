import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'history.dart';
import 'notice.dart';
import 'search.dart';
import 'section.dart';
import 'work.dart';

/// Files: those a search finds, those in the Trash, and the Versions of one.
class FilesPage extends StatelessWidget {
  const FilesPage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
    required this.fills,
  });

  final Work work;
  final Live live;
  final DateTime now;

  /// Whether it has the height of the window, and does not lie in a page that
  /// scrolls.
  final bool fills;

  @override
  Widget build(BuildContext context) {
    final view = work.files;
    final body = SwapIn(
      key: ValueKey(view),
      child: switch (view) {
        FilesView.library => SearchPage(
          work: work,
          live: live,
          now: now,
          fills: fills,
        ),
        FilesView.trash => TrashList(work: work, now: now),
        FilesView.versions => VersionsCard(work: work, live: live, now: now),
      },
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // The design shows no title here, but one is there to be read.
        Semantics(
          header: true,
          label: Section.files.label,
          child: const SizedBox(width: 1, height: 1),
        ),
        if (view == FilesView.versions)
          Align(
            alignment: Alignment.centerLeft,
            child: WordButton(
              work.behind == FilesView.trash
                  ? 'Back to the Trash'
                  : 'All files',
              icon: Shapes.left,
              quiet: true,
              onPress: work.leaveVersions,
            ),
          )
        else
          Wrap(
            spacing: 12,
            runSpacing: 8,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Tabs(
                const ['Library', 'Trash'],
                at: view == FilesView.trash ? 1 : 0,
                onPick: (at) => work.showFiles(
                  at == 1 ? FilesView.trash : FilesView.library,
                ),
              ),
              if (view == FilesView.library) _Count(work),
            ],
          ),
        const SizedBox(height: 12),
        fills ? Expanded(child: body) : body,
      ],
    );
  }
}

/// How many the search found.
class _Count extends StatelessWidget {
  const _Count(this.work);
  final Work work;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: work.found,
    builder: (context, _) {
      final found = work.found;
      return ExcludeSemantics(
        child: Text(
          // With none to show, the page itself says so.
          found.files.isEmpty || (!found.current && found.failure != null)
              ? ''
              : !found.current
              ? 'Looking…'
              : '${found.more ? 'More than ' : ''}'
                    '${counted(found.files.length, 'file')} found',
          style: Type.small.copyWith(color: Look.of(context).palette.muted),
        ),
      );
    },
  );
}
