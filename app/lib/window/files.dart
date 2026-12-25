/// The Files a search finds, the one picked, and the questions waiting, as
/// the window keeps them while they are read, and read again as the Library
/// changes.
library;

import 'dart:async';
import 'dart:math';

import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';

/// Something the Agent is asked for one at a time, in turn: what changed
/// while an answer was on its way is asked for once it came.
abstract class _Asked extends ChangeNotifier {
  _Asked(this._calls);
  final AgentCalls _calls;
  var _reading = false;
  var _again = false;
  var _disposed = false;

  /// Why the last answer did not come, if it did not.
  AgentFailure? get failure => _failure;
  AgentFailure? _failure;

  bool get reading => _reading;

  /// Asks, and takes the answer if it is still wanted by then.
  Future<void> _read();

  Future<void> _load() async {
    _again = true;
    final reading = _reading;
    _reading = true;
    // What is asked for changed, though the answer is still on its way.
    _told();
    if (reading) return;
    while (_again && !_disposed) {
      _again = false;
      try {
        await _read();
        _failure = null;
      } on AgentFailure catch (why) {
        _failure = why;
      }
    }
    _reading = false;
    _told();
  }

  void _told() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}

/// The Files whose path holds what was typed, those in the Trash last; or,
/// [onlyTrash], all of those in the Trash.
class Found extends _Asked {
  Found(super._calls, {this.onlyTrash = false});
  final bool onlyTrash;

  static const page = 60;

  /// What is looked for now.
  String get query => _query;
  var _query = '';

  /// What [files] answer; null while nothing has been answered.
  String? get answered => _answered;
  String? _answered;

  /// Whether [files] are those for [query].
  bool get current => _answered == _query;

  List<FileEntry> get files => _files;
  var _files = const <FileEntry>[];

  /// Where the next page starts: in the Trash, after this.
  (bool, String?)? _next;
  var _more = false;

  bool get more => _next != null;

  /// Whether the Agent can list the Trash, as far as known.
  bool get knowsTrash => _knowsTrash;
  var _knowsTrash = true;

  void ask(String typed) {
    final query = typed.trim();
    if (query == _query) return;
    _query = query;
    unawaited(_load());
  }

  void showMore() {
    _more = true;
    unawaited(_load());
  }

  /// Reads those shown again.
  void refresh() => unawaited(_load());

  @override
  Future<void> _read() async {
    final query = _query;
    final same = query == _answered;
    // Goes on where the last page ended, or from the start after a failure,
    // as that place may be gone.
    final goesOn = _more && same && _next != null && _failure == null;
    final count = _files.length + (_more ? page : 0);
    _more = false;
    if (query.isEmpty && !onlyTrash) {
      _take(query, const [], null);
      return;
    }
    // One that moved while the pages were read is kept as given last.
    final files = {
      if (goesOn)
        for (final file in _files) file.id: file,
    };
    final wanted = same ? max(page, count) : page;
    var next = goesOn ? _next : (onlyTrash, null);
    while (next != null && files.length < wanted) {
      final (trashed, after) = next;
      final got = await _calls.files(
        query: query,
        after: after,
        limit: min(1000, max(page, wanted - files.length)),
        trashed: trashed,
      );
      // Typed on meanwhile.
      if (query != _query) return;
      for (final file in got.files) {
        // An Agent that knows no Trash lists the others again.
        if (trashed && file.trashedMs == null) continue;
        files
          ..remove(file.id)
          ..[file.id] = file;
      }
      final knows = !trashed || got.files.every((f) => f.trashedMs != null);
      if (trashed) _knowsTrash = knows;
      next = switch (got.next) {
        final after? when knows => (trashed, after),
        _ when !trashed => (true, null),
        _ => null,
      };
    }
    _take(query, files.values.toList(), next);
  }

  void _take(String query, List<FileEntry> files, (bool, String?)? next) {
    _answered = query;
    _files = files;
    _next = next;
    _told();
  }
}

/// The field over Files: what is typed to search for, kept while other
/// sections are shown.
class FileSearch {
  final text = TextEditingController();
  final focus = FocusNode();

  /// Told of the keys pressed in the field, while results are shown.
  FocusOnKeyEventCallback? onKey;

  void dispose() {
    text.dispose();
    focus.dispose();
  }
}

/// One File with its Versions, by its id: it stays the same one when it is
/// renamed or deleted, on whichever Device.
class Picked extends _Asked {
  Picked(super._calls);

