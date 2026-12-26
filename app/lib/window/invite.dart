import 'dart:async';

import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'panel.dart';
import 'work.dart';

/// Lets a Device in: makes an invite as it opens, and shows its ticket. That is
/// a secret, kept nowhere else, and gone with this.
class InvitePanel extends StatefulWidget {
  const InvitePanel(this.work, this.live, {super.key});
  final Work work;
  final Live live;

  @override
  State<InvitePanel> createState() => _InvitePanelState();
}

class _InvitePanelState extends State<InvitePanel> {
  Work get _work => widget.work;

  /// The invite shown, or else why there is none any more; neither while one
  /// is made.
  Invite? _invite;
  String? _over;

  /// The Device that asks with the ticket.
  JoinAsking? _asks;

  /// Whether the ticket is on the clipboard, and whether it is not shown.
  var _copied = false;
  var _hidden = false;

  /// Runs while an invite is shown. By the clock, as a computer that sleeps
  /// stops a timer.
  Timer? _lapsing;

  @override
  void initState() {
    super.initState();
    _work.agent.addListener(_follow);
    _make();
  }

  @override
  void didUpdateWidget(InvitePanel old) {
    super.didUpdateWidget(old);
    _look();
  }

  @override
  void dispose() {
    _work.agent.removeListener(_follow);
    _lapsing?.cancel();
    super.dispose();
  }

  /// An Agent that restarted knows its invites no more. From here it cannot be
  /// told from one that is only not reached.
  void _follow() {
    if (_work.agent.value is! Live && _invite != null) {
      setState(
        () => _drop(
          'FriDrive stopped answering, so the ticket may hold no more.',
        ),
      );
    }
  }

  /// Sees whether a Device asks with the ticket.
  void _look() {
    final asks = widget.live.status.joinsAsked
        .where((a) => _invite != null && a.invite == _invite!.id)
        .firstOrNull;
    if (asks == null) return;
    _asks = asks;
    _drop('A device asks with this ticket now.');
  }

  void _drop(String over) {
    _lapsing?.cancel();
    _invite = null;
    _over = over;
    _say(over);
  }

  void _say(String words) => SemanticsService.sendAnnouncement(
    View.of(context),
    words,
    TextDirection.ltr,
  );

  Future<void> _make() async {
    _over = _asks = null;
    _copied = _hidden = false;
    Invite? invite;
    try {
      invite = await _work.calls.invite();
    } on AgentFailure {
      // Said below, and never with what came: it may hold a ticket.
    }
    if (!mounted) return;
    setState(() {
      if (invite == null) {
        return _drop('FriDrive made no ticket. Try again in a moment.');
      }
      _invite = invite;
      _lapsing = Timer.periodic(const Duration(seconds: 1), (_) {
        if (_work.clock().millisecondsSinceEpoch >= _invite!.untilMs) {
          setState(() => _drop('The ticket holds no more.'));
        }
      });
      _say('A ticket for another device is shown');
      _look();
    });
  }

  Future<void> _copy() async {
    final invite = _invite;
    if (invite == null) return;
    try {
      await Clipboard.setData(ClipboardData(text: invite.ticket));
    } on PlatformException {
      return _say('The ticket could not be copied');
    }
    if (!mounted || _invite != invite) return;
    setState(() => _copied = true);
    _say('The ticket is on the clipboard');
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final quiet = Type.small.copyWith(color: palette.muted);
    final invite = _invite;
    final asks = switch (_asks) {
      final asks?
          when widget.live.status
              .asking(_work.clock())
              .any((a) => a.id == asks.id) =>
        asks,
      _ => null,
    };
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(
          header: true,
          child: const Text('Let a device in', style: Type.title),
        ),
        const SizedBox(height: 8),
        if (_over case final over?)
          Text(over, style: Type.strong)
        else if (invite == null)
          Text('Making a ticket…', style: TextStyle(color: palette.muted))
        else ...[
          const Text(
            'On the new device, type “fri join” in a terminal, then this '
            'ticket. It then asks here, with a code to compare.',
          ),
          const SizedBox(height: 12),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
            decoration: BoxDecoration(
              color: palette.well,
              borderRadius: BorderRadius.circular(Corner.control),
              border: Border.all(color: palette.panelEdge),
            ),
            child: _hidden
                ? Text(
                    'The ticket is hidden, and still holds until '
                    '${clock(invite.untilMs)} or until a device joined with '
                    'it.',
                  )
                : Text(
                    invite.ticket,
                    semanticsLabel: 'The ticket: ${invite.ticket}',
                    style: const TextStyle(
                      fontFeatures: [FontFeature.tabularFigures()],
                    ),
                  ),
          ),
          const SizedBox(height: 10),
          Text(
            'It holds until ${clock(invite.untilMs)}, for one device. It is a '
            'secret until then: whoever has it can ask to join, so show it '
            'only to who sets the device up. Closing this does not end it, and '
            'it is not shown again then.',
            style: quiet,
          ),
          if (_copied)
            Text(
              'It is on the clipboard now. Other programs can read it there '
              'until something else is copied.',
              style: quiet.copyWith(
                color: palette.warn,
                fontWeight: FontWeight.w600,
              ),
            ),
          const SizedBox(height: 12),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              WordButton(
                _copied ? 'Copy again' : 'Copy the ticket',
                main: true,
                onPress: _copy,
              ),
              WordButton(
                _hidden ? 'Show it' : 'Hide it',
                onPress: () => setState(() => _hidden = !_hidden),
              ),
            ],
          ),
        ],
        const SizedBox(height: 18),
        PanelButtons([
          WordButton('Close', onPress: _work.closePanel),
          if (asks != null)
            WordButton(
              'Answer',
              label: 'Answer the device that asks to join',
              main: true,
              onPress: () {
                _work.closePanel();
                _work.showJoin(asks);
              },
            )
          else if (_over != null)
            WordButton(
              'Make another ticket',
              main: true,
              onPress: () => setState(() => unawaited(_make())),
            ),
        ]),
      ],
    );
  }
}
