/// The Files listed, the one picked, and the questions waiting, as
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

/// The Files whose path holds what is typed, all of them while nothing is,
/// those changed last first, and after a search those in the Trash; or,
/// [onlyTrash], those in the Trash alone; or, [onlyUnreached], those with a
/// Version out of reach, in the Trash or not. They are read a page at a time,
/// as far as they are looked at.
///
/// While the first of them are looked at, the list is as the Agent has it.
/// Further down, a change moves nothing from under the person: what is looked
/// at is read again in its place, wherever it belongs by then, and [newer]
/// says that there is something at the front that is not in the list.
class Found extends _Asked {
  Found(
    super._calls, {
    this.onlyTrash = false,
    this.onlyUnreached = false,
    this.page = 120,
    int Function()? holds,
  }) : _holds = holds ?? (() => 0);
  final bool onlyTrash;
  final bool onlyUnreached;
  final int page;

  /// How many Files there are now of those it lists while nothing is typed.
  final int Function() _holds;

  /// What is looked for now.
  String get query => _query;
  var _query = '';

  /// What [files] answer; null while nothing has been answered.
  String? get answered => _answered;
  String? _answered;

  /// Whether [files] are those for [query].
  bool get current => _answered == _query;

  List<FileEntry> get files => _files;
  var _files = <FileEntry>[];

  /// Where each is in [files], by its id.
  final _places = <String, int>{};
  int placeOf(String? id) => _places[id] ?? -1;

  /// Whether the Library no longer has the one listed as [id].
  bool gone(String id) => _gone.contains(id);
  final _gone = <String>{};

  /// Whether there is something that is not in the list: it changed later than
  /// the first of [files] had when the list was read; or there are more Files
  /// than there were, as one put back, or saved on another Device a while ago,
  /// comes in further down.
  /// While the first are looked at it is only on its way into the list.
  bool get newer =>
      _first > 0 && (_newer || (_query.isEmpty && current && _holds() > _held));
  var _newer = false;

  /// [_holds] when the list was read anew.
  var _held = 0;
  var _front = -1;

  /// Where the next page starts: in the Trash, after this.
  (bool, String?)? _next;
  bool get more => _next != null;

  /// How far down the list was scrolled when it was shown last.
  var offset = 0.0;

  /// The places looked at now, from the first to the last.
  var _first = 0;
  var _last = 0;

  /// Counts what may have changed a File, and those listed that were read
  /// since the last of that.
  var _changes = 0;
  final _sure = <String>{};

  /// Whether the list is to be read anew, and what is to be looked up of it:
  /// whether it still starts as it did.
  var _anew = true;
  var _unsureOfFront = false;

  void ask(String typed) {
    final query = typed.trim();
    if (query == _query && (_reading || _answered != null)) return;
    if (query != _query) offset = 0;
    _query = query;
    _first = _last = 0;
    _anew = true;
    unawaited(_load());
  }

  /// Something may have changed.
  void refresh() {
    _changes++;
    _sure.clear();
    if (_first == 0) {
      _anew = true;
    } else {
      _unsureOfFront = true;
    }
    unawaited(_load());
  }

  /// Told which are looked at.
  void show(int first, int last) {
    _first = first;
    _last = last;
    if (first == 0 && _changes != _listed) _anew = true;
    if (first > 0 && _anew && current) {
      _anew = false;
      _unsureOfFront = true;
    }
    // One that did not answer is not asked again at every step.
    if (!_reading && _failure == null && _wanting) unawaited(_load());
  }

  /// [_changes] when the list was read anew.
  var _listed = 0;

  bool get _wanting => _anew || !current || _unsure.isNotEmpty || _short;

  /// Whether the end of what was read is near.
  bool get _short => _next != null && _last + page ~/ 2 >= _files.length;

  /// Those looked at that may be another by now.
  List<String> get _unsure => [
    for (var at = _first; at <= min(_last, _files.length - 1); at++)
      if (!_sure.contains(_files[at].id)) _files[at].id,
  ];

  @override
  Future<void> _read() async {
    while (!_disposed) {
      if (_anew || !current) {
        await _readAnew();
      } else if (_unsure case final ids when ids.isNotEmpty) {
        await _readAgain(ids.take(500).toList());
      } else if (_unsureOfFront) {
        await _readFront();
      } else if (_short) {
        await _readMore();
      } else {
        return;
      }
    }
  }

