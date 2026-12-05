# The same path on two Devices: one File if identical, otherwise ask

Two Devices often have a file at the same absolute path, such as `/home/u/Documents/notes.txt`. Until now, a Device that found a file at a path where the Catalog already had a File took it for that File: an unrelated file became its next Version, the two shared one history, and the other Device saw its own File as a Placeholder.

A path now belongs to a File on a Device only once that Device has held it there. When a Device finds a file at a path where the Catalog has a File it never held, it reads the file under that File's key and compares it with the File's newest Version. If it is byte-identical, it joins that File: no new Version, and the Copy now in its Vault is recorded, so it is a Placeholder on neither Device. If it differs, it is recorded as a File of its own at the same path (`FileAddedBeside`), with its own Versions, and the Review queue asks the user whether the two are one File. Both are kept, on every Device that holds them, until the user answers; nothing waits on the answer. Each Device keeps recording a file it holds to the File it last saw there, whatever path the Catalog gives that File since.

The answers (`Answered`):

- **Same file**: the File found second joins the one there first. Their Versions become one history, the one whose file was modified last its newest Version, and the File found second is that File from then on: a change any Device records to it is recorded to the File it joined, so the Device that found it goes on saving to the one File.
- **Different files**: both stay, and the File found second is renamed `name (<Device>).ext` in the Catalog, after the first 8 digits of the key of the Device it was found on (Devices have no names yet; `fri devices` and `fri status` show them by those digits). Nothing is renamed on disk: FriDrive renames files on disk only in the Managed area.

An answer is a change in the log like any other and reaches every Device. A question is answered once: the answer kept is the earliest by clock, the order every Catalog applies changes in, and any other changes nothing. When two Devices answer before hearing of each other, every Device ends with the earlier answer, even one that had applied the later answer first and takes it back when the earlier one arrives. This amends ADR 0003, where the newest change wins per field: for an answer the earliest wins, so the Library settles on the answer given first, not on whichever Device answered last.

`fri status` says how many questions wait, `fri review` lists them, and `fri review <id> same|different` answers one.

## Considered Options

- **One File for the path, an unrelated file is its next Version**: what FriDrive did; nothing is lost, but two unrelated files share one history and each Device sees the other's contents as the File's.
- **A File's path belongs to its home Device, and every Device's file at that path is a File of its own**: never mixes files, but two copies of the same file, as after copying a folder to a new machine, would be two Files and stored twice until a Merge proves them equal.
- **Decide alone by modified time, as for edits on two Devices while offline**: the newest wins and the other is kept as a named Version; right for one File edited twice, wrong for two unrelated files.

## Consequences

Two Files can share a path in the Catalog only while the question waits: `fri files` lists both, `FileAt` gives the one there first, and `fri versions` and `fri get` give the one on this Device's disk where it holds one of them. So while the question waits, a Device that holds one of the two reaches the other by path only once it is answered, and a Device that holds neither reaches only the one there first; `fri review` shows both. After **different files**, the Device that found the File second still has it on its disk at the old path, while the Library lists it under its new name: `fri versions` and `fri get` give each File by the path the Library lists, and `fri restore` of the old path there is refused, naming the new one, rather than restoring from another history than `fri versions` shows. Renaming the file on that disk as the Library names it lines the two up. A File added or moved onto that path by a Device unaware of them moves both aside, and the question stays; answered **different files** once they no longer share a path, the File found second keeps its name. A File that joins one moved off its path meanwhile gives it its own path, so the one File is still at a path.

The File found second is written under the key of the File there first, so the comparison needs one read and a **same file** answer keeps one key. After **different files** two unrelated Files share a key; that costs nothing while one person holds every key of the Library, and needs revisiting if per-File keys are ever shared on their own, as with Spaces.

A Device recovered or joined again has no record of what it held, so it would ask again about a file it holds that was answered **different files**: the Catalog's File at that path is then the other one, which it never held. A Catalog made before this has its `files` table rebuilt once without the unique path. A file found at a path before this Device heard of the other Device's File is still a File added on each, unaware: the newer takes the path and the older moves aside as `name (conflict).ext`, as before.
