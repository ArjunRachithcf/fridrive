# The Vault forgets a Version by moving the chunks still needed into new packs

Status: Accepted, 2026-12-12 (#155). It is the Vault's way to forget a Version that ADR 0017 left as its own work; the mechanism follows from ADR 0005, 0017, 0021 and 0022, and is open to amendment.

## Context

A Copy released from a Vault (ADR 0022, #139), a Copy freed by Remove download (ADR 0017), and a Version fetched into a Vault before ADR 0021 all leave chunks in this Device's packs that no Copy here needs. The Vault could not give that space back:

- Packs hold many Versions (ADR 0005), and the Versions of one File share chunks, so a Version's chunks are scattered through packs that other Versions still need.
- Every closed pack may already be in Stores, and the map (`Vault::map`) that recovery and `get` read those packs through goes to every Store in the Catalog Copies (ADR 0012). A map given out must stay where the next one starts (`PackMap::after`), and a Store's pack must keep reading through it.
- A closed pack never changes: its hash, kept when first given out, is how a damaged pack in a Store is told from a whole one.
- A worker may be putting a pack into a Store, another Device may be downloading a Version over the Link a chunk at a time, and a save or `get` has written a Version's chunks a moment before its Catalog write records it.

## Decision

1. **Only what this Device let go of.** The Vault forgets only Versions this Device itself let go of in its Vault: today the Copies it releases (ADR 0022, #139), later its Remove downloads. The Mover keeps them in `let-go.json` in the home before it records each Copy gone, so a crash between the two still frees the space; losing that file costs space, never data. A Copy in this Vault that another Device records lost, as a recovery taking over this Device's Stores does (ADR 0023), is never a reason to forget: this Device still holds the Version, and records its Copy again (#153, `held_again`). So a Version this Device let go of is not forgotten either while `LostByAnother` lists it, another Device's word on it being the last. Chunks no Version uses for any other reason, as from a stale read, are not freed.
2. **What is kept.** A Version let go is forgotten only while the Catalog no longer records its Copy here and no Job of this Device's Stores is open for it. Every other Version of its File is kept, as only Versions of one File share chunks, and so is every Version with a Job open in one of this Device's Stores, which a worker may be putting. The Vault keeps besides, on its own, the chunks of every Version written and not yet settled (`Vault::settle`, once the Catalog has recorded it, or never will), and of every Version being read chunk by chunk (`Vault::chunks`), as by another Device downloading it. Only the chunks of Versions let go that none of these needs are unused. Transit packs (ADR 0021) are left to their own rules.
3. **Which packs.** A pack all of whose chunks are unused is deleted, the pack being filled too; the pack before it then becomes the tail and is marked closed, so it is never appended to. A closed pack at least half of whose bytes are unused is rewritten. A pack less unused is left whole: its unused chunks still read, and go when enough of it is unused. The pack being filled is not rewritten until it is closed, and a pack holding a chunk of a Version with an open Job is not rewritten, so a worker never finds the pack it is putting gone.
4. **Rewriting.** The kept chunks are copied as they are, still encrypted, into new packs under the Vault's next pack numbers, up to 16 MB each, closed at once; they never take new chunks, whatever their numbers. The old pack's file is deleted. Its map entries stay, so the map only grows at its end and a Store holding the old pack still reads every Version through it; the new packs' entries are added after. Neither name is ever used for other bytes. Nothing is deleted from a Store: Stores keep the old packs (ADR 0013), a Copy there keeps counting through the map, and a new Copy is put from the new packs.
5. **Crash at any point.** A new pack is recorded as being written before its file is made. The index then records, in one transaction, the old packs' entries as forgotten, the kept chunks' new places, and the new packs closed. Only after that are the old files deleted. When the Vault opens, a new pack not recorded is deleted, and so is an old pack whose forgetting was recorded. Before the commit every Version reads from the old packs, after it from the new ones.
6. **When.** The Mover has the Vault forget at each round while Versions it let go of are waiting, reading the Catalog again with the Vault held, so a Version written then is either recorded in what it reads or still unsettled. A Version let go that is held here again, as after `fri get`, is no longer let go. When a read held chunks back, it forgets again after a while. It never forgets on a Device that stopped (ADR 0010) or was removed, and refuses to forget anything when a Version given cannot be read whole from the Catalog.
7. **Checks.** A forgotten pack answers like a transit pack: its length and first hash for checking a Store's copy, `places` for where a Store may hold a Version, and `Vault::forgotten` for the Mover, which keeps a damaged one in the Store and puts its Versions again from the packs the Vault holds them in now.

## Effects

- The map grows by 44 bytes for every chunk moved, as for a transit pack; it is never shrunk.
- A Store that took the old pack and later takes a new Copy holds both, so the moved chunks are there twice. That is only for Versions copied to it after the rewrite, and is accepted.
- The Vault is held while it forgets, which copies at most half of each pack rewritten; saves wait meanwhile.
- A write that is never settled, as when a save cannot be recorded, keeps its chunks until the Agent starts again: space is lost for a while, never data.
- Chunks a stale read or a crash left unrecorded stay, as before; freeing them would need a Vault-wide sweep, which a Catalog briefly behind could turn into a loss.
- Whichever order this and #153 (re-recording a running Device's Vault Copies another Device marked lost) merge in, nothing is lost: a Copy lost by another Device's record never leads to forgetting, so its chunks are there to record again.

## Considered Options

- **New packs under the next numbers, old entries kept in the map** (chosen): no closed pack ever changes, the map stays append-only, nothing new goes into the Catalog or a Store.
- **Rewrite under the same name**: no map entries kept, but a Store holding the old pack would hold bytes that differ from the Vault's under one name, which every check takes as damage, and the map given out would point into the wrong places.
- **Punch holes in packs** (`fallocate`, `F_PUNCHHOLE`): no copying and the map is untouched, but a pack could then never be given out whole again, nor checked against its hash, and each platform needs its own call.
- **Delete only packs nothing is kept in**: simplest, but a small Version shares its pack with others (ADR 0005), so a release would mostly give nothing back.
- **Rewrite every pack with anything unused**: gives back the most, but rewrites a large pack to free one small Version, and grows the map each time.
- **Forget everything the Catalog does not record in this Vault** (first tried): also frees stray chunks, but a Copy another Device records lost, as a recovery taking over does, would delete Versions this Device still holds, some of them held nowhere else.
- **Keep a Version's chunks for a set time after a write instead of `settle`**: no caller changes, but a Catalog write slower than that time would lose a Version.
