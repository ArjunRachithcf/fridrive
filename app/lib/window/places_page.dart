import 'dart:math';

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/pressable.dart';
import '../look/stage.dart';
import '../look/surface.dart';
import '../look/tokens.dart';
import 'add_place.dart';
import 'cards.dart';
import 'costs.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'operations.dart' hide Stage;
import 'panel.dart' hide FieldBox;
import 'places.dart';
import 'section.dart';
import 'terraces.dart';
import 'work.dart';

/// Places: the alp with every Device and every other place with Copies, and
/// beside it the one that is open, with what can be done with it.
class PlacesPage extends StatefulWidget {
  const PlacesPage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
  });

  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<PlacesPage> createState() => _PlacesPageState();
}

class _PlacesPageState extends State<PlacesPage> {
  Work get _work => widget.work;

  final _open = GlobalKey();

  /// What the one open was called last, for when it is there no more.
  var _name = '';

  /// The one [_name] is of.
  String? _named;

  @override
  void initState() {
    super.initState();
    if (_all().every((p) => p.id != _work.place)) _openFirst();
  }

  @override
  void didUpdateWidget(PlacesPage old) {
    super.didUpdateWidget(old);
    if (_work.place == null) _openFirst();
  }

  /// Opens what matters most; none while there is no place.
  void _openFirst() {
    final all = _all();
    _work.place =
        (all.where((p) => p.tone == Tone.trouble).firstOrNull ??
                all.where(isShut).firstOrNull ??
                all.firstOrNull)
            ?.id;
  }

  /// From the foot of the alp.
  List<Place> _all() =>
      rising(places(widget.live, widget.now), Names(widget.live));

  void _pick(Place place) {
    setState(() => _work.place = place.id);
    SemanticsService.sendAnnouncement(
      View.of(context),
      '${nameOn(place, Names(widget.live))} is open',
      TextDirection.ltr,
    );
    WidgetsBinding.instance.addPostFrameCallback((_) => _toOpen());
  }

  /// Brings what is open on the screen, where it stands under the alp.
  void _toOpen() {
    final open = _open.currentContext?.findRenderObject();
    if (!mounted || open == null) return;
    final position = Scrollable.of(context).position;
    final view = RenderAbstractViewport.of(open);
    final top = view.getOffsetToReveal(open, 0).offset - 16;
    final end = view.getOffsetToReveal(open, 1).offset + 16;
    // To its end, but never past its start.
    final to = min(top, end).clamp(0.0, position.maxScrollExtent);
    if (position.pixels >= to && position.pixels <= max(top, end)) return;
    MediaQuery.disableAnimationsOf(context)
        ? position.jumpTo(to)
        : position.animateTo(to, duration: Motion.move, curve: Motion.out);
  }

