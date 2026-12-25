import 'dart:async';

import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../look/glass.dart';
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'add_place.dart';
import 'devices_map.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'operations.dart';
import 'panel.dart';
import 'place_row.dart';
import 'places.dart';
import 'review.dart' show settling;
import 'section.dart';
import 'this_week.dart' show Beside, PageCard;
import 'work.dart';

/// Devices: how each is, which asks to join, and the way to let one in, to
/// rename one and to remove one; and the other places that hold Copies.
class DevicesPage extends StatefulWidget {
  const DevicesPage({
    super.key,
    required this.work,
    required this.live,
    required this.now,
  });

  final Work work;
  final Live live;
  final DateTime now;

  @override
  State<DevicesPage> createState() => _DevicesPageState();
}

class _DevicesPageState extends State<DevicesPage> {
  Work get _work => widget.work;

  /// Runs while the Devices asking just changed: a press meant for one then
  /// lets in no other that took its place.
  late Timer _settling = Timer(settling, _settled);
  void _settled() => setState(() {});

  /// The invite shown, and what became of the one before. Its ticket is a
  /// secret, and is kept nowhere else.
  Invite? _invite;
  String? _over;
  var _inviting = false;

  /// The request a press on came too soon for, by its Device and code.
  (String, String)? _tooSoon;

  /// Whether the ticket is on the clipboard.
  var _copied = false;

  /// Runs while an invite is shown. By the clock, as a computer that sleeps
  /// stops a timer.
  Timer? _lapsing;

  @override
  void initState() {
    super.initState();
    _work.agent.addListener(_follow);
  }

  @override
  void didUpdateWidget(DevicesPage old) {
    super.didUpdateWidget(old);
    final asked = _asked(old.live);
    final asks = _asked(widget.live);
    if (asks.length == asked.length && asks.containsAll(asked)) return;
    _settling.cancel();
    _settling = Timer(settling, _settled);
    if (_invite case final invite?
        when widget.live.status.joinsAsked.any((a) => a.invite == invite.id)) {
      _drop('A device asks with this ticket now.');
    }
  }

  static Set<(String, String, String?)> _asked(Live live) => {
    for (final each in live.status.joinsAsked)
      (each.device, each.code, each.replaces),
  };

  @override
  void dispose() {
    _work.agent.removeListener(_follow);
    _settling.cancel();
    _lapsing?.cancel();
    super.dispose();
  }

  /// An Agent that stopped knows its invites no more.
  void _follow() {
    if (_work.agent.value is! Live && _invite != null) {
      setState(() => _drop('FriDrive restarted, so the ticket holds no more.'));
    }
  }

  void _drop(String? over) {
    _lapsing?.cancel();
    _invite = null;
    _over = over;
    _copied = false;
    if (over != null) _say(over);
  }

  void _say(String words) => SemanticsService.sendAnnouncement(
    View.of(context),
    words,
    TextDirection.ltr,
  );

  Future<void> _letIn() async {
    if (_invite != null) return _say('A ticket is shown already');
    if (_inviting) return;
    setState(() {
      _inviting = true;
      _over = null;
    });
    Invite? invite;
    try {
      invite = await _work.calls.invite();
    } on AgentFailure {
      // Said below, and never with what came: it may hold a ticket.
    }
    if (!mounted) return;
    setState(() {
      _inviting = false;
      if (invite == null) {
        _drop('FriDrive made no ticket. Try again in a moment.');
        return;
      }
      _invite = invite;
      _lapsing = Timer.periodic(const Duration(seconds: 1), (_) {
        if (_work.clock().millisecondsSinceEpoch >= _invite!.untilMs) {
          setState(() => _drop('The ticket holds no more.'));
        }
      });
      _say('A ticket for another device is shown');
    });
  }

  Future<void> _copy() async {
    final invite = _invite;
    if (invite == null) return;
    try {
      await Clipboard.setData(ClipboardData(text: invite.ticket));
    } on PlatformException {
      return _say('The ticket could not be copied');
    }
    if (!mounted || _invite != invite) return;
    setState(() => _copied = true);
    _say('The ticket is on the clipboard');
  }

  void _hide() {
    final until = clock(_invite!.untilMs);
    setState(
      () => _drop(
        'The ticket is hidden, and still holds until $until or until a device '
        'joined with it.',
      ),
    );
  }

  /// Whether a press on what [asking] shows is one meant for what was there
  /// before; if so, that is said.
  bool _early(JoinAsking asking) {
    final early = _settling.isActive;
    setState(() => _tooSoon = early ? (asking.device, asking.code) : null);
    if (early) _say(_Asks.tooSoonWords);
    return early;
  }

