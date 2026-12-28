import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/connection.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/home.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/desktop/desktop.dart';
import 'package:fridrive/window/files.dart' show Joining;
import 'package:fridrive/window/operations.dart';
import 'package:fridrive/window/work.dart';

import 'fake_agent.dart' show shortFolder, until;

/// The Agent built from this repository, which `cargo build -p
/// fridrive-agent` makes; or the one `FRIDRIVE_AGENT` names.
final _program = File(
  Platform.environment['FRIDRIVE_AGENT'] ?? '../target/debug/fridrive-agent',
).absolute.path;

/// A real Agent on a temporary home. It gets no environment but what is
/// here, with `HOME` in the same folder, so nothing of the person running
/// the test is reached.
class RealAgent {
  RealAgent(this.folder) : home = '${folder.path}/home';
  final Directory folder;

  /// The fake Proton account: a link to the fake CLI, in a folder of its own.
  late final Link proton = Link('${folder.path}/proton/proton-drive')
    ..createSync(
      File('../crates/store/tests/fake-proton-drive').absolute.path,
      recursive: true,
    );
  final String home;
  Process? _process;

  String get socket =>
      socketPath({'FRIDRIVE_HOME': home}, macOS: Platform.isMacOS);

  /// Starts it, and waits until it listens.
  Future<void> start() async {
    final process = _process = await Process.start(
      _program,
      [],
      includeParentEnvironment: false,
      environment: {
        'FRIDRIVE_HOME': home,
        'HOME': folder.path,
        'PATH': '/usr/bin:/bin',
        'FRIDRIVE_LINKS': 'direct',
        'FRIDRIVE_PROTON_CLI': proton.path,
        'FRIDRIVE_NO_COPY_MS': '200',
      },
    );
    process.stdout.drain<void>();
    final said = StringBuffer();
    await for (final line
        in process.stderr
            .transform(utf8.decoder)
            .transform(const LineSplitter())
            .asBroadcastStream()) {
      said.writeln(line);
      if (line.contains('listening on')) return;
    }
    fail('the Agent did not start: $said');
  }

  Future<void> stop() async {
    _process?.kill();
    await _process?.exitCode;
    _process = null;
  }
}

