/// What the person asked for that takes a while or can go wrong: restoring a
/// Version, getting a copy, opening a File. Kept above the window's sections,
/// so that each goes on, and says how it ended, whichever one is shown.
library;

import 'dart:async';

import 'package:flutter/foundation.dart';

import '../agent/connection.dart';
import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../desktop/desktop.dart';
import 'file_parts.dart';
import 'files.dart';
import 'notice.dart';

enum Stage { going, done, failed }

/// One thing asked for, and how it goes.
class Told {
  Told._(this.file, this.text);

  /// What [next] is called where it takes back what was done.
  static const undo = 'Undo';

  /// The id of the File it is about.
  final String? file;
  Stage stage = Stage.going;
  String text;
  List<String> details = const [];

  /// How much is done, from 0 to 1, where known.
  double? done;

  /// Stops it, while it can be.
  VoidCallback? cancel;

  /// What can be done next, once it ended.
  (String, VoidCallback)? next;

  /// How many had ended once it had.
  var _ended = 0;

  /// Whether it may go by itself: it is done, and nothing more is said of it
  /// or can be done with it.
  bool get passes => stage == Stage.done && next == null && details.isEmpty;
}

class Operations extends ChangeNotifier {
  Operations(
    this._calls,
    this._desktop,
    this._state, {
    required this.onEnded,
    required this.showHistory,
  });

  final AgentCalls _calls;
  final Desktop _desktop;
  final AgentState Function() _state;

  /// Told when something may have changed a File.
  final VoidCallback onEnded;

  /// Shows the Versions of a File.
  final void Function(String file) showHistory;

  /// Those going on, and how those before ended until that was put away, or
  /// went by itself ([Told.passes]).
  List<Told> get told => List.unmodifiable(_told);
  final _told = <Told>[];
  var _disposed = false;

  /// Whether something is being done to this File.
  bool busy(String file) =>
      _told.any((t) => t.file == file && t.stage == Stage.going);

  var _ended = 0;

  /// What [undo] takes back: of those that can be, the one that ended last,
  /// whichever was asked for first.
  Told? get last {
    Told? last;
    for (final told in _told) {
      if (told.next?.$1 == Told.undo && told._ended > (last?._ended ?? 0)) {
        last = told;
      }
    }
    return last;
  }

  /// Takes back the last thing done, where that can be.
  void undo() => last?.next?.$2();

  void putAway(Told told) {
    _told.remove(told);
    _changed();
  }

  /// Brings back [version] of the File [file], or its newest if none, which
  /// is at [path] on this Device, or was there before it went to the Trash.
  /// [asWhat] says what it becomes. Gives whether it is known to have worked.
  Future<bool> restore(
    String file,
    WirePath path,
    String? version, {
    required String asWhat,
  }) => _restore(file, path, version, 'Restored $asWhat');

  Future<bool> _restore(
    String file,
    WirePath path,
    String? version,
    String done, {
    bool undoes = false,
    String? newest,
  }) async {
    if (busy(file)) return false;
    final name = nameOf(path);
    final told = _begin(file, undoes ? 'Undoing…' : 'Restoring $name…');
    try {
      final operation = await _calls.start('restore', {
        'file': path.json,
        // Never another File that took its path since.
        'id': file,
        // Never over what was saved since.
        'newest': ?newest,
        // The last one by any time there is.
        if (version == null) 'at_ms': 1 << 52 else 'version': version,
      });
      final restored = _readAs(await operation.ended, Restored.fromJson);
      _end(
        told,
        Stage.done,
        restored.alreadyNewest &&
                !restored.putBack &&
                !restored.wasGone &&
                restored.replaced == null
            ? '$name is like this already'
            : done,
        next: switch ((restored.replaced, restored.newest)) {
          (final before?, final newest?) when !undoes && !restored.putBack => (
            Told.undo,
            () => _restore(
              file,
              restored.path,
              before,
              'Undone: $name is as it was before',
              undoes: true,
              newest: newest,
            ),
          ),
          _ => null,
        },
      );
      return true;
    } on Refused catch (why) {
      _end(
        told,
        Stage.failed,
        undoes ? '$name was not changed back' : '$name was not restored',
        details: _whyNot(why.error),
        next: switch (why.error.reason) {
          Reason.changedSince ||
          Reason.fileNotThere => ('Show versions', () => showHistory(file)),
          _ => null,
        },
      );
    } on AgentFailure {
      _end(
        told,
        Stage.failed,
        'FriDrive stopped answering while it restored $name',
        details: const [
          'It may have been restored all the same. Its versions say so once '
              'FriDrive answers again.',
        ],
      );
    }
    return false;
  }

