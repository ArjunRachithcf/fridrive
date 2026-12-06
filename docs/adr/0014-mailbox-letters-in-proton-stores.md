# Devices that cannot reach each other leave signed letters in a Proton Store

When the last sync a Device asked for with another one failed, directly and through a relay, the two exchange Catalog changes as letters in a Proton Drive Store both reach. Rounds come every few minutes, aligned to the clock like Catalog Copies. They run only while some Device is unreached, plus one more after that and one when the Agent starts, to take in what is waiting and clear away a Device's own letters.

A letter is a pack like any other, sealed under the Library key and bound to its name (`Pack::seal`), padded like a Catalog Copy's changes (ADR 0012), and signed inside by the writing Device's key over its name and contents.

A Version's contents are not sent: the Rule already puts its Copies in that Store, and `fri get` reads them there when no Device can give them, once the writer's next Catalog Copy, which holds its pack map, is there. The iroh Links keep being tried, and a Device reached again is synced directly and written to no more.

A Proton Store's record names the one Device that added it, but another Device's Proton CLI signed in to the same account reaches it too, which its folder's marker shows. So letters go into every Proton Store a Device's CLI reaches, its own or not. A disk Store is never a mailbox: only one Device reaches it.

## What a letter says, and when one is written

For each other Device, a Device keeps (`exchange` in the Agent):

- **holds**: what the other holds at least: the Frontier in its newest letter, or this Catalog's when the two last synced level directly;
- **sent**: what the other will hold once it reads every letter of this Device's current run to it;
- **a run** of letters to it, numbered 1, 2, …; how far the other said it read them with none missing (**acked**); and the newest letter that carried changes or asked (**waiting**), with when the first of those not acked was written;
- the same of the other's letters to this Device: their run, how far it read them with none missing, and the highest number it saw.

A letter carries the writer's Frontier, the changes after `sent ∪ holds` (at most one pack's worth), its run and number, how far the writer read the reader's current run and the highest number it saw there, and whether it asks for an answer.

**The reader** takes in every letter for it, in the order written, and answers a letter only if it is fresh (not read before and not of an older run) and it asked, or `merge` added something from it, or it shows one of the writer's letters missing (a number seen above those read with none missing).

**The writer** writes when there are changes after `sent ∪ holds`, when an answer is due, or when it asks. It asks when it knows nothing of what the other holds, or when a letter that carried changes or asked went unacked for six hours; either at most once each six hours. When the other says a letter of the current run is missing, the writer starts a new run: `sent` is forgotten, and the letter carries every change after `holds`, and asks.

A Device knows another's state only since its Agent started. A level sync made by the Links starts it over from that level.

## Why this is right

**It converges.** Take a change C the reader lacks and could take in. C is in some letter L of the writer's current run, as C is after `sent ∪ holds` until a letter carried it.

- If L is read, C is taken in.
- If L is lost, any later letter of the run read by the reader shows L missing, and the reader answers it.
- If no later letter comes, L waited unacked, so within six hours the writer asks in a new letter of the run, which shows L missing in the same way.
- The writer then starts a new run that carries everything after `holds`, which does not include C, as the reader never took it in.

This needs letters to keep arriving at all, which is what the Store is for. A Device off for good gets nothing, and needs nothing.

**It stops.** Each letter is due to one of three things, and each runs out:

- *Changes after `sent ∪ holds`*: each letter moves `sent` past the changes it carries, and answers never move it back. Only a new run does, and a new run needs a letter shown missing: one per letter lost.
- *An answer*: due only to a fresh letter that added something, asked, or showed a gap. Something added is new to the reader, so finitely many. A question is asked at most once each six hours, and only while a letter waits unacked or nothing is known. A gap is closed by the new run it starts.
- *A question*: at most once each six hours, and only while something waits unacked. A change the reader holds back for good (a fork of a rolled-back Device's log, ADR 0010; one from a newer FriDrive; one from a clock far ahead) is acked like any other once its letter is read, so it waits for nothing. Such a change costs one letter and, at most, one question and its answer, and is never sent again.
- *An answer itself* waits for no acknowledgement, so answers do not answer each other.

**Its cost.** While the other Device is off, a Device writes each change once and then one small question every six hours. That is four a day, each at least 64 KB, and each kept 30 days in Proton's trash once read, counting against the quota (ADR 0013).

When both Devices are active, the clock-aligned rounds make their letters cross: each change still goes out once, and a crossing adds an answer or two of no changes. Every restart of either Agent costs a question and its answer.

A Device's letters to another pile up while that one sleeps, one per round with changes, and are read in one round when it wakes: two CLI runs each. Coalescing them is left for later.

The reader moves each letter to Proton's trash once it has taken it in. The writer moves its own letters to the trash once it has synced level with that Device directly, or that Device left the Library. So a Device back on a Link that works before it ever reads its letters leaves none behind.

## Who can write

- Only someone in the Proton account can put a file there.
- Only a holder of the Library key (every Device, ever, and the Recovery phrase) can make one that opens.
- Only a Device's own key makes one that is taken in, and only from a Device the Catalog lists or lists as removed.
- Anything else under a Device's tag goes to the trash unread, so it is fetched once: a letter that does not open, is for another Device, is signed by another key than it names, or is from a key the Catalog does not list (yet). A real letter from a Device whose approval had not arrived is asked about and sent again by its writer, as if lost.
- The changes inside are signed one by one, and `merge` takes in or refuses them as over a Link, so a letter can only add what its Devices signed. A removed Device's letter is taken in, as its sync is (ADR 0010), but what it says the reader holds is not.
- A letter `merge` fails on, as with a full disk, is tried again in the next rounds, and left alone for the run after three tries.

## Replay

A letter read again changes nothing. This covers one given back from the trash by someone in the account, or the same letter found in two Stores. Its changes are taken in once. A Frontier older than one already known is ignored, and a letter not fresh is never answered, so an old question re-uploaded costs no answer. Every letter has a new random name, as a pack is never replaced.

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
- **Resend everything since the last answer on a timer**: recovers lost letters without numbering them, but a Device off for days has the same large letter uploaded again and again.
- **One letter per pair holding every change since the other last answered, replaced each round**: at most one letter per pair, with the same cost as the timer.
- **Letters for every Device in one outbox per writer**: fewer uploads with many Devices, but needs every reader's acknowledgement before a letter can go, and FriDrive has two Devices for now.
- **A Link trait with iroh and the mailbox behind it**: the swap point the spec first named, but the mailbox carries no join and no download, so the shared part is only "bring two Catalogs level", which each side does differently. Revisit if a third Link appears.
- **Leave letters unsigned**: the Library key alone opens them, but then the Recovery phrase or a removed Device could speak for a current Device about what it holds, and hold back what is sent to it.
- **Tags that change over time**: hide which letters belong to one pair, but each Device must then try every tag of a period to find its own; two Devices make the pair obvious anyway.
