import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/look/key_scroll.dart';
import 'package:fridrive/look/pressable.dart';
import 'package:fridrive/look/shapes.dart';
import 'package:fridrive/look/tokens.dart';
import 'package:fridrive/window/page.dart';
import 'package:fridrive/window/section.dart';
import 'package:fridrive/window/status_line.dart' show ToneMark;
import 'package:fridrive/window/time_line.dart';

import 'harness.dart';

const _down = Down(NotRunning('/tmp/agent.sock'));

/// A Library whose Files all have their Copies.
const _home = {
  'files': 9,
  'rule': {'min_copies': 1},
  'stores': [
    {'id': 'here', 'kind': 'vault'},
  ],
};

/// No word of what is shown is broken over two lines; text cut on purpose is
/// left out.
void wholeWords(WidgetTester tester, String where) {
  for (final paragraph in tester.renderObjectList<RenderParagraph>(
    find.byType(RichText),
  )) {
    if (paragraph.maxLines == 1) continue;
    expect(
      paragraph.size.width,
      greaterThanOrEqualTo(paragraph.getMinIntrinsicWidth(double.infinity)),
      reason: 'a word of "${paragraph.text.toPlainText()}" is broken on $where',
    );
  }
}

void main() {
  setUpAll(loadFonts);

  testWidgets(
    'the title bar is as dark as the window, on Linux',
    (tester) async {
      final told = <Object?>[];
      const codec = StandardMessageCodec();
      tester.binding.defaultBinaryMessenger.setMockMessageHandler(
        'org.fridrive.app/title-bar',
        (message) async {
          told.add(codec.decodeMessage(message));
          return null;
        },
      );
      await tester.show(live(_home), reduceMotion: true);
      tester.platformDispatcher.platformBrightnessTestValue = Brightness.light;
      await tester.pumpAndSettle();
      tester.platformDispatcher.textScaleFactorTestValue = 1.5;
      await tester.pumpAndSettle();
      expect(
        told,
        defaultTargetPlatform == TargetPlatform.linux ? [true, false] : isEmpty,
      );
    },
    variant: const TargetPlatformVariant({
      TargetPlatform.linux,
      TargetPlatform.macOS,
    }),
  );

  testWidgets('icons grow with the text, once', (tester) async {
    Future<List<double>> wide(double textScale) async {
      await tester.show(
        live(everything, names),
        reduceMotion: true,
        textScale: textScale,
        size: const Size(1280, 2400),
      );
      await tester.pumpAndSettle();
      return [
        for (final kind in [ShapeIcon, ToneMark])
          for (final icon in find.byType(kind).evaluate())
            MatrixUtils.transformRect(
              (icon.renderObject! as RenderBox).getTransformTo(null),
              Offset.zero & (icon.renderObject! as RenderBox).size,
            ).width,
      ]..sort();
    }

    final usual = await wide(1), large = await wide(2);
    expect(large, hasLength(usual.length));
    for (final (n, size) in usual.indexed) {
      expect(large[n], closeTo(2 * size, 0.1));
    }
  });

  /// The title of the page shown.
  Finder title(String text) => find.byWidgetPredicate(
    (w) => w is Text && w.data == text && w.style == Type.title,
  );

  for (final (name, brightness, reduceMotion) in [
    ('dark', Brightness.dark, false),
    ('light', Brightness.light, false),
    ('with reduced motion', Brightness.dark, true),
  ]) {
    testWidgets('every section can be picked, $name', (tester) async {
      await tester.show(
        live(),
        brightness: brightness,
        reduceMotion: reduceMotion,
      );
      final palette = Look.of(tester.element(find.byType(Mark))).palette;
      expect(palette.brightness, brightness);
      for (final section in Section.values.reversed) {
        await tester.tap(find.text(section.label).first);
        await tester.pumpAndSettle();
        // This week and Files show none, as in the design.
        expect(
          title(section.label),
          section == Section.files || section == Section.week
              ? findsNothing
              : findsOne,
        );
      }
    });

    testWidgets('the status line follows the Agent, $name', (tester) async {
      final agent = await tester.show(
        const Connecting(),
        brightness: brightness,
        reduceMotion: reduceMotion,
      );
      expect(find.text('Connecting'), findsOne);
      agent.value = _down;
      await tester.pump();
      expect(find.text('FriDrive is not running'), findsOne);
      expect(find.text('FriDrive is not running on this device'), findsOne);
      agent.value = live();
      await tester.pumpAndSettle();
      expect(find.text('No problems'), findsOne);
    });
  }

  testWidgets('it follows the system from dark to light', (tester) async {
    await tester.show(live());
    await tester.pumpAndSettle();
    final dark = await tester.pixels();
    tester.platformDispatcher.platformBrightnessTestValue = Brightness.light;
    await tester.pumpAndSettle();
    final light = await tester.pixels();
    const corner = Offset(2, 2);
    expect(dark.at(corner).computeLuminance(), lessThan(0.05));
    expect(light.at(corner).computeLuminance(), greaterThan(0.6));
  });

  testWidgets('with motion, the herd comes to rest', (tester) async {
    final agent = await tester.show(live(_home));
    await tester.pump(const Duration(milliseconds: 600));
    expect(tester.hasRunningAnimations, isTrue, reason: 'the first cow nods');
    await tester.pumpAndSettle();
    // Nothing goes on moving, not even where something is wrong.
    agent.value = _down;
    await tester.pumpAndSettle();
    expect(tester.hasRunningAnimations, isFalse);
  });

  testWidgets('with reduced motion nothing moves', (tester) async {
    await tester.show(live(_home), reduceMotion: true);
    await tester.pump();
    expect(tester.hasRunningAnimations, isFalse);
    final first = await tester.pixels();
    // The cow that leads is there from the first frame.
    // Beside the chalet, which the words are over.
    final chalet = tester.getRect(find.text('All home')).bottomCenter;
    expect(
      [
        for (var x = -80.0; x < -40; x++)
          first.at(chalet + Offset(x, 26)).computeLuminance(),
      ].reduce(max),
      greaterThan(0.8),
    );
    await tester.tap(find.text('Files'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 1));
    expect(tester.hasRunningAnimations, isFalse);
  });

  for (final reduceMotion in [false, true]) {
    testWidgets('Files moves ${reduceMotion ? 'not at all' : ''}', (
      tester,
    ) async {
      final calls = library();
      await tester.show(
        live({'stores': stores, 'files': 9}, names),
        reduceMotion: reduceMotion,
        calls: calls,
      );

      /// Whether something moves; it comes to rest unless it [goesOn].
      Future<void> moves(String what, {bool goesOn = false}) async {
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 40));
        expect(tester.hasRunningAnimations, !reduceMotion, reason: what);
        if (!goesOn) await tester.pumpAndSettle();
      }

      await tester.tap(find.text('Files'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(EditableText), 'lake');
      await moves('the file picked comes in');
      await tester.tap(find.bySemanticsLabel('Older version'));
      await moves('the knob and the sheets move on');
      await tester.tap(find.text('Restore this version'));
      await tester.pump(const Duration(seconds: 1));
      await moves('the sign turns', goesOn: true);
      calls.started.single.ends({
        'path': '/home/ada/Pictures/lake 1.jpg',
        'put_back': false,
        'already_newest': true,
      });
      await tester.pumpAndSettle();
      await tester.tap(find.text('Trash'));
      await moves('the thumb slides');
    });
  }

  testWidgets('high contrast has plain surfaces', (tester) async {
    await tester.show(live(), highContrast: true, reduceMotion: true);
    final pixels = await tester.pixels();
    // Where the light of the sky and the ground would show, and on surfaces
    // there.
    expect(pixels.at(const Offset(900, 700)), Palette.dark.window);
    expect(
      pixels.at(const Offset(1100, 180)),
      pixels.at(const Offset(100, 600)),
    );
  });

  testWidgets('the keyboard reaches everything, and shows where it is', (
    tester,
  ) async {
    await tester.show(live(), reduceMotion: true);
    Finder ring() => find.byWidgetPredicate(
      (w) => w is CustomPaint && w.foregroundPainter is FocusRing,
    );
    String focused() => tester
        .widget<Pressable>(
          find.ancestor(of: ring(), matching: find.byType(Pressable)),
        )
        .label;
    expect(ring(), findsNothing);

    final reached = <String>[];
    for (var i = 0; i < Section.values.length + 2; i++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      reached.add(focused());
    }
    expect(reached, [
      'This week',
      for (final section in Section.values.skip(1)) section.label,
      'State: No problems',
      'Find a file, or something to do',
    ]);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shift);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shift);
    await tester.pump();
    expect(focused(), 'State: No problems');

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.pump();
    expect(focused(), 'Rules');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pump();
    expect(title('Rules'), findsOne);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.sendKeyEvent(LogicalKeyboardKey.space);
    await tester.pump();
    expect(title('Places'), findsOne);
  });

  testWidgets('a screen reader is told what is shown', (tester) async {
    final semantics = tester.ensureSemantics();
    final agent = await tester.show(live(), reduceMotion: true);
    expect(
      tester.getSemantics(find.bySemanticsLabel('This week').first),
      isSemantics(isButton: true, isSelected: true, hasTapAction: true),
    );
    expect(
      tester.getSemantics(find.bySemanticsLabel('Rules')),
      isSemantics(isButton: true, isSelected: false, hasTapAction: true),
    );
    expect(
      tester.getSemantics(find.bySemanticsLabel('This week').last),
      isSemantics(isHeader: true),
    );
    expect(find.bySemanticsLabel('FriDrive sections'), findsOne);

    agent.value = _down;
    await tester.pump();
    final status = find.bySemanticsLabel('State: FriDrive is not running');
    expect(status, findsOne);
    expect(tester.takeAnnouncements().map((a) => a.message), [
      'FriDrive is not running',
    ]);

    tester.semantics.tap(find.semantics.byLabel('Rules'));
    await tester.pump();
    expect(
      tester.getSemantics(find.bySemanticsLabel('Rules')),
      isSemantics(isButton: true, isSelected: true, hasTapAction: true),
    );
    semantics.dispose();
  });

  for (final (size, textScale) in const [
    (Size(640, 480), 1.0),
    (Size(640, 480), 2.0),
    (Size(900, 600), 1.5),
    (Size(1280, 860), 2.0),
  ]) {
    testWidgets('at ${size.width} by ${size.height} and text times $textScale '
        'every word is whole and reached by keyboard', (tester) async {
      // Text that overflows fails the test.
      final agent = await tester.show(
        const Down(NotRunning('/tmp/agent.sock')),
        reduceMotion: true,
        textScale: textScale,
        size: size,
        calls: FakeCalls()..done = aWeek,
      );
      Future<void> look(Section section, AgentState state) async {
        agent.value = state;
        await tester.ensureVisible(find.text(section.label).first);
        await tester.tap(find.text(section.label).first);
        await tester.pumpAndSettle();
        wholeWords(tester, section.label);
      }

      for (final section in Section.values) {
        await look(section, agent.value);
      }
      await look(Section.week, live({'health': 'no_library'}));
      await look(Section.week, const Connecting());
      await look(Section.week, live(_home));
      await look(Section.week, live(manyPlaces, manyNames));
      await look(Section.week, live(everything));
      // Beside the navigation only where the lines stay long enough to read.
      expect(
        tester.getSize(find.byType(SectionPage)).width,
        greaterThanOrEqualTo(min(size.width - 32, 310 * textScale)),
      );
      // The arrows move the focus into the page, or scroll it.
      final page = find.byType(KeyScroll);
      final scroll = tester.state<ScrollableState>(
        find.descendant(of: page, matching: find.byType(Scrollable)).first,
      );
      final node = Focus.of(
        tester.element(
          find.descendant(of: page, matching: find.byType(CustomPaint)).first,
        ),
      );
      Future<void> tabTo(bool Function() there) async {
        for (var i = 0; !there(); i++) {
          expect(i, lessThan(24), reason: 'Tab never got there');
          await tester.sendKeyEvent(LogicalKeyboardKey.tab);
          await tester.pump();
        }
      }

      await tabTo(() => node.hasPrimaryFocus);
      Future<double> press(LogicalKeyboardKey key) async {
        await tester.sendKeyEvent(key);
        await tester.pump();
        return scroll.position.pixels;
      }

      final top = await press(LogicalKeyboardKey.home);
      expect(top, 0);
      final line = await press(LogicalKeyboardKey.arrowDown);
      expect(line, greaterThan(top));
      expect(await press(LogicalKeyboardKey.pageDown), greaterThan(line));
      final end = await press(LogicalKeyboardKey.end);
      expect(end, scroll.position.maxScrollExtent);
      expect(await press(LogicalKeyboardKey.pageUp), lessThan(end));

      // Then what is on the page, which alone has the ring.
      final more = Focus.of(tester.element(find.textContaining('Show more')));
      await tabTo(() => more.hasPrimaryFocus);
      expect(
        find.byWidgetPredicate(
          (w) => w is CustomPaint && w.foregroundPainter is FocusRing,
        ),
        findsOne,
      );
      // Each round of Tab goes the same way, and what it reaches is seen.
      Future<List<FocusNode>> round() async {
        final reached = <FocusNode>[];
        do {
          expect(reached.length, lessThan(60));
          await tester.sendKeyEvent(LogicalKeyboardKey.tab);
          await tester.pumpAndSettle();
          final at = FocusManager.instance.primaryFocus!;
          // By more than a scroll's rounding.
          final window = (Offset.zero & size).inflate(0.01);
          expect(window.expandToInclude(at.rect), window);
          reached.add(at);
        } while (reached.last != more);
        return reached;
      }

      final first = await round();
      expect(first, containsAll([node, more]));
      expect(await round(), first);
    });
  }

  for (final (size, textScale) in const [
    (Size(640, 480), 1.0),
    (Size(640, 480), 2.0),
    (Size(900, 600), 1.5),
    (Size(1000, 700), 1.0),
    (Size(1280, 860), 1.0),
    (Size(1280, 860), 2.0),
  ]) {
    testWidgets('at ${size.width} by ${size.height} and text times $textScale '
        'Places is whole', (tester) async {
      final agent = await tester.show(
        live(manyPlaces, manyNames),
        reduceMotion: true,
        textScale: textScale,
        size: size,
        calls: library(),
      );
      await tester.everyDeviceScreen(
        agent,
        (where) async => wholeWords(tester, where),
      );
    });

    testWidgets('at ${size.width} by ${size.height} and text times $textScale '
        'Rules is whole', (tester) async {
      final agent = await tester.show(
        live(),
        reduceMotion: true,
        textScale: textScale,
        size: size,
        calls: library(),
      );
      await tester.everyRuleScreen(
        agent,
        (where) async => wholeWords(tester, where),
      );
    });

    testWidgets('at ${size.width} by ${size.height} and text times $textScale '
        'Files and Questions are whole', (tester) async {
      await tester.show(
        live({'stores': stores, 'files': 9}, names),
        reduceMotion: true,
        textScale: textScale,
        size: size,
        calls: library(),
      );
      await tester.everyFileScreen((where) async => wholeWords(tester, where));
    });
  }

  testWidgets('Tab goes from the search to the results and what to do, each '
      'seen and once', (tester) async {
    await tester.show(
      live({'stores': stores, 'files': 9}, names),
      reduceMotion: true,
      calls: library(),
    );
    await tester.tap(find.text('Files'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(EditableText), 'lake');
    await tester.pumpAndSettle();
    final reached = <String>[];
    for (var i = 0; i < 12; i++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
      final ring = find.byWidgetPredicate(
        (w) => w is CustomPaint && w.foregroundPainter is FocusRing,
      );
      expect(ring, findsOne);
      final button = find.ancestor(of: ring, matching: find.byType(Pressable));
      reached.add(
        button.evaluate().isEmpty
            ? find
                      .ancestor(of: ring, matching: find.byType(TimeLine))
                      .evaluate()
                      .isEmpty
                  ? 'the results'
                  : 'the line of time'
            : tester.widget<Pressable>(button).label,
      );
    }
    expect(reached, [
      'Clear the search',
      'Do something',
      'Library',
      'Trash',
      'Pages',
      'List',
      'the results',
      'Open',
      'Show in folder',
      'Get a copy of the version of today 14:25',
      'the line of time',
      'Older version',
    ]);
  });

  testWidgets('a page that fits is no stop for the keyboard', (tester) async {
    await tester.show(live(_home), reduceMotion: true);
    // The sections, the state, the bar and the one place, then the first
    // section again.
    for (var i = 0; i < Section.values.length + 4; i++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    }
    await tester.pump();
    final ring = find.byWidgetPredicate(
      (w) => w is CustomPaint && w.foregroundPainter is FocusRing,
    );
    expect(
      tester
          .widget<Pressable>(
            find.ancestor(of: ring, matching: find.byType(Pressable)),
          )
          .label,
      'This week',
    );
  });

  testWidgets('on a Mac the Runner says to move and shine less', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    const channel = BasicMessageChannel<Object?>(
      'org.fridrive.app/display',
      StandardMessageCodec(),
    );
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockDecodedMessageHandler<Object?>(
      channel,
      (_) async => {'reduceMotion': false, 'plain': false},
    );
    addTearDown(
      () => messenger.setMockDecodedMessageHandler<Object?>(channel, null),
    );
    await tester.show(live(_home));
    await tester.pump(const Duration(milliseconds: 600));
    bool plain() => Look.of(tester.element(find.byType(Mark))).plain;
    expect(tester.hasRunningAnimations, isTrue);
    expect(plain(), isFalse);

    await messenger.handlePlatformMessage(
      channel.name,
      channel.codec.encodeMessage({'reduceMotion': true, 'plain': true}),
      (_) {},
    );
    await tester.pump();
    await tester.pump();
    expect(tester.hasRunningAnimations, isFalse);
    expect(plain(), isTrue);
    debugDefaultTargetPlatformOverride = null;
  });
}
