/// The design of `docs/design/app` as values: colours, type, sizes and
/// motion.
library;

import 'package:flutter/widgets.dart';

/// The colours of one look, all drawn from the black, the white and the blue.
class Palette {
  const Palette._({
    required this.brightness,
    required this.text,
    required this.muted,
    required this.disabled,
    required this.edge,
    required this.accent,
    required this.accentStrong,
    required this.accentSoft,
    required this.onAccent,
    required this.button,
    required this.buttonHover,
    required this.onButton,
    required this.hover,
    required this.selected,
    required this.good,
    required this.goodSoft,
    required this.warn,
    required this.warnSoft,
    required this.bad,
    required this.badSoft,
    required this.surface,
    required this.scrim,
    required this.window,
    required this.clear,
    required this.overcast,
    required this.panel,
    required this.panelSolid,
    required this.panelEdge,
    required this.panelShine,
    required this.well,
    required this.slabTop,
    required this.slab,
    required this.slabShine,
    required this.slabEdge,
    required this.onSlab,
    required this.onSlabMuted,
    required this.slabLight,
    required this.ink,
    required this.paper,
    required this.paperEdge,
    required this.fieldInk,
    required this.onFieldInk,
    required this.fieldInk2,
    required this.onFieldInk2,
    required this.fieldPale,
    required this.onFieldPale,
    required this.fieldMist,
    required this.onFieldMist,
    required this.shadowLow,
    required this.shadowHigh,
    required this.shadowSlab,
    required this.shadowPaper,
  });

  final Brightness brightness;

  /// Words: the main ones, the quieter ones, and those of what is turned off.
  final Color text, muted, disabled;

  /// The boundary of something to type in.
  final Color edge;

  /// The blue of the one thing to do, the same pressed or pointed at, and as
  /// a ground for words; [onAccent] goes on the first two.
  final Color accent, accentStrong, accentSoft, onAccent;

  /// Every other button.
  final Color button, buttonHover, onButton;

  /// Over what is pointed at, and under what is picked.
  final Color hover, selected;

  /// Well, waiting and in trouble, each also as a ground for words.
  final Color good, goodSoft, warn, warnSoft, bad, badSoft;

  /// What is typed on; also words on [bad].
  final Color surface;

  /// Over the window while something is asked over it.
  final Color scrim;

  /// The window under the light, and that light by the weather: grey when
  /// something is wrong.
  final Color window;
  final Sky clear, overcast;

  /// A surface that floats on the light, the same where it must hide what is
  /// under it, its edge, and the light along its top.
  final Color panel, panelSolid, panelEdge, panelShine;

  /// A sunk area inside a surface.
  final Color well;

  /// A drive's face, lit from above, and what is on it.
  final Color slabTop, slab, slabShine, slabEdge;
  final Color onSlab, onSlabMuted, slabLight;

  /// The herd, the chalet and the cables.
  final Color ink;

  /// A File as a sheet; what is on it is the same in either look.
  final Color paper, paperEdge;
  static const paperInk = Color(0xFF1F3A63);
  static const paperText = Color(0xFF17171A);
  static const paperMuted = Color(0xFF5B5B62);

  /// Large flat fields whose tone says what they are: this Device and what
  /// is wrong, the other Devices, a place in another location, and what is
  /// calm. What asks is [fieldBlue].
  final Color fieldInk, onFieldInk, fieldInk2, onFieldInk2;
  final Color fieldPale, onFieldPale, fieldMist, onFieldMist;
  static const fieldBlue = Color(0xFF2F5FB0);
  static const onFieldBlue = Color(0xFFFFFFFF);

  /// Of a surface, of what is over the others, of a drive and of a sheet.
  final List<BoxShadow> shadowLow, shadowHigh, shadowSlab, shadowPaper;

