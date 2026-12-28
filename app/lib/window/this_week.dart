import 'dart:async';

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/stage.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'cards.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'places.dart';
import 'section.dart';
import 'status_line.dart';
import 'terraces.dart';
import 'window_state.dart';

/// This week: whether every File has its Copies and where they are, what
/// there is to do, and what was done.
class ThisWeek extends StatelessWidget {
  const ThisWeek({
    super.key,
    required this.live,
    required this.line,
    required this.now,
    required this.calls,
    required this.onPick,
    required this.onGo,
    required this.onPlace,
    required this.onUnreached,
  });

  final Live live;
  final StatusLine line;
  final DateTime now;
  final AgentCalls calls;

  /// Shows the history of the File with this id.
  final void Function(String file) onPick;

  /// Shows a section.
  final void Function(Section) onGo;

  /// Shows a place, by its [Place.id].
  final void Function(String) onPlace;

  /// Shows the Files with a Version out of reach.
  final VoidCallback onUnreached;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final toDo = _ToDo.of(line.notices);
    final (ground, ink) = switch (toDo) {
      _ToDo.trouble => (palette.fieldInk, palette.onFieldInk),
      _ToDo.asks => (Palette.fieldBlue, Palette.onFieldBlue),
      _ToDo.nothing => (palette.fieldMist, palette.onFieldMist),
    };
    final first = FieldBox(
      ground: ground,
      ink: ink,
      loud: toDo != _ToDo.nothing,
      child: _What(
        live: live,
        line: line,
        calls: calls,
        onPick: onPick,
        // What is said of Files there is said of these.
        onGo: (section) =>
            section == Section.files ? onUnreached() : onGo(section),
        onPlace: onPlace,
      ),
    );
    final second = FieldBox(
      // Two calm ones beside each other are told apart.
      ground: toDo == _ToDo.nothing ? palette.fieldPale : palette.fieldMist,
      ink: toDo == _ToDo.nothing ? palette.onFieldPale : palette.onFieldMist,
      child: _Kept(live: live, now: now, calls: calls),
    );
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 1500),
        child: LayoutBuilder(
          builder: (context, room) => Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              // The design shows no title here, but one is there to be read.
              Semantics(
                header: true,
                label: Section.week.label,
                child: const SizedBox(width: 1, height: 1),
              ),
              Stage(
                child: _Hero(
                  live: live,
                  line: line,
                  now: now,
                  onGo: onGo,
                  onPlace: onPlace,
                ),
              ),
              const SizedBox(height: 14),
              if (stacked(context, room)) ...[
                first,
                const SizedBox(height: 14),
                second,
              ] else
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Expanded(flex: 5, child: first),
                    const SizedBox(width: 14),
                    Expanded(flex: 4, child: second),
                  ],
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// The gravest there is to do.
enum _ToDo {
  nothing,
  asks,
  trouble;

  static _ToDo of(List<Notice> notices) =>
      notices.any((n) => n.tone == Tone.trouble)
      ? trouble
      : notices.any((n) => n.tone == Tone.asks)
      ? asks
      : nothing;
}

/// The statement with its figures, and the alp.
class _Hero extends StatelessWidget {
  const _Hero({
    required this.live,
    required this.line,
    required this.now,
    required this.onGo,
    required this.onPlace,
  });

  final Live live;
  final StatusLine line;
  final DateTime now;
  final void Function(Section) onGo;
  final void Function(String) onPlace;

