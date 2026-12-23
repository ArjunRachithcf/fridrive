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
  const Live(this.status);
  final Status status;
}

/// Not connected, and why. The link goes on trying.
class Down extends AgentState {
  const Down(this.why);
  final AgentFailure why;
}

/// How long the link waits, so a test need not.
class Pace {
  const Pace({
    this.firstRetry = const Duration(milliseconds: 250),
    this.lastRetry = const Duration(seconds: 5),
    this.betweenReads = const Duration(seconds: 5),
    this.unasked = const Duration(minutes: 1),
    this.call = callTimeout,
  });

  /// The wait before connecting again, doubled after each try that failed,
  /// up to [lastRetry].
  final Duration firstRetry;
  final Duration lastRetry;

  /// The least time between two reads of `status`, which costs the Agent a
  /// look at every File short of the Rule.
  final Duration betweenReads;

  /// How long `status` is trusted while no event comes: no event says that
  /// its `health` changed.
  final Duration unasked;

  /// How long a call waits for its reply.
  final Duration call;

  Duration retry(int failed) =>
      failed > 10 || firstRetry * pow(2, failed) > lastRetry
      ? lastRetry
      : firstRetry * pow(2, failed);
}

/// Keeps a connection to the Agent at [socket], and [value] as `status` says
/// it. It reads `status` again when an event tells of a change, and connects
/// again when the Agent stops or restarts, until [dispose].
class AgentLink extends ValueNotifier<AgentState> {
  AgentLink(this.socket, {this.pace = const Pace()})
    : super(const Connecting()) {
    unawaited(_run());
  }

  final String socket;
  final Pace pace;

  AgentConnection? _connection;
  var _disposed = false;

  /// Ends the wait under way, if any.
  void Function()? _wake;

  @override
  void dispose() {
    _disposed = true;
    _connection?.close();
    _wake?.call();
    super.dispose();
  }

  Future<void> _run() async {
    var failed = 0;
    while (!_disposed) {
      try {
        final connection = await AgentConnection.connect(
          socket,
          timeout: pace.call,
        );
        if (_disposed) return connection.close();
        _connection = connection;
        await _follow(connection, () => failed = 0);
      } on AgentFailure catch (why) {
        if (_disposed) return;
        // An Agent that restarts closes the connection first: whether it
        // runs is known once connecting again worked or not.
        value = why is Disconnected && value is Live
            ? const Connecting()
            : Down(why);
      }
      await _wait(pace.retry(failed++));
    }
  }

  /// Follows the Agent until the connection fails, which it throws.
  Future<void> _follow(
    AgentConnection connection,
    void Function() worked,
  ) async {
    // The newest event heard, and whether some were missed.
    var heard = 0;
    var stale = false;
    connection.events.listen((event) {
      if (event.kind == EventKind.missed) stale = true;
      heard = max(heard, event.seq);
      _wake?.call();
    }, onDone: () => _wake?.call());
    await connection.subscribe();
    while (true) {
      stale = false;
      final status = await connection.status();
      if (_disposed) return;
      value = Live(status);
      worked();
      final read = Stopwatch()..start();
      // Each event heard ends the wait; those `status` already shows do not
      // count.
      while (!connection.isClosed &&
          !_disposed &&
          !(stale || heard > status.eventsSeq) &&
          read.elapsed < pace.unasked) {
        await _wait(pace.unasked - read.elapsed);
      }
      while (!connection.isClosed &&
          !_disposed &&
          read.elapsed < pace.betweenReads) {
        await _wait(pace.betweenReads - read.elapsed);
      }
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
