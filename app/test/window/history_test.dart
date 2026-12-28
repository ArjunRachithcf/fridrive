import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/time_line.dart';

import 'harness.dart';

const _isNow = 'This is the file as it is now';
const _restore = 'Restore this version';
const _copy = 'Get a copy of it';
const _lake = '/home/ada/Pictures/lake 1.jpg';

/// A File with a Version from another Device, one from here kept, one that
/// only Proton Drive holds, and the newest.
FakeCalls _calls() => FakeCalls()
  ..histories = {
    'f0': history('f0', [
      version(
        'v1',
        const Duration(days: 60),
        path: '/home/ada/Pictures/old.jpg',
        device: 'aaaaaaaa1',
        stores: ['here'],
      ),
      version('v2', const Duration(days: 3), size: 4500, stores: ['proton']),
      version('v3', const Duration(days: 1), size: 4000),
      version('v4', const Duration(minutes: 28)),
    ], onDisk: _lake),
  };

void main() {
  setUpAll(loadFonts);

  /// The window at the history of the first File that waits for Copies, as
  /// This week leads there.
  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester,
    FakeCalls calls, {
    Size size = const Size(1280, 1100),
  }) async {
    final agent = await tester.show(
      live({
        'stores': stores,
        'files': 9,
        'files_short': 1,
        'short': [shortFile(0)],
        'rule': {'min_copies': 3},
      }, names),
      reduceMotion: true,
      calls: calls,
      size: size,
    );
    await tester.ensureVisible(find.text('lake 0.jpg'));
    await tester.tap(find.text('lake 0.jpg'));
    await tester.pumpAndSettle();
    return agent;
  }

  Live again(int read) => live({'stores': stores}, names, read);

  Future<void> press(WidgetTester tester, LogicalKeyboardKey key) async {
    await tester.sendKeyEvent(key);
    await tester.pumpAndSettle();
  }

  Json restored({
    bool putBack = false,
    bool already = false,
    bool gone = false,
    String? replaced,
    String? newest = 'v5',
  }) => {
    'path': _lake,
    'version': 'x',
    'from_ms': 1,
    'put_back': putBack,
    'already_newest': already,
    'was_gone': gone,
    'replaced': ?replaced,
    'newest': ?newest,
  };

  testWidgets('This week leads to a file’s versions, the newest first', (
    tester,
  ) async {
    await open(tester, _calls());
    expect(titled('lake 1.jpg'), findsOne);
    expect(find.text('Today at 14:02'), findsOne);
    // Which saved it, and which keeps it.
    expect(find.text('This device'), findsNWidgets(2));
    expect(find.text('3.0 kB, 1.0 kB less'), findsOne);
    expect(find.text(_isNow), findsOne);
    expect(find.text(_restore), findsNothing);
  });

  testWidgets('a version out of reach says so, with what brings it back', (
    tester,
  ) async {
    final calls = _calls();
    final versions = calls.histories['f0']!['versions'] as List<Json>;
    versions[2] = {
      ...versions[2],
      'stores': <String>[],
      'unreached': ['disk'],
    };
    versions[3] = {
      ...versions[3],
      'stores': <String>[],
      'unreached': <String>[],
    };
    await open(tester, calls);
    expect(find.text('Out of reach'), findsOne);
    expect(
      find.textContaining(
        'No place is known to hold a copy that can still be read.',
      ),
      findsOne,
    );
    expect(find.text('Kept on'), findsNothing);
    expect(find.text(_copy), findsNothing);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    expect(find.textContaining('and no device reaches it'), findsOne);
    await tester.tap(find.text('Show disk'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Disk at /media/disk.'), findsOne);
  });

  testWidgets('the arrows go through the versions, and Enter restores one, '
      'which can be undone', (tester) async {
    final calls = _calls();
    await open(tester, calls);
    // The newest is not restored over itself.
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.started, isEmpty);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    expect(find.text('Yesterday at 14:30'), findsOne);
    expect(find.textContaining('as a new version'), findsOne);
    // Not twice at once, however fast.
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    final restore = calls.started.single;
    expect(restore.method, 'restore');
    expect(restore.params, {'file': _lake, 'id': 'f0', 'version': 'v3'});
    expect(find.text('Restoring lake 1.jpg…'), findsOne);
    expect(find.text('Cancel'), findsNothing, reason: 'it never stops');
    // Not twice at once.
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.started, hasLength(1));

    restore.ends(restored(replaced: 'v4'));
    await tester.pumpAndSettle();
    expect(
      find.text('Restored lake 1.jpg to how it was yesterday 14:30'),
      findsOne,
    );
    await tester.tap(find.text('Undo'));
    await tester.pump();
    expect(calls.started.last.params, {
      'file': _lake,
      'id': 'f0',
      'newest': 'v5',
      'version': 'v4',
    });
    calls.started.last.ends(restored(replaced: 'v5'));
    await tester.pumpAndSettle();
    expect(find.text('Undone: lake 1.jpg is as it was before'), findsOne);
    expect(find.text('Undo'), findsNothing);
  });

  testWidgets('an Undo of what was changed since says so, and leads to its '
      'versions', (tester) async {
    final calls = _calls();
    await open(tester, calls);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await press(tester, LogicalKeyboardKey.enter);
    calls.started.last.ends(restored(replaced: 'v4'));
    await tester.pumpAndSettle();
    // Pressed from elsewhere, where the Trash was shown last.
    await tester.tap(find.text('Trash'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Undo'));
    await tester.pump();
    calls.started.last.fails(refused('changed_since'));
    await tester.pumpAndSettle();
    expect(find.text('lake 1.jpg was not changed back'), findsOne);
    expect(find.textContaining('changed or deleted since'), findsOne);
    await tester.tap(find.text('Show versions'));
    await tester.pumpAndSettle();
    expect(find.byType(TimeLine), findsOne);
  });

  testWidgets('a file that was gone is said to be restored', (tester) async {
    final calls = _calls();
    calls.histories['f0'] = history(
      'f0',
      [
        version('v1', const Duration(days: 2)),
        version('v2', const Duration(hours: 1), device: 'aaaaaaaa1'),
      ],
      onDisk: _lake,
      holds: 'v1',
    );
    await open(tester, calls);
    await tester.tap(find.text(_restore));
    await tester.pump();
    calls.started.single.ends(restored(already: true, gone: true));
    await tester.pumpAndSettle();
    expect(find.textContaining('Restored lake 1.jpg'), findsOne);
    expect(find.textContaining('like this already'), findsNothing);
  });

  testWidgets('the current one is what the disk here holds, not the newest', (
    tester,
  ) async {
    final calls = _calls();
    final versions = [
      version('v1', const Duration(days: 2)),
      version('v2', const Duration(hours: 1), device: 'aaaaaaaa1'),
    ];
    calls.histories['f0'] = history('f0', versions, onDisk: _lake, holds: 'v1');
    final agent = await open(tester, calls);
    expect(find.text(_isNow), findsNothing);
    expect(find.textContaining('is not this version'), findsOne);
    await tester.tap(find.text(_restore));
    await tester.pump();
    expect(calls.started.single.params['version'], 'v2');
    // No Version is added, but the file here is another.
    calls.started.single.ends(
      restored(already: true, replaced: 'v1', newest: 'v2'),
    );
    await tester.pumpAndSettle();
    expect(find.textContaining('Restored lake 1.jpg'), findsOne);
    expect(find.text('Undo'), findsOne);
    await press(tester, LogicalKeyboardKey.home);
    expect(find.text(_isNow), findsOne);

    // Where the Agent cannot tell, another Device's is not said to be it.
    calls.histories['f0'] = history('f0', versions, onDisk: _lake);
    agent.value = again(1);
    await tester.pumpAndSettle();
    expect(find.text(_isNow), findsNothing);
    await press(tester, LogicalKeyboardKey.end);
    expect(find.text(_isNow), findsNothing);
  });

  testWidgets('versions of one minute are told apart by the second', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..histories = {
        'f0': history('f0', [
          version('v1', const Duration(minutes: 5)),
          version('v2', const Duration(minutes: 1)),
          version('v3', const Duration(seconds: 31)),
          version('v4', const Duration(seconds: 1)),
        ], onDisk: _lake),
      };
    await open(tester, calls);
    expect(find.text('Today at 14:29:59'), findsOne);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    expect(find.text('Today at 14:29:29'), findsOne);
    await press(tester, LogicalKeyboardKey.home);
    expect(find.text('Today at 14:25'), findsOne);
  });

  testWidgets('a restore refused says why in plain words', (tester) async {
    final calls = _calls();
    await open(tester, calls);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    for (final (reason, data, words) in <(String, Json, String)>[
      ('being_written', {}, 'being written right now'),
      ('folder_skipped', {}, 'Get a copy of this version instead'),
      (
        'watched_folder_missing',
        {'path': '/media/usb'},
        'The folder /media/usb is missing',
      ),
      ('disk_missing', {}, 'Connect it first'),
      ('not_in_watched_folder', {}, 'does not keep on this device'),
      ('not_the_listed_file', {}, 'Another file in your library has its name'),
      ('file_not_there', {}, 'Another file has its name now, or it was'),
      ('not_on_device', {}, 'Get a copy of it first'),
      ('something_new', {}, 'FriDrive says: ENGLISH'),
    ]) {
      await tester.tap(find.text(_restore));
      await tester.pump();
      calls.started.last.fails(refused(reason, data));
      await tester.pumpAndSettle();
      expect(find.text('lake 1.jpg was not restored'), findsOne);
      expect(find.textContaining(words), findsOne, reason: reason);
    }
  });

  testWidgets('a restore whose Agent stops is not said to have failed', (
    tester,
  ) async {
    final calls = _calls();
    final agent = await open(tester, calls);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await tester.tap(find.text(_restore));
    await tester.pump();
    agent.value = const Connecting();
    calls.started.last.fails(const Disconnected('gone'));
    await tester.pumpAndSettle();
    expect(find.textContaining('may have been restored all'), findsOne);
    // It answers again, and the history shows it was.
    calls.histories['f0'] = history('f0', [
      ...(calls.histories['f0']!['versions']! as List).cast<Json>(),
      version('v5', Duration.zero, size: 4000),
    ], onDisk: _lake);
    agent.value = again(7);
    await tester.pumpAndSettle();
    final line = tester.widget<TimeLine>(find.byType(TimeLine));
    expect(line.versions, hasLength(5));
  });

  testWidgets('a version not on this device is got first, beside the file and '
      'marked with its time', (tester) async {
    final calls = _calls();
    await open(tester, calls);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    expect(find.textContaining('not on this device yet'), findsOne);
    await tester.tap(find.text(_restore));
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.started, isEmpty);
    await tester.tap(find.text(_copy));
    await tester.pump();
    final copy = calls.started.single;
    expect((copy.method, copy.params['version']), ('get', 'v2'));
    expect(
      copy.params['to'],
      '/home/ada/Pictures/lake 1 (2026-12-20 14.30).jpg',
    );
    // Then it is here.
    (calls.histories['f0']!['versions']! as List)[1] = version(
      'v2',
      const Duration(days: 3),
      stores: ['proton', 'here'],
    );
    copy.ends({'to': 'x', 'size': 1});
    await tester.pumpAndSettle();
    expect(find.text('In /home/ada/Pictures'), findsOne);
    await tester.tap(find.text(_restore));
    await tester.pump();
    expect(calls.started.last.params['version'], 'v2');
  });

  testWidgets('the one picked stays when the file changes, and the newest '
      'stays the newest', (tester) async {
    final calls = _calls();
    final agent = await open(tester, calls);
    final before = (calls.histories['f0']!['versions']! as List).cast<Json>();
    calls.histories['f0'] = history('f0', [
      ...before,
      version('v5', Duration.zero),
    ], onDisk: _lake);
    agent.value = again(1);
    await tester.pumpAndSettle();
    expect(find.text('Today at 14:30'), findsOne, reason: 'it followed');
    await press(tester, LogicalKeyboardKey.home);
    calls.histories['f0'] = history('f0', [
      ...before,
      version('v5', Duration.zero),
      version('v6', Duration.zero),
    ], onDisk: _lake);
    agent.value = again(2);
    await tester.pumpAndSettle();
    expect(find.textContaining('24 Oct, '), findsOne);
    expect(find.text('Studio'), findsOne, reason: 'said as a sentence');
  });

  testWidgets('a file the library calls otherwise is shown by both names', (
    tester,
  ) async {
    final calls = _calls();
    calls.histories['f0']!['path'] = '/home/ada/Pictures/lake 1 (2).jpg';
    await open(tester, calls);
    expect(titled('lake 1.jpg'), findsOne);
    expect(
      find.textContaining('called lake 1 (2).jpg in your library'),
      findsOne,
    );
  });

  testWidgets('a file on another device is only copied here', (tester) async {
    final calls = _calls();
    calls.histories['f0']!.remove('on_disk');
    await open(tester, calls);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    expect(find.textContaining('only be restored on one'), findsOne);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.started, isEmpty);
    expect(find.text(_copy), findsOne);
  });

  testWidgets('an older Agent is asked for nothing it would do otherwise', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..histories = {
        'f0': history('f0', [
          version('v1', const Duration(days: 2), stores: null),
          version('v2', const Duration(days: 1), stores: null),
        ]),
      };
    await open(tester, calls);
    await press(tester, LogicalKeyboardKey.arrowLeft);
    expect(find.textContaining('older than this app'), findsOne);
    expect(find.text(_copy), findsNothing);
    await press(tester, LogicalKeyboardKey.enter);
    expect(calls.started, isEmpty);
  });

  for (final byKey in [false, true]) {
    testWidgets('in a narrow window it leads back to the files '
        '${byKey ? 'by Escape' : ''}', (tester) async {
      await open(tester, _calls(), size: const Size(800, 700));
      expect(find.byType(TimeLine), findsOne);
      expect(find.text('Pages'), findsNothing);
      if (byKey) {
        await press(tester, LogicalKeyboardKey.escape);
      } else {
        await tester.tap(find.text('All files'));
        await tester.pumpAndSettle();
      }
      expect(find.byType(TimeLine), findsNothing);
      expect(find.text('Pages'), findsOne);
    });
  }

  testWidgets('versions not answered for are asked again', (tester) async {
    final calls = _calls()..broken = const Disconnected('gone');
    await open(tester, calls);
    expect(find.text('FriDrive did not give the versions'), findsOne);
    calls.broken = null;
    // Either asks for all that was not answered.
    await tester.tap(find.text('Try again').first);
    await tester.pumpAndSettle();
    expect(titled('lake 1.jpg'), findsOne);
  });

  testWidgets('a file removed for good meanwhile says so', (tester) async {
    final calls = _calls();
    final agent = await open(tester, calls);
    calls.histories.clear();
    agent.value = again(3);
    await tester.pumpAndSettle();
    expect(find.text('This file is no longer in your library'), findsOne);
  });

  group('the Trash', () {
    FakeCalls thrown() => _calls()
      ..trash = [
        listed('t1', _lake, trashed: const Duration(days: 1)),
        listed(
          't2',
          '/home/ada/Pictures/sea.jpg',
          here: false,
          trashed: const Duration(days: 40),
        ),
      ]
      ..histories['t2'] = history(
        't2',
        [
          version('w', const Duration(days: 90), stores: ['studio']),
        ],
        path: '/home/ada/Pictures/sea.jpg',
        trashed: const Duration(days: 40),
      );

    Future<void> show(WidgetTester tester, FakeCalls calls) async {
      await tester.show(again(0), reduceMotion: true, calls: calls);
      await tester.tap(find.text('Files'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Trash'));
      await tester.pumpAndSettle();
    }

    testWidgets('lists what was deleted, and puts it back', (tester) async {
      final calls = thrown();
      await show(tester, calls);
      expect(find.text('Deleted yesterday · 3.0 kB'), findsOne);
      expect(find.text('Deleted 13 Nov · 3.0 kB'), findsOne);
      expect(find.text('Not here'), findsOne);
      expect(find.bySemanticsLabel('Put back sea.jpg'), findsNothing);
      await tester.tap(find.bySemanticsLabel('Put back lake 1.jpg'));
      await tester.pump();
      expect(calls.started.single.params['file'], _lake);
      expect(
        calls.started.single.params['at_ms'],
        greaterThan(past(Duration.zero)),
      );
      calls.trash.removeAt(0);
      // One put back as an older Version could not be thrown away again.
      calls.started.single.ends(restored(putBack: true, already: true));
      await tester.pumpAndSettle();
      expect(
        find.text('Restored lake 1.jpg from the Trash, in /home/ada/Pictures'),
        findsOne,
      );
      expect(find.text('Undo'), findsNothing);
      expect(find.text('lake 1.jpg'), findsNothing);
      // One that is elsewhere says how it comes back.
      await tester.tap(find.text('sea.jpg'));
      await tester.pumpAndSettle();
      expect(find.textContaining('can then be put back'), findsOne);
    });

    testWidgets('says when it is empty', (tester) async {
      await show(tester, FakeCalls());
      expect(find.text('The Trash is empty'), findsOne);
    });
  });

  testWidgets('hundreds of versions each have a place that can be hit', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    final calls = FakeCalls()
      ..histories = {
        'f0': history('f0', [
          for (var n = 300; n > 0; n--) version('v$n', Duration(minutes: n)),
        ], onDisk: _lake),
      };
    await open(tester, calls);
    expect(find.text('Today at 14:29'), findsOne, reason: 'the newest is seen');
    final line = tester.getRect(find.byType(TimeLine));
    // The dot before the newest, 22 to its left at least.
    final at = find
        .descendant(
          of: find.byType(TimeLine),
          matching: find.byType(CustomPaint),
        )
        .first;
    await tester.tapAt(Offset(line.right - 24 - 11 - 22, line.bottom - 24));
    await tester.pumpAndSettle();
    expect(find.text('Today at 14:28'), findsOne);
    await press(tester, LogicalKeyboardKey.home);
    expect(find.text('Today at 09:30'), findsOne);
    expect(
      tester.getSemantics(at),
      isSemantics(
        isSlider: true,
        label: 'Versions',
        value: 'Today 09:30, version 1 of 300',
        increasedValue: 'Today 09:31, version 2 of 300',
        hasIncreaseAction: true,
      ),
    );
    semantics.dispose();
  });

  test('sizes are said in round numbers', () {
    for (final (bytes, words) in [
      (1, '1 byte'),
      (999, '999 bytes'),
      (1000, '1.0 kB'),
      (9960, '10 kB'),
      (999600, '1.0 MB'),
      (12345678, '12 MB'),
      (5200000000, '5.2 GB'),
    ]) {
      expect(sized(bytes), words);
    }
  });
}
