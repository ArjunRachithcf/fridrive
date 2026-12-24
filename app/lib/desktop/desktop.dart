/// What the app does with files outside the Agent: opening one, showing it in
/// the file manager, and finding a free name for a copy.
///
/// Other programs are started by name with their arguments apart, never
/// through a shell, and are given the file as a URI in plain ASCII, so no
/// name of a file can be read as anything else.
library;

import 'dart:convert';
import 'dart:io';

import 'package:file_selector/file_selector.dart' show getDirectoryPath;

import '../agent/wire.dart';

/// How opening a file went.
enum Opened {
  yes,

  /// It is not there, or no plain file.
  gone,

  /// It is a program, or something that starts one.
  program,

  /// The system has nothing to open it with, or could not.
  failed,
}

/// Starts [program] with [arguments], and gives how it ended.
typedef Run = Future<int> Function(String program, List<String> arguments);

/// Those that take longer have started what they should.
const _patience = Duration(seconds: 20);

Future<int> _run(String program, List<String> arguments) async {
  // What it opens may live on as its child: it must not end with a pipe to
  // this app, nor write to one nobody reads.
  final process = await Process.start(
    program,
    arguments,
    mode: ProcessStartMode.inheritStdio,
  );
  return process.exitCode.timeout(_patience, onTimeout: () => 0);
}

class Desktop {
  Desktop(
    this._environment, {
    required this.macOS,
    this._start = _run,
    this._pick = _ask,
  });

  final Map<String, String> _environment;
  final bool macOS;
  final Run _start;
  final Future<String?> Function() _pick;

  static Future<String?> _ask() =>
      getDirectoryPath(confirmButtonText: 'Choose this folder');

  /// The folder the person picks in the system's own dialog; null if none.
  /// Throws an [Exception] where the system has no such dialog.
  Future<String?> pickFolder() => _pick();

  /// Opens [page] in the browser, if it is one of Proton's; whether it could.
  Future<bool> openSignIn(String page) async {
    final uri = protonPage(page);
    return uri != null &&
        await _starts(macOS ? '/usr/bin/open' : 'xdg-open', ['$uri']);
  }

  /// Opens the file at [path] with the program the system has for it. Never
  /// one that would itself run: that is left to the file manager.
  Future<Opened> open(WirePath path) async {
    final bytes = path.bytes;
    final file = File.fromRawPath(bytes);
    // Dart looks at a path that is no text only this far. One is on Linux
    // alone, where being marked as one that runs starts nothing.
    final stat = path.isText ? await file.stat() : null;
    try {
      if (Link.fromRawPath(bytes).existsSync() ||
          !file.existsSync() ||
          (stat != null && stat.type != FileSystemEntityType.file)) {
        return Opened.gone;
      }

      if (await _runs(file, path.display, stat?.mode ?? 0)) {
        return Opened.program;
      }
    } on FileSystemException {
      return Opened.gone;
    }
    return await _starts(macOS ? '/usr/bin/open' : 'xdg-open', [_uri(bytes)])
        ? Opened.yes
        : Opened.failed;
  }

  /// Shows [path] in the file manager; whether it could.
  Future<bool> show(WirePath path) async {
    final bytes = path.bytes;
    if (macOS) return _starts('/usr/bin/open', ['-R', path.display]);
    return await _starts('gdbus', [
          'call',
          '--session',
          '--dest',
          'org.freedesktop.FileManager1',
          '--object-path',
          '/org/freedesktop/FileManager1',
          '--method',
          'org.freedesktop.FileManager1.ShowItems',
          "['${_uri(bytes)}']",
          '',
        ]) ||
        // A file manager that knows no such call: the folder, at least.
        await _starts('xdg-open', [_uri(folderOf(bytes))]);
  }

  /// The folder for a copy of a File that is not on this Device: that for
  /// downloads, or else the person's own.
  WirePath get downloads {
    final home = _environment['HOME'] ?? '/';
    final config = switch (_environment['XDG_CONFIG_HOME']) {
      final own? when own.startsWith('/') => own,
      _ => '$home/.config',
    };
    var folder = '$home/Downloads';
    if (!macOS) {
      try {
        // A line such as XDG_DOWNLOAD_DIR="$HOME/Transferts".
        final said = RegExp(
          r'^\s*XDG_DOWNLOAD_DIR="(\$HOME)?(/[^"]*)"',
          multiLine: true,
        ).allMatches(File('$config/user-dirs.dirs').readAsStringSync());
        if (said.lastOrNull case final last?) {
          folder = '${last[1] == null ? '' : home}${last[2]}';
        }
      } on FileSystemException {
        // None said.
      }
    }
    return WirePath.fromJson(Directory(folder).existsSync() ? folder : home);
  }

  Future<bool> _starts(String program, List<String> arguments) async {
    try {
      return await _start(program, arguments) == 0;
    } on ProcessException {
      return false;
    }
  }
}

