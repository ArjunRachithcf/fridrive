import 'dart:math';

import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/glass.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'section.dart';
import 'time_line.dart';
import 'work.dart';

/// History: the Versions of the File picked, and the Trash.
class HistoryPage extends StatefulWidget {
  const HistoryPage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
  });

  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<HistoryPage> createState() => _HistoryPageState();
}

class _HistoryPageState extends State<HistoryPage> {
  @override
  void initState() {
    super.initState();
    widget.work.showsTrash = false;
  }

  @override
  Widget build(BuildContext context) {
    final HistoryPage(:work, :live, :now) = widget;
    final trash = work.showsTrash;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Wrap(
          alignment: WrapAlignment.spaceBetween,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 14,
          runSpacing: 8,
          children: [
            Semantics(
              header: true,
              child: Text(Section.history.label, style: Type.title),
            ),
            _Tabs(
              const ['Versions', 'Trash'],
              at: trash ? 1 : 0,
              onPick: (at) => setState(() => work.showsTrash = at == 1),
            ),
          ],
        ),
        const SizedBox(height: 18),
        SwapIn(
          key: ValueKey(trash),
          child: trash
              ? _Trash(work: work, now: now, onPick: work.showHistory)
              : _Versions(work: work, live: live, now: now),
        ),
      ],
    );
  }
}

/// Two or more names side by side, the one shown on a thumb that slides.
class _Tabs extends StatelessWidget {
  const _Tabs(this.names, {required this.at, required this.onPick});
  final List<String> names;
  final int at;
  final void Function(int) onPick;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final width = MediaQuery.textScalerOf(context).scale(96);
    return Container(
      padding: const EdgeInsets.all(3),
      decoration: BoxDecoration(
        color: palette.card,
        borderRadius: BorderRadius.circular(Corner.pill),
        border: Border.all(color: palette.line),
      ),
      child: Stack(
        children: [
          Positioned.fill(
            child: AnimatedAlign(
              alignment: Alignment(-1 + 2 * at / (names.length - 1), 0),
              duration: MediaQuery.disableAnimationsOf(context)
                  ? Duration.zero
                  : Motion.slide,
              curve: Motion.over,
              child: Container(
                width: width,
                decoration: BoxDecoration(
                  color: palette.cardHi,
                  borderRadius: BorderRadius.circular(Corner.pill),
                  border: Border.all(color: palette.line2),
                ),
              ),
            ),
          ),
          Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              for (final (i, name) in names.indexed)
                Pressable(
                  label: name,
                  selected: i == at,
                  radius: Corner.pill,
                  onPress: () => onPick(i),
                  child: Container(
                    width: width,
                    constraints: const BoxConstraints(minHeight: 30),
                    alignment: Alignment.center,
                    child: Text(
                      name,
                      style: Type.note.copyWith(
                        fontWeight: i == at ? FontWeight.w600 : null,
                        color: i == at ? palette.fg : palette.fg2,
                      ),
                    ),
                  ),
                ),
            ],
          ),
        ],
      ),
    );
  }
}

/// Words where there is nothing to show, with what to do.
class _Message extends StatelessWidget {
  const _Message(this.title, this.details, {this.action});
  final String title;
  final String details;
  final Widget? action;

  @override
  Widget build(BuildContext context) => Glass(
    radius: Corner.mainCard,
    padding: const EdgeInsets.fromLTRB(24, 22, 24, 22),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(title, style: Type.headline),
        const SizedBox(height: 4),
        SizedBox(
          width: double.infinity,
          child: Text(
            details,
            style: TextStyle(color: Look.of(context).palette.fg2),
          ),
        ),
        if (action case final action?) ...[const SizedBox(height: 14), action],
      ],
    ),
  );
}

class _Versions extends StatefulWidget {
  const _Versions({required this.work, required this.live, required this.now});
  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<_Versions> createState() => _VersionsState();
}

class _VersionsState extends State<_Versions> {
  /// The id of the Version picked; the newest, whichever that is, if none.
  String? _version;

