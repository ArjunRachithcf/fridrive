/// The places that hold Copies, and how each is.
library;

import '../agent/link.dart';
import '../agent/wire.dart';
import 'notice.dart';

class Place {
  const Place(this.tone, this.name, this.says);
  final Tone tone;
  final String name;
  final String says;
}

/// This Device and every other, by the Vault each has, and every other Store,
/// in the order they were added.
List<Place> places(Live live, DateTime now) {
  final status = live.status;
  final names = Names(live);
  final syncs = {for (final sync in status.syncs) sync.device: sync};
  return [
    for (final store in status.stores)
      switch (store) {
        StoreStatus(kind: StoreKind.vault, :final device?)
            when syncs.containsKey(device) =>
          _device(syncs.remove(device)!, names, now),
        _ => _store(store, status, names, now),
      },
    for (final sync in syncs.values) _device(sync, names, now),
  ];
}

/// Another Device. One asleep is as it should be.
Place _device(SyncStatus sync, Names names, DateTime now) {
  final last = switch (sync.lastSyncMs) {
    final ms? => 'last up to date ${ago(ms, now)}',
    null => 'never up to date yet',
  };
  final (tone, says) = switch (sync) {
    SyncStatus(heldBack: _?) => (
      Tone.trouble,
      'Its changes are not taken in; $last.',
    ),
    SyncStatus(failing: _?) => (Tone.quiet, 'Asleep or away; $last.'),
    SyncStatus(catchingUp: true) => (Tone.quiet, 'Catching up with it now.'),
    SyncStatus(lastSyncMs: null) => (Tone.quiet, 'Not up to date yet.'),
    SyncStatus(:final lastSyncMs?) => (
      Tone.good,
      'Up to date ${ago(lastSyncMs, now)}.',
    ),
  };
  return Place(tone, names.device(sync.device), says);
}

Place _store(StoreStatus store, Status status, Names names, DateTime now) {
  final alerted = status.alerts.any((a) => a.store == store.id);
  final last = switch (store.lastCopyMs) {
    final ms? => 'Last copy ${ago(ms, now)}.',
    null => 'No copies yet.',
  };
  final where = switch (store) {
    StoreStatus(kind: StoreKind.localDisk, :final place) => 'Disk at $place. ',
    _ => '',
  };
  final through = switch (store.device) {
    final device? => 'Through ${names.device(device)}. ',
    null => '',
  };
  final toPut = switch (store.copiesToPut) {
    0 => '',
    final n => ' ${copies(n)} to make.',
  };
  final (tone, says) = switch (store.failing) {
    final failing? => (
      alerted ? Tone.trouble : Tone.waiting,
      '${whyAway(failing)}; this began ${ago(failing.sinceMs, now)}. $last',
    ),
    null => (
      alerted
          ? Tone.trouble
          : store.lastCopyMs == null
          ? Tone.quiet
          : Tone.good,
      last,
    ),
  };
  return Place(tone, names.shortStore(store), '$where$through$says$toPut');
}

/// Why a File does not have every Copy.
String waitsBecause(ShortFile file, Rule? rule, Names names) {
  final has = switch (rule) {
    Rule(copies: final asked) when file.copies < asked =>
      'Has ${file.copies} of ${copies(asked)}.',
    Rule(:final offsite) when file.offsite < offsite =>
      'Has ${file.offsite} of ${copies(offsite)} in another location.',
    Rule(:final media) when file.media < media =>
      'Is on ${file.media} of $media kinds of storage.',
    _ => 'Has ${copies(file.copies)}.',
  };
  return switch (file.waitsFor) {
    final device? => '$has Waits for ${names.device(device)} to wake.',
    null => has,
  };
}