/// [page] if it is on Proton's own site, over https, and nothing else.
Uri? protonPage(String page) {
  final uri = Uri.tryParse(page);
  return uri != null &&
          uri.isScheme('https') &&
          uri.userInfo.isEmpty &&
          uri.port == 443 &&
          RegExp(r'^([a-z0-9-]+\.)*proton\.me$').hasMatch(uri.host)
      ? uri
      : null;
}

/// Whether something is at [path].
bool taken(WirePath path) =>
    File.fromRawPath(path.bytes).existsSync() ||
    Directory.fromRawPath(path.bytes).existsSync() ||
    Link.fromRawPath(path.bytes).existsSync();

/// The folder that holds [path].
List<int> folderOf(List<int> path) {
  final cut = path.lastIndexOf(_slash);
  return cut <= 0 ? const [_slash] : path.sublist(0, cut);
}

/// Names for a copy of the file at [name] in [folder], each to be tried
/// where the one before is taken: its own, marked with [mark] if given, and
/// then numbered.
Iterable<WirePath> copyNames(
  WirePath name, {
  required List<int> folder,
  DateTime? mark,
}) sync* {
  final whole = name.bytes.sublist(name.bytes.lastIndexOf(_slash) + 1);
  final dot = whole.lastIndexOf(_dot);
  final stem = dot > 0 ? whole.sublist(0, dot) : whole;
  final end = dot > 0 ? whole.sublist(dot) : const <int>[];
  String two(int n) => '$n'.padLeft(2, '0');
  final when = mark == null
      ? ''
      : ' (${mark.year}-${two(mark.month)}-${two(mark.day)} '
            '${two(mark.hour)}.${two(mark.minute)})';
  for (var n = 1; n < 100; n++) {
    final added = utf8.encode('$when${n == 1 ? '' : ' ($n)'}');
    // A name is 255 bytes at most, and the Agent fills a file beside it
    // with a longer one first.
    var keep = 200 - added.length - end.length;
    if (keep >= stem.length || keep < 1) keep = stem.length;
    // Never in the middle of a letter.
    while (keep < stem.length && keep > 0 && stem[keep] & 0xc0 == 0x80) {
      keep--;
    }
    yield WirePath.fromBytes([
      ...folder,
      if (folder.last != _slash) _slash,
      ...stem.take(keep),
      ...added,
      ...end,
    ]);
  }
}

const _slash = 0x2f;
const _dot = 0x2e;

String _uri(List<int> path) {
  final uri = StringBuffer('file://');
  for (final byte in path) {
    final char = String.fromCharCode(byte);
    byte < 0x80 && _plain.hasMatch(char)
        ? uri.write(char)
        : uri.write('%${byte.toRadixString(16).toUpperCase().padLeft(2, '0')}');
  }
  return '$uri';
}

final _plain = RegExp('[A-Za-z0-9/._~-]');

/// Whether opening [file], shown as [name], could run it, by what it starts
/// with, by its ending, or by being marked as one that runs and having none.
Future<bool> _runs(File file, String name, int mode) async {
  final base = name.substring(name.lastIndexOf('/') + 1);
  final dot = base.lastIndexOf('.');
  final ending = dot < 0 ? '' : base.substring(dot + 1).toLowerCase();
  if (_running.contains(ending)) return true;
  // A disk of another system marks every file so.
  if (dot <= 0 && mode & 0x49 != 0) return true;
  final reading = await file.open();
  try {
    final start = await reading.read(4);
    bool starts(List<int> with_) =>
        start.length >= with_.length &&
        [for (var i = 0; i < with_.length; i++) i]
            .every((i) => start[i] == with_[i]);
    return _programs.any(starts);
  } finally {
    await reading.close();
  }
}

const _programs = [
  [0x23, 0x21], // A script: #!
  [0x7f, 0x45, 0x4c, 0x46], // Linux
  [0x4d, 0x5a], // Windows: MZ
  // macOS, of either size and order, and for several processors.
  [0xfe, 0xed, 0xfa, 0xce],
  [0xfe, 0xed, 0xfa, 0xcf],
  [0xce, 0xfa, 0xed, 0xfe],
  [0xcf, 0xfa, 0xed, 0xfe],
  [0xca, 0xfe, 0xba, 0xbe],
];

/// Endings of what some system runs, installs or follows when opened.
const _running = {
  'action', 'app', 'appimage', 'apk', 'bash', 'bat', 'bin', 'cmd', 'com', //
  'command', 'cpl', 'csh', 'deb', 'desktop', 'exe', 'fileloc', 'fish',
  'flatpak',
  'flatpakref',
  'flatpakrepo',
  'hta',
  'inetloc',
  'jar',
  'jnlp',
  'js',
  'jse',
  'ksh',
  'lnk',
  'mobileconfig', 'mpkg', 'msi', 'msp', 'osx', 'out', 'pif', 'pkg', 'pl',
  'prefpane', 'ps1', 'py', 'pyc', 'pyw', 'rb', 'reg', 'rpm', 'run', 'scpt',
  'scptd', 'scr', 'service', 'sh', 'snap', 'terminal', 'tool', 'url', 'vbe',
  'vbs', 'webloc', 'wflow', 'workflow', 'wsf', 'wsh', 'zsh',
};
