# The Drive: plan

Written 24 Dec 2026 against `main` 91439d8. One ticket is one session and one pull request. The implementer knows only this repository and this plan.

## Goal

The Library appears in the file browser of each Device: Finder on a Mac, through a File Provider extension, and any file manager on Linux, through a FUSE mount. Every File of the Library is listed there; a Placeholder's contents are downloaded when it is opened. First to read, then to write, rename and delete, with Remove download and Pins.

## In

- In the Agent: the Library as a tree, contents on open, writes that become Versions, delete into the Trash, rename and move, Remove download, Pins, and what a Device that holds a File on its own disk does when another Device changed it.
- On Linux: a program `fridrive-drive` that mounts the Drive with FUSE, started by the Agent.
- On a Mac: a File Provider extension inside the Flutter app, signed and shipped with it.
- `fri drive`, `fri pin`, `fri unpin`, `fri remove-download`, and the app's part.

## Out

- Freeing downloads on FriDrive's own initiative ("smart pins" in the spec, where recent Files stay and others go). Nothing is freed unless the person asks (Linux) or macOS evicts an unpinned File when the disk runs low (its own behaviour, ticket DR10).
- Three-way merge of text edited on two Devices (spec, Conflicts). Both edits are kept as Versions; nothing is merged.
- A git repo's "unless overridden per repo". Repos are read-only on other Devices with no override.
- Writing a File made in the Drive into a watched folder of some other Device (decision B2).
- The Trash in the Drive. The Trash is listed in the app and by `fri` (the closed-beta plan's ticket).
- Spaces, search, tags, categories and dates in the Drive. It shows paths.
- Windows, iPhone, iPad. Symbolic links, permissions beyond read-only, extended attributes, the executable bit.
- A browse by Device. The Catalog does not record which Device watches which folder (see "Spec parts this plan could not carry out").

## Done when

On Linux and on a Mac in one Library: a File saved on one Device is listed in the other's Drive, opens there, an edit saved there is a new Version and is written over the file on the first Device, a delete there puts it in the Trash and removes it from the first Device's disk, Remove download frees it and a Pin keeps it. Every ticket's checklist holds and Arjun ran the manual checks at the end.

## Must be merged first (other plans)

From `docs/plan/closed-beta.md`, by name: the Catalog format number (DR5 and DR6 add no kind of record, but they make existing kinds, `FileMoved`, `FileTrashed`, `FilePutBack`, act on a Device's disk, which is a change in what a change means: follow that ticket's rule), honest counting of Copies (Remove download refuses on those counts), the disk room checks (a download for the Drive must use them), visible exclusions (ticket 07; DR6 uses the same list), stop watching a folder (it ends a Device holding a File, DR5), and packaging and signing (DR8 and DR10 ship inside the signed Mac app; DR3 ships a second program on Linux). From this folder: nothing of `stores-s3-icloud-google.md` is needed. `duplicates.md` merges only filed documents in the Managed area, and the extra File goes to the Trash, so the Drive needs nothing from it.

**The Apple Developer account, which Arjun will create, gates DR7, DR8 and DR10.** A File Provider extension is loaded only from an app signed by a team. Until the account exists, the Linux track and every Agent ticket go ahead.

## Facts checked, and not checked

Checked:

- `fuser` 0.23.0 (crates.io, December 2026): pure Rust, MIT, does not link libfuse; on Linux it mounts through `fusermount3` (package `fuse3`) when not root; `MountOption::AutoUnmount` needs that helper.
- Apple's documentation lists `NSFileProviderReplicatedExtension` for macOS 11 and later, with the domain added by the host app through `NSFileProviderManager.add`, and the app and the extension sharing an app group.
- Apple's engineers state on the developer forums that a sandboxed process may connect to a Unix domain socket in its app group container ("App Groups Entitlement", "UNIX domain sockets"), and that from macOS 15 a process outside the sandbox needs the app group entitlement too to use that container without a prompt (group container protection). Socket paths are limited to about 104 bytes.
- In this repository: the app is not sandboxed and has bundle id `org.fridrive.app` (ADR 0030); its deployment target is macOS 12.0; the Catalog has no record of folders, of which Device watches a folder, or of a Version's parent; `ADR 0017` (Remove download) is cited by the Planner and ADRs 0021, 0022 and 0025 but is not in `docs/adr`.

Check first (not verified; spike DR7 settles C1 to C6 on a real Mac, and no Mac ticket may build on one as fact before then):

- C1. That an app outside the sandbox may hold a sandboxed File Provider extension, and that the extension loads when the app is signed with Developer ID and notarised, with no provisioning profile.
- C2. The exact app group id form on macOS (`<TEAMID>.org.fridrive`), and what the Agent, a launchd job outside the app bundle, must be signed with to listen in that container on macOS 15 without a prompt.
- C3. That the system starts the extension again when the person opens the Drive in Finder after it was ended, and that signalling the working set at start brings in what changed meanwhile.
- C4. That a safe save by common apps (TextEdit, Pages, Preview, Word) reaches the extension as `modifyItem` with new contents on the same item, not as a new item and a delete.
- C5. How Finder's "Remove Download" and "Keep Downloaded" reach an extension (`materializedItemsDidChange`, `NSFileProviderContentPolicy`), and from which macOS.
- C6. How the system shows two names that differ only by case, and names that are not valid UTF-8.
- C7. Which programs on a Linux desktop open every file in a folder by themselves (thumbnailers, indexers), by name, on GNOME and KDE. Manual check M2; DR3 starts from the list it gives.

## Decided for all tickets (rules R1 to R11)

**R1. What the Drive shows.** The Library's paths as the Catalog holds them, from the root: a File at `/home/ana/Documents/tax.pdf` is `home/ana/Documents/tax.pdf` in the Drive, on every Device (decision B1). Not shown: Files in the Trash, Files no longer at any path. Of two Files at one path while the Review queue asks (ADR 0011), the first has the name and the second is shown as `name (<first 8 digits of its Device's key>).ext`, as the answer "different" would name it, and is read-only until answered. A folder exists because a File's path runs through it; the Catalog keeps no folders.

**R2. Items.** Every client sees the same items from the Agent:

```
DriveItem { id, parent, name, kind: "file" | "folder", size, modified_ms, version,
            downloaded, pinned, writable, read_only_why? }
