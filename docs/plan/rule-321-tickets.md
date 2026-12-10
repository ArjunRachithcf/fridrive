# 3-2-1 Rule and transient fetches: tickets (draft, not yet filed)

Draft of the slice that settles #95 and #96, to file as GitHub issues. ADR 0021 is Accepted. ADR 0022 is Accepted except five choices marked Proposed (P1 to P5), which the 2026-12-10 generalisation to any Library shape raised. Tickets 11a to 11g build what is Accepted and are in scope now; the checks resting on a Proposed choice say so, and 11h and 11i wait for P1, P3 and P5 to be accepted. The format follows the existing issues: the parent has **What to build**, **Blocked by**, **Status** and a checklist, and each child starts `**Ticket 11x**, part of #<parent>.` Each child is one vertical slice of about a day, tested through module interfaces: the Vault's, the Planner's `plan`, and the Agent's socket and `fri`.

Decisions these rest on: ADR 0021 (transit packs) and ADR 0022 (copies, media, offsite; the command, the record, the defaults, `fri status`, the Planner). Kinds of media are counted by Store kind, so no disk detection is needed; the Vault is a Store of last resort, which 11g builds. The checks hold for any Library: each Planner and Agent ticket has at least one check with three or more Devices or several offsite Stores, and none is written around one person's Devices.

---

## 11: Copies where the Rule needs them: 3-2-1, and nothing kept that was only passing through

**What to build:** The Rule asks for n Copies on m kinds of media, k of them offsite (`fri rules --copies 3 --media 2 --offsite 1`), and `fri rules --copies <n> [--offsite]` keeps working. The Planner meets all three from every Device's Stores, for any number of Devices and Stores. A Device fetches a Version another Device holds only when it can give it a Copy the holders cannot, and such a fetched Version passes through transit packs: it is put where it is needed, then its space is freed on the fetching Device. A new Library starts with a Rule, and FriDrive says what it still needs. `fri status` shows which part of the Rule each File is short of, and when the Stores cannot meet the Rule at all, with what to add.

**Blocked by:** #94 (merged)

**Status:** ADR 0021 Accepted; ADR 0022 Accepted (media by Store kind; the Vault as a Store of last resort), with P1 to P5 Proposed: default Rule `--copies 2 --media 2 --offsite 1`, kind of media and offsite per Store kind, one place is one Store, ranking which Device acts, a Rule the Stores cannot meet

- [ ] A Version only Device A holds gets its offsite Copy through Device B's offsite Store, and afterwards B's Vault and disk hold none of it; the File is still a Placeholder on B
- [ ] `fri recover` from that offsite Store alone gives back the Version B passed through
- [ ] Three Devices A, B and C, A with only its Vault, B and C each with their own offsite Store, `--copies 3 --media 2 --offsite 2`: A's Versions reach both offsite Stores through transit packs and no Vault but A's holds them
- [ ] `fri rules --copies 3 --media 2 --offsite 1` is set, shown, synced to every other Device and met by the Planner where the Stores allow
- [ ] `fri rules --copies <n> [--offsite]` writes the same change, byte for byte, as before, so older Devices take it in
- [ ] `fri status` shows each short part per File, each Store's kind of media, and says when the Rule cannot be met and what to add
- [ ] A Version that needs a kind of media only another Device's Store gives is fetched there through transit packs
- [ ] A Copy the Rule needs that no Store of any current Device can take is kept in a Vault, and only then
- [ ] A new Library starts with the default Rule, and `fri init`, `fri store add` and `fri join` say what it still needs and how to change it (P1, P5: 11h)
- [ ] A second Device cannot add a place that is already a Store, so no Copy counts twice (P3: 11i)

---

## 11a: A fetched Version leaves the fetching Device once its Copy is put

**Ticket 11a**, part of #<11>. Closes #95.

The Vault writes a fetched Version into transit packs of its own (ADR 0021). They take the next numbers of the Vault's pack sequence, are kept apart from its own chunks in the index, and are refused by `read`. The map lists chunks in the order their packs closed. A fetch Job is now one Job from download to Copy: the Store's worker fetches its batch of fetch Jobs into transit packs, puts them, records `CopyAdded` and `JobEnded` together for each Version whose packs are all there, and deletes the transit pack files no open Job of this Device needs. No Vault Copy is recorded for the fetched Version.

