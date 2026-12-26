import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../desktop/desktop.dart';
import '../look/surface.dart';
import '../look/key_scroll.dart';
import '../look/tokens.dart';
import 'bar.dart';
import 'file_parts.dart';
import 'find.dart';
import 'navigation.dart';
import 'notice.dart';
import 'page.dart';
import 'panel.dart';
import 'places.dart';
import 'section.dart';
import 'status_line.dart';
import 'told_pills.dart';
import 'work.dart';

/// The control centre in its window, showing [agent].
class ControlCentre extends StatelessWidget {
  const ControlCentre({
    super.key,
    required this.agent,
    required this.calls,
    required this.desktop,
    this.clock = DateTime.now,
  });

  final ValueListenable<AgentState> agent;
  final AgentCalls calls;
  final Desktop desktop;
  final DateTime Function() clock;

  @override
  Widget build(BuildContext context) => WidgetsApp(
    title: 'FriDrive',
    color: Palette.fieldBlue,
    debugShowCheckedModeBanner: false,
    builder: (context, _) => _MacDisplay(
      child: Builder(
        builder: (context) {
          final palette =
              MediaQuery.platformBrightnessOf(context) == Brightness.dark
              ? Palette.dark
              : Palette.light;
          return ValueListenableBuilder(
            valueListenable: agent,
            builder: (context, state, child) => Look(
              palette: palette,
              plain: MediaQuery.highContrastOf(context),
              overcast: StatusLine.of(state, clock()).tone == Tone.trouble,
              child: child!,
            ),
            child: DefaultTextStyle(
              style: Type.body(palette),
              child: _TitleBar(child: Light(child: _Window(this))),
            ),
          );
        },
      ),
    ),
  );
}

/// Has GTK draw the title bar as dark as the window, which it does not by
/// itself; the Runner does it (`linux/runner/my_application.cc`).
class _TitleBar extends StatefulWidget {
  const _TitleBar({required this.child});
  final Widget child;

  @override
  State<_TitleBar> createState() => _TitleBarState();
}

class _TitleBarState extends State<_TitleBar> {
  static const _channel = BasicMessageChannel<Object?>(
    'org.fridrive.app/title-bar',
    StandardMessageCodec(),
  );

  bool? _dark;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final dark = MediaQuery.platformBrightnessOf(context) == Brightness.dark;
    if (defaultTargetPlatform != TargetPlatform.linux || dark == _dark) return;
    _dark = dark;
    _channel.send(dark);
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// What a Mac's accessibility settings say, which Flutter's engine does not
/// tell on macOS as it does on Linux; the Runner does
/// (`macos/Runner/MainFlutterWindow.swift`).
class _MacDisplay extends StatefulWidget {
  const _MacDisplay({required this.child});
  final Widget child;

  @override
  State<_MacDisplay> createState() => _MacDisplayState();
}

class _MacDisplayState extends State<_MacDisplay> {
  static const _channel = BasicMessageChannel<Object?>(
    'org.fridrive.app/display',
    StandardMessageCodec(),
  );

  var _reduceMotion = false;
  var _plain = false;

  @override
  void initState() {
    super.initState();
    if (!isMac) return;
    // Told at every change, and once when asked.
    _channel.setMessageHandler((message) async => _set(message));
    _channel.send(null).then(_set);
  }

  void _set(Object? message) {
    if (!mounted || message is! Map) return;
    setState(() {
      _reduceMotion = message['reduceMotion'] == true;
      _plain = message['plain'] == true;
    });
  }

  @override
  void dispose() {
    if (isMac) _channel.setMessageHandler(null);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final media = MediaQuery.of(context);
    return MediaQuery(
      data: media.copyWith(
        disableAnimations: media.disableAnimations || _reduceMotion,
        highContrast: media.highContrast || _plain,
      ),
      child: widget.child,
    );
  }
}

class _Window extends StatefulWidget {
  const _Window(this.app);
  final ControlCentre app;

  @override
  State<_Window> createState() => _WindowState();
}

class _WindowState extends State<_Window> {
  var _section = Section.week;

  /// Keeps what is typed and picked on a page when the window's size moves
  /// the page elsewhere.
  final _page = GlobalKey();

