# Devices that cannot reach each other leave signed letters in a Proton Store

When the last sync a Device asked for with another one failed, directly and through a relay, the two exchange Catalog changes as letters in a Proton Drive Store both reach. Rounds come every few minutes, aligned to the clock like Catalog Copies. They run only while some Device is unreached, plus one more after that and one when the Agent starts, to take in what is waiting and clear away a Device's own letters.

A letter is a pack like any other, sealed under the Library key and bound to its name (`Pack::seal`), padded like a Catalog Copy's changes (ADR 0012), and signed inside by the writing Device's key over its name and contents. It holds the writer's Frontier, whether the writer asks what the reader holds, and changes the reader lacks.

Each change goes out once while the other Device is away, however long, in letters of at most one pack each: nothing more is written to it until it answers. A Device answers a letter that carried anything it lacked, whether taken in or held back, as when a letter between was lost or a clock is ahead, and a letter that asked. The answer says what it holds, and the next letter carries whatever it still lacks. A Device that knows nothing of what the other holds (since the Agent started, no letter and no sync level with it) asks once instead.

The reader moves each letter to Proton's trash once it has taken it in. The writer moves its own letters to the trash once it has synced level with that Device directly, or that Device left the Library, so a Device back on a Link that works before it ever reads its letters leaves none behind. Trashed letters stay there 30 days and count against the quota, as trashed packs do (ADR 0013).

A Version's contents are not sent: the Rule already puts its Copies in that Store, and `fri get` reads them there when no Device can give them, once the writer's next Catalog Copy, which holds its pack map, is there. The iroh Links keep being tried, and a Device reached again is synced directly and written to no more.

A Proton Store's record names the one Device that added it, but another Device's Proton CLI signed in to the same account reaches it too, which its folder's marker shows. So letters go into every Proton Store a Device's CLI reaches, its own or not. A disk Store is never a mailbox: only one Device reaches it.

## Who can write

- Only someone in the Proton account can put a file there.
- Only a holder of the Library key (every Device, ever, and the Recovery phrase) can make one that opens.
- Only a Device's own key makes one that is taken in, and only from a Device the Catalog lists or lists as removed. A letter that does not open, is for another Device or is signed by another key than it names goes to the trash unread, so it is fetched once. One from a Device the Catalog does not list yet is left until the Devices change.
- The changes inside are signed one by one, and `merge` takes in or refuses them as over a Link, so a letter can only add what its Devices signed. A removed Device's letter is taken in, as its sync is (ADR 0010), but what it says the reader holds is not.

## Replay

A letter read again, as one given back from the trash, or the same letter found in two Stores, changes nothing: its changes are taken in once, and a Frontier older than one already taken in is ignored. Every letter has a new random name, as a pack is never replaced.

## What the Store learns

- Letter names are `mail-<to>-<from>-<random>`, where each tag is a keyed hash of a Device's key under a key from the Library key. The Store does not learn which Devices write, but the tags never change, so it can link every letter of one pair over time.
- Letters show when Devices are apart. A Device whose letters go unread, and that writes none itself, is off, asleep or cut off. When letters are written shows roughly when a Catalog changed then, at the round's granularity.
- It sees each letter's padded size.
- Every holder of the Library key with access to the account can read the letters, as it can Catalog Copies. A Device removed but still signed in can read them; they carry only what Catalog Copies there already hold.

## Post-quantum

Sealing is symmetric (XChaCha20-Poly1305 under a 256-bit key from the Library key), so no key exchange happens and ADR 0008 has nothing to protect here: a quantum computer halves the key's strength at most.

## Considered Options

- **Read the other Devices' Catalog Copies from the Store**: needs no new format, but each Device writes Copies only to Stores it added, every read downloads a whole Copy, and Copies go out only on their own schedule.
- **One letter per pair holding every change since the other last answered, replaced each round**: at most one letter per pair, but a Device away for long has the same large letter uploaded again and again.
- **Letters for every Device in one outbox per writer**: fewer uploads with many Devices, but needs every reader's acknowledgement before a letter can go, and FriDrive has two Devices for now.
- **A Link trait with iroh and the mailbox behind it**: the swap point the spec first named, but the mailbox carries no join and no download, so the shared part is only "bring two Catalogs level", which each side does differently. Revisit if a third Link appears.
- **Leave letters unsigned**: the Library key alone opens them, but then the Recovery phrase or a removed Device could speak for a current Device about what it holds, and hold back what is sent to it.
- **Tags that change over time**: hide which letters belong to one pair, but each Device must then try every tag of a period to find its own; two Devices make the pair obvious anyway.
