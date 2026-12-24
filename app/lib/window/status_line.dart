/// What the Agent says, in the words the app shows.
library;

import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/tokens.dart';
import 'notice.dart';

class StatusLine {
  const StatusLine(
    this.tone,
    this.short,
    this.headline, [
    this.details = const [],
    this.notices = const [],
  ]);

  /// [state] in words, as of [now].
  factory StatusLine.of(AgentState state, DateTime now) => switch (state) {
    Connecting() => const StatusLine(
      Tone.quiet,
      'Connecting',
      'Looking at how your files are',
    ),
    Down(:final why, :final since) => _down(
      why,
      since == null ? Duration.zero : now.difference(since),
    ),
    Live() => _live(state, now),
  };

  final Tone tone;

  /// For the navigation, which has room for a few words.
  final String short;
  final String headline;
  final List<String> details;

  /// What there is to know or do, what matters most first.
  final List<Notice> notices;
}

/// How long without an answer is no longer just busy.
const _tooLong = Duration(minutes: 10);

StatusLine _down(AgentFailure why, Duration silent) => switch (why) {
  NotRunning() => const StatusLine(
    Tone.trouble,
    'FriDrive is not running',
    'FriDrive is not running on this device',
    [
      'Until it runs, it keeps no new versions or copies of your files here.',
      'To run it now and at every login, type “fri service install” in a '
          'terminal. This window then connects by itself.',
      'If it should be running, type “fri status” in a terminal to see why it '
          'is not.',
    ],
  ),
  WrongProtocol(update: Update.agent) => const StatusLine(
    Tone.trouble,
    'FriDrive needs an update',
    'This app is newer than FriDrive on this device',
    ['They cannot talk to each other. Update FriDrive here.'],
  ),
  WrongProtocol(update: Update.client) => const StatusLine(
    Tone.trouble,
    'App needs an update',
    'This app is older than FriDrive on this device',
    [
      'They cannot talk to each other. Update this app; FriDrive goes on '
          'keeping your files meanwhile.',
    ],
  ),
  WrongProtocol() => const StatusLine(
    Tone.trouble,
    'Update needed',
    'This app and FriDrive on this device do not fit',
    ['They cannot talk to each other. Update both.'],
  ),
  NoAnswer() => StatusLine(
    silent < _tooLong ? Tone.waiting : Tone.trouble,
    'No answer from FriDrive',
    'FriDrive does not answer now',
    const [
      'It may be busy with something long, such as reading a large library. '
          'This window goes on by itself once it answers.',
      'Only if this lasts for hours, restart this device.',
    ],
  ),
  BadSocket() || Disconnected() || TooLong() || Refused() => StatusLine(
    Tone.trouble,
    'FriDrive not reached',
    'This app cannot talk to FriDrive on this device',
    ['It tries again by itself. What went wrong: $why.'],
  ),
};

StatusLine _live(Live live, DateTime now) {
  final status = live.status;
  switch (status.health) {
    case Health.noLibrary:
      return const StatusLine(
        Tone.quiet,
        'No library yet',
        'This device has no library yet',
        [
          'To make one, type “fri init” in a terminal. To join the library of '
              'another device, type “fri invite” there, and “fri join” with '
              'the ticket it shows here.',
        ],
      );
    case Health.stopped:
      return _stopped(status);
    case Health.other:
      return StatusLine(
        Tone.trouble,
        'Update the app',
        'FriDrive says something this app does not know',
        const ['Update this app to see it.'],
        notices(live, now),
      );
    case Health.ok || Health.incomplete:
  }
  final all = notices(live, now);
  int count(Tone tone) => all.where((n) => n.tone == tone).length;
  final troubles = count(Tone.trouble);
  final waiting = count(Tone.waiting);
  final (short, tone) = switch (status) {
    _ when troubles > 0 => (counted(troubles, 'problem'), Tone.trouble),
    Status(joinsAsked: [_, ...]) => ('A device wants to join', Tone.asks),
    Status(copiesUnsure: true) => ('Recovery to confirm', Tone.waiting),
    // Said wrong without what.
    Status(health: Health.incomplete) when waiting == 0 => (
      '1 problem',
      Tone.trouble,
    ),
    Status(filesShort: > 0) => (
      '${counted(status.filesShort, 'file')} waiting',
      Tone.waiting,
    ),
    _ when waiting > 0 => (
      '${counted(waiting, 'thing')} waiting',
      Tone.waiting,
    ),
    Status(takeover: _?) => ('Recovery to confirm', Tone.asks),
    Status(questions: > 0) => (
      counted(status.questions, 'question'),
      Tone.asks,
    ),
    _ => ('No problems', Tone.good),
  };
  return StatusLine(tone, short, _headline(status), _copies(status), all);
}

