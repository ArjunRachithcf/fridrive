import 'dart:async';
import 'dart:math';

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/stage.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'costs.dart';
import 'file_parts.dart';
import 'files.dart';
import 'notice.dart';
import 'operations.dart' hide Stage;
import 'panel.dart';
import 'question_stage.dart';
import 'section.dart';
import 'status_line.dart';
import 'work.dart';

/// Questions: what FriDrive cannot settle on its own, one at a time. An
/// answer is chosen first, which shows what it does, and then given: it can
/// never be taken back.
class QuestionsPage extends StatefulWidget {
  const QuestionsPage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
  });

  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<QuestionsPage> createState() => _QuestionsPageState();
}

class _QuestionsPageState extends State<QuestionsPage> {
  Work get _work => widget.work;
  Questions get _questions => _work.questions;

  /// The question shown, that with how it is, and that with all that is said
  /// of it and of its answers.
  String? _id;
  String? _seen;
  String? _said;

  /// The answer chosen for what [_said] says, to be given by a second press.
  Choice? _chosen;

  /// Why the one chosen before is not any more.
  String? _dropped;

  /// Runs while the question shown, or what is said of it, is too new for a
  /// press to be meant for it.
  Timer? _appearing;
  bool get _justShown => _appearing?.isActive ?? true;

  /// Runs while what the answer chosen does is too new for it to be given.
  Timer? _settling;
  bool get _tooSoon => _justShown || (_settling?.isActive ?? false);

  /// Runs after every press: one of a run of them is not meant for what is
  /// there by then.
  Timer? _pressed;
  static const _run = Duration(milliseconds: 400);

  /// Whether a press now is one of a run.
  bool _again() {
    final again = _pressed?.isActive ?? false;
    _pressed?.cancel();
    _pressed = Timer(_run, () {});
    return again;
  }

  /// Whether an answer to the one shown is on its way.
  var _answering = false;

  /// The question, and the button that gives the answer chosen.
  final _stage = FocusNode();
  final _give = FocusNode();

  /// The end of what is said of the answers.
  final _end = GlobalKey();

  late final _all = Listenable.merge([
    _questions,
    _questions.first,
    _questions.found,
  ]);

