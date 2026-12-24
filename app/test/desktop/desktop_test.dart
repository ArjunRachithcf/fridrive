import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/desktop/desktop.dart';

/// Opening and showing Files, with nothing really started.
void main() {
  late Directory folder;
  late List<(String, List<String>)> ran;
  late int Function(String program) ends;

  setUp(() {
    folder = Directory.systemTemp.createTempSync('fri-desktop-');
    addTearDown(() => folder.deleteSync(recursive: true));
    ran = [];
    ends = (_) => 0;
  });

  Desktop desktop({bool macOS = false, Map<String, String>? environment}) =>
      Desktop(
        environment ?? {'HOME': folder.path},
        macOS: macOS,
        start: (program, arguments) async {
          ran.add((program, arguments));
          return ends(program);
        },
      );

  WirePath made(
    List<int> name, {
    List<int> holds = const [1],
    bool runs = false,
  }) {
    final path = WirePath.fromBytes([
      ...utf8.encode('${folder.path}/'),
      ...name,
    ]);
    File.fromRawPath(path.bytes).writeAsBytesSync(holds);
    if (runs) {
      Process.runSync('/bin/chmod', ['755', path.display]);
    }
    return path;
  }

  test('a file is opened as a URI, whatever its name', () async {
    final path = made(utf8.encode("-a 'b';\$(c) %é.txt"));
    expect(await desktop().open(path), Opened.yes);
    expect(await desktop(macOS: true).open(path), Opened.yes);
    final uri =
        'file://${folder.path}/-a%20%27b%27%3B%24%28c%29%20%25%C3%A9.txt';
    expect(ran.map((r) => r.$1), ['xdg-open', '/usr/bin/open']);
    expect(ran.map((r) => r.$2), [
      [uri],
      [uri],
    ]);
  });

  test('one whose name is not UTF-8 is opened by its bytes', () async {
    final path = made([...utf8.encode('caf'), 0xe9, ...utf8.encode('.txt')]);
    expect(await desktop().open(path), Opened.yes);
    expect(ran.single.$2, ['file://${folder.path}/caf%E9.txt']);
  }, testOn: 'linux');

  test('what would run is never opened', () async {
    final script = utf8.encode('#!/bin/sh\n');
    for (final path in [
      made(utf8.encode('a.txt'), holds: script),
      made(utf8.encode('b.pdf'), holds: [0x7f, ...utf8.encode('ELF.')]),
      made(utf8.encode('c'), holds: [0xcf, 0xfa, 0xed, 0xfe, 0]),
      made(utf8.encode('d.dat'), holds: utf8.encode('MZ..')),
      made(utf8.encode('e.DESKTOP')),
      made(utf8.encode('f.command')),
      made(utf8.encode('g.inetloc')),
      made(utf8.encode('g.flatpak')),
      made(utf8.encode('h'), runs: true),
      made(utf8.encode('.hidden'), runs: true),
    ]) {
      expect(await desktop().open(path), Opened.program, reason: path.display);
    }
    expect(ran, isEmpty);
    // A disk of another system marks every file as one that runs.
    final photo = made(utf8.encode('i.jpg'), runs: true);
    expect(await desktop().open(photo), Opened.yes);
    // An empty file, and one shorter than what is looked for.
    expect(await desktop().open(made(utf8.encode('j'), holds: [])), Opened.yes);
  });

  test('only a plain file that is there is opened', () async {
    final file = made(utf8.encode('a.txt'));
    Link('${folder.path}/link.txt').createSync(file.display);
    Directory('${folder.path}/folder.txt').createSync();
    for (final name in ['link.txt', 'folder.txt', 'none.txt']) {
      expect(
        await desktop().open(WirePath.fromJson('${folder.path}/$name')),
        Opened.gone,
        reason: name,
      );
    }
    expect(ran, isEmpty);
  });

  test('a system that cannot open it is told', () async {
    final file = made(utf8.encode('a.xyz'));
    ends = (_) => 3;
    expect(await desktop().open(file), Opened.failed);
    ends = (program) => throw ProcessException(program, const []);
    expect(await desktop().open(file), Opened.failed);
  });

  test('a file is shown in its folder, or the folder is', () async {
    final path = WirePath.fromJson("/w/it's here/a.txt");
    expect(await desktop().show(path), isTrue);
    expect(ran.single.$1, 'gdbus');
    expect(ran.single.$2, contains("['file:///w/it%27s%20here/a.txt']"));

    ran.clear();
    ends = (program) =>
        program == 'gdbus' ? throw ProcessException(program, const []) : 0;
    expect(await desktop().show(path), isTrue);
    expect(ran.last.$1, 'xdg-open');
    expect(ran.last.$2, ['file:///w/it%27s%20here']);
    ends = (_) => 1;
    expect(await desktop().show(path), isFalse);

    ran.clear();
    await desktop(macOS: true).show(path);
    expect(ran.single.$1, '/usr/bin/open');
    expect(ran.single.$2, ['-R', "/w/it's here/a.txt"]);
  });

  test('downloads go where the person has them', () {
    final home = folder.path;
    expect(desktop().downloads.display, home, reason: 'there is none');
    Directory('$home/Downloads').createSync();
    expect(desktop().downloads.display, '$home/Downloads');
    Directory('$home/.config').createSync();
    Directory('$home/Transferts').createSync();
    final said = File('$home/.config/user-dirs.dirs')
      ..writeAsStringSync(
        '# XDG_DOWNLOAD_DIR="/no"\nXDG_DOWNLOAD_DIR="\$HOME/Transferts"\n',
      );
    expect(desktop().downloads.display, '$home/Transferts');
    expect(desktop(macOS: true).downloads.display, '$home/Downloads');
    said.writeAsStringSync('XDG_DOWNLOAD_DIR="/not/there"\n');
    expect(desktop().downloads.display, home);
  });

  test('a copy has the name of its file, marked and numbered', () {
    List<String> names(Object name, {DateTime? mark}) => copyNames(
      name is String
          ? WirePath.fromJson(name)
          : WirePath.fromBytes(name as List<int>),
      folder: utf8.encode('/d'),
      mark: mark,
    ).take(2).map((path) => path.display).toList();

    expect(names('/w/a.tar.gz'), ['/d/a.tar.gz', '/d/a.tar (2).gz']);
    expect(names('/w/.rc'), ['/d/.rc', '/d/.rc (2)']);
    expect(names('/w/a.txt', mark: DateTime(2026, 12, 3, 9, 5)), [
      '/d/a (2026-12-03 09.05).txt',
      '/d/a (2026-12-03 09.05) (2).txt',
    ]);
    // Cut so that it still fits, between letters.
    final long = copyNames(
      WirePath.fromJson('/w/${'é' * 125}.txt'),
      folder: utf8.encode('/d'),
      mark: DateTime(2026),
    ).first;
    expect(long.isText, isTrue);
    expect(long.bytes.length, lessThanOrEqualTo(3 + 200));
    expect(long.display, endsWith('é (2026-01-01 00.00).txt'));
    // Not text: its bytes are kept.
    final odd = copyNames(
      WirePath.fromBytes([...utf8.encode('/w/caf'), 0xe9]),
      folder: utf8.encode('/'),
    ).skip(1).first;
    expect(odd.bytes, [...utf8.encode('/caf'), 0xe9, ...utf8.encode(' (2)')]);
  });

  test('only a page on Proton’s own site is opened, over https', () async {
    for (final page in [
      'http://account.proton.me/x',
      'http://account.proton.me:443/x',
      'https://proton.me.example.com/x',
      'https://notproton.me/x',
      'https://account.proton.me@example.com/x',
      r'https://example.com\@proton.me/x',
      'https://user@account.proton.me/x',
      'https://account.proton.me:8443/x',
      'https://account.proton.me./x',
      'file:///etc/passwd',
      '--help',
      '',
    ]) {
      expect(protonPage(page), isNull, reason: page);
    }
    final started = <(String, List<String>)>[];
    for (final macOS in [false, true]) {
      final desktop = Desktop(
        const {},
        macOS: macOS,
        start: (program, arguments) async {
          started.add((program, arguments));
          return 0;
        },
      );
      expect(await desktop.openSignIn('https://example.com/x'), isFalse);
      expect(
        await desktop.openSignIn(r'https://account.proton.me/a?b=$(x) ;y#z'),
        isTrue,
      );
    }
    const page = [r'https://account.proton.me/a?b=$(x)%20;y#z'];
    expect(started.map((s) => s.$1), ['xdg-open', '/usr/bin/open']);
    expect(started.map((s) => s.$2), [page, page]);
  });
}
