# A Version fetched only to put a Copy elsewhere passes through transit packs and leaves this Device

Status: Accepted, 2026-12-10 (Arjun decided the outcome on #95; the mechanism below follows from it). The Vault as a Store of last resort, which keeps a Copy the Rule needs and no other Store can give, is decided in ADR 0022.

## Context

Since #94 a Device whose Store can give a Version a Copy that the Devices holding it cannot (today: the offsite Copy) downloads the Version from one of them, writes it into its own Vault, records that Vault Copy, and puts the offsite Copy from there. The Vault Copy stays for good, so the fetching Device can end up holding most of another Device's Library. Arjun decided (#95) that a Version fetched only to put a Copy elsewhere is held just long enough to put it, then its space is freed.

The Vault cannot free a Version today, and #95 lists why:

- The Vault's pack map only grows at its end (`Vault::map`). Catalog Copies carry it to every Store in changes (ADR 0012), and recovery and `get` read a Store's packs through it. Dropping chunks would have to keep the map right for every pack a Store still holds.
- A fetched Version shares the pack being filled with this Device's own Versions (ADR 0005), so freeing it means rewriting packs.
- `get`, `files` (Placeholders) and the Planner take a recorded Vault Copy to mean the chunks are in the local packs.

## Decision

A Version fetched to put a Copy elsewhere is written into **transit packs**: packs the Vault makes for fetched Versions alone, put in the Store that needs them, and deleted from this Device once no Job of this Device needs them. The Vault never holds it for reading and the Catalog never records a Vault Copy of it.

1. **Writing.** The Store's worker downloads the Version as `fetch_into_vault` does now (a Link to a Device holding it first, then a Store), checks it makes the recorded Version, and has the Vault write it with the File's key into transit packs. Every chunk of the Version goes in, whether or not the Vault holds it already, so a transit pack depends on nothing else this Device holds. A worker fetches the batch of Jobs it took on (up to `JOBS_AT_ONCE`) into the same transit packs, filled up to 16 MB and closed when the batch is written, so small fetched Versions still travel in few large packs (ADR 0005). The room check of #94 stays: a fetch leaves at least `KEEP_FREE_PERCENT` of the Vault's disk free, now counting the download and the transit pack.
2. **Names and the map.** Transit packs take the next numbers of the Vault's own pack sequence under the Vault's id, so no name is ever used twice and one map covers them. Their chunks go into the map like any closed pack's, so the Catalog Copies this Device puts carry them to every Store it reaches, and a Device recovering from the Store that received them reads them as any other pack (ADR 0009, 0012). The map lists chunks in the order their packs closed instead of by pack number; today the two orders are the same, because the pack being filled is always the newest, so every map already given out stays a prefix of the next (`PackMap::after`). A transit pack closes at once, possibly while an own pack with a lower number is still being filled. Transit chunks are kept apart from the Vault's own in its index: a later write of the same File never takes a transit chunk as already stored, and `read` refuses them.
3. **Putting.** The worker puts the transit packs into the Job's Store, lists it, and records `CopyAdded { version, store }` and `JobEnded` in one Catalog write for each Version whose packs are all there, as for any Copy. Nothing new goes into the Catalog: an older Device sees only a Copy in a Store.
4. **Freeing.** A transit pack's file is deleted once no Job of this Device that needs it is open: all its Versions are recorded in their Stores, or their Jobs ended for another reason. Its map entries stay, as the Store holds the pack. The map so grows by 44 bytes for every chunk (about 1 MiB) passed through, which is accepted.
5. **A restart.** When the Agent starts, it deletes every transit pack file left over. A Job still claimed fetches again. Before fetching, the worker checks whether the Store already holds packs this Vault's map places every chunk of the Version in, as it does for a Version another Vault put there (see `mover`). If it does, as for a pack put just before the Agent stopped, the Copy is recorded without fetching or putting again. A pack put but never needed by a recorded Copy stays in the Store unused.
6. **Checking.** The Mover's checks treat transit packs like any pack this Vault put (`packs`, `pack_len` and `given_hash` answer for them from the index, so lengths and the hash taken when first given out still check). A transit pack found missing or damaged has its Copies recorded lost, but it is never deleted from the Store, because this Device holds no whole copy of it to put back (the existing rule: a Store's pack is deleted only if the Vault's own is whole). The Planner then has the Version fetched again into a new transit pack.

## Effects

- **Recovery** from the Store that received a fetched Version works as for any Copy there, once the fetching Device's next Catalog Copy, which holds the transit packs' map entries, has gone to that Store. The window is the same as for any Copy today.
- **`get` and Placeholders.** The fetching Device never records a Vault Copy, so the File stays a Placeholder there, as before the fetch, and `fri files` shows it so. `fri get` of it, during transit or after, downloads it into the Vault the usual way, into the Vault's own packs. The transit chunks are not used for this, so a `get` never depends on a pack about to be deleted.
- **The Planner** no longer sees a fetch become a Vault Copy. A fetch move is one Job from the download to the Copy in its Store, and the Planner leaves it alone while it is open.
- **Versions fetched before this** keep their Vault Copies. They count toward the Rule like any other, and the Vault's way to forget a Version (ADR 0017, ticket 10f on the drive-plan branch) can free them later. This ADR does not clean them up.
- **What a Store learns.** A transit pack is put when the Job is done, not on the pack schedule. That shows roughly when the other Device was reached, not when a File was saved. Its size is what any pack's size shows.

## Considered Options

- **Transit packs, freed after the put** (chosen): no pack is ever rewritten, the map stays append-only, and nothing new goes into the Catalog. Costs: map entries for chunks this Device no longer holds, and chunks already in this Vault are sent again inside the transit pack.
- **Write into the Vault as now, then forget the Version** (the Vault forgetting of ADR 0017): needed anyway for Remove download. But the fetched Version shares the pack being filled with this Device's own Versions, so its space only comes back when that pack is rewritten. A rewritten pack moves chunks, so the map must keep old entries for the Stores holding old packs, and this would happen for every fetch, not only on a user's Remove download.
- **Put the holder Device's own packs over the Link as they are**: nothing is encrypted again. But it needs a new Link call that gives packs, and the holder's map in this Device's Catalog Copies (it is in the holder's only, which go to the holder's Stores). Whole packs also carry other Versions, already placed or not.
- **Stream straight from the Link into a pack in memory, with no file**: saves a disk write, but a put that fails has nothing to retry from, and Proton's CLI uploads from files.
- **A second Vault id for transit packs, with its own map**: keeps the main map free of transit entries, but every Catalog Copy would carry two maps, which changes their format for recovery and for older Devices.
