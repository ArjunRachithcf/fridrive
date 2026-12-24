import 'dart:async';
import 'dart:io';
import 'dart:math';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/connection.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/desktop/desktop.dart';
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

/// When the window is looked at.
final now = DateTime(2026, 12, 23, 14, 30);

/// [now] less [ago], as the Agent writes times.
int past(Duration ago) => now.subtract(ago).millisecondsSinceEpoch;

Live live([
  Json rest = const {},
  Map<String, String> names = const {},
  int read = 0,
]) => Live(
  Status.fromJson(statusReply(rest)),
  names: names,
  self: 'dddddddd4',
  read: read,
);

/// This Device's Vault, another Device's, a disk and Proton Drive.
final stores = <Json>[
  {'id': 'here', 'kind': 'vault'},
  {'id': 'studio', 'kind': 'vault', 'device': 'aaaaaaaa1'},
  {'id': 'disk', 'kind': 'local_disk', 'path': '/media/disk'},
  {'id': 'proton', 'kind': 'proton', 'folder': '/my-files/FriDrive'},
];

const names = {'aaaaaaaa1': 'studio', 'dddddddd4': 'laptop'};

/// A File as `files` lists it.
Json listed(
  String id,
  Object path, {
  Duration changed = const Duration(days: 20),
  bool here = true,
  Duration? trashed,
}) => {
  'id': id,
  'path': path,
  'size': 3000,
  'placeholder': !here,
  'changed_ms': past(changed),
  if (trashed != null) 'trashed_ms': past(trashed),
};

/// A Version, saved [ago].
Json version(
  String id,
  Duration ago, {
  Object path = '/home/ada/Pictures/lake 1.jpg',
  int size = 3000,
  List<String>? stores = const ['here', 'proton'],
  String device = 'dddddddd4',
}) => {
  'id': id,
  'recorded_ms': past(ago),
  'size': size,
  'path': path,
  if (stores != null) ...{'device': device, 'stores': stores},
};

/// A question about the Files [first], there first, and [id], found on
/// [device]; each has one Version, named after it.
Json question(
  String id, {
  String first = 'first',
  Object path = '/home/ada/Documents/plan.odt',
  String device = 'aaaaaaaa1',
  Duration asked = const Duration(days: 1),
  (int, Duration) there = const (3000, Duration(days: 3)),
  (int, Duration) found = const (4200, Duration(days: 1)),
  Object? firstPath = '/home/ada/Documents/plan.odt',
  String? onTop,
  Object? apart = '/home/ada/Documents/plan (aaaaaaaa).odt',
}) => {
  'id': id,
  'path': path,
  'device': device,
  'asked_ms': past(asked),
  'there_first_file': first,
  'there_first_path': ?firstPath,
  'on_top': onTop ?? '$id-v',
  'apart': ?apart,
  'seen': 'seen $id',
  for (final (key, file, (size, ago)) in [
    ('there_first', first, there),
    ('found', id, found),
  ])
    key: {'version': '$file-v', 'size': size, 'modified_ms': past(ago)},
};

/// What `versions` replies.
Json history(
  String id,
  List<Json> versions, {
  Object path = '/home/ada/Pictures/lake 1.jpg',
  Object? onDisk,
  String? holds,
  Duration? trashed,
}) => {
  'id': id,
  'path': path,
  'on_disk': ?onDisk,
  'on_disk_version': ?holds,
  if (trashed != null) 'trashed_ms': past(trashed),
  'versions': versions,
};

/// The Agent's calls, answered from what the test puts in it.
class FakeCalls implements AgentCalls {
  /// Lists as `files` would, and what each File's `versions` are.
  var files_ = <Json>[];
  var trash = <Json>[];
  var histories = <String, Json>{};

  /// Set, every call but `start` fails so.
  AgentFailure? broken;

  /// Set, `files` answers once this completes.
  Completer<void>? hold;

  /// Set, `versions` answers once this completes.
  Completer<void>? holdVersions;

  /// Whether it is an Agent that knows no Trash.
  var old = false;

  final asked = <({String query, String? after, int limit, bool trashed})>[];
  final started = <FakeOperation>[];

  Future<ShortFiles> Function({String? after, required int limit})? short;

