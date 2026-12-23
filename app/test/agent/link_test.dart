import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';

import 'fake_agent.dart';

/// Waits too short to notice.
const quick = Pace(
  firstRetry: Duration(milliseconds: 1),
  lastRetry: Duration(milliseconds: 20),
  betweenReads: Duration(milliseconds: 1),
);

/// The link that keeps the app and the Agent together, against a stand-in.
void main() {
  AgentLink linkTo(String socket, {Pace pace = quick}) {
    final link = AgentLink(socket, pace: pace);
    addTearDown(link.dispose);
    return link;
  }

  test('it subscribes, then reads status once while nothing changes', () async {
    final agent = await FakeAgent.start((asked) {
      asked.reply(asked.method == 'status' ? statusReply() : null);
      // One the status already shows, as `events_seq` says.
      if (asked.method == 'status') asked.event(0, 'something_new');
    });
    final link = linkTo(agent.socket);
    expect((await until<Live>(link)).status.health, Health.ok);
    expect(agent.asked.map((r) => r['method']), [
      'hello',
      'subscribe',
      'status',
    ]);
  });

  test(
    'an event past the status shown reads it again; an older one does not',
    () async {
      var reads = 0;
      late Asked last;
      final agent = await FakeAgent.start((asked) {
        if (asked.method != 'status') return asked.reply(null);
        last = asked;
        reads++;
        asked.reply(statusReply({'files_short': reads, 'events_seq': 5}));
      });
      final link = linkTo(agent.socket);
      await until<Live>(link);
      last.event(5, 'catalog_changed');
      // Never skipped, though it has no number: the state is read again.
      last.event(0, 'missed');
      await until<Live>(link, (s) => s.status.filesShort == 2);
      last.event(6, 'alert_raised');
      // From now on 6 is always newer than what `status` says it shows, as a
      // wrong Agent might say; the reads stay apart by the pace.
      await until<Live>(link, (s) => s.status.filesShort >= 3);
    },
  );

  test(
    'status is read again now and then, as no event tells of health',
    () async {
      var reads = 0;
      final agent = await FakeAgent.start(
        (asked) => asked.reply(
          asked.method == 'status'
              ? statusReply({'health': reads++ == 0 ? 'ok' : 'incomplete'})
              : null,
        ),
      );
      final link = linkTo(
        agent.socket,
        pace: const Pace(unasked: Duration(milliseconds: 5)),
      );
      // Reads come at least `betweenReads` apart, which is left as it is.
      final live = await until<Live>(
        link,
        (s) => s.status.health == Health.incomplete,
      );
      expect(live.status.health, Health.incomplete);
    },
  );

  test(
    'it connects again after the Agent stops midway, and restarts',
    () async {
      final states = <String>[];
      void answer(Asked asked) =>
          asked.reply(asked.method == 'status' ? statusReply() : null);
      final first = await FakeAgent.start(answer);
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
        answer(asked);
      }, socket: first.socket);
      await until<Live>(link);
      expect(second.connections, 3);
    },
  );

  test('an Agent that shares no version is told, and tried again', () async {
    var version = protocolVersion + 1;
    final agent = await FakeAgent.start((asked) {
      asked.reply(switch (asked.method) {
        'hello' => {'protocol': version},
        'status' => statusReply(),
        _ => null,
      });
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
      (asked) => asked.reply(asked.method == 'status' ? statusReply() : null),
      onClosed: closed.complete,
    );
    final link = AgentLink(agent.socket, pace: quick);
    await until<Live>(link);
    link.dispose();
    await closed.future;
    expect(agent.connections, 1);
  });
}
