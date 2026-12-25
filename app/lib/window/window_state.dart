import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/alp.dart';
import '../look/balanced.dart';
import '../look/stage.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'status_line.dart';

/// A window with no Library to show: why, and what to do about it.
class WindowState extends StatelessWidget {
  const WindowState({super.key, required this.state, required this.line});
  final AgentState state;
  final StatusLine line;

  @override
  Widget build(BuildContext context) {
    final none = switch (state) {
      Live(status: Status(health: Health.noLibrary)) => true,
      _ => false,
    };
    return Align(
      alignment: Alignment.topCenter,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 1100),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Stage(child: LayoutBuilder(builder: _scene)),
            if (none) ...[const SizedBox(height: 16), const _Ways()],
          ],
        ),
      ),
    );
  }

  Widget _scene(BuildContext context, BoxConstraints room) {
    final beside = room.maxWidth >= MediaQuery.textScalerOf(context).scale(840);
    final looking = state is Connecting;
    final words = Words(line, small: !beside, wide: true);
    final picture = looking
        ? const _Looking()
        : EmptyAlp(
            face: state is Live && line.tone != Tone.trouble
                ? SlabFace.dashed
                : SlabFace.hollow,
          );
    return Padding(
      padding: beside
          ? const EdgeInsets.fromLTRB(32, 36, 30, 34)
          : const EdgeInsets.fromLTRB(24, 26, 24, 28),
      child: beside && !looking
          ? Row(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: [
                Expanded(child: words),
                const SizedBox(width: 24),
                Padding(
                  // Clear of the sun.
                  padding: const EdgeInsets.only(top: 20),
                  child: SizedBox(width: 368, child: picture),
                ),
              ],
            )
          : Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                words,
                const SizedBox(height: 14),
                ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: looking ? 520 : 320),
                  child: picture,
                ),
              ],
            ),
    );
  }
}

/// The statement of [line] and what goes with it, with [under] at the end.
class Words extends StatelessWidget {
  const Words(
    this.line, {
    super.key,
    required this.small,
    this.wide = false,
    this.under,
  });
  final StatusLine line;

  /// Whether the sun stands beside the statement and not over it.
  final bool small;

  /// Whether what goes with it may be as long as is good to read, with no alp
  /// to leave room for.
  final bool wide;
  final Widget? under;

  @override
  Widget build(BuildContext context) {
    final style = Type.statement(MediaQuery.sizeOf(context).width);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: EdgeInsets.only(right: small ? 48 : 0),
          child: ConstrainedBox(
            constraints: BoxConstraints(maxWidth: style.fontSize! * 13),
            child: Semantics(
              header: true,
              child: Balanced(line.headline, style: style),
            ),
          ),
        ),
        const SizedBox(height: 14),
        for (final detail in line.details) _Lead(detail, wide: wide || small),
        for (final (words, command) in line.commands) ...[
          _Lead(words, wide: wide || small),
          CommandBox(command),
          const SizedBox(height: 14),
        ],
        if (under case final under?) ...[const SizedBox(height: 18), under],
      ],
    );
  }
}

class _Lead extends StatelessWidget {
  const _Lead(this.text, {required this.wide});
  final String text;
  final bool wide;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 8),
    child: ConstrainedBox(
      constraints: BoxConstraints(
        maxWidth: MediaQuery.textScalerOf(context).scale(wide ? 560 : 372),
      ),
      child: Text(text, style: const TextStyle(fontSize: 17, height: 1.4)),
    ),
  );
}

/// What to type in a terminal, and a button that copies it.
class CommandBox extends StatefulWidget {
  const CommandBox(this.command, {super.key});
  final String command;

  @override
  State<CommandBox> createState() => _CommandBoxState();
}

class _CommandBoxState extends State<CommandBox> {
  var _copied = false;

  Future<void> _copy() async {
    var copied = true;
    try {
      await Clipboard.setData(ClipboardData(text: widget.command));
    } on PlatformException {
      copied = false;
    }
    if (!mounted) return;
    setState(() => _copied = copied);
    await SemanticsService.sendAnnouncement(
      View.of(context),
      copied ? 'Copied' : 'It could not be copied',
      TextDirection.ltr,
    );
  }

  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: const BoxConstraints(maxWidth: 520),
    child: Surface(
      radius: Corner.control,
      solid: true,
      padding: const EdgeInsets.fromLTRB(14, 7, 7, 7),
      child: Row(
        children: [
          Expanded(
            child: Text(
              widget.command,
              style: const TextStyle(
                fontFamily: 'monospace',
                fontFamilyFallback: ['Menlo', 'DejaVu Sans Mono'],
                fontSize: 14,
              ),
            ),
          ),
          const SizedBox(width: 10),
          WordButton(
            _copied ? 'Copied' : 'Copy',
            label: '${_copied ? 'Copied' : 'Copy'}: ${widget.command}',
            onPress: _copy,
          ),
        ],
      ),
    ),
  );
}

/// The places not known yet.
class _Looking extends StatelessWidget {
  const _Looking();

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return ExcludeSemantics(
      child: Column(
        children: [
          for (final inset in const [68.0, 34.0, 0.0])
            Container(
              height: 56,
              margin: EdgeInsets.fromLTRB(inset, 14, inset, 0),
              decoration: BoxDecoration(
                color: palette.well,
                borderRadius: BorderRadius.circular(Corner.slab),
              ),
            ),
        ],
      ),
    );
  }
}

/// How a Device gets a Library.
class _Ways extends StatelessWidget {
  const _Ways();

  static const _all = [
    (
      'Make a new library',
      'This is your first device with FriDrive.',
      'FriDrive shows 24 words once. Write them down: with them and one place '
          'with copies, your library can be rebuilt when every device is '
          'lost. Without them it cannot.',
      'fri init',
    ),
    (
      'Join the library of another device',
      'You have FriDrive on another device already.',
      'There, choose “Let a device in” under Places, or type “fri invite” in a '
          'terminal. Then type this here, with the ticket it shows. The other '
          'device then asks you to compare a code.',
      'fri join',
    ),
    (
      'Rebuild a library from its copies',
      'Every device is lost, and you have your 24 words.',
      'Type this with the folders that hold the copies, or with “--proton” '
          'for those in Proton Drive. It asks for your 24 words.',
      'fri recover',
    ),
  ];

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, room) {
      final palette = Look.of(context).palette;
      final least = MediaQuery.textScalerOf(context).scale(260);
      final columns = ((room.maxWidth + 14) / (least + 14)).floor().clamp(1, 3);
      final width = (room.maxWidth - 14 * (columns - 1)) / columns;
      return Wrap(
        spacing: 14,
        runSpacing: 14,
        children: [
          for (final (title, whose, how, command) in _all)
            SizedBox(
              width: width,
              child: Surface(
                padding: const EdgeInsets.fromLTRB(20, 18, 20, 20),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Semantics(
                      header: true,
                      child: Text(title, style: Type.heading),
                    ),
                    Text(
                      whose,
                      style: TextStyle(fontSize: 14, color: palette.muted),
                    ),
                    const SizedBox(height: 12),
                    Text(how),
                    const SizedBox(height: 12),
                    CommandBox(command),
                  ],
                ),
              ),
            ),
        ],
      );
    },
  );
}
