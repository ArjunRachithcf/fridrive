import 'dart:async';

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/surface.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'add_place.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'operations.dart';
import 'panel.dart';
import 'review.dart' show settling;
import 'section.dart';
import 'status_line.dart';
import 'this_week.dart' show Beside, PageCard, PillBox;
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

  /// What the Agent says that does, once it did.
  RuleEffect? _effect;

  /// Why there is none.
  String? _none;

  /// The Rule saved here last, until the Agent tells it as the one set.
  Rule? _saved;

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
        _effect = null;
        _told = null;
      } else if (_chosen != null && now.rule != null) {
        _told =
            'The rule was changed elsewhere just now. ${ruleInWords(now.rule!)} '
            'What you chose here is not saved.';
        _say(_told!);
      }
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

  void _choose(Rule rule) {
    if (rule == (_chosen ?? _rule)) return;
    _settling?.cancel();
    setState(() {
      _chosen = rule == _rule ? null : rule;
      _effect = null;
      _none = null;
      _told = null;
    });
    _ask();
  }

  /// Has the Agent say what the Rule chosen does, now.
  Future<void> _ask() async {
    final ask = ++_asks;
    final chosen = _chosen;
    if (chosen == null) return;
    RuleEffect? effect;
    String? none;
    try {
      effect = await _work.calls.ruleEffect(chosen);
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
      _effect = effect;
      _none = none;
      if (before != null && effect != null && before.seen != effect.seen) {
        _settling?.cancel();
        _settling = Timer(settling, () => setState(() {}));
      }
    });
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
    return [
      if (lacks != null)
        (
          Tone.trouble,
          'Your places cannot hold this. It takes '
              '${lacks.needs.map(needed).join(', and ')}. You can save it, and '
              'add that later.',
        ),
      if (effect.filesShort > 0)
        (
          Tone.waiting,
          '${counted(effect.filesShort, 'file')} '
              '${effect.filesShort == 1 ? 'lacks' : 'lack'} '
              '${copies(effect.copiesShort)} for this. FriDrive makes them by '
              'itself${lacks == null ? '' : ', as far as there are places'}.',
        )
      else if (live.status.files > 0)
        (Tone.good, 'Every file has this already.'),
      for (final (:device, copies: count) in effect.letGo)
        (
          Tone.waiting,
          device == live.self
              ? '${copies(count)} on this device '
                    '${count == 1 ? 'is' : 'are'} let go of. FriDrive kept '
                    '${count == 1 ? 'it' : 'them'} here only as the rule asked '
                    'for more than other places hold.'
              : 'Up to ${copies(count)} on ${names.device(device)} '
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
    ];
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _work.operations,
    builder: (context, _) {
      final known = !widget.live.status.ruleCatchingUp;
      const gap = SizedBox(height: 16);
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            header: true,
            child: Text(Section.rules.label, style: Type.title),
          ),
          gap,
          _Now(widget.live, widget.now, work: _work, onChoose: _choose),
          if (known) ...[
            gap,
            LayoutBuilder(
              builder: (context, room) {
                // Beside what it is of, or else after it.
                final below = Beside.stacked(context, room);
                return FocusTraversalGroup(
                  policy: OrderedTraversalPolicy(),
                  child: Beside(
                    wide: true,
                    first: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        _after(1, _list()),
                        if (!below) ...[gap, _after(3, _outcome(context))],
                      ],
                    ),
                    second: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        _after(2, _editor(context)),
                        if (below) ...[gap, _after(3, _outcome(context))],
                      ],
                    ),
                  ),
                );
              },
            ),
          ],
        ],
      );
    },
  );

  /// [part], in this place of the order Tab goes in: to Save last.
  Widget _after(double order, Widget part) => FocusTraversalOrder(
    order: NumericFocusOrder(order),
    child: FocusTraversalGroup(child: part),
  );

  Widget _list() => PageCard(
    title: 'What to ask for',
    inset: 8,
    children: [
      Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final (rule, name, why) in _named)
            _Choice(
              rule,
              name,
              why,
              selected: rule == (_chosen ?? _rule),
              onPick: () => _choose(rule),
            ),
        ],
      ),
    ],
  );

  Widget _editor(BuildContext context) {
    final palette = Look.of(context).palette;
    final quiet = Type.small.copyWith(color: palette.muted);
    final at = _chosen ?? _rule ?? _usual;

    Widget group(
      String title,
      String note,
      List<(int, Path?, String)> tiles,
      int now,
      Rule Function(int) made,
    ) => Semantics(
      container: true,
      label: title,
      explicitChildNodes: true,
      child: Column(
        children: [
          ExcludeSemantics(child: Text(title, style: Type.strong)),
          Text(note, style: quiet, textAlign: TextAlign.center),
          const SizedBox(height: 8),
          Wrap(
            alignment: WrapAlignment.center,
            spacing: 10,
            runSpacing: 10,
            children: [
              for (final (value, shape, says) in tiles)
                _Tile(
                  value,
                  shape,
                  says,
                  label: '$title: ${shape == null ? '$value ' : ''}$says',
                  selected: value == now,
                  onPick: () => _choose(made(value)),
                ),
            ],
          ),
        ],
      ),
    );
    // Also what a terminal set beyond them.
    List<int> upTo(int from, int most, int now) => [
      for (var n = from; n <= most; n++) n,
      if (now > most) now,
    ];
    final arrow = Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: ShapeIcon(Shapes.down, size: 20, color: palette.muted),
    );
    return Surface(
      radius: Corner.panel,
      padding: const EdgeInsets.fromLTRB(22, 22, 22, 24),
      child: Column(
        children: [
          PillBox(
            color: palette.well,
            height: 34,
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                ShapeIcon(Shapes.folder, size: 15, color: palette.accent),
                const SizedBox(width: 7),
                const Flexible(child: Text('Every file', style: Type.strong)),
              ],
            ),
          ),
          arrow,
          group(
            'How many copies',
            'The files on your disk do not count, only FriDrive’s own '
                'copies.',
            [
              for (final n in upTo(1, 5, at.copies))
                (n, null, n == 1 ? 'copy' : 'copies'),
            ],
            at.copies,
            (n) => Rule(n, at.media, at.offsite),
          ),
          arrow,
          group(
            'On different kinds of storage',
            'A device’s disk, an external disk and the cloud break in '
                'different ways.',
            [
              for (final n in upTo(1, 3, at.media))
                (n, n == 1 ? Shapes.disk : null, n == 1 ? 'any kind' : 'kinds'),
            ],
            at.media,
            (n) => Rule(at.copies, n, at.offsite),
          ),
          arrow,
          group(
            'In another location',
            'Such as Proton Drive. It is there after a fire or theft at '
                'home.',
            [
              for (final n in upTo(0, 2, at.offsite))
                (
                  n,
                  n == 0 ? Shapes.cross : null,
                  n == 0
                      ? 'not asked'
                      : n == 1
                      ? 'copy'
                      : 'copies',
                ),
            ],
            at.offsite,
            (n) => Rule(at.copies, at.media, n),
          ),
        ],
      ),
    );
  }

  /// What the Rule chosen does, and the way to save it.
  Widget _outcome(BuildContext context) {
    final palette = Look.of(context).palette;
    final chosen = _chosen, effect = _effect;
    final busy = _work.operations.busy(Operations.rule);
    final can = chosen != null && effect != null && !busy && chosen != _saved;
    return PageCard(
      title: 'What this does here',
      children: [
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (_told case final told?) ...[
              Text(told, style: Type.strong.copyWith(color: palette.warn)),
              const SizedBox(height: 8),
            ],
            if (chosen == null || chosen == _saved)
              const Said(
                Tone.quiet,
                'It is the rule now. Choose something else to see what that '
                'would do.',
              )
            else if (effect != null)
              for (final (tone, words) in _does(effect, chosen))
                Said(tone, words)
            else
              Said(
                _none == null ? Tone.quiet : Tone.waiting,
                _none ?? 'Looking at what this does…',
              ),
          ],
        ),
        PanelButtons([
          if (chosen != null && _rule != null)
            WordButton(
              'Leave it as it is',
              onPress: busy ? null : () => _choose(_rule!),
            ),
          WordButton(
            busy ? 'Saving…' : 'Save',
            label: 'Save the rule',
            main: true,
            early: _settling?.isActive ?? false,
            onPress: can ? _save : null,
          ),
        ]),
      ],
    );
  }
}

