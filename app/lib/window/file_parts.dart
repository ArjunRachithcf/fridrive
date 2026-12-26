/// What the screens show of a File in the same way, and the buttons and keys
/// of all of them.
library;

import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'notice.dart';

/// How long something new is shown before it can be answered: a press meant
/// for what was there before, or for how it was, then does nothing.
const settling = Duration(seconds: 1);

bool get isMac => defaultTargetPlatform == TargetPlatform.macOS;

String nameOf(WirePath path) =>
    path.display.substring(path.display.lastIndexOf('/') + 1);

String folderNameOf(WirePath path) {
  final cut = path.display.lastIndexOf('/');
  return cut <= 0 ? '/' : path.display.substring(0, cut);
}

/// The size of a File in round numbers, as `1.2 MB`.
String sized(int bytes) {
  if (bytes < 1000) return counted(bytes, 'byte');
  var size = bytes / 1000;
  for (final unit in const ['kB', 'MB', 'GB']) {
    if (size < 999.5) {
      return '${size < 9.95 ? size.toStringAsFixed(1) : size.round()} $unit';
    }
    size /= 1000;
  }
  return '${size.toStringAsFixed(1)} TB';
}

/// What sort of thing a File is, by the ending of its name.
enum Kind {
  picture,
  words,
  table,
  sound,
  film,
  packed,
  other;

  static const _endings = {
    picture: 'jpg jpeg png gif svg heic heif webp tif tiff bmp raw cr2 nef dng',
    words: 'pdf txt md odt doc docx rtf tex epub pages html htm',
    table: 'ods xls xlsx csv tsv numbers',
    sound: 'mp3 flac ogg opus wav m4a aac aiff',
    film: 'mp4 mov mkv avi webm m4v',
    packed: 'zip tar gz xz zst 7z rar bz2',
  };

  static Kind of(String ending) {
    final small = ending.toLowerCase();
    for (final MapEntry(:key, :value) in _endings.entries) {
      if (value.split(' ').contains(small)) return key;
    }
    return other;
  }

  /// Its sign, in a box of 18.
  Path? get sign => switch (this) {
    picture => _picture,
    words => _words,
    table => _table,
    sound => _sound,
    film => _film,
    packed => _packed,
    other => null,
  };

  static final _picture = drawn(
    'M2.5 3.5L15.5 3.5L15.5 14.5L2.5 14.5ZM2.5 12L6.5 8L9.5 11L11.5 9L15.5 13',
  )..addOval(const Rect.fromLTRB(10.6, 5.2, 12.8, 7.4));
  static final _words = drawn(
    'M3 4.5L15 4.5M3 7.5L15 7.5M3 10.5L15 10.5M3 13.5L10 13.5',
  );
  static final _table = drawn(
    'M2.5 3.5L15.5 3.5L15.5 14.5L2.5 14.5ZM2.5 7.2L15.5 7.2M2.5 10.9L15.5 10.9'
    'M7 3.5L7 14.5',
  );
  static final _sound = drawn(
    'M3 7.5L3 10.5M6 5L6 13M9 3L9 15M12 6L12 12M15 7.5L15 10.5',
  );
  static final _film = drawn(
    'M2.5 3.5L15.5 3.5L15.5 14.5L2.5 14.5ZM7.5 6.5L11.5 9L7.5 11.5Z',
  );
  static final _packed = drawn(
    'M2.5 5L15.5 5L15.5 14.5L2.5 14.5ZM2.5 5L4.5 2.8L13.5 2.8L15.5 5M9 5L9 9.5',
  );
}

/// A File as a sheet of paper with a corner folded: the ending of its name
/// and the sign of its kind, as the Agent has no preview to show; and at its
/// foot its [name] with what [says] more of it.
class Sheet extends StatelessWidget {
  const Sheet(
    this.path, {
    super.key,
    this.width = 74,
    this.height,
    this.says,
    this.written = false,
    this.badge,
    this.flat = false,
    this.faded = false,
  });
  final WirePath path;
  final double width;

