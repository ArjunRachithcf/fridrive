/// What the Agent says, in plain sentences: each thing a person may want to
/// know or do, worded from its kind and data.
library;

import '../agent/link.dart';
import '../agent/wire.dart';
import 'section.dart';

/// How much something matters. Only [trouble] is alarming: data is at risk,
/// or something stays wrong until the person acts.
enum Tone {
  good,

  /// Neither good nor bad, or not known yet.
  quiet,

  /// Not as it should be, but it may well settle by itself.
  waiting,

  /// A question to the person, which nothing waits on.
  asks,
  trouble,
}

class Notice {
  const Notice(
    this.tone,
    this.title,
    this.details, {
    this.at,
    this.place,
    this.stands = 1,
  });

  final Tone tone;
  final String title;

  /// Why, and what to do.
  final List<String> details;

  /// Where the person can do something about it in this app.
  final Section? at;

  /// Which one, where that is a place, by its `Place.id`.
  final String? place;

  /// How many things it stands for.
  final int stands;
}

/// How many things [notices] say.
int things(Iterable<Notice> notices) =>
    notices.fold(0, (sum, notice) => sum + notice.stands);

/// [count] of [one], as `1 file` or `1,204 files`.
String counted(int count, String one) =>
    '${grouped(count)} ${count == 1 ? one : '${one}s'}';

/// [n] with its thousands apart.
String grouped(int n) => '$n'.replaceAllMapped(
  RegExp(r'\d(?=(\d{3})+$)'),
  (digit) => '${digit[0]},',
);

const _months = [
  'January',
  'February',
  'March',
  'April',
  'May',
  'June',
  'July',
  'August',
  'September',
  'October',
  'November',
  'December',
];

String day(int ms) {
  final date = DateTime.fromMillisecondsSinceEpoch(ms);
  return '${date.day} ${_months[date.month - 1]} ${date.year}';
}

/// The time of day of [ms], as `14:02`.
String clock(int ms) {
  final time = DateTime.fromMillisecondsSinceEpoch(ms);
  return '${time.hour.toString().padLeft(2, '0')}:'
      '${time.minute.toString().padLeft(2, '0')}';
}

/// The day of [ms] in a word or two, as `Today`, `3 Dec` or `14 Feb 2022`.
String shortDay(int ms, DateTime now) {
  final date = DateTime.fromMillisecondsSinceEpoch(ms);
  return _near(date, now) ??
      '${date.day} ${_months[date.month - 1].substring(0, 3)}'
          '${date.year == now.year ? '' : ' ${date.year}'}';
}

/// The day and time of [ms], as `Today 14:02` or `3 December 09:15`; to the
/// second if [exact].
String moment(int ms, DateTime now, {bool exact = false}) {
  final date = DateTime.fromMillisecondsSinceEpoch(ms);
  final day =
      _near(date, now) ??
      '${date.day} ${_months[date.month - 1]}'
          '${date.year == now.year ? '' : ' ${date.year}'}';
  final seconds = exact ? ':${'${date.second}'.padLeft(2, '0')}' : '';
  return '$day ${clock(ms)}$seconds';
}

/// The same in short, to stand large: `Today at 14:02`, or `3 Dec, 09:15`.
String shortMoment(int ms, DateTime now, {bool exact = false}) {
  final date = DateTime.fromMillisecondsSinceEpoch(ms);
  final seconds = exact ? ':${'${date.second}'.padLeft(2, '0')}' : '';
  return '${shortDay(ms, now)}${_near(date, now) == null ? ',' : ' at'} '
      '${clock(ms)}$seconds';
}

/// [when], as `Today 14:02`, in the middle of a sentence.
String mid(String when) => when[0].toLowerCase() + when.substring(1);

String? _near(DateTime date, DateTime now) =>
    // By the calendar, as a day can have 23 or 25 hours.
    switch (DateTime.utc(
      now.year,
      now.month,
      now.day,
    ).difference(DateTime.utc(date.year, date.month, date.day)).inDays) {
      0 => 'Today',
      1 => 'Yesterday',
      _ => null,
    };

