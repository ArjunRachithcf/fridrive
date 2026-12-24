import 'dart:io';

import 'package:flutter/widgets.dart';

import 'agent/failure.dart';
import 'agent/home.dart';
import 'agent/link.dart';
import 'desktop/desktop.dart';
import 'window/app.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(_app());
}

ControlCentre _app() {
  final link = _link();
  return ControlCentre(
    agent: link,
    calls: link,
    desktop: Desktop(Platform.environment, macOS: Platform.isMacOS),
  );
}

AgentLink _link() {
  try {
    return AgentLink(socketPath(Platform.environment, macOS: Platform.isMacOS));
  } on BadSocket catch (why) {
    return AgentLink.none(why);
  }
}
