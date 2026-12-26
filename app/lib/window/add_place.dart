/// Adding a place for Copies: a folder on a disk, or one in Proton Drive.
library;

import 'dart:async';

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import '../agent/connection.dart';
import '../agent/failure.dart';
import '../agent/link.dart';
import '../agent/wire.dart';
import '../desktop/desktop.dart' show protonPage;
import '../look/pressable.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'file_parts.dart';
import 'notice.dart';
import 'panel.dart';
import 'status_line.dart';
import 'work.dart';

/// Asks what kind of place to add.
class AddPlacePanel extends StatelessWidget {
  const AddPlacePanel(this.work, {super.key});
  final Work work;

  @override
  Widget build(BuildContext context) => _Panel(
    title: 'Add a place for copies',
    lead:
        'FriDrive keeps encrypted copies there, and nobody can read them '
        'without your library.',
    failed: null,
    body: [
      _Option(
        Shapes.disk,
        'A disk',
        'A folder on an external disk, or on a share of a NAS. Best is a disk '
            'that is not in this device.',
        onPress: () => work.openPanel((live) => DiskPanel(work, live)),
      ),
      const SizedBox(height: 10),
      _Option(
        Shapes.cloud,
        'Proton Drive',
        'A folder in another location. You sign in on Proton’s own page.',
        onPress: () => work.openPanel((_) => ProtonPanel(work, adds: true)),
      ),
    ],
    buttons: [WordButton('Cancel', onPress: work.closePanel)],
  );
}

class _Option extends StatelessWidget {
  const _Option(this.icon, this.name, this.what, {required this.onPress});
  final Path icon;
  final String name;
  final String what;
  final VoidCallback onPress;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Pressable(
      label: '$name. $what',
      radius: Corner.slab,
      onPress: onPress,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(Corner.slab),
          border: Border.all(color: palette.edge),
        ),
        child: Row(
          children: [
            ShapeIcon(icon, size: 22, color: palette.text),
            const SizedBox(width: 14),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(name, style: Type.heading),
                  Text(what, style: Type.small.copyWith(color: palette.muted)),
                ],
              ),
            ),
            const SizedBox(width: 10),
            ShapeIcon(Shapes.right, size: 16, color: palette.muted),
          ],
        ),
      ),
    );
  }
}

/// Asks for a folder on a disk, picked or typed, and adds it.
class DiskPanel extends StatefulWidget {
  const DiskPanel(this.work, this.live, {super.key});
  final Work work;
  final Live live;

  @override
  State<DiskPanel> createState() => _DiskPanelState();
}

class _DiskPanelState extends State<DiskPanel> {
  final _text = TextEditingController();
  final _focus = FocusNode();
  var _busy = false;
  String? _failed;

  /// The folder that is on a disk with copies already, as the Agent said.
  String? _sameDisk;

  /// Runs while that was only just said: a second press meant for the first
  /// question does not answer this one.
  Timer? _settling;

  @override
  void dispose() {
    _settling?.cancel();
    _text.dispose();
    _focus.dispose();
    super.dispose();
  }

  Future<void> _pick() async {
    String? folder;
    var none = false;
    try {
      folder = await widget.work.desktop.pickFolder();
    } on Exception {
      none = true;
    }
    if (!mounted) return;
    if (folder != null) _text.text = folder;
    if (none) {
      _say('This system has no dialog to pick a folder in. Type its path.');
    }
    _focus.requestFocus();
  }

  void _say(String failed) {
    setState(() => _failed = failed);
    _announce(context, failed);
  }

  Future<void> _add() async {
    final folder = _text.text;
    final anyway = _sameDisk == folder;
    if (_busy || folder.isEmpty) return;
    if (anyway && (_settling?.isActive ?? false)) return;
    setState(() {
      _busy = true;
      _failed = null;
    });
    AgentFailure? failure;
    try {
      await widget.work.calls.addStore(
        WirePath.fromJson(folder),
        sameDisk: anyway,
      );
    } on AgentFailure catch (why) {
      failure = why;
    }
    if (!mounted) return;
    if (failure == null) {
      widget.work.closePanel();
      widget.work.operations.tell('FriDrive now keeps copies in $folder');
      return;
    }
    _busy = false;
    if (failure case Refused(:final error)
        when error.reason == Reason.sameDisk) {
      _sameDisk = folder;
      _settling = Timer(settling, () => setState(() {}));
    }
    _say(_whyNot(failure, Names(widget.live)));
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _text,
    builder: (context, _) {
      final anyway = _sameDisk != null && _sameDisk == _text.text;
      return _Panel(
        title: 'Add a disk',
        lead:
            'FriDrive keeps encrypted copies in a folder on it, and nobody '
            'can read them there without your library. Best is a new, empty '
            'folder on a disk that is not in this device.',
        failed: _failed,
        body: [
          Text('The folder', style: Type.strong),
          const SizedBox(height: 6),
          FieldBox(
            label: 'The folder, as a whole path',
            text: _text,
            focus: _focus,
            onDone: anyway ? null : _add,
          ),
          const SizedBox(height: 8),
          Align(
            alignment: Alignment.centerLeft,
            child: WordButton(
              'Choose a folder…',
              icon: Shapes.folder,
              onPress: _busy ? null : _pick,
            ),
          ),
        ],
        buttons: [
          WordButton('Cancel', onPress: widget.work.closePanel),
          WordButton(
            _busy
                ? 'Adding…'
                : anyway
                ? 'Add it all the same'
                : 'Add',
            main: !anyway,
            early: anyway && (_settling?.isActive ?? false),
            onPress: _busy || _text.text.isEmpty ? null : _add,
          ),
        ],
      );
    },
  );
}

