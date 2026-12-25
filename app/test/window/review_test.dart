import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/files.dart';
import 'package:fridrive/window/review.dart';
import 'package:fridrive/window/this_week.dart';
import 'package:fridrive/window/told_pills.dart';

import 'harness.dart';

const _plan = '/home/ada/Documents/plan.odt';

void main() {
  setUpAll(loadFonts);

  Live waiting(int questions, [int read = 0]) =>
      live({'stores': stores, 'files': 9, 'questions': questions}, names, read);

  /// The window at Review, as This week leads there, once its question can be
  /// answered.
  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester,
    FakeCalls calls, {
    Size size = const Size(1280, 1000),
  }) async {
    final agent = await tester.show(
      waiting(calls.questions.length),
      reduceMotion: true,
      calls: calls,
      size: size,
    );
    await tester.tap(
      find.descendant(
        of: find.byType(PillBox),
        matching: find.textContaining(' question', findRichText: true),
      ),
    );
    await tester.pumpAndSettle();
    await tester.pump(settling);
    return agent;
  }

  FakeCalls asking([List<Json>? questions]) => FakeCalls()
    ..questions = questions ?? [question('q1'), question('q2')]
    ..histories = asked;

  Future<void> press(WidgetTester tester, LogicalKeyboardKey key) async {
    await tester.sendKeyEvent(key);
    await tester.pumpAndSettle();
  }

  Future<void> controlOne(WidgetTester tester) async {
    await tester.sendKeyDownEvent(LogicalKeyboardKey.control);
    await tester.sendKeyEvent(LogicalKeyboardKey.digit1);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.control);
    await tester.pumpAndSettle();
  }

  testWidgets('a question shows both sides, and what each answer does', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    final calls = asking();
    await open(tester, calls);
    expect(find.text('Same plan.odt?'), findsOne);
    expect(find.text('1 of 2'), findsOne);
    expect(find.text('This device'), findsOne);
    expect(find.text('Studio'), findsOne);
    expect(find.text('3.0 kB, changed 20 December 14:30'), findsOne);
    expect(find.text('4.2 kB, changed yesterday 14:30'), findsOne);
    expect(find.text('Found yesterday 14:30'), findsOne);
    expect(find.text('1.2 kB apart in size', findRichText: true), findsOne);
    expect(
      find.text('2 days between their changes', findRichText: true),
      findsOne,
    );
    expect(
      find.text(
        'They share one history as plan.odt: the one from studio was changed '
        'last and is its newest version, the one from this device stays as an '
        'older one. No disk changes: a device that holds the older one keeps '
        'it until you restore the newest there.',
      ),
      findsOne,
    );
    expect(
      find.text(
        'Both stay, each with its own versions. The one from this device '
        'keeps the name plan.odt; the one from studio is listed under one of '
        'its own, as plan (aaaaaaaa).odt. No file on a disk is renamed.',
      ),
      findsOne,
    );
    expect(find.textContaining('cannot be taken back'), findsOne);
    expect(find.bySemanticsLabel('Questions, 2 questions'), findsOne);

    // Each File is acted on by its id: the one here is opened, the other
    // got.
    await tester.tap(
      find.bySemanticsLabel('Get a copy of plan.odt from studio'),
    );
    await tester.pump();
    final copy = calls.started.single;
    expect((copy.params['id'], copy.params['version']), ('q1', 'q1-v'));
    expect(calls.answers, isEmpty);
    semantics.dispose();
  });

  testWidgets('what is so already is not said to change', (tester) async {
    final calls = asking([
      {
        ...question(
          'q1',
          there: (10, Duration.zero),
          found: (10, Duration.zero),
          firstPath: '/home/ada/Documents/later.odt',
          onTop: 'first-v',
          apart: null,
        ),
        'found': {
          'version': 'q1-v',
          'size': 10,
          'modified_ms': past(Duration.zero),
          'trashed': true,
        },
      },
    ]);
    await open(tester, calls);
    expect(find.text('Same size', findRichText: true), findsOne);
    // Changed at the same time, the Agent says which is on top.
    expect(
      find.textContaining(
        'as later.odt: the one from this device is its newest version, the '
        'one from studio stays as an older one.',
      ),
      findsOne,
    );
    expect(find.textContaining('not in the Trash then'), findsOne);
    expect(find.text('In the Trash'), findsOne);
    expect(
      find.textContaining('the names they have now: later.odt and plan.odt'),
      findsOne,
    );
    expect(
      find.text('There first, now /home/ada/Documents/later.odt'),
      findsOne,
    );
  });

  testWidgets('keys answer the question shown, and no other', (tester) async {
    final calls = asking();
    await open(tester, calls);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    final first = calls.answers.single;
    expect((first.question.id, first.oneFile), ('q1', false));
    expect(find.text('Two files now'), findsOne);
    expect(find.text('2 of 2'), findsOne);
    // Held down, it answers no other, however long.
    await tester.pump(settling);
    await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
    // Nor does a press meant for the one before.
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await press(tester, LogicalKeyboardKey.arrowRight);
    await press(tester, LogicalKeyboardKey.enter);
    await tester.tap(find.text('One file').last);
    await controlOne(tester);
    expect(calls.answers, hasLength(1));
    await tester.pump(settling);
    await controlOne(tester);
    final second = calls.answers.last;
    expect((second.question.id, second.oneFile), ('q2', true));
    expect(find.text('All settled'), findsOne);
    await tester.tap(find.text('Back to this week'));
    await tester.pumpAndSettle();
    expect(find.text('Where your copies are'), findsOne);
  });

  testWidgets('a key answers only once what it does was in view', (
    tester,
  ) async {
    final calls = asking();
    await open(tester, calls, size: const Size(640, 700));
    final said = find.textContaining('cannot be taken back');
    expect(said.hitTestable(), findsNothing);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers, isEmpty);
    expect(said.hitTestable(), findsOne);
    // Nor by the second press of two at once.
    await controlOne(tester);
    expect(calls.answers, isEmpty);
    await tester.pump(settling);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers.single.oneFile, isFalse);

    // The next is read from its start, and answered no sooner. What is told
    // of the last hides none of what its answers do.
    final title = find.text('Same plan.odt?');
    expect(title.hitTestable(), findsOne);
    await tester.pump(settling);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers, hasLength(1));
    expect(title.hitTestable(), findsNothing);
    expect(
      tester.getBottomLeft(said).dy,
      lessThan(tester.getTopLeft(find.text('Two files now')).dy),
    );
    await tester.pump(settling);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers, hasLength(2));
  });

  testWidgets('what is told of the last answer hides not what the next does', (
    tester,
  ) async {
    final calls = asking();
    await open(tester, calls, size: const Size(1280, 800));
    await press(tester, LogicalKeyboardKey.enter);
    await tester.pump(settling);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers, hasLength(1));
    expect(
      tester.getBottomLeft(find.textContaining('cannot be taken back')).dy,
      lessThan(tester.getTopLeft(find.text('Two files now')).dy),
    );
  });

  testWidgets('a key held on an answer answers once', (tester) async {
    for (final (answer, key) in [
      ('One file', LogicalKeyboardKey.space),
      ('Two files', LogicalKeyboardKey.enter),
    ]) {
      final calls = asking([for (var n = 1; n <= 5; n++) question('q$n')]);
      for (var n = 3; n <= 5; n++) {
        calls.histories['q$n'] = history('q$n', [
          version('q$n-v', Duration.zero, device: 'aaaaaaaa1'),
        ], path: _plan);
      }
      await open(tester, calls);
      final button = find.widgetWithText(WordButton, answer);
      Focus.of(
        tester.element(
          find.descendant(of: button, matching: find.byType(GestureDetector)),
        ),
      ).requestFocus();
      await tester.pump();
      await tester.sendKeyDownEvent(key);
      for (var n = 0; n < 50; n++) {
        await tester.pump(const Duration(milliseconds: 100));
        await tester.sendKeyRepeatEvent(key);
      }
      await tester.sendKeyUpEvent(key);
      await tester.pumpAndSettle();
      expect(calls.answers.map((a) => a.question.id), ['q1']);
      // Pressed again, it answers the one shown now.
      await press(tester, key);
      expect(calls.answers.map((a) => a.question.id), ['q1', 'q2']);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('Ctrl 1 held answers once, and nothing that is settled', (
    tester,
  ) async {
    final calls = asking();
    final agent = await open(tester, calls);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.control);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.digit1);
    await tester.pumpAndSettle();
    await tester.pump(settling);
    await tester.sendKeyRepeatEvent(LogicalKeyboardKey.digit1);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.digit1);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.control);
    expect(calls.answers, hasLength(1));

    calls.questions = [];
    agent.value = waiting(0, 1);
    await tester.pumpAndSettle();
    await tester.pump(settling);
    expect(find.text('This question was settled'), findsOne);
    await controlOne(tester);
    expect(calls.answers, hasLength(1));
  });

  testWidgets('an answer too soon is not taken, and it is said', (
    tester,
  ) async {
    final calls = asking();
    await open(tester, calls);
    bool early() => tester
        .widget<WordButton>(find.widgetWithText(WordButton, 'One file'))
        .early;
    expect(early(), isFalse);
    await press(tester, LogicalKeyboardKey.enter);
    expect(early(), isTrue);
    tester.takeAnnouncements();
    await press(tester, LogicalKeyboardKey.enter);
    expect(
      tester.takeAnnouncements().single.message,
      startsWith('Not answered'),
    );
    expect(calls.answers, hasLength(1));
    await tester.pump(settling);
    expect(early(), isFalse);
  });

  testWidgets('one there first that another file replaced is not said to '
      'keep a name', (tester) async {
    final calls = asking([
      question(
        'q1',
        path: '/home/ada/Documents/plan (conflict).odt',
        firstPath: null,
        apart: null,
      ),
    ]);
    await open(tester, calls);
    expect(find.text('There first, replaced since'), findsOne);
    expect(find.textContaining('one history as plan (conflict).odt'), findsOne);
    expect(
      find.textContaining(
        'The one from studio keeps the name plan (conflict).odt; another file '
        'took the place of the one from this device, so that one is in the '
        'Trash.',
      ),
      findsOne,
    );
    expect(find.textContaining('No file on a disk is renamed'), findsNothing);
  });

  testWidgets('a File changed under the person is shown before it is '
      'answered about', (tester) async {
    final calls = asking();
    final agent = await open(tester, calls);
    calls.questions[0] = {
      ...calls.questions[0],
      'found': {
        'version': 'new',
        'size': 9000,
        'modified_ms': past(Duration.zero),
      },
    };
    agent.value = waiting(2, 1);
    await tester.pumpAndSettle();
    await tester.pump(settling);
    // Its Versions are from before still.
    expect(find.text('Reading the two files…'), findsOne);
    await press(tester, LogicalKeyboardKey.enter);
    calls.histories['q1'] = history('q1', [
      version('new', Duration.zero, device: 'aaaaaaaa1', stores: ['studio']),
    ], path: _plan);
    agent.value = waiting(2, 2);
    await tester.pumpAndSettle();
    expect(find.text('9.0 kB, changed today 14:30'), findsOne);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers, isEmpty, reason: 'only just shown');
    await tester.pump(settling);

    // And where the Agent knows of a change first, it says so.
    calls.answering.add(Future.error(refused('changed_since'))..ignore());
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers.single.question.found.version, 'new');
    expect(find.textContaining('nothing was answered'), findsOne);
    expect(find.text('1 of 2'), findsOne);
  });

  testWidgets('one settled meanwhile stays, says so, and is left by the '
      'person', (tester) async {
    final calls = asking();
    final agent = await open(tester, calls);
    calls
      ..questions = [calls.questions[1]]
      ..histories['q1'] = {...calls.histories['first']!};
    agent.value = waiting(1, 1);
    await tester.pumpAndSettle();
    expect(find.text('Same plan.odt?'), findsOne);
    expect(find.text('This question was settled'), findsOne);
    expect(find.textContaining('They are one file now.'), findsOne);
    expect(find.text('1 of 2'), findsOne);
    await controlOne(tester);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.answers, isEmpty);
    expect(find.text('2 of 2'), findsOne);

    // As when the answer from here comes too late.
    await tester.pump(settling);
    calls
      ..questions = []
      ..answering.add(Future.error(refused('no_such_question'))..ignore());
    await press(tester, LogicalKeyboardKey.enter);
    expect(find.textContaining('was settled already'), findsOne);
    expect(find.text('Your answer changed nothing.'), findsOne);
    expect(find.text('This question was settled'), findsOne);
  });

  testWidgets('an answer on its way is not given twice, nor said to be lost', (
    tester,
  ) async {
    final calls = asking([question('q1')]);
    await open(tester, calls);
    final answer = Completer<Json>();
    calls.answering.add(answer.future);
    await press(tester, LogicalKeyboardKey.enter);
    await tester.pump(settling);
    await controlOne(tester);
    expect(calls.answers, hasLength(1));
    answer.completeError(const Disconnected('gone'));
    await tester.pumpAndSettle();
    expect(find.textContaining('taken your answer about plan.odt'), findsOne);
    expect(find.text('All settled'), findsNothing);
  });

  testWidgets('the renamed one is named as the Agent did', (tester) async {
    final calls =
        asking([
            question('q1', apart: '/home/ada/Documents/plan (aaaaaaaa 2).odt'),
          ])
          ..answering.add(
            Future.value({
              'path': '/home/ada/Documents/plan (aaaaaaaa 2).odt',
              'file': 'q1',
            }),
          );
    await open(tester, calls);
    expect(
      find.textContaining('one of its own, as plan (aaaaaaaa 2).odt'),
      findsOne,
    );
    await tester.tap(find.text('Two files').last);
    await tester.pumpAndSettle();
    expect(find.textContaining('listed as plan (aaaaaaaa 2).odt'), findsOne);
    await tester.tap(find.text('Show versions'));
    await tester.pumpAndSettle();
    expect(find.text('All files'), findsOne);
  });

  for (final size in const [Size(1280, 860), Size(640, 480)]) {
    testWidgets('at ${size.width} by ${size.height} the answers can be '
        'scrolled clear of what is told', (tester) async {
      await open(tester, asking(), size: size);
      await tester.ensureVisible(find.text('Two files').last);
      await tester.tap(find.text('Two files').last);
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.arrowRight);
      final told = find.byType(ToldPills);
      expect(tester.getSize(told).height, greaterThan(0));
      final answer = find.widgetWithText(WordButton, 'Two files');
      final position = Scrollable.of(tester.element(answer)).position;
      position.jumpTo(position.maxScrollExtent);
      await tester.pumpAndSettle();
      expect(
        tester.getRect(answer).bottom,
        lessThanOrEqualTo(tester.getRect(told).top),
      );
    });
  }

  testWidgets('the arrows go from one to the next, and many are read as one '
      'goes on', (tester) async {
    final calls = asking([
      for (var n = 1; n <= 210; n++)
        question('q${'$n'.padLeft(3, '0')}', asked: const Duration(days: 1)),
    ]);
    for (var n = 1; n <= 210; n++) {
      final id = 'q${'$n'.padLeft(3, '0')}';
      calls.histories[id] = {...asked['q1']!, 'id': id};
    }
    final agent = await open(tester, calls);
    Future<void> go(LogicalKeyboardKey key, int times) async {
      for (var i = 0; i < times; i++) {
        await tester.sendKeyEvent(key);
        await tester.pump();
      }
      await tester.pumpAndSettle();
    }

    expect(find.text('1 of 210'), findsOne);
    await go(LogicalKeyboardKey.arrowRight, 209);
    expect(find.text('210 of 210'), findsOne);
    // Read again from the start, those further on wait still.
    await go(LogicalKeyboardKey.arrowLeft, 209);
    agent.value = waiting(210, 1);
    await tester.pumpAndSettle();
    expect(find.text('1 of 210'), findsOne);
    final all = tester
        .widget<ReviewScreen>(find.byType(ReviewScreen))
        .work
        .questions
        .all;
    expect(all.map((q) => q.$2).toSet(), {Asking.waiting});
    expect(all, hasLength(210));
  });

  testWidgets('questions not answered for are asked again', (tester) async {
    final calls = asking()..broken = const Disconnected('gone');
    await open(tester, calls);
    expect(find.text('FriDrive did not give the questions'), findsOne);
    calls.broken = null;
    await tester.tap(find.text('Try again'));
    await tester.pumpAndSettle();
    expect(find.text('Same plan.odt?'), findsOne);
  });
}
