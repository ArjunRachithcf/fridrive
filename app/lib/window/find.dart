import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../look/field.dart';
import '../look/shapes.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'add_place.dart';
import 'bar.dart';
import 'file_parts.dart';
import 'files.dart';
import 'section.dart';
import 'work.dart';

/// One line of what is found.
class _Item {
  const _Item(this.icon, this.text, this.run, {this.where = '', this.keys});
  final Path icon;
  final String text;

  /// The folder of a File, and whether it is in the Trash.
  final String where;
  final String? keys;
  final VoidCallback run;
}

/// Finds a File or something to do, by typing a part of its name. The arrows
/// move through what is found, and Enter takes it.
class FindPanel extends StatefulWidget {
  const FindPanel({
    super.key,
    required this.work,
    required this.live,
    required this.onClose,
  });

  final Work work;

  /// None while there is no Library to look in: then only the sections are
  /// found.
  final Live? live;

  /// Told before something found is done.
  final VoidCallback onClose;

  @override
  State<FindPanel> createState() => _FindPanelState();
}

class _FindPanelState extends State<FindPanel> {
  final _text = TextEditingController();
  final _focus = FocusNode();
  final _shown = GlobalKey();
  late final _found = Found(widget.work.calls);
  var _at = 0;

  /// The most Files shown here; Files shows the others.
  static const _most = 6;

  @override
  void initState() {
    super.initState();
    _text.addListener(() {
      if (_text.text.trim() == _found.query) return;
      _at = 0;
      _found.ask(_text.text);
    });
  }

  @override
  void dispose() {
    _found.dispose();
    _text.dispose();
    _focus.dispose();
    super.dispose();
  }

  List<_Item> _toDo() {
    final work = widget.work;
    return [
      for (final (n, section) in Section.values.indexed)
        _Item(
          section.icon,
          'Go to ${section.label}',
          () => work.go(section),
          keys: '${isMac ? '⌥' : 'Alt '}${n + 1}',
        ),
      if (widget.live != null) ...[
        _Item(Shapes.plus, 'Let a device in', work.letDeviceIn),
        _Item(Shapes.plus, 'Add a disk for copies', () {
          work.go(Section.places);
          work.openPanel((live) => DiskPanel(work, live));
        }),
        _Item(Shapes.plus, 'Add Proton Drive for copies', () {
          work.go(Section.places);
          work.openPanel((_) => ProtonPanel(work, adds: true));
        }),
        _Item(
          Shapes.rules,
          'Change how many copies each file has',
          () => work.go(Section.rules),
        ),
        _Item(
          Shapes.files,
          'Show the Trash',
          () => work.showFiles(FilesView.trash),
        ),
      ],
    ];
  }

  List<_Item> _files() {
    // What is typed on goes with the Files found before until it is answered.
    final query = _found.answered;
    if (widget.live == null || query == null || _found.query.isEmpty) {
      return const [];
    }
    final files = _found.files;
    return [
      for (final file in files.take(_most))
        _Item(
          Shapes.files,
          nameOf(file.path),
          () => widget.work.find(query, pick: file.id),
          where:
              'in ${folderNameOf(file.path)}'
              '${file.trashedMs == null ? '' : ', in the Trash'}',
        ),
      if (files.length > _most || _found.more)
        _Item(
          Shapes.go,
          'Show all files with “$query”',
          () => widget.work.find(query),
        ),
    ];
  }

  void _run(_Item item) {
    widget.onClose();
    item.run();
  }