  /// Writes a copy of [version] of the File [file] beside the File at
  /// [beside], or among the downloads when it is not on this Device. The copy
  /// is named after [name], and after its time if [dated], and never takes the
  /// place of anything.
  Future<void> copy(
    String file,
    WirePath name,
    VersionEntry version, {
    WirePath? beside,
    bool dated = false,
  }) async {
    if (busy(file)) return;
    final shown = nameOf(name);
    final told = _begin(file, 'Getting a copy of $shown…');
    Operation? operation;
    WirePath? asked;
    var stop = false;
    void cancel() {
      stop = true;
      told.cancel = null;
      told.text = 'Stopping…';
      _changed();
      // Not asked twice: it ends as it ends.
      operation?.cancel().then((_) {}, onError: (_) {});
    }

    told.cancel = cancel;
    try {
      final folder = beside == null
          ? _desktop.downloads.bytes
          : folderOf(beside.bytes);
      for (final to in copyNames(
        name,
        folder: folder,
        mark: dated
            ? DateTime.fromMillisecondsSinceEpoch(version.recordedMs)
            : null,
      )) {
        if (taken(to)) continue;
        if (stop) throw const _Stopped();
        asked = to;
        final started = operation = await _calls.start('get', {
          'id': file,
          'version': version.id,
          'to': to.json,
        });
        if (stop) unawaited(started.cancel().then((_) {}, onError: (_) {}));
        void follow() {
          final now = started.progress.value;
          if (told.stage != Stage.going || stop || now == null) return;
          final total = now.total ?? 0;
          told
            ..text = switch (now.step) {
              Step.downloading =>
                'Fetching $shown from another device or place…',
              _ => 'Getting a copy of $shown…',
            }
            ..done = total > 0 && now.done != null
                ? (now.done! / total).clamp(0, 1)
                : null;
          _changed();
        }

        started.progress.addListener(follow);
        try {
          await started.ended;
        } on Refused catch (why) {
          if (why.error.reason == Reason.alreadyExists) continue;
          rethrow;
        } finally {
          started.progress.removeListener(follow);
        }
        _end(
          told,
          Stage.done,
          'Copied as ${nameOf(to)}',
          details: ['In ${folderNameOf(to)}'],
          next: ('Show', () => show(to)),
        );
        return;
      }
      _end(
        told,
        Stage.failed,
        'No copy of $shown was made',
        details: const ['There are too many copies of it there already.'],
      );
    } on _Stopped {
      _end(told, Stage.done, 'Stopped. No copy was made.');
    } on Refused catch (why) {
      why.error.reason == Reason.cancelled
          ? _end(told, Stage.done, 'Stopped. No copy was made.')
          : _end(
              told,
              Stage.failed,
              'No copy of $shown was made',
              details: _whyNot(why.error, holders: version.stores),
            );
    } on AgentFailure {
      _end(
        told,
        Stage.failed,
        'FriDrive stopped answering while it copied $shown',
        details: [
          if (asked case final to?)
            'The copy may be there all the same, as ${nameOf(to)} in '
                '${folderNameOf(to)}. Look there before you try again.',
        ],
      );
    }
  }

  /// What [busy] tells the answering of [question] by. Not its File's own id,
  /// which may be copied meanwhile.
  String about(SamePath question) => 'the question ${question.id}';

