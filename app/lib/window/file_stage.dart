import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/stage.dart';
import '../look/tokens.dart';
import 'deck.dart';
import 'file_parts.dart';
import 'files.dart';
import 'notice.dart';
import 'status_line.dart';
import 'time_line.dart';
import 'work.dart';

/// The File picked, on a stage of its own: its Versions as a deck of sheets
/// that the line of time goes through, where each is kept, and what to do.
class FileStage extends StatefulWidget {
  const FileStage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
    required this.entry,
  });
  final Work work;
  final Live live;
  final DateTime now;

  /// The one picked as the list has it, shown until its Versions are there.
  final FileEntry? entry;

  @override
  State<FileStage> createState() => _FileStageState();
}

class _FileStageState extends State<FileStage> {
  /// The id of the Version picked; the newest, whichever that is, if none.
  String? _version;

  /// The File [_version] is of.
  String? _of;

  final _line = FocusNode();

  Work get _work => widget.work;
  Picked get _picked => _work.picked;

  @override
  void dispose() {
    _line.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_picked, _work.operations]),
    builder: (context, _) {
      final id = _picked.id;
      if (id != _of) {
        _of = id;
        _version = null;
      }
      if (id == null) {
        return const _Message(
          'Pick a file',
          'Its versions, one behind the other, where its copies are, and what '
              'you can do with it show here. FriDrive keeps a version each '
              'time a file is saved.',
        );
      }
      if (_picked.gone) {
        return const _Message(
          'This file is no longer in your library',
          'It was removed for good, so nothing is left to restore.',
        );
      }
      final file = _picked.file;
      if (file == null && _picked.failure != null) {
        return _Message(
          'FriDrive did not give the versions',
          'It may be busy, or just have stopped.',
          action: WordButton('Try again', main: true, onPress: _work.refresh),
        );
      }
      if (_work.wantsLine && (file?.versions.isNotEmpty ?? false)) {
        _work.wantsLine = false;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) _line.requestFocus();
        });
      }
      return Semantics(
        container: true,
        explicitChildNodes: true,
        label: 'The file picked',
        child: Stage(
          alp: false,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(24, 22, 24, 18),
            child: SwapIn(
              key: ValueKey(id),
              child: file == null ? _waiting() : _all(context, file),
            ),
          ),
        ),
      );
    },
  );

  /// What the list knows of it already, while its Versions are read.
  Widget _waiting() => switch (widget.entry) {
    final entry? => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _Head(
          name: nameOf(entry.path),
          where: ['In ${folderNameOf(entry.path)}'],
          actions: const [],
        ),
        _Sides(
          left: SizedBox(
            height: Deck.height,
            child: Align(
              alignment: const Alignment(0, 0.5),
              child: Sheet(entry.path, width: 208, says: sized(entry.size)),
            ),
          ),
          right: const SizedBox.shrink(),
        ),
      ],
    ),
    null => const SizedBox(
      height: 380,
      width: double.infinity,
      child: Center(child: Text('Reading the versions…')),
    ),
  };

  Widget _all(BuildContext context, FileVersions file) {
    final now = widget.now;
    final path = file.onDisk ?? file.path;
    final can = Possible(file, widget.live);
    final head = _Head(
      name: nameOf(path),
      where: [
        'In ${folderNameOf(path)}',
        // Another file took its name on another Device.
        if (path.display != file.path.display)
          'called ${nameOf(file.path)} in your library',
        if (file.trashedMs case final ms?)
          'in the Trash since ${mid(moment(ms, now))}'
        else if (file.onDisk != null)
          'on this device'
        else
          'not on this device',
      ],
      actions: _actions(file, can),
    );
    if (file.versions.isEmpty) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          head,
          const SizedBox(height: 60),
          const _Words(
            'No version yet',
            'One is kept once FriDrive has read the file whole.',
          ),
          const SizedBox(height: 60),
        ],
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [head, ..._history(context, file, can)],
    );
  }

  /// What is done with the File as it is now.
  List<Widget> _actions(FileVersions file, Possible can) {
    final newest = file.versions.lastOrNull;
    if (file.onDisk case final path?) {
      return [
        WordButton('Open', onPress: () => _work.operations.open(path)),
        WordButton(
          isMac ? 'Show in Finder' : 'Show in folder',
          onPress: () => _work.operations.show(path),
        ),
      ];
    }
    if (_work.operations.busy(file.id)) {
      return const [
        Padding(
          padding: EdgeInsets.symmetric(vertical: 9),
          child: Text('Being worked on'),
        ),
      ];
    }
    return [
      if (newest != null && can.trashed && can.here(newest))
        WordButton(
          'Put back',
          main: true,
          onPress: () => _work.putBack(file.id, file.path),
        )
      else if (newest != null && can.copy(newest))
        WordButton('Get a copy', onPress: () => _work.copy(file, newest)),
    ];
  }

  List<Widget> _history(BuildContext context, FileVersions file, Possible can) {
    final now = widget.now;
    final palette = Look.of(context).palette;
    final versions = file.versions;
    final last = versions.length - 1;
    var at = versions.indexWhere((v) => v.id == _version);
    if (at < 0) at = last;
    final version = versions[at];
    final names = Names(widget.live);
    final busy = _work.operations.busy(file.id);
    final current = version.id == can.current;
    String roughly(int at) => moment(versions[at].recordedMs, now);
    // To the second where the one before or after it was saved in the same
    // minute.
    bool exact(int at) =>
        (at > 0 && roughly(at - 1) == roughly(at)) ||
        (at < last && roughly(at + 1) == roughly(at));
    String when(int at) =>
        moment(versions[at].recordedMs, now, exact: exact(at));
    void pick(int at) =>
        setState(() => _version = at == last ? null : versions[at].id);

    final restore = busy || !can.restore(version)
        ? null
        : () async {
            final worked = await _work.restore(file, version, when(at));
            // What was brought back is the newest then.
            if (worked && mounted && _version == version.id) {
              setState(() => _version = null);
            }
          };
    final note = Type.small.copyWith(color: palette.muted);
    return [
      _Sides(
        left: Deck(
          versions: versions,
          at: at,
          faded: can.trashed,
          says: (version) =>
              '${shortDay(version.recordedMs, now)} · ${sized(version.size)}',
          onPick: pick,
        ),
        right: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'Version ${grouped(at + 1)} of ${grouped(versions.length)}'
              '${at == last ? ', the newest' : ''}',
              style: note,
            ),
            Text(
              shortMoment(version.recordedMs, now, exact: exact(at)),
              style: Type.title,
            ),
            const SizedBox(height: 10),
            _Facts([
              ('Size', sizeOf(versions, at)),
              if (version.device case final device?)
                ('From', names.savedOn(device)),
              ('Name', namedAs(versions, at)),
              if (movedFrom(versions, at) case final folder?)
                ('Moved', 'From $folder'),
            ]),
            if (version.unreached case final left?) ...[
              const SizedBox(height: 12),
              _OutOfReach(
                [
                  for (final store in widget.live.status.stores)
                    if (left.contains(store.id)) store,
                ],
                names,
                elsewhere: mayStillHold(widget.live.status),
                newest: at == last,
                onDisk: file.onDiskVersion == version.id,
                folder: folderNameOf(file.path),
                onPlace: _work.showPlace,
              ),
            ] else if (version.stores case final holders?) ...[
              const SizedBox(height: 12),
              Text('Kept on', style: note),
              const SizedBox(height: 8),
              if (holders.isEmpty)
                const Text('No place with a whole copy is known.')
              else
                _Kept(widget.live.status.stores, holders, names),
            ],
            const SizedBox(height: 16),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                // The newest in the Trash is put back by the button above.
                if (!(at == last && can.trashed))
                  WordButton(
                    current
                        ? 'This is the file as it is now'
                        : 'Restore this version',
                    label: current
                        ? null
                        : 'Restore the version of ${mid(when(at))}',
                    main: true,
                    onPress: restore,
                  ),
                if (can.copy(version))
                  WordButton(
                    'Get a copy of it',
                    label: 'Get a copy of the version of ${mid(when(at))}',
                    onPress: busy ? null : () => _work.copy(file, version),
                  ),
              ],
            ),
          ],
        ),
      ),
      const SizedBox(height: 14),
      TimeLine(
        key: ValueKey(file.id),
        focus: _line,
        versions: versions,
        at: at,
        now: now,
        words: (at) =>
            '${when(at)}, version ${at + 1} of ${versions.length}'
            '${at == last ? ', the newest' : ''}',
        onPick: pick,
        onEnter: () => restore?.call(),
      ),
      const SizedBox(height: 12),
      Row(
        children: [
          _Step(
            'Older version',
            Shapes.left,
            onPress: at == 0 ? null : () => pick(at - 1),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Text(
              _says(file, version, can, current: current),
              textAlign: TextAlign.center,
              style: note,
            ),
          ),
          const SizedBox(width: 12),
          _Step(
            'Newer version',
            Shapes.right,
            onPress: at == last ? null : () => pick(at + 1),
          ),
        ],
      ),
    ];
  }

  /// What restoring does, or why it cannot be done here.
  String _says(
    FileVersions file,
    VersionEntry version,
    Possible can, {
    required bool current,
  }) {
    if (!Possible.known(version)) {
      return 'FriDrive on this device is older than this app. Update it, or '
          'restart it if it was just updated, to restore from here.';
    }
    final beside = file.onDisk == null
        ? 'A copy goes to your downloads.'
        : 'A copy goes beside the file.';
    if (version.unreached case final left?) {
      return left.isEmpty
          ? 'No copy of it is known to restore from.'
          : 'It can be copied and restored again once a device reaches a copy.';
    }
    if (current) {
      return file.versions.length == 1
          ? beside
          : 'Drag, scroll or use the arrow keys to go through its versions. '
                '$beside';
    }
    if (!can.copy(version)) {
      return 'No place that still has this version is known.';
    }
    if (!can.trashed && file.onDisk == null) {
      return 'The file is not on this device, so it can only be restored on '
          'one that has it. $beside';
    }
    if (!can.here(version)) {
      return 'This version is not on this device yet. Get a copy of it '
          'first, and it can then be ${can.trashed ? 'put back' : 'restored'}. '
          '$beside';
    }
    return can.trashed
        ? 'Putting it back takes the file out of the Trash, with all its '
              'versions.'
        : version.id == file.versions.last.id
        ? 'The file on this device is not this version. What it is now is kept '
              'too, so restoring can be undone. $beside'
        : 'Restoring adds this one on top as a new version, so it can be '
              'undone. Enter restores it. $beside';
  }
}