  /// The most places shown here; Places shows them all.
  static const _most = 5;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, room) {
      final beside =
          room.maxWidth >= MediaQuery.textScalerOf(context).scale(940);
      final words = Words(line, small: !beside, under: _figures(context));
      final alp = _alp(context);
      return Padding(
        padding: beside
            ? const EdgeInsets.fromLTRB(32, 36, 30, 28)
            : const EdgeInsets.fromLTRB(24, 26, 18, 24),
        child: beside
            ? _OnGround(least: 406, children: [words, alp])
            : Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  words,
                  const SizedBox(height: 4),
                  Center(
                    child: ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 800),
                      child: alp,
                    ),
                  ),
                ],
              ),
      );
    },
  );

  Widget? _figures(BuildContext context) {
    final status = live.status;
    final short = status.filesShort;
    // Not known while catching up, and none while there is nothing to count.
    if (status.ruleCatchingUp || status.files == 0) return null;
    final unreached = status.unreached;
    final lacking = short + (unreached?.files ?? 0) - (unreached?.waiting ?? 0);
    return Wrap(
      spacing: 26,
      runSpacing: 10,
      children: [
        _Figure(status.files, status.files == 1 ? 'file' : 'files'),
        // The two counts can differ in which Files they take in.
        if (status.rule != null &&
            !status.copiesUnsure &&
            lacking <= status.files)
          _Figure(status.files - lacking, 'with every copy'),
        if (unreached != null)
          _Figure(
            unreached.files,
            unreached.newest == unreached.files
                ? 'out of reach'
                : 'in part out of reach',
          ),
        if (status.rule != null && (short > 0 || unreached == null))
          _Figure(
            short,
            short > 0 && Way.of(status) == Way.held
                ? 'without every copy'
                : 'waiting',
          ),
      ],
    );
  }

  Widget _alp(BuildContext context) {
    final all = rising(places(live, now), Names(live));
    final shown = _shown(all, Names(live).self);
    final hidden = [
      for (final place in all)
        if (!shown.contains(place)) place,
    ];
    final away = hidden.where((p) => !p.usable).length;
    final more =
        'and ${counted(hidden.length, 'more place')}, '
        '${away == 0 ? 'all reached' : '$away of them asleep or away'}';
    final palette = Look.of(context).palette;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(
          container: true,
          explicitChildNodes: true,
          child: PlacesAlp(
            live: live,
            places: shown,
            now: now,
            onPress: (place) => onPlace(place.id),
          ),
        ),
        if (hidden.isNotEmpty)
          Padding(
            padding: const EdgeInsets.fromLTRB(40, 14, 0, 0),
            child: Align(
              alignment: Alignment.centerLeft,
              child: Pressable(
                label: '$more. Shows Places.',
                onPress: () => onGo(Section.places),
                child: Text(
                  more,
                  style: Type.small.copyWith(
                    color: palette.accentStrong,
                    fontWeight: FontWeight.w600,
                    decoration: TextDecoration.underline,
                    decorationColor: palette.accentStrong,
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }

  /// All of a few; else what cannot be used or still gets Copies, and as many
  /// others as there is room for.
  static List<Place> _shown(List<Place> all, String? self) {
    if (all.length <= _most) return all;
    bool matters(Place place) =>
        place.toMake > 0 || (!place.usable && place.tone != Tone.quiet);
    final shown = {
      ...all.where(matters).take(_most),
      // One of each kind before a second.
      for (final height in Height.values)
        ?all
            .where((p) => !matters(p) && Height.of(p, self) == height)
            .firstOrNull,
      ...all.where((place) => !matters(place)),
    }.take(_most).toSet();
    return [
      for (final place in all)
        if (shown.contains(place)) place,
    ];
  }
}

class _Figure extends StatelessWidget {
  const _Figure(this.count, this.of);
  final int count;
  final String of;

  @override
  Widget build(BuildContext context) => MergeSemantics(
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          grouped(count),
          style: Type.figure(MediaQuery.sizeOf(context).width),
        ),
        const SizedBox(height: 2),
        Text(of, style: const TextStyle(fontSize: 14, height: 1.4)),
      ],
    ),
  );
}

/// Two side by side, the first a little narrower: it hangs from the top, and
/// the second stands on the ground, at least [least] below.
class _OnGround extends MultiChildRenderObjectWidget {
  const _OnGround({required this.least, required super.children});
  final double least;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderOnGround(least);

  @override
  void updateRenderObject(BuildContext context, _RenderOnGround box) =>
      box.least = least;
}

class _Part extends ContainerBoxParentData<RenderBox> {}

class _RenderOnGround extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, _Part>,
        RenderBoxContainerDefaultsMixin<RenderBox, _Part> {
  _RenderOnGround(this._least);

  double _least;
  set least(double least) {
    if (least == _least) return;
    _least = least;
    markNeedsLayout();
  }

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! _Part) child.parentData = _Part();
  }

  @override
  void performLayout() {
    const gap = 24.0;
    final words = firstChild!, alp = lastChild!;
    final width = constraints.maxWidth - gap;
    words.layout(
      BoxConstraints.tightFor(width: width * 0.45),
      parentUsesSize: true,
    );
    alp.layout(
      BoxConstraints.tightFor(width: width * 0.55),
      parentUsesSize: true,
    );
    final high = [
      _least,
      words.size.height,
      alp.size.height,
    ].reduce((a, b) => a > b ? a : b);
    size = constraints.constrain(Size(constraints.maxWidth, high));
    (words.parentData! as _Part).offset = Offset.zero;
    (alp.parentData! as _Part).offset = Offset(
      width * 0.45 + gap,
      size.height - alp.size.height,
    );
  }

  @override
  void paint(PaintingContext context, Offset offset) =>
      defaultPaint(context, offset);

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) =>
      defaultHitTestChildren(result, position: position);
}