  /// Answers [question] with one File, or else two. Gives how the question
  /// is then, or null when it waits still, as far as known.
  Future<Asking?> answer(SamePath question, {required bool oneFile}) async {
    final about = this.about(question);
    if (busy(about)) return null;
    final name = nameOf(question.path);
    final told = _begin(about, 'Answering about $name…');
    try {
      final answered = await _calls.answer(question, oneFile: oneFile);
      _end(
        told,
        Stage.done,
        oneFile ? 'One file now: ${nameOf(answered.path)}' : 'Two files now',
        details: [
          if (oneFile)
            'It has the versions of both.'
          else if (answered.path.display != question.path.display)
            'The one found second is listed as ${nameOf(answered.path)}.'
          else
            'Both keep the names they have.',
        ],
        next: ('Show versions', () => showHistory(answered.file)),
      );
      return Asking.answered;
    } on Refused catch (why) {
      switch (why.error.reason) {
        case Reason.noSuchQuestion:
          _end(
            told,
            Stage.done,
            'The question about $name was settled already',
            details: const ['Your answer changed nothing.'],
          );
          return Asking.settled;
        case Reason.changedSince:
          _end(
            told,
            Stage.failed,
            '$name changed just now, so nothing was answered',
            details: const ['Look at the two files again, then answer.'],
          );
        default:
          _end(
            told,
            Stage.failed,
            'The question about $name was not answered',
            details: _whyNot(why.error),
          );
      }
    } on AgentFailure {
      _end(
        told,
        Stage.failed,
        'FriDrive stopped answering',
        details: [
          'It may have taken your answer about $name all the same. The '
              'question is gone then, once FriDrive answers again.',
        ],
      );
    }
    return null;
  }

  /// What [busy] tells what is done to the Device [key] by.
  static String device(String key) => 'the device $key';

  /// Lets in the Device [asking] with that very request, at the [cost] the
  /// person saw if there is any. Gives whether it is known to be in. [changed]
  /// is told when the cost is another by now. What it cost in the end, if
  /// another again, is told as [costs] says it.
  Future<bool> approve(
    JoinAsking asking, {
    Cost? cost,
    VoidCallback? changed,
    List<String> Function(Cost cost)? costs,
  }) => _toDevice(
    asking.device,
    () async {
      final operation = await _calls.start('approve', {
        'code': asking.code,
        'request': asking.id,
        'replacing': ?asking.replaces,
        'seen': ?cost?.seen,
      });
      final json = (await operation.ended)['cost'];
      if (cost == null || costs == null || json == null) return const [];
      final inTheEnd = Cost.fromJson(json as Json);
      if (!inTheEnd.asksAnew(cost)) return const [];
      return [
        'More changed until it was in, so this cost something else than '
            'shown:',
        ...costs(inTheEnd),
      ];
    },
    going: 'Letting the device in…',
    done: 'The device is in your library now',
    failed: 'The device was not let in',
    changed: changed,
  );

  Future<bool> refuse(JoinAsking asking) => _toDevice(
    asking.device,
    () => _calls.refuse(asking),
    going: 'Turning the device away…',
    done: 'The device was turned away',
    failed: 'The device was not turned away',
  );

  /// Calls the Device [key], [before] until now, [name].
  Future<void> renameDevice(String key, String before, String name) =>
      _toDevice(
        key,
        () => _calls.renameDevice(key, name),
        going: 'Renaming $before…',
        done: '${capital(before)} is called $name now',
        failed: '${capital(before)} was not renamed',
      );

  /// Removes the Device [key], called [name], at the [cost] the person saw.
  /// [changed] is told when it is another by now.
  Future<void> removeDevice(
    String key,
    String name,
    Cost cost, {
    required VoidCallback changed,
  }) => _toDevice(
    key,
    () => _calls.removeDevice(key, cost),
    going: 'Removing $name…',
    done: '${capital(name)} is no longer in your library',
    failed: '${capital(name)} was not removed',
    changed: changed,
  );

  /// What [busy] tells that the Rule is being set by.
  static const rule = 'the rule';