  Future<void> _readAnew() async {
    final (query, changes) = (_query, _changes);
    final held = _holds();
    _anew = false;
    final files = <String, FileEntry>{};
    (bool, String?)? next = (onlyTrash, null);
    try {
      while (next != null && files.length < page) {
        final (trashed, after) = next;
        final got = await _calls.files(
          query: query,
          after: after,
          limit: page,
          trashed: trashed,
          unreached: onlyUnreached,
        );
        // Typed on meanwhile.
        if (query != _query) return;
        for (final file in got.files) {
          files[file.id] = file;
        }
        next = _after(trashed, got.next);
      }
    } on AgentFailure {
      _anew = true;
      rethrow;
    }
    // Gone on down the same list meanwhile: it is not to move.
    if (_first > 0 && current) {
      _unsureOfFront = true;
      return;
    }
    _answered = query;
    _files = files.values.toList();
    _next = next;
    _places.clear();
    for (final (at, file) in _files.indexed) {
      _places[file.id] = at;
    }
    _gone.clear();
    _sure.clear();
    if (changes == _changes) _sure.addAll(_places.keys);
    _listed = changes;
    _held = held;
    // What changed while this was read may not be in it.
    if (changes == _changes) _unsureOfFront = false;
    _newer = false;
    _front = switch (_files.firstOrNull) {
      final first? when onlyTrash || first.trashedMs == null => _timeOf(first),
      _ => -1,
    };
    _told();
  }

  /// When [file] came to where it is in the list.
  static int _timeOf(FileEntry file) => file.trashedMs ?? file.changedMs ?? 0;

  /// After the last of the Library those in the Trash follow, in a search and
  /// where only some are listed.
  (bool, String?)? _after(bool trashed, String? next) => switch (next) {
    final next? => (trashed, next),
    null when !trashed && (_query.isNotEmpty || onlyUnreached) => (true, null),
    null => null,
  };

  Future<void> _readAgain(List<String> ids) async {
    final changes = _changes;
    final now = {for (final file in await _calls.filesById(ids)) file.id: file};
    for (final id in ids) {
      if (now[id] case final file?) {
        _files[_places[id]!] = file;
        _gone.remove(id);
      } else {
        _gone.add(id);
      }
    }
    if (changes == _changes) _sure.addAll(ids);
    _told();
  }

  Future<void> _readFront() async {
    final query = _query;
    _unsureOfFront = false;
    try {
      final got = await _calls.files(
        query: query,
        limit: 1,
        trashed: onlyTrash,
        unreached: onlyUnreached,
      );
      if (query != _query) return;
      _newer = got.files.isNotEmpty && _timeOf(got.files.first) > _front;
    } on AgentFailure {
      _unsureOfFront = true;
      rethrow;
    }
    _told();
  }