  void _approve(JoinAsking asking) {
    if (_early(asking)) return;
    if (asking.replaces == null && !asking.recovered) {
      _work.operations.approve(asking);
    } else {
      _confirmJoin(asking);
    }
  }

  void _refuse(JoinAsking asking) {
    if (_early(asking)) return;
    _work.operations.refuse(asking);
  }

  void _confirmJoin(JoinAsking asking, {bool changed = false}) {
    final names = Names(widget.live);
    final old = asking.replaces;
    final on = old == null ? null : names.device(old);
    late final Lasting step;
    step = Lasting(
      title: old == null
          ? 'Let in a device that takes over places?'
          : 'Let in a device in place of ${names.device(old)}?',
      lead: [
        'Only if the new device shows the code ${asking.code}.',
        if (old != null)
          '${capital(names.device(old))} is removed from your library for '
              'good. It can only come back by joining as a new device.'
        else
          'It recovered your library from its copies.',
      ].join(' '),
      step: CostOf.joining,
      id: asking.device,
      still: (live) => live.status.joinsAsked.any(
        (a) => a.device == asking.device && a.code == asking.code,
      ),
      costs: (cost) => [
        ..._costs(cost, on: on),
        if (cost.stores.isNotEmpty)
          (
            Tone.trouble,
            old == null
                ? 'This device puts no more copies in '
                      '${_all(cost.stores, names)}: the other one takes over '
                      'from here once they synced.'
                : _unreached(cost.stores, names),
          )
        else if (old == null)
          (Tone.good, 'This device gives up none of its places.'),
        if (on != null)
          (
            Tone.quiet,
            '${capital(on)} is removed only once the new device holds your '
                'library, which can take a minute. If what it costs is '
                'something else by then, you are told.',
          ),
      ],
      toDoIt: 'let it in',
      action: 'Let it in',
      gone:
          'This device asks no more. It was let in or turned away elsewhere, '
          'or stopped asking.',
      take: (cost) => _work.operations.approve(
        asking,
        cost: cost,
        costs: (cost) => [
          for (final (_, words) in _costs(cost, on: on)) words,
          if (cost.stores.isNotEmpty) _unreached(cost.stores, names),
        ],
        changed: () => _work.confirm(step, changed: true),
      ),
    );
    _work.confirm(step, changed: changed);
  }

  void _remove(String key) {
    final names = Names(widget.live);
    final name = names.device(key);
    late final Lasting step;
    step = Lasting(
      title: 'Remove $name for good?',
      lead:
          'Do this when it is lost, broken or given away. FriDrive stops '
          'there; the files on its own disk stay as they are. It can only '
          'come back by joining as a new device.',
      step: CostOf.device,
      id: key,
      still: (live) => live.devices.any((d) => d.key == key),
      costs: (cost) => [
        ..._costs(cost, on: name),
        if (cost.stores.isNotEmpty)
          (Tone.trouble, _unreached(cost.stores, names)),
        (
          Tone.trouble,
          'Removing it does not lock it out. It can still read the copies it '
              'already has, and any place it can still get at. If it was lost '
              'or stolen, end its session in your Proton account and keep '
              'your backup disks away from it.',
        ),
      ],
      toDoIt: 'remove it',
      action: 'Remove $name',
      gone: '${capital(name)} is not in your library any more.',
      take: (cost) => _work.operations.removeDevice(
        key,
        name,
        cost,
        changed: () => _work.confirm(step, changed: true),
      ),
    );
    _work.confirm(step);
  }

  void _removeStore(StoreStatus store) {
    final name = Names(widget.live).store(store);
    late final Lasting step;
    step = Lasting(
      title: 'Remove $name for good?',
      lead:
          'FriDrive puts no more copies there, and counts those there no '
          'longer. It deletes nothing: the files it put there stay until you '
          'delete them. The same folder can only be added again as a new '
          'place, without its copies.',
      step: CostOf.store,
      id: store.id,
      still: (live) => live.status.stores.any((s) => s.id == store.id),
      costs: (cost) => _costs(
        cost,
        on: name,
        keeping: store.deviceRemoved
            ? 'Add it on another device to keep them.'
            : store.kind == StoreKind.localDisk
            ? 'Connect it to keep them.'
            : 'Leave it as it is to keep them.',
      ),
      toDoIt: 'remove it',
      action: 'Remove it',
      gone: '${capital(name)} is no place of your library any more.',
      take: (cost) => _work.operations.removeStore(
        store.id,
        name,
        cost,
        changed: () => _work.confirm(step, changed: true),
      ),
    );
    _work.confirm(step);
  }