  /// As paper is, unless given.
  final double? height;

  /// Shown under the name; without it neither is.
  final String? says;

  /// Whether it stands for any File there is, with lines of words on it, and
  /// not for one.
  final bool written;

  /// What sets it apart from the others, as a word on it.
  final String? badge;

  /// Whether it lies among many, and casts only a small shadow.
  final bool flat;

  /// Whether its paper is faded, as that of a File in the Trash. Its words
  /// are not.
  final bool faded;

  @override
  Widget build(BuildContext context) {
    final name = nameOf(path);
    final dot = name.lastIndexOf('.');
    final ending = dot <= 0 ? '' : name.substring(dot + 1).toUpperCase();
    // The mark is as large on a page as on a large one, and shrinks only on
    // a small sign of one.
    final scale = says == null ? width / 112 : 1.0;
    final sign = Kind.of(ending).sign;
    return ExcludeSemantics(
      child: SizedBox(
        width: width,
        height: height ?? width / 0.74,
        child: CustomPaint(
          painter: _SheetPainter(
            Look.of(context).palette,
            flat: flat,
            faded: faded,
          ),
          child: Padding(
            padding: EdgeInsets.all(12 * scale),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Padding(
                  // Beside the fold.
                  padding: EdgeInsets.only(right: 22 * scale),
                  child: SizedBox(
                    height: 28 * scale,
                    child: ending.isEmpty || ending.length > 8
                        ? null
                        : _ending(ending, scale),
                  ),
                ),
                Expanded(
                  child: CustomPaint(
                    size: Size.infinite,
                    painter: written
                        ? const _LinesPainter()
                        : sign == null
                        ? null
                        : _SignPainter(sign, scale),
                  ),
                ),
                if (badge case final badge?)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 6),
                    child: _PaperMark(badge),
                  ),
                if (says case final says?) ...[
                  Text(
                    name,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                      fontSize: 12.5,
                      height: 1.28,
                      fontWeight: FontWeight.w600,
                      color: Palette.paperText,
                    ),
                  ),
                  Text(
                    says,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 12.5,
                      height: 1.28,
                      color: faded ? Palette.paperText : Palette.paperMuted,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _ending(String ending, double scale) => Container(
    padding: EdgeInsets.symmetric(horizontal: 5 * scale),
    decoration: BoxDecoration(
      color: Palette.paperInk,
      borderRadius: BorderRadius.circular(4 * scale),
    ),
    child: FittedBox(
      fit: BoxFit.scaleDown,
      child: Text(
        ending,
        textScaler: TextScaler.noScaling,
        style: TextStyle(
          fontSize: 15.5 * scale,
          height: 1.2,
          letterSpacing: 0.6 * scale,
          fontWeight: FontWeight.w500,
          color: const Color(0xFFFFFFFF),
        ),
      ),
    ),
  );
}

/// A word on paper, which is light in either look.
class _PaperMark extends StatelessWidget {
  const _PaperMark(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => DecoratedBox(
    decoration: BoxDecoration(
      borderRadius: BorderRadius.circular(Corner.pill),
      border: Border.all(color: Palette.paperMuted),
    ),
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
      child: Text(
        text,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: Type.tiny.copyWith(color: Palette.paperMuted),
      ),
    ),
  );
}

class _SignPainter extends CustomPainter {
  const _SignPainter(this.sign, this.scale);
  final Path sign;
  final double scale;

  @override
  void paint(Canvas canvas, Size size) {
    final side = min(size.width * 0.46, size.height * 0.62);
    // Too small to be told, it is only a speck.
    if (side < 14 * scale) return;
    canvas
      ..translate((size.width - side) / 2, (size.height - side) / 2)
      ..scale(side / 18)
      ..drawPath(sign, stroke(const Color(0xFFB4BBC9), 0.9));
  }

  @override
  bool shouldRepaint(_SignPainter old) =>
      sign != old.sign || scale != old.scale;
}

/// A page of words, from as far as they cannot be read.
class _LinesPainter extends CustomPainter {
  const _LinesPainter();

  @override
  void paint(Canvas canvas, Size size) {
    void line(double at, double part, double high, Color color) =>
        canvas.drawRRect(
          RRect.fromRectAndRadius(
            Rect.fromLTWH(0, at, size.width * part, high),
            Radius.circular(high / 2),
          ),
          Paint()..color = color,
        );
    if (size.height < 12) return;
    line(0, 0.52, 5, const Color(0xFFA9AAB2));
    for (final (n, part) in const [1.0, 1.0, 1.0, 0.5, 1.0, 0.92].indexed) {
      final at = 14.0 + n * 9;
      if (at + 8 > size.height) return;
      line(at, part, 3, const Color(0xFFD6D9E3));
    }
  }

  @override
  bool shouldRepaint(_LinesPainter old) => false;
}

class _SheetPainter extends CustomPainter {
  const _SheetPainter(this.palette, {required this.flat, required this.faded});
  final Palette palette;
  final bool flat;
  final bool faded;

  /// [paper] with the sky it stands in showing through.
  Color _of(Color paper) => faded
      ? Color.alphaBlend(paper.withValues(alpha: 0.7), palette.clear.top)
      : paper;

  @override
  void paint(Canvas canvas, Size size) {
    final fold = min(size.width * 0.18, 24.0);
    final round = Radius.circular(min(size.width * 0.03, 4));
    final sheet = RRect.fromRectAndCorners(
      Offset.zero & size,
      topLeft: round,
      topRight: Radius.circular(fold * 0.9),
      bottomLeft: round,
      bottomRight: round,
    );
    // Paper hides what is under it, so nothing is to be cut out of these.
    for (final shadow in flat ? _low : palette.shadowPaper) {
      canvas.drawRRect(
        sheet.shift(shadow.offset),
        Paint()
          ..color = shadow.color
          ..maskFilter = MaskFilter.blur(BlurStyle.normal, shadow.blurSigma),
      );
    }
    canvas
      ..drawRRect(sheet, Paint()..color = _of(palette.paper))
      ..drawRRect(
        sheet.deflate(0.5),
        Paint()
          ..color = _of(palette.paperEdge)
          ..style = PaintingStyle.stroke,
      )
      ..save()
      ..clipRRect(sheet)
      ..drawPath(
        Path()
          ..moveTo(size.width - fold, 0)
          ..lineTo(size.width, fold)
          ..lineTo(size.width - fold, fold)
          ..close(),
        Paint()..color = _of(palette.paperEdge),
      )
      ..restore();
  }

  static const _low = [
    BoxShadow(
      color: Color.fromRGBO(20, 28, 50, 0.12),
      offset: Offset(0, 6),
      blurRadius: 14,
    ),
    BoxShadow(
      color: Color.fromRGBO(20, 28, 50, 0.12),
      offset: Offset(0, 1),
      blurRadius: 2,
    ),
  ];

  @override
  bool shouldRepaint(_SheetPainter old) =>
      palette != old.palette || flat != old.flat || faded != old.faded;
}

/// Keys that do something, as on a keyboard.
class Keys extends StatelessWidget {
  const Keys(this.keys, {super.key, this.on});
  final String keys;

  /// The colour of the words of the button they are on, if they are.
  final Color? on;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Container(
      constraints: const BoxConstraints(minWidth: 22, minHeight: 20),
      padding: const EdgeInsets.symmetric(horizontal: 6),
      decoration: BoxDecoration(
        color: on == null ? palette.well : null,
        borderRadius: BorderRadius.circular(Corner.mark),
        border: Border.all(
          color: on?.withValues(alpha: 0.6) ?? palette.panelEdge,
        ),
      ),
      child: Center(
        widthFactor: 1,
        heightFactor: 1,
        child: Text(
          keys,
          maxLines: 1,
          style: Type.tiny.copyWith(color: on ?? palette.text),
        ),
      ),
    );
  }
}

/// A button with words on it, and the [keys] that press it too: a filled
/// pill, blue for the one thing to do there, or words alone when [quiet].
class WordButton extends StatelessWidget {
  const WordButton(
    this.text, {
    super.key,
    this.label,
    this.icon,
    this.keys,
    this.main = false,
    this.grave = false,
    this.quiet = false,
    this.early = false,
    this.focus,
    this.underlined = false,
    required this.onPress,
  });

  final String text;

  /// For a screen reader, where [text] alone does not say of what.
  final String? label;
  final Path? icon;
  final String? keys;

  /// Whether it is the first thing to do there.
  final bool main;

  /// Whether what it does is never undone.
  final bool grave;

  /// Whether it is one of many, or leads away.
  final bool quiet;

  /// Whether it is too soon to press it. It looks turned off then, but can
  /// have the focus and says why when pressed.
  final bool early;
  final FocusNode? focus;

  /// Whether it stands alone among other words, and needs a line to be told
  /// from them.
  final bool underlined;

  /// None when it cannot be done now.
  final VoidCallback? onPress;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final off = onPress == null || early;
    final (fill, hover, color) = switch (this) {
      _ when off => (quiet ? null : palette.well, palette.well, palette.muted),
      WordButton(grave: true) => (palette.bad, palette.bad, palette.surface),
      WordButton(main: true) => (
        palette.accent,
        palette.accentStrong,
        palette.onAccent,
      ),
      WordButton(quiet: true) => (null, palette.hover, palette.text),
      _ => (palette.button, palette.buttonHover, palette.onButton),
    };
    final words = Container(
      constraints: BoxConstraints(minHeight: quiet ? 34 : 40),
      padding: EdgeInsets.fromLTRB(
        quiet ? 12 : 18,
        4,
        keys != null && onPress != null
            ? 10
            : quiet
            ? 12
            : 18,
        4,
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (icon case final icon?) ...[
            ShapeIcon(icon, size: 16, color: color),
            const SizedBox(width: 6),
          ],
          Flexible(
            child: Text(
              text,
              style: Type.strong.copyWith(
                color: color,
                height: 1.3,
                decoration: underlined ? TextDecoration.underline : null,
              ),
            ),
          ),
          if (keys case final keys? when onPress != null) ...[
            const SizedBox(width: 10),
            Keys(keys, on: color),
          ],
        ],
      ),
    );
    if (onPress case final onPress?) {
      return Pressable(
        label: label ?? text,
        focus: focus,
        radius: Corner.panel,
        fill: fill,
        hover: hover,
        off: early,
        onPress: onPress,
        child: words,
      );
    }
    return Semantics(
      button: true,
      enabled: false,
      label: label ?? text,
      excludeSemantics: true,
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: fill,
          borderRadius: BorderRadius.circular(Corner.panel),
        ),
        child: words,
      ),
    );
  }
}

