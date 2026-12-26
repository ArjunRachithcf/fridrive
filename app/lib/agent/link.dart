/// The app's standing link to the Agent, and what it last said.
library;

import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';

import 'connection.dart';
import 'failure.dart';
import 'wire.dart';

sealed class AgentState {
  const AgentState();
}

/// Not known yet.
class Connecting extends AgentState {
  const Connecting();
}

/// Connected, and this is what the Agent says.
class Live extends AgentState {
  Live(this.status, {this.devices = const [], this.read = 0})
    : names = {for (final device in devices) device.key: ?device.name},
      self = devices.where((d) => d.isThis).firstOrNull?.key;

  /// As last read, with every change told since.
  final Status status;

  /// Every Device of the Library, in the order they joined.
  final List<DeviceEntry> devices;

  /// What the person calls each, by its key, where known.
  final Map<String, String> names;

  /// The key of this Device, once it has a Library.
  final String? self;

  /// Counts the reads of [status]: what no event tells, such as the Files
  /// short of the Rule, is read again when it changes.
  final int read;
}

/// Not connected, and why. The link goes on trying.
class Down extends AgentState {
  const Down(this.why, {this.since});
  final AgentFailure why;

  /// When the Agent last answered, or was first asked, if it is known to
  /// run and only does not answer ([NoAnswer]).
  final DateTime? since;
}

/// What the window asks of the Agent beside [AgentState]. Each throws an
/// [AgentFailure].
abstract interface class AgentCalls {
  /// See [AgentConnection.shortFiles].
  Future<ShortFiles> shortFiles({String? after, required int limit});

  /// See [AgentConnection.activity].
  Future<Activity> activity(List<int> days);

  /// See [AgentConnection.files].
  Future<FileList> files({
    required String query,
    String? after,
    required int limit,
    bool trashed = false,
    bool unreached = false,
  });

  /// See [AgentConnection.filesById].
  Future<List<FileEntry>> filesById(List<String> ids);

  /// See [AgentConnection.versions].
  Future<FileVersions> versions(String file);

  /// See [AgentConnection.review].
  Future<ReviewPage> review({String? after, required int limit});

  /// See [AgentConnection.answer].
  Future<Answered> answer(SamePath question, {required bool oneFile});

  /// See [AgentConnection.invite].
  Future<Invite> invite();

  /// See [AgentConnection.refuse].
  Future<void> refuse(JoinAsking asking);

  /// See [AgentConnection.renameDevice].
  Future<void> renameDevice(String key, String name);

  /// See [AgentConnection.cost].
  Future<Cost> cost(CostOf step, String id);

  /// See [AgentConnection.removeDevice].
  Future<void> removeDevice(String key, Cost cost);

  /// See [AgentConnection.addStore].
  Future<void> addStore(WirePath folder, {bool sameDisk = false});

  /// See [AgentConnection.removeStore].
  Future<void> removeStore(String id, Cost cost);

  /// See [AgentConnection.ruleEffect].
  Future<RuleEffect> ruleEffect(Rule rule);

  /// See [AgentConnection.setRule].
  Future<void> setRule(Rule rule, RuleEffect effect);

  /// See [AgentConnection.start].
  Future<Operation> start(String method, Json params);
}

/// How long the link waits, so a test need not.
class Pace {
  const Pace({
    this.firstRetry = const Duration(milliseconds: 250),
    this.lastRetry = const Duration(seconds: 5),
    this.betweenReads = const Duration(seconds: 5),
    this.unasked = const Duration(minutes: 1),
    this.steady = const Duration(seconds: 5),
    this.answer = const Duration(seconds: 15),
  });

  /// The wait before connecting again, doubled after each try that failed,
  /// up to [lastRetry].
  final Duration firstRetry;
  final Duration lastRetry;

  /// The least time between two reads of `status`, which costs the Agent a
  /// look at every File short of the Rule.
  final Duration betweenReads;

  /// How long `status` is trusted while no event asks for it to be read
  /// again: time alone changes some of it, and an Agent that hangs says
  /// nothing.
  final Duration unasked;

  /// How long a connection must last after one that ended sooner, before
  /// what the Agent says is shown.
  final Duration steady;

