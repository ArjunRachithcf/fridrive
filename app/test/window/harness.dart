import 'dart:async';
import 'dart:io';
import 'dart:math';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/connection.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/desktop/desktop.dart';
import 'package:fridrive/look/alp.dart';
import 'package:fridrive/look/tokens.dart';
import 'package:fridrive/window/app.dart';
import 'package:fridrive/window/bar.dart';
import 'package:fridrive/window/time_line.dart';

import '../agent/fake_agent.dart' show statusReply;

export '../agent/fake_agent.dart' show statusReply;

final _screen = GlobalKey();

/// The app's own fonts, which tests otherwise draw as boxes.
Future<void> loadFonts() async {
  for (final (family, file) in const [
    ('Jost', 'Jost'),
    ('Red Hat Text', 'RedHatText'),
  ]) {
    final bytes = File('fonts/$file.ttf').readAsBytesSync();
    final loader = FontLoader(family)
      ..addFont(Future.value(ByteData.sublistView(bytes)));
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
  devices: [
    for (final key in {'dddddddd4', ...names.keys})
      DeviceEntry.fromJson({
        'device': key,
        'this': key == 'dddddddd4',
        'name': ?names[key],
        'platform': 'linux',
      }),
  ],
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

/// A week in which something was done.
final aWeek = <int, Json>{
  0: {
    'versions': 3,
    'files': 1,
    'path': '/home/ada/Documents/thesis.odt',
    'device': 'aaaaaaaa1',
  },
  1: {
    'versions': 58,
    'files': 46,
    'added': 41,
    'path': '/home/ada/Pictures',
    'device': 'dddddddd4',
  },
  3: {'versions': 12, 'files': 7, 'trashed': 2, 'path': '/home/ada'},
  5: {'trashed': 1, 'path': '/home/ada/Documents/old plan.odt'},
};

/// Ten Devices, this one the third, and eight other places, in every state.
final manyNames = {
  'dddddddd4': 'laptop',
  for (var n = 0; n < 9; n++) 'aaaaaaaa$n': 'device number $n',
};
final Json manyPlaces = {
  'files': 1204,
  'devices': 10,
  'health': 'incomplete',
  'why_incomplete': [
    {'kind': 'not_approved_by', 'device': 'aaaaaaaa5', 'what': 'x'},
  ],
  'syncs': [
    for (var n = 0; n < 9; n++)
      {
        'device': 'aaaaaaaa$n',
        'last_sync_ms': ?(n == 4 ? null : past(Duration(hours: n * 7))),
        if (n == 1) 'held_back': 'reused',
        if (n == 2) 'catching_up': true,
        if (n == 3)
          'failing': {
            'since_ms': past(const Duration(hours: 8)),
            'kind': 'unreachable',
            'why': 'x',
          },
      },
  ],
  'stores': [
    {'id': 'here', 'kind': 'vault', 'last_copy_ms': past(Duration.zero)},
    for (var n = 0; n < 9; n++)
      {'id': 'v$n', 'kind': 'vault', 'device': 'aaaaaaaa$n'},
    for (var n = 0; n < 6; n++)
      {
        'id': 'd$n',
        'kind': 'local_disk',
        'path': '/media/disk $n with a long name',
        'last_copy_ms': ?(n == 1 ? null : past(Duration(days: n))),
        if (n == 2) ...{'copies_to_put': 300, 'putting': true},
        if (n < 3) 'space': {'free': 120000000000, 'total': 500000000000},
        if (n == 3)
          'failing': {
            'since_ms': past(const Duration(hours: 8)),
            'kind': 'not_there',
            'why': 'x',
          },
      },
    for (var n = 0; n < 2; n++)
      {
        'id': 'p$n',
        'kind': 'proton',
        'folder': '/my-files/FriDrive $n',
        if (n == 1)
          'failing': {
            'since_ms': past(const Duration(days: 8)),
            'kind': 'signed_out',
            'why': 'x',
          },
      },
  ],
  'alerts': [
    {
      'id': 'store_failing:p1',
      'kind': 'store_failing',
      'what': 'x',
      'why': 'x',
      'since_ms': past(const Duration(days: 8)),
      'store': 'p1',
    },
  ],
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

/// What `cost` replies.
Json costing({
  int copies = 0,
  int versions = 0,
  int files = 0,
  (int, int)? unreached,
  int short = 0,
  bool unmeetable = false,
  List<Json> stores = const [],
  String seen = 'seen',
}) => {
  'copies': copies,
  'versions_lost': versions,
  'files_lost': files,
  'versions_unreached': unreached?.$1 ?? versions,
  'files_unreached': unreached?.$2 ?? files,
  'files_short': short,
  'unmeetable': unmeetable,
  'stores': stores,
  'seen': seen,
};

/// What `rule_effect` replies.
Json effect({
  Json? unmeetable,
  int files = 0,
  int copies = 0,
  Map<String, int> letGo = const {},
  List<String> stores = const ['here'],
  String seen = 'seen',
}) => {
  'unmeetable': ?unmeetable,
  'files_short': files,
  'copies_short': copies,
  'let_go': [
    for (final MapEntry(:key, :value) in letGo.entries)
      {'device': key, 'copies': value},
  ],
  'stores': stores,
  'seen': seen,
};

/// Stores that lack something of each kind, for which every step is known.
final Json lacking = {
  'needs': [
    {'offsite': 1},
    {
      'media': {
        'more': 1,
        'of': ['external_disk', 'cloud'],
      },
    },
    {'stores': 2},
  ],
  'ways': [
    [
      {'step': 'add_proton_store'},
    ],
    [
      {'step': 'add_store'},
      {'step': 'add_proton_store'},
    ],
    [
      {'step': 'invite'},
      {'step': 'add_store'},
    ],
  ],
  'meetable': {'min_copies': 1, 'media': 1, 'offsite': 0},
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

  final asked =
      <
        ({String query, String? after, int limit, bool trashed, bool unreached})
      >[];
  final started = <FakeOperation>[];

  Future<ShortFiles> Function({String? after, required int limit})? short;

  @override
  Future<ShortFiles> shortFiles({String? after, required int limit}) =>
      (short ?? ({after, required limit}) => fail('no page was asked for'))(
        after: after,
        limit: limit,
      );

  /// What was kept on days, by how many days ago; nothing on the others.
  var done = <int, Json>{};

  /// The days asked about, each time.
  final daysAsked = <List<int>>[];

  @override
  Future<Activity> activity(List<int> days) async {
    daysAsked.add(days);
    if (broken case final why?) throw why;
    Json on(int day, Json rest) => {
      'from_ms': day,
      'versions': 0,
      'files': 0,
      'added': 0,
      'trashed': 0,
      ...rest,
    };
    int sum(String what) =>
        [for (final day in done.values) day[what] as int? ?? 0]
            .fold(0, (a, b) => a + b);
    return Activity.fromJson({
      'all': on(days.first, {
        for (final what in ['versions', 'files', 'added', 'trashed'])
          what: sum(what),
      }),
      'days': [
        for (final (n, day) in days.indexed)
          on(day, done[days.length - 1 - n] ?? const {}),
      ],
    });
  }

  /// The Files asked for by their ids, each time.
  final askedById = <List<String>>[];

  @override
  Future<FileList> files({
    required String query,
    String? after,
    required int limit,
    bool trashed = false,
    bool unreached = false,
  }) async {
    asked.add((
      query: query,
      after: after,
      limit: limit,
      trashed: trashed,
      unreached: unreached,
    ));
    // As it was when asked, the newest first; those of one time as they are.
    final all = [
      for (final file in trashed ? trash : files_)
        if (FileEntry.fromJson(file).path.display
                .toLowerCase()
                .contains(query.toLowerCase()) &&
            (!unreached || file['unreached'] != null))
          file,
    ];
    int time(Json file) =>
        file[trashed ? 'trashed_ms' : 'changed_ms'] as int? ?? 0;
    mergeSort(all, compare: (a, b) => time(b).compareTo(time(a)));
    await hold?.future;
    if (broken case final why?) throw why;
    // A place names the File before it, and when that changed.
    final from = switch (after?.split(' ')) {
      [final ms, final id] => () {
        final at = all.indexWhere((f) => f['id'] == id && '${time(f)}' == ms);
        return at >= 0
            ? at + 1
            : all.where((f) => time(f) >= int.parse(ms)).length;
      }(),
      _ => 0,
    };
    final to = min(from + limit, all.length);
    return FileList.fromJson({
      'files': all.sublist(from, to),
      if (to < all.length) 'next': '${time(all[to - 1])} ${all[to - 1]['id']}',
    });
  }

  @override
  Future<List<FileEntry>> filesById(List<String> ids) async {
    askedById.add(ids);
    if (broken case final why?) throw why;
    return [
      for (final id in ids)
        for (final file in [...files_, ...trash])
          if (file['id'] == id) FileEntry.fromJson(file),
    ];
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

  /// What the next invites give; else a made-up one, for ten minutes.
  final inviting = <Future<Invite>>[];
  var invites = 0;

  @override
  Future<Invite> invite() async {
    invites++;
    if (broken case final why?) throw why;
    if (inviting.isNotEmpty) return inviting.removeAt(0);
    return Invite.fromJson({
      'id': 'invite $invites',
      'ticket': 'madeup-ticket-$invites',
      'until_ms': now.add(const Duration(minutes: 10)).millisecondsSinceEpoch,
    });
  }

  /// What was asked of Devices, as words.
  final toDevices = <String>[];

  /// Why the next of those fail, in turn; else each is done.
  final failing = <AgentFailure>[];

  Future<void> _do(String what) async {
    toDevices.add(what);
    if (failing.isNotEmpty) throw failing.removeAt(0);
  }

  @override
  Future<void> refuse(JoinAsking asking) =>
      _do('refuse ${asking.device} for ${asking.id}');

  @override
  Future<void> renameDevice(String key, String name) =>
      _do('rename $key $name');

  @override
  Future<void> removeDevice(String key, Cost cost) =>
      _do('remove $key at ${cost.seen}');

  @override
  Future<void> removeStore(String id, Cost cost) =>
      _do('remove $id at ${cost.seen}, ${cost.versionsLost} lost');

  /// What each Rule would do, by its numbers, and what was asked.
  var effects = <(int, int, int), Json>{};
  final rules = <(int, int, int)>[];

  /// Set, `rule_effect` answers once this completes.
  Completer<void>? holdEffect;

  @override
  Future<RuleEffect> ruleEffect(Rule rule) async {
    final asked = (rule.copies, rule.media, rule.offsite);
    rules.add(asked);
    await holdEffect?.future;
    if (broken case final why?) throw why;
    if (rule.media > rule.copies || rule.offsite > rule.copies) {
      throw refused('bad_rule');
    }
    return RuleEffect.fromJson(effects[asked] ?? effect());
  }

  @override
  Future<void> setRule(Rule rule, RuleEffect effect) => _do(
    'rule ${rule.copies} ${rule.media} ${rule.offsite} as ${effect.seen}',
  );

  @override
  Future<void> addStore(WirePath folder, {bool sameDisk = false}) =>
      _do('add ${folder.display}${sameDisk ? ' all the same' : ''}');

  /// What each step costs, and what was asked.
  Json? cost_ = costing();
  final costs = <(CostOf, String)>[];

  @override
  Future<Cost> cost(CostOf step, String id) async {
    costs.add((step, id));
    if (broken case final why?) throw why;
    return switch (cost_) {
      final cost? => Cost.fromJson(cost),
      null => throw refused('no_such_device'),
    };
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
Desktop fakeDesktop({
  String home = '/nonexistent',
  bool macOS = false,
  Future<String?> Function()? pick,
}) => Desktop(
  {'HOME': home},
  macOS: macOS,
  start: (program, arguments) async {
    ran.add((program, arguments));
    return 0;
  },
  pick: pick ?? () async => null,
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
    {'id': 'r1', 'device': 'cccccccc3', 'code': '123-456'},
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
    't1': history(
      't1',
      [
        version(
          't',
          const Duration(days: 9),
          path: '/home/ada/Pictures/lake 3.jpg',
        ),
      ],
      path: '/home/ada/Pictures/lake 3.jpg',
      trashed: const Duration(days: 1),
    ),
    'f2': history('f2', [
      version('w', const Duration(days: 20), stores: ['studio']),
    ], path: '/home/ada/Pictures/lake 2.jpg'),
  };

/// The File picked, by the [name] over its Versions.
Finder titled(String name) => find.byWidgetPredicate(
  (widget) =>
      widget is Text && widget.data == name && widget.style == Type.title,
);

extension Shown on WidgetTester {
  /// Taps on [finder], scrolled to where it can be hit.
  Future<void> tapOn(Finder finder) async {
    // Where a list scrolls in a page that scrolls, the page is only right
    // once the list was drawn.
    for (var i = 0; i < 3 && finder.hitTestable().evaluate().isEmpty; i++) {
      await ensureVisible(finder);
      await pumpAndSettle();
    }
    await tap(finder);
    await pumpAndSettle();
  }

  /// Goes through Files and Questions of [library], as they are when used,
  /// and has [look] look at each.
  Future<void> everyFileScreen(Future<void> Function(String where) look) async {
    await tapOn(find.bySemanticsLabel(FindBar.label));
    await look('something to do');
    await enterText(find.byType(EditableText), 'la');
    await pumpAndSettle();
    await look('something found');
    await sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpAndSettle();

    /// Back to the list, where a File opened took its place.
    Future<void> back() async {
      final way = find.textContaining(RegExp('^(All files|Back to the Trash)'));
      if (way.evaluate().isNotEmpty) await tapOn(way);
    }

    await tapOn(find.text('Files').first);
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
    await back();
    await tapOn(find.text('lake 1.jpg').first);
    await look('the versions');
    widget<TimeLine>(find.byType(TimeLine)).focus!.requestFocus();
    await pump();
    await sendKeyEvent(LogicalKeyboardKey.arrowLeft);
    await pumpAndSettle();
    await tapOn(find.text('Restore this version'));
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
    await enterText(find.byType(EditableText), '');
    await pumpAndSettle();
    await look('the Library');
    await tapOn(find.text('List'));
    await look('the Library as a list');
    await tapOn(find.text('Trash'));
    await look('the Trash as a list');
    await tapOn(find.text('Pages'));
    await tapOn(find.text('lake 3.jpg').first);
    await look('the Trash');
    await enterText(find.byType(EditableText), 'nothing like it');
    await pumpAndSettle();
    await look('nothing found');
    await tapOn(find.text('Questions').first);
    await look('a question');
    await pump(const Duration(seconds: 2));
    await tapOn(find.text('They are one file'));
    await pump(const Duration(seconds: 2));
    await look('a question whose files would be one');
    await tapOn(find.text('They are two files'));
    await pump(const Duration(seconds: 2));
    await look('a question whose files would be two');
    await tapOn(find.text('Answer: two files'));
    await look('a question answered, and the next');
    await pump(const Duration(seconds: 2));
    await tapOn(find.text('They are one file'));
    calls.questions = [];
    await pump(const Duration(seconds: 2));
    await tapOn(find.text('Answer: one file'));
    await look('no questions');
  }

  /// Goes through what Places shows of [manyPlaces], and has [look] look at
  /// each.
  Future<void> everyDeviceScreen(
    ValueNotifier<AgentState> agent,
    Future<void> Function(String where) look,
  ) async {
    final calls =
        widget<ControlCentre>(find.byType(ControlCentre)).calls as FakeCalls;
    agent.value = live(manyPlaces, manyNames);
    await pumpAndSettle();
    await tapOn(find.text('Places').first);
    await look('many devices');
    await tapOn(find.text('Let a device in'));
    await look('an invite');
    await tapOn(find.text('Copy the ticket'));
    await look('an invite copied');
    await tapOn(find.text('Hide it'));
    await look('an invite hidden');
    await tapOn(find.text('Close'));
    for (final name in [
      'laptop',
      'device number 1',
      'device number 3',
      'disk 1 with a long name',
      'disk 3 with a long name',
      'Proton Drive, /my-files/FriDrive 0',
    ]) {
      await tapOn(
        find.descendant(of: find.byType(Alp), matching: find.text(name)),
      );
      await look('$name, open');
    }
    calls.cost_ = costing(
      copies: 1204,
      versions: 12,
      files: 3,
      unreached: (60, 20),
      short: 40,
      unmeetable: true,
      stores: [
        {'store': 'x', 'kind': 'local_disk', 'path': '/media/far'},
        {'store': 'y', 'kind': 'proton', 'folder': '/my-files/FriDrive'},
      ],
    );
    await tapOn(
      find.descendant(
        of: find.byType(Alp),
        matching: find.text('device number 1'),
      ),
    );
    await tapOn(find.text('Remove for good…'));
    await look('what removing one costs');
    await enterText(find.byType(EditableText), 'yes');
    await look('a yes typed too soon');
    await pump(const Duration(seconds: 2));
    await enterText(find.byType(EditableText), 'yes');
    await pump();
    await look('a device to be removed');
    await tapOn(find.text('Cancel'));
    await tapOn(find.text('Rename').first);
    await look('a new name');
    await sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpAndSettle();
    agent.value = live({
      ...manyPlaces,
      'joins_asked': [
        {
          'id': 'r1',
          'device': 'cccccccc3',
          'code': '123-456',
          'replaces': 'aaaaaaaa1',
          'until_ms': past(const Duration(minutes: -5)),
        },
        {
          'id': 'r2',
          'device': 'cccccccc4',
          'code': '222-333',
          'recovered': true,
        },
      ],
    }, manyNames);
    await pumpAndSettle();
    await look('devices that ask, among the places');
    await tapOn(find.text('Answer').first);
    await look('a device that asks');
    await pump(const Duration(seconds: 2));
    await tapOn(find.text('It shows this code: let it in'));
    await pump(const Duration(seconds: 2));
    await look('a device that would be let in');
    await tapOn(find.text('Turn it away'));
    await pump(const Duration(seconds: 2));
    await look('a device that would be turned away');
    agent.value = live(manyPlaces, manyNames, 1);
    await pumpAndSettle();
    await look('a device that asks no more');
    await tapOn(find.text('Places').first);
    agent.value = live({
      'stores': [stores.first],
    }, names);
    await pumpAndSettle();
    await look('one device alone');
    calls.failing.add(refused('same_disk'));
    await look('a place that is gone');
    await tapOn(find.text('Add a place for copies'));
    await look('a place to add');
    await tapOn(find.text('A disk'));
    await enterText(find.byType(EditableText), '/media/far');
    await tapOn(find.text('Add'));
    await pump(const Duration(seconds: 2));
    await look('a disk to add');
    await tapOn(find.text('Cancel'));
    await tapOn(find.text('Add a place for copies'));
    await tapOn(find.text('Proton Drive'));
    await look('Proton Drive to add');
    await tapOn(find.text('Add'));
    calls.started.last.fails(refused('signed_out'));
    await pumpAndSettle();
    await tapOn(find.text('Sign in'));
    calls.started.last.tells({
      'step': 'signing_in',
      'url': 'https://account.proton.me/made-up',
    });
    await pumpAndSettle();
    await look('Proton Drive to sign in to');
    await sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpAndSettle();
  }

  /// Goes through what Rules shows, and has [look] look at each.
  Future<void> everyRuleScreen(
    ValueNotifier<AgentState> agent,
    Future<void> Function(String where) look,
  ) async {
    final calls =
        widget<ControlCentre>(find.byType(ControlCentre)).calls as FakeCalls;
    const rule = {'min_copies': 2, 'media': 2, 'offsite': 1};
    calls.effects = {
      (3, 2, 1): effect(unmeetable: lacking, files: 1204, copies: 2408),
      (4, 2, 1): effect(
        unmeetable: lacking,
        files: 1204,
        copies: 2408,
        stores: ['vault', 'disk'],
      ),
      (1, 1, 0): effect(letGo: {'dddddddd4': 3, 'aaaaaaaa1': 1200}),
    };
    agent.value = live({
      'files': 1204,
      'files_short': 12,
      'rule': rule,
      'unmeetable': lacking,
    }, names);
    await pumpAndSettle();
    await tapOn(find.text('Rules').first);
    await look('a rule not met');
    await tapOn(find.text('Three copies, one elsewhere'));
    await look('a rule to be raised');
    await tapOn(find.text('Your own'));
    await tapOn(find.bySemanticsLabel('How many copies: one more'));
    await look('a rule of their own');
    calls.holdEffect = Completer();
    await tapOn(find.text('One copy'));
    await look('a rule asked about');
    calls.holdEffect!.complete();
    await pumpAndSettle();
    await look('a rule to be lowered');
    agent.value = live({
      'files': 1204,
      'rule': {...rule, 'min_copies': 9, 'offsite': 4},
    }, names);
    await pumpAndSettle();
    await look('a rule changed elsewhere');
    calls.failing.add(refused('changed_since'));
    await tapOn(find.text('Save'));
    await look('a rule that was not saved');
    agent.value = live({'files': 9, 'rule_catching_up': true}, names);
    await pumpAndSettle();
    await look('a rule not known yet');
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
    DateTime Function()? clock,
  }) async {
    // A tap that hits something else leaves a screen not looked at.
    WidgetController.hitTestWarningShouldBeFatal = true;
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
          clock: clock ?? () => now,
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
