import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/status_line.dart';

import 'harness.dart' show live;

void main() {
  (Tone, String) line(AgentState state) {
    final line = StatusLine.of(state);
    return (line.tone, line.short);
  }

  Map<String, Object?> alert(String what, {String? store}) => {
    'id': 'x:$what',
    'kind': 'something_new',
    'what': what,
    'why': 'because',
    'since_ms': 1,
    'store': store,
  };

  Map<String, Object?> disk(String id, {String? why}) => {
    'id': id,
    'kind': 'local_disk',
    'path': '/media/$id',
    'media': 'external_disk',
    'failing': why == null ? null : {'since_ms': 1, 'why': why},
  };

  test('a healthy Agent has no problems, and Files short are said', () {
    expect(line(live()), (Tone.good, 'No problems'));
    expect(StatusLine.of(live()).details, hasLength(1));
    expect(
      StatusLine.of(live({'files_short': 1})).details.last,
      '1 File is still short of the Rule.',
    );
    expect(
      StatusLine.of(live({'files_short': 12})).details.last,
      '12 Files are still short of the Rule.',
    );
  });

  test('each thing wrong counts once', () {
    final state = live({
      'health': 'incomplete',
      'alerts': [alert('Copies cannot be put in /media/b', store: 'b')],
      'problems': ['The folder /w is missing'],
      'stores': [
        disk('a'),
        disk('b', why: 'its disk is full'),
        disk('c', why: 'it is not connected'),
      ],
    });
    expect(line(state), (Tone.trouble, '3 problems'));
    expect(StatusLine.of(state).details, [
      'Copies cannot be put in /media/b: because',
      'The folder /w is missing',
      '/media/c cannot be used now: it is not connected',
    ]);
  });

  test('many problems are cut, saying how many more', () {
    final state = live({
      'alerts': [for (var i = 0; i < 7; i++) alert('Alert $i')],
    });
    expect(line(state).$2, '7 problems');
    expect(StatusLine.of(state).details, hasLength(5));
    expect(StatusLine.of(state).details.last, startsWith('And 3 more'));
  });

  test('a Device that stopped says why', () {
    final state = live({'health': 'stopped', 'stopped': 'It was removed.'});
    expect(line(state), (Tone.trouble, 'Stopped'));
    expect(StatusLine.of(state).details, ['It was removed.']);
  });

  test('no Library is not trouble; a health not known is', () {
    expect(line(live({'health': 'no_library'})).$1, Tone.waiting);
    expect(line(live({'health': 'something_new'})), (
      Tone.trouble,
      'Update the app',
    ));
    expect(line(live({'health': 'incomplete'})).$1, Tone.trouble);
  });

  test('an Agent not reached says what to do', () {
    const both = ProtocolRange(1, 1);
    for (final (why, short) in <(AgentFailure, String)>[
      (const NotRunning('/s'), 'Agent not running'),
      (const WrongProtocol(both, Update.agent), 'Agent needs an update'),
      (const WrongProtocol(both, Update.client), 'App needs an update'),
      (const WrongProtocol(both, Update.other), 'Update needed'),
      (const NoAnswer(Duration(minutes: 2)), 'Agent not answering'),
      (const BadSocket('too long'), 'Agent not reached'),
      (const Disconnected('it closed'), 'Agent not reached'),
    ]) {
      expect(line(Down(why)), (Tone.trouble, short));
      expect(StatusLine.of(Down(why)).details, isNotEmpty);
    }
    expect(line(const Connecting()), (Tone.waiting, 'Connecting'));
  });
}