  String? get id => _id;
  String? _id;

  /// As last read; null until it was.
  FileVersions? get file => _file;
  FileVersions? _file;

  /// Whether the Library no longer has it.
  bool get gone => switch (failure) {
    Refused(:final error) => error.reason == Reason.noSuchFile,
    _ => false,
  };

  void pick(String? id) {
    if (id == _id) return;
    _id = id;
    _file = null;
    _failure = null;
    unawaited(_load());
  }

  void refresh() {
    if (_id != null) unawaited(_load());
  }

  @override
  Future<void> _read() async {
    final id = _id;
    if (id == null) return;
    try {
      final file = await _calls.versions(id);
      if (id == _id) _file = file;
    } on AgentFailure {
      if (id != _id) return;
      rethrow;
    }
  }
}

/// How a question is.
enum Asking {
  waiting,

  /// Answered here.
  answered,

  /// No longer waiting, though not answered here: answered elsewhere, or a
  /// File of it is gone.
  settled,
}

/// The questions waiting, those found first first, and the one shown. One
/// that is settled keeps its place until [open] is called again, and the one
/// shown stays shown until the person goes on.
class Questions extends _Asked {
  Questions(super._calls) : first = Picked(_calls), found = Picked(_calls);

  /// The Files of the one shown: the one there first, and the one found
  /// second.
  final Picked first;
  final Picked found;

  static const page = 200;

  List<(SamePath, Asking)> get all => _all;
  var _all = <(SamePath, Asking)>[];

  /// Whether they were read.
  bool get known => _known;
  var _known = false;

  /// Whether there are more than were read.
  bool get more => _more;
  var _more = false;

  /// Where the one shown is in [all]; -1 if none is.
  int get at => _all.indexWhere((q) => q.$1.id == _shown);
  String? _shown;

  /// Forgets those settled, and reads the others again.
  void open() {
    _all = [..._all.where((q) => q.$2 == Asking.waiting)];
    if (at < 0) _show(0);
    refresh();
  }

  void refresh() {
    unawaited(_load());
    first.refresh();
    found.refresh();
  }

  void show(int at) {
    _show(at);
    _told();
  }

  /// Shows the next one waiting, or else the first, or else none.
  void next() => show(_nextOf(at));

  int _nextOf(int at) {
    bool waits((SamePath, Asking) q) => q.$2 == Asking.waiting;
    final after = _all.indexWhere(waits, at + 1);
    return after < 0 ? _all.indexWhere(waits) : after;
  }

  /// The question [id] waits no more. Where it was answered here, the next is
  /// shown in its place.
  void settle(String id, Asking how) {
    final place = _all.indexWhere((q) => q.$1.id == id);
    if (place < 0) return;
    _all[place] = (_all[place].$1, how);
    if (how == Asking.answered && place == at) _show(_nextOf(place));
    _told();
  }

  void _show(int at) {
    final question = at < 0 || at >= _all.length ? null : _all[at].$1;
    _shown = question?.id;
    first.pick(question?.thereFirstFile);
    found.pick(question?.id);
    if (_more && at + 5 >= _all.length) unawaited(_load());
  }

  @override
  Future<void> _read() async {
    final wanted = page + max(0, at);
    final read = <String, SamePath>{};
    String? after;
    do {
      final got = await _calls.review(after: after, limit: page);
      for (final question in got.questions) {
        read[question.id] = question;
      }
      after = got.next;
    } while (after != null && read.length < wanted);
    _more = after != null;
    final last = read.values.lastOrNull;
    // One further on than was read may well wait still.
    bool past(SamePath q) =>
        _more &&
        last != null &&
        (q.askedMs > last.askedMs ||
            q.askedMs == last.askedMs && q.id.compareTo(last.id) > 0);
    _all = [
      for (final (question, how) in _all)
        switch (read.remove(question.id)) {
          // Answered here since this was asked for.
          _ when how == Asking.answered => (question, how),
          final again? => (again, Asking.waiting),
          null when past(question) => (question, how),
          null => (question, Asking.settled),
        },
      for (final question in read.values) (question, Asking.waiting),
    ];
    if (!_known || at < 0) _show(_nextOf(-1));
    _known = true;
  }

  @override
  void dispose() {
    first.dispose();
    found.dispose();
    super.dispose();
  }
}