/// Signs in to Proton Drive in the browser, and, if it [adds], adds a folder
/// there.
class ProtonPanel extends StatefulWidget {
  const ProtonPanel(this.work, {super.key, this.adds = false});
  final Work work;
  final bool adds;

  @override
  State<ProtonPanel> createState() => _ProtonPanelState();
}

enum _Stage { asks, adding, signedOut, signingIn }

class _ProtonPanelState extends State<ProtonPanel> {
  final _text = TextEditingController(text: '/my-files/FriDrive');
  final _focus = FocusNode();
  late var _stage = widget.adds ? _Stage.asks : _Stage.signedOut;
  String? _failed;

  /// What the Agent does now. It ends with this panel, where it still can.
  Operation? _doing;

  /// The page to sign in at: only here, and only while it is of use.
  String? _page;

  @override
  void dispose() {
    _stop();
    _text.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _stop() {
    _doing?.progress.removeListener(_follow);
    _doing?.cancel().then((_) {}, onError: (_) {});
    _doing = null;
    _page = null;
  }

  void _follow() {
    final page = _doing?.progress.value?.url;
    if (page == null || page == _page) return;
    setState(() => _page = page);
    _announce(context, 'The page to sign in at is ready');
  }

  /// Has the Agent do [method] to its end; why it did not, if so.
  Future<AgentFailure?> _do(String method, Json params) async {
    try {
      final doing = await widget.work.calls.start(method, params);
      // Left meanwhile.
      if (!mounted) {
        doing.cancel().then((_) {}, onError: (_) {});
        return null;
      }
      _doing = doing;
      doing.progress.addListener(_follow);
      _follow();
      await doing.ended;
      return null;
    } on AgentFailure catch (why) {
      return why;
    } finally {
      _doing?.progress.removeListener(_follow);
      _doing = null;
      _page = null;
    }
  }

  void _go(_Stage stage, [String? failed]) {
    setState(() {
      _stage = stage;
      _failed = failed;
    });
    if (failed != null) _announce(context, failed);
  }

  Future<void> _add() async {
    final folder = _text.text;
    if (folder.isEmpty || _doing != null || _stage == _Stage.adding) return;
    _go(_Stage.adding);
    final why = await _do('add_proton_store', {'folder': folder});
    if (!mounted) return;
    switch (why) {
      case null:
        widget.work.closePanel();
        widget.work.operations.tell(
          'FriDrive now keeps copies in $folder in Proton Drive',
        );
      case Refused(:final error) when error.reason == Reason.signedOut:
        _go(_Stage.signedOut);
      default:
        _go(_Stage.asks, _whyNot(why, null));
    }
  }

  Future<void> _signIn() async {
    if (_stage != _Stage.signedOut) return;
    _go(_Stage.signingIn);
    final why = await _do('proton_sign_in', const {});
    if (!mounted) return;
    if (why != null) return _go(_Stage.signedOut, _whyNot(why, null));
    if (widget.adds) return _add();
    widget.work.closePanel();
    widget.work.operations.tell('Signed in to Proton Drive');
  }

  Future<void> _open(String page) async {
    if (await widget.work.desktop.openSignIn(page) || !mounted) return;
    setState(() => _failed = 'No browser could be opened.');
    _announce(context, _failed!);
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _text,
    builder: (context, _) {
      final quiet = TextStyle(color: Look.of(context).palette.muted);
      final page = _page;
      return _Panel(
        title: widget.adds ? 'Add Proton Drive' : 'Sign in to Proton Drive',
        lead: switch (_stage) {
          _Stage.asks || _Stage.adding =>
            'FriDrive keeps encrypted copies in a folder of your Proton '
                'Drive, and makes the folder if it is not there. It goes '
                'through Proton’s own program on this device.',
          _ =>
            'Proton Drive is signed out on this device. You sign in on '
                'Proton’s own page, in your browser. FriDrive never sees your '
                'password.',
        },
        failed: _failed,
        body: switch (_stage) {
          _Stage.asks || _Stage.adding => [
            Text('The folder in Proton Drive', style: Type.strong),
            const SizedBox(height: 6),
            FieldBox(
              label: 'The folder in Proton Drive',
              text: _text,
              focus: _focus,
              onDone: _add,
            ),
          ],
          _Stage.signedOut => const [],
          _Stage.signingIn => [
            if (page == null)
              Text('Asking Proton for the page to sign in at…', style: quiet)
            else if (protonPage(page) case final uri?) ...[
              Text(
                'Sign in on the page that opened in your browser. If none '
                'did, open it here. This goes on by itself once you have '
                'signed in.',
                style: quiet,
              ),
              const SizedBox(height: 10),
              Align(
                alignment: Alignment.centerLeft,
                child: WordButton(
                  'Open ${uri.host}',
                  label: 'Open the sign-in page at ${uri.host}',
                  main: true,
                  onPress: () => _open(page),
                ),
              ),
            ] else
              Text(
                'The page given is not on Proton’s own site, so this app does '
                'not open it. Proton’s program may have: do not sign in there. '
                'Cancel, and update Proton’s program.',
                style: quiet,
              ),
          ],
        },
        buttons: [
          WordButton('Cancel', onPress: widget.work.closePanel),
          if (_stage case _Stage.asks || _Stage.adding)
            WordButton(
              _stage == _Stage.adding ? 'Adding…' : 'Add',
              main: true,
              onPress: _stage == _Stage.adding || _text.text.isEmpty
                  ? null
                  : _add,
            )
          else
            WordButton(
              _stage == _Stage.signingIn ? 'Signing in…' : 'Sign in',
              main: true,
              onPress: _stage == _Stage.signingIn ? null : _signIn,
            ),
        ],
      );
    },
  );
}

/// What both panels look like.
class _Panel extends StatelessWidget {
  const _Panel({
    required this.title,
    required this.lead,
    required this.failed,
    required this.body,
    required this.buttons,
  });

