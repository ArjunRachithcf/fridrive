/// What a question is about, as it stands on the stage: two sheets that pile
/// or part, or the places with the one that would join them.
library;

import 'dart:math';

import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/stage.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'costs.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'places.dart';
import 'terraces.dart';
import 'work.dart';

/// Which of the two answers: that the Files are one, or to let the Device in;
/// or else the other.
enum Choice { first, second }

/// The statement of a question or of what is in its place.
class _Statement extends StatelessWidget {
  const _Statement(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, room) {
      final small = room.maxWidth < 560;
      return Padding(
        // Beside the sun.
        padding: EdgeInsets.symmetric(horizontal: small ? 60 : 136),
        child: Semantics(
          header: true,
          child: Text(
            text,
            textAlign: TextAlign.center,
            // Large as it is, it needs less of what makes text larger.
            textScaler: MediaQuery.textScalerOf(context)
                .clamp(maxScaleFactor: 1.3),
            style: small ? Type.title : Type.statement(0),
          ),
        ),
      );
    },
  );
}

/// The two Files of a question, and what each answer makes of them.
class Pair {
  Pair(this.question, this.first, this.found, this._names);
  final SamePath question;
  final FileVersions first;
  final FileVersions found;
  final Names _names;

  String? get _firstDevice => first.versions.lastOrNull?.device;
  bool get _twoDevices =>
      _firstDevice != null && _firstDevice != question.device;

  /// Where each was saved, in a sentence; null where that is not known.
  String? get firstOn => switch (_firstDevice) {
    final device? => _device(device),
    null => null,
  };
  String get foundOn => _device(question.device);

  String _device(String key) =>
      _names.savedOn(key) == 'This device' ? 'this device' : _names.device(key);

  /// Each in a sentence.
  String get _theFirst => _twoDevices ? 'the one from $firstOn' : 'the first';
  String get _theFound => _twoDevices ? 'the one from $foundOn' : 'the second';

  bool get foundOnTop => question.onTop == question.found.version;

  /// What answering that they are one File does.
  String get asOne {
    final (newest, other) = foundOnTop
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
      'No file on a disk changes: a device that holds the older one keeps it '
          'until you restore the newest there.',
    ].join(' ');
  }

  /// What answering that they are two does.
  String get asTwo {
    const both = 'Both stay, each with its own versions';
    final name = nameOf(question.path);
    return switch ((question.thereFirstPath, question.apart)) {
      (null, _) =>
        '$both. ${capital(_theFound)} keeps the name $name; another file '
            'took the place of $_theFirst, so that one is in the Trash.',
      (final first?, null) =>
        '$both, under the names they have now: ${nameOf(first)} and $name.',
      (_, final to?) =>
        '$both. ${capital(_theFirst)} keeps the name $name; $_theFound is '
            'listed as ${nameOf(to)}'
            '${_standsFor(to)}. No file on a disk is renamed.',
    };
  }

  /// What the piece of a key in the name [to] is, where the Device has a name
  /// to say it by.
  String _standsFor(WirePath to) {
    final key = shortKey(question.device);
    return nameOf(to).contains(key) && !foundOn.contains(key)
        ? ', where $key stands for $foundOn'
        : '';
  }
}

/// Two Files that may be one: side by side until an answer is chosen, then as
/// that answer leaves them.
class PairObject extends StatelessWidget {
  const PairObject(
    this.question,
    this.pair,
    this.work,
    this.live,
    this.now, {
    super.key,
    required this.title,
    required this.chosen,
    required this.onAgain,
  });

  final SamePath question;

  /// None while the two Files are read.
  final Pair? pair;
  final Work work;
  final Live live;
  final DateTime now;
  final String title;
  final Choice? chosen;

  /// Reads them again, where that failed.
  final VoidCallback? onAgain;

