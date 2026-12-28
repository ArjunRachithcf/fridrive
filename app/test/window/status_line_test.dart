import 'package:flutter_test/flutter_test.dart';
import 'package:fridrive/agent/failure.dart';
import 'package:fridrive/agent/link.dart';
import 'package:fridrive/agent/wire.dart';
import 'package:fridrive/window/notice.dart';
import 'package:fridrive/window/places.dart';
import 'package:fridrive/window/section.dart';
import 'package:fridrive/window/status_line.dart';

import 'harness.dart' show live, now, past;

const _studio = 'aaaaaaaa11111111';
const _laptop = 'bbbbbbbb22222222';
const _names = {_studio: 'studio'};
const _rule = {'min_copies': 2, 'media': 2, 'offsite': 1};

Json _alert(String kind, {String? store, Json data = const {}}) => {
  'id': '$kind:$store',
  'kind': kind,
  'what': 'ENGLISH',
  'why': 'ENGLISH',
  'since_ms': past(const Duration(days: 2)),
  'store': store,
  'data': data,
};

Json _failing(String kind, [Duration since = const Duration(minutes: 1)]) => {
  'since_ms': past(since),
  'kind': kind,
  'why': 'ENGLISH',
};

Json _disk(String id, {Json? failing, int? last}) => {
  'id': id,
  'kind': 'local_disk',
  'path': '/media/$id',
  'media': 'external_disk',
  'failing': failing,
  'last_copy_ms': last,
};

const _proton = {
  'id': 'p',
  'kind': 'proton',
  'folder': '/my-files/FriDrive',
  'media': 'cloud',
};

