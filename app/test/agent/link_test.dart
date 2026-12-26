import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/connection.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';

import 'fake_agent.dart';

/// Waits too short to notice, but for `status` read unasked: never, in the
/// time a test takes.
Pace quick({
  Duration betweenReads = const Duration(milliseconds: 1),
  Duration unasked = const Duration(hours: 1),
  Duration steady = Duration.zero,
  Duration answer = const Duration(minutes: 1),
}) => Pace(
  firstRetry: const Duration(milliseconds: 1),
  lastRetry: const Duration(milliseconds: 20),
  betweenReads: betweenReads,
  unasked: unasked,
  steady: steady,
  answer: answer,
);

/// The link that keeps the app and the Agent together, against a stand-in.
void main() {
  AgentLink linkTo(String socket, {Pace? pace}) {
    final link = AgentLink(socket, pace: pace ?? quick());
    addTearDown(link.dispose);
    return link;
  }

  /// Answers `status` with nothing wrong, and any other call with a page of
  /// no Files.
  void well(Asked asked) => asked.reply(
    asked.method == 'status' ? statusReply() : {'files': <Json>[]},
  );

  Json alert(String id) => {
    'alert': {'id': id, 'what': id, 'why': 'because', 'since_ms': 1},
  };

  /// Calls [ask] over and over for long enough that anything the link does
  /// unasked, all of it due within some ms, has happened.
  Future<void> askingAWhile(Future<Object?> Function() ask) async {
    final since = Stopwatch()..start();
    while (since.elapsed < const Duration(milliseconds: 200)) {
      await ask();
    }
  }

  test('it subscribes, then reads status once while nothing changes', () async {
    final agent = await FakeAgent.start(well);
    final link = linkTo(agent.socket);
    await until<Live>(link);
    await askingAWhile(() => link.shortFiles(limit: 1));
    expect(
      [
        for (final request in agent.asked)
          if (request['method'] != 'short_files') request['method'],
      ],
      ['hello', 'subscribe', 'devices', 'status'],
    );
  });

  test(
    'an event changes what is shown at once; an older one does not',
    () async {
      late Asked last;
      final agent = await FakeAgent.start((asked) {
        if (asked.method != 'status') return well(asked);
        last = asked;
        asked.reply(statusReply({'events_seq': 5}));
      });
      final link = linkTo(agent.socket);
      await until<Live>(link);
      last.event(5, 'alert_raised', alert('old'));
      last.event(6, 'alert_raised', alert('new'));
      final live = await until<Live>(link, (s) => s.status.alerts.isNotEmpty);
      expect(live.status.alerts.map((a) => a.what), ['new']);
      // It says what changed itself: `status` is not read for it.
      await askingAWhile(() => link.shortFiles(limit: 1));
      expect(agent.asked.where((a) => a['method'] == 'status'), hasLength(1));
    },
  );

  test('an event told while status is read is kept if newer', () async {
    final agent = await FakeAgent.start((asked) {
      if (asked.method != 'status') return well(asked);
      asked.event(5, 'alert_raised', alert('old'));
      asked.event(6, 'alert_raised', alert('new'));
      asked.reply(statusReply({'events_seq': 5}));
    });
    final live = await until<Live>(linkTo(agent.socket));
    expect(live.status.alerts.map((a) => a.what), ['new']);
  });

  test('what no event carries is read again, at most so often', () async {
    const floor = Duration(milliseconds: 300);
    final clock = Stopwatch()..start();
    final asked = <Duration>[];
    final agent = await FakeAgent.start((ask) {
      if (ask.method != 'status') return well(ask);
      asked.add(clock.elapsed);
      ask.reply(statusReply({'events_seq': asked.length}));
      // The Library changes all the time, or events were missed.
      asked.length.isOdd
          ? ask.event(asked.length + 1, 'catalog_changed')
          : ask.event(0, 'missed');
    });
    final link = linkTo(agent.socket, pace: quick(betweenReads: floor));
    await until<Live>(link, (s) => s.read == 3);
    expect(asked[1] - asked[0], greaterThanOrEqualTo(floor));
    expect(asked[2] - asked[1], greaterThanOrEqualTo(floor));
  });

  test('what the person did is read at once, however long the wait', () async {
    var questions = 2;
    final agent = await FakeAgent.start((asked) {
      switch (asked.method) {
        case 'status':
          asked.reply(statusReply({'questions': questions}));
        case 'rename_device':
          questions--;
          asked.reply(<String, Object?>{});
        case 'start':
          asked.reply({'operation': 'o1'});
          questions--;
          asked.event(0, 'operation_ended', {
            'operation': 'o1',
            'result': <String, Object?>{},
          });
        default:
          well(asked);
      }
    });
    final link = linkTo(
      agent.socket,
      pace: quick(betweenReads: const Duration(hours: 1)),
    );
    await until<Live>(link);
    await link.renameDevice('k1', 'studio');
    await until<Live>(link, (s) => s.status.questions == 1);
    // So is what goes on for a while, once it ended.
    await link.start('get', {});
    await until<Live>(link, (s) => s.status.questions == 0);
    // Once each, and not for what changes nothing.
    await askingAWhile(() => link.shortFiles(limit: 1));
    expect(agent.asked.where((a) => a['method'] == 'status'), hasLength(3));
  });

  test('status is read again now and then without any event', () async {
    var reads = 0;
    final agent = await FakeAgent.start((asked) {
      if (asked.method != 'status') return well(asked);
      asked.reply(statusReply({'files_short': reads++}));
    });
    final link = linkTo(
      agent.socket,
      pace: quick(unasked: const Duration(milliseconds: 5)),
    );
    await until<Live>(link, (s) => s.status.filesShort == 2);
  });

  test('an Agent that hangs is no longer shown as well', () async {
    var reads = 0;
    final agent = await FakeAgent.start((asked) {
      if (asked.method == 'status' && reads++ > 0) return;
      well(asked);
    });
    final link = linkTo(
      agent.socket,
      pace: quick(
        unasked: const Duration(milliseconds: 5),
        answer: const Duration(milliseconds: 100),
      ),
    );
    await until<Live>(link);
    expect((await until<Down>(link)).why, isA<NoAnswer>());
  });

  test('a busy Agent is waited for, not asked again', () async {
    // Behind a long call, as while a Library is recovered, each of these
    // waits.
    for (final method in ['subscribe', 'status']) {
      late Asked waiting;
      final agent = await FakeAgent.start(
        (asked) => asked.method == method ? waiting = asked : well(asked),
      );
      final link = linkTo(
        agent.socket,
        pace: quick(answer: const Duration(milliseconds: 100)),
      );
      expect((await until<Down>(link)).why, isA<NoAnswer>());
      final own = await AgentConnection.connect(agent.socket);
      addTearDown(own.close);
      await askingAWhile(() => own.call('files'));
      expect(agent.connections, 2, reason: 'the link’s one, and this one');
      waiting.reply(method == 'status' ? statusReply() : null);
      await until<Live>(link);
      expect(agent.asked.where((a) => a['method'] == method), hasLength(1));
    }
  });

  test('a status that took long may take as long again', () async {
    var reads = 0;
    final agent = await FakeAgent.start((asked) {
      if (asked.method != 'status' || ++reads > 2) return well(asked);
      // The second well past the usual time, and well within the first's.
      Timer(
        reads == 1
            ? const Duration(milliseconds: 1200)
            : const Duration(milliseconds: 500),
        () => well(asked),
      );
    });
    final link = linkTo(
      agent.socket,
      pace: quick(
        unasked: const Duration(milliseconds: 5),
        answer: const Duration(milliseconds: 300),
      ),
    );
    final states = <String>[];
    link.addListener(() => states.add('${link.value.runtimeType}'));
    await until<Live>(link, (s) => s.read == 3);
    expect(states, ['Down', 'Live', 'Live', 'Live']);
  });

  test('how long an Agent has not answered is counted from the first time, '
      'over new connections, until it answers', () async {
    var time = DateTime(2026, 12, 23, 14);
    var hangs = true;
    late Asked last;
    final agent = await FakeAgent.start((asked) {
      last = asked;
      if (!hangs) well(asked);
    });
    final link = AgentLink(
      agent.socket,
      pace: quick(answer: const Duration(milliseconds: 50)),
      clock: () => time,
    );
    addTearDown(link.dispose);
    final first = (await until<Down>(link)).since!;
    expect(time.difference(first), const Duration(milliseconds: 50));
    time = time.add(const Duration(minutes: 11));
    // The call it waits on ends in an answer; the next has none.
    final before = link.value;
    last.reply(null);
    expect((await until<Down>(link, (s) => s != before)).since, first);
    hangs = false;
    well(last);
    await until<Live>(link);
  });

  test('without a socket to try, every call says why', () async {
    final link = AgentLink.none(const BadSocket('too long'));
    addTearDown(link.dispose);
    expect((link.value as Down).why, isA<BadSocket>());
    await expectLater(link.versions('f'), throwsA(isA<BadSocket>()));
  });

  test('the Devices have their names, also a new one', () async {
    late Asked last;
    final agent = await FakeAgent.start(
      (asked) {
        if (asked.method == 'status') last = asked;
        well(asked);
      },
      devices: [
        {'device': 'k1', 'name': 'studio', 'this': true},
        {'device': 'k2'},
      ],
    );
    final link = linkTo(agent.socket);
    final live = await until<Live>(link);
    expect(live.names, {'k1': 'studio'});
    expect(live.self, 'k1');
    last.event(1, 'device_changed', {
      'device': {'device': 'k2', 'name': 'laptop'},
    });
    await until<Live>(link, (s) => s.names['k2'] == 'laptop');
    // One that joins is the last, and one removed is gone.
    last.event(2, 'device_changed', {
      'device': {'device': 'k3', 'platform': 'linux'},
    });
    last.event(3, 'device_gone', {'device': 'k2'});
    final then = await until<Live>(link, (s) => s.names['k2'] == null);
    expect(then.devices.map((d) => (d.key, d.platform)), [
      ('k1', null),
      ('k3', 'linux'),
    ]);
  });

  test(
    'it connects again after the Agent stops midway, and restarts',
    () async {
      final states = <String>[];
      final first = await FakeAgent.start(well);
      final link = linkTo(first.socket);
      link.addListener(() => states.add('${link.value.runtimeType}'));
      await until<Live>(link);
      await first.stop();
      final down = await until<Down>(link);
      expect(down.why, isA<NotRunning>());
      expect(states, ['Live', 'Connecting', 'Down']);

      // One that hangs up in the middle of its reply is tried again too.
      var hung = 0;
      final second = await FakeAgent.start((asked) {
        if (asked.method == 'status' && hung++ < 2) {
          asked.raw('{"jsonrpc":');
          return asked.hangUp();
        }
        well(asked);
      }, socket: first.socket);
      await until<Live>(link);
      expect(second.connections, 3);
    },
  );

  test('an Agent that keeps ending is shown as down until it lasts', () async {
    late FakeAgent agent;
    agent = await FakeAgent.start((asked) {
      well(asked);
      if (asked.method == 'status' && agent.connections <= 6) asked.hangUp();
    });
    final link = linkTo(
      agent.socket,
      pace: quick(steady: const Duration(milliseconds: 100)),
    );
    final states = <String>[];
    link.addListener(() {
      final state = '${link.value.runtimeType}';
      if (states.lastOrNull != state) states.add(state);
    });
    await until<Down>(link);
    await until<Live>(link);
    expect(states, ['Live', 'Down', 'Live']);
    expect(agent.connections, 7);
  });

  test('an Agent that shares no version is told, and tried again', () async {
    var version = protocolVersion + 1;
    final agent = await FakeAgent.start((asked) {
      asked.method == 'hello'
          ? asked.reply({'protocol': version})
          : well(asked);
    }, greets: false);
    final link = linkTo(agent.socket);
    final down = await until<Down>(link);
    expect((down.why as WrongProtocol).update, Update.client);
    version = protocolVersion;
    await until<Live>(link);
  });

  test('the wait between tries grows, and stops growing', () {
    const pace = Pace();
    expect(
      [for (var failed = 0; failed < 7; failed++) pace.retry(failed)],
      [
        for (final ms in [250, 500, 1000, 2000, 4000, 5000, 5000])
          Duration(milliseconds: ms),
      ],
    );
    expect(pace.retry(100000), pace.lastRetry);
  });

  test('once disposed it closes its connection and tries no more', () async {
    final closed = Completer<void>();
    final agent = await FakeAgent.start(
      well,
      onClosed: () {
        if (!closed.isCompleted) closed.complete();
      },
    );
    final link = AgentLink(agent.socket, pace: quick());
    await until<Live>(link);
    link.dispose();
    await closed.future;
    final own = await AgentConnection.connect(agent.socket);
    addTearDown(own.close);
    await askingAWhile(() => own.call('files'));
    expect(agent.connections, 2, reason: 'the link’s, and this one');
  });
}