/// The size of the Version at [at], and by how much it is another than the
/// one before it.
String sizeOf(List<VersionEntry> versions, int at) {
  final size = sized(versions[at].size);
  if (at == 0) return '$size, first version';
  final more = versions[at].size - versions[at - 1].size;
  return more == 0
      ? '$size, the same size'
      : '$size, ${sized(more.abs())} ${more > 0 ? 'more' : 'less'}';
}

/// The name of the File at the Version at [at], and whether it was new then.
String namedAs(List<VersionEntry> versions, int at) {
  final name = nameOf(versions[at].path);
  if (at == 0) return name;
  final before = nameOf(versions[at - 1].path);
  return name == before ? name : '$name, renamed from $before';
}

/// The folder the File was in before the Version at [at], if another.
String? movedFrom(List<VersionEntry> versions, int at) {
  if (at == 0) return null;
  final before = folderNameOf(versions[at - 1].path);
  return before == folderNameOf(versions[at].path) ? null : before;
}

/// The stage with nothing on it but words, and what to do.
class _Message extends StatelessWidget {
  const _Message(this.title, this.details, {this.action});
  final String title;
  final String details;
  final Widget? action;

  @override
  Widget build(BuildContext context) => Stage(
    open: true,
    child: ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 380),
      child: Center(
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 40, horizontal: 24),
          child: _Words(title, details, action: action),
        ),
      ),
    ),
  );
}

