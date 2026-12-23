import 'package:flutter/widgets.dart';

import '../look/shapes.dart';

/// The control centre's sections, in the order of its navigation. A section
/// not built yet says so, and how to do the same in a terminal until then
/// ([until]).
enum Section {
  week('This week'),
  search(
    'Search',
    until:
        'Until it is, “fri files” with a few letters of a File\'s path '
        'finds it from a terminal.',
  ),
  review(
    'Review',
    until:
        'Until it is, “fri review” in a terminal lists the questions '
        'waiting, and answers them.',
  ),
  history(
    'History',
    until:
        'Until it is, “fri versions” in a terminal lists the Versions of a '
        'File, and “fri restore” brings one back.',
  ),
  devices(
    'Devices',
    until:
        'Until it is, “fri devices” in a terminal lists the Devices, and '
        '“fri status” the Stores.',
  ),
  rules(
    'Rules',
    until:
        'Until it is, “fri rules” in a terminal shows the Rule, and the '
        'Files short of it.',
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
