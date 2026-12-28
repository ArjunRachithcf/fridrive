/// The parts of the socket protocol the app reads, as `fridrive_protocol`
/// (`crates/protocol/src/lib.rs`) writes them. That file says what each means.
///
/// `test/agent/in_step_test.dart` checks the constants and enums here against
/// it. An enum's names are the Rust ones; a name from a newer Agent reads as
/// `other`.
library;

import 'dart:convert';
import 'dart:typed_data';

const protocolVersion = 19;
const oldestProtocol = 19;

/// The longest request or reply line either side accepts, in bytes.
const maxLine = 1 << 20;

/// The versions of the protocol this app speaks.
const ours = ProtocolRange(oldestProtocol, protocolVersion);

typedef Json = Map<String, Object?>;

/// A reply that does not have the shape the protocol gives it.
Never _wrong(String what) => throw FormatException('no $what');

T _need<T>(Json json, String key) {
  final value = json[key];
  return value is T ? value : _wrong(key);
}

List<T> _list<T>(Json json, String key, T Function(Json) read) => [
  for (final item in json[key] as List? ?? const [])
    read(item is Json ? item : _wrong('object in $key')),
];

final _capital = RegExp('[A-Z]');

/// How the protocol writes the name of an enum's value.
String wireName(Enum value) => value.name.replaceAllMapped(
  _capital,
  (letter) => '_${letter[0]!.toLowerCase()}',
);

T _named<T extends Enum>(List<T> values, Object? name, T other) =>
    values.firstWhere((v) => wireName(v) == name, orElse: () => other);

/// A path, kept as it came so it can be handed back: one that is not UTF-8
/// comes as an object holding its bytes (ADR 0026, point 17).
class WirePath {
  const WirePath._(this.json, this.display);

  factory WirePath.fromJson(Object? json) => switch (json) {
    final String path => WirePath._(path, path),
    // These two keys only: a path is acted on, so one with a key this app
    // cannot read is refused.
    {'display': final String display, 'bytes': final String _}
        when (json as Map).length == 2 =>
      WirePath._(json, display),
    _ => _wrong('path'),
  };

  factory WirePath.fromBytes(List<int> bytes) {
    try {
      return WirePath.fromJson(utf8.decode(bytes));
    } on FormatException {
      return WirePath._({
        'display': utf8.decode(bytes, allowMalformed: true),
        'bytes': base64.encode(bytes),
      }, utf8.decode(bytes, allowMalformed: true));
    }
  }

  /// What a call that takes this path is given.
  final Object json;

  /// The path itself.
  Uint8List get bytes => switch (json) {
    {'bytes': final String bytes} => base64.decode(bytes),
    _ => utf8.encode(display),
  };

  /// Whether [display] is the path, whole.
  bool get isText => json is String;

  /// For showing only: a byte that is not UTF-8 is U+FFFD.
  final String display;
}

class ProtocolRange {
  const ProtocolRange(this.min, this.max);

  factory ProtocolRange.fromJson(Json json) =>
      ProtocolRange(_need(json, 'min'), _need(json, 'max'));

  final int min;
  final int max;

  bool contains(int version) => min <= version && version <= max;

  Json toJson() => {'min': min, 'max': max};

  @override
  String toString() => min == max ? 'protocol $min' : 'protocols $min to $max';
}

/// Which side to update when the two share no version.
enum Update { agent, client, other }

/// Which case an error is, of the many its code covers.
enum Reason {
  notJson,
  notJsonRpc,
  tooLong,
  unknownMethod,
  badParams,
  badCursor,
  needsPaging,
  noLibrary,
  libraryExists,
  notAbsolute,
  cannotOpen,
  notAFolder,
  ownStorage,
  overlapsStore,
  overlapsWatchedFolder,
  noSuchFolder,
  sameDisk,
  retiredStore,
  storeOfAnotherDevice,
  storeNotHereYet,
  otherLibraryStore,
  storeNotThere,
  takesNoWrites,
  storeFull,
  storeUnusable,
  signedOut,
  signInFailed,
  alreadyExists,
  namesNoFile,
  cannotWrite,
  badRule,
  badOldChunkWait,
  noSuchDevice,
  removesItself,
  badName,
  ambiguous,
  tooShort,
  noSuchStore,
  vaultNotRetired,
  onlyCopies,
  noSuchQuestion,
  noSuchFile,
  noSuchVersion,
  notInWatchedFolder,
  notTheListedFile,
  fileNotThere,
  notOnDevice,
  beingWritten,
  folderSkipped,
  watchedFolderMissing,
  diskMissing,
  changedMeanwhile,
  changedSince,
  notAFile,
  unreachable,
  noSuchJoinRequest,
  noJoinRequestOut,
  alreadyTypedBack,
  takeoverUnreadable,
  alreadyAsked,
  replacesNone,
  replacesDevice,
  joinFailed,
  joinRefused,
  joinLapsed,
  notAPhrase,
  wrongWords,
  recoverFailed,
  cancelled,
  notAnOperation,
  startOnly,
  noSuchOperation,
  tooManyCalls,
  wrongProtocol,
  watcherStopped,
  libraryChanged,
  replyTooLong,
  internal,
  other,
}