class _Words extends StatelessWidget {
  const _Words(this.title, this.details, {this.action});
  final String title;
  final String details;
  final Widget? action;

  @override
  Widget build(BuildContext context) => Center(
    heightFactor: 1,
    child: ConstrainedBox(
      constraints: BoxConstraints(
        maxWidth: MediaQuery.textScalerOf(context).scale(560),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(title, textAlign: TextAlign.center, style: Type.title),
          const SizedBox(height: 6),
          Text(details, textAlign: TextAlign.center),
          if (action case final action?) ...[
            const SizedBox(height: 16),
            action,
          ],
        ],
      ),
    ),
  );
}

/// The name of the File and where it is, with what to do beside it, or under
/// it where there is no room.
class _Head extends StatelessWidget {
  const _Head({required this.name, required this.where, required this.actions});
  final String name;
  final List<String> where;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) {
    final words = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Semantics(
          header: true,
          child: Text(
            name,
            maxLines: 3,
            overflow: TextOverflow.ellipsis,
            style: Type.title,
          ),
        ),
        Text(
          // May break after each folder, and not only at spaces.
          where.join(' · ').replaceAll('/', '/​'),
          semanticsLabel: where.join(', '),
          maxLines: 4,
          overflow: TextOverflow.ellipsis,
        ),
      ],
    );
    final buttons = Wrap(spacing: 8, runSpacing: 8, children: actions);
    if (actions.isEmpty) return words;
    return LayoutBuilder(
      builder: (context, room) =>
          room.maxWidth < MediaQuery.textScalerOf(context).scale(420)
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [words, const SizedBox(height: 10), buttons],
            )
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(child: words),
                const SizedBox(width: 16),
                ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: room.maxWidth * 0.55),
                  child: buttons,
                ),
              ],
            ),
    );
  }
}