/// Two or more names side by side, or below each other where there is no room,
/// the one shown on a thumb that slides.
class Tabs extends StatelessWidget {
  const Tabs(this.names, {super.key, required this.at, required this.onPick});
  final List<String> names;
  final int at;
  final void Function(int) onPick;

  /// How wide each is: as the longest name needs.
  static double _each(BuildContext context, List<String> names) {
    var width = 0.0;
    for (final name in names) {
      final words = TextPainter(
        text: TextSpan(
          text: name,
          style: DefaultTextStyle.of(context).style.merge(Type.strong),
        ),
        textDirection: Directionality.of(context),
        textScaler: MediaQuery.textScalerOf(context),
      )..layout();
      width = max(width, words.width.ceilToDouble() + 20);
      words.dispose();
    }
    return width;
  }

  /// How wide all are together, with their edge.
  static double widthOf(BuildContext context, List<String> names) =>
      _each(context, names) * names.length + 8;

  @override
  Widget build(BuildContext context) {
    final width = _each(context, names);
    return LayoutBuilder(
      builder: (context, room) => _tabs(
        context,
        width,
        beside: width * names.length + 8 <= room.maxWidth,
      ),
    );
  }

  Widget _tabs(BuildContext context, double width, {required bool beside}) {
    final palette = Look.of(context).palette;
    final to = -1 + 2 * at / (names.length - 1);
    return Container(
      padding: const EdgeInsets.all(3),
      decoration: BoxDecoration(
        color: palette.well,
        borderRadius: BorderRadius.circular(Corner.control + 3),
        border: Border.all(color: palette.edge),
      ),
      child: Stack(
        children: [
          Positioned.fill(
            child: AnimatedAlign(
              alignment: beside ? Alignment(to, 0) : Alignment(0, to),
              duration: MediaQuery.disableAnimationsOf(context)
                  ? Duration.zero
                  : Motion.move,
              curve: Motion.spring,
              child: FractionallySizedBox(
                heightFactor: beside ? 1 : 1 / names.length,
                child: Container(
                  width: width,
                  decoration: BoxDecoration(
                    color: palette.panelSolid,
                    borderRadius: BorderRadius.circular(Corner.control),
                    border: Border.all(color: palette.panelEdge),
                    boxShadow: palette.shadowLow,
                  ),
                ),
              ),
            ),
          ),
          Flex(
            direction: beside ? Axis.horizontal : Axis.vertical,
            mainAxisSize: MainAxisSize.min,
            children: [
              for (final (i, name) in names.indexed)
                Pressable(
                  label: name,
                  selected: i == at,
                  onPress: () => onPick(i),
                  child: Container(
                    width: width,
                    constraints: const BoxConstraints(minHeight: 30),
                    alignment: Alignment.center,
                    child: Text(name, style: Type.strong),
                  ),
                ),
            ],
          ),
        ],
      ),
    );
  }
}

