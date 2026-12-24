import 'dart:async';
import 'dart:math';

import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/glass.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'places.dart';
import 'section.dart';
import 'status_line.dart';

/// This week: whether every File has its Copies, what there is to do, and
/// where the Copies are.
class ThisWeek extends StatelessWidget {
  const ThisWeek({
    super.key,
    required this.state,
    required this.line,
    required this.now,
    required this.calls,
    required this.onPick,
    required this.onGo,
  });

  final AgentState state;
  final StatusLine line;
  final DateTime now;
  final AgentCalls calls;

  /// Shows the history of the File with this id.
  final void Function(String file) onPick;

  /// Shows a section.
  final void Function(Section) onGo;

  @override
  Widget build(BuildContext context) {
    final live = switch (state) {
      final Live live
          when live.status.health != Health.noLibrary &&
              live.status.health != Health.stopped =>
        live,
      _ => null,
    };
    final status = live?.status;
    final known = live == null ? const <Place>[] : places(live, now);
    const gap = SizedBox(height: 16);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _HerdCard(line: line, status: status),
        if (status != null && live != null) ...[
          gap,
          _Pills(
            status,
            places: known.length,
            onReview: () => onGo(Section.review),
          ),
          gap,
          Beside(
            first: line.notices.isEmpty ? null : _Notices(line.notices, onGo),
            second: _Places(known),
          ),
          // Said once above when no copying could change it.
          if (status.filesShort > 0 && status.unmeetable == null) ...[
            gap,
            _Waiting(live: live, calls: calls, onPick: onPick),
          ],
        ],
      ],
    );
  }
}

class _HerdCard extends StatelessWidget {
  const _HerdCard({required this.line, required this.status});
  final StatusLine line;
  final Status? status;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    // Not known while catching up.
    final status = switch (this.status) {
      Status(ruleCatchingUp: false) && final known => known,
      _ => null,
    };
    final short = status?.filesShort ?? 0;
    // The two counts can differ in which Files they take in.
    final home = status == null || status.copiesUnsure
        ? 0
        : max(0, status.files - short);
    final behind = status?.unmeetable == null ? palette.amber : palette.red;
    return Glass(
      radius: Corner.mainCard,
      padding: const EdgeInsets.fromLTRB(24, 22, 24, 12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(line.headline, style: Type.headline),
          for (final detail in line.details) ...[
            const SizedBox(height: 4),
            Text(detail, style: TextStyle(color: palette.fg2)),
          ],
          const SizedBox(height: 4),
          Herd(home: home, behind: short > 0 ? behind : null),
          _HerdLabels(
            home: home > 0
                ? Text(
                    counted(home, 'file'),
                    semanticsLabel: '${counted(home, 'file')} with every copy',
                    style: Type.label.copyWith(color: palette.fg3),
                  )
                : null,
            middle: Herd.middle(home),
            behind: short > 0
                ? Text(
                    '${grouped(short)} waiting',
                    semanticsLabel:
                        '${counted(short, 'file')} without every copy',
                    style: Type.label.copyWith(
                      color: behind,
                      fontWeight: FontWeight.w600,
                    ),
                  )
                : null,
          ),
        ],
      ),
    );
  }
}

/// The words under the herd, each under what it is about; one under the
/// other where there is no room.
class _HerdLabels extends StatelessWidget {
  const _HerdLabels({
    required this.home,
    required this.middle,
    required this.behind,
  });

  final Widget? home;
  final double middle;
  final Widget? behind;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, room) {
      final narrow =
          room.maxWidth < MediaQuery.textScalerOf(context).scale(520);
      return ConstrainedBox(
        constraints: BoxConstraints(minHeight: room.maxWidth * 36 / 960),
        child: narrow
            ? Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [?home, ?behind],
              )
            : Stack(
                children: [
                  if (behind case final behind?)
                    Align(alignment: Alignment.topLeft, child: behind),
                  if (home case final home?)
                    Align(
                      alignment: Alignment(middle * 2 - 1, -1),
                      child: home,
                    ),
                ],
              ),
      );
    },
  );
}

/// Two cards side by side as the design has them, or one under the other
/// where there is no room.
class Beside extends StatelessWidget {
  const Beside({
    super.key,
    required this.first,
    required this.second,
    this.wide = false,
  });
  final Widget? first;
  final Widget second;

  /// Whether it is [second] that is the wider one.
  final bool wide;

  /// Whether there is no room for them beside each other.
  static bool stacked(BuildContext context, BoxConstraints room) =>
      room.maxWidth < MediaQuery.textScalerOf(context).scale(700);

