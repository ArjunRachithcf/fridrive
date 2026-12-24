import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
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
import 'section.dart';
import 'told_pills.dart';
import 'work.dart';

bool get _isMac => defaultTargetPlatform == TargetPlatform.macOS;

/// How long a question is shown before it can be answered: a key pressed for
/// the one before, or for how this one was, answers nothing. An answer is
/// never taken back.
const settling = Duration(seconds: 1);

/// Review: the questions FriDrive cannot settle on its own, one at a time.
class ReviewScreen extends StatefulWidget {
  const ReviewScreen({
    super.key,
    required this.work,
    required this.live,
    required this.now,
  });

  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<ReviewScreen> createState() => _ReviewScreenState();
}

class _ReviewScreenState extends State<ReviewScreen> {
  Work get _work => widget.work;
  Questions get _questions => _work.questions;

  /// The question shown, that with what the Agent says of it, and that with
  /// what the card says of its answers.
  String? _id;
  String? _seen;
  String? _said;

  /// Runs while what is shown is too new to be answered.
  Timer? _settling;
  bool get _new => _settling?.isActive ?? true;

  /// The end of what is said of the answers.
  final _note = GlobalKey();

  late final _all = Listenable.merge([
    _questions,
    _questions.first,
    _questions.found,
  ]);

