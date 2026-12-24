/// The control centre design as values: colours, type, sizes and motion.
library;

import 'dart:ui' show lerpDouble;

import 'package:flutter/widgets.dart';

/// The colours of one theme. Each surface is translucent and lies on
/// [window] with the backdrop's colours showing through.
class Palette {
  const Palette._({
    required this.brightness,
    required this.fg,
    required this.fg2,
    required this.fg3,
    required this.line,
    required this.line2,
    required this.window,
    required this.glass,
    required this.card,
    required this.cardHi,
    required this.hi,
    required this.accent,
    required this.accentBg,
    required this.accentSoft,
    required this.lead,
    required this.ink,
    required this.green,
    required this.greenSoft,
    required this.red,
    required this.redBg,
    required this.redSoft,
    required this.amber,
    required this.amberSoft,
    required this.track,
    required this.node,
    required this.shadow,
    required this.art1,
    required this.art2,
    required this.artOpacity,
  });

  final Brightness brightness;

  /// Text: the main, the second and the quietest.
  final Color fg, fg2, fg3;

  /// The edges of surfaces, and stronger ones.
  final Color line, line2;

  /// Behind everything.
  final Color window;

  /// Surfaces: the navigation and the main cards, the cards on the page, and
  /// what stands out on those.
  final Color glass, card, cardHi;

  /// The light along a surface's top edge.
  final Color hi;

  /// Links, icons and focus; white text goes on [accentBg].
  final Color accent, accentBg, accentSoft;

  /// The cow that leads, and the legs of the others.
  final Color lead, ink;

  /// Well, in trouble, and waiting. White text goes on [redBg].
  final Color green, greenSoft, red, redBg, redSoft, amber, amberSoft;

  /// The empty part of a bar.
  final Color track;

  /// A circle in the picture of the devices, on the lines that meet there.
  final Color node;

  final Color shadow;

  /// The backdrop's shapes, and how much of them shows.
  final Color art1, art2;
  final double artOpacity;

  static const dark = Palette._(
    brightness: Brightness.dark,
    fg: Color(0xFFF5F5F7),
    fg2: Color.fromRGBO(235, 235, 245, 0.72),
    fg3: Color.fromRGBO(235, 235, 245, 0.6),
    line: Color.fromRGBO(255, 255, 255, 0.1),
    line2: Color.fromRGBO(255, 255, 255, 0.18),
    window: Color(0xFF141416),
    glass: Color.fromRGBO(38, 38, 42, 0.6),
    card: Color.fromRGBO(255, 255, 255, 0.055),
    cardHi: Color.fromRGBO(255, 255, 255, 0.1),
    hi: Color.fromRGBO(255, 255, 255, 0.12),
    accent: Color(0xFF8DB2EE),
    accentBg: Color(0xFF3A6FC4),
    accentSoft: Color.fromRGBO(91, 139, 214, 0.24),
    lead: Color(0xFF5B8BD6),
    ink: Color(0xFFF5F5F7),
    green: Color(0xFFA3D184),
    greenSoft: Color.fromRGBO(140, 192, 107, 0.16),
    red: Color(0xFFFF8A7E),
    redBg: Color(0xFFD2372C),
    redSoft: Color.fromRGBO(255, 107, 94, 0.14),
    amber: Color(0xFFF2BD5E),
    amberSoft: Color.fromRGBO(242, 185, 87, 0.15),
    track: Color.fromRGBO(255, 255, 255, 0.08),
    node: Color(0xFF222226),
    shadow: Color.fromRGBO(0, 0, 0, 0.45),
    art1: Color(0xFF3A6FC4),
    art2: Color(0xFF4F7F3A),
    artOpacity: 0.42,
  );