  @override
  Widget build(BuildContext context) {
    final first = this.first;
    if (first == null) return second;
    return LayoutBuilder(
      builder: (context, room) => stacked(context, room)
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [first, const SizedBox(height: 16), second],
            )
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(flex: wide ? 2 : 3, child: first),
                const SizedBox(width: 16),
                Expanded(flex: wide ? 3 : 2, child: second),
              ],
            ),
    );
  }
}

/// A card of a page, with its title.
class PageCard extends StatelessWidget {
  const PageCard({
    super.key,
    required this.title,
    this.inset = 18,
    required this.children,
  });
  final String title;

  /// Left and right of [children].
  final double inset;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Glass(
    quiet: true,
    radius: Corner.card,
    padding: EdgeInsets.symmetric(vertical: 16, horizontal: inset),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          // Where the words below start, whatever is around those.
          padding: EdgeInsets.symmetric(horizontal: 18 - inset),
          child: Semantics(
            header: true,
            child: Text(title, style: Type.cardTitle),
          ),
        ),
        for (final child in children) ...[const SizedBox(height: 12), child],
      ],
    ),
  );
}

/// A line with the dot of its [Tone], and more about it below.
class _Item extends StatelessWidget {
  const _Item({required this.tone, required this.title, required this.details});
  final Tone tone;
  final String title;
  final List<String> details;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return MergeSemantics(
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            // In the middle of the first line.
            padding: EdgeInsets.only(
              top:
                  MediaQuery.textScalerOf(context).scale(13.5) * 1.45 / 2 - 3.5,
            ),
            child: StatusDot(tone, still: true),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(title, style: Type.strong),
                for (final detail in details)
                  Text(detail, style: Type.note.copyWith(color: palette.fg2)),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _Notices extends StatelessWidget {
  const _Notices(this.notices, this.onGo);
  final List<Notice> notices;
  final void Function(Section) onGo;

  @override
  Widget build(BuildContext context) => PageCard(
    title: 'What to know and do',
    inset: 16,
    children: [
      for (final notice in notices)
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            _Item(
              tone: notice.tone,
              title: notice.title,
              details: notice.details,
            ),
            if (notice.at case final section?)
              Padding(
                padding: const EdgeInsets.only(left: 17, top: 6),
                child: WordButton(
                  'Show under ${section.label}',
                  label: 'Show under ${section.label}: ${notice.title}',
                  height: 28,
                  radius: Corner.pill,
                  onPress: () => onGo(section),
                ),
              ),
          ],
        ),
    ],
  );
}

class _Places extends StatelessWidget {
  const _Places(this.places);
  final List<Place> places;

  @override
  Widget build(BuildContext context) => PageCard(
    title: 'Where your copies are',
    children: [
      for (final place in places)
        _Item(tone: place.tone, title: place.name, details: [place.says]),
    ],
  );
}

class _Pills extends StatelessWidget {
  const _Pills(this.status, {required this.places, required this.onReview});
  final Status status;

  /// How many hold Copies.
  final int places;
  final VoidCallback onReview;

  @override
  Widget build(BuildContext context) {
    final onTheWay = status.stores.fold(0, (sum, s) => sum + s.copiesToPut);
    return Wrap(
      spacing: 8,
      runSpacing: 8,
      children: [
        _Pill(Shapes.devices, counted(status.devices, 'device')),
        _Pill(Shapes.folder, '${counted(places, 'place')} with copies'),
        if (onTheWay > 0) _Pill(Shapes.cloud, '${copies(onTheWay)} to make'),
        if (status.questions > 0)
          Pressable(
            label: counted(status.questions, 'question'),
            radius: Corner.pill,
            onPress: onReview,
            child: _Pill(
              Shapes.review,
              counted(status.questions, 'question'),
              asks: true,
            ),
          ),
      ],
    );
  }
}

class _Pill extends StatelessWidget {
  const _Pill(this.icon, this.text, {this.asks = false});
  final Path icon;

