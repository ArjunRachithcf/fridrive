import 'dart:async';

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/balanced.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/stage.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'add_place.dart';
import 'cards.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'operations.dart' hide Stage;
import 'panel.dart' hide FieldBox;
import 'rule_picture.dart';
import 'section.dart';
import 'status_line.dart';
import 'work.dart';

/// Rules: how many Copies each File should have, and where; whether it is so;
/// and the way to change that, once what a change does was shown.
class RulesPage extends StatefulWidget {
  const RulesPage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
  });

  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<RulesPage> createState() => _RulesPageState();
}

/// What `init` gives a new Library, offered first to one without a Rule.
const _usual = Rule(2, 2, 1);

/// Rules under a name, with what each is good for.
const _named = [
  (
    _usual,
    'Two copies, one elsewhere',
    'Your files outlast a broken disk, and a fire or theft at home. A new '
        'library starts with this.',
  ),
  (
    Rule(3, 2, 1),
    'Three copies, one elsewhere',
    'They outlast the loss of any two places.',
  ),
  (
    Rule(2, 1, 0),
    'Two copies, anywhere',
    'A fire or theft at home can take both.',
  ),
  (
    Rule(1, 1, 0),
    'One copy',
    'If its disk breaks, a file’s versions are gone.',
  ),
];

class _RulesPageState extends State<RulesPage> {
  Work get _work => widget.work;
  Rule? get _rule => widget.live.status.rule;

  /// What the person chose and did not save; null while that is the Rule.
  Rule? _chosen;

  /// The Rule shown.
  Rule? get _at => _chosen ?? _rule;

  /// Whether the numbers are set one by one, and no Rule with a name is
  /// picked. The person says so, or else the Rule does.
  bool? _picksOwn;
  bool get _own =>
      _picksOwn ?? (_at != null && _named.every((named) => named.$1 != _at));

  /// What the Agent said last of what a Rule does, and which.
  (Rule, RuleEffect)? _said;
  RuleEffect? get _effect => _said?.$1 == _at ? _said?.$2 : null;

  /// Why there is none of the Rule shown.
  String? _none;

  /// The Rule saved here last, until the Agent tells it as the one set. What
  /// the status says of the Files is of the one before until then.
  Rule? _saved;

  /// The Rule sent to be saved last, which is no change made elsewhere.
  Rule? _sent;

  /// Something that changed under the person's hands.
  String? _told;

  /// Counts what was asked, as only the last answer is of use.
  var _asks = 0;

  /// Runs while what it does only just changed by itself: a press then was
  /// meant for what was shown before.
  Timer? _settling;

  @override
  void initState() {
    super.initState();
    _offer();
    _ask();
  }

  /// Has something chosen where there is no Rule to show.
  void _offer() {
    if (_rule == null && !widget.live.status.ruleCatchingUp) _chosen ??= _usual;
  }

  @override
  void didUpdateWidget(RulesPage old) {
    super.didUpdateWidget(old);
    final was = old.live.status;
    final now = widget.live.status;
    if (widget.live.read != old.live.read) _saved = null;
    if (was.rule != now.rule) {
      _saved = null;
      if (_chosen == now.rule) {
        _chosen = null;
        _told = null;
      } else if (_chosen != null && now.rule != null && now.rule != _sent) {
        _told =
            'The rule was changed elsewhere just now. ${ruleInWords(now.rule!)} '
            'What you chose here is not saved.';
        _say(_told!);
      }
      _sent = null;
    }
    _offer();
    Set<String> places(Status status) => {for (final s in status.stores) s.id};
    if (was.rule != now.rule ||
        was.ruleCatchingUp != now.ruleCatchingUp ||
        widget.live.read != old.live.read ||
        places(was).length != places(now).length ||
        !places(was).containsAll(places(now))) {
      _ask();
    }
  }

  @override
  void dispose() {
    _settling?.cancel();
    super.dispose();
  }

  void _say(String words) => SemanticsService.sendAnnouncement(
    View.of(context),
    words,
    TextDirection.ltr,
  );

  /// Shows what [rule] does, one of those with a name unless [own].
  void _choose(Rule rule, {bool own = false}) {
    if (own != _own) setState(() => _picksOwn = own);
    if (rule == _at) return;
    _settling?.cancel();
    setState(() {
      _chosen = rule == _rule ? null : rule;
      _none = null;
      _told = null;
    });
    _ask();
  }

  /// Back to the Rule there is.
  void _leave() {
    _choose(_rule!);
    setState(() => _picksOwn = null);
  }

