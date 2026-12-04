# Catalog: technical brief for interface design

FriDrive is a Rust program (the **Agent**, one per **Device**) that makes all of one person's devices act as one **Library**. Read first:

- Vocabulary for module design: the `codebase-design` skill (SKILL.md and DEEPENING.md) from github.com/mattpocock/skills. Use its terms exactly: module, interface, implementation, depth, seam, adapter, leverage, locality.
- Domain vocabulary: `GLOSSARY.md`. Name things with these terms.
- Decisions already made: `docs/adr/*.md`.
- Product spec (summary): one Library per person; Files have stable IDs, never paths; a Version is an immutable list of BLAKE3 chunk hashes plus metadata (name, dates, tags, OCR text ref); Copies are Versions held encrypted in a Store; Rules per Category (min copies, offsite, version retention); Spaces (sharing, data model only in v1); 30-day Undo window for every automatic action; Trash 30 days; Review queue; Filing (category, sender, date, subject, confidence); duplicate Outcomes (identical, same content, different, unprovable).

## The module

The **Catalog** is the Library's index on one Device. It lives inside the Agent and is the single owner of the local SQLite database.

What sits behind its seam:

- Every record of the Library: Files, Versions, Copies (one per Version per Store), Rules, Categories, Devices, Spaces and Members, tags, Filings, Outcomes and Review questions, Trash, Jobs with leases, the history needed for the Undo window.
- Sync: every change is a signed op (record, field, value, hybrid logical clock, device). Newest change wins per field; tags and Space membership are add-wins sets. Ops from other Devices arrive through Links and must merge to the same state on every Device regardless of order or duplication.
- Search: full-text over names and OCR text (SQLite FTS5 is available), and nearest-neighbour over embeddings.
- Candidate discovery for duplicates: same content hash, same text hash, perceptual hash within a distance.
- Change notification: other parts react to changes (the Planner reruns, the app's UI updates via JSON-RPC push).

## Who calls it

Sources (a file was seen or changed), Vault (a Version was written), Mover (a Copy now exists / was deleted), Planner (reads a consistent snapshot to compute moves), Filer (writes a Filing), Prover (writes an Outcome), Link (exchanges ops with another Device), the JSON-RPC server (queries and user edits from the app and `fri`), Job runners (claim, renew, finish a lease), Undo (reverse an automatic action).

## Dependencies and their categories (see DEEPENING.md)

- SQLite: local-substitutable (in-memory SQLite in tests). Internal seam only.
- Clock: in-process; inject for tests.
- Device signing key: in-process; provided at open.
- Links and Stores are NOT behind this seam: the Catalog produces and accepts ops; something else ships them.

## Constraints

- Millions of Files; queries the app runs while typing must feel instant.
- Offline-first; convergence is non-negotiable.
- Smallest complete interface wins over speculative flexibility (the team follows "build only what the need justifies").
- Rust. Show types and signatures as Rust.
