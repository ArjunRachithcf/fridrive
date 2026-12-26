/// One connection to the Agent: JSON-RPC 2.0 over its local socket, one JSON
/// message a line (ADR 0002, 0007, 0026).
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';

import 'failure.dart';
import 'wire.dart';

/// How long a call waits for its reply, as the Rust client does: every call
/// that can take longer runs as an operation, which replies at once.
const callTimeout = Duration(minutes: 2);

/// A connection that agreed on a version. Calls run side by side, their
/// replies matched by id, with events in between. It never reconnects: once
/// it ends, for whatever reason, every call on it fails with why, and
/// [closed] completes.
///
/// It logs nothing, and no failure says what a line held.
class AgentConnection {
  AgentConnection._(this._socket, this._timeout) {
    _reading = _socket.listen(
      _read,
      onError: (Object _) => _end(const Disconnected('reading failed')),
      onDone: () => _end(const Disconnected('the Agent closed the connection')),
    );
    // A write that fails ends the connection; the reading side says so too.
    _socket.done.then(
      (_) {},
      onError: (Object _) => _end(const Disconnected('writing failed')),
    );
  }

  /// Connects to the Agent at [socket] and agrees on a version with it.
  static Future<AgentConnection> connect(
    String socket, {
    Duration timeout = callTimeout,
  }) async {
    final Socket stream;
    try {
      stream = await Socket.connect(
        InternetAddress(socket, type: InternetAddressType.unix),
        0,
      );
    } on SocketException catch (e) {
      throw switch (e.osError?.errorCode) {
        // No such file, or nobody listening: ECONNREFUSED on Linux and macOS.
        2 || 111 || 61 => NotRunning(socket),
        _ => Disconnected('connecting failed: ${e.osError?.message}'),
      };
    }
    final connection = AgentConnection._(stream, timeout);
    try {
      await connection._hello();
    } on AgentFailure {
      connection.close();
      rethrow;
    }
    return connection;
  }

  final Socket _socket;
  final Duration _timeout;
  late final StreamSubscription<Uint8List> _reading;
  final _events = StreamController<Pushed>.broadcast(sync: true);
  final _closed = Completer<AgentFailure>();
  final _waiting = <int, Completer<Object?>>{};
  var _lastId = 0;

  /// The start of a line whose end has not come yet.
  final _line = BytesBuilder(copy: false);

  /// The version this connection speaks.
  late final int protocol;

  /// The events, in order, once [subscribe] was called.
  Stream<Pushed> get events => _events.stream;

  bool get isClosed => _closed.isCompleted;

  /// Completes with why when the connection ends.
  Future<AgentFailure> get closed => _closed.future;

  /// Makes a call and gives its result. Throws [Refused] when the Agent
  /// answers with an error, and another [AgentFailure] when it does not
  /// answer [within] the limit, the connection's own unless given.
  Future<Object?> call(String method, [Json? params, Duration? within]) async {
    if (_closed.isCompleted) throw await _closed.future;
    final id = ++_lastId;
    final line = utf8.encode(
      jsonEncode({
        'jsonrpc': '2.0',
        'id': id,
        'method': method,
        'params': ?params,
      }),
    );
    if (line.length > maxLine) throw const TooLong();
    final reply = _waiting[id] = Completer();
    _socket.add(line);
    _socket.add(const [_newline]);
    // One not answered in time leaves the Agent stuck, or busy for long: the
    // connection ends, and with it every call still waiting on it.
    final limit = within ?? _timeout;
    final late = Timer(limit, () => _end(NoAnswer(limit)));
    try {
      return await reply.future;
    } finally {
      late.cancel();
    }
  }

  /// Asks for every event from now on.
  ///
  /// It may wait behind a call that holds the Library, as [status] and
  /// [devices] may.
  Future<void> subscribe() => call('subscribe', null, callTimeout);

  Future<Status> status() =>
      _reads(call('status', null, callTimeout), Status.fromJson);

  /// Every Device of the Library; none while there is no Library.
  Future<DeviceList> devices() async {
    try {
      return await _reads(
        call('devices', null, callTimeout),
        DeviceList.fromJson,
      );
    } on Refused catch (e) {
      if (e.error.reason == Reason.noLibrary) return const DeviceList.none();
      rethrow;
    }
  }

  /// A page of the Files short of the Rule, of [limit] at most: the first,
  /// or the one [after] another's [ShortFiles.next]. It may take long in a
  /// large Library.
  Future<ShortFiles> shortFiles({String? after, required int limit}) => _reads(
    call('short_files', {'after': ?after, 'limit': limit}, callTimeout),
    ShortFiles.fromJson,
  );

  /// What was kept on each of [days], given by when they start, the earliest
  /// first; the last is still going on.
  Future<Activity> activity(List<int> days) =>
      _reads(call('activity', {'days': days}, callTimeout), Activity.fromJson);

