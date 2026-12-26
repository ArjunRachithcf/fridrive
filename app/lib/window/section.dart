import 'package:flutter/widgets.dart';

import '../look/shapes.dart';

/// The control centre's sections, in the order of its navigation. These are
/// names of screens: what is on them keeps the names of the glossary.
enum Section {
  week('This week'),

  /// The search, a File's Versions and the Trash.
  files('Files'),

  /// The Devices that ask to join, and the Review queue.
  questions('Questions'),

  /// The Devices, and the other places with Copies.
  places('Places'),
  rules('Rules');

  const Section(this.label);

  final String label;

  Path get icon => switch (this) {
    week => Shapes.week,
    files => Shapes.files,
    questions => Shapes.questions,
    places => Shapes.places,
    rules => Shapes.rules,
  };
}