  @override
  Widget build(BuildContext context) {
    final pair = this.pair;
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 24, 20, 18),
      child: Column(
        children: [
          _Statement(title),
          const SizedBox(height: 8),
          ConstrainedBox(
            constraints: BoxConstraints(
              maxWidth: MediaQuery.textScalerOf(context).scale(640),
            ),
            child: Text(
              'Two devices had different files under this name, in '
              // May break after each folder, and not only at spaces.
              '${folderNameOf(question.path).replaceAll('/', '/​')}. '
              'Found ${mid(moment(question.askedMs, now))}.',
              textAlign: TextAlign.center,
            ),
          ),
          const SizedBox(height: 14),
          if (pair != null)
            ..._both(context, pair)
          else ...[
            const SizedBox(height: 50),
            Text(
              onAgain == null
                  ? 'Reading the two files…'
                  : 'FriDrive did not say more about the two files.',
            ),
            if (onAgain case final again?) ...[
              const SizedBox(height: 12),
              WordButton('Try again', onPress: again),
            ],
            const SizedBox(height: 60),
          ],
        ],
      ),
    );
  }

  List<Widget> _both(BuildContext context, Pair pair) {
    final small = Type.small.copyWith(color: Look.of(context).palette.text);
    final first = question.thereFirst;
    final found = question.found;
    final bytes = (first.size - found.size).abs();
    final apart = (first.modifiedMs - found.modifiedMs).abs();
    final told = switch (question.thereFirstPath) {
      null => 'Another file took the place of the one there first since.',
      final at when at.display != question.path.display =>
        'The one there first is now ${at.display}.',
      _ => null,
    };
    return [
      _Sheets(pair, live, now, chosen),
      const SizedBox(height: 10),
      Text(
        switch (chosen) {
          null => 'Kept apart until you answer',
          Choice.first => 'One file, with the versions of both',
          Choice.second => 'Two files, each with its own versions',
        },
        textAlign: TextAlign.center,
        style: small,
      ),
      if (told != null) Text(told, textAlign: TextAlign.center, style: small),
      const SizedBox(height: 10),
      Wrap(
        alignment: WrapAlignment.center,
        spacing: 8,
        runSpacing: 8,
        children: [
          bytes == 0
              ? const _Fact('Same', 'size')
              : _Fact(sized(bytes), 'apart in size'),
          apart < 1000
              ? const _Fact('Same', 'time of change')
              : _Fact(_span(apart), 'between their changes'),
        ],
      ),
      const SizedBox(height: 10),
      Wrap(
        alignment: WrapAlignment.center,
        crossAxisAlignment: WrapCrossAlignment.center,
        spacing: 12,
        runSpacing: 4,
        children: [
          _look(
            context,
            pair.first,
            pair.firstOn == null ? 'the one there first' : null,
            pair.firstOn,
          ),
          _look(context, pair.found, null, pair.foundOn),
        ],
      ),
    ];
  }

  /// The way to look at [file], which is on [device], or else is [called] so.
  Widget _look(
    BuildContext context,
    FileVersions file,
    String? called,
    String? device,
  ) {
    final can = Possible(file, live);
    final version = file.versions.lastOrNull;
    final here = can.current != null && can.current == version?.id
        ? file.onDisk
        : null;
    final what = called ?? 'the one from $device';
    final whole = '${nameOf(file.path)}, $what';
    if (here != null) {
      return WordButton(
        'Open $what',
        label: 'Open $whole',
        quiet: true,
        underlined: true,
        onPress: () => work.operations.open(here),
      );
    }
    if (version != null && can.copy(version)) {
      final busy = work.operations.busy(file.id);
      return WordButton(
        busy
            ? 'Getting a copy…'
            : called == null
            ? 'Get a copy from $device to look at'
            : 'Get a copy of $called to look at',
        label: 'Get a copy of $whole',
        quiet: true,
        underlined: !busy,
        onPress: busy ? null : () => work.copy(file, version),
      );
    }
    return Text(
      'No place is known that has $what.',
      textAlign: TextAlign.center,
      style: Type.small.copyWith(color: Look.of(context).palette.text),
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

/// The two as sheets that stand on one line.
class _Sheets extends StatelessWidget {
  const _Sheets(this.pair, this.live, this.now, this.chosen);
  final Pair pair;
  final Live live;
  final DateTime now;
  final Choice? chosen;

  @override
  Widget build(BuildContext context) {
    final question = pair.question;
    final palette = Look.of(context).palette;
    final scale = MediaQuery.textScalerOf(context).scale(1).clamp(1.0, 1.7);
    final sheet = Size(130 * scale, 160 * scale);
    // Below them their words, on the line.
    final line = 24 * scale;
    final slow = MediaQuery.disableAnimationsOf(context)
        ? Duration.zero
        : Motion.settle;
    final firstPath = question.thereFirstPath ?? question.path;
    final foundPath = switch (chosen) {
      null => question.path,
      Choice.first => firstPath,
      Choice.second => question.apart ?? question.path,
    };
    String what(Newest newest) =>
        '${sized(newest.size)}\n${mid(shortDay(newest.modifiedMs, now))} '
        '${clock(newest.modifiedMs)}';
    final sides = [
      (
        file: pair.first,
        newest: question.thereFirst,
        path: firstPath,
        role: [
          'There first',
          if (pair.firstOn case final on?) 'from $on',
        ].join(', '),
        left: true,
      ),
      (
        file: pair.found,
        newest: question.found,
        path: foundPath,
        role: 'Found second, from ${pair.foundOn}',
        left: false,
      ),
    ];
    return Semantics(
      container: true,
      image: true,
      label: [
        for (final side in sides)
          '${side.role}: ${nameOf(side.path)}, ${sized(side.newest.size)}, '
              'changed ${mid(moment(side.newest.modifiedMs, now))}'
              '${_mark(side.file, side.newest) == null ? '' : ', '
                        '${mid(_mark(side.file, side.newest)!)}'}',
      ].join('. '),
      excludeSemantics: true,
      child: LayoutBuilder(
        builder: (context, room) {
          final middle = room.maxWidth / 2;
          final most = max(0.0, middle - sheet.width / 2 - 4);
          final aside = min((chosen == null ? 114 : 170) * scale, most);
          // As one, the newest lies on the other.
          final sorted = chosen == Choice.first && !pair.foundOnTop
              ? sides.reversed.toList()
              : sides;
          return SizedBox(
            height: sheet.height + line + 16,
            child: Stack(
              clipBehavior: Clip.none,
              children: [
                Positioned(
                  left: room.maxWidth * 0.12,
                  right: room.maxWidth * 0.12,
                  bottom: 0,
                  height: 6,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: palette.ink.withValues(alpha: 0.9),
                      borderRadius: BorderRadius.circular(3),
                    ),
                  ),
                ),
                for (final (n, side) in sorted.indexed)
                  AnimatedPositioned(
                    key: ValueKey(side.left),
                    duration: slow,
                    curve: Motion.out,
                    // Wide enough for the words, which may be longer than the
                    // sheet.
                    width: min(room.maxWidth, 2 * 104 * scale),
                    left:
                        middle -
                        min(room.maxWidth, 2 * 104 * scale) / 2 +
                        (chosen == Choice.first
                            ? (n == 0 ? -12 : 12)
                            : side.left
                            ? -aside
                            : aside),
                    top: chosen == Choice.first && n == 0 ? 0 : 8,
                    child: _side(
                      side.path,
                      sheet,
                      what(side.newest),
                      _mark(side.file, side.newest),
                      // One under the other says nothing.
                      chosen == Choice.first && n == 0 ? null : side.role,
                      tilted: chosen == null && !side.left,
                      slow: slow,
                      wide: chosen == Choice.first
                          ? double.infinity
                          : 2 * aside - 6,
                    ),
                  ),
              ],
            ),
          );
        },
      ),
    );
  }

  String? _mark(FileVersions file, Newest newest) {
    final version = file.versions.lastOrNull;
    return newest.trashed
        ? 'In the Trash'
        : version == null || !Possible(file, live).here(version)
        ? 'Not here'
        : null;
  }

  Widget _side(
    WirePath path,
    Size size,
    String says,
    String? badge,
    String? role, {
    required bool tilted,
    required Duration slow,
    required double wide,
  }) => Column(
    children: [
      AnimatedRotation(
        turns: tilted ? 3 / 360 : 0,
        duration: slow,
        curve: Motion.spring,
        child: Sheet(
          path,
          width: size.width,
          height: size.height,
          says: says,
          badge: badge,
        ),
      ),
      const SizedBox(height: 7),
      AnimatedOpacity(
        opacity: role == null ? 0 : 1,
        duration: slow,
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: max(0, wide)),
          child: _Tag(role ?? ''),
        ),
      ),
    ],
  );
}

