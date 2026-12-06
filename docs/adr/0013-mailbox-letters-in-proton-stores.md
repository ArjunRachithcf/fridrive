# Devices that cannot reach each other leave signed letters in a Proton Store

When the last sync a Device asked for with another one failed, directly and through a relay, the two exchange Catalog changes as letters in a Proton Drive Store both reach: every few minutes, aligned to the clock like Catalog Copies, and only while some Device is unreached. A letter is a pack like any other, sealed under the Library key and bound to its name (`Pack::seal`), padded like a Catalog Copy's changes (ADR 0012), and signed inside by the writing Device's key over its name and contents. It holds the writer's Frontier and the changes the reader lacks as far as the writer knows, so each letter taken in is answered with what the other Device now holds. The reader moves a letter to Proton's trash once it has taken it in. A Version's contents are not sent: the Rule already puts its Copies in that Store, and `fri get` reads them there when no Device can give them. The iroh Links keep being tried, and a Device reached again is synced directly and written to no more.

A Proton Store's record names the one Device that added it, but another Device's Proton CLI signed in to the same account reaches it too, which its folder's marker shows, so letters go into every Proton Store a Device's CLI reaches, its own or not. A disk Store is never a mailbox: only one Device reaches it.

Who can write: only someone in the Proton account can put a file there; only a holder of the Library key (every Device, ever, and the Recovery phrase) can make one that opens; only a Device's key makes one that is taken in, and only from a Device the Catalog lists or lists as removed. The changes inside are signed one by one and `merge` takes in or refuses them as over a Link, so a letter can only add what its Devices signed. A removed Device's letter is taken in, as its sync is (ADR 0010), but what it says the reader holds is not.

Replay: a letter read again, as one restored from the trash, or the same letter found in two Stores, changes nothing: its changes are taken in once, and an older Frontier only makes the next letter carry more. Every letter has a new random name, as a pack is never replaced.

What a Store sees: letter names are `mail-<to>-<from>-<random>`, where each tag is a keyed hash of a Device's key under a key from the Library key, so the Store learns that some Devices exchange letters and when, not which. It sees when a round wrote letters, so roughly when Catalogs changed while Devices were apart, at the round's granularity, and each letter's padded size. Each letter is readable by every holder of the Library key with access to the account, as Catalog Copies are; a Device removed but still signed in to the account can read the letters, which carry only what Catalog Copies there already hold.

Sealing is symmetric (XChaCha20-Poly1305 under a 256-bit key from the Library key), so no key exchange happens and ADR 0008 has nothing to protect here: a quantum computer halves the key's strength at most.

## Considered Options

- **Read the other Devices' Catalog Copies from the Store**: needs no new format, but each Device writes Copies only to Stores it added, every read downloads a whole Copy, and Copies go out only on their own schedule.
- **One letter per Device holding all its changes since the other last answered, replacing the previous one**: at most one letter per pair, but each window uploads everything since the other Device went away again.
- **Letters for every Device in one outbox per writer**: fewer uploads with many Devices, but needs every reader's acknowledgement before a letter can go, and FriDrive has two Devices for now.
- **A Link trait with iroh and the mailbox behind it**: the spec's swap point, but the mailbox carries no join and no download, so the shared part is only "bring two Catalogs level", which each side does differently. Revisit if a third Link appears.
- **Leave letters unsigned**: the Library key alone opens them, but then the Recovery phrase or a removed Device could speak for a current Device about what it holds, and hold back what is sent to it.