/// An error the Agent answered a call with.
class RpcError {
  factory RpcError.fromJson(Json json) => RpcError._(
    _need(json, 'code'),
    _need(json, 'message'),
    json['data'] as Json? ?? const {},
  );

  RpcError._(this.code, this.message, this.data)
    : reason = _named(Reason.values, data['reason'], Reason.other),
      path = switch (data['path']) {
        null => null,
        final path => WirePath.fromJson(path),
      },
      protocols = switch (data['protocols']) {
        null => null,
        final range => ProtocolRange.fromJson(range as Json),
      },
      update = switch (data['update']) {
        null => null,
        final side => _named(Update.values, side, Update.other),
      };

  final int code;

  /// In English, for a [reason] this app has no words of its own for.
  final String message;

  /// What it is about, as the docs of its reason say; empty if nothing.
  final Json data;

  final Reason reason;
  final WirePath? path;

  /// With [Reason.wrongProtocol]: the versions the Agent speaks.
  final ProtocolRange? protocols;

  /// With [Reason.wrongProtocol]: which side to update.
  final Update? update;
}

/// Something that changed in the Agent, or in an operation.
enum EventKind {
  catalogChanged,
  alertRaised,
  alertCleared,
  storeChanged,
  syncChanged,
  ruleChanged,
  healthChanged,
  deviceChanged,
  deviceGone,
  reviewChanged,
  joinAsked,
  joinAskEnded,
  joinChanged,
  joinCleared,
  missed,
  operationProgress,
  operationEnded,
  unknown,
}

/// An event as pushed to a connection that subscribed.
class Pushed {
  Pushed.fromJson(this.json)
    : seq = _need(json, 'seq'),
      kind = _named(EventKind.values, json['event'], EventKind.unknown);

  /// Counts up within one run of the Agent: an event up to a reply's
  /// `events_seq` is already in that reply. 0 for one that never is, such as
  /// [EventKind.missed].
  final int seq;
  final EventKind kind;

  /// The whole event, with the thing that changed.
  final Json json;
}

enum Health { noLibrary, ok, incomplete, stopped, other }

/// Where a Store is; its name on the wire is the Store's `kind`.
enum StoreKind { vault, localDisk, proton, other }

/// Why a Store or another Device cannot be used.
enum FailingKind {
  notThere,
  anotherStore,
  takesNoWrites,
  full,
  signedOut,
  unreachable,
  unchecked,
  other,
}

/// Why this Device holds back another's changes.
enum HeldBack { unreadable, reused, ahead, other }

enum AlertKind {
  storeFailing,
  storeRetiring,
  storeUnreached,
  ruleUnmeetable,
  catalogCopyFailing,
  vaultDamaged,
  copiesUnchecked,
  noCopy,
  other,
}

enum ProblemKind {
  watcherStopped,
  cannotWatch,
  folderMissing,
  cannotList,
  cannotRecord,
  keepsChanging,
  removedBy,
  takeoverUnreadable,
  notApprovedBy,
  other,
}

enum StopKind { rolledBack, removed, notApproved, other }

/// A step the person can take.
enum Next {
  join,
  recover,
  approve,
  approveReplacing,
  removeDevice,
  removeStoreLost,
  get,
  versions,
  addStore,
  addProtonStore,
  invite,
  other;

  static Next of(Json json) => _named(values, json['step'], other);
}

/// Something that has not worked since a time.
class Failing {
  Failing.fromJson(Json json)
    : sinceMs = _need(json, 'since_ms'),
      kind = _named(FailingKind.values, json['kind'], FailingKind.other),
      why = _need(json, 'why');

  final int sinceMs;
  final FailingKind kind;

  /// In English, for a [kind] this app does not know.
  final String why;
}

Failing? _failing(Json json) => switch (json['failing']) {
  null => null,
  final failing => Failing.fromJson(failing as Json),
};

/// Copies in a Store that cannot be told from ones that lost their packs, and
/// that do not count until they can.
class Unchecked {
  Unchecked.fromJson(Json json)
    : copies = _need(json, 'copies'),
      sinceMs = _need(json, 'since_ms');

  final int copies;
  final int sinceMs;
}

/// How many Copies every Version should have, and where.
class Rule {
  const Rule(this.copies, this.media, this.offsite);

  Rule.fromJson(Json json)
    : copies = _need(json, 'min_copies'),
      media = json['media'] as int? ?? 1,
      offsite = json['offsite'] as int? ?? 0;

