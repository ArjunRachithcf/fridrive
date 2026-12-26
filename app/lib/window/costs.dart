/// What a step costs that nothing undoes, in words.
library;

import '../agent/wire.dart';
import 'notice.dart';
import 'panel.dart';

/// [stores] in a sentence.
String allTaken(List<TakenStore> stores, Names names) =>
    stores.map(names.taken).join(', ');

/// That no Device reaches [stores] once this is done.
String unreached(List<TakenStore> stores, Names names) =>
    'No device reaches ${allTaken(stores, names)} then. The copies there do not '
    'count until you add ${stores.length == 1 ? 'it' : 'each'} on another '
    'one.';

/// What [cost] says of Copies, those lost being [on] a Device or a Store,
/// and how [keeping] the only ones goes, where they need not be lost.
List<Say> costsOf(Cost cost, {required String? on, String? keeping}) => [
  if (cost.versionsLost > 0) ...[
    (
      Tone.trouble,
      '${counted(cost.versionsLost, 'saved version')} of '
          '${counted(cost.filesLost, 'file')} '
          '${cost.versionsLost == 1 ? 'is' : 'are'} lost: the only copy is '
          'on $on.',
    ),
    if (keeping != null)
      (Tone.trouble, '$keeping Remove it only if it is gone for good.'),
  ],
  if (cost.versionsUnreached > cost.versionsLost)
    (
      Tone.trouble,
      'No device of your library reaches a copy of '
          '${counted(cost.versionsUnreached, 'saved version')} of '
          '${counted(cost.filesUnreached, 'file')} then'
          '${cost.versionsLost > 0 ? ', the lost ones among them' : ''}. '
          'FriDrive cannot make those copies again by itself.',
    ),
  if (cost.copies > 0)
    (
      Tone.quiet,
      '${copies(cost.copies)} on $on no longer '
          '${cost.copies == 1 ? 'counts' : 'count'}.',
    )
  else if (on != null)
    (Tone.good, 'No copy counted now is on $on.'),
  if (cost.unmeetable)
    (
      Tone.trouble,
      'The places left cannot hold as many copies as your files should '
          'have.',
    ),
  if (cost.filesShort > 0)
    (
      Tone.waiting,
      '${counted(cost.filesShort, 'more file')} '
          '${cost.filesShort == 1 ? 'has' : 'have'} too few copies then'
          '${cost.unmeetable ? '.' : ', until FriDrive has made them again in '
                    'other places.'}',
    ),
];

/// What letting in [asking] does beyond letting it in, and for good.
List<String> lasting(JoinAsking asking, Names names) => [
  if (asking.replaces case final old?)
    'It takes the place of ${names.device(old)}, which is removed from your '
        'library for good.'
  else if (asking.recovered)
    'It takes over the places it recovered your library from, for good.',
];
