import 'dart:io';

import 'package:flutter/widgets.dart';

import 'agent/failure.dart';
import 'agent/home.dart';
import 'agent/link.dart';
import 'window/app.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(_app());
}

ControlCentre _app() {
  try {
    final link = AgentLink(
      socketPath(Platform.environment, macOS: Platform.isMacOS),
    );
    return ControlCentre(agent: link, readShort: link.shortFiles);
  } on BadSocket catch (why) {
    return ControlCentre(
      agent: ValueNotifier(Down(why)),
      readShort: ({after, required limit}) async => throw why,
    );
  }
}