  final int copies;
  final int media;
  final int offsite;

  @override
  bool operator ==(Object other) =>
      other is Rule &&
      copies == other.copies &&
      media == other.media &&
      offsite == other.offsite;

  @override
  int get hashCode => Object.hash(copies, media, offsite);
}

/// Something the Stores lack: [more] of [kind], and for kinds of media, which
/// they lack.
class Need {
  Need.fromJson(Object? json, this.ways)
    : kind = switch (json) {
        {'offsite': int _} => NeedKind.offsite,
        {'media': Map _} => NeedKind.media,
        {'stores': int _} => NeedKind.stores,
        _ => NeedKind.other,
      },
      more = switch (json) {
        {'offsite': final int more} ||
        {'media': {'more': final int more}} ||
        {'stores': final int more} => more,
        _ => 1,
      },
      of = [
        if (json case {'media': {'of': final List of}})
          for (final media in of) _named(Media.values, media, Media.other),
      ];

  final NeedKind kind;
  final int more;
  final List<Media> of;

  /// The steps any one of which adds one of it.
  final List<Next> ways;
}

enum NeedKind { offsite, media, stores, other }

enum Media { deviceDisk, externalDisk, cloud, other }

/// What the Stores lack for the Rule.
class Unmeetable {
  Unmeetable.fromJson(Json json)
    : needs = [
        for (final (i, need) in (json['needs'] as List? ?? const []).indexed)
          Need.fromJson(need, [
            if (json['ways'] case final List ways when i < ways.length)
              for (final next in ways[i] as List) Next.of(next as Json),
          ]),
      ],
      meetable = switch (json['meetable']) {
        null => null,
        final rule => Rule.fromJson(rule as Json),
      };

  /// Each counted after the ones before it, so that all of them meet it.
  final List<Need> needs;

  /// The most the Stores can meet now.
  final Rule? meetable;
}

/// Data at risk. [what] and [why] say it in English, for a [kind] this app
/// does not know.
class Alert {
  Alert.fromJson(Json json)
    : kind = _named(AlertKind.values, json['kind'], AlertKind.other),
      what = _need(json, 'what'),
      sinceMs = _need(json, 'since_ms'),
      why = _need(json, 'why'),
      store = json['store'] as String?,
      _data = json['data'] as Json? ?? const {};

  final AlertKind kind;
  final String what;
  final int sinceMs;
  final String why;

  /// The id of the Store it is about.
  final String? store;
  final Json _data;

  int? get retireMs => _data['retire_ms'] as int?;
  int? get onlyCopies => _data['only_copies'] as int?;
  int? get lost => _data['lost'] as int?;
  bool get unmended => _data['unmended'] == true;
  int? get unchecked => _data['unchecked'] as int?;
  int? get files => _data['files'] as int?;

  /// How many of [files] a place holds whose Device was removed.
  int get leftBehind => _data['left_behind'] as int? ?? 0;
}

/// Something not watched or recorded, or else wrong on this Device. [what]
/// says it in English, for a [kind] this app does not know.
class Problem {
  Problem.fromJson(Json json)
    : kind = _named(ProblemKind.values, json['kind'], ProblemKind.other),
      path = switch (json['path']) {
        null => null,
        final path => WirePath.fromJson(path),
      },
      device = json['device'] as String?,
      what = _need(json, 'what');

  final ProblemKind kind;
  final WirePath? path;

  /// The key of the Device it is about.
  final String? device;
  final String what;
}

class StoreStatus {
  StoreStatus.fromJson(Json json)
    : id = _need(json, 'id'),
      kind = _named(StoreKind.values, json['kind'], StoreKind.other),
      folder = switch (json['path'] ?? json['folder']) {
        null => null,
        final path => WirePath.fromJson(path),
      },
      device = json['device'] as String?,
      deviceRemoved = json['device_removed'] == true,
      lastCopyMs = json['last_copy_ms'] as int?,
      failing = _failing(json),
      unchecked = switch (json['unchecked']) {
        null => null,
        final unchecked => Unchecked.fromJson(unchecked as Json),
      },
      copiesToPut = json['copies_to_put'] as int? ?? 0,
      putting = json['putting'] == true,
      ownDisk = json['own_disk'] == true,
      room = switch (json['space']) {
        null => null,
        final Json space => (
          free: _need<int>(space, 'free'),
          total: _need<int>(space, 'total'),
        ),
        _ => _wrong('space'),
      };

  final String id;
  final StoreKind kind;

  /// Its folder; none for a Vault, or a kind this app does not know.
  final WirePath? folder;

  /// [folder], to show.
  String? get place => folder?.display;

  /// The key of the Device that reaches it, when that is not this one.
  final String? device;

  /// Whether that Device was removed: its Copies do not count until another
  /// Device adds it.
  final bool deviceRemoved;
  final int? lastCopyMs;

