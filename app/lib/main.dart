import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import 'agent/failure.dart';
import 'agent/home.dart';
import 'agent/link.dart';
import 'window/app.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(ControlCentre(agent: _agent()));
}

ValueListenable<AgentState> _agent() {
  try {
    return AgentLink(socketPath(Platform.environment, macOS: Platform.isMacOS));
  } on BadSocket catch (why) {
    return ValueNotifier(Down(why));
  }
}
