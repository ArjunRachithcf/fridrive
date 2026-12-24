import 'package:flutter/foundation.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../desktop/desktop.dart';
import 'file_parts.dart';
import 'files.dart';
import 'operations.dart';
import 'section.dart';

/// What the window keeps while its sections come and go: the search and the
/// File picked in it, the File whose history is shown, the Trash, and what is
/// being done.
class Work {
  Work(this._agent, AgentCalls calls, Desktop desktop, {required this.go})
    : found = Found(calls),
      picked = Picked(calls),
      history = Picked(calls),
      trash = Found(calls, onlyTrash: true) {
    operations = Operations(
      calls,
      desktop,
      () => _agent.value,
      onEnded: refresh,
    );
    if (_agent.value case Live(:final read)) _read = read;
    _agent.addListener(_follow);
  }

  final ValueListenable<AgentState> _agent;

  /// Shows a section.
  final void Function(Section) go;

  final Found found;
  final Picked picked;
  final Picked history;
  final Found trash;
  late final Operations operations;

  /// The last read of `status` followed.
  int? _read;

  /// No event names a File, so those shown are read again whenever `status`
  /// was.
  void _follow() {
    final state = _agent.value;
    if (state is! Live || state.read == _read) return;
    _read = state.read;
    refresh();
  }

  void refresh() {
    if (found.answered != null) found.refresh();
    if (trash.answered != null) trash.refresh();
    picked.refresh();
    history.refresh();
  }

  void showHistory(String file) {
    history.pick(file);
    go(Section.history);
  }

  /// Takes a File out of the Trash, as its newest Version was.
  void putBack(String file, WirePath path) => operations.restore(
    file,
    path,
    null,
    asWhat: '${nameOf(path)} from the Trash, in ${folderNameOf(path)}',
  );

  Future<bool> restore(FileVersions file, VersionEntry version, String when) {
    final path = file.onDisk ?? file.path;
    return operations.restore(
      file.id,
      path,
      version.id,
      asWhat: '${nameOf(path)} to how it was $when',
    );
  }

  void copy(FileVersions file, VersionEntry version) {
    final newest = version.id == file.versions.last.id;
    operations.copy(
      file.id,
      file.onDisk ?? file.path,
      beside: file.onDisk,
      version: newest ? null : version,
      holders: version.stores,
    );
  }

  void dispose() {
    _agent.removeListener(_follow);
    for (final each in [found, picked, history, trash, operations]) {
      each.dispose();
    }
  }
}

/// What can be done with [file] now, on this Device.
class Possible {
  Possible(this.file, Status status)
    : _here = {
        for (final store in status.stores)
          if (store.kind == StoreKind.vault && store.device == null) store.id,
      };

  final FileVersions file;
  final Set<String> _here;

  bool get trashed => file.trashedMs != null;

  /// Whether the Agent says what holds [version]; one from before does not.
  static bool known(VersionEntry version) => version.stores != null;

  /// Whether this Device holds it, so it can be brought back at once.
  bool here(VersionEntry version) =>
      version.stores?.any(_here.contains) ?? false;

  bool copy(VersionEntry version) => version.stores?.isNotEmpty ?? false;

  /// Whether [version] can take the place of what the File is now.
  bool restore(VersionEntry version) =>
      here(version) &&
      (trashed || (file.onDisk != null && version.id != file.versions.last.id));
}