- [ ] Vault test: a Version written into transit packs is in `map()` and `packs()`, is not read by `read`, and a later `write` of the same File stores its chunks in the Vault's own packs again
- [ ] Vault test: a map taken before a transit pack closes is a prefix of one taken after, even while an own pack with a lower number is being filled
- [ ] Vault test: dropping a transit pack's file keeps its map entries and frees its bytes on disk
- [ ] Agent test (`proton.rs`, both awake): once B records the offsite Copy of A's Version in its fake Proton Store, B's Catalog has no Vault Copy of it, B's transit folder is empty, and `fri files` on B shows it as a Placeholder
- [ ] Several small fetched Versions travel in one transit pack, not one pack each
- [ ] The room check still refuses a fetch that would leave under `KEEP_FREE_PERCENT` of the Vault's disk free
- [ ] The Planner test of #94 now expects the Copy recorded in the offsite Store, not in B's Vault

## 11b: Recovery, checks and restarts with transit packs

**Ticket 11b**, part of #<11>. Blocked by 11a.

Transit packs are made safe for the rest of the Agent (ADR 0021 points 5 and 6). The Mover's checks look at them like any pack this Vault put, using the length and hash kept in the index. A missing or damaged transit pack has its Copies recorded lost and is never deleted from the Store, and the Version is fetched again. When the Agent starts it deletes leftover transit files. Before a fetch, the worker records the Copy without fetching when this Vault's map already places every chunk of the Version in packs the Store holds.

- [ ] Agent test: `fri recover` on a new Device from B's offsite Store alone gives back the Version B passed through, with `fri get`
- [ ] A transit pack removed from the Store is found at the next check; its Copies are recorded lost, it is fetched again into a new transit pack, and the Rule is met again
- [ ] A transit pack damaged in place in the Store is never deleted by the check
- [ ] Killing B's Agent after the put but before the Copy is recorded: on restart the transit file is gone, the Copy is recorded without a second fetch or put, and the Store holds the pack once
- [ ] Killing B's Agent before the put: on restart the Version is fetched again and put, and nothing is left in the transit folder

## 11c: The Rule records copies, kinds of media and offsite counts

**Ticket 11c**, part of #<11>. Blocked by nothing.

`RuleSet { min_copies, media, offsite }` with counts (ADR 0022). A Rule today's encoding can say is written exactly as today; any other uses the new form (byte 2, then `media` and `offsite` as u32). The `rule` table gets a `media` column, and `offsite` becomes the count. `fri rules --copies <n> [--media <m>] [--offsite [<k>]]`, with the flags in any order, sets it and refuses what ADR 0022 refuses. `fri rules` shows it. `StoreKind` gains its kind of media and keeps `offsite`, by ADR 0022's table for the kinds that exist: Vault (Device disk), local disk (external disk), Proton (cloud, offsite); kinds added later take their row (P2). `Rule::missing` counts all three parts, so the existing Planner already places towards the count of Copies and offsite Copies. GLOSSARY.md and the spec already say n Copies on m kinds of media, k offsite.

- [ ] Catalog test: `RuleSet { n, media: 1, offsite: 0 or 1 }` encodes byte for byte as the old `RuleSet { n, offsite: false or true }`, and old ops decode to `media: 1`
- [ ] Catalog test: a Rule with `media: 2` or `offsite: 2` round-trips through the log and `merge`, and a decoder without the new form finds it `Unreadable`
- [ ] A Catalog made before this opens with its Rule unchanged (`media` 1)
- [ ] `fri rules --copies 3 --media 2 --offsite 2` on A is shown by `fri rules` on B and on C after they sync, C syncing through B only
- [ ] `fri rules --copies 2 --offsite` and `fri rules --copies 1` still work and show as before
- [ ] `--media 0`, `--media 4`, `--media` above `--copies`, and `--offsite` above `--copies` are refused with the reason
- [ ] Setting a Rule in the new form prints that Devices running an older FriDrive hold back this Device's changes until updated

## 11d: `fri status` shows each part of the Rule and when it cannot be met