void main() {
  StatusLine line(AgentState state) => StatusLine.of(state, now);
  (Tone, String) short(Json status) {
    final said = line(live(status, _names));
    return (said.tone, said.short);
  }

  List<Notice> said(Json status) => notices(live(status, _names), now);
  String words(Notice notice) => [notice.title, ...notice.details].join('\n');

  group('what is out of reach', () {
    Json out({
      int versions = 6,
      int files = 6,
      int waiting = 0,
      int newest = 6,
      int trashed = 0,
      int gone = 0,
      int newestGone = 0,
      List<Json> held = const [
        {'store': 'old', 'versions': 6},
      ],
      int short = 0,
    }) => {
      'files': 396,
      'files_short': short,
      'rule': _rule,
      'stores': [
        {..._disk('old'), 'device': _laptop, 'device_removed': true},
      ],
      'unreached': {
        'versions': versions,
        'files': files,
        'waiting': waiting,
        'newest': newest,
        'newest_trashed': trashed,
        'stores': held,
        'gone': gone,
        'newest_gone': newestGone,
      },
    };

    test('is wrong, and does not wait, with the place that brings it back', () {
      final status = out();
      expect(short(status), (Tone.trouble, '6 files out of reach'));
      final said_ = line(live(status));
      expect(said_.headline, '6 of your files are out of reach');
      final notice = said(status).single;
      expect(notice.title, '6 files are out of reach');
      expect(
        notice.details.last,
        '6 saved versions are still on old. Connect it to a device of your '
        'library, and add it there under Places.',
      );
      expect((notice.at, notice.place), (Section.places, 'old'));
      for (final text in [said_.headline, ...said_.details, words(notice)]) {
        expect(text, isNot(matches('waiting|on their way|have their copies')));
      }
      final place = places(live(status, _names), now).last;
      expect(place.tone, Tone.trouble);
    });

    test('is said once, its Alert with it, and by that alone where only that '
        'is known', () {
      final alert = _alert('no_copy', data: {'files': 6, 'left_behind': 2});
      final both = {
        ...out(),
        'alerts': [alert],
      };
      expect(words(said(both).single), words(said(out()).single));
      expect(short(both), (Tone.trouble, '6 files out of reach'));

      final alone = said({
        'devices': 2,
        'alerts': [alert],
      }).single;
      expect((alone.tone, alone.at), (Tone.trouble, Section.places));
      expect(alone.title, '6 files are out of reach');
      expect(alone.details, [
        said(out()).single.details.first,
        'A place whose device was removed still holds a copy of 2 files. '
            'Under Places you see how to add it again.',
        '${mayStillHold(live({'devices': 2}).status)!} $saveAgain',
      ]);
      final gone = said({
        'alerts': [
          _alert('no_copy', data: {'files': 1, 'left_behind': 0}),
        ],
      }).single;
      expect((gone.title, gone.at), ('1 file is out of reach', Section.files));
      expect(gone.details, hasLength(2));
    });

    test('beside what waits is said first', () {
      final status = out(short: 3);
      expect(short(status).$2, '6 files out of reach');
      expect(line(live(status)).headline, '6 of your files are out of reach');
    });

    test('and in no place is only to be saved again', () {
      final status = {
        ...out(gone: 6, newestGone: 6, held: const []),
        'devices': 2,
      };
      final notice = said(status).single;
      expect(notice.at, Section.files);
      expect(
        notice.details.last,
        'No place is known to hold a copy that can still be read. '
        '${mayStillHold(live(status).status)!} $saveAgain',
      );
      // No other Device may hold one where there is none.
      final alone = {...status, 'devices': 1};
      expect(
        said(alone).single.details.last,
        'No place is known to hold a copy that can still be read. $saveAgain',
      );
      final alert = _alert('no_copy', data: {'files': 6, 'left_behind': 0});
      final only = said({
        'devices': 1,
        'alerts': [alert],
      }).single;
      expect(only.details.last, saveAgain);
    });

    test('of older versions is not of the file', () {
      final status = out(newest: 0);
      expect(short(status), (Tone.trouble, 'Older versions out of reach'));
      expect(
        line(live(status)).headline,
        'The newest version of every file has its copies',
      );
      expect(
        said(status).single.title,
        'Older versions of 6 files are out of reach',
      );
      expect(
        line(live(out(newest: 0, short: 3))).headline,
        '3 files do not have all their copies yet',
      );
    });

    test('in the Trash is not called older', () {
      final status = out(files: 3, versions: 3, newest: 0, trashed: 2);
      expect(short(status), (Tone.trouble, 'Trash partly out of reach'));
      expect(
        said(status).single.title,
        '2 files in the Trash are out of reach',
      );
      expect(
        line(live(status)).details.last,
        '3 versions of 3 files are out of reach, 2 of them the newest of files '
        'in the Trash.',
      );
    });

    test('is said of one file, and of those kept so far', () {
      final one = {...out(files: 1, versions: 1, newest: 1), 'files': 1};
      expect(line(live(one)).headline, 'Your file is out of reach');
      final partly = {
        ...out(newest: 0),
        'why_incomplete': [
          {'kind': 'folder_missing', 'what': 'x'},
        ],
      };
      expect(
        line(live(partly)).headline,
        'The newest version of every file kept so far has its copies',
      );
    });

    test('for good and older asks for nothing, and is said', () {
      final status = out(newest: 0, gone: 6, held: const []);
      expect(said(status), isEmpty);
      expect(short(status), (Tone.good, 'No problems'));
      expect(
        line(live(status)).details.last,
        '6 older versions of 6 files are out of reach: no place is known to '
        'hold a copy that can still be read.',
      );
    });
  });

  group('the headline says whether files have their copies', () {
    for (final (status, headline) in <(Json, String)>[
      ({'files': 0}, 'No files yet'),
      ({'files': 1204, 'rule': _rule}, 'All your files have their copies'),
      (
        {'files': 1204, 'files_short': 12, 'rule': _rule},
        'All but 12 of your files have their copies',
      ),
      // `files` can leave some out that `files_short` counts.
      (
        {'files': 0, 'files_short': 1, 'rule': _rule},
        'Your files do not have all their copies yet',
      ),
      (
        {'files': 3, 'files_short': 3, 'rule': _rule},
        'Your files do not have all their copies yet',
      ),
      ({'files': 3}, 'No number of copies is set'),
      (
        {'files': 3, 'rule_catching_up': true},
        'Catching up with your other devices',
      ),
    ]) {
      test(headline, () => expect(line(live(status)).headline, headline));
    }

    // True of what was recorded, which is not everything.
    test('of the files kept so far, while some are not kept', () {
      for (final (short, headline) in [
        (0, 'All files kept so far have their copies'),
        (2, 'All but 2 of the files kept so far have their copies'),
      ]) {
        final said = line(
          live({
            'health': 'incomplete',
            'files': 9,
            'files_short': short,
            'rule': _rule,
            'why_incomplete': [
              {'kind': 'folder_missing', 'path': '/w', 'what': 'x'},
            ],
          }),
        );
        expect(said.headline, headline);
        expect(said.details.last, 'Some changes are not kept now.');
      }
    });

    test('and not while copies that count may be gone', () {
      final status = {
        'files': 9,
        'rule': _rule,
        'takeover': {
          'code': '123-456',
          'stores': <String>[],
          'devices': [_studio],
        },
      };
      final said = line(live(status, _names));
      expect(said.headline, 'Your files may be short of copies');
      expect((said.tone, said.short), (Tone.waiting, 'Recovery to confirm'));
      expect(
        said.notices.single.details.first,
        'Copies on studio still count, though they may be gone. Your files '
        'may have fewer copies than shown.',
      );
      // With no such Device, the recovery is only a question.
      final sure = line(
        live({
          ...status,
          'takeover': {'code': '123-456', 'stores': <String>[]},
        }),
      );
      expect(sure.headline, 'All your files have their copies');
      expect(sure.tone, Tone.asks);
    });

    test('and how many each should have', () {
      expect(line(live({'files': 1, 'rule': _rule})).details, [
        'Each file should have 2 copies, on 2 kinds of storage, 1 of them in '
            'another location.',
      ]);
      expect(
        line(
          live({
            'files': 1,
            'rule': {'min_copies': 1},
          }),
        ).details,
        ['Each file should have 1 copy.'],
      );
    });
  });

  test('the navigation says the gravest thing, no graver than it is', () {
    final away = _disk('b', failing: _failing('not_there'));
    final asking = {'id': 'r1', 'device': _laptop, 'code': '123-456'};
    // Each is graver than those before it.
    final status = <String, Object?>{};
    for (final (more, expected) in <(Json, (Tone, String))>[
      ({'files': 9}, (Tone.good, 'No problems')),
      ({'questions': 2}, (Tone.asks, '2 questions')),
      (
        {
          'stores': [away],
        },
        (Tone.waiting, '1 thing waiting'),
      ),
      ({'files_short': 3}, (Tone.waiting, '3 files waiting')),
      (
        {
          'joins_asked': [asking],
        },
        (Tone.asks, 'A device wants to join'),
      ),
      (
        {
          'syncs': [
            {'device': _studio, 'held_back': 'unreadable'},
          ],
        },
        (Tone.trouble, '1 problem'),
      ),
      (
        {
          'alerts': [_alert('store_failing', store: 'b')],
        },
        (Tone.trouble, '2 problems'),
      ),
      ({'health': 'stopped'}, (Tone.trouble, 'Stopped')),
    ]) {
      status.addAll(more);
      expect(short(status), expected);
    }
  });

  test('more problems than listed are counted, and said last of them', () {
    Json status(String kind, {Json more = const {}}) => {
      'health': 'incomplete',
      'why_incomplete': [
        for (var n = 0; n < 50; n++)
          {'kind': kind, 'path': '/w/$n', 'what': 'ENGLISH'},
      ],
      'problems_total': 6000,
      ...more,
    };
    const rest =
        'and 5,950 more. Type “fri status --problems” in a terminal to see '
        'them all.';
    final questions = {'questions': 1};
    final wrong = status('cannot_record', more: questions);
    expect(short(wrong), (Tone.trouble, '6,000 problems'));
    expect(said(wrong)[49].title, 'The file /w/49 cannot be kept');
    expect(words(said(wrong)[50]), rest);
    expect(said(wrong)[51].tone, Tone.asks);
    final settles = status('keeps_changing', more: questions);
    expect(short(settles), (Tone.waiting, '6,000 things waiting'));
    expect(words(said(settles)[50]), rest);
  });

  test('a device asleep is no reason to worry', () {
    final status = {
      'files': 3,
      'syncs': [
        {'device': _studio, 'failing': _failing('unreachable')},
      ],
    };
    expect(short(status), (Tone.good, 'No problems'));
    expect(said(status), isEmpty);
    final place = places(live(status, _names), now).single;
    expect((place.tone, place.name), (Tone.quiet, 'studio'));
    expect(place.says, 'Asleep or away; never up to date yet.');
  });

  test('what matters most comes first', () {
    final status = {
      'health': 'incomplete',
      'questions': 1,
      'joins_asked': [
        {'id': 'r1', 'device': _laptop, 'code': '123-456'},
      ],
      'alerts': [
        _alert('rule_unmeetable'),
        _alert('store_failing', store: 'b'),
        _alert('vault_damaged', store: 'v', data: {'lost': 3}),
        _alert('store_unreached', store: 'c', data: {'only_copies': 4}),
      ],
      'why_incomplete': [
        {'kind': 'keeps_changing', 'path': '/w/log.txt', 'what': 'ENGLISH'},
        {'kind': 'folder_missing', 'path': '/w', 'what': 'ENGLISH'},
      ],
      'syncs': [
        {'device': _studio, 'held_back': 'ahead'},
      ],
      'stores': [
        _disk('b', failing: _failing('not_there')),
        _disk('c', failing: _failing('not_there')),
        _disk('d', failing: _failing('full')),
      ],
    };
    expect(said(status).map((n) => n.title), [
      'A device asks to join your library',
      'The folder /w is missing',
      'Some copies on this device are damaged',
      'The only copy of 4 saved versions is on the disk at /media/c',
      'New copies cannot be put on the disk at /media/b',
      'Your files need more places for their copies',
      'Changes from studio are not taken in',
      'FriDrive cannot use the disk at /media/d now',
      '/w/log.txt keeps changing',
      '1 question for you',
    ]);
  });

  test('a Store away is waiting until its Alert, and said once', () {
    final store = _disk('b', failing: _failing('not_there'));
    final waiting = said({
      'stores': [store],
    }).single;
    expect(waiting.tone, Tone.waiting);
    expect(waiting.details, [
      'This began 1 minute ago. The copies already there still count.',
      'Connect the disk. FriDrive then copies what is missing by itself.',
    ]);
    // Both Alerts say it is away: only the graver is shown.
    final alerted = said({
      'stores': [store],
      'alerts': [
        _alert('store_failing', store: 'b'),
        _alert(
          'store_retiring',
          store: 'b',
          data: {'retire_ms': DateTime(2027, 1, 20, 12).millisecondsSinceEpoch},
        ),
      ],
    }).single;
    expect(alerted.tone, Tone.trouble);
    expect(
      alerted.title,
      'FriDrive gives up on the disk at /media/b on 20 January 2027 at the '
      'earliest',
    );
  });

  test('a Store whose copies cannot be checked is not said to be away', () {
    final store = _disk('b', failing: _failing('unchecked'));
    final waiting = said({
      'stores': [store],
    }).single;
    expect(
      waiting.title,
      'FriDrive cannot check the copies on the disk at /media/b now',
    );
    expect(waiting.details.last, contains('New copies are still put there'));
    final alerted = said({
      'stores': [store],
      'alerts': [_alert('store_failing', store: 'b')],
    }).single;
    expect(
      alerted.title,
      'The copies on the disk at /media/b cannot be checked',
    );
  });

  test('copies that cannot be checked are said with what to do', () {
    Json status(int count, {bool alerted = false}) => {
      'stores': [
        {
          ..._disk('b', last: past(const Duration(hours: 3))),
          'copies_waiting': count,
          'unchecked': {
            'copies': count,
            'since_ms': past(const Duration(minutes: 5)),
            'why': 'ENGLISH',
          },
        },
      ],
      if (alerted)
        'alerts': [
          _alert('copies_unchecked', store: 'b', data: {'unchecked': count}),
        ],
    };
    final waiting = said(status(3)).single;
    expect(waiting.tone, Tone.waiting);
    expect(waiting.title, '3 copies on the disk at /media/b cannot be checked');
    expect(waiting.details, [
      'This began 5 minutes ago. The list of what another device put there is '
          'damaged or not complete, so FriDrive cannot tell whether these '
          'copies are still whole. It does not count them until it can.',
      'If there is a copy in another place, FriDrive makes a new one from it '
          'after a day. Leave what is there as it is: it may still be good.',
      'If something was deleted from there, put it back, for example from the '
          'trash of Proton Drive: FriDrive may then be able to check again.',
      saveAgain,
    ]);
    expect((waiting.at, waiting.place), (Section.places, 'b'));
    // Once it is an Alert, that alone says so.
    final alerted = said(status(1, alerted: true)).single;
    expect(alerted.tone, Tone.trouble);
    expect(alerted.title, '1 copy on the disk at /media/b cannot be checked');
    expect(alerted.details.first, contains('This began 2 days ago.'));
    expect(alerted.details.first, contains('whether this copy is still whole'));

    for (final (alerted, tone) in [
      (false, Tone.waiting),
      (true, Tone.trouble),
    ]) {
      final state = live(status(3, alerted: alerted), _names);
      final place = places(state, now).single;
      expect((place.tone, place.short), (tone, '3 copies not checked'));
      expect(place.usable, isTrue);
      final here = troubleIn(place.store!, state.status, Names(state), now);
      expect(here.single.title, waiting.title);
    }
  });

  test('what would save a Store is said first, however grave it is', () {
    for (final kind in ['store_failing', 'store_retiring', 'store_unreached']) {
      for (final (why, remedy) in [
        ('signed_out', 'Sign in under Places.'),
        ('unreachable', 'FriDrive tries again by itself'),
        ('another_store', 'put the right folder back'),
      ]) {
        final status = {
          'stores': [
            {..._proton, 'failing': _failing(why, const Duration(days: 70))},
          ],
          'alerts': [
            _alert(kind, store: 'p', data: {'only_copies': 7}),
          ],
        };
        final said = words(notices(live(status), now).single);
        expect(said, contains(remedy), reason: kind);
        final lost = said.indexOf('gone for good');
        if (lost >= 0) expect(said.indexOf(remedy), lessThan(lost));
      }
    }
    final place = places(
      live({
        'stores': [
          {..._proton, 'failing': _failing('signed_out')},
        ],
      }),
      now,
    ).single;
    expect(
      place.says,
      'The folder /my-files/FriDrive in Proton Drive. It is signed out; this '
      'began 1 minute ago. No copies yet.',
    );
  });

  test('a path with a space is quoted for the terminal', () {
    final notice = said({
      'health': 'incomplete',
      'why_incomplete': [
        {'kind': 'folder_missing', 'path': "/w/Ada's music", 'what': 'x'},
      ],
    }).single;
    expect(words(notice), contains(r"“fri add '/w/Ada'\''s music'”"));
  });

  test('a path in a command is that path to a terminal, and nothing else', () {
    WirePath bytes(List<int> bytes) => WirePath.fromBytes(bytes);
    for (final (path, words) in [
      (WirePath.fromJson('/w/a-b~c.txt'), '/w/a-b~c.txt'),
      (WirePath.fromJson('~/w'), "'~/w'"),
      (WirePath.fromJson('~ada'), "'~ada'"),
      (WirePath.fromJson('-rf'), './-rf'),
      (WirePath.fromJson('-r f'), "'./-r f'"),
      (WirePath.fromJson(r'/w/$(x)'), r"'/w/$(x)'"),
      (WirePath.fromJson('/w/a\nb'), r"$'/w/a\x0ab'"),
      (
        bytes([...'/w/caf'.codeUnits, 0xe9, ...r"'\".codeUnits]),
        r"$'/w/caf\xe9\x27\x5c'",
      ),
      (bytes([0x2d, 0xe9]), r"$'./-\xe9'"),
    ]) {
      expect(typed(path), words);
    }
  });

  test('a folder that is no text is told to the terminal whole', () {
    final path = WirePath.fromBytes([...'/media/caf'.codeUnits, 0xe9]).json;
    final missing = said({
      'health': 'incomplete',
      'why_incomplete': [
        {'kind': 'folder_missing', 'path': path, 'what': 'x'},
      ],
    }).single;
    expect(words(missing), contains(r"“fri add $'/media/caf\xe9'” in a"));
  });

  test('no answer for some ten minutes is no longer just busy', () {
    for (final (minutes, tone) in [
      (0, Tone.waiting),
      (9, Tone.waiting),
      (10, Tone.trouble),
    ]) {
      final silent = line(
        Down(
          const NoAnswer(Duration(seconds: 15)),
          since: now.subtract(Duration(minutes: minutes)),
        ),
      );
      expect((silent.tone, silent.short), (tone, 'No answer from FriDrive'));
      // Restarting an Agent that reads a large Library only sets it back.
      expect(silent.details.join(), contains('Only if this lasts for hours'));
    }
  });

  test('two folders in Proton Drive are told apart', () {
    final shown = places(
      live({
        'stores': [
          _proton,
          {..._proton, 'id': 'q', 'folder': '/my-files/Second'},
        ],
      }),
      now,
    );
    expect(shown.map((p) => p.name), [
      'Proton Drive, /my-files/FriDrive',
      'Proton Drive, /my-files/Second',
    ]);
  });

  test('every kind is worded here, never with the Agent’s English', () {
    final stores = [_disk('b'), _proton];
    final all = [
      for (final kind in AlertKind.values.where((k) => k != AlertKind.other))
        for (final store in ['b', 'p', null])
          ...said({
            'rule': _rule,
            'stores': stores,
            'alerts': [_alert(wireName(kind), store: store)],
          }),
      for (final kind in FailingKind.values.where(
        (k) => k != FailingKind.other,
      ))
        for (final store in [_disk('b'), _proton])
          ...said({
            'stores': [
              {...store, 'failing': _failing(wireName(kind))},
            ],
          }),
      for (final kind in ProblemKind.values.where(
        (k) => k != ProblemKind.other,
      ))
        ...said({
          'health': 'incomplete',
          'why_incomplete': [
            {
              'kind': wireName(kind),
              'path': '/w',
              'device': _studio,
              'what': 'ENGLISH',
            },
          ],
        }),
      for (final why in HeldBack.values)
        ...said({
          'syncs': [
            {'device': _studio, 'held_back': wireName(why)},
          ],
        }),
    ];
    for (final notice in all) {
      expect(notice.details, isNotEmpty, reason: notice.title);
      expect(words(notice), isNot(contains('ENGLISH')));
      expect(words(notice), isNot(contains('null')));
      // Words only the glossary explains.
      expect(
        words(notice),
        isNot(
          matches(RegExp(r'\b(Agent|Vault|Store|Catalog|Rule|Copies|Copy)\b')),
        ),
      );
    }
  });

  test('a kind this app does not know is told in the Agent’s English', () {
    for (final status in <Json>[
      {
        'alerts': [_alert('something_new')],
      },
      {
        'health': 'incomplete',
        'why_incomplete': [
          {'kind': 'something_new', 'what': 'ENGLISH'},
        ],
      },
      {
        'stores': [_disk('b', failing: _failing('something_new'))],
      },
    ]) {
      expect(words(said(status).single), contains('ENGLISH'));
    }
    expect(
      line(live({'health': 'stopped', 'stopped': 'ENGLISH'})).details,
      contains('ENGLISH'),
    );
    expect(short({'health': 'incomplete'}), (Tone.trouble, '1 problem'));
    expect(short({'health': 'something_new'}), (
      Tone.trouble,
      'Update the app',
    ));
  });

  test('a device asking is answered under Questions', () {
    final until = DateTime(2026, 12, 23, 14, 38).millisecondsSinceEpoch;
    final one = said({
      'joins_asked': [
        {'id': 'r1', 'device': _laptop, 'code': '123-456', 'until_ms': until},
      ],
    }).single;
    expect((one.tone, one.at), (Tone.asks, Section.questions));
    expect(one.details, [
      'Compare the code it shows under Questions, and let it in there or '
          'turn it away.',
      'It asks until 14:38.',
    ]);
    final two = said({
      'joins_asked': [
        {'id': 'r1', 'device': _laptop, 'code': '123-456', 'replaces': _studio},
        {'id': 'r2', 'device': 'cccccccc3', 'code': '222-222'},
      ],
    });
    for (final notice in two) {
      expect(notice.details.first, startsWith('More than one device asks'));
      expect(words(notice), isNot(contains('fri ')));
    }
    expect(two.first.title, 'A device asks to join in place of studio');
  });

  test('what to add for the copies asked for, or to ask for less', () {
    final notice = said({
      'rule': _rule,
      'alerts': [_alert('rule_unmeetable')],
      'unmeetable': {
        'needs': [
          {'offsite': 1},
          {'stores': 2},
        ],
        'meetable': {'min_copies': 1, 'media': 1, 'offsite': 0},
      },
    }).single;
    expect(notice.details, [
      'Each file should have 2 copies, on 2 kinds of storage, 1 of them in '
          'another location.',
      'It takes 1 more place in another location.',
      'It takes 2 more places of any kind.',
      'Under Rules you can add it, or ask for less.',
    ]);
    expect(notice.at, Section.rules);
  });

  test('a Device that stopped says why and what to do', () {
    for (final (kind, step, command) in [
      ('rolled_back', 'join', 'fri join'),
      ('removed', 'recover', 'fri recover'),
      ('not_approved', 'something_new', 'fri status'),
    ]) {
      final stopped = line(
        live({
          'health': 'stopped',
          'stopped': 'ENGLISH',
          'why_stopped': {
            'kind': kind,
            'next': {'step': step},
          },
        }),
      );
      expect(stopped.details.join(), contains(command));
      expect(stopped.details.join(), isNot(contains('ENGLISH')));
    }
  });

  test('the places say how each is', () {
    final shown = places(
      live({
        'stores': [
          {
            'id': 'v',
            'kind': 'vault',
            'last_copy_ms': past(const Duration(minutes: 5)),
          },
          {'id': 'w', 'kind': 'vault', 'device': _studio},
          _disk(
            'b',
            failing: _failing('not_there', const Duration(hours: 3)),
            last: past(const Duration(days: 1)),
          ),
          {..._proton, 'device': _studio, 'copies_to_put': 1200},
        ],
        'syncs': [
          {'device': _studio, 'last_sync_ms': past(const Duration(seconds: 5))},
          {'device': _laptop, 'catching_up': true},
        ],
      }, _names),
      now,
    );
    expect(shown.map((p) => (p.tone, p.name, p.says)), [
      (Tone.good, 'This device', 'Last copy 5 minutes ago.'),
      (Tone.good, 'studio', 'Up to date just now.'),
      (
        Tone.waiting,
        'b',
        'Disk at /media/b. It is not there; this began 3 hours ago. Last copy '
            '1 day ago.',
      ),
      (
        Tone.quiet,
        'Proton Drive',
        'The folder /my-files/FriDrive in Proton Drive. Through studio. No '
            'copies yet.',
      ),
      (Tone.quiet, 'device bbbbbbbb', 'Catching up with it now.'),
    ]);
  });

  test('why a file waits', () {
    String why(int copies, int media, int offsite, [String? waits]) =>
        waitsBecause(
          ShortFile.fromJson({
            'id': 'f',
            'path': '/w/a',
            'copies': copies,
            'media': media,
            'offsite': offsite,
            'waits_for': waits == null ? null : {'device': waits},
          }),
          Rule.fromJson(_rule),
          Names(live({}, _names)),
        );
    expect(why(1, 1, 0), 'Has 1 of 2 copies.');
    expect(why(2, 2, 0), 'Has 0 of 1 copy in another location.');
    expect(why(2, 1, 1), 'Is on 1 of 2 kinds of storage.');
    expect(why(1, 1, 0, _studio), endsWith('Waits for studio to wake.'));
  });

  test('how long ago is said in round words', () {
    for (final (past, words) in [
      (const Duration(seconds: 59), 'just now'),
      (const Duration(seconds: -5), 'just now'),
      (const Duration(minutes: 1), '1 minute ago'),
      (const Duration(hours: 23), '23 hours ago'),
      (const Duration(days: 30), '30 days ago'),
      (const Duration(days: 40), 'on 13 November 2026'),
    ]) {
      expect(ago(now.subtract(past).millisecondsSinceEpoch, now), words);
    }
    expect(grouped(1234567), '1,234,567');
  });

  test('FriDrive not reached says what to do', () {
    const both = ProtocolRange(1, 1);
    for (final (why, tone, short) in <(AgentFailure, Tone, String)>[
      (const NotRunning('/s'), Tone.trouble, 'FriDrive is not running'),
      (
        const WrongProtocol(both, Update.agent),
        Tone.trouble,
        'FriDrive needs an update',
      ),
      (
        const WrongProtocol(both, Update.client),
        Tone.trouble,
        'App needs an update',
      ),
      (const WrongProtocol(both, Update.other), Tone.trouble, 'Update needed'),
      (
        const NoAnswer(Duration(seconds: 15)),
        Tone.waiting,
        'No answer from FriDrive',
      ),
      (const BadSocket('too long'), Tone.trouble, 'FriDrive not reached'),
      (const Disconnected('it closed'), Tone.trouble, 'FriDrive not reached'),
    ]) {
      final down = line(Down(why));
      expect((down.tone, down.short), (tone, short));
      expect(down.details, isNotEmpty);
    }
    expect(line(const Down(NotRunning('/s'))).commands.map((c) => c.$2), [
      'fri service install',
      'fri status',
    ]);
    expect(line(const Connecting()).tone, Tone.quiet);
    expect(line(live({'health': 'no_library'})).tone, Tone.quiet);
  });
}