  @override
  void initState() {
    super.initState();
    _all.addListener(_follow);
    // Once this is built, as it tells those that listen.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _questions.open();
    });
  }

  @override
  void dispose() {
    _all.removeListener(_follow);
    _settling?.cancel();
    super.dispose();
  }

  (SamePath, Asking)? get _shown =>
      _questions.at < 0 ? null : _questions.all[_questions.at];

  void _follow() {
    final shown = _shown;
    final seen = shown == null
        ? null
        : '${shown.$1.id} ${shown.$1.seen} ${shown.$2.name}';
    final pair = shown == null ? null : _pair(shown.$1);
    final said = '$seen ${pair?.asOne} ${pair?.asTwo}';
    if (said == _said) return;
    _said = said;
    _settle();
    if (seen == _seen) return;
    final same = shown?.$1.id == _id;
    final changed = same && shown?.$2 == Asking.waiting;
    _id = shown?.$1.id;
    _seen = seen;
    if (!same) WidgetsBinding.instance.addPostFrameCallback((_) => _toTop());
    if (_questions.known) {
      _say(switch (shown) {
        null => 'All settled',
        (_, Asking.settled || Asking.answered) => 'This question is settled',
        (final question, _) when changed =>
          '${nameOf(question.path)} changed. Look at the two files again',
        (final question, _) => '${_asks(question)} ${_place()}',
      });
    }
  }

  void _settle() {
    _settling?.cancel();
    _settling = Timer(settling, () => setState(() {}));
  }

  /// Another question is read from its start.
  void _toTop() {
    if (!mounted) return;
    final position = Scrollable.of(context).position;
    final here = context.findRenderObject()!;
    final top = RenderAbstractViewport.of(here).getOffsetToReveal(here, 0);
    position.jumpTo(min(position.pixels, max(0, top.offset - 22)));
  }

  void _say(String words) => SemanticsService.sendAnnouncement(
    View.of(context),
    words,
    TextDirection.ltr,
  );

  static String _asks(SamePath question) => 'Same ${nameOf(question.path)}?';

  String _place() {
    final all = _questions.all;
    final gone = all.where((q) => q.$2 != Asking.waiting).length;
    // Those not read yet are only counted.
    final count = _questions.more
        ? max(all.length, gone + widget.live.status.questions)
        : all.length;
    return '${grouped(_questions.at + 1)} of ${grouped(count)}';
  }

  /// What [question] is about, once both its Files were read as it names
  /// them.
  _Pair? _pair(SamePath question) {
    final first = _questions.first.file;
    final found = _questions.found.file;
    bool as(FileVersions? file, Newest newest) =>
        file != null && (file.versions.lastOrNull?.id ?? '') == newest.version;
    return as(first, question.thereFirst) && as(found, question.found)
        ? _Pair(question, first!, found!, Names(widget.live))
        : null;
  }

  bool _busy(SamePath question) =>
      _work.operations.busy(_work.operations.about(question));

  void _answer({required bool oneFile}) {
    final (question, how) = _shown!;
    // Only what is on the screen, and has been for a moment.
    if (how != Asking.waiting || _pair(question) == null) return;
    if (!_inView()) {
      final position = Scrollable.of(context).position;
      setState(_settle);
      _say('This is what each answer does. Press again to answer');
      MediaQuery.disableAnimationsOf(context)
          ? position.jumpTo(position.maxScrollExtent)
          : position.animateTo(
              position.maxScrollExtent,
              duration: Motion.quick,
              curve: Motion.curve,
            );
    } else if (_new) {
      _say('Not answered. Look at the two files, then press again');
    } else {
      _work.answer(question, oneFile: oneFile);
    }
  }

  /// Whether what the answers do is on the screen to its end, and not under
  /// what is told over the bottom.
  bool _inView() {
    final position = Scrollable.of(context).position;
    final note = _note.currentContext!.findRenderObject()!;
    final end = RenderAbstractViewport.of(note).getOffsetToReveal(note, 1);
    final covered = _work.operations.told.isEmpty ? 0 : ToldPills.room;
    return position.pixels + 1 >=
        min(end.offset + covered, position.maxScrollExtent);
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent || _shown == null) return KeyEventResult.ignored;
    final keys = HardwareKeyboard.instance;
    final at = _questions.at;
    switch (event.logicalKey) {
      case LogicalKeyboardKey.digit1
          when _isMac ? keys.isMetaPressed : keys.isControlPressed:
        // Held down, a key answers once.
        if (event is KeyDownEvent) _answer(oneFile: true);
      case _ when !node.hasPrimaryFocus:
        return KeyEventResult.ignored;
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is! KeyDownEvent) break;
        _shown!.$2 == Asking.waiting
            ? _answer(oneFile: false)
            : _questions.next();
      case LogicalKeyboardKey.arrowLeft:
        if (at > 0) _questions.show(at - 1);
      case LogicalKeyboardKey.arrowRight:
        if (at + 1 < _questions.all.length) _questions.show(at + 1);
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_all, _work.operations]),
    builder: (context, _) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Wrap(
          alignment: WrapAlignment.spaceBetween,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 16,
          runSpacing: 8,
          children: [
            Semantics(
              header: true,
              child: Text(Section.review.label, style: Type.title),
            ),
            if (_shown != null) _Strip(_questions),
          ],
        ),
        const SizedBox(height: 18),
        switch (_shown) {
          (final question, final how) => Center(
            child: ConstrainedBox(
              constraints: BoxConstraints(
                maxWidth: MediaQuery.textScalerOf(context).scale(880),
              ),
              child: _card(context, question, how),
            ),
          ),
          null when _questions.failure != null => _Words(
            'FriDrive did not give the questions',
            action: ('Try again', _questions.refresh),
          ),
          null when !_questions.known => const _Words('Reading the questions…'),
          null => _Words(
            'All settled',
            herd: true,
            action: ('Back to this week', () => _work.go(Section.week)),
          ),
        },
      ],
    ),
  );

  Widget _card(BuildContext context, SamePath question, Asking how) {
    final palette = Look.of(context).palette;
    final busy = _busy(question);
    // Taken by the Agent, and only not said so yet.
    final waits = how == Asking.waiting || busy;
    final pair = waits ? _pair(question) : null;
    final failed =
        (_questions.first.failure ?? _questions.found.failure) != null;
    return Focus(
      autofocus: true,
      onKeyEvent: _key,
      child: Builder(
        builder: (context) {
          final focused =
              Focus.of(context).hasPrimaryFocus &&
              FocusManager.instance.highlightMode ==
                  FocusHighlightMode.traditional;
          return CustomPaint(
            foregroundPainter: focused
                ? FocusRing(palette.accent, radius: _corner)
                : null,
            child: Glass(
              radius: _corner,
              padding: EdgeInsets.zero,
              child: ClipRRect(
                borderRadius: BorderRadius.circular(_corner - 1),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Padding(
                      padding: const EdgeInsets.fromLTRB(28, 28, 28, 24),
                      child: SwapIn(
                        key: ValueKey(question.id),
                        child: Column(
                          children: [
                            Semantics(
                              header: true,
                              child: Text(
                                _asks(question),
                                textAlign: TextAlign.center,
                                style: Type.headline.copyWith(
                                  fontSize: 24,
                                  letterSpacing: -0.4,
                                ),
                              ),
                            ),
                            const SizedBox(height: 8),
                            PathPill(folderNameOf(question.path)),
                            const SizedBox(height: 22),
                            if (!waits)
                              _Settled(
                                _questions.found.file,
                                question,
                                answered: how == Asking.answered,
                              )
                            else if (pair != null)
                              _Asked(
                                pair,
                                _work,
                                widget.live,
                                widget.now,
                                note: _note,
                              )
                            else ...[
                              Text(
                                failed
                                    ? 'FriDrive did not say more about the '
                                          'two files.'
                                    : 'Reading the two files…',
                                style: TextStyle(color: palette.fg2),
                              ),
                              if (failed) ...[
                                const SizedBox(height: 12),
                                WordButton(
                                  'Try again',
                                  onPress: _questions.refresh,
                                ),
                              ],
                            ],
                          ],
                        ),
                      ),
                    ),
                    _foot(context, waits: waits, ready: pair != null && !busy),
                  ],
                ),
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _foot(
    BuildContext context, {
    required bool waits,
    required bool ready,
  }) {
    final palette = Look.of(context).palette;
    final more = _questions.all.any((q) => q.$2 == Asking.waiting);
    return Container(
      padding: const EdgeInsets.fromLTRB(16, 10, 12, 10),
      decoration: BoxDecoration(
        color: palette.card,
        border: Border(top: BorderSide(color: palette.line)),
      ),
      child: Wrap(
        alignment: WrapAlignment.spaceBetween,
        crossAxisAlignment: WrapCrossAlignment.center,
        spacing: 12,
        runSpacing: 8,
        children: [
          Text(
            _place(),
            semanticsLabel: 'Question ${_place()}',
            style: Type.small.copyWith(color: palette.fg3),
          ),
          Wrap(
            spacing: 6,
            runSpacing: 6,
            children: waits
                ? [
                    WordButton(
                      'One file',
                      height: 32,
                      keys: _isMac ? '⌘1' : 'Ctrl 1',
                      early: _new,
                      onPress: ready ? () => _answer(oneFile: true) : null,
                    ),
                    WordButton(
                      'Two files',
                      height: 32,
                      keys: '↵',
                      main: true,
                      early: _new,
                      onPress: ready ? () => _answer(oneFile: false) : null,
                    ),
                  ]
                : [
                    WordButton(
                      more ? 'Next question' : 'Done',
                      height: 32,
                      keys: '↵',
                      main: true,
                      onPress: _questions.next,
                    ),
                  ],
          ),
        ],
      ),
    );
  }

  static const _corner = 28.0;
}

/// The questions around the one shown, to go to each.
class _Strip extends StatelessWidget {
  const _Strip(this.questions);
  final Questions questions;

  /// The most there is room for.
  static const _most = 7;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final all = questions.all;
    final from = max(0, min(questions.at - _most ~/ 2, all.length - _most));
    return Container(
      padding: const EdgeInsets.all(5),
      decoration: BoxDecoration(
        color: palette.card,
        borderRadius: BorderRadius.circular(Corner.pill),
        border: Border.all(color: palette.line),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        spacing: 6,
        children: [
          for (final (i, (question, how)) in all.indexed.skip(from).take(_most))
            Pressable(
              label:
                  'Question ${i + 1}, ${nameOf(question.path)}'
                  '${how == Asking.waiting ? '' : ', settled'}',
              selected: i == questions.at,
              radius: 15,
              onPress: () => questions.show(i),
              child: CustomPaint(
                painter: i == questions.at
                    ? Halo(palette.accentSoft, radius: 15, width: 3)
                    : null,
                child: Container(
                  width: 30,
                  height: 30,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: i == questions.at
                        ? palette.accentBg
                        : how == Asking.waiting
                        ? palette.cardHi
                        : palette.greenSoft,
                  ),
                  child: Center(
                    child: ShapeIcon(
                      how == Asking.waiting ? Shapes.pair : Shapes.check,
                      size: 14,
                      color: i == questions.at
                          ? const Color(0xFFFFFFFF)
                          : how == Asking.waiting
                          ? palette.fg2
                          : palette.green,
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// The two Files of a question, and what each answer makes of them.
class _Pair {
  _Pair(this.question, this.first, this.found, this._names);
  final SamePath question;
  final FileVersions first;
  final FileVersions found;
  final Names _names;

  String? get _firstDevice => first.versions.lastOrNull?.device;
  bool get _twoDevices =>
      _firstDevice != null && _firstDevice != question.device;

  /// Where each was saved, at the start of a line.
  String get firstOn => switch (_firstDevice) {
    final device? => _names.savedOn(device),
    null => 'There first',
  };
  String get foundOn => _names.savedOn(question.device);

  String _device(String key) =>
      _names.savedOn(key) == 'This device' ? 'this device' : _names.device(key);

  /// Each in a sentence.
  String get _theFirst =>
      _twoDevices ? 'the one from ${_device(_firstDevice!)}' : 'the first';
  String get _theFound =>
      _twoDevices ? 'the one from ${_device(question.device)}' : 'the second';

  /// What answering that they are one File does.
  String get asOne {
    final (newest, other) = question.onTop == question.found.version
        ? (_theFound, _theFirst)
        : (_theFirst, _theFound);
    final last = question.found.modifiedMs == question.thereFirst.modifiedMs
        ? ''
        : 'was changed last and ';
    final name = nameOf(question.thereFirstPath ?? question.path);
    return [
      'They share one history as $name: $newest ${last}is its newest '
          'version, $other stays as an older one.',
      if (question.found.trashed != question.thereFirst.trashed)
        'It is not in the Trash then.',
      'No disk changes: a device that holds the older one keeps it until you '
          'restore the newest there.',
    ].join(' ');
  }

  /// What answering that they are two does.
  String get asTwo {
    const both = 'Both stay, each with its own versions';
    final name = nameOf(question.path);
    return switch ((question.thereFirstPath, question.apart)) {
      (null, _) =>
        '$both. ${_capital(_theFound)} keeps the name $name; another file '
            'took the place of $_theFirst, so that one has no name any more.',
      (final first?, null) =>
        '$both, under the names they have now: ${nameOf(first)} and $name.',
      (_, final to?) =>
        '$both. ${_capital(_theFirst)} keeps the name $name; $_theFound is '
            'listed under one of its own, as ${nameOf(to)}. No file on a disk '
            'is renamed.',
    };
  }

  static String _capital(String text) =>
      text[0].toUpperCase() + text.substring(1);
}

/// A question that waits: its two sides, what tells them apart, and what
/// each answer does.
class _Asked extends StatelessWidget {
  const _Asked(this.pair, this.work, this.live, this.now, {required this.note});
  final _Pair pair;
  final Work work;
  final Live live;
  final DateTime now;

  /// Names the last that is said.
  final Key note;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final question = pair.question;
    final first = question.thereFirst;
    final found = question.found;
    final sides = [
      _Side(
        pair.firstOn,
        switch (question.thereFirstPath) {
          null => 'There first, replaced since',
          final at when at.display != question.path.display =>
            'There first, now ${at.display}',
          _ => 'There first',
        },
        pair.first,
        first,
        this,
      ),
      _Side(
        pair.foundOn,
        'Found ${mid(moment(question.askedMs, now))}',
        pair.found,
        found,
        this,
        tilted: true,
      ),
    ];
    final bytes = (first.size - found.size).abs();
    final apart = (first.modifiedMs - found.modifiedMs).abs();
    return LayoutBuilder(
      builder: (context, room) {
        final scaler = MediaQuery.textScalerOf(context);
        final beside = room.maxWidth >= scaler.scale(420);
        Widget two(List<Widget> parts, double gap) => beside
            ? Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(child: parts[0]),
                  SizedBox(width: gap),
                  Expanded(child: parts[1]),
                ],
              )
            : Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  parts[0],
                  SizedBox(height: gap),
                  parts[1],
                ],
              );
        return Column(
          children: [
            two(sides, 16),
            const SizedBox(height: 22),
            Wrap(
              alignment: WrapAlignment.center,
              spacing: 8,
              runSpacing: 8,
              children: [
                bytes == 0
                    ? const _Check('Same', 'size', same: true)
                    : _Check(sized(bytes), 'apart in size'),
                apart < 1000
                    ? const _Check('Same', 'time of change', same: true)
                    : _Check(_span(apart), 'between their changes'),
              ],
            ),
            const SizedBox(height: 22),
            two([
              _Outcome('One file', pair.asOne),
              _Outcome('Two files', pair.asTwo),
            ], 16),
            const SizedBox(height: 14),
            Text(
              'An answer holds on all your devices, and cannot be taken back. '
              'Nothing waits on it.\n'
              'This is what this device knows now: a change on another that is '
              'not synced yet can still alter which version is newest, or a '
              'name.',
              key: note,
              textAlign: TextAlign.center,
              style: Type.note.copyWith(color: palette.fg2),
            ),
          ],
        );
      },
    );
  }

  static String _span(int ms) {
    final time = Duration(milliseconds: ms);
    return time.inDays > 0
        ? counted(time.inDays, 'day')
        : time.inHours > 0
        ? counted(time.inHours, 'hour')
        : time.inMinutes > 0
        ? counted(time.inMinutes, 'minute')
        : counted(time.inSeconds, 'second');
  }
}

/// One of the two Files.
class _Side extends StatelessWidget {
  const _Side(
    this.device,
    this.role,
    this.file,
    this.newest,
    this.of, {
    this.tilted = false,
  });

  /// Where it was saved.
  final String device;

  /// Which of the two it is.
  final String role;
  final FileVersions file;
  final Newest newest;
  final _Asked of;
  final bool tilted;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final quiet = Type.small.copyWith(color: palette.fg3);
    final can = Possible(file, of.live);
    final version = file.versions.lastOrNull;
    final here = can.current != null && can.current == version?.id
        ? file.onDisk
        : null;
    final name = nameOf(file.path);
    final what = '$name from ${mid(device)}';
    final busy = of.work.operations.busy(file.id);
    return Column(
      children: [
        Container(
          height: 212,
          decoration: BoxDecoration(
            color: palette.card,
            borderRadius: BorderRadius.circular(18),
          ),
          child: Stack(
            children: [
              Center(
                child: Transform.rotate(
                  angle: tilted ? -3 * pi / 180 : 0,
                  child: Sheet(file.path, width: 124),
                ),
              ),
              if (newest.trashed)
                const Badge('In the Trash')
              else if (version == null || !can.here(version))
                const Badge('Not here'),
            ],
          ),
        ),
        const SizedBox(height: 10),
        Text(
          device,
          textAlign: TextAlign.center,
          style: Type.label.copyWith(fontWeight: FontWeight.w600),
        ),
        const SizedBox(height: 2),
        Text(
          '${sized(newest.size)}, changed '
          '${mid(moment(newest.modifiedMs, of.now))}',
          textAlign: TextAlign.center,
          style: quiet,
        ),
        Text(role, textAlign: TextAlign.center, style: quiet),
        const SizedBox(height: 10),
        if (here != null)
          WordButton(
            'Open',
            label: 'Open $what',
            onPress: () => of.work.operations.open(here),
          )
        else if (version != null && can.copy(version))
          WordButton(
            busy ? 'Getting a copy…' : 'Get a copy',
            label: 'Get a copy of $what',
            onPress: busy ? null : () => of.work.copy(file, version),
          )
        else
          Text('No place that has it is known.', style: quiet),
      ],
    );
  }
}

/// Something the two are compared by.
class _Check extends StatelessWidget {
  const _Check(this.value, this.label, {this.same = false});
  final String value;
  final String label;
  final bool same;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
      decoration: BoxDecoration(
        color: same ? palette.greenSoft : palette.amberSoft,
        borderRadius: BorderRadius.circular(Corner.card),
      ),
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: '$value ',
              style: TextStyle(
                fontWeight: FontWeight.w700,
                color: same ? palette.green : palette.amber,
              ),
            ),
            TextSpan(
              text: label,
              style: TextStyle(color: palette.fg2),
            ),
          ],
        ),
        style: Type.note,
      ),
    );
  }
}