  Work get _work => widget.work;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_work.history, _work.operations]),
    builder: (context, _) {
      final picked = _work.history;
      final find = WordButton(
        'Find a file',
        main: true,
        radius: Corner.pill,
        height: 36,
        onPress: () => _work.go(Section.search),
      );
      final file = picked.file;
      if (picked.id == null) {
        return _Message(
          'Pick a file to see its versions',
          'FriDrive keeps a version each time a file is saved. Find a file, '
              'then press the number of its versions.',
          action: find,
        );
      }
      if (picked.gone) {
        return _Message(
          'This file is no longer in your library',
          'It was removed for good, so nothing is left to restore.',
          action: find,
        );
      }
      if (file == null) {
        return picked.failure == null
            ? const _Message('Reading the versions…', '')
            : _Message(
                'FriDrive did not give the versions',
                'It may be busy, or just have stopped.',
                action: WordButton(
                  'Try again',
                  main: true,
                  radius: Corner.pill,
                  height: 36,
                  onPress: picked.refresh,
                ),
              );
      }
      if (file.versions.isEmpty) {
        return _Message(
          '${nameOf(file.path)} has no version yet',
          'One is kept once FriDrive has read the file whole.',
          action: find,
        );
      }
      return _card(context, file);
    },
  );

  Widget _card(BuildContext context, FileVersions file) {
    final palette = Look.of(context).palette;
    final path = file.onDisk ?? file.path;
    final versions = file.versions;
    final last = versions.length - 1;
    var at = versions.indexWhere((v) => v.id == _version);
    if (at < 0) at = last;
    final version = versions[at];
    final names = Names(widget.live);
    final can = Possible(file, widget.live);
    final busy = _work.operations.busy(file.id);
    final current = version.id == can.current;
    String roughly(int at) => moment(versions[at].recordedMs, widget.now);
    // To the second where the one before or after it was saved in the same
    // minute.
    String when(int at) => moment(
      versions[at].recordedMs,
      widget.now,
      exact:
          (at > 0 && roughly(at - 1) == roughly(at)) ||
          (at < last && roughly(at + 1) == roughly(at)),
    );

    final restore = busy || !can.restore(version)
        ? null
        : () async {
            final worked = await _work.restore(file, version, when(at));
            // What was brought back is the newest then.
            if (worked && mounted && _version == version.id) {
              setState(() => _version = null);
            }
          };
    final note = Type.note.copyWith(color: palette.fg2);
    final holders = names.all(version.stores ?? const {});
    return Glass(
      radius: Corner.mainCard,
      padding: const EdgeInsets.fromLTRB(24, 20, 24, 22),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              _Tile(path),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      nameOf(path),
                      style: const TextStyle(
                        fontSize: 16,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                    Text(
                      [
                        'In ${folderNameOf(path)}',
                        // Another file took its name on another Device.
                        if (path.display != file.path.display)
                          'called ${nameOf(file.path)} in your library',
                        if (file.trashedMs case final ms?)
                          'in the Trash since ${mid(moment(ms, widget.now))}'
                        else if (file.onDisk == null &&
                            Possible.known(versions.last))
                          'not on this device',
                      ].join(', '),
                      style: note,
                    ),
                  ],
                ),
              ),
              const SizedBox(width: 12),
              Pressable(
                label: 'Pick another file',
                radius: 16,
                onPress: () => _work.go(Section.search),
                child: Container(
                  width: 32,
                  height: 32,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: palette.card,
                    border: Border.all(color: palette.line),
                  ),
                  child: Center(
                    child: ShapeIcon(
                      Shapes.search,
                      size: 15,
                      color: palette.fg,
                    ),
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: 22),
          TimeLine(
            key: ValueKey(file.id),
            versions: versions,
            at: at,
            now: widget.now,
            words: (at) =>
                '${when(at)}, version ${at + 1} of ${versions.length}'
                '${at == last ? ', the newest' : ''}',
            onPick: (at) =>
                setState(() => _version = at == last ? null : versions[at].id),
            onEnter: () => restore?.call(),
          ),
          const SizedBox(height: 22),
          _Beside(
            sheet: Container(
              width: 220,
              height: 150,
              decoration: BoxDecoration(
                color: palette.card,
                borderRadius: BorderRadius.circular(12),
              ),
              child: Center(child: Sheet(version.path, width: 84)),
            ),
            details: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(when(at), style: Type.headline),
                if (version.device case final device?) ...[
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      ShapeIcon(Shapes.devices, size: 16, color: palette.fg2),
                      const SizedBox(width: 8),
                      Flexible(
                        child: Text(
                          names.savedOn(device),
                          style: TextStyle(color: palette.fg2),
                        ),
                      ),
                    ],
                  ),
                ],
                const SizedBox(height: 10),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    for (final change in changes(versions, at))
                      Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 12,
                          vertical: 5,
                        ),
                        decoration: BoxDecoration(
                          color: palette.accentSoft,
                          borderRadius: BorderRadius.circular(16),
                        ),
                        child: Text(change, style: Type.note),
                      ),
                  ],
                ),
                if (holders.isNotEmpty) ...[
                  const SizedBox(height: 10),
                  Text('Kept on $holders.', style: note),
                ],
              ],
            ),
            actions: [
              WordButton(
                current
                    ? 'Current'
                    : at == last && can.trashed
                    ? 'Put back'
                    : 'Restore',
                label: current
                    ? 'Current'
                    : '${at == last && can.trashed ? 'Put back' : 'Restore'} '
                          'the version of ${mid(when(at))}',
                keys: '↵',
                main: true,
                radius: Corner.pill,
                height: 36,
                onPress: restore,
              ),
              if (can.copy(version))
                WordButton(
                  'Get a copy',
                  label: 'Get a copy of the version of ${mid(when(at))}',
                  radius: Corner.pill,
                  height: 36,
                  onPress: busy ? null : () => _work.copy(file, version),
                ),
            ],
          ),
          const SizedBox(height: 16),
          Text(_says(file, version, can, current: current), style: note),
        ],
      ),
    );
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
    if (current) return beside;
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
        : 'Restoring adds this one on top as a new version. What the file is '
              'now is kept too, so it can be undone. $beside';
  }
}