/// How long ago [ms] was, as `5 minutes ago`, or its day when over a month.
String ago(int ms, DateTime now) {
  final past = now.difference(DateTime.fromMillisecondsSinceEpoch(ms));
  if (past.inMinutes < 1) return 'just now';
  if (past.inHours < 1) return '${counted(past.inMinutes, 'minute')} ago';
  if (past.inDays < 1) return '${counted(past.inHours, 'hour')} ago';
  if (past.inDays < 31) return '${counted(past.inDays, 'day')} ago';
  return 'on ${day(ms)}';
}

/// What this window calls Devices and Stores.
class Names {
  const Names(this._live);
  final Live _live;

  /// The key of this Device.
  String? get self => _live.self;

  /// Whether it is known what [key] is called.
  bool knows(String key) => _live.names.containsKey(key);

  /// Whether there are other Devices than this one.
  bool get others => _live.status.devices > 1;

  String device(String key) => switch (_live.names[key]) {
    null => 'device ${shortKey(key)}',
    // Two of a name are told apart.
    final name when _live.names.values.where((n) => n == name).length > 1 =>
      '$name (${shortKey(key)})',
    final name => name,
  };

  /// A Device by its own name alone, as a title.
  String called(String key) =>
      _live.names.containsKey(key) ? device(key) : capital(device(key));

  /// The Device a Version was saved on, at the start of a line.
  String savedOn(String key) =>
      key == _live.self ? 'This device' : capital(device(key));

  /// A Store that a Device gives up, in a sentence.
  String taken(TakenStore store) => switch (store.kind) {
    StoreKind.localDisk => 'the disk at ${store.folder!.display}',
    StoreKind.proton => 'the folder ${store.folder!.display} in Proton Drive',
    _ => 'a place this app does not know',
  };

  /// The Stores with these ids in a sentence, those this app knows nothing
  /// of left out; empty if none.
  String all(Set<String> ids) {
    final stores = [
      for (final store in _live.status.stores)
        if (ids.contains(store.id)) this.store(store),
    ];
    if (stores.length < 2) return stores.join();
    return '${stores.take(stores.length - 1).join(', ')} and ${stores.last}';
  }

  bool get _severalProton =>
      _live.status.stores.where((s) => s.kind == StoreKind.proton).length > 1;

  /// A Store in a sentence.
  String store(StoreStatus store) => switch ((store.kind, store.device)) {
    (StoreKind.vault, null) => 'this device',
    (StoreKind.vault, final other?) => device(other),
    (StoreKind.localDisk, null) => 'the disk at ${store.place}',
    (StoreKind.localDisk, final other?) =>
      'the disk at ${store.place} on ${device(other)}',
    (StoreKind.proton, _) when _severalProton =>
      'the folder ${store.place} in Proton Drive',
    (StoreKind.proton, _) => 'Proton Drive',
    (StoreKind.other, _) => 'a place this app does not know',
  };

  /// The place [store] is, by its `Place.id`: a Vault is its Device.
  String? place(StoreStatus store) =>
      store.kind == StoreKind.vault ? store.device ?? _live.self : store.id;

  /// A Store in a word or two.
  String shortStore(StoreStatus store) => switch (store.kind) {
    StoreKind.localDisk =>
      store.place!
          .split('/')
          .lastWhere((part) => part.isNotEmpty, orElse: () => '/'),
    StoreKind.proton when _severalProton => 'Proton Drive, ${store.place}',
    StoreKind.other => 'Another place',
    StoreKind.vault when store.device == null => 'This device',
    _ => this.store(store),
  };
}

/// [text] at the start of a line.
String capital(String text) => text[0].toUpperCase() + text.substring(1);

