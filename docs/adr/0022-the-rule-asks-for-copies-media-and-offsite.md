# The Rule asks for n Copies on m kinds of media, k of them offsite

Status: Accepted, 2026-12-10. Arjun decided on #96 that the Rule is a configurable 3-2-1 (n Copies, m kinds of media, k offsite), and on 2026-12-10 that kinds of media are counted by Store kind and that a Device's Vault is a Store of last resort. On 2026-12-10 he also asked that the design and its defaults hold for any FriDrive user, not one setup. The choices that generalisation needed, P1 the default Rule, P2 kind of media and offsite for each Store kind, P3 one Store for one place, P4 which Device acts when several could, and P5 a Rule the Stores cannot meet, were first Proposed with a recommendation each; Arjun accepted all five recommendations on 2026-12-10. The options weighed for each are kept under Considered Options. On 2026-12-12 Arjun decided on #139 that a Copy kept in a Vault as a last resort is released once the Rule is met without it, as a normal Remove download (ADR 0017). On 2026-12-17 Arjun decided on #193 that a local-disk Store on its Device's own disk is a Device disk, not an external disk, recorded by the Device that reaches it (below, A Store on the Device's own disk); this reverses the earlier choice to count it as an external disk.

## Context

The Rule is `RuleSet { min_copies, offsite: bool }`: at least n Copies, one of them offsite if asked (`fri rules --copies <n> [--offsite]`). A new Library has no Rule, and with none the Planner places nothing beyond each Device's Vault. The 3-2-1 practice asks for three things at once: n Copies, on m kinds of media, k of them offsite, so that one kind of failure (all disks of one sort, one building) cannot take every Copy. Only Copies in Stores count (ADR 0001).

FriDrive is for anyone, so the Rule has to work for every Library shape: one Device or many; Devices with only their Vault and Devices with several Stores; no offsite Store or several; a Store more than one Device could reach; Devices that sleep or go away for weeks; and a Rule the Stores cannot meet.

## Decision

### What counts

- **Copies (n)**: every Store holding a Copy, as today; since #197, a Copy in a Store that is not a Vault counts only once that Store holds the Catalog Copy that reads it (ADR 0012). A Device's Vault counts. It is a Store on that Device's disk, and the Planner, `fri status` and Remove download (ADR 0017) already count it. A Version passing through transit packs (ADR 0021) is never in the Vault and never counts there.
- **Offsite (k)**: Copies in offsite Stores, each Store once. `--offsite 2` needs two offsite Stores, such as a Proton Drive folder and an S3 bucket at another provider. Two folders in one cloud account count as two Stores, yet they fail together; FriDrive cannot tell from outside, so `fri rules` explains offsite as "in a different place or provider" and `fri status` lists each offsite Store, so the user can see it.
- **Kinds of media (m)**: each Store has one kind of media. A Version's media are the distinct kinds among the Stores holding it. Two Devices' Vaults are one kind, and a Vault plus a cloud Store are two.

**Accepted (P2): kind of media and offsite for each Store kind.** Each Store kind in the spec gets a kind of media and an offsite flag. Where the kind alone settles them, it is fixed; where it does not (S3 and a NAS can be at home or at a provider), the user says so when adding the Store and the `StoreAdded` record of that new kind carries it. No existing record changes, since the kinds that need it do not exist yet.

| Store kind | Kind of media | Offsite |
|---|---|---|
| A Device's Vault | Device disk | no |
| Local-disk Store (`fri store add <path>`): an external drive, or a NAS share mounted as a folder | external disk; Device disk when on the Device's own disk (#193) | no |
| Proton Drive (`fri store add --proton`) | cloud | yes |
| Google Drive (later) | cloud | yes |
| iCloud Drive folder (later, Mac) | cloud | yes |
| S3-compatible (later) | cloud at a provider, external disk on the user's own NAS: asked at `fri store add` | asked at `fri store add`, yes for a provider |

The iCloud folder sits on the Mac's own disk, but iCloud keeps its contents in the cloud, so it is its own Store kind (`fri store add --icloud`), not a local-disk Store. A local-disk Store on the Vault's own disk is refused today. Marking a recorded Store offsite later, for example the Vault of a Device that lives in another home, needs a new record older Devices cannot read; it is left out of this slice.

