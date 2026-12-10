# Deleting in the Drive trashes a File everywhere, and its home Device moves the original to the system trash

Status: Accepted, 2026-12-10. Arjun chose to move the original to its home Device's system trash and tell the person (option 2), not to delete it from disk as recommended.

Spec decision 21: deleting in the Drive removes the File everywhere into a 30-day Trash. The Catalog already has `FileTrashed` and `FilePutBack`, and the folder Source trashes a File whose path is gone from disk. What is new is a delete made somewhere other than where the original lives.

## Decision

- `drive_delete` records `FileTrashed` (a user write, not an Action: it is reversed through the Trash, not `undo`). Every Drive drops it on its next `drive_changes`. The File is in FriDrive's 30-day Trash on every Device, as for any other delete.
- The File's **home Device** (the one whose watched folder holds the original) sees the File trashed and **moves the original to its system trash**, **but only if the file on disk is still the newest Version the Catalog has**. If it was edited there meanwhile, the edit wins: the folder Source records it as a new Version and puts the File back, and the delete is shown in `fri status` as undone by an edit.
  - Mac: `NSFileManager trashItemAtURL:resultingItemURL:error:`, which moves it to the Trash Finder shows, needs no extra permission and makes no sound. Finder may not offer "Put Back" for it; dragging it back or `fri trash restore` does. The Finder AppleScript route offers Put Back but asks for permission to control Finder, which a background Agent should not.
  - Linux: the freedesktop.org Trash specification 1.0: the file goes to `$XDG_DATA_HOME/Trash/files/` (normally `~/.local/share/Trash`) with a `.trashinfo` giving its old path and time, or to `$topdir/.Trash-$uid` on another file system, so Nautilus and Dolphin list it and can restore it.
  - Both through the `trash` crate (5.x, `NsFileManager` delete method on the Mac), so this is not a swap point.
- **The person gets an Alert** on the home Device, once per sync that moved originals, not once per file:
  - shown as a desktop notification, such as "FriDrive moved 3 files from Documents to the Trash (deleted in the Drive on Linux)". Linux: `org.freedesktop.Notifications` on the session bus (`notify-rust`). Mac: `osascript -e 'display notification …'` from the Agent until the host app (ADR 0020) posts its own through `UNUserNotificationCenter`. One that cannot be shown (no session bus, headless) is skipped; it never stops the move.
  - a `fri status` line, such as "3 originals moved to the system trash after deletes in the Drive (fri trash)", while those Files are in FriDrive's Trash.
- Deleting a folder in the Drive trashes every File under it, one write.
- `fri trash` lists the Trash; `fri trash restore <file>` records `FilePutBack`, and the home Device writes the newest Version back to its old path (from its Vault, which still holds it) if nothing else is there. The original stays in the system trash, for the person to empty.
- Putting the original back by hand (Finder, Nautilus) makes it reappear at its old path; the folder Source finds it identical to the trashed File's newest Version and records `FilePutBack`, so the File returns everywhere.
- Trash expiry after 30 days (removing the Versions, then the Copies) is not part of the Drive; it is roadmap item 6 and stays out of these tickets. Emptying the system trash is the person's; FriDrive never empties it.

## Considered Options: the original on the home Device

1. **Delete it from disk** (recommended in the proposal): FriDrive's Trash and the Vault hold every Version for 30 days, and `fri trash restore` writes it back. One Trash, one place to look.
2. **Move it to the operating system's trash and tell the person** (chosen): they also find it where they look first, and nothing leaves the disk without them seeing it. The cost: there are two trashes, emptying one does nothing to the other, and putting it back by hand looks to FriDrive like a file appearing at the old path, handled above.
3. **Leave the original, only hide it from the Drive**: never touches the disk, but "everywhere" is then untrue on the home Device and the File returns on its next edit.

## Sources

- Freedesktop.org Trash specification 1.0: <https://specifications.freedesktop.org/trash-spec/1.0/>
- `trash` crate (freedesktop backend; macOS `DeleteMethod::NsFileManager` and `Finder`): <https://docs.rs/trash/>, <https://github.com/Byron/trash-rs/blob/master/src/macos/mod.rs>
- Apple, `FileManager.trashItem(at:resultingItemURL:)`: <https://developer.apple.com/documentation/foundation/filemanager/trashitem(at:resultingitemurl:)>
- Desktop Notifications specification: <https://specifications.freedesktop.org/notification-spec/latest/>, `notify-rust`: <https://docs.rs/notify-rust/>

## Consequences

A delete is permanent only after the Trash expires, which nothing in this slice does; the original in the system trash stays until the person empties it, so the home Device's disk is not freed by a Drive delete. A delete reaches the home Device only when it syncs; until then the original stays. A File deleted in the Drive while its home Device is away is moved to its system trash when that Device comes back, even weeks later, unless edited there in between (the edit wins, above). The spec's immediate alerts and the glossary's **Alert** gain this case: nothing is at risk, but a file left the person's disk because of something done on another Device.
