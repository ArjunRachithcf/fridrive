/// The places that hold Copies, and how each is.
library;

import '../agent/link.dart';
import '../agent/wire.dart';
import 'notice.dart';

class Place {
  const Place(
    this.tone,
    this.name,
    this.says, {
    required this.short,
    this.moving = false,
    this.usable = true,
    this.toMake = 0,
    this.room,
    this.device,
    this.store,
  });

  final Tone tone;
  final String name;

  /// How it is, but for [toMake] and [room].
  final String says;

  /// [says] in a few words.
  final String short;

  /// Whether something goes there or comes from there right now.
  final bool moving;

  /// Whether FriDrive can use it now.
  final bool usable;

  /// How many Copies it still gets.
  final int toMake;

  /// The bytes on its disk, where this Device can tell.
  final ({int free, int total})? room;

  /// Names it among all: the key of the Device, or the id of the Store.
  String get id => device ?? store?.id ?? '';

  /// The key of the Device it is, if it is one.
  final String? device;

  /// The Store it is, if it is no Device.
  final StoreStatus? store;
}

/// This Device and every other, by the Vault each has, and every other Store,
/// in the order they were added.
List<Place> places(Live live, DateTime now) {
  final status = live.status;
  final names = Names(live);
  final syncs = {for (final sync in status.syncs) sync.device: sync};
  return [
    for (final store in status.stores)
      if (store.device == null || store.kind != StoreKind.vault)
        _store(store, status, names, now)
      // A Device that was removed has no Vault any more.
      else if (syncs.remove(store.device) case final sync?)
        _device(sync, names, now),
    for (final sync in syncs.values) _device(sync, names, now),
  ];
}

/// Another Device. One asleep is as it should be.
Place _device(SyncStatus sync, Names names, DateTime now) {
  final last = switch (sync.lastSyncMs) {
    final ms? => 'last up to date ${ago(ms, now)}',
    null => 'never up to date yet',
  };
  final (tone, says, short) = switch (sync) {
    SyncStatus(heldBack: _?) => (
      Tone.trouble,
      'Its changes are not taken in; $last.',
      'not taken in',
    ),
    SyncStatus(failing: _?) => (
      Tone.quiet,
      'Asleep or away; $last.',
      'asleep or away',
    ),
    SyncStatus(catchingUp: true) => (
      Tone.quiet,
      'Catching up with it now.',
      'catching up',
    ),
    SyncStatus(lastSyncMs: null) => (
      Tone.quiet,
      'Not up to date yet.',
      'not up to date yet',
    ),
    SyncStatus(:final lastSyncMs?) => (
      Tone.good,
      'Up to date ${ago(lastSyncMs, now)}.',
      'up to date',
    ),
  };
  return Place(
    tone,
    names.device(sync.device),
    says,
    short: short,
    usable: sync.failing == null && sync.heldBack == null,
    moving: sync.catchingUp && sync.failing == null && sync.heldBack == null,
    device: sync.device,
  );
}

Place _store(StoreStatus store, Status status, Names names, DateTime now) {
  final alerted = status.alerts.any((a) => a.store == store.id);
  final left = store.deviceRemoved;
  final last = switch (store.lastCopyMs) {
    // This Device's own Vault, which no other can add.
    _ when left && store.device == null =>
      'This device was removed. Its copies do not count.',
    _ when left =>
      'The device that used this place was removed. Its copies do not count '
          'until you add the place on another device.',
    final ms? => 'Last copy ${ago(ms, now)}.',
    null => 'No copies yet.',
  };
  final where = switch (store) {
    StoreStatus(kind: StoreKind.localDisk, :final place) => 'Disk at $place. ',
    StoreStatus(kind: StoreKind.proton, :final place?) =>
      'The folder $place in Proton Drive. ',
    _ => '',
  };
  final through = switch (store.device) {
    _ when left => '',
    final device? => 'Through ${names.device(device)}. ',
    null => '',
  };
  final own = store.ownDisk
      ? ' It is on this device’s own disk, and lost with it.'
      : '';
  final (tone, says) = switch (store.failing) {
    final failing? => (
      alerted ? Tone.trouble : Tone.waiting,
      '${whyAway(failing)}; this began ${ago(failing.sinceMs, now)}. $last',
    ),
    null => (
      alerted ||
              (status.unreached?.stores.any((held) => held.store == store.id) ??
                  false)
          ? Tone.trouble
          : left || store.unchecked != null
          ? Tone.waiting
          : store.lastCopyMs == null
          ? Tone.quiet
          : Tone.good,
      last,
    ),
  };
  return Place(
    tone,
    names.shortStore(store),
    '$where$through$says$own',
    short: switch (store) {
      StoreStatus(device: null) when left => 'removed',
      _ when left => 'no device reaches it',
      StoreStatus(:final failing?) => mid(
        whyAway(failing).replaceFirst(RegExp('^It (is )?'), ''),
      ),
      StoreStatus(:final unchecked?) =>
        '${copies(unchecked.copies)} not checked',
      StoreStatus(copiesToPut: > 0) => '${copies(store.copiesToPut)} to make',
      StoreStatus(lastCopyMs: null) => 'no copies yet',
      _ => 'last copy ${ago(store.lastCopyMs!, now)}',
    },
    moving: store.putting && store.failing == null,
    usable: store.failing == null && !left,
    toMake: store.copiesToPut,
    room: store.room,
    device: store.kind == StoreKind.vault ? names.self : null,
    store: store.kind == StoreKind.vault ? null : store,
  );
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
