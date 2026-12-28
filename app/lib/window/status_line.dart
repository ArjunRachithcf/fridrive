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
    this.commands = const [],
  ]);

  /// [state] in words, as of [now].
  factory StatusLine.of(AgentState state, DateTime now) => switch (state) {
    Connecting() => const StatusLine(
      Tone.quiet,
      'Connecting',
      'Looking at how your files are',
      ['This window fills in by itself once FriDrive answers.'],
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

  /// What to type in a terminal, each after what is said of it.
  final List<(String, String)> commands;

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
      'Until it runs, it keeps no new versions or copies of your files here. '
          'Your files themselves are as they are.',
    ],
    [],
    [
      (
        'To run it now and at every login, type this in a terminal. This '
            'window then connects by itself.',
        'fri service install',
      ),
      ('If it should be running, this says why it is not:', 'fri status'),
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
          'A library is all your files, on all your devices. Pick how this '
              'device gets one. Each way is started in a terminal.',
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
  int count(Tone tone) => things(all.where((n) => n.tone == tone));
  final troubles = count(Tone.trouble);
  final waiting = count(Tone.waiting);
  final (short, tone) = switch (status) {
    // Named where it is all that is wrong.
    Status(:final unreached?)
        when troubles == 1 && outOfReach(status, Names(live)) != null =>
      (
        unreached.newest > 0
            ? '${counted(unreached.newest, 'file')} out of reach'
            : unreached.newestTrashed > 0
            ? 'Trash partly out of reach'
            : 'Older versions out of reach',
        Tone.trouble,
      ),
    _ when troubles > 0 => (counted(troubles, 'problem'), Tone.trouble),
    _ when status.asking(now).isNotEmpty => (
      'A device wants to join',
      Tone.asks,
    ),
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
  return StatusLine(tone, short, _headline(status), _copies(status), all, [
    if (status.files == 0 && status.filesShort == 0 && !status.ruleCatchingUp)
      ('You add one in a terminal, by its name:', 'fri add ~/Documents'),
  ]);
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
  final unreached = status.unreached;
  if (unreached != null && unreached.newest > 0) {
    final files = status.files - status.trashed;
    return unreached.newest >= files
        ? 'Your ${files == 1 ? 'file is' : 'files are'} out of reach'
        : '${grouped(unreached.newest)} of your files '
              '${unreached.newest == 1 ? 'is' : 'are'} out of reach';
  }
  if (status.rule == null) return 'No number of copies is set';
  if (status.copiesUnsure) return 'Your files may be short of copies';
  final partly = _keepsNotAll(status);
  if (short == 0 && unreached != null) {
    return partly
        ? 'The newest version of every file kept so far has its copies'
        : 'The newest version of every file has its copies';
  }
  if (short == 0) {
    return partly
        ? 'All files kept so far have their copies'
        : 'All your files have their copies';
  }
  if (short >= status.files) {
    return 'Your files do not have all their copies yet';
  }
  if (unreached != null) {
    return '${counted(short, 'file')} ${short == 1 ? 'does' : 'do'} not have '
        'all ${short == 1 ? 'its' : 'their'} copies yet';
  }
  return partly
      ? 'All but ${grouped(short)} of the files kept so far have their copies'
      : 'All but ${grouped(short)} of your files have their copies';
}

List<String> _copies(Status status) => [
  if (status.ruleCatchingUp)
    'What this window shows may be out of date until then.'
  else if (status.files == 0 && status.filesShort == 0)
    'FriDrive keeps the files of the folders you give it.'
  else if (status.rule case final rule?)
    ruleInWords(rule)
  else
    'Choose under Rules how many copies each file should have.',
  if (status.unreached case final unreached? when !status.ruleCatchingUp)
    if (unreached.newest > 0)
      'No device of your library is known to reach a copy of '
          '${unreached.newest == 1 ? 'it' : 'them'}.'
    else
      '${counted(unreached.versions, unreached.newestTrashed > 0 ? 'version' : 'older version')} of '
          '${counted(unreached.files, 'file')} '
          '${unreached.versions == 1 ? 'is' : 'are'} out of reach'
          '${switch (unreached.newestTrashed) {
            0 => '',
            1 => ', one of them the newest of a file in the Trash',
            final n => ', ${grouped(n)} of them the newest of files in the Trash',
          }}'
          '${unreached.gone == unreached.versions ? ': no place is known to '
                    'hold a copy that can still be read' : ''}.',
  if (_keepsNotAll(status)) 'Some changes are not kept now.',
];

