/// What the screens show of a File in the same way, and the buttons and keys
/// of all of them.
library;

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'notice.dart';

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

/// A File as a sheet of paper with a corner folded, and on it the ending of
/// its name: the Agent has no preview to show.
class Sheet extends StatelessWidget {
  const Sheet(this.path, {super.key, this.width = 74});
  final WirePath path;
  final double width;

  @override
  Widget build(BuildContext context) {
    final name = nameOf(path);
    final dot = name.lastIndexOf('.');
    final ending = dot <= 0 ? '' : name.substring(dot + 1).toUpperCase();
    // As drawn in the design, 112 wide.
    final scale = width / 112;
    return ExcludeSemantics(
      child: SizedBox(
        width: width,
        height: width / 0.74,
        child: CustomPaint(
          painter: _SheetPainter(Look.of(context).palette),
          child: ending.isEmpty || ending.length > 8
              ? null
              : Align(
                  alignment: Alignment.topLeft,
                  child: Container(
                    margin: EdgeInsets.fromLTRB(
                      12 * scale,
                      14 * scale,
                      28 * scale,
                      0,
                    ),
                    padding: EdgeInsets.symmetric(
                      horizontal: 7 * scale,
                      vertical: 4 * scale,
                    ),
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
                          fontSize: 17 * scale,
                          height: 1.2,
                          letterSpacing: 0.4 * scale,
                          fontWeight: FontWeight.w600,
                          color: const Color(0xFFFFFFFF),
                        ),
                      ),
                    ),
                  ),
                ),
        ),
      ),
    );
  }
}

class _SheetPainter extends CustomPainter {
  const _SheetPainter(this.palette);
  final Palette palette;

  @override
  void paint(Canvas canvas, Size size) {
    final fold = size.width * 0.18;
    final round = Radius.circular(size.width * 0.03);
    final sheet = RRect.fromRectAndCorners(
      Offset.zero & size,
      topLeft: round,
      topRight: Radius.circular(size.width * 0.15),
      bottomLeft: round,
      bottomRight: round,
    );
    paintShadows(canvas, sheet, palette.shadowPaper);
    canvas
      ..drawRRect(sheet, Paint()..color = palette.paper)
      ..drawRRect(
        sheet.deflate(0.5),
        Paint()
          ..color = palette.paperEdge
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
        Paint()..color = palette.paperEdge,
      )
      ..restore();
  }

  @override
  bool shouldRepaint(_SheetPainter old) => palette != old.palette;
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
              style: Type.strong.copyWith(color: color, height: 1.3),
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
        radius: Corner.panel,
        fill: fill,
        hover: hover,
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

/// Two or more names side by side, the one shown on a thumb that slides.
class Tabs extends StatelessWidget {
  const Tabs(this.names, {super.key, required this.at, required this.onPick});
  final List<String> names;
  final int at;
  final void Function(int) onPick;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final width = MediaQuery.textScalerOf(context).scale(88);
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
              alignment: Alignment(-1 + 2 * at / (names.length - 1), 0),
              duration: MediaQuery.disableAnimationsOf(context)
                  ? Duration.zero
                  : Motion.move,
              curve: Motion.spring,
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
          Row(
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

/// Where a File is, whole as long as three lines can hold it.
class PathPill extends StatelessWidget {
  const PathPill(this.folder, {super.key});
  final String folder;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Container(
      padding: const EdgeInsets.fromLTRB(8, 3, 10, 3),
      decoration: BoxDecoration(
        color: palette.well,
        borderRadius: BorderRadius.circular(13),
        border: Border.all(color: palette.panelEdge),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          ShapeIcon(Shapes.folder, size: 13, color: palette.muted),
          const SizedBox(width: 6),
          Flexible(
            child: Text(
              // May break after each folder, and not only at spaces.
              folder.replaceAll('/', '/\u200b'),
              semanticsLabel: 'In $folder',
              maxLines: 3,
              overflow: TextOverflow.ellipsis,
              style: Type.small.copyWith(color: palette.muted),
            ),
          ),
        ],
      ),
    );
  }
}

/// A Store that holds a Version: ticked, or waiting while it cannot be used.
class HeldBy extends StatelessWidget {
  const HeldBy(this.store, this.names, {super.key});
  final StoreStatus store;
  final Names names;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final away = store.failing != null;
    final color = away ? palette.warn : palette.good;
    return Semantics(
      image: true,
      label:
          '${names.shortStore(store)}, ${away ? 'cannot be used now' : 'holds a copy'}',
      child: SizedBox.square(
        dimension: 38,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            Container(
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: palette.well,
                border: Border.all(color: color, width: 1.5),
              ),
              child: Center(
                child: ShapeIcon(
                  switch (store.kind) {
                    StoreKind.proton => Shapes.cloud,
                    StoreKind.localDisk => Shapes.disk,
                    _ => Shapes.device,
                  },
                  size: 18,
                  color: palette.text,
                ),
              ),
            ),
            Positioned(
              right: -3,
              bottom: -3,
              child: Container(
                width: 16,
                height: 16,
                decoration: BoxDecoration(shape: BoxShape.circle, color: color),
                child: Center(
                  child: ShapeIcon(
                    away ? Shapes.warning : Shapes.check,
                    size: 9,
                    color: palette.window,
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class Badge extends StatelessWidget {
  const Badge(this.text, {super.key});
  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Positioned(
      bottom: 7,
      left: 7,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 1),
        decoration: BoxDecoration(
          color: palette.window,
          borderRadius: BorderRadius.circular(Corner.pill),
        ),
        child: Text(
          text,
          style: Type.tiny.copyWith(fontWeight: FontWeight.w600),
        ),
      ),
    );
  }
}
