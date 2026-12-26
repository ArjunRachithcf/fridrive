import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/look/pressable.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/rule_picture.dart';

import 'harness.dart';

void main() {
  setUpAll(loadFonts);

  Json rule(int copies, int media, int offsite) => {
    'min_copies': copies,
    'media': media,
    'offsite': offsite,
  };
  Live ruled(Json? rule, [Json rest = const {}, int read = 0]) => live(
    {
      'files': 9,
      'stores': stores,
      'syncs': [
        {'device': 'aaaaaaaa1', 'last_sync_ms': past(Duration.zero)},
      ],
      'rule': ?rule,
      ...rest,
    },
    names,
    read,
  );
  final usual = rule(2, 2, 1);

  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester,
    FakeCalls calls, [
    Live? state,
  ]) async {
    final agent = await tester.show(
      state ?? ruled(usual),
      reduceMotion: true,
      calls: calls,
      size: const Size(1280, 1500),
    );
    await tester.tap(find.text('Rules').first);
    await tester.pumpAndSettle();
    return agent;
  }

  Future<void> tapOn(WidgetTester tester, String text) async {
    await tester.tap(find.text(text));
    await tester.pumpAndSettle();
  }

  Future<void> press(WidgetTester tester, String label) =>
      tester.tapOn(find.bySemanticsLabel(label));

  /// Has one more copy asked for, or one less.
  Future<void> oneMore(WidgetTester tester) =>
      press(tester, 'How many copies: one more');
  Future<void> oneLess(WidgetTester tester) =>
      press(tester, 'How many copies: one less');

  /// What the picture says of where the Copies would go.
  String picture(WidgetTester tester) => tester
      .widget<Semantics>(
        find
            .descendant(
              of: find.byType(RulePicture),
              matching: find.byType(Semantics),
            )
            .first,
      )
      .properties
      .label!;

  WordButton save(WidgetTester tester) => tester.widget<WordButton>(
    find.byWidgetPredicate(
      (w) => w is WordButton && w.label == 'Save the rule',
    ),
  );
  bool can(WidgetTester tester) => save(tester).onPress != null;

  testWidgets('a Rule that is met is said, and where the Copies are', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..effects = {
        (2, 2, 1): effect(stores: ['here', 'proton']),
      };
    await open(tester, calls);
    expect(
      find.text(
        'Each file should have 2 copies, on 2 kinds of storage, 1 of them in '
        'another location.',
      ),
      findsOne,
    );
    expect(find.textContaining('cannot hold'), findsNothing);
    expect(find.textContaining('It is the rule now'), findsOne);
    expect(find.text('All your files have their copies.'), findsOne);
    expect(calls.rules, [(2, 2, 1)]);
    expect(
      picture(tester),
      'A file saved on this device would have a copy on Proton Drive, laptop',
    );
    expect(can(tester), isFalse);
  });

  testWidgets('the picture follows what the Agent says, and says nothing '
      'before', (tester) async {
    final calls = FakeCalls()
      ..effects = {
        (1, 1, 0): effect(stores: ['here']),
        (3, 2, 1): effect(
          stores: ['here', 'disk', 'studio'],
          copies: 9,
          files: 9,
          unmeetable: lacking,
        ),
      };
    final agent = await open(tester, calls);
    await tapOn(tester, 'One copy');
    expect(picture(tester), endsWith('would have a copy on laptop'));
    calls.holdEffect = Completer();
    await tapOn(tester, 'Three copies, one elsewhere');
    expect(picture(tester), startsWith('It is not known yet'));
    calls.holdEffect!.complete();
    await tester.pumpAndSettle();
    expect(
      picture(tester),
      'A file saved on this device would have a copy on disk, studio, laptop. '
      'Your places cannot hold all of them yet',
    );
    expect(
      find.text(
        'Studio would hold copies on its own disk, as no other place is left.',
      ),
      findsOne,
    );

    // A place that goes away is in it no more.
    calls.effects = {
      (3, 2, 1): effect(stores: ['here', 'studio'], seen: 'less'),
    };
    agent.value = ruled(usual, {
      'stores': [
        for (final store in stores)
          if (store['id'] != 'disk') store,
      ],
    });
    await tester.pumpAndSettle();
    expect(picture(tester), endsWith('a copy on studio, laptop'));
  });

  testWidgets('every place that would hold a Copy is shown, however many', (
    tester,
  ) async {
    final many = [
      for (var n = 0; n < 9; n++)
        {'id': 'd$n', 'kind': 'local_disk', 'path': '/media/number $n'},
    ];
    final calls = FakeCalls()
      ..effects = {
        (5, 1, 0): effect(stores: ['here', for (var n = 0; n < 7; n++) 'd$n']),
        (1, 1, 0): effect(),
      };
    await open(
      tester,
      calls,
      ruled(rule(5, 1, 0), {
        'stores': [...stores, ...many],
      }),
    );
    for (var n = 0; n < 7; n++) {
      expect(find.text('number $n'), findsOne);
    }
    expect(find.text('and 5 more places'), findsOne);
    await tapOn(tester, 'One copy');
    expect(find.text('and 8 more places'), findsOne);
  });

  testWidgets('a Rule not met says what it takes, each with its step', (
    tester,
  ) async {
    final calls = FakeCalls();
    await open(
      tester,
      calls,
      ruled(usual, {'files_short': 4, 'unmeetable': lacking}),
    );
    expect(find.text('1 more place in another location'), findsOne);
    expect(
      find.text('1 more kind of storage: an external disk or the cloud'),
      findsOne,
    );
    expect(find.text('2 more places of any kind'), findsOne);
    expect(find.textContaining('4 files lack copies'), findsOne);
    expect(find.text('Add Proton Drive…'), findsNWidgets(2));
    expect(find.text('Add a disk…'), findsNWidgets(2));

    await tester.tap(find.text('Add a disk…').first);
    await tester.pumpAndSettle();
    expect(find.byType(EditableText), findsOne);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    // This week lists none that no copying helps.
    expect(find.text('Show the files'), findsNothing);
    await tapOn(tester, 'Choose what your places can hold');
    expect(calls.rules, [(2, 2, 1), (1, 1, 0)]);
    expect(calls.toDevices, isEmpty, reason: 'choosing saves nothing');

    await tapOn(tester, 'Let a device in');
    expect(find.text('What to ask for'), findsNothing);
    expect(find.bySemanticsLabel('Copy the ticket'), findsNothing);
    expect(find.text('Let a device in'), findsOne);
  });

  testWidgets('Files that only wait for their copies are shown', (
    tester,
  ) async {
    await open(
      tester,
      FakeCalls(),
      ruled(usual, {
        'files_short': 1,
        'short': [shortFile(1)],
      }),
    );
    expect(find.textContaining('1 file lacks copies'), findsOne);
    await tapOn(tester, 'Show the files');
    expect(find.text('lake 1.jpg'), findsOne);
  });

  testWidgets('what raising it takes is said before, then saved once', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..effects = {
        (3, 2, 1): effect(
          unmeetable: lacking,
          files: 9,
          copies: 12,
          seen: 'raised',
        ),
      };
    final agent = await open(tester, calls);
    await tapOn(tester, 'Your own');
    expect(calls.rules, [(2, 2, 1)], reason: 'nothing changed yet');
    await oneMore(tester);
    expect(calls.rules, [(2, 2, 1), (3, 2, 1)]);
    expect(find.text('Set each number yourself.'), findsOne);
    expect(
      find.textContaining(
        'It takes 1 more place in another location, and 1 more kind of '
        'storage',
      ),
      findsOne,
    );
    expect(
      find.text(
        '9 files lack 12 copies for this. FriDrive makes them by itself, as '
        'far as there are places.',
      ),
      findsOne,
    );
    expect(find.textContaining('No copy is removed'), findsNothing);
    expect(can(tester), isTrue);

    await tester.tap(find.text('Save'));
    await tester.tap(find.text('Save'), warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(calls.toDevices, ['rule 3 2 1 as raised']);
    // Until the Agent tells it as the Rule there is nothing more to save.
    expect(can(tester), isFalse);
    // Nor does anything still speak of the one before.
    expect(
      find.bySemanticsLabel(
        RegExp(r'Three copies, one elsewhere, the rule now'),
      ),
      findsOne,
    );
    expect(find.text('the rule now'), findsOne);
    expect(find.textContaining('have their copies'), findsNothing);
    agent.value = ruled(rule(3, 2, 1));
    await tester.pumpAndSettle();
    expect(find.textContaining('It is the rule now'), findsOne);
    expect(find.textContaining('changed elsewhere'), findsNothing);
    expect(can(tester), isFalse);
  });

  testWidgets('lowering it says which Copies are let go of, and what stays', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..effects = {
        (1, 1, 0): effect(letGo: {'dddddddd4': 1, 'aaaaaaaa1': 1200}),
      };
    await open(tester, calls);
    await tapOn(tester, 'Two copies, anywhere');
    expect(
      find.textContaining('No copy is removed, and no saved version is lost'),
      findsOne,
    );
    await tapOn(tester, 'One copy');
    expect(
      find.textContaining('About 1 copy on this device is let go of'),
      findsOne,
    );
    expect(
      find.textContaining('About 1,200 copies on studio are let go of'),
      findsOne,
    );
    expect(find.textContaining('No other copy is removed'), findsOne);
    expect(find.textContaining('have to be made anew'), findsOne);
    await tapOn(tester, 'Leave it as it is');
    expect(find.textContaining('let go of'), findsNothing);
    expect(can(tester), isFalse);
  });

  testWidgets('only what the Agent says of the last choice can be saved', (
    tester,
  ) async {
    final first = Completer<void>();
    final calls = FakeCalls()
      ..effects = {
        (1, 1, 0): effect(letGo: {'dddddddd4': 7}, seen: 'one'),
        (3, 2, 1): effect(files: 5, copies: 5, seen: 'three'),
      }
      ..holdEffect = first;
    await open(tester, calls);
    await tapOn(tester, 'One copy');
    expect(find.text('Looking at what this does…'), findsOne);
    expect(can(tester), isFalse);
    calls.holdEffect = null;
    await tapOn(tester, 'Three copies, one elsewhere');
    first.complete();
    await tester.pumpAndSettle();
    expect(find.textContaining('5 files lack 5 copies'), findsOne);
    expect(find.textContaining('let go of'), findsNothing);
    // What was said of one choice does not stand for the next.
    calls.holdEffect = Completer();
    await tapOn(tester, 'One copy');
    expect(find.textContaining('5 files lack'), findsNothing);
    expect(can(tester), isFalse);
    calls.holdEffect = null;
    await tapOn(tester, 'Three copies, one elsewhere');
    await tapOn(tester, 'Save');
    expect(calls.toDevices, ['rule 3 2 1 as three']);
  });

  testWidgets('a Rule that cannot be is not saved, and says why', (
    tester,
  ) async {
    final calls = FakeCalls();
    await open(tester, calls);
    await tapOn(tester, 'Your own');
    await oneLess(tester);
    expect(find.textContaining('These do not go together'), findsOne);
    expect(can(tester), isFalse);
    expect(picture(tester), startsWith('It is not known yet'));
    calls.broken = refused('unreachable');
    await oneMore(tester);
    await oneMore(tester);
    expect(find.textContaining('did not say what this does'), findsOne);
    expect(can(tester), isFalse);
  });

  testWidgets('what it does is shown again once it is another, and a press '
      'just then saves nothing', (tester) async {
    final calls = FakeCalls()..effects = {(1, 1, 0): effect(seen: 'before')};
    final agent = await open(tester, calls);
    await tapOn(tester, 'One copy');
    calls.effects = {
      (1, 1, 0): effect(letGo: {'dddddddd4': 3}, seen: 'after'),
    };
    agent.value = ruled(usual, const {}, 1);
    await tester.pump();
    await tester.pump();
    expect(find.textContaining('3 copies on this device'), findsOne);
    expect(save(tester).early, isTrue);
    await tester.tap(find.text('Save'));
    await tester.pump();
    expect(calls.toDevices, isEmpty);
    expect(find.textContaining('Nothing was saved'), findsOne);
    await tester.pump(settling);
    await tapOn(tester, 'Save');
    expect(calls.toDevices, ['rule 1 1 0 as after']);
  });

  testWidgets('one that does something else by then is not saved, and shown '
      'anew', (tester) async {
    final calls = FakeCalls()
      ..effects = {(1, 1, 0): effect(seen: 'before')}
      ..failing.add(refused('changed_since'));
    await open(tester, calls);
    await tapOn(tester, 'One copy');
    calls.effects = {
      (1, 1, 0): effect(letGo: {'dddddddd4': 3}, seen: 'after'),
    };
    await tester.tap(find.text('Save'));
    await tester.pump();
    await tester.pump();
    expect(find.text('The rule was not saved'), findsOne);
    expect(find.textContaining('What it does changed just now'), findsOne);
    expect(find.textContaining('3 copies on this device'), findsOne);
    await tester.pump(settling);
    await tapOn(tester, 'Save');
    expect(calls.toDevices.last, 'rule 1 1 0 as after');
  });

  testWidgets('a Rule changed elsewhere is said, and the choice kept', (
    tester,
  ) async {
    final calls = FakeCalls();
    final agent = await open(tester, calls);
    await tapOn(tester, 'One copy');
    tester.takeAnnouncements();
    agent.value = ruled(rule(4, 2, 1));
    await tester.pumpAndSettle();
    expect(calls.rules, [(2, 2, 1), (1, 1, 0), (1, 1, 0)]);
    const told =
        'The rule was changed elsewhere just now. Each file should have 4 '
        'copies, on 2 kinds of storage, 1 of them in another location. What '
        'you chose here is not saved.';
    expect(find.text(told), findsOne);
    expect(tester.takeAnnouncements().map((a) => a.message), contains(told));
    expect(calls.toDevices, isEmpty);

    // To what was chosen here: nothing is left to save.
    agent.value = ruled(rule(1, 1, 0));
    await tester.pumpAndSettle();
    expect(find.text(told), findsNothing);
    expect(can(tester), isFalse);
  });

  testWidgets('a Rule saved here is not said to be changed elsewhere, though '
      'another was chosen by then', (tester) async {
    final calls = FakeCalls();
    final agent = await open(tester, calls);
    await tapOn(tester, 'One copy');
    await tapOn(tester, 'Save');
    expect(calls.toDevices, ['rule 1 1 0 as seen']);
    await tapOn(tester, 'Two copies, anywhere');
    agent.value = ruled(rule(1, 1, 0));
    await tester.pumpAndSettle();
    expect(find.textContaining('changed elsewhere'), findsNothing);
    expect(can(tester), isTrue);
    // By another Device after it, it is.
    agent.value = ruled(rule(3, 2, 1));
    await tester.pumpAndSettle();
    expect(find.textContaining('changed elsewhere'), findsOne);
  });

  testWidgets('more places than copies asked for are explained', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..effects = {
        (2, 2, 1): effect(stores: ['here', 'disk', 'proton']),
        (2, 1, 0): effect(stores: ['here', 'disk']),
      };
    await open(tester, calls);
    final more = find.textContaining('more places than 2 copies');
    expect(more, findsOne);
    await tapOn(tester, 'Two copies, anywhere');
    expect(more, findsNothing);
  });

  testWidgets('a Rule set beyond the most to choose can be lowered', (
    tester,
  ) async {
    final calls = FakeCalls();
    await open(tester, calls, ruled(rule(9, 2, 4)));
    expect(find.text('Set each number yourself.'), findsOne);
    final semantics = tester.ensureSemantics();
    expect(find.bySemanticsLabel(RegExp('^How many copies: 9')), findsOne);
    expect(find.bySemanticsLabel(RegExp('^In another location: 4')), findsOne);
    // No more than that, and the focus stays where it is.
    await oneMore(tester);
    expect(calls.rules, [(9, 2, 4)]);
    expect(
      tester.getSemantics(find.bySemanticsLabel('How many copies: one more')),
      isSemantics(isButton: true, isEnabled: false),
    );
    await oneLess(tester);
    expect(calls.rules.last, (8, 2, 4));
    await tapOn(tester, 'Leave it as it is');
    expect(find.bySemanticsLabel(RegExp('^How many copies: 9')), findsOne);
    semantics.dispose();
  });

  testWidgets('without a Rule one is offered, and while it is not known none '
      'can be set', (tester) async {
    final calls = FakeCalls();
    final agent = await open(
      tester,
      calls,
      ruled(null, {'rule_catching_up': true}),
    );
    expect(find.text('Save'), findsNothing);
    expect(calls.rules, isEmpty);
    agent.value = ruled(null);
    await tester.pumpAndSettle();
    expect(calls.rules, [(2, 2, 1)]);
    expect(find.text('Leave it as it is'), findsNothing);
    await tapOn(tester, 'Save');
    expect(calls.toDevices, ['rule 2 2 1 as seen']);
  });

  testWidgets('it is chosen and saved by keyboard', (tester) async {
    final calls = FakeCalls();
    await open(tester, calls);
    Future<List<String>> tabTo(String label) async {
      final passed = <String>[];
      for (var i = 0; i < 60; i++) {
        await tester.sendKeyEvent(LogicalKeyboardKey.tab);
        await tester.pump();
        final at = find.ancestor(
          of: find.byWidgetPredicate(
            (w) => w is CustomPaint && w.foregroundPainter is FocusRing,
          ),
          matching: find.byType(Pressable),
        );
        passed.add(tester.widget<Pressable>(at.first).label);
        if (passed.last == label) return passed;
      }
      fail('$label was not reached');
    }

    await tabTo('Your own. Set each number yourself.');
    await tester.sendKeyEvent(LogicalKeyboardKey.space);
    await tester.pumpAndSettle();
    await tabTo('How many copies: one more');
    await tester.sendKeyEvent(LogicalKeyboardKey.space);
    await tester.pumpAndSettle();
    // Save comes after all there is to choose, though the numbers are there
    // only since.
    final passed = await tabTo('Save the rule');
    expect(passed, contains('In another location: one more'));
    expect(passed, hasLength(lessThan(8)));
    await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
    for (var i = 0; i < 5; i++) {
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await tester.pump();
    }
    await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
    expect(calls.toDevices, ['rule 3 2 1 as seen']);
  });

  testWidgets('This week leads here for a Rule not met', (tester) async {
    await tester.show(
      ruled(usual, {
        'unmeetable': lacking,
        'alerts': [
          {
            'id': 'rule_unmeetable',
            'kind': 'rule_unmeetable',
            'what': 'x',
            'why': 'x',
            'since_ms': past(const Duration(days: 1)),
          },
        ],
      }),
      reduceMotion: true,
    );
    await tester.tap(find.bySemanticsLabel(RegExp('^Show under Rules: ')));
    await tester.pumpAndSettle();
    expect(find.text('What to ask for'), findsOne);
  });
}
