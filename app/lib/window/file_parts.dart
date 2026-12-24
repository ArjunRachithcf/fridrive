/// What Search and History show of a File in the same way.
library;

import 'package:flutter/widgets.dart';

import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'notice.dart';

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

/// Drawn on in place of a preview, which the Agent has none of: a sheet with
/// the ending of the File's name.
class Sheet extends StatelessWidget {
  const Sheet(this.path, {super.key, this.width = 74});
  final WirePath path;
  final double width;

  @override
  Widget build(BuildContext context) {
    final name = nameOf(path);
    final dot = name.lastIndexOf('.');
    final ending = dot <= 0 ? '' : name.substring(dot + 1).toUpperCase();
    return ExcludeSemantics(
      child: SizedBox(
        width: width,
        height: width * 96 / 74,
        child: CustomPaint(
          painter: const _SheetPainter(),
          child: Padding(
            padding: EdgeInsets.fromLTRB(
              width * 0.1,
              width * 0.5,
              width * 0.1,
              width * 0.12,
            ),
            child: ending.isEmpty || ending.length > 8
                ? null
                : FittedBox(
                    fit: BoxFit.scaleDown,
                    child: Text(
                      ending,
                      style: TextStyle(
                        fontSize: width * 0.24,
                        fontWeight: FontWeight.w700,
                        color: _ink,
                      ),
                    ),
                  ),
          ),
        ),
      ),
    );
  }
}

const _ink = Color(0xFF1F3A63);

class _SheetPainter extends CustomPainter {
  const _SheetPainter();

  @override
  void paint(Canvas canvas, Size size) {
    final fold = size.width * 0.26;
    final sheet = Path()
      ..moveTo(0, 0)
      ..lineTo(size.width - fold, 0)
      ..lineTo(size.width, fold)
      ..lineTo(size.width, size.height)
      ..lineTo(0, size.height)
      ..close();
    canvas
      ..drawPath(
        sheet.shift(const Offset(0, 6)),
        Paint()
          ..color = const Color.fromRGBO(0, 0, 0, 0.3)
          ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 8),
      )
      ..drawPath(sheet, Paint()..color = const Color(0xFFFFFFFF))
      ..drawPath(
        Path()
          ..moveTo(size.width - fold, 0)
          ..lineTo(size.width - fold, fold)
          ..lineTo(size.width, fold)
          ..close(),
        Paint()..color = const Color(0xFFDADAD4),
      );
  }

  @override
  bool shouldRepaint(_SheetPainter old) => false;
}

/// A button with words on it, and the [keys] that press it too.
class WordButton extends StatelessWidget {
  const WordButton(
    this.text, {
    super.key,
    this.label,
    this.keys,
    this.main = false,
    this.grave = false,
    this.early = false,
    this.height = 30,
    this.radius = 8,
    required this.onPress,
  });

  final String text;

  /// For a screen reader, where [text] alone does not say of what.
  final String? label;
  final String? keys;

  /// Whether it is the first thing to do there.
  final bool main;

  /// Whether what it does is never undone.
  final bool grave;

  /// Whether it is too soon to press it. It looks turned off then, but can
  /// have the focus and says why when pressed.
  final bool early;
  final double height;
  final double radius;

  /// None when it cannot be done now.
  final VoidCallback? onPress;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final off = onPress == null;
    final lit = main && !off && !early;
    final fill = grave ? palette.redBg : palette.accentBg;
    final color = off || early
        ? palette.fg2
        : main
        ? _white
        : palette.fg;
    final words = Container(
      constraints: BoxConstraints(minHeight: height),
      padding: EdgeInsets.fromLTRB(14, 3, keys == null || off ? 14 : 6, 3),
      decoration: BoxDecoration(
        color: lit ? fill : palette.cardHi,
        borderRadius: BorderRadius.circular(radius),
        border: Border.all(color: lit ? fill : palette.line),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Flexible(
            child: Text(
              text,
              style: Type.note.copyWith(
                color: color,
                fontWeight: main ? FontWeight.w600 : null,
              ),
            ),
          ),
          if (keys case final keys? when !off) ...[
            const SizedBox(width: 8),
            Container(
              constraints: const BoxConstraints(minWidth: 20, minHeight: 20),
              padding: const EdgeInsets.symmetric(horizontal: 5),
              decoration: BoxDecoration(
                // Darker, not lighter as in the design, so that the white
                // on it stays readable.
                color: lit
                    ? const Color.fromRGBO(0, 0, 0, 0.18)
                    : palette.track,
                borderRadius: BorderRadius.circular(5),
              ),
              child: Center(
                widthFactor: 1,
                heightFactor: 1,
                child: Text(
                  keys,
                  style: Type.smallest.copyWith(
                    color: lit ? _white : palette.fg,
                  ),
                ),
              ),
            ),
          ],
        ],
      ),
    );
    if (onPress case final onPress?) {
      return Pressable(
        label: label ?? text,
        radius: radius,
        onPress: onPress,
        child: words,
      );
    }
    return Semantics(
      button: true,
      enabled: false,
      label: label ?? text,
      excludeSemantics: true,
      child: words,
    );
  }
}

const _white = Color(0xFFFFFFFF);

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
          duration: Motion.swap,
          curve: Motion.curve,
          builder: (context, t, child) => Opacity(
            opacity: t.clamp(0, 1),
            child: Transform.translate(
              offset: Offset(0, 6 * (1 - t)),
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
        color: palette.card,
        borderRadius: BorderRadius.circular(13),
        border: Border.all(color: palette.line),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          ShapeIcon(Shapes.folder, size: 13, color: palette.fg2),
          const SizedBox(width: 6),
          Flexible(
            child: Text(
              // May break after each folder, and not only at spaces.
              folder.replaceAll('/', '/\u200b'),
              semanticsLabel: 'In $folder',
              maxLines: 3,
              overflow: TextOverflow.ellipsis,
              style: Type.small.copyWith(color: palette.fg2),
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
    final color = away ? palette.amber : palette.green;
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
                color: palette.card,
                border: Border.all(color: color, width: 1.5),
              ),
              child: Center(
                child: ShapeIcon(
                  switch (store.kind) {
                    StoreKind.proton => Shapes.cloud,
                    StoreKind.localDisk => Shapes.disk,
                    _ => Shapes.devices,
                  },
                  size: 18,
                  color: palette.fg,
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
      top: 7,
      left: 7,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 1),
        decoration: BoxDecoration(
          color: palette.window,
          borderRadius: BorderRadius.circular(Corner.pill),
        ),
        child: Text(
          text,
          style: Type.smallest.copyWith(fontWeight: FontWeight.w600),
        ),
      ),
    );
  }
}