/// Everything there is to say of [live], what matters most first:
///
/// 1. a Device asking to join, as someone waits there now and the request
///    lapses in minutes;
/// 2. what is wrong with keeping this Device's files at all, as no Copy can
///    make up for a change never recorded;
/// 3. the Alerts, data at risk: what is lost or damaged first, then what
///    will be, then what is not copied;
/// 4. Devices whose changes are held back, a recovery to confirm;
/// 5. Stores away for less than a day, whose Copies still count, and Copies
///    that cannot be checked since a moment ago;
/// 6. questions, which nothing waits on.
///
/// Files short of the Rule are not here: they have a list of their own. What is
/// out of reach is, with what is lost, at once and not only with its Alert.
List<Notice> notices(Live live, DateTime now) {
  final status = live.status;
  final names = Names(live);
  final asks = status.asking(now);
  final problems = [
    for (final kind in ProblemKind.values)
      for (final problem in status.problems)
        if (problem.kind == kind) _problem(problem, names),
  ];
  // `status` lists only the first of them, those that only keep changing after
  // all others: with only such listed, the rest are too.
  final more = status.problemsTotal - status.problems.length;
  if (more > 0) {
    problems.add(
      Notice(
        problems.any((n) => n.tone == Tone.trouble)
            ? Tone.trouble
            : Tone.waiting,
        'and ${grouped(more)} more. Type “fri status --problems” in a terminal '
        'to see them all.',
        const [],
        stands: more,
      ),
    );
  }
  return [
    for (final asking in asks) _join(asking, names, several: asks.length > 1),
    ...problems.where((n) => n.tone == Tone.trouble),
    ?outOfReach(status, names),
    for (final alert in _gravest(status.alerts))
      if (alert.kind != AlertKind.noCopy || !_newestOutOfReach(status))
        _alert(alert, status, names, now),
    for (final sync in status.syncs)
      if (sync.heldBack case final why?) _heldBack(sync.device, why, names),
    if (status.takeover case final takeover?) _takeover(takeover, names),
    for (final store in status.stores)
      if (store.failing case final failing?
          when !status.alerts.any((a) => a.store == store.id && _away(a.kind)))
        Notice(
          Tone.waiting,
          failing.kind == FailingKind.unchecked
              ? 'FriDrive cannot check the copies on ${names.store(store)} now'
              : 'FriDrive cannot use ${names.store(store)} now',
          [
            'This began ${ago(failing.sinceMs, now)}. The copies already '
                'there still count.',
            remedy(failing, store),
          ],
          at: Section.places,
          place: names.place(store),
        ),
    for (final store in status.stores) ?_unchecked(store, status, names, now),
    ...problems.where((n) => n.tone != Tone.trouble),
    if (status.questions > 0)
      Notice(
        Tone.asks,
        status.questions == 1
            ? '1 question for you'
            : '${counted(status.questions, 'question')} for you',
        [
          'Two devices had different files under the same name. Both are kept '
              'until you say under Questions whether they are one file, and '
              'nothing waits on it.',
        ],
        at: Section.questions,
      ),
  ];
}

/// Whether [outOfReach] says what the Alert of it does, with the places too.
bool _newestOutOfReach(Status status) =>
    !status.ruleCatchingUp && (status.unreached?.newest ?? 0) > 0;

String _outOfReach(int count) =>
    '${counted(count, 'file')} ${count == 1 ? 'is' : 'are'} out of reach';

String _notByItself(int count) {
  final them = count == 1 ? 'it' : 'them';
  return 'No device of your library is known to reach a copy of $them, so '
      'FriDrive cannot copy $them now.';
}

/// What no Device reaches a Copy of, with what brings it back. None where that
/// is only Versions in the Trash or older ones that no place is known to hold:
/// it asks for nothing, as the Files have their newest.
Notice? outOfReach(Status status, Names names) {
  final unreached = status.unreached;
  if (unreached == null || status.ruleCatchingUp) return null;
  final Unreached(:newest, :newestTrashed, :files, :newestGone) = unreached;
  final held = unreached.versions - unreached.gone;
  if (newest == 0 && held == 0) return null;
  final places = [
    for (final held in unreached.stores)
      for (final store in status.stores)
        if (store.id == held.store) store,
  ];
  return Notice(
    Tone.trouble,
    newest > 0
        ? _outOfReach(newest)
        : newestTrashed > 0
        ? '${counted(newestTrashed, 'file')} in the Trash '
              '${newestTrashed == 1 ? 'is' : 'are'} out of reach'
        : 'Older versions of ${counted(files, 'file')} are out of reach',
    [
      _notByItself(newest),
      if (places.isNotEmpty)
        '${counted(held, 'saved version')} ${held == 1 ? 'is' : 'are'} still on '
            '${[for (final store in places) names.shortStore(store)].join(' and ')}. '
            '${places.map(addAgain).join(' ')}',
      if (newestGone > 0)
        '${places.isEmpty ? 'No place is known to hold a copy' : 'No place is '
                      'known to hold a copy of ${counted(newestGone, 'file')}'} that '
            'can still be read. ${_ifGone(status)}',
    ],
    at: places.isEmpty ? Section.files : Section.places,
    place: places.firstOrNull?.id,
  );
}