  /// Since when this Device cannot use it, if it cannot.
  final Failing? failing;

  /// The Copies there that this Device cannot check, if any.
  final Unchecked? unchecked;

  /// How many Copies wait to be put in it, and whether one is just now.
  final int copiesToPut;
  final bool putting;

  /// Whether it is on this Device's own disk, so that both are lost at once.
  final bool ownDisk;

  /// The bytes on its disk, where this Device can tell.
  final ({int free, int total})? room;
}

/// How syncing with another Device goes.
class SyncStatus {
  SyncStatus.fromJson(Json json)
    : device = _need(json, 'device'),
      lastSyncMs = json['last_sync_ms'] as int?,
      failing = _failing(json),
      catchingUp = json['catching_up'] == true,
      heldBack = switch (json['held_back']) {
        null => null,
        final why => _named(HeldBack.values, why, HeldBack.other),
      };

  final String device;
  final int? lastSyncMs;
  final Failing? failing;
  final bool catchingUp;
  final HeldBack? heldBack;
}

/// A File short of the Rule: each count is the fewest a Version of it has.
class ShortFile {
  ShortFile.fromJson(Json json)
    : id = _need(json, 'id'),
      path = WirePath.fromJson(json['path']),
      copies = _need(json, 'copies'),
      media = _need(json, 'media'),
      offsite = _need(json, 'offsite'),
      waitsFor = switch (json['waits_for']) {
        null => null,
        final waits => _need(waits as Json, 'device'),
      };

  final String id;
  final WirePath path;
  final int copies;
  final int media;
  final int offsite;

  /// The key of the Device it waits for, asleep or not reached.
  final String? waitsFor;
}

/// A page of the Files short of the Rule.
class ShortFiles {
  ShortFiles.fromJson(Json json)
    : files = _list(json, 'files', ShortFile.fromJson),
      next = json['next'] as String?;

  final List<ShortFile> files;

  /// Where the next page starts, when more follow.
  final String? next;
}

/// What was kept since the first of some days, and on each.
class Activity {
  Activity.fromJson(Json json)
    : all = Done.fromJson(_need(json, 'all')),
      days = _list(json, 'days', Done.fromJson);

  final Done all;
  final List<Done> days;
}

/// What was kept in a span of time.
class Done {
  Done.fromJson(Json json)
    : fromMs = _need(json, 'from_ms'),
      versions = _need(json, 'versions'),
      files = _need(json, 'files'),
      added = _need(json, 'added'),
      trashed = _need(json, 'trashed'),
      path = switch (json['path']) {
        null => null,
        final path => WirePath.fromJson(path),
      },
      device = json['device'] as String?;

  final int fromMs;

  /// How many Versions were recorded, and of how many Files.
  final int versions;
  final int files;

  /// How many Files were new, and how many went to the Trash.
  final int added;
  final int trashed;

  /// The one File it is about, or the folder that holds them all.
  final WirePath? path;

  /// The key of the Device that recorded every Version, if one did.
  final String? device;

  bool get nothing => versions + added + trashed == 0;
}

/// A File, as `files` lists it.
class FileEntry {
  FileEntry.fromJson(Json json)
    : id = _need(json, 'id'),
      path = WirePath.fromJson(json['path']),
      size = _need(json, 'size'),
      placeholder = _need(json, 'placeholder'),
      changedMs = json['changed_ms'] as int?,
      trashedMs = json['trashed_ms'] as int?,
      unreached = json['unreached'] as int? ?? 0,
      newestUnreached = json['newest_unreached'] == true;

  final String id;
  final WirePath path;
  final int size;

  /// Whether this Device lacks its newest Version.
  final bool placeholder;

  /// When its newest Version was recorded, if known.
  final int? changedMs;

  /// When it went to the Trash, if it is there.
  final int? trashedMs;

  /// How many of its Versions are out of reach ([Status.unreached]), and
  /// whether its newest is.
  final int unreached;
  final bool newestUnreached;
}

/// The newest Version of a File a question is about.
class Newest {
  Newest.fromJson(Json json)
    : version = _need(json, 'version'),
      size = _need(json, 'size'),
      modifiedMs = _need(json, 'modified_ms'),
      trashed = json['trashed'] == true;

  /// Its id; empty while the File has none.
  final String version;
  final int size;

  /// When the file was last changed, by the Device it is on.
  final int modifiedMs;

  /// Whether the File is in the Trash.
  final bool trashed;
}

