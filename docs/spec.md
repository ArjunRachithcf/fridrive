# FriDrive specification

As of 3 Dec 2026 · Arjun Rachith

Online (canonical, with diagram): https://claude.ai/artifact/B8EKE3zdjpSPHxra1Mmwj2

FriDrive makes all of a person's devices act as one library: it indexes every file, keeps the right number of encrypted copies in the right places, removes proven duplicates, keeps history, and files paperwork automatically — without the user managing sync. Open source (MIT/Apache), Rust engine, Flutter apps; v1 targets Mac and Linux.

## Decisions

Every design question from the grilling is settled; the sections below expand each area.

| # | Area | Decision |
|---|---|---|
| 1 | Scope | Everything: documents, photos and videos, code, all user files |
| 2 | Audience | Open-source product, never monetised; dual licence MIT OR Apache-2.0 |
| 3 | Storage hub | Configurable and migration-ready: devices are peers; Proton, S3/NAS, iCloud and Google are Stores |
| 4 | Autonomy | Acts on its own; 30-day undo; weekly summary |
| 5 | Unit of data | One library per person; shared spaces created from it |
| 6 | Sharing | Spaces link to the owner's file via per-file keys; moves never break links |
| 7 | Shared deletes | Owner deletes → remove from space or hand over ownership; roles owner, editor, viewer |
| 8 | Shared durability | Stricter copy rule wins; members' devices hold copies up to a per-member limit |
| 9 | Automation | Same rules for every category; merges only when proven |
| 10 | Duplicate proof | Identical, same content in a new wrapper, provably different, or unprovable → review |
| 11 | Managed area | Pulls from inbox locations (Downloads, Desktop, scans, mail, share sheet, Paperless) plus user-added ones |
| 12 | Naming | `Category / Subcategory / Year / YYYY-MM-DD – Sender – Subject.ext`; English folders, subject in the document's language, document date |
| 13 | Paperless | Two-way, field-level sync, newest wins; Paperless is a Source and never counts as a Copy |
| 14 | Heavy jobs | Shared job queue, best available device, optional preferred worker; mobile only on charge + Wi-Fi |
| 15 | Sharing release | Data model and keys in v1; sharing features in 1.1 |
| 16 | Telemetry | Opt-in crash reports with preview; no usage statistics |
| 17 | iCloud / Google | Sources and storage targets; Linux reaches iCloud directly when possible, else via the Mac |
| 18 | Where files show | A drive in each file browser plus the app as control centre |
| 19 | Indexing scope | Everything of the user's, with editable built-in exclusions |
| 20 | Notifications | Weekly summary; immediate alerts only when data is at risk |
| 21 | Deleting | In the Drive = everywhere, 30-day trash; "Remove download" frees one device |
| 22 | Own folders | Visible and editable on every device; git repos read-only elsewhere unless overridden |
| 23 | Relays | Free public relays, one-command self-hosting, storage as mailbox fallback |
| 24 | Interfaces | Flutter everywhere, talking JSON-RPC to the local Rust Agent; small native parts |
| 25 | Apple Photos | Mirrored; proven duplicates batched into a weekly one-tap clean-up |
| 26 | Name | FriDrive (Fribourg + free), no trademark registration, repository on the author's own GitHub account, domain reserved; command `fridrive`, short `fri` |

## Architecture

(Architecture diagram: see the online spec.)

The apps only talk to the local agent; agents keep a full encrypted index on every device, reach each other peer to peer, and move encrypted packs to the Stores their rules require.

## Inside the Agent

Each Device runs one Agent that owns all state; the Flutter app, `fri`, the macOS File Provider extension and the Linux FUSE mount are thin clients speaking JSON-RPC over a local socket. Inside, seven deep modules each hide a lot behind a small interface.

