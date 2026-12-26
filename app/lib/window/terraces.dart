/// The places as the terraces of an alp, and the herd as the Files on their
/// way to their Copies.
library;

import 'dart:math';

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/alp.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'places.dart';
import 'status_line.dart';

/// The places with Copies as they stand on the alp, from its foot: this
/// Device, the others, the disks, and what is in another location.
List<Place> rising(List<Place> places, Names names) => [
  for (final height in Height.values)
    for (final place in places)
      if (Height.of(place, names.self) == height) place,
];

/// How far up a place stands, by what it is.
enum Height {
  here,
  device,
  disk,
  elsewhere;

  /// That of [place], where [self] is this Device.
  static Height of(Place place, String? self) => switch (place) {
    Place(device: final key?) => key == self ? here : device,
    Place(store: null) => here,
    Place(store: StoreStatus(kind: StoreKind.localDisk)) => disk,
    _ => elsewhere,
  };
}

/// The alp of [places], with the herd where the Files of [live] are. Each
/// terrace leads to [onPress]. Under Places one is [open], and each says too
/// what it is.
///
/// A screen reader hears them from the foot, as Tab goes, by a sort key: what
/// it stands in is to be a node of its own, whose others have one too.
class PlacesAlp extends StatefulWidget {
  const PlacesAlp({
    super.key,
    required this.live,
    required this.places,
    required this.now,
    this.open,
    required this.onPress,
  });

  final Live live;

  /// Those shown, from the foot.
  final List<Place> places;
  final DateTime now;

  /// The [Place.id] of the one open.
  final String? open;
  final void Function(Place) onPress;

  @override
  State<PlacesAlp> createState() => _PlacesAlpState();
}

class _PlacesAlpState extends State<PlacesAlp> {
  /// The most Files that were short since all had their Copies: what the herd
  /// set out with.
  var _setOut = 0;

  @override
  void initState() {
    super.initState();
    _count();
  }

  @override
  void didUpdateWidget(PlacesAlp old) {
    super.didUpdateWidget(old);
    _count();
  }

  void _count() {
    final short = widget.live.status.filesShort;
    _setOut = short == 0 ? 0 : max(_setOut, short);
  }

  Herd _herd() {
    final status = widget.live.status;
    final short = status.filesShort;
    final cows = min(5, max(status.files, short));
    // What no Device reaches is on no way home.
    final out = status.ruleCatchingUp ? 0 : status.unreached?.newest ?? 0;
    if ((short > 0 || out > 0) && !status.ruleCatchingUp) {
      return Herd(
        cows,
        climbed: short == 0 ? 0 : 1 - short / _setOut,
        says: [
          if (short > 0) '${grouped(short)} ${Way.of(status).words}',
          if (out > 0) '${grouped(out)} out of reach',
        ].join(', '),
        wrong: out > 0,
      );
    }
    if (cows > 0 && _newestAreHome(status)) {
      return Herd.home(cows, says: 'Newest versions home');
    }
    return cows == 0 || !haveTheirCopies(status)
        ? Herd(cows)
        : Herd.home(cows, says: 'All home');
  }

  @override
  Widget build(BuildContext context) {
    final tall = Alp.tall(widget.places.length);
    final names = Names(widget.live);
    return Alp(
      herd: _herd(),
      terraces: [
        for (final (n, place) in widget.places.indexed)
          Terrace(
            FocusTraversalOrder(
              key: ValueKey(place.id),
              order: NumericFocusOrder(n.toDouble()),
              child: Semantics(
                container: true,
                sortKey: OrdinalSortKey(n.toDouble()),
                child: _Slab(
                  place,
                  names,
                  widget.now,
                  tall: tall,
                  open: switch (widget.open) {
                    final open? => place.id == open,
                    null => null,
                  },
                  onPress: () => widget.onPress(place),
                ),
              ),
            ),
            open: !isShut(place),
            waits: place.toMake > 0 && place.usable,
            flows: place.moving && place.toMake > 0,
          ),
      ],
    );
  }
}

/// How the Files short of Copies get on. The Agent says how many there are and
/// how many Copies each Store waits for, not which File waits for which Store.
enum Way {
  /// Every Store that is to get Copies can.
  going('on their way'),

  /// Some cannot, or it is not planned yet where the Copies go.
  waiting('waiting'),

  /// None can, or no copying would help.
  held('held up');

  const Way(this.words);
  final String words;

  static Way of(Status status) {
    final due = status.stores.where((s) => s.copiesToPut > 0);
    final shut = due.where((s) => s.failing != null).length;
    if (status.unmeetable != null) return held;
    if (due.isEmpty) return waiting;
    return shut == 0
        ? going
        : shut == due.length
        ? held
        : waiting;
  }
}