/// What may bring back what no place is known to hold.
String _ifGone(Status status) => [?mayStillHold(status), saveAgain].join(' ');

/// How a Device reaches [store] again, whose Device was removed.
String addAgain(StoreStatus store) => switch (store.kind) {
  StoreKind.proton =>
    'On a device of your library, add the folder ${store.place} in Proton '
        'Drive under Places.',
  _ => 'Connect it to a device of your library, and add it there under Places.',
};

/// That another Device may hold whole still what it let go of (ADR 0022, #406);
/// null in a library of one Device.
String? mayStillHold(Status status) => status.devices < 2
    ? null
    : 'A device that has been off or away since may still have one: start '
          'FriDrive there, and it counts again.';

const saveAgain =
    'If you still have such a file, save it again under its name in the folder '
    'it was in, and give FriDrive that folder if it does not have it.';

/// What is wrong between this Device and the one [key].
List<Notice> troubleWith(String key, Status status, Names names) => [
  for (final sync in status.syncs)
    if (sync.heldBack case final why? when sync.device == key)
      _heldBack(key, why, names, here: true),
  for (final problem in status.problems)
    if (problem.device == key) _problem(problem, names),
];

/// What is wrong with [store], beyond what [Place.says] of it, and what to do.
List<Notice> troubleIn(
  StoreStatus store,
  Status status,
  Names names,
  DateTime now,
) {
  final alerts = [
    for (final alert in _gravest(status.alerts))
      if (alert.store == store.id) alert,
  ];
  final alone = status.unreached?.stores
      .where((held) => held.store == store.id)
      .firstOrNull;
  return [
    if (alone != null)
      Notice(
        Tone.trouble,
        'No device reaches ${counted(alone.versions, 'saved version')} that '
        '${alone.versions == 1 ? 'is' : 'are'} here',
        [addAgain(store)],
      ),
    for (final alert in alerts) _alert(alert, status, names, now, here: true),
    // Signed out, it has the button to sign in beside it.
    if (store.failing case final failing?
        when failing.kind != FailingKind.signedOut &&
            !alerts.any((a) => _away(a.kind)))
      Notice(Tone.waiting, remedy(failing, store), const []),
    ?_unchecked(store, status, names, now),
  ];
}

/// The Copies in [store] that cannot be checked, until an Alert says so.
Notice? _unchecked(
  StoreStatus store,
  Status status,
  Names names,
  DateTime now,
) {
  final unchecked = store.unchecked;
  final alerted = status.alerts.any(
    (a) => a.kind == AlertKind.copiesUnchecked && a.store == store.id,
  );
  if (unchecked == null || alerted) return null;
  final (title, details) = _notChecked(
    unchecked.copies,
    names.store(store),
    ago(unchecked.sinceMs, now),
  );
  return Notice(
    Tone.waiting,
    title,
    details,
    at: Section.places,
    place: names.place(store),
  );
}

(String, List<String>) _notChecked(int count, String place, String since) {
  final (those, them) = count == 1
      ? ('this copy is', 'it')
      : ('these copies are', 'them');
  return (
    '${copies(count)} on $place cannot be checked',
    [
      'This began $since. The list of what another device put there is damaged '
          'or not complete, so FriDrive cannot tell whether $those still '
          'whole. It does not count $them until it can.',
      'If there is a copy in another place, FriDrive makes a new one from it '
          'after a day. Leave what is there as it is: it may still be good.',
      'If something was deleted from there, put it back, for example from the '
          'trash of Proton Drive: FriDrive may then be able to check again.',
      saveAgain,
    ],
  );
}

/// Whether an Alert of this kind says that its Store is not usable.
bool _away(AlertKind kind) => switch (kind) {
  AlertKind.storeFailing ||
  AlertKind.storeRetiring ||
  AlertKind.storeUnreached => true,
  _ => false,
};

/// The Alerts by how grave they are, and only the gravest of those that say
/// a Store cannot be used.
List<Alert> _gravest(List<Alert> alerts) {
  const order = [
    AlertKind.noCopy,
    AlertKind.vaultDamaged,
    AlertKind.storeUnreached,
    AlertKind.storeRetiring,
    AlertKind.storeFailing,
    AlertKind.copiesUnchecked,
    AlertKind.catalogCopyFailing,
    AlertKind.ruleUnmeetable,
    AlertKind.other,
  ];
  final said = <String?>{};
  return [
    for (final kind in order)
      for (final alert in alerts)
        if (alert.kind == kind && (!_away(kind) || said.add(alert.store)))
          alert,
  ];
}

