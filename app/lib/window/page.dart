import 'package:flutter/widgets.dart';

import '../look/glass.dart';
import '../look/shapes.dart';
import '../look/tokens.dart';
import 'section.dart';
import 'status_line.dart';

/// The page of a section. This week says how the Agent is; the others say
/// that they are not built yet.
class SectionPage extends StatelessWidget {
  const SectionPage({super.key, required this.section, required this.status});

  final Section section;
  final StatusLine status;

  @override
  Widget build(BuildContext context) {
    final (headline, details) = switch (section.until) {
      null => (
        status.headline,
        [...status.details, 'The rest of This week is not in this app yet.'],
      ),
      final until => ('${section.label} is not in this app yet', [until]),
    };
    final palette = Look.of(context).palette;
    return SingleChildScrollView(
      padding: const EdgeInsets.fromLTRB(20, 22, 30, 40),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            header: true,
            child: Text(section.label, style: Type.title),
          ),
          const SizedBox(height: 16),
          Glass(
            radius: Corner.mainCard,
            padding: const EdgeInsets.fromLTRB(24, 22, 24, 24),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(headline, style: Type.headline),
                for (final detail in details) ...[
                  const SizedBox(height: 4),
                  Text(detail, style: TextStyle(color: palette.fg2)),
                ],
                const SizedBox(height: 4),
                Herd(key: ValueKey(section)),
              ],
            ),
          ),
        ],
      ),
    );
  }
}