  @override
  Future<ShortFiles> shortFiles({String? after, required int limit}) =>
      (short ?? ({after, required limit}) => fail('no page was asked for'))(
        after: after,
        limit: limit,
      );

  @override
  Future<FileList> files({
    required String query,
    String? after,
    required int limit,
    bool trashed = false,
  }) async {
    asked.add((query: query, after: after, limit: limit, trashed: trashed));
    final all = [
      for (final file in trashed && !old ? trash : files_)
        if (FileEntry.fromJson(file).path.display
            .toLowerCase()
            .contains(query.toLowerCase()))
          file,
    ];
    await hold?.future;
    if (broken case final why?) throw why;
    final from = after == null ? 0 : int.parse(after);
    final to = (from + limit).clamp(0, all.length);
    return FileList.fromJson({
      'files': all.sublist(from, to),
      if (to < all.length) 'next': '$to',
    });
  }

  @override
  Future<FileVersions> versions(String file) async {
    await holdVersions?.future;
    if (broken case final why?) throw why;
    return switch (histories[file]) {
      final history? => FileVersions.fromJson(history),
      null => throw refused('no_such_file'),
    };
  }

  /// The questions waiting, as `review` gives them, and what was answered.
  var questions = <Json>[];
  final answers = <({SamePath question, bool oneFile})>[];

  /// What the next answers give, in turn; else each is taken.
  final answering = <Future<Json>>[];

  @override
  Future<ReviewPage> review({String? after, required int limit}) async {
    await hold?.future;
    if (broken case final why?) throw why;
    final from = after == null ? 0 : int.parse(after);
    final to = min(from + limit, questions.length);
    return ReviewPage.fromJson({
      'questions': questions.sublist(from, to),
      if (to < questions.length) 'next': '$to',
    });
  }

  @override
  Future<Answered> answer(SamePath question, {required bool oneFile}) async {
    answers.add((question: question, oneFile: oneFile));
    if (answering.isNotEmpty) {
      return Answered.fromJson(await answering.removeAt(0));
    }
    questions = [
      for (final each in questions)
        if (each['id'] != question.id) each,
    ];
    return Answered.fromJson({'path': question.path.json, 'file': question.id});
  }

  @override
  Future<Operation> start(String method, Json params) async {
    if (broken case final why?) throw why;
    final operation = FakeOperation(method, params);
    started.add(operation);
    return operation;
  }
}

Refused refused(String reason, [Json data = const {}]) => Refused(
  RpcError.fromJson({
    'code': -32003,
    'message': 'ENGLISH',
    'data': {'reason': reason, ...data},
  }),
);

class FakeOperation implements Operation {
  FakeOperation(this.method, this.params);
  final String method;
  final Json params;
  final _ended = Completer<Json>();
  var cancels = 0;

  /// What `cancel` answers.
  var stops = true;

  @override
  final ValueNotifier<Progress?> progress = ValueNotifier(null);
  @override
  Future<Json> get ended => _ended.future;

  @override
  Future<bool> cancel() async {
    cancels++;
    if (stops) fails(refused('cancelled'));
    return stops;
  }

