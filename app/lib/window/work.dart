import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../desktop/desktop.dart';
import 'file_parts.dart';
import 'files.dart';
import 'notice.dart';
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
      trash = Found(calls, onlyTrash: true),
      questions = Questions(calls) {
    operations = Operations(
      calls,
      desktop,
      () => _agent.value,
      onEnded: refresh,
      showHistory: showHistory,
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
  final Questions questions;
  late final Operations operations;

  /// Whether History shows the Trash, and not a File's Versions.
  var showsTrash = false;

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
    if (questions.known) questions.refresh();
    picked.refresh();
    history.refresh();
  }

  void showHistory(String file) {
    history.pick(file);
    showsTrash = false;
    // What is pressed goes away with its section: the time line takes the
    // focus, and not what had it before in the navigation.
    FocusManager.instance.primaryFocus?.unfocus();
    go(Section.history);
  }

  /// Takes a File out of the Trash, as its newest Version was.
  void putBack(String file, WirePath path) => operations.restore(
    file,
    path,
    null,
    asWhat: '${nameOf(path)} from the Trash, in ${folderNameOf(path)}',
  );

  /// Answers [question] as it is shown.
  Future<void> answer(SamePath question, {required bool oneFile}) async {
    final how = await operations.answer(question, oneFile: oneFile);
    if (how != null) questions.settle(question.id, how);
  }

  Future<bool> restore(FileVersions file, VersionEntry version, String when) {
    final path = file.onDisk ?? file.path;
    return operations.restore(
      file.id,
      path,
      version.id,
      asWhat: '${nameOf(path)} to how it was ${mid(when)}',
    );
  }

  void copy(FileVersions file, VersionEntry version) => operations.copy(
    file.id,
    file.onDisk ?? file.path,
    version,
    beside: file.onDisk,
    dated: version.id != file.versions.last.id,
  );

  void dispose() {
    _agent.removeListener(_follow);
    for (final each in [found, picked, history, trash, questions, operations]) {
      each.dispose();
    }
  }
}

/// What can be done with [file] now, on this Device.
class Possible {
  Possible(this.file, Live live)
    : _here = {
        for (final store in live.status.stores)
          if (store.kind == StoreKind.vault && store.device == null) store.id,
      },
      current = file.trashedMs != null
          ? null
          : file.onDiskVersion ??
                switch (file.versions.lastOrNull) {
                  // Another Device's newest need not be on this disk.
                  final newest?
                      when file.onDisk == null ||
                          newest.device == null ||
                          newest.device == live.self =>
                    newest.id,
                  _ => null,
                };

  final FileVersions file;
  final Set<String> _here;

  /// The id of the Version the File is now: what this Device's disk holds, or
  /// else the newest. Null when that is not known, and in the Trash.
  final String? current;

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
      (trashed || (file.onDisk != null && version.id != current));
}
