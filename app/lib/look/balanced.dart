import 'package:flutter/widgets.dart';

/// Large words whose lines are about as long as each other, so that none is
/// left alone on the last.
class Balanced extends StatelessWidget {
  const Balanced(this.text, {super.key, required this.style});
  final String text;
  final TextStyle style;

  @override
  Widget build(BuildContext context) {
    // Large as they are, they need less of what makes text larger.
    final scaler = MediaQuery.textScalerOf(context).clamp(maxScaleFactor: 1.3);
    return LayoutBuilder(
      builder: (context, room) {
        final words = TextPainter(
          text: TextSpan(
            text: text,
            style: DefaultTextStyle.of(context).style.merge(style),
          ),
          textDirection: Directionality.of(context),
          textScaler: scaler,
        )..layout(maxWidth: room.maxWidth);
        final lines = words.computeLineMetrics().length;
        // The narrowest that needs no more lines and breaks no word.
        var least = words.minIntrinsicWidth.clamp(0.0, room.maxWidth);
        var most = room.maxWidth;
        while (lines > 1 && most - least > 1) {
          final width = (least + most) / 2;
          words.layout(maxWidth: width);
          if (words.computeLineMetrics().length > lines) {
            least = width;
          } else {
            most = width;
          }
        }
        words.dispose();
        return Align(
          alignment: Alignment.centerLeft,
          heightFactor: 1,
          child: SizedBox(
            width: most,
            child: Text(text, style: style, textScaler: scaler),
          ),
        );
      },
    );
  }
}