  /// The same on a large flat field of the colour [ground], where all that is
  /// drawn is in [ink]. On a [loud] one, so is the one thing to do; on a calm
  /// one it stays blue.
  Palette on(Color ground, Color ink, {required bool loud}) {
    Color mixed(double part) =>
        Color.alphaBlend(ink.withValues(alpha: part), ground);
    final soft = mixed(0.86), faint = mixed(0.18), line = mixed(0.24);
    return Palette._(
      brightness: brightness,
      text: ink,
      muted: soft,
      disabled: soft,
      edge: soft,
      accent: loud ? ink : accent,
      accentStrong: loud ? soft : accentStrong,
      accentSoft: faint,
      onAccent: loud ? ground : onAccent,
      button: loud ? faint : button,
      buttonHover: loud ? line : buttonHover,
      onButton: loud ? ink : onButton,
      hover: ink.withValues(alpha: 0.1),
      selected: faint,
      good: ink,
      goodSoft: faint,
      warn: ink,
      warnSoft: faint,
      bad: ink,
      badSoft: faint,
      surface: ground,
      scrim: scrim,
      window: window,
      clear: clear,
      overcast: overcast,
      panel: faint,
      panelSolid: ground,
      panelEdge: line,
      panelShine: panelShine,
      well: ink.withValues(alpha: 0.08),
      slabTop: slabTop,
      slab: slab,
      slabShine: slabShine,
      slabEdge: slabEdge,
      onSlab: onSlab,
      onSlabMuted: onSlabMuted,
      slabLight: slabLight,
      ink: ink,
      paper: paper,
      paperEdge: paperEdge,
      fieldInk: fieldInk,
      onFieldInk: onFieldInk,
      fieldInk2: fieldInk2,
      onFieldInk2: onFieldInk2,
      fieldPale: fieldPale,
      onFieldPale: onFieldPale,
      fieldMist: fieldMist,
      onFieldMist: onFieldMist,
      shadowLow: shadowLow,
      shadowHigh: shadowHigh,
      shadowSlab: shadowSlab,
      shadowPaper: shadowPaper,
    );
  }

