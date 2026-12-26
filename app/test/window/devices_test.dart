import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/look/alp.dart';
import 'package:fridrive/look/pressable.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/notice.dart' show Tone;
import 'package:fridrive/window/panel.dart';

import 'harness.dart';

void main() {
  setUpAll(loadFonts);

  const studio = 'aaaaaaaa1';
  Json asking(
    String device, {
    String code = '123-456',
    String? replaces,
    bool recovered = false,
    String invite = 'invite 1',
  }) => {
    'id': 'request $device $code',
    'invite': invite,
    'device': device,
    'code': code,
    'replaces': ?replaces,
    'recovered': recovered,
    'until_ms': now.add(const Duration(minutes: 8)).millisecondsSinceEpoch,
  };
  Live library([
    List<Json> asks = const [],
    Json rest = const {},
    int read = 0,
  ]) => live(
    {
      'stores': stores,
      'files': 9,
      'devices': 2,
      'syncs': [
        {'device': studio, 'last_sync_ms': past(const Duration(minutes: 5))},
      ],
      'joins_asked': asks,
      ...rest,
    },
    names,
    read,
  );

  /// The terrace called [name].
  Finder terrace(String name) =>
      find.descendant(of: find.byType(Alp), matching: find.text(name));

  /// The window at Places, with [opened] open there.
  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester,
    FakeCalls calls, [
    Live? state,
    String? opened,
  ]) async {
    final agent = await tester.show(
      state ?? library(),
      reduceMotion: true,
      calls: calls,
      size: const Size(1280, 1200),
    );
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
    if (opened != null) await tester.tapOn(terrace(opened));
    await tester.pump(settling);
    return agent;
  }

  Future<void> tapOn(WidgetTester tester, String label) async {
    await tester.tap(find.bySemanticsLabel(label));
    await tester.pumpAndSettle();
  }

  bool can(WidgetTester tester, String button) =>
      tester
          .widget<WordButton>(find.widgetWithText(WordButton, button))
          .onPress !=
      null;

  Future<void> hold(WidgetTester tester, LogicalKeyboardKey key) async {
    await tester.sendKeyDownEvent(key);
    for (var n = 0; n < 30; n++) {
      await tester.pump(const Duration(milliseconds: 100));
      await tester.sendKeyRepeatEvent(key);
    }
    await tester.sendKeyUpEvent(key);
    await tester.pumpAndSettle();
  }

  /// The button with [label] has the focus.
  Future<void> focus(WidgetTester tester, String label) async {
    Focus.of(
      tester.element(
        find.descendant(
          of: find.bySemanticsLabel(label),
          matching: find.byType(GestureDetector),
        ),
      ),
    ).requestFocus();
    await tester.pump();
  }

  testWidgets('each device stands on the alp, and says how it is once open', (
    tester,
  ) async {
    await open(
      tester,
      FakeCalls(),
      library(
        [asking('cccccccc3')],
        {
          'syncs': [
            {
              'device': studio,
              'last_sync_ms': past(const Duration(hours: 3)),
              'held_back': 'ahead',
            },
          ],
        },
      ),
    );
    expect(
      find.textContaining('2 devices and 2 other places with copies.'),
      findsOne,
    );
    // What is wrong is open first.
    expect(find.text('Linux, key aaaaaaaa'), findsOne);
    expect(
      find.text('Its changes are not taken in; last up to date 3 hours ago.'),
      findsOne,
    );
    expect(find.text('Changes from studio are not taken in'), findsOne);
    expect(find.textContaining('Check the clock on both'), findsOne);
    expect(find.bySemanticsLabel('Remove studio for good'), findsOne);
    expect(find.text('Asks to join, until 14:38'), findsOne);

    await tester.tapOn(terrace('laptop'));
    expect(find.text('This device, Linux, key dddddddd'), findsOne);
    expect(find.text('Changes from studio are not taken in'), findsNothing);
    // This one is removed from another.
    expect(find.textContaining('Remove for good'), findsNothing);
    expect(find.textContaining('removed from another device'), findsOne);
  });

  testWidgets('one removed elsewhere while open leaves nothing to press in '
      'its place', (tester) async {
    final agent = await open(tester, FakeCalls(), null, 'studio');
    expect(find.bySemanticsLabel('Remove studio for good'), findsOne);
    agent.value = live({
      'stores': [
        ...stores.take(2),
        {
          'id': 'far',
          'kind': 'local_disk',
          'path': '/media/far',
          'device': studio,
          'device_removed': true,
          'copies_unreached': 214,
        },
      ],
    });
    await tester.pumpAndSettle();
    expect(terrace('studio'), findsNothing);
    expect(find.textContaining('It is no longer in your library.'), findsOne);
    for (final button in ['Remove for good…', 'Rename']) {
      expect(find.text(button), findsNothing);
    }
    // Its disk stands there still, reached by none.
    await tester.tapOn(terrace('far'));
    expect(
      find.text(
        'Disk at /media/far. The device that used this place was removed. Its '
        'copies do not count until you add the place on another device.',
      ),
      findsOne,
    );
  });

  testWidgets('two of one name are told apart', (tester) async {
    await open(
      tester,
      FakeCalls(),
      live(
        {
          'syncs': [
            {'device': 'k1aaaaaaa'},
            {'device': 'k2bbbbbbb'},
          ],
        },
        const {'k1aaaaaaa': 'pc', 'k2bbbbbbb': 'pc'},
      ),
      'pc (k2bbbbbb)',
    );
    await tapOn(tester, 'Remove pc (k2bbbbbb) for good');
    expect(find.text('Remove pc (k2bbbbbb) for good?'), findsOne);
  });

  testWidgets('it draws frames only while something is on its way', (
    tester,
  ) async {
    Live getting(bool moving) => library(const [], {
      'files_short': moving ? 3 : 0,
      'rule': {'min_copies': 1, 'media': 1, 'offsite': 0},
      'stores': [
        ...stores.take(2),
        {
          ...stores[2],
          if (moving) ...{'copies_to_put': 3, 'putting': true},
        },
        stores.last,
      ],
    });
    final agent = await tester.show(getting(false), calls: FakeCalls());
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
    expect(tester.hasRunningAnimations, isFalse);
    agent.value = getting(true);
    await tester.pump(const Duration(seconds: 20));
    await tester.pump(const Duration(seconds: 1));
    expect(tester.hasRunningAnimations, isTrue);
    agent.value = getting(false);
    await tester.pumpAndSettle();
    // Nor then, for who asks for less motion.
    tester.platformDispatcher.accessibilityFeaturesTestValue =
        const FakeAccessibilityFeatures(disableAnimations: true);
    agent.value = getting(true);
    await tester.pump();
    await tester.pump();
    expect(tester.hasRunningAnimations, isFalse);
  });

  testWidgets('of an alp higher than the window, what is open goes along', (
    tester,
  ) async {
    await tester.show(
      live(manyPlaces, manyNames),
      reduceMotion: true,
      calls: FakeCalls(),
    );
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
    final scroll = tester.state<ScrollableState>(
      find
          .ancestor(of: find.byType(Alp), matching: find.byType(Scrollable))
          .first,
    );
    scroll.position.jumpTo(scroll.position.maxScrollExtent);
    await tester.pump();
    final before = scroll.position.pixels;
    await tester.tap(terrace('laptop'));
    await tester.pumpAndSettle();
    expect(scroll.position.pixels, before);
    // Seen, and to be pressed where it is seen.
    await tester.tap(find.text('Rename'));
    await tester.pumpAndSettle();
    expect(find.text('Rename laptop'), findsOne);
  });

  testWidgets(
    'by keyboard, what can be done with a place comes right after its '
    'terrace',
    (tester) async {
      for (final size in const [Size(1280, 860), Size(640, 480)]) {
        await tester.show(
          live(manyPlaces, manyNames),
          reduceMotion: true,
          calls: FakeCalls(),
          size: size,
        );
        await tester.tap(find.text('Places').first);
        await tester.pumpAndSettle();
        final first = find.bySemanticsLabel(RegExp(r'^device number 5\. '));
        Focus.of(
          tester.element(
            find.descendant(of: first, matching: find.byType(GestureDetector)),
          ),
        ).requestFocus();
        await tester.pump();
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.pumpAndSettle();
        String at() => FocusManager.instance.primaryFocus!.context!
            .findAncestorWidgetOfExactType<Pressable>()!
            .label;
        Future<String> tab() async {
          await tester.sendKeyEvent(LogicalKeyboardKey.tab);
          await tester.pumpAndSettle();
          return at();
        }

        expect(at(), startsWith('device number 5.'));
        expect(await tab(), 'Rename device number 5');
        expect(await tab(), 'Remove device number 5 for good');
        expect(await tab(), startsWith('device number 6.'));
        // And back.
        await tester.sendKeyDownEvent(LogicalKeyboardKey.shift);
        for (var n = 0; n < 3; n++) {
          await tester.sendKeyEvent(LogicalKeyboardKey.tab);
        }
        await tester.sendKeyUpEvent(LogicalKeyboardKey.shift);
        await tester.pumpAndSettle();
        expect(at(), startsWith('device number 5.'));
      }
    },
  );

  testWidgets('what stands over the alp comes before it by Tab, and a screen '
      'reader hears all in the order of Tab', (tester) async {
    final semantics = tester.ensureSemantics();
    await tester.show(
      live(manyPlaces, manyNames),
      reduceMotion: true,
      calls: FakeCalls(),
      size: const Size(1280, 860),
    );
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
    await tester.tapOn(terrace('device number 5'));
    final tabbed = <String>[];
    for (var n = 0; n < 60; n++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      final at = FocusManager.instance.primaryFocus!.context!
          .findAncestorWidgetOfExactType<Pressable>()
          ?.label;
      if (at != null && !tabbed.contains(at)) tabbed.add(at);
    }
    final from = tabbed.indexOf('Let a device in');
    expect(tabbed[from + 1], 'Add a place for copies');
    expect(tabbed[from + 2], startsWith('laptop.'));
    final heard = [
      for (final node in tester.semantics.simulatedAccessibilityTraversal())
        if (node.flagsCollection.isButton) node.label,
    ];
    final here = heard.indexOf('Let a device in');
    expect(heard.sublist(here), [
      ...tabbed.skip(from).take(heard.length - here),
    ]);
    expect(heard, contains('Remove device number 5 for good'));
    semantics.dispose();
  });

  testWidgets('without a place yet nothing nameless stands there', (
    tester,
  ) async {
    final agent = await open(tester, FakeCalls(), live());
    expect(find.text('No places yet'), findsOne);
    expect(find.textContaining('no longer in your library'), findsNothing);
    agent.value = library();
    await tester.pumpAndSettle();
    expect(find.text('This device, Linux, key dddddddd'), findsOne);
  });

  testWidgets('under the alp, what is open is brought on the screen', (
    tester,
  ) async {
    await tester.show(
      library(),
      reduceMotion: true,
      calls: FakeCalls(),
      size: const Size(640, 480),
    );
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
    await tester.tapOn(terrace('studio'));
    expect(find.text('Rename').hitTestable(), findsOne);
  });

  testWidgets('a device is removed at the cost shown, and by a typed yes', (
    tester,
  ) async {
    final calls = FakeCalls()..cost_ = costing(copies: 7, seen: 'c1');
    final agent = await open(tester, calls, null, 'studio');
    // The second of a double click falls beside what is asked.
    final remove = find.bySemanticsLabel('Remove studio for good');
    final at = tester.getCenter(remove);
    await tester.tapAt(at);
    await tester.pump();
    await tester.tapAt(at);
    await tester.pumpAndSettle();
    expect(find.text('Remove studio for good?'), findsOne);
    expect(calls.costs, [(CostOf.device, studio)]);
    expect(find.text('7 copies on studio no longer count.'), findsOne);
    // What it does not do is said before the “yes”, as trouble.
    final keeps = find.widgetWithText(
      Said,
      'Removing it does not lock it out. It can still read the copies it '
      'already has, and any place it can still get at. If it was lost or '
      'stolen, end its session in your Proton account and keep your backup '
      'disks away from it.',
    );
    expect(keeps, findsOne);
    expect(tester.widget<Said>(keeps).tone, Tone.trouble);
    final field = find.byType(EditableText);
    expect(tester.widget<EditableText>(field).controller.text, isEmpty);

    // No “yes” counts that came before what it costs could be read, and
    // none but yes.
    await tester.enterText(field, 'yes');
    await tester.pump();
    expect(can(tester, 'Remove studio'), isFalse);
    expect(find.textContaining('Read what it costs first'), findsOne);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump(settling);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    expect(can(tester, 'Remove studio'), isFalse);
    expect(calls.toDevices, isEmpty);
    await tester.enterText(field, 'yes');
    await tester.pump();
    expect(can(tester, 'Remove studio'), isTrue);
    expect(find.textContaining('Read what it costs first'), findsNothing);
    await tester.enterText(field, 'ye');
    await tester.pump();
    expect(can(tester, 'Remove studio'), isFalse);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    expect(calls.toDevices, isEmpty);

    // Another cost asks for another “yes”.
    await tester.enterText(field, 'yes');
    calls.cost_ = costing(copies: 8, seen: 'c2');
    agent.value = library(const [], const {}, 1);
    await tester.pumpAndSettle();
    expect(find.text('8 copies on studio no longer count.'), findsOne);
    expect(tester.widget<EditableText>(field).controller.text, isEmpty);
    await tester.pump(settling);
    await tester.enterText(field, ' Yes');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(calls.toDevices, ['remove $studio at c2']);
    expect(find.text('Studio is no longer in your library'), findsOne);

    // Known no more a moment before it is gone here too, it is still
    // called by its name once it is.
    const others = {'dddddddd4': 'laptop'};
    final syncs = [
      {'device': studio, 'last_sync_ms': past(const Duration(minutes: 5))},
    ];
    agent.value = live({'stores': stores, 'syncs': syncs}, others, 2);
    await tester.pumpAndSettle();
    expect(find.text('Device aaaaaaaa'), findsWidgets);
    agent.value = live({'stores': stores.sublist(2)}, others, 3);
    await tester.pumpAndSettle();
    expect(find.text('studio'), findsOne);
    expect(find.textContaining('Device aaaaaaaa'), findsNothing);
  });

  testWidgets('Copies made meanwhile ask nothing anew, nor does less lost', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..cost_ = costing(copies: 7, versions: 3, files: 2, seen: '3 2 3 2 m');
    final agent = await open(tester, calls, null, 'studio');
    await tapOn(tester, 'Remove studio for good');
    await tester.pump(settling);
    final field = find.byType(EditableText);
    await tester.enterText(field, 'yes');
    calls.cost_ = costing(copies: 9, versions: 1, files: 1, seen: '1 1 1 1 m');
    agent.value = library(const [], const {}, 1);
    await tester.pumpAndSettle();
    expect(find.text('9 copies on studio no longer count.'), findsOne);
    expect(find.textContaining('nothing was done'), findsNothing);
    expect(can(tester, 'Remove studio'), isTrue);
    // A screen reader hears of it too, once and not at every move.
    tester.takeAnnouncements();
    await tester.pump(const Duration(seconds: 3));
    expect(
      tester.takeAnnouncements().single.message,
      allOf(startsWith('By now: 1 saved version'), contains('9 copies')),
    );

    // More out of reach, though fewer are lost, asks anew.
    calls.cost_ = costing(copies: 9, unreached: (4, 4), seen: '0 0 4 4 m');
    agent.value = library(const [], const {}, 2);
    await tester.pumpAndSettle();
    expect(
      find.text(
        'No device of your library reaches a copy of 4 saved versions of 4 '
        'files then. FriDrive cannot make those copies again by itself.',
      ),
      findsOne,
    );
    expect(find.textContaining('nothing was done'), findsOne);
    expect(can(tester, 'Remove studio'), isFalse);
    await tester.pump(settling);
    await tester.enterText(field, 'yes');

    // More lost than was read last does.
    calls.cost_ = costing(copies: 9, versions: 2, files: 1, seen: '2 1 2 1 m');
    agent.value = library(const [], const {}, 3);
    await tester.pumpAndSettle();
    expect(find.textContaining('nothing was done'), findsOne);
    expect(can(tester, 'Remove studio'), isFalse);
  });

  testWidgets('a removal refused as its cost changed is asked anew', (
    tester,
  ) async {
    final calls = FakeCalls()..failing.add(refused('changed_since'));
    await open(tester, calls, null, 'studio');
    await tapOn(tester, 'Remove studio for good');
    await tester.pump(settling);
    await tester.enterText(find.byType(EditableText), 'yes');
    calls.cost_ = costing(copies: 9, seen: 'c2');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(find.textContaining('nothing was done'), findsOne);
    expect(find.text('9 copies on studio no longer count.'), findsOne);
    expect(calls.toDevices, ['remove $studio at seen']);
    expect(can(tester, 'Remove studio'), isFalse);
  });

  testWidgets('a removal stays with its device when that gets another name, '
      'and asks anew', (tester) async {
    final calls = FakeCalls();
    final agent = await open(tester, calls, null, 'studio');
    await tapOn(tester, 'Remove studio for good');
    await tester.pump(settling);
    await tester.enterText(find.byType(EditableText), 'yes');
    await tester.pump();
    // Another is called what it was called before.
    agent.value = live(
      {
        'devices': 3,
        'syncs': [
          {'device': studio},
          {'device': 'bbbbbbbb2'},
        ],
      },
      const {'aaaaaaaa1': 'attic', 'bbbbbbbb2': 'studio'},
    );
    await tester.pumpAndSettle();
    expect(find.text('Remove attic for good?'), findsOne);
    expect(find.textContaining('This changed just now'), findsOne);
    expect(can(tester, 'Remove attic'), isFalse);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    expect(calls.toDevices, isEmpty);
    await tester.pump(settling);
    await tester.enterText(find.byType(EditableText), 'yes');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(calls.toDevices, ['remove $studio at seen']);
  });

  testWidgets('a device removed elsewhere is neither removed nor renamed', (
    tester,
  ) async {
    final alone = live({'files': 9}, const {'dddddddd4': 'laptop'}, 1);
    for (final (button, says) in [
      ('Remove studio for good', 'It is not in your library any more.'),
      ('Rename studio', 'Studio is not in your library any more.'),
    ]) {
      final calls = FakeCalls();
      final agent = await open(tester, calls, null, 'studio');
      await tapOn(tester, button);
      await tester.pump(settling);
      await tester.enterText(find.byType(EditableText), 'yes');
      agent.value = alone;
      await tester.pumpAndSettle();
      expect(find.text(says), findsOne);
      expect(find.byType(EditableText), findsNothing);
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();
      expect(calls.toDevices, isEmpty);
    }
  });

  testWidgets('while the Agent restarts, no yes is given to it', (
    tester,
  ) async {
    final calls = FakeCalls();
    final agent = await open(tester, calls, null, 'studio');
    await tapOn(tester, 'Remove studio for good');
    await tester.pump(settling);
    await tester.enterText(find.byType(EditableText), 'yes');
    agent.value = const Connecting();
    await tester.pumpAndSettle();
    expect(can(tester, 'Remove studio'), isFalse);
    expect(find.textContaining('does not answer just now'), findsOne);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    expect(calls.toDevices, isEmpty);
    // Back, it is asked what that costs now.
    calls.cost_ = costing(copies: 3, seen: 'c2');
    agent.value = library(const [], const {}, 1);
    await tester.pumpAndSettle();
    expect(find.text('3 copies on studio no longer count.'), findsOne);
    expect(can(tester, 'Remove studio'), isFalse);
  });

  testWidgets('once this device was removed, nothing asked stays', (
    tester,
  ) async {
    final agent = await open(tester, FakeCalls(), null, 'studio');
    await tapOn(tester, 'Remove studio for good');
    agent.value = live({'health': 'stopped'}, names, 1);
    await tester.pumpAndSettle();
    expect(find.byType(PanelOver), findsNothing);
    expect(find.byType(Alp), findsNothing);
  });

  testWidgets('without a cost, nothing can be agreed to', (tester) async {
    final calls = FakeCalls()..broken = refused('internal');
    await open(tester, calls, null, 'studio');
    await tapOn(tester, 'Remove studio for good');
    await tester.pump(settling);
    await tester.enterText(find.byType(EditableText), 'yes');
    await tester.pump();
    expect(can(tester, 'Remove studio'), isFalse);
    calls.broken = null;
    await tester.tap(find.text('Try again'));
    await tester.pumpAndSettle();
    expect(find.text('No copy counted now is on studio.'), findsOne);
    expect(can(tester, 'Remove studio'), isFalse);
  });

  testWidgets('a key held on Remove only asks', (tester) async {
    for (final key in [LogicalKeyboardKey.enter, LogicalKeyboardKey.space]) {
      final calls = FakeCalls();
      await open(tester, calls, null, 'studio');
      await focus(tester, 'Remove studio for good');
      await hold(tester, key);
      expect(find.byType(PanelOver), findsOne);
      expect(calls.toDevices, isEmpty);
      // Escape puts it away, and the focus is where it was.
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.byType(PanelOver), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.text('Remove studio for good?'), findsOne);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(calls.toDevices, isEmpty);
    }
  });

  testWidgets('the keyboard stays in what is asked, and the rest is hidden', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    final agent = await open(tester, FakeCalls(), null, 'studio');
    await tapOn(tester, 'Remove studio for good');
    final over = find.byType(PanelOver);
    for (var n = 0; n < 6; n++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      final at = FocusManager.instance.primaryFocus!.context!;
      expect(
        find.descendant(
          of: over,
          matching: find.byElementPredicate((e) => e == at),
        ),
        findsOne,
      );
    }
    expect(find.semantics.byLabel('This week'), findsNothing);
    expect(find.semantics.byLabel('Cancel'), findsOne);
    agent.value = const Down(NotRunning('/tmp/agent.sock'));
    await tester.pumpAndSettle();
    expect(over, findsNothing);
    // Nor is it asked again by itself.
    agent.value = library();
    await tester.pumpAndSettle();
    expect(over, findsNothing);
    semantics.dispose();
  });

  testWidgets('a device gets another name', (tester) async {
    final calls = FakeCalls();
    await open(tester, calls);
    await tester.tapOn(terrace('laptop'));
    await tapOn(tester, 'Rename laptop');
    final field = find.byType(EditableText);
    expect(tester.widget<EditableText>(field).controller.text, 'laptop');
    // As it is, or empty, or too long, it renames nothing.
    for (final name in ['laptop', '  ', 'x' * 65]) {
      await tester.enterText(field, name);
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
    }
    expect(calls.toDevices, isEmpty);
    await tester.enterText(field, ' desk ');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(calls.toDevices, ['rename dddddddd4 desk']);
    expect(find.text('Laptop is called desk now'), findsOne);
  });

  group('a ticket', () {
    final ticket = find.text('madeup-ticket-1');

    /// What was put on the clipboard.
    List<String> clipboard(WidgetTester tester) {
      final put = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (call) async {
          if (call.method == 'Clipboard.setData') {
            put.add((call.arguments as Map)['text'] as String);
          }
          return null;
        },
      );
      return put;
    }

    testWidgets('is copied when asked, and that is said', (tester) async {
      final put = clipboard(tester);
      final calls = FakeCalls();
      await open(tester, calls);
      // The second of a double click falls beside it.
      final at = tester.getCenter(find.text('Let a device in'));
      await tester.tapAt(at);
      await tester.pump();
      await tester.tapAt(at);
      await tester.pumpAndSettle();
      expect(calls.invites, 1);
      expect(ticket, findsOne);
      expect(find.textContaining('It holds until 14:40'), findsOne);
      expect(find.textContaining('It is a secret'), findsOne);
      expect(find.textContaining('Closing this does not end it'), findsOne);
      expect(put, isEmpty);
      await tester.tap(find.text('Copy the ticket'));
      await tester.pumpAndSettle();
      expect(put, ['madeup-ticket-1']);
      expect(find.textContaining('It is on the clipboard now'), findsOne);
      expect(
        tester.takeAnnouncements().map((a) => a.message).join(),
        isNot(contains('madeup')),
      );
      await tester.tap(find.text('Hide it'));
      await tester.pumpAndSettle();
      expect(ticket, findsNothing);
      expect(find.textContaining('still holds until 14:40'), findsOne);
      await tester.tap(find.text('Show it'));
      await tester.pumpAndSettle();
      expect(ticket, findsOne);
    });

    testWidgets('goes when it lapses', (tester) async {
      var time = now;
      await tester.show(
        library(),
        reduceMotion: true,
        calls: FakeCalls(),
        clock: () => time,
      );
      await tester.tap(find.text('Places').first);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Let a device in'));
      await tester.pumpAndSettle();
      await tester.pump(const Duration(seconds: 2));
      expect(ticket, findsOne);
      // As after the computer slept.
      time = now.add(const Duration(minutes: 10));
      await tester.pump(const Duration(seconds: 1));
      await tester.pump();
      expect(ticket, findsNothing);
      expect(find.text('The ticket holds no more.'), findsOne);
    });

    for (final (event, says, then) in <(String, String, AgentState Function())>[
      (
        'a device asks with it',
        'asks with this ticket now',
        () => library([asking('cccccccc3')]),
      ),
      ('the Agent stops answering', 'may hold no more', Connecting.new),
    ]) {
      testWidgets('goes when $event', (tester) async {
        final agent = await open(tester, FakeCalls());
        await tester.tap(find.text('Let a device in'));
        await tester.pumpAndSettle();
        expect(ticket, findsOne);
        agent.value = library(const [], const {}, 1);
        await tester.pumpAndSettle();
        expect(ticket, findsOne);
        // Nor does one with the ticket of another invite end it.
        agent.value = library([asking('eeeeeeee5', invite: 'before')]);
        await tester.pumpAndSettle();
        expect(ticket, findsOne);
        agent.value = then();
        await tester.pumpAndSettle();
        expect(ticket, findsNothing);
        expect(find.textContaining(says), findsOne);
      });
    }

    testWidgets('goes with its panel, also one that comes late', (
      tester,
    ) async {
      final late = Completer<Invite>();
      final calls = FakeCalls();
      await open(tester, calls);
      await tester.tap(find.text('Let a device in'));
      await tester.pumpAndSettle();
      expect(ticket, findsOne);
      Future<void> away() async {
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
      }

      await away();
      expect(ticket, findsNothing);
      calls.inviting.add(late.future);
      await tester.tap(find.text('Let a device in'));
      await tester.pump();
      await away();
      late.complete(
        Invite.fromJson({
          'id': 'late',
          'ticket': 'madeup-ticket-1',
          'until_ms': 1 << 50,
        }),
      );
      await tester.pumpAndSettle();
      expect(ticket, findsNothing);
      expect(find.text('Let a device in'), findsOne);
    });

    testWidgets('is not there when none was made', (tester) async {
      final calls = FakeCalls()..broken = refused('internal');
      await open(tester, calls);
      await tester.tap(find.text('Let a device in'));
      await tester.pumpAndSettle();
      expect(
        find.text('FriDrive made no ticket. Try again in a moment.'),
        findsOne,
      );
      calls.broken = null;
      await tester.tap(find.text('Make another ticket'));
      await tester.pumpAndSettle();
      expect(find.text('madeup-ticket-2'), findsOne);
    });

    testWidgets('leads to the device that asks with it', (tester) async {
      final agent = await open(tester, FakeCalls());
      await tester.tap(find.text('Let a device in'));
      await tester.pumpAndSettle();
      agent.value = library([
        asking('eeeeeeee5', code: '777-888', invite: 'before'),
        asking('cccccccc3'),
      ]);
      await tester.pumpAndSettle();
      await tester.tap(find.bySemanticsLabel(RegExp('^Answer the device')));
      await tester.pumpAndSettle();
      expect(find.byType(PanelOver), findsNothing);
      expect(find.text('123-456'), findsOne);
    });
  });

  testWidgets('a device that asks is answered under Questions', (tester) async {
    final calls = FakeCalls();
    await open(
      tester,
      calls,
      library([asking('cccccccc3'), asking('eeeeeeee5', code: '777-888')]),
    );
    expect(find.text('Asks to join, until 14:38'), findsNWidgets(2));
    // Each leads to its own.
    await tester.tap(find.text('Device eeeeeeee'));
    await tester.pumpAndSettle();
    expect(find.text('Let a device in?'), findsOne);
    expect(find.text('777-888'), findsOne);
    expect(calls.started, isEmpty);
    expect(calls.toDevices, isEmpty);
  });
}