  /// Has the Agent say what the Rule shown does, now.
  Future<void> _ask() async {
    final ask = ++_asks;
    final chosen = _chosen;
    final at = _at;
    if (at == null || widget.live.status.ruleCatchingUp) return;
    RuleEffect? effect;
    String? none;
    try {
      effect = await _work.calls.ruleEffect(at);
    } on Refused catch (why) {
      none = why.error.reason == Reason.badRule
          ? 'These do not go together: each kind of storage and each copy in '
                'another location needs a copy of its own. Ask for more '
                'copies, or for less of the others.'
          : 'FriDrive did not say what this does, so it cannot be saved now. '
                'It says: ${why.error.message}';
    } on AgentFailure {
      none = 'FriDrive did not say what this does, so it cannot be saved now.';
    }
    if (!mounted || ask != _asks) return;
    final before = _effect;
    setState(() {
      _said = effect == null ? null : (at, effect);
      _none = none;
      if (chosen == null) return;
      if (before != null && effect != null && before.seen != effect.seen) {
        _settling?.cancel();
        _settling = Timer(settling, () => setState(() {}));
      }
    });
    if (chosen == null) return;
    if (before?.seen != effect?.seen || none != null) {
      _say(
        [
          ?none,
          if (effect != null)
            for (final (_, words) in _does(effect, chosen)) words,
        ].join(' '),
      );
    }
  }

  Future<void> _save() async {
    final chosen = _chosen, effect = _effect;
    // A second press may come before this is drawn as saved.
    if (chosen == null || effect == null || chosen == _saved) return;
    if (_settling?.isActive ?? false) {
      setState(
        () => _told =
            'Nothing was saved, as what this does changed only just then. '
            'Look at it, then save again.',
      );
      return _say(_told!);
    }
    setState(() => _told = null);
    _sent = chosen;
    final saved = await _work.operations.setRule(chosen, effect);
    if (!mounted) return;
    setState(() {
      if (saved && _chosen == chosen) _saved = chosen;
    });
    // What it does may be another by now.
    if (!saved) _ask();
  }

