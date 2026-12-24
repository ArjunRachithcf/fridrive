import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/glass.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'files.dart';
import 'notice.dart';
import 'this_week.dart' show PillBox;
import 'work.dart';

bool get _isMac => defaultTargetPlatform == TargetPlatform.macOS;

/// Search: the Files whose name or folder holds what is typed, and beside
/// them the one picked.
class SearchPage extends StatefulWidget {
  const SearchPage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
    required this.fills,
  });

  final Work work;
  final Live live;
  final DateTime now;

  /// Whether it has the height of the window and scrolls its results by
  /// itself, and does not lie in a page that scrolls.
  final bool fills;

  @override
  State<SearchPage> createState() => _SearchPageState();
}

class _SearchPageState extends State<SearchPage> {
  late final _text = TextEditingController(text: widget.work.found.query);
  final _field = FocusNode();
  final _results = FocusNode();
  final _shown = GlobalKey();
  var _columns = 1;

  Found get _found => widget.work.found;
  Picked get _picked => widget.work.picked;
  String? _answered;

  @override
  void initState() {
    super.initState();
    _answered = _found.answered;
    _found.addListener(_follow);
    _text.addListener(() => _found.ask(_text.text));
    // Where typing goes, once this is shown.
    _field.requestFocus();
  }

  @override
  void dispose() {
    _found.removeListener(_follow);
    _text.dispose();
    _field.dispose();
    _results.dispose();
    super.dispose();
  }

  /// With another answer, its first File is the one picked; read again, the
  /// one picked stays, wherever it went.
  void _follow() {
    final files = _found.files;
    if (_found.answered != _answered) {
      _answered = _found.answered;
      _picked.pick(files.firstOrNull?.id);
      if (_found.query.isNotEmpty && _found.current) {
        _say(
          files.isEmpty
              ? 'Nothing found'
              : _found.more
              ? 'More than ${counted(files.length, 'file')} found'
              : '${counted(files.length, 'file')} found',
        );
      }
    } else if (_picked.id == null && files.isNotEmpty) {
      _picked.pick(files.first.id);
    }
  }

  void _say(String words) => SemanticsService.sendAnnouncement(
    View.of(context),
    words,
    TextDirection.ltr,
  );

  int get _at => _found.files.indexWhere((file) => file.id == _picked.id);

