import 'package:flutter/widgets.dart';

import '../look/shapes.dart';

/// The control centre's sections, in the order of its navigation. A section
/// not built yet says so, and how to do the same in a terminal until then
/// ([until]).
enum Section {
  week('This week'),
  search('Search'),
  review(
    'Review',
    until:
        'Until it is, “fri review” in a terminal lists the questions '
        'waiting, and answers them.',
  ),
  history('History'),
  devices(
    'Devices',
    until:
        'Until it is, “fri devices” in a terminal lists your devices, and '
        '“fri status” the places with copies.',
  ),
  rules(
    'Rules',
    until:
        'Until it is, “fri rules” in a terminal shows how many copies each '
        'file should have, and which files lack some.',
  );

  const Section(this.label, {this.until});

  final String label;
  final String? until;

  Path get icon => switch (this) {
    week => Shapes.week,
    search => Shapes.search,
    review => Shapes.review,
    history => Shapes.history,
    devices => Shapes.devices,
    rules => Shapes.rules,
  };
}