  /// What saving [rule] does, as the Agent says it.
  List<Say> _does(RuleEffect effect, Rule rule) {
    final live = widget.live;
    final names = Names(live);
    final now = _rule;
    final less =
        now != null &&
        (rule.copies < now.copies ||
            rule.media < now.media ||
            rule.offsite < now.offsite);
    final lacks = effect.unmeetable;
    // Another Device keeps a Copy only then.
    final last = [
      for (final store in live.status.stores)
        if (store.device case final device?
            when store.kind == StoreKind.vault &&
                effect.stores.contains(store.id))
          names.device(device),
    ];
    return [
      if (effect.filesShort > 0)
        (
          Tone.quiet,
          '${counted(effect.filesShort, 'file')} '
              '${effect.filesShort == 1 ? 'lacks' : 'lack'} '
              '${copies(effect.copiesShort)} for this. FriDrive makes them by '
              'itself${lacks == null ? '' : ', as far as there are places'}.',
        )
      else if (live.status.files > 0)
        (Tone.quiet, 'Every file has this already.'),
      if (effect.copiesShort > 0 && last.isNotEmpty)
        (
          Tone.quiet,
          '${capital(last.join(' and '))} would hold copies on '
              '${last.length == 1 ? 'its' : 'their'} own disk, as no other '
              'place is left.',
        ),
      for (final (:device, copies: count) in effect.letGo)
        (
          Tone.waiting,
          device == live.self
              ? 'About ${copies(count)} on this device '
                    '${count == 1 ? 'is' : 'are'} let go of. FriDrive kept '
                    '${count == 1 ? 'it' : 'them'} here only as the rule asked '
                    'for more than other places hold.'
              : 'About ${copies(count)} on ${names.device(device)} '
                    '${count == 1 ? 'is' : 'are'} let go of. FriDrive kept '
                    '${count == 1 ? 'it' : 'them'} there only as the rule asked '
                    'for more than other places hold.',
        ),
      if (less)
        (
          Tone.quiet,
          'No ${effect.letGo.isEmpty ? '' : 'other '}copy is removed, and no '
              'saved version is lost. Files you add or change later get only '
              'what this asks for.'
              '${effect.letGo.isEmpty ? '' : ' Copies let go of have to be '
                        'made anew if you ask for more again.'}',
        ),
      if (rule.copies == 1)
        (Tone.waiting, 'If its disk breaks, a file’s versions are gone.'),
      if (lacks != null)
        (
          Tone.waiting,
          'Your places cannot hold this. It takes '
              '${lacks.needs.map(needed).join(', and ')}. You can save it, and '
              'add that later.',
        ),
    ];
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _work.operations,
    builder: (context, _) => Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 1300),
        child: LayoutBuilder(
          builder: (context, room) {
            const gap = 16.0;
            final beside =
                room.maxWidth >= MediaQuery.textScalerOf(context).scale(780);
            final wide = room.maxWidth - gap;
            final now = _saved == null
                ? _Now.of(widget.live, widget.now, _work, _choose)
                : null;
            final parts = [
              SizedBox(
                width: beside ? wide * 0.4 : room.maxWidth,
                // Each by where things stand, as some come and go.
                child: FocusTraversalGroup(child: _choices(context)),
              ),
              const SizedBox.square(dimension: gap),
              SizedBox(
                width: beside ? wide * 0.6 : room.maxWidth,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    FocusTraversalGroup(
                      child: Stage(alp: false, child: _stage(context)),
                    ),
                    if (now != null) ...[
                      const SizedBox(height: gap),
                      FocusTraversalGroup(child: now),
                    ],
                  ],
                ),
              ),
            ];
            return beside
                ? Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: parts,
                  )
                : Column(children: parts);
          },
        ),
      ),
    ),
  );

  /// What there is to ask for.
  Widget _choices(BuildContext context) {
    final palette = Look.of(context).palette;
    final own = _own;
    final at = _at;
    return Surface(
      padding: const EdgeInsets.fromLTRB(20, 20, 20, 24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            header: true,
            child: Text(Section.rules.label, style: Type.title),
          ),
          const SizedBox(height: 7),
          Text(
            'One rule holds for every file: how many copies FriDrive keeps of '
            'it, and where. The files on your disk do not count, only '
            'FriDrive’s own encrypted copies.',
            style: TextStyle(color: palette.muted),
          ),
          if (at != null && !widget.live.status.ruleCatchingUp) ...[
            const SizedBox(height: 18),
            Semantics(
              header: true,
              child: const Text('What to ask for', style: Type.heading),
            ),
            const SizedBox(height: 8),
            for (final (rule, name, why) in _named)
              _Choice(
                name,
                why,
                now: rule == (_saved ?? _rule),
                picked: !own && rule == at,
                onPick: () => _choose(rule),
              ),
            _Choice(
              'Your own',
              'Set each number yourself.',
              now:
                  own &&
                  at == (_saved ?? _rule) &&
                  _named.every((named) => named.$1 != at),
              picked: own,
              onPick: () => _choose(at, own: true),
            ),
            if (own) ..._numbers(at),
          ],
        ],
      ),
    );
  }

  /// The numbers of [at], each to be set. One set beyond the most in a
  /// terminal can be lowered.
  List<Widget> _numbers(Rule at) {
    Widget number(
      String title,
      String note,
      int now, {
      required int least,
      required int most,
      required Rule Function(int) made,
    }) => _Number(
      title,
      note,
      now,
      least: least,
      most: most,
      onSet: (n) {
        _say('$title: $n');
        _choose(made(n), own: true);
      },
    );
    return [
      number(
        'How many copies',
        'Of each file, in FriDrive’s places.',
        at.copies,
        least: 1,
        most: 5,
        made: (n) => Rule(n, at.media, at.offsite),
      ),
      number(
        'On different kinds of storage',
        'A device’s disk, an external disk and the cloud break in different '
            'ways.',
        at.media,
        least: 1,
        most: 3,
        made: (n) => Rule(at.copies, n, at.offsite),
      ),
      number(
        'In another location',
        'Such as Proton Drive. It is there after a fire or theft at home.',
        at.offsite,
        least: 0,
        most: 2,
        made: (n) => Rule(at.copies, at.media, n),
      ),
    ];
  }

  /// The Rule shown: in words, where the Copies of a File would go, what it
  /// does here, and the way to save it.
  Widget _stage(BuildContext context) {
    final at = _at;
    final line = StatusLine.of(widget.live, widget.now);
    if (at == null || widget.live.status.ruleCatchingUp) {
      return Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Balanced('${line.headline}.', style: Type.title),
            const SizedBox(height: 10),
            const Text(
              'The rule shows here once this device has it from them.',
            ),
          ],
        ),
      );
    }
    final chosen = _chosen, effect = _effect;
    final open = chosen != null && chosen != _saved;
    final busy = _work.operations.busy(Operations.rule);
    return Padding(
      padding: const EdgeInsets.fromLTRB(24, 24, 24, 22),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            header: true,
            child: const Text('What this does here', style: Type.strong),
          ),
          const SizedBox(height: 6),
          Balanced(ruleInWords(at), style: Type.title),
          const SizedBox(height: 18),
          RulePicture(effect, widget.live, widget.now),
          if (effect != null && effect.stores.length > at.copies) ...[
            const SizedBox(height: 14),
            Text(
              'These are more places than ${copies(at.copies)}: each device '
              'fills the places it reaches, and another then adds what the '
              'rule still lacks.',
            ),
          ],
          const SizedBox(height: 14),
          if (_told case final told?) Callout(Tone.waiting, Text(told)),
          if (!open) ...[
            if (_saved == null &&
                _Now.of(widget.live, widget.now, _work, _choose) == null)
              Said(_Now.tone(widget.live.status), '${line.headline}.'),
            const Text(
              'It is the rule now. Choose something else to see what that '
              'would do.',
            ),
            if (_none != null)
              const Text('FriDrive did not say where the copies go.'),
          ] else if (effect != null)
            for (final (tone, words) in _does(effect, chosen))
              tone == Tone.quiet
                  ? Padding(
                      padding: const EdgeInsets.only(bottom: 8),
                      child: Text(words),
                    )
                  : Callout(tone, Text(words))
          else if (_none case final none?)
            Callout(Tone.waiting, Text(none))
          else
            const Text('Looking at what this does…'),
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              WordButton(
                busy ? 'Saving…' : 'Save',
                label: 'Save the rule',
                main: true,
                early: _settling?.isActive ?? false,
                onPress: open && effect != null && !busy ? _save : null,
              ),
              if (_rule != null)
                WordButton(
                  'Leave it as it is',
                  onPress: open && !busy ? _leave : null,
                ),
            ],
          ),
        ],
      ),
    );
  }
}

