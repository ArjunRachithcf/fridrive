import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/look/pressable.dart';
import 'package:fridrive/look/shapes.dart';
import 'package:fridrive/look/tokens.dart';
import 'package:fridrive/window/section.dart';

import 'harness.dart';

const _down = Down(NotRunning('/tmp/agent.sock'));

void main() {
  setUpAll(loadFonts);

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
      expect(title('This week'), findsOne);
      for (final section in Section.values.reversed) {
        await tester.tap(find.text(section.label).first);
        await tester.pumpAndSettle();
        expect(title(section.label), findsOne);
        expect(
          find.text('${section.label} is not in this app yet'),
          section == Section.week ? findsNothing : findsOne,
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
      expect(find.text('Agent not running'), findsOne);
      expect(find.text('The Agent is not running'), findsOne);
      agent.value = live();
      await tester.pumpAndSettle();
      // In the navigation and on This week.
      expect(find.text('No problems'), findsExactly(2));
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

  testWidgets('with motion, trouble pulses and the cows walk in', (
    tester,
  ) async {
    final agent = await tester.show(live());
    await tester.pump(const Duration(milliseconds: 100));
    expect(tester.hasRunningAnimations, isTrue, reason: 'the cows walk');
    await tester.pumpAndSettle();
    agent.value = _down;
    await tester.pump();
    await tester.pump(const Duration(seconds: 5));
    expect(tester.hasRunningAnimations, isTrue, reason: 'the dot pulses');
    agent.value = live();
    await tester.pumpAndSettle();
  });

  testWidgets('with reduced motion nothing moves', (tester) async {
    await tester.show(_down, reduceMotion: true);
    expect(tester.hasRunningAnimations, isFalse);
    final first = await tester.pixels();
    // The cow that leads is there from the first frame.
    final herd = tester.getRect(find.byType(Herd));
    final spot = herd.topLeft + const Offset(606, 134) * (herd.width / 960);
    expect(first.at(spot), Palette.dark.lead);
    await tester.tap(find.text('Search'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 1));
    expect(tester.hasRunningAnimations, isFalse);
  });

  testWidgets('high contrast has plain surfaces', (tester) async {
    await tester.show(live(), highContrast: true, reduceMotion: true);
    expect(find.byType(RawImage), findsNothing);
    final pixels = await tester.pixels();
    // Where the backdrop's sun and hill would show, and on the glass there.
    expect(pixels.at(const Offset(900, 700)), Palette.dark.window);
    expect(
      pixels.at(const Offset(1100, 85)),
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
    for (var i = 0; i < Section.values.length + 1; i++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      reached.add(focused());
    }
    expect(reached, [
      'This week',
      for (final section in Section.values.skip(1))
        '${section.label}, not built yet',
      'Agent: No problems',
    ]);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.pump();
    expect(focused(), 'Rules, not built yet');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pump();
    expect(title('Rules'), findsOne);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.sendKeyEvent(LogicalKeyboardKey.space);
    await tester.pump();
    expect(title('Devices'), findsOne);
  });

  testWidgets('a screen reader is told what is shown', (tester) async {
    final semantics = tester.ensureSemantics();
    final agent = await tester.show(live(), reduceMotion: true);
    expect(
      tester.getSemantics(find.bySemanticsLabel('This week').first),
      isSemantics(isButton: true, isSelected: true, hasTapAction: true),
    );
    expect(
      tester.getSemantics(find.bySemanticsLabel('Search, not built yet')),
      isSemantics(isButton: true, isSelected: false, hasTapAction: true),
    );
    expect(
      tester.getSemantics(title('This week')),
      isSemantics(isHeader: true),
    );
    expect(find.bySemanticsLabel('FriDrive sections'), findsOne);

    agent.value = _down;
    await tester.pump();
    final status = find.bySemanticsLabel('Agent: The Agent is not running');
    expect(tester.getSemantics(status), isSemantics(isLiveRegion: true));

    tester.semantics.tap(find.semantics.byLabel('Search, not built yet'));
    await tester.pump();
    expect(title('Search'), findsOne);
    semantics.dispose();
  });

  testWidgets('a small window and large text leave everything readable', (
    tester,
  ) async {
    // Text that overflows fails the test.
    await tester.show(
      _down,
      reduceMotion: true,
      textScale: 2,
      size: const Size(640, 480),
    );
    for (final section in Section.values) {
      final row = find.text(section.label).first;
      await tester.ensureVisible(row);
      await tester.tap(row);
      await tester.pump();
      expect(title(section.label), findsOne);
    }
    await tester.ensureVisible(find.text('Agent not running'));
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
    await tester.show(_down);
    await tester.pump(const Duration(seconds: 2));
    expect(tester.hasRunningAnimations, isTrue);
    expect(find.byType(RawImage), findsOne);

    await messenger.handlePlatformMessage(
      channel.name,
      channel.codec.encodeMessage({'reduceMotion': true, 'plain': true}),
      (_) {},
    );
    await tester.pump();
    await tester.pump();
    expect(tester.hasRunningAnimations, isFalse);
    expect(find.byType(RawImage), findsNothing);
    debugDefaultTargetPlatformOverride = null;
  });
}
