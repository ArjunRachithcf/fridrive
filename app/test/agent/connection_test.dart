import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/connection.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/wire.dart';

import 'fake_agent.dart';

/// The client against a stand-in Agent.
void main() {
  Future<AgentConnection> connect(
    FakeAgent agent, {
    Duration timeout = callTimeout,
  }) async {
    final connection = await AgentConnection.connect(
      agent.socket,
      timeout: timeout,
    );
    addTearDown(connection.close);
    return connection;
  }

  /// The failure that connecting to an Agent answering `hello` so ends with.
  Future<Object> greetedWith(void Function(Asked) answer) async {
    final agent = await FakeAgent.start(answer, greets: false);
    try {
      await connect(agent);
    } on AgentFailure catch (e) {
      return e;
    }
    fail('it connected');
  }

  test('hello comes first, with the versions this app speaks', () async {
    final agent = await FakeAgent.start((asked) => asked.reply(null));
    final connection = await connect(agent);
    expect(connection.protocol, protocolVersion);
    await connection.call('files', {'limit': 1});
    expect(agent.asked, [
      {
        'jsonrpc': '2.0',
        'id': 1,
        'method': 'hello',
        'params': {
          'protocols': {'min': oldestProtocol, 'max': protocolVersion},
        },
      },
      {
        'jsonrpc': '2.0',
        'id': 2,
        'method': 'files',
        'params': {'limit': 1},
      },
    ]);
  });

  test('an Agent that shares no version says which side to update', () async {
    final refusal = await greetedWith(
      (asked) => asked.refuse(-32010, 'no', {
        'reason': 'wrong_protocol',
        'protocols': {'min': 90, 'max': 91},
        'update': 'client',
      }),
    );
    expect(
      refusal,
      isA<WrongProtocol>()
          .having((e) => e.update, 'update', Update.client)
          .having((e) => e.agent.max, 'newest', 91),
    );
  });

  test('an Agent from before ranges is judged by its one version', () async {
    for (final (version, side) in [
      (oldestProtocol - 1, Update.agent),
      (protocolVersion + 1, Update.client),
    ]) {
      expect(
        await greetedWith((asked) => asked.reply({'protocol': version})),
        isA<WrongProtocol>().having((e) => e.update, 'update', side),
      );
    }
  });

  test('a refusal that names no side stays as sent', () async {
    expect(
      await greetedWith(
        (asked) => asked.refuse(-32010, 'no', {'reason': 'wrong_protocol'}),
      ),
      isA<Refused>().having(
        (e) => e.error.reason,
        'reason',
        Reason.wrongProtocol,
      ),
    );
  });

  test('a Rule is set bound to what was shown of it', () async {
    final agent = await FakeAgent.start(
      (asked) => asked.reply(
        asked.method == 'rule_effect'
            ? {
                'files_short': 2,
                'copies_short': 4,
                'let_go': [
                  {'device': 'd', 'copies': 3},
                ],
                'stores': ['a', 'b'],
                'seen': 'so',
              }
            : null,
      ),
    );
    final connection = await connect(agent);
    const rule = Rule(3, 2, 1);
    final effect = await connection.ruleEffect(rule);
    expect((effect.filesShort, effect.copiesShort), (2, 4));
    expect(effect.letGo.single, (device: 'd', copies: 3));
    expect(effect.unmeetable, isNull);
    expect(effect.stores, ['a', 'b']);
    await connection.setRule(rule, effect);
    const numbers = {'min_copies': 3, 'media': 2, 'offsite': 1};
    expect(agent.asked.skip(1).map((asked) => (asked['method'])), [
      'rule_effect',
      'set_rule',
    ]);
    expect(agent.asked.skip(1).map((asked) => asked['params']), [
      numbers,
      {...numbers, 'seen': 'so'},
    ]);
  });

  test('a Store is removed with the loss that was shown said', () async {
    final agent = await FakeAgent.start((asked) => asked.reply(null));
    final connection = await connect(agent);
    for (final lost in [0, 2]) {
      await connection.removeStore(
        'a',
        Cost.fromJson({
          'copies': 3,
          'versions_lost': lost,
          'files_lost': lost,
          'versions_unreached': lost,
          'files_unreached': lost,
          'files_short': 0,
          'seen': 'x$lost',
        }),
      );
    }
    expect(agent.asked.skip(1).map((asked) => asked['params']), [
      {'store': 'a', 'lost': false, 'seen': 'x0'},
      {'store': 'a', 'lost': true, 'seen': 'x2'},
    ]);
  });

  test('replies find their calls in any order, with events between', () async {
    late Asked first;
    final agent = await FakeAgent.start((asked) {
      if (asked.method == 'files') {
        first = asked;
      } else {
        // A reply cut in two, with an event before it and one after.
        asked.event(4, 'review_changed', {'questions': 2});
        final reply = utf8.encode(
          '{"id":${asked.request['id']},"result":"Zürich"}\n',
        );
        // In the middle of the ü.
        final cut = reply.indexOf(0xc3) + 1;
        asked.bytes(reply.sublist(0, cut));
        asked.bytes(reply.sublist(cut));
        asked.event(5, 'something_new', {'more': true});
        first.reply('late');
      }
    });
    final connection = await connect(agent);
    final heard = <Pushed>[];
    connection.events.listen(heard.add);
    final files = connection.call('files');
    expect(await connection.call('review'), 'Zürich');
    expect(await files, 'late');
    expect(heard.map((e) => (e.seq, e.kind)), [
      (4, EventKind.reviewChanged),
      (5, EventKind.unknown),
    ]);
    expect(heard.first.json['questions'], 2);
  });

  test('an error keeps its reason and data; an unknown one is other', () async {
    final agent = await FakeAgent.start((asked) {
      if (asked.method == 'versions') {
        asked.refuse(-32003, 'no File there', {
          'reason': 'no_such_file',
          'path': {'display': 'caf\uFFFD', 'bytes': 'Y2Fm6Q=='},
        });
      } else {
        asked.refuse(-32099, 'no', {'reason': 'something_new', 'seen': 3});
      }
    });
    final connection = await connect(agent);
    Future<RpcError> error(String method) async {
      try {
        await connection.call(method);
      } on Refused catch (e) {
        return e.error;
      }
      fail('it was answered');
    }

    final known = await error('versions');
    expect((known.code, known.reason), (-32003, Reason.noSuchFile));
    expect(known.path!.display, 'caf\uFFFD');
    expect(known.path!.json, {'display': 'caf\uFFFD', 'bytes': 'Y2Fm6Q=='});
    final unknown = await error('files');
    expect(unknown.reason, Reason.other);
    expect(unknown.data['seen'], 3);
    expect(connection.isClosed, isFalse, reason: 'an error is an answer');
  });

  test('a path is a string or its bytes, nothing else', () {
    expect(WirePath.fromJson('/w/a.txt').json, '/w/a.txt');
    for (final json in [
      null,
      3,
      {'bytes': 'YQ=='},
      {'display': 'a', 'bytes': 'YQ==', 'more': 1},
    ]) {
      expect(() => WirePath.fromJson(json), throwsFormatException);
    }
  });

  test('status reads whole when a newer Agent says more', () async {
    final agent = await FakeAgent.start(
      (asked) => asked.reply(
        statusReply({
          'health': 'something_new',
          'more': {'a': 1},
          'stores': [
            {'id': 's1', 'kind': 'something_new', 'media': 'something_new'},
          ],
        }),
      ),
    );
    final status = await (await connect(agent)).status();
    expect(status.health, Health.other);
    expect(status.stores.single.place, isNull);
  });

  /// Every way a connection breaks fails each call waiting, and any later
  /// one, at once.
  group('no call is left waiting when', () {
    final breaks = <String, void Function(Asked)>{
      'the Agent stops midway through a reply': (asked) {
        asked.raw('{"jsonrpc":"2.0","id":2,"resu');
        asked.hangUp();
      },
      'a line is not JSON': (asked) => asked.raw('abandon ability\n'),
      'a line is not UTF-8': (asked) => asked.bytes([
        ...utf8.encode('{"id":2,"result":"'),
        0xe9,
        0x22,
        0x7d,
        0x0a,
      ]),
      'a line is JSON of another shape': (asked) => asked.raw('[1]\n'),
      'an event has no number': (asked) => asked.line({'params': {}}),
      'a reply is to no call': (asked) =>
          asked.line({'jsonrpc': '2.0', 'id': 99, 'result': null}),
      'the Agent could not read a line': (asked) => asked.line({
        'jsonrpc': '2.0',
        'id': null,
        'error': {'code': -32700, 'message': 'not JSON'},
      }),
      'a line passes the limit': (asked) => asked.raw('"${'a' * maxLine}'),
    };
    for (final MapEntry(key: name, value: breaking) in breaks.entries) {
      test(name, () async {
        final agent = await FakeAgent.start((asked) {
          if (asked.method == 'files') breaking(asked);
        });
        final connection = await connect(agent);
        final failed = throwsA(isA<AgentFailure>());
        await Future.wait([
          expectLater(connection.call('review'), failed),
          expectLater(connection.call('files'), failed),
        ]);
        await expectLater(connection.call('status'), failed);
        // What the line held may be secret.
        expect('${await connection.closed}', isNot(contains('abandon')));
      });
    }

    test('the Agent never answers', () async {
      final agent = await FakeAgent.start((_) {});
      final connection = await connect(
        agent,
        timeout: const Duration(milliseconds: 300),
      );
      final late = throwsA(isA<NoAnswer>());
      await Future.wait([
        expectLater(connection.call('files'), late),
        expectLater(connection.call('review'), late),
      ]);
      await expectLater(connection.call('status'), late);
    });

    test('the Agent never greets', () async {
      final agent = await FakeAgent.start((_) {}, greets: false);
      await expectLater(
        connect(agent, timeout: const Duration(milliseconds: 100)),
        throwsA(isA<NoAnswer>()),
      );
    });

    test('this side closes', () async {
      final agent = await FakeAgent.start((_) {});
      final connection = await connect(agent);
      final call = expectLater(
        connection.call('files'),
        throwsA(isA<Disconnected>()),
      );
      connection.close();
      await call;
    });
  });

  test('all the Versions of a File are read, page by page', () async {
    final agent = await FakeAgent.start((asked) {
      final params = asked.request['params']! as Json;
      asked.reply({
        'id': params['id'],
        'path': '/w/a',
        'versions': [
          {
            'id': params['after'] == null ? 'v1' : 'v2',
            'recorded_ms': 1,
            'size': 2,
            'path': '/w/a',
          },
        ],
        if (params['after'] == null) 'next': 'c1',
      });
    });
    final file = await (await connect(agent)).versions('f');
    expect(file.versions.map((v) => v.id), ['v1', 'v2']);
    // An Agent from before does not say who holds one.
    expect(file.versions.first.stores, isNull);
  });

  group('an operation', () {
    Json ended(String id, Json rest) => {'operation': id, ...rest};

    test('is followed to its end, also when told before the reply is read, '
        'and apart from others', () async {
      final agent = await FakeAgent.start((asked) {
        // Right behind the reply, in one go.
        asked.event(0, 'operation_ended', ended('other', {'result': {}}));
        asked.reply({'operation': 'mine'});
        asked.event(0, 'operation_progress', {
          'operation': 'mine',
          'step': 'writing',
          'done': 1,
          'total': 2,
        });
        asked.event(0, 'operation_ended', {
          'operation': 'mine',
          'result': {'to': '/w/b'},
        });
      });
      final operation = await (await connect(agent)).start('get', {'to': 'x'});
      expect(await operation.ended, {'to': '/w/b'});
      final progress = operation.progress.value!;
      expect(
        (progress.step, progress.done, progress.total),
        (Step.writing, 1, 2),
      );
      expect(agent.asked.last['params'], {
        'method': 'get',
        'params': {'to': 'x'},
      });
    });

    test('that is refused says why, and one is asked to stop', () async {
      late Asked started;
      final agent = await FakeAgent.start((asked) {
        if (asked.method == 'start') {
          started = asked;
          return asked.reply({'operation': '7'});
        }
        expect(asked.request['params'], {'operation': '7'});
        asked.reply({'stopping': true});
        started.event(0, 'operation_ended', {
          'operation': '7',
          'error': {
            'code': -32000,
            'message': 'x',
            'data': {'reason': 'cancelled'},
          },
        });
      });
      final operation = await (await connect(agent)).start('get', {});
      final end = expectLater(
        operation.ended,
        throwsA(
          isA<Refused>().having(
            (e) => e.error.reason,
            'reason',
            Reason.cancelled,
          ),
        ),
      );
      expect(await operation.cancel(), isTrue);
      await end;
    });

    test('ends, not known how, with the connection', () async {
      late Asked started;
      final agent = await FakeAgent.start((asked) {
        started = asked;
        asked.reply({'operation': '7'});
      });
      final operation = await (await connect(agent)).start('restore', {});
      final end = expectLater(operation.ended, throwsA(isA<Disconnected>()));
      started.hangUp();
      await end;
    });
  });

  test('a line as long as the limit is read, and none longer sent', () async {
    late int length;
    final agent = await FakeAgent.start((asked) {
      const envelope = '{"id":2,"result":""}';
      length = maxLine - envelope.length;
      asked.raw('{"id":2,"result":"${'a' * length}"}\n');
    });
    final connection = await connect(agent);
    expect(await connection.call('files'), hasLength(length));
    await expectLater(
      connection.call('files', {'query': 'a' * maxLine}),
      throwsA(isA<TooLong>()),
    );
    expect(agent.asked, hasLength(2), reason: 'it was not sent');
    expect(connection.isClosed, isFalse);
  });

  test('no Agent at the socket is told from other failures', () async {
    final gone = await FakeAgent.start((_) {});
    await gone.stop();
    await expectLater(connect(gone), throwsA(isA<NotRunning>()));
  });
}