/// The Rule, whether it is met, and what would meet it.
class _Now extends StatelessWidget {
  const _Now(this.live, this.now, {required this.work, required this.onChoose});

  final Live live;
  final DateTime now;
  final Work work;
  final void Function(Rule) onChoose;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final quiet = TextStyle(color: palette.muted);
    final status = live.status;
    final line = StatusLine.of(live, now);
    final lacks = status.ruleCatchingUp ? null : status.unmeetable;
    final short = status.ruleCatchingUp ? 0 : status.filesShort;
    WordButton pill(String text, VoidCallback onPress) =>
        WordButton(text, onPress: onPress);
    return Surface(
      padding: const EdgeInsets.fromLTRB(24, 22, 24, 22),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (status.rule case final rule? when !status.ruleCatchingUp) ...[
            Text(ruleInWords(rule), style: Type.title),
            const SizedBox(height: 10),
          ],
          Said(
            lacks != null
                ? Tone.trouble
                : short > 0
                ? Tone.waiting
                : status.rule == null || status.files == 0
                ? Tone.quiet
                : Tone.good,
            '${line.headline}.',
          ),
          if (status.ruleCatchingUp)
            Text(
              'The rule shows here once this device has it from them.',
              style: quiet,
            ),
          if (lacks != null) ...[
            Said(
              Tone.trouble,
              'Your places cannot hold what this asks for. It takes:',
            ),
            for (final need in lacks.needs)
              Padding(
                padding: const EdgeInsets.fromLTRB(26, 0, 0, 10),
                child: Wrap(
                  crossAxisAlignment: WrapCrossAlignment.center,
                  spacing: 8,
                  runSpacing: 6,
                  children: [
                    Text(needed(need)),
                    for (final next in need.ways)
                      if (_step(next) case (final text, final go)?)
                        pill(text, go),
                  ],
                ),
              ),
          ],
          if (short > 0)
            Said(
              Tone.quiet,
              '${counted(short, 'file')} ${short == 1 ? 'lacks' : 'lack'} '
              'copies. '
              '${lacks == null ? 'FriDrive makes them by itself. This week shows '
                        'which wait.' : 'FriDrive makes what your places can '
                        'hold by itself.'}',
            ),
          if (short > 0 || lacks?.meetable != null) ...[
            const SizedBox(height: 4),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                if (short > 0 && lacks == null)
                  pill('Show the files', () => work.go(Section.week)),
                if (lacks?.meetable case final most?)
                  pill(
                    'Choose what your places can hold',
                    () => onChoose(most),
                  ),
              ],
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

/// A Rule under its name.
class _Choice extends StatelessWidget {
  const _Choice(
    this.rule,
    this.name,
    this.why, {
    required this.selected,
    required this.onPick,
  });

