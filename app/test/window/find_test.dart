import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/find.dart';
import 'package:fridrive/window/navigation.dart';
import 'package:fridrive/window/section.dart';
import 'package:fridrive/window/time_line.dart';
import 'package:fridrive/window/told_pills.dart';

import 'harness.dart';

void main() {
  setUpAll(loadFonts);

  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester, {
    AgentCalls? calls,
    AgentState? state,
  }) => tester.show(
    state ?? live({'files': 9, 'stores': stores}, names),
    reduceMotion: true,
    calls: calls ?? library(),
  );

  Future<void> press(
    WidgetTester tester,
    LogicalKeyboardKey key, {
    LogicalKeyboardKey? held,
    String? character,
  }) async {
    if (held != null) await tester.sendKeyDownEvent(held);
    await tester.sendKeyEvent(key, character: character);
    if (held != null) await tester.sendKeyUpEvent(held);
    await tester.pumpAndSettle();
  }

  Future<void> find_(WidgetTester tester, [String typed = '']) async {
    await press(
      tester,
      LogicalKeyboardKey.keyK,
      held: LogicalKeyboardKey.control,
    );
    expect(find.byType(FindPanel), findsOne);
    if (typed.isEmpty) return;
    await tester.enterText(
      find.descendant(
        of: find.byType(FindPanel),
        matching: find.byType(EditableText),
      ),
      typed,
    );
    await tester.pumpAndSettle();
  }

  Section shown(WidgetTester tester) =>
      tester.widget<Navigation>(find.byType(Navigation)).section;

  Finder inPanel(String text) => find.descendant(
    of: find.byType(FindPanel),
    matching: find.textContaining(text),
  );

  testWidgets('Alt and a digit lead to each section', (tester) async {
    await open(tester);
    for (final (digit, section) in [
      (LogicalKeyboardKey.digit2, Section.files),
      (LogicalKeyboardKey.digit3, Section.questions),
      (LogicalKeyboardKey.digit4, Section.places),
      (LogicalKeyboardKey.digit5, Section.rules),
      (LogicalKeyboardKey.digit1, Section.week),
    ]) {
      await press(tester, digit, held: LogicalKeyboardKey.alt);
      expect(shown(tester), section);
    }
  });

  testWidgets('it finds something to do by a part of its name, and does it', (
    tester,
  ) async {
    await open(tester);
    await find_(tester);
    for (final section in Section.values) {
      expect(inPanel('Go to ${section.label}'), findsOne);
    }
    // The arrows go round, and what is picked is said.
    await press(tester, LogicalKeyboardKey.arrowUp);
    expect(tester.takeAnnouncements().single.message.trim(), 'Show the Trash');
    await press(tester, LogicalKeyboardKey.enter);
    expect(find.byType(FindPanel), findsNothing);
    expect(shown(tester), Section.files);
    expect(find.text('lake 3.jpg'), findsOne);

    await find_(tester, 'how many');
    await tester.tap(inPanel('Change how many copies each file has'));
    await tester.pumpAndSettle();
    expect(shown(tester), Section.rules);
  });

  testWidgets('it lets a device in from anywhere', (tester) async {
    await open(tester);
    await find_(tester, 'let a dev');
    await press(tester, LogicalKeyboardKey.enter);
    expect(shown(tester), Section.places);
    expect(find.textContaining('It holds until'), findsOne);
  });

  testWidgets('it finds a File, and leads to it under Files', (tester) async {
    await open(tester);
    await find_(tester, 'lake');
    expect(inPanel('lake 1.jpg'), findsOne);
    expect(inPanel('in the Trash'), findsOne);
    await tester.tap(inPanel('lake 2.jpg'));
    await tester.pumpAndSettle();
    expect(find.byType(FindPanel), findsNothing);
    expect(shown(tester), Section.files);
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('picked')),
        matching: find.text('lake 2.jpg'),
      ),
      findsOne,
    );
  });

  testWidgets('many Files are shown under Files', (tester) async {
    await open(
      tester,
      calls: FakeCalls()
        ..files_ = [
          for (var n = 1; n <= 9; n++) listed('f$n', '/home/ada/lake $n.jpg'),
        ]
        ..histories = {
          for (var n = 1; n <= 9; n++)
            'f$n': history('f$n', [
              version('v$n', const Duration(days: 20)),
            ], path: '/home/ada/lake $n.jpg'),
        },
    );
    await find_(tester, 'lake');
    expect(inPanel('lake 6.jpg'), findsOne);
    expect(inPanel('lake 7.jpg'), findsNothing);
    await tester.tap(inPanel('Show all files with “lake”'));
    await tester.pumpAndSettle();
    expect(find.text('9 files with “lake” in the name or folder'), findsOne);
  });

  testWidgets('it says when nothing fits, and why no File can be found', (
    tester,
  ) async {
    final agent = await open(tester);
    await find_(tester, 'zebra');
    expect(inPanel('Nothing fits “zebra”'), findsOne);
    agent.value = const Down(NotRunning('/tmp/agent.sock'));
    await tester.pumpAndSettle();
    expect(inPanel('FriDrive does not answer'), findsOne);
  });

  testWidgets('it takes no File found for what was typed before', (
    tester,
  ) async {
    final calls = library()..files_.add(listed('f3', '/home/ada/plan.odt'));
    await open(tester, calls: calls);
    await find_(tester, 'an.o');
    expect(inPanel('plan.odt'), findsOne);
    calls.hold = Completer();
    await tester.enterText(find.byType(EditableText).last, 'lake');
    await tester.pumpAndSettle();
    // Still shown, but neither Enter nor a press takes it.
    expect(inPanel('looking…'), findsOne);
    await press(tester, LogicalKeyboardKey.enter);
    await tester.tap(inPanel('plan.odt'));
    await tester.pumpAndSettle();
    expect(find.byType(FindPanel), findsOne);
    expect(shown(tester), Section.week);

    calls.hold!.complete();
    await tester.pumpAndSettle();
    expect(inPanel('plan.odt'), findsNothing);
    expect(inPanel('looking…'), findsNothing);
    await press(tester, LogicalKeyboardKey.enter);
    expect(shown(tester), Section.files);
    expect(
      tester.widget<EditableText>(find.byType(EditableText)).controller.text,
      'lake',
    );
  });

  testWidgets('without a Library it says so, and asks for no File', (
    tester,
  ) async {
    final calls = library();
    final agent = await open(
      tester,
      calls: calls,
      state: live({'health': 'no_library'}),
    );
    await find_(tester, 'lake');
    expect(inPanel('This device has no library yet'), findsOne);
    agent.value = live({'health': 'stopped'});
    await tester.pumpAndSettle();
    expect(inPanel('FriDrive has stopped on this device'), findsOne);
    expect(calls.asked, isEmpty);
    // Once there is one, what was typed is looked for.
    agent.value = live({'files': 9, 'stores': stores}, names);
    await tester.pumpAndSettle();
    expect(inPanel('lake 1.jpg'), findsOne);
  });

  testWidgets('a panel goes with the Library, and the keys work on', (
    tester,
  ) async {
    final agent = await open(tester);
    await find_(tester, 'add a disk');
    await press(tester, LogicalKeyboardKey.enter);
    expect(find.text('Cancel'), findsOne);
    // Nothing leads away from what is asked.
    await press(
      tester,
      LogicalKeyboardKey.digit1,
      held: LogicalKeyboardKey.alt,
    );
    expect(shown(tester), Section.places);
    agent.value = live({'health': 'stopped'});
    await tester.pumpAndSettle();
    expect(find.text('Cancel'), findsNothing);
    await press(
      tester,
      LogicalKeyboardKey.digit1,
      held: LogicalKeyboardKey.alt,
    );
    expect(shown(tester), Section.week);
    await find_(tester);
  });

  testWidgets('a panel opened from it gives the focus back', (tester) async {
    await open(tester);
    await press(tester, LogicalKeyboardKey.tab);
    await press(tester, LogicalKeyboardKey.tab);
    final before = FocusManager.instance.primaryFocus;
    for (final what in ['add a disk', 'add proton']) {
      await find_(tester, what);
      await press(tester, LogicalKeyboardKey.enter);
      expect(FocusManager.instance.primaryFocus, isNot(before));
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(FocusManager.instance.primaryFocus, before);
    }
    // Where that went with its page, the keys are heard still.
    await press(
      tester,
      LogicalKeyboardKey.digit5,
      held: LogicalKeyboardKey.alt,
    );
    await tester.tap(find.text('One copy'));
    await tester.pumpAndSettle();
    await find_(tester, 'add a disk');
    await press(tester, LogicalKeyboardKey.enter);
    await press(tester, LogicalKeyboardKey.escape);
    await press(
      tester,
      LogicalKeyboardKey.digit1,
      held: LogicalKeyboardKey.alt,
    );
    expect(shown(tester), Section.week);
  });

  testWidgets('Ctrl Z undoes what ended last, and only that names the keys', (
    tester,
  ) async {
    final calls = FakeCalls();
    await open(tester, calls: calls);
    final operations = tester
        .widget<ToldPills>(find.byType(ToldPills))
        .operations;
    for (final file in ['fa', 'fb', 'fc']) {
      operations.restore(
        file,
        WirePath.fromJson('/home/ada/$file.txt'),
        'v1',
        asWhat: file,
      );
    }
    await tester.pump();
    final [a, b, c] = [...calls.started];
    for (final (each, file) in [(a, 'fa'), (c, 'fc'), (b, 'fb')]) {
      each.ends({
        'path': '/home/ada/$file.txt',
        'put_back': false,
        'already_newest': false,
        'replaced': 'v4',
        'newest': 'v5',
      });
      await tester.pumpAndSettle();
    }
    expect(find.text('Undo'), findsNWidgets(3));
    expect(find.text('Ctrl Z'), findsOne);
    await press(
      tester,
      LogicalKeyboardKey.keyZ,
      held: LogicalKeyboardKey.control,
    );
    expect(calls.started, hasLength(4));
    expect(calls.started.last.params['id'], 'fb');
  });

  testWidgets('Escape, its keys and a press beside it put it away, and the '
      'focus goes back', (tester) async {
    await open(tester);
    await press(tester, LogicalKeyboardKey.tab);
    final before = FocusManager.instance.primaryFocus;
    for (final away in [
      () => press(tester, LogicalKeyboardKey.escape),
      () => press(
        tester,
        LogicalKeyboardKey.keyK,
        held: LogicalKeyboardKey.control,
      ),
      () async {
        await tester.tapAt(const Offset(4, 700));
        await tester.pumpAndSettle();
      },
    ]) {
      await find_(tester);
      expect(FocusManager.instance.primaryFocus, isNot(before));
      await away();
      expect(find.byType(FindPanel), findsNothing);
      expect(FocusManager.instance.primaryFocus, before);
    }
  });

  testWidgets('a slash looks for a File, and Ctrl Z undoes what was told', (
    tester,
  ) async {
    final calls = library();
    await open(tester, calls: calls);
    await press(tester, LogicalKeyboardKey.slash, character: '/');
    expect(find.byType(FindPanel), findsOne);
    await tester.enterText(find.byType(EditableText).last, 'lake 1');
    await tester.pumpAndSettle();
    await tester.tap(inPanel('lake 1.jpg'));
    await tester.pumpAndSettle();
    expect(find.byType(TimeLine), findsOne);
    tester.widget<TimeLine>(find.byType(TimeLine)).focus!.requestFocus();
    await tester.pump();
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await press(tester, LogicalKeyboardKey.enter);
    calls.started.last.ends({
      'path': '/home/ada/Pictures/lake 1.jpg',
      'put_back': false,
      'already_newest': false,
      'replaced': 'v4',
      'newest': 'v5',
    });
    await tester.pumpAndSettle();
    expect(find.text('Undo'), findsOne);
    final before = calls.started.length;
    await press(
      tester,
      LogicalKeyboardKey.keyZ,
      held: LogicalKeyboardKey.control,
    );
    expect(calls.started.length, before + 1);
    // Under Files the slash leads to the field over it.
    await press(tester, LogicalKeyboardKey.slash, character: '/');
    expect(find.byType(FindPanel), findsNothing);
    expect(
      tester.widget<EditableText>(find.byType(EditableText)).focusNode.hasFocus,
      isTrue,
    );
  });
}