/// A question: two Files with different contents were found at one path on
/// two Devices. Are they one File?
class SamePath {
  SamePath.fromJson(Json json)
    : id = _need(json, 'id'),
      path = WirePath.fromJson(json['path']),
      device = _need(json, 'device'),
      askedMs = _need(json, 'asked_ms'),
      found = Newest.fromJson(_need(json, 'found')),
      thereFirst = Newest.fromJson(_need(json, 'there_first')),
      thereFirstFile = _need(json, 'there_first_file'),
      thereFirstPath = switch (json['there_first_path']) {
        null => null,
        final path => WirePath.fromJson(path),
      },
      onTop = _need(json, 'on_top'),
      apart = switch (json['apart']) {
        null => null,
        final path => WirePath.fromJson(path),
      },
      seen = _need(json, 'seen');

  /// That of the question, and of the File found second.
  final String id;
  final WirePath path;

  /// The key of the Device the File found second was found on.
  final String device;
  final int askedMs;
  final Newest found;
  final Newest thereFirst;

  /// The id of the File that was there first, and where it is; null once
  /// another took its path, so that it is in the Trash.
  final String thereFirstFile;
  final WirePath? thereFirstPath;

  /// As one File, the id of its newest Version.
  final String onTop;

  /// As two, where the one found second would be; null if both stay where
  /// they are.
  final WirePath? apart;

  /// Stands for all of this in `answer`.
  final String seen;
}

/// A page of the questions waiting.
class ReviewPage {
  ReviewPage.fromJson(Json json)
    : questions = _list(json, 'questions', SamePath.fromJson),
      next = json['next'] as String?;

  final List<SamePath> questions;
  final String? next;
}

/// Where the File found second is once its question is answered.
class Answered {
  Answered.fromJson(Json json)
    : path = WirePath.fromJson(json['path']),
      file = _need(json, 'file');

  final WirePath path;

  /// Its id, or that of the File it joined.
  final String file;
}

/// A page of Files.
class FileList {
  FileList.fromJson(Json json)
    : files = _list(json, 'files', FileEntry.fromJson),
      next = json['next'] as String?;

  final List<FileEntry> files;
  final String? next;
}

/// A Version of a File.
class VersionEntry {
  VersionEntry.fromJson(Json json)
    : id = _need(json, 'id'),
      recordedMs = _need(json, 'recorded_ms'),
      size = _need(json, 'size'),
      path = WirePath.fromJson(json['path']),
      device = json['device'] as String?,
      stores = (json['stores'] as List?)?.cast<String>().toSet(),
      unreached = (json['unreached'] as List?)?.cast<String>();

  final String id;
  final int recordedMs;
  final int size;

  /// Where the File was then.
  final WirePath path;

  /// The key of the Device that recorded it, if known.
  final String? device;

  /// The ids of the Stores that hold it; null from an Agent that does not
  /// say, which cannot give a copy of just this one either.
  final Set<String>? stores;

  /// Set when it is out of reach ([Status.unreached]): the ids of the Stores
  /// that hold it, once a Device adds them.
  final List<String>? unreached;
}

/// A File and its Versions, or a page of them.
class FileVersions {
  FileVersions.fromJson(Json json)
    : id = _need(json, 'id'),
      path = WirePath.fromJson(json['path']),
      trashedMs = json['trashed_ms'] as int?,
      onDisk = switch (json['on_disk']) {
        null => null,
        final path => WirePath.fromJson(path),
      },
      onDiskVersion = json['on_disk_version'] as String?,
      versions = _list(json, 'versions', VersionEntry.fromJson),
      next = json['next'] as String?;

  /// The page [last], with the Versions of those [before] it.
  FileVersions.whole(List<VersionEntry> before, FileVersions last)
    : id = last.id,
      path = last.path,
      trashedMs = last.trashedMs,
      onDisk = last.onDisk,
      onDiskVersion = last.onDiskVersion,
      versions = [...before, ...last.versions],
      next = null;

  final String id;
  final WirePath path;
  final int? trashedMs;

  /// Where the File itself is on this Device's disk, if it is.
  final WirePath? onDisk;

  /// The id of the Version the file there holds, where the Agent can tell.
  final String? onDiskVersion;

  /// Oldest first.
  final List<VersionEntry> versions;
  final String? next;
}

/// What `restore` did.
class Restored {
  Restored.fromJson(Json json)
    : path = WirePath.fromJson(json['path']),
      putBack = _need(json, 'put_back'),
      alreadyNewest = _need(json, 'already_newest'),
      wasGone = json['was_gone'] as bool? ?? false,
      replaced = json['replaced'] as String?,
      newest = json['newest'] as String?;

  final WirePath path;

  /// Whether the File came back from the Trash.
  final bool putBack;
  final bool alreadyNewest;

  /// Whether no file was at [path], so that one is there again.
  final bool wasGone;

  /// The id of the Version the file on this Device held until then, if it
  /// held other contents.
  final String? replaced;

  /// The id of the File's newest Version from then on.
  final String? newest;
}

