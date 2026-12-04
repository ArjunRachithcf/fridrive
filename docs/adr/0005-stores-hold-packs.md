# Stores hold encrypted packs, not chunks or files

A Store only ever sees encrypted packs through `put`, `get`, `delete` and `list`. Small Versions are batched into packs of up to 16 MB; a large Version gets its own pack of its new chunks. The Proton Drive CLI documents whole-file transfers only and fair use favours few large objects, so per-chunk objects would be slow and per-file objects would leak file sizes and counts. The cost is that opening a small file straight from a Store fetches its whole pack; another Device over a Link is tried first.
