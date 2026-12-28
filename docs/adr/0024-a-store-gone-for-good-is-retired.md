# A Store gone for good is retired, by the user or after 90 days unseen

Status: Accepted, 2026-12-12 (#140). Arjun decided on 2026-12-12 that a Store can be retired both by `fri store remove <store>`, its Copies recorded lost, and on its own once unseen for a number of days; the number, the warning before it and the guards below were chosen with that decision and are open to amendment. It amends ADR 0022 P5.

## Context

ADR 0022 P5 counts every current Device's Stores toward what the Rule can have, unplugged and asleep ones included, because a Store that is only away will come back. Nothing ever took a Store out of the Library, so a disk lost or broken kept counting for good (#140): the Rule looked meetable, its Copies looked held, and the Vault of last resort never kept the Copy instead, as a Store "could" take it. The only way out was removing the whole Device. And a Store whose Device was removed could never be added again by another Device (#127).

This has to hold for every Library: a disk unplugged for a holiday or kept at a relative's and plugged in now and then, a Proton outage of a day or a week, a sign-in that lapsed, a Device that is off for months, and a disk that really is gone.

## Decision

### Retiring is one Catalog change

**`StoreRetired { store }`, op kind 21.** Applied, the Store is retired (`stores.retired_ms`) and every Copy recorded in it is lost, in the one op, so it is never half-applied. A retired Store is left out of `Stores`, so the Planner, the Mover, `fri status` and P5's count no longer see it; its Jobs are no longer wanted. A `CopyAdded` for it, arriving after in any order, changes nothing, so every Device ends with the same Copies. Any Device may record it. A Vault is never retired (its Device is removed instead, ADR 0010), nor a Store retired already, and a retired Store is not moved or reached again.

A FriDrive from before it cannot read op kind 21, so it holds back that op and every later op of the Device that made it until it is updated, as ADR 0022 asks of every new kind of change. Meanwhile it keeps counting the Store, as it did before; nothing is lost. `fri store remove` says so.

Retiring deletes nothing: the packs stay in the place. The place can be a Store again only as a new Store; adding it while it holds the retired Store's marker is refused, saying to delete the marker file (`fridrive-store`) or choose another folder.

### By the user: `fri store remove [--lost [--yes]] <store>`

The Store is named as `fri status` shows it (a folder on a disk, a Proton folder) or by its id; a name that fits several Stores (the same folder on two Devices) is refused, listing their ids. It is refused when a Version has its only Copy there, since retiring it then loses that Version for the Library; `--lost` retires it anyway, for a Store that really is gone. An id is taken by its start only from 8 characters, as many as `fri` shows (`too_short` for a shorter start of some Store's id), and with `--lost` `fri` first asks without it, so the refusal tells how many Versions are lost, then says that count and names the Store found, by its place and its Device, and asks for a yes before retiring it by its whole id; `--yes` skips the question, and without it `fri` refuses when its standard input or error is not a terminal (#223). It answers how many Copies were lost, and what the Rule still needs if the Stores left cannot meet it (P5).

### On its own: unseen for 90 days, after 30 days of Alert

The Device that reaches a Store retires it when it has not reached it for **90 days** and `fri status` has warned of it, as an Alert, for at least **30 days** while that Agent ran. The Alert names the date it will be retired, says that its Copies then no longer count and are made again elsewhere, and how to retire it now. Reaching the Store at any point clears the Alert and the count.

Why these numbers:

- A holiday, a business trip or a disk at the office over the holidays is two to six weeks; a Proton outage is hours or days. None comes near 90 days, nor does a disk rotated offsite monthly. A quarterly rotation is warned of in its third month and kept by plugging it in.
- Retiring too early costs space and uploads, not data: nothing is deleted, the Copies are made again elsewhere, and the user is told a month ahead. Retiring too late leaves the Rule looking met by a disk that is gone; P5 and the Vault of last resort can then not do their job. 90 days keeps that window to one season.
- The 30 days of notice are the Agent's running time while it warns, kept across restarts, not wall-clock time: a Device off or asleep for months, warned before or not, does not retire a Store the moment it starts, but warns for whatever notice is left. Each look adds the time since the last on the monotonic clock, which stops in sleep, and at most 10 minutes. And right before retiring, the Store is looked at once more: a disk plugged in while the Agent was stopped is found there and kept, before any worker uses it.

What counts as unseen: the Store failing and not found there. A disk that is full or takes no writes still has its marker read, and a Store listed whole, such as a Proton Store that lists but takes no uploads (its quota full), is there too: each is seen and never retired on its own. A Proton Store that cannot be listed, a lapsed sign-in included, is unseen, as FriDrive cannot tell it from one gone. Only the Device that reaches a Store judges it: another Device cannot tell an unplugged disk from one gone, and a Store of a Device that is away waits for that Device (P4) or for the user.

**A Store holding the only Copy of a Version is never retired on its own.** Its Alert says so and points to `fri store remove --lost`. That is asked again in the write that retires it, as the last look at the Store can take long, and meanwhile a Device or another Store may be removed, or a Copy found damaged. If a pack was found damaged since the packs were read, the Store stays until the next look. A Store kept for that is judged again only once the Catalog, the packs found damaged or the takeover changed. For this and for `fri store remove`, a Copy this Device has cause to think is gone or damaged is not another Copy, though it still counts (#390): one in a Store of a Device a recovery took as lost, until that one approves or is removed, but those the takeover brings here (ADR 0023), one in this Vault that does not read whole from a pack found damaged (ADR 0029), and one kept as a last resort in the Vault of a Device not heard of for 15 days or whose changes are held back here, or in any other Vault while this Device, having joined or been recovered, still catches up (#406, ADR 0022).

### A Store whose Device was removed is taken over (#127)

Adding a place whose marker names a Store of a removed Device takes that Store over, with `StoreReached` or `ProtonReached` (ADR 0023), keeping its Copies, instead of refusing it naming a Device that is gone. A Store of a current Device is still refused (ADR 0022 P3). Until it is taken over, its Copies do not count (ADR 0010): `fri status` says so under the Store, with how many there are, and retiring it still names the Versions whose only Copy it holds.

## Effects

- ADR 0022 P5 now reads: every current Device's Stores count, unplugged and asleep ones included, until retired.
- An auto-retired disk that comes back needs its marker deleted to be added again, and its packs are put again as the new Store's. Taking a retired place back as the same Store would need another op; left out until it is asked for.
- The Alert is in `fri status` and the Agent's log only; notifications come with the app.
- The only-Copy guard looks at one Store and one Catalog at a time. Two Devices that each retire their own disk in the same window, each disk holding the other Copy of a Version, can leave that Version recorded with no Copy. Nothing is deleted, so its packs are still on both disks, but the Library no longer counts them. Both disks have then been unseen for 90 days with a month of Alerts on both Devices, so this is accepted rather than guarded with a Catalog-wide lock. A Vault that released a Copy at the same time does not add to it: it holds the Version until the others have heard, and records its Copy again (#406, ADR 0022).

## Considered Options

- **A new op kind** (chosen). **A `CopyLost` for each Copy, plus a mark older Devices ignore**: older Devices would apply the losses and still count the Store, half the change, which ADR 0022 rules out.
- **Retire after 30 days unseen**: too close to a long holiday or a monthly rotation. **After a year**: the Rule looks met by a lost disk for a year. **Never on its own**: a user who never learns `fri store remove` keeps a lost disk counting forever, the case #140 is about.
- **Retire on any failure, a full disk included**: its Copies are still there and readable; recording them lost would be false.
- **Retire a Store holding the only Copy of a Version on its own**: the Library would record that Version with no Copy, from silence alone.
- **Let any Device retire any Store on its own**: only the Device that reaches a Store can tell whether it is there.
