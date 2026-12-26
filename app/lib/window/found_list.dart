import 'dart:math';

import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'files.dart';
import 'notice.dart';

/// The Files listed, as pages in a grid or as rows, of which only those in
/// sight are built. It is one stop for Tab: the arrows go through it.
class FoundList extends StatefulWidget {
  const FoundList({
    super.key,
    required this.found,
    required this.now,
    required this.asPages,
    required this.trash,
    required this.picked,
    required this.focus,
    required this.onAgain,
    required this.onPick,
    required this.onOpen,
    required this.onLeave,
    required this.putBack,
  });

  final Found found;
  final DateTime now;
  final bool asPages;

  /// Whether it is the list of the Trash, where none has to say so.
  final bool trash;

  /// The id of the one picked.
  final String? picked;
  final FocusNode focus;

  /// Asks again for what was not answered.
  final VoidCallback onAgain;

  /// Told of the File picked, and whether by a press and not by an arrow.
  final void Function(FileEntry file, {required bool pressed}) onPick;

  /// Opens the one picked.
  final VoidCallback onOpen;

  /// Goes back to what is above the list.
  final VoidCallback onLeave;

  /// How to take a File out of the Trash; null while it cannot be.
  final VoidCallback? Function(FileEntry file) putBack;

  @override
  State<FoundList> createState() => FoundListState();
}

class FoundListState extends State<FoundList> {
  late final _scroll = ScrollController(
    initialScrollOffset: widget.found.offset,
  );

  /// How the list lies: so many in a row, each row so high, the first so far
  /// down.
  var _columns = 1;
  var _row = 52.0;
  var _top = 0.0;

  /// What was answered when the list was built last.
  String? _answered;

  /// The first in sight, to be so again once the list lies otherwise.
  int? _hold;

  Found get _found => widget.found;

  @override
  void initState() {
    super.initState();
    _answered = _found.answered;
    _scroll.addListener(_look);
  }

