import 'dart:math';

import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/surface.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'time_line.dart';
import 'work.dart';

/// Words where there is nothing to show, with what to do.
class _Message extends StatelessWidget {
  const _Message(this.title, this.details, {this.action});
  final String title;
  final String details;
  final Widget? action;

  @override
  Widget build(BuildContext context) => Surface(
    radius: Corner.panel,
    padding: const EdgeInsets.fromLTRB(24, 22, 24, 22),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(title, style: Type.title),
        const SizedBox(height: 4),
        SizedBox(
          width: double.infinity,
          child: Text(
            details,
            style: TextStyle(color: Look.of(context).palette.muted),
          ),
        ),
        if (action case final action?) ...[const SizedBox(height: 14), action],
      ],
    ),
  );
}

/// The Versions of the File picked, on a line of time.
class VersionsCard extends StatefulWidget {
  const VersionsCard({
    super.key,
    required this.work,
    required this.live,
    required this.now,
  });
  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<VersionsCard> createState() => _VersionsCardState();
}

class _VersionsCardState extends State<VersionsCard> {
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
        onPress: () => _work.showFiles(FilesView.library),
      );
      final file = picked.file;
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
    final note = Type.small.copyWith(color: palette.muted);
    final holders = names.all(version.stores ?? const {});
    return Surface(
      radius: Corner.panel,
      padding: const EdgeInsets.fromLTRB(24, 20, 24, 22),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(nameOf(path), style: Type.title),
              const SizedBox(height: 2),
              Text(
                [
                  'In ${folderNameOf(path)}',
                  // Another file took its name on another Device.
                  if (path.display != file.path.display)
                    'called ${nameOf(file.path)} in your library',
                  if (file.trashedMs case final ms?)
                    'in the Trash since ${mid(moment(ms, widget.now))}'
                  else if (file.onDisk == null && Possible.known(versions.last))
                    'not on this device',
                ].join(', '),
                style: note,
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
              height: 176,
              decoration: BoxDecoration(
                color: palette.well,
                borderRadius: BorderRadius.circular(12),
              ),
              child: Center(child: Sheet(version.path, width: 104)),
            ),
            details: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(when(at), style: Type.title),
                if (version.device case final device?) ...[
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      ShapeIcon(Shapes.device, size: 16, color: palette.muted),
                      const SizedBox(width: 8),
                      Flexible(
                        child: Text(
                          names.savedOn(device),
                          style: TextStyle(color: palette.muted),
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
                          borderRadius: BorderRadius.circular(Corner.pill),
                        ),
                        child: Text(change, style: Type.small),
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
                keys: 'Enter',
                main: true,
                onPress: restore,
              ),
              if (can.copy(version))
                WordButton(
                  'Get a copy',
                  label: 'Get a copy of the version of ${mid(when(at))}',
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

/// The Files in the Trash.
class TrashList extends StatefulWidget {
  const TrashList({super.key, required this.work, required this.now});
  final Work work;
  final DateTime now;

  @override
  State<TrashList> createState() => _TrashListState();
}

class _TrashListState extends State<TrashList> {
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
      final again = WordButton('Try again', main: true, onPress: trash.refresh);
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
                        onPick: () => widget.work.showHistory(file.id),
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
                  color: palette.well,
                  borderRadius: BorderRadius.circular(16),
                  border: Border.all(color: palette.panelEdge),
                ),
                child: Center(child: Sheet(file.path, width: 70)),
              ),
              const SizedBox(height: 6),
              Text(
                name,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: Type.small.copyWith(fontWeight: FontWeight.w500),
              ),
              Text(
                file.placeholder ? '$since · Not here' : since,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: Type.tiny.copyWith(color: palette.muted),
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
                  color: palette.accent,
                ),
                child: Center(
                  child: ShapeIcon(
                    Shapes.back,
                    size: 14,
                    color: palette.onAccent,
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }
}
