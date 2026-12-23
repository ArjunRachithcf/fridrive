/// What the Agent says, in the words the app shows.
library;

import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/tokens.dart';

/// [trouble] needs the person; [waiting] is neither good nor bad, or not
/// known yet.
enum Tone { good, waiting, trouble }

class StatusLine {
  const StatusLine(this.tone, this.short, this.headline, this.details);

  /// [state] in words.
  factory StatusLine.of(AgentState state) => switch (state) {
    Connecting() => const StatusLine(
      Tone.waiting,
      'Connecting',
      'Connecting to the Agent',
      [],
    ),
    Down(:final why) => _down(why),
    Live(:final status) => _live(status),
  };

  final Tone tone;

  /// For the navigation, which has room for a few words.
  final String short;
  final String headline;
  final List<String> details;
}

StatusLine _down(AgentFailure why) => switch (why) {
  NotRunning() => const StatusLine(
    Tone.trouble,
    'Agent not running',
    'The Agent is not running',
    [
      'Until it runs, FriDrive keeps no new Versions or Copies on this Device.',
      'To run it now and at every login, type “fri service install” in a '
          'terminal. This window connects by itself.',
    ],
  ),
  WrongProtocol(update: Update.agent) => const StatusLine(
    Tone.trouble,
    'Agent needs an update',
    'The Agent is older than this app',
    ['They cannot talk to each other. Update the Agent on this Device.'],
  ),
  WrongProtocol(update: Update.client) => const StatusLine(
    Tone.trouble,
    'App needs an update',
    'This app is older than the Agent',
    [
      'They cannot talk to each other. Update this app; the Agent goes on '
          'working meanwhile.',
    ],
  ),
  WrongProtocol() => const StatusLine(
    Tone.trouble,
    'Update needed',
    'This app and the Agent do not fit',
    ['They cannot talk to each other. Update both.'],
  ),
  NoAnswer() => const StatusLine(
    Tone.trouble,
    'Agent not answering',
    'The Agent does not answer',
    ['It may be busy with something long, or stuck. This app keeps asking.'],
  ),
  BadSocket() || Disconnected() || TooLong() || Refused() => StatusLine(
    Tone.trouble,
    'Agent not reached',
    'This app cannot talk to the Agent',
    ['What went wrong: $why.'],
  ),
};

StatusLine _live(Status status) {
  // A Store with an Alert of its own is said once.
  final alerted = {for (final alert in status.alerts) alert.store};
  final wrong = [
    ?status.stopped,
    for (final alert in status.alerts) '${alert.what}: ${alert.why}',
    ...status.problems,
    for (final store in status.stores)
      if (store.failing case final why? when !alerted.contains(store.id))
        '${store.place ?? 'A Store'} cannot be used now: $why',
  ];
  final count = wrong.length == 1 ? '1 problem' : '${wrong.length} problems';
  const shown = 4;
  final details = [
    ...wrong.take(shown),
    if (wrong.length > shown)
      'And ${wrong.length - shown} more; “fri status” in a terminal says all.',
  ];
  return switch (status.health) {
    Health.noLibrary => const StatusLine(
      Tone.waiting,
      'No Library yet',
      'This Device has no Library yet',
      [
        'To make one, type “fri init” in a terminal; to join the Library of '
            'another Device, “fri join”.',
      ],
    ),
    Health.stopped => StatusLine(
      Tone.trouble,
      'Stopped',
      'FriDrive has stopped on this Device',
      details,
    ),
    // Never shown as well: this app does not know what it says.
    Health.other => StatusLine(
      Tone.trouble,
      'Update the app',
      'The Agent says something this app does not know',
      ['Update this app to see it.', ...details],
    ),
    Health.ok || Health.incomplete when wrong.isNotEmpty => StatusLine(
      Tone.trouble,
      count,
      count,
      details,
    ),
    Health.incomplete => const StatusLine(
      Tone.trouble,
      '1 problem',
      'Something is wrong',
      ['Type “fri status” in a terminal to see what.'],
    ),
    Health.ok => StatusLine(Tone.good, 'No problems', 'No problems', [
      'The Agent is running and reports nothing wrong.',
      if (status.filesShort case final short when short > 0)
        short == 1
            ? '1 File is still short of the Rule.'
            : '$short Files are still short of the Rule.',
    ]),
  };
}

/// The dot that stands for a [Tone], pulsing when in trouble.
class StatusDot extends StatefulWidget {
  const StatusDot(this.tone, {super.key});
  final Tone tone;

  @override
  State<StatusDot> createState() => _StatusDotState();
}

class _StatusDotState extends State<StatusDot>
    with SingleTickerProviderStateMixin {
  late final _pulse = AnimationController(vsync: this, duration: Motion.pulse);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _set();
  }

  @override
  void didUpdateWidget(StatusDot old) {
    super.didUpdateWidget(old);
    _set();
  }

  void _set() {
    final pulses =
        widget.tone == Tone.trouble && !MediaQuery.disableAnimationsOf(context);
    if (pulses == _pulse.isAnimating) return;
    pulses ? _pulse.repeat() : _pulse.reset();
  }

  @override
  void dispose() {
    _pulse.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return RepaintBoundary(
      child: CustomPaint(
        size: const Size.square(7),
        painter: _DotPainter(_pulse, switch (widget.tone) {
          Tone.good => palette.green,
          Tone.waiting => palette.fg3,
          Tone.trouble => palette.red,
        }),
      ),
    );
  }
}

class _DotPainter extends CustomPainter {
  _DotPainter(this.pulse, this.color) : super(repaint: pulse);
  final Animation<double> pulse;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) => canvas.drawCircle(
    size.center(Offset.zero),
    size.width / 2,
    Paint()
      ..color = color.withValues(alpha: color.a * Motion.pulsing(pulse.value)),
  );

  @override
  bool shouldRepaint(_DotPainter old) => color != old.color;
}
