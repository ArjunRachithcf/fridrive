import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'pressable.dart';
import 'tokens.dart';

/// Scrolls [child], also by keyboard: where there is more than fits, Tab
/// reaches it, and the arrows, Page Up and Down, Home and End move
/// it.
class KeyScroll extends StatefulWidget {
  const KeyScroll({super.key, required this.child});
  final Widget child;

  @override
  State<KeyScroll> createState() => _KeyScrollState();
}

class _To extends Intent {
  const _To(this.lines, {this.page = false, this.end = false});
  final int lines;
  final bool page;
  final bool end;
}

class _KeyScrollState extends State<KeyScroll> {
  final _scroll = ScrollController();
  final _focus = FocusNode();
  var _more = false;
  var _focused = false;

  void _go(_To to) {
    final at = _scroll.position;
    final step = to.end
        ? at.maxScrollExtent
        : to.page
        ? at.viewportDimension * 0.85
        : 48.0;
    final target = (at.pixels + step * to.lines).clamp(
      at.minScrollExtent,
      at.maxScrollExtent,
    );
    if (MediaQuery.disableAnimationsOf(context)) {
      _scroll.jumpTo(target);
    } else {
      _scroll.animateTo(target, duration: Motion.quick, curve: Motion.curve);
    }
  }

  @override
  void dispose() {
    _scroll.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => FocusTraversalGroup(
    // In the order things are built. By place on the screen, the order would
    // change as the page scrolls, and pass this over.
    policy: WidgetOrderTraversalPolicy(),
    child: FocusableActionDetector(
      focusNode: _focus,
      enabled: _more,
      onShowFocusHighlight: (shown) => setState(() => _focused = shown),
      shortcuts: const {
        SingleActivator(LogicalKeyboardKey.arrowDown): _To(1),
        SingleActivator(LogicalKeyboardKey.arrowUp): _To(-1),
        SingleActivator(LogicalKeyboardKey.pageDown): _To(1, page: true),
        SingleActivator(LogicalKeyboardKey.pageUp): _To(-1, page: true),
        SingleActivator(LogicalKeyboardKey.end): _To(1, end: true),
        SingleActivator(LogicalKeyboardKey.home): _To(-1, end: true),
      },
      actions: {_To: CallbackAction<_To>(onInvoke: _go)},
      child: NotificationListener<ScrollMetricsNotification>(
        onNotification: (told) {
          final more = told.metrics.maxScrollExtent > 0;
          if (told.depth == 0 && more != _more) setState(() => _more = more);
          return false;
        },
        child: ListenableBuilder(
          listenable: _focus,
          builder: (context, child) => CustomPaint(
            // Not also around the page when something on it has the focus.
            foregroundPainter: _focused && _focus.hasPrimaryFocus
                ? FocusRing(Look.of(context).palette.accent, inside: true)
                : null,
            child: child,
          ),
          child: SingleChildScrollView(
            controller: _scroll,
            child: widget.child,
          ),
        ),
      ),
    ),
  );
}