  @override
  Widget build(BuildContext context) {
    final all = _all();
    final names = Names(widget.live);
    final open = all.where((p) => p.id == _work.place).firstOrNull;
    // A Device removed is known no more a moment before it is gone from here:
    // it keeps the name it had.
    final device = open?.device;
    if (open != null &&
        (_named != open.id || device == null || names.knows(device))) {
      _name = nameOn(open, names);
      _named = open.id;
    }
    final stage = _AlpStage(
      work: _work,
      live: widget.live,
      now: widget.now,
      places: all,
      onPick: _pick,
    );
    // Tab goes from the terrace that is open to what can be done with it, and
    // then on to the next terrace. So does a screen reader.
    final after = open == null ? -0.5 : all.indexOf(open) + 0.5;
    final beside = FocusTraversalOrder(
      key: _open,
      order: NumericFocusOrder(after),
      child: Semantics(
        container: true,
        explicitChildNodes: true,
        sortKey: OrdinalSortKey(after),
        child: ListenableBuilder(
          listenable: _work.operations,
          builder: (context, _) => open == null
              ? _Gone(_work.place == null ? null : _name)
              : _Open(open, work: _work, live: widget.live, now: widget.now),
        ),
      ),
    );
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 1400),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // Built only as it is laid out, it would come after the alp.
            FocusTraversalGroup(child: _head(context, all)),
            const SizedBox(height: 14),
            Semantics(
              container: true,
              explicitChildNodes: true,
              label: 'Your devices and the other places with copies',
              child: FocusTraversalGroup(
                policy: OrderedTraversalPolicy(
                  secondary: WidgetOrderTraversalPolicy(),
                ),
                child: LayoutBuilder(
                  builder: (context, room) =>
                      room.maxWidth <
                          MediaQuery.textScalerOf(context).scale(780)
                      ? Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [stage, const SizedBox(height: 16), beside],
                        )
                      : _Along(
                          position: Scrollable.of(context).position,
                          children: [stage, beside],
                        ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _head(BuildContext context, List<Place> all) {
    final devices = all.where((p) => p.store == null).length;
    final others = all.length - devices;
    final words = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Semantics(
          header: true,
          child: Text(Section.places.label, style: Type.title),
        ),
        Text(
          '${counted(devices, 'device')} and '
          '${others == 0 ? 'no other place' : counted(others, 'other place')} '
          'with copies. A disk or Proton Drive keeps copies even when every '
          'device is lost.',
          style: TextStyle(color: Look.of(context).palette.muted),
        ),
      ],
    );
    final buttons = Wrap(
      spacing: 12,
      runSpacing: 8,
      children: [
        WordButton('Let a device in', onPress: _work.letDeviceIn),
        WordButton(
          'Add a place for copies',
          main: true,
          onPress: () => _work.openPanel((_) => AddPlacePanel(_work)),
        ),
      ],
    );
    return LayoutBuilder(
      builder: (context, room) =>
          room.maxWidth < MediaQuery.textScalerOf(context).scale(700)
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [words, const SizedBox(height: 10), buttons],
            )
          : Row(
              children: [
                Expanded(child: words),
                const SizedBox(width: 16),
                buttons,
              ],
            ),
    );
  }
}

/// The alp in its scene, with the Devices that ask to join at its foot.
class _AlpStage extends StatelessWidget {
  const _AlpStage({
    required this.work,
    required this.live,
    required this.now,
    required this.places,
    required this.onPick,
  });
  final Work work;
  final Live live;
  final DateTime now;
  final List<Place> places;
  final void Function(Place) onPick;