| Module | Interface | What it hides |
|---|---|---|
| Catalog | `open`, `record(origin, facts)`, `read(query)`, `changes()`, `claim(kinds)`, `undo(action)`, `ops_after(frontier)`, `merge(ops)` | SQLite schema, signed change log and merge rules, full-text and embedding search, duplicate-candidate discovery (queues Prove Jobs), Job leases, Undo window, Trash expiry |
| Vault | `write(path) → Version`, `read(Version) → bytes` | Content-defined chunking, BLAKE3, per-file keys, XChaCha20 encryption, packing into packs of up to 16 MB |
| Planner | `plan(snapshot) → moves` | Every placement decision: minimum copies, offsite, pins, version thinning, Trash expiry; pure and stateless, reruns after every change |
| Mover | `run(moves)` | Carrying moves out over Stores and Links, safe to repeat, recording each finished Copy in the Catalog |
| Filer | `file(version) → Filing` | OCR, classification, sender and date extraction, naming, confidence |
| Prover | `compare(a, b) → Outcome` | Text normalisation, page renders and SSIM, photo and video fingerprints, the measured values behind each Outcome |
| Sources | report Files seen | File watching (FSEvents, inotify), Apple Photos, Paperless, mail, iCloud |

Swap points exist only where two real implementations do, plus a fake one for tests: Store (local disk, Proton CLI, rclone), Drive (File Provider, FUSE), OCR (Apple Vision, Tesseract) and Model (llama.cpp, a cloud key). Links are iroh, with a Store used as a mailbox as the fallback; the two share too little to sit behind one swap point (ADR 0014). Meaning-based search compares document embeddings directly in v1, with an index added past about 200,000 vectors.

Decisions behind this shape are recorded in the repository's `docs/adr`: only encrypted Copies count (0001), one Agent with thin clients (0002), our own change log (0003), one repository (0004), Stores hold packs (0005), Jobs are Catalog records (0006), JSON-RPC instead of flutter_rust_bridge (0007), post-quantum Links between Devices (0008).

First slice, command line only: two Devices, one watched folder, Stores on local disk and Proton, the whole path from watching to placement, with `fri status` and `fri restore`; no Drive, Filer or app until it runs unattended.

## Data model and encryption

Every file has its own key; sharing hands that key to a space, so nothing is ever re-encrypted or copied to share it.

**Entities**

- **Library:** one per person; holds all their files, devices, rules and history.
- **Space:** a shared area created from a library, with members, roles and its own rules (data model in v1, features in 1.1).
- **File:** stable file ID (UUID), never a path; content split into chunks addressed by BLAKE3 hash.
- **Version:** an immutable list of chunk hashes plus metadata (name, dates, tags, OCR text reference).
- **Device:** a peer with its own key pair, capabilities (CPU, GPU, battery, storage) and storage limit for shared files.
- **Store****:** a place encrypted packs are kept (device disk, Proton, S3/NAS, iCloud folder, Google Drive); a Source is where originals are read from (folders, Apple Photos, Paperless, mail, iCloud).
- **Rule:** per category or space — minimum copies, kinds of media (Device disk, external disk, cloud), how many offsite, pins, retention, protected or not.

**Keys**

1. Library root key, never leaves devices unencrypted.
2. Per-file content key, wrapped by the library key.
3. Space key: a file shared into a space gets its content key wrapped by the space key too.
4. Removing a member rotates the space key and re-wraps the affected file keys; the content itself is not re-encrypted.
5. Chunks are encrypted before leaving a device (XChaCha20-Poly1305); Stores and relays only ever see ciphertext.

**Index**

- Each device holds the full index in local SQLite; changes replicate as signed operations in FriDrive's own change log (newest wins per field, add-wins for tags and members), so devices work offline and merge without conflicts.
- Index entries (names, tags, OCR text, embeddings) are encrypted on the wire and at rest on Stores.

**Devices and recovery**

- A new device joins only when an existing device approves it (QR code or short code).
- A 24-word recovery phrase, printed at setup, restores the library if every device is lost.
- Losing the phrase and all devices means the data is unrecoverable — stated plainly at setup.

## Sync, placement and storage

The user sets rules once; the agents move encrypted packs between devices and Stores until every rule is met.