  void _pick(int at, List<_Item> items) {
    setState(() => _at = at);
    SemanticsService.sendAnnouncement(
      View.of(context),
      [items[at].text, items[at].where].join(' '),
      TextDirection.ltr,
    );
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

  KeyEventResult _key(KeyEvent event, List<_Item> items) {
    if (event is KeyUpEvent ||
        items.isEmpty ||
        _text.value.isComposingRangeValid) {
      return KeyEventResult.ignored;
    }
    switch (event.logicalKey) {
      case LogicalKeyboardKey.arrowDown:
        _pick((_at + 1) % items.length, items);
      case LogicalKeyboardKey.arrowUp:
        _pick((_at - 1) % items.length, items);
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is KeyDownEvent) _run(items[_at]);
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_found, _text]),
    builder: (context, _) {
      final palette = Look.of(context).palette;
      final query = _text.text.trim().toLowerCase();
      final toDo = [
        for (final item in _toDo())
          if (item.text.toLowerCase().contains(query)) item,
      ];
      final files = _files();
      final items = [...toDo, ...files];
      if (_at >= items.length) _at = 0;
      Widget row(int at) => KeyedSubtree(
        key: at == _at ? _shown : null,
        child: _Row(
          items[at],
          picked: at == _at,
          onPress: () => _run(items[at]),
        ),
      );
      return Surface(
        solid: true,
        child: ClipRRect(
          borderRadius: BorderRadius.circular(Corner.panel),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Container(
                constraints: const BoxConstraints(minHeight: 54),
                padding: const EdgeInsets.symmetric(horizontal: 18),
                decoration: BoxDecoration(
                  border: Border(bottom: BorderSide(color: palette.panelEdge)),
                ),
                child: Row(
                  children: [
                    ShapeIcon(Shapes.search, color: palette.muted),
                    const SizedBox(width: 10),
                    Expanded(
                      child: Focus(
                        canRequestFocus: false,
                        skipTraversal: true,
                        onKeyEvent: (_, event) => _key(event, items),
                        child: Field(
                          label: FindBar.label,
                          placeholder: FindBar.label,
                          text: _text,
                          focus: _focus,
                          first: true,
                        ),
                      ),
                    ),
                    const SizedBox(width: 10),
                    const ExcludeSemantics(child: Keys('Esc')),
                  ],
                ),
              ),
              Flexible(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.all(6),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      if (toDo.isNotEmpty) const _Group('Do'),
                      for (var at = 0; at < toDo.length; at++) row(at),
                      if (files.isNotEmpty) const _Group('Files'),
                      for (var at = toDo.length; at < items.length; at++)
                        row(at),
                      if (_note(items) case final note?)
                        Padding(
                          padding: const EdgeInsets.symmetric(
                            vertical: 14,
                            horizontal: 12,
                          ),
                          child: Text(
                            note,
                            style: TextStyle(color: palette.muted),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ],
          ),
        ),
      );
    },
  );

  String? _note(List<_Item> items) {
    if (_text.text.trim().isEmpty) return null;
    if (widget.live == null) {
      return 'FriDrive does not answer, so no file can be looked for now.';
    }
    if (_found.failure != null) return 'FriDrive did not answer this search.';
    if (!_found.current) return items.isEmpty ? 'Looking…' : null;
    return items.isEmpty
        ? 'Nothing fits “${_text.text.trim()}”. File names and folders are '
              'searched, not what is in files.'
        : null;
  }
}

class _Group extends StatelessWidget {
  const _Group(this.name);
  final String name;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(12, 10, 12, 4),
    child: Text(
      name,
      style: Type.small.copyWith(color: Look.of(context).palette.muted),
    ),
  );
}

class _Row extends StatelessWidget {
  const _Row(this.item, {required this.picked, required this.onPress});
  final _Item item;
  final bool picked;
  final VoidCallback onPress;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    // The field keeps the focus, so this is no stop for Tab.
    return Semantics(
      button: true,
      selected: picked,
      label: [item.text, item.where].join(' ').trim(),
      onTap: onPress,
      excludeSemantics: true,
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: onPress,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
            decoration: BoxDecoration(
              color: picked ? palette.selected : null,
              borderRadius: BorderRadius.circular(Corner.control),
            ),
            child: Row(
              children: [
                ShapeIcon(item.icon),
                const SizedBox(width: 10),
                Expanded(
                  child: Text.rich(
                    TextSpan(
                      text: item.text,
                      children: [
                        if (item.where.isNotEmpty)
                          TextSpan(
                            text: '  ${item.where}',
                            style: Type.small.copyWith(color: palette.muted),
                          ),
                      ],
                    ),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
                if (item.keys case final keys?) ...[
                  const SizedBox(width: 10),
                  Keys(keys),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}
