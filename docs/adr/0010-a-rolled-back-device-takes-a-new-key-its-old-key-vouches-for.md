# A rolled-back Device takes a new key that its old key vouches for, and the old key is retired

When a Device's `library.sqlite` is restored from a backup while its keys stay, its next change reuses a number other Catalogs already hold a different change under, and they hold the Device back (`Reused`). Only a Device makes its own changes, so as soon as another Device or a Catalog Copy in a Store shows it a change of its own that its Catalog lacks, it knows it was rolled back; it records nothing more and starts again under a new Device key, which is also its new iroh key (ADR 0008), like a recovered Device (ADR 0009). Its new Catalog holds every change it held or was shown, and the new key signs again every change of the old one it knows, clock readings kept.

The new key's first change is a claim signed by the old key, naming the new key and the old key's last change by number and signature. Wherever a claim on a Device is in the log, that Device is retired and none of its own changes is applied: the claimant's copies are what count, so it does not matter which of the old key's changes a Catalog took in, or when. A retired key's changes are taken into the log only as a run ending at the change a claim names, and approve no one. The claimant that counts is the only one, or, when several claim one Device (its key was copied or stolen), the one the user chooses with `fri settle` on a Device neither claimed nor claiming; until then no claimant's changes are applied and `fri status` says so. What is applied is worked out from the whole log at each replay, so Catalogs holding the same claims, choices and changes agree, whatever order they arrived in. A Device not yet approved can show a claim only on a key still current where it shows it. A Device whose key was retired, as when the same backup is restored twice, is told so when it syncs, takes in the claim, and stops, asking to be joined again. The old key and Catalog are moved to `retired/`, never deleted: once retired the key can do nothing, and deleting it would not reach the backup it came from.

## Considered Options

- **Carry on under the old key after the newest change other Devices hold**: needs no approval, but the Device can never be sure it has seen its newest change, so it could still reuse a number.
- **Have the user approve the new key with `fri invite`**: works today, but asks the user to do what the old key can prove on its own.
- **Pick between competing claims automatically**: whoever holds the old key can make any claim, so any rule it can read (clock, number, key) it can win; only the user knows which Device is theirs.

## Consequences

Until the user settles competing claims, the changes the retired Device made, and those of any Device only it approved, are not applied anywhere: nothing is lost, but they are hidden. A Device's changes are signed twice once it is taken over from.