**Ticket 11d**, part of #<11>. Blocked by 11c.

The status call returns, for each File short of the Rule, its Copies, kinds of media and offsite Copies held. `fri status` lists only the parts that are short. Each Store line names its kind of media, and other Devices' Stores are listed under their Device. When the current Devices' Stores, unplugged and asleep ones included, are too few, of too few kinds, or too few offsite for the Rule, status says so once with what to add, instead of listing Files. A File short only because the Device that must act is asleep or unreached says which, and when it was last seen. A Store added with `--same-disk` counts as external disk, and the Device that reaches it says it is on its own disk.

- [ ] With `--copies 3 --media 2 --offsite 1` and a File held only in the Vault, status shows `1 of 3 Copies; 1 of 2 kinds of media; 0 of 1 offsite`
- [ ] A File short only of media shows `3 of 3 Copies; 1 of 2 kinds of media`
- [ ] Store lines read `(local disk, external disk)`, `(Proton Drive, cloud, offsite)` and `this Device's Vault (Device disk)`
- [ ] With only Vaults and `--media 2`, status says once that the Rule cannot be met, that the Stores are of 1 kind of media, and names an external disk and an offsite Store as what to add, instead of listing Files
- [ ] Three Devices, one offsite Store, `--offsite 2`: every Device's status says the Rule cannot be met, with 1 offsite Store of 2
- [ ] A Store of a Device that is asleep still counts for what can be met; a File waiting only for that Device names it and when it was last seen
- [ ] A Store added with `--same-disk` shows `on this Device's own disk` on the Device that reaches it
- [ ] The socket protocol test covers the new status fields

## 11e: The Planner meets kinds of media and offsite counts from this Device's Stores

**Ticket 11e**, part of #<11>. Blocked by 11c.

`plan` works out, for each Version, what it is short of in Copies, offsite Copies and kinds of media. It then picks this Device's open Stores in the order of ADR 0022: offsite first while offsite is short, then a new kind while media is short, then any while Copies are short, recounting after each pick.

- [ ] Planner test: `--copies 3 --media 2 --offsite 1` with Vault, local disk and an offsite Store: a Version in the Vault gets the offsite Store, then the local disk
- [ ] Planner test: `--copies 2 --media 2` with Vault, local disk A and local disk B: one disk is picked, not two, and the kinds are Device disk and external disk
- [ ] Planner test: `--offsite 2` with two offsite Stores places in both; with one, places in it and stops
- [ ] Planner test: `--offsite 2` with three offsite Stores places in the first two in Catalog order, not the third
- [ ] Planner test: no Store is picked that adds nothing to a short part, and nothing at all once the Version meets the Rule
- [ ] Agent test: with Vault, a local-disk Store and the fake Proton Store, `fri status` reaches `(met)` for `--copies 3 --media 2 --offsite 1`
- [ ] Existing Planner tests for `--copies n [--offsite]` pass unchanged

## 11f: A Device fetches for any part of the Rule only it can give

**Ticket 11f**, part of #<11>. Blocked by 11a, 11e.

The fetch path of #94, now generalised (ADR 0022): a Version this Vault does not hold is fetched through transit packs into this Device's open Stores that would lessen a short part (Copies, kinds of media or offsite), when another current Device's Vault holds it and none of those holder Devices has a Store of its own, not holding it yet, that would lessen the same part. It gets as many fetch moves as that part is short. When several Devices could each give it, only the first ranked by their Stores' Catalog order plan the moves, passing over one not synced with for over `ALERT_AFTER` (P4). Until P4 is accepted, the P4 checks are left out and every able Device plans, which costs an extra Copy at worst.

