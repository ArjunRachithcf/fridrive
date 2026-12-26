/// What is asked over the window before something is done.
library;

import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/field.dart';
import '../look/pressable.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'status_line.dart';
import 'work.dart';

/// Makes a panel for how the Library is now.
typedef Panel = Widget Function(Live live);

/// [child] over a window that takes no press meanwhile. Escape puts it away.
class PanelOver extends StatefulWidget {
  const PanelOver({
    super.key,
    this.width = 520,
    this.light = false,
    required this.onClose,
    required this.child,
  });

  final double width;

  /// Whether nothing is lost with it, so that a press beside it puts it away
  /// too.
  final bool light;
  final VoidCallback onClose;
  final Widget child;

  @override
  State<PanelOver> createState() => _PanelOverState();
}

class _PanelOverState extends State<PanelOver> {
  final _scope = FocusScopeNode();

  @override
  void initState() {
    super.initState();
    // `autofocus` leaves the keyboard where it was, behind the panel.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && !_scope.hasFocus) _scope.requestFocus();
    });
  }

  @override
  void dispose() {
    _scope.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Semantics(
      scopesRoute: true,
      explicitChildNodes: true,
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.escape): widget.onClose,
        },
        child: FocusScope(
          node: _scope,
          // Unless [light], a press beside it does nothing: it may be the
          // second of a double click on what opened it.
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            excludeFromSemantics: true,
            onTap: widget.light ? widget.onClose : () {},
            child: ColoredBox(
              color: palette.scrim,
              child: LayoutBuilder(
                builder: (context, room) => Padding(
                  padding: EdgeInsets.fromLTRB(
                    16,
                    min(room.maxHeight * 0.09, 80),
                    16,
                    16,
                  ),
                  child: Align(
                    alignment: Alignment.topCenter,
                    child: ConstrainedBox(
                      constraints: BoxConstraints(
                        maxWidth: MediaQuery.textScalerOf(context)
                            .scale(widget.width),
                      ),
                      child: SlideIn(
                        child: GestureDetector(
                          excludeFromSemantics: true,
                          onTap: () {},
                          child: widget.child,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The box of what is asked, which scrolls where it does not fit.
class Dialog extends StatelessWidget {
  const Dialog({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => Surface(
    solid: true,
    child: SingleChildScrollView(
      padding: const EdgeInsets.all(22),
      child: child,
    ),
  );
}

/// [child] as it slides in from a little above, once.
class SlideIn extends StatelessWidget {
  const SlideIn({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => MediaQuery.disableAnimationsOf(context)
      ? child
      : TweenAnimationBuilder(
          tween: Tween(begin: 0.0, end: 1.0),
          duration: Motion.move,
          curve: Motion.spring,
          builder: (context, t, child) => Opacity(
            opacity: t.clamp(0, 1),
            child: Transform.translate(
              offset: Offset(0, -14 * (1 - t)),
              child: Transform.scale(scale: 0.98 + 0.02 * t, child: child),
            ),
          ),
          child: child,
        );
}

/// Something that a step costs.
typedef Say = (Tone, String);

/// A step that nothing undoes: what it does, and what the Agent says it
/// costs.
class Lasting {
  const Lasting({
    required this.title,
    required this.lead,
    required this.step,
    required this.id,
    required this.still,
    required this.costs,
    required this.toDoIt,
    required this.action,
    required this.gone,
    required this.take,
  });

  final String title;
  final String lead;

  /// What to ask the cost of.
  final CostOf step;
  final String id;

  /// Whether it can still be done.
  final bool Function(Live live) still;
  final List<Say> Function(Cost cost) costs;

  /// As `remove it`.
  final String toDoIt;
  final String action;

  /// Said when it can be done no more.
  final String gone;

  /// Does it, at the cost shown.
  final void Function(Cost cost) take;
}

/// Asks for a typed “yes” to [step], once its cost is shown. A cost that
/// changes meanwhile is shown anew, and asked about anew. What is typed before
/// it could be read is not taken.
class LastingPanel extends StatefulWidget {
  const LastingPanel(
    this.step,
    this.work,
    this.live, {
    super.key,
    this.changed = false,
  });

  /// Makes the step for how the Library is now. What it says besides its
  /// cost, as the name of what it is of, can change too.
  final Lasting Function(Live live) step;
  final Work work;
  final Live live;

  /// Whether it was refused just now, as its cost changed.
  final bool changed;

  @override
  State<LastingPanel> createState() => _LastingPanelState();
}

class _LastingPanelState extends State<LastingPanel> {
  final _text = TextEditingController();
  final _focus = FocusNode();
  Cost? _cost;
  var _failed = false;
  late var _step = widget.step(widget.live);
  late var _gone = !_step.still(widget.live);
  late var _changed = widget.changed;

  /// Counts what was asked, as only the last answer is of use.
  var _asks = 0;

  /// Runs while what is shown is too new to be agreed to.
  Timer? _settling;
  bool get _tooSoon => _cost == null || (_settling?.isActive ?? false);

  /// Runs until figures that moved while it is asked are said, and not each
  /// time they move.
  Timer? _telling;

  /// Whether something was typed in that time.
  var _early = false;

  @override
  void initState() {
    super.initState();
    _text.addListener(_typed);
    _count();
  }

  void _typed() {
    if (_text.text.isEmpty) return;
    if (!_tooSoon) return setState(() => _early = false);
    _text.clear();
    if (_early) return;
    setState(() => _early = true);
    _say(_earlyWords);
  }

  static const _earlyWords =
      'Nothing was taken. Read what it costs first, then type yes.';

  /// Has what is shown read anew, as it is another now.
  void _anew() {
    _text.clear();
    _early = false;
    _settling?.cancel();
    _settling = Timer(settling, () => setState(() {}));
    _say([if (_changed) _changedWords, ..._words(_step)].join(' '));
  }

  /// What is said of [step], as far as it is known.
  List<String> _words(Lasting step) => [
    step.title,
    if (_cost case final cost?)
      for (final (_, words) in step.costs(cost)) words,
  ];

  @override
  void didUpdateWidget(LastingPanel old) {
    super.didUpdateWidget(old);
    final step = widget.step(widget.live);
    if (!step.still(widget.live)) {
      _gone = true;
    } else {
      final before = _step;
      _step = step;
      if (!listEquals(_words(step), _words(before))) {
        _changed = true;
        _anew();
      }
    }
    // What nothing tells of itself is read again whenever `status` was.
    if (widget.live.read != old.live.read) _count();
  }

  @override
  void dispose() {
    _settling?.cancel();
    _telling?.cancel();
    _text.dispose();
    _focus.dispose();
    super.dispose();
  }

  Future<void> _count() async {
    final ask = ++_asks;
    Cost? cost;
    var gone = false;
    try {
      cost = await widget.work.calls.cost(_step.step, _step.id);
    } on Refused catch (why) {
      gone = switch (why.error.reason) {
        Reason.noSuchDevice ||
        Reason.noSuchJoinRequest ||
        Reason.noSuchStore => true,
        _ => false,
      };
    } on AgentFailure {
      // Said below.
    }
    if (!mounted || ask != _asks) return;
    setState(() {
      if (gone) _gone = true;
      _failed = cost == null && !gone;
      final before = _cost;
      _cost = cost;
      if (cost?.seen == before?.seen) return;
      if (cost != null && before != null) {
        if (!cost.asksAnew(before)) return _tell(before);
        // A “yes” was to another cost.
        _changed = true;
      }
      _anew();
    });
  }

  /// Has a screen reader hear in a while what is another than [before], as a
  /// person sees it move.
  void _tell(Cost before) {
    if (_telling?.isActive ?? false) return;
    final heard = {for (final (_, words) in _step.costs(before)) words};
    _telling = Timer(const Duration(seconds: 3), () {
      final now = _words(_step)
          .skip(1)
          .where((words) => !heard.contains(words));
      if (now.isNotEmpty) _say('By now: ${now.join(' ')}');
    });
  }

  static const _changedWords =
      'This changed just now, and nothing was done. Look at it again.';

  void _say(String words) => SemanticsService.sendAnnouncement(
    View.of(context),
    words,
    TextDirection.ltr,
  );

  /// Whether the Agent is there to do it.
  bool get _answers => widget.work.agent.value is Live;

  bool get _ready =>
      !_gone &&
      !_tooSoon &&
      _answers &&
      _text.text.trim().toLowerCase() == 'yes';

  void _take() {
    if (!_ready) return;
    final cost = _cost!;
    widget.work.closePanel();
    _step.take(cost);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final step = _step;
    final cost = _cost;
    final quiet = TextStyle(color: palette.muted);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(header: true, child: Text(step.title, style: Type.title)),
        const SizedBox(height: 8),
        if (_gone)
          Text(step.gone, style: quiet)
        else ...[
          Text(step.lead, style: quiet),
          const SizedBox(height: 14),
          if (_changed) ...[
            Text(
              _changedWords,
              style: Type.strong.copyWith(color: palette.warn),
            ),
            const SizedBox(height: 10),
          ],
          if (cost != null)
            for (final (tone, words) in step.costs(cost)) Said(tone, words)
          else
            Text(
              _failed
                  ? 'FriDrive did not say what it costs, so it cannot be done '
                        'now.'
                  : 'Counting what it costs…',
              style: quiet,
            ),
          const SizedBox(height: 4),
          Text(
            'This cannot be undone. It is counted from what this device knows '
            'now: what another device changed since they last synced is not '
            'in it.',
            style: Type.small.copyWith(color: palette.muted),
          ),
          const SizedBox(height: 16),
          Text('To ${step.toDoIt}, type yes', style: Type.strong),
          const SizedBox(height: 6),
          FieldBox(
            label: 'To ${step.toDoIt}, type yes',
            text: _text,
            focus: _focus,
            onDone: _take,
          ),
          if (!_answers) ...[
            const SizedBox(height: 6),
            const Text(
              'FriDrive does not answer just now. Nothing was done.',
              style: Type.strong,
            ),
          ],
          if (_early) ...[
            const SizedBox(height: 6),
            Text(_earlyWords, style: Type.strong.copyWith(color: palette.warn)),
          ],
        ],
        const SizedBox(height: 18),
        ListenableBuilder(
          listenable: _text,
          builder: (context, _) => PanelButtons([
            WordButton(
              _gone ? 'Close' : 'Cancel',
              onPress: widget.work.closePanel,
            ),
            if (_failed && cost == null)
              WordButton('Try again', onPress: _count),
            if (!_gone)
              WordButton(
                step.action,
                main: true,
                grave: true,
                onPress: _ready ? _take : null,
              ),
          ]),
        ),
      ],
    );
  }
}

/// What something does, or costs.
class Said extends StatelessWidget {
  const Said(this.tone, this.words, {super.key});
  final Tone tone;
  final String words;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 8),
    child: Marked(
      tone,
      child: Text(
        words,
        style: tone == Tone.trouble
            ? Type.strong.copyWith(color: Look.of(context).palette.bad)
            : null,
      ),
    ),
  );
}

/// The buttons at the end of a panel.
class PanelButtons extends StatelessWidget {
  const PanelButtons(this.buttons, {super.key});
  final List<Widget> buttons;

  @override
  Widget build(BuildContext context) => Wrap(
    alignment: WrapAlignment.end,
    spacing: 8,
    runSpacing: 8,
    children: buttons,
  );
}

/// A [Field] in a box.
class FieldBox extends StatelessWidget {
  const FieldBox({
    super.key,
    required this.label,
    required this.text,
    required this.focus,
    this.onDone,
  });

  final String label;
  final TextEditingController text;
  final FocusNode focus;
  final VoidCallback? onDone;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return ListenableBuilder(
      listenable: focus,
      builder: (context, child) => CustomPaint(
        foregroundPainter: focus.hasFocus ? FocusRing(palette.accent) : null,
        child: child,
      ),
      child: Container(
        constraints: const BoxConstraints(minHeight: 40),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        decoration: BoxDecoration(
          color: palette.surface,
          borderRadius: BorderRadius.circular(Corner.control),
          border: Border.all(color: palette.edge),
        ),
        child: Field(
          label: label,
          text: text,
          focus: focus,
          first: true,
          onDone: onDone,
        ),
      ),
    );
  }
}

/// Asks for another name for the Device [id].
class RenamePanel extends StatefulWidget {
  const RenamePanel(this.id, this.name, this.work, this.live, {super.key});
  final String id;

  /// What it is called now.
  final String name;
  final Work work;
  final Live live;

  @override
  State<RenamePanel> createState() => _RenamePanelState();
}

class _RenamePanelState extends State<RenamePanel> {
  late final _text = TextEditingController(
    text: widget.name,
  )..selection = TextSelection(baseOffset: 0, extentOffset: widget.name.length);
  final _focus = FocusNode();

  /// Whether it was removed elsewhere meanwhile.
  var _gone = false;

  @override
  void didUpdateWidget(RenamePanel old) {
    super.didUpdateWidget(old);
    bool has(Live live) => live.devices.any((d) => d.key == widget.id);
    if (has(old.live) && !has(widget.live)) _gone = true;
  }

  @override
  void dispose() {
    _text.dispose();
    _focus.dispose();
    super.dispose();
  }

  String get _name => _text.text.trim();
  bool get _ready =>
      !_gone &&
      _name.isNotEmpty &&
      _name.runes.length <= 64 &&
      _name != widget.name;

  void _take() {
    if (!_ready) return;
    final name = _name;
    widget.work.closePanel();
    widget.work.operations.renameDevice(widget.id, widget.name, name);
  }

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Semantics(
        header: true,
        child: Text('Rename ${widget.name}', style: Type.title),
      ),
      const SizedBox(height: 8),
      Text(
        _gone
            ? '${capital(widget.name)} is not in your library any more.'
            : 'Your other devices show the new name once they synced. It has '
                  '64 letters at most.',
        style: TextStyle(color: Look.of(context).palette.muted),
      ),
      if (!_gone) ...[
        const SizedBox(height: 14),
        FieldBox(label: 'New name', text: _text, focus: _focus, onDone: _take),
      ],
      const SizedBox(height: 18),
      ListenableBuilder(
        listenable: _text,
        builder: (context, _) => PanelButtons([
          WordButton(
            _gone ? 'Close' : 'Cancel',
            onPress: widget.work.closePanel,
          ),
          if (!_gone)
            WordButton('Rename', main: true, onPress: _ready ? _take : null),
        ]),
      ),
    ],
  );
}
