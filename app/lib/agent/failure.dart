/// Everything that can go wrong between the app and the Agent.
library;

import 'wire.dart';

/// Why the Agent did not do what it was asked. None carries what was sent or
/// received, as either may hold the Recovery phrase (ADR 0026, point 11);
/// [Refused] has only the Agent's own words, which never name it.
sealed class AgentFailure implements Exception {
  const AgentFailure();
}

/// The socket path cannot be used.
class BadSocket extends AgentFailure {
  const BadSocket(this.why);
  final String why;
  @override
  String toString() => why;
}

/// No Agent listens at this socket.
class NotRunning extends AgentFailure {
  const NotRunning(this.socket);
  final String socket;
  @override
  String toString() => 'the Agent is not running (no socket at $socket)';
}

/// The Agent and this app share no version of the protocol.
class WrongProtocol extends AgentFailure {
  const WrongProtocol(this.agent, this.update);

  /// The versions the Agent speaks.
  final ProtocolRange agent;

  /// Which side to update.
  final Update update;

  @override
  String toString() => 'the Agent speaks $agent, this app $ours';
}

/// The connection ended, or sent something that cannot be read. A new one
/// may work.
class Disconnected extends AgentFailure {
  const Disconnected(this.why);
  final String why;
  @override
  String toString() => why;
}

/// The Agent did not answer a call in time. The call may still be done.
class NoAnswer extends AgentFailure {
  const NoAnswer(this.waited);
  final Duration waited;
  @override
  String toString() =>
      'the Agent did not answer within ${waited.inSeconds} seconds';
}

/// A request over [maxLine], which the Agent would not read. Nothing was
/// sent, and the connection still works.
class TooLong extends AgentFailure {
  const TooLong();
  @override
  String toString() => 'the request is too long';
}

/// The Agent answered a call with an error.
class Refused extends AgentFailure {
  const Refused(this.error);
  final RpcError error;
  @override
  String toString() => '${error.message} (code ${error.code})';
}
