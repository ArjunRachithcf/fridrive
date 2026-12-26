import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../agent/wire.dart';
import '../desktop/desktop.dart';
import 'file_parts.dart';
import 'files.dart';
import 'invite.dart';
import 'notice.dart';
import 'operations.dart';
import 'panel.dart';
import 'page.dart';
import 'section.dart';

/// What Files lists.
enum FilesView { library, trash, unreached }

/// What the window keeps while its sections come and go: the search, the
/// Trash, what is out of reach, the File picked in any of them, and what is
/// being done.
class Work {
  Work(
    this.agent,
    this.calls,
    this.desktop, {
    required this.go,
    this.clock = DateTime.now,
  }) : found = Found(
         calls,
         holds: () => switch (agent.value) {
           Live(:final status) => status.files - status.trashed,
           _ => 0,
         },
       ),
       picked = Picked(calls),
       trash = Found(
         calls,
         onlyTrash: true,
         holds: () => switch (agent.value) {
           Live(:final status) => status.trashed,
           _ => 0,
         },
       ),
       unreached = Found(
         calls,
         onlyUnreached: true,
         holds: () => switch (agent.value) {
           Live(:final status) => status.unreached?.files ?? 0,
           _ => 0,
         },
       ),
       questions = Questions(calls, clock: clock) {
    operations = Operations(
      calls,
      desktop,
      () => agent.value,
      onEnded: refresh,
      showHistory: showHistory,
    );
    if (agent.value case Live(:final read, :final status)) {
      _read = read;
      questions.follow(status.joinsAsked);
    }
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
  final Found trash;
  final Found unreached;
  final Questions questions;
  late final Operations operations;

  FilesView get files => _files;
  var _files = FilesView.library;

  /// Whether Files are shown as pages, and not as a list.
  final asPages = ValueNotifier(true);

  /// Whether the File picked was opened: it takes the place of the list where
  /// there is no room for both.
  final opened = ValueNotifier(false);

  /// Whether the line of time is to have the focus once it is shown.
  var wantsLine = false;

  /// How much of the bottom of a page is to be left free for what is told
  /// over it.
  final toldRoom = ValueNotifier(0.0);

  /// Told of the keys pressed in the window that nothing else took, while the
  /// section shown has some of its own.
  KeyEventResult Function(KeyEvent event)? sectionKeys;

  /// The place open under Places, by its `Place.id`.
  String? place;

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

  /// Asks for the “yes” to what [step] makes, again if its cost [changed].
  void confirm(Lasting Function(Live live) step, {bool changed = false}) =>
      openPanel((live) => LastingPanel(step, this, live, changed: changed));

  /// No event names a File, so those shown are read again whenever `status`
  /// was.
  void _follow() {
    final state = agent.value;
    // What was asked is of a Library that may be another by the time it is
    // back. Nor is anything asked where there is none.
    if (state is! Connecting && SectionPage.usable(state) == null) closePanel();
    if (state is! Live) return;
    questions.follow(state.status.joinsAsked);
    if (state.read == _read) return;
    _read = state.read;
    refresh();
  }

  void refresh() {
    for (final list in [found, trash, unreached]) {
      if (list.answered != null || list.failure != null) list.refresh();
    }
    if (questions.known) questions.refresh();
    picked.refresh();
  }

  void showFiles(FilesView view) {
    opened.value = false;
    if (view != _files) {
      _files = view;
      picked.pick(null);
      _pickFound();
    }
    go(Section.files);
  }

  /// Shows a File with its Versions, wherever it is in the list.
  void showHistory(String file) {
    showFiles(FilesView.library);
    // An answer still on its way picks no other.
    _foundFor = found.query;
    _wanted = null;
    picked.pick(file);
    opened.value = wantsLine = true;
    // What is pressed goes away with what is shown: the line of time takes
    // the focus, and not what had it before in the navigation.
    FocusManager.instance.primaryFocus?.unfocus();
  }

  /// Has Files look for [query], with the File [pick] picked, or else the
  /// first found.
  void find(String query, {String? pick}) {
    showFiles(FilesView.library);
    if (query.trim() == found.answered) {
      if (pick != null) picked.pick(pick);
    } else {
      _wanted = pick;
    }
    search.text.text = query;
    opened.value = pick != null;
  }

  /// Shows the question whether to let in the Device [asking].
  void showJoin(JoinAsking asking) {
    questions.showJoin(asking);
    go(Section.questions);
  }

  void letDeviceIn() {
    go(Section.places);
    openPanel((live) => InvitePanel(this, live));
  }

  /// Opens the place [id] under Places.
  void showPlace(String id) {
    place = id;
    go(Section.places);
  }

  /// Typed in the field, which stands over the Trash and one File too.
  void _typed() {
    if (search.text.text.trim() == found.query) return;
    showFiles(FilesView.library);
    found.ask(search.text.text);
    if (found.query.isEmpty) picked.pick(null);
  }

  /// With an answer to another search, its first File is the one picked; read
  /// again, the one picked stays, wherever it went. In the whole Library the
  /// person picks.
  void _pickFound() {
    if (!found.current) return;
    final files = found.files;
    final answered = found.answered!;
    if (answered != _foundFor) {
      _foundFor = answered;
      final wanted = files.where((file) => file.id == _wanted).firstOrNull;
      _wanted = null;
      if (answered == '') return;
      picked.pick((wanted ?? files.firstOrNull)?.id);
    } else if (picked.id == null &&
        answered.isNotEmpty &&
        _files == FilesView.library &&
        files.isNotEmpty) {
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

  /// Lets in the Device [asking], or else turns it away, unless its time ran
  /// out. As [Operations.approve] has them, [cost], [changed] and [costs].
  Future<void> answerJoin(
    JoinAsking asking, {
    required bool letIn,
    Cost? cost,
    VoidCallback? changed,
    List<String> Function(Cost cost)? costs,
  }) async {
    questions.look();
    final id = Joining.idOf(asking);
    if (!questions.waits(id)) return;
    final done = letIn
        ? await operations.approve(
            asking,
            cost: cost,
            changed: changed,
            costs: costs,
          )
        : await operations.refuse(asking);
    if (done) questions.settle(id, Asking.answered);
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
      asPages,
      opened,
      toldRoom,
      trash,
      unreached,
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