/// What an answer does.
class _Outcome extends StatelessWidget {
  const _Outcome(this.answer, this.does);
  final String answer;
  final String does;

  @override
  Widget build(BuildContext context) => MergeSemantics(
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(answer, style: Type.strong),
        const SizedBox(height: 2),
        Text(
          does,
          style: Type.note.copyWith(color: Look.of(context).palette.fg2),
        ),
      ],
    ),
  );
}

/// A question that waits no more.
class _Settled extends StatelessWidget {
  const _Settled(this.found, this.question, {required this.answered});
  final FileVersions? found;
  final SamePath question;

  /// Whether it was from here.
  final bool answered;

  @override
  Widget build(BuildContext context) => Column(
    children: [
      Text(
        answered ? 'You answered this one' : 'This question was settled',
        style: Type.cardTitle,
      ),
      const SizedBox(height: 4),
      Text(
        [
          if (!answered)
            'It was answered on another device or in a terminal, or one of '
                'the files is gone.',
          // Joined, it is found as the other one.
          if (found case final found?)
            found.id == question.thereFirstFile
                ? 'They are one file now.'
                : 'They are not one file.',
        ].join(' '),
        textAlign: TextAlign.center,
        style: TextStyle(color: Look.of(context).palette.fg2),
      ),
    ],
  );
}

/// Words in place of a question.
class _Words extends StatelessWidget {
  const _Words(this.title, {this.action, this.herd = false});
  final String title;
  final (String, VoidCallback)? action;
  final bool herd;

  @override
  Widget build(BuildContext context) => Glass(
    radius: 28,
    padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 80),
    child: Column(
      children: [
        if (herd) ...[
          const SizedBox(width: 320, child: Herd(home: 4)),
          const SizedBox(height: 14),
        ],
        Text(title, textAlign: TextAlign.center, style: Type.headline),
        if (action case (final what, final go)?) ...[
          const SizedBox(height: 14),
          WordButton(what, radius: Corner.pill, height: 36, onPress: go),
        ],
      ],
    ),
  );
}