  static const light = Palette._(
    brightness: Brightness.light,
    fg: Color(0xFF1D1D1F),
    fg2: Color.fromRGBO(60, 60, 67, 0.85),
    // 0.72 in the design, a little short of AA on glass.
    fg3: Color.fromRGBO(60, 60, 67, 0.74),
    line: Color.fromRGBO(0, 0, 0, 0.09),
    line2: Color.fromRGBO(0, 0, 0, 0.16),
    window: Color(0xFFECECEF),
    glass: Color.fromRGBO(250, 250, 252, 0.7),
    card: Color.fromRGBO(255, 255, 255, 0.6),
    cardHi: Color.fromRGBO(255, 255, 255, 0.9),
    hi: Color.fromRGBO(255, 255, 255, 0.95),
    // 1F5BB8 in the design, a little short of AA on its soft self.
    accent: Color(0xFF1C54AB),
    accentBg: Color(0xFF1F5BB8),
    accentSoft: Color.fromRGBO(31, 91, 184, 0.13),
    lead: Color(0xFF1F3A63),
    ink: Color(0xFF141414),
    green: Color(0xFF2F6B1E),
    greenSoft: Color.fromRGBO(79, 127, 58, 0.14),
    // B3261E in the design, a little short of AA on its soft self.
    red: Color(0xFFAC241C),
    redBg: Color(0xFFC4302B),
    redSoft: Color.fromRGBO(179, 38, 30, 0.09),
    amber: Color(0xFF7F5300),
    amberSoft: Color.fromRGBO(242, 170, 60, 0.2),
    track: Color.fromRGBO(0, 0, 0, 0.07),
    node: Color(0xFFFFFFFF),
    shadow: Color.fromRGBO(30, 30, 50, 0.14),
    art1: Color(0xFF8DB2EE),
    art2: Color(0xFFA3D184),
    artOpacity: 0.55,
  );
}

/// The type of the design. On a Mac it asks for the system's own font first.
abstract final class Type {
  static TextStyle body(Palette palette, {required bool macOS}) => TextStyle(
    fontFamily: macOS ? '.AppleSystemUIFont' : 'Inter',
    fontSize: 13.5,
    height: 1.45,
    letterSpacing: 0,
    color: palette.fg,
    decoration: TextDecoration.none,
  );

  static const title = TextStyle(
    fontSize: 28,
    fontWeight: FontWeight.w700,
    letterSpacing: -0.5,
    height: 1.15,
  );
  static const headline = TextStyle(
    fontSize: 22,
    fontWeight: FontWeight.w700,
    letterSpacing: -0.3,
  );
  static const cardTitle = TextStyle(fontSize: 15, fontWeight: FontWeight.w600);
  static const note = TextStyle(fontSize: 12.5);
  static const label = TextStyle(fontSize: 13);
  static const wordmark = TextStyle(
    fontFamily: 'Space Grotesk',
    fontSize: 19,
    letterSpacing: -0.5,
  );
  static const small = TextStyle(fontSize: 12);
  static const smallest = TextStyle(fontSize: 11);
  static const strong = TextStyle(fontWeight: FontWeight.w600);
}

/// Corner radii.
abstract final class Corner {
  static const row = 10.0;
  static const navigation = 22.0;
  static const mainCard = 24.0;
  static const card = 20.0;
  static const pill = 999.0;
}

/// How long things take, and their curves.
abstract final class Motion {
  static const quick = Duration(milliseconds: 180);
  static const press = Duration(milliseconds: 140);
  static const walk = Duration(milliseconds: 900);
  static const pulse = Duration(milliseconds: 1600);
  static const swap = Duration(milliseconds: 350);
  static const spring = Duration(milliseconds: 250);
  static const slide = Duration(milliseconds: 420);
  static const hud = Duration(milliseconds: 500);
  static const sheet = Duration(milliseconds: 550);

  /// How long a dash takes to its next place on a line in use.
  static const flow = Duration(milliseconds: 600);
  static const curve = Cubic(0.2, 0.8, 0.2, 1);

  /// Past its end a little, and back.
  static const over = Cubic(0.3, 1.35, 0.5, 1);
  static const sheetCurve = Cubic(0.2, 1.1, 0.3, 1);
  static const hudCurve = Cubic(0.2, 1.2, 0.3, 1);

  /// How visible something pulsing is, [t] of the way through a pulse.
  static double pulsing(double t) =>
      lerpDouble(1, 0.35, Curves.easeInOut.transform(1 - (2 * t - 1).abs()))!;
}

/// The look under this widget: its colours, and whether surfaces are
/// [plain], opaque without the backdrop, for those who ask for it.
class Look extends InheritedWidget {
  const Look({
    super.key,
    required this.palette,
    required this.plain,
    required super.child,
  });

  final Palette palette;
  final bool plain;

  static Look of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<Look>()!;

  @override
  bool updateShouldNotify(Look old) =>
      palette != old.palette || plain != old.plain;
}
