# Deleting in the Drive trashes a File everywhere, and its home Device takes the original off its disk

Status: Proposed (Arjun to choose what happens to the original on disk)

Spec decision 21: deleting in the Drive removes the File everywhere into a 30-day Trash. The Catalog already has `FileTrashed` and `FilePutBack`, and the folder Source trashes a File whose path is gone from disk. What is new is a delete made somewhere other than where the original lives.

## Decision (proposed)

- `drive_delete` records `FileTrashed` (a user write, not an Action: it is reversed through the Trash, not `undo`). Every Drive drops it on its next `drive_changes`.
- The File's **home Device** (the one whose watched folder holds the original) sees the File trashed and takes the original off its disk, **but only if the file on disk is still the newest Version the Catalog has**. If it was edited there meanwhile, the edit wins: the folder Source records it as a new Version and puts the File back, and the delete is shown in `fri status` as undone by an edit.
- Deleting a folder in the Drive trashes every File under it, one write.
- `fri trash` lists the Trash; `fri trash restore <file>` records `FilePutBack`, and the home Device writes the newest Version back to its old path (from its Vault, which still holds it) if nothing else is there.
- Trash expiry after 30 days (removing the Versions, then the Copies) is not part of the Drive; it is roadmap item 6 and stays out of these tickets.

## Options for Arjun: the original on the home Device

1. **Delete it from disk** (recommended): FriDrive's Trash and the Vault hold every Version for 30 days, and `fri trash restore` writes it back. One Trash, one place to look.
2. **Move it to the operating system's trash** (Finder's Trash, the freedesktop trash on Linux): the user also finds it where they look first, but then there are two trashes, emptying one does nothing to the other, and putting it back by hand in Finder looks to FriDrive like a new file at the old path (ADR 0011 then finds it identical and joins it).
3. **Leave the original, only hide it from the Drive**: never touches the disk, but "everywhere" is then untrue on the home Device and the File returns on its next edit.

## Consequences

A delete is permanent only after the Trash expires, which nothing in this slice does. A delete reaches the home Device only when it syncs; until then the original stays. A File deleted in the Drive while its home Device is away is deleted there when that Device comes back, even weeks later, unless edited there in between (the edit wins, above).