Kinds of media are counted by Store kind, not by physical disk (a filesystem's id, each Device's disk its own medium). That alternative would need disk detection on every platform and a new Catalog record older Devices cannot read, and the sorts of failure 3-2-1 guards against are kinds of media, not single units. The case it would catch, a local-disk Store on the Vault's own disk, `fri store add <path>` already refuses unless asked with `--same-disk`. Such a Store is a Device disk (amended on #193, next).

**A Store on the Device's own disk (#193, 2026-12-17).** This first said that a Store added with `--same-disk` still counts as an external disk, though it fails with the Device. That let a Version in the Vault and in such a Store count as two kinds of media: a Rule asking for two was reported met while both Copies sat on one disk, a false sense of safety. Arjun reversed it on 2026-12-17: a local-disk Store on its Device's own disk is a Device disk, as the Vault is, and adds no kind of media.

- **Recorded, so every Device counts it alike.** Only the Device that reaches a Store can tell which disk it is on, and the Planner's ranking (P4) needs every Device to count each Store's media the same. So that Device records it in the Catalog, as a new kind of op, `StoreMedia { store, media }` (op kind 24): Device disk or external disk, for a local-disk Store. Only the Device that reaches the Store records it; one signed by another Device changes nothing. The general form leaves room for the S3 and NAS Stores of P2, whose media the user states.
- **When.** The Device records it whenever what it finds differs from what the Catalog counts: when a Store is added with `--same-disk`, when a drive is found at another path (`StoreMoved`), including off the Device's own disk, which records it as an external disk again, and at each look the Agent takes at its Stores (at start, then every 30 seconds). It finds a Store's disk only while the Store is there, with its marker, and compares it with the disk of the Vault's folder, symbolic links resolved; when it cannot tell which disk a folder is on, it records nothing: a drive unplugged, whose empty mountpoint is on the Device's own disk, is not taken for one. Nothing is written while nothing changed.
- **Libraries from before.** No step is needed: the first look after the update finds a Store on the Device's own disk and records it. A Rule that counted it as a second kind and is short of one then shows as it should: `fri rules`, `fri status` and the Rule's Alert say the Library's Stores are of 1 kind of media, and that an external disk (`fri store add <folder>`) or an offsite Store (`fri store add --proton`) adds the kind it lacks, or that the Rule can be lowered. Rules whose second kind comes from an offsite Store, such as the default, are not changed by it.
- **Older Devices.** A FriDrive from before it holds back the op, with every later op of the Device that recorded it, as for every new kind of op, until it is updated. It keeps counting the Store as an external disk meanwhile, as it did before. `fri store add` says so when it adds a Store on the Device's own disk, as `fri rules` does for a Rule of the new form. When the Agent records it on its own, at its first look after an update, the older Device's `status` says that Device's changes are held back (`SyncStatus::held_back`), and `fri status` there says to update FriDrive (#196).
- **Known limits.** A Store's disk is told by the filesystem it is on, so two partitions or APFS volumes of one physical disk look like two disks: a Store on a second partition of the Device's own disk is still taken for an external disk, and `fri store add` does not refuse it either. Telling them apart needs each platform's disk APIs, or the user saying so at `fri store add`, which `StoreMedia` can carry. A Store on the system disk (`/`), when the Vault is on another disk, is refused without `--same-disk` but is counted as an external disk, since only the Vault's disk is compared. Both are left for later.

### Stores and Devices

**Accepted (P3): one place is one Store.** A Store is reached by the one Device that added it (`StoreKind`'s `device`), as today. A second Device that asks to add the same place (a folder or Proton folder holding this Library's marker for a Store already recorded) is refused with `<place> is already a Store of this Library, reached by <Device>; its Copies count once`. Without this, two records of one place count every Copy there twice, toward n and k. A Store several Devices could reach is still reached through one; the others' Versions get there by the fetch path below. Letting several Devices reach one Store needs a new record and is left for later.

