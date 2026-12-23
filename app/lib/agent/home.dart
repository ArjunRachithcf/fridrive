/// Where the Agent's socket is, worked out as the Rust side does
/// (`home`, `socket_path` and `check_socket_path` in `fridrive_protocol`).
library;

import 'dart:convert';

import 'failure.dart';

/// Unix sockets need short paths (104 bytes on macOS, 108 on Linux).
const _tooLong = 104;

/// The Agent's socket for a user with this environment. `FRIDRIVE_HOME`
/// overrides the platform's default folder. Throws [BadSocket] when there is
/// none that can be used.
String socketPath(Map<String, String> environment, {required bool macOS}) {
  final socket = '${_home(environment, macOS: macOS)}/agent.sock';
  if (utf8.encode(socket).length >= _tooLong) {
    throw BadSocket(
      'the socket path $socket is too long; set FRIDRIVE_HOME to a shorter folder',
    );
  }
  return socket;
}

String _home(Map<String, String> environment, {required bool macOS}) {
  final own = environment['FRIDRIVE_HOME'];
  if (own != null) {
    if (!own.startsWith('/')) {
      throw BadSocket('FRIDRIVE_HOME must be an absolute path, not $own');
    }
    return own;
  }
  // Set by `flutter test`: a test that names no home of its own must never
  // reach the Library of the person running it.
  if (environment.containsKey('FLUTTER_TEST')) {
    throw const BadSocket('a test must set FRIDRIVE_HOME');
  }
  final user = environment['HOME'];
  if (user == null || !user.startsWith('/')) {
    throw const BadSocket(
      'HOME is not set to an absolute path; set FRIDRIVE_HOME instead',
    );
  }
  if (macOS) return '$user/Library/Application Support/FriDrive';
  // The XDG spec says to ignore a relative XDG_DATA_HOME.
  final data = environment['XDG_DATA_HOME'];
  return data != null && data.startsWith('/')
      ? '$data/fridrive'
      : '$user/.local/share/fridrive';
}