  Future<void> _readMore() async {
    final (query, changes, (trashed, after)) = (_query, _changes, _next!);
    final got = await _calls.files(
      query: query,
      after: after,
      limit: page,
      trashed: trashed,
      unreached: onlyUnreached,
    );
    if (query != _query) return;
    for (final file in got.files) {
      // Listed already where it was before: it is that one still.
      final at = _places.putIfAbsent(file.id, () => _files.length);
      at < _files.length ? _files[at] = file : _files.add(file);
      if (changes == _changes) _sure.add(file.id);
    }
    _next = _after(trashed, got.next);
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

/// What the person is asked, one at a time.
sealed class Question {
  const Question();

  /// Told from every other question by this.
  String get id;
}

/// Whether to let in a Device, for this very request of it.
class Joining extends Question {
  const Joining(this.asking);
  final JoinAsking asking;

  @override
  String get id => idOf(asking);
  static String idOf(JoinAsking asking) => 'join ${asking.id}';
}

/// Whether two Files found at one path are one.
class SameFile extends Question {
  const SameFile(this.pair);
  final SamePath pair;

  @override
  String get id => pair.id;
}

/// How a question is.
enum Asking {
  waiting,

  /// Answered here.
  answered,

  /// No longer waiting, though not answered here: answered elsewhere, or a
  /// File of it is gone; or a Device asks no more.
  settled,
}

/// The questions waiting, and the one shown: first the Devices that ask to
/// join, as they only do so for a while, then two Files at one path, those
/// found first first. One that is settled keeps its place until [open] is
/// called again, and the one shown stays shown until the person goes on.
class Questions extends _Asked {
  Questions(super._calls, {this.clock = DateTime.now})
    : first = Picked(_calls),
      found = Picked(_calls);

  final DateTime Function() clock;

  /// The Files of the one shown: the one there first, and the one found
  /// second. None for a Device.
  final Picked first;
  final Picked found;

  static const page = 200;

  List<(Question, Asking)> get all => [..._joins, ..._pairs];
  var _joins = <(Joining, Asking)>[];
  var _pairs = <(SameFile, Asking)>[];

  /// Whether those about Files were read; the Devices are known at once.
  bool get known => _known;
  var _known = false;

  /// Whether there are more about Files than were read.
  bool get more => _more;
  var _more = false;

  /// Where the one shown is in [all]; -1 if none is.
  int get at => _placeOf(_shown);
  String? _shown;

  /// The one to show once they are opened.
  String? _wanted;

  int _placeOf(String? id) => all.indexWhere((q) => q.$1.id == id);

  static bool _waits((Question, Asking) q) => q.$2 == Asking.waiting;

  /// Forgets those settled, and reads the others again. A Device that asks is
  /// shown first.
  void open() {
    _joins = [..._joins.where(_waits)];
    _pairs = [..._pairs.where(_waits)];
    final wanted = _placeOf(_wanted);
    _wanted = null;
    if (wanted >= 0) {
      _show(wanted);
    } else if (_joins.isNotEmpty || at < 0) {
      _show(0);
    }
    refresh();
  }

  void refresh() {
    unawaited(_load());
    first.refresh();
    found.refresh();
  }

  /// Shows the one of [asking] now, and also when they are opened next.
  void showJoin(JoinAsking asking) {
    _wanted = Joining.idOf(asking);
    if (_placeOf(_wanted) case final at when at >= 0) show(at);
  }

  /// Told which Devices ask to join now. One whose time ran out does not,
  /// whether or not the Agent noticed yet.
  void follow(List<JoinAsking> asks) {
    final now = {
      for (final asking in asks)
        if (!_ranOut(asking)) Joining.idOf(asking): Joining(asking),
    };
    final before = _joins;
    _joins = [
      for (final (join, how) in before)
        switch (now.remove(join.id)) {
          _ when how != Asking.waiting => (join, how),
          final again? => (again, how),
          null => (join, Asking.settled),
        },
      for (final join in now.values) (join, Asking.waiting),
    ];
    if (_known && at < 0) _show(_nextOf(-1));
    if (_joins.any(_waits)) {
      _looking ??= Timer.periodic(const Duration(seconds: 1), (_) => look());
    } else {
      _looking?.cancel();
      _looking = null;
    }
    _told();
  }

  /// Settles the Devices whose time to ask ran out.
  void look() {
    if (_joins.any((j) => _waits(j) && _ranOut(j.$1.asking))) {
      follow([
        for (final join in _joins)
          if (_waits(join)) join.$1.asking,
      ]);
    }
  }

  /// Whether the question [id] can still be answered.
  bool waits(String id) => all.any((q) => _waits(q) && q.$1.id == id);

  bool _ranOut(JoinAsking asking) => asking.ranOut(clock());

  /// Runs while a Device asks. By the clock, as a computer that sleeps stops
  /// a timer.
  Timer? _looking;

  void show(int at) {
    _show(at);
    _told();
  }

  /// Shows the next one waiting, or else the first, or else none.
  void next() => show(_nextOf(at));

  int _nextOf(int at) {
    final after = all.indexWhere(_waits, at + 1);
    return after < 0 ? all.indexWhere(_waits) : after;
  }

  /// The question [id] waits no more. Where it was answered here, the next is
  /// shown in its place.
  void settle(String id, Asking how) {
    final place = _placeOf(id);
    if (place < 0) return;
    _joins = [for (final q in _joins) q.$1.id == id ? (q.$1, how) : q];
    _pairs = [for (final q in _pairs) q.$1.id == id ? (q.$1, how) : q];
    if (how == Asking.answered && place == at) _show(_nextOf(place));
    _told();
  }

  void _show(int at) {
    final question = at < 0 || at >= all.length ? null : all[at].$1;
    _shown = question?.id;
    final pair = question is SameFile ? question.pair : null;
    first.pick(pair?.thereFirstFile);
    found.pick(pair?.id);
    if (_more && at + 5 >= all.length) unawaited(_load());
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
    _pairs = [
      for (final (question, how) in _pairs)
        switch (read.remove(question.id)) {
          // Answered here since this was asked for.
          _ when how == Asking.answered => (question, how),
          final again? => (SameFile(again), Asking.waiting),
          null when past(question.pair) => (question, how),
          null => (question, Asking.settled),
        },
      for (final pair in read.values) (SameFile(pair), Asking.waiting),
    ];
    _known = true;
    if (at < 0) _show(_nextOf(-1));
  }

  @override
  void dispose() {
    _looking?.cancel();
    first.dispose();
    found.dispose();
    super.dispose();
  }
}
