# A recovered Device takes over the Proton Stores it recovers from once a code is confirmed, by an op older Devices hold back

Status: Accepted, 2026-12-12 (#8, PR #148). Amended the same day by Arjun's decision: the takeover waits for a code to be confirmed (decision 2 and 3 below, and their effects); the earlier form took the Stores over at once.

## Context

`fri recover --proton [<folder>]` rebuilds a Library from a Proton Store alone (#8). The Store's record names the Device that added it (ADR 0022 P3), and that Device is lost. Unless the recovered Device reaches the Store from then on, it has no Store to put its own Catalog Copy in, and nothing would put more Copies there. A local-disk Store is already taken over this way, with `StoreReached` (ADR 0009).

Two questions:

1. **How the change is written.** Changing what `StoreReached` does would make older and newer Agents apply one signed op differently: older ones would leave the Store on the lost Device for good. ADR 0022 says a new kind of change must be one that older Devices hold back as `Unreadable`, and must never be half-applied.
2. **Whose Store may be taken over, and when.** A Proton folder can still be reached by its old Device if that Device is alive, unlike a disk, which is in one place. #128 refuses to take up a place whose minter is still current. But in a recovery the lost Devices are still current in the Catalog: they were wiped, not removed. Whether one still runs cannot be told from outside (see Considered Options), but the person recovering knows.

## Decision

1. **A new op, `ProtonReached { store, device, folder }`** (op kind 20), recorded only by `device` itself, for a Proton Store only. A FriDrive from before it cannot read it, so it holds back that op and every later op of the Device that made it until it is updated, as for the Rule's new form (ADR 0022). `StoreReached` is unchanged and stays local-disk only.
2. **Recovery takes over the Proton Stores it is given, whoever reached them, but only once a code is confirmed.** `fri recover` reads them, takes in their Catalog Copies and records `StoreReached` for disks as before. For the Proton Stores it records nothing yet: it makes a six-digit code and keeps it, with each Store and the folder it was named by, in `<home>/takeover`, outside the Catalog. It does not count the other Devices' Vaults lost yet either, since one may still run (below). Until the code is confirmed the recovered Device reads those Stores, so recovery and `fri get` work, but does not reach them or write to them: no `ProtonReached`, no Catalog Copy, no pack, no mailbox letter (the mailbox uses no other Device's Store while it cannot read `<home>/takeover`). The code is confirmed in one of two ways:
   - **A Device still runs.** It approves the recovered Device as it approves a join: `fri invite` there, `fri join <ticket>` on the recovered Device, then `fri approve <code>` there. The recovered Device asks with the takeover code itself and the Stores waiting (`rcvr` on `fridrive/join/2`), and proves it holds the Library key, bound to that connection and to what it asks. The Device asked must be one the recovered Catalog lists. Approving records `DeviceApproved` for the recovered Device and tells it so, handing nothing over, and `fri approve` there names the Stores of its own that it gives up. The recovered Device then records `ProtonReached` for the waiting Stores **that Device reaches**, and nothing else: that approval says the approver runs, and nothing about any other Device. The approver takes the change in when they sync and stops reaching them. Other Stores still wait for the code; another running Device may approve in turn.
   - **No Device runs.** The person types the code back on the recovered Device: `fri approve <code>` there. That is their word that no other Device of the Library still runs: every Store still waiting is taken over, and the Vaults of the other Devices, but those that approved the recovered one, are counted lost (`CopyLost`), as recovery did at once before.
   What one confirmation takes over is recorded in one change, never half. A recovery from disks alone has no code and counts the lost Vaults at once, as before. A Store whose record names no current Device (removed, replaced or unknown) waits for the code the same way: one rule for every recovery.
3. **It is said, not silent.** `recover` returns the code and each Store waiting, with the Device that reaches it (`Recovered::takeover`); `fri recover` shows both ways to confirm it, and `fri status` shows them again until none waits. Approving with the code returns the Stores taken over (`Approved::taken_over` on the recovered Device, `Approved::gives_up` on the approving one).

## Effects

- **ADR 0022 P3 holds while a Device still runs.** One place stays reached by one Device: the old one until it approves the recovered one, the recovered one after, and only for that Device's own Stores.
- **A running Device that approves keeps its Vault's Copies counted.** The recovered Device counts no Vault lost until the code is typed back, and never the Vault of a Device that approved it. While a takeover waits, the lost Vaults' Copies still count toward the Rule; the recovered Device writes nowhere meanwhile, so nothing is placed on the strength of them.
- **Typing the code back is the person's word, not a challenge another Device answers.** If a Device does in fact still run, both reach its Store, and it never takes in the `ProtonReached` or the `CopyLost`s for its Vault, since it never approved the recovered Device. Today the recovered Device cannot ask it to approve once nothing waits; #153 tracks that. When only some Devices approved and the rest are gone, those are counted lost only once the code is typed back, or when removed (`fri devices remove`).
- **An older Device** that approves the recovered Device holds back its changes from the first `ProtonReached` on, until it is updated. The recovery's changes before that op are taken in; that op and every later one are held back. Each change stands on its own, so that is safe. A catalog test checks that a change of an unknown kind is held back with the ones after it. An older Device asked with `rcvr` refuses the request as not one to join, so the code must then be typed back, or that Device updated.
- **No new op kind.** The code and the waiting Stores are local to the recovered Device; nothing about them is in the Catalog, so no other Device needs to read anything new.
- **#127 and #140** (taking over a gone Device's Store when adding one normally) are not settled here; this covers the recover path only.

## Considered Options

- **A new op kind, held back by older Devices** (chosen).
- **Widen `StoreReached` to Proton Stores**: no new op, but older Agents apply it differently and keep the Store on a lost Device for good (review of #148).
- **Wait for a code, confirmed by a running Device or typed back** (chosen, Arjun, amending the first form): the person who knows whether a Device still runs says so, and a running Device keeps its Store until it agrees.
- **One approval takes over every waiting Store**: simpler, but a Device's approval says nothing of a third Device that may run too.
- **Count the lost Vaults at recovery, as before**: a running Device that approves would take in that its own Vault lost Copies it holds, and its Mover would stop copying them out.
- **Take over at once, saying so** (the first form of this ADR): simplest, but a Device still running and the recovered one both reach the Store until an approval path settles it.
- **Take over only a Store whose Device is not current**: matches #128. But a wiped Device is never removed, so the ordinary recovery could never keep its Catalog Copy offsite.
- **Ask the old Device over a Link whether it is alive**: recovery does not use Links (ADR 0009), and silence proves nothing. The approval above uses a Link only once the person has a ticket from a Device they know runs.
- **Judge it alive from its recent writes in the Store**: an idle Device writes nothing for days, so silence proves nothing here either.
- **Keep the waiting takeover in the Catalog**: other Devices would see it, but it would need a new op kind every older Device holds back, for a state only the recovered Device acts on.