  @override
  void initState() {
    super.initState();
    _all.addListener(_follow);
    _work.operations.addListener(_ended);
    _work.sectionKeys = _key;
    // Once this is built, as it tells those that listen.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _questions.open();
    });
  }

  @override
  void dispose() {
    _all.removeListener(_follow);
    _work.operations.removeListener(_ended);
    if (_work.sectionKeys == _key) _work.sectionKeys = null;
    _settling?.cancel();
    _appearing?.cancel();
    _pressed?.cancel();
    _stage.dispose();
    _give.dispose();
    super.dispose();
  }

  (Question, Asking)? get _shown =>
      _questions.at < 0 ? null : _questions.all[_questions.at];

  void _follow() {
    final shown = _shown;
    final seen = switch (shown) {
      null => null,
      (SameFile(:final pair), final how) => '${pair.id} ${pair.seen} $how',
      (Joining(:final id, :final asking), final how) =>
        '$id ${asking.code} ${asking.replaces} $how',
    };
    final pair = switch (shown) {
      (SameFile(:final pair), _) => _pair(pair),
      _ => null,
    };
    final said = '$seen ${pair?.asOne} ${pair?.asTwo}';
    if (said == _said) return;
    final same = shown != null && shown.$1.id == _id;
    final busy = shown != null && _busy(shown.$1);
    _answering = busy;
    if (same && busy && shown.$2 != Asking.waiting) {
      // The answer on its way did that, and it is only not said yet.
      _dropped = null;
    } else {
      _drop(quietly: busy, switch (shown) {
        (_, Asking.waiting) when same && _chosen != null =>
          'What this is about changed just now, so your choice was dropped. '
              'Look again, then choose.',
        // Its Files may have been read first, and were another then.
        (_, Asking.settled) when same && (_chosen ?? _dropped) != null =>
          'You had chosen an answer. It was not given.',
        _ => null,
      });
    }
    _said = said;
    _appear();
    if (seen == _seen) return;
    final changed = same && shown.$2 == Asking.waiting;
    _id = shown?.$1.id;
    _seen = seen;
    if (!same) WidgetsBinding.instance.addPostFrameCallback((_) => _toTop());
    if (_questions.known || shown != null) {
      _say(switch (shown) {
        null => 'No questions',
        (Joining(), Asking.settled || Asking.answered) =>
          'This device asks no more',
        (_, Asking.settled || Asking.answered) => 'This question is settled',
        (SameFile(:final pair), _) when changed =>
          '${nameOf(pair.path)} changed. Look at the two files again',
        (final question, _) => '${_asks(question)} ${_place()}',
      });
    }
  }

  /// Nothing is chosen any more, [why] being said if a choice was lost;
  /// [quietly] while an answer is on its way, as that may have been taken.
  void _drop(String? why, {required bool quietly}) {
    if (_give.hasFocus) _stage.requestFocus();
    if (why != null && _chosen != null && !quietly) _say(why);
    if (why != null || _chosen != null || _dropped != null) {
      setState(() {
        _chosen = null;
        _dropped = why;
      });
    }
  }

  void _settle() {
    _settling?.cancel();
    _settling = Timer(settling, () => setState(() {}));
  }

  void _appear() {
    _appearing?.cancel();
    _appearing = Timer(settling, () => setState(() {}));
  }

  /// Once an answer came back, what is said of the question is there again,
  /// and is to be read again.
  void _ended() {
    final shown = _shown;
    final busy = shown != null && _busy(shown.$1);
    if (_answering && !busy) {
      setState(_appear);
      // Once it is known whether it was taken.
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || _shown?.$2 != Asking.waiting) return;
        if (_dropped case final why?) _say(why);
      });
    }
    _answering = busy;
  }

  /// Another question is read from its start.
  void _toTop() {
    if (!mounted) return;
    final position = Scrollable.of(context).position;
    final here = context.findRenderObject()!;
    final top = RenderAbstractViewport.of(here).getOffsetToReveal(here, 0);
    position.jumpTo(min(position.pixels, max(0, top.offset - 16)));
  }

  void _say(String words) => SemanticsService.sendAnnouncement(
    View.of(context),
    words,
    TextDirection.ltr,
  );

  static String _asks(Question question) => switch (question) {
    SameFile(:final pair) => 'Same ${nameOf(pair.path)}?',
    Joining() => 'Let a device in?',
  };

  /// [question] among the others.
  String _named(Question question) => switch (question) {
    Joining(:final asking)
        when _questions.all.where((q) => q.$1 is Joining).length > 1 =>
      'Let ${asking.code} in?',
    _ => _asks(question),
  };

  String _place() {
    final all = _questions.all;
    final gone = all.where((q) => q.$2 != Asking.waiting).length;
    final joins = all
        .where((q) => q.$1 is Joining && q.$2 == Asking.waiting)
        .length;
    // Those not read yet are only counted.
    final count = _questions.more
        ? max(all.length, gone + joins + widget.live.status.questions)
        : all.length;
    return '${grouped(_questions.at + 1)} of ${grouped(count)}';
  }

  /// What [question] is about, once both its Files were read as it names
  /// them.
  Pair? _pair(SamePath question) {
    final first = _questions.first.file;
    final found = _questions.found.file;
    bool as(FileVersions? file, Newest newest) =>
        file != null && (file.versions.lastOrNull?.id ?? '') == newest.version;
    return as(first, question.thereFirst) && as(found, question.found)
        ? Pair(question, first!, found!, Names(widget.live))
        : null;
  }

  bool _busy(Question question) => _work.operations.busy(switch (question) {
    SameFile(:final pair) => _work.operations.about(pair),
    Joining(:final asking) => Operations.device(asking.device),
  });

  /// Whether what is shown can be answered.
  bool get _ready => switch (_shown) {
    (final question, Asking.waiting) when !_busy(question) =>
      question is! SameFile || _pair(question.pair) != null,
    _ => false,
  };

  /// What answering [question] with [choice] does.
  String _does(Question question, Choice choice) =>
      switch ((question, choice)) {
        (SameFile(:final pair), Choice.first) => _pair(pair)?.asOne ?? '',
        (SameFile(:final pair), Choice.second) => _pair(pair)?.asTwo ?? '',
        (Joining(:final asking), Choice.first) => [
          'It gets your whole library: the names and the history of every '
              'file, and it can read your copies. It can be removed later, '
              'but what it has read by then it has.',
          ...lasting(asking, Names(widget.live)),
          if (_lasts(asking)) 'What that costs is shown first.',
          'Only do it if that device shows ${asking.code}.',
        ].join(' '),
        (Joining(), Choice.second) =>
          'It is told no, and gets nothing. It can ask again, with the same '
              'ticket while that holds.',
      };

  /// Whether letting in [asking] does more than that, which is asked about
  /// once more.
  static bool _lasts(JoinAsking asking) =>
      asking.replaces != null || asking.recovered;

  void _choose(Choice choice) {
    final again = _again();
    if (!_ready || _chosen == choice) return;
    if (_justShown || again) {
      _say('Nothing was chosen. Look at the question, then choose');
      return;
    }
    setState(() {
      _chosen = choice;
      _dropped = null;
      // What it does is only just being said.
      _settle();
    });
    _say(_does(_shown!.$1, choice));
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _chosen == null) return;
      _give.requestFocus();
      _toEnd();
    });
  }

  void _unchoose() {
    final by = _give.hasFocus;
    setState(() => _chosen = null);
    if (by) _stage.requestFocus();
  }

  /// How far the page is to be scrolled for what the answer does, and the
  /// button that gives it, to be on the screen to their end.
  double? get _toSee {
    final end = _end.currentContext?.findRenderObject();
    if (end == null) return null;
    final position = Scrollable.of(context).position;
    return min(
      RenderAbstractViewport.of(end).getOffsetToReveal(end, 1).offset + 14,
      position.maxScrollExtent,
    );
  }

  void _toEnd() {
    final position = Scrollable.of(context).position;
    final to = _toSee;
    if (to == null || position.pixels >= to) return;
    MediaQuery.disableAnimationsOf(context)
        ? position.jumpTo(to)
        : position.animateTo(to, duration: Motion.quick, curve: Motion.out);
  }

  /// Gives the answer chosen to the question it was chosen for.
  void _answer() {
    final again = _again();
    // By now its time may have run out.
    _questions.look();
    final choice = _chosen;
    if (choice == null || !_ready) return;
    final question = _shown!.$1;
    if (Scrollable.of(context).position.pixels + 1 < (_toSee ?? 0)) {
      setState(_settle);
      _say('This is what the answer does. Press again to give it');
      _toEnd();
      return;
    }
    if (_tooSoon || again) {
      _say('Not answered. Look at what it does, then press again');
      return;
    }
    final oneOrIn = choice == Choice.first;
    switch (question) {
      case SameFile(:final pair):
        _work.answer(pair, oneFile: oneOrIn);
      case Joining(:final asking) when oneOrIn && _lasts(asking):
        _confirmJoin(asking);
      case Joining(:final asking):
        _work.answerJoin(asking, letIn: oneOrIn);
    }
  }

  /// Leaves a question that waits no more, once it could be read that it does:
  /// the press may be meant to answer it.
  void _goOn() {
    if (!_again() && !_justShown) return _questions.next();
    _say('This one waits no more. Press again to go on');
  }

  void _confirmJoin(JoinAsking asking, {bool changed = false}) =>
      _work.confirm(changed: changed, (live) => _lettingIn(asking, live));

  Lasting _lettingIn(JoinAsking asking, Live live) {
    final names = Names(live);
    final old = asking.replaces;
    final on = old == null ? null : names.device(old);
    return Lasting(
      title: old == null
          ? 'Let in a device that takes over places?'
          : 'Let in a device in place of ${names.device(old)}?',
      lead: [
        'Only if the new device shows the code ${asking.code}.',
        if (old != null)
          '${capital(names.device(old))} is removed from your library for '
              'good. It can only come back by joining as a new device.'
        else
          'It recovered your library from its copies.',
      ].join(' '),
      step: CostOf.joining,
      id: asking.id,
      still: (_) => _work.questions.waits(Joining.idOf(asking)),
      costs: (cost) => [
        ...costsOf(cost, on: on),
        if (cost.stores.isNotEmpty)
          (
            Tone.trouble,
            old == null
                ? 'This device puts no more copies in '
                      '${allTaken(cost.stores, names)}: the other one takes '
                      'over from here once they synced.'
                : unreached(cost.stores, names),
          )
        else if (old == null)
          (Tone.good, 'This device gives up none of its places.'),
        if (on != null)
          (
            Tone.quiet,
            '${capital(on)} is removed only once the new device holds your '
                'library, which can take a minute. If what it costs is '
                'something else by then, you are told.',
          ),
      ],
      toDoIt: 'let it in',
      action: 'Let it in',
      gone:
          'This device asks no more. It was let in or turned away elsewhere, '
          'stopped asking, or its time ran out.',
      take: (cost) => _work.answerJoin(
        asking,
        letIn: true,
        cost: cost,
        costs: (cost) => [
          for (final (_, words) in costsOf(cost, on: on)) words,
          if (cost.stores.isNotEmpty) unreached(cost.stores, names),
        ],
        changed: () => _confirmJoin(asking, changed: true),
      ),
    );
  }

  /// The keys of this section, wherever the focus is in the window. A button
  /// that has it takes Enter itself.
  KeyEventResult _key(KeyEvent event) {
    final keys = HardwareKeyboard.instance;
    if (_shown == null ||
        keys.isControlPressed ||
        keys.isMetaPressed ||
        keys.isAltPressed) {
      return KeyEventResult.ignored;
    }
    final at = _questions.at;
    switch (event.logicalKey) {
      case LogicalKeyboardKey.digit1 || LogicalKeyboardKey.numpad1:
        _choose(Choice.first);
      case LogicalKeyboardKey.digit2 || LogicalKeyboardKey.numpad2:
        _choose(Choice.second);
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        _shown!.$2 != Asking.waiting && !_busy(_shown!.$1)
            ? _goOn()
            : _answer();
      case LogicalKeyboardKey.escape when _chosen != null && _ready:
        _unchoose();
      case LogicalKeyboardKey.arrowLeft:
        if (at > 0) _questions.show(at - 1);
      case LogicalKeyboardKey.arrowRight:
        if (at + 1 < _questions.all.length) _questions.show(at + 1);
      default:
        // On some keyboards the digits need Shift.
        switch (event.character) {
          case '1':
            _choose(Choice.first);
          case '2':
            _choose(Choice.second);
          default:
            return KeyEventResult.ignored;
        }
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_all, _work.operations]),
    builder: (context, _) => Center(
      child: ConstrainedBox(
        constraints: BoxConstraints(
          maxWidth: MediaQuery.textScalerOf(context).scale(980),
        ),
        child: Column(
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
                  child: Text(Section.questions.label, style: Type.title),
                ),
                if (_shown != null)
                  _Chips(_questions, place: _place(), named: _named),
              ],
            ),
            const SizedBox(height: 12),
            switch (_shown) {
              (final question, final how) => _question(context, question, how),
              null when _questions.failure != null => QuestionWords(
                'FriDrive did not give the questions',
                action: ('Try again', _questions.refresh),
              ),
              null when !_questions.known => const QuestionWords(
                'Reading the questions…',
              ),
              null => QuestionWords(
                'No questions',
                more:
                    'Nothing waits on you. When FriDrive cannot tell something '
                    'by itself, such as whether two files are one, it asks '
                    'here. A question never holds anything up.',
                action: ('Back to this week', () => _work.go(Section.week)),
              ),
            },
          ],
        ),
      ),
    ),
  );

  Widget _question(BuildContext context, Question question, Asking how) {
    final busy = _busy(question);
    // Taken by the Agent, and only not said so yet.
    final waits = how == Asking.waiting || busy;
    // Holds the focus where nothing on it does: nothing is to be pressed by
    // an Enter meant for something else.
    return Focus(
      focusNode: _stage,
      autofocus: true,
      skipTraversal: true,
      child: Stage(
        firs: false,
        child: SwapIn(
          key: ValueKey(question.id),
          child: waits
              ? Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    _object(question),
                    _foot(context, question, busy: busy),
                  ],
                )
              : _settled(question, how),
        ),
      ),
    );
  }

  /// What the question is about.
  Widget _object(Question question) {
    switch (question) {
      case Joining(:final asking):
        return JoinObject(
          asking,
          widget.live,
          widget.now,
          chosen: _chosen,
          several:
              _questions.all
                  .where((q) => q.$1 is Joining && q.$2 == Asking.waiting)
                  .length >
              1,
          busy: _busy(question),
        );
      case SameFile(pair: final asked):
        final pair = _pair(asked);
        final failed =
            (_questions.first.failure ?? _questions.found.failure) != null;
        return PairObject(
          asked,
          pair,
          _work,
          widget.live,
          widget.now,
          title: _asks(question),
          chosen: _chosen,
          onAgain: failed ? _questions.refresh : null,
        );
    }
  }

  /// The answers, and once one is chosen what it does and the press that
  /// gives it.
  Widget _foot(BuildContext context, Question question, {required bool busy}) {
    final palette = Look.of(context).palette;
    final chosen = _chosen;
    final (one, two) = switch (question) {
      SameFile() => ('They are one file', 'They are two files'),
      Joining() => ('It shows this code: let it in', 'Turn it away'),
    };
    final small = Type.small.copyWith(color: palette.text);
    final answers = [
      for (final (choice, text) in [(Choice.first, one), (Choice.second, two)])
        _Answer(
          text,
          keys: choice == Choice.first ? '1' : '2',
          chosen: chosen == choice,
          early: _justShown,
          onPress: _ready ? () => _choose(choice) : null,
        ),
    ];
    return ClipRRect(
      key: _end,
      borderRadius: const BorderRadius.vertical(
        bottom: Radius.circular(Corner.stage),
      ),
      child: Container(
        padding: const EdgeInsets.fromLTRB(24, 14, 24, 18),
        decoration: BoxDecoration(
          color: palette.well,
          border: Border(top: BorderSide(color: palette.panelEdge)),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            LayoutBuilder(
              builder: (context, room) =>
                  room.maxWidth >= MediaQuery.textScalerOf(context).scale(450)
                  ? IntrinsicHeight(
                      child: Row(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          Expanded(child: answers.first),
                          const SizedBox(width: 10),
                          Expanded(child: answers.last),
                        ],
                      ),
                    )
                  : Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        answers.first,
                        const SizedBox(height: 10),
                        answers.last,
                      ],
                    ),
            ),
            const SizedBox(height: 10),
            if (_dropped case final why? when !busy) ...[
              Surface(
                radius: Corner.control,
                solid: true,
                padding: const EdgeInsets.symmetric(
                  horizontal: 12,
                  vertical: 8,
                ),
                child: Marked(
                  Tone.waiting,
                  child: Text(why, style: Type.strong),
                ),
              ),
              const SizedBox(height: 10),
            ],
            if (busy)
              Text(switch (question) {
                SameFile() => 'Giving your answer…',
                Joining() when chosen == Choice.second =>
                  'Turning the device away…',
                Joining() =>
                  'Letting the device in. It takes your library in, which can '
                      'take a minute.',
              })
            else if (chosen == null)
              Text(switch (question) {
                SameFile() =>
                  'Choosing an answer first shows what it does, above and here. '
                      'Nothing waits on this question.',
                Joining() => 'Choosing an answer first shows what it does, above and here.',
              }, style: small)
            else ...[
              Text.rich(
                TextSpan(
                  children: [
                    const TextSpan(
                      text: 'What this does. ',
                      style: Type.strong,
                    ),
                    TextSpan(text: _does(question, chosen)),
                  ],
                ),
              ),
              const SizedBox(height: 8),
              Text(switch (question) {
                SameFile() =>
                  'An answer holds on all your devices, and cannot be taken '
                      'back. This is what this device knows now: a change on '
                      'another that is not synced yet can still alter which '
                      'version is newest, or a name.',
                Joining() => 'This cannot be taken back.',
              }, style: small),
              const SizedBox(height: 8),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  _giver(question, chosen),
                  WordButton('Not yet', quiet: true, onPress: _unchoose),
                ],
              ),
            ],
          ],
        ),
      ),
    );
  }

  Widget _giver(Question question, Choice chosen) {
    final (text, label) = switch ((question, chosen)) {
      (SameFile(), Choice.first) => ('Answer: one file', null),
      (SameFile(), Choice.second) => ('Answer: two files', null),
      (Joining(:final asking), Choice.first) => (
        'Let ${asking.code} in${_lasts(asking) ? '…' : ''}',
        'Let in the device with the code ${asking.code}',
      ),
      (Joining(:final asking), Choice.second) => (
        'Turn ${asking.code} away',
        'Turn away the device with the code ${asking.code}',
      ),
    };
    return WordButton(
      text,
      label: label,
      keys: 'Enter',
      main: true,
      early: _tooSoon,
      focus: _give,
      onPress: _answer,
    );
  }

  /// A question that waits no more.
  Widget _settled(Question question, Asking how) {
    final answered = how == Asking.answered;
    final (title, more) = switch (question) {
      _ when answered => (
        'You answered this one',
        switch (question) {
          SameFile(:final pair) => _outcome(pair),
          Joining() => '',
        },
      ),
      SameFile(:final pair) => (
        'This question was settled',
        [
          'It was answered on another device or in a terminal, or one of the '
              'files is gone.',
          _outcome(pair),
        ].join(' '),
      ),
      Joining(:final asking) => (
        'This device asks no more',
        'The one with the code ${asking.code} was let in or turned away '
            'elsewhere, stopped asking, or its time ran out.',
      ),
    };
    final waiting = _questions.all.any((q) => q.$2 == Asking.waiting);
    return QuestionRest(
      title,
      over: question is SameFile ? _asks(question) : null,
      more: [more, ?_dropped].where((m) => m.isNotEmpty).join(' '),
      button: WordButton(
        waiting ? 'Next question' : 'Done',
        keys: 'Enter',
        early: _justShown,
        onPress: _goOn,
      ),
    );
  }

  /// Joined, the one found second is found as the other one.
  String _outcome(SamePath pair) => switch (_questions.found.file) {
    final found? =>
      found.id == pair.thereFirstFile
          ? 'They are one file now.'
          : 'They are not one file.',
    null => '',
  };
}