/// What an operation is doing.
enum Step {
  scanning,
  downloading,
  writing,
  readingStores,
  makingLibrary,
  reachingStore,
  creatingStore,
  waitingForApproval,
  signingIn,
  other,
}

/// How far an operation is.
class Progress {
  Progress.fromJson(Json json)
    : step = _named(Step.values, json['step'], Step.other),
      done = json['done'] as int?,
      total = json['total'] as int?,
      url = json['url'] as String?;

  final Step step;
  final int? done;
  final int? total;

  /// With [Step.signingIn], the page to sign in at. It stands for this one
  /// sign-in, so it is shown and never kept.
  final String? url;
}

/// A Device asking to join this Library.
class JoinAsking {
  JoinAsking.fromJson(Json json)
    : id = _need(json, 'id'),
      device = _need(json, 'device'),
      replaces = json['replaces'] as String?,
      code = _need(json, 'code'),
      recovered = json['recovered'] == true,
      invite = json['invite'] as String? ?? '',
      untilMs = json['until_ms'] as int? ?? 0;

  /// That of this very request: another, also of the same Device, has
  /// another.
  final String id;
  final String device;

  /// What it shows too, for the person to compare.
  final String code;

  /// The key of the Device it joins in place of.
  final String? replaces;

  /// Whether it is one that recovered the Library, and takes over Stores.
  final bool recovered;

  /// The [Invite.id] of the invite it asked with.
  final String invite;

  /// When the request lapses.
  final int untilMs;

  /// Whether its time ran out by [now], also where the Agent did not notice
  /// yet, as after the computer slept.
  bool ranOut(DateTime now) =>
      untilMs > 0 && now.millisecondsSinceEpoch >= untilMs;
}

/// A recovered Device's takeover of other Devices' Stores, until confirmed.
class Takeover {
  Takeover.fromJson(Json json)
    : code = _need(json, 'code'),
      devices = [...(json['devices'] as List? ?? const []).cast<String>()];

  final String code;

  /// The keys of the Devices whose Vaults may be gone, though the Copies in
  /// them still count.
  final List<String> devices;
}

/// The steps that nothing undoes: removing a Device or a Store, or letting
/// in a Device that is `joining`.
enum CostOf { device, store, joining }

/// What a step costs that nothing undoes, as the Agent counts it.
class Cost {
  Cost.fromJson(Json json)
    : copies = _need(json, 'copies'),
      versionsLost = _need(json, 'versions_lost'),
      filesLost = _need(json, 'files_lost'),
      versionsUnreached = _need(json, 'versions_unreached'),
      filesUnreached = _need(json, 'files_unreached'),
      filesShort = _need(json, 'files_short'),
      unmeetable = json['unmeetable'] == true,
      stores = _list(json, 'stores', TakenStore.fromJson),
      seen = _need(json, 'seen');

  final int copies;

  /// How many Versions have no Copy left then, and of how many Files.
  final int versionsLost;
  final int filesLost;

  /// How many Versions have no Copy left that a Device reaches, those lost
  /// among them, and of how many Files. The others have theirs in [stores].
  final int versionsUnreached;
  final int filesUnreached;

  /// How many more Files are short of the Rule then, until their Copies are
  /// made again from those left.
  final int filesShort;

  /// Whether the Stores left cannot meet the Rule.
  final bool unmeetable;

  /// Those that a Device gives up by it.
  final List<TakenStore> stores;

  /// Stands in the call that takes the step for what is lost or out of reach,
  /// and after the last space for all else that is asked about.
  final String seen;

  /// Whether the person, who was [shown] another cost of the same step, is to
  /// be asked anew: not as Copies are made meanwhile, nor as fewer Versions
  /// are lost or out of reach for it.
  bool asksAnew(Cost shown) =>
      seen.split(' ').last != shown.seen.split(' ').last ||
      versionsLost > shown.versionsLost ||
      filesLost > shown.filesLost ||
      versionsUnreached > shown.versionsUnreached ||
      filesUnreached > shown.filesUnreached;
}

/// A Store that a Device gives up.
class TakenStore {
  TakenStore.fromJson(Json json)
    : kind = _named(StoreKind.values, json['kind'], StoreKind.other),
      folder = switch (json['path'] ?? json['folder']) {
        null => null,
        final path => WirePath.fromJson(path),
      };

  final StoreKind kind;
  final WirePath? folder;
}

/// An invite for a Device to ask to join with. Its [ticket] is a secret as
/// long as it holds.
class Invite {
  Invite.fromJson(Json json)
    : ticket = _need(json, 'ticket'),
      untilMs = _need(json, 'until_ms'),
      id = _need(json, 'id');

  final String ticket;

  /// Names it, as [JoinAsking.invite] does; no secret.
  final String id;
  final int untilMs;
}