/// A few words on a small solid ground.
class _Tag extends StatelessWidget {
  const _Tag(this.text);
  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: palette.panelSolid,
        borderRadius: BorderRadius.circular(Corner.control),
        boxShadow: palette.shadowLow,
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 2),
        child: Text(
          text,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: Type.small,
        ),
      ),
    );
  }
}

/// Something the two are compared by.
class _Fact extends StatelessWidget {
  const _Fact(this.value, this.label);
  final String value;
  final String label;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Container(
      constraints: const BoxConstraints(minHeight: 28),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
      decoration: BoxDecoration(
        color: palette.panelSolid,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: palette.panelEdge),
        boxShadow: palette.shadowLow,
      ),
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: '$value ',
              style: const TextStyle(fontWeight: FontWeight.w700),
            ),
            TextSpan(text: label),
          ],
        ),
        style: Type.small,
      ),
    );
  }
}

/// A Device that asks to join: the code to compare, and it as a drive under
/// the places, which joins them or drops away as the answer chosen has it.
class JoinObject extends StatelessWidget {
  const JoinObject(
    this.asking,
    this.live,
    this.now, {
    super.key,
    required this.chosen,
    required this.several,
    required this.busy,
  });

  final JoinAsking asking;
  final Live live;
  final DateTime now;
  final Choice? chosen;