  static const light = Palette._(
    brightness: Brightness.light,
    text: Color(0xFF17171A),
    muted: Color(0xFF5B5B62),
    disabled: Color(0xFF8A8A91),
    edge: Color(0xFF6C6C75),
    accent: Color(0xFF2F5FB0),
    accentStrong: Color(0xFF274F94),
    accentSoft: Color(0xFFDFE7F5),
    onAccent: Color(0xFFFFFFFF),
    button: Color(0xFF17171A),
    buttonHover: Color(0xFF33343B),
    onButton: Color(0xFFFFFFFF),
    hover: Color.fromRGBO(23, 23, 26, 0.06),
    selected: Color.fromRGBO(47, 95, 176, 0.14),
    good: Color(0xFF207E5F),
    goodSoft: Color(0xFFE2EFEA),
    warn: Color(0xFFAD5700),
    warnSoft: Color(0xFFF7EADA),
    bad: Color(0xFF782611),
    badSoft: Color(0xFFF4E3DE),
    surface: Color(0xFFFFFFFF),
    scrim: Color.fromRGBO(23, 27, 40, 0.38),
    window: Color(0xFFECEEF3),
    clear: Sky(
      top: Color(0xFFC9D8F1),
      far: Color(0xFFE9EDF5),
      glow: Color.fromRGBO(47, 95, 176, 0.2),
      ridge: Color(0xFFD6DEEB),
      ridgeNear: Color(0xFFC5D0E2),
      snow: Color(0xFFF6F8FC),
      sun: Color(0xFFFFFFFF),
      cloud: Color(0xFFE9EDF5),
    ),
    overcast: Sky(
      top: Color(0xFFD5D8DE),
      far: Color(0xFFE9EAEE),
      glow: Color.fromRGBO(90, 96, 110, 0.14),
      ridge: Color(0xFFDADDE3),
      ridgeNear: Color(0xFFCDD1D9),
      snow: Color(0xFFECEEF2),
      sun: Color(0xFFEEF0F4),
      cloud: Color(0xFFF7F8FA),
    ),
    panel: Color.fromRGBO(255, 255, 255, 0.68),
    panelSolid: Color(0xFFFBFBFC),
    panelEdge: Color.fromRGBO(23, 27, 40, 0.09),
    panelShine: Color.fromRGBO(255, 255, 255, 0.9),
    well: Color.fromRGBO(23, 27, 40, 0.045),
    slabTop: Color(0xFF2B2B31),
    slab: Color(0xFF17171A),
    slabShine: Color.fromRGBO(255, 255, 255, 0.18),
    slabEdge: Color.fromRGBO(255, 255, 255, 0.05),
    onSlab: Color(0xFFFFFFFF),
    onSlabMuted: Color(0xFFC4C4C9),
    slabLight: Color(0xFF8FB2F0),
    ink: Color(0xFF17171A),
    paper: Color(0xFFFFFFFF),
    paperEdge: Color(0xFFD9DBE2),
    fieldInk: Color(0xFF17171A),
    onFieldInk: Color(0xFFFFFFFF),
    fieldInk2: Color(0xFF2C2F3A),
    onFieldInk2: Color(0xFFFFFFFF),
    fieldPale: Color(0xFFC3D3EF),
    onFieldPale: Color(0xFF17171A),
    fieldMist: Color(0xFFDDE6F5),
    onFieldMist: Color(0xFF17171A),
    shadowLow: [
      BoxShadow(
        color: Color.fromRGBO(20, 28, 50, 0.07),
        offset: Offset(0, 8),
        blurRadius: 24,
      ),
      BoxShadow(
        color: Color.fromRGBO(20, 28, 50, 0.06),
        offset: Offset(0, 1),
        blurRadius: 2,
      ),
    ],
    shadowHigh: [
      BoxShadow(
        color: Color.fromRGBO(20, 28, 50, 0.14),
        offset: Offset(0, 18),
        blurRadius: 44,
      ),
      BoxShadow(
        color: Color.fromRGBO(20, 28, 50, 0.08),
        offset: Offset(0, 2),
        blurRadius: 4,
      ),
    ],
    shadowSlab: [
      BoxShadow(
        color: Color.fromRGBO(10, 14, 30, 0.22),
        offset: Offset(0, 12),
        blurRadius: 22,
      ),
      BoxShadow(
        color: Color.fromRGBO(10, 14, 30, 0.2),
        offset: Offset(0, 2),
        blurRadius: 3,
      ),
    ],
    shadowPaper: [
      BoxShadow(
        color: Color.fromRGBO(20, 28, 50, 0.18),
        offset: Offset(0, 14),
        blurRadius: 30,
      ),
      BoxShadow(
        color: Color.fromRGBO(20, 28, 50, 0.12),
        offset: Offset(0, 1),
        blurRadius: 2,
      ),
    ],
  );