/// The questions around the one shown, to go to each.
class _Chips extends StatelessWidget {
  const _Chips(this.questions, {required this.place, required this.named});
  final Questions questions;
  final String place;
  final String Function(Question) named;

  /// The most there is room for.
  static const _most = 3;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final all = questions.all;
    final from = max(0, min(questions.at - _most ~/ 2, all.length - _most));
    return Wrap(
      spacing: 6,
      runSpacing: 6,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        if (all.length == 1 || all.length > _most || questions.more)
          Padding(
            padding: const EdgeInsets.only(right: 6),
            child: Text(
              place,
              semanticsLabel: 'Question $place',
              style: TextStyle(
                color: palette.muted,
                fontFeatures: const [FontFeature.tabularFigures()],
              ),
            ),
          ),
        if (all.length > 1)
          for (final (i, (question, how)) in all.indexed.skip(from).take(_most))
            _chip(context, i, question, how),
      ],
    );
  }

  Widget _chip(BuildContext context, int at, Question question, Asking how) {
    final palette = Look.of(context).palette;
    final shown = at == questions.at;
    final waits = how == Asking.waiting;
    final name = named(question);
    return Pressable(
      label: 'Question ${at + 1}, $name${waits ? '' : ', settled'}',
      selected: shown,
      radius: 17,
      fill: shown ? palette.selected : palette.panel,
      hover: shown ? palette.selected : null,
      onPress: () => questions.show(at),
      child: Container(
        constraints: BoxConstraints(
          minHeight: 34,
          maxWidth: MediaQuery.textScalerOf(context).scale(250),
        ),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(17),
          border: Border.all(color: shown ? palette.accent : palette.panelEdge),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            ToneMark(waits ? Tone.asks : Tone.good, size: 14),
            const SizedBox(width: 6),
            Flexible(
              child: Text(
                name,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: 14,
                  fontWeight: shown ? FontWeight.w600 : null,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// One of the two answers: blue once it is chosen.
class _Answer extends StatelessWidget {
  const _Answer(
    this.text, {
    required this.keys,
    required this.chosen,
    required this.early,
    required this.onPress,
  });
  final String text;
  final String keys;
  final bool chosen;

  /// Whether it is too soon to choose it, as in [WordButton].
  final bool early;

  /// None while the question cannot be answered.
  final VoidCallback? onPress;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final off = onPress == null || early;
    final color = chosen
        ? palette.onAccent
        : off
        ? palette.muted
        : palette.onButton;
    final fill = chosen
        ? palette.accent
        : off
        ? palette.panelSolid
        : palette.button;
    final words = Container(
      constraints: const BoxConstraints(minHeight: 50),
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
      child: Row(
        children: [
          Expanded(
            child: Text(text, style: Type.heading.copyWith(color: color)),
          ),
          const SizedBox(width: 10),
          Keys(keys, on: color),
        ],
      ),
    );
    if (onPress case final onPress?) {
      return Pressable(
        label: text,
        selected: chosen,
        radius: 16,
        fill: fill,
        hover: chosen
            ? palette.accent
            : off
            ? palette.panelSolid
            : palette.buttonHover,
        off: early,
        onPress: onPress,
        child: words,
      );
    }
    return Semantics(
      button: true,
      enabled: false,
      selected: chosen,
      label: text,
      excludeSemantics: true,
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: fill,
          borderRadius: BorderRadius.circular(16),
        ),
        child: words,
      ),
    );
  }
}
