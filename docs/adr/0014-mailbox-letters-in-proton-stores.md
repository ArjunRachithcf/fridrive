# Devices that cannot reach each other leave signed letters in a Proton Store

When two Devices cannot sync directly or through a relay (below), the two exchange Catalog changes as letters in a Proton Drive Store both reach. Rounds come every few minutes, aligned to the clock like Catalog Copies. They run only while some Device is unreached, plus one more after that and one when the Agent starts, to take in what is waiting and clear away a Device's own letters; that one comes again until a round goes through, as a Store can fail to list just then.

A letter is a pack like any other, sealed under the Library key and bound to its name (`Pack::seal`), padded like a Catalog Copy's changes (ADR 0012), and signed inside by the writing Device's key over its name and contents.

A Version's contents are not sent: the Rule already puts its Copies in that Store, and `fri get` reads them there when no Device can give them, once the writer's next Catalog Copy, which holds its pack map, is there. The iroh Links keep being tried, and a Device reached again is synced directly and written to no more.

A Proton Store's record names the one Device that added it, but another Device's Proton CLI signed in to the same account reaches it too, which its folder's marker shows. So letters go into every Proton Store a Device's CLI reaches, its own or not. A disk Store is never a mailbox: only one Device reaches it.

## What a letter says, and when one is written

The Links tell the mailbox two things. A Device is **unreached** when the last sync this Device asked for with it failed and no sync with it went through either way for three sync intervals (at least five seconds). So a Device that reaches this one while this one cannot reach it is not written to: its syncs keep both level. **level** is what the other said it holds in the last sync that went through either way: for a sync asked here, at the start of its last round, in which the other took in nothing, so it holds that whatever it held back; for one it asked, at its start. Either way it holds at least that.

For each other Device, a Device keeps (`exchange` in the Agent), since its Agent started or the Links last gave a new level, which starts it over from there:

- **holds**: what the other holds at least: the Frontier in its newest fresh letter, even one lower than before (a Catalog restored from a backup, ADR 0010), or else the level;
- **sent**: what the other will hold once it reads every letter of this Device's current run to it;
- **a run** of letters to it, numbered 1, 2, …; how far the other said it read them with none missing (**acked**); and the newest letter that carried changes or asked (**waiting**), with when the first of those not acked was written. A run number is the wall clock in milliseconds, or one more than the last run this Device started, which is kept on disk, so it is higher than every run before it, even after the clock is set back;
- the same of the other's letters to this Device: their run, how far it read them with none missing, and the highest number it saw.

A letter carries the writer's Frontier, the changes after `sent ∪ holds` (at most one pack's worth), its run and number, how far the writer read the reader's current run and the highest number it saw there, and whether it asks for an answer.

**The reader** takes in every letter for it, in the order written, and answers a letter only if it is fresh (not read before and not of an older run) and it asked, or `merge` added something from it, or it shows one of the writer's letters missing (a number seen above those read with none missing).

**The writer** writes when there are changes after `sent ∪ holds`, when an answer is due, or when it asks.

- It asks when it knows nothing of what the other holds, or when a letter that carried changes or asked went unacked for six hours; either at most once each six hours.
- When the other says a letter of the current run is missing, the writer starts a new run: `sent` is forgotten, and the letter carries every change after `holds`, and asks.
- When a fresh letter from the other has read every letter that carried changes, yet its Frontier lacks part of `sent`, `merge` held those changes back. That can be for a while: a clock more than an hour ahead, an approval not there yet, a change from a newer FriDrive until it is updated. Or it can be for good: a fork of a rolled-back Device's log. The writer cannot tell which, so once the other has read every letter of the run it sends every change after `holds` again, asking: right away the first time, then six hours after that, then twelve, then every twenty-four hours, for as long as the other's newest fresh letter still lacks them. This is kept on a timer, not tied to the other writing, so it happens while both Devices are otherwise quiet. Once a fresh letter holds all of `sent`, it stops and starts over from "right away".
- When the other starts a new run (its Agent started again, maybe on a restored Catalog), `sent` is forgotten too.

## Why this is right

**It converges.** Take a change C the reader lacks and could take in, now or once whatever holds it back has passed. Until a letter carries C, C is after `sent ∪ holds`, so some letter L of the writer's current run carries it.

- If L is read and `merge` takes C in, C is there.
- If L is lost, any later letter of the run read by the reader shows L missing, and the reader answers it. If no later letter comes, L waited unacked, so within six hours the writer asks in a new letter of the run, which shows L missing in the same way. The writer then starts a new run that carries everything after `holds`, which does not include C, as the reader never took it in.
- If L is read but `merge` holds C back, the reader's next fresh letter has read L yet lacks C. One comes: L waits for an acknowledgement, so if the reader writes nothing, the writer asks within six hours and the reader answers. From then on the writer sends C again at least once every twenty-four hours, whatever either side writes. Once whatever held C back has passed, the next of those carries it in.
- If the reader's Catalog is restored and so loses C, its Agent starts a new run, and its first letter both forgets `sent` and gives the lower `holds`, so C goes again.

This needs letters to keep arriving at all, which is what the Store is for. A Device off for good gets nothing, and needs nothing.

**It stops.** Each letter is due to one of these things, and each runs out or is bounded:

- *Changes after `sent ∪ holds`*: each letter moves `sent` past the changes it carries, and answers never move it back. Three things do:
  - a new run, which needs a letter shown missing: one per letter lost;
  - the other starting a new run: one per restart of its Agent;
  - changes held back: right away, after six hours, after twelve more, then at most once each twenty-four hours, each answered once; it stops once the other holds them.
- *An answer*: due only to a fresh letter that added something, asked, or showed a gap. Something added is new to the reader, so finitely many. A gap is closed by the new run it starts.
- *A question*: at most once each six hours, and only while something waits unacked or nothing is known. Once the reader reads it, it is acked.
- *An answer itself* waits for no acknowledgement, so answers do not answer each other.

**Its cost.**

- While the other Device is off, a Device writes each change once and then one small question every six hours. That is four a day, each at least 64 KB, and each kept 30 days in Proton's trash once read, counting against the quota (ADR 0013).
- A change held back for good, such as a fork, costs each side its changes after `holds` again, asking, and the answer to it: about nine letters between the two Devices on the first day, then one round trip a day for as long as the Devices stay apart (measured in the Agent's exchange tests).
- When both Devices are active, the clock-aligned rounds make their letters cross: each change still goes out once, and a crossing adds an answer or two of no changes.
- Every restart of either Agent costs a question and its answer, and changes after `holds` sent once more.
- A Device that has not synced with another since its Agent started (just joined, or the other was away at start) may write it a question before their first sync goes through; it is cleared away once they sync.
- A Device's letters to another pile up while that one sleeps, one per round with changes, and are read in one round when it wakes: two CLI runs each. Coalescing them is left for later.

The reader moves each letter to Proton's trash once it has taken it in. The writer moves its own letters to the trash once it has synced level with that Device directly, or that Device left the Library. So a Device back on a Link that works before it ever reads its letters leaves none behind.

## Who can write

- Only someone in the Proton account can put a file there.
- Only a holder of the Library key (every Device, ever, and the Recovery phrase) can make one that opens.
- Only a Device's own key makes one that is taken in, and only from a Device the Catalog lists or lists as removed.
- Anything else under a Device's tag goes to the trash unread, so it is fetched once: a letter that does not open, is for another Device, is signed by another key than it names, or is from a key the Catalog does not list (yet). A real letter from a Device whose approval had not arrived is asked about and sent again by its writer, as if lost.
- The changes inside are signed one by one, and `merge` takes in or refuses them as over a Link, so a letter can only add what its Devices signed. A removed Device's letter is taken in, as its sync is (ADR 0010), but what it says the reader holds is not.
- A letter `merge` fails on, as with a full disk, is tried again in the next rounds, and left alone for the run after three tries.

## Replay

A letter read again changes nothing. This covers one given back from the trash by someone in the account, or the same letter found in two Stores. Its changes are taken in once. A letter not fresh never lowers `holds` and is never answered, so an old question re-uploaded costs no answer. Every letter has a new random name, as a pack is never replaced.

## What the Store learns

- Letter names are `mail-<to>-<from>-<random>`, where each tag is a keyed hash of a Device's key under a key from the Library key. The Store does not learn which Devices write, but the tags never change, so it can link every letter of one pair over time.
- Letters show when Devices are apart. A Device whose letters go unread, and that writes none itself, is off, asleep or cut off. When letters are written shows roughly when a Catalog changed then, at the round's granularity.
- It sees each letter's padded size.
- Every holder of the Library key with access to the account can read the letters, as it can Catalog Copies. A Device removed but still signed in can read them; they carry only what Catalog Copies there already hold.

## Post-quantum

Sealing is symmetric (XChaCha20-Poly1305 under a 256-bit key from the Library key), so no key exchange happens and ADR 0008 has nothing to protect here: a quantum computer halves the key's strength at most.

## Considered Options

- **Read the other Devices' Catalog Copies from the Store**: needs no new format, but each Device writes Copies only to Stores it added, every read downloads a whole Copy, and Copies go out only on their own schedule.
- **Answer every letter that brings something the reader lacks, and resend from what the answer says it holds**: simple, but a change held back for good is lacked forever, so the two Devices write each other a letter every round without end.
- **Take a change held back once as held back for good**: costs nothing more for a fork, but a change held back only for a while (a clock ahead, an approval not there yet) would never come again while the Devices stay apart.
- **Resend everything since the last answer on a timer**: recovers lost letters without numbering them, but a Device off for days has the same large letter uploaded again and again.
- **One letter per pair holding every change since the other last answered, replaced each round**: at most one letter per pair, with the same cost as the timer.
- **Letters for every Device in one outbox per writer**: fewer uploads with many Devices, but needs every reader's acknowledgement before a letter can go, and FriDrive has two Devices for now.
- **A Link trait with iroh and the mailbox behind it**: the swap point the spec first named, but the mailbox carries no join and no download, so the shared part is only "bring two Catalogs level", which each side does differently. Revisit if a third Link appears.
- **Leave letters unsigned**: the Library key alone opens them, but then the Recovery phrase or a removed Device could speak for a current Device about what it holds, and hold back what is sent to it.
- **Tags that change over time**: hide which letters belong to one pair, but each Device must then try every tag of a period to find its own; two Devices make the pair obvious anyway.
