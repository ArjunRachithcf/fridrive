import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/app.dart';
import 'package:fridrive/window/this_week.dart';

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

/// When the window is looked at.
final now = DateTime(2026, 12, 23, 14, 30);

/// [now] less [ago], as the Agent writes times.
int past(Duration ago) => now.subtract(ago).millisecondsSinceEpoch;

Live live([
  Json rest = const {},
  Map<String, String> names = const {},
  int read = 0,
]) => Live(Status.fromJson(statusReply(rest)), names: names, read: read);

/// A File short of the Rule.
Json shortFile(int n) => {
  'id': 'f$n',
  'path': '/home/ada/Pictures/lake $n.jpg',
  'copies': 1,
  'media': 1,
  'offsite': 0,
};

/// A `status` with something of every kind the page shows.
final Json everything = {
  'health': 'incomplete',
  'devices': 2,
  'files': 1204,
  'files_short': 12,
  'short': [for (var n = 0; n < 5; n++) shortFile(n)],
  'rule': {'min_copies': 2, 'media': 2, 'offsite': 1},
  'questions': 2,
  'why_incomplete': [
    {'kind': 'folder_missing', 'path': '/home/ada/Music', 'what': 'x'},
  ],
  'alerts': [
    {
      'id': 'store_failing:c',
      'kind': 'store_failing',
      'what': 'x',
      'why': 'x',
      'since_ms': past(const Duration(days: 3)),
      'store': 'c',
    },
  ],
  'joins_asked': [
    {'device': 'cccccccc3', 'code': '123-456'},
  ],
  'stores': [
    {
      'id': 'a',
      'kind': 'vault',
      'last_copy_ms': past(const Duration(minutes: 5)),
    },
    for (final (id, days) in [('b', 0), ('c', 3)])
      {
        'id': id,
        'kind': 'local_disk',
        'path': '/media/$id',
        'copies_to_put': 3,
        'failing': {
          'since_ms': past(Duration(days: days, minutes: 3)),
          'kind': 'not_there',
          'why': 'x',
        },
      },
  ],
  'syncs': [
    {
      'device': 'aaaaaaaa1',
      'failing': {
        'since_ms': past(const Duration(hours: 8)),
        'kind': 'unreachable',
        'why': 'x',
      },
    },
  ],
};

extension Shown on WidgetTester {
  /// Shows the window, as a system set up like this would.
  Future<ValueNotifier<AgentState>> show(
    AgentState state, {
    Brightness brightness = Brightness.dark,
    bool reduceMotion = false,
    bool highContrast = false,
    double textScale = 1,
    Size size = const Size(1280, 860),
    ReadShort? readShort,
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
        child: ControlCentre(
          agent: agent,
          clock: () => now,
          readShort:
              readShort ??
              ({after, required limit}) async => fail('no page was asked for'),
        ),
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
