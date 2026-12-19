# A damaged pack in the Vault is mended from a Store's whole copy, or its Copies there are recorded lost

Status: Accepted, 2026-12-19 (#201). It takes up what ADR 0025, decision 4, left to #201 after #198 and #202, and follows from ADR 0005, 0022, 0025 and 0026.

## Context

A closed pack in this Device's Vault can be damaged on its disk: a bad sector, a cut short or missing file, a byte changed. Since #198 `Vault::pack` refuses a pack that no longer has the hash it was first given out with, so it is never given to a Store again, and `Vault::forget` leaves it as it is (`Forgot::damaged`). Since #202 the Mover records a Copy only for a Version that decrypts from the packs given out, and passes over one that does not. Nothing put the good bytes back, though, and nothing told anyone:

- The Versions with a chunk in that pack stayed unreadable on this Device, while the Vault's Copy of them kept counting toward the Rule.
- A Store holding the pack whole, as given out, was never asked for it.
- The Versions let go whose chunks were in it left `let-go.json` as forgotten, so its space would not come back even once it read whole again.
- A new save sharing a chunk with it was taken as stored, as the Vault takes a chunk it holds as stored, and needed the damaged bytes too.
- An own pack damaged before it was first given out has its first hash taken from the damaged bytes (#202), so every Store holding it holds the same damage.

## Decision

1. **Found as it is used.** The Vault keeps every own closed pack found damaged in its index, with when (`damaged`): by `pack` (hash changed, cut short or gone), by a read of a chunk that does not decrypt, by a check of a Version in it (`check_in_pack`, `check_given`), and by `forget`'s check before it rewrites a pack. A transit pack is not kept: the Mover drops it and downloads its Versions again (#202). The pack being filled is not either: it is checked as it is first given out. The Vault does not scrub its packs on its own; damage no use touches waits until one does, as a `fri get`, a download by another Device, a put to a Store, a check of a Store or a forget.
2. **Mended from a Store's whole copy.** The Mover, at each round and at each look at the disks (`REACH`) while one waits, asks every Store this Device reaches for each damaged pack by its name. A copy with the hash the pack was first given out with (`Vault::given_hash`), which is what every Store it was put in was given, is written back in place (`Vault::mend`): checked against that hash and the pack's length first, written to a file beside it, synced, renamed over it, and the folder synced, so a crash leaves the damaged pack or the whole one; a file left beside it is deleted when the Vault opens, and the pack mended again. The pack's name, place in the map and first hash never change, so every Store's copy and every map given out stay right, and it is given out again. The Versions in it read whole again.
3. **Otherwise its Copies here are recorded lost, and that is an Alert.** When every Store reached answered and none holds it whole, the Copies in this Vault of the Versions that do not read whole from it are recorded lost (`CopyLost`), so they count no more and the Planner copies them again from their other Copies, and the Vault keeps that the pack is not mended (`Vault::unmended`) and is not asked about again. That is so at once for a pack with no first hash, never given out or given out before the Vault kept hashes, and for a pack whose own bytes still have its first hash, as its damage came before it was first given out (#202): the Store's copies hold the same damage. Recording lost rechecks each Version held here, so a read that failed for a passing reason costs no Copy. A Store that cannot answer now, as a disk unplugged or Proton Drive out of reach, leaves the pack to be asked about again after `RETRY`; one retired is no Store, so it holds nothing up for good. While a pack not mended stays and cost a Copy, `status` shows the Alert `vault_damaged`, with the Vault's Store id and how many Versions' Copies it cost (`AlertData::lost`); the Mover tells `Health`, so `status` never waits on the Vault.
4. **The Versions let go come back to the list.** A Version let go, some of whose chunks only a damaged pack kept as `forget` left it as it is, is noted in the Vault with that pack (`damage_held`). Once the pack is mended, `mend` names them, the Mover lists them as let go again and then tells the Vault (`Vault::relisted`), and the next forget gives the space back. Losing the note, as in a crash between the two, costs space, never data.
5. **A new write never needs a damaged chunk.** A chunk held only in a pack found damaged is not taken as stored: the write stores it afresh in the pack being filled, and the index reads it from there. Its place in the damaged pack moves to the forgotten places (`gone`), so the map keeps it where it was and only grows, and a Store holding that pack still reads through it. Every Version with that chunk, earlier ones too, reads the new copy. Storing afresh, rather than mending first, needs no Store and works when none holds the pack whole.

## Effects

- A pack damaged on this disk after it was given out to a Store mends itself the first time something uses it, with no one asked. One no Store holds whole costs the Copies here of the Versions it hit, which `fri status` and every client show.
- The Alert lasts while the pack stays damaged in the Vault: until it is forgotten whole, or never, even once the Versions it cost are copied again or read again into the Vault (as `fri get` does from a Store, storing the damaged chunks afresh). Clearing it once those Versions are whole elsewhere is left until it is asked for.
- A Copy in a Store whose pack is damaged there too, while this Vault's is damaged, still counts (ADR 0025, decision 8, and the Mover's check keep it, as it may hold the only whole copy of some chunks). Only this Vault's Copies are recorded lost here.
- A File at home here whose Version's Copy in the Vault was recorded lost is not read again from the File on disk: a read of a file whose contents are its File's newest Version is discarded (ADR 0025, 5). The Planner copies it from elsewhere, or it is read again into the Vault by `fri get` from a Store.
- A read that fails for a passing reason, such as too many files open, may note a whole pack as damaged. It then costs a Store download to mend, or, with no whole copy, nothing: recording lost finds every Version whole. Its chunks are stored afresh by later writes, which costs space.
- Every damaged pack waiting to be mended is looked up at each look at the disks: one query of the index.
- `AlertKind::VaultDamaged` and `AlertData::lost` read as `other` and nothing to a client before them, so the protocol version stays 11 (ADR 0026).

## Considered Options

- **Mend from a Store, record lost otherwise** (chosen).
- **Scrub every pack against its first hash on a timer**: finds damage nothing uses, but reads the whole Vault again and again; left until it is asked for.
- **Check each held chunk a write would take as stored**: no pack need be found damaged first, but every save of a changed large File would read and decrypt every unchanged chunk again.
- **Mend first, and only then let writes go on**: a write sharing a chunk with a pack no Store holds whole would still need its damaged bytes.
- **Record lost whenever any Store cannot answer**: decides sooner, but a disk unplugged for a while would cost Copies a mend would have kept; a Store retired holds nothing up.
- **Ask the worker of each Store to mend during its check**: no Store asked by two threads, but no one place could tell that no Store holds the pack whole.