  final Rule rule;
  final String name;
  final String why;
  final bool selected;
  final VoidCallback onPick;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final color = selected ? palette.onAccent : palette.text;
    return Pressable(
      label: '$name. $why',
      selected: selected,
      radius: 14,
      onPress: onPick,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        decoration: BoxDecoration(
          color: selected ? palette.accent : null,
          borderRadius: BorderRadius.circular(14),
        ),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(name, style: Type.heading.copyWith(color: color)),
                  Text(
                    why,
                    style: Type.small.copyWith(
                      color: selected ? color : palette.muted,
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(width: 10),
            for (var n = 0; n < 3; n++)
              Container(
                width: 7,
                height: 7,
                margin: const EdgeInsets.only(left: 3),
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: n < rule.copies
                      ? color
                      : color.withValues(alpha: 0.25),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

/// One of a few choices, of which one is on.
class _Tile extends StatelessWidget {
  const _Tile(
    this.value,
    this.shape,
    this.says, {
    required this.label,
    required this.selected,
    required this.onPick,
  });

  final int value;

  /// Shown for [value], where a number would say less.
  final Path? shape;
  final String says;
  final String label;
  final bool selected;
  final VoidCallback onPick;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final color = selected ? palette.onAccent : palette.muted;
    final still = MediaQuery.disableAnimationsOf(context);
    return Pressable(
      label: label,
      selected: selected,
      radius: 16,
      onPress: onPick,
      child: AnimatedContainer(
        duration: still ? Duration.zero : Motion.quick,
        constraints: const BoxConstraints(minWidth: 74, minHeight: 64),
        padding: const EdgeInsets.all(6),
        decoration: BoxDecoration(
          color: selected ? palette.accent : palette.well,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(
            color: selected ? palette.accent : palette.panelEdge,
          ),
        ),
        child: DefaultTextStyle.merge(
          style: TextStyle(color: color),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              SizedBox(
                height: MediaQuery.textScalerOf(context).scale(28),
                child: Center(
                  widthFactor: 1,
                  child: switch (shape) {
                    final shape? => ShapeIcon(shape, size: 22, color: color),
                    null => Text(
                      '$value',
                      style: Type.heading.copyWith(color: color),
                    ),
                  },
                ),
              ),
              Text(says, style: Type.tiny.copyWith(color: color)),
            ],
          ),
        ),
      ),
    );
  }
}