/// What keeps the Rule there is from being met, and what would meet it.
class _Now extends StatelessWidget {
  const _Now(this.live, this.now, this.work, this.onChoose);

  final Live live;
  final DateTime now;
  final Work work;
  final void Function(Rule) onChoose;

  /// None where nothing does, as far as it is known.
  static _Now? of(
    Live live,
    DateTime now,
    Work work,
    void Function(Rule) onChoose,
  ) =>
      !live.status.ruleCatchingUp &&
          (live.status.unmeetable != null || live.status.filesShort > 0)
      ? _Now(live, now, work, onChoose)
      : null;

  static Tone tone(Status status) => status.unmeetable != null
      ? Tone.trouble
      : status.filesShort > 0
      ? Tone.waiting
      : (status.unreached?.newest ?? 0) > 0
      ? Tone.trouble
      : status.rule == null ||
            status.files == 0 ||
            status.copiesUnsure ||
            status.unreached != null
      ? Tone.quiet
      : Tone.good;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final status = live.status;
    final lacks = status.unmeetable;
    final short = status.filesShort;
    return FieldBox(
      ground: lacks == null ? palette.fieldMist : palette.fieldInk,
      ink: lacks == null ? palette.onFieldMist : palette.onFieldInk,
      loud: lacks != null,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Marked(
            tone(status),
            style: Type.title,
            child: Semantics(
              header: true,
              child: Text(
                '${StatusLine.of(live, now).headline}.',
                style: Type.title,
              ),
            ),
          ),
          const SizedBox(height: 12),
          if (lacks != null) ...[
            const Text('Your places cannot hold what this asks for. It takes:'),
            for (final need in lacks.needs)
              Padding(
                padding: const EdgeInsets.only(top: 10),
                child: Wrap(
                  crossAxisAlignment: WrapCrossAlignment.center,
                  spacing: 10,
                  runSpacing: 6,
                  children: [
                    Text(needed(need), style: Type.strong),
                    for (final next in need.ways)
                      if (_step(next) case (final text, final go)?)
                        WordButton(text, onPress: go),
                  ],
                ),
              ),
            const SizedBox(height: 14),
          ],
          if (short > 0)
            Text(
              '${counted(short, 'file')} ${short == 1 ? 'lacks' : 'lack'} '
              'copies. '
              '${lacks == null ? 'FriDrive makes them by itself. This week shows '
                        'which wait.' : 'FriDrive makes what your places can '
                        'hold by itself.'}',
            ),
          if (lacks == null || lacks.meetable != null) ...[
            const SizedBox(height: 14),
            Align(
              alignment: Alignment.centerLeft,
              child: switch (lacks?.meetable) {
                final most? => WordButton(
                  'Choose what your places can hold',
                  onPress: () => onChoose(most),
                ),
                null => WordButton(
                  'Show the files',
                  onPress: () => work.go(Section.week),
                ),
              },
            ),
          ],
        ],
      ),
    );
  }

  /// What adds a place by [next], and how this app does it.
  (String, VoidCallback)? _step(Next next) => switch (next) {
    Next.addStore => (
      'Add a disk…',
      () => work.openPanel((live) => DiskPanel(work, live)),
    ),
    Next.addProtonStore => (
      'Add Proton Drive…',
      () => work.openPanel((_) => ProtonPanel(work, adds: true)),
    ),
    Next.invite => ('Let a device in', () => work.go(Section.places)),
    _ => null,
  };
}