StatusLine _stopped(Status status) {
  final (kind, next) = status.stop ?? (StopKind.other, Next.other);
  return StatusLine(
    Tone.trouble,
    'Stopped',
    'FriDrive has stopped on this device',
    [
      switch (kind) {
        StopKind.rolledBack =>
          'Its record of your files went back in time, as after restoring a '
              'backup. It stopped so that nothing gets mixed up.',
        StopKind.removed =>
          'Another device removed this one from your library.',
        StopKind.notApproved =>
          'The device that let this one in had been removed from your library '
              'before.',
        StopKind.other => status.stopped ?? 'This app does not know why.',
      },
      'It keeps no new versions or copies here until this is settled.',
      ...switch (next) {
        Next.join => const [
          'To join again as a new device, type “fri invite” in a terminal on '
              'another device, and “fri join” with the ticket it shows here.',
        ],
        Next.recover => const [
          'No other device is left to join through. To rebuild your library '
              'from its copies, type “fri recover” in a terminal, with the '
              'folders that hold them. It asks for your 24 words.',
        ],
        _ => const ['“fri status” in a terminal says more.'],
      },
    ],
  );
}

/// Whether changes to some Files are not recorded now.
bool _keepsNotAll(Status status) => status.problems.any(
  (problem) => switch (problem.kind) {
    ProblemKind.watcherStopped ||
    ProblemKind.cannotWatch ||
    ProblemKind.folderMissing ||
    ProblemKind.cannotList ||
    ProblemKind.cannotRecord => true,
    _ => false,
  },
);

/// Whether every File has the Copies asked for: the facts, however much
/// else is wrong.
String _headline(Status status) {
  final short = status.filesShort;
  if (status.ruleCatchingUp) return 'Catching up with your other devices';
  if (status.files == 0 && short == 0) return 'No files yet';
  if (status.rule == null) return 'No number of copies is set';
  if (status.copiesUnsure) return 'Your files may be short of copies';
  final partly = _keepsNotAll(status);
  if (short == 0) {
    return partly
        ? 'All files kept so far have their copies'
        : 'All your files have their copies';
  }
  if (short >= status.files) {
    return 'Your files do not have all their copies yet';
  }
  return partly
      ? 'All but ${grouped(short)} of the files kept so far have their copies'
      : 'All but ${grouped(short)} of your files have their copies';
}

List<String> _copies(Status status) => [
  if (status.ruleCatchingUp)
    'What this window shows may be out of date until then.'
  else if (status.files == 0 && status.filesShort == 0)
    'To keep the files of a folder, type “fri add” with the folder in a '
        'terminal.'
  else if (status.rule case final rule?)
    ruleInWords(rule)
  else
    'To keep 2 copies of each file, type “fri rules --copies 2” in a '
        'terminal.',
  if (_keepsNotAll(status)) 'Some changes are not kept now.',
];

extension ToneColour on Palette {
  Color of(Tone tone) => switch (tone) {
    Tone.good => green,
    Tone.quiet => fg3,
    Tone.waiting => amber,
    Tone.asks => accent,
    Tone.trouble => red,
  };
}

/// The dot that stands for a [Tone], pulsing when in trouble.
class StatusDot extends StatefulWidget {
  const StatusDot(this.tone, {super.key, this.still = false});
  final Tone tone;

  /// Never pulses, as one of many.
  final bool still;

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
        !widget.still &&
        widget.tone == Tone.trouble &&
        !MediaQuery.disableAnimationsOf(context);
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
        painter: _DotPainter(_pulse, palette.of(widget.tone)),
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
