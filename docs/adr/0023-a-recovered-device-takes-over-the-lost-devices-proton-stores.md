# A recovered Device takes over the Proton Stores it recovers from, by an op older Devices hold back

Status: Accepted, 2026-12-12 (#8, PR #148); Arjun may amend it.

## Context

`fri recover --proton [<folder>]` rebuilds a Library from a Proton Store alone (#8). The Store's record names the Device that added it (ADR 0022 P3), and that Device is lost. Unless the recovered Device reaches the Store from then on, it has no Store to put its own Catalog Copy in, and nothing would put more Copies there. A local-disk Store is already taken over this way, with `StoreReached` (ADR 0009).

Two questions:

1. **How the change is written.** Changing what `StoreReached` does would make older and newer Agents apply one signed op differently: older ones would leave the Store on the lost Device for good. ADR 0022 says a new kind of change must be one that older Devices hold back as `Unreadable`, and must never be half-applied.
2. **Whose Store may be taken over.** A Proton folder can still be reached by its old Device if that Device is alive, unlike a disk, which is in one place. #128 refuses to take up a place whose minter is still current. But in a recovery the lost Devices are still current in the Catalog: they were wiped, not removed.

## Decision

1. **A new op, `ProtonReached { store, device, folder }`** (op kind 20), recorded only by `device` itself, for a Proton Store only. A FriDrive from before it cannot read it, so it holds back that op and every later op of the Device that made it until it is updated, as for the Rule's new form (ADR 0022). `StoreReached` is unchanged and stays local-disk only.
2. **Recovery takes every other Device as lost, so it takes over the Proton Stores it is given, whoever reached them**, just as it records the lost Devices' Vault Copies lost (ADR 0009). Recovery is for when every Device is lost; that is what `fri recover` says, and its premise does not hold any other way. A Device whose record names no current Device (removed, replaced or unknown) is taken over in the same way.
3. **It is said, not silent.** `recover` returns each Store it took over, with the Device that reached it (`Recovered::taken_over`). `fri recover` shows them and says that a Device still running elsewhere keeps its own Stores until it approves this one, and that if any Device still runs, the user should run `fri join` instead.

## Effects

- **A temporary exception to ADR 0022 P3** (one place is reached by the one Device that added it). A Device still running elsewhere holds back every change of the recovered Device, this one included, until it approves it (ADR 0009). No way to approve a recovered Device exists yet, so until one does, the running Device keeps reaching its Store, and the recovered Device reaches it too. Packs and Catalog Copies are named by Vault, so the two never write the same pack. But either can still remove a pack the other counts, such as a pack it finds damaged and puts again. The approval path, when it is built, must settle who reaches the Store, both its writes and its removals. It must also settle the recovered Device's `CopyLost` for the running Device's Vault, which is a larger effect of the same premise.
- **An older Device** that approves the recovered Device holds back its changes from the first `ProtonReached` on, until it is updated. The recovery's changes are therefore not all-or-nothing there: the ones before that op, such as `StoreReached` for a disk, are taken in, and that op and every later one, such as the `CopyLost`s, are held back. Each change stands on its own, so that is safe. A catalog test checks that a change of an unknown kind is held back with the ones after it.
- **#127 and #140** (taking over a gone Device's Store when adding one normally) are not settled here; this covers the recover path only.

## Considered Options

- **A new op kind, held back by older Devices** (chosen).
- **Widen `StoreReached` to Proton Stores**: no new op, but older Agents apply it differently and keep the Store on a lost Device for good (review of #148).
- **Take over only a Store whose Device is not current**: matches #128. But a wiped Device is never removed, so the ordinary recovery could never keep its Catalog Copy offsite.
- **Ask the old Device over a Link whether it is alive**: recovery does not use Links (ADR 0009), and silence proves nothing.
- **Judge it alive from its recent writes in the Store**: an idle Device writes nothing for days, so silence proves nothing here either.