/// The deck, and what is told of the Version in front beside it, or under it
/// where there is no room.
class _Sides extends StatelessWidget {
  const _Sides({required this.left, required this.right});
  final Widget left;
  final Widget right;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, room) =>
        room.maxWidth < 220 + MediaQuery.textScalerOf(context).scale(200)
        ? Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [left, right],
          )
        : Row(
            children: [
              Expanded(child: left),
              const SizedBox(width: 24),
              Expanded(child: right),
            ],
          ),
  );
}

/// What each thing is, its name before it.
class _Facts extends StatelessWidget {
  const _Facts(this.facts);
  final List<(String, String)> facts;

  @override
  Widget build(BuildContext context) {
    final muted = TextStyle(color: Look.of(context).palette.muted);
    return Table(
      columnWidths: const {0: IntrinsicColumnWidth(), 1: FlexColumnWidth()},
      children: [
        for (final (what, is_) in facts)
          TableRow(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(0, 1, 14, 1),
                child: Text(what, style: muted),
              ),
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 1),
                child: Text(is_, maxLines: 4, overflow: TextOverflow.ellipsis),
              ),
            ],
          ),
      ],
    );
  }
}

/// That no Device reaches a Copy of a Version, and what brings it back.
class _OutOfReach extends StatelessWidget {
  const _OutOfReach(
    this.places,
    this.names, {
    required this.elsewhere,
    required this.newest,
    required this.onDisk,
    required this.folder,
    required this.onPlace,
  });

  /// Those that hold it still, though no Device reaches them.
  final List<StoreStatus> places;
  final Names names;

  /// [mayStillHold].
  final String? elsewhere;
  final bool newest;

  /// Whether the file on this Device is this Version.
  final bool onDisk;
  final String folder;
  final void Function(String) onPlace;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      MergeSemantics(
        child: Marked(
          Tone.trouble,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text('Out of reach', style: Type.strong),
              Text(
                [
                  if (places.isNotEmpty) ...[
                    'Only ${[for (final store in places) names.shortStore(store)].join(' and ')} '
                        '${places.length == 1 ? 'has' : 'have'} a copy, and no '
                        'device reaches ${places.length == 1 ? 'it' : 'them'}.',
                    ...{for (final store in places) addAgain(store)},
                  ] else ...[
                    'No place is known to hold a copy that can still be read.',
                    ?elsewhere,
                  ],
                  if (onDisk)
                    'The file on this device is this version still: save it '
                        'again, and FriDrive keeps a copy of it.'
                  else if (places.isEmpty && newest)
                    'If you still have the file, save it again under this name '
                        'in $folder, and give FriDrive that folder if it does '
                        'not have it.',
                ].join(' '),
              ),
            ],
          ),
        ),
      ),
      for (final store in places)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: WordButton(
            'Show ${names.shortStore(store)}',
            onPress: () => onPlace(store.id),
          ),
        ),
    ],
  );
}

/// The Stores that hold a Version, and, while they are few, those that do not.
class _Kept extends StatelessWidget {
  const _Kept(this.stores, this.holders, this.names);
  final List<StoreStatus> stores;
  final Set<String> holders;
  final Names names;

  @override
  Widget build(BuildContext context) => Wrap(
    spacing: 6,
    runSpacing: 6,
    children: [
      for (final holds in const [true, false])
        if (holds || stores.length <= 6)
          for (final store in stores)
            if (holders.contains(store.id) == holds)
              HeldBy(store, names, holds: holds),
    ],
  );
}

/// One Version on, or back.
class _Step extends StatelessWidget {
  const _Step(this.label, this.icon, {required this.onPress});
  final String label;
  final Path icon;
  final VoidCallback? onPress;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    Widget round(Color? color, Color ink) => Container(
      width: 40,
      height: 40,
      decoration: BoxDecoration(shape: BoxShape.circle, color: color),
      child: Center(child: ShapeIcon(icon, size: 16, color: ink)),
    );
    if (onPress case final onPress?) {
      return Pressable(
        label: label,
        radius: 20,
        fill: palette.button,
        hover: palette.buttonHover,
        onPress: onPress,
        child: round(null, palette.onButton),
      );
    }
    return Semantics(
      button: true,
      enabled: false,
      label: label,
      child: round(palette.well, palette.muted),
    );
  }
}
