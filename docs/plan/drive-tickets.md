# Drive tickets (draft, not yet filed)

Draft of the next slice, to file as GitHub issues once #28 (09c: One-week unattended run) passes. ADRs 0015 to 0020 were accepted on 2026-12-10. Format as the existing issues: the parent with **What to build**, **Blocked by**, **Status** and a checklist; each child starting `**Ticket 10x**, part of #<parent>.` Linux comes first because it needs nothing from Apple. The Mac Drive starts as an unsigned build for Arjun's own Mac (ADR 0020); signing and notarisation (10l) come last and wait on Arjun's Apple Developer Program membership.

Decisions these rest on: ADR 0015 (socket calls, FUSE process), 0016 (what the Drive shows), 0017 (downloaded, Remove download, Pins), 0018 (deleting, the original to the home Device's system trash), 0019 (edits and conflicts), 0020 (Mac app unsigned first, socket location).

---

## 10: The Library as a Drive in Finder and Nautilus

**What to build:** Every Device shows the Library as a Drive in its file browser: File Provider in Finder on the Mac, a FUSE mount in Nautilus and Dolphin on Linux. Files from other Devices appear as Placeholders and download when opened; saving writes back to the File's home Device; deleting moves the File to the 30-day Trash everywhere; "Remove download" frees one Device; pinned Files stay downloaded. Both Drives are thin clients of the Agent over the local socket.

**Blocked by:** 09

**Status:** decisions settled (ADRs 0015 to 0020 Accepted 2026-12-10); 10l waits on Arjun

- [ ] On B, the Drive lists A's watched folders and Files; opening a Placeholder downloads it and shows its contents
- [ ] A change on either Device shows in the other's Drive within seconds, without reopening the folder
- [ ] Deleting in the Drive moves the File to the Trash on every Device and the original to its home Device's system trash, telling the person there; `fri trash restore` puts it back
- [ ] Saving in the Drive makes a new Version that reaches the home Device's disk; edits on both sides keep both
- [ ] "Remove download" frees the File's space on one Device and is refused when the Rule would no longer be met
- [ ] A pinned File stays downloaded on its Device
- [ ] Both Drives use the same socket calls, covered by tests through the socket with a fake Drive

---

## 10a: Linux Drive lists the Library and opens Files

**Ticket 10a**, part of #<10>. Blocked by #28.

The smallest Drive end to end, read-only: `fri drive mount <folder>` mounts the Library with FUSE (fuser) as its own process speaking to the Agent (ADR 0015). Watched folders become Catalog records (`FolderAdded`) so every Device knows them, and the top level shows one folder per other Device's watched folder (ADR 0016). Opening a Placeholder calls `drive_fetch`, which downloads it into this Device's Vault as `get` does and writes it to the Drive's cache folder; reads are served from there.

- [ ] `fri add` records the watched folder in the Catalog, and an Agent records its existing watched folders on start
- [ ] `drive_list`, `drive_item` and `drive_fetch` work through the socket, tested with a fake Drive client
- [ ] On B, `ls` and Nautilus show A's watched folders and Files with names, sizes and modified times; B's own watched folders are not shown
- [ ] `cat` of a Placeholder on B downloads it from A and gives its contents; `fri files` then shows it downloaded
- [ ] Writes, deletes and renames in the mount fail with a read-only error until 10c to 10e
- [ ] CI installs fuse3 on the Linux runner and runs one test against a real mount

## 10b: The Drive follows changes in the Library

**Ticket 10b**, part of #<10>. Blocked by 10a.

`drive_changes { anchor }` and `drive_wait { anchor, timeout_ms }` (ADR 0015) let the Drive learn what changed; the FUSE Drive invalidates the kernel's cache for what changed (`Notifier::inval_entry` / `inval_inode`).

- [ ] A File added, edited, moved or deleted on A appears that way in B's mounted Drive within 10 seconds, with the folder already open
- [ ] A new Version of an open File does not change the bytes a reader already has open; the next open gives the new Version
- [ ] The Drive reconnects after the Agent restarts and catches up from its anchor

## 10c: Delete in the Drive moves the File to the Trash everywhere

**Ticket 10c**, part of #<10>. Blocked by 10b.

`drive_delete` records `FileTrashed`; the File's home Device moves the original to its system trash (the `trash` crate: `NSFileManager` on the Mac, the freedesktop Trash specification on Linux) only if it is still the newest Version, and gives one Alert per sync: a desktop notification (`org.freedesktop.Notifications` on Linux, `osascript display notification` on the Mac) and a `fri status` line (ADR 0018). `fri trash` lists the Trash and `fri trash restore <file>` puts a File back, and its home Device writes it back to its path.

- [ ] `rm` of a File in B's Drive removes it from every Drive, and A's original is in A's system trash (Finder's Trash, or `~/.local/share/Trash` with a `.trashinfo` naming its old path)
- [ ] A shows one desktop notification naming how many files went to its trash and where the delete was made, and `fri status` on A says so while they are in FriDrive's Trash; with no notification service (CI, headless) the move still happens
- [ ] Putting the original back by hand from the system trash puts the File back in every Drive
- [ ] If A edited the File after B's delete was based on it, A keeps it and it is back in every Drive
- [ ] Deleting a folder in the Drive trashes every File in it in one change
- [ ] `fri trash` lists the deleted File; `fri trash restore` brings it back to A's disk and every Drive
- [ ] A delete made while A is off moves A's original to its system trash when A comes back

