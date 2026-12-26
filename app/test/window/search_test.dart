import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/time_line.dart';

import 'harness.dart';

const _lake = '/home/ada/Pictures/lake 1.jpg';

void main() {
  setUpAll(loadFonts);

  /// The window at Search, with [query] typed and answered.
  Future<ValueNotifier<AgentState>> search(
    WidgetTester tester,
    FakeCalls calls, {
    String query = '',
    Live? state,
    Size size = const Size(1280, 860),
    String home = '/nonexistent',
  }) async {
    final agent = await tester.show(
      state ?? live({'files': 1204, 'stores': stores}, names),
      reduceMotion: true,
      calls: calls,
      size: size,
      desktop: fakeDesktop(home: home),
    );
    await tester.tap(find.text('Files'));
    await tester.pumpAndSettle();
    if (query.isNotEmpty) {
      await tester.enterText(find.byType(EditableText), query);
      await tester.pumpAndSettle();
    }
    return agent;
  }

  /// [count] Files, each here and with one Version.
  FakeCalls holding(int count) => FakeCalls()
    ..files_ = [
      for (var n = 1; n <= count; n++)
        listed('f$n', '/home/ada/Pictures/lake $n.jpg'),
    ]
    ..histories = {
      for (var n = 1; n <= count; n++)
        'f$n': history(
          'f$n',
          [version('v$n', const Duration(days: 20))],
          path: '/home/ada/Pictures/lake $n.jpg',
          onDisk: '/home/ada/Pictures/lake $n.jpg',
        ),
    };

  const picked = titled;

  testWidgets('with nothing typed it lists the whole library, the newest '
      'first', (tester) async {
    final calls = holding(3);
    calls.files_[2] = listed(
      'f3',
      '/home/ada/Pictures/lake 3.jpg',
      changed: const Duration(minutes: 5),
    );
    await search(tester, calls);
    expect(find.text('1,204 files, newest change first'), findsOne);
    expect(calls.asked.single, (
      query: '',
      after: null,
      limit: 120,
      trashed: false,
      unreached: false,
    ));
    double left(String name) => tester.getTopLeft(find.text(name)).dx;
    expect(left('lake 3.jpg'), lessThan(left('lake 1.jpg')));
    // The person picks, and typing goes into the field at once.
    expect(find.text('Pick a file'), findsOne);
    expect(
      tester
          .state<EditableTextState>(find.byType(EditableText))
          .widget
          .focusNode
          .hasFocus,
      isTrue,
    );
  });

  testWidgets('it answers as one types, and picks the first', (tester) async {
    final semantics = tester.ensureSemantics();
    final calls = holding(3);
    await search(tester, calls, query: 'LAKE');
    expect(find.text('lake 2.jpg'), findsOne);
    expect(picked('lake 1.jpg'), findsOne);
    expect(
      find.text('3 files with “LAKE” in the name or folder'),
      findsOne,
      reason: 'how many',
    );
    expect(find.bySemanticsLabel('This device, holds a copy'), findsOne);
    expect(find.bySemanticsLabel('Proton Drive, holds a copy'), findsOne);
    expect(find.bySemanticsLabel('studio, has no copy'), findsOne);
    expect(find.text('Version 1 of 1, the newest'), findsOne);
    expect(
      tester.takeAnnouncements().map((a) => a.message),
      contains('3 files found'),
    );
    await tester.enterText(find.byType(EditableText), 'sea');
    await tester.pumpAndSettle();
    expect(find.text('Nothing found'), findsOne);
    expect(find.textContaining('“sea”'), findsOne);
    expect(find.textContaining('What is in files is not'), findsOne);
    expect(find.text('Pick a file'), findsOne);
    // What was typed can be taken away again.
    await tester.tap(find.bySemanticsLabel('Clear the search'));
    await tester.pumpAndSettle();
    expect(find.text('lake 2.jpg'), findsOne);
    expect(find.bySemanticsLabel('Clear the search'), findsNothing);
    semantics.dispose();
  });

  testWidgets('typed faster than answered, only the last is shown, and one is '
      'asked at a time', (tester) async {
    final calls = holding(3);
    await search(tester, calls);
    calls.asked.clear();
    final hold = calls.hold = Completer<void>();
    for (final typed in ['l', 'la', 'lak', 'lake 2']) {
      await tester.enterText(find.byType(EditableText), typed);
      await tester.pump();
    }
    expect(calls.asked, hasLength(1));
    expect(find.text('Looking…'), findsOne);
    // Nothing is opened by an answer to something else.
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    final last = calls.hold = Completer<void>();
    hold.complete();
    await tester.pumpAndSettle();
    expect(find.text('Looking…'), findsOne, reason: 'what came is old');
    last.complete();
    await tester.pumpAndSettle();
    expect(calls.asked.map((a) => a.query).toSet(), {'l', 'lake 2'});
    expect(find.text('lake 3.jpg'), findsNothing);
    expect(picked('lake 2.jpg'), findsOne);
    expect(ran, isEmpty);
  });

  testWidgets('an answer to what is typed no more is not shown', (
    tester,
  ) async {
    final calls = holding(130);
    await search(tester, calls);
    calls.asked.clear();
    final hold = calls.hold = Completer<void>();
    await tester.enterText(find.byType(EditableText), 'l');
    await tester.pump();
    await tester.enterText(find.byType(EditableText), 'lake 130');
    final last = calls.hold = Completer<void>();
    hold.complete();
    await tester.pumpAndSettle();
    expect(calls.asked, hasLength(2));
    // What is listed is what was there before, and it says so.
    expect(find.text('Looking…'), findsOne);
    expect(find.textContaining('in the name or folder'), findsNothing);
    last.complete();
    await tester.pumpAndSettle();
    expect(picked('lake 130.jpg'), findsOne);
  });

  testWidgets('Enter opens, and changes or makes nothing', (tester) async {
    final calls = FakeCalls()
      ..files_ = [listed('away', '/home/ada/Pictures/far.jpg', here: false)]
      ..trash = [
        listed('t', '/home/ada/Pictures/old.jpg', trashed: Duration.zero),
      ]
      ..histories = {
        'away': history('away', [version('v', Duration.zero)]),
        't': history('t', [
          version('w', Duration.zero),
        ], trashed: Duration.zero),
      };
    for (final (typed, first) in [('far', 'Get a copy'), ('old', 'Put back')]) {
      await search(tester, calls, query: typed);
      expect(find.text(first), findsOne);
      expect(find.text('Enter'), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(calls.started, isEmpty);
    }
  });

  testWidgets('its versions take the keyboard with them', (tester) async {
    final calls = holding(1);
    (calls.histories['f1']!['versions']! as List).add(
      version('v2', const Duration(days: 1)),
    );
    await search(tester, calls, query: 'lake');
    // The navigation had it before the field.
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shift);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shift);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    expect(find.text('Yesterday at 14:30'), findsOne);
    await tester.tap(find.byType(TimeLine));
    await tester.pumpAndSettle();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await tester.pumpAndSettle();
    expect(find.text('Yesterday at 14:30'), findsNothing);
  });

  testWidgets('no key acts on a file while another answer is waited for', (
    tester,
  ) async {
    final calls = holding(3);
    calls.histories['f1']!.remove('on_disk');
    for (final typed in ['lake 1', 'lake 2']) {
      await search(tester, calls, query: typed);
      calls.hold = Completer<void>();
      await tester.enterText(find.byType(EditableText), 'lake 3');
      await tester.pump();
      expect(picked('$typed.jpg'), findsOne);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.control);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.control);
      await tester.pump();
      calls.hold!.complete();
      calls.hold = null;
      await tester.pumpAndSettle();
      expect(calls.started, isEmpty);
      expect(ran, isEmpty);
    }
  });

  testWidgets('what is told of a file late is not taken for the next', (
    tester,
  ) async {
    final calls = holding(3);
    await search(tester, calls, query: 'lake');
    final hold = calls.holdVersions = Completer<void>();
    await tester.tap(find.text('lake 2.jpg'));
    await tester.pump();
    await tester.tap(find.text('lake 3.jpg'));
    await tester.pump();
    calls.holdVersions = Completer<void>();
    hold.complete();
    await tester.pumpAndSettle();
    expect(picked('lake 3.jpg'), findsOne);
    expect(find.text('Open'), findsNothing, reason: 'not told of it yet');
    calls.holdVersions!.complete();
    await tester.pumpAndSettle();
    expect(find.text('Open'), findsOne);
  });

  testWidgets('more is read a page at a time, those in the Trash last', (
    tester,
  ) async {
    final calls = holding(130)
      ..trash = [
        listed(
          't',
          '/home/ada/Pictures/lake gone.jpg',
          trashed: const Duration(days: 2),
        ),
      ];
    calls.histories['t'] = history(
      't',
      [version('w', const Duration(days: 9))],
      path: '/home/ada/Pictures/lake gone.jpg',
      trashed: const Duration(days: 2),
    );
    await search(tester, calls, query: 'lake');
    expect(
      find.text('More than 120 files with “lake” in the name or folder'),
      findsOne,
    );
    expect(calls.asked.last.trashed, isFalse);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.end);
    await tester.pumpAndSettle();
    expect(calls.asked.last.trashed, isTrue);
    expect(find.text('131 files with “lake” in the name or folder'), findsOne);
    await tester.sendKeyEvent(LogicalKeyboardKey.end);
    await tester.pumpAndSettle();
    expect(picked('lake gone.jpg'), findsOne);
    expect(find.text('In the Trash'), findsOne);
  });

  testWidgets('it says while it still looks', (tester) async {
    final calls = holding(3);
    await search(tester, calls, query: 'lake');
    calls.hold = Completer();
    await tester.enterText(find.byType(EditableText), 'lake 1');
    await tester.pumpAndSettle();
    expect(find.text('Looking…'), findsOne);
    expect(find.textContaining('3 files with'), findsNothing);
    calls.hold!.complete();
    await tester.pumpAndSettle();
    expect(find.text('Looking…'), findsNothing);
    expect(find.text('1 file with “lake 1” in the name or folder'), findsOne);
  });

  testWidgets('the arrows go through the results, and Enter opens', (
    tester,
  ) async {
    final calls = holding(7);
    await search(tester, calls, query: 'lake');
    Future<void> press(LogicalKeyboardKey key) async {
      await tester.sendKeyEvent(key);
      await tester.pumpAndSettle();
    }

    // Down by a row, however many are in one.
    await press(LogicalKeyboardKey.arrowDown);
    final columns = [
      for (var n = 1; n <= 7; n++)
        if (picked('lake $n.jpg').evaluate().isNotEmpty) n - 1,
    ].single;
    expect(columns, greaterThan(1));
    final below = columns + 1;
    await press(LogicalKeyboardKey.arrowRight);
    expect(picked('lake ${below + 1}.jpg'), findsOne);
    await press(LogicalKeyboardKey.arrowLeft);
    expect(picked('lake $below.jpg'), findsOne);
    await press(LogicalKeyboardKey.enter);
    await press(LogicalKeyboardKey.arrowUp);
    expect(picked('lake 1.jpg'), findsOne);
    // Up from the first row is back in the field.
    await press(LogicalKeyboardKey.arrowUp);
    await press(LogicalKeyboardKey.escape);
    expect(find.text('1,204 files, newest change first'), findsOne);
  });

  testWidgets('a file here is opened and shown, by key and by button', (
    tester,
  ) async {
    final folder = Directory.systemTemp.createTempSync('fri-search-');
    addTearDown(() => folder.deleteSync(recursive: true));
    final path = '${folder.path}/lake.jpg';
    File(path).writeAsBytesSync([1]);
    final calls = FakeCalls()
      ..files_ = [listed('f', path)]
      ..histories = {
        'f': history(
          'f',
          [version('v', Duration.zero, path: path)],
          path: path,
          onDisk: path,
        ),
      };
    await search(tester, calls, query: 'lake');
    Future<void> wait(int count) async {
      await tester.outside(() => ran.length >= count);
      await tester.pumpAndSettle();
    }

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await wait(1);
    // Held down, a key does each once.
    Focus.of(tester.element(find.text('Open'))).requestFocus();
    await tester.pump();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.space);
    await wait(2);
    await tester.sendKeyRepeatEvent(LogicalKeyboardKey.space);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.space);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.control);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.keyR);
    await wait(3);
    await tester.sendKeyRepeatEvent(LogicalKeyboardKey.keyR);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.keyR);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.control);
    await tester.tap(find.text('Show in folder'));
    await wait(4);
    expect(ran.map((r) => r.$1), ['xdg-open', 'xdg-open', 'gdbus', 'gdbus']);
    expect(ran.first.$2, ['file://$path']);
    expect(find.text('Get a copy'), findsNothing);
  });

  testWidgets('a program is not run, and it is said', (tester) async {
    final folder = Directory.systemTemp.createTempSync('fri-search-');
    addTearDown(() => folder.deleteSync(recursive: true));
    final path = '${folder.path}/lake.jpg';
    File(path).writeAsStringSync('#!/bin/sh');
    final calls = FakeCalls()
      ..files_ = [listed('f', path)]
      ..histories = {
        'f': history(
          'f',
          [version('v', Duration.zero, path: path)],
          path: path,
          onDisk: path,
        ),
      };
    await search(tester, calls, query: 'lake');
    await tester.tap(find.text('Open'));
    final said = find.text('lake.jpg is not opened from here');
    await tester.outside(() => said.evaluate().isNotEmpty);
    expect(ran, isEmpty);
    expect(said, findsOne);
  });

  group('a file that is not here', () {
    late FakeCalls calls;
    late Directory home;

    setUp(() {
      home = Directory.systemTemp.createTempSync('fri-search-');
      addTearDown(() => home.deleteSync(recursive: true));
      Directory('${home.path}/Downloads').createSync();
      calls = FakeCalls()
        ..files_ = [listed('f', _lake, here: false)]
        ..histories = {
          'f': history('f', [
            version('v', Duration.zero, stores: ['disk', 'proton', 'studio']),
          ]),
        };
    });

    testWidgets('is got as a copy among the downloads, which says how far it '
        'is, and is shown', (tester) async {
      File('${home.path}/Downloads/lake 1.jpg').createSync();
      await search(tester, calls, query: 'lake', home: home.path);
      expect(find.text('Not here'), findsOne);
      expect(find.text('Open'), findsNothing);
      await tester.tap(find.text('Get a copy'));
      await tester.pump();
      final operation = calls.started.single;
      expect((operation.method, operation.params['id']), ('get', 'f'));
      // Nothing there is overwritten.
      final to = operation.params['to']! as String;
      expect(to, '${home.path}/Downloads/lake 1 (2).jpg');
      operation.tells({'step': 'downloading'});
      await tester.pump();
      expect(find.textContaining('Fetching lake 1.jpg'), findsOne);
      // Told wherever the person went.
      await tester.tap(find.text('This week'));
      operation.tells({'step': 'writing', 'done': 1, 'total': 2});
      await tester.pumpAndSettle();
      expect(find.textContaining('Getting a copy'), findsOne);
      operation.ends({'to': to, 'size': 3});
      await tester.pumpAndSettle();
      expect(find.text('Copied as lake 1 (2).jpg'), findsOne);
      await tester.tap(find.text('Show'));
      await tester.pumpAndSettle();
      expect(ran.single.$1, 'gdbus');
      await tester.tap(find.bySemanticsLabel('Put this message away'));
      await tester.pumpAndSettle();
      expect(find.textContaining('Copied as'), findsNothing);
    });

    testWidgets('gets another name when one was just taken', (tester) async {
      await search(tester, calls, query: 'lake', home: home.path);
      await tester.tap(find.text('Get a copy'));
      await tester.pump();
      calls.started.single.fails(refused('already_exists'));
      await tester.pumpAndSettle();
      expect(calls.started, hasLength(2));
      expect(calls.started.last.params['to'], endsWith('/lake 1 (2).jpg'));
      calls.started.last.ends({'to': 'x', 'size': 3});
      await tester.pumpAndSettle();
    });

    testWidgets('can be stopped, unless it is too late', (tester) async {
      await search(tester, calls, query: 'lake', home: home.path);
      await tester.tap(find.text('Get a copy'));
      await tester.pump();
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(find.text('Stopped. No copy was made.'), findsOne);

      await tester.tap(find.text('Get a copy'));
      await tester.pump();
      final late = calls.started.last..stops = false;
      await tester.tap(find.text('Cancel'));
      await tester.pump();
      expect(late.cancels, 1);
      expect(find.text('Cancel'), findsNothing);
      late.ends({'to': 'x', 'size': 3});
      await tester.pumpAndSettle();
      expect(find.text('Copied as lake 1.jpg'), findsOne);
    });

    testWidgets('whose places are away says which, and what to do', (
      tester,
    ) async {
      final away = {
        'since_ms': past(const Duration(hours: 1)),
        'kind': 'signed_out',
        'why': 'x',
      };
      await search(
        tester,
        calls,
        query: 'lake',
        home: home.path,
        state: live({
          'stores': [
            stores[0],
            stores[1],
            {
              ...stores[2],
              'failing': {...away, 'kind': 'not_there'},
            },
            {...stores[3], 'failing': away},
            {
              ...stores[2],
              'id': 'spare',
              'path': '/media/spare',
              'failing': {...away, 'kind': 'not_there'},
            },
          ],
        }, names),
      );
      expect(
        find.bySemanticsLabel('Proton Drive, cannot be used now'),
        findsOne,
      );
      await tester.tap(find.text('Get a copy'));
      await tester.pump();
      calls.started.single.fails(refused('unreachable'));
      await tester.pumpAndSettle();
      expect(find.text('No copy of lake 1.jpg was made'), findsOne);
      expect(find.text('It is on studio. Wake studio.'), findsOne);
      expect(find.textContaining('at /media/spare'), findsNothing);
      expect(
        find.textContaining('It is on the disk at /media/disk. Connect'),
        findsOne,
      );
      expect(find.textContaining('Sign in under Places.'), findsOne);
    });

    testWidgets('whose Agent stops midway may be there all the same', (
      tester,
    ) async {
      final agent = await search(tester, calls, query: 'lake', home: home.path);
      await tester.tap(find.text('Get a copy'));
      await tester.pump();
      agent.value = const Connecting();
      calls.started.single.fails(const Disconnected('gone'));
      await tester.pumpAndSettle();
      expect(find.textContaining('while it copied lake 1.jpg'), findsOne);
      expect(
        find.textContaining('may be there all the same, as lake 1.jpg in '),
        findsOne,
      );
      // It only restarts: what was found stays, and Search does.
      expect(picked('lake 1.jpg'), findsOne);
      agent.value = const Down(NotRunning('/s'));
      await tester.pumpAndSettle();
      expect(find.text('FriDrive is not running on this device'), findsOne);
      agent.value = live({'stores': stores}, names, 9);
      await tester.pumpAndSettle();
      expect(picked('lake 1.jpg'), findsOne, reason: 'as it was typed');
    });
  });

  testWidgets('what is shown follows changes, and the one picked stays', (
    tester,
  ) async {
    final calls = holding(4);
    final agent = await search(tester, calls, query: 'lake');
    await tester.tap(find.text('lake 3.jpg'));
    await tester.pumpAndSettle();
    calls.asked.clear();

    // An event that changed only what it said.
    agent.value = live({'stores': stores}, names);
    await tester.pumpAndSettle();
    expect(calls.asked, isEmpty);

    // Another Device renamed it: no longer found, but still the one picked.
    calls.files_.removeAt(2);
    calls.histories['f3'] = history('f3', [
      version('v3', const Duration(days: 20), stores: ['studio']),
      version('w3', Duration.zero, stores: ['studio']),
    ], path: '/home/ada/Pictures/sea.jpg');
    agent.value = live({'stores': stores}, names, 1);
    await tester.pumpAndSettle();
    expect(find.text('lake 3.jpg'), findsNothing);
    expect(picked('sea.jpg'), findsOne);
    expect(find.text('Open'), findsNothing, reason: 'it is not here now');

    // Deleted there.
    calls.histories['f3'] = history(
      'f3',
      [
        version('v3', const Duration(days: 20), stores: ['studio']),
      ],
      path: '/home/ada/Pictures/sea.jpg',
      trashed: Duration.zero,
    );
    agent.value = live({'stores': stores}, names, 2);
    await tester.pumpAndSettle();
    expect(find.textContaining('in the Trash since today'), findsOne);

    calls.histories.remove('f3');
    agent.value = live({'stores': stores}, names, 3);
    await tester.pumpAndSettle();
    expect(find.text('This file is no longer in your library'), findsOne);
  });

  testWidgets('a search that is not answered says so, and is tried again', (
    tester,
  ) async {
    final calls = holding(2)..broken = const Disconnected('gone');
    final agent = await search(tester, calls, query: 'lake');
    expect(find.text('FriDrive did not answer this search'), findsOne);
    calls.broken = null;
    await tester.tap(find.text('Try again'));
    await tester.pumpAndSettle();
    expect(find.text('2 files with “lake” in the name or folder'), findsOne);
    calls.broken = const Disconnected('gone');
    agent.value = live({'stores': stores}, names, 5);
    await tester.pumpAndSettle();
    expect(find.text('lake 2.jpg'), findsOne);
    expect(find.textContaining('may be out of date'), findsOne);
  });

  testWidgets('a name that is not text is shown, and acted on by its bytes', (
    tester,
  ) async {
    final odd = WirePath.fromBytes([...'/w/caf'.codeUnits, 0xe9]).json;
    final home = Directory.systemTemp.createTempSync('fri-search-');
    addTearDown(() => home.deleteSync(recursive: true));
    final calls = FakeCalls()
      ..files_ = [listed('f', odd, here: false)]
      ..histories = {
        'f': history('f', [
          version('v', Duration.zero, path: odd, stores: ['studio']),
        ], path: odd),
      };
    await search(tester, calls, query: 'caf', home: home.path);
    expect(picked('caf�'), findsOne);
    await tester.tap(find.text('Get a copy'));
    await tester.pump();
    final to = WirePath.fromJson(calls.started.single.params['to']);
    expect(to.bytes, [...'${home.path}/caf'.codeUnits, 0xe9]);
    calls.started.single.ends({});
    await tester.pumpAndSettle();
  });

  testWidgets('typing goes on when the window is made smaller', (tester) async {
    await search(tester, holding(9), query: 'lake');
    tester.view.physicalSize = const Size(640, 700);
    await tester.pumpAndSettle();
    final field = tester.state<EditableTextState>(find.byType(EditableText));
    expect(field.widget.focusNode.hasFocus, isTrue);
    expect(
      field.textEditingValue.selection,
      const TextSelection.collapsed(offset: 4),
    );
  });

  testWidgets('in a small window the list comes first, and the one picked is '
      'a press away', (tester) async {
    final calls = holding(9);
    await search(tester, calls, query: 'lake', size: const Size(640, 700));
    expect(find.text('lake 2.jpg'), findsOne);
    expect(titled('lake 1.jpg'), findsNothing);
    await tester.tap(find.text('Show its versions'));
    await tester.pumpAndSettle();
    expect(titled('lake 1.jpg'), findsOne);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    await tester.tap(find.text('lake 2.jpg'));
    await tester.pumpAndSettle();
    expect(titled('lake 2.jpg'), findsOne);
    // Another search shows what it finds.
    await tester.enterText(find.byType(EditableText), 'lake 3');
    await tester.pumpAndSettle();
    expect(titled('lake 3.jpg'), findsNothing);
    expect(find.text('Show its versions'), findsOne);
  });
}