/// The client against a real Agent (ADR 0007).
void main() {
  setUpAll(() {
    if (!File(_program).existsSync()) {
      fail('no Agent at $_program: run `cargo build -p fridrive-agent`');
    }
  });

  Future<RealAgent> started() async {
    final agent = RealAgent(shortFolder());
    addTearDown(agent.stop);
    await agent.start();
    return agent;
  }

  Future<AgentConnection> connect(RealAgent agent) async {
    final connection = await AgentConnection.connect(agent.socket);
    addTearDown(connection.close);
    return connection;
  }

  Future<RpcError> refusal(Future<Object?> call) async {
    try {
      await call;
    } on Refused catch (e) {
      return e.error;
    }
    fail('it was answered');
  }

  test(
    'the link follows it from no Library to an Alert, and a restart',
    () async {
      final agent = await started();
      final link = AgentLink(
        agent.socket,
        pace: const Pace(
          betweenReads: Duration(milliseconds: 50),
          steady: Duration.zero,
        ),
      );
      addTearDown(link.dispose);
      expect((await until<Live>(link)).status.health, Health.noLibrary);

      // Only events tell the link of what another client does: it would read
      // `status` unasked after a minute, longer than the test may take.
      final other = await connect(agent);
      await other.call('init');
      final live = await until<Live>(
        link,
        (s) => s.status.alerts.isNotEmpty && s.status.health == Health.ok,
      );
      expect(live.status.alerts.single.kind, AlertKind.ruleUnmeetable);
      expect([
        for (final need in live.status.unmeetable!.needs) ...need.ways,
      ], contains(Next.addProtonStore));

      await agent.stop();
      expect((await until<Down>(link)).why, isA<NotRunning>());
      await agent.start();
      expect((await until<Live>(link)).status.health, Health.ok);
    },
  );

  test(
    'a watched folder that goes missing is told, and Files short paged',
    () async {
      final agent = await started();
      final watched = Directory('${agent.folder.path}/watched')..createSync();
      for (final name in ['a', 'b', 'c']) {
        File('${watched.path}/$name.txt').writeAsStringSync(name);
      }
      final other = await connect(agent);
      await other.call('init');
      await other.call('add', {'folder': watched.resolveSymbolicLinksSync()});
      final link = AgentLink(agent.socket);
      addTearDown(link.dispose);
      final live = await until<Live>(link, (s) => s.status.files == 3);
      expect(live.names, hasLength(1), reason: 'this Device, by its host name');

      final first = await link.shortFiles(limit: 2);
      final rest = await link.shortFiles(after: first.next, limit: 2);
      expect(
        [
          ...first.files,
          ...rest.files,
        ].map((f) => f.path.display.split('/').last),
        unorderedEquals(['a.txt', 'b.txt', 'c.txt']),
      );
      expect(rest.next, isNull);

      // Well before `status` would be read again unasked.
      watched.renameSync('${agent.folder.path}/away');
      final missing = await until<Live>(
        link,
        (s) => s.status.problems.isNotEmpty,
      );
      expect(missing.status.problems.single.kind, ProblemKind.folderMissing);
    },
  );

  test('of thousands of problems the first are told, and how many', () async {
    if ('${Process.runSync('id', ['-u']).stdout}'.trim() == '0') {
      return markTestSkipped('root reads every file');
    }
    final agent = await started();
    final watched = Directory('${agent.folder.path}/watched')..createSync();
    for (var n = 0; n < 6000; n++) {
      File('${watched.path}/$n').writeAsStringSync('$n');
    }
    // The files alone: the folder is still to be listed.
    final made = Process.runSync('find', [
      ...[watched.path, '-type', 'f'],
      ...['-exec', 'chmod', 'a-r', '{}', '+'],
    ]);
    expect(made.exitCode, 0, reason: '${made.stderr}');
    expect(
      () => File('${watched.path}/0').readAsStringSync(),
      throwsA(isA<FileSystemException>()),
    );
    final other = await connect(agent);
    await other.call('init');
    final link = AgentLink(agent.socket);
    addTearDown(link.dispose);
    await expectLater(
      other.call('add', {'folder': watched.resolveSymbolicLinksSync()}),
      throwsA(isA<Refused>()),
    );
    final live = await until<Live>(link, (s) => s.status.problemsTotal == 6000);
    expect(live.status.problems, hasLength(50));
  });

  test('a file is found, its versions restored and copied, and it is put back '
      'from the Trash', () async {
    final agent = await started();
    final watched = Directory('${agent.folder.path}/watched')..createSync();
    final folder = watched.resolveSymbolicLinksSync();
    final lake = File('$folder/lake.txt')..writeAsStringSync('one');
    final other = await connect(agent);
    await other.call('init');
    await other.call('add', {'folder': folder});
    final link = AgentLink(
      agent.socket,
      pace: const Pace(betweenReads: Duration(milliseconds: 20)),
    );
    addTearDown(link.dispose);
    final live = await until<Live>(link, (s) => s.status.files == 1);

    final found = (await link.files(query: 'LAKE', limit: 60)).files.single;
    expect(found.path.display, lake.path);
    expect((found.placeholder, found.trashedMs), (false, null));
    expect((await link.files(query: 'sea', limit: 60)).files, isEmpty);
    final none = found.id.replaceRange(
      0,
      4,
      found.id[0] == 'f' ? '0000' : 'ffff',
    );
    final again = await link.filesById([found.id, none]);
    expect(again.map((file) => file.path.display), [lake.path]);

    /// The File once [there], asked for whenever the Library changed.
    Future<FileVersions> once(bool Function(FileVersions) there) async {
      while (true) {
        final read = (link.value as Live).read;
        final file = await link.versions(found.id);
        if (there(file)) return file;
        await until<Live>(link, (s) => s.read != read);
      }
    }

    lake.writeAsStringSync('second');
    final file = await once((file) => file.versions.length == 2);
    expect(file.onDisk!.display, lake.path);
    // Tomorrow is as yet empty.
    final day = file.versions.first.recordedMs;
    final done = await link.activity([day, day + 86400000]);
    final Activity(:all, days: [today, tomorrow]) = done;
    expect((all.versions, all.files, all.added, all.trashed), (2, 1, 1, 0));
    expect((today.path!.display, today.device), (lake.path, live.self));
    expect((today.versions, tomorrow.nothing), (2, true));
    final can = Possible(file, live);
    final first = file.versions.first;
    expect(first.device, live.self);
    expect((can.restore(first), can.copy(first)), (true, true));
    expect(can.restore(file.versions.last), isFalse, reason: 'it is so now');

    final operations = Operations(
      link,
      Desktop({'HOME': agent.folder.path}, macOS: Platform.isMacOS),
      () => link.value,
      onEnded: () {},
      showHistory: (_) {},
    );
    addTearDown(operations.dispose);
    await operations.copy(
      found.id,
      file.path,
      first,
      beside: file.onDisk,
      dated: true,
    );
    expect(operations.told.single.stage, Stage.done);
    final copy = lake.parent.listSync().whereType<File>().singleWhere(
      (f) => f.path != lake.path,
    );
    expect(
      copy.path,
      matches(RegExp(r'/lake \(\d{4}-\d\d-\d\d \d\d\.\d\d\)\.txt$')),
    );
    expect(copy.readAsStringSync(), 'one');

    expect(
      await operations.restore(found.id, file.onDisk!, first.id, asWhat: 'x'),
      isTrue,
    );
    expect(lake.readAsStringSync(), 'one');
    final (undo, act) = operations.told.single.next!;
    expect(undo, 'Undo');
    act();
    while (operations.busy(found.id)) {
      await link.versions(found.id);
    }
    expect(lake.readAsStringSync(), 'second');

    // Not undone over what was saved since.
    await operations.restore(found.id, file.onDisk!, first.id, asWhat: 'x');
    final (_, late) = operations.told.single.next!;
    lake.writeAsStringSync('since');
    await once((file) => file.versions.last.size == 5);
    late();
    while (operations.busy(found.id)) {
      await link.versions(found.id);
    }
    expect(operations.told.single.details.single, contains('changed or'));
    expect(lake.readAsStringSync(), 'since');

    // The one changed last comes first, and the next page goes on after it.
    final sea = File('$folder/a sea.txt')..writeAsStringSync('salt');
    late FileList front;
    while (true) {
      final read = (link.value as Live).read;
      front = await link.files(query: '', limit: 1);
      if (front.files.single.path.display == sea.path) break;
      await until<Live>(link, (s) => s.read != read);
    }
    final rest = await link.files(query: '', limit: 1, after: front.next);
    expect(rest.files.single.id, found.id);

    lake.deleteSync();
    final thrown = await once((file) => file.trashedMs != null);
    expect(thrown.onDisk, isNull);
    expect(
      (await link.files(
        query: 'lake.txt',
        limit: 60,
        trashed: true,
      )).files.single.id,
      found.id,
    );
    expect(
      await operations.restore(found.id, thrown.path, null, asWhat: 'x'),
      isTrue,
    );
    expect(lake.readAsStringSync(), 'since');
  });

  test('a Rule does what was said of it, or is not set', () async {
    final agent = await started();
    final other = await connect(agent);
    await other.call('init');
    final link = AgentLink(agent.socket);
    addTearDown(link.dispose);
    await until<Live>(link, (s) => s.status.rule != null);

    expect(
      (await refusal(link.ruleEffect(const Rule(1, 2, 0)))).reason,
      Reason.badRule,
    );
    const more = Rule(4, 2, 1), one = Rule(1, 1, 0);
    final raised = await link.ruleEffect(more);
    expect(raised.unmeetable!.needs, isNotEmpty);
    final lowered = await link.ruleEffect(one);
    expect(lowered.unmeetable, isNull);
    expect(lowered.letGo, isEmpty);
    expect(
      (await refusal(link.setRule(one, raised))).reason,
      Reason.changedSince,
    );
    await link.setRule(one, lowered);
    final live = await until<Live>(link, (s) => s.status.rule == one);
    expect(live.status.unmeetable, isNull);
  });

  test('two Files at one path are asked about, and answered', () async {
    final folder = shortFolder();
    final watched = Directory('${folder.path}/watched')..createSync();
    final path = '${watched.resolveSymbolicLinksSync()}/plan.txt';
    Future<(RealAgent, AgentConnection)> device(String name) async {
      final agent = RealAgent(Directory('${folder.path}/$name')..createSync());
      addTearDown(agent.stop);
      await agent.start();
      return (agent, await connect(agent));
    }

    final (a, first) = await device('a');
    await first.call('init');
    await first.call('confirm_phrase');
    File(path).writeAsStringSync('one');
    await first.call('add', {'folder': watched.resolveSymbolicLinksSync()});
    final (_, other) = await device('b');
    final ticket = (await first.call('invite') as Json)['ticket'];
    final code = (await other.call('join', {'ticket': ticket}) as Json)['code'];
    await first.call('approve', {'code': code});
    await other.call('join_finish');
    while ((await other.files(query: '', limit: 9)).files.isEmpty) {}
    await a.stop();
    File(path).writeAsStringSync('another');
    await other.call('add', {'folder': watched.resolveSymbolicLinksSync()});

    final question = (await other.review(limit: 9)).questions.single;
    expect(question.path.display, path);
    expect((question.thereFirst.size, question.found.size), (3, 7));
    final found = await other.versions(question.id);
    expect(found.versions.single.id, question.found.version);
    expect(found.onDisk!.display, path);
    expect(
      (await other.versions(question.thereFirstFile)).versions.single.id,
      question.thereFirst.version,
    );
    // Not of what is no longer so.
    File(path).writeAsStringSync('another one');
    while ((await other.versions(question.id)).versions.length < 2) {}
    expect(
      (await refusal(other.answer(question, oneFile: false))).reason,
      Reason.changedSince,
    );
    final now = (await other.review(limit: 9)).questions.single;
    final answered = await other.answer(now, oneFile: false);
    expect(answered.path.display, now.apart!.display);
    expect((now.onTop, now.thereFirstPath!.display), (now.found.version, path));
    expect((await other.review(limit: 9)).questions, isEmpty);
    expect(
      (await refusal(other.answer(question, oneFile: true))).reason,
      Reason.noSuchQuestion,
    );
  });

  test('its errors come with their reason and data', () async {
    final connection = await connect(await started());
    expect(connection.protocol, protocolVersion);
    expect((await refusal(connection.call('files'))).reason, Reason.noLibrary);
    expect(
      (await refusal(connection.call('no_such_call'))).reason,
      Reason.unknownMethod,
    );
    await connection.call('init');
    final missing = await refusal(
      connection.call('versions', {'file': '/no/such.txt'}),
    );
    expect(missing.reason, Reason.noSuchFile);
    expect(missing.path!.json, '/no/such.txt');
  });

  test('calls made at once are each answered', () async {
    final connection = await connect(await started());
    await connection.call('init');
    final replies = await Future.wait([
      for (var i = 0; i < 20; i++)
        connection.call(i.isEven ? 'stores' : 'alerts'),
    ]);
    for (final (i, reply) in replies.indexed) {
      expect(reply, contains(i.isEven ? 'stores' : 'alerts'));
    }
  });

  test(
    'a File whose name is not UTF-8 is listed, and found by what was listed',
    () async {
      final agent = await started();
      final watched = Directory('${agent.folder.path}/watched')..createSync();
      final folder = watched.resolveSymbolicLinksSync();
      final name = Uint8List.fromList([
        ...utf8.encode('$folder/caf'),
        0xe9,
        ...utf8.encode('.txt'),
      ]);
      File.fromRawPath(name).writeAsStringSync('Lait');
      final connection = await connect(agent);
      await connection.call('init');
      await connection.call('add', {'folder': folder});

      final files = await connection.call('files') as Json;
      final path = WirePath.fromJson(
        ((files['files']! as List).single as Json)['path'],
      );
      expect(path.display, '$folder/caf�.txt');
      expect(base64.decode((path.json as Json)['bytes']! as String), name);
      final history =
          await connection.call('versions', {'file': path.json}) as Json;
      expect(history['versions'], hasLength(1));
      final read = FileVersions.fromJson(history);
      expect(read.onDisk!.bytes, name);
      final bytes = read.onDisk!.bytes;
      // A copy beside it, whose name is not UTF-8 either.
      final to = copyNames(
        read.path,
        folder: folderOf(bytes),
      ).firstWhere((path) => !taken(path));
      final copy = await connection.start('get', {
        'id': read.id,
        'to': to.json,
      });
      await copy.ended;
      expect(to.bytes, contains(0xe9));
      expect(File.fromRawPath(to.bytes).readAsStringSync(), 'Lait');
    },
    // The Mac's disk refuses such a name.
    testOn: 'linux',
  );

  test('a Device is let in, renamed, and removed at its cost', () async {
    final agent = await started();
    final link = AgentLink(
      agent.socket,
      pace: const Pace(
        betweenReads: Duration(milliseconds: 50),
        steady: Duration.zero,
      ),
    );
    addTearDown(link.dispose);
    await until<Live>(link);
    final here = await connect(agent);
    await here.call('init');
    await until<Live>(link, (s) => s.devices.length == 1);

    final invite = await link.invite();
    expect(
      DateTime.fromMillisecondsSinceEpoch(invite.untilMs),
      predicate<DateTime>((at) => at.isAfter(DateTime.now())),
    );
    final there = await connect(await started());
    final asked = await there.start('join', {'ticket': invite.ticket});
    final code = (await asked.ended)['code'];
    final asking = await until<Live>(
      link,
      (s) => s.status.joinsAsked.isNotEmpty,
    );
    final join = asking.status.joinsAsked.single;
    expect((join.code, join.replaces, join.recovered), (code, null, false));
    expect((await link.cost(CostOf.joining, join.id)).copies, 0);

    final work = Work(
      link,
      link,
      Desktop(const {}, macOS: Platform.isMacOS),
      go: (_) {},
    );
    addTearDown(work.dispose);
    // Not by an answer to another request, whoever made it.
    final other = JoinAsking.fromJson({
      'id': 'another',
      'device': join.device,
      'code': join.code,
    });
    expect(await work.operations.approve(other), isFalse);
    expect(await work.operations.refuse(other), isFalse);
    expect(link.value, isA<Live>());
    expect(work.questions.waits(Joining.idOf(join)), isTrue);
    await work.answerJoin(join, letIn: true);
    expect(work.operations.told.single.stage, Stage.done);
    final joined = await until<Live>(link, (s) => s.devices.length == 2);
    expect(joined.devices.last.key, join.device);

    await work.operations.renameDevice(join.device, 'it', 'desk');
    expect(work.operations.told.single.stage, Stage.done);
    await until<Live>(link, (s) => s.names[join.device] == 'desk');

    // At another cost than what it is now, it stays.
    final cost = await link.cost(CostOf.device, join.device);
    var changed = 0;
    await work.operations.removeDevice(
      join.device,
      'desk',
      Cost.fromJson({
        'copies': 0,
        'versions_lost': 0,
        'files_lost': 0,
        'versions_unreached': 0,
        'files_unreached': 0,
        'files_short': 0,
        'seen': 'another',
      }),
      changed: () => changed++,
    );
    expect(changed, 1);
    expect(work.operations.told, isEmpty);
    expect((await here.devices()).devices, hasLength(2));
    await work.operations.removeDevice(
      join.device,
      'desk',
      cost,
      changed: () => changed++,
    );
    expect(changed, 1);
    await until<Live>(link, (s) => s.devices.length == 1);
    final gone = await refusal(link.cost(CostOf.device, join.device));
    expect(gone.reason, Reason.noSuchDevice);
  });

  test('what only a Device removed held is out of reach, and is back once it '
      'is saved here', () async {
    final agent = await started();
    final link = AgentLink(agent.socket);
    addTearDown(link.dispose);
    final here = await connect(agent);
    await here.call('init');
    await until<Live>(link, (s) => s.status.rule != null);
    // One Copy is enough, so this Device makes none of its own.
    const one = Rule(1, 1, 0);
    await link.setRule(one, await link.ruleEffect(one));

    final there = await connect(await started());
    final ticket = (await link.invite()).ticket;
    final code = (await there.call('join', {'ticket': ticket}) as Json)['code'];
    await here.call('approve', {'code': code});
    await there.call('join_finish');
    final watched = shortFolder();
    final folder = watched.resolveSymbolicLinksSync();
    File('$folder/lake.txt').writeAsStringSync('by the lake');
    await there.call('add', {'folder': folder});
    final joined = await until<Live>(
      link,
      (s) =>
          s.status.files == 1 &&
          s.status.filesShort == 0 &&
          s.devices.length == 2,
    );
    expect(joined.status.unreached, isNull);
    Future<List<FileEntry>> listed() async =>
        (await link.files(query: '', limit: 9, unreached: true)).files;
    expect(await listed(), isEmpty);

    final key = joined.devices.last.key;
    final cost = await link.cost(CostOf.device, key);
    await link.removeDevice(key, cost);
    final live = await until<Live>(link, (s) => s.status.unreached != null);
    final out = live.status.unreached!;
    expect((out.files, out.newest, out.newestGone), (1, 1, 1));
    expect(cost.versionsUnreached, out.versions);
    expect(live.status.filesShort, 0);
    final file = (await listed()).single;
    expect((file.newestUnreached, file.unreached), (true, 1));
    expect((await link.versions(file.id)).versions.single.unreached, isEmpty);
    Alert? alert(Live live) =>
        live.status.alerts.where((a) => a.kind == AlertKind.noCopy).firstOrNull;
    final raised = alert(await until<Live>(link, (s) => alert(s) != null))!;
    expect((raised.files, raised.leftBehind), (1, 0));

    await here.call('add', {'folder': folder});
    await until<Live>(
      link,
      (s) => s.status.unreached == null && alert(s) == null,
    );
    expect(await listed(), isEmpty);
  });

  test('a disk is added, its room said, and it is removed at its cost, and '
      'Proton Drive is added once signed in', () async {
    final agent = await started();
    final link = AgentLink(
      agent.socket,
      pace: const Pace(
        betweenReads: Duration(milliseconds: 50),
        steady: Duration.zero,
      ),
    );
    addTearDown(link.dispose);
    await until<Live>(link);
    await (await connect(agent)).call('init');
    List<StoreStatus> added(Live live) =>
        live.status.stores.where((s) => s.kind != StoreKind.vault).toList();

    final disk = Directory('${agent.folder.path}/disk')..createSync();
    final folder = WirePath.fromJson(disk.resolveSymbolicLinksSync());
    // Its disk is the one the Agent's home is on.
    expect((await refusal(link.addStore(folder))).reason, Reason.sameDisk);
    await link.addStore(folder, sameDisk: true);
    final live = await until<Live>(
      link,
      (s) => added(s).length == 1 && added(s).single.room != null,
    );
    final store = added(live).single;
    expect((store.place, store.ownDisk), (folder.display, true));
    expect(store.room!.total, greaterThanOrEqualTo(store.room!.free));

    final cost = await link.cost(CostOf.store, store.id);
    final stale = Cost.fromJson({
      'copies': 0,
      'versions_lost': 0,
      'files_lost': 0,
      'versions_unreached': 0,
      'files_unreached': 0,
      'files_short': 0,
      'seen': 'another',
    });
    expect(
      (await refusal(link.removeStore(store.id, stale))).reason,
      Reason.changedSince,
    );
    await link.removeStore(store.id, cost);
    await until<Live>(link, (s) => added(s).isEmpty);

    const there = {'folder': '/my-files/FriDrive'};
    Future<Object?> add() async =>
        (await link.start('add_proton_store', there)).ended;
    expect((await refusal(add())).reason, Reason.signedOut);
    // It waits, as while the person signs in.
    final waits = File('${agent.proton.parent.path}/sign-in-waits')
      ..createSync();
    final signing = await link.start('proton_sign_in', const {});
    while (signing.progress.value?.url == null) {
      final told = Completer<void>();
      void tell() => told.isCompleted ? null : told.complete();
      signing.progress.addListener(tell);
      if (signing.progress.value?.url == null) await told.future;
      signing.progress.removeListener(tell);
    }
    expect(protonPage(signing.progress.value!.url!), isNotNull);
    waits.deleteSync();
    await signing.ended;
    await add();
    final proton = await until<Live>(link, (s) => added(s).isNotEmpty);
    expect(added(proton).single.kind, StoreKind.proton);
  });
}