Notice _join(JoinAsking asking, Names names, {required bool several}) =>
    Notice(Tone.asks, asksToJoin(asking, names), [
      if (several) onlyYourOwn,
      'Compare the code it shows under Questions, and let it in there or turn '
          'it away.',
      if (asking.untilMs > 0) 'It asks until ${clock(asking.untilMs)}.',
    ], at: Section.questions);

/// What a Device that asks to join wants.
String asksToJoin(JoinAsking asking, Names names) => switch ((
  asking.recovered,
  asking.replaces,
)) {
  (true, _) => 'A device that recovered your library asks to be let in',
  (_, null) => 'A device asks to join your library',
  (_, final old?) => 'A device asks to join in place of ${names.device(old)}',
};

/// How long [asking] asks still.
String asksUntil(JoinAsking asking) => asking.untilMs > 0
    ? 'Asks to join, until ${clock(asking.untilMs)}'
    : 'Asks to join';

const onlyYourOwn =
    'More than one device asks now. Only let in one that you are setting up '
    'yourself.';

Notice _takeover(Takeover takeover, Names names) => Notice(
  takeover.devices.isEmpty ? Tone.asks : Tone.waiting,
  'The recovery waits for you to confirm it',
  [
    if (takeover.devices.isNotEmpty)
      'Copies on ${takeover.devices.map(names.device).join(', ')} still '
          'count, though they may be gone. Your files may have fewer copies '
          'than shown.',
    'Until then this device only reads some of the places with your copies, '
        'as your other devices may still run.',
    'If none of them runs any more, type “fri approve ${takeover.code}” in a '
        'terminal here. If one does, “fri status” says what to do there.',
  ],
);

/// Of [troubleWith] and [troubleIn] if [here], so that it does not lead to
/// where it is shown.
Notice _heldBack(String key, HeldBack why, Names names, {bool here = false}) {
  final device = names.device(key);
  return Notice(
    Tone.trouble,
    'Changes from $device are not taken in',
    switch (why) {
      HeldBack.unreadable => [
        'It runs a newer FriDrive than this device. Update FriDrive here.',
      ],
      HeldBack.reused => [
        'Its record of your files went back in time, as after restoring a '
            'backup. It has to join again as a new device.',
        '${here ? 'L' : 'Under Places, l'}et a device in, and type “fri '
            'join” with the ticket there. It then asks here to take its old '
            'place.',
      ],
      HeldBack.ahead => [
        'They are dated more than an hour ahead of this device. Check the '
            'clock on both.',
      ],
      HeldBack.other => ['Update FriDrive here to see why.'],
    },
    at: Section.places,
    place: key,
  );
}

/// [path] as a terminal takes it, whatever its bytes.
String typed(WirePath path) {
  // Neither an option, nor somebody's home.
  final text = path.display.startsWith('-')
      ? './${path.display}'
      : path.display;
  if (path.isText && !text.contains(RegExp(r'[\x00-\x1f\x7f]'))) {
    return RegExp(r'^[\w./+@%:,-][\w./~+@%:,=-]*$').hasMatch(text)
        ? text
        : "'${text.replaceAll("'", r"'\''")}'";
  }
  final bytes = [
    for (final byte in path.bytes)
      byte < 0x20 || byte > 0x7e || byte == 0x27 || byte == 0x5c
          ? '\\x${byte.toRadixString(16).padLeft(2, '0')}'
          : String.fromCharCode(byte),
  ].join();
  return "\$'${bytes.startsWith('-') ? './' : ''}$bytes'";
}

/// Why a Store cannot be used, in a few words.
String whyAway(Failing failing) => switch (failing.kind) {
  FailingKind.notThere => 'It is not there',
  FailingKind.anotherStore => 'Another FriDrive folder is in its place',
  FailingKind.takesNoWrites => 'FriDrive may not write there',
  FailingKind.full => 'It is full',
  FailingKind.signedOut => 'It is signed out',
  FailingKind.unreachable => 'It cannot be reached',
  FailingKind.unchecked => 'Its copies cannot be checked',
  FailingKind.other => 'It cannot be used',
};

