# Edits in the Drive go back to the home Device; when both changed, the newest wins and the other stays beside it

Status: Accepted, 2026-12-10. Arjun chose a conflict File beside it, `name (conflict <Device>).ext` (option 1).

Spec: "Folders indexed in place keep their home device and appear on every other device as placeholders; edits anywhere write back to the original location." And: "Edited on two devices while offline: newest version becomes the main file, the other is kept as a named version."

## Decision

- **Saving in the Drive** passes the written file to the Agent with the Version it was opened from (`drive_write { id, base, from }`). The Agent writes it into the Vault and records a new Version. File Provider gives the base in `modifyItem(_:baseVersion:changedFields:contents:options:request:)`; the FUSE Drive keeps the Version it fetched for each open file.
- **The home Device writes it back.** When the Catalog has a newer Version of a File whose original is in one of its watched folders than the file on its disk, and the file on disk is still the Version the new one was based on, the home Device fetches the new Version and replaces the original (written beside it and renamed over, as `get` does). The folder Source then sees a file it already holds and records nothing.
- **Both changed** (the home Device's file on disk is not the base, or two Drives saved from the same base): the newest by modified time becomes the newest Version and stays at the path; the other is kept as a File of its own beside it, `name (conflict <Device>).ext`, as two Files added unaware already are (ADR 0011, Consequences). Nothing is merged; merging plain text three-way (spec defaults) is later.
- **Creating** a file in a Drive folder records a new File at the matching path under the home Device's watched folder; the home Device writes it there. **Renaming and moving** within one watched folder record `FileMoved`, and the home Device moves the original. Moving between watched folders of different Devices is refused in v1 (it would be a copy to another Device and a delete), as is any change inside a git repo (spec decision 22).
- A home Device that is away gets the change when it syncs; meanwhile the other Devices already see the new Version.

## Considered Options: where the losing edit goes

1. **A conflict File beside it, `name (conflict <Device>).ext`** (chosen): visible in every Drive and on the home disk, so nobody loses work without noticing; matches what FriDrive does for two Files added unaware.
2. **A named Version of the same File** (the spec's wording): no extra file, but the losing edit is only found in `fri versions`, and Versions do not have names yet.
3. **Ask in the Review queue**: nothing waits on it, but both edits stay out of sight of the file browser until answered.

## Sources

- Apple, `NSFileProviderReplicatedExtension.modifyItem(_:baseVersion:changedFields:contents:options:request:completionHandler:)` and conflict handling through base versions: <https://developer.apple.com/documentation/fileprovider/nsfileproviderreplicatedextension>

## Consequences

The spec's Conflicts section said "kept as a named version"; it now says the other is kept beside it as a conflict file. The home Device writes into a user's watched folder for the first time outside `fri restore`, so every write-back goes beside the file and is renamed over only after the Vault has checked the contents.