/// What setting a [Rule] would do, as the Agent says it.
class RuleEffect {
  RuleEffect.fromJson(Json json)
    : unmeetable = switch (json['unmeetable']) {
        null => null,
        final lacks => Unmeetable.fromJson(lacks as Json),
      },
      filesShort = _need(json, 'files_short'),
      copiesShort = _need(json, 'copies_short'),
      letGo = [
        for (final each in json['let_go'] as List? ?? const [])
          (
            device: _need<String>(each as Json, 'device'),
            copies: _need<int>(each, 'copies'),
          ),
      ],
      stores = List.unmodifiable(_need<List<Object?>>(json, 'stores').cast()),
      seen = _need(json, 'seen');

  /// What the Stores lack for it.
  final Unmeetable? unmeetable;

  /// How many Files would be short of it, and how many Copies those need at
  /// least.
  final int filesShort;
  final int copiesShort;

  /// The Copies that would leave the Vault of each Device; for another one,
  /// at most.
  final List<({String device, int copies})> letGo;

  /// The ids of the Stores that would hold the Copies of a File saved on this
  /// Device: its own Vault first, and another Device's only as a last resort.
  final List<String> stores;

  /// Stands for this in the call that sets the Rule, but for the counts.
  final String seen;
}

/// The reply to `devices`.
class DeviceList {
  DeviceList.fromJson(Json json)
    : devices = _list(json, 'devices', DeviceEntry.fromJson),
      eventsSeq = json['events_seq'] as int? ?? 0;

  const DeviceList._(this.devices, this.eventsSeq);

  /// None, while there is no Library.
  const DeviceList.none() : devices = const [], eventsSeq = 0;

  final List<DeviceEntry> devices;

  /// The [Pushed.seq] of the last event sent when this was read.
  final int eventsSeq;

  /// This with what [event] says of a Device put in its place, unless this
  /// shows it already.
  DeviceList after(Pushed event) {
    if (event.seq <= eventsSeq) return this;
    final changed = event.kind == EventKind.deviceGone
        ? null
        : DeviceEntry.fromJson(_need(event.json, 'device'));
    final key = changed?.key ?? _need<String>(event.json, 'device');
    final at = devices.indexWhere((d) => d.key == key);
    return DeviceList._([
      for (final (i, device) in devices.indexed)
        if (i != at) device else ?changed,
      if (at < 0) ?changed,
    ], eventsSeq);
  }
}

/// A Device as `devices` lists it, as far as the app shows it.
class DeviceEntry {
  DeviceEntry.fromJson(Json json)
    : key = _need(json, 'device'),
      isThis = json['this'] == true,
      name = json['name'] as String?,
      platform = json['platform'] as String?;

  final String key;

  /// Whether it is the one this app runs on.
  final bool isThis;
  final String? name;

  /// `linux`, `macos` or another, once it said.
  final String? platform;
}

/// The start of a Device's key, enough to tell one's own apart, and to name
/// it to `fri`.
String shortKey(String key) => key.length > 8 ? key.substring(0, 8) : key;

/// The Versions with no Copy left that a Device reaches, which does not settle
/// by itself.
class Unreached {
  Unreached.fromJson(Json json)
    : versions = _need(json, 'versions'),
      files = _need(json, 'files'),
      waiting = _need(json, 'waiting'),
      newest = _need(json, 'newest'),
      newestTrashed = json['newest_trashed'] as int? ?? 0,
      stores = [
        for (final held in json['stores'] as List? ?? const [])
          (
            store: _need<String>(held as Json, 'store'),
            versions: _need<int>(held, 'versions'),
          ),
      ],
      gone = _need(json, 'gone'),
      newestGone = _need(json, 'newest_gone');

  final int versions;

  /// How many Files they are of, those in the Trash too.
  final int files;

  /// How many of [Status.filesShort] are among [files].
  final int waiting;

  /// How many Files not in the Trash have their newest Version among them.
  final int newest;

  /// How many in the Trash have.
  final int newestTrashed;

  /// The Stores of Devices removed that hold some of them.
  final List<({String store, int versions})> stores;

  /// How many no such Store holds either, and how many of [newest] are of
  /// these.
  final int gone;
  final int newestGone;
}

