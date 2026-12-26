/// Where the Copies of a File would go: it as a sheet, and a cable to every
/// place that would hold one.
library;

import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/shapes.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'places.dart';
import 'status_line.dart';
import 'terraces.dart';

class RulePicture extends StatelessWidget {
  const RulePicture(this.effect, this.live, this.now, {super.key});

  /// What the Agent says the Rule shown does; none while it did not, and then
  /// no place is said to hold any.
  final RuleEffect? effect;
  final Live live;
  final DateTime now;

  /// The most places shown that would hold none.
  static const _most = 5;

  @override
  Widget build(BuildContext context) {
    final names = Names(live);
    final holding = {
      for (final store in live.status.stores)
        if (effect?.stores.contains(store.id) ?? false) names.place(store),
    };
    bool holds(Place place) => holding.contains(place.id);
    // The highest of the alp first.
    final all = rising(places(live, now), names).reversed.toList();
    final others = all.where((place) => !holds(place));
    final fits = others.take(_most - holding.length.clamp(0, _most)).toSet();
    final shown = [
      for (final place in all)
        if (holds(place) || fits.contains(place)) place,
    ];
    final more = all.length - shown.length;
    final lacks = effect?.unmeetable != null;
    final would = [
      for (final place in shown)
        if (holds(place)) nameOn(place, names),
    ];
    return Semantics(
      container: true,
      image: true,
      label: [
        effect == null
            ? 'It is not known yet where the copies of a file would go'
            : 'A file saved on this device would have '
                  '${would.isEmpty ? 'no copy' : 'a copy on ${would.join(', ')}'}',
        if (lacks) 'Your places cannot hold all of them yet',
      ].join('. '),
      excludeSemantics: true,
      child: LayoutBuilder(
        builder: (context, room) {
          final small = room.maxWidth < 420;
          final ends = [
            for (final place in shown) holds(place),
            // Its row is kept free, so that nothing moves when it comes.
            lacks,
          ];
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              IntrinsicHeight(
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Center(
                      child: Sheet(
                        WirePath.fromJson('Each file'),
                        width: small ? 84 : 128,
                        says: small ? 'saved here' : 'saved on this device',
                        written: true,
                      ),
                    ),
                    Expanded(flex: 2, child: _Cables(ends, lastGoes: true)),
                    Expanded(
                      flex: small ? 5 : 3,
                      child: Column(
                        children: [
                          for (final place in shown)
                            _row(_Target.of(place, names, holds: holds(place))),
                          _row(
                            _Fading(
                              shown: lacks,
                              child: const _Target(
                                'A place to add',
                                'Your places lack it',
                                face: SlabFace.dashed,
                              ),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
              if (more > 0)
                Text(
                  'and ${counted(more, 'more place')}',
                  textAlign: TextAlign.right,
                  style: Type.small,
                ),
            ],
          );
        },
      ),
    );
  }

  /// All as high as the highest, so that each cable ends at the middle of its
  /// own.
  static Widget _row(Widget child) => Expanded(
    child: Padding(
      padding: const EdgeInsets.symmetric(vertical: 5),
      child: Center(child: child),
    ),
  );
}

/// [child] while it is [shown], coming and going softly.
class _Fading extends StatelessWidget {
  const _Fading({required this.shown, required this.child});
  final bool shown;
  final Widget child;

  @override
  Widget build(BuildContext context) => AnimatedOpacity(
    opacity: shown ? 1 : 0,
    duration: MediaQuery.disableAnimationsOf(context)
        ? Duration.zero
        : Motion.settle,
    curve: Motion.out,
    child: child,
  );
}

/// The cables from the sheet to its places, one under the other: whole where
/// it [holds] a Copy, and else a few dots. Where the [lastGoes], it shows none.
class _Cables extends StatelessWidget {
  const _Cables(this.holds, {required this.lastGoes});
  final List<bool> holds;
  final bool lastGoes;

  @override
  Widget build(BuildContext context) {
    final ink = Look.of(context).palette.ink;
    return Stack(
      fit: StackFit.expand,
      children: [
        // Those that are whole over the others.
        for (final whole in const [false, true])
          for (final (n, on) in holds.indexed)
            if (whole || !lastGoes || n < holds.length - 1)
              _Fading(
                shown: on == whole,
                child: CustomPaint(
                  painter: _Cable(n, holds.length, ink, whole: whole),
                ),
              ),
      ],
    );
  }
}

class _Cable extends CustomPainter {
  const _Cable(this.at, this.of, this.ink, {required this.whole});
  final int at;
  final int of;
  final Color ink;
  final bool whole;

  @override
  void paint(Canvas canvas, Size size) {
    final from = size.height / 2;
    final to = (at + 0.5) / of * size.height;
    final line = Path()
      ..moveTo(0, from)
      ..cubicTo(size.width * 0.55, from, size.width * 0.45, to, size.width, to);
    canvas.drawPath(
      whole ? line : dashed(line, 3, 9),
      stroke(whole ? ink : ink.withValues(alpha: 0.3), 5),
    );
  }

  @override
  bool shouldRepaint(_Cable old) =>
      at != old.at || of != old.of || ink != old.ink || whole != old.whole;
}

/// A place that a cable leads to: a drive where it holds a Copy, and else only
/// its place among the others.
class _Target extends StatelessWidget {
  const _Target(this.name, this.says, {required this.face, this.tone});

  factory _Target.of(Place place, Names names, {required bool holds}) {
    final name = nameOn(place, names);
    final kind = kindOf(place, names);
    final shut = isShut(place);
    return _Target(
      name,
      shut
          ? capital(place.short)
          : kind == null || kind == name
          ? ''
          : kind,
      face: !holds
          ? null
          : shut
          ? SlabFace.hollow
          : SlabFace.filled,
      tone: shut ? place.tone : null,
    );
  }

  final String name;
  final String says;

  /// None where it would hold no Copy.
  final SlabFace? face;

  /// That of a place that cannot be used now.
  final Tone? tone;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final filled = face == SlabFace.filled;
    final color = filled
        ? palette.onSlab
        : face == null
        ? palette.muted
        : palette.text;
    final words = Row(
      children: [
        for (final gap in const [6.0, 12.0]) ...[
          DriveLight(color: color, on: filled),
          SizedBox(width: gap),
        ],
        Expanded(
          child: Column(
            mainAxisAlignment: MainAxisAlignment.center,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                name,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: Type.heading.copyWith(fontSize: 17, color: color),
              ),
              if (says.isNotEmpty)
                Row(
                  children: [
                    if (tone case final tone?) ...[
                      ToneMark(tone, size: 13),
                      const SizedBox(width: 5),
                    ],
                    Flexible(
                      child: Text(
                        says,
                        style: Type.small.copyWith(
                          height: 1.3,
                          color: filled ? palette.onSlabMuted : color,
                        ),
                      ),
                    ),
                  ],
                ),
            ],
          ),
        ),
      ],
    );
    const inside = EdgeInsets.symmetric(horizontal: 18, vertical: 6);
    final box = ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 40),
      child: words,
    );
    final still = MediaQuery.disableAnimationsOf(context);
    return AnimatedScale(
      scale: face == null ? 0.97 : 1,
      duration: still ? Duration.zero : Motion.settle,
      curve: Motion.spring,
      child: switch (face) {
        final face? => Slab(face: face, padding: inside, child: box),
        null => DecoratedBox(
          decoration: BoxDecoration(
            color: palette.hover,
            borderRadius: BorderRadius.circular(Corner.slab),
            border: Look.of(context).plain
                ? Border.all(color: palette.edge)
                : null,
          ),
          child: Padding(padding: inside, child: box),
        ),
      },
    );
  }
}