## 10d: Saving in the Drive writes back to the home Device

**Ticket 10d**, part of #<10>. Blocked by 10b.

`drive_write { id, base, from }` records a new Version from a file saved in the Drive; the home Device replaces its original when its disk still holds the base Version. When both sides changed, the newest stays and the other is kept beside it (ADR 0019).

- [ ] Editing a File of A's in B's Drive makes a new Version, and A's watched folder holds the new contents within seconds of the next sync
- [ ] A's folder Source records no second Version for the file it was written
- [ ] Edits on A and in B's Drive from the same base keep both: the newer at the path, the other as `name (conflict <Device>).ext`, on both Devices
- [ ] An editor's save through a temporary file and rename (as vim and LibreOffice do) is one new Version, not a new File

## 10e: Create, rename and move in the Drive

**Ticket 10e**, part of #<10>. Blocked by 10d.

`drive_create` and `drive_move` record a new File or `FileMoved` under the home Device's watched folder; the home Device creates or moves the original (ADR 0019).

- [ ] A file created in B's Drive inside A's folder appears in A's watched folder and keeps its identity
- [ ] Renaming or moving a File within one folder in the Drive renames or moves the original on A and keeps its Versions
- [ ] Moving between two Devices' folders, or any change inside a git repo, is refused with a clear error
- [ ] New empty folders made in the Drive are made on A

## 10f: Remove download frees one Device

**Ticket 10f**, part of #<10>. Blocked by 10a.

The Vault can forget a Version: its chunks unused by any other Version it holds are dropped, and a pack is rewritten once enough of it is unused. `fri free <file>` (and `drive_free`) removes a downloaded File from this Device's Vault and the Drive's cache, recording the Copy gone, only while the Rule is met by Copies elsewhere (ADR 0017).

- [ ] `fri free` on a File B downloaded frees its space on B (Vault and Drive cache) and it shows as a Placeholder again
- [ ] `fri free` is refused, naming the Rule and the Copies, when B's Copy is needed for the minimum
- [ ] A File whose original is in one of B's own watched folders cannot be freed on B
- [ ] Chunks shared with another Version still held are kept; the Vault test shows the space returned once a pack is rewritten
- [ ] The Planner does not put a freed Copy straight back

## 10g: Pins keep Files downloaded

**Ticket 10g**, part of #<10>. Blocked by 10f.

`Pinned { file, device }` and `Unpinned` are Catalog records; the Planner keeps a pinned File's newest Version in that Device's Vault, fetching each new Version (ADR 0017).

- [ ] `fri pin <file>` on B downloads it and keeps it downloaded after A saves a new Version
- [ ] `fri free` on a pinned File unpins it first, then frees it as in 10f
- [ ] `fri files` shows which Files are pinned on this Device
- [ ] A Pin made on B is seen in A's Catalog (for the app later) but changes nothing on A

## 10h: The Linux Drive runs as a service

**Ticket 10h**, part of #<10>. Blocked by 10b.