Each Device plans only for the Stores it reaches. A Device with no Store besides its Vault places nothing itself; its Versions get their other Copies from Devices that fetch them (below), and it never fetches.

### The command

```
fri rules --copies <n> [--media <m>] [--offsite [<k>]]
```

The flags come in any order. `--media` defaults to 1. `--offsite` alone means 1, so `fri rules --copies <n>` and `fri rules --copies <n> --offsite` mean what they mean today. `--offsite 0` is the same as leaving it out. These are refused, saying why:

- `--copies` below 1;
- `--media` below 1, above n, or above 3, the kinds FriDrive knows;
- `--offsite` above n.

`fri rules` shows the Rule as `Every Version keeps at least 3 Copies, on 2 kinds of media, 1 of them offsite`, leaving out any part at its smallest, then whether the Library's Stores can meet it (P5). The Rule is still one for the whole Library until Categories arrive.

### The Catalog record

`RuleSet` becomes `RuleSet { min_copies, media, offsite }`, with `media` and `offsite` counts. The newest Rule still replaces the older one, whole. The `rule` table gets a `media` column (default 1), and its `offsite` column, 0 or 1 today, becomes the count unchanged.

A Rule that today's encoding can say (`media` 1 and `offsite` 0 or 1) is written exactly as today, byte for byte, so older Devices read it and nothing changes for them. Any other Rule is written with a new form after `min_copies`: a byte 2, then `media` and `offsite` as u32s. An older Device cannot read that op (`Unreadable`), so it holds back that op and every later op of the Device that made it, until it is updated. `fri status` there says that Device's changes are held back, as this version of FriDrive cannot read them, and to update FriDrive there; the Agent gives it as data, `SyncStatus::held_back` (#196, ADR 0026 point 6). That is how every new kind of change has reached older Devices so far (ADR 0014), and it fails safe. An older Device keeps planning by the last Rule it could read, and since no Rule ever removes a Copy, nothing is lost meanwhile. When it sets such a Rule, `fri rules` says that Devices running an older FriDrive will hold back this Device's changes until they are updated.

### Defaults for a new Library

**Accepted (P1): the default Rule.** `fri init` records the Rule `--copies 2 --media 2 --offsite 1`: every Version on two kinds of media, one of them offsite. It is the spec's default for unclassified Files (2 Copies, offsite), and the smallest Rule that survives both a lost disk and a lost building. Every Library shape can meet it by adding one Store: the Vault holds each Version on its own Device, and one offsite Store gives the second Copy, the second kind and the offsite one. Full 3-2-1 (`--copies 3 --media 2 --offsite 1`) needs a third place, which a Library of one Device and one cloud Store does not have, so as a default it would show every File as short from the first day; it is what Categories such as tax and photos will ask for (spec, default copy rules). A Library made before this keeps whatever Rule it has, and one with no Rule keeps none, so an update never starts uploads on its own; `fri status` there suggests the default. The default asks for 2 kinds of media, so it is written in the new form (below, The Catalog record), as the founding Device's second change: a Device running a FriDrive from before this Rule form that joins such a Library holds back every later change of the founding Device until it is updated. That is the same fail-safe as for any such Rule; `fri status` there says the founding Device's changes are held back and to update FriDrive there (#196).

`fri init`, after the Recovery phrase, says what the Rule is, that it is not met yet, and how to meet or change it:

```
Rule: every Version keeps at least 2 Copies, on 2 kinds of media, 1 of them offsite.
Now each Version is only in this Device's Vault. To meet the Rule, add an offsite Store:
  fri store add --proton        a folder in your Proton Drive
See or change the Rule with `fri rules`.
```

`fri store add` (each kind), after adding, names the Store's kind of media and whether it is offsite, then what the Library still needs, counted as in P5:

```
Keeping Copies in /media/backup (external disk, not offsite).
The Rule still needs an offsite Store: fri store add --proton
```

or `The Library's Stores can now meet the Rule.` `fri join` ends with the Library's Rule and the same line, since a joining Device often brings Stores. The user sees the Rule with `fri rules` and `fri status`, and changes it with `fri rules --copies <n> [--media <m>] [--offsite [<k>]]`; the Flutter app will show and change the same thing through the same socket call.

### A Rule the Stores cannot meet

**Accepted (P5).** A Rule is never refused for the Stores the Library has now, because the user may be about to add them. It is counted against the Stores of every current Device, unplugged and asleep ones included (a Store that is only away will come back), until a Store is retired (amended by ADR 0024: by `fri store remove`, or on its own after 90 days unseen), and each part is checked: too few Stores for n, too few kinds for m, too few offsite Stores for k. When a part cannot be met:

- `fri rules`, on setting or showing it, says so, with what to add;
- `fri status` says so once, instead of listing every File as short;
- it is one Alert while it lasts, instead of an Alert for every File below its Copies (spec, notifications).

What to add names only what would lessen the short part, with the commands this FriDrive has:

```
Rule:     Every Version keeps at least 3 Copies, on 2 kinds of media, 2 of them offsite (cannot be met)
  The Library's Stores are of 1 kind of media (Device disk); the Rule asks for 2.
  It has 1 offsite Store; the Rule asks for 2.
  Add an offsite Store in another place or provider: fri store add --proton
  Or lower the Rule: fri rules --copies 3 --media 2 --offsite 1
```

Copies short are met by any Store or by another Device (`fri invite`), since a Vault takes a Copy as a last resort (below).

### What `fri status` shows

The Rule line says whether it is met, and for each File short of it, which parts are short:

```
Rule:     Every Version keeps at least 3 Copies, on 2 kinds of media, 1 of them offsite (short for 2 Files)
  ~/Documents/a.pdf: 2 of 3 Copies; 1 of 2 kinds of media; 0 of 1 offsite
  ~/Documents/b.pdf: 3 of 3 Copies; 1 of 2 kinds of media
```

Only the parts that are short are listed after the Copies. Each Store line names its kind of media, and offsite when it is, as in `/media/backup (local disk, external disk)` or `/FriDrive (Proton Drive, cloud, offsite)`, and lists other Devices' Stores under their Device. A File short only because the Device that must act is asleep or unreached says which, as in `waits for laptop-2, last seen 3 days ago`, so a sleeping Device is not mistaken for a broken Rule.

### How the Planner meets all three

For each Version, the Planner works out what it is short of: `copies = n − held`, `offsite = k − offsite held`, `media = m − kinds held`. It is met when all three are 0. `Rule::missing` returns the most Copies it still needs: at least `copies` and `offsite`, and at least `media`, since each new kind needs a Copy. A move is picked from this Device's open Stores (reached now, not holding the Version, not refused for it), in the order the Stores were added. Each pick takes the first Store that does the most of what is still short:

1. an offsite Store while `offsite` is short (it also adds its kind of media if that is new);
2. else a Store of a kind not held yet while `media` is short;
3. else any Store while `copies` is short.

After each pick it recounts and stops once all three are 0 or nothing open helps. With three kinds and a handful of Stores this picks no Store more than needed. Jobs make two Devices placing at once cost time at most (ADR 0006).

**Versions this Vault does not hold (the fetch path of #94).** A Device fetches a Version through transit packs (ADR 0021) when all of these hold:

- it lacks some part (copies, media or offsite);
- this Device has an open Store that would lessen that part;
- another current Device's Vault holds the Version;
- no current Device whose Vault holds it has a Store of its own, not holding it yet, that would lessen the same part.

Those Stores get fetch moves, as many as the part is short. A Device holding the Version that has such a Store is left to place it itself, even while that Store or that Device is away for a while; `fri status` says what the Version waits for. The fetch reads the Version over the Link from a holder that is reached; while every holder sleeps, it waits.

**Accepted (P4): which Device acts when several could.** With three or more Devices, several may each have a Store that would lessen the same part, for instance two Devices each with an offsite Store and a Version only a third holds. Each would fetch, and the Version would get more Copies than the Rule asks for, each costing a download. The Devices that could act are ranked by their Stores in Catalog order (the order the Stores were added, the same on every Device once synced), and only the first ones, as many as the part is short, plan the move. A Device ranked ahead that this Device has not heard of by any path (a direct sync, its newest change, or its approval) for over `ALERT_AFTER` (a day) is passed over, so a Device that sleeps for weeks does not hold the others up. If both end up placing, the Rule gets an extra Copy, which costs space but never loses data. The same ranking picks the Vault of last resort. A Store ranked ahead whose Copy Job for a Version has been open over `ALERT_AFTER`, with no Job ahead of it in that Store ended with its Copy for as long (claims, Copies with no Job such as a Version saved into its own Vault, and Copies lost are no progress), is stuck for that Version, as a disk unplugged for good or full, or a Proton account with no room, while its Device stays online: the next Store takes the Copy on every Device (#131). Its Device keeps the Job, which ends once the Rule is met. A Store working through a backlog ends its Jobs in turn and none behind is stuck; a Version whose holders are all passed over is not handed on. Accepted: a Job held up for over a day by a holder asleep for less than a day, or a single Version taking over a day to put, is handed on too, and the Version may end with an extra Copy that nothing trims.

**The Vault as a Store of last resort**: when a Version still lacks Copies after every fetch move above, and no Store of any current Device can take one, the Planner plans a Copy into a Vault that does not hold it, the first by P4. This is a download kept and counted, as after `fri get`. So a Device's Vault may hold a Copy of another Device's Files, but only as a last resort, when no other Store can give that Copy. Example: three Devices, none with a Store besides its Vault, and `--copies 2`: each Version gets its second Copy in one other Device's Vault. A Copy the Rule needs is not "fetched only to put a Copy elsewhere" (#95), so this keeps to ADR 0021. Remove download stays refused for it while the Rule needs it (ADR 0017). A Vault Copy adds only Device disk, never a new kind or offsite, so a last resort never meets `--media` or `--offsite`; those are reported as cannot be met (P5).

**Accepted (#139): a kept Copy is released once the Rule is met without it.** A last resort stops being one when a Store that can take the Copy is added later, such as Proton Drive in a Library of Vault-only Devices; kept for good, every Vault would only grow. So:

- **Which Copies are kept.** A Copy in a Vault recorded by the Device holding an open Copy Job into that Vault: the one the Job keeping it records as it ends. Only the last resort wants such a Job, and Jobs and Copies are Catalog records (ADR 0006) whose op ends the Job after recording the Copy, so every Device marks the same Copies without a new record (`KeptInVaults`). A Copy `fri get` downloaded, or a Version the Device's own folder recorded, is never kept, even after a Job into that Vault ended unneeded, nor is one got again with `fri get` after it was released; `fri get` while such a Job is open ends the Job first, so the Copy is the person's; and when the Copy in its Vault is kept anyway, held already or recorded by the Job's worker while `fri get` downloaded, `fri get` records that the person got it (`CopyGot`, #156), after which it is kept no more; a release planned before that, but recorded after, is dropped, since a release is recorded only while the Copy is still kept. `CopyGot` is a new kind of op: a Device running a FriDrive from before it holds it back as unreadable, with every later op of that Device, until it is updated, so its Copies of this Device's later Versions wait meanwhile, and it counts the Copy as kept, which loses nothing. `fri get` says so when it records one, as `fri rules` does for a Rule of the new form. It is recorded only for a Copy still kept, so an ordinary `fri get` holds back no Device. Nor is a kept Copy of a File at home on that Device, one a folder it watches ever held (ADR 0011): ADR 0017 never frees a File whose original is on that disk. "Ever held" errs on the side of keeping: a File moved out of the watched folders, trashed, or under a folder no longer watched still counts as at home, which costs that Vault space but never loses data, and a File between two paths, as while it is moved or looked at again, is never released by mistake. Only that Device knows which Files are at home there, so another Device may still count such a Copy as kept and place one more Copy for it; that costs space but never loses data.
- **Planned as if not there.** The Planner counts a Version's Copies without its kept ones. A Store that can take a Copy then takes the one a Vault stood for, in the usual order, from a Vault holding the Version (the fetch path when it is the kept one alone). Kept Copies still stand for the Copies no Store can take, so no other Vault keeps one meanwhile.
- **Released only once the replacing Copy is recorded.** A Device releases its Vault's kept Copy when the Rule is met by the Copies recorded without it: that Copy would lessen no short part (`Rule::helps`). It records the Copy gone from its Vault (`CopyLost`) and the File is a Placeholder there again: Remove download as ADR 0017 has it, done by the Agent instead of the user, and only when it is surplus. The Planner and the Mover ask `Rule::helps` of the same counted Copies, so a Copy released is never wanted back, and a Copy still needed is never released: keeping and releasing cannot undo each other.
- **Several Vaults at once.** Two Devices may each release before hearing of the other. Each counts the kept Copies in Vaults added after its own as gone too, so the Vault added last lets go first, and whatever they release together, the Rule stays met.
- **Only Copies a current Device reaches.** A release never counts on a Copy in a Store of a removed Device: no Device may reach it (a Proton Store until `fri recover` takes it over, ADR 0023, a disk for good). Such a kept Copy stays until a reached Store takes its place. Whether a Copy may go is asked again in the very write that records it gone, so a Device or a Store removed since the plan was made keeps the Copy it now needs (#390). Nor does it count on one in a Store of a Device a recovery took as lost, until that one approves or is removed, but those the takeover brings here (ADR 0023, #406). Another Device's removal not heard of yet is not known there; the next point answers it.
- **Held whole until the others have heard (#406).** A release is right by what its Device knew, and so is another Device's removal of a Device, or retirement of a Store, by what that one knew. If neither heard of the other, the release may count on the Copies the other step takes away, and that step on the Copy released, in either order. So:
  - **A release gives up the record at once, the bytes later.** The Vault holds a Version let go whole until each other Device in the Library was heard to hold the release, at a sync round this one asked of it, and this one holds every change that Device held then. What any of them did before it knew of the release is then known here, and what it does after it does knowing the Copy is gone. The Vault's own Device says when it let go: that another Device, as one recovered, took the Copy as lost before (ADR 0023) changes nothing of it.
  - **Meanwhile the Copy is recorded again if the Rule needs it after all**, by the very test that releases one (`needed_again` beside `released`), once what the Vault holds was read and checked, as for a Copy another Device counted lost (ADR 0023, decision 4). It is recorded as a Job that keeps one records it, so it is a last resort still and is released once it is not needed. Without a Rule, as when only the Device removed had set one and the remover had not heard of it, a Version with no other Copy is. Whether it is needed is asked once more, after the others were heard, before the Vault forgets it.
  - **No longer than 30 days for a Device not heard of,** counted from the release, and then until this Agent has run for ten minutes on end, the Device awake, so a Device that was off or asleep since hears of the others first. So one that never comes back keeps nothing for ever.
  - **Who may not know of a release does not count on the Copy.** A Device that has heard nothing of another for 15 days, neither by a sync that ended level nor by a change, counts on no Copy that one's Vault keeps as a last resort; a release since is held for 15 days more at least. Nor does a Device that joined, or was recovered, count on any other Vault's until its first sync has ended level: until then it holds the Library as it was some time ago, and no Vault waited for it to hear of a release from before it was approved. Nor does one count on those of a Device whose changes it holds back, as dated too far ahead or written by a newer FriDrive, until it takes them in: a sync with that one ends level all the same, and tells nothing of them. When such a Device tells what a removal or a retirement costs, the person is told those Versions are lost or out of reach, a Store that would leave none is refused without `--lost`, and none is retired on its own for it. Nor does it release a Copy of its own for that one, and one it let go of and still holds, it records again. A Device catching up after a long sleep needs no more than that: another's changes come in order, so one that lacks a release from more than 30 days ago knows nothing of that Device since, and for one more recent the Vault still waits.
  - **No new kind of change, no question, nothing waits.** Older Devices read it all. With every Device running, the space comes back a sync later than before, and in a Library of one Device at once, as before.
  - **Space.** What is held was in the Vault already, so a release adds nothing; it only frees nothing yet. At most it is every last-resort Copy this Vault let go of in 30 days, no fixed share of the disk. A Copy is taken in as a last resort only while a tenth of the Vault's disk stays free after it, and what is held counts as used there. The person's own files are not limited so: on a disk they fill, what is held is not given up early, as data safety comes before freed space. `fri status` does not say how much is held.
  - **What is held gives way to a Copy the Rule lacks.** A Version that passes through the Vault into a Store (ADR 0021) needs twice its size free there, over that tenth. Where that is lacking, and the Rule lacks the Copy, not only one to take a kept Copy's place, the Vault forgets what it holds of Versions let go, the longest held first and no more than their sizes say is needed; nothing, if all of it would not do. The Vault gives space back a pack at a time (ADR 0025), so where that frees too little yet, more goes at the next try; one the Vault cannot forget, as it cannot read a pack it is in, counts as no room. Room that comes back by itself is waited for first: while another Version is being downloaded here, or is on its way from here into a Store, nothing gives way, so a backlog that fits one after the other costs nothing held. Each put and each download ends, but others may begin meanwhile, so after a day with too little room, counted while the Agent runs, that no longer matters. What waits here for a Store that cannot be reached is not on its way. Whether each is needed is asked once more first, and one that is stays. A Copy the Rule lacks now is worth more than one held in case it is needed. A Copy kept as a last resort in the Vault itself gets no such room: it waits, as before.
  - **Not covered.** A Version that gave way so may be out of reach after a removal its Device had not heard of. A removal, or a release, by a Device that heard of the keeping one within 15 days, and does not get to sync with it until 30 days after the release and those ten minutes: the Version is then out of reach, and `fri status` says so and counts it on every Device once they hear of each other. Devices that reach each other only by letters (ADR 0014) or through a third are never heard at a round of their own, so their releases are held the whole 30 days, and what they do is known only as it arrives. The 30 days go by the wall clock, so one set far ahead ends them early; a Device never awake for ten minutes on end keeps what it holds until it is, or has heard all others. A Version let go whose bytes were damaged meanwhile is not recorded again, and keeps its space while it is needed. A Device whose home was put back from a backup less than 15 days old may count on a Copy let go since. Two removals or retirements that do not know of each other stay as ADR 0024 accepts. And a step on a Device that has not heard of a Version at all cannot tell of it.
  - **Checked** over random orders of saves, releases, removals, retirements, new Rules, syncs, whole and half done, joins, a recovery, restarts, days gone by and a disk short of room, between four to six Devices with real Catalogs (`let_go.rs`): none costs a Version its last Copy but as said here, and nothing stays held once all have heard of each other, or, where a removal left some apart, for more than the month; with the bytes given up at once, as before, about one order in twenty does.
- **Older Devices.** A Device running a FriDrive from before this counts a kept Copy like any other, so it places no Copy in its stead and that Vault keeps it. Nothing is lost; the Copy is released once a Device from now on, or that one updated, places the Copy.
- **Space.** The Vault then forgets the Version's chunks (ADR 0025, #155), keeping those a worker is still putting into a Store or another Device is still downloading until they are done. ADR 0017 is accepted on the `drive-plan` branch and is not in `docs/adr/` on main yet.

### How it holds for each shape

- **One Device.** There are no other Vaults, so the fetch path and the Vault of last resort never apply. The Rule is met by the Device's own Stores or reported with what to add. With the default Rule, one offsite Store meets it.
- **Three or more Devices.** Each plans for its own Stores; the fetch path lets any Device's Store take any Device's Versions; P4 keeps one Device acting per short part.
- **No offsite Store.** `--offsite 0` is met as before. With `--offsite` asked and no offsite Store, it cannot be met (P5).
- **Several offsite Stores.** `--offsite k` counts each once; the Planner fills them in Catalog order, the fetch path reaching offsite Stores of other Devices.
- **A Device with no Store besides its Vault.** It places nothing; others fetch its Versions, and its Vault may take a last-resort Copy, released once a Store added later takes a Copy in its stead.
- **A Store several Devices could reach.** It is one Store, reached by the Device that added it (P3).
- **Sleeping or intermittent Devices.** A Store that is unreached still counts for what can be met. A Version waits for a holder to wake before it is fetched, and for a holder with a suitable Store to place it itself; P4 passes over a Device not seen for a day; `fri status` says what each short File waits for.
- **A Rule that can never be met.** Set anyway, said once in `fri rules` and `fri status`, one Alert, and what to add (P5).

## Considered Options

- **Media by Store kind** (chosen): simple, the same on every Device, and the Catalog already holds everything needed.
- **Media by physical disk**: more exact, but needs disk detection per platform and a new Catalog record that older Devices cannot read. Each Device's own disk would count as a medium, which is not what 3-2-1 means by kinds.
- **A Store on the Device's own disk counts as a Device disk, recorded by its Device** (#193, chosen): every Device counts it alike, and Libraries from before are counted again with no step. **Keep counting it as an external disk** (the first choice): no new op, but a Rule asking for two kinds can be reported met with both Copies on one disk. **Count it so on the Device that reaches it alone**: no new op, but Devices then disagree about the Store, others still report the Rule met, and the ranking of who acts (P4) can stall, each Device waiting for another. **Say it in a new `StoreKind` in `StoreAdded`**: older Devices cannot read that either, and it changes nothing for Stores already added.
- **Media and offsite fixed per Store kind, stated by the user for S3 or a NAS** (P2, chosen): the same on every Device and no detection. **Always ask the user**: more exact for odd setups, but a question at every `fri store add` whose answer the kind already gives.
- **The Vault as a Store of last resort** (chosen): a Copy the Rule needs and no other Store can give is kept in a Vault, so a Library with few Stores can still meet `--copies`.
- **Hold the bytes of a Copy released until the others have heard, and record it again if needed** (#406, chosen): the one Device that can still help does, whichever step came first. **Never count on another Vault's kept Copy when removing a Device**: tells of a loss at almost every removal where there is none, and does not help one that already took place. **Release only once every Device agreed**: a new kind of change, and one Device asleep keeps every kept Copy. **Release only for a Copy in a Store of the same Device**: a Copy kept for another Device's Store would never go.
- **Release a kept Copy once the Rule is met without it, as a Remove download** (#139, chosen): a Vault holds another Device's Files only while no Store can. **Keep it for good**: no churn, but the Vault only grows, and a Store added later never relieves it. **Release it only when the user asks (Remove download)**: the user would have to find every kept Copy. **A new record marking a Copy kept**: older Devices would hold it back, while the Copy and its Job's end already say it. **Any Copy a Job into that Vault was ever wanted for**: simpler, but a Job that ended unneeded would then mark a later `fri get` as kept and release it.
- **No Vault of last resort**: such a Rule would be reported as cannot be met until another Store is added, though a Vault has room for the Copy.
- **The Vault does not count as a Copy**: closer to "only backups count", but it changes what every existing Rule means, and every Library would need n Stores beyond its Vaults.
- **Default Rule 2 Copies, 2 kinds, 1 offsite** (P1, chosen): one Store away from met for any Library. **Full 3-2-1 by default**: the practice itself, but one Device with one cloud Store could never meet it. **No default Rule** (today): nothing is placed until the user learns `fri rules`, so a new user may have one Copy and not know it.
- **One place is one Store** (P3, chosen): no Copy counted twice. **Several Devices reach one Store**: fewer fetches, but a new record and Devices taking turns at one Store.
- **Rank who acts** (P4, chosen): one download per missing Copy. **Let every able Device act**: simplest, but extra Copies and downloads grow with the number of Devices.
- **Set a Rule the Stores cannot meet, with one notice saying what to add** (P5, chosen). **Refuse a Rule the Stores cannot meet**: stops the user setting the Rule before adding the Store it needs, and the Stores of a Device away for a while would have to be trusted or not.
- **A new op kind for the Rule instead of extending `RuleSet`**: older Devices hold it back all the same. Two ops would then each say the Rule, and which one wins would need a rule of its own.
- **Always write the new form**: simpler, but even `fri rules --copies 2 --offsite` would hold back every older Device.
- **Make older decoders skip unknown trailing bytes**: only helps Devices updated first, and a Device that silently applies half a Rule fails open.
