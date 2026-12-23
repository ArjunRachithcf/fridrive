import 'dart:math';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/look/shapes.dart';
import 'package:fridrive/look/tokens.dart';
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
        );
        var texts = 0;
        for (final (section, state) in [
          for (final section in Section.values) (section, live()),
          (Section.week, const Down(NotRunning('/tmp/agent.sock'))),
          (Section.week, const Connecting()),
        ]) {
          agent.value = state;
          await tester.tap(find.text(section.label).first);
          await tester.pumpAndSettle();
          final pixels = await tester.pixels();

          void check(String what, Color color, Rect rect, double least) {
            // Just beside it and at its corners, where nothing is drawn.
            for (final point in [
              rect.centerLeft - const Offset(2, 0),
              rect.topLeft - const Offset(1, 0),
              rect.bottomRight + const Offset(1, -1),
            ]) {
              final found = contrast(color, pixels.at(point));
              expect(
                found,
                greaterThanOrEqualTo(least),
                reason: '$what on ${section.label} at $point',
              );
            }
          }

          for (final element in find.byType(RichText).evaluate()) {
            final span = (element.widget as RichText).text;
            final style = span.style!;
            final bold = (style.fontWeight?.value ?? 400) >= 700;
            final large = style.fontSize! >= (bold ? 18.66 : 24);
            check(
              '"${span.toPlainText()}"',
              style.color!,
              tester.getRect(find.byElementPredicate((e) => e == element)),
              large ? 3 : 4.5,
            );
            texts++;
          }
          final palette = Look.of(tester.element(find.byType(Mark))).palette;
          for (final icon in find.byType(ShapeIcon).evaluate()) {
            check(
              'an icon',
              palette.accent,
              tester.getRect(find.byElementPredicate((e) => e == icon)),
              3,
            );
          }
          final dot = tester.widget<StatusDot>(find.byType(StatusDot));
          check(
            'the dot',
            switch (dot.tone) {
              Tone.good => palette.green,
              Tone.waiting => palette.fg3,
              Tone.trouble => palette.red,
            },
            tester.getRect(find.byType(StatusDot)),
            3,
          );
        }
        expect(texts, greaterThan(100));
      });
    }
  }
}
