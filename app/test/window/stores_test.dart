import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/desktop/desktop.dart';
import 'package:fridrive/look/alp.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/panel.dart';

import 'harness.dart';

void main() {
  setUpAll(loadFonts);

  const page = 'https://account.proton.me/made-up?request=1';
  final field = find.byType(EditableText);
  final over = find.byType(PanelOver);

  Json disk([Json rest = const {}]) => {
    ...stores[2],
    'last_copy_ms': past(const Duration(minutes: 5)),
    ...rest,
  };
  Json proton([Json rest = const {}]) => {...stores[3], ...rest};
  Live places(List<Json> others, [Json rest = const {}, int read = 0]) => live(
    {
      'files': 9,
      'stores': [stores.first, ...others],
      ...rest,
    },
    names,
    read,
  );

  Future<ValueNotifier<AgentState>> open(
    WidgetTester tester,
    FakeCalls calls, {
    Live? state,
    Desktop? desktop,
  }) async {
    final agent = await tester.show(
      state ?? places([disk(), proton()]),
      reduceMotion: true,
      calls: calls,
      desktop: desktop,
      size: const Size(1280, 1200),
    );
    await tester.tap(find.text('Places').first);
    await tester.pumpAndSettle();
    return agent;
  }

  Future<void> tapOn(WidgetTester tester, String text) async {
    await tester.tap(find.text(text));
    await tester.pumpAndSettle();
  }

  Future<void> onTerrace(WidgetTester tester, String name) => tester.tapOn(
    find.descendant(of: find.byType(Alp), matching: find.text(name)),
  );

  bool can(WidgetTester tester, String button) =>
      tester
          .widget<WordButton>(find.widgetWithText(WordButton, button))
          .onPress !=
      null;

  testWidgets('each place says how it is, and what to do about it', (
    tester,
  ) async {
    await open(
      tester,
      FakeCalls(),
      state: places(
        [
          disk({
            'copies_to_put': 12,
            'space': {'free': 120000000000, 'total': 500000000000},
          }),
          proton({
            'failing': {
              'since_ms': past(const Duration(hours: 2)),
              'kind': 'signed_out',
              'why': 'x',
            },
          }),
          {
            'id': 'old',
            'kind': 'local_disk',
            'path': '/media/old',
            'failing': {
              'since_ms': past(const Duration(days: 70)),
              'kind': 'not_there',
              'why': 'x',
            },
          },
        ],
        {
          'alerts': [
            {
              'id': 'store_failing:proton',
              'kind': 'store_failing',
              'what': 'x',
              'why': 'x',
              'since_ms': past(const Duration(days: 2)),
              'store': 'proton',
            },
            {
              'id': 'store_retiring:old',
              'kind': 'store_retiring',
              'what': 'x',
              'why': 'x',
              'since_ms': past(const Duration(days: 70)),
              'store': 'old',
              'data': {
                'retire_ms': DateTime(2027, 1, 20).millisecondsSinceEpoch,
              },
            },
          ],
        },
      ),
    );
    await onTerrace(tester, 'disk');
    expect(
      find.text('Disk at /media/disk. Last copy 5 minutes ago.'),
      findsOne,
    );
    expect(find.text('120 GB free of 500 GB'), findsOne);
    expect(find.text('12 copies'), findsOne);
    await onTerrace(tester, 'Proton Drive');
    expect(
      find.textContaining('It is signed out; this began 2 hours ago.'),
      findsOne,
    );
    expect(find.text('Sign in…'), findsOne);
    expect(find.textContaining('Sign in here.'), findsOne);
    expect(find.textContaining('under Places'), findsNothing);
    await onTerrace(tester, 'old');
    expect(
      find.text(
        'FriDrive gives up on the disk at /media/old on 20 January 2027 at '
        'the earliest',
      ),
      findsOne,
    );
    expect(find.textContaining('Connect the disk.'), findsOne);
  });

  testWidgets('a place is removed at the cost shown, and by a typed yes', (
    tester,
  ) async {
    final calls = FakeCalls()
      ..failing.add(refused('changed_since'))
      ..cost_ = costing(copies: 7, versions: 3, files: 2, seen: 'c1');
    await open(tester, calls);
    await onTerrace(tester, 'disk');
    await tester.tap(
      find.bySemanticsLabel('Remove the disk at /media/disk for good'),
    );
    await tester.pumpAndSettle();
    expect(calls.costs, [(CostOf.store, 'disk')]);
    expect(find.text('Remove the disk at /media/disk for good?'), findsOne);
    expect(
      find.text(
        '3 saved versions of 2 files are lost: the only copy is on the disk '
        'at /media/disk.',
      ),
      findsOne,
    );
    const keep = 'Remove it only if it is gone for good.';
    expect(find.text('Connect it to keep them. $keep'), findsOne);
    await tester.pump(settling);
    await tester.enterText(field, 'yes');
    await tester.pump();
    calls.cost_ = costing(copies: 8, seen: 'c2');
    await tapOn(tester, 'Remove it');
    // It changed since, so it is asked anew.
    expect(find.textContaining('nothing was done'), findsOne);
    expect(find.textContaining(keep), findsNothing, reason: 'nothing is lost');
    expect(can(tester, 'Remove it'), isFalse);
    await tester.pump(settling);
    await tester.enterText(field, 'yes');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(calls.toDevices, [
      'remove disk at c1, 3 lost',
      'remove disk at c2, 0 lost',
    ]);
    expect(
      find.text('The disk at /media/disk is no longer a place for copies'),
      findsOne,
    );
  });

  testWidgets('a place of a removed device is kept by adding it elsewhere', (
    tester,
  ) async {
    final calls = FakeCalls()..cost_ = costing(copies: 1, versions: 1);
    final left = disk({'device': 'aaaaaaaa', 'device_removed': true});
    await open(tester, calls, state: places([left]));
    await tester.tap(find.bySemanticsLabel(RegExp('^Remove .*/media/disk')));
    await tester.pumpAndSettle();
    expect(
      find.text(
        'Add it on another device to keep them. Remove it only if it is gone '
        'for good.',
      ),
      findsOne,
    );
  });

  testWidgets('a place removed elsewhere meanwhile cannot be removed', (
    tester,
  ) async {
    final calls = FakeCalls()..cost_ = costing(versions: 1, seen: 'c1');
    final agent = await open(tester, calls);
    await onTerrace(tester, 'Proton Drive');
    await tester.tap(find.bySemanticsLabel('Remove Proton Drive for good'));
    await tester.pumpAndSettle();
    expect(
      find.text(
        'Leave it as it is to keep them. Remove it only if it is gone for '
        'good.',
      ),
      findsOne,
    );
    calls.cost_ = null;
    agent.value = places([disk()], const {}, 1);
    await tester.pumpAndSettle();
    expect(find.textContaining('is no place of your library'), findsOne);
    expect(field, findsNothing);
  });

  group('a disk', () {
    testWidgets('is added by a typed path, once', (tester) async {
      final calls = FakeCalls();
      await open(tester, calls);
      await tapOn(tester, 'Add a place for copies');
      await tapOn(tester, 'A disk');
      expect(can(tester, 'Add'), isFalse);
      await tester.enterText(field, '/media/far away');
      await tester.pump();
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(calls.toDevices, ['add /media/far away']);
      expect(over, findsNothing);
      expect(
        find.text('FriDrive now keeps copies in /media/far away'),
        findsOne,
      );
    });

    testWidgets('is picked in the dialog, or typed where there is none', (
      tester,
    ) async {
      final picks = <Future<String?> Function()>[
        () async => '/media/far',
        () async => null,
        () async => throw MissingPluginException(),
      ];
      final calls = FakeCalls();
      await open(
        tester,
        calls,
        desktop: fakeDesktop(pick: () => picks.removeAt(0)()),
      );
      await tapOn(tester, 'Add a place for copies');
      await tapOn(tester, 'A disk');
      String typed() => tester.widget<EditableText>(field).controller.text;
      await tapOn(tester, 'Choose a folder…');
      expect(typed(), '/media/far');
      expect(calls.toDevices, isEmpty);
      // Put away, the dialog changes nothing.
      await tapOn(tester, 'Choose a folder…');
      expect(typed(), '/media/far');
      await tapOn(tester, 'Choose a folder…');
      expect(find.textContaining('Type its path'), findsOne);
      await tapOn(tester, 'Add');
      expect(calls.toDevices, ['add /media/far']);
    });

    testWidgets('that holds copies already needs another word', (tester) async {
      final calls = FakeCalls()..failing.add(refused('same_disk'));
      await open(tester, calls);
      await tapOn(tester, 'Add a place for copies');
      await tapOn(tester, 'A disk');
      await tester.enterText(field, '/media/disk/two');
      await tester.pump();
      final at = tester.getCenter(find.text('Add'));
      await tester.tapAt(at);
      await tester.pumpAndSettle();
      expect(find.textContaining('both are lost'), findsOne);
      // The second of a double click, and Enter, say nothing to it.
      await tester.tap(find.text('Add it all the same'));
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump(settling);
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(calls.toDevices, ['add /media/disk/two']);
      // It was said of that folder alone.
      await tester.enterText(field, '/media/disk/three');
      await tester.pump();
      calls.failing.add(refused('not_absolute'));
      await tapOn(tester, 'Add');
      expect(calls.toDevices.last, 'add /media/disk/three');
      await tester.enterText(field, '/media/disk/two');
      await tester.pump();
      await tapOn(tester, 'Add it all the same');
      expect(calls.toDevices.last, 'add /media/disk/two all the same');
    });

    testWidgets('that cannot be used says why, and the path stays', (
      tester,
    ) async {
      final calls = FakeCalls();
      await open(tester, calls);
      await tapOn(tester, 'Add a place for copies');
      await tapOn(tester, 'A disk');
      await tester.enterText(field, 'far');
      for (final (reason, says) in [
        ('not_absolute', 'Give the whole path'),
        ('cannot_open', 'Check that the folder is there'),
        ('retired_store', 'delete the file “fridrive-store”'),
        ('takes_no_writes', 'not read-only'),
        ('something_new', 'FriDrive says: ENGLISH'),
      ]) {
        calls.failing.add(refused(reason));
        await tester.testTextInput.receiveAction(TextInputAction.done);
        await tester.pumpAndSettle();
        expect(find.textContaining(says), findsOne);
        expect(tester.widget<EditableText>(field).controller.text, 'far');
      }
    });
  });

  group('Proton Drive', () {
    /// As the Agent tells a page to sign in at.
    Future<FakeOperation> signingIn(
      WidgetTester tester,
      FakeCalls calls,
      String page,
    ) async {
      final signing = calls.started.last;
      expect(signing.method, 'proton_sign_in');
      signing.tells({'step': 'signing_in', 'url': page});
      await tester.pumpAndSettle();
      return signing;
    }

    testWidgets('is added, signing in on the page the Agent names', (
      tester,
    ) async {
      final calls = FakeCalls();
      await open(tester, calls);
      await tapOn(tester, 'Add a place for copies');
      await tester.tap(find.text('Proton Drive').last);
      await tester.pumpAndSettle();
      expect(
        tester.widget<EditableText>(field).controller.text,
        '/my-files/FriDrive',
      );
      await tapOn(tester, 'Add');
      final adding = calls.started.single;
      expect(adding.method, 'add_proton_store');
      expect(adding.params, {'folder': '/my-files/FriDrive'});
      adding.fails(refused('signed_out'));
      await tester.pumpAndSettle();
      expect(find.textContaining('never sees your password'), findsOne);
      expect(calls.started, hasLength(1));
      await tester.tap(find.text('Sign in'));
      await tester.tap(find.text('Sign in'));
      await tester.pumpAndSettle();
      expect(calls.started, hasLength(2));
      final signing = await signingIn(tester, calls, page);
      expect(ran, isEmpty, reason: 'only when asked');
      await tapOn(tester, 'Open account.proton.me');
      expect(ran.single.$1, 'xdg-open');
      expect(ran.single.$2, [page]);
      signing.ends(const {});
      await tester.pumpAndSettle();
      // Goes on by itself.
      expect(calls.started, hasLength(3));
      calls.started.last.ends(const {});
      await tester.pumpAndSettle();
      expect(over, findsNothing);
      expect(
        find.text(
          'FriDrive now keeps copies in /my-files/FriDrive in Proton Drive',
        ),
        findsOne,
      );
    });

    testWidgets('signed out is signed in to, and leaving ends it', (
      tester,
    ) async {
      final calls = FakeCalls();
      final agent = await open(
        tester,
        calls,
        state: places([
          proton({
            'failing': {
              'since_ms': past(Duration.zero),
              'kind': 'signed_out',
              'why': 'x',
            },
          }),
        ]),
      );
      await tapOn(tester, 'Sign in…');
      await tapOn(tester, 'Sign in');
      final first = await signingIn(tester, calls, page);
      await tapOn(tester, 'Cancel');
      expect(first.cancels, 1);

      await tapOn(tester, 'Sign in…');
      expect(find.textContaining('Open account'), findsNothing);
      await tapOn(tester, 'Sign in');
      final second = await signingIn(tester, calls, page);
      second.fails(refused('sign_in_failed'));
      await tester.pumpAndSettle();
      expect(find.textContaining('It did not work.'), findsOne);
      expect(find.text('Open account.proton.me'), findsNothing);
      await tapOn(tester, 'Sign in');
      calls.started.last.ends(const {});
      await tester.pumpAndSettle();
      expect(find.text('Signed in to Proton Drive'), findsOne);
      expect(calls.started, hasLength(3));

      await tapOn(tester, 'Sign in…');
      await tapOn(tester, 'Sign in');
      agent.value = const Down(NotRunning('/tmp/agent.sock'));
      await tester.pumpAndSettle();
      expect(calls.started.last.cancels, 1);
    });

    testWidgets('takes the keyboard from what is behind it', (tester) async {
      final calls = FakeCalls();
      await open(
        tester,
        calls,
        state: places([
          proton({
            'failing': {
              'since_ms': past(Duration.zero),
              'kind': 'signed_out',
              'why': 'x',
            },
          }),
        ]),
      );
      // Something behind it has the keyboard.
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      await tapOn(tester, 'Sign in…');
      // Cancel, then this.
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(calls.started.single.method, 'proton_sign_in');
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(over, findsNothing);
    });

    testWidgets('never opens a page that is not Proton’s', (tester) async {
      final calls = FakeCalls();
      await open(tester, calls);
      await tapOn(tester, 'Add a place for copies');
      await tester.tap(find.text('Proton Drive').last);
      await tester.pumpAndSettle();
      await tapOn(tester, 'Add');
      calls.started.last.fails(refused('signed_out'));
      await tester.pumpAndSettle();
      await tapOn(tester, 'Sign in');
      await signingIn(tester, calls, 'https://account.proton.me.example.com/');
      expect(find.textContaining('do not sign in there'), findsOne);
      expect(find.textContaining('Open '), findsNothing);
      expect(ran, isEmpty);
    });
  });
}