  /// The last [Live] with a Library, shown on while the Agent only restarts:
  /// what is read or picked then does not go away for a moment.
  Live? _last;

  late final _work = Work(
    widget.app.agent,
    widget.app.calls,
    widget.app.desktop,
    go: _go,
    clock: widget.app.clock,
  );

  /// The day the window was built on. What it says of today changes with it,
  /// also while nothing else does. Looked at now and then, as a timer to
  /// midnight stands still while the computer sleeps.
  (int, int, int)? _day;
  Timer? _days;

  (int, int, int) _today() {
    final DateTime(:year, :month, :day) = widget.app.clock();
    return (year, month, day);
  }

  @override
  void initState() {
    super.initState();
    _day = _today();
    _days = Timer.periodic(const Duration(minutes: 1), (_) {
      if (_today() != _day) setState(() => _day = _today());
    });
  }

  void _go(Section section) {
    if (mounted) setState(() => _section = section);
  }

  /// A press on the section one is in leads to its start.
  void _pick(Section section) =>
      section == Section.files && _section == Section.files
      ? _work.showFiles(FilesView.library)
      : _go(section);

  /// Whether a File or something to do is looked for, over the window.
  var _finding = false;

  /// What had the focus before.
  FocusNode? _before;

  void _find() {
    _before = FocusManager.instance.primaryFocus;
    setState(() => _finding = true);
  }