**Connectivity**

- Peer-to-peer between devices (iroh): direct on the same network, hole-punched or relayed when away.
- Default relays: the free public iroh (n0) relays; a one-command relay for self-hosting on a server or NAS.
- Fallback: when no peer or relay is reachable, devices exchange through a Store used as a mailbox (Proton or S3): signed, sealed letters of Catalog changes, each change sent once while a Device is away (ADR 0014).
- Bulk transfers prefer the nearest copy: same network first, then Stores.

**Stor****es and Source****s**

| Backend | Role | Access |
|---|---|---|
| Device disks | Storage and cache | Local |
| Proton Drive | Storage, offsite | official Proton Drive CLI with --json (built on the Proton Drive SDK); browser sign-in, session in the system keychain |
| S3-compatible / NAS | Storage, offsite or home | S3 API, SMB |
| iCloud Drive | Source and storage | Mac: the iCloud Drive folder; Linux: rclone iCloud connector when Advanced Data Protection is off, otherwise via the Mac |
| Google Drive | Source and storage | Google Drive API |
| Paperless-ngx | Source, two-way | Paperless REST API |

**Placement rules**

- Minimum copies, kinds of media and offsite count set per category (3-2-1: e.g. paperwork 3 copies on 2 kinds of media incl. 1 offsite, downloads 1).
- A Device's disk holds a Copy of another Device's files only as a last resort, when no other Store can give that Copy.
- A new Library starts with the Rule 2 Copies, 2 kinds of media, 1 offsite. Kind of media and offsite are fixed per Store kind; for S3 or a NAS the user states them when adding it.
- One place is one Store, reached by the Device that added it; a second Device adding it is refused, so no Copy counts twice.
- When several Devices could place the same Copy, the one whose Store was added first acts; a Device not seen for a day is skipped.
- A Rule the Stores cannot meet is set anyway, with one notice saying what to add.
- A Store gone for good is retired, by the user or after 90 days unseen with an alert 30 days ahead; its Copies are made again elsewhere (ADR 0024).
- In a shared space the stricter of the owner's and the space's rule applies; members' devices count, up to each member's limit.
- Files are visible everywhere; contents download when opened; recent and pinned files stay local (smart pins); "Remove download" frees one device.
- A file below its minimum copies triggers an immediate alert and gets top priority in the job queue.

**Own folders and repos**

- Folders indexed in place keep their home device and appear on every other device as placeholders; edits anywhere write back to the original location.
- A git repo is one unit: indexed, searchable and backed up whole, never deduplicated or renamed inside; read-only on other devices unless overridden per repo.

**Conflicts**

- Edited on two devices while offline: newest version becomes the main file, the other is kept as a named version; plain text is merged automatically when the merge is clean.

## Versioning, deduplication and deletion

Nothing merges unless it is proven equivalent, and every automatic change can be undone for 30 days.

**Version history (all files, from day 0)**

| Age of change | Versions kept |
|---|---|
| Last 24 hours | Every change |
| 1–30 days | One per day |
| Older than 30 days | One per month, forever |

Chunk-level deduplication means unchanged parts of a file are stored once across all versions.

**Duplicate handling**

| Outcome | How it is proven | Action |
|---|---|---|
| Identical | Same content hash | Merged automatically |
| Same content, new wrapper | Identical extracted text and pixel-equal render (within compression tolerance) | Merged; best quality, original date and richest metadata kept; reason logged |
| Provably different | Text or render differs (stamp, signature, note, extra page) | Kept both, linked as related versions |
| Unprovable | Neither proof succeeds (blurry scan vs clean PDF, burst photos) | Review queue |

- Merging keeps one stored copy; other locations become placeholders.
- Deduplication never crosses into git repos or between unrelated libraries.

**Deletion**

- Deleting in the Drive removes the file everywhere into a 30-day trash, then version history rules apply.
- "Remove download" frees space on one device only.
- Deleting a shared file asks the owner to remove it from the space or hand ownership to a member.
- Deleting a file in an indexed folder outside the library is recorded in history, so backups can restore it.

