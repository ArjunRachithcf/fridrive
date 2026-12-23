/// The parts of the socket protocol the app reads, as `fridrive_protocol`
/// (`crates/protocol/src/lib.rs`) writes them. That file says what each means.
///
/// `test/agent/in_step_test.dart` checks the constants and enums here against
/// it. An enum's names are the Rust ones; a name from a newer Agent reads as
/// `other`.
library;

const protocolVersion = 12;
const oldestProtocol = 12;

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

  /// What a call that takes this path is given.
  final Object json;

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
  notOnDevice,
  beingWritten,
  watchedFolderMissing,
  diskMissing,
  changedMeanwhile,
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

/// Data at risk, in the Agent's own English words.
class Alert {
  Alert.fromJson(Json json)
    : what = _need(json, 'what'),
      why = _need(json, 'why'),
      store = json['store'] as String?;

  final String what;
  final String why;

  /// The id of the Store it is about.
  final String? store;
}

/// A Store, as far as the status line shows it.
class StoreStatus {
  StoreStatus.fromJson(Json json)
    : id = _need(json, 'id'),
      place = switch (json) {
        {'path': final path?} => WirePath.fromJson(path).display,
        {'folder': final String folder} => folder,
        _ => null,
      },
      failing = switch (json['failing']) {
        final Json failing => _need(failing, 'why'),
        _ => null,
      };

  final String id;

  /// Its folder; none for a Vault, or a kind this app does not know.
  final String? place;

  /// Why this Device cannot use it now, if it cannot.
  final String? failing;
}

/// The reply to `status`, as far as the app shows it.
class Status {
  Status.fromJson(Json json)
    : health = _named(Health.values, json['health'], Health.other),
      alerts = _list(json, 'alerts', Alert.fromJson),
      stores = _list(json, 'stores', StoreStatus.fromJson),
      problems = [
        for (final p in json['problems'] as List? ?? const []) p as String,
      ],
      stopped = json['stopped'] as String?,
      filesShort = json['files_short'] as int? ?? 0,
      eventsSeq = json['events_seq'] as int? ?? 0;

  final Health health;
  final List<Alert> alerts;
  final List<StoreStatus> stores;

  /// With [Health.incomplete], what is wrong, one line each.
  final List<String> problems;

  /// With [Health.stopped], why this Device stopped writing.
  final String? stopped;

  /// How many Files have a Version short of the Rule.
  final int filesShort;

  /// The [Pushed.seq] of the last event sent when this was read.
  final int eventsSeq;
}