`fri service install` also installs a systemd user service for `fri drive mount` (at `~/FriDrive` by default), started after the Agent's and restarted after a crash.

- [ ] After login, `~/FriDrive` is mounted without user action
- [ ] Killing the Drive process restarts it and the mount comes back; a stale mount is cleaned up first
- [ ] `fri service remove` unmounts and removes both services
- [ ] `fri status` says whether the Drive is mounted

## 10i: Mac host app and File Provider extension list and open Files

**Ticket 10i**, part of #<10>. Blocked by 10b.

The Mac counterpart of 10a and 10b, built unsigned for Arjun's Mac (ADR 0020): Xcode signs to run locally (Sign to Run Locally or a free Personal Team), no Developer ID, no notarisation. It is an Xcode project in `mac/` with a host app and a replicated File Provider extension (`NSFileProviderReplicatedExtension`, `NSFileProviderEnumerating`), a hand-written Swift JSON-RPC client, the Agent's socket in the app group container, and the Agent shipped in the app bundle as an `SMAppService` launch agent (ADR 0020).

- [ ] The app adds the FriDrive domain; Finder shows it under Locations with the other Devices' watched folders and Files
- [ ] Opening a Placeholder in Finder downloads it through `drive_fetch` and opens it
- [ ] A change on the Linux Device shows in Finder within 10 seconds (`signalEnumerator` after `drive_wait`)
- [ ] An existing Mac Library is moved to the new home folder once, keys and Catalog checked before the old folder is left
- [ ] The Swift client has a test run against a real Agent on the macOS CI runner; CI builds the Xcode project unsigned
- [ ] macOS 15 shows no "access data from other apps" prompt on Arjun's Mac
- [ ] Built and run on Arjun's Mac with local signing only; if the extension or app group will not load without a paid team, stop and ask Arjun

## 10j: Delete, save, create and move in Finder

**Ticket 10j**, part of #<10>. Blocked by 10c, 10d, 10e and 10i.

The File Provider extension passes `deleteItem`, `modifyItem` (with its base version), `createItem` and moves to the same socket calls as the FUSE Drive.

- [ ] Each acceptance line of 10c, 10d and 10e holds with Finder on the Mac in place of the Linux mount
- [ ] A conflict made through Finder ends the same as one made through the Linux Drive

## 10k: Remove download and Pin in Finder

**Ticket 10k**, part of #<10>. Blocked by 10g and 10i.

Finder's "Remove Download" evicts the item and calls `drive_free`; a Pin is the item's `downloadEagerlyAndKeepDownloaded` content policy (ADR 0017).

- [ ] "Remove Download" in Finder frees the File on the Mac (Vault and File Provider storage), or shows the refusal from 10f
- [ ] Pinning in Finder records a Pin; `fri pin` on the Mac shows in Finder
- [ ] A pinned File gets each new Version without being opened

## 10m: Recently opened Files stay downloaded

**Ticket 10m**, part of #<10>. Blocked by 10g.

Smart pins (spec): a File opened in the Drive is pinned on that Device for 30 days after it was last opened, then unpinned unless pinned by hand.

- [ ] A File opened in the Drive stays downloaded and gets new Versions for 30 days (manual clock in tests)
- [ ] After 30 days unopened it becomes freeable again; a hand Pin never expires
- [ ] The limit on how much smart pins may hold per Device is a setting, with a default

## 10l: A signed, notarised Mac build

**Ticket 10l**, part of #<10>. Blocked by 10i, 10j and 10k. **Waiting on Arjun:** his Apple Developer Program membership, Team ID and Developer ID certificate; he says when it is time and runs the signing steps on his Mac.

The last Mac ticket: until it lands the Mac Drive runs only on the Mac that built it. A script builds, signs with Arjun's Developer ID, notarises (`notarytool submit --wait`) and staples `FriDrive.app`; credentials stay in his keychain, never in the repository or CI.

- [ ] The app group and the Agent's home folder move from the local team's ID to the Developer ID team once, as in 10i's move
- [ ] The app opens on a Mac that never built it, with no Gatekeeper warning
- [ ] The File Provider and the login item are approved once in System Settings and stay approved after a restart
- [ ] The steps Arjun must do by hand are written down in `docs/agents/` or the README
