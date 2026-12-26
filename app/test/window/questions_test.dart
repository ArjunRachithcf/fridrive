import 'dart:async';

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/look/pressable.dart';
import 'package:fridrive/look/shapes.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/files.dart';
import 'package:fridrive/window/navigation.dart';
import 'package:fridrive/window/page.dart';
import 'package:fridrive/window/panel.dart';
import 'package:fridrive/window/questions.dart';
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
    bool settle = true,
  }) async {
    final agent = await tester.show(
      waiting(calls.questions.length),
      reduceMotion: true,
      calls: calls,
      size: size,
    );
    await tester.ensureVisible(find.text('Answer'));
    await tester.tap(find.text('Answer'));
    await tester.pumpAndSettle();
    if (settle) await tester.pump(settling);
    return agent;
  }

  FakeCalls asking([List<Json>? questions]) => FakeCalls()
    ..questions = questions ?? [question('q1'), question('q2')]
    ..histories = asked;

  Future<void> press(WidgetTester tester, LogicalKeyboardKey key) async {
    await tester.sendKeyEvent(key);
    await tester.pumpAndSettle();
  }

  /// Chooses the answer [key], once it can be.
  Future<void> choose(WidgetTester tester, LogicalKeyboardKey key) async {
    await tester.pump(settling);
    await press(tester, key);
  }

  /// Chooses the answer [key], and gives it, once each can be.
  Future<void> give(WidgetTester tester, LogicalKeyboardKey key) async {
    await choose(tester, key);
    await tester.pump(settling);
    await press(tester, LogicalKeyboardKey.enter);
  }

  const one = LogicalKeyboardKey.digit1;
  const two = LogicalKeyboardKey.digit2;
  const enter = LogicalKeyboardKey.enter;

  testWidgets('a key is not explained by itself', (tester) async {
    final calls = asking([
      question(
        'q1',
        device: 'eeeeeeee5',
        apart: '/home/ada/Documents/plan (eeeeeeee).odt',
      ),
    ]);
    await open(tester, calls);
    await choose(tester, two);
    expect(
      find.textContaining(
        'is listed as plan (eeeeeeee).odt. No file',
        findRichText: true,
      ),
      findsOne,
    );
  });

  testWidgets('a question shows both sides, and what each answer does', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    final calls = asking();
    await open(tester, calls);
    expect(find.text('Same plan.odt?'), findsNWidgets(3));
    expect(find.textContaining('Found yesterday 14:30.'), findsOne);
    expect(
      find.bySemanticsLabel(
        'There first, from this device: plan.odt, 3.0 kB, changed 20 December '
        '14:30. Found second, from studio: plan.odt, 4.2 kB, changed '
        'yesterday 14:30, not here',
      ),
      findsOne,
    );
    expect(find.text('1.2 kB apart in size', findRichText: true), findsOne);
    expect(
      find.text('2 days between their changes', findRichText: true),
      findsOne,
    );
    expect(find.text('Kept apart until you answer'), findsOne);
    expect(find.bySemanticsLabel('Questions, 2 questions'), findsOne);
    // Nothing is chosen.
    expect(
      find.textContaining('What this does', findRichText: true),
      findsNothing,
    );

    await choose(tester, one);
    expect(find.text('One file, with the versions of both'), findsOne);
    expect(
      find.text(
        'What this does. They share one history as plan.odt: the one from '
        'studio was changed last and is its newest version, the one from this '
        'device stays as an older one. No file on a disk changes: a device '
        'that holds the older one keeps it until you restore the newest '
        'there.',
        findRichText: true,
      ),
      findsOne,
    );
    expect(find.textContaining('cannot be taken back'), findsOne);
    await tester.pump(settling);
    await tester.tap(find.text('They are two files'));
    await tester.pumpAndSettle();
    expect(find.text('Two files, each with its own versions'), findsOne);
    expect(
      find.text(
        'What this does. Both stay, each with its own versions. The one from '
        'this device keeps the name plan.odt; the one from studio is listed '
        'as plan (aaaaaaaa).odt, where aaaaaaaa stands for studio. No file on '
        'a disk is renamed.',
        findRichText: true,
      ),
      findsOne,
    );
    expect(find.text('plan (aaaaaaaa).odt'), findsOne);
    await press(tester, LogicalKeyboardKey.escape);
    expect(find.text('Kept apart until you answer'), findsOne);

    // Each File is acted on by its id: the one here is opened, the other
    // got.
    await tester.tap(
      find.bySemanticsLabel('Get a copy of plan.odt, the one from studio'),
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
    await choose(tester, one);
    // Changed at the same time, the Agent says which is on top.
    expect(
      find.textContaining(
        'as later.odt: the one from this device is its newest version, the '
        'one from studio stays as an older one.',
        findRichText: true,
      ),
      findsOne,
    );
    expect(
      find.textContaining('not in the Trash then', findRichText: true),
      findsOne,
    );
    expect(find.text('In the Trash'), findsOne);
    await choose(tester, two);
    expect(
      find.textContaining(
        'the names they have now: later.odt and plan.odt',
        findRichText: true,
      ),
      findsOne,
    );
    expect(
      find.text('The one there first is now /home/ada/Documents/later.odt.'),
      findsOne,
    );
  });

  testWidgets('an answer is chosen by one press and given by the next', (
    tester,
  ) async {
    final calls = asking();
    await open(tester, calls);
    // Enter alone chooses nothing.
    await press(tester, enter);
    expect(find.text('Answer: two files'), findsNothing);
    await give(tester, two);
    final first = calls.answers.single;
    expect((first.question.id, first.oneFile), ('q1', false));
    expect(find.text('Two files now'), findsOne);
    // The next is shown, with nothing chosen.
    expect(find.text('Kept apart until you answer'), findsOne);
    await press(tester, enter);
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers, hasLength(1));
    await tester.pump(settling);
    await tester.tap(find.text('They are one file'));
    await tester.pumpAndSettle();
    await tester.pump(settling);
    await tester.tap(find.text('Answer: one file'));
    await tester.pumpAndSettle();
    final second = calls.answers.last;
    expect((second.question.id, second.oneFile), ('q2', true));
    expect(find.text('No questions'), findsOne);
    await tester.tap(find.text('Back to this week'));
    await tester.pumpAndSettle();
    expect(find.text('1 thing to do'), findsOne);
  });

  testWidgets('the choice can be left again', (tester) async {
    final calls = asking();
    await open(tester, calls);
    for (final leave in [
      () => press(tester, LogicalKeyboardKey.escape),
      () => tester.tap(find.text('Not yet')),
    ]) {
      await choose(tester, one);
      await tester.pump(settling);
      await leave();
      await tester.pumpAndSettle();
      expect(find.text('Kept apart until you answer'), findsOne);
      await press(tester, enter);
    }
    // Nor is it kept for another question, or for this one later.
    await choose(tester, one);
    await press(tester, LogicalKeyboardKey.arrowRight);
    expect(find.text('Kept apart until you answer'), findsOne);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers, isEmpty);
  });

  testWidgets('what it does is in view before it can be given', (tester) async {
    final calls = asking();
    await open(tester, calls, size: const Size(640, 480));
    final said = find.textContaining('cannot be taken back');
    await choose(tester, two);
    expect(said.hitTestable(), findsOne);
    expect(find.text('Answer: two files').hitTestable(), findsOne);
    await tester.pump(settling);
    // Scrolled away, the press only brings it back.
    Scrollable.of(tester.element(said)).position.jumpTo(0);
    await tester.pump();
    expect(said.hitTestable(), findsNothing);
    await press(tester, enter);
    expect(calls.answers, isEmpty);
    expect(said.hitTestable(), findsOne);
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers, hasLength(1));
    // The next is read from its start.
    expect(find.text('Same plan.odt?').at(1).hitTestable(), findsOne);
  });

  for (final size in const [Size(1280, 860), Size(1280, 800), Size(640, 480)]) {
    testWidgets('at ${size.width} by ${size.height} nothing told lies over '
        'the answers', (tester) async {
      await open(tester, asking(), size: size);
      await give(tester, two);
      final told = tester.getRect(find.byType(ToldPills));
      expect(told.height, greaterThan(0));
      final page = find
          .ancestor(
            of: find.text('They are two files'),
            matching: find.byType(Scrollable),
          )
          .first;
      expect(tester.getRect(page).bottom, lessThanOrEqualTo(told.top));
      await choose(tester, one);
      expect(
        tester.getRect(find.text('Answer: one file').hitTestable()).bottom,
        lessThan(told.top),
      );
    });
  }

  testWidgets('a key held down answers nothing', (tester) async {
    Future<void> hold(LogicalKeyboardKey key) async {
      await tester.sendKeyDownEvent(key);
      for (var n = 0; n < 30; n++) {
        await tester.pump(const Duration(milliseconds: 100));
        await tester.sendKeyRepeatEvent(key);
      }
      await tester.sendKeyUpEvent(key);
      await tester.pumpAndSettle();
    }

    final calls = asking();
    await open(tester, calls);
    // On the button of an answer, it only chooses it.
    Focus.of(
      tester.element(
        find.descendant(
          of: find.bySemanticsLabel('They are one file'),
          matching: find.byType(GestureDetector),
        ),
      ),
    ).requestFocus();
    await tester.pump();
    await hold(enter);
    expect(find.text('Answer: one file'), findsOne);
    expect(calls.answers, isEmpty);
    // Pressed anew, and held, it gives this one answer.
    await hold(enter);
    expect(calls.answers.map((a) => a.question.id), ['q1']);
    expect(find.text('Kept apart until you answer'), findsOne);
  });

  group('pressed again and again', () {
    /// Presses [key] [times] times, each [apart] from the one before.
    Future<void> run(
      WidgetTester tester,
      LogicalKeyboardKey key,
      int times,
      Duration apart,
    ) async {
      for (var n = 0; n < times; n++) {
        await tester.pump(apart);
        await tester.sendKeyEvent(key);
      }
      await tester.pump();
    }

    const quick = Duration(milliseconds: 200);

    testWidgets('quickly it is never given, however long', (tester) async {
      final semantics = tester.ensureSemantics();
      final calls = asking();
      await open(tester, calls, settle: false);
      void expectOn(String label, bool on) => expect(
        tester.getSemantics(find.bySemanticsLabel(label)),
        isSemantics(isButton: true, isEnabled: on),
      );
      expectOn('They are one file', false);
      await run(tester, one, 20, quick);
      expect(find.text('Answer: one file'), findsNothing);
      // Off only for its second all the same.
      expectOn('They are one file', true);

      await choose(tester, one);
      expectOn('Answer: one file', false);
      tester.takeAnnouncements();
      await run(tester, enter, 20, quick);
      expect(calls.answers, isEmpty);
      expectOn('Answer: one file', true);
      expect(
        tester.takeAnnouncements().first.message,
        startsWith('Not answered'),
      );
      // The same with the mouse.
      for (var n = 0; n < 20; n++) {
        await tester.pump(quick);
        await tester.tap(find.text('Answer: one file'));
      }
      expect(calls.answers, isEmpty);
      // One that stands alone is meant.
      await tester.pump(settling);
      await press(tester, enter);
      expect(calls.answers, hasLength(1));
      semantics.dispose();
    });

    testWidgets('by a switch that presses about once a second it is given', (
      tester,
    ) async {
      for (final apart in const [
        Duration(milliseconds: 900),
        Duration(milliseconds: 500),
      ]) {
        final calls = asking([question('q1')]);
        await open(tester, calls, settle: false);
        // Too early does not start its second anew.
        await run(tester, one, 3, apart);
        expect(find.text('Answer: one file'), findsOne, reason: '$apart');
        await run(tester, enter, 3, apart);
        expect(calls.answers, hasLength(1), reason: '$apart');
        await tester.pumpWidget(const SizedBox());
      }
    });
  });

  testWidgets('nothing moves once a question is shown or an answer chosen', (
    tester,
  ) async {
    await tester.show(waiting(2), calls: asking());
    await tester.pumpAndSettle();
    await tester.tap(find.text('Questions').first);
    await tester.pumpAndSettle();
    expect(tester.hasRunningAnimations, isFalse);
    await tester.pump(settling);
    await tester.sendKeyEvent(one);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(tester.hasRunningAnimations, isTrue);
    await tester.pumpAndSettle();
    expect(tester.hasRunningAnimations, isFalse);
  });

  testWidgets('without motion the sheets are at their place at once', (
    tester,
  ) async {
    await open(tester, asking());
    await tester.sendKeyEvent(one);
    await tester.pump();
    final at = tester.getRect(find.byType(Sheet).last);
    await tester.pump(const Duration(milliseconds: 200));
    expect(tester.getRect(find.byType(Sheet).last), at);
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
    expect(
      find.textContaining('took the place of the one there first'),
      findsOne,
    );
    await choose(tester, one);
    expect(
      find.textContaining(
        'one history as plan (conflict).odt',
        findRichText: true,
      ),
      findsOne,
    );
    await choose(tester, two);
    expect(
      find.textContaining(
        'The one from studio keeps the name plan (conflict).odt; another file '
        'took the place of the one from this device, so that one is in the '
        'Trash.',
        findRichText: true,
      ),
      findsOne,
    );
    expect(find.textContaining('is renamed', findRichText: true), findsNothing);
  });

  testWidgets('a File changed under the person drops the choice, and says so', (
    tester,
  ) async {
    final calls = asking();
    final agent = await open(tester, calls);
    await choose(tester, one);
    await tester.pump(settling);
    calls.questions[0] = {
      ...calls.questions[0],
      'seen': 'seen anew',
      'found': {
        'version': 'new',
        'size': 9000,
        'modified_ms': past(Duration.zero),
      },
    };
    agent.value = waiting(2, 1);
    await tester.pumpAndSettle();
    await tester.pump(settling);
    // Its Versions are from before still, so nothing can be chosen.
    expect(find.text('Reading the two files…'), findsOne);
    expect(find.textContaining('your choice was dropped'), findsOne);
    await press(tester, enter);
    await give(tester, one);
    calls.histories['q1'] = history('q1', [
      version('new', Duration.zero, device: 'aaaaaaaa1', stores: ['studio']),
    ], path: _plan);
    agent.value = waiting(2, 2);
    await tester.pumpAndSettle();
    expect(find.textContaining('9.0 kB\ntoday 14:30'), findsOne);
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers, isEmpty);

    // And where the Agent knows of a change first, it says so.
    calls.answering.add(Future.error(refused('changed_since'))..ignore());
    await give(tester, one);
    expect(calls.answers.single.question.found.version, 'new');
    expect(find.textContaining('your choice was dropped'), findsNothing);
    expect(find.textContaining('nothing was answered'), findsOne);
    expect(find.text('No questions'), findsNothing);
  });

  testWidgets('one that changes while its answer is on its way starts over', (
    tester,
  ) async {
    final calls = asking();
    final agent = await open(tester, calls);
    final answer = Completer<Json>();
    calls.answering.add(answer.future);
    await give(tester, one);
    expect(calls.answers, hasLength(1));
    // Read again before the Agent refuses the answer.
    calls.questions[0] = {
      ...question('q1', apart: '/home/ada/Documents/plan (aaaaaaaa 2).odt'),
      'seen': 'seen anew',
    };
    agent.value = waiting(2, 1);
    await tester.pumpAndSettle();
    await tester.pump(settling);
    final dropped = find.textContaining('your choice was dropped');
    // It may have been taken still.
    expect(dropped, findsNothing);
    tester.takeAnnouncements();
    answer.completeError(refused('changed_since'));
    await tester.pumpAndSettle();
    expect(dropped, findsOne);
    expect(
      tester.takeAnnouncements().map((a) => a.message).join(),
      contains('your choice was dropped'),
    );
    expect(find.text('Kept apart until you answer'), findsOne);
    // Nothing typed at once is taken for an answer, however often.
    for (final key in [enter, one, enter, two, enter]) {
      await press(tester, key);
    }
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers, hasLength(1));
    // Chosen anew, it is to be read for its second again.
    await tester.pump(settling);
    await press(tester, two);
    expect(
      find.textContaining('as plan (aaaaaaaa 2).odt', findRichText: true),
      findsOne,
    );
    await press(tester, enter);
    expect(calls.answers, hasLength(1));
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers.last.question.seen, 'seen anew');
  });

  testWidgets('one that changed is not said so once its answer was taken', (
    tester,
  ) async {
    final calls = asking();
    final agent = await open(tester, calls);
    final answer = Completer<Json>();
    calls.answering.add(answer.future);
    await give(tester, one);
    // The answer joined the two, which is read before the reply comes.
    calls.histories['q1'] = {...calls.histories['first']!};
    agent.value = waiting(2, 1);
    await tester.pumpAndSettle();
    tester.takeAnnouncements();
    answer.complete({'path': _plan, 'file': 'first'});
    await tester.pumpAndSettle();
    expect(find.text('One file now: plan.odt'), findsOne);
    expect(find.textContaining('dropped'), findsNothing);
    expect(
      tester.takeAnnouncements().map((a) => a.message).join(),
      isNot(contains('dropped')),
    );
  });

  testWidgets('an answer that failed is given again only once it was read', (
    tester,
  ) async {
    final calls = asking();
    await open(tester, calls);
    final answer = Completer<Json>();
    calls.answering.add(answer.future);
    await give(tester, one);
    await tester.pump(settling);
    answer.completeError(refused('internal'));
    await tester.pumpAndSettle();
    expect(find.textContaining('was not answered'), findsOne);
    await press(tester, enter);
    expect(calls.answers, hasLength(1));
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers, hasLength(2));
  });

  testWidgets('a name taken meanwhile drops the choice too', (tester) async {
    final calls = asking();
    final agent = await open(tester, calls);
    await choose(tester, two);
    calls.questions[0] = question(
      'q1',
      apart: '/home/ada/Documents/plan (aaaaaaaa 2).odt',
    );
    agent.value = waiting(2, 1);
    await tester.pumpAndSettle();
    expect(find.textContaining('your choice was dropped'), findsOne);
    await tester.pump(settling);
    await press(tester, enter);
    expect(calls.answers, isEmpty);
  });

  testWidgets('one settled meanwhile stays, says so, and is left by the '
      'person', (tester) async {
    final calls = asking();
    final agent = await open(tester, calls);
    await choose(tester, one);
    await tester.pump(settling);
    calls
      ..questions = [calls.questions[1]]
      ..histories['q1'] = {...calls.histories['first']!};
    agent.value = waiting(1, 1);
    await tester.pumpAndSettle();
    expect(find.text('This question was settled'), findsOne);
    expect(find.textContaining('They are one file now.'), findsOne);
    expect(find.textContaining('It was not given.'), findsOne);
    await give(tester, one);
    expect(calls.answers, isEmpty);
    expect(find.text('This question was settled'), findsNothing);
    expect(find.text('Kept apart until you answer'), findsOne);

    // As when the answer from here comes too late.
    calls
      ..questions = []
      ..answering.add(Future.error(refused('no_such_question'))..ignore());
    await give(tester, two);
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
    await give(tester, two);
    expect(find.text('Giving your answer…'), findsOne);
    await tester.pump(settling);
    await give(tester, one);
    expect(calls.answers, hasLength(1));
    answer.completeError(const Disconnected('gone'));
    await tester.pumpAndSettle();
    expect(find.textContaining('taken your answer about plan.odt'), findsOne);
    expect(find.text('No questions'), findsNothing);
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
    await give(tester, two);
    expect(find.textContaining('listed as plan (aaaaaaaa 2).odt'), findsOne);
    await tester.tap(find.text('Show versions'));
    await tester.pumpAndSettle();
    expect(find.text('Version 1 of 1, the newest'), findsOne);
  });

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
        .widget<QuestionsPage>(find.byType(QuestionsPage))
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
    expect(find.text('Same plan.odt?'), findsWidgets);
  });

  group('a press meant for what was there before chooses nothing', () {
    final let = find.text('It shows this code: let it in');
    final Json join = {'id': 'r1', 'device': 'cccccccc3', 'code': '123-456'};
    Live both(int read) => live(
      {
        'stores': stores,
        'files': 9,
        'questions': 1,
        'joins_asked': [join],
      },
      names,
      read,
    );

    /// How the question whether to let a Device in can come up.
    final ways = <String, Future<void> Function(WidgetTester, FakeCalls)>{
      'after an answer': (tester, calls) async {
        final agent = await open(tester, calls);
        agent.value = both(1);
        await tester.pumpAndSettle();
        await give(tester, two);
        expect(calls.answers, hasLength(1));
      },
      'by its chip': (tester, calls) async {
        final agent = await open(tester, calls);
        agent.value = both(1);
        await tester.pumpAndSettle();
        await tester.pump(settling);
        await tester.tap(find.text('Let a device in?'));
        await tester.pump();
      },
      'by the arrows': (tester, calls) async {
        final agent = await open(tester, calls);
        agent.value = both(1);
        await tester.pumpAndSettle();
        await tester.pump(settling);
        await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
        await tester.pump();
      },
      'as it arrives': (tester, calls) async {
        calls.questions = [];
        final agent = await tester.show(
          waiting(0),
          reduceMotion: true,
          calls: calls,
        );
        await tester.tap(find.text('Questions').first);
        await tester.pumpAndSettle();
        await tester.pump(settling);
        agent.value = both(1);
        await tester.pump();
      },
      'from elsewhere': (tester, calls) async {
        await tester.show(both(0), reduceMotion: true, calls: calls);
        await tester.pumpAndSettle();
        await tester.pump(settling);
        await tester.tap(find.text('Places').first);
        await tester.pumpAndSettle();
        await tester.tap(find.text('Answer'));
        await tester.pump();
        await tester.pump();
      },
    };
    for (final MapEntry(key: way, value: come) in ways.entries) {
      for (final byKey in [true, false]) {
        testWidgets('$way, ${byKey ? 'by a key' : 'by the mouse'}', (
          tester,
        ) async {
          final calls = asking([question('q1')]);
          await come(tester, calls);
          expect(let, findsOne);
          Future<void> press() async {
            if (byKey) {
              await tester.sendKeyEvent(one);
            } else {
              await tester.ensureVisible(let);
              await tester.tap(let);
            }
            await tester.pump();
          }

          await press();
          expect(find.text('Let 123-456 in'), findsNothing);
          await tester.sendKeyEvent(enter);
          await tester.sendKeyEvent(enter);
          await tester.pump(settling);
          await tester.sendKeyEvent(enter);
          await tester.pumpAndSettle();
          expect(calls.started, isEmpty);
          expect(find.text('Let 123-456 in'), findsNothing);
          // Meant for it, it chooses.
          await tester.pump(settling);
          await press();
          expect(find.text('Let 123-456 in'), findsOne);
        });
      }
    }
  });

  group('a device that asks to join', () {
    const studio = 'aaaaaaaa1';
    Json join(
      String device, {
      String id = 'r1',
      String code = '123-456',
      String? replaces,
      bool recovered = false,
      Duration left = const Duration(minutes: 8),
    }) => {
      'id': id,
      'device': device,
      'code': code,
      'replaces': ?replaces,
      'recovered': recovered,
      'until_ms': now.add(left).millisecondsSinceEpoch,
    };
    Live library(List<Json> asks, [int questions = 0, int read = 0]) => live(
      {
        'stores': stores,
        'files': 9,
        'devices': 2,
        'questions': questions,
        'joins_asked': asks,
      },
      names,
      read,
    );
    Future<ValueNotifier<AgentState>> openAt(
      WidgetTester tester,
      FakeCalls calls,
      Live state, {
      DateTime Function()? clock,
    }) async {
      final agent = await tester.show(
        state,
        reduceMotion: true,
        calls: calls,
        clock: clock,
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Questions').first);
      await tester.pumpAndSettle();
      await tester.pump(settling);
      return agent;
    }

    testWidgets('is shown with its code, first, and counted', (tester) async {
      final semantics = tester.ensureSemantics();
      final calls = asking();
      await openAt(tester, calls, library([join('cccccccc3')], 2));
      expect(find.text('123-456'), findsOne);
      expect(find.text('Device cccccccc'), findsOne);
      expect(find.text('Asks to join, until 14:38'), findsOne);
      expect(find.bySemanticsLabel('Questions, 3 questions'), findsOne);
      expect(tester.widget<Navigation>(find.byType(Navigation)).asking, 1);
      expect(find.textContaining('turn it away.'), findsOne);
      expect(
        find.bySemanticsLabel(
          'It has no name here yet. Its key starts with cccccccc. Asks to '
          'join, until 14:38.',
        ),
        findsOne,
      );
      // The places it would join.
      expect(find.text('laptop'), findsOne);
      await choose(tester, one);
      // Told as what would be: it is not done by choosing it.
      expect(find.text('Would be in your library'), findsOne);
      expect(find.text('This cannot be taken back.'), findsOne);
      await choose(tester, two);
      expect(find.text('Would be turned away'), findsOne);
      expect(calls.started, isEmpty);
      expect(calls.toDevices, isEmpty);
      semantics.dispose();
    });

    /// Turns the Device away, which is told and leaves nothing to do.
    Future<Finder> turnedAway(WidgetTester tester) async {
      await openAt(tester, FakeCalls(), library([join('cccccccc3')]));
      await give(tester, two);
      final told = find.text('The device was turned away');
      expect(told, findsOne);
      return told;
    }

    testWidgets('what is told of it goes by itself', (tester) async {
      final told = await turnedAway(tester);
      await tester.pump(const Duration(seconds: 6));
      expect(told, findsOne);
      await tester.pump(const Duration(seconds: 3));
      await tester.pumpAndSettle();
      expect(told, findsNothing);
    }, semanticsEnabled: false);

    testWidgets('what is told of it does not go while something lies over '
        'it', (tester) async {
      final told = await turnedAway(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.control);
      await press(tester, LogicalKeyboardKey.keyK);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.control);
      expect(find.byType(PanelOver), findsOne);
      await tester.pump(const Duration(minutes: 5));
      expect(told, findsOne);
      await press(tester, LogicalKeyboardKey.escape);
      expect(find.byType(PanelOver), findsNothing);
      await tester.pump(const Duration(seconds: 9));
      await tester.pumpAndSettle();
      expect(told, findsNothing);
    }, semanticsEnabled: false);

    testWidgets('the way to put it away grows with the text', (tester) async {
      await turnedAway(tester);
      final cross = find.descendant(
        of: find.byWidgetPredicate(
          (w) => w is Pressable && w.label == 'Put this message away',
        ),
        matching: find.byType(ShapeIcon),
      );
      final usual = tester.getSize(cross);
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      await tester.pumpAndSettle();
      expect(tester.getSize(cross), usual * 2);
    }, semanticsEnabled: false);

    testWidgets('what is told of it stays longer with a screen reader', (
      tester,
    ) async {
      final told = await turnedAway(tester);
      await tester.pump(const Duration(seconds: 17));
      expect(told, findsOne);
      await tester.pump(const Duration(seconds: 4));
      await tester.pumpAndSettle();
      expect(told, findsNothing);
    });

    testWidgets('what is told of it does not go while it is used, or the '
        'window is not', (tester) async {
      final told = await turnedAway(tester);
      const long = Duration(minutes: 5);
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: Offset.zero);
      await mouse.moveTo(tester.getCenter(told));
      await tester.pump(long);
      expect(told, findsOne);
      await mouse.moveTo(Offset.zero);
      await tester.pump(const Duration(seconds: 6));
      // Someone is elsewhere, and has not seen it.
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await tester.pump(long);
      expect(told, findsOne);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump(const Duration(seconds: 6));
      expect(told, findsOne);
      final away = find.byWidgetPredicate(
        (w) => w is Pressable && w.label == 'Put this message away',
      );
      Focus.of(
        tester.element(
          find.descendant(of: away, matching: find.byType(GestureDetector)),
        ),
      ).requestFocus();
      await tester.pump();
      await tester.pump(long);
      expect(told, findsOne);
      FocusManager.instance.primaryFocus!.unfocus();
      await tester.pump();
      await tester.pump(const Duration(seconds: 9));
      await tester.pumpAndSettle();
      expect(told, findsNothing);
    }, semanticsEnabled: false);

    testWidgets('what is told lies over no page, nor the navigation', (
      tester,
    ) async {
      final told = await turnedAway(tester);
      for (final (size, textScale) in const [
        (Size(1280, 860), 1.0),
        (Size(640, 480), 1.0),
        (Size(1280, 860), 2.0),
        (Size(640, 480), 2.0),
      ]) {
        tester.view.physicalSize = size;
        tester.platformDispatcher.textScaleFactorTestValue = textScale;
        await tester.pumpAndSettle();
        for (final section in ['This week', 'Files', 'Places', 'Rules']) {
          await tester.tapOn(find.text(section).first);
          expect(told, findsOne);
          final bar = tester.getRect(find.byType(ToldPills));
          final page = tester.getRect(find.byType(SectionPage));
          final seen = find
              .ancestor(
                of: find.byType(SectionPage),
                matching: find.byType(Scrollable),
              )
              .evaluate();
          final bottom = seen.isEmpty
              ? page.bottom
              : tester
                    .getRect(
                      find
                          .ancestor(
                            of: find.byType(SectionPage),
                            matching: find.byType(Scrollable),
                          )
                          .first,
                    )
                    .bottom;
          expect(bottom, lessThanOrEqualTo(bar.top), reason: '$section $size');
          // Where it is above the page it scrolls and ends with it.
          final beside = find
              .ancestor(
                of: find.byType(Navigation),
                matching: find.byType(Scrollable),
              )
              .evaluate()
              .isEmpty;
          expect(
            beside && bar.overlaps(tester.getRect(find.byType(Navigation))),
            isFalse,
            reason: '$section $size',
          );
        }
      }
    }, semanticsEnabled: false);

    testWidgets('is let in once, by its very request', (tester) async {
      final calls = FakeCalls();
      final agent = await openAt(tester, calls, library([join('cccccccc3')]));
      await give(tester, one);
      final started = calls.started.single;
      expect(started.method, 'approve');
      expect(started.params, {'code': '123-456', 'request': 'r1'});
      expect(find.textContaining('Letting the device in.'), findsOne);
      // The Agent lists it no more as soon as it is let in.
      agent.value = library(const [], 0, 1);
      await tester.pumpAndSettle();
      expect(find.text('This device asks no more'), findsNothing);
      await give(tester, one);
      expect(calls.started, hasLength(1));
      started.ends({'device': 'cccccccc3'});
      await tester.pumpAndSettle();
      expect(find.text('The device is in your library now'), findsOne);
      expect(find.text('No questions'), findsOne);
    });

    testWidgets('is not answered in the place of another', (tester) async {
      final calls = FakeCalls();
      final agent = await openAt(tester, calls, library([join('cccccccc3')]));
      await choose(tester, one);
      await tester.pump(settling);
      // The same Device asks anew with the same code, as one recovered does.
      agent.value = library([join('cccccccc3', id: 'r2')], 0, 1);
      await tester.pump();
      await tester.sendKeyEvent(enter);
      await tester.pumpAndSettle();
      expect(calls.started, isEmpty);
      expect(calls.toDevices, isEmpty);
      // Enter was not meant for what is said now.
      expect(find.text('This device asks no more'), findsOne);
      await tester.pump(settling);
      await press(tester, enter);
      // On to that one, where nothing is chosen.
      expect(find.text('123-456'), findsOne);
      expect(find.text('Asks to join, until 14:38'), findsOne);
      await tester.pump(settling);
      await press(tester, enter);
      expect(calls.started, isEmpty);
      await give(tester, two);
      expect(calls.toDevices, ['refuse cccccccc3 for r2']);
    });

    testWidgets('that went away says so, and drops the choice', (tester) async {
      final calls = FakeCalls();
      final agent = await openAt(tester, calls, library([join('cccccccc3')]));
      await choose(tester, one);
      agent.value = library(const [], 0, 1);
      await tester.pumpAndSettle();
      expect(find.text('This device asks no more'), findsOne);
      expect(find.textContaining('It was not given.'), findsOne);
      await tester.pump(settling);
      await press(tester, enter);
      expect(find.text('No questions'), findsOne);
      expect(calls.started, isEmpty);
    });

    testWidgets('does not take the place of what is looked at', (tester) async {
      final calls = asking();
      final agent = await openAt(tester, calls, waiting(2));
      await choose(tester, one);
      await tester.pump(settling);
      agent.value = library([join('cccccccc3')], 2, 1);
      await tester.pumpAndSettle();
      expect(find.text('One file, with the versions of both'), findsOne);
      expect(find.text('Let a device in?'), findsOne);
      await press(tester, enter);
      expect(calls.answers.single.question.id, 'q1');
    });

    testWidgets('is not answered once its time ran out', (tester) async {
      var time = now;
      final calls = FakeCalls();
      await openAt(
        tester,
        calls,
        library([join('cccccccc3')]),
        clock: () => time,
      );
      await choose(tester, one);
      await tester.pump(settling);
      // As after the computer slept: the Agent did not notice yet.
      time = now.add(const Duration(minutes: 8));
      await tester.sendKeyEvent(enter);
      await tester.pumpAndSettle();
      expect(calls.started, isEmpty);
      expect(find.text('This device asks no more'), findsOne);
      expect(find.textContaining('its time ran out'), findsOne);
      // Nor does anything else in the window say that it asks.
      expect(find.text('A device wants to join'), findsNothing);
      expect(tester.widget<Navigation>(find.byType(Navigation)).asking, 0);
    });

    testWidgets('that ran out is asked about nowhere', (tester) async {
      var time = now;
      await tester.show(
        library([join('cccccccc3')]),
        reduceMotion: true,
        calls: FakeCalls(),
        clock: () => time,
      );
      await tester.pumpAndSettle();
      expect(find.text('Answer'), findsOne);
      expect(find.text('A device wants to join'), findsOne);
      time = now.add(const Duration(minutes: 9));
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(find.text('Answer'), findsNothing);
      expect(find.text('A device wants to join'), findsNothing);
      await tester.tap(find.text('Places').first);
      await tester.pumpAndSettle();
      expect(find.text('Answer'), findsNothing);
      await tester.tap(find.text('Find a file, or something to do'));
      await tester.pumpAndSettle();
      expect(find.textContaining('asks to join'), findsNothing);
    });

    testWidgets('runs out while it is looked at', (tester) async {
      var time = now;
      await openAt(
        tester,
        FakeCalls(),
        library([join('cccccccc3')]),
        clock: () => time,
      );
      time = now.add(const Duration(minutes: 9));
      await tester.pump(const Duration(seconds: 1));
      await tester.pump();
      expect(find.text('This device asks no more'), findsOne);
    });

    testWidgets('and one more are told apart, one let in elsewhere', (
      tester,
    ) async {
      final calls = FakeCalls()..failing.add(refused('no_such_join_request'));
      final agent = await openAt(
        tester,
        calls,
        library([
          join('cccccccc3'),
          join('eeeeeeee5', id: 'r2', code: '777-888'),
        ]),
      );
      expect(find.textContaining('More than one device asks now'), findsOne);
      await tester.tap(find.text('Let 777-888 in?'));
      await tester.pumpAndSettle();
      expect(find.text('777-888'), findsOne);
      await give(tester, two);
      expect(calls.toDevices, ['refuse eeeeeeee5 for r2']);
      expect(find.text('The device was not turned away'), findsOne);
      expect(find.textContaining('let in or turned away elsewhere'), findsOne);
      agent.value = library([join('cccccccc3')], 0, 1);
      await tester.pumpAndSettle();
      expect(find.text('This device asks no more'), findsOne);
      await tester.pump(settling);
      await press(tester, enter);
      expect(find.text('123-456'), findsOne);
    });

    testWidgets('names the one it removes by the name it has by then', (
      tester,
    ) async {
      final calls = FakeCalls()..cost_ = costing(copies: 40, seen: 'c1');
      final asks = [join('cccccccc3', replaces: studio)];
      final agent = await openAt(tester, calls, library(asks));
      await give(tester, one);
      expect(find.text('Let in a device in place of studio?'), findsOne);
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
          'joins_asked': asks,
        },
        const {
          'dddddddd4': 'laptop',
          'aaaaaaaa1': 'attic',
          'bbbbbbbb2': 'studio',
        },
      );
      await tester.pumpAndSettle();
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(calls.started, isEmpty);
      expect(find.text('Let in a device in place of attic?'), findsOne);
      expect(find.textContaining('This changed just now'), findsOne);
      expect(find.text('40 copies on attic no longer count.'), findsOne);
      expect(
        find.descendant(
          of: find.byType(PanelOver),
          matching: find.textContaining('studio'),
        ),
        findsNothing,
      );
      await tester.pump(settling);
      await tester.enterText(find.byType(EditableText), 'yes');
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(calls.started.single.params, containsPair('replacing', studio));
    });

    testWidgets('in place of another needs a typed yes to its cost', (
      tester,
    ) async {
      final calls = FakeCalls()
        ..cost_ = costing(copies: 40, versions: 2, files: 1, seen: 'c1');
      await openAt(
        tester,
        calls,
        library([join('cccccccc3', replaces: studio)]),
      );
      expect(
        find.text(
          'It takes the place of studio, which is removed from your library '
          'for good.',
        ),
        findsOne,
      );
      await give(tester, one);
      expect(calls.started, isEmpty);
      expect(calls.costs, [
        (CostOf.joining, join('cccccccc3', replaces: studio)['id']),
      ]);
      expect(find.textContaining('shows the code 123-456'), findsOne);
      expect(
        find.text(
          '2 saved versions of 1 file are lost: the only copy is on studio.',
        ),
        findsOne,
      );
      Future<void> yes() async {
        await tester.pump(settling);
        await tester.enterText(find.byType(EditableText), 'yes');
        await tester.testTextInput.receiveAction(TextInputAction.done);
        await tester.pumpAndSettle();
      }

      await yes();
      expect(calls.started.single.params, {
        'code': '123-456',
        'request': 'r1',
        'replacing': studio,
        'seen': 'c1',
      });
      expect(find.byType(PanelOver), findsNothing);

      // Its cost changed: nothing was done, and it is asked anew.
      calls.cost_ = costing(copies: 41, versions: 3, files: 1, seen: 'c2');
      calls.started.single.fails(refused('changed_since'));
      await tester.pumpAndSettle();
      expect(find.textContaining('nothing was done'), findsOne);
      expect(find.textContaining('3 saved versions of 1 file'), findsOne);
      expect(
        tester.widget<EditableText>(find.byType(EditableText)).controller.text,
        isEmpty,
      );

      // Counted again as the old one was removed, it was another.
      await yes();
      calls.started.last.ends({
        'device': 'cccccccc3',
        'cost': costing(copies: 42, seen: 'c3'),
      });
      await tester.pumpAndSettle();
      expect(find.text('The device is in your library now'), findsOne);
      expect(find.textContaining('something else than shown'), findsOne);
      expect(find.text('42 copies on studio no longer count.'), findsOne);
    });

    testWidgets('that recovered the library says what it takes over', (
      tester,
    ) async {
      final calls = FakeCalls()
        ..cost_ = costing(
          stores: [
            {'store': 'disk', 'kind': 'local_disk', 'path': '/media/disk'},
          ],
        );
      final agent = await openAt(
        tester,
        calls,
        library([join('cccccccc3', recovered: true)]),
      );
      await give(tester, one);
      expect(
        find.textContaining('no more copies in the disk at /media/disk'),
        findsOne,
      );
      // It asks anew meanwhile: the yes was to the request before.
      agent.value = library(
        [join('cccccccc3', id: 'r2', recovered: true)],
        0,
        1,
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('This device asks no more'), findsWidgets);
      expect(find.byType(EditableText), findsNothing);
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();
      expect(calls.started, isEmpty);
    });

    testWidgets('is led to from This week, and by what is found', (
      tester,
    ) async {
      await tester.show(
        library([join('cccccccc3')], 2),
        reduceMotion: true,
        calls: asking(),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Answer').first);
      await tester.pumpAndSettle();
      expect(find.text('123-456'), findsOne);
      await tester.tap(find.text('Rules').first);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Find a file, or something to do'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Answer the device that asks to join'));
      await tester.pumpAndSettle();
      expect(find.text('123-456'), findsOne);
    });
  });
}