  /// How long the Agent has to answer before it is shown as not answering.
  /// `status` may wait longer behind a call that holds the Library, or look
  /// through a very large one: the link waits on, for [callTimeout], instead
  /// of asking a busy Agent again.
  final Duration answer;

  Duration retry(int failed) =>
      failed > 10 || firstRetry * pow(2, failed) > lastRetry
      ? lastRetry
      : firstRetry * pow(2, failed);
}

/// Keeps a connection to the Agent at [socket], and [value] as the Agent says
/// it. Most events carry what changed; `status` is read again for the rest.
/// It connects again when the Agent stops or restarts, until [dispose].
class AgentLink extends ValueNotifier<AgentState> implements AgentCalls {
  AgentLink(this.socket, {this.pace = const Pace(), this.clock = DateTime.now})
    : super(const Connecting()) {
    unawaited(_run());
  }

  /// One that tries nothing, as there is no socket it could use.
  AgentLink.none(BadSocket why)
    : socket = '',
      pace = const Pace(),
      clock = DateTime.now,
      super(Down(why));

  final String socket;
  final Pace pace;
  final DateTime Function() clock;

  AgentConnection? _connection;
  var _disposed = false;
  var _reads = 0;

  /// Ends the wait under way, if any.
  void Function()? _wake;

  /// Whether `status` is to be read at once ([_readSoon]).
  var _soon = false;

  /// Since when the Agent has not answered, if it has not.
  DateTime? _silent;

  @override
  Future<Activity> activity(List<int> days) async => _connected.activity(days);

  @override
  Future<ShortFiles> shortFiles({String? after, required int limit}) async =>
      _connected.shortFiles(after: after, limit: limit);

  @override
  Future<FileList> files({
    required String query,
    String? after,
    required int limit,
    bool trashed = false,
    bool unreached = false,
  }) async => _connected.files(
    query: query,
    after: after,
    limit: limit,
    trashed: trashed,
    unreached: unreached,
  );

  @override
  Future<List<FileEntry>> filesById(List<String> ids) async =>
      _connected.filesById(ids);

  @override
  Future<FileVersions> versions(String file) async => _connected.versions(file);

  @override
  Future<ReviewPage> review({String? after, required int limit}) async =>
      _connected.review(after: after, limit: limit);

  @override
  Future<Answered> answer(SamePath question, {required bool oneFile}) =>
      _changing((agent) => agent.answer(question, oneFile: oneFile));

  @override
  Future<Invite> invite() async => _connected.invite();

  @override
  Future<void> refuse(JoinAsking asking) =>
      _changing((agent) => agent.refuse(asking));

  @override
  Future<void> renameDevice(String key, String name) =>
      _changing((agent) => agent.renameDevice(key, name));

  @override
  Future<Cost> cost(CostOf step, String id) async => _connected.cost(step, id);

  @override
  Future<void> removeDevice(String key, Cost cost) =>
      _changing((agent) => agent.removeDevice(key, cost));

  @override
  Future<void> addStore(WirePath folder, {bool sameDisk = false}) =>
      _changing((agent) => agent.addStore(folder, sameDisk: sameDisk));

  @override
  Future<void> removeStore(String id, Cost cost) =>
      _changing((agent) => agent.removeStore(id, cost));

  @override
  Future<RuleEffect> ruleEffect(Rule rule) async => _connected.ruleEffect(rule);

  @override
  Future<void> setRule(Rule rule, RuleEffect effect) =>
      _changing((agent) => agent.setRule(rule, effect));

  @override
  Future<Operation> start(String method, Json params) async {
    final operation = await _connected.start(method, params);
    operation.ended.then((_) => _readSoon(), onError: (_) {});
    return operation;
  }

  /// What [ask] gives, once the Agent did what the person asked for.
  Future<T> _changing<T>(Future<T> Function(AgentConnection agent) ask) async {
    final done = await ask(_connected);
    _readSoon();
    return done;
  }

  /// Has `status` read at once, and not only [Pace.betweenReads] after the
  /// last time, so that the window says of what the person just did what the
  /// Agent says.
  void _readSoon() {
    _soon = true;
    _wake?.call();
  }

  AgentConnection get _connected => switch ((_connection, value)) {
    (final connection?, _) => connection,
    (null, Down(:final why)) => throw why,
    _ => throw NotRunning(socket),
  };

