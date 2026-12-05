# A rolled-back Device stops and joins again; removing a Device is a signed change

When a Device's `library.sqlite` is restored from a backup while its key stays, its next change could reuse a number other Catalogs already hold a different change under (`Reused`). As soon as another Device or a Catalog Copy in a Store shows it a change of its own that its Catalog lacks, it knows it was rolled back and stops writing: it records nothing more, though it still takes in the other Devices' changes and gives them its own. It never approves its own replacement. The user joins it again as a new Device with `fri join`, approved on another current Device; the request carries the old key's signature over the new key, and approving it removes the old Device. With no other current Device to approve, it stops and points to `fri recover` with the Recovery phrase, which also removes the old Device. Its old keys and Catalog are moved to `replaced/`, never deleted or overwritten.

`fri devices remove <device>` records a removal, a change signed like any other. It names how many of the removed Device's changes the remover held; those still count, and none it made after does, on any Device, whatever its clock says, so none of those approves or removes anyone. A key from a backup is therefore dead for good. Whether a change counts is worked out from the whole log at every merge (`standing` in the Catalog), never from the order changes arrived in: Catalogs still take in a removed Device's later changes, since any of them may have before the removal reached it, and simply never apply them. A merge that changes whose changes count takes back and applies again only from the first change affected. Two removals that each cut off the other's Device, made unaware of each other, both fail; another Device removing the one it means settles it.

## Considered Options

- **The old key vouches for a new key (succession)**: needs no second Device, but whoever holds the old key, such as a second copy of the same backup, can make the same claim, and no rule a Catalog can read tells the user's Device from the copy. Tried on `50-rollback` and dropped.
- **Carry on under the old key after the newest change other Devices hold**: needs no approval, but the Device can never be sure it has seen its newest change, so it could still reuse a number.
- **Decide removals in clock order**: simple, but a removed key can backdate a removal of its own to come first.

## Consequences

A Catalog that took in changes the rolled-back Device made before it noticed still holds the Device back as `Reused`, and those changes stay where they were taken in. A Device approved only by a removed Device's change made after its removal is out of the Library everywhere but in its own Catalog. A removed Device's Vault no longer counts toward the Rule: removing it records its Copies there lost.
