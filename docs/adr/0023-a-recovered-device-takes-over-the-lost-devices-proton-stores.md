# A recovered Device takes over the Proton Stores it recovers from once a code is confirmed, by an op older Devices hold back

Status: Accepted, 2026-12-12 (#8, PR #148). Amended the same day by Arjun's decision: the takeover waits for a code to be confirmed (decision 2 and 3 below, and their effects); the earlier form took the Stores over at once.

## Context

`fri recover --proton [<folder>]` rebuilds a Library from a Proton Store alone (#8). The Store's record names the Device that added it (ADR 0022 P3), and that Device is lost. Unless the recovered Device reaches the Store from then on, it has no Store to put its own Catalog Copy in, and nothing would put more Copies there. A local-disk Store is already taken over this way, with `StoreReached` (ADR 0009).

Two questions:

1. **How the change is written.** Changing what `StoreReached` does would make older and newer Agents apply one signed op differently: older ones would leave the Store on the lost Device for good. ADR 0022 says a new kind of change must be one that older Devices hold back as `Unreadable`, and must never be half-applied.
2. **Whose Store may be taken over, and when.** A Proton folder can still be reached by its old Device if that Device is alive, unlike a disk, which is in one place. #128 refuses to take up a place whose minter is still current. But in a recovery the lost Devices are still current in the Catalog: they were wiped, not removed. Whether one still runs cannot be told from outside (see Considered Options), but the person recovering knows.

## Decision

1. **A new op, `ProtonReached { store, device, folder }`** (op kind 20), recorded only by `device` itself, for a Proton Store only. A FriDrive from before it cannot read it, so it holds back that op and every later op of the Device that made it until it is updated, as for the Rule's new form (ADR 0022). `StoreReached` is unchanged and stays local-disk only.
2. **Recovery takes over the Proton Stores it is given, whoever reached them, but only once a code is confirmed.** `fri recover` reads them, takes in their Catalog Copies and records everything else it records today (`StoreReached` for disks, the lost Vaults' `CopyLost`s). For the Proton Stores it records nothing yet: it makes a six-digit code and keeps it, with each Store and the folder it was named by, in `<home>/takeover`, outside the Catalog. Until the code is confirmed the recovered Device reads those Stores, so recovery and `fri get` work, but does not reach them or write to them: no `ProtonReached`, no Catalog Copy, no pack, no mailbox letter. The code is confirmed in one of two ways:
   - **A Device still runs.** It approves the recovered Device as it approves a join: `fri invite` there, `fri join <ticket>` on the recovered Device, then `fri approve <code>` there. The recovered Device asks with the takeover code itself (`rcvr` on `fridrive/join/2`) and proves it holds the Library key, bound to that connection. The Device asked must be one the recovered Catalog lists. Approving records `DeviceApproved` for the recovered Device and tells it so, handing nothing over; the recovered Device then records `ProtonReached` for every waiting Store, and the Device that reached them takes that in when they sync and stops reaching them.
   - **No Device runs.** The person types the code back on the recovered Device: `fri approve <code>` there. That is their word that no other Device of the Library still runs.
   Either way every waiting Store is taken over in one change, so none is taken over without the others, and the code then means nothing more. A Store whose record names no current Device (removed, replaced or unknown) waits for the code the same way: one rule for every recovery.
3. **It is said, not silent.** `recover` returns the code and each Store waiting, with the Device that reaches it (`Recovered::takeover`); `fri recover` shows both ways to confirm it, and `fri status` shows them again until it is confirmed. Approving with the code returns the Stores taken over (`Approved::taken_over`).

## Effects

- **ADR 0022 P3 holds while a Device still runs.** One place stays reached by one Device: the old one until it approves the recovered one, the recovered one after. The person may still type the code back while another Device runs; then both reach the Store until the other takes in the `ProtonReached`, which it does only once it approves the recovered Device, so they could each remove a pack the other counts meanwhile. That is the person's call, made explicitly, where before recovery made it for them.
- **The lost Vaults' `CopyLost`s are still recorded at recovery.** If a Device still runs, approving the recovered Device brings in the `CopyLost`s of that Device's Vault too, though it holds those Copies; settling that is left for later, as is a way to approve a recovered Device after its takeover was confirmed by typing the code.
- **An older Device** that approves the recovered Device holds back its changes from the first `ProtonReached` on, until it is updated. The recovery's changes before that op are taken in; that op and every later one are held back. Each change stands on its own, so that is safe. A catalog test checks that a change of an unknown kind is held back with the ones after it. An older Device asked with `rcvr` refuses the request as not one to join, so the code must then be typed back, or that Device updated.
- **No new op kind.** The code and the waiting Stores are local to the recovered Device; nothing about them is in the Catalog, so no other Device needs to read anything new.
- **#127 and #140** (taking over a gone Device's Store when adding one normally) are not settled here; this covers the recover path only.

## Considered Options

- **A new op kind, held back by older Devices** (chosen).
- **Widen `StoreReached` to Proton Stores**: no new op, but older Agents apply it differently and keep the Store on a lost Device for good (review of #148).
- **Wait for a code, confirmed by a running Device or typed back** (chosen, Arjun, amending the first form): the person who knows whether a Device still runs says so, and a running Device keeps its Store until it agrees.
- **Take over at once, saying so** (the first form of this ADR): simplest, but a Device still running and the recovered one both reach the Store until an approval path settles it.
- **Take over only a Store whose Device is not current**: matches #128. But a wiped Device is never removed, so the ordinary recovery could never keep its Catalog Copy offsite.
- **Ask the old Device over a Link whether it is alive**: recovery does not use Links (ADR 0009), and silence proves nothing. The approval above uses a Link only once the person has a ticket from a Device they know runs.
- **Judge it alive from its recent writes in the Store**: an idle Device writes nothing for days, so silence proves nothing here either.
- **Keep the waiting takeover in the Catalog**: other Devices would see it, but it would need a new op kind every older Device holds back, for a state only the recovered Device acts on.