/// The line between two rows of a field.
class _Rule extends StatelessWidget {
  const _Rule();

  @override
  Widget build(BuildContext context) => ColoredBox(
    color: Look.of(context).palette.panelEdge,
    child: const SizedBox(height: 1),
  );
}

/// What there is to know and do, and the Files that wait for Copies.
class _What extends StatelessWidget {
  const _What({
    required this.live,
    required this.line,
    required this.calls,
    required this.onPick,
    required this.onGo,
    required this.onPlace,
  });

  final Live live;
  final StatusLine line;
  final AgentCalls calls;
  final void Function(String file) onPick;
  final void Function(Section) onGo;
  final void Function(String) onPlace;

  @override
  Widget build(BuildContext context) {
    final status = live.status;
    final notices = line.notices;
    // What only waits settles by itself.
    final count = things(notices.where((n) => n.tone != Tone.waiting));
    // Said once above when no copying could change it.
    final waits = status.filesShort > 0 && status.unmeetable == null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        BigLine(
          count == 0
              ? (notices.isEmpty ? 'Nothing to do' : 'Nothing to do now')
              : '${counted(count, 'thing')} to do',
        ),
        if (notices.isEmpty && !waits)
          const Padding(
            padding: EdgeInsets.only(top: 8),
            child: Text(
              'FriDrive needs nothing from you.',
              style: TextStyle(fontSize: 16),
            ),
          ),
        if (notices.isNotEmpty) const SizedBox(height: 20),
        for (final (n, notice) in notices.indexed) ...[
          const _Rule(),
          _NoticeRow(
            notice,
            main: n == 0 && notice.tone != Tone.waiting,
            onGo: onGo,
            onPlace: onPlace,
          ),
        ],
        if (waits) ...[
          if (notices.isEmpty) const SizedBox(height: 20),
          const _Rule(),
          const SizedBox(height: 16),
          _Waiting(live: live, calls: calls, onPick: onPick),
        ],
      ],
    );
  }
}

class _NoticeRow extends StatelessWidget {
  const _NoticeRow(
    this.notice, {
    required this.main,
    required this.onGo,
    required this.onPlace,
  });
  final Notice notice;
  final bool main;
  final void Function(Section) onGo;
  final void Function(String) onPlace;

