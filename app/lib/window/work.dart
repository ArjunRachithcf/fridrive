import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../desktop/desktop.dart';
import 'file_parts.dart';
import 'files.dart';
import 'notice.dart';
import 'operations.dart';
import 'panel.dart';
import 'page.dart';
import 'section.dart';

/// What Files shows.
enum FilesView { library, trash, versions }

/// What the window keeps while its sections come and go: the search and the
/// File picked in it, the File whose history is shown, the Trash, and what is
/// being done.
class Work {
  Work(
    this.agent,
    this.calls,
    this.desktop, {
    required this.go,
    this.clock = DateTime.now,
  }) : found = Found(calls),
       picked = Picked(calls),
       history = Picked(calls),
       trash = Found(calls, onlyTrash: true),
       questions = Questions(calls) {
    operations = Operations(
      calls,
      desktop,
      () => agent.value,
      onEnded: refresh,
      showHistory: showHistory,
    );
    if (agent.value case Live(:final read)) _read = read;
    agent.addListener(_follow);
    found.addListener(_pickFound);
    search.text.addListener(_typed);
  }

  final ValueListenable<AgentState> agent;
  final AgentCalls calls;
  final Desktop desktop;
  final DateTime Function() clock;

  /// Shows a section.
  final void Function(Section) go;

  final search = FileSearch();
  final Found found;
  final Picked picked;
  final Picked history;
  final Found trash;
  final Questions questions;
  late final Operations operations;

  FilesView get files => _files;
  var _files = FilesView.library;

  /// Where [leaveVersions] goes back to.
  FilesView get behind => _behind;
  var _behind = FilesView.library;

  /// Whether Places is to make an invite as soon as it is shown.
  var wantsInvite = false;

  /// What [found] answered when a File of it was picked last, and the File
  /// to pick once it answers anew, if not its first.
  String? _foundFor;
  String? _wanted;

  /// The last read of `status` followed.
  int? _read;

  /// What is asked over the window, if anything is.
  final panel = ValueNotifier<Panel?>(null);

  /// What had the focus before.
  FocusNode? _before;

  void openPanel(Panel asks) {
    if (panel.value == null) _before = FocusManager.instance.primaryFocus;
    panel.value = asks;
  }

  void closePanel() {
    if (panel.value == null) return;
    panel.value = null;
    // Once the window takes the focus again.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_before?.context != null) _before!.requestFocus();
      _before = null;
    });
  }

  /// Asks for the “yes” to [step], again if its cost [changed].
  void confirm(Lasting step, {bool changed = false}) =>
      openPanel((live) => LastingPanel(step, this, live, changed: changed));

  /// No event names a File, so those shown are read again whenever `status`
  /// was.
  void _follow() {
    final state = agent.value;
    // What was asked is of a Library that may be another by the time it is
    // back. Nor is anything asked where there is none.
    if (state is! Connecting && SectionPage.usable(state) == null) closePanel();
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

  void showFiles(FilesView view) {
    _files = view;
    go(Section.files);
  }

  void showHistory(String file) {
    history.pick(file);
    if (_files != FilesView.versions) _behind = _files;
    // What is pressed goes away with what is shown: the time line takes the
    // focus, and not what had it before in the navigation.
    FocusManager.instance.primaryFocus?.unfocus();
    showFiles(FilesView.versions);
  }

  void leaveVersions() => showFiles(_behind);

  /// Has Files look for [query], with the File [pick] picked, or else the
  /// first found.
  void find(String query, {String? pick}) {
    if (query.trim() == found.answered) {
      if (pick != null) picked.pick(pick);
    } else {
      _wanted = pick;
    }
    search.text.text = query;
    showFiles(FilesView.library);
  }

  void letDeviceIn() {
    wantsInvite = true;
    go(Section.places);
  }

  /// Typed in the field, which stands over the Trash and the Versions too.
  void _typed() {
    if (search.text.text.trim() == found.query) return;
    found.ask(search.text.text);
    if (_files != FilesView.library) showFiles(FilesView.library);
  }

  /// With another answer, its first File is the one picked; read again, the
  /// one picked stays, wherever it went.
  void _pickFound() {
    final files = found.files;
    if (found.answered != _foundFor) {
      _foundFor = found.answered;
      final wanted = files.where((file) => file.id == _wanted).firstOrNull;
      _wanted = null;
      picked.pick((wanted ?? files.firstOrNull)?.id);
    } else if (picked.id == null && files.isNotEmpty) {
      picked.pick(files.first.id);
    }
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
    agent.removeListener(_follow);
    search.dispose();
    for (final each in [
      found,
      picked,
      history,
      trash,
      questions,
      operations,
      panel,
    ]) {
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
