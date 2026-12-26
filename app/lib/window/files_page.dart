import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/key_scroll.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'file_stage.dart';
import 'files.dart';
import 'found_list.dart';
import 'notice.dart';
import 'section.dart';
import 'work.dart';

/// Files: the Library, or what a search finds in it, or the Trash, or what is
/// out of reach; and beside it the File picked. Where there is no room for
/// both, the File opened takes the place of the list.
class FilesPage extends StatefulWidget {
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
  State<FilesPage> createState() => _FilesPageState();
}

class _FilesPageState extends State<FilesPage> {
  final _list = FocusNode();
  final _shown = {
    for (final view in FilesView.values) view: GlobalKey<FoundListState>(),
  };
  FoundListState? get _listed => _shown[_work.files]!.currentState;
  String? _answered;

  Work get _work => widget.work;
  Picked get _picked => _work.picked;
  FocusNode get _field => _work.search.focus;
  bool get _library => _work.files == FilesView.library;
  bool get _trash => _work.files == FilesView.trash;
  Found get _found => switch (_work.files) {
    FilesView.library => _work.found,
    FilesView.trash => _work.trash,
    FilesView.unreached => _work.unreached,
  };

  @override
  void initState() {
    super.initState();
    _answered = _work.found.answered;
    _work.found.addListener(_follow);
    _work.search.onKey = _fieldKey;
    // Once this is built, as it tells those that listen.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      _read();
      // Where typing goes, unless a File is looked at.
      if (!_work.opened.value && _library) _field.requestFocus();
    });
  }

  @override
  void didUpdateWidget(FilesPage old) {
    super.didUpdateWidget(old);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _read();
    });
  }

  @override
  void dispose() {
    _work.found.removeListener(_follow);
    if (_work.search.onKey == _fieldKey) _work.search.onKey = null;
    _list.dispose();
    super.dispose();
  }

  /// Reads what is listed, if it was not yet.
  void _read() {
    if (_found.answered == null && _found.failure == null) {
      _found.ask(_library ? _work.search.text.text : '');
    }
  }

  /// Says how much a search found, once it is answered.
  void _follow() {
    final found = _work.found;
    if (found.answered == _answered) return;
    _answered = found.answered;
    if (found.query.isEmpty || !found.current) return;
    SemanticsService.sendAnnouncement(
      View.of(context),
      found.files.isEmpty ? 'Nothing found' : '${_many(found)} found',
      TextDirection.ltr,
    );
  }

  static String _many(Found found) =>
      '${found.more ? 'More than ' : ''}${counted(found.files.length, 'file')}';

  static final _folderKeys = SingleActivator(
    LogicalKeyboardKey.keyR,
    meta: isMac,
    control: !isMac,
    includeRepeats: false,
  );

  KeyEventResult _fieldKey(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent || _work.search.text.value.isComposingRangeValid) {
      return KeyEventResult.ignored;
    }
    if (_folderKeys.accepts(event, HardwareKeyboard.instance)) {
      _showInFolder();
      return KeyEventResult.handled;
    }
    switch (event.logicalKey) {
      case LogicalKeyboardKey.arrowDown
          when _found.files.isNotEmpty && _listed != null:
        _listed!.enter();
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is KeyDownEvent) _open();
      case LogicalKeyboardKey.escape when _work.search.text.text.isNotEmpty:
        _work.search.text.clear();
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  /// Where the File picked is on this Device. Not while what is shown answers
  /// less than was typed: it may not be the one meant.
  WirePath? get _here => _work.found.current ? _picked.file?.onDisk : null;

  /// Opens the File picked, if it is on this Device: Enter does nothing that
  /// changes anything.
  void _open() {
    if (_here case final path?) _work.operations.open(path);
  }

  void _showInFolder() {
    if (_here case final path?) _work.operations.show(path);
  }

  /// From the File back to the list.
  void _leave() {
    _work.opened.value = false;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      // The list has the focus where there is one: a node that is nowhere
      // would take it later, from where the person is by then.
      if (mounted) (_listed == null ? _field : _list).requestFocus();
    });
  }

  @override
  Widget build(BuildContext context) => CallbackShortcuts(
    bindings: {_folderKeys: _showInFolder},
    child: ListenableBuilder(
      listenable: Listenable.merge([
        _found,
        _picked,
        _work.operations,
        _work.asPages,
        _work.opened,
      ]),
      builder: (context, _) {
        final text = MediaQuery.textScalerOf(context);
        final all = LayoutBuilder(
          builder: (context, room) {
            final both = room.maxWidth >= text.scale(300) + 16 + 460;
            final opened = _work.opened.value && _picked.id != null;
            final body = both
                ? Row(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Expanded(
                        flex: _work.asPages.value ? 100 : 90,
                        // Tab goes through the one side, then the other.
                        child: FocusTraversalGroup(
                          child: _files(context, both: true),
                        ),
                      ),
                      const SizedBox(width: 16),
                      Expanded(
                        flex: _work.asPages.value ? 115 : 125,
                        child: FocusTraversalGroup(child: _file(both: true)),
                      ),
                    ],
                  )
                : opened
                ? _file(both: false)
                : _files(context, both: false);
            return Center(
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 1700),
                child: body,
              ),
            );
          },
        );
        return FocusTraversalGroup(
          child: Semantics(
            // The design shows no title here, but one is there to be read.
            header: true,
            label: Section.files.label,
            explicitChildNodes: true,
            child: widget.fills
                ? all
                : SizedBox(
                    // Most of the window, as the page around it scrolls too.
                    height: (MediaQuery.sizeOf(context).height - 40).clamp(
                      text.scale(320),
                      double.infinity,
                    ),
                    child: all,
                  ),
          ),
        );
      },
    ),
  );

  Widget _file({required bool both}) => Focus(
    canRequestFocus: false,
    skipTraversal: true,
    onKeyEvent: (_, event) {
      if (event is! KeyDownEvent ||
          event.logicalKey != LogicalKeyboardKey.escape) {
        return KeyEventResult.ignored;
      }
      _leave();
      return KeyEventResult.handled;
    },
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (!both) ...[
          Align(
            alignment: Alignment.centerLeft,
            child: WordButton(
              switch (_work.files) {
                FilesView.library => 'All files',
                FilesView.trash => 'Back to the Trash',
                FilesView.unreached => 'Back to those out of reach',
              },
              icon: Shapes.left,
              quiet: true,
              onPress: _leave,
            ),
          ),
          const SizedBox(height: 8),
        ],
        Expanded(
          child: KeyScroll(
            key: ValueKey(_picked.id),
            child: Padding(
              // The light under the stage.
              padding: const EdgeInsets.only(bottom: 34),
              child: FocusTraversalGroup(
                child: FileStage(
                  key: const ValueKey('picked'),
                  work: _work,
                  live: widget.live,
                  now: widget.now,
                  entry: switch (_found.placeOf(_picked.id)) {
                    -1 => null,
                    final at => _found.files[at],
                  },
                ),
              ),
            ),
          ),
        ),
      ],
    ),
  );

  Widget _files(BuildContext context, {required bool both}) {
    final pages = _work.asPages.value;
    final found = _found;
    return Padding(
      padding: EdgeInsets.fromLTRB(both ? 14 : 0, 14, both ? 6 : 0, 0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _tools(context),
          const SizedBox(height: 10),
          if (found.files.isEmpty)
            Expanded(child: SingleChildScrollView(child: _none(context)))
          else ...[
            if (!pages) ListHead(trash: _trash),
            Expanded(
              child: Stack(
                alignment: Alignment.topCenter,
                children: [
                  FoundList(
                    // The Library and the Trash are each where they were left.
                    key: _shown[_work.files],
                    found: found,
                    now: widget.now,
                    asPages: pages,
                    trash: _trash,
                    picked: _picked.id,
                    focus: _list,
                    onAgain: _work.refresh,
                    onPick: (file, {required pressed}) {
                      _picked.pick(file.id);
                      if (pressed) _work.opened.value = true;
                    },
                    onOpen: _open,
                    onLeave: _field.requestFocus,
                    // Where its contents are on another Device or place, its
                    // history says how to get them.
                    putBack: (file) =>
                        !_trash ||
                            file.trashedMs == null ||
                            file.placeholder ||
                            found.gone(file.id) ||
                            _work.operations.busy(file.id)
                        ? null
                        : () => _work.putBack(file.id, file.path),
                  ),
                  // Over the list, so that nothing in it moves.
                  if (found.newer)
                    Positioned(
                      top: 8,
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          borderRadius: BorderRadius.circular(Corner.panel),
                          boxShadow: Look.of(context).palette.shadowLow,
                        ),
                        child: WordButton(
                          'Show what changed since',
                          onPress: () => _listed?.toTop(),
                        ),
                      ),
                    ),
                ],
              ),
            ),
            if (!both && _picked.id != null) _opener(),
          ],
        ],
      ),
    );
  }

  /// The way to the File picked by the arrows, where it is not seen beside
  /// the list.
  Widget _opener() => switch (_found.placeOf(_picked.id)) {
    -1 => const SizedBox.shrink(),
    final at => Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Row(
        children: [
          Expanded(
            child: Text(
              nameOf(_found.files[at].path),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: Type.strong,
            ),
          ),
          const SizedBox(width: 12),
          WordButton(
            'Show its versions',
            main: true,
            onPress: () {
              _work.wantsLine = true;
              _work.opened.value = true;
            },
          ),
        ],
      ),
    ),
  };

  Widget _tools(BuildContext context) {
    final status = widget.live.status;
    String many(String what, int count) =>
        count == 0 ? what : '$what ${grouped(count)}';
    final views = {
      FilesView.library: 'Library',
      FilesView.trash: many('Trash', status.trashed),
      // Kept while it is looked at, though the last one is back.
      if (status.unreached != null || _work.files == FilesView.unreached)
        FilesView.unreached: many('Out of reach', status.unreached?.files ?? 0),
    };
    final whats = [...views.values];
    const hows = ['Pages', 'List'];
    final what = Tabs(
      whats,
      at: _work.files.index,
      onPick: (at) => _work.showFiles(FilesView.values[at]),
    );
    final how = Tabs(
      hows,
      at: _work.asPages.value ? 0 : 1,
      onPick: (at) => _work.asPages.value = at == 0,
    );
    final says = Text(
      _says(),
      style: Type.small.copyWith(color: Look.of(context).palette.muted),
    );
    final least =
        Tabs.widthOf(context, whats) +
        Tabs.widthOf(context, hows) +
        MediaQuery.textScalerOf(context).scale(112) +
        28;
    return LayoutBuilder(
      builder: (context, room) => room.maxWidth < least
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Wrap(spacing: 12, runSpacing: 8, children: [what, how]),
                const SizedBox(height: 8),
                says,
              ],
            )
          : Padding(
              padding: const EdgeInsets.only(right: 8),
              child: Row(
                children: [
                  what,
                  const SizedBox(width: 10),
                  Expanded(child: says),
                  const SizedBox(width: 10),
                  how,
                ],
              ),
            ),
    );
  }

  /// How many are listed, and in what order.
  String _says() {
    final status = widget.live.status;
    final found = _found;
    // With none to show, the page itself says so.
    if (found.files.isEmpty) return '';
    if (_trash) {
      return '${counted(status.trashed, 'file')} in the Trash, the last '
          'deleted first';
    }
    if (!found.current) return found.failure == null ? 'Looking…' : '';
    if (_work.files == FilesView.unreached) {
      return '${_many(found)} with a version no device reaches a copy of';
    }
    return found.query.isEmpty
        ? '${counted(status.files - status.trashed, 'file')}'
              '${status.devices > 1 ? ' on all your devices' : ''}, newest '
              'change first'
        : '${_many(found)} with “${found.query}” in the name or folder';
  }

  Widget _none(BuildContext context) {
    final found = _found;
    final query = found.query;
    final (title, details) = switch (found) {
      Found(failure: _?) when _trash => (
        'FriDrive did not say what is in the Trash',
        'It may be busy, or just have stopped.',
      ),
      Found(failure: _?) => (
        query.isEmpty
            ? 'FriDrive did not list your files'
            : 'FriDrive did not answer this search',
        'It is asked again as soon as something changes.',
      ),
      Found(current: false) => (
        _trash ? 'Looking in the Trash…' : 'Looking…',
        '',
      ),
      _ when _work.files == FilesView.unreached => (
        'Nothing is out of reach',
        'A device of your library reaches a copy of every version.',
      ),
      _ when _trash => (
        'The Trash is empty',
        'A file you delete is listed here, and can be put back.',
      ),
      _ when query.isEmpty => (
        'No files yet',
        'The files of the folders you give FriDrive are listed here, from all '
            'your devices.',
      ),
      _ => (
        'Nothing found',
        'No file has “$query” in its name or folder. What is in files is not '
            'searched.',
      ),
    };
    return Padding(
      padding: const EdgeInsets.fromLTRB(4, 28, 12, 28),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(title, style: Type.heading),
          const SizedBox(height: 4),
          Text(
            details,
            style: TextStyle(color: Look.of(context).palette.muted),
          ),
          if (found.failure != null) ...[
            const SizedBox(height: 14),
            WordButton('Try again', main: true, onPress: _work.refresh),
          ],
        ],
      ),
    );
  }
}