  /// Sets [rule], to do what the person saw; whether it is known to be set.
  Future<bool> setRule(Rule asked, RuleEffect effect) => _doTo(
    rule,
    () => _calls.setRule(asked, effect),
    going: 'Saving the rule…',
    done: 'Saved: ${mid(ruleInWords(asked))}',
    failed: 'The rule was not saved',
  );

  /// What [busy] tells what is done to the Store [id] by.
  static String store(String id) => 'the place $id';

  /// Removes the Store [id], called [name], at the [cost] the person saw.
  /// [changed] is told when it is another by now.
  Future<void> removeStore(
    String id,
    String name,
    Cost cost, {
    required VoidCallback changed,
  }) => _doTo(
    store(id),
    () => _calls.removeStore(id, cost),
    going: 'Removing $name…',
    done: '${capital(name)} is no longer a place for copies',
    failed: '${capital(name)} was not removed',
    changed: changed,
  );

  Future<bool> _toDevice(
    String key,
    Future<Object?> Function() ask, {
    required String going,
    required String done,
    required String failed,
    VoidCallback? changed,
  }) => _doTo(
    device(key),
    ask,
    going: going,
    done: done,
    failed: failed,
    changed: changed,
  );

  /// What [ask] gives is said with [done], if it is lines. Whether it is
  /// known to have worked.
  Future<bool> _doTo(
    String about,
    Future<Object?> Function() ask, {
    required String going,
    required String done,
    required String failed,
    VoidCallback? changed,
  }) async {
    if (busy(about)) return false;
    final told = _begin(about, going);
    try {
      final more = await ask();
      _end(
        told,
        Stage.done,
        done,
        details: more is List<String> ? more : const [],
      );
      return true;
    } on Refused catch (why) {
      if (why.error.reason == Reason.changedSince && changed != null) {
        putAway(told);
        changed();
        return false;
      }
      _end(
        told,
        Stage.failed,
        failed,
        details: switch (why.error.reason) {
          Reason.noSuchDevice ||
          Reason.noSuchStore => const ['It is not in your library any more.'],
          Reason.noSuchJoinRequest => const [
            'It asks no more. It was let in or turned away elsewhere, or '
                'stopped asking.',
          ],
          Reason.changedSince => const [
            'What it does changed just now. Look at it again under Rules, '
                'then save it.',
          ],
          Reason.badName => const [
            'A name has 1 to 64 characters, all on one line.',
          ],
          Reason.joinFailed => [
            'Ask again from that device, with a new invite if it was used. '
                'FriDrive says: ${why.error.message}',
          ],
          _ => _whyNot(why.error),
        },
      );
    } on AgentFailure {
      _end(
        told,
        Stage.failed,
        'FriDrive stopped answering',
        details: const [
          'It may have been done all the same. This window shows it once '
              'FriDrive answers again.',
        ],
      );
    }
    return false;
  }

  /// Opens the file at [path] with the system's program for it.
  Future<void> open(WirePath path) async {
    final name = nameOf(path);
    final (text, details) = switch (await _desktop.open(path)) {
      Opened.yes => (null, ''),
      Opened.program => (
        '$name is not opened from here',
        'It is a program, or starts one. Your file manager can run it, if '
            'you trust it.',
      ),
      Opened.gone => (
        '$name is not there now',
        'It may just have been moved, renamed or deleted.',
      ),
      Opened.failed => (
        '$name could not be opened',
        'This system has no program for it, or it did not start.',
      ),
    };
    if (text == null) return;
    _say(text, details, next: ('Show in folder', () => show(path)));
  }

  /// Shows [path] in the file manager.
  Future<void> show(WirePath path) async {
    if (await _desktop.show(path)) return;
    _say(
      'No file manager could be opened',
      '${nameOf(path)} is in ${folderNameOf(path)}.',
    );
  }

  /// Tells that [text] is done.
  void tell(String text) => _end(_begin(null, text), Stage.done, text);

  void _say(String text, String details, {(String, VoidCallback)? next}) =>
      _end(
        _begin(null, text),
        Stage.failed,
        text,
        details: [details],
        next: next,
      );

