# What the Drive shows: one folder per watched folder

Status: Accepted, 2026-12-10. Arjun chose one folder per watched folder, leaving out this Device's own folders (option 1).

The Catalog keeps a File's absolute path on the Device that saved it, such as `/Users/arjun/Documents/tax.pdf` on the Mac and `/home/arjunrachith/Documents/notes.txt` on Linux (ADR 0011). Shown as they are, the Drive would open on `Users` and `home`. Watched folders are kept per Device in `folders.sqlite`, so another Device cannot tell where a folder starts.

## Decision

- A watched folder becomes a Catalog record: `fri add` records `FolderAdded { device, path }` (removed with `FolderRemoved`), so every Device knows every Device's watched folders.
- The Drive's top level has one folder per watched folder, named after it (`Documents`). When two have the same name, each gets its Device's name after it (`Documents (Mac)`); until Devices have names, the first 8 digits of the Device key, as ADR 0011 names Files.
- Below that, the File's path relative to its watched folder. Folders inside are not Files: the Drive makes them from the paths, and an item id for a folder is its watched folder plus its relative path.
- Files in the Trash are not shown (File Provider may show them in its trash container later; spec decision 21).
- **A Device's own watched folders are left out of its Drive** (chosen): they are on its disk already, in Finder or Nautilus where they always were. Showing them too would put a second plain copy on the Mac (File Provider keeps materialised contents in its own folder) and give one File two places to be edited on the same Device.

## Considered Options

1. **Folders per watched folder, own folders left out** (chosen, above).
2. **The same, own folders shown too**, read from the original on Linux and fetched into File Provider's storage on the Mac. One complete view everywhere, at the cost of double space on the Mac for what is opened there and two paths to the same File on one Device.
3. **One folder per Device, then the path under its home** (`Mac/Documents/…`): needs no new Catalog record (strip the home prefix), but browsing by Device is what the app's views are for, and a folder moved between Devices changes place in the Drive.

## Where the Drive appears

- Mac: File Provider decides; the domain shows under Locations in Finder, stored in `~/Library/CloudStorage/`.
- Linux: `~/FriDrive` by default, set with `fri drive mount <folder>`.

## Consequences

`FolderAdded` is a new Fact, so the protocol and Catalog versions rise, and a Library made before it has no folders recorded until each Device's Agent records its watched folders on start. A File outside every recorded folder (none today) would show under a top-level `Other` folder. Both Devices watching the same absolute path (the case of ADR 0011) is one folder.