/// One of the things to ask for: a Rule under its name, or one's own.
class _Choice extends StatelessWidget {
  const _Choice(
    this.name,
    this.why, {
    required this.now,
    required this.picked,
    required this.onPick,
  });

  final String name;
  final String why;

  /// Whether it is the Rule there is.
  final bool now;
  final bool picked;
  final VoidCallback onPick;

  static const _round = 18.0;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final still = MediaQuery.disableAnimationsOf(context);
    final color = picked ? Palette.onFieldBlue : palette.text;
    final quiet = picked ? Palette.onFieldBlue : palette.muted;
    return Pressable(
      label: '$name${now ? ', the rule now' : ''}. $why',
      selected: picked,
      radius: _round,
      fill: picked ? Palette.fieldBlue : null,
      hover: picked ? Palette.fieldBlue : null,
      onPress: onPick,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Container(
              width: 18,
              height: 18,
              // In the middle of the first line, however large.
              margin: EdgeInsets.only(
                top: MediaQuery.textScalerOf(context).scale(11) - 9,
              ),
              alignment: Alignment.center,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                border: Border.all(
                  color: picked ? color : palette.edge,
                  width: 2,
                ),
              ),
              child: AnimatedScale(
                scale: picked ? 1 : 0,
                duration: still ? Duration.zero : Motion.quick,
                curve: Motion.spring,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: color,
                  ),
                  child: const SizedBox.square(dimension: 8),
                ),
              ),
            ),
            const SizedBox(width: 14),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    name,
                    style: Type.heading.copyWith(fontSize: 19, color: color),
                  ),
                  if (now)
                    Text(
                      'the rule now',
                      style: Type.small.copyWith(
                        color: quiet,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  Text(why, style: TextStyle(fontSize: 14, color: quiet)),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// A number of one's own Rule, with the ways to one less and one more.
class _Number extends StatelessWidget {
  const _Number(
    this.title,
    this.note,
    this.now, {
    required this.least,
    required this.most,
    required this.onSet,
  });

  final String title;
  final String note;
  final int now;
  final int least;
  final int most;
  final void Function(int) onSet;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Semantics(
      container: true,
      explicitChildNodes: true,
      label: '$title: $now. $note',
      child: Padding(
        // Under the words of what it belongs to.
        padding: const EdgeInsets.fromLTRB(42, 14, 10, 0),
        child: Row(
          children: [
            Expanded(
              child: ExcludeSemantics(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(title, style: Type.strong),
                    Text(
                      note,
                      style: Type.small.copyWith(color: palette.muted),
                    ),
                  ],
                ),
              ),
            ),
            const SizedBox(width: 14),
            _by(context, -1),
            ExcludeSemantics(
              child: SizedBox(
                width: MediaQuery.textScalerOf(context).scale(38),
                child: Center(
                  heightFactor: 1,
                  child: Text(
                    '$now',
                    style: Type.name.copyWith(
                      fontWeight: FontWeight.w500,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ),
              ),
            ),
            _by(context, 1),
          ],
        ),
      ),
    );
  }

  Widget _by(BuildContext context, int by) {
    final palette = Look.of(context).palette;
    final off = by < 0 ? now <= least : now >= most;
    final fill = off ? palette.well : palette.button;
    return Pressable(
      label: '$title: one ${by < 0 ? 'less' : 'more'}',
      radius: 20,
      fill: fill,
      hover: off ? fill : palette.buttonHover,
      off: off,
      onPress: off ? () {} : () => onSet(now + by),
      child: SizedBox.square(
        dimension: 40,
        child: Center(
          child: ShapeIcon(
            by < 0 ? Shapes.minus : Shapes.plus,
            color: off ? palette.muted : palette.onButton,
          ),
        ),
      ),
    );
  }
}