  @override
  void didUpdateWidget(FoundList oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.asPages != widget.asPages) _hold = _first;
  }

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  int get _first => _scroll.hasClients
      ? max(0, (_scroll.offset - _top) ~/ _row) * _columns
      : 0;

  /// Tells which are in sight.
  void _look() {
    if (!mounted || !_scroll.hasClients) return;
    final at = _scroll.position;
    _found.offset = at.pixels;
    _found.show(
      _first,
      ((at.pixels + at.viewportDimension - _top) / _row).ceil() * _columns - 1,
    );
  }

  /// Once the list is laid out.
  void _settle() {
    if (!mounted || !_scroll.hasClients) return;
    if (_answered != _found.answered) {
      _answered = _found.answered;
      _hold = 0;
    }
    if (_hold case final first?) {
      _hold = null;
      final at = _scroll.position;
      _scroll.jumpTo(
        first < _columns
            ? 0
            : (_top + first ~/ _columns * _row).clamp(0, at.maxScrollExtent),
      );
    }
    _look();
  }

  /// Back to the first, with what changed since.
  void toTop() => _scroll.jumpTo(0);

  void _pick(int at) {
    final file = _found.files[at];
    widget.onPick(file, pressed: false);
    SemanticsService.sendAnnouncement(
      View.of(context),
      wordsOf(file, widget.now, gone: _found.gone(file.id)),
      TextDirection.ltr,
    );
    final view = _scroll.position;
    final row = at ~/ _columns;
    // The first row with what is above it.
    final top = row == 0 ? 0.0 : _top + row * _row - 6;
    final bottom = _top + (row + 1) * _row + 6 - view.viewportDimension;
    if (view.pixels > top) {
      _scroll.jumpTo(top);
    } else if (view.pixels < bottom) {
      _scroll.jumpTo(min(bottom, view.maxScrollExtent));
    }
  }

  /// Moves on by [step] Files, if there is one there.
  void _move(int step) {
    final count = _found.files.length;
    if (count == 0) return;
    final at = _found.placeOf(widget.picked);
    if (at < 0) {
      _pick(min(_first, count - 1));
    } else if (at + step < 0) {
      if (step < -1 || _columns == 1) widget.onLeave();
    } else {
      // Down from the last row but one, where the last is short.
      final to = min(at + step, count - 1);
      if (to != at &&
          (step.abs() == 1 || to ~/ _columns != at ~/ _columns || step < 0)) {
        _pick(to);
      }
    }
  }

  /// Into the list from what is above it.
  void enter() {
    if (_found.files.isEmpty) return;
    widget.focus.requestFocus();
    _move(_columns);
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent || !node.hasPrimaryFocus) {
      return KeyEventResult.ignored;
    }
    final page = max(1, _scroll.position.viewportDimension ~/ _row) * _columns;
    final at = _found.placeOf(widget.picked);
    switch (event.logicalKey) {
      case LogicalKeyboardKey.arrowDown:
        _move(_columns);
      case LogicalKeyboardKey.arrowUp:
        _move(-_columns);
      case LogicalKeyboardKey.arrowRight:
        _move(1);
      case LogicalKeyboardKey.arrowLeft:
        _move(-1);
      case LogicalKeyboardKey.pageDown:
        _move(page);
      case LogicalKeyboardKey.pageUp:
        at < 0 ? _move(1) : _pick(max(at % _columns, at - page));
      case LogicalKeyboardKey.home when _found.files.isNotEmpty:
        _pick(0);
      case LogicalKeyboardKey.end when _found.files.isNotEmpty:
        _pick(_found.files.length - 1);
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is KeyDownEvent) widget.onOpen();
      case LogicalKeyboardKey.escape:
        widget.onLeave();
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, room) {
      final scaler = MediaQuery.textScalerOf(context);
      const across = 16.0, down = 18.0;
      final before = (_columns, _row);
      final double each;
      if (widget.asPages) {
        final least = scaler.scale(124).clamp(124, 260);
        final width = room.maxWidth - 14;
        _columns = max(1, (width + across) ~/ (least + across));
        final sheet =
            (width - across * (_columns - 1)) / _columns - 2 * _Page.around;
        // As paper is, or as high as its words need.
        each =
            max(sheet / 0.74, 24 + 28 + 12 + scaler.scale(12.5 * 1.28 * 4)) +
            2 * _Page.around;
        _row = each + down;
        _top = 8;
      } else {
        _columns = 1;
        each = _row = max(52, scaler.scale(50));
        _top = 0;
      }
      // Moved to another width, the same ones stay in sight.
      if (before != (_columns, _row) && _hold == null && _scroll.hasClients) {
        _hold = max(0, (_scroll.offset - _top) ~/ before.$2) * before.$1;
      }
      WidgetsBinding.instance.addPostFrameCallback((_) => _settle());
      final files = _found.files;
      Widget item(BuildContext context, int at) {
        final file = files[at];
        final picked = file.id == widget.picked;
        return ListenableBuilder(
          key: ValueKey(file.id),
          listenable: widget.focus,
          builder: (context, _) => _Item(
            file,
            now: widget.now,
            gone: _found.gone(file.id),
            asPage: widget.asPages,
            apart: _apart(file),
            picked: picked,
            focused:
                picked &&
                widget.focus.hasPrimaryFocus &&
                FocusManager.instance.highlightMode ==
                    FocusHighlightMode.traditional,
            onPick: () {
              widget.focus.requestFocus();
              widget.onPick(file, pressed: true);
            },
            onPutBack: widget.putBack(file),
          ),
        );
      }

      int? place(Key key) =>
          switch (_found.placeOf((key as ValueKey<String>).value)) {
            -1 => null,
            final at => at,
          };

      return Focus(
        focusNode: widget.focus,
        onKeyEvent: _key,
        child: Semantics(
          container: true,
          explicitChildNodes: true,
          label: 'Files',
          child: CustomScrollView(
            controller: _scroll,
            slivers: [
              SliverPadding(
                padding: widget.asPages
                    ? EdgeInsets.fromLTRB(4, _top, 10, 0)
                    : const EdgeInsets.only(right: 8),
                sliver: widget.asPages
                    ? SliverGrid.builder(
                        gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
                          crossAxisCount: _columns,
                          mainAxisExtent: each,
                          mainAxisSpacing: down,
                          crossAxisSpacing: across,
                        ),
                        itemCount: files.length,
                        itemBuilder: item,
                        findChildIndexCallback: place,
                      )
                    : SliverFixedExtentList.builder(
                        itemExtent: each,
                        itemCount: files.length,
                        itemBuilder: item,
                        findChildIndexCallback: place,
                      ),
              ),
              SliverToBoxAdapter(child: _foot(context)),
            ],
          ),
        ),
      );
    },
  );

  /// What sets [file] apart from most others in the list.
  String? _apart(FileEntry file) => _found.gone(file.id)
      ? 'Gone'
      : file.trashedMs != null && !widget.trash
      ? 'In the Trash'
      : file.trashedMs == null && widget.trash
      ? 'In the library'
      : file.newestUnreached
      ? 'Out of reach'
      : file.unreached > 0
      ? 'Older one out of reach'
      : file.placeholder
      ? 'Not here'
      : null;

  Widget _foot(BuildContext context) {
    final muted = Type.small.copyWith(color: Look.of(context).palette.muted);
    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 16, 8, 20),
      child: _found.failure != null
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  'FriDrive did not answer the last time. What is shown may be '
                  'out of date${_found.more ? ', and there is more' : ''}.',
                  style: muted,
                ),
                const SizedBox(height: 8),
                WordButton('Try again', onPress: widget.onAgain),
              ],
            )
          : Text(_found.more ? 'Reading more…' : '', style: muted),
    );
  }
}

