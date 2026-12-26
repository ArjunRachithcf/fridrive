import 'dart:async';
import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart' show Json;
import 'package:fridrive/window/deck.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/found_list.dart';
import 'package:fridrive/window/time_line.dart';

import 'harness.dart';

/// A Library of [count] Files, each changed a minute before the one listed
/// before it.
FakeCalls _many(int count) => FakeCalls()
  ..files_ = [
    for (var n = 0; n < count; n++)
      listed('f$n', '/w/file $n.txt', changed: Duration(minutes: n + 1)),
  ]
  ..histories = {
    for (var n = 0; n < count; n++)
      'f$n': history('f$n', [
        version('v$n', Duration(minutes: n + 1), path: '/w/file $n.txt'),
      ], path: '/w/file $n.txt'),
  };

void main() {
  setUpAll(loadFonts);

  Live state(int count, [int read = 0]) =>
      live({'stores': stores, 'files': count}, names, read);

  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester,
    FakeCalls calls, {
    bool asList = false,
    bool reduceMotion = true,
    Size size = const Size(1280, 860),
  }) async {
    final agent = await tester.show(
      state(calls.files_.length),
      reduceMotion: reduceMotion,
      calls: calls,
      size: size,
    );
    await tester.tap(find.text('Files'));
    await tester.pumpAndSettle();
    if (asList) {
      await tester.tap(find.text('List'));
      await tester.pumpAndSettle();
    }
    return agent;
  }

  Future<void> press(WidgetTester tester, LogicalKeyboardKey key) async {
    await tester.sendKeyEvent(key);
    await tester.pumpAndSettle();
  }

  /// The numbers of the Files in sight, by where each is.
  Map<int, double> inSight(WidgetTester tester) => {
    for (final row
        in find.textContaining(RegExp(r'^file \d+\.txt$')).evaluate())
      if (row.findAncestorWidgetOfExactType<FoundList>() != null)
        int.parse((row.widget as Text).data!.split(RegExp('[ .]'))[1]): tester
            .getTopLeft(find.byElementPredicate((e) => e == row))
            .dy,
  };

  Future<void> scroll(WidgetTester tester, double by) async {
    final wheel = TestPointer(1, PointerDeviceKind.mouse)
      ..hover(tester.getCenter(find.byType(FoundList)));
    await tester.sendEventToBinding(wheel.scroll(Offset(0, by)));
    await tester.pumpAndSettle();
  }

  for (final asList in [false, true]) {
    testWidgets('of many files ${asList ? 'as a list' : 'as pages'} only '
        'those in sight are built, and read as one scrolls', (tester) async {
      final calls = _many(5000);
      await open(tester, calls, asList: asList);
      expect(calls.asked, hasLength(1));
      expect(inSight(tester), hasLength(lessThan(60)));
      final seen = <int>{...inSight(tester).keys};
      for (var i = 0; i < 40; i++) {
        await scroll(tester, 500);
        final now = inSight(tester).keys;
        expect(now, hasLength(lessThan(60)));
        seen.addAll(now);
      }
      // None was passed over or listed twice, wherever a page ended.
      expect(seen.length, greaterThan(240));
      expect(seen, {for (var n = 0; n < seen.length; n++) n});
      expect(calls.asked.length, lessThan(seen.length ~/ 120 + 3));
      expect(
        calls.asked.map((a) => a.after).toSet().length,
        calls.asked.length,
      );
    });
  }

  testWidgets('a change further up moves nothing from under the person, and '
      'is a press away', (tester) async {
    final calls = _many(600);
    final agent = await open(tester, calls, asList: true);
    await scroll(tester, 2000);
    final before = inSight(tester);
    final some = (before.keys.toList()..sort())[4];
    calls.asked.clear();
    calls.askedById.clear();

    // One that was above is changed, one is new, one in sight is renamed and
    // one in sight is gone for good.
    calls.files_[2] = listed('f2', '/w/file 2.txt', changed: Duration.zero);
    calls.files_.add(listed('new', '/w/new.txt', changed: Duration.zero));
    calls.files_[some] = listed(
      'f$some',
      '/w/renamed.txt',
      changed: Duration.zero,
    );
    calls.files_.removeAt(some + 1);
    agent.value = state(600, 1);
    await tester.pumpAndSettle();
    final after = inSight(tester);
    expect(
      after,
      {...before}..remove(some),
      reason: 'each is where it was, the gone one too',
    );
    expect(tester.getTopLeft(find.text('renamed.txt')).dy, before[some]);
    expect(find.textContaining('Gone · '), findsOne);
    expect(calls.askedById.expand((ids) => ids), hasLength(lessThan(60)));
    expect(calls.asked.map((a) => a.limit), [1], reason: 'only the front');

    // On to the end: nothing twice, and nothing left out but what moved.
    await tester.tap(find.text('file ${some + 2}.txt'));
    await tester.pumpAndSettle();
    for (var i = 0; i < 6; i++) {
      await press(tester, LogicalKeyboardKey.end);
    }
    expect(titled('file 599.txt'), findsOne);

    await tester.tap(find.text('Show what changed since'));
    await tester.pumpAndSettle();
    expect(find.text('Show what changed since'), findsNothing);
    expect(find.text('new.txt'), findsOne);
    expect(find.text('renamed.txt'), findsOne);
    expect(inSight(tester).keys.take(3), [2, 0, 1]);
    expect(find.textContaining('Gone · '), findsNothing);
  });

  testWidgets('a change while the front is read and one scrolls on is told', (
    tester,
  ) async {
    final calls = _many(600);
    final agent = await open(tester, calls, asList: true);
    final hold = calls.hold = Completer();
    agent.value = state(600, 1);
    await tester.pump();
    await scroll(tester, 2000);
    calls.files_.add(listed('new', '/w/new.txt', changed: Duration.zero));
    agent.value = state(600, 2);
    await tester.pump();
    calls.hold = null;
    hold.complete();
    await tester.pumpAndSettle();
    expect(find.text('Show what changed since'), findsOne);
  });

  testWidgets('a file added while the first are looked at just comes in', (
    tester,
  ) async {
    final calls = _many(600);
    final agent = await open(tester, calls, asList: true);
    final hold = calls.hold = Completer();
    calls.files_.add(listed('new', '/w/new.txt', changed: Duration.zero));
    // `status` counts it before the list is read again.
    agent.value = state(601, 1);
    for (var n = 0; n < 5; n++) {
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.text('Show what changed since'), findsNothing);
    }
    calls.hold = null;
    hold.complete();
    await tester.pumpAndSettle();
    expect(find.text('Show what changed since'), findsNothing);
    expect(find.text('new.txt'), findsOne);
  });

  testWidgets('a file that comes in further down is told of too', (
    tester,
  ) async {
    final calls = _many(600);
    final back = calls.files_.removeAt(9);
    final agent = await open(tester, calls, asList: true);
    await scroll(tester, 2000);
    // Put back from the Trash: where it was, and not at the front.
    calls.files_.insert(9, back);
    agent.value = state(600, 1);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Show what changed since'));
    await tester.pumpAndSettle();
    expect(find.text('file 9.txt'), findsOne);
    expect(find.text('Show what changed since'), findsNothing);
    // One less leaves nothing to show.
    await scroll(tester, 2000);
    calls.files_.removeAt(9);
    agent.value = state(599, 2);
    await tester.pumpAndSettle();
    expect(find.text('Show what changed since'), findsNothing);
  });

  testWidgets('Escape where no list is leads to the field', (tester) async {
    final calls = _many(3);
    final agent = await open(tester, calls);
    await tester.enterText(find.byType(EditableText), 'file 1');
    await tester.pumpAndSettle();
    await tester.tap(find.text('file 1.txt').first);
    await tester.pumpAndSettle();
    // It is renamed: the list is empty, and it stays beside it.
    calls.files_.removeAt(1);
    agent.value = state(2, 1);
    await tester.pumpAndSettle();
    expect(find.text('Nothing found'), findsOne);
    tester.widget<TimeLine>(find.byType(TimeLine)).focus!.requestFocus();
    await tester.pump();
    await press(tester, LogicalKeyboardKey.escape);
    final field = tester
        .widget<EditableText>(find.byType(EditableText))
        .focusNode;
    expect(field.hasPrimaryFocus, isTrue);
    await tester.enterText(find.byType(EditableText), 'file');
    await tester.pumpAndSettle();
    expect(find.byType(FoundList), findsOne);
    expect(field.hasPrimaryFocus, isTrue);
  });

  testWidgets('thousands of versions can be gone through', (tester) async {
    const count = 20000;
    await open(
      tester,
      FakeCalls()
        ..files_ = [listed('f', '/w/plan.odt')]
        ..histories = {
          'f': history(
            'f',
            [
              for (var n = count; n > 0; n--)
                version('v$n', Duration(minutes: 3 * n), path: '/w/plan.odt'),
            ],
            path: '/w/plan.odt',
            onDisk: '/w/plan.odt',
          ),
        },
    );
    await tester.tap(find.text('plan.odt'));
    await tester.pumpAndSettle();
    tester.widget<TimeLine>(find.byType(TimeLine)).focus!.requestFocus();
    await tester.pump();
    for (var i = 0; i < 100; i++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
    }
    expect(find.text('Version 19,900 of 20,000'), findsOne);
  });

  testWidgets('at the front the list is as the library is', (tester) async {
    final calls = _many(300);
    final agent = await open(tester, calls);
    calls.files_.add(listed('new', '/w/new.txt', changed: Duration.zero));
    calls.files_.removeAt(0);
    agent.value = state(300, 1);
    await tester.pumpAndSettle();
    expect(find.text('new.txt'), findsOne);
    expect(find.text('file 0.txt'), findsNothing);
    expect(find.text('Show what changed since'), findsNothing);
  });

  testWidgets('a page asked for while files change leaves none out', (
    tester,
  ) async {
    final calls = _many(400);
    final agent = await open(tester, calls, asList: true);
    calls.hold = Completer();
    await scroll(tester, 9000);
    expect(find.text('Reading more…'), findsOne);
    // The one the next page starts after changes, and others go.
    calls.files_[119] = listed(
      'f119',
      '/w/file 119.txt',
      changed: Duration.zero,
    );
    calls.files_.removeRange(40, 60);
    agent.value = state(380, 1);
    await tester.pump();
    calls.hold!.complete();
    calls.hold = null;
    await tester.pumpAndSettle();
    final seen = <int>{};
    for (var i = 0; i < 40; i++) {
      seen.addAll(inSight(tester).keys);
      await scroll(tester, 400);
    }
    expect(seen, containsAll([for (var n = 121; n < 400; n++) n]));
  });

  testWidgets('pages and list keep the same files in sight', (tester) async {
    await open(tester, _many(600));
    await scroll(tester, 3000);
    final first = inSight(tester).keys.reduce((a, b) => a < b ? a : b);
    await tester.tap(find.text('List'));
    await tester.pumpAndSettle();
    expect(inSight(tester).keys, contains(first + 3));
    await tester.tap(find.text('Pages'));
    await tester.pumpAndSettle();
    expect(inSight(tester).keys, contains(first + 3));
    // Another section, and back: where it was left.
    final before = inSight(tester);
    await tester.tap(find.text('Rules'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Files'));
    await tester.pumpAndSettle();
    expect(inSight(tester), before);
  });

  testWidgets('every file is reached by keys, in pages and in the list', (
    tester,
  ) async {
    await open(tester, _many(100));
    await press(tester, LogicalKeyboardKey.arrowDown);
    expect(titled('file 0.txt'), findsOne);
    await press(tester, LogicalKeyboardKey.pageDown);
    expect(titled('file 0.txt'), findsNothing);
    await press(tester, LogicalKeyboardKey.pageUp);
    expect(titled('file 0.txt'), findsOne);
    await press(tester, LogicalKeyboardKey.end);
    expect(titled('file 99.txt'), findsOne);
    expect(inSight(tester).keys, contains(99));
    await press(tester, LogicalKeyboardKey.home);
    expect(titled('file 0.txt'), findsOne);
    await tester.tap(find.text('List'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('file 0.txt').first);
    await tester.pumpAndSettle();
    await press(tester, LogicalKeyboardKey.arrowDown);
    expect(titled('file 1.txt'), findsOne);
    await press(tester, LogicalKeyboardKey.arrowUp);
    await press(tester, LogicalKeyboardKey.arrowUp);
    // Out at the top, into the field.
    await tester.enterText(find.byType(EditableText), '42');
    await tester.pumpAndSettle();
    expect(titled('file 42.txt'), findsOne);
  });

  testWidgets('a list that is not answered says so, and is tried again', (
    tester,
  ) async {
    final calls = _many(3)..broken = const Disconnected('gone');
    await open(tester, calls);
    expect(find.text('FriDrive did not list your files'), findsOne);
    calls.broken = null;
    await tester.tap(find.text('Try again'));
    await tester.pumpAndSettle();
    expect(find.text('file 2.txt'), findsOne);
  });

  testWidgets('with no files it says how some come here', (tester) async {
    await open(tester, FakeCalls());
    expect(find.text('No files yet'), findsOne);
  });

  testWidgets('a name of any length and kind fits its page', (tester) async {
    final long = 'Überweisungsbestätigung' * 9;
    await open(
      tester,
      FakeCalls()
        ..files_ = [
          listed('a', '/w/$long.pdf'),
          listed('b', '/w/.profile'),
          listed('c', '/w/README', here: false),
          listed('d', '/w/archive.averylongending'),
        ],
    );
    expect(find.text('PDF'), findsOne);
    expect(find.text('PROFILE'), findsNothing);
    expect(find.byType(Sheet), findsNWidgets(4));
    expect(find.text('Not here'), findsOne);
  });

  group('the versions of a file', () {
    FakeCalls calls() => FakeCalls()
      ..files_ = [listed('f', '/w/plan.odt')]
      ..histories = {
        'f': history(
          'f',
          [
            for (var n = 6; n > 0; n--)
              version('v$n', Duration(days: 5 * n), path: '/w/plan.odt'),
          ],
          path: '/w/plan.odt',
          onDisk: '/w/plan.odt',
        ),
      };

    Future<void> pick(WidgetTester tester, {bool reduceMotion = true}) async {
      await open(tester, calls(), reduceMotion: reduceMotion);
      await tester.tap(find.text('plan.odt'));
      await tester.pumpAndSettle();
      expect(find.text('Version 6 of 6, the newest'), findsOne);
    }

    testWidgets('are gone through by pulling the sheets down', (tester) async {
      await pick(tester);
      await tester.drag(find.byType(Deck), const Offset(0, 90));
      await tester.pumpAndSettle();
      expect(find.textContaining('Version 6 of 6'), findsNothing);
      await tester.drag(find.byType(Deck), const Offset(0, -900));
      await tester.pumpAndSettle();
      expect(find.text('Version 6 of 6, the newest'), findsOne);
    });

    testWidgets('are gone through by the wheel over them', (tester) async {
      await pick(tester);
      final wheel = TestPointer(1, PointerDeviceKind.mouse)
        ..hover(tester.getCenter(find.byType(Deck)));
      await tester.sendEventToBinding(wheel.scroll(const Offset(0, -50)));
      await tester.pumpAndSettle();
      await tester.sendEventToBinding(wheel.scroll(const Offset(0, 50)));
      await tester.pumpAndSettle();
      expect(find.text('Version 5 of 6'), findsOne);
    });

    testWidgets('are gone through by the knob and the buttons', (tester) async {
      await pick(tester);
      final line = tester.getRect(find.byType(TimeLine));
      await tester.dragFrom(
        Offset(line.right - 40, line.bottom - 24),
        Offset(-line.width, 0),
      );
      await tester.pumpAndSettle();
      expect(find.text('Version 1 of 6'), findsOne);
      expect(find.bySemanticsLabel('Older version'), findsOne);
      await tester.tap(find.bySemanticsLabel('Newer version'));
      await tester.pumpAndSettle();
      expect(find.text('Version 2 of 6'), findsOne);
    });

    testWidgets('are still when nothing moves them', (tester) async {
      await pick(tester, reduceMotion: false);
      for (var i = 0; i < 5; i++) {
        await tester.pump(const Duration(seconds: 1));
        expect(tester.binding.hasScheduledFrame, isFalse);
      }
    });
  });

  testWidgets('those out of reach have a list of their own while there are '
      'any', (tester) async {
    final calls = _many(3);
    final agent = await open(tester, calls, asList: true);
    expect(find.textContaining('Out of reach'), findsNothing);

    calls.files_[1].addAll({'unreached': 2, 'newest_unreached': true});
    calls.files_[2]['unreached'] = 1;
    Live out(Json? unreached, int read) => live(
      {'stores': stores, 'files': 3, 'unreached': ?unreached},
      names,
      read,
    );
    agent.value = out({
      'versions': 3,
      'files': 2,
      'waiting': 0,
      'newest': 1,
      'gone': 3,
      'newest_gone': 1,
    }, 1);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Out of reach 2'));
    await tester.pumpAndSettle();
    expect(calls.asked.last.unreached, isTrue);
    expect(inSight(tester).keys, [1, 2]);
    expect(find.text('Out of reach · in /w'), findsOne);
    expect(find.text('Older one out of reach · in /w'), findsOne);

    // In the least window, with large text too, all are there to press.
    for (final scale in [1.0, 2.0]) {
      tester.view.physicalSize =
          const Size(640, 480) * tester.view.devicePixelRatio;
      tester.platformDispatcher.textScaleFactorTestValue = scale;
      final more = live(
        {
          'stores': stores,
          'files': 9000,
          'trashed': 123,
          'unreached': {
            'versions': 1234,
            'files': 1234,
            'waiting': 0,
            'newest': 1234,
            'gone': 1234,
            'newest_gone': 1234,
          },
        },
        names,
        2,
      );
      agent.value = more;
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.text('Out of reach 1,234'), findsOne);
      expect(find.text('Trash 123'), findsOne);
    }
    tester.platformDispatcher.clearAllTestValues();
    tester.view.physicalSize =
        const Size(1280, 860) * tester.view.devicePixelRatio;

    // Back in reach, the list says that nothing is left.
    for (final file in calls.files_) {
      file
        ..remove('unreached')
        ..remove('newest_unreached');
    }
    agent.value = out(null, 3);
    await tester.pumpAndSettle();
    expect(find.text('Nothing is out of reach'), findsOne);
  });

  testWidgets('one in the Trash is put back by its page and by the keyboard', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..trash = [listed('t', '/w/old.txt', trashed: const Duration(days: 1))]
      ..histories = {
        't': history(
          't',
          [version('v', const Duration(days: 9), path: '/w/old.txt')],
          path: '/w/old.txt',
          trashed: const Duration(days: 1),
        ),
      };
    await tester.show(
      live({'stores': stores, 'files': 5, 'trashed': 1}, names),
      reduceMotion: true,
      calls: calls,
    );
    await tester.tap(find.text('Files'));
    await tester.pumpAndSettle();
    // Those in the Trash are not counted with the others.
    await tester.tap(find.text('Trash 1'));
    await tester.pumpAndSettle();
    expect(find.text('1 file in the Trash, the last deleted first'), findsOne);
    expect(find.bySemanticsLabel('Put back old.txt'), findsOne);
    await press(tester, LogicalKeyboardKey.arrowDown);
    expect(titled('old.txt'), findsOne);
    expect(find.textContaining('in the Trash since yesterday'), findsOne);
    await tester.tap(find.text('Put back'));
    await tester.pump();
    expect(calls.started.single.method, 'restore');
    expect(calls.started.single.params['id'], 't');
    expect(find.text('Being worked on'), findsOne);
    expect(find.bySemanticsLabel('Put back old.txt'), findsNothing);
  });
}
