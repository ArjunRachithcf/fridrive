# Stores hold encrypted packs, not chunks or files

A Store only ever sees encrypted packs through `put`, `get`, `delete` and `list`. Small Versions are batched into packs of up to 16 MB; a large Version gets its own pack of its new chunks. The Proton Drive CLI documents whole-file transfers only and fair use favours few large objects, so per-chunk objects would be slow and per-file objects would leak file sizes and counts. The cost is that opening a small file straight from a Store fetches its whole pack; another Device over a Link is tried first.

## Packs on their way to and from Proton Drive (added 2026-12-23, #253)

The CLI reads and writes files, so each call has a folder of its own for them, removed as the call ends. These are kept in `proton-transfers/` in the Agent's home, not in the system's temporary folder. The Agent removes that whole folder as it starts, once it holds the home's lock, so what a killed Agent left goes, and nothing of an Agent that runs does: another home has its own folder and lock, and no process id has to be judged. An Agent that stops holds the lock until all it ran has ended. The home is private to its user and on the Vault's disk; an upload takes up to 64 MB there for as long as it lasts, so with that disk full nothing goes to Proton Drive either.

When the Agent stops, each running CLI is killed, through its own child handle, and none is started after. Such a call ends as `Stopped`, which says nothing of the Store: it is not shown failing nor retired, no Copy is recorded lost or put, and nothing goes to the trash for it. The next Agent takes up the Job, still claimed by its Device, and finds what an upload finished by its length and SHA-1, as for any pack already there; a Catalog Copy is put whole again. A CLI ended by a signal just before the Agent is told to stop, as systemd ends both, counts as stopped too.

A wrong file is trashed only by the put whose upload left it. So one left by an upload that finished just before a stop is not: later puts of that pack are refused as `Differs`, and its Versions go to another Store, as after a crash at that moment.