## Organisation

The user's folders stay where they are; only the managed area is renamed and filed, and everything appears in one Library.

**L****ibrary and managed area**

- Library: every indexed file from every Device and Store, browsable by device, category, tag, date and space.
- Managed area: the one place FriDrive physically organises.
- Inbox locations feed it automatically: Downloads, Desktop, scanner output, mail attachments, the iPhone share sheet, Paperless; users can add more.
- For a user folder that looks like paperwork, the app suggests moving it once and remembers the answer.

**Naming and structure**

- Path: `Category / Subcategory / Year / YYYY-MM-DD – Sender – Subject.ext`, e.g. `Social insurance / Family allowances / 2026 / 2026-11-16 – ECAS – Facture finale ANobAG.pdf`.
- Folder names in English (French and German translations available); subject in the document's own language.
- Date = the date printed on the document; download or scan date kept as metadata.
- No year level for categories with few files (e.g. Identity / Passports).

**AI filing**

- Pipeline: OCR (Apple Vision on Mac, Tesseract or PaddleOCR on Linux; FR/DE/EN) → classification → sender and date extraction → rename and file → embeddings for search.
- Local models by default; per category the user may opt in to a cloud AI with their own API key.
- Starter category set for life admin (tax, insurance, social insurance, employment, housing, health, identity, children, banking), learning from the user's corrections.
- Heavy work runs on the shared job queue: the best available device does each job once, a preferred worker can be set, phones and tablets only while charging on Wi-Fi.

**Exclusions (editable)**