  void _stopFinding({bool goBack = true}) {
    setState(() => _finding = false);
    if (!goBack) return;
    // Once the window takes the focus again.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_before?.context != null) _before!.requestFocus();
    });
  }

  static final _findKeys = SingleActivator(
    LogicalKeyboardKey.keyK,
    meta: isMac,
    control: !isMac,
    includeRepeats: false,
  );
  static final _undoKeys = SingleActivator(
    LogicalKeyboardKey.keyZ,
    meta: isMac,
    control: !isMac,
    includeRepeats: false,
  );
  static const _sectionKeys = {
    SingleActivator(LogicalKeyboardKey.digit1, alt: true): Section.week,
    SingleActivator(LogicalKeyboardKey.digit2, alt: true): Section.files,
    SingleActivator(LogicalKeyboardKey.digit3, alt: true): Section.questions,
    SingleActivator(LogicalKeyboardKey.digit4, alt: true): Section.places,
    SingleActivator(LogicalKeyboardKey.digit5, alt: true): Section.rules,
  };

  /// The keys that work in every section; none while something is asked over
  /// the window.
  KeyEventResult _key(FocusNode node, KeyEvent event) {
    bool pressed(SingleActivator keys) =>
        keys.accepts(event, HardwareKeyboard.instance);
    if (_work.panel.value != null) return KeyEventResult.ignored;
    if (pressed(_findKeys)) {
      _finding ? _stopFinding() : _find();
      return KeyEventResult.handled;
    }
    if (_finding) return KeyEventResult.ignored;
    for (final MapEntry(:key, :value) in _sectionKeys.entries) {
      if (pressed(key)) {
        _go(value);
        return KeyEventResult.handled;
      }
    }
    if (event is! KeyDownEvent) return KeyEventResult.ignored;
    if (_work.sectionKeys?.call(event) == KeyEventResult.handled) {
      return KeyEventResult.handled;
    }
    final typing =
        FocusManager.instance.primaryFocus?.context
            ?.findAncestorWidgetOfExactType<EditableText>() !=
        null;
    if (!typing && pressed(_undoKeys)) {
      _work.operations.undo();
    } else if (!typing && event.character == '/') {
      _section == Section.files && _last != null
          ? _work.search.focus.requestFocus()
          : _find();
    } else {
      return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  @override
  void dispose() {
    _days?.cancel();
    _work.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Focus(
    canRequestFocus: false,
    skipTraversal: true,
    onKeyEvent: _key,
    // Holds the focus from the start, so the first key is heard.
    child: FocusScope(
      autofocus: true,
      child: ListenableBuilder(
        listenable: Listenable.merge([
          widget.app.agent,
          _work.operations,
          _work.panel,
          _work.toldRoom,
          // A Device stops asking by the clock too.
          _work.questions,
        ]),
        builder: (context, _) => _all(context),
      ),
    ),
  );

  Widget _all(BuildContext context) {
    final state = widget.app.agent.value;
    _last = state is Connecting ? _last : SectionPage.usable(state);
    final live = _last;
    final panel = live == null ? null : _work.panel.value;
    return Stack(
      fit: StackFit.expand,
      children: [
        ExcludeSemantics(
          excluding: panel != null || _finding,
          child: Stack(
            fit: StackFit.expand,
            children: [
              _sections(context, state),
              Positioned(
                // Beside the navigation, which has words at its foot.
                left: 16 + (_beside(context) ?? 0),
                right: 16,
                bottom: 22,
                child: Center(
                  heightFactor: 1,
                  child: ToldPills(
                    _work.operations,
                    room: _work.toldRoom,
                    covered: panel != null || _finding,
                  ),
                ),
              ),
            ],
          ),
        ),
        if (panel != null)
          PanelOver(
            key: ObjectKey(panel),
            onClose: _work.closePanel,
            child: Dialog(child: panel(live!)),
          )
        else if (_finding)
          PanelOver(
            width: 620,
            light: true,
            onClose: _stopFinding,
            child: FindPanel(
              work: _work,
              state: state is Connecting && live != null ? live : state,
              onClose: () => _stopFinding(goBack: false),
            ),
          ),
      ],
    );
  }

  /// How wide the navigation is beside the page; none where there is too
  /// little room for both, and the page goes under it.
  double? _beside(BuildContext context) {
    final text = MediaQuery.textScalerOf(context);
    final window = MediaQuery.sizeOf(context);
    // Wider for larger text.
    final least = window.width <= 900 ? 186.0 : 226.0;
    final width = text.scale(least).clamp(least, 340.0) + 10;
    return window.width - width < text.scale(360) ? null : width;
  }

  Widget _sections(BuildContext context, AgentState state) {
    final now = widget.app.clock();
    final line = StatusLine.of(state, now);
    final text = MediaQuery.textScalerOf(context);
    final window = MediaQuery.sizeOf(context);
    final narrow = window.width <= 900;
    final width = _beside(context);
    final under = width == null;
    final shown = _section == Section.week ? state : _last ?? state;
    final live = SectionPage.usable(shown);
    final fills =
        !under &&
        _section == Section.files &&
        live != null &&
        window.height > text.scale(420);
    // What is told never lies over words or buttons: the page ends above it.
    Widget clear(Widget page) => Padding(
      padding: EdgeInsets.only(bottom: _work.toldRoom.value),
      child: page,
    );
    final right = narrow ? 16.0 : 28.0;
    final left = under ? 16.0 : 18.0;
    final page = Padding(
      padding: EdgeInsets.fromLTRB(
        left,
        16,
        right,
        fills
            ? max(14, _work.toldRoom.value)
            : _section == Section.questions && live != null
            ? 24
            : 40,
      ),
      child: SectionPage(
        key: _page,
        section: _section,
        state: shown,
        line: line,
        now: now,
        calls: widget.app.calls,
        work: _work,
        fills: fills,
      ),
    );
    final bar = Padding(
      padding: EdgeInsets.fromLTRB(left, 14, right, 0),
      child: FindBar(
        search: _section == Section.files && live != null ? _work.search : null,
        onFind: _find,
      ),
    );
    final navigation = Padding(
      padding: EdgeInsets.fromLTRB(10, 10, under ? 10 : 0, under ? 0 : 10),
      child: Navigation(
        section: _section,
        status: line,
        questions: live?.status.questions ?? 0,
        places: live == null ? const [] : places(live, now),
        asking: live?.status.asking(now).length ?? 0,
        onPick: _pick,
        windowButtons: isMac,
        flows: under,
      ),
    );
    if (under) {
      return clear(
        KeyScroll(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [navigation, bar, page],
          ),
        ),
      );
    }
    // Tab goes through the navigation, then the bar, then the page, and not by
    // what lies higher in the window.
    return FocusTraversalGroup(
      policy: WidgetOrderTraversalPolicy(),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SizedBox(width: width, child: navigation),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                bar,
                Expanded(
                  child: fills
                      ? page
                      : clear(KeyScroll(key: ValueKey(_section), child: page)),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}
