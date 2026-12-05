# The same path on two Devices: one File if identical, otherwise ask

Two Devices often have a file at the same absolute path, such as `/home/u/Documents/notes.txt`. Until now, a Device that found a file at a path where the Catalog already had a File took it for that File: an unrelated file became its next Version, the two shared one history, and the other Device saw its own File as a Placeholder.

A path now belongs to a File on a Device only once that Device has held it there. When a Device finds a file at a path where the Catalog has a File it never held, it reads the file under that File's key and compares it with the File's newest Version. If it is byte-identical, it joins that File: no new Version, and the Copy now in its Vault is recorded, so it is a Placeholder on neither Device. If it differs, it is recorded as a File of its own at the same path (`FileAddedBeside`), with its own Versions, and the Review queue asks the user whether the two are one File. Both are kept, on every Device that holds them, until the user answers; nothing waits on the answer. Each Device keeps recording a file it holds to the File it last saw there, whatever path the Catalog gives that File since.

The answers (`Answered`):

- **Same file**: the File found second joins the one there first. Their Versions become one history, the one whose file was modified last its newest Version, and the File found second is that File from then on: a change any Device records to it is recorded to the File it joined, so the Device that found it goes on saving to the one File.
- **Different files**: both stay, and the File found second is renamed `name (<Device>).ext` in the Catalog, after the first 8 digits of the key of the Device it was found on (Devices have no names yet; `fri devices` and `fri status` show them by those digits). Nothing is renamed on disk: FriDrive renames files on disk only in the Managed area.

An answer is a change in the log like any other and reaches every Device. A question is answered once: the first answer in the order every Catalog applies changes is the one kept, and a later one, as when two Devices answer before hearing of each other, changes nothing. This amends ADR 0003, where the newest change wins per field: for an answer the oldest wins, so a result some Device already acted on is not overturned by a second Device answering unaware.

`fri status` says how many questions wait, `fri review` lists them, and `fri review <id> same|different` answers one.

## Considered Options

- **One File for the path, an unrelated file is its next Version**: what FriDrive did; nothing is lost, but two unrelated files share one history and each Device sees the other's contents as the File's.
- **A File's path belongs to its home Device, and every Device's file at that path is a File of its own**: never mixes files, but two copies of the same file, as after copying a folder to a new machine, would be two Files and stored twice until a Merge proves them equal.
- **Decide alone by modified time, as for edits on two Devices while offline**: the newest wins and the other is kept as a named Version; right for one File edited twice, wrong for two unrelated files.

## Consequences

Two Files can share a path in the Catalog while the question waits: `FileAt` gives the one there first, and `fri files` lists both. A Catalog made before this has its `files` table rebuilt once without the unique path. A file found at a path before this Device heard of the other Device's File is still a File added on each, unaware: the newer takes the path and the older moves aside as `name (conflict).ext`, as before.