```

- `id`: a File's id for a file; `d-` and the first 32 hex digits of the BLAKE3 of the path's bytes for a folder; `root` for the top. A File keeps its id through renames; a folder renamed is another folder.
- `name` goes on the wire as paths do (ADR 0026 point 17). `size` and `modified_ms` are the newest Version's; `version` is its id. A folder has `size` 0 and the newest `modified_ms` below it is not worked out: it is 0.
- `downloaded`: this Device's Vault holds the newest Version. `writable` false with `read_only_why`: `git_repo` (R6), `question` (R1), `read_only_drive` (until DR5 is merged the Agent says this for every item).

**R3. The Agent owns everything; the two Drive programs hold no state** (ADR 0002). All rules below live in a new Agent module `drive.rs` and are tested through the socket. The FUSE program and the extension translate calls. So the swap point "Drive (File Provider, FUSE)" of the spec is the protocol's `drive_*` calls, with a fake client in the Agent's tests.

**R4. Contents never pass through JSON whole, and never sit whole in memory.** The Linux program reads ranges of at most 256 KiB through `drive_read`, straight from the Vault, so nothing is written out in the clear on Linux. The Mac extension must hand the system a file, so the Agent writes the Version into the exchange folder (R8) and gives its path. A write goes into a staging file the client writes directly, by path. Opening a Placeholder downloads its newest Version whole into this Device's Vault first, as `fri get` does (`get.rs`, `download_into_vault`), recording the Copy and `CopyGot`; reading the start of a file while the rest still downloads is out of scope, and so is fetching part of a Version.

**R5. Holding.** A Device *holds* a File when its `folders.sqlite` notes that File at a path of a folder it watches (ADR 0011). A holder keeps its disk in step with the Catalog (ticket DR5): the file there is the File's newest Version; a File in the Trash is not on its disk; a File put back is written again. Before a holder changes or removes a file on disk, whatever is there that is not yet a recorded Version is recorded first, as `restore` does, and that record, being the newer change, wins: the disk is then left as the person had it.

**R6. Git repos.** A File is in a git repo when a folder above it in the Library's paths holds an entry named `.git`. Such a File is writable in the Drive only on a Device that holds it; elsewhere it and every folder in the repo are read-only (`git_repo`).

**R7. Conflicts.** There is one rule: every save is a Version, and the File's newest Version is the one the Catalog orders last (ADR 0003). An edit made in a Drive against a Version that is no longer the newest is still recorded; the other edit stays in the File's history, where the app's History screen restores it. Nothing is asked and nothing is merged.

**R8. Where the Drive's files are.** `<home>/drive/` on Linux. On a Mac the app gives the Agent the app group container when the Drive is turned on (`drive_set`), and the Agent uses `<group container>/drive/` and listens on a second socket `<group container>/agent.sock`, mode 0600, which answers only `hello` and the `drive_*`, `pin`, `unpin` and `remove_download` calls; any other call there is refused with `Reason::NotOnThisSocket`. Below it: `contents/` (Versions written out for the Mac, removed once handed over or at the Agent's start), `staging/` (writes under way), and `<home>/drive.sqlite` (Pins, folders made empty, Files not yet settled, ticket DR6), which stays in the home.

**R9. Remove download and Pins are per Device and are not synced.** Remove download lets this Vault's Copies of a File go when the Rule is met without them; a Pin keeps a File, or everything below a folder, downloaded at its newest Version here. Neither is a Catalog record.

**R10. While the Agent is stopped.** Linux: the Agent starts and stops `fridrive-drive`, so the mount is gone while the Agent is stopped; the mount folder is then empty and takes no writes (mode 0555). Mac: Finder keeps showing what the system holds; a download or a save waits and is tried again by the system, as the extension answers "server unreachable"; nothing is lost.

**R11. New calls need no protocol version change** (ADR 0026 point 12): a client that meets `METHOD_NOT_FOUND` says to update the Agent. Every new reason, kind, step and event is added to `app/lib/agent/wire.dart` in the same pull request.

## Tickets

| # | Ticket | Size | Blocked by | Runs beside |
|---|---|---|---|---|
| DR1 | The Agent lists the Library as a tree, and says what changed | M | — | DR7 |
| DR2 | The Agent gives a File's contents on open, downloading a Placeholder first | M | DR1 | DR7 |
| DR3 | Linux: the Drive mounted read-only (`fri drive on`) | L | DR2 | DR4, DR5, DR7, DR8 |
| DR4 | Remove download and Pins (`fri pin`, `fri remove-download`) | M | DR2, closed-beta counting ticket | DR3, DR5 |
| DR5 | An edit saved in the Drive becomes a Version and reaches the Devices that hold the File | L | DR2, closed-beta format and exclusions tickets | DR3, DR4 |
| DR6 | Delete to the Trash everywhere, rename and move, new Files and folders | L | DR5 | DR8 |
| DR7 | Spike on a Mac: a File Provider extension that reaches the Agent | M | Apple Developer account | DR1 to DR6 |
| DR8 | Mac: the Drive in Finder, read-only | L | DR2, DR7, closed-beta packaging ticket | DR3 to DR6 |
| DR9 | Linux: the Drive takes writes | M | DR3, DR6 | DR8, DR10 |
| DR10 | Mac: the Drive takes writes, Remove Download and Keep Downloaded | L | DR4, DR6, DR8 | DR9 |
| DR11 | The app: the Drive's state, turning it on, Pin and Remove download on a File | M | DR4, DR3 or DR8 | DR9, DR10 |

The first complete slice on Linux is DR1, DR2, DR3. On the Mac it is DR1, DR2, DR7, DR8. Order when working alone: DR1, DR2, DR3, DR4, DR5, DR6, DR9, DR11, and DR7, DR8, DR10 once the account exists.

---

## DR1: The Agent lists the Library as a tree, and says what changed

**Problem.** `files` lists Files by path, paged, for a search. Nothing gives the children of one folder, an item by id, or what changed since a moment, which a file browser asks for all the time.

**Where.** New `crates/agent/src/drive.rs`; handlers in `main.rs` beside `files`; `crates/protocol/src/lib.rs` (`method`, types, `Client`); Catalog: the `Files` query, `Catalog::changes`, and a new query if the tree needs one. Tests: new `crates/agent/tests/drive.rs`, model `pages.rs` and `events.rs`.

**Decided behaviour.**

- The Agent keeps the tree in memory: built from the Catalog when the first `drive_*` call comes, and brought up to date after each Catalog change, at most once every 300 ms. Each update compares the new tree with the old and adds the difference to a list of changes, each with a number one higher than the last.
- `drive_children { folder, page? }` gives `{ items, next?, anchor }`: the children of the folder `folder` (`root` for the top), folders first, then by name as bytes, 500 a page; `anchor` is where the changes stood. An unknown folder: `NOT_FOUND`, `Reason::NoSuchItem`.
- `drive_item { id }` gives the item, or `NoSuchItem`.
- `drive_changes { after }` gives `{ changed: [DriveItem], gone: [id], anchor, more }`, at most 500 a reply. An anchor is `<epoch>-<number>`; the epoch is random at each Agent start. The list keeps the last 20,000 changes. An anchor of another epoch, or older than the list: `Reason::AnchorExpired`, and the client lists again from the top.
- An item changes when its name, parent, size, version, `downloaded`, `pinned` or `writable` changes. A folder is `gone` when no File's path runs through it any more.
- Rules R1, R2 and R6 are built here; until DR5, `writable` is false everywhere with `read_only_drive`.
- With no Library: `Reason::NoLibrary`, as other calls.

**Edge cases.** A name that is not UTF-8 is listed, as bytes. Two Files at one path (R1). A File whose newest Version is missing from every reachable place is listed all the same. A path with a component named `.git`: listed, and makes its folder a repo (R6). A Library of 200,000 Files: building the tree and answering `drive_children` of the largest folder each stay under the time the test below sets.

**Tests** (through the socket): children of the root and of a deep folder; paging; a File added on another Device appears in `drive_changes` after a sync, with its folders; a rename gives the File changed and its old folder gone when it was the last one there; a File sent to the Trash is gone; `downloaded` turns true after `get`; a repo's Files are not writable on a Device that does not hold them; an anchor from before a restart is expired; a speed test like `plan_speed.rs`: 200,000 Files, the tree built in under 2 s and a `drive_children` in under 50 ms in a release build.

**ADR to write.** "The Drive shows the Library's paths, and the Agent holds its tree": R1, R2, R3, the anchor, why folders have no identity. Next free number.

**Glossary.** **Drive**: no change.

**Out of scope.** Contents. Writes.

**Acceptance.**

- [ ] `drive_children`, `drive_item` and `drive_changes` answer as above for a Library of two Devices
- [ ] A client that follows `drive_changes` from an anchor ends with the same tree as one that lists anew
- [ ] The speed test holds

---

## DR2: The Agent gives a File's contents on open, downloading a Placeholder first

**Problem.** `get` writes a Version out to a path. A Drive needs ranges of a File (Linux) or the File as a file in a folder the extension can reach (Mac), with progress and a cancel.

**Where.** `drive.rs`; `get.rs` (`get`, `download_into_vault`, `Here`); `crates/vault/src/lib.rs` (`read`, `chunks`: a new `read_at`); `forget.rs` (its `busy` Versions); `operations.rs`; protocol.

**Decided behaviour.**

- `drive_open { id, version? }`, an operation: makes sure this Vault holds the File's newest Version (or `version`), downloading it as `get` does, with the step and byte counts `get` tells; then gives `{ handle, size, version }`. A cancel stops the download as `get`'s does. Refusals are `get`'s own (nobody reachable holds it, and so on), with their `Next` steps.
- `drive_read { handle, offset, len }` gives `{ data }`, base64, at most 262,144 bytes; a read past the end gives what is there. It reads through `Vault::read_at(version, offset, len)`, which this ticket adds and which decrypts only the chunks the range touches.
- `drive_close { handle }`. A handle also ends when its connection closes. While a handle is open its Version is among the Versions `forget` must keep (`busy`).
- `drive_fetch { id, version? }`, an operation, for the Mac: as `drive_open`, then writes the Version to a new file in `<drive folder>/contents/`, mode 0600, synced, and gives `{ path, item }`. The client moves or removes the file; what is left is removed after an hour and at the Agent's start. Before it writes, it asks the disk room check of the closed-beta plan for the Version's size.
- Opening changes nothing in the Catalog but the Copy and `CopyGot` a download records.

**Edge cases.** A File changed between `drive_item` and `drive_open`: the handle is for the newest Version and says which. A damaged pack found while reading: the read fails with the Vault's words and the mend goes on as today (ADR 0029). A file of 0 bytes. A Version larger than the room left: refused with the room check's reason before any download.

**Tests.** Vault: `read_at` over ranges that start, end and lie inside chunks, and past the end, equal `read`'s bytes. Agent: open and read a File this Device holds; open a Placeholder with the other Device awake (downloaded, then `downloaded` is true and `fri files` shows it no Placeholder); with nobody reachable (refused, nothing left behind); cancel midway; `forget` keeps an open handle's Version; `drive_fetch` writes the whole file and removes a leftover at start.

**ADR.** Amend ticket DR1's ADR: R4.

**Out of scope.** Partial downloads. Writes.

**Acceptance.**

- [ ] A client reads any range of any File, a Placeholder included, without the Agent holding the File whole in memory
- [ ] `drive_fetch` gives the Mac a whole file, checked by the Vault, and cleans up after itself
- [ ] A cancel leaves no half file and no open handle

---

## DR3: Linux: the Drive mounted read-only (`fri drive on`)

**Problem.** Nothing shows the Library in a Linux file manager.

**Where.** New crate `crates/drive` (binary `fridrive-drive`, depends on `fuser` and `fridrive-protocol`'s `Client`). Agent: `drive.rs` (starting and stopping the program), `main.rs` (`run`, beside `reached::start_proton`). `fri`: `main.rs`, `service.rs` only for wording. Protocol: `drive_set`, `drive_state`.

**Decided behaviour.**

- `drive_set { on, folder? }` and `drive_state` giving `{ on, folder, running, why? }`. The setting is kept in `<home>/drive.json`. Default folder `~/FriDrive`. Turning on: the folder is made if missing; it must be empty, not inside or around a watched folder, a Store or the home (`Reason` per case, reusing those `add` and `add_store` have); it is set to mode 0555 while not mounted.
- While on, the Agent runs `fridrive-drive <folder>` as its child, found beside its own binary; started again after it ends, with the waits of `backoff.rs`; ended (SIGTERM, then killed after 2 s) when the Agent stops or the Drive is turned off. `why` says the last failure: `fusermount3` missing (`the Drive needs FUSE: install the package fuse3`), the folder busy, the program not found.
- `fridrive-drive`: connects to the Agent's socket, mounts read-only with `AutoUnmount`, `FSName=fridrive`, default permissions for the user only. `lookup`, `getattr`, `readdir` come from `drive_children` and `drive_item`, with entry and attribute lifetimes of 1 s; inode numbers are given in order as ids are first seen and kept while mounted. Files are mode 0444, folders 0555, owned by the user, times from `modified_ms`. `open` calls `drive_open` and waits; `read` calls `drive_read`; `release` calls `drive_close`. An interrupted `open` cancels the operation. Any failure is `EIO`, except not found (`ENOENT`) and a cancel (`EINTR`). When the socket closes, the program exits, which unmounts.
- Programs that open every file on their own would download the whole Library. An `open` of a File not downloaded is refused with `EACCES` when the calling program's name (`/proc/<pid>/comm`) is in a list in the crate: at first `tumblerd`, `gdk-pixbuf-thum`, `totem-video-thu`, `evince-thumbnai`, `ffmpegthumbnail`, `baloo_file`, `baloo_file_extr`, `tracker-miner-f`, `tracker-extract`, `localsearch-3`, `updatedb`, `plocate-updated`, `recollindex` (C7 corrects it). Files already downloaded open for anyone.
- The folder Source never looks below the Drive's folder, as it never looks below `<home>`, and `add` of a folder inside it is refused (`Reason::InsideTheDrive`). Test: with the Drive on, `add` of the folder around it records nothing below it.

**`fri` wording.**

```
  drive [on [<folder>] | off]
                 show the Library as a folder in your file manager (by default
                 ~/FriDrive): every File is listed, and one that is not on
                 this Device is downloaded when it is opened. Without on or
                 off, says whether the Drive is on and where. On a Mac, turn
                 the Drive on in the FriDrive app
