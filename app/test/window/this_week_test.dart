import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/look/alp.dart';
import 'package:fridrive/look/surface.dart';
import 'package:fridrive/look/tokens.dart';

import 'harness.dart';

void main() {
  setUpAll(loadFonts);

  const files = 'Files that wait for copies';
  const tall = Size(1280, 2400);
  const rule = {'min_copies': 2, 'media': 2, 'offsite': 1};
  final sync = <Json>[
    {'device': 'aaaaaaaa1', 'last_sync_ms': past(const Duration(minutes: 2))},
  ];

  /// [stores], the last of them with [waiting] Copies to get.
  List<Json> getting(int waiting, {bool putting = false, bool away = false}) =>
      [
        ...stores.take(3),
        {
          ...stores.last,
          'copies_to_put': waiting,
          'putting': putting,
          if (away)
            'failing': {
              'since_ms': past(const Duration(days: 3)),
              'kind': 'signed_out',
              'why': 'x',
            },
        },
      ];
  Live library4(Json rest, {int read = 0}) => live(
    {
      'files': 1204,
      'devices': 2,
      'rule': rule,
      'syncs': sync,
      'stores': stores,
      ...rest,
    },
    names,
    read,
  );

  Herd herd(WidgetTester tester) => tester.widget<Alp>(find.byType(Alp)).herd;
  Rect rect(WidgetTester tester, String text) =>
      tester.getRect(find.text(text));

  testWidgets('large words of the herd are over the chalet, not on it', (
    tester,
  ) async {
    Future<double> between(double textScale) async {
      await tester.show(library4({}), reduceMotion: true, textScale: textScale);
      final slab = find.ancestor(
        of: find.text('Proton Drive'),
        matching: find.byWidgetPredicate((w) => w.runtimeType == Slab),
      );
      return tester.getTopLeft(slab).dy - rect(tester, 'All home').bottom;
    }

    final usual = await between(1);
    expect(await between(2), closeTo(usual, 1));
  });

  testWidgets('all well: the herd is home, and nothing to do', (tester) async {
    final semantics = tester.ensureSemantics();
    await tester.show(library4({}), reduceMotion: true);
    expect(find.text('All your files have their copies'), findsOne);
    expect(herd(tester), const Herd.home(5, says: 'All home'));
    for (final figure in [
      '1,204\nfiles',
      '1,204\nwith every copy',
      '0\nwaiting',
    ]) {
      expect(find.bySemanticsLabel(figure), findsOne, reason: figure);
    }
    expect(find.text('Nothing to do'), findsOne);
    expect(find.text('FriDrive needs nothing from you.'), findsOne);
    expect(find.text(files), findsNothing);
    // From the foot: this Device, the other, the disk, and what is elsewhere.
    final order = ['laptop', 'studio', 'disk', 'Proton Drive'];
    for (final (n, name) in order.indexed.skip(1)) {
      expect(rect(tester, name).top, lessThan(rect(tester, order[n - 1]).top));
    }
    // The herd is on the highest.
    expect(
      rect(tester, 'All home').top,
      lessThan(rect(tester, order.last).top),
    );
    semantics.dispose();
  });

  testWidgets('something of everything has its place', (tester) async {
    await tester.show(live(everything), reduceMotion: true, size: tall);
    expect(herd(tester).says, '12 held up');
    for (final text in [
      '1,192',
      'without every copy',
      files,
      'lake 0.jpg',
      'Show more of 12',
      '2 questions for you',
    ]) {
      expect(find.text(text), findsOne, reason: text);
    }
    expect(find.textContaining('things to do'), findsOne);
    // Not while a place is away.
    expect(find.textContaining('within some minutes'), findsNothing);
  });

  testWidgets('thousands of problems are counted, and the first shown', (
    tester,
  ) async {
    await tester.show(
      library4({
        'health': 'incomplete',
        'why_incomplete': [
          for (var n = 0; n < 50; n++)
            {'kind': 'cannot_record', 'path': '/w/$n', 'what': 'x'},
        ],
        'problems_total': 6000,
      }),
      reduceMotion: true,
      size: const Size(1280, 9000),
    );
    expect(find.text('6,000 things to do'), findsOne);
    expect(find.textContaining('cannot be kept'), findsExactly(50));
    expect(
      find.text(
        'and 5,950 more. Type “fri status --problems” in a terminal to see '
        'them all.',
      ),
      findsOne,
    );
  });

  // The Agent lists what only keeps changing last (`place` in its `main.rs`).
  testWidgets('a missing folder is said however many files keep changing', (
    tester,
  ) async {
    const changing = 'keeps_changing';
    Future<void> show(List<Json> first) => tester.show(
      library4({
        'health': 'incomplete',
        'why_incomplete': [
          ...first,
          for (var n = first.length; n < 50; n++)
            {'kind': changing, 'path': '/a/$n', 'what': 'x'},
        ],
        'problems_total': 51,
      }),
      reduceMotion: true,
      size: const Size(1280, 9000),
    );
    await show([
      {'kind': 'folder_missing', 'path': '/z', 'what': 'x'},
    ]);
    expect(find.text('Nothing to do now'), findsNothing);
    expect(find.text('The folder /z is missing'), findsOne);
    expect(find.text('All files kept so far have their copies'), findsOne);
    expect(find.textContaining('Some changes are not kept now.'), findsOne);
    await show([]);
    expect(find.text('Nothing to do now'), findsOne);
    expect(find.text('All your files have their copies'), findsOne);
  });

  testWidgets('each thing to do leads to where it is done', (tester) async {
    final agent = await tester.show(
      library4({'questions': 2}),
      reduceMotion: true,
      size: tall,
      calls: library(),
    );
    expect(find.text('1 thing to do'), findsOne);
    await tester.tap(find.text('Answer'));
    await tester.pumpAndSettle();
    expect(find.text('They are two files'), findsOne);

    await tester.tap(find.text('This week').first);
    agent.value = library4({
      'alerts': [
        {
          'id': 'store_failing:proton',
          'kind': 'store_failing',
          'what': 'x',
          'why': 'x',
          'since_ms': past(const Duration(days: 3)),
          'store': 'proton',
        },
      ],
      'stores': getting(12, away: true),
    });
    await tester.pumpAndSettle();
    expect(find.text('1 thing to do'), findsOne);
    await tester.tap(find.text('Show under Places'));
    await tester.pumpAndSettle();
    // With that very place open.
    expect(find.text('Sign in…'), findsOne);
  });

  testWidgets('a place leads to Places, and says all there is to say', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    await tester.show(
      library4({
        'stores': [
          {
            ...stores.first,
            'space': {'free': 120000000000, 'total': 500000000000},
          },
          ...getting(12, away: true).skip(1),
        ],
      }),
      reduceMotion: true,
    );
    expect(find.text('120 GB free'), findsOne);
    expect(
      find.bySemanticsLabel(
        RegExp(r'^laptop\. .*120 GB free of 500 GB\..*under Places\.$'),
      ),
      findsOne,
    );
    expect(find.textContaining('since 20 Dec', findRichText: true), findsOne);
    await tester.tap(find.text('laptop'));
    await tester.pumpAndSettle();
    expect(find.text('This device, Linux, key dddddddd'), findsOne);
    semantics.dispose();
  });

  testWidgets('many places: some are shown, those that matter among them, and '
      'the way to all', (tester) async {
    await tester.show(live(manyPlaces, manyNames), reduceMotion: true);
    expect(tester.widget<Alp>(find.byType(Alp)).terraces, hasLength(5));
    expect(find.text('laptop'), findsOne);
    expect(find.textContaining('Signed out', findRichText: true), findsOne);
    await tester.tap(find.textContaining('more places, '));
    await tester.pumpAndSettle();
    expect(find.text('Let a device in'), findsOne);
  });

  testWidgets('nine places and more stand clear of each other', (tester) async {
    for (final (count, width) in [(9, 460.0), (14, 460.0), (9, 340.0)]) {
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: Look(
            palette: Palette.light,
            plain: false,
            overcast: false,
            child: Center(
              child: SizedBox(
                width: width,
                child: Alp(
                  herd: const Herd(5, says: '12 on their way', climbed: 0.4),
                  terraces: [
                    for (var n = 0; n < count; n++)
                      Terrace(SizedBox(key: ValueKey(n), height: 46)),
                  ],
                ),
              ),
            ),
          ),
        ),
      );
      expect(tester.takeException(), isNull);
      final slabs = [
        for (var n = 0; n < count; n++) tester.getRect(find.byKey(ValueKey(n))),
      ];
      for (final (n, slab) in slabs.indexed.skip(1)) {
        expect(slab.bottom, lessThan(slabs[n - 1].top - 20));
        expect(slab.width, lessThanOrEqualTo(slabs[n - 1].width));
      }
      // As wide as its words need.
      expect(slabs.last.width, greaterThan(width == 340 ? 250 : 280));
    }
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
    expect(find.text('without every copy'), findsOne);
    expect(find.text(files), findsNothing);
    expect(herd(tester), const Herd(3, says: '3 held up'));
  });

  testWidgets('more Files short than counted are not taken away from them', (
    tester,
  ) async {
    await tester.show(
      live({
        'files': 1,
        'files_short': 2,
        'short': [shortFile(1)],
        'rule': {'min_copies': 2},
      }),
      reduceMotion: true,
    );
    expect(herd(tester).climbed, 0);
    expect(find.text('with every copy'), findsNothing);
    expect(find.textContaining('within some minutes'), findsOne);
    expect(find.text(files), findsOne);
  });

  testWidgets('the herd is not said to wait for what no device reaches, and '
      'leads to it', (tester) async {
    Json out(Json rest) => {
      'versions': 6,
      'files': 6,
      'waiting': 0,
      'newest': 6,
      'gone': 6,
      'newest_gone': 6,
      ...rest,
    };
    final calls = library();
    calls.files_.first['unreached'] = 1;
    calls.files_.first['newest_unreached'] = true;
    final agent = await tester.show(
      library4({'unreached': out({})}),
      reduceMotion: true,
      size: tall,
      calls: calls,
    );
    expect(herd(tester), const Herd(5, says: '6 out of reach', wrong: true));
    expect(find.text('waiting'), findsNothing);
    expect(find.text('1,198'), findsOne);
    expect(find.text('1 thing to do'), findsOne);

    agent.value = library4({
      'files_short': 12,
      'stores': getting(12),
      'unreached': out({'waiting': 2}),
    });
    await tester.pumpAndSettle();
    expect(herd(tester).says, '12 on their way, 6 out of reach');
    expect(find.text('1,188'), findsOne);

    agent.value = library4({
      'unreached': out({'newest': 0, 'newest_gone': 0}),
    });
    await tester.pumpAndSettle();
    expect(herd(tester), const Herd.home(5, says: 'Newest versions home'));
    expect(find.text('in part out of reach'), findsOne);
    expect(find.text('Nothing to do'), findsOne);

    // With its Alert it is still one thing to do.
    agent.value = library4({
      'unreached': out({}),
      'alerts': [
        {
          'id': 'no_copy',
          'kind': 'no_copy',
          'what': 'x',
          'why': 'x',
          'since_ms': 1,
          'data': {'files': 6, 'left_behind': 0},
        },
      ],
    });
    await tester.pumpAndSettle();
    expect(find.text('1 thing to do'), findsOne);
    expect(find.text('6 files are out of reach'), findsOne);
    await tester.tap(find.text('Show under Files'));
    await tester.pumpAndSettle();
    expect(find.text('Out of reach 6'), findsOne);
    expect(calls.asked.last.unreached, isTrue);
    expect(find.text('Out of reach'), findsOne);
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
    expect(herd(tester), const Herd(5));
    expect(find.text('with every copy'), findsNothing);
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
      expect(find.byType(Alp), findsNothing);
      expect(find.text(files), findsNothing);
      expect(find.text('Nothing to do'), findsNothing);
    }
    // Catching up: the page is there, but no File is said to be home.
    agent.value = live({'files': 5, 'rule_catching_up': true});
    await tester.pump();
    expect(herd(tester), const Herd(5));
    expect(find.text('with every copy'), findsNothing);
  });

  testWidgets('what to type is copied', (tester) async {
    final copied = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') {
          copied.add((call.arguments as Map)['text'] as String);
        }
        return null;
      },
    );
    final agent = await tester.show(
      const Down(NotRunning('/tmp/agent.sock')),
      reduceMotion: true,
    );
    await tester.tap(find.text('Copy').first);
    await tester.pump();
    expect(copied, ['fri service install']);
    expect(find.text('Copied'), findsOne);
    expect(
      tester.takeAnnouncements().map((a) => a.message),
      contains('Copied'),
    );

    copied.clear();
    agent.value = live({'health': 'no_library'});
    await tester.pumpAndSettle();
    for (var n = 0; n < 3; n++) {
      await tester.tap(find.text('Copy').first);
      await tester.pump();
    }
    expect(copied, ['fri init', 'fri join', 'fri recover']);
    agent.value = live({'files': 0});
    await tester.pumpAndSettle();
    expect(find.text('No files yet'), findsOne);
    expect(find.text('fri add ~/Documents'), findsOne);
    expect(find.text('Nothing done yet'), findsOne);
  });

  testWidgets('the days on which something was kept, and again when the '
      'Catalog changed', (tester) async {
    final calls = FakeCalls()..done = aWeek;
    final agent = await tester.show(
      library4({}),
      reduceMotion: true,
      size: tall,
      calls: calls,
    );
    await tester.pumpAndSettle();
    expect(calls.daysAsked.single, [
      for (var day = 17; day <= 23; day++)
        DateTime(2026, 12, day).millisecondsSinceEpoch,
    ]);
    expect(find.text('73 versions kept this week'), findsOne);
    expect(find.text('Of 54 files. 41 files added, 3 deleted.'), findsOne);
    final rows = [
      ('Today', '3 new versions of thesis.odt kept, from studio.'),
      (
        'Tue 22',
        '41 files added and 5 changed, from laptop. In /home/ada/Pictures.',
      ),
      (
        'Sun 20',
        '12 new versions of 7 files kept. In /home/ada. 2 files deleted.',
      ),
      ('Fri 18', 'old plan.odt deleted.'),
    ];
    for (final (n, (day, what)) in rows.indexed) {
      expect(rect(tester, day).top, closeTo(rect(tester, what).top, 6));
      if (n > 0) {
        final before = rect(tester, rows[n - 1].$1);
        expect(rect(tester, day).top, greaterThan(before.top));
      }
    }

    // An event that changed only what it said asks for nothing.
    agent.value = library4({'files_short': 1});
    await tester.pumpAndSettle();
    expect(calls.daysAsked, hasLength(1));
    calls.done = {};
    agent.value = library4({}, read: 1);
    await tester.pumpAndSettle();
    expect(calls.daysAsked, hasLength(2));
    expect(find.text('Nothing new this week'), findsOne);

    // What was read last stays when the Agent does not say, and it is asked
    // again by itself.
    calls.broken = const Disconnected('gone');
    agent.value = library4({}, read: 2);
    await tester.pumpAndSettle();
    expect(find.text('Nothing new this week'), findsOne);
    expect(find.textContaining('may be missing'), findsOne);
    calls
      ..broken = null
      ..done = aWeek;
    await tester.pump(const Duration(seconds: 30));
    await tester.pumpAndSettle();
    expect(find.text('73 versions kept this week'), findsOne);
    expect(find.textContaining('may be missing'), findsNothing);
  });

  testWidgets('a new day is asked about though nothing changed', (
    tester,
  ) async {
    var clock = DateTime(2026, 12, 23, 23, 59);
    final calls = FakeCalls()..done = {0: aWeek[0]!};
    await tester.show(
      library4({}),
      reduceMotion: true,
      size: tall,
      calls: calls,
      clock: () => clock,
    );
    await tester.pumpAndSettle();
    expect(find.text('Today'), findsOne);
    clock = DateTime(2026, 12, 24, 0, 5);
    calls.done = {1: aWeek[0]!};
    await tester.pump(const Duration(minutes: 1));
    await tester.pumpAndSettle();
    expect(
      calls.daysAsked.last.last,
      DateTime(2026, 12, 24).millisecondsSinceEpoch,
    );
    expect(find.text('Today'), findsNothing);
    expect(find.text('Wed 23'), findsOne);
  });

  testWidgets('Files added with no version kept yet are said so', (
    tester,
  ) async {
    await tester.show(
      library4({}),
      reduceMotion: true,
      calls: FakeCalls()
        ..done = {
          0: {'added': 3},
        },
    );
    await tester.pumpAndSettle();
    expect(find.text('3 files added this week'), findsOne);
    expect(find.text('3 files added.'), findsOne);
  });

  testWidgets('Files short are on their way only if every place that is to '
      'get Copies can', (tester) async {
    final agent = await tester.show(library4({}), reduceMotion: true);
    final shut = getting(9, away: true).last;
    for (final (rest, says, figure) in [
      ({'stores': getting(12)}, '12 on their way', 'waiting'),
      // Just saved: nothing is planned yet.
      (<String, Object>{}, '12 waiting', 'waiting'),
      (
        {
          'stores': [
            ...stores.take(2),
            {...stores[2], 'copies_to_put': 3},
            shut,
          ],
        },
        '12 waiting',
        'waiting',
      ),
      ({'stores': getting(12, away: true)}, '12 held up', 'without every copy'),
      (
        {
          'stores': getting(12),
          'unmeetable': {'ways': <Object>[]},
        },
        '12 held up',
        'without every copy',
      ),
    ]) {
      agent.value = library4({'files_short': 12, ...rest});
      await tester.pumpAndSettle();
      expect(herd(tester).says, says);
      expect(find.text(figure), findsOne, reason: says);
    }
  });

  testWidgets('it says so when what was kept is not known', (tester) async {
    await tester.show(
      library4({}),
      reduceMotion: true,
      calls: FakeCalls()..broken = const Disconnected('gone'),
    );
    await tester.pumpAndSettle();
    expect(find.text('This week is not known'), findsOne);
  });

  group('the herd', () {
    /// How long something moves, in steps of a tenth of a second.
    Future<int> rests(WidgetTester tester) async {
      var steps = 0;
      while (tester.hasRunningAnimations) {
        await tester.pump(const Duration(milliseconds: 100));
        if (++steps > 300) fail('it never comes to rest');
      }
      return steps;
    }

    testWidgets('comes home as the Files get their Copies, hops, and rests', (
      tester,
    ) async {
      final agent = await tester.show(
        library4({'files_short': 12, 'stores': getting(12)}),
      );
      await rests(tester);
      expect(herd(tester), const Herd(5, says: '12 on their way'));
      final foot = rect(tester, '12 on their way');
      expect(foot.top, greaterThan(rect(tester, 'studio').top));

      agent.value = library4({'files_short': 3, 'stores': getting(3)});
      await tester.pump();
      await rests(tester);
      expect(herd(tester).climbed, 0.75);
      final way = rect(tester, '3 on their way');
      expect(way.top, lessThan(foot.top));
      expect(way.top, greaterThan(rect(tester, 'Proton Drive').top));

      agent.value = library4({});
      await tester.pump();
      expect(await rests(tester), greaterThan(20), reason: 'it walks');
      expect(
        rect(tester, 'All home').top,
        lessThan(rect(tester, 'Proton Drive').top),
      );
      // Said again, the same moves nothing.
      agent.value = library4({}, read: 1);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      expect(tester.hasRunningAnimations, isFalse);
    });

    testWidgets('that is home nods once as one looks in', (tester) async {
      await tester.show(library4({}));
      await tester.pump(const Duration(milliseconds: 400));
      final before = await tester.pixels();
      await tester.pump(const Duration(milliseconds: 370));
      final during = await tester.pixels();
      expect(await rests(tester), lessThan(10));
      final after = await tester.pixels();
      // Around the head of the first cow, beside the chalet.
      final chalet = rect(tester, 'All home');
      bool same(Pixels a, Pixels b) => [
        for (var x = -20.0; x < 90; x += 2)
          for (var y = 14.0; y < 50; y += 2) chalet.bottomCenter + Offset(x, y),
      ].every((at) => a.at(at) == b.at(at));
      expect(same(before, during), isFalse);
      expect(same(before, after), isTrue);
    });

    // The terraces are as good as equally wide in the smallest window; how
    // high it is only says how much of them is seen.
    for (final (size, places) in const [
      (Size(1280, 860), 4),
      (Size(640, 1400), 4),
      (Size(640, 1400), 5),
      (Size(640, 1400), 8),
    ]) {
      testWidgets('is never before a terrace, with $places in a window '
          '${size.width} wide', (tester) async {
        List<Json> with_(int waiting) => [
          ...getting(waiting).take(3),
          for (var n = 4; n < places; n++)
            {...stores[2], 'id': 'disk $n', 'path': '/media/disk $n'},
          getting(waiting).last,
        ];
        final agent = await tester.show(
          library4({'files_short': 12, 'stores': with_(12)}),
          size: size,
        );
        // This week shows five at most.
        if (places > 5) await tester.tapOn(find.text('Places').first);
        await rests(tester);
        agent.value = library4({'stores': with_(0)});
        await tester.pump();
        final slabs = [
          for (final slab
              in find
                  .descendant(of: find.byType(Alp), matching: find.byType(Slab))
                  .evaluate())
            tester.getRect(find.byWidget(slab.widget)),
        ];
        expect(slabs, hasLength(places));
        if (size.width == 640) {
          expect(slabs[0].right - slabs[1].right, lessThan(3));
        }
        // All over each, inside its rounded corners.
        final faces = [
          for (final slab in slabs)
            for (var x = slab.left + 4; x < slab.right - 3; x += 4)
              for (var y = slab.top + 14; y < slab.bottom - 14; y += 3)
                Offset(x, y),
        ];
        await tester.pump(const Duration(milliseconds: 500));
        final before = await tester.pixels();
        while (tester.hasRunningAnimations) {
          await tester.pump(const Duration(milliseconds: 50));
          final during = await tester.pixels();
          for (final at in faces) {
            // Cows are light here; a shadow only makes darker.
            final light = during.at(at).computeLuminance();
            if (light - before.at(at).computeLuminance() > 0.05) {
              fail('a cow is at $at');
            }
          }
        }
      });
    }

    testWidgets('does not get past a place that is shut', (tester) async {
      final shut = [
        stores[0],
        stores[1],
        {
          ...getting(12, away: true).last,
          'id': 'far',
          'kind': 'local_disk',
          'path': '/media/far',
        },
        {...stores.last, 'copies_to_put': 2},
      ];
      final agent = await tester.show(
        library4({'files_short': 12, 'stores': shut}),
        reduceMotion: true,
      );
      agent.value = library4({'files_short': 1, 'stores': shut});
      await tester.pumpAndSettle();
      expect(
        rect(tester, '1 waiting').top,
        greaterThan(rect(tester, 'far').top),
      );
    });

    testWidgets('is held up where nothing gets Copies', (tester) async {
      await tester.show(
        library4({'files_short': 12, 'stores': getting(12, away: true)}),
      );
      await rests(tester);
      expect(herd(tester).says, '12 held up');
    });

    testWidgets('does not move for those who ask for less', (tester) async {
      final agent = await tester.show(
        library4({'files_short': 12, 'stores': getting(12, putting: true)}),
        reduceMotion: true,
      );
      await tester.pump();
      expect(tester.hasRunningAnimations, isFalse);
      agent.value = library4({});
      await tester.pump();
      await tester.pump();
      expect(tester.hasRunningAnimations, isFalse);
      expect(
        rect(tester, 'All home').top,
        lessThan(rect(tester, 'Proton Drive').top),
      );
    });
  });

  testWidgets('a cable moves only while a Copy is on its way through it', (
    tester,
  ) async {
    final agent = await tester.show(
      library4({'files_short': 12, 'stores': getting(12, putting: true)}),
    );
    await tester.pump(const Duration(seconds: 20));
    expect(tester.hasRunningAnimations, isTrue);
    agent.value = library4({'files_short': 12, 'stores': getting(12)});
    await tester.pumpAndSettle();
    expect(tester.hasRunningAnimations, isFalse);

    // The lowest has no cable.
    agent.value = library4({
      'files_short': 3,
      'stores': [
        {...stores.first, 'copies_to_put': 3, 'putting': true},
        ...stores.skip(1),
      ],
    });
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(tester.hasRunningAnimations, isFalse);
  });

  testWidgets('nothing is drawn for what is out of sight', (tester) async {
    await tester.show(
      library4({'files_short': 12, 'stores': getting(12, putting: true)}),
      calls: library(),
    );
    await tester.tap(find.text('Files'));
    await tester.pumpAndSettle();
    expect(tester.hasRunningAnimations, isFalse);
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
