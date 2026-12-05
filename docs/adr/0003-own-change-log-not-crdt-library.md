# Our own change log instead of a CRDT library

The index syncs as a log of signed changes (record, field, value, hybrid logical clock) stored in SQLite: the newest change wins per field, and tags and space membership are add-wins sets. Our records are flat, so this is a few hundred lines we fully understand.

Amended by ADR 0011: an answer to a question in the Review queue is kept by the first change, not the newest, so a second Device answering unaware does not overturn it.

## Considered Options

- **cr-sqlite**: the closest fit, but no commits since about late 2024 and most work from one maintainer; too risky to own the heart of the system.
- **Automerge**: built for collaborative documents; a poor fit for millions of small file records.