  static String _all(List<TakenStore> stores, Names names) =>
      stores.map(names.taken).join(', ');

  static String _unreached(List<TakenStore> stores, Names names) =>
      'No device reaches ${_all(stores, names)} then. The copies there do not '
      'count until you add ${stores.length == 1 ? 'it' : 'each'} on another '
      'one.';

  /// What [cost] says of Copies, those lost being [on] a Device or a Store,
  /// and how [keeping] the only ones goes, where they need not be lost.
  static List<Say> _costs(
    Cost cost, {
    required String? on,
    String? keeping,
  }) => [
    if (cost.versionsLost > 0) ...[
      (
        Tone.trouble,
        '${counted(cost.versionsLost, 'saved version')} of '
            '${counted(cost.filesLost, 'file')} '
            '${cost.versionsLost == 1 ? 'is' : 'are'} lost: the only copy is '
            'on $on.',
      ),
      if (keeping != null)
        (Tone.trouble, '$keeping Remove it only if it is gone for good.'),
    ],
    if (cost.copies > 0)
      (
        Tone.quiet,
        '${copies(cost.copies)} on $on no longer '
            '${cost.copies == 1 ? 'counts' : 'count'}.',
      )
    else if (on != null)
      (Tone.good, 'No copy counted now is on $on.'),
    if (cost.unmeetable)
      (
        Tone.trouble,
        'The places left cannot hold as many copies as your files should '
            'have.',
      ),
    if (cost.filesShort > 0)
      (
        Tone.waiting,
        '${counted(cost.filesShort, 'more file')} '
            '${cost.filesShort == 1 ? 'has' : 'have'} too few copies then'
            '${cost.unmeetable ? '.' : ', until FriDrive has made them again in '
                      'other places.'}',
      ),
  ];

  @override
  Widget build(BuildContext context) {
    final all = places(widget.live, widget.now);
    final asks = widget.live.status.joinsAsked;
    const gap = SizedBox(height: 16);
    return ListenableBuilder(
      listenable: _work.operations,
      builder: (context, _) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Wrap(
            alignment: WrapAlignment.spaceBetween,
            crossAxisAlignment: WrapCrossAlignment.center,
            spacing: 10,
            runSpacing: 8,
            children: [
              Semantics(
                header: true,
                child: Text(Section.devices.label, style: Type.title),
              ),
              WordButton(
                _inviting ? 'Making a ticket…' : 'Let a device in',
                height: 32,
                radius: Corner.pill,
                main: true,
                // Keeps the focus, and makes no second ticket.
                early: _inviting || _invite != null,
                onPress: _letIn,
              ),
            ],
          ),
          for (final asking in asks) ...[
            gap,
            _Asks(
              asking,
              Names(widget.live),
              key: ValueKey((asking.device, asking.code)),
              several: asks.length > 1,
              early: _settling.isActive,
              tooSoon: _tooSoon == (asking.device, asking.code),
              busy: _work.operations.busy(Operations.device(asking.device)),
              onApprove: () => _approve(asking),
              onRefuse: () => _refuse(asking),
            ),
          ],
          if (_invite != null || _over != null) ...[
            gap,
            _Ticket(
              _invite,
              over: _over,
              copied: _copied,
              onCopy: _copy,
              onHide: _hide,
              onDone: () => setState(() => _drop(null)),
            ),
          ],
          DevicesMap(widget.live, all),
          gap,
          Beside(
            first: PageCard(
              title: 'Your devices',
              children: [for (final device in _devices(all)) _row(device)],
            ),
            second: PageCard(
              title: 'Other places with copies',
              children: [
                for (final place in all)
                  if (place.store != null) _storeRow(place),
                if (all.every((p) => p.store == null))
                  Text(
                    'A disk or Proton Drive keeps copies even when every '
                    'device is lost.',
                    style: Type.note.copyWith(
                      color: Look.of(context).palette.fg2,
                    ),
                  ),
                Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: [
                    WordButton(
                      'Add a disk…',
                      height: 32,
                      radius: Corner.pill,
                      onPress: () =>
                          _work.openPanel((live) => DiskPanel(_work, live)),
                    ),
                    WordButton(
                      'Add Proton Drive…',
                      height: 32,
                      radius: Corner.pill,
                      onPress: () => _work.openPanel(
                        (_) => ProtonPanel(_work, adds: true),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _row(_Device device) {
    final names = Names(widget.live);
    final key = device.key;
    final here = key == widget.live.self;
    final name = names.device(key);
    final busy = _work.operations.busy(Operations.device(key));
    return PlaceRow(
      icon: Shapes.devices,
      name: names.called(key),
      what: [
        if (here) 'This device',
        ?switch (device.entry?.platform) {
          'linux' => 'Linux',
          'macos' => 'Mac',
          final other => other,
        },
        'key ${shortKey(key)}',
      ].join(', '),
      place: device.place,
      trouble: troubleWith(key, widget.live.status, names),
      buttons: [
        WordButton(
          'Rename',
          label: 'Rename $name',
          height: 28,
          radius: Corner.pill,
          onPress: busy
              ? null
              : () => _work.openPanel((_) => RenamePanel(key, name, _work)),
        ),
        if (!here)
          WordButton(
            'Remove…',
            label: 'Remove $name',
            height: 28,
            radius: Corner.pill,
            onPress: busy ? null : () => _remove(key),
          ),
      ],
    );
  }

  Widget _storeRow(Place place) {
    final names = Names(widget.live);
    final store = place.store!;
    final name = names.store(store);
    final busy = _work.operations.busy(Operations.store(store.id));
    return PlaceRow(
      icon: store.kind == StoreKind.localDisk ? Shapes.disk : Shapes.cloud,
      name: place.name,
      place: place,
      trouble: troubleIn(store, widget.live.status, names, widget.now),
      buttons: [
        if (store.failing?.kind == FailingKind.signedOut)
          WordButton(
            'Sign in…',
            label: 'Sign in to $name',
            height: 28,
            radius: Corner.pill,
            main: true,
            onPress: () => _work.openPanel((_) => ProtonPanel(_work)),
          ),
        if (store.kind != StoreKind.other)
          WordButton(
            'Remove…',
            label: 'Remove $name',
            height: 28,
            radius: Corner.pill,
            onPress: busy ? null : () => _removeStore(store),
          ),
      ],
    );
  }

  /// This one first.
  List<_Device> _devices(List<Place> all) {
    final known = {for (final d in widget.live.devices) d.key: d};
    final devices = [
      for (final place in all)
        if (place.device case final key?) _Device(key, known[key], place),
    ];
    final self = widget.live.self;
    return [
      ...devices.where((d) => d.key == self),
      ...devices.where((d) => d.key != self),
    ];
  }
}

class _Device {
  const _Device(this.key, this.entry, this.place);
  final String key;
  final DeviceEntry? entry;
  final Place place;
}

const _white = Color(0xFFFFFFFF);

/// A Device asking to join, beside the code it shows.
class _Asks extends StatelessWidget {
  const _Asks(
    this.asking,
    this.names, {
    super.key,
    required this.several,
    required this.early,
    required this.tooSoon,
    required this.busy,
    required this.onApprove,
    required this.onRefuse,
  });

  final JoinAsking asking;
  final Names names;
  final bool several;
  final bool early;

  /// Whether it was pressed too soon.
  final bool tooSoon;
  final bool busy;
  final VoidCallback onApprove;
  final VoidCallback onRefuse;

  static const tooSoonWords =
      'Nothing was done, as this came up only just then. Look at the code, '
      'then press again.';

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final code = asking.code;
    final lasts = asking.replaces != null || asking.recovered;
    return SlideIn(
      child: CustomPaint(
        painter: Halo(palette.accentSoft, radius: 22, width: 4),
        child: Glass(
          radius: 22,
          padding: const EdgeInsets.symmetric(vertical: 16, horizontal: 18),
          child: LayoutBuilder(
            builder: (context, room) {
              final words = Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    '${asksToJoin(asking, names)}. Does it show this code?',
                    style: const TextStyle(fontWeight: FontWeight.w700),
                  ),
                  const SizedBox(height: 8),
                  Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 11,
                      vertical: 4,
                    ),
                    decoration: BoxDecoration(
                      color: palette.card,
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(color: palette.line),
                    ),
                    child: Text(
                      code,
                      semanticsLabel: 'Code ${code.split('').join(' ')}',
                      style: const TextStyle(
                        fontSize: 18,
                        fontWeight: FontWeight.w600,
                        fontFeatures: [FontFeature.tabularFigures()],
                      ),
                    ),
                  ),
                  const SizedBox(height: 8),
                  for (final (line, grave) in [
                    if (asking.replaces case final old?)
                      (
                        'Letting it in removes ${names.device(old)} from your '
                            'library for good. This cannot be undone.',
                        true,
                      )
                    else if (asking.recovered)
                      (
                        'Letting it in hands over to it the places it '
                            'recovered from. This cannot be undone.',
                        true,
                      ),
                    if (several) (onlyYourOwn, false),
                    (
                      'It has no name here yet. Its key starts with '
                          '${shortKey(asking.device)}.',
                      false,
                    ),
                    (
                      'If you are not setting one up yourself, or the codes '
                          'differ, turn it away.',
                      false,
                    ),
                    if (asking.untilMs > 0)
                      ('It asks until ${clock(asking.untilMs)}.', false),
                  ])
                    Text(
                      line,
                      style: Type.note.copyWith(
                        color: grave ? palette.red : palette.fg2,
                        fontWeight: grave ? FontWeight.w600 : null,
                      ),
                    ),
                  if (tooSoon)
                    Text(
                      tooSoonWords,
                      style: Type.note.copyWith(
                        color: palette.amber,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                ],
              );
              final buttons = Wrap(
                spacing: 8,
                runSpacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  WordButton(
                    'Turn away',
                    label: 'Turn away the device with the code $code',
                    height: 36,
                    radius: Corner.pill,
                    early: early,
                    onPress: busy ? null : onRefuse,
                  ),
                  WordButton(
                    lasts ? 'Approve…' : 'Approve',
                    label: 'Approve the device with the code $code',
                    height: 36,
                    radius: Corner.pill,
                    main: true,
                    early: early,
                    onPress: busy ? null : onApprove,
                  ),
                ],
              );
              final icon = IconSquare(
                Shapes.devices,
                size: 40,
                color: palette.accentBg,
                ink: _white,
              );
              return room.maxWidth < MediaQuery.textScalerOf(context).scale(560)
                  ? Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [words, const SizedBox(height: 12), buttons],
                    )
                  : Row(
                      children: [
                        icon,
                        const SizedBox(width: 16),
                        Expanded(child: words),
                        const SizedBox(width: 16),
                        buttons,
                      ],
                    );
            },
          ),
        ),
      ),
    );
  }
}

/// The ticket of an invite, or why there is none any more.
class _Ticket extends StatelessWidget {
  const _Ticket(
    this.invite, {
    required this.over,
    required this.copied,
    required this.onCopy,
    required this.onHide,
    required this.onDone,
  });

  final Invite? invite;
  final String? over;
  final bool copied;
  final VoidCallback onCopy;
  final VoidCallback onHide;
  final VoidCallback onDone;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    final quiet = Type.note.copyWith(color: palette.fg2);
    final invite = this.invite;
    return SlideIn(
      child: Glass(
        radius: 22,
        padding: const EdgeInsets.symmetric(vertical: 16, horizontal: 18),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: invite == null
              ? [
                  Text(over!, style: Type.strong),
                  const SizedBox(height: 10),
                  Align(
                    alignment: Alignment.centerLeft,
                    child: WordButton('Close', onPress: onDone),
                  ),
                ]
              : [
                  Semantics(
                    header: true,
                    child: const Text(
                      'Let a device in',
                      style: TextStyle(fontWeight: FontWeight.w700),
                    ),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    'On the new device, type “fri join” in a terminal, then '
                    'this ticket. It then asks here, with a code to compare.',
                    style: quiet,
                  ),
                  const SizedBox(height: 10),
                  Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: palette.card,
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(color: palette.line),
                    ),
                    child: Text(
                      invite.ticket,
                      semanticsLabel: 'The ticket: ${invite.ticket}',
                      style: Type.note.copyWith(
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    ),
                  ),
                  const SizedBox(height: 10),
                  Text(
                    'It holds until ${clock(invite.untilMs)}, for one device. '
                    'It is a secret until then: whoever has it can ask to '
                    'join, so show it only to who sets the device up.',
                    style: quiet,
                  ),
                  if (copied)
                    Text(
                      'It is on the clipboard now. Other programs can read it '
                      'there until something else is copied.',
                      style: quiet.copyWith(
                        color: palette.amber,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  const SizedBox(height: 10),
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: [
                      WordButton(
                        copied ? 'Copy again' : 'Copy the ticket',
                        height: 32,
                        onPress: onCopy,
                      ),
                      WordButton('Hide it', height: 32, onPress: onHide),
                    ],
                  ),
                ],
        ),
      ),
    );
  }
}