/// [child] as it comes in when something else took its place, told by its
/// key.
class SwapIn extends StatelessWidget {
  const SwapIn({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => MediaQuery.disableAnimationsOf(context)
      ? child
      : TweenAnimationBuilder(
          tween: Tween(begin: 0.0, end: 1.0),
          duration: Motion.move,
          curve: Motion.out,
          builder: (context, t, child) => Opacity(
            opacity: t.clamp(0, 1),
            child: Transform.translate(
              offset: Offset(0, 12 * (1 - t)),
              child: child,
            ),
          ),
          child: child,
        );
}

/// A Store by its name: filled as a drive is where it [holds] the Version, a
/// dashed outline where it does not, and with a sign while it cannot be used.
class HeldBy extends StatelessWidget {
  const HeldBy(this.store, this.names, {super.key, required this.holds});
  final StoreStatus store;
  final Names names;
  final bool holds;

  @override
  Widget build(BuildContext context) {
    final look = Look.of(context);
    final palette = look.palette;
    final away = store.failing != null;
    final name = names.shortStore(store);
    final color = holds ? palette.onSlab : palette.text;
    return Semantics(
      image: true,
      label:
          '$name, ${!holds
              ? 'has no copy'
              : away
              ? 'cannot be used now'
              : 'holds a copy'}',
      excludeSemantics: true,
      child: CustomPaint(
        painter: SlabPainter(
          palette,
          9,
          face: holds ? SlabFace.filled : SlabFace.dashed,
          plain: look.plain,
        ),
        child: Container(
          constraints: const BoxConstraints(minHeight: 30),
          padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 4),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (holds && away)
                ShapeIcon(Shapes.warning, size: 13, color: color)
              else
                Container(
                  width: 8,
                  height: 8,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: holds ? color : null,
                    border: Border.all(color: color, width: 2),
                  ),
                ),
              const SizedBox(width: 7),
              Flexible(
                child: Text(
                  name,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontFamily: 'Jost',
                    fontSize: 15,
                    height: 1.2,
                    fontWeight: holds ? FontWeight.w600 : FontWeight.w500,
                    color: color,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