/// The reply to `status`, as far as the app shows it.
class Status {
  Status.fromJson(this._json)
    : health = _named(Health.values, _json['health'], Health.other),
      alerts = _list(_json, 'alerts', Alert.fromJson),
      stores = _list(_json, 'stores', StoreStatus.fromJson),
      syncs = _list(_json, 'syncs', SyncStatus.fromJson),
      problems = _list(_json, 'why_incomplete', Problem.fromJson),
      problemsTotal = _json['problems_total'] as int? ?? 0,
      stopped = _json['stopped'] as String?,
      stop = switch (_json['why_stopped']) {
        null => null,
        final Json why => (
          _named(StopKind.values, why['kind'], StopKind.other),
          Next.of(why['next']! as Json),
        ),
        _ => _wrong('why_stopped'),
      },
      devices = _need(_json, 'devices'),
      files = _need(_json, 'files'),
      trashed = _need(_json, 'trashed'),
      rule = switch (_json['rule']) {
        null => null,
        final rule => Rule.fromJson(rule as Json),
      },
      ruleCatchingUp = _json['rule_catching_up'] == true,
      unmeetable = switch (_json['unmeetable']) {
        null => null,
        final lacks => Unmeetable.fromJson(lacks as Json),
      },
      filesShort = _json['files_short'] as int? ?? 0,
      short = _list(_json, 'short', ShortFile.fromJson),
      unreached = switch (_json['unreached']) {
        null => null,
        final unreached => Unreached.fromJson(unreached as Json),
      },
      questions = _json['questions'] as int? ?? 0,
      joinsAsked = _list(_json, 'joins_asked', JoinAsking.fromJson),
      takeover = switch (_json['takeover']) {
        null => null,
        final takeover => Takeover.fromJson(takeover as Json),
      },
      eventsSeq = _json['events_seq'] as int? ?? 0;

  final Json _json;

  final Health health;
  final List<Alert> alerts;
  final List<StoreStatus> stores;

  /// Every other Device.
  final List<SyncStatus> syncs;

  /// With [Health.incomplete], the first of what is wrong, and how much there
  /// is in all.
  final List<Problem> problems;
  final int problemsTotal;

  /// With [Health.stopped], why this Device stopped writing: in English, and
  /// as its kind with the step to take.
  final String? stopped;
  final (StopKind, Next)? stop;

  final int devices;
  final int files;

  /// How many of [files] are in the Trash.
  final int trashed;
  final Rule? rule;

  /// Whether [rule] may still be an older one.
  final bool ruleCatchingUp;

  /// Set when the Stores cannot meet the Rule, whatever is copied.
  final Unmeetable? unmeetable;

  /// How many Files have a Version that waits for Copies, and the first of
  /// them.
  final int filesShort;
  final List<ShortFile> short;

  /// What waits for nothing, as no Device reaches a Copy of it.
  final Unreached? unreached;

  /// How many questions wait in the Review queue.
  final int questions;
  final List<JoinAsking> joinsAsked;

  /// Those of [joinsAsked] that ask still at [now].
  List<JoinAsking> asking(DateTime now) => [
    for (final asking in joinsAsked)
      if (!asking.ranOut(now)) asking,
  ];

  /// With a recovered Device's takeover that waits for its code.
  final Takeover? takeover;

  /// Whether Files may have fewer Copies than counted.
  bool get copiesUnsure => takeover?.devices.isNotEmpty ?? false;

  /// The [Pushed.seq] of the last event sent when this was read.
  final int eventsSeq;

  /// This with what [event] says put in its place; the same for an event that
  /// carries nothing of it.
  Status after(Pushed event) {
    final json = event.json;
    Status put(Json changed) => Status.fromJson({..._json, ...changed});

    /// The list [list] without the entry whose [id] is [gone], with [entry]
    /// in its place, or at the end.
    Status one(String list, String id, Object? gone, [Object? entry]) {
      final entries = [...(_json[list] as List? ?? const [])];
      final at = entries.indexWhere((e) => (e as Json)[id] == gone);
      if (at >= 0) entries.removeAt(at);
      if (entry != null) entries.insert(at < 0 ? entries.length : at, entry);
      return put({list: entries});
    }

    return switch (event.kind) {
      EventKind.alertRaised => one(
        'alerts',
        'id',
        (json['alert']! as Json)['id'],
        json['alert'],
      ),
      EventKind.alertCleared => one('alerts', 'id', json['id']),
      EventKind.storeChanged => switch (json['store']! as Json) {
        final store => one('stores', 'id', store['id'], {
          // No event says the room: it is as last read.
          'space': [
            for (final was in _json['stores'] as List? ?? const [])
              if ((was as Json)['id'] == store['id']) was['space'],
          ].firstOrNull,
          ...store,
        }),
      },
      EventKind.syncChanged => one(
        'syncs',
        'device',
        (json['sync']! as Json)['device'],
        json['sync'],
      ),
      EventKind.joinAsked => one('joins_asked', 'device', json['device'], json),
      EventKind.joinAskEnded => one('joins_asked', 'device', json['device']),
      EventKind.reviewChanged => put({'questions': json['questions']}),
      EventKind.ruleChanged => put({
        for (final key in const ['rule', 'unmeetable', 'rule_catching_up'])
          key: json[key],
      }),
      EventKind.healthChanged => put({
        for (final key in const [
          'health',
          'why_incomplete',
          'problems_total',
          'stopped',
          'why_stopped',
        ])
          key: json[key],
      }),
      _ => this,
    };
  }
}
