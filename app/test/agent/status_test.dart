import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/wire.dart';

import 'fake_agent.dart' show statusReply;

/// What an event says takes its place in what `status` said.
void main() {
  Pushed event(String kind, Json rest) =>
      Pushed.fromJson({'seq': 9, 'event': kind, ...rest});

  Json store(String id, {int toPut = 0}) => {
    'id': id,
    'kind': 'vault',
    'media': 'device_disk',
    'copies_to_put': toPut,
  };
  Json alert(String id, String what) => {
    'id': id,
    'what': what,
    'why': 'because',
    'since_ms': 1,
  };

  test('an event puts one thing in the place of the same one', () {
    var status = Status.fromJson(
      statusReply({
        'files': 7,
        'stores': [store('a'), store('b')],
        'alerts': [alert('x', 'old'), alert('y', 'stays')],
      }),
    );
    void take(String kind, Json rest) =>
        status = status.after(event(kind, rest));

    take('store_changed', {'store': store('a', toPut: 3)});
    take('store_changed', {'store': store('c')});
    expect(status.stores.map((s) => (s.id, s.copiesToPut)), [
      ('a', 3),
      ('b', 0),
      ('c', 0),
    ]);
    // The room is as last read, as no event says it.
    status = Status.fromJson(
      statusReply({
        'files': 7,
        'alerts': [alert('x', 'old'), alert('y', 'stays')],
        'stores': [
          {
            ...store('a'),
            'space': {'free': 1, 'total': 2},
          },
          store('b'),
        ],
      }),
    );
    take('store_changed', {'store': store('a', toPut: 3)});
    expect(status.stores.map((s) => s.room), [(free: 1, total: 2), null]);
    take('alert_raised', {'alert': alert('x', 'new')});
    expect(status.alerts.map((a) => a.what), ['new', 'stays']);
    take('alert_cleared', {'id': 'x'});
    expect(status.alerts.map((a) => a.what), ['stays']);
    take('sync_changed', {
      'sync': {'device': 'k', 'held_back': 'ahead'},
    });
    expect(status.syncs.single.heldBack, HeldBack.ahead);
    take('join_asked', {
      'id': 'r',
      'device': 'n',
      'code': '123-456',
      'until_ms': 7,
    });
    expect(status.joinsAsked.single.untilMs, 7);
    take('join_ask_ended', {'device': 'n'});
    expect(status.joinsAsked, isEmpty);
    take('review_changed', {'questions': 4});
    expect(status.questions, 4);
    take('rule_changed', {
      'rule': {'min_copies': 3},
      'unmeetable': {
        'needs': [
          {
            'media': {
              'more': 2,
              'of': ['external_disk', 'something_new'],
            },
          },
          {'something_new': 1},
        ],
        'ways': [
          [
            {'step': 'add_store'},
            {'step': 'something_new'},
          ],
        ],
      },
    });
    expect((status.rule!.copies, status.rule!.media), (3, 1));
    final [kinds, odd] = status.unmeetable!.needs;
    expect((kinds.kind, kinds.more), (NeedKind.media, 2));
    expect(kinds.of, [Media.externalDisk, Media.other]);
    expect(kinds.ways, [Next.addStore, Next.other]);
    expect(odd.kind, NeedKind.other);
    expect(odd.ways, isEmpty);
    take('rule_changed', {'rule_catching_up': true});
    expect((status.rule, status.unmeetable), (null, null));
    expect(status.ruleCatchingUp, isTrue);
    take('health_changed', {
      'health': 'incomplete',
      'why_incomplete': [
        {'kind': 'something_new', 'what': 'odd'},
      ],
      'problems_total': 6000,
    });
    expect(status.health, Health.incomplete);
    expect(status.problems.single.kind, ProblemKind.other);
    expect(status.problemsTotal, 6000);
    take('health_changed', {'health': 'ok'});
    expect(status.health, Health.ok);
    expect(status.problems, isEmpty);
    expect(status.problemsTotal, 0);

    final same = status;
    take('something_new', {});
    expect(status, same);
    expect(status.files, 7);
  });
}