- Never indexed: operating system, installed applications, caches and temporary folders, package and build folders (`node_modules`, folders a tool marked as its cache with a `CACHEDIR.TAG`, as cargo's `target`, and the `bin`, `include`, `lib` and `lib64` of a Python environment), other apps' internal databases, FriDrive's own storage.
- Disk images and virtual machines: indexed by name and size only.

**Paperless-ngx integration**

- Two-way sync over the Paperless API: categories ↔ tags and document types, senders ↔ correspondents.
- Paperless is a Source: its documents show as extra originals and never count toward minimum copies.
- Field-level sync; when the same field changes on both sides, the newest change wins and the other is kept in history and the weekly summary.
- Documents added in either place appear in the other; Paperless can be switched off without loss.

**Apple Photos**

- The Photos library is mirrored and backed up; Photos remains where the user browses.
- Proven duplicates are batched into a weekly "Clean up Photos" set confirmed with one tap (Apple requires that confirmation); merges done in Photos' own Duplicates album are respected.
- Backup copies are deduplicated automatically.

## Platforms and interfaces

One Flutter interface on every platform, one Rust engine underneath, and only the OS hooks written natively.

| Platform | Agent | Drive | App | Native parts |
|---|---|---|---|---|
| Mac | Rust daemon (launchd), FSEvents | File Provider (Finder) | Flutter | Swift: File Provider, notifications, Apple Vision OCR, Photos access |
| Linux | Rust daemon (systemd user service), inotify | FUSE mount (Nautilus, Dolphin) | Flutter | Rust: FUSE |
| iPhone, iPad (v2) | Rust core as a library, background tasks | File Provider (Files app) | Flutter | Swift: File Provider, share extension, PhotoKit, BGProcessing |
| Later | Windows, Android, headless NAS/server agent, web UI | — | Flutter / web | Per platform |

**App = control centre:** search across everything, review queue, weekly summary, version history and restore, rules, devices, Stores, spaces.

**CLI** (`fridrive`, short `fri`): `fri find`, `fri sync`, `fri status`, `fri rules`, `fri restore`, `fri dedupe --dry-run`; used for scripting, servers and the NAS agent.

**Notifications**

- Weekly summary: what was filed, merged, freed and backed up, and what waits for review.
- Immediate alerts only for: a file below its minimum copies (one alert, not one per file, while the Stores cannot meet the Rule at all), a backup failing for over 24 hours, a device asking to join, a large undo window about to expire.
- The review queue never blocks anything.

**Telemetry:** opt-in crash reports only, shown before sending (stack trace, no file names, paths or content); no usage statistics.

## Roadmap

v1 is a daily-usable FriDrive on Mac and Linux with automatic filing; sharing follows in 1.1 and mobile in v2.

**v1 — Mac and Linux**

1. Indexer and duplicate finder (CLI): file watching, BLAKE3 chunking, exclusions, `fri dedupe --dry-run`.
2. Encrypted chunk store and tiered version history.
3. Index replication between two machines (signed change log over iroh), device approval, recovery phrase.
4. Stores and placement rules: Proton, S3/NAS, iCloud, Google; minimum copies per category.
5. Drive: File Provider on Mac, FUSE on Linux; on-demand files and smart pins.
6. Duplicate proof levels, review queue, 30-day trash.
7. OCR, AI classification and renaming; managed area and inbox locations; job queue.
8. Paperless two-way sync and Apple Photos mirroring.
9. Flutter control centre, weekly summary, alerts.

Gate to release: running unattended on the author's own devices for several weeks with no unrecoverable action.

**v1.1 — Sharing**

- Invitations, roles (owner, editor, viewer), per-member storage limits, ownership hand-over, key rotation on member removal.

**v2 — iPhone and iPad**

- Flutter app, File Provider in Files, share sheet, Photos clean-up batch, background indexing on charge.

**Later:** Windows, Android, headless NAS/server agent, web UI.

## Defaults settled after the first draft

All six open questions are decided; nothing blocks the first build step.

**Name:** FriDrive, never monetised, no trademark registration. Host the repository on the author's own GitHub account, no organisation; reserve the name `fridrive`, a domain (e.g. fridrive.app), and placeholder packages on crates.io and pub.dev.

**Cloud connections:** official CLIs where they exist, starting with the Proton Drive CLI (`--json`); rclone for S3, Google Drive and iCloud; each behind FriDrive's storage interface so more native CLIs or SDKs can replace rclone later. Proton traffic is batched into encrypted packs of up to 16 MB with limited parallel uploads to respect fair use.

**Duplicate proof thresholds (defaults, adjustable, every merge logged with its measured values)**

| File type | Merged automatically when |
|---|---|
| PDFs and scans | Normalised text identical and every page at 150 dpi has SSIM ≥ 0.995, same page count |
| Photos | Same dimensions after rotation, pixels identical or SSIM ≥ 0.995, capture times within 2 s |
| Video and audio | Duration within 0.1 s and matching fingerprints |
| Everything else | Byte-identical only |

Scores just under a threshold go to the review queue. Offline edit conflicts are merged three-way only for plain text, Markdown, CSV, JSON, YAML and TOML with non-overlapping changes; never for Office files, PDFs, images or anything in a git repo.

**Local AI models:** Apple Vision for OCR on Apple devices, Tesseract 5 (`fra+deu+eng`) on Linux; a small multilingual language model (3–4 billion parameters, 4-bit) through llama.cpp for classification and renaming; a multilingual embedding model (e.g. multilingual-e5-small or bge-m3) through ONNX Runtime. Models are chosen by a test set of about 50 real labelled documents, must fit about 4 GB of memory and carry an Apache-2.0 or MIT licence. Low-confidence results go to a "To check" folder and the weekly summary.

**Default copy rules**

| Category | Minimum copies | Offsite |
|---|---|---|
| Identity, tax, social insurance, contracts and employment, insurance and health, housing, banking and bills | 3 | Yes |
| Photos and videos | 3 | Yes |
| Code repos (besides any git remote), work and projects, unclassified files | 2 | Yes |
| Downloads, installers, archives | 1 | No |

Tax documents get a discard reminder after 10 years; salary certificates are kept until the pension is fixed.

**Licence:** dual MIT OR Apache-2.0. Proton's CLI and rclone run as separate programs, never compiled in.