  static const dark = Palette._(
    brightness: Brightness.dark,
    text: Color(0xFFF2F1EE),
    muted: Color(0xFFA5A5AD),
    disabled: Color(0xFF74747C),
    edge: Color(0xFF7B7B84),
    accent: Color(0xFF8FB2F0),
    accentStrong: Color(0xFFA9C4F5),
    accentSoft: Color(0xFF1C2942),
    onAccent: Color(0xFF0E1220),
    button: Color(0xFFF2F1EE),
    buttonHover: Color(0xFFFFFFFF),
    onButton: Color(0xFF121214),
    hover: Color.fromRGBO(255, 255, 255, 0.07),
    selected: Color.fromRGBO(143, 178, 240, 0.18),
    good: Color(0xFF15A4C1),
    goodSoft: Color(0xFF0F282E),
    warn: Color(0xFFE57300),
    warnSoft: Color(0xFF33200C),
    bad: Color(0xFFF06570),
    badSoft: Color(0xFF361A1D),
    surface: Color(0xFF1D1D21),
    scrim: Color.fromRGBO(0, 0, 0, 0.6),
    window: Color(0xFF0C0D11),
    clear: Sky(
      top: Color(0xFF1A2B50),
      far: Color(0xFF10141F),
      glow: Color.fromRGBO(72, 110, 190, 0.2),
      ridge: Color(0xFF151B2A),
      ridgeNear: Color(0xFF1B2336),
      snow: Color(0xFF2A3550),
      sun: Color(0xFFE9EEFB),
      cloud: Color(0xFF10141F),
    ),
    overcast: Sky(
      top: Color(0xFF23262E),
      far: Color(0xFF121318),
      glow: Color.fromRGBO(150, 156, 170, 0.07),
      ridge: Color(0xFF181A20),
      ridgeNear: Color(0xFF1E2027),
      snow: Color(0xFF2A2D36),
      sun: Color(0xFFB9BCC6),
      cloud: Color(0xFF3D414D),
    ),
    panel: Color.fromRGBO(255, 255, 255, 0.06),
    panelSolid: Color(0xFF1A1B21),
    panelEdge: Color.fromRGBO(255, 255, 255, 0.1),
    panelShine: Color.fromRGBO(255, 255, 255, 0.13),
    well: Color.fromRGBO(255, 255, 255, 0.05),
    slabTop: Color(0xFF3A3A43),
    slab: Color(0xFF26262D),
    slabShine: Color.fromRGBO(255, 255, 255, 0.2),
    slabEdge: Color.fromRGBO(255, 255, 255, 0.36),
    onSlab: Color(0xFFF2F1EE),
    onSlabMuted: Color(0xFFB4B4BC),
    slabLight: Color(0xFF8FB2F0),
    ink: Color(0xFFF2F1EE),
    paper: Color(0xFFECEBE7),
    paperEdge: Color(0xFFC9C9C4),
    fieldInk: Color(0xFFF2F1EE),
    onFieldInk: Color(0xFF121214),
    fieldInk2: Color(0xFFC6C8D0),
    onFieldInk2: Color(0xFF121214),
    fieldPale: Color(0xFF24365C),
    onFieldPale: Color(0xFFF2F1EE),
    fieldMist: Color(0xFF1A2540),
    onFieldMist: Color(0xFFF2F1EE),
    shadowLow: [
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.3),
        offset: Offset(0, 8),
        blurRadius: 24,
      ),
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.3),
        offset: Offset(0, 1),
        blurRadius: 2,
      ),
    ],
    shadowHigh: [
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.5),
        offset: Offset(0, 18),
        blurRadius: 44,
      ),
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.35),
        offset: Offset(0, 2),
        blurRadius: 4,
      ),
    ],
    shadowSlab: [
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.45),
        offset: Offset(0, 12),
        blurRadius: 22,
      ),
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.4),
        offset: Offset(0, 2),
        blurRadius: 3,
      ),
    ],
    shadowPaper: [
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.5),
        offset: Offset(0, 14),
        blurRadius: 30,
      ),
      BoxShadow(
        color: Color.fromRGBO(0, 0, 0, 0.4),
        offset: Offset(0, 1),
        blurRadius: 2,
      ),
    ],
  );
}

/// The light of the sky, high and far, the glow over the ground, and the
/// mountains and what hangs over them in that light.
class Sky {
  const Sky({
    required this.top,
    required this.far,
    required this.glow,
    required this.ridge,
    required this.ridgeNear,
    required this.snow,
    required this.sun,
    required this.cloud,
  });

  /// Between [a] and [b], as the weather changes.
  static Sky lerp(Sky a, Sky b, double t) {
    Color mix(Color a, Color b) => Color.lerp(a, b, t)!;
    return Sky(
      top: mix(a.top, b.top),
      far: mix(a.far, b.far),
      glow: mix(a.glow, b.glow),
      ridge: mix(a.ridge, b.ridge),
      ridgeNear: mix(a.ridgeNear, b.ridgeNear),
      snow: mix(a.snow, b.snow),
      sun: mix(a.sun, b.sun),
      cloud: mix(a.cloud, b.cloud),
    );
  }

  final Color top, far, glow, ridge, ridgeNear, snow, sun, cloud;
}