  void _down(AgentFailure why) {
    if (why is! NoAnswer) _silent = null;
    value = Down(
      why,
      since: why is NoAnswer ? _silent ??= clock().subtract(why.waited) : null,
    );
  }

  @override
  void dispose() {
    _disposed = true;
    _connection?.close();
    _wake?.call();
    super.dispose();
  }

  Future<void> _run() async {
    var failed = 0;
    // Whether the last connection made ended too soon to trust the next.
    var unsteady = false;
    while (!_disposed) {
      final lasted = Stopwatch();
      try {
        final connection = await AgentConnection.connect(
          socket,
          timeout: pace.answer,
        );
        if (_disposed) return connection.close();
        _connection = connection;
        lasted.start();
        await _follow(connection, unsteady: unsteady);
      } on AgentFailure catch (why) {
        if (_disposed) return;
        if (lasted.isRunning) unsteady = lasted.elapsed < pace.steady;
        if (lasted.isRunning && !unsteady) failed = 0;
        // An Agent that restarts closes the connection first: whether it
        // runs is known once connecting again worked or not.
        why is Disconnected && value is Live && !unsteady
            ? value = const Connecting()
            : _down(why);
      }
      await _wait(pace.retry(failed++));
    }
  }

  /// Follows the Agent until the connection fails, which it throws.
  Future<void> _follow(
    AgentConnection connection, {
    required bool unsteady,
  }) async {
    // What came while `status` was being read, which it may not show.
    final heard = <Pushed>[];
    var known = const DeviceList.none();
    Status? status;
    var shown = false;
    var stale = false;

    void show() {
      if (shown && !_disposed) {
        _silent = null;
        value = Live(status!, devices: known.devices, read: _reads);
      }
    }

    void take(Pushed event) {
      final now = status!;
      try {
        if (event.kind case EventKind.deviceChanged || EventKind.deviceGone) {
          known = known.after(event);
        } else if (event.seq != 0 && event.seq <= now.eventsSeq) {
          // `status` shows it already, or something newer.
        } else if (event.kind
            case EventKind.catalogChanged || EventKind.missed) {
          stale = true;
        } else {
          status = now.after(event);
        }
      } on Object {
        // One this app cannot read: `status` says it whole, or fails.
        stale = true;
      }
    }

    connection.events.listen((event) {
      if (status == null) {
        heard.add(event);
        return;
      }
      take(event);
      show();
      _wake?.call();
    }, onDone: () => _wake?.call());

    /// What [asked] gives, shown as [NoAnswer] once it takes [usual] longer
    /// than it may.
    Future<T> patiently<T>(
      Future<T> asked, [
      Duration usual = Duration.zero,
    ]) async {
      final late = Timer(pace.answer + usual, () {
        if (!_disposed) _down(NoAnswer(pace.answer));
      });
      try {
        return await asked;
      } finally {
        late.cancel();
      }
    }

    await patiently(connection.subscribe());
    var took = Duration.zero;
    while (true) {
      stale = _soon = false;
      status = null;
      final asked = Stopwatch()..start();
      known = await patiently(connection.devices(), took);
      status = await patiently(connection.status(), took);
      took = asked.elapsed;
      _reads++;
      heard.forEach(take);
      heard.clear();
      Future<void> until(Duration time, [bool Function()? sooner]) async {
        final since = Stopwatch()..start();
        while (!connection.isClosed &&
            !_disposed &&
            since.elapsed < time &&
            !(sooner?.call() ?? false)) {
          await _wait(time - since.elapsed);
        }
      }

      if (unsteady) await until(pace.steady);
      if (connection.isClosed) throw await connection.closed;
      if (_disposed) return;
      unsteady = false;
      shown = true;
      show();
      await until(pace.betweenReads, () => _soon);
      await until(pace.unasked - pace.betweenReads, () => stale || _soon);
    }
  }

  Future<void> _wait(Duration time) async {
    final over = Completer<void>();
    final timer = Timer(time, over.complete);
    _wake = () {
      if (!over.isCompleted) over.complete();
    };
    // Disposed before there was a wait to end.
    if (_disposed) _wake!();
    await over.future;
    timer.cancel();
    _wake = null;
  }
}