  @override
  Widget build(BuildContext context) {
    final asks = live.status.asking(now);
    return LayoutBuilder(
      builder: (context, room) {
        final small = room.maxWidth < 480;
        // As far in as the lowest terrace.
        final inset = EdgeInsets.symmetric(horizontal: small ? 24 : 38);
        return Stage(
          open: !small,
          child: Container(
            constraints: const BoxConstraints(minHeight: 420),
            padding: small
                ? const EdgeInsets.fromLTRB(4, 14, 4, 22)
                : const EdgeInsets.fromLTRB(22, 22, 22, 28),
            child: Center(
              heightFactor: 1,
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 800),
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.end,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    PlacesAlp(
                      live: live,
                      places: places,
                      now: now,
                      open: work.place ?? '',
                      onPress: onPick,
                    ),
                    for (final (n, asking) in asks.indexed)
                      Padding(
                        padding: inset.copyWith(top: n == 0 ? 26 : 12),
                        child: FocusTraversalOrder(
                          order: NumericFocusOrder(places.length + 0.0),
                          child: Semantics(
                            container: true,
                            sortKey: OrdinalSortKey(places.length + 0.0 + n),
                            child: _Asking(
                              asking,
                              Names(live),
                              onAnswer: () => work.showJoin(asking),
                            ),
                          ),
                        ),
                      ),
                    Padding(
                      padding: inset.copyWith(top: 20),
                      child: Semantics(
                        container: true,
                        sortKey: OrdinalSortKey(
                          places.length + 0.0 + asks.length,
                        ),
                        child: Text(
                          [
                            'Filled: as it should be, with its lights out '
                                'while it is asleep. Hollow: FriDrive cannot '
                                'use it, and says why.',
                            if (asks.isNotEmpty) 'Dashed: it asks to join.',
                            'Dots in a cable: copies on their way in.',
                          ].join(' '),
                          style: Type.small,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}

/// A Device asking to join as a drive that is not there yet, with the way to
/// its question.
class _Asking extends StatelessWidget {
  const _Asking(this.asking, this.names, {required this.onAnswer});
  final JoinAsking asking;
  final Names names;
  final VoidCallback onAnswer;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final says = asksUntil(asking);
    return Pressable(
      label: 'Answer: ${asksToJoin(asking, names)}. $says.',
      radius: Corner.slab,
      onPress: onAnswer,
      child: Slab(
        face: SlabFace.dashed,
        padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 8),
        child: Row(
          children: [
            for (final gap in const [6.0, 12.0]) ...[
              DriveLight(color: palette.text, on: false),
              SizedBox(width: gap),
            ],
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    names.called(asking.device),
                    style: Type.heading.copyWith(fontSize: 17),
                  ),
                  Text(says, style: Type.small.copyWith(height: 1.3)),
                ],
              ),
            ),
            const SizedBox(width: 12),
            Text(
              'Answer',
              style: Type.strong.copyWith(
                color: palette.accentStrong,
                decoration: TextDecoration.underline,
                decorationColor: palette.accentStrong,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// What stands in place of one that was open, and was removed. Nothing else
/// takes its place, where a press may be meant for it.
class _Gone extends StatelessWidget {
  const _Gone(this.name);

  /// None where there was no place at all.
  final String? name;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return FieldBox(
      ground: palette.fieldMist,
      ink: palette.onFieldMist,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          BigLine(name ?? 'No places yet', small: _small),
          const SizedBox(height: 10),
          Text(
            name == null
                ? 'They show here once FriDrive says which there are.'
                : 'It is no longer in your library. Open another place to see '
                      'how it is.',
            style: const TextStyle(fontSize: 16),
          ),
        ],
      ),
    );
  }
}

/// Below this the name of a place is smaller. A field beside the alp has just
/// more in a window of the usual size, and its name is to lead there.
const _small = 300.0;

/// The place that is open, on a field in the tone of its kind: how it is, what
/// is wrong with it, and what can be done.
class _Open extends StatelessWidget {
  const _Open(
    this.place, {
    required this.work,
    required this.live,
    required this.now,
  });
  final Place place;
  final Work work;
  final Live live;
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    if (isShut(place)) {
      return DecoratedBox(
        decoration: BoxDecoration(
          color: palette.panelSolid,
          borderRadius: BorderRadius.circular(Corner.field),
          border: Border.all(color: palette.ink, width: 3),
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(28, 26, 28, 28),
          child: Builder(builder: _inside),
        ),
      );
    }
    final (ground, ink, loud) = switch (Height.of(place, live.self)) {
      Height.here => (palette.fieldInk, palette.onFieldInk, true),
      Height.device => (palette.fieldInk2, palette.onFieldInk2, true),
      Height.disk => (Palette.fieldBlue, Palette.onFieldBlue, true),
      Height.elsewhere => (palette.fieldPale, palette.onFieldPale, false),
    };
    return FieldBox(
      ground: ground,
      ink: ink,
      loud: loud,
      child: Builder(builder: _inside),
    );
  }

  Widget _inside(BuildContext context) {
    final names = Names(live);
    final here = Height.of(place, live.self) == Height.here;
    final trouble = [
      if (place.device case final key?) ...troubleWith(key, live.status, names),
      if (place.store case final store?)
        ...troubleIn(store, live.status, names, now)
      else if (here)
        for (final store in live.status.stores)
          if (store.kind == StoreKind.vault && store.device == null)
            ...troubleIn(store, live.status, names, now),
    ];
    final room = place.room;
    final facts = [
      if (room != null)
        ('Room', '${sized(room.free)} free of ${sized(room.total)}'),
      if (place.toMake > 0)
        ('To make', copies(place.toMake))
      else if (place.store != null)
        ('To make', 'Nothing'),
    ];
    final buttons = _buttons(names, here: here);
    const words = TextStyle(fontSize: 16);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        BigLine(nameOn(place, names), small: _small),
        const SizedBox(height: 6),
        Text(_what(names, here: here), style: words),
        SizedBox(height: trouble.isEmpty ? 14 : 12),
        for (final each in trouble)
          MergeSemantics(
            child: Callout(
              each.tone,
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(each.title, style: Type.strong),
                  for (final detail in each.details) Text(detail),
                ],
              ),
            ),
          ),
        Text(place.says, style: words),
        if (room != null) ...[
          const SizedBox(height: 14),
          SizedBox(
            height: 10,
            child: RoomBar(room, Look.of(context).palette.text),
          ),
        ],
        if (facts.isNotEmpty) const SizedBox(height: 10),
        for (final (what, how) in facts)
          MergeSemantics(
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 2),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  SizedBox(
                    width: MediaQuery.textScalerOf(context).scale(76),
                    child: Text(what, style: words),
                  ),
                  Expanded(
                    child: Text(
                      how,
                      style: words.copyWith(
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        if (buttons.isNotEmpty) ...[
          const SizedBox(height: 18),
          Wrap(spacing: 8, runSpacing: 8, children: buttons),
        ],
        if (here && names.others) ...[
          const SizedBox(height: 14),
          const Text(
            'This device is removed from another device of your library.',
            style: Type.small,
          ),
        ],
      ],
    );
  }

  /// What it is, and more to tell it from others by.
  String _what(Names names, {required bool here}) {
    final key = place.device;
    if (key == null) return kindOf(place, names) ?? 'Of a kind not known here';
    final entry = live.devices.where((d) => d.key == key).firstOrNull;
    return [
      if (here) 'This device',
      ?switch (entry?.platform) {
        'linux' => 'Linux',
        'macos' => 'Mac',
        final other => other,
      },
      'key ${shortKey(key)}',
    ].join(', ');
  }

  List<Widget> _buttons(Names names, {required bool here}) {
    // On a dark field these are in its ink, to be seen as buttons.
    final main =
        !isShut(place) && Height.of(place, live.self) != Height.elsewhere;
    final key = place.device;
    if (key != null) {
      final name = names.device(key);
      final busy = work.operations.busy(Operations.device(key));
      return [
        WordButton(
          'Rename',
          label: 'Rename $name',
          main: main,
          onPress: busy
              ? null
              : () => work.openPanel(
                  (live) => RenamePanel(key, name, work, live),
                ),
        ),
        if (!here)
          WordButton(
            'Remove for good…',
            label: 'Remove $name for good',
            main: main,
            onPress: busy ? null : () => _removeDevice(work, key),
          ),
      ];
    }
    final store = place.store;
    if (store == null) return const [];
    final name = names.store(store);
    final busy = work.operations.busy(Operations.store(store.id));
    return [
      if (store.failing?.kind == FailingKind.signedOut)
        WordButton(
          'Sign in…',
          label: 'Sign in to $name',
          main: true,
          onPress: () => work.openPanel((_) => ProtonPanel(work)),
        ),
      if (store.kind != StoreKind.other)
        WordButton(
          'Remove for good…',
          label: 'Remove $name for good',
          main: main,
          onPress: busy ? null : () => _removeStore(work, store.id),
        ),
    ];
  }
}

/// Asks to remove the Device [key], again if what it costs [changed].
void _removeDevice(Work work, String key, {bool changed = false}) =>
    work.confirm(changed: changed, (live) {
      final names = Names(live);
      final name = names.device(key);
      return Lasting(
        title: 'Remove $name for good?',
        lead:
            'Do this when it is lost, broken or given away. FriDrive stops '
            'there; the files on its own disk stay as they are. It can only '
            'come back by joining as a new device.',
        step: CostOf.device,
        id: key,
        still: (live) => live.devices.any((d) => d.key == key),
        costs: (cost) => [
          ...costsOf(cost, on: name),
          if (cost.stores.isNotEmpty)
            (Tone.trouble, unreached(cost.stores, names)),
          (
            Tone.trouble,
            'Removing it does not lock it out. It can still read the copies it '
                'already has, and any place it can still get at. If it was '
                'lost or stolen, end its session in your Proton account and '
                'keep your backup disks away from it.',
          ),
        ],
        toDoIt: 'remove $name',
        action: 'Remove $name',
        gone: 'It is not in your library any more.',
        take: (cost) => work.operations.removeDevice(
          key,
          name,
          cost,
          changed: () => _removeDevice(work, key, changed: true),
        ),
      );
    });

/// The same for the Store [id].
void _removeStore(Work work, String id, {bool changed = false}) => work.confirm(
  changed: changed,
  (live) {
    final store = live.status.stores.where((s) => s.id == id).firstOrNull;
    final name = store == null ? 'this place' : Names(live).store(store);
    return Lasting(
      title: 'Remove $name for good?',
      lead:
          'FriDrive puts no more copies there, and counts those there no '
          'longer. It deletes nothing: the files it put there stay until you '
          'delete them. The same folder can only be added again as a new '
          'place, without its copies.',
      step: CostOf.store,
      id: id,
      still: (live) => live.status.stores.any((s) => s.id == id),
      costs: (cost) => costsOf(
        cost,
        on: name,
        keeping: switch (store) {
          StoreStatus(deviceRemoved: true) =>
            'Add it on another device to keep them.',
          StoreStatus(kind: StoreKind.localDisk) => 'Connect it to keep them.',
          _ => 'Leave it as it is to keep them.',
        },
      ),
      toDoIt: 'remove $name',
      action: 'Remove it',
      gone: 'It is no place of your library any more.',
      take: (cost) => work.operations.removeStore(
        id,
        name,
        cost,
        changed: () => _removeStore(work, id, changed: true),
      ),
    );
  },
);

/// The alp, and beside it what is open there. Of an alp higher than the
/// window that goes along as the page is scrolled, so that it is seen from
/// every terrace.
class _Along extends MultiChildRenderObjectWidget {
  const _Along({required this.position, required super.children});

  /// How far the page is scrolled.
  final ScrollPosition position;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderAlong(position);

  @override
  void updateRenderObject(BuildContext context, _RenderAlong box) =>
      box.position = position;
}

class _Part extends ContainerBoxParentData<RenderBox> {}

class _RenderAlong extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, _Part>,
        RenderBoxContainerDefaultsMixin<RenderBox, _Part> {
  _RenderAlong(this._position);

  ScrollPosition _position;
  set position(ScrollPosition position) {
    if (position == _position) return;
    if (attached) {
      _position.removeListener(_moved);
      position.addListener(_moved);
    }
    _position = position;
    _moved();
  }

  void _moved() {
    // No less than the alp, it does not move.
    if (lastChild!.size.height >= size.height) return;
    markNeedsPaint();
    markNeedsSemanticsUpdate();
  }

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    _position.addListener(_moved);
  }

  @override
  void detach() {
    _position.removeListener(_moved);
    super.detach();
  }

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! _Part) child.parentData = _Part();
  }

  @override
  void performLayout() {
    const gap = 16.0;
    final width = constraints.maxWidth;
    final open = max(300.0, (width - gap) / 2.6);
    final alp = firstChild!, beside = lastChild!;
    alp.layout(
      BoxConstraints.tightFor(width: width - gap - open),
      parentUsesSize: true,
    );
    beside.layout(BoxConstraints.tightFor(width: open), parentUsesSize: true);
    (beside.parentData! as _Part).offset = Offset(width - open, 0);
    size = constraints.constrain(
      Size(width, max(alp.size.height, beside.size.height)),
    );
  }

  /// Where [child] is now.
  Offset _at(RenderBox child) {
    final at = (child.parentData! as _Part).offset;
    final room = size.height - child.size.height;
    if (child != lastChild || room <= 0 || !_position.hasPixels) return at;
    // What is higher than the window could else not be read to its end.
    if (child.size.height + 32 > _position.viewportDimension) return at;
    final top = RenderAbstractViewport.of(this).getOffsetToReveal(this, 0);
    return at + Offset(0, (_position.pixels - top.offset + 16).clamp(0, room));
  }

  @override
  void applyPaintTransform(RenderBox child, Matrix4 transform) {
    final at = _at(child);
    transform.translateByDouble(at.dx, at.dy, 0, 1);
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    context.paintChild(firstChild!, offset);
    context.paintChild(lastChild!, offset + _at(lastChild!));
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) =>
      [lastChild!, firstChild!].any(
        (child) => result.addWithPaintOffset(
          offset: _at(child),
          position: position,
          hitTest: (result, at) => child.hitTest(result, position: at),
        ),
      );
}