  Told _begin(String? file, String text) {
    // How others ended has been seen, or is of less use than this.
    _told.removeWhere((t) => t.stage != Stage.going);
    final told = Told._(file, text);
    _told.add(told);
    _changed();
    return told;
  }

  void _end(
    Told told,
    Stage stage,
    String text, {
    List<String> details = const [],
    (String, VoidCallback)? next,
  }) {
    told
      ..stage = stage
      .._ended = ++_ended
      ..text = text
      ..details = details
      ..next = next
      ..cancel = null
      ..done = null;
    _changed();
    if (!_disposed && told.file != null) onEnded();
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }

  /// Why the Agent did not do it, and what to do.
  List<String> _whyNot(RpcError error, {Set<String>? holders}) => [
    ...switch (error.reason) {
      Reason.beingWritten || Reason.changedMeanwhile => const [
        'It is being written right now. Try again once that is over.',
      ],
      Reason.folderSkipped => const [
        'FriDrive no longer keeps the folder it is in, so what is there now '
            'is not saved and was left as it is. Get a copy of this version '
            'instead.',
      ],
      Reason.changedSince => const [
        'It was changed or deleted since, and that was left as it is. All its '
            'versions are kept.',
      ],
      Reason.fileNotThere => const [
        'Another file has its name now, or it was renamed or moved.',
      ],
      Reason.notInWatchedFolder => const [
        'It belongs in a folder that FriDrive does not keep on this device.',
      ],
      Reason.watchedFolderMissing => [
        'The folder ${error.path?.display ?? 'it is in'} is missing. If it '
            'is on a disk, connect it first.',
      ],
      Reason.diskMissing => const [
        'The disk it was on is not connected. Connect it first.',
      ],
      Reason.notTheListedFile => const [
        'Another file in your library has its name. Give the file on this '
            'device the name your library shows for it, then try again.',
      ],
      Reason.notAFile => const [
        'Something else is in its place on this device now.',
      ],
      Reason.noSuchFile ||
      Reason.noSuchVersion => const ['It is no longer in your library.'],
      Reason.notOnDevice => const [
        'This version is not on this device yet. Get a copy of it first.',
      ],
      Reason.cannotWrite ||
      Reason.notAFolder ||
      Reason.takesNoWrites ||
      Reason.cannotOpen => [
        'This device cannot write '
            '${error.path == null ? 'there' : 'to ${error.path!.display}'}. '
            'Check that there is room, and that you may write there.',
      ],
      Reason.unreachable || Reason.signedOut => _away(holders),
      Reason.watcherStopped => const [
        'FriDrive no longer notices changes to files here. Restart this '
            'device.',
      ],
      Reason.tooManyCalls => const ['FriDrive is busy. Try again shortly.'],
      Reason.noLibrary => const ['This device has no library.'],
      _ => ['FriDrive says: ${error.message}'],
    },
  ];

  /// What to do to reach a place that holds a Version, as far as known.
  List<String> _away(Set<String>? holders) {
    final said = <String>{};
    if (_state() case final Live live) {
      final names = Names(live);
      for (final store in live.status.stores) {
        if (holders != null && !holders.contains(store.id)) continue;
        final place = names.store(store);
        if (store.failing case final failing?) {
          said.add('It is on $place. ${remedy(failing, store)}');
        } else if (store.device case final device?
            when store.kind != StoreKind.proton) {
          said.add('It is on $place. Wake ${names.device(device)}.');
        }
      }
    }
    // Without its holders known, any place would be a guess.
    return holders == null || said.isEmpty
        ? const [
            'No place that holds it can be reached now. Wake your other '
                'devices, and connect your disks.',
          ]
        : said.toList();
  }
}

class _Stopped implements Exception {
  const _Stopped();
}

T _readAs<T>(Json result, T Function(Json) read) {
  try {
    return read(result);
  } on Object {
    throw const Disconnected('the Agent sent a reply this app cannot read');
  }
}
