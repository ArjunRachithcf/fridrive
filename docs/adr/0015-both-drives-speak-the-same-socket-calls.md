# Both Drives are thin clients speaking the same socket calls

Status: Proposed (the FUSE process question below is Arjun's to settle)

The Drive has two implementations, File Provider on the Mac and FUSE on Linux (spec, swap points). They are written in different languages, so the swap point is not a Rust trait but a set of socket calls: both Drives speak only JSON-RPC to the Agent over the local socket (ADR 0002, ADR 0007), and a fake Drive in the Agent's tests is a socket client making the same calls. Nothing in the Agent knows which Drive is asking.

The calls, added to `fridrive-protocol` with the protocol version raised:

- `drive_list { folder }` gives the items in one Drive folder: each with a stable item id (the File id, or a folder id, see ADR 0016), name, size, modified time, Version id, and whether it is downloaded here.
- `drive_item { id }` gives one item the same way, for File Provider's `item(for:)` and FUSE's `lookup`/`getattr`.
- `drive_changes { anchor }` gives every item added, changed, moved or gone since `anchor`, and the next anchor. The anchor is opaque to the Drive; File Provider stores it as its sync anchor, FUSE keeps it in memory.
- `drive_wait { anchor, timeout_ms }` returns as soon as something changed after `anchor`, or on timeout: a long poll, so the socket stays request and reply, and the Drive signals Finder (`signalEnumerator(for:)`) or invalidates the kernel's cache (fuser's `Notifier::inval_entry` / `inval_inode`) right after.
- `drive_fetch { id, version, to }` writes that Version's contents to `to`, a path the Drive names inside its own folder, downloading it into this Device's Vault first when it is a Placeholder (as `get` does, ADR 0017). Contents never travel inside JSON lines: a line is at most 1 MB (`MAX_LINE`) and a Version can be gigabytes. File Provider hands the written file to the system from `fetchContents(for:version:request:)`; FUSE serves reads from it.
- `drive_write`, `drive_create`, `drive_move`, `drive_delete`, `drive_pin`, `drive_free` for the changes the Drive passes on (ADRs 0017 to 0019); a write names the file the Drive wrote and the Version it was based on.

## The FUSE Drive's process

Two ways to run the Linux Drive; **recommendation: a separate process** (`fri drive mount`, its own systemd user service beside the Agent's).

- **Separate process, a socket client like File Provider** (recommended): one set of calls, tested once through the socket, serves both Drives, so the Mac Drive is never the first client of a call. A hung FUSE request cannot stall the Agent's sync, and the Agent never runs with a FUSE mount inside it. The cost is one socket round trip per `lookup` and `readdir`; the FUSE process caches listings until `drive_wait` says they changed, and file reads go to the fetched file, not over the socket.
- **FUSE inside the Agent**: no socket hop, one service fewer, but the Linux Drive then reads the Catalog directly, so the two Drives share nothing that can be tested once, and ADR 0002's list of thin clients changes.

## Sources

- Apple, Replicated File Provider extension: <https://developer.apple.com/documentation/fileprovider/replicated-file-provider-extension>
- Apple, Synchronizing the File Provider Extension (working set, `signalEnumerator`, `fetchContents`): <https://developer.apple.com/documentation/fileprovider/synchronizing-the-file-provider-extension>
- fuser 0.19 (`Filesystem`, `spawn_mount`, `Notifier`): <https://docs.rs/fuser/latest/fuser/>, <https://github.com/cberner/fuser>

## Considered Options

- **Link the Rust engine into the extension (uniffi, swift-bridge)**: rejected by ADR 0002 already: two writers on one Catalog and keys in two processes.
- **Bytes over the socket in chunks (`drive_read { id, offset, len }`)**: needs no shared folder, but every read of a large file becomes many JSON lines with base64; reading from a fetched file is simpler and as fast as the disk.
- **Push notifications on the socket instead of a long poll**: ADR 0007 allows them, but none exists yet, and a long poll needs no second kind of message in either client.