/// What tells the Version at [at] from the one before it.
List<String> changes(List<VersionEntry> versions, int at) {
  final version = versions[at];
  if (at == 0) return ['First version, ${sized(version.size)}'];
  final before = versions[at - 1];
  final more = version.size - before.size;
  final sameName = nameOf(before.path) == nameOf(version.path);
  return [
    more == 0
        ? '${sized(version.size)}, the same size'
        : '${sized(version.size)}, ${sized(more.abs())} '
              '${more > 0 ? 'more' : 'less'}',
    if (!sameName)
      'Renamed from ${nameOf(before.path)}'
    else if (before.path.display != version.path.display)
      'Moved from ${folderNameOf(before.path)}',
  ];
}

/// The ending of a File's name on a small tile.
class _Tile extends StatelessWidget {
  const _Tile(this.path);
  final WirePath path;

  @override
  Widget build(BuildContext context) {
    final name = nameOf(path);
    final dot = name.lastIndexOf('.');
    final ending = dot <= 0 ? '' : name.substring(dot + 1).toUpperCase();
    return ExcludeSemantics(
      child: Container(
        width: 30,
        height: 36,
        padding: const EdgeInsets.fromLTRB(2, 0, 2, 4),
        alignment: Alignment.bottomCenter,
        decoration: BoxDecoration(
          color: Look.of(context).palette.accentBg,
          borderRadius: BorderRadius.circular(6),
        ),
        child: ending.length > 5
            ? null
            : FittedBox(
                child: Text(
                  ending,
                  style: const TextStyle(
                    fontSize: 9,
                    fontWeight: FontWeight.w700,
                    color: Color(0xFFFFFFFF),
                  ),
                ),
              ),
      ),
    );
  }
}

/// The sheet, what is told of it and what to do, in a row, or under each
/// other where there is no room.
class _Beside extends StatelessWidget {
  const _Beside({
    required this.sheet,
    required this.details,
    required this.actions,
  });

  final Widget sheet;
  final Widget details;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, room) {
      final scaler = MediaQuery.textScalerOf(context);
      final buttons = Wrap(spacing: 8, runSpacing: 8, children: actions);
      if (room.maxWidth < 220 + scaler.scale(420)) {
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (room.maxWidth >= 220 + 24 + scaler.scale(220))
              Row(
                children: [
                  sheet,
                  const SizedBox(width: 24),
                  Expanded(child: details),
                ],
              )
            else
              details,
            const SizedBox(height: 16),
            buttons,
          ],
        );
      }
      return Row(
        children: [
          sheet,
          const SizedBox(width: 24),
          Expanded(child: details),
          const SizedBox(width: 24),
          buttons,
        ],
      );
    },
  );
}

