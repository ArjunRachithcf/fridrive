import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/window/find.dart';
import 'package:fridrive/window/navigation.dart';
import 'package:fridrive/window/section.dart';
import 'package:fridrive/window/time_line.dart';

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
    expect(find.text('9 files found'), findsOne);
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
    await tester.tap(find.bySemanticsLabel('4 versions'));
    await tester.pumpAndSettle();
    expect(find.byType(TimeLine), findsOne);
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
