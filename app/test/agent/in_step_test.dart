import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/connection.dart';
import 'package:fridrive/agent/wire.dart';

/// The Dart client is written by hand (ADR 0007): this holds it to the Rust
/// source, so a change there fails here until the app follows.
void main() {
  final rust = File('../crates/protocol/src/lib.rs').readAsStringSync();

  /// The names of an enum as the Agent writes them.
  Set<String> named(String type) {
    final body = RegExp(
      '^pub enum $type \\{\$(.*?)^\\}',
      multiLine: true,
      dotAll: true,
    ).firstMatch(rust)!.group(1)!;
    // A variant is the one thing indented once that starts with a capital.
    return {
      for (final v in RegExp(
        '^    ([A-Z]\\w*)',
        multiLine: true,
      ).allMatches(body))
        v
            .group(1)!
            .replaceAllMapped(
              RegExp('(?<!^)[A-Z]'),
              (letter) => '_${letter[0]}',
            )
            .toLowerCase(),
    };
  }

  String constant(String name) =>
      RegExp('pub const $name: [^=]+= ([^;]+);').firstMatch(rust)!.group(1)!;

  test('the enums name what the Agent names', () {
    for (final (type, values) in <(String, List<Enum>)>[
      ('Reason', Reason.values),
      ('Event', EventKind.values),
      ('Health', Health.values),
      ('Update', Update.values),
      ('AlertKind', AlertKind.values),
      ('ProblemKind', ProblemKind.values),
      ('FailingKind', FailingKind.values),
      ('HeldBack', HeldBack.values),
      ('StopKind', StopKind.values),
      ('StoreEntry', StoreKind.values),
      ('Next', Next.values),
      ('Step', Step.values),
    ]) {
      expect(values.map(wireName).toSet(), named(type), reason: type);
    }
  });

  test('the versions and limits are the same', () {
    expect(constant('PROTOCOL_VERSION'), '$protocolVersion');
    expect(constant('OLDEST_PROTOCOL'), '$oldestProtocol');
    expect(constant('MAX_LINE'), '1 << 20');
    expect(maxLine, 1 << 20);
    expect(
      constant('CALL_TIMEOUT'),
      endsWith('from_secs(${callTimeout.inSeconds})'),
    );
  });
}
