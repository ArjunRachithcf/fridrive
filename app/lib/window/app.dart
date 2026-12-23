import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../look/glass.dart';
import '../look/key_scroll.dart';
import '../look/tokens.dart';
import 'navigation.dart';
import 'page.dart';
import 'section.dart';
import 'status_line.dart';
import 'this_week.dart';

/// The control centre in its window, showing [agent].
class ControlCentre extends StatelessWidget {
  const ControlCentre({
    super.key,
    required this.agent,
    required this.readShort,
    this.clock = DateTime.now,
  });

  final ValueListenable<AgentState> agent;
  final ReadShort readShort;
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

  @override
  Widget build(BuildContext context) => ValueListenableBuilder(
    valueListenable: widget.app.agent,
    builder: (context, state, _) {
      final now = widget.app.clock();
      final line = StatusLine.of(state, now);
      final page = SectionPage(
        section: _section,
        state: state,
        line: line,
        now: now,
        readShort: widget.app.readShort,
      );
      Widget navigation({required bool flows}) => Padding(
        padding: const EdgeInsets.all(10),
        child: Navigation(
          section: _section,
          status: line,
          onPick: (section) => setState(() => _section = section),
          windowButtons: _isMac,
          flows: flows,
        ),
      );
      final text = MediaQuery.textScalerOf(context);
      // Wider for larger text.
      final width = text.scale(208).clamp(208, 340) + 20.0;
      // As in the design, the page goes under the navigation where there is
      // too little room beside it.
      if (MediaQuery.sizeOf(context).width - width < text.scale(360)) {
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
            child: KeyScroll(key: ValueKey(_section), child: page),
          ),
        ],
      );
    },
  );
}