```

- On: `The Drive is on at <folder>. Files not on this Device are downloaded when opened.`
- Off: `The Drive is off. Nothing was removed; Files downloaded stay downloaded.`
- State: `The Drive is on at <folder>.` / `The Drive is on at <folder>, but is not running: <why>.` / `The Drive is off.`
- On a Mac, `fri drive on`: `On a Mac the Drive is turned on in the FriDrive app.` (until DR8, `The Drive is not built for the Mac yet.`)

**Edge cases.** The Agent killed: the kernel ends the mount when the program's connection goes (`AutoUnmount`); a mount left by a crash of both is unmounted at the next start (`fusermount3 -u`) before mounting. The folder not empty at start: not mounted, `why` says so, nothing in it is touched. Two Agents of two homes: each has its own setting and folder. `df`: sizes reported as 0. A file manager does not see changes by itself (FUSE sends no notices for them); after the 1 s lifetimes a reload shows them.

**Tests.** Agent, through the socket, with a fake `fridrive-drive` script: turned on, started, started again after it exits, stopped with the Agent, the folder refusals. The crate's file system logic is tested without mounting, by calling its `Filesystem` methods' inner functions against a real Agent over the socket. One test mounts for real when `/dev/fuse` and `fusermount3` are there (CI on Linux installs `fuse3`; skipped with a printed line otherwise): `ls`, `cat` of a File held, `cat` of a Placeholder with the other Agent awake, a write refused with `EROFS`, the mount gone after the Agent stops. `fri`: the wording.

**ADR.** Amend ticket DR1's ADR: R10 for Linux, the list of refused programs and why.

**Glossary.** None.

**Out of scope.** Writes (DR9). Starting at login (the Agent's service already does). The app (DR11).

**Acceptance.**

- [ ] `fri drive on` shows the whole Library under `~/FriDrive` in a file manager, read-only
- [ ] Opening a Placeholder there downloads it and shows its contents
- [ ] A thumbnailer does not download Files
- [ ] With the Agent stopped the folder is empty and takes no writes; started again, the Drive is back

---

## DR4: Remove download and Pins (`fri pin`, `fri remove-download`)

**Problem.** A File downloaded to a Device stays in its Vault for good; nothing frees it, and nothing keeps one downloaded as it changes elsewhere. ADR 0017, which other ADRs cite for Remove download, was never written.

**Where.** `drive.rs`, `drive.sqlite`; `crates/planner/src/lib.rs` (`released`, `Rule::helps`) and the Mover's release of a kept Copy as the model; `forget.rs` and ADR 0025 for the space; Catalog `CopyLost`; protocol; `fri`.

**Decided behaviour.**

- `remove_download { id }` for a File: lets go this Vault's Copy of each of its Versions. Refused, with a `Reason` each: `held_here` (this Device holds the File on its disk: its Vault's Copy is the Copy of its own file), `rule_needs_it` (without this Vault's Copy some Version of it would be short of the Rule, counted as the Planner's `released` counts, only Copies that count), `open_now` (a handle or a staging file is open), `pinned`. Done: `CopyLost` is recorded for this Vault for each Version, the Vault forgets them (ADR 0025), and the File is a Placeholder here.
- For a folder: every File below it; the reply counts `{ removed, bytes, kept: [{ reason, count }] }` and nothing fails as a whole.
- `pin { id }` and `unpin { id }`: a row in `drive.sqlite` for a File id, or for a folder's path. A pinned File not downloaded is downloaded now; when a pinned File gets a newer Version from another Device, or a File appears below a pinned folder, it is downloaded, one at a time, tried again with `backoff.rs` while nobody reachable holds it. `pin` answers at once with how many Files are to download; `drive_item` shows `pinned`. Unpinning removes nothing.
- A Device that holds a File needs no Pin for it; `pin` there is accepted and changes nothing.

**`fri` wording.**

```
  pin <path> | unpin <path>
                 keep a File, or every File below a folder, downloaded on this
                 Device, also as it changes on other Devices; unpin stops that
                 and removes nothing
  remove-download <path>
                 free the space a downloaded File, or every one below a folder,
                 takes on this Device. It stays in the Library and is
                 downloaded again when opened. Refused for a File that lives
                 on this Device, and for one the Rule needs this Device's Copy
                 of