- [ ] Planner test: with `--media 2`, a Version only A's Vault holds, A having no other Store and B an external disk, B gets one fetch move to its disk
- [ ] Planner test: the same with A having its own external disk gives B no move
- [ ] Planner test: today's offsite case gives the same moves as before
- [ ] Planner test: a removed Device's Vault and Stores count for neither side, as in #94
- [ ] Planner test: four Devices, a Version held by A and B, only D with an offsite Store: D gets one fetch move, C none
- [ ] Planner test (P4): three Devices, a Version only A holds, B and C each with an offsite Store, `--offsite 1`: B (Store added first) gets the fetch move and C none; with `--offsite 2` both do
- [ ] Planner test (P4): the same with B not synced with for over a day: C gets the move
- [ ] Agent test: A (Vault only) and B (Vault and a local-disk Store), `--copies 2 --media 2`: A's File reaches B's disk through transit packs, B's Vault holds none of it, and status on both says `(met)`
- [ ] Agent test: three Devices, A Vault only, B with the fake Proton Store, C with a local-disk Store, `--copies 3 --media 2 --offsite 1`: A's File reaches both Stores, neither B's nor C's Vault holds it, and status on all three says `(met)`

## 11g: The Vault keeps a Copy when no Store can take one

**Ticket 11g**, part of #<11>. Blocked by 11f.

When a Version still lacks Copies after every fetch move, and no Store of any current Device can take one, the Planner plans a Copy into a Vault that does not hold it, the first ranked as in 11f: a download kept and recorded as a Vault Copy, as after `fri get`. Remove download refuses to free it while the Rule needs it (ADR 0017). A last-resort Copy adds only Device disk, so it never meets `--media` or `--offsite`.

- [ ] Planner test: two Devices, an offsite Store on B only, `--copies 3 --offsite`: a Version saved on A gets its offsite Copy through B's transit packs and a Vault Copy on B
- [ ] Planner test: the same with an external disk on B puts the third Copy on the disk, not in B's Vault
- [ ] Planner test: with `--copies 2 --offsite`, B's Vault gets nothing
- [ ] Planner test: three Devices with only their Vaults, `--copies 2`: a Version saved on A gets one Vault Copy, on one other Device, not both (on B, ranked first, once P4 is accepted)
- [ ] Planner test: one Device with only its Vault, `--copies 2`: no move
- [ ] Planner test: no last-resort Vault Copy is planned for a Version short only of media or offsite
- [ ] Agent test: the two-Device case above reaches `(met)` on both Devices, and `fri files` on B shows the File downloaded

## 11h: A new Library starts with a Rule, and FriDrive says what it needs

**Ticket 11h**, part of #<11>. Blocked by 11c, 11d, and by Arjun accepting P1 and P5 of ADR 0022.

`fri init` records the default Rule `--copies 2 --media 2 --offsite 1` (P1) and, after the Recovery phrase, says what it is, that it is not met yet, and the command for the Store it needs. `fri store add` (each kind) names the new Store's kind of media and whether it is offsite, then what the Library still needs or that its Stores can now meet the Rule. `fri join` ends with the Library's Rule and the same line. A Rule the current Devices' Stores cannot meet is still set; `fri rules` says so with what to add, and it is one Alert while it lasts (P5). A Library made before this keeps its Rule, or none.

- [ ] `fri init` then `fri rules` shows `Every Version keeps at least 2 Copies, on 2 kinds of media, 1 of them offsite`
- [ ] `fri init` prints the Rule, that it is not met, and `fri store add --proton`
- [ ] One Device: `fri store add <path>` says the Rule still needs an offsite Store; a following offsite Store add says the Stores can now meet it
- [ ] Three Devices: an offsite Store added on C makes `fri status` on A and B say the Stores can meet the Rule once they sync
- [ ] `fri rules --copies 3 --media 2 --offsite 2` with one offsite Store is set, and says it cannot be met and what to add
- [ ] A Rule that cannot be met is one Alert, not one per File, and it ends once a Store is added that meets it
- [ ] A Catalog with no Rule opened by this version still has none, and `fri status` suggests the default

## 11i: One place is one Store

**Ticket 11i**, part of #<11>. Blocked by Arjun accepting P3 of ADR 0022.

A Device adding a folder or a Proton folder that holds this Library's marker for a Store another Device recorded is refused: `<place> is already a Store of this Library, reached by <Device>; its Copies count once`. The Device that recorded it may add it again (a drive mounted elsewhere), as today.

- [ ] Two Devices sharing one folder (a NAS share, in tests a shared temporary folder): the second `fri store add` of it is refused naming the Device that reaches it, and the Library has one Store
- [ ] The same for a Proton folder through the fake Proton CLI
- [ ] Three Devices: a Copy put there counts once toward the Rule on every Device