/// What to do about a Store that cannot be used.
String remedy(Failing failing, StoreStatus store, {bool here = false}) {
  final disk = store.kind == StoreKind.localDisk;
  return switch (failing.kind) {
    FailingKind.notThere when disk =>
      'Connect the disk. FriDrive then copies what is missing by itself.',
    FailingKind.notThere =>
      'FriDrive’s folder is not there. If you moved or deleted it, put it '
          'back.',
    FailingKind.anotherStore =>
      'Another FriDrive folder is in its place. Connect the right disk, or '
          'put the right folder back.',
    FailingKind.takesNoWrites =>
      'FriDrive may not write there. Check that the disk is not read-only, '
          'and that you may write to it.',
    FailingKind.full => 'It is full. Free some space there.',
    FailingKind.signedOut =>
      'Proton Drive is signed out. Sign in ${here ? 'here' : 'under Places'}.',
    FailingKind.unreachable =>
      'It cannot be reached. FriDrive tries again by itself.',
    FailingKind.unchecked =>
      'FriDrive cannot read a list of files there. New copies are still put '
          'there, and FriDrive tries again by itself.',
    FailingKind.other =>
      'FriDrive tries again by itself. It got this answer: '
          '${failing.why}',
  };
}

Notice _alert(
  Alert alert,
  Status status,
  Names names,
  DateTime now, {
  bool here = false,
}) {
  final store = status.stores.where((s) => s.id == alert.store).firstOrNull;
  final place = store == null ? 'a place with copies' : names.store(store);
  final toDo = switch (store?.failing) {
    final failing? => remedy(failing, store!, here: here),
    null => null,
  };
  final since = ago(alert.sinceMs, now);
  final (title, details) = switch (alert.kind) {
    AlertKind.vaultDamaged => (
      'Some copies on this device are damaged',
      [
        '${counted(alert.lost ?? 0, 'saved version')} can no longer be read '
            'whole here. FriDrive copies again what has a whole copy '
            'elsewhere.',
        alert.unmended
            ? 'No other place holds the damaged parts, so FriDrive cannot '
                  'repair them. The disk of this device may be failing.'
            : 'Connect your disks and wake your other devices: FriDrive '
                  'repairs them from one that holds them.',
      ],
    ),
    AlertKind.storeUnreached => (
      'The only copy of ${counted(alert.onlyCopies ?? 0, 'saved version')} '
          'is on $place',
      [
        'It was last reached $since. Once FriDrive reaches it again, they '
            'are safe.',
        toDo ?? 'Connect it to keep them.',
        'Only if it is gone for good, remove it '
            '${here ? 'here' : 'under Places'}: they are lost with it.',
      ],
    ),
    AlertKind.storeRetiring => (
      switch (alert.retireMs) {
        final ms? =>
          'FriDrive gives up on $place on ${day(ms)} at the earliest',
        null => 'FriDrive soon gives up on $place',
      },
      [
        'It was last reached $since. If FriDrive reaches it before then, it '
            'is kept.',
        toDo ?? 'Connect it to keep it.',
        'If it is gone for good, FriDrive makes its copies again in other '
            'places, but only of what has another copy.',
      ],
    ),
    AlertKind.storeFailing => (
      store?.failing?.kind == FailingKind.unchecked
          ? 'The copies on $place cannot be checked'
          : 'New copies cannot be put on $place',
      ['This began $since. The copies already there still count.', ?toDo],
    ),
    AlertKind.catalogCopyFailing => (
      'New copies on $place do not count yet',
      [
        'FriDrive cannot write its list of files there; this began $since. '
            'Without the list, those copies cannot be read if this device is '
            'lost.',
        'Check that there is room, and that FriDrive may write there.',
      ],
    ),
    AlertKind.copiesUnchecked => _notChecked(
      alert.unchecked ?? store?.unchecked?.copies ?? 0,
      place,
      since,
    ),
    AlertKind.noCopy => (
      _outOfReach(alert.files ?? 0),
      [
        _notByItself(alert.files ?? 0),
        if (alert.leftBehind > 0)
          'A place whose device was removed still holds a copy of '
              '${counted(alert.leftBehind, 'file')}. Under Places you see how '
              'to add it again.',
        if (alert.leftBehind < (alert.files ?? 0)) _ifGone(status),
      ],
    ),
    AlertKind.ruleUnmeetable => (
      'Your files need more places for their copies',
      [
        if (status.rule case final rule?) ruleInWords(rule),
        for (final need in status.unmeetable?.needs ?? const <Need>[])
          'It takes ${needed(need)}.',
        'Under Rules you can add it, or ask for less.',
      ],
    ),
    AlertKind.other => (alert.what, ['${alert.why}.']),
  };
  return Notice(
    Tone.trouble,
    title,
    details,
    at: switch (alert.kind) {
      AlertKind.ruleUnmeetable => Section.rules,
      AlertKind.noCopy when alert.leftBehind > 0 => Section.places,
      AlertKind.noCopy => Section.files,
      _ => store == null ? null : Section.places,
    },
    place: store == null ? null : names.place(store),
  );
}