/// When [file] changed, or was deleted, in a word or two.
String _whenOf(FileEntry file, DateTime now) {
  if (file.trashedMs case final ms?) {
    return 'Deleted ${mid(shortDay(ms, now))}';
  }
  return switch (file.changedMs) {
    null => '',
    final ms => switch (shortDay(ms, now)) {
      'Today' => clock(ms),
      final day => day,
    },
  };
}

/// The folder of [file]: where there is no room for the [whole] of it, the
/// end, which tells it from others.
String _folder(FileEntry file, {required bool whole}) {
  final folder = folderNameOf(file.path);
  final parts = folder.split('/');
  return whole || parts.length <= 4
      ? folder
      : '…/${parts.skip(parts.length - 2).join('/')}';
}

/// [file] in words, for a screen reader.
String wordsOf(FileEntry file, DateTime now, {bool gone = false}) => [
  nameOf(file.path),
  'in ${folderNameOf(file.path)}',
  if (file.changedMs case final ms?) 'changed ${mid(shortDay(ms, now))}',
  sized(file.size),
  if (gone)
    'no longer in your library'
  else if (file.trashedMs case final ms?)
    'in the Trash, deleted ${mid(shortDay(ms, now))}'
  else if (file.placeholder)
    'not on this device',
  if (!gone && file.newestUnreached)
    'out of reach: no device reaches a copy'
  else if (!gone && file.unreached > 0)
    'no device reaches a copy of an older version',
].join(', ');

class _Item extends StatefulWidget {
  const _Item(
    this.file, {
    required this.now,
    required this.gone,
    required this.asPage,
    required this.apart,
    required this.picked,
    required this.focused,
    required this.onPick,
    required this.onPutBack,
  });

  final FileEntry file;
  final DateTime now;
  final bool gone;
  final bool asPage;
  final String? apart;
  final bool picked;
  final bool focused;
  final VoidCallback onPick;
  final VoidCallback? onPutBack;

  @override
  State<_Item> createState() => _ItemState();
}

