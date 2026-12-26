import 'dart:math';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/look/shapes.dart';
import 'package:fridrive/look/tokens.dart';
import 'package:fridrive/window/deck.dart';
import 'package:fridrive/window/file_parts.dart';
import 'package:fridrive/window/panel.dart';
import 'package:fridrive/window/section.dart';
import 'package:fridrive/window/status_line.dart';

import 'harness.dart';

/// WCAG 2.2's contrast between [text], which may be translucent, and what it
/// is on.
double contrast(Color text, Color on) {
  final a = Color.alphaBlend(text, on).computeLuminance();
  final b = on.computeLuminance();
  return (max(a, b) + 0.05) / (min(a, b) + 0.05);
}

/// Each piece of [span], with the style it is drawn in.
Iterable<(String, TextStyle)> _styled(InlineSpan span, TextStyle around) sync* {
  final style = around.merge(span.style);
  if (span is! TextSpan) return;
  if (span.text case final text? when text.isNotEmpty) yield (text, style);
  for (final child in span.children ?? const <InlineSpan>[]) {
    yield* _styled(child, style);
  }
}

/// Every text, icon and dot against the pixels it is drawn on: AA asks 4.5
/// of text, and 3 of large text and of what is no text.
void main() {
  setUpAll(loadFonts);

  for (final brightness in Brightness.values) {
    for (final highContrast in [false, true]) {
      testWidgets('AA in ${brightness.name}${highContrast ? ', plain' : ''}', (
        tester,
      ) async {
        final agent = await tester.show(
          live(),
          brightness: brightness,
          highContrast: highContrast,
          reduceMotion: true,
          calls: library()..done = aWeek,
          // High enough that nothing is scrolled out of sight.
          size: const Size(1280, 2600),
        );
        var texts = 0;
        Future<void> look(String where) async {
          final pixels = await tester.pixels();

          void check(String what, Color color, Element element, double least) {
            final rect = tester.getRect(
              find.byElementPredicate((e) => e == element),
            );
            // Just beside it and at its corners, where nothing is drawn.
            for (final point in [
              rect.centerLeft - const Offset(2, 0),
              rect.topLeft - const Offset(1, 0),
              // A tick may lie over that corner of an icon.
              if (element.widget is! ShapeIcon)
                rect.bottomRight + const Offset(1, -1),
            ]) {
              expect(
                contrast(color, pixels.at(point)),
                greaterThanOrEqualTo(least),
                reason: '$what on $where at $point',
              );
            }
          }

          // What a panel is asked over is dimmed, and not to be used.
          final over = find.byType(PanelOver);
          Iterable<Element> all<T extends Widget>() => over.evaluate().isEmpty
              ? find.byType(T).evaluate()
              : find.descendant(of: over, matching: find.byType(T)).evaluate();
          // The sheets behind the first are to be seen fading, not read.
          final fading = {
            for (final sheet
                in find
                    .descendant(
                      of: find.byType(Deck),
                      matching: find.byType(Opacity),
                    )
                    .evaluate())
              if ((sheet.widget as Opacity).opacity < 1)
                ...find
                    .descendant(
                      of: find.byElementPredicate((e) => e == sheet),
                      matching: find.byType(RichText),
                    )
                    .evaluate(),
          };
          // Nor is a sheet that lies under another.
          final sheets = all<Sheet>().toList();
          Rect at(Element sheet) =>
              tester.getRect(find.byElementPredicate((e) => e == sheet));
          for (final (n, sheet) in sheets.indexed) {
            if (sheets.skip(n + 1).any((s) => at(s).overlaps(at(sheet)))) {
              fading.addAll(
                find
                    .descendant(
                      of: find.byElementPredicate((e) => e == sheet),
                      matching: find.byType(RichText),
                    )
                    .evaluate(),
              );
            }
          }
          for (final element in all<RichText>()) {
            if (fading.contains(element)) continue;
            final whole = (element.widget as RichText).text;
            // A widget it fades with fades it too.
            var faded = 1.0;
            element.visitAncestorElements((around) {
              if (around.widget case Opacity(:final opacity)) faded *= opacity;
              return true;
            });
            for (final (text, style) in _styled(whole, const TextStyle())) {
              final bold = (style.fontWeight?.value ?? 400) >= 700;
              final large = style.fontSize! >= (bold ? 18.66 : 24);
              final color = style.color!;
              check(
                '"$text"',
                color.withValues(alpha: color.a * faded),
                element,
                large ? 3 : 4.5,
              );
              texts++;
            }
          }
          for (final icon in all<ShapeIcon>()) {
            final color =
                (icon.widget as ShapeIcon).color ??
                Look.of(icon).palette.accent;
            check('an icon', color, icon, 3);
          }
          for (final dot in all<ToneMark>()) {
            final tone = (dot.widget as ToneMark).tone;
            check(
              'the ${tone.name} dot',
              Look.of(dot).palette.of(tone),
              dot,
              3,
            );
          }
        }

        for (final (section, state) in [
          for (final section in Section.values) (section, live()),
          (Section.week, live(everything)),
          (Section.week, const Down(NotRunning('/tmp/agent.sock'))),
          (Section.week, const Connecting()),
          (Section.week, live({'health': 'no_library'})),
          (Section.week, live(manyPlaces, manyNames)),
          (Section.week, live({'files': 9, 'questions': 1})),
        ]) {
          agent.value = state;
          await tester.tap(find.text(section.label).first);
          await tester.pumpAndSettle();
          await look(section.label);
        }
        agent.value = live({'stores': stores, 'files': 9}, names);
        await tester.everyFileScreen(look);
        await tester.everyDeviceScreen(agent, look);
        await tester.everyRuleScreen(agent, look);
        expect(texts, greaterThan(400));
      });
    }
  }
}