  void _pick(int at) {
    final file = _found.files[at];
    _picked.pick(file.id);
    _say(_words(file, widget.now));
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final shown = _shown.currentContext;
      if (shown == null || !shown.mounted) return;
      for (final policy in const [
        ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
        ScrollPositionAlignmentPolicy.keepVisibleAtStart,
      ]) {
        Scrollable.ensureVisible(shown, alignmentPolicy: policy);
      }
    });
  }

  /// Moves on by [step] Files, if there is one there. From the field, down
  /// goes into the results.
  KeyEventResult _move(int step) {
    final count = _found.files.length;
    if (count == 0) return KeyEventResult.ignored;
    final at = _at;
    if (at < 0) {
      _pick(0);
    } else if (step < 0 && at + step < 0) {
      if (step < -1 || _columns == 1) _field.requestFocus();
    } else {
      // Down from the last row but one, where the last is short.
      final to = min(at + step, count - 1);
      if (to != at &&
          (step == 1 || to ~/ _columns != at ~/ _columns || step < 0)) {
        _pick(to);
      }
      if (step > 0 && at + step >= count && _found.more) _found.showMore();
    }
    return KeyEventResult.handled;
  }

  KeyEventResult _fieldKey(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent || _text.value.isComposingRangeValid) {
      return KeyEventResult.ignored;
    }
    switch (event.logicalKey) {
      case LogicalKeyboardKey.arrowDown when _found.files.isNotEmpty:
        _results.requestFocus();
        return _move(_columns);
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is KeyDownEvent) _open();
      case LogicalKeyboardKey.escape when _text.text.isNotEmpty:
        _text.clear();
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  KeyEventResult _resultsKey(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent || !node.hasPrimaryFocus) {
      return KeyEventResult.ignored;
    }
    switch (event.logicalKey) {
      case LogicalKeyboardKey.arrowDown:
        return _move(_columns);
      case LogicalKeyboardKey.arrowUp:
        return _move(-_columns);
      case LogicalKeyboardKey.arrowRight:
        return _move(1);
      case LogicalKeyboardKey.arrowLeft:
        return _move(-1);
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is KeyDownEvent) _open();
      case LogicalKeyboardKey.escape:
        _field.requestFocus();
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  /// Opens the File picked, if it is on this Device: Enter does nothing
  /// that changes anything. Not while what is shown answers less than was
  /// typed: it may not be the one meant.
  void _open() {
    if (_picked.file?.onDisk case final path? when _found.current) {
      widget.work.operations.open(path);
    }
  }

  void _showInFolder() {
    if (_picked.file?.onDisk case final path? when _found.current) {
      widget.work.operations.show(path);
    }
  }

  @override
  Widget build(BuildContext context) {
    final work = widget.work;
    return CallbackShortcuts(
      bindings: {
        SingleActivator(
          LogicalKeyboardKey.keyR,
          meta: _isMac,
          control: !_isMac,
        ): _showInFolder,
      },
      child: ListenableBuilder(
        listenable: Listenable.merge([_found, _picked, work.operations]),
        builder: (context, _) {
          final files = _found.files;
          final file = _picked.file;
          final entry = _at < 0 ? null : files[_at];
          final aside = files.isEmpty || _picked.id == null
              ? null
              : _Aside(
                  key: const ValueKey('picked'),
                  id: _picked.id!,
                  path: file?.path ?? entry?.path,
                  file: file,
                  gone: _picked.gone,
                  failed: _picked.failure != null && file == null,
                  live: widget.live,
                  now: widget.now,
                  work: work,
                  small: !widget.fills,
                );
          final results = files.isEmpty ? _none() : _grid(files);
          final field = _Field(
            text: _text,
            focus: _field,
            onKey: _fieldKey,
            count: _found.query.isEmpty
                ? ''
                : !_found.current
                ? '…'
                : '${grouped(files.length)}${_found.more ? '+' : ''}',
          );
          return FocusTraversalGroup(
            policy: OrderedTraversalPolicy(),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                // The design shows no title here, but one is there to be read.
                Semantics(
                  header: true,
                  label: 'Search',
                  child: const SizedBox(width: 1, height: 1),
                ),
                _part(1, field),
                const SizedBox(height: 14),
                if (!widget.fills) ...[
                  // What is picked first, or it would lie under every result.
                  if (aside != null) ...[
                    _part(2, aside),
                    const SizedBox(height: 16),
                  ],
                  _part(3, results),
                ] else
                  Expanded(
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Expanded(
                          flex: 3,
                          child: SingleChildScrollView(
                            child: _part(2, results),
                          ),
                        ),
                        if (aside != null) ...[
                          const SizedBox(width: 12),
                          Expanded(flex: 2, child: _part(3, aside)),
                        ],
                      ],
                    ),
                  ),
              ],
            ),
          );
        },
      ),
    );
  }

  /// Tab goes from one part to the next as they are shown, and not as they
  /// were built.
  Widget _part(double order, Widget child) => FocusTraversalOrder(
    order: NumericFocusOrder(order),
    child: FocusTraversalGroup(child: child),
  );

  Widget _none() {
    final query = _found.query;
    final (title, details) = switch (_found) {
      _ when query.isEmpty => (
        'Type a part of a file’s name, or of its folder',
        [
          'The names of ${counted(widget.live.status.files, 'file')} are '
              'searched, on all your devices, not what is in them.',
        ],
      ),
      Found(failure: _?) => (
        'FriDrive did not answer this search',
        const ['It is asked again as soon as something changes.'],
      ),
      Found(current: false) => ('Looking…', const <String>[]),
      _ => (
        'Nothing found',
        [
          'No file has “$query” in its name or folder. What is in files is '
              'not searched.',
        ],
      ),
    };
    return Glass(
      quiet: true,
      radius: Corner.card,
      padding: const EdgeInsets.symmetric(vertical: 28, horizontal: 20),
      child: Column(
        children: [
          Text(title, textAlign: TextAlign.center, style: Type.cardTitle),
          for (final detail in details) ...[
            const SizedBox(height: 4),
            Text(
              detail,
              textAlign: TextAlign.center,
              style: TextStyle(color: Look.of(context).palette.fg2),
            ),
          ],
          if (_found.failure != null) ...[
            const SizedBox(height: 12),
            WordButton('Try again', main: true, onPress: _found.refresh),
          ],
        ],
      ),
    );
  }

  Widget _grid(List<FileEntry> files) => LayoutBuilder(
    builder: (context, room) {
      const gap = 12.0;
      final least = MediaQuery.textScalerOf(context).scale(150).clamp(150, 260);
      // Room around for the ring of the one picked.
      final width = room.maxWidth - 8;
      _columns = max(1, (width + gap) ~/ (least + gap));
      final each = (width - gap * (_columns - 1)) / _columns;
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Focus(
            focusNode: _results,
            onKeyEvent: _resultsKey,
            child: ListenableBuilder(
              listenable: _results,
              builder: (context, _) => Semantics(
                container: true,
                explicitChildNodes: true,
                label: 'Files found',
                child: Padding(
                  padding: const EdgeInsets.all(4),
                  child: Wrap(
                    spacing: gap,
                    runSpacing: gap,
                    children: [
                      for (final (at, file) in files.indexed)
                        SizedBox(
                          key: ValueKey(file.id),
                          width: each,
                          child: KeyedSubtree(
                            key: file.id == _picked.id ? _shown : null,
                            child: _Result(
                              file,
                              now: widget.now,
                              picked: file.id == _picked.id,
                              focused:
                                  file.id == _picked.id &&
                                  _results.hasPrimaryFocus &&
                                  FocusManager.instance.highlightMode ==
                                      FocusHighlightMode.traditional,
                              onPick: () {
                                _results.requestFocus();
                                _pick(at);
                              },
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ),
          ),
          if (_found.failure != null)
            Padding(
              padding: const EdgeInsets.only(top: 12, left: 4),
              child: Text(
                'FriDrive did not answer the last time. What is shown may be '
                'out of date.',
                style: Type.note.copyWith(color: Look.of(context).palette.fg2),
              ),
            ),
          if (_found.more)
            Padding(
              padding: const EdgeInsets.fromLTRB(4, 12, 4, 4),
              child: Align(
                alignment: Alignment.centerLeft,
                child: WordButton(
                  _found.reading ? 'Reading…' : 'Show more',
                  label: 'Show more files found',
                  radius: Corner.pill,
                  height: 36,
                  onPress: _found.showMore,
                ),
              ),
            ),
        ],
      );
    },
  );
}

/// The first thing to do with [file]; none if nothing can be done with it
/// here.
(String, VoidCallback)? _firstOf(FileVersions file, Live live, Work work) {
  final newest = file.versions.lastOrNull;
  final can = Possible(file, live);
  if (file.onDisk case final path?) {
    return ('Open', () => work.operations.open(path));
  }
  if (newest == null || work.operations.busy(file.id)) return null;
  if (can.trashed) {
    return can.here(newest)
        ? ('Put back', () => work.putBack(file.id, file.path))
        : null;
  }
  return can.copy(newest)
      ? ('Get a copy', () => work.copy(file, newest))
      : null;
}

String _words(FileEntry file, DateTime now) => [
  nameOf(file.path),
  'in ${folderNameOf(file.path)}',
  if (file.changedMs case final ms?) 'changed ${mid(shortDay(ms, now))}',
  if (file.trashedMs != null)
    'in the Trash'
  else if (file.placeholder)
    'not on this device',
].join(', ');

class _Field extends StatefulWidget {
  const _Field({
    required this.text,
    required this.focus,
    required this.onKey,
    required this.count,
  });

  final TextEditingController text;
  final FocusNode focus;
  final FocusOnKeyEventCallback onKey;
  final String count;

  @override
  State<_Field> createState() => _FieldState();
}

class _FieldState extends State<_Field>
    implements TextSelectionGestureDetectorBuilderDelegate {
  @override
  final editableTextKey = GlobalKey<EditableTextState>();
  @override
  bool get forcePressEnabled => false;
  @override
  bool get selectionEnabled => true;

  late final _gestures = TextSelectionGestureDetectorBuilder(delegate: this);

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final style = DefaultTextStyle.of(context).style
        .copyWith(fontSize: 18, height: 1.3);
    return ListenableBuilder(
      listenable: widget.focus,
      builder: (context, child) => CustomPaint(
        painter: widget.focus.hasFocus
            ? Halo(palette.accentSoft, radius: 26, width: 4)
            : null,
        child: DecoratedBox(
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(26),
            border: widget.focus.hasFocus
                ? Border.all(color: palette.accent, width: 1.5)
                : null,
          ),
          position: DecorationPosition.foreground,
          child: child,
        ),
      ),
      child: MouseRegion(
        cursor: SystemMouseCursors.text,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.focus.requestFocus,
          child: Glass(
            radius: 26,
            padding: const EdgeInsets.fromLTRB(17, 4, 9, 4),
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 42),
              child: Row(
                children: [
                  ShapeIcon(Shapes.search, size: 19),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Semantics(
                      label: 'Search files by name or folder',
                      child: Focus(
                        canRequestFocus: false,
                        skipTraversal: true,
                        onKeyEvent: widget.onKey,
                        child: _gestures.buildGestureDetector(
                          behavior: HitTestBehavior.translucent,
                          child: EditableText(
                            key: editableTextKey,
                            controller: widget.text,
                            focusNode: widget.focus,
                            style: style,
                            cursorColor: palette.accent,
                            backgroundCursorColor: palette.fg3,
                            selectionColor: palette.accentBg.withValues(
                              alpha: 0.4,
                            ),
                            rendererIgnoresPointer: true,
                            autocorrect: false,
                            enableSuggestions: false,
                            // Enter opens a File, and typing goes on.
                            onEditingComplete: () {},
                          ),
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 12),
                  Padding(
                    padding: const EdgeInsets.only(right: 6),
                    child: ExcludeSemantics(
                      child: Text(
                        widget.count,
                        style: Type.small.copyWith(
                          color: palette.fg3,
                          fontFeatures: const [FontFeature.tabularFigures()],
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _Result extends StatelessWidget {
  const _Result(
    this.file, {
    required this.now,
    required this.picked,
    required this.focused,
    required this.onPick,
  });

  final FileEntry file;
  final DateTime now;
  final bool picked;
  final bool focused;
  final VoidCallback onPick;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final folder = folderNameOf(file.path);
    return Semantics(
      button: true,
      selected: picked,
      label: _words(file, now),
      onTap: onPick,
      excludeSemantics: true,
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: onPick,
          child: CustomPaint(
            painter: picked
                ? Halo(palette.accentSoft, radius: 16, width: 3)
                : null,
            foregroundPainter: focused
                ? FocusRing(palette.accent, radius: 13)
                : null,
            child: Container(
              padding: const EdgeInsets.fromLTRB(5, 5, 5, 9),
              decoration: BoxDecoration(
                color: picked ? palette.accentSoft : null,
                borderRadius: BorderRadius.circular(16),
                border: Border.all(
                  color: picked
                      ? palette.accent
                      : palette.accent.withValues(alpha: 0),
                ),
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Container(
                    height: 128,
                    decoration: BoxDecoration(
                      color: palette.cardHi,
                      borderRadius: BorderRadius.circular(12),
                    ),
                    child: Stack(
                      children: [
                        Center(child: Sheet(file.path)),
                        if (file.trashedMs != null)
                          const _Badge('In the Trash')
                        else if (file.placeholder)
                          const _Badge('Not here'),
                      ],
                    ),
                  ),
                  const SizedBox(height: 6),
                  Text(
                    nameOf(file.path),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Type.note.copyWith(fontWeight: FontWeight.w500),
                  ),
                  const SizedBox(height: 6),
                  Text(
                    [
                      if (file.changedMs case final ms?) shortDay(ms, now),
                      folder.substring(folder.lastIndexOf('/') + 1),
                    ].join(' · '),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Type.smallest.copyWith(
                      fontSize: 11.5,
                      color: palette.fg2,
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _Badge extends StatelessWidget {
  const _Badge(this.text);
  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Positioned(
      top: 7,
      left: 7,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 1),
        decoration: BoxDecoration(
          color: palette.window,
          borderRadius: BorderRadius.circular(Corner.pill),
        ),
        child: Text(
          text,
          style: Type.smallest.copyWith(fontWeight: FontWeight.w600),
        ),
      ),
    );
  }
}

/// The File picked: where it is, who holds it, and what to do with it.
class _Aside extends StatelessWidget {
  const _Aside({
    super.key,
    required this.id,
    required this.path,
    required this.file,
    required this.gone,
    required this.failed,
    required this.live,
    required this.now,
    required this.work,
    required this.small,
  });

  final String id;
  final WirePath? path;
  final FileVersions? file;
  final bool gone;
  final bool failed;
  final Live live;
  final DateTime now;
  final Work work;

  /// Whether there is no room for the large sheet.
  final bool small;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final path = this.path;
    final file = gone ? null : this.file;
    final newest = file?.versions.lastOrNull;
    final names = Names(live);
    final note = Type.note.copyWith(color: palette.fg2);
    final holders = newest?.stores;
    final where = switch (holders) {
      null => null,
      final ids when ids.isEmpty => 'No place with a whole copy is known.',
      final ids => switch (names.all(ids)) {
        '' => null,
        final places => 'Kept on $places.',
      },
    };
    return Semantics(
      container: true,
      explicitChildNodes: true,
      label: 'The file picked',
      child: Glass(
        radius: Corner.mainCard,
        padding: EdgeInsets.zero,
        child: ClipRRect(
          borderRadius: BorderRadius.circular(Corner.mainCard - 1),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (path != null && !small)
                Flexible(
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(maxHeight: 230 + 15),
                    child: Padding(
                      padding: const EdgeInsets.fromLTRB(15, 15, 15, 0),
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          color: palette.card,
                          borderRadius: BorderRadius.circular(16),
                        ),
                        child: Center(
                          child: Padding(
                            padding: const EdgeInsets.all(12),
                            child: FittedBox(
                              fit: BoxFit.scaleDown,
                              child: SwapIn(
                                key: ValueKey(id),
                                child: Transform.rotate(
                                  angle: -1.5 * pi / 180,
                                  child: Sheet(path, width: 150),
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              Padding(
                padding: const EdgeInsets.fromLTRB(15, 14, 15, 14),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    if (path != null) ...[
                      Text(
                        nameOf(path),
                        maxLines: 3,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(
                          fontSize: 16,
                          fontWeight: FontWeight.w700,
                          letterSpacing: -0.2,
                        ),
                      ),
                      const SizedBox(height: 6),
                      PathPill(folderNameOf(path)),
                    ],
                    if (gone)
                      _Line('It is no longer in your library.', note)
                    else if (failed)
                      _Line('FriDrive did not say more about it.', note),
                    if (file?.trashedMs case final ms?)
                      _Line(
                        'In the Trash since ${mid(moment(ms, now))}.',
                        note,
                      ),
                    if (newest != null) ...[
                      const SizedBox(height: 14),
                      Row(
                        children: [
                          Expanded(
                            child: Wrap(
                              spacing: 10,
                              runSpacing: 8,
                              children: [
                                for (final store in live.status.stores)
                                  if (holders?.contains(store.id) ?? false)
                                    HeldBy(store, names),
                              ],
                            ),
                          ),
                          const SizedBox(width: 10),
                          Pressable(
                            label: counted(file!.versions.length, 'version'),
                            radius: Corner.pill,
                            onPress: () => work.showHistory(id),
                            child: PillBox(
                              color: palette.card,
                              height: 30,
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  ShapeIcon(
                                    Shapes.history,
                                    size: 14,
                                    color: palette.fg,
                                  ),
                                  const SizedBox(width: 6),
                                  Text(
                                    grouped(file.versions.length),
                                    style: Type.note,
                                  ),
                                ],
                              ),
                            ),
                          ),
                        ],
                      ),
                      if (where != null) _Line(where, note),
                    ],
                  ],
                ),
              ),
              if (file != null) _foot(context, file),
            ],
          ),
        ),
      ),
    );
  }

  Widget _foot(BuildContext context, FileVersions file) {
    final palette = Look.of(context).palette;
    final first = _firstOf(file, live, work);
    final busy = work.operations.busy(id);
    if (first == null && file.onDisk == null && !busy) {
      return const SizedBox.shrink();
    }
    return Container(
      padding: const EdgeInsets.fromLTRB(14, 10, 12, 10),
      decoration: BoxDecoration(
        color: palette.card,
        border: Border(top: BorderSide(color: palette.line)),
      ),
      child: Wrap(
        alignment: WrapAlignment.end,
        spacing: 6,
        runSpacing: 6,
        children: [
          if (file.onDisk case final path?)
            WordButton(
              _isMac ? 'Show in Finder' : 'Show in folder',
              keys: _isMac ? '⌘R' : 'Ctrl R',
              onPress: () => work.operations.show(path),
            ),
          if (first case (final what, final go)?)
            WordButton(
              what,
              keys: file.onDisk == null ? null : '↵',
              main: true,
              onPress: go,
            )
          else if (busy)
            const WordButton('Being worked on', onPress: null),
        ],
      ),
    );
  }
}

class _Line extends StatelessWidget {
  const _Line(this.text, this.style);
  final String text;
  final TextStyle style;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 10),
    child: Text(text, style: style),
  );
}
