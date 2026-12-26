import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/devices_map.dart';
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

  /// The window at Devices.
  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester,
    FakeCalls calls, [
    Live? state,
  ]) async {
    final agent = await tester.show(
      state ?? library(),
      reduceMotion: true,
      calls: calls,
      size: const Size(1280, 1200),
    );
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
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

  testWidgets('each device says how it is, and the picture says it all', (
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
    expect(find.text('This device, Linux, key dddddddd'), findsOne);
    expect(find.text('Linux, key aaaaaaaa'), findsOne);
    expect(
      find.text('Its changes are not taken in; last up to date 3 hours ago.'),
      findsOne,
    );
    expect(find.text('Changes from studio are not taken in'), findsOne);
    expect(find.textContaining('Check the clock on both'), findsOne);
    expect(
      find.bySemanticsLabel(
        'Devices: laptop, this device; studio, not taken in; A device, asks '
        'to join. Other places: disk, no copies yet; Proton Drive, no copies '
        'yet.',
      ),
      findsOne,
    );
    // This one is removed from another.
    expect(find.bySemanticsLabel('Remove studio'), findsOne);
    expect(find.bySemanticsLabel('Remove laptop'), findsNothing);
  });

  testWidgets('one that was removed is gone, and its disk is reached by none', (
    tester,
  ) async {
    await open(
      tester,
      FakeCalls(),
      live({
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
      }),
    );
    expect(
      find.bySemanticsLabel(
        'Devices: Device dddddddd, this device. Other places: far, no device '
        'reaches it.',
      ),
      findsOne,
    );
    expect(
      find.text(
        'Disk at /media/far. The device that used this place was removed. Its '
        'copies do not count until you add the place on another device.',
      ),
      findsOne,
    );
    expect(find.bySemanticsLabel('Remove device aaaaaaaa'), findsNothing);
  });

  testWidgets('two of one name are told apart', (tester) async {
    final agent = await open(tester, FakeCalls());
    agent.value = live(
      {
        'syncs': [
          {'device': 'k1aaaaaaa'},
          {'device': 'k2bbbbbbb'},
        ],
      },
      const {'k1aaaaaaa': 'pc', 'k2bbbbbbb': 'pc'},
    );
    await tester.pumpAndSettle();
    await tapOn(tester, 'Remove pc (k2bbbbbb)');
    expect(find.text('Remove pc (k2bbbbbb) for good?'), findsOne);
  });

  testWidgets('the picture moves only while something is on its way', (
    tester,
  ) async {
    final agent = await tester.show(library(), calls: FakeCalls());
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
    expect(find.byType(DevicesMap), findsOne);
    agent.value = library(const [], {
      'syncs': [
        {'device': studio, 'catching_up': true},
      ],
    });
    await tester.pump(const Duration(seconds: 1));
    expect(tester.hasRunningAnimations, isTrue);
    agent.value = library();
    await tester.pumpAndSettle();
  });

  testWidgets('a device is removed at the cost shown, and by a typed yes', (
    tester,
  ) async {
    final calls = FakeCalls()..cost_ = costing(copies: 7, seen: 'c1');
    final agent = await open(tester, calls);
    // The second of a double click falls beside what is asked.
    final remove = find.bySemanticsLabel('Remove studio');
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
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump(settling);
    expect(can(tester, 'Remove studio'), isTrue);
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
  });

  testWidgets('a removal refused as its cost changed is asked anew', (
    tester,
  ) async {
    final calls = FakeCalls()..failing.add(refused('changed_since'));
    await open(tester, calls);
    await tapOn(tester, 'Remove studio');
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

  testWidgets('without a cost, nothing can be agreed to', (tester) async {
    final calls = FakeCalls()..broken = refused('internal');
    await open(tester, calls);
    await tapOn(tester, 'Remove studio');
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
      await open(tester, calls);
      await focus(tester, 'Remove studio');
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
    final agent = await open(tester, FakeCalls());
    await tapOn(tester, 'Remove studio');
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
      await tester.tap(find.text('Let a device in'));
      await tester.tap(find.text('Let a device in'));
      await tester.pumpAndSettle();
      expect(calls.invites, 1);
      expect(ticket, findsOne);
      expect(find.textContaining('It holds until 14:40'), findsOne);
      expect(find.textContaining('It is a secret'), findsOne);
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

    for (final (event, then) in <(String, AgentState Function())>[
      ('a device asks with it', () => library([asking('cccccccc3')])),
      ('the Agent restarts', Connecting.new),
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
      });
    }

    testWidgets('goes with the screen, also one that comes late', (
      tester,
    ) async {
      final late = Completer<Invite>();
      final calls = FakeCalls();
      await open(tester, calls);
      await tester.tap(find.text('Let a device in'));
      await tester.pumpAndSettle();
      expect(ticket, findsOne);
      Future<void> away() async {
        await tester.tap(find.text('This week').first);
        await tester.pumpAndSettle();
        await tester.tap(find.text('Places').first);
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
      await open(tester, FakeCalls()..broken = refused('internal'));
      await tester.tap(find.text('Let a device in'));
      await tester.pumpAndSettle();
      expect(
        find.text('FriDrive made no ticket. Try again in a moment.'),
        findsOne,
      );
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