  /// Whether another asks too.
  final bool several;

  /// Whether the answer is being given.
  final bool busy;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final names = Names(live);
    final small = Type.small.copyWith(color: palette.text);
    final code = asking.code;
    Widget line(String text, TextStyle? style) => ConstrainedBox(
      constraints: BoxConstraints(
        maxWidth: MediaQuery.textScalerOf(context).scale(640),
      ),
      child: Text(text, textAlign: TextAlign.center, style: style),
    );
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 24, 20, 18),
      child: Column(
        children: [
          const _Statement('Let a device in?'),
          const SizedBox(height: 8),
          line('${asksToJoin(asking, names)}. Does it show this code?', null),
          const SizedBox(height: 10),
          Text(
            code,
            semanticsLabel: 'Code ${code.split('').join(' ')}',
            textAlign: TextAlign.center,
            style: const TextStyle(
              fontSize: 34,
              height: 1.2,
              fontWeight: FontWeight.w600,
              letterSpacing: 34 * 0.08,
              fontFeatures: [FontFeature.tabularFigures()],
            ),
          ),
          for (final words in lasting(asking, names)) ...[
            const SizedBox(height: 4),
            line(words, Type.strong),
          ],
          if (several) ...[
            const SizedBox(height: 4),
            line(onlyYourOwn, Type.strong),
          ],
          const SizedBox(height: 18),
          ConstrainedBox(
            constraints: BoxConstraints(
              maxWidth: MediaQuery.textScalerOf(context).scale(430),
            ),
            child: _stack(context, names),
          ),
          const SizedBox(height: 20),
          line(
            'If you are not setting one up yourself, or the codes differ, turn '
            'it away.',
            small,
          ),
        ],
      ),
    );
  }

  /// The most places there is room for.
  static const _most = 4;

  Widget _stack(BuildContext context, Names names) {
    final all = rising(places(live, now), names);
    final shown = all.take(all.length > _most ? _most - 1 : _most).toList();
    final more = all.length - shown.length;
    return Semantics(
      container: true,
      label:
          'It has no name here yet. Its key starts with '
          '${shortKey(asking.device)}. ${_says()}.',
      excludeSemantics: true,
      child: LayoutBuilder(
        builder: (context, room) {
          final step = min(26.0, room.maxWidth * 0.06);
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            verticalDirection: VerticalDirection.up,
            children: [
              _newcomer(context, names),
              const SizedBox(height: 14),
              for (final (n, text, shut) in [
                for (final (n, place) in shown.indexed)
                  if (place.device != null &&
                      place.device == asking.replaces &&
                      chosen == Choice.first)
                    (n, '${nameOn(place, names)}, would be removed', true)
                  else
                    (n, nameOn(place, names), isShut(place)),
                if (more > 0)
                  (
                    shown.length,
                    '${grouped(more)} more ${more == 1 ? 'place' : 'places'}',
                    false,
                  ),
              ]) ...[
                if (n > 0) const SizedBox(height: 6),
                Padding(
                  padding: EdgeInsets.symmetric(horizontal: step * (n + 1)),
                  child: _Drive(
                    text,
                    face: shut ? SlabFace.hollow : SlabFace.filled,
                  ),
                ),
              ],
            ],
          );
        },
      ),
    );
  }

  /// How the Device stands, as the answer chosen has it.
  String _says() => switch (chosen) {
    null => asksUntil(asking),
    Choice.first when busy => 'Taking your library in',
    // Not done by choosing it.
    Choice.first => 'Would be in your library',
    Choice.second when busy => 'Being turned away',
    Choice.second => 'Would be turned away',
  };

  Widget _newcomer(BuildContext context, Names names) => TweenAnimationBuilder(
    tween: Tween<double>(
      end: switch (chosen) {
        null => 0,
        Choice.first => -8,
        Choice.second => 10,
      },
    ),
    duration: MediaQuery.disableAnimationsOf(context)
        ? Duration.zero
        : Motion.settle,
    curve: Motion.spring,
    builder: (context, down, child) =>
        Transform.translate(offset: Offset(0, down), child: child),
    child: _Drive(
      names.called(asking.device),
      says: _says(),
      // Solid only once it is being let in.
      face: chosen == Choice.first && busy ? SlabFace.filled : SlabFace.dashed,
      faded: chosen == Choice.second,
    ),
  );
}

