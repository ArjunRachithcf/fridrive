import 'package:flutter/widgets.dart';

import '../look/shapes.dart';

/// The control centre's sections, in the order of its navigation.
enum Section {
  week('This week'),
  search('Search'),
  review('Review'),
  history('History'),
  devices('Devices'),
  rules('Rules');

  const Section(this.label);

  final String label;

  Path get icon => switch (this) {
    week => Shapes.week,
    search => Shapes.search,
    review => Shapes.review,
    history => Shapes.history,
    devices => Shapes.devices,
    rules => Shapes.rules,
  };
}