/// Whether it is known that every File has the Copies the Rule asks for.
bool haveTheirCopies(Status status) =>
    _nothingWaits(status) && status.unreached == null;

/// The same of the newest Version of each, while older ones are out of reach.
bool _newestAreHome(Status status) =>
    _nothingWaits(status) && status.unreached?.newest == 0;

bool _nothingWaits(Status status) =>
    status.rule != null &&
    status.filesShort == 0 &&
    !status.ruleCatchingUp &&
    !status.copiesUnsure;

/// Whether it is not as it should be that FriDrive cannot use it now. One
/// asleep is.
bool isShut(Place place) => !place.usable && place.tone != Tone.quiet;

/// What [place] is called on its terrace.
String nameOn(Place place, Names names) => switch (place.device) {
  final key? when key != names.self || names.knows(key) => names.called(key),
  _ => place.name,
};

/// What [place] is, in a few words; null where that is not known.
String? kindOf(Place place, Names names) =>
    switch ((Height.of(place, names.self), place.store?.kind)) {
      (Height.here, _) => 'This device',
      (Height.device, _) => 'A device',
      (Height.disk, _) => 'A disk',
      (_, StoreKind.proton) => 'In another location',
      _ => null,
    };

class _Slab extends StatelessWidget {
  const _Slab(
    this.place,
    this.names,
    this.now, {
    required this.tall,
    required this.open,
    required this.onPress,
  });

  final Place place;
  final Names names;
  final DateTime now;
  final bool tall;

  /// Whether it is the one open; null where none is opened.
  final bool? open;
  final VoidCallback onPress;

  String get _name => nameOn(place, names);

  /// Why it is shut, if it is, and what else there is to say in few words.
  (String?, String) get _says {
    if (isShut(place)) {
      return (
        capital(place.short),
        switch (place.store?.failing) {
          final failing? => _since(failing.sinceMs),
          null => '',
        },
      );
    }
    final says = switch (place) {
      Place(toMake: > 0) => capital(place.short),
      Place(:final device?) when device == names.self => 'This device',
      Place(device: _?) => place.says.replaceFirst(RegExp(r'\.$'), ''),
      _ => capital(place.short),
    };
    final kind = open == null ? null : kindOf(place, names);
    return (
      null,
      [
        // Its own name may say so already.
        if (kind != null && kind != says && kind != _name) kind,
        says,
      ].join(' · '),
    );
  }

  String _since(int ms) {
    final day = shortDay(ms, now);
    return 'since ${day == 'Today'
        ? clock(ms)
        : day == 'Yesterday'
        ? 'yesterday'
        : day}';
  }

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final shut = isShut(place);
    final color = shut ? palette.text : palette.onSlab;
    final quiet = Type.small.copyWith(
      height: 1.3,
      color: shut ? palette.muted : palette.onSlabMuted,
    );
    final (why, says) = _says;
    final room = place.room;
    final words = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          _name,
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
          style: Type.heading.copyWith(fontSize: tall ? 15 : 17, color: color),
        ),
        if (why != null)
          Text.rich(
            TextSpan(
              children: [
                WidgetSpan(
                  alignment: PlaceholderAlignment.middle,
                  child: Padding(
                    padding: const EdgeInsets.only(right: 5),
                    // The text makes what is in it larger itself.
                    child: MediaQuery.withNoTextScaling(
                      child: ToneMark(place.tone, size: 14),
                    ),
                  ),
                ),
                TextSpan(
                  text: why,
                  style: TextStyle(
                    color: place.tone == Tone.trouble ? palette.bad : color,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (says.isNotEmpty) TextSpan(text: ' · $says'),
              ],
            ),
            style: quiet,
          )
        else
          Text(says, style: quiet),
      ],
    );
    return Pressable(
      label: [
        _name,
        place.says,
        if (place.toMake > 0) '${copies(place.toMake)} to make.',
        if (room != null) '${sized(room.free)} free of ${sized(room.total)}.',
        if (open == null) 'Shows it under Places.',
      ].join('. ').replaceAll('..', '.'),
      selected: open,
      radius: Corner.slab,
      lifts: true,
      onPress: onPress,
      child: CustomPaint(
        foregroundPainter: open == true ? _OpenRing(palette.accent) : null,
        child: Slab(
          face: shut ? SlabFace.hollow : SlabFace.filled,
          padding: EdgeInsets.symmetric(horizontal: 18, vertical: tall ? 3 : 7),
          child: LayoutBuilder(
            builder: (context, box) {
              final scale = MediaQuery.textScalerOf(context).scale(1);
              final wide = box.maxWidth > 230 * scale;
              return ConstrainedBox(
                constraints: BoxConstraints(minHeight: tall ? 40 : 48),
                child: Row(
                  children: [
                    for (final second in const [false, true]) ...[
                      if (second) const SizedBox(width: 6),
                      DriveLight(
                        color: second && place.toMake > 0 && place.usable
                            ? palette.slabLight
                            : color,
                        on: place.usable,
                        shines: second && place.toMake > 0 && place.usable,
                      ),
                    ],
                    const SizedBox(width: 12),
                    Expanded(
                      child: wide || room == null
                          ? words
                          : Column(
                              mainAxisSize: MainAxisSize.min,
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                words,
                                Text(
                                  '${sized(room.free)} free',
                                  style: quiet.copyWith(color: color),
                                ),
                              ],
                            ),
                    ),
                    if (wide && room != null) ...[
                      const SizedBox(width: 12),
                      _Room(
                        free: room.free,
                        total: room.total,
                        color: color,
                        width: box.maxWidth > 264 ? 84 : 56,
                      ),
                    ],
                    if (box.maxWidth > 400 * scale) ...[
                      const SizedBox(width: 14),
                      CustomPaint(
                        size: const Size(28, 18),
                        painter: _Vents(color.withValues(alpha: 0.22)),
                      ),
                    ],
                  ],
                ),
              );
            },
          ),
        ),
      ),
    );
  }
}

