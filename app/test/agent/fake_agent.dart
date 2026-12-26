import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';

/// A folder under a short path, as a socket's path is limited in length,
/// removed after the test.
Directory shortFolder() {
  final folder = Directory('/tmp').createTempSync('fri-app-');
  addTearDown(() => folder.deleteSync(recursive: true));
  return folder;
}

/// A stand-in Agent for what a real one does not do when asked: what it
/// writes is what the test says.
class FakeAgent {
  FakeAgent._(
    this.socket,
    this._server,
    this._answer,
    void Function()? onClosed,
  ) {
    _server.listen((client) {
      connections++;
      _clients.add(client);
      client.done.ignore();
      client
          .cast<List<int>>()
          .transform(utf8.decoder)
          .transform(const LineSplitter())
          .listen(
            (line) {
              final request = jsonDecode(line) as Json;
              asked.add(request);
              _answer(Asked(client, request));
            },
            onError: (_) {},
            onDone: onClosed,
          );
    });
  }

  /// Listens at [socket], or in a folder of its own. [answer] is told each
  /// request; `hello` is answered unless [greets] is false, and
  /// `devices` with [devices]. [onClosed] is told when a client
  /// is gone.
  static Future<FakeAgent> start(
    void Function(Asked asked) answer, {
    String? socket,
    bool greets = true,
    List<Json> devices = const [],
    void Function()? onClosed,
  }) async {
    socket ??= '${shortFolder().path}/agent.sock';
    final server = await ServerSocket.bind(
      InternetAddress(socket, type: InternetAddressType.unix),
      0,
    );
    final agent = FakeAgent._(socket, server, (asked) {
      if (greets && asked.method == 'hello') {
        asked.reply({'protocol': protocolVersion});
      } else if (asked.method == 'devices') {
        asked.reply({'devices': devices});
      } else {
        answer(asked);
      }
    }, onClosed);
    addTearDown(agent.stop);
    return agent;
  }

  final String socket;
  final ServerSocket _server;
  final void Function(Asked) _answer;
  final _clients = <Socket>[];

  /// Every request read, in order.
  final asked = <Json>[];
  var connections = 0;

  /// Closes the socket and every connection, as an Agent that stops.
  Future<void> stop() async {
    await _server.close();
    for (final client in _clients) {
      client.destroy();
    }
    final left = File(socket);
    if (left.existsSync()) left.deleteSync();
  }
}

/// One request, and the ways to answer it.
class Asked {
  Asked(this._client, this.request);
  final Socket _client;
  final Json request;

  String get method => request['method']! as String;

  void bytes(List<int> bytes) => _client.add(bytes);

  void raw(String text) => bytes(utf8.encode(text));

  void line(Json message) => raw('${jsonEncode(message)}\n');

  void reply(Object? result) =>
      line({'jsonrpc': '2.0', 'id': request['id'], 'result': result});

  void refuse(int code, String message, [Json? data]) => line({
    'jsonrpc': '2.0',
    'id': request['id'],
    'error': {'code': code, 'message': message, 'data': ?data},
  });

  void event(int seq, String kind, [Json rest = const {}]) => line({
    'jsonrpc': '2.0',
    'method': 'event',
    'params': {'seq': seq, 'event': kind, ...rest},
  });

  void hangUp() => _client.destroy();
}

/// A `status` with nothing wrong, but for [rest].
Json statusReply([Json rest = const {}]) => {
  'protocol': protocolVersion,
  'devices': 1,
  'files': 0,
  'trashed': 0,
  'versions': 0,
  'health': 'ok',
  ...rest,
};

/// The first state of [link] that [found] picks, the one it has included.
Future<T> until<T extends AgentState>(
  AgentLink link, [
  bool Function(T state)? found,
]) {
  final reached = Completer<T>();
  void look() {
    final state = link.value;
    if (state is T && (found?.call(state) ?? true) && !reached.isCompleted) {
      reached.complete(state);
    }
  }

  link.addListener(look);
  look();
  return reached.future.whenComplete(() => link.removeListener(look));
}