  /// A page of the Files whose path holds [query], those changed last first;
  /// or, [trashed], of those among them in the Trash, the ones deleted last
  /// first; or, [unreached], only those with a Version out of reach.
  Future<FileList> files({
    required String query,
    String? after,
    required int limit,
    bool trashed = false,
    bool unreached = false,
  }) => _reads(
    call('files', {
      'query': query,
      'after': ?after,
      'limit': limit,
      if (trashed) 'trashed': true,
      if (unreached) 'unreached': true,
      'newest': true,
    }, callTimeout),
    FileList.fromJson,
  );

  /// The Files [ids], at most 1000 of them, in the Trash or not; one that
  /// the Library no longer has is left out.
  Future<List<FileEntry>> filesById(List<String> ids) async {
    final files = <FileEntry>[];
    String? after;
    do {
      final page = await _reads(
        call('files', {'ids': ids, 'after': ?after}, callTimeout),
        FileList.fromJson,
      );
      files.addAll(page.files);
      after = page.next;
    } while (after != null);
    return files;
  }

  /// The File with the id [file], and all its Versions.
  Future<FileVersions> versions(String file) async {
    final before = <VersionEntry>[];
    String? after;
    while (true) {
      final page = await _reads(
        call('versions', {
          'id': file,
          'after': ?after,
          'limit': 1000,
        }, callTimeout),
        FileVersions.fromJson,
      );
      after = page.next;
      if (after == null) return FileVersions.whole(before, page);
      before.addAll(page.versions);
    }
  }

  /// A page of the questions waiting, those found first first.
  Future<ReviewPage> review({String? after, required int limit}) => _reads(
    call('review', {'after': ?after, 'limit': limit}, callTimeout),
    ReviewPage.fromJson,
  );

  /// Answers [question] as it was given: refused once anything it says of the
  /// two Files, or of what an answer does, is no longer so.
  Future<Answered> answer(SamePath question, {required bool oneFile}) => _reads(
    call('answer', {
      'id': question.id,
      'answer': oneFile ? 'same_file' : 'different_files',
      'seen': question.seen,
    }, callTimeout),
    Answered.fromJson,
  );

  /// Makes a ticket for another Device to ask to join with.
  Future<Invite> invite() =>
      _reads(call('invite', null, callTimeout), Invite.fromJson);

  /// Turns away [asking]: refused once that very request is not there.
  Future<void> refuse(JoinAsking asking) => call('refuse', {
    'device': asking.device,
    'request': asking.id,
  }, callTimeout);

  Future<void> renameDevice(String key, String name) =>
      call('rename_device', {'device': key, 'name': name}, callTimeout);

  /// What [step] with the Device or Store [id] costs.
  Future<Cost> cost(CostOf step, String id) =>
      _reads(call('cost', {wireName(step): id}, callTimeout), Cost.fromJson);

  /// Removes the Device [key] for good, at the cost the person saw: refused
  /// once it is another.
  Future<void> removeDevice(String key, Cost cost) =>
      call('remove_device', {'device': key, 'seen': cost.seen}, callTimeout);

  /// Keeps Copies in the folder [folder] on a disk; on a disk that holds some
  /// already only if [sameDisk].
  Future<void> addStore(WirePath folder, {bool sameDisk = false}) => call(
    'add_store',
    {'folder': folder.json, 'same_disk': sameDisk},
    callTimeout,
  );

  /// Removes the Store [id] for good, at the cost the person saw: refused
  /// once it is another.
  Future<void> removeStore(String id, Cost cost) => call('remove_store', {
    'store': id,
    'lost': cost.versionsLost > 0,
    'seen': cost.seen,
  }, callTimeout);

  static Json _asJson(Rule rule) => {
    'min_copies': rule.copies,
    'media': rule.media,
    'offsite': rule.offsite,
  };

  /// What setting [rule] would do. Sets nothing.
  Future<RuleEffect> ruleEffect(Rule rule) => _reads(
    call('rule_effect', _asJson(rule), callTimeout),
    RuleEffect.fromJson,
  );

  /// Sets [rule], to do what the person saw: refused once it does something
  /// else.
  Future<void> setRule(Rule rule, RuleEffect effect) =>
      call('set_rule', {..._asJson(rule), 'seen': effect.seen}, callTimeout);

  /// Starts the long call [method], and gives it once the Agent took it.
  Future<Operation> start(String method, Json params) async {
    // What the Agent tells of it may come right behind the reply, before
    // that is read here.
    final early = <Pushed>[];
    Operation? started;
    late final StreamSubscription<Pushed> hearing;
    hearing = events.listen(
      (event) {
        if (event.kind
            case EventKind.operationProgress || EventKind.operationEnded) {
          started == null ? early.add(event) : started._take(event);
        }
      },
      onDone: () async {
        started?._end(await closed);
      },
    );
    try {
      final id = await _reads(
        call('start', {'method': method, 'params': params}),
        (reply) => reply['operation']! as String,
      );
      final operation = started = Operation._(this, id);
      operation.ended.whenComplete(hearing.cancel).ignore();
      early.forEach(operation._take);
      if (_closed.isCompleted) operation._end(await closed);
      return operation;
    } on Object {
      unawaited(hearing.cancel());
      rethrow;
    }
  }