/// The ring around the place that is open, outside that of the focus.
class _OpenRing extends CustomPainter {
  const _OpenRing(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) => canvas.drawRRect(
    RRect.fromRectAndRadius(
      (Offset.zero & size).inflate(6.5),
      const Radius.circular(Corner.slab + 6.5),
    ),
    stroke(color, 3),
  );

  @override
  bool shouldRepaint(_OpenRing old) => color != old.color;
}

/// One of the two lights of a drive: out when FriDrive cannot use it.
class DriveLight extends StatelessWidget {
  const DriveLight({
    super.key,
    required this.color,
    required this.on,
    this.shines = false,
  });
  final Color color;
  final bool on;
  final bool shines;

  @override
  Widget build(BuildContext context) => AnimatedContainer(
    duration: MediaQuery.disableAnimationsOf(context)
        ? Duration.zero
        : Motion.settle,
    curve: Motion.out,
    width: 9,
    height: 9,
    decoration: BoxDecoration(
      shape: BoxShape.circle,
      color: on ? color : color.withValues(alpha: 0),
      border: on ? null : Border.all(color: color, width: 2),
      boxShadow: [
        if (shines) BoxShadow(color: color, blurRadius: 10, spreadRadius: 1),
      ],
    ),
  );
}

/// How much room is left, and a bar of what is used.
class _Room extends StatelessWidget {
  const _Room({
    required this.free,
    required this.total,
    required this.color,
    required this.width,
  });
  final int free;
  final int total;
  final Color color;
  final double width;

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.end,
    children: [
      Text(
        '${sized(free)} free',
        style: Type.small.copyWith(
          color: color,
          height: 1.3,
          fontFeatures: const [FontFeature.tabularFigures()],
        ),
      ),
      const SizedBox(height: 5),
      SizedBox(
        width: width,
        height: 4,
        child: RoomBar((free: free, total: total), color),
      ),
    ],
  );
}

/// How much of a disk is used, as a bar.
class RoomBar extends StatelessWidget {
  const RoomBar(this.room, this.color, {super.key});
  final ({int free, int total}) room;
  final Color color;

  @override
  Widget build(BuildContext context) => CustomPaint(
    painter: _Meter(
      room.total == 0 ? 0 : (1 - room.free / room.total).clamp(0, 1).toDouble(),
      color,
    ),
  );
}

class _Meter extends CustomPainter {
  const _Meter(this.used, this.color);
  final double used;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    void bar(double width, Color color) => canvas.drawRRect(
      RRect.fromLTRBR(
        0,
        0,
        width,
        size.height,
        Radius.circular(size.height / 2),
      ),
      Paint()..color = color,
    );
    bar(size.width, color.withValues(alpha: 0.26));
    bar(size.width * used, color);
  }

  @override
  bool shouldRepaint(_Meter old) => used != old.used || color != old.color;
}

class _Vents extends CustomPainter {
  const _Vents(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    for (var n = 0; n < 4; n++) {
      canvas.drawRRect(
        RRect.fromLTRBR(
          n * 8,
          0,
          n * 8 + 4,
          size.height,
          const Radius.circular(2),
        ),
        Paint()..color = color,
      );
    }
  }

  @override
  bool shouldRepaint(_Vents old) => color != old.color;
}