extension ToneColour on Palette {
  Color of(Tone tone) => switch (tone) {
    Tone.good => good,
    Tone.quiet => muted,
    Tone.waiting => warn,
    Tone.asks => accent,
    Tone.trouble => bad,
  };
}

/// The mark that stands for a [Tone]: a shape of its own for each, so that
/// colour is never the only sign. As large as the text beside it is made.
class ToneMark extends StatelessWidget {
  const ToneMark(this.tone, {super.key, this.size = 16});
  final Tone tone;
  final double size;

  @override
  Widget build(BuildContext context) => CustomPaint(
    size: Size.square(MediaQuery.textScalerOf(context).scale(size)),
    painter: _MarkPainter(tone, Look.of(context).palette),
  );
}

class _MarkPainter extends CustomPainter {
  const _MarkPainter(this.tone, this.palette);
  final Tone tone;
  final Palette palette;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 16);
    final color = palette.of(tone);
    final fill = Paint()..color = color;
    Paint line(Color color, [double width = 1.8]) => Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = width
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    const middle = Offset(8, 8);
    switch (tone) {
      case Tone.good:
        canvas
          ..drawCircle(middle, 7.2, fill)
          ..drawPath(
            Path()
              ..moveTo(4.7, 8.3)
              ..lineTo(6.9, 10.5)
              ..lineTo(11.2, 5.8),
            line(palette.surface),
          );
      case Tone.quiet:
        canvas.drawCircle(middle, 6.3, line(color));
      case Tone.waiting:
        canvas
          ..drawCircle(middle, 6.3, line(color))
          ..drawPath(
            Path()
              ..moveTo(8, 4.7)
              ..lineTo(8, 8)
              ..lineTo(10.3, 9.5),
            line(color),
          );
      case Tone.trouble:
        final sign = Path()
          ..moveTo(8, 1.2)
          ..lineTo(15.4, 14.2)
          ..lineTo(0.6, 14.2)
          ..close();
        canvas
          ..drawPath(sign, fill)
          ..drawPath(sign, line(color, 1))
          ..drawPath(
            Path()
              ..moveTo(8, 6)
              ..lineTo(8, 9.8)
              ..moveTo(8, 12)
              ..lineTo(8, 12.2),
            line(palette.surface),
          );
      case Tone.asks:
        canvas
          ..drawRRect(
            RRect.fromLTRBR(1, 1, 15, 15, const Radius.circular(4)),
            fill,
          )
          ..drawPath(
            Path()
              ..moveTo(6.2, 6.3)
              ..arcToPoint(
                const Offset(9.1, 7.9),
                radius: const Radius.circular(1.9),
                largeArc: true,
              )
              ..quadraticBezierTo(8, 8.7, 8, 9.4)
              ..moveTo(8, 11.9)
              ..lineTo(8, 12.1),
            line(palette.surface, 1.7),
          );
    }
  }

  @override
  bool shouldRepaint(_MarkPainter old) =>
      tone != old.tone || palette != old.palette;
}

/// [child] with the mark of [tone] beside its first line, which is of
/// [style].
class Marked extends StatelessWidget {
  const Marked(this.tone, {super.key, this.style, required this.child});
  final Tone tone;

  /// That of the text around unless given.
  final TextStyle? style;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final style = DefaultTextStyle.of(context).style.merge(this.style);
    final line =
        MediaQuery.textScalerOf(context).scale(style.fontSize!) * style.height!;
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: EdgeInsets.only(top: line > 16 ? (line - 16) / 2 : 0),
          child: ToneMark(tone),
        ),
        const SizedBox(width: 10),
        Expanded(child: child),
      ],
    );
  }
}