/// A place as a drive in a small stack: its name, and under it what it
/// [says].
class _Drive extends StatelessWidget {
  const _Drive(this.name, {this.says, required this.face, this.faded = false});
  final String name;
  final String? says;
  final SlabFace face;

  /// Whether it is on its way out.
  final bool faded;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final filled = face == SlabFace.filled;
    final color = filled
        ? palette.onSlab
        : faded
        ? palette.muted
        : palette.text;
    final slab = Slab(
      face: face,
      padding: EdgeInsets.symmetric(
        horizontal: says == null ? 14 : 18,
        vertical: says == null ? 4 : 7,
      ),
      child: ConstrainedBox(
        constraints: BoxConstraints(minHeight: says == null ? 26 : 42),
        child: Row(
          children: [
            for (final gap in const [6.0, 12.0]) ...[
              DriveLight(color: color, on: filled),
              SizedBox(width: gap),
            ],
            Expanded(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    name,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    textAlign: TextAlign.center,
                    style: Type.heading.copyWith(
                      fontSize: says == null ? 14 : 17,
                      color: color,
                    ),
                  ),
                  if (says case final says?)
                    Text(
                      says,
                      textAlign: TextAlign.center,
                      style: Type.small.copyWith(
                        height: 1.3,
                        color: filled ? palette.onSlabMuted : color,
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
    return slab;
  }
}

/// A question that waits no more, or words in place of one.
class QuestionRest extends StatelessWidget {
  const QuestionRest(
    this.title, {
    super.key,
    this.over,
    this.more = '',
    this.button,
  });
  final String title;

  /// What the question was.
  final String? over;
  final String more;
  final Widget? button;

  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: const BoxConstraints(minHeight: 380),
    child: Center(
      heightFactor: 1,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 40),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (over case final over?) ...[
              Text(over, textAlign: TextAlign.center, style: Type.strong),
              const SizedBox(height: 6),
            ],
            _Statement(title),
            if (more.isNotEmpty) ...[
              const SizedBox(height: 10),
              ConstrainedBox(
                constraints: BoxConstraints(
                  maxWidth: MediaQuery.textScalerOf(context).scale(520),
                ),
                child: Text(more, textAlign: TextAlign.center),
              ),
            ],
            if (button case final button?) ...[
              const SizedBox(height: 16),
              button,
            ],
          ],
        ),
      ),
    ),
  );
}

/// The stage with words in place of a question.
class QuestionWords extends StatelessWidget {
  const QuestionWords(this.title, {super.key, this.more = '', this.action});
  final String title;
  final String more;
  final (String, VoidCallback)? action;

  @override
  Widget build(BuildContext context) => Stage(
    child: SizedBox(
      width: double.infinity,
      child: QuestionRest(
        title,
        more: more,
        button: switch (action) {
          (final what, final go) => WordButton(what, onPress: go),
          null => null,
        },
      ),
    ),
  );
}
