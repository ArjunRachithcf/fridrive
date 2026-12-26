import 'package:flutter/widgets.dart';

import '../look/field.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'files.dart';

/// The keys that find a File or something to do, from everywhere.
String get findKeys => isMac ? '⌘K' : 'Ctrl K';

/// What stands over every section: the way to find a File or something to
/// do, and under Files the search itself.
class FindBar extends StatelessWidget {
  const FindBar({super.key, required this.search, required this.onFind});

  /// The search, where the section shown is of Files.
  final FileSearch? search;
  final VoidCallback onFind;

  static const _most = 520.0;
  static const label = 'Find a file, or something to do';

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    if (search case final search?) {
      // The way to clear the field comes right after it, though it is there
      // only later.
      return FocusTraversalGroup(
        child: Row(
          children: [
            Flexible(
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: _most),
                child: _SearchField(search),
              ),
            ),
            const SizedBox(width: 12),
            Pressable(
              label: 'Do something',
              radius: Corner.pill,
              onPress: onFind,
              child: Container(
                constraints: const BoxConstraints(minHeight: 40),
                padding: const EdgeInsets.symmetric(horizontal: 14),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      'Do something',
                      style: TextStyle(color: palette.muted),
                    ),
                    const SizedBox(width: 8),
                    Keys(findKeys),
                  ],
                ),
              ),
            ),
          ],
        ),
      );
    }
    return Align(
      alignment: Alignment.centerLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: _most),
        child: Pressable(
          label: label,
          radius: Corner.panel,
          onPress: onFind,
          child: Surface(
            edge: palette.edge,
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: _FieldRow(
              keys: findKeys,
              child: Text(
                label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(color: palette.muted),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The sign of a search, what is typed, and the keys that lead there.
class _FieldRow extends StatelessWidget {
  const _FieldRow({required this.keys, this.clear, required this.child});
  final String keys;

  /// Takes away what is typed, where something is.
  final Widget? clear;
  final Widget child;

  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: const BoxConstraints(minHeight: 40),
    child: Row(
      children: [
        ShapeIcon(Shapes.search, color: Look.of(context).palette.muted),
        const SizedBox(width: 8),
        Expanded(child: child),
        const SizedBox(width: 8),
        ?clear,
        ExcludeSemantics(child: Keys(keys)),
      ],
    ),
  );
}

class _SearchField extends StatelessWidget {
  const _SearchField(this.search);
  final FileSearch search;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return ListenableBuilder(
      listenable: search.focus,
      builder: (context, child) => CustomPaint(
        foregroundPainter: search.focus.hasFocus
            ? FocusRing(palette.accent, radius: Corner.panel)
            : null,
        child: child,
      ),
      child: MouseRegion(
        cursor: SystemMouseCursors.text,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: search.focus.requestFocus,
          child: Surface(
            edge: palette.edge,
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: _FieldRow(
              keys: '/',
              clear: ListenableBuilder(
                listenable: search.text,
                builder: (context, _) => search.text.text.isEmpty
                    ? const SizedBox.shrink()
                    : Padding(
                        padding: const EdgeInsets.only(right: 4),
                        child: Pressable(
                          label: 'Clear the search',
                          radius: Corner.mark,
                          onPress: () {
                            search.text.clear();
                            search.focus.requestFocus();
                          },
                          child: SizedBox.square(
                            dimension: 28,
                            child: Center(
                              child: ShapeIcon(
                                Shapes.cross,
                                size: 13,
                                color: palette.text,
                              ),
                            ),
                          ),
                        ),
                      ),
              ),
              child: Focus(
                canRequestFocus: false,
                skipTraversal: true,
                onKeyEvent: (node, event) =>
                    search.onKey?.call(node, event) ?? KeyEventResult.ignored,
                // Enter opens a File, and typing goes on.
                child: Field(
                  label: 'Search files by name or folder',
                  placeholder: 'Type a part of a file’s name, or of its folder',
                  text: search.text,
                  focus: search.focus,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
