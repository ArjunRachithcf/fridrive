import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/app.dart';

import '../agent/fake_agent.dart' show statusReply;

export '../agent/fake_agent.dart' show statusReply;

final _screen = GlobalKey();

/// The app's own fonts, which tests otherwise draw as boxes.
Future<void> loadFonts() async {
  for (final (family, files) in const [
    ('Inter', ['Inter-Regular', 'Inter-SemiBold', 'Inter-Bold']),
    ('Space Grotesk', ['SpaceGrotesk-Regular', 'SpaceGrotesk-Bold']),
  ]) {
    final loader = FontLoader(family);
    for (final file in files) {
      final bytes = File('fonts/$file.ttf').readAsBytesSync();
      loader.addFont(Future.value(ByteData.sublistView(bytes)));
    }
    await loader.load();
  }
}

Live live([Json rest = const {}]) => Live(Status.fromJson(statusReply(rest)));

extension Shown on WidgetTester {
  /// Shows the window, as a system set up like this would.
  Future<ValueNotifier<AgentState>> show(
    AgentState state, {
    Brightness brightness = Brightness.dark,
    bool reduceMotion = false,
    bool highContrast = false,
    double textScale = 1,
    Size size = const Size(1280, 860),
  }) async {
    view.devicePixelRatio = 1;
    view.physicalSize = size;
    platformDispatcher.platformBrightnessTestValue = brightness;
    platformDispatcher.textScaleFactorTestValue = textScale;
    platformDispatcher.accessibilityFeaturesTestValue =
        FakeAccessibilityFeatures(
          disableAnimations: reduceMotion,
          highContrast: highContrast,
        );
    addTearDown(view.reset);
    addTearDown(platformDispatcher.clearAllTestValues);
    final agent = ValueNotifier(state);
    addTearDown(agent.dispose);
    await pumpWidget(
      RepaintBoundary(
        key: _screen,
        child: ControlCentre(agent: agent),
      ),
    );
    return agent;
  }

  /// What the window looks like now.
  Future<Pixels> pixels() async {
    final screen =
        _screen.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    return (await runAsync(() async {
      final image = await screen.toImage();
      final bytes = await image.toByteData(
        format: ui.ImageByteFormat.rawStraightRgba,
      );
      final width = image.width;
      image.dispose();
      return Pixels(bytes!, width);
    }))!;
  }
}

class Pixels {
  Pixels(this._bytes, this._width);
  final ByteData _bytes;
  final int _width;

  Color at(Offset point) {
    final i = (point.dy.toInt() * _width + point.dx.toInt()) * 4;
    return Color.fromARGB(
      _bytes.getUint8(i + 3),
      _bytes.getUint8(i),
      _bytes.getUint8(i + 1),
      _bytes.getUint8(i + 2),
    );
  }
}
