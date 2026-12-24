import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../desktop/desktop.dart';
import '../look/glass.dart';
import '../look/key_scroll.dart';
import '../look/tokens.dart';
import 'navigation.dart';
import 'page.dart';
import 'panel.dart';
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
    color: Palette.dark.accentBg,
    debugShowCheckedModeBanner: false,
    builder: (context, _) => _MacDisplay(
      child: Builder(
        builder: (context) {
          final palette =
              MediaQuery.platformBrightnessOf(context) == Brightness.dark
              ? Palette.dark
              : Palette.light;
          return Look(
            palette: palette,
            plain: MediaQuery.highContrastOf(context),
            child: DefaultTextStyle(
              style: Type.body(palette, macOS: _isMac),
              // Holds the focus from the start, so the first Tab is heard.
              child: FocusScope(
                autofocus: true,
                child: Backdrop(child: _Window(this)),
              ),
            ),
          );
        },
      ),
    ),
  );
}

bool get _isMac => defaultTargetPlatform == TargetPlatform.macOS;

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
    if (!_isMac) return;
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
    if (_isMac) _channel.setMessageHandler(null);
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

  void _go(Section section) {
    if (mounted) setState(() => _section = section);
  }

  @override
  void dispose() {
    _work.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([
      widget.app.agent,
      _work.operations,
      _work.panel,
    ]),
    builder: (context, _) {
      final state = widget.app.agent.value;
      _last = state is Connecting ? _last : SectionPage.usable(state);
      final live = _last;
      final panel = live == null ? null : _work.panel.value;
      return Stack(
        fit: StackFit.expand,
        children: [
          ExcludeSemantics(
            excluding: panel != null,
            child: Stack(
              fit: StackFit.expand,
              children: [
                _sections(context, state),
                Positioned(
                  left: 16,
                  right: 16,
                  bottom: 28,
                  child: Center(
                    heightFactor: 1,
                    child: ToldPills(_work.operations),
                  ),
                ),
              ],
            ),
          ),
          if (panel != null)
            PanelOver(
              key: ObjectKey(panel),
              onClose: _work.closePanel,
              child: panel(live!),
            ),
        ],
      );
    },
  );

  Widget _sections(BuildContext context, AgentState state) {
    final now = widget.app.clock();
    final line = StatusLine.of(state, now);
    final text = MediaQuery.textScalerOf(context);
    // Wider for larger text.
    final width = text.scale(208).clamp(208, 340) + 20.0;
    final window = MediaQuery.sizeOf(context);
    // As in the design, the page goes under the navigation where there is
    // too little room beside it.
    final under = window.width - width < text.scale(360);
    final shown = _section == Section.week ? state : _last ?? state;
    final fills =
        !under &&
        _section == Section.search &&
        SectionPage.usable(shown) != null &&
        window.width - width > text.scale(700) &&
        window.height > text.scale(600);
    final page = SectionPage(
      key: _page,
      section: _section,
      state: shown,
      line: line,
      now: now,
      calls: widget.app.calls,
      work: _work,
      fills: fills,
      // So that what is told over the bottom hides nothing for good.
      below: _work.operations.told.isEmpty ? 40 : ToldPills.room,
    );
    Widget navigation({required bool flows}) => Padding(
      padding: const EdgeInsets.all(10),
      child: Navigation(
        section: _section,
        status: line,
        questions: SectionPage.usable(shown)?.status.questions ?? 0,
        onPick: _go,
        windowButtons: _isMac,
        flows: flows,
      ),
    );
    if (under) {
      return KeyScroll(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [navigation(flows: true), page],
        ),
      );
    }
    return Row(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SizedBox(width: width, child: navigation(flows: false)),
        Expanded(
          child: fills ? page : KeyScroll(key: ValueKey(_section), child: page),
        ),
      ],
    );
  }
}