  @override
  Widget build(BuildContext context) {
    final words = MergeSemantics(
      child: Marked(
        notice.tone,
        style: Type.heading,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(notice.title, style: Type.heading),
            for (final detail in notice.details)
              Text(
                detail,
                style: TextStyle(color: Look.of(context).palette.muted),
              ),
          ],
        ),
      ),
    );
    final button = switch (notice.at) {
      final section? => WordButton(
        notice.tone == Tone.asks ? 'Answer' : 'Show under ${section.label}',
        label:
            '${notice.tone == Tone.asks ? 'Answer' : 'Show'} under '
            '${section.label}: ${notice.title}',
        main: main,
        onPress: () => switch (notice.place) {
          final place? when section == Section.places => onPlace(place),
          _ => onGo(section),
        },
      ),
      null => null,
    };
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 16),
      child: button == null
          ? words
          : LayoutBuilder(
              builder: (context, room) =>
                  room.maxWidth < MediaQuery.textScalerOf(context).scale(440)
                  ? Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        words,
                        Padding(
                          padding: const EdgeInsets.only(left: 26, top: 10),
                          child: Align(
                            alignment: Alignment.centerLeft,
                            child: button,
                          ),
                        ),
                      ],
                    )
                  : Row(
                      children: [
                        Expanded(child: words),
                        const SizedBox(width: 20),
                        button,
                      ],
                    ),
            ),
    );
  }
}

/// What was kept today and in the six days before, and on each.
class _Kept extends StatefulWidget {
  const _Kept({required this.live, required this.now, required this.calls});
  final Live live;
  final DateTime now;
  final AgentCalls calls;

  @override
  State<_Kept> createState() => _KeptState();
}

class _KeptState extends State<_Kept> {
  Activity? _activity;
  var _reading = false;
  var _failed = false;

  /// Asks again after a failure.
  Timer? _again;