  final String title;
  final String lead;
  final String? failed;
  final List<Widget> body;
  final List<Widget> buttons;

  @override
  Widget build(BuildContext context) {
    final palette = Look.of(context).palette;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(header: true, child: Text(title, style: Type.title)),
        const SizedBox(height: 8),
        Text(lead, style: TextStyle(color: palette.muted)),
        const SizedBox(height: 14),
        ...body,
        if (failed case final failed?) ...[
          const SizedBox(height: 12),
          Marked(Tone.waiting, child: Text(failed, style: Type.strong)),
        ],
        const SizedBox(height: 18),
        PanelButtons(buttons),
      ],
    );
  }
}

void _announce(BuildContext context, String words) =>
    SemanticsService.sendAnnouncement(
      View.of(context),
      words,
      TextDirection.ltr,
    );

/// Why no Copies can be kept there, and what to do. [names] tells the Devices
/// apart, where one can be the reason.
String _whyNot(AgentFailure why, Names? names) {
  if (why is! Refused) {
    return 'FriDrive stopped answering. It may have been added all the same: '
        'look at the list once it answers again.';
  }
  final error = why.error;
  final other = error.path?.display;
  return switch (error.reason) {
    Reason.notAbsolute => 'Give the whole path, from the first “/” on.',
    Reason.cannotOpen =>
      'FriDrive cannot open it. Check that the folder is there, and that you '
          'may open it.',
    Reason.notAFolder => 'This is a file, not a folder.',
    Reason.ownStorage =>
      'FriDrive keeps its own files there. Pick another folder.',
    Reason.overlapsStore =>
      'It is in or around ${other ?? 'a folder'} that holds copies already.',
    Reason.overlapsWatchedFolder =>
      'It is in or around ${other ?? 'a folder'} whose files FriDrive keeps. '
          'Copies need a folder of their own.',
    Reason.sameDisk =>
      'It is on a disk that this device or another place with copies is on '
          'already. When that disk breaks, both are lost.',
    Reason.retiredStore =>
      'It was a place of your library before, and was removed or given up. '
          'Pick a new folder. To use this one again, first delete the file '
          '“fridrive-store” in it.',
    Reason.storeOfAnotherDevice => switch (error.data['device']) {
      final String device when names != null =>
        '${capital(names.device(device))} keeps copies there already.',
      _ => 'Another of your devices keeps copies there already.',
    },
    Reason.storeNotHereYet =>
      'Another of your devices added it just now. Try again once the two have '
          'synced.',
    Reason.otherLibraryStore =>
      'It holds the copies of another library. Pick another folder.',
    Reason.storeNotThere =>
      'It is not there now. Connect the disk, then try again.',
    Reason.takesNoWrites =>
      'FriDrive may not write there. Check that the disk is not read-only, and '
          'that you may write to it.',
    Reason.storeFull => 'There is no room left. Free some space there.',
    Reason.unreachable => 'It cannot be reached now. Try again in a moment.',
    Reason.tooManyCalls => 'FriDrive is busy. Try again shortly.',
    _ => 'It did not work. FriDrive says: ${error.message}',
  };
}
