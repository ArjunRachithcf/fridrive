import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/look/shapes.dart';
import 'package:fridrive/look/tokens.dart';

import 'harness.dart';

void main() {
  setUpAll(loadFonts);

  const files = 'Files that wait for copies';
  const todo = 'What to know and do';
  const places = 'Where your copies are';
  const tall = Size(1280, 2400);

  testWidgets('all well: the herd is home, and nothing to do', (tester) async {
    final semantics = tester.ensureSemantics();
    await tester.show(
      live({
        'files': 1204,
        'devices': 2,
        'rule': {'min_copies': 1},
      }),
      reduceMotion: true,
    );
    expect(find.text('All your files have their copies'), findsOne);
    final herd = tester.widget<Herd>(find.byType(Herd));
    expect((herd.home, herd.behind), (1204, null));
    expect(find.bySemanticsLabel('1,204 files with every copy'), findsOne);
    expect(find.text('2 devices', findRichText: true), findsOne);
    expect(find.text(places), findsOne);
    expect(find.text(todo), findsNothing);
    expect(find.text(files), findsNothing);
    semantics.dispose();
  });

  testWidgets('something of everything has its place', (tester) async {
    await tester.show(live(everything), reduceMotion: true, size: tall);
    final herd = tester.widget<Herd>(find.byType(Herd));
    expect((herd.home, herd.behind), (1192, Palette.dark.amber));
    for (final text in [
      '1,192 files',
      '12 waiting',
      todo,
      places,
      files,
      'lake 0.jpg',
      'Show more of 12',
    ]) {
      expect(find.text(text), findsOne, reason: text);
    }
    expect(find.text('6 copies to make', findRichText: true), findsOne);
    // Not while a place is away.
    expect(find.textContaining('within some minutes'), findsNothing);
    expect(find.text('2 questions', findRichText: true), findsOne);
    // The gravest place that is away stands at the top.
    expect(find.bySemanticsLabel('c cannot be used'), findsOne);
  });

  testWidgets('Files short that no copying helps are not listed', (
    tester,
  ) async {
    await tester.show(
      live({
        'files': 3,
        'files_short': 3,
        'short': [shortFile(1)],
        'rule': {'min_copies': 2},
        'unmeetable': {'ways': <Object>[]},
      }),
      reduceMotion: true,
    );
    expect(find.text('3 waiting'), findsOne);
    expect(find.text(files), findsNothing);
    final herd = tester.widget<Herd>(find.byType(Herd));
    expect((herd.home, herd.behind), (0, Palette.dark.red));
  });

  testWidgets('more Files short than counted leave no herd', (tester) async {
    await tester.show(
      live({
        'files': 1,
        'files_short': 2,
        'short': [shortFile(1)],
        'rule': {'min_copies': 2},
      }),
      reduceMotion: true,
    );
    expect(tester.widget<Herd>(find.byType(Herd)).home, 0);
    expect(find.text('2 waiting'), findsOne);
    expect(find.textContaining('within some minutes'), findsOne);
    expect(find.text(files), findsOne);
  });

  testWidgets('no File is said to be home while Copies may be gone', (
    tester,
  ) async {
    await tester.show(
      live({
        'files': 9,
        'rule': {'min_copies': 1},
        'takeover': {
          'code': '123-456',
          'stores': <String>[],
          'devices': ['aaaaaaaa1'],
        },
      }),
      reduceMotion: true,
    );
    expect(tester.widget<Herd>(find.byType(Herd)).home, 0);
    expect(find.text('9 files'), findsNothing);
  });

  testWidgets('without a Library, or an Agent, nothing is claimed', (
    tester,
  ) async {
    final agent = await tester.show(const Connecting(), reduceMotion: true);
    for (final state in <AgentState>[
      const Connecting(),
      const Down(NotRunning('/tmp/agent.sock')),
      live({'health': 'no_library'}),
      live({...everything, 'health': 'stopped'}),
    ]) {
      agent.value = state;
      await tester.pump();
      expect(tester.widget<Herd>(find.byType(Herd)).home, 0);
      expect(find.text(places), findsNothing);
      expect(find.text(files), findsNothing);
    }
    // Catching up: the page is there, but no File is said to be home.
    agent.value = live({'files': 5, 'rule_catching_up': true});
    await tester.pump();
    expect(tester.widget<Herd>(find.byType(Herd)).home, 0);
    expect(find.text(places), findsOne);
  });

  testWidgets('more Files short are read a page at a time, and again when '
      'status was', (tester) async {
    final asked = <(String?, int)>[];
    var total = 120;
    var broken = false;
    Completer<void>? hold;
    Future<ShortFiles> read({String? after, required int limit}) async {
      asked.add((after, limit));
      await hold?.future;
      if (broken) throw const Disconnected('gone');
      final from = after == null ? 0 : int.parse(after);
      final to = (from + limit).clamp(0, total);
      return ShortFiles.fromJson({
        'files': [for (var n = from; n < to; n++) shortFile(n)],
        if (to < total) 'next': '$to',
      });
    }

    Live state(int reads) =>
        live({...everything, 'files_short': total}, const {}, reads);
    final agent = await tester.show(
      state(1),
      reduceMotion: true,
      size: const Size(1280, 12000),
      calls: FakeCalls()..short = read,
    );
    int rows() => find.textContaining('.jpg').evaluate().length;
    final more = find.textContaining('Show more');
    expect(rows(), 5);
    expect(asked, isEmpty, reason: 'status has the first few');

    await tester.tap(more);
    await tester.pumpAndSettle();
    expect(rows(), 50);
    expect(asked, [(null, 50)]);
    await tester.tap(more);
    await tester.pumpAndSettle();
    expect((rows(), asked.last), (100, ('50', 50)));

    // An event that changed only what it said asks for nothing.
    asked.clear();
    agent.value = state(1);
    await tester.pumpAndSettle();
    expect(asked, isEmpty);
    // `status` was read again: those shown are, and some have their Copies.
    total = 70;
    agent.value = state(2);
    await tester.pumpAndSettle();
    expect(rows(), 70);
    expect(asked, [(null, 100)]);
    expect(more, findsNothing);

    // Read once more while the list is being read: so is the list, after.
    final held = hold = Completer<void>();
    asked.clear();
    agent.value = state(3);
    await tester.pumpAndSettle();
    agent.value = state(4);
    await tester.pumpAndSettle();
    expect(asked, hasLength(1));
    hold = null;
    held.complete();
    await tester.pumpAndSettle();
    expect(asked, hasLength(2));

    broken = true;
    agent.value = state(5);
    await tester.pumpAndSettle();
    expect(rows(), 70, reason: 'those read stay');
    expect(find.textContaining('did not give more'), findsOne);
  });
}
