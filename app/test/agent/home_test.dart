import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/home.dart';

void main() {
  String linux(Map<String, String> env) => socketPath(env, macOS: false);
  String mac(Map<String, String> env) => socketPath(env, macOS: true);
  final refused = throwsA(isA<BadSocket>());

  test('the socket is where the Agent puts it on each system', () {
    const user = {'HOME': '/home/ada'};
    expect(linux(user), '/home/ada/.local/share/fridrive/agent.sock');
    expect(
      linux({...user, 'XDG_DATA_HOME': '/data'}),
      '/data/fridrive/agent.sock',
    );
    expect(
      linux({...user, 'XDG_DATA_HOME': 'data'}),
      '/home/ada/.local/share/fridrive/agent.sock',
      reason: 'a relative one is ignored',
    );
    expect(
      mac({'HOME': '/Users/ada', 'XDG_DATA_HOME': '/data'}),
      '/Users/ada/Library/Application Support/FriDrive/agent.sock',
    );
  });

  test('FRIDRIVE_HOME comes first, and must be absolute', () {
    const env = {'HOME': '/home/ada', 'FRIDRIVE_HOME': '/srv/fri'};
    expect(linux(env), '/srv/fri/agent.sock');
    expect(mac(env), '/srv/fri/agent.sock');
    expect(() => linux({...env, 'FRIDRIVE_HOME': 'fri'}), refused);
    expect(() => linux({...env, 'FRIDRIVE_HOME': ''}), refused);
  });

  test('no home, or one too long for a socket, is refused', () {
    expect(() => linux({}), refused);
    expect(() => linux({'HOME': 'ada'}), refused);
    // 103 bytes with /agent.sock fit; one more, or a longer letter, does not.
    final fits = '/${'a' * 91}';
    expect(linux({'FRIDRIVE_HOME': fits}), hasLength(103));
    expect(() => linux({'FRIDRIVE_HOME': '${fits}a'}), refused);
    expect(() => linux({'FRIDRIVE_HOME': '/${'a' * 90}é'}), refused);
  });

  test('a test that sets no home is refused, not given the real one', () {
    final env = {...Platform.environment}..remove('FRIDRIVE_HOME');
    expect(env, contains('FLUTTER_TEST'));
    expect(() => linux(env), refused);
  });
}