```

- `Pinned <path>; <n> Files to download.` / `Unpinned <path>.`
- `Removed the download of <n> Files, <size> freed.` then, per reason kept: `<n> kept: they live on this Device.` / `<n> kept: the Rule needs this Device's Copy; add a Store or wait for their Copies elsewhere.` / `<n> kept: open now.` / `<n> kept: pinned; unpin first.`

**Edge cases.** A Copy kept as a last resort (ADR 0022) is `rule_needs_it`. A File whose only other Copy waits and does not count yet (#197): `rule_needs_it`. Remove download then an open: downloaded again. A pinned folder renamed on another Device: the Pin is on the old path and no longer matches; said in the ADR as a known limit.

**Tests.** Agent, two Devices and a Store: a download removed frees the Vault's bytes and the File is a Placeholder; refused while the Rule needs it and allowed once the Store's Copy counts; refused on the holder; a pinned Placeholder is downloaded, and again after an edit on the other Device; unpin leaves it; a folder's counts. `fri`: wording.

**ADR to write.** ADR 0017, under that number: "Remove download frees one Device, and a Pin keeps a File there": R9, the refusals, why neither is synced, and that FriDrive frees nothing on its own yet.

**Glossary.** **Pin**: add "set per **Device**, and not shared with the others". New entry under Files: **Remove download**: "Freeing the space a downloaded **File** takes on one **Device**; it becomes a **Placeholder** there and stays in the **Library**. _Avoid_: evict, offload, free up".

**Out of scope.** Freeing on FriDrive's own initiative. The app (DR11).

**Acceptance.**

- [ ] `fri remove-download` frees space only when no Rule is left short by it, and says why it kept what it kept
- [ ] A pinned File is downloaded and stays at its newest Version
- [ ] ADR 0017 exists

---

## DR5: An edit saved in the Drive becomes a Version and reaches the Devices that hold the File

**Problem.** A Version is recorded only by the watcher of the Device that has the file on disk. A Drive on another Device cannot save, and a Version another Device recorded is never written over the file on the Device that holds it, so "edits anywhere write back to the original location" (spec) does not hold.

**Where.** `drive.rs`; `folders.rs` (the thread that owns the Vault and the notes, `restore` and what it guarantees, `QUIET`, `excluded_file`); `get.rs` for the download; Catalog `VersionAdded`, `held_by`; protocol. Tests: `crates/agent/tests/drive.rs`, `restore.rs` and `same_path.rs` as models.

**Decided behaviour.**

- `drive_stage { id, truncate }` gives `{ handle, path }`: a file in `<drive folder>/staging/`, mode 0600, holding the File's newest Version (downloaded first if needed), or empty with `truncate`. Refused when the item is not `writable`. A second stage of the same File from the same connection gives the same handle. `drive_discard { handle }` removes it. A staging file whose connection closed is removed.
- `drive_commit { handle }` gives the item. The staged bytes equal to the Version it started from: nothing is recorded. Otherwise:
  - on a Device that holds the File: the bytes are written over the file on disk the way `restore` writes (what is there is recorded first if it is not a Version yet, the new file is put in place whole, permissions kept), and recorded as the File's next Version at once;
  - elsewhere: written into this Vault under the File's key and recorded as `VersionAdded` at the File's path, with this Vault's Copy, as the watcher records a save. The File is then downloaded here at that Version.
  - `modified_ms` is the time of the commit.
- From this ticket on `writable` is true for a file unless R1 or R6 says otherwise; folders stay not writable until DR6.
- **Holders follow the Catalog** (R5; what already differed when this ticket first ran is left alone, see Arjun's Library below), in the watcher's thread, after each Catalog change and at start, for each File this Device holds whose newest Version is not the one its note has on disk and was recorded by another Device:
  1. Look at the file on disk. Changed since the note (size, times, then contents if in doubt): record it as a Version, as the watcher would. It is now the newest; stop.
  2. Make sure this Vault holds the newest Version, downloading it as `get` does. Not possible now: try again with `backoff.rs`; until then the disk stays as it is, and `status` counts the File under a new line (`waiting to be written here`).
  3. Write it over the file as `restore` writes, and note it. The watcher sees its own write and records nothing, as after a `restore`.
- A holder never writes onto another volume than the one it saw the File on, nor into a folder that is missing (the rules `restore` has). A File in a git repo never reaches step 2: no other Device can save it.
- Two Devices that both hold a File (they joined it as identical, ADR 0011) each follow these steps, so an edit on one is written on the other.

**Edge cases.** An edit on the holder and one in a Drive elsewhere while apart: both are Versions; the one the Catalog orders last is on the holder's disk in the end (R7), by step 1 or step 3. The file open in an editor on the holder when step 3 replaces it: the editor has the old contents, and its next save is a new Version, the newest. The holder stops watching the folder (closed-beta ticket): it holds nothing there and writes nothing. The File moved or trashed meanwhile: DR6. A staging file larger than the room left: the commit is refused with the room check's reason and the staging file is kept until discarded.

**Tests.** Stage, write, commit on a Device that does not hold the File: a new Version, by that Device, the same bytes on `get` anywhere. The holder writes it over its file, with no further Version recorded. A commit with unchanged bytes records nothing. The holder edited too, before syncing: both Versions exist and no bytes of either are lost; the disk ends at the Catalog's newest. The holder cannot download yet: the disk is untouched, the count shows, and the write comes when the other Device is back. Commit on the holder itself goes to the disk file. A git repo's File is refused elsewhere. The Agent killed between stage and commit: nothing recorded, the staging file gone at start.

**Arjun's Library.** A holder acts only on a change to a File that it takes in after this ticket first ran on this Device. At that first start it notes in `drive.sqlite` every File it holds whose newest Version, Trash state or path already differs from its disk; those stay as they are until a later change to that File arrives, and `fri status` counts them. A path the Catalog gave by itself (ADR 0011: `(conflict)`, `(<Device>)`) is never applied to a disk. Tests: a Library where a Device joined a File as identical and another Device then changed, trashed or moved it, before this ticket ran here: the first start leaves that Device's file as it is; a later change to the File is followed.

**ADR to write.** "A save in the Drive is a Version, and a Device that holds a File follows the Catalog": R5 and R7, the three steps, and how this adds to ADR 0011 (which until now had FriDrive write to a user's disk only on `restore`). It names the closed-beta format number, raised as that ticket rules for a change in what existing records do.

**Glossary.** **Placeholder**: no change. **File**: no change.

**Out of scope.** Delete, rename, new Files (DR6). Merging text.

**Acceptance.**

- [ ] A save through `drive_stage` and `drive_commit` is a Version every Device sees
- [ ] The Device that holds the File has the new contents on its disk, once it can download them
- [ ] No save on either side is ever lost: each is a Version
- [ ] Nothing is written to a user's disk where `restore` would refuse to write

---

## DR6: Delete to the Trash everywhere, rename and move, new Files and folders

**Problem.** A File goes to the Trash only when the watcher of its holder sees it deleted, is renamed only there, and is made only there.

**Where.** `drive.rs`, `drive.sqlite`; `folders.rs` (holders, `excluded_file` or what the closed-beta exclusions ticket made of it, `QUIET`); Catalog `FileTrashed`, `FilePutBack`, `FileMoved`, `FileAdded`; protocol.

**Decided behaviour.**

- `drive_delete { id }`: a file: `FileTrashed`. A folder: every File below it, in one `record`. Refused when not `writable`.
- `drive_move { id, parent, name }`:
  - a file to a name where nothing is: `FileMoved`;
  - a file onto the name of another file: that File takes the moved File's newest contents as its next Version (as a save, DR5), and the moved File goes to the Trash. So a name keeps its File and its history when a program saves through a temporary file and renames it over, as the watcher already decides for a disk ("a path stays that File's");
  - a folder to a name where nothing is: every File below it `FileMoved`, in one `record`; onto an existing folder: refused, `Reason::Exists`.
  - A name must be one path component, not empty, not `.` or `..`; refused otherwise (`bad_name`). A move into or out of a git repo that this Device does not hold is refused.
- `drive_make_folder { parent, name }`: a row in `drive.sqlite`; the folder is listed on this Device only, until a File is recorded below it, and is forgotten when removed while empty or after 30 days empty.
- New Files: `drive_stage { parent, name }` mints a File id and gives a staging file; `drive_commit` keeps it. A new File is **not settled** at first: it is in `drive.sqlite` and the staging folder only, listed on this Device with its id, and recorded in the Catalog (`FileAdded`, `VersionAdded`, this Vault's Copy) once it has been closed, under one name, for 2 seconds. Moved over another file before that, its contents become that File's next Version and it is never recorded. Deleted before that, it is gone. A name the exclusions list leaves out (`.DS_Store`, `~$…`, `….tmp`) never settles: it lives on this Device's Drive until deleted. Not settled Files survive an Agent restart and settle after it.
- A new File is a File of the Library with no file on any Device's disk outside the Drive: it is downloaded where it was made, a Placeholder elsewhere, and its Copies are placed by the Rule (decision B2).
- **Holders follow the Catalog**, added to DR5's steps:
  - a File this Device holds went to the Trash, by another Device or by this Device's Drive: if the file on disk is still the Version noted, and the Vault reads that Version whole, the file is removed from disk, and folders this leaves empty below the watched folder are removed; if it changed, it is recorded, which puts the File back (as the watcher decides today). The note says FriDrive removed it;
  - a File so removed is put back (`FilePutBack`): its newest Version is written at its path again, by DR5's steps 2 and 3. If another File is at the path, the file is written beside it as `name (put back).ext` and `FileMoved` is recorded;
  - a File this Device holds was moved: when the new path is inside the same watched folder, on the same volume, and nothing is there, the file is renamed on disk and the note follows; otherwise the disk is left as it is, and the File goes on being held at its old place on disk, which ADR 0011 already allows;
  - inside a folder its holder skips (closed-beta ticket 07) nothing is ever removed or renamed on disk.
- From this ticket on a folder is `writable` unless R6 forbids.

**Edge cases.** Delete of a File with a staging file open: the staging file is discarded. A folder delete while a File below it changes on another Device: the Files trashed are those there when it was recorded; a later one stays, and so does its folder. Rename differing only in case: a move like any other. The holder offline for a month: it removes or renames when it syncs; an edit it made meanwhile is recorded first and puts the File back. A trashed File's Copy in the holder's Vault stays, so nothing is lost while the Trash holds it (the Trash does not empty yet; when a later ticket makes it empty after 30 days, that ticket must keep this true).

**Tests.** Delete in a Drive on one Device: in the Trash on both, gone from the holder's disk, put back by `restore` and by `FilePutBack` written again. The holder's file changed before it heard: not removed, the File is back with the new contents. Folder delete and folder move with many Files apply whole. Move over a file: the target keeps its id and history and gains a Version; the source is in the Trash. A new File saved through a temporary name and renamed within 2 seconds leaves one File and no trace of the temporary one in the Catalog. An excluded name is never in the Catalog. A not settled File survives a restart. The holder renames on disk inside its watched folder and leaves the disk alone otherwise. A git repo elsewhere refuses all three.

**Arjun's Library.** A holder acts only on a change to a File that it takes in after this ticket first ran on this Device. At that first start it notes in `drive.sqlite` every File it holds whose newest Version, Trash state or path already differs from its disk; those stay as they are until a later change to that File arrives, and `fri status` counts them. A path the Catalog gave by itself (ADR 0011: `(conflict)`, `(<Device>)`) is never applied to a disk. The note DR5 made at its first start is used; what already differed when this ticket first ran is added to it. Tests as DR5's, for a File trashed and a File moved before this ticket ran here.

**ADR to write.** Amend DR5's ADR with the holder's three further rules and the settle time. It states plainly that a delete in the Drive removes a file from a user's own folder on its holder (spec decision 21), and what guards it.

**Glossary.** **Trash**: no change.

**Out of scope.** Emptying the Trash. Writing new Files into a watched folder somewhere (B2).

**Acceptance.**

- [ ] A delete in the Drive puts the File in the Trash on every Device and removes it from its holder's disk, unless it changed there
- [ ] A rename keeps the File's identity and history, also when a program saves by renaming a temporary file over it
- [ ] Temporary files of a save never reach the Catalog
- [ ] Every file removed from a disk is restorable from the Trash

---

## DR7: Spike on a Mac: a File Provider extension that reaches the Agent

**Problem.** C1 to C6 are not verified, the implementer has no Mac, and DR8 and DR10 cost a lot if one of them is false.

**What the implementer delivers.** In `app/macos`, a second target `FriDriveFileProvider` (an app extension, sandboxed, with the app group) holding the smallest replicated extension: it connects to a Unix socket at `<group container>/agent.sock`, sends `hello` and `drive_children` for the root, lists what comes back, and fetches one file through `drive_fetch`. In the Runner, one native call the Flutter side can make to add and remove the domain. A page `docs/spikes/file-provider.md` with the steps for Arjun and a table for C1 to C6. The team id and the group id come from build settings (`FRIDRIVE_TEAM_ID`), never from the source; with none set the app builds without the extension, as it does today, so CI and every contributor still build. CI's Mac job compiles the extension unsigned.

**What Arjun does** (the page lists them): creates the Developer account; builds signed with Developer ID and notarises; runs the Agent with DR1 and DR2 merged and the Drive's exchange folder set to the group container; then fills the table: does the domain appear in Finder (C1), does the Agent listen in the container without a prompt on macOS 15 and which signature that took (C2), kill the extension and open the Drive again (C3), save from four apps and note the calls logged (C4), use Remove Download and Keep Downloaded and note the calls and the macOS version (C5), two names differing by case and a non-UTF-8 name (C6).

**Outcome.** The filled table is committed, and an ADR "The Mac Drive is a sandboxed File Provider extension that reaches the Agent through the app group" is written from it: the ids, the signatures, the oldest macOS, and each C as found. It names what it adds to ADR 0002 (a second socket) and to ADR 0030 point 1 (the app group). If C1 or C2 fails, the ADR says what does work (the fallback to weigh: the extension talks to the app, which talks to the Agent) and DR8 is re-planned before it starts.

**Acceptance.**

- [ ] The app builds with and without a team id, and CI compiles the extension
- [ ] Arjun's results are in `docs/spikes/file-provider.md`
- [ ] The ADR settles C1 to C6

---

## DR8: Mac: the Drive in Finder, read-only

**Problem.** Nothing shows the Library in Finder.

**Where.** `app/macos/FriDriveFileProvider/` (Swift), `app/macos/Runner` (the native call, entitlements), `app/macos/Runner.xcodeproj`. Agent: `drive.rs` and `main.rs` (the second socket, `drive_set` with `exchange`). The release workflow the closed-beta packaging ticket made. DR7's ADR holds where it differs from this text.

**Decided behaviour.**

- The app turns the Drive on: it asks the system for the group container, calls `drive_set { on: true, exchange: <container> }`, then adds one domain, identifier the Library's id, display name `FriDrive`. Turning off removes the domain and calls `drive_set { on: false }`. A Library left or replaced: the old domain is removed. The app passes the domain's folder as the system gives it (`getUserVisibleURL`) in `drive_set { visible }`; the folder Source skips it as it skips the Drive's folder on Linux (DR3).
- The Agent, while on with an `exchange`: listens on `<exchange>/agent.sock` (R8), also after a restart; a path too long for a socket is refused in `drive_set` with the limit named.
- The extension (replicated): a small JSON-RPC client over the socket, one connection, opened again when it closes. `item(for:)` is `drive_item`; the enumerator of a folder is `drive_children`, page by page, its sync anchor the reply's `anchor`; `enumerateChanges` is `drive_changes`, and `AnchorExpired` is answered as an expired sync anchor; the working set enumerator is the same change feed. `fetchContents` is `drive_fetch`: its progress from the operation's events, a cancel passed on, the file at `path` handed to the system. The item's content version is the Version id, its metadata version a hash of name, parent and `writable`. Capabilities: reading only. Create, modify and delete answer that the item cannot be written.
- At start, and whenever the Agent says the Catalog changed (the extension subscribes to events on its connection), the extension signals the working set.
- The Agent not reachable: every call answers "server unreachable"; the system tries again.
- Not valid UTF-8 names, and names differing only by case: as DR7's ADR found.
- Signing: the extension and the app with the team's Developer ID, the Agent as DR7's ADR found, all in the release workflow; the team id is a secret of the workflow.
- The Swift side holds no rule of FriDrive's: a test in `crates/agent/tests` reads the Swift source and fails when it names a method or a reason the protocol does not have, as the Dart names test does.

**Wording in the app** (the minimum here; the full section is DR11): a switch "Show the Library in Finder", and under it, on: "FriDrive is under Locations in Finder. Files not on this Mac are downloaded when opened." Off: "Off. Nothing is removed from the Library."

**Tests.** Agent, through the second socket in a temporary folder: only the calls of R8 answer there; `drive_set` persists and the socket is back after a restart; a long path is refused. The names test. The Mac CI job compiles the extension and runs its unit tests of the JSON decoding against replies recorded from the Agent's own tests. Behaviour in Finder is Arjun's manual check M4.

**ADR.** Amend DR7's ADR with what was built.

**Out of scope.** Writes, Remove Download, Keep Downloaded (DR10). Thumbnails. The Mac App Store.

**Acceptance.**

- [ ] With the Drive on, Finder lists the whole Library under Locations
- [ ] Opening a Placeholder downloads it, with Finder's own progress, and it opens
- [ ] A change on another Device shows in Finder without a restart
- [ ] With the Agent stopped Finder still lists, and a download waits and then goes through
- [ ] A signed, notarised build from the release workflow does all of this on a Mac that never built FriDrive

---

## DR9: Linux: the Drive takes writes

**Problem.** DR3's mount is read-only.

**Where.** `crates/drive`. No Agent change beyond what DR5 and DR6 gave.

**Decided behaviour.** The mount is read-write. `create` and an `open` for writing call `drive_stage` and open the staging file; `write`, `read`, `truncate`, `fsync` act on that file; the last `release` calls `drive_commit` (or `drive_discard` when nothing was written). `unlink` and `rmdir` are `drive_delete` (`rmdir` of a folder with Files in it: `ENOTEMPTY`, as file managers delete the contents first). `rename` is `drive_move`; with `RENAME_NOREPLACE` and a target there: `EEXIST`; with `RENAME_EXCHANGE`: `EINVAL`. `mkdir` is `drive_make_folder`. `setattr` of size is a stage, truncate and commit; of times and modes: accepted and ignored. An item not `writable`: `EACCES` for a file, `EPERM` for a folder change, and its mode shows no write bit. Links, device files, extended attributes: `ENOTSUP`. `statfs` reports the room of the disk the home is on.

**Edge cases.** A program that writes, closes and reopens many times a second: each close with changed bytes is a Version (as each quiet save is for the watcher). Two programs writing one File: they share the staging file. A `cp -r` of a large folder into the Drive: each File settles and is recorded; the Vault's room is checked at each commit and a refusal is `ENOSPC`.

**Tests.** Without mounting, as DR3. Mounted, where FUSE is there: `echo > new`, edit in place, save through a temporary file and `mv` over, `rm`, `mkdir` and `mv` of a folder, each checked in the Agent's `files` and `versions` on a second Device; a git repo of the other Device refuses with `EACCES`.

**ADR.** None. **Glossary.** None.

**Acceptance.**

- [ ] Saving, renaming and deleting in a Linux file manager do what DR5 and DR6 decide
- [ ] An editor's save through a temporary file leaves one File with one more Version

---

## DR10: Mac: the Drive takes writes, Remove Download and Keep Downloaded

**Problem.** DR8's Drive is read-only, and Finder's own "Remove Download" frees the system's file while the Vault's Copy stays.

**Where.** `app/macos/FriDriveFileProvider/`. Agent: `drive.rs` (one new call). DR7's ADR for C4 and C5.

**Decided behaviour.**

- Capabilities follow `writable`. `createItem` of a folder is `drive_make_folder`; of a file: `drive_stage { parent, name }`, the system's contents copied into the staging file, `drive_commit`. `modifyItem`: new contents are a stage, copy and commit on the item; a new name or parent is `drive_move`; both in the order contents, then move. `deleteItem` is `drive_delete`. The system's own trash is not offered (no trashing capability), so a delete in Finder goes to FriDrive's Trash at once, and Finder asks as it does for a delete that cannot be undone there; the app's text says where to find the File again.
- A refusal by the Agent is answered with the matching File Provider error: not writable, name taken, no room, not reachable.
- `drive_downloaded { ids, whole }`: the extension tells the Agent which Files the system holds downloaded (the materialised set, in pages, `whole` on the last) whenever the system says the set changed. For each File the system no longer holds and that is not pinned, the Agent does `remove_download`'s work, with its refusals kept silent; so "Remove Download" in Finder frees the Vault too when the Rule allows.
- A Pin is shown to the system as "keep downloaded" and Finder's "Keep Downloaded" sets a Pin (`pin`, `unpin`), on the macOS versions DR7's ADR found; on older ones Pins are set in the app or by `fri pin`.

**Edge cases.** The same save arriving as a new item and a delete (if C4 found an app that does so): covered by DR6's rule for a move over a name only when it arrives as a rename; otherwise the File's identity changes, which the ADR lists per app. A File the system evicted on its own for space: treated as Remove Download.

**Tests.** Agent: `drive_downloaded` frees what it may and keeps what the Rule needs. The names test. Swift unit tests of the mapping from errors and capabilities. Behaviour is Arjun's manual check M5.

**ADR.** Amend DR7's ADR and ADR 0017 (the Mac's two Finder commands).

**Acceptance.**

- [ ] Saving, renaming and deleting in Finder do what DR5 and DR6 decide
- [ ] "Remove Download" in Finder frees the File's space on the Mac when the Rule allows
- [ ] A pinned File stays downloaded

---

## DR11: The app: the Drive's state, turning it on, Pin and Remove download on a File

**Problem.** The app does not know the Drive.

**Where.** `app/lib/window` (a Drive part in the Devices screen, beside this Device; `history.dart` and `file_parts.dart` for a File's actions), `app/lib/agent`, the names test. The app says "copies" and "this Mac" or "this computer", as it does today.

**Decided behaviour.**

- This Device's card gains "In your file manager": Linux: a switch "Show the Library as a folder", the folder's path with "Open", and when not running the Agent's `why` in plain words (for the missing helper: "The Drive needs FUSE. Install the package fuse3, then turn this on again."). Mac: DR8's switch and words.
- A File's screen gains, when the File does not live on this Device: "Keep on this Mac" / "Keep on this computer" (a Pin; shows "Kept on this Mac" with "Stop keeping"), and "Remove download" when downloaded, with the Agent's refusal in words: "The Rule needs this copy. Add a place for copies, or wait until its other copies are made." / "Open now." A folder in Search offers the same two, with the counts of DR4.
- After a delete made in a Drive, the History screen of the File shows it in the Trash with "Put back", as today.
- Loading, failed and "the Agent is not running" states as every screen has; keyboard use.

**Tests.** `app/test/window` against the app's fake Agent: the switch turns the Drive on and shows `why`; Pin and Remove download call the Agent and show each refusal; the names test.

**ADR.** None. **Glossary.** None.

**Acceptance.**

- [ ] The Drive can be turned on and off from the app on both systems, and a failure says what to do
- [ ] A File can be pinned and its download removed from the app

---

## Decisions only Arjun can take

Each has a default; work goes on with the default until he says otherwise.

| # | Decision | Default |
|---|---|---|
| B1 | What the top of the Drive shows | The Library's paths as they are (`home/ana/…`, `Users/ana/…`). A browse by Device needs the Catalog to record watched folders, a new kind of record: later. |
| B2 | Where a File made in the Drive lives | In the Library only: downloaded where it was made, placed by the Rule, a Placeholder elsewhere. Not written into a folder some Device watches. |
| B3 | A delete in the Drive removes the file from its holder's own folder | Yes, as spec decision 21 says, with DR6's guards. The other choice: Trash in the Library only, the file stays on the holder's disk, which then puts the File back at its next save. This also holds when the File went to the Trash because another Device that holds it lost its own file. |
| B4 | Git repos read-only on other Devices, with no override | Yes for the beta. |
| B5 | The Linux folder | `~/FriDrive`. |
| B6 | The Apple Developer account, team id, app group `<TEAMID>.org.fridrive`, extension id `org.fridrive.app.FileProvider` | As named; Arjun creates the account and puts the team id and signing secrets in the release workflow. |
| B7 | Pins and Remove download per Device, not synced; nothing freed on FriDrive's own initiative | Yes. |
| B8 | Linux: refuse thumbnailers and indexers opening Files not downloaded | Yes, by the list of DR3. |
| B9 | Space on a Mac: a downloaded File is in the Vault, encrypted, and once more in the system's Drive folder, in the clear | Accepted for the beta, as a watched folder already costs its size twice. Said in the getting-started guide. |
| B10 | The oldest macOS the Drive supports | What DR7 finds; the app stays at macOS 12 and hides the Drive below that. |

## Spec parts this plan could not carry out as written

- **"Edits anywhere write back to the original location"** has no meaning for a File made in a Drive, or moved to another folder, because the Catalog does not know which Device watches which folder. This plan writes back edits, deletes and renames of Files a Device already holds, and leaves new Files in the Library only (B2).
- **"Browsable by device"**: for the same reason (B1).
- **"Newest version becomes the main file, the other is kept as a named version"**: Versions have no names. The other edit is kept as a Version in the File's history.
- **"Recent and pinned files stay local (smart pins)"**: only Pins. FriDrive frees nothing on its own yet.
- **A git repo "read-only on other devices unless overridden per repo"**: no override.

## Manual checks for Arjun (a real Mac, a real Linux desktop; none is run by a test)

- M1. Linux, GNOME and KDE: `fri drive on`; browse a Library of some thousand Files; open a document, a photo and a video that are Placeholders; stop the Agent (the folder is empty), start it (the Drive is back).
- M2. Linux: open a folder of 200 photos that are Placeholders in Nautilus and in Dolphin, and watch `fri status` for downloads nobody asked for. Write down the names of the programs that tried (`journalctl --user -u fridrive-agent` names each refusal). (C7)
- M3. Linux, after DR9: edit and save from LibreOffice, gedit, vim and a browser download into the Drive; each leaves one File, one more Version, and nothing else in `fri files`.
- M4. Mac, after DR8, with the signed build on a Mac that never built FriDrive: turn the Drive on; Finder lists the Library; open Placeholders; Quick Look; change a File on Linux and see Finder follow; stop the Agent and browse; restart the Mac.
- M5. Mac, after DR10: save from TextEdit, Pages, Preview and Word; rename and delete in Finder; "Remove Download" and see the Vault shrink; "Keep Downloaded"; delete a File on the Mac that lives on Linux and see it gone from the Linux folder and in the Trash; put it back.
- M6. Both: edit one File on the two Devices while one is offline; connect; both edits are in History and the newer is on disk.
- M7. Both: a git repo on Linux is browsable and read-only in Finder, and `git status` on Linux is clean after browsing it there.
- M8. A 20 GB video: open it from the other Device's Drive; note the wait, the progress shown, and the disk used on each system (B9).