/// The Rule, as `Each file should have 2 copies, on 2 kinds of storage, 1 of
/// them in another location.`
String ruleInWords(Rule rule) =>
    '${['Each file should have ${copies(rule.copies)}', if (rule.media > 1) 'on ${rule.media} kinds of storage', if (rule.offsite > 0) '${rule.offsite} of them in another location'].join(', ')}.';

String copies(int count) => count == 1 ? '1 copy' : '${grouped(count)} copies';

/// What the places lack, as `1 more place in another location`.
String needed(Need need) => switch (need.kind) {
  NeedKind.offsite => '${counted(need.more, 'more place')} in another location',
  NeedKind.media when need.of.every((of) => of == Media.other) =>
    '${counted(need.more, 'more kind')} of storage',
  NeedKind.media =>
    '${counted(need.more, 'more kind')} of storage: '
        '${[for (final media in need.of) ?switch (media) {
            Media.deviceDisk => 'another device',
            Media.externalDisk => 'an external disk',
            Media.cloud => 'the cloud',
            Media.other => null,
          }].join(' or ')}',
  NeedKind.stores => '${counted(need.more, 'more place')} of any kind',
  NeedKind.other => 'something this app does not know: update it to see what',
};

Notice _problem(Problem problem, Names names) {
  final path = problem.path?.display;
  final device = switch (problem.device) {
    final key? => names.device(key),
    null => 'another device',
  };
  final (title, details) = switch (problem.kind) {
    ProblemKind.watcherStopped => (
      'FriDrive no longer notices changes to your files',
      ['Restart this device, so that it starts afresh.'],
    ),
    ProblemKind.cannotWatch => (
      path == null
          ? 'FriDrive cannot notice changes to your files'
          : 'FriDrive cannot notice changes in $path',
      [
        'New changes are not kept meanwhile. FriDrive tries again by itself.',
        if (path == null)
          'Too many programs may be watching files: closing some can help.',
      ],
    ),
    ProblemKind.folderMissing => (
      'The folder $path is missing',
      [
        'Its files are still in your library, but changes are not kept.',
        'If it is on a disk, connect it. Once the right folder is back, type '
            '“fri add${problem.path == null ? '' : ' ${typed(problem.path!)}'}” '
            'in a terminal.',
      ],
    ),
    ProblemKind.cannotList => (
      'The folder $path cannot be opened',
      ['Its files are not kept. Check that you may open it.'],
    ),
    ProblemKind.cannotRecord => (
      'The file $path cannot be kept',
      ['Check that you may open it, and that this device has room.'],
    ),
    ProblemKind.keepsChanging => (
      '$path keeps changing',
      ['FriDrive keeps it once it stays the same for a moment.'],
    ),
    ProblemKind.removedBy => (
      'This device was removed from your library, says $device',
      [
        'If so, FriDrive stops here once it has seen that itself. This device '
            'can then join again as a new one.',
      ],
    ),
    ProblemKind.takeoverUnreadable => (
      'A file of the recovery cannot be read',
      [
        if (path != null) 'Leave $path where it is for now.',
        '“fri status” in a terminal says what to do, step by step.',
      ],
    ),
    ProblemKind.notApprovedBy => (
      'This device and $device do not share changes',
      [
        'Since this device recovered your library, $device does not know it. '
            'Do not remove $device while it still runs.',
        '“fri status” in a terminal says how to bring them together.',
      ],
    ),
    ProblemKind.other => ('Something is wrong on this device', [problem.what]),
  };
  return Notice(
    problem.kind == ProblemKind.keepsChanging ? Tone.waiting : Tone.trouble,
    title,
    details,
    at: problem.device == null ? null : Section.places,
    place: problem.device,
  );
}