  void tells(Json json) => progress.value = Progress.fromJson(json);
  void ends(Json result) => _ended.complete(result);
  void fails(AgentFailure why) => _ended.completeError(why);

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// What was started outside the app, none of which was.
final ran = <(String, List<String>)>[];

/// A desktop that starts nothing.
Desktop fakeDesktop({String home = '/nonexistent', bool macOS = false}) =>
    Desktop(
      {'HOME': home},
      macOS: macOS,
      start: (program, arguments) async {
        ran.add((program, arguments));
        return 0;
      },
    );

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

/// The Files of `question('q1')`, the one there first on this Device's disk.
Map<String, Json> get asked => {
  for (final (file, device, here) in [
    ('first', 'dddddddd4', true),
    ('q1', 'aaaaaaaa1', false),
    ('q2', 'aaaaaaaa1', false),
  ])
    file: history(
      file,
      [
        version(
          '$file-v',
          const Duration(days: 1),
          path: '/home/ada/Documents/plan.odt',
          device: device,
          stores: here ? ['here'] : ['studio'],
        ),
      ],
      path: '/home/ada/Documents/plan.odt',
      onDisk: here ? '/home/ada/Documents/plan.odt' : null,
    ),
};

/// A few Files, one on another Device only and one in the Trash, the first
/// with several Versions.
FakeCalls library() => FakeCalls()
  ..files_ = [
    listed('f1', '/home/ada/Pictures/lake 1.jpg'),
    listed('f2', '/home/ada/Pictures/lake 2.jpg', here: false),
  ]
  ..trash = [
    listed(
      't1',
      '/home/ada/Pictures/lake 3.jpg',
      trashed: const Duration(days: 1),
    ),
  ]
  ..questions = [question('q1'), question('q2')]
  ..histories = {
    ...asked,
    'f1': history('f1', [
      version(
        'v1',
        const Duration(days: 60),
        path: '/home/ada/Pictures/a lake.jpg',
        device: 'aaaaaaaa1',
      ),
      version('v2', const Duration(days: 9), stores: ['proton']),
      version('v3', const Duration(hours: 5), size: 4000),
      version('v4', const Duration(minutes: 5)),
    ], onDisk: '/home/ada/Pictures/lake 1.jpg'),
    'f2': history('f2', [
      version('w', const Duration(days: 20), stores: ['studio']),
    ], path: '/home/ada/Pictures/lake 2.jpg'),
  };

extension Shown on WidgetTester {
  /// Goes through Search and History of [library], as they are when used,
  /// and has [look] look at each.
  Future<void> everyFileScreen(Future<void> Function(String where) look) async {
    Future<void> tapOn(Finder finder) async {
      await ensureVisible(finder);
      await tap(finder);
      await pumpAndSettle();
    }

    await tapOn(find.text('Search').first);
    await enterText(find.byType(EditableText), 'lake');
    await pumpAndSettle();
    await look('a search');
    await tapOn(find.text('lake 2.jpg'));
    await look('a file that is elsewhere');
    await tapOn(find.text('Get a copy'));
    await look('a copy going on');
    final calls = widget<ControlCentre>(find.byType(ControlCentre)).calls;
    (calls as FakeCalls).started.last.fails(refused('unreachable'));
    await pumpAndSettle();
    await look('a copy that failed');
    await tapOn(find.text('lake 1.jpg'));
    await tapOn(find.bySemanticsLabel('4 versions'));
    await look('the versions');
    await sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await pumpAndSettle();
    await tapOn(find.text('Restore'));
    calls.started.last.ends({
      'path': '/home/ada/Pictures/lake 1.jpg',
      'put_back': false,
      'already_newest': false,
      'replaced': 'v4',
    });
    await pumpAndSettle();
    await sendKeyEvent(LogicalKeyboardKey.home);
    await pumpAndSettle();
    await look('a version restored');
    await tapOn(find.text('Trash'));
    await look('the Trash');
    await tapOn(find.text('Search').first);
    await enterText(find.byType(EditableText), 'nothing like it');
    await pumpAndSettle();
    await look('nothing found');
    await tapOn(find.text('Review').first);
    await look('a question');
    await pump(const Duration(seconds: 2));
    await tapOn(find.text('Two files').last);
    await look('a question answered, and the next');
    await sendKeyEvent(LogicalKeyboardKey.arrowRight);
    calls.questions = [];
    await pump(const Duration(seconds: 2));
    await tapOn(find.text('One file').last);
    await look('all settled');
  }

  /// Shows the window, as a system set up like this would.
  Future<ValueNotifier<AgentState>> show(
    AgentState state, {
    Brightness brightness = Brightness.dark,
    bool reduceMotion = false,
    bool highContrast = false,
    double textScale = 1,
    Size size = const Size(1280, 860),
    AgentCalls? calls,
    Desktop? desktop,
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
    ran.clear();
    final agent = ValueNotifier(state);
    addTearDown(agent.dispose);
    await pumpWidget(
      RepaintBoundary(
        key: _screen,
        child: ControlCentre(
          agent: agent,
          clock: () => now,
          calls: calls ?? FakeCalls(),
          desktop: desktop ?? fakeDesktop(),
        ),
      ),
    );
    return agent;
  }

  /// Lets files outside be read and written until [there].
  Future<void> outside(bool Function() there) async {
    for (var i = 0; !there(); i++) {
      if (i == 2000) fail('it never happened');
      await runAsync(() => Future<void>.delayed(Duration.zero));
      await pump();
    }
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