  /// Ends the connection. The Agent stops the calls it can still stop.
  void close() => _end(const Disconnected('this side closed the connection'));

  Future<T> _reads<T>(Future<Object?> reply, T Function(Json) read) async {
    final result = await reply;
    try {
      return read(result as Json);
    } on Object {
      const failure = Disconnected(
        'the Agent sent a reply this app cannot read',
      );
      _end(failure);
      throw failure;
    }
  }

  Future<void> _hello() async {
    final Json hello;
    try {
      hello = await _reads(
        call('hello', {'protocols': ours.toJson()}),
        (reply) => reply,
      );
    } on Refused catch (e) {
      final RpcError(:reason, :protocols, :update) = e.error;
      if (reason == Reason.wrongProtocol &&
          protocols != null &&
          update != null) {
        throw WrongProtocol(protocols, update);
      }
      rethrow;
    }
    final agreed = hello['protocol'];
    if (agreed is! int) {
      throw const Disconnected('the Agent named no version of the protocol');
    }
    // An Agent from before ranges ignores ours and names the one it speaks.
    if (!ours.contains(agreed)) {
      throw WrongProtocol(
        ProtocolRange(agreed, agreed),
        agreed < oldestProtocol ? Update.agent : Update.client,
      );
    }
    protocol = agreed;
  }

  void _read(Uint8List bytes) {
    var from = 0;
    while (!_closed.isCompleted) {
      final end = bytes.indexOf(_newline, from);
      final to = end < 0 ? bytes.length : end;
      if (_line.length + to - from > maxLine) {
        return _end(
          const Disconnected('the Agent sent a line that is too long'),
        );
      }
      _line.add(Uint8List.sublistView(bytes, from, to));
      if (end < 0) return;
      _take(_line.takeBytes());
      from = end + 1;
    }
  }

  void _take(Uint8List line) {
    try {
      final message = _json.convert(line) as Json;
      if (!message.containsKey('id')) {
        _events.add(Pushed.fromJson(message['params'] as Json));
        return;
      }
      final id = message['id'];
      final error = message['error'];
      final refused = error == null
          ? null
          : Refused(RpcError.fromJson(error as Json));
      final reply = _waiting.remove(id);
      if (reply != null) {
        refused == null
            ? reply.complete(message['result'])
            : reply.completeError(refused);
      } else {
        // One without an id refuses a line the Agent could not read, which
        // may be any call's; one to no call is a fault. Neither says which
        // call it leaves unanswered, so none is left waiting.
        _end(refused ?? const Disconnected('the Agent answered no call made'));
      }
    } on Object {
      // Not said what: an error of the parser quotes the line.
      _end(const Disconnected('the Agent sent a line this app cannot read'));
    }
  }

  void _end(AgentFailure why) {
    if (_closed.isCompleted) return;
    _closed.complete(why);
    _reading.cancel();
    _socket.destroy();
    for (final reply in _waiting.values) {
      reply.completeError(why);
    }
    _waiting.clear();
    _line.clear();
    _events.close();
  }
}

/// A long call the Agent runs, which ends when it is done or the connection
/// is.
class Operation {
  Operation._(this._connection, this._id);
  final AgentConnection _connection;
  final String _id;
  final _progress = ValueNotifier<Progress?>(null);
  final _ended = Completer<Json>();

  /// How far it is, once the Agent said.
  ValueListenable<Progress?> get progress => _progress;

  /// Its result. Fails as [AgentConnection.call] does: with [Refused] when
  /// the Agent said why it did not work, and with another [AgentFailure]
  /// when the connection ended first, so how it went is not known.
  Future<Json> get ended => _ended.future;

  /// Asks it to stop; whether it will. If not, it is past that point.
  Future<bool> cancel() => _connection._reads(
    _connection.call('cancel', {'operation': _id}),
    (reply) => reply['stopping']! as bool,
  );

  void _take(Pushed event) {
    final json = event.json;
    if (json['operation'] != _id || _ended.isCompleted) return;
    if (event.kind == EventKind.operationProgress) {
      _progress.value = Progress.fromJson(json);
    } else if (json['error'] case final error?) {
      _end(Refused(RpcError.fromJson(error as Json)));
    } else {
      // Null for one that has nothing to say, such as signing in.
      _ended.complete(json['result'] as Json? ?? const {});
    }
  }

  void _end(AgentFailure why) {
    if (!_ended.isCompleted) _ended.completeError(why);
  }
}

const _newline = 0x0a;
final _json = utf8.decoder.fuse(json.decoder);