/// The type of the design: Jost for statements, figures and names, Red Hat
/// Text for the rest.
abstract final class Type {
  static TextStyle body(Palette palette) => TextStyle(
    fontFamily: 'Red Hat Text',
    fontSize: 15,
    fontWeight: FontWeight.w400,
    height: 1.47,
    leadingDistribution: TextLeadingDistribution.even,
    letterSpacing: 0,
    color: palette.text,
    decoration: TextDecoration.none,
  );

  /// The one large sentence that leads, in a window [width] wide.
  static TextStyle statement(double width) {
    final size = (width * 0.037).clamp(40, 60).toDouble();
    return TextStyle(
      fontFamily: 'Jost',
      fontSize: size,
      fontWeight: FontWeight.w700,
      height: 0.98,
      letterSpacing: size * -0.038,
    );
  }

  /// The big line of a field.
  static const big = TextStyle(
    fontFamily: 'Jost',
    fontSize: 44,
    fontWeight: FontWeight.w700,
    height: 1,
    letterSpacing: 44 * -0.038,
  );

  /// A figure under the statement, in a window [width] wide.
  static TextStyle figure(double width) {
    final size = (width * 0.026).clamp(28, 40).toDouble();
    return TextStyle(
      fontFamily: 'Jost',
      fontSize: size,
      fontWeight: FontWeight.w700,
      height: 1,
      letterSpacing: size * -0.035,
      fontFeatures: const [FontFeature.tabularFigures()],
    );
  }

  static const title = TextStyle(
    fontFamily: 'Jost',
    fontSize: 30,
    fontWeight: FontWeight.w700,
    height: 1.1,
    letterSpacing: 30 * -0.028,
  );
  static const heading = TextStyle(
    fontFamily: 'Jost',
    fontSize: 18,
    fontWeight: FontWeight.w700,
    height: 1.25,
    letterSpacing: 18 * -0.01,
  );
  static const name = TextStyle(
    fontFamily: 'Jost',
    fontSize: 21,
    height: 1,
    letterSpacing: 21 * -0.01,
  );
  static const small = TextStyle(fontSize: 13, height: 1.4);

  /// Of a count, and of the keys that press something.
  static const tiny = TextStyle(
    fontSize: 12,
    height: 1.2,
    fontWeight: FontWeight.w500,
    fontFeatures: [FontFeature.tabularFigures()],
  );
  static const strong = TextStyle(fontWeight: FontWeight.w600);
}

/// Corner radii.
abstract final class Corner {
  static const mark = 5.0;
  static const control = 10.0;
  static const slab = 14.0;
  static const panel = 20.0;
  static const stage = 26.0;
  static const field = 28.0;
  static const pill = 999.0;
}

/// How long things take, and their curves.
abstract final class Motion {
  static const press = Duration(milliseconds: 90);
  static const quick = Duration(milliseconds: 160);
  static const move = Duration(milliseconds: 300);
  static const settle = Duration(milliseconds: 480);
  static const travel = Duration(milliseconds: 900);

  static const out = Cubic(0.2, 0.8, 0.2, 1);
  static const inOut = Cubic(0.6, 0, 0.4, 1);

  /// Past its end a little, and back: for what is picked up.
  static const spring = Cubic(0.3, 1.3, 0.5, 1);

  /// The same with weight: for what lands.
  static const drop = Cubic(0.34, 1.56, 0.64, 1);
}

/// The look under this widget: its colours, whether the light is [overcast],
/// as something is wrong, and whether surfaces are [plain], opaque and
/// without the light, for those who ask for it.
class Look extends InheritedWidget {
  const Look({
    super.key,
    required this.palette,
    required this.plain,
    required this.overcast,
    required super.child,
  });

  final Palette palette;
  final bool plain;
  final bool overcast;

  Sky get sky => overcast ? palette.overcast : palette.clear;

  static Look of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<Look>()!;

  @override
  bool updateShouldNotify(Look old) =>
      palette != old.palette || plain != old.plain || overcast != old.overcast;
}