  static DateTime _day(DateTime now) => DateTime(now.year, now.month, now.day);

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _again?.cancel();
    super.dispose();
  }

  @override
  void didUpdateWidget(_Kept old) {
    super.didUpdateWidget(old);
    // `status` is read again whenever the Catalog changed.
    if (widget.live.read != old.live.read ||
        _day(widget.now) != _day(old.now)) {
      unawaited(_load());
    }
  }

  Future<void> _load() async {
    if (_reading) return;
    _reading = true;
    _again?.cancel();
    final since = widget.live.read;
    final now = widget.now;
    final days = [
      // By the calendar, as a day can have 23 or 25 hours.
      for (var ago = 6; ago >= 0; ago--)
        DateTime(now.year, now.month, now.day - ago).millisecondsSinceEpoch,
    ];
    Activity? activity;
    try {
      activity = await widget.calls.activity(days);
    } on AgentFailure {
      // What was read last stays.
    }
    _reading = false;
    if (!mounted) return;
    setState(() {
      _failed = activity == null;
      _activity = activity ?? _activity;
    });
    if (activity == null) {
      _again = Timer(const Duration(seconds: 30), () => unawaited(_load()));
    } else if (widget.live.read != since || _day(widget.now) != _day(now)) {
      unawaited(_load());
    }
  }

  @override
  Widget build(BuildContext context) {
    final activity = _activity;
    final (title, sub) = switch (activity) {
      null when _failed => (
        'This week is not known',
        'FriDrive did not say what it kept. It is asked again by itself.',
      ),
      null => ('This week', 'Reading what was kept…'),
      Activity(:final all) when all.nothing => (
        widget.live.status.files == 0
            ? 'Nothing done yet'
            : 'Nothing new this week',
        'What FriDrive keeps shows here, day by day.',
      ),
      Activity(:final all) when all.versions == 0 && all.added == 0 => (
        '${counted(all.trashed, 'file')} deleted this week',
        'No new version was kept.',
      ),
      Activity(:final all) when all.versions == 0 => (
        '${counted(all.added, 'file')} added this week',
        [
          'No version of them is kept yet.',
          if (all.trashed > 0) '${counted(all.trashed, 'file')} deleted.',
        ].join(' '),
      ),
      Activity(:final all) => (
        '${counted(all.versions, 'version')} kept this week',
        [
          'Of ${counted(all.files, 'file')}.',
          if (all.added > 0 || all.trashed > 0)
            '${[if (all.added > 0) '${counted(all.added, 'file')} added', if (all.trashed > 0) '${grouped(all.trashed)} deleted'].join(', ')}.',
        ].join(' '),
      ),
    };
    final names = Names(widget.live);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        BigLine(title),
        const SizedBox(height: 8),
        Text(sub, style: const TextStyle(fontSize: 16)),
        if (_failed && activity != null)
          const Text(
            'Newer changes may be missing: FriDrive did not say what it kept. '
            'It is asked again by itself.',
            style: TextStyle(fontSize: 16),
          ),
        if (activity != null && !activity.all.nothing) ...[
          const SizedBox(height: 18),
          for (final day in activity.days.reversed)
            if (!day.nothing) ...[
              const _Rule(),
              _Day(day, _done(day, names), widget.now),
            ],
        ],
      ],
    );
  }

  /// What was kept on a day, in a sentence.
  String _done(Done day, Names names) {
    final path = day.path;
    // Another Device's is worth saying where there is one.
    final from = switch (day.device) {
      final key? when names.others => ', from ${names.device(key)}',
      _ => '',
    };
    final gone = day.trashed == 0
        ? ''
        : ' ${counted(day.trashed, 'file')} deleted.';
    if (day.versions == 0 && day.added > 0) {
      return '${counted(day.added, 'file')} added.$gone';
    }
    if (day.versions == 0) {
      return day.trashed == 1 && path != null
          ? '${nameOf(path)} deleted.'
          : '${gone.trim()}${_in(path)}';
    }
    if (day.files == 1 && path != null) {
      final what = day.versions == 1
          ? '${nameOf(path)} ${day.added > 0 ? 'added' : 'changed'}'
          : '${grouped(day.versions)} new versions of ${nameOf(path)} kept';
      return '$what$from.$gone';
    }
    final changed = day.files - day.added;
    final what = day.added == 0
        ? '${counted(day.versions, 'new version')} of '
              '${counted(day.files, 'file')} kept'
        : changed <= 0
        ? '${counted(day.added, 'file')} added'
        : '${counted(day.added, 'file')} added and ${grouped(changed)} changed';
    return '$what$from.${_in(path)}$gone';
  }

  static String _in(WirePath? folder) =>
      folder == null || folder.display == '/' ? '' : ' In ${folder.display}.';
}

class _Day extends StatelessWidget {
  const _Day(this.day, this.text, this.now);
  final Done day;
  final String text;
  final DateTime now;

  static const _names = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

  @override
  Widget build(BuildContext context) {
    final date = DateTime.fromMillisecondsSinceEpoch(day.fromMs);
    final today = date.day == now.day && date.month == now.month;
    return MergeSemantics(
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 13),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.baseline,
          textBaseline: TextBaseline.alphabetic,
          children: [
            SizedBox(
              width: MediaQuery.textScalerOf(context).scale(64),
              child: Text(
                today ? 'Today' : '${_names[date.weekday - 1]} ${date.day}',
                style: Type.small.copyWith(
                  color: Look.of(context).palette.muted,
                ),
              ),
            ),
            const SizedBox(width: 12),
            Expanded(child: Text(text)),
          ],
        ),
      ),
    );
  }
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
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        Semantics(
          header: true,
          child: const Text('Files that wait for copies', style: Type.heading),
        ),
        // Not so while a place is away.
        if (!status.copiesUnsure &&
            status.stores.every(
              (s) => s.failing == null && s.unchecked == null,
            ))
          Text(
            'A file you just saved gets its copies within some minutes.',
            style: Type.small.copyWith(color: palette.muted),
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
            style: Type.small.copyWith(color: palette.muted),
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
                color: palette.well,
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
            style: Type.small.copyWith(color: palette.muted),
          ),
          Text(because, style: Type.small.copyWith(color: palette.muted)),
        ],
      ),
    );
  }
}