class _ItemState extends State<_Item> {
  var _hovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final still = MediaQuery.disableAnimationsOf(context);
    final file = widget.file;
    final radius = widget.asPage ? 14.0 : Corner.control;
    return Stack(
      fit: StackFit.expand,
      children: [
        Semantics(
          button: true,
          selected: widget.picked,
          label: wordsOf(file, widget.now, gone: widget.gone),
          onTap: widget.onPick,
          excludeSemantics: true,
          child: MouseRegion(
            cursor: SystemMouseCursors.click,
            onEnter: (_) => setState(() => _hovered = true),
            onExit: (_) => setState(() => _hovered = false),
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: widget.onPick,
              child: AnimatedContainer(
                duration: still ? Duration.zero : Motion.quick,
                curve: Motion.out,
                transform: Matrix4.translationValues(
                  0,
                  widget.asPage && _hovered && !still ? -4 : 0,
                  0,
                ),
                decoration: BoxDecoration(
                  color: widget.picked
                      ? widget.asPage
                            ? palette.accent
                            : palette.selected
                      : _hovered && !widget.asPage
                      ? palette.hover
                      : palette.hover.withValues(alpha: 0),
                  borderRadius: BorderRadius.circular(radius),
                ),
                child: CustomPaint(
                  foregroundPainter: widget.focused
                      ? FocusRing(
                          palette.accent,
                          radius: radius,
                          inside: !widget.asPage,
                        )
                      : null,
                  child: widget.asPage
                      ? _Page(file, now: widget.now, apart: widget.apart)
                      : _Row(
                          file,
                          now: widget.now,
                          apart: widget.apart,
                          here: !file.placeholder && !widget.gone,
                          mark: widget.onPutBack == null,
                        ),
                ),
              ),
            ),
          ),
        ),
        if (widget.onPutBack case final putBack?)
          Positioned(
            // On a page beside the sign of its kind, clear of the words.
            right: widget.asPage ? 16 : 4,
            top: widget.asPage ? 50 : 11,
            // The one picked has a button of its own for the keyboard.
            child: ExcludeFocus(
              child: Pressable(
                label: 'Put back ${nameOf(file.path)}',
                radius: 15,
                fill: palette.accent,
                hover: palette.accentStrong,
                onPress: putBack,
                child: SizedBox.square(
                  dimension: 30,
                  child: Center(
                    child: ShapeIcon(
                      Shapes.back,
                      size: 14,
                      color: palette.onAccent,
                    ),
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }
}

class _Page extends StatelessWidget {
  const _Page(this.file, {required this.now, required this.apart});
  final FileEntry file;
  final DateTime now;
  final String? apart;

  /// Around the sheet.
  static const around = 8.0;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.all(around),
    child: LayoutBuilder(
      builder: (context, room) => Sheet(
        file.path,
        width: room.maxWidth,
        height: room.maxHeight,
        flat: true,
        badge: apart,
        says: [
          if (_whenOf(file, now) case final time when time.isNotEmpty) time,
          sized(file.size),
        ].join(' · '),
      ),
    ),
  );
}

/// The widths of the columns after the name: when, how large, and whether it
/// is here. In a narrow list the size gives way.
({double when, double size, double here}) _widths(
  BuildContext context,
  double room,
) {
  final scaler = MediaQuery.textScalerOf(context);
  return (
    when: scaler.scale(100),
    size: room < scaler.scale(330) ? 0 : scaler.scale(66),
    here: 30,
  );
}

/// [text] in a column after the name.
Widget _cell(double width, String text, TextStyle style) => Container(
  width: width,
  padding: const EdgeInsets.only(left: 8),
  alignment: Alignment.centerRight,
  child: Text(text, textAlign: TextAlign.right, style: style),
);

/// What the columns of the list are.
class ListHead extends StatelessWidget {
  const ListHead({super.key, required this.trash});
  final bool trash;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final style = Type.small.copyWith(color: palette.muted);
    return ExcludeSemantics(
      child: Container(
        margin: const EdgeInsets.only(right: 8),
        padding: const EdgeInsets.fromLTRB(8, 4, 8, 6),
        decoration: BoxDecoration(
          border: Border(bottom: BorderSide(color: palette.panelEdge)),
        ),
        child: LayoutBuilder(
          builder: (context, room) {
            final widths = _widths(context, room.maxWidth);
            return Row(
              children: [
                Expanded(child: Text('Name', style: style)),
                _cell(widths.when, trash ? 'Deleted' : 'Changed', style),
                if (widths.size > 0) _cell(widths.size, 'Size', style),
                SizedBox(width: widths.here),
              ],
            );
          },
        ),
      ),
    );
  }
}

class _Row extends StatelessWidget {
  const _Row(
    this.file, {
    required this.now,
    required this.apart,
    required this.here,
    required this.mark,
  });
  final FileEntry file;
  final DateTime now;
  final String? apart;

  /// Whether its contents are on this Device.
  final bool here;

  /// Whether the mark of what is here has its place.
  final bool mark;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final style = Type.small.copyWith(
      color: palette.muted,
      fontFeatures: const [FontFeature.tabularFigures()],
    );
    Widget line(String text, TextStyle style) =>
        Text(text, maxLines: 1, overflow: TextOverflow.ellipsis, style: style);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 8),
      child: LayoutBuilder(
        builder: (context, room) {
          final widths = _widths(context, room.maxWidth);
          return Row(
            children: [
              Expanded(
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    line(
                      nameOf(file.path),
                      const TextStyle(
                        fontWeight: FontWeight.w500,
                        height: 1.35,
                      ),
                    ),
                    line(
                      '${apart == null ? '' : '$apart · '}'
                      'in ${_folder(file, whole: room.maxWidth > MediaQuery.textScalerOf(context).scale(560))}',
                      style,
                    ),
                  ],
                ),
              ),
              _cell(widths.when, _whenOf(file, now), style),
              if (widths.size > 0) _cell(widths.size, sized(file.size), style),
              SizedBox(
                width: widths.here,
                child: !mark
                    ? null
                    : Align(
                        alignment: Alignment.centerRight,
                        child: Container(
                          width: 14,
                          height: 14,
                          decoration: BoxDecoration(
                            color: here ? palette.text : null,
                            borderRadius: BorderRadius.circular(3),
                            border: Border.all(color: palette.text, width: 2),
                          ),
                        ),
                      ),
              ),
            ],
          );
        },
      ),
    );
  }
}