  /// A number, and of what.
  final String text;
  final bool asks;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final color = asks ? palette.accent : palette.fg;
    final space = text.indexOf(' ');
    return PillBox(
      color: asks ? palette.accentSoft : palette.card,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          ShapeIcon(icon, size: 16, color: color),
          const SizedBox(width: 7),
          Flexible(
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(
                    text: text.substring(0, space),
                    style: TextStyle(fontWeight: FontWeight.w700, color: color),
                  ),
                  TextSpan(
                    text: text.substring(space),
                    style: TextStyle(color: palette.fg2),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// The rounded box of a pill or a button.
class PillBox extends StatelessWidget {
  const PillBox({
    super.key,
    required this.color,
    this.height = 36,
    required this.child,
  });
  final Color color;

  /// The least it is high.
  final double height;
  final Widget child;

  @override
  Widget build(BuildContext context) => Container(
    constraints: BoxConstraints(minHeight: height),
    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
    decoration: BoxDecoration(
      color: color,
      borderRadius: BorderRadius.circular(Corner.pill),
      border: Border.all(color: Look.of(context).palette.line),
    ),
    child: Align(widthFactor: 1, heightFactor: 1, child: child),
  );
}

/// The Files short of the Rule: the first few, as `status` lists them, and
/// more a page at a time when asked.
class _Waiting extends StatefulWidget {
  const _Waiting({
    required this.live,
    required this.calls,
    required this.onPick,
  });
  final Live live;
  final AgentCalls calls;
  final void Function(String file) onPick;

  @override
  State<_Waiting> createState() => _WaitingState();
}

class _WaitingState extends State<_Waiting> {
  static const _page = 50;

  /// Those read so far, once more were asked for.
  List<ShortFile>? _read;
  String? _next;
  var _reading = false;
  var _failed = false;

  @override
  void didUpdateWidget(_Waiting old) {
    super.didUpdateWidget(old);
    // No event names a File short, so those shown are read again whenever
    // `status` was.
    if (_read != null && widget.live.read != old.live.read) _load(again: true);
  }

  /// Reads the next page, or [again] every File read so far.
  Future<void> _load({bool again = false}) async {
    if (_reading) return;
    setState(() => _reading = true);
    final since = widget.live.read;
    // One that moved later while the pages were read is kept as given last.
    final files = {
      if (!again)
        for (final file in _read ?? const <ShortFile>[]) file.id: file,
    };
    final count = again ? _read!.length : files.length + _page;
    var next = again ? null : _next;
    var failed = false;
    try {
      do {
        final page = await widget.calls.shortFiles(
          after: next,
          limit: (count - files.length).clamp(_page, 1000),
        );
        for (final file in page.files) {
          files
            ..remove(file.id)
            ..[file.id] = file;
        }
        next = page.next;
      } while (next != null && files.length < count);
    } on AgentFailure {
      failed = true;
    }
    if (!mounted) return;
    setState(() {
      _reading = false;
      _failed = failed;
      if (failed) return;
      _read = files.values.toList();
      _next = next;
    });
    // `status` was read meanwhile, so these may be old already.
    if (!failed && widget.live.read != since) unawaited(_load(again: true));
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final status = widget.live.status;
    final files = _read ?? status.short;
    final more = _read == null
        ? status.filesShort > files.length
        : _next != null;
    final names = Names(widget.live);
    return PageCard(
      title: 'Files that wait for copies',
      children: [
        // Not so while a place is away.
        if (!status.copiesUnsure &&
            status.stores.every((s) => s.failing == null))
          Text(
            'A file you just saved gets its copies within some minutes.',
            style: Type.note.copyWith(color: palette.fg2),
          ),
        for (final file in files)
          _ShortRow(
            file,
            waitsBecause(file, status.rule, names),
            onPress: () => widget.onPick(file.id),
          ),
        if (_failed)
          Text(
            'FriDrive did not give more of them. Try again in a moment.',
            style: Type.note.copyWith(color: palette.fg2),
          ),
        if (more)
          Align(
            alignment: Alignment.centerLeft,
            child: Pressable(
              label: 'Show more files that wait for copies',
              radius: Corner.pill,
              // After a failure from the first, as the place may be gone.
              onPress: () => _load(again: _failed && _read != null),
              child: PillBox(
                color: palette.cardHi,
                child: Text(
                  _reading
                      ? 'Reading…'
                      : 'Show more of ${grouped(status.filesShort)}',
                ),
              ),
            ),
          ),
      ],
    );
  }
}

class _ShortRow extends StatelessWidget {
  const _ShortRow(this.file, this.because, {required this.onPress});
  final ShortFile file;
  final String because;
  final VoidCallback onPress;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final path = file.path.display;
    final cut = path.lastIndexOf('/') + 1;
    return Pressable(
      label:
          '${path.substring(cut)}, in ${path.substring(0, cut)}. $because '
          'Shows its versions.',
      onPress: onPress,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            path.substring(cut),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: Type.strong,
          ),
          Text(
            'In ${path.substring(0, cut)}',
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: Type.small.copyWith(color: palette.fg2),
          ),
          Text(because, style: Type.note.copyWith(color: palette.fg2)),
        ],
      ),
    );
  }
}