class _Trash extends StatefulWidget {
  const _Trash({required this.work, required this.now, required this.onPick});
  final Work work;
  final DateTime now;
  final void Function(String file) onPick;

  @override
  State<_Trash> createState() => _TrashState();
}

class _TrashState extends State<_Trash> {
  @override
  void initState() {
    super.initState();
    // Once this is built, as it tells those that listen.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) widget.work.trash.refresh();
    });
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([widget.work.trash, widget.work.operations]),
    builder: (context, _) {
      final trash = widget.work.trash;
      final files = trash.files;
      final again = WordButton(
        'Try again',
        main: true,
        radius: Corner.pill,
        height: 36,
        onPress: trash.refresh,
      );
      if (files.isEmpty) {
        return switch (trash) {
          _ when trash.failure != null => _Message(
            'FriDrive did not say what is in the Trash',
            'It may be busy, or just have stopped.',
            action: again,
          ),
          _ when trash.answered == null => const _Message(
            'Looking in the Trash…',
            '',
          ),
          _ when !trash.knowsTrash => const _Message(
            'The Trash cannot be shown',
            'FriDrive on this device is older than this app. Update it, or '
                'restart it if it was just updated.',
          ),
          _ => const _Message(
            'The Trash is empty',
            'A file you delete is listed here, and can be put back.',
          ),
        };
      }
      return LayoutBuilder(
        builder: (context, room) {
          const gap = 14.0;
          final least = MediaQuery.textScalerOf(context)
              .scale(150)
              .clamp(150, 260);
          final columns = max(1, (room.maxWidth + gap) ~/ (least + gap));
          final each = (room.maxWidth - gap * (columns - 1)) / columns;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Wrap(
                spacing: gap,
                runSpacing: gap,
                children: [
                  for (final file in files)
                    SizedBox(
                      key: ValueKey(file.id),
                      width: each,
                      child: _Thrown(
                        file,
                        now: widget.now,
                        onPick: () => widget.onPick(file.id),
                        // Its contents are on another Device or place: its
                        // history says how to get them.
                        onPutBack:
                            file.placeholder ||
                                widget.work.operations.busy(file.id)
                            ? null
                            : () => widget.work.putBack(file.id, file.path),
                      ),
                    ),
                ],
              ),
              if (trash.more || trash.failure != null) ...[
                const SizedBox(height: 14),
                trash.failure != null
                    ? again
                    : WordButton(
                        trash.reading ? 'Reading…' : 'Show more',
                        label: 'Show more files in the Trash',
                        radius: Corner.pill,
                        height: 36,
                        onPress: trash.showMore,
                      ),
              ],
            ],
          );
        },
      );
    },
  );
}

class _Thrown extends StatelessWidget {
  const _Thrown(
    this.file, {
    required this.now,
    required this.onPick,
    required this.onPutBack,
  });

  final FileEntry file;
  final DateTime now;
  final VoidCallback onPick;
  final VoidCallback? onPutBack;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final name = nameOf(file.path);
    final since = 'Deleted ${mid(shortDay(file.trashedMs!, now))}';
    return Stack(
      children: [
        Pressable(
          label: '$name, in ${folderNameOf(file.path)}, $since',
          radius: 16,
          onPress: onPick,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Container(
                height: 130,
                decoration: BoxDecoration(
                  color: palette.card,
                  borderRadius: BorderRadius.circular(16),
                  border: Border.all(color: palette.line),
                ),
                child: Center(child: Sheet(file.path, width: 70)),
              ),
              const SizedBox(height: 6),
              Text(
                name,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: Type.note.copyWith(fontWeight: FontWeight.w500),
              ),
              Text(
                file.placeholder ? '$since · Not here' : since,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: Type.smallest.copyWith(
                  fontSize: 11.5,
                  color: palette.fg3,
                ),
              ),
            ],
          ),
        ),
        if (onPutBack case final putBack?)
          Positioned(
            right: 8,
            top: 130 - 8 - 30,
            child: Pressable(
              label: 'Put back $name',
              radius: 15,
              onPress: putBack,
              child: Container(
                width: 30,
                height: 30,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: palette.accentBg,
                ),
                child: Center(
                  child: ShapeIcon(
                    Shapes.back,
                    size: 14,
                    color: const Color(0xFFFFFFFF),
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }
}
