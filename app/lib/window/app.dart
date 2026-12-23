import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../agent/link.dart';
import '../look/glass.dart';
import '../look/tokens.dart';
import 'navigation.dart';
import 'page.dart';
import 'section.dart';
import 'status_line.dart';

/// The control centre in its window, showing [agent].
class ControlCentre extends StatelessWidget {
  const ControlCentre({super.key, required this.agent});

  final ValueListenable<AgentState> agent;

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
                child: Backdrop(child: _Window(agent)),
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
  const _Window(this.agent);
  final ValueListenable<AgentState> agent;

  @override
  State<_Window> createState() => _WindowState();
}

class _WindowState extends State<_Window> {
  var _section = Section.week;

  @override
  Widget build(BuildContext context) => ValueListenableBuilder(
    valueListenable: widget.agent,
    builder: (context, state, _) {
      final status = StatusLine.of(state);
      return Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.all(10),
            child: SizedBox(
              // Wider for larger text.
              width: MediaQuery.textScalerOf(context)
                  .scale(208)
                  .clamp(208, 340),
              child: Navigation(
                section: _section,
                status: status,
                onPick: (section) => setState(() => _section = section),
                windowButtons: _isMac,
              ),
            ),
          ),
          Expanded(
            child: SectionPage(section: _section, status: status),
          ),
        ],
      );
    },
  );
}
