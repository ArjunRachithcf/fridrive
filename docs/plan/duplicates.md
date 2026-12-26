# Proven duplicates: plan

Plan for the Prover, its Jobs, Merges, the duplicate questions in the Review queue, and their Undo. Written on 2026-12-24 against `main` at 91439d8. One ticket is one session and one pull request. The format follows `docs/plan/rule-321-tickets.md`; file each ticket as a GitHub issue under one parent before work starts (`docs/agents/issue-tracker.md`).

Read first: `CLAUDE.md`, `GLOSSARY.md`, `docs/spec.md` (decisions 4, 9, 10; "Versioning, deduplication and deletion"; the threshold table), `docs/design/catalog.md`, ADR 0001, 0003, 0006, 0011, 0025, 0028, and `docs/plan/filing.md`, which this plan shares tickets with.

## Goal

Two Files with the same bytes are stored once. Two Files proven to be the same document are merged where FriDrive owns the place, and only there. Everything FriDrive would do is shown first by `fri dedupe --dry-run`, every Merge is logged with what was measured, and every Merge can be undone for 30 days so that the file is back where it was.

## What the code is today, and what follows from it

These facts decide the design. Check them again before starting; line numbers are hints.

1. **No content hash exists, on purpose.** A Version is `{ key, chunks, len, tag }` (`crates/vault/src/lib.rs`, `struct Version`); chunk ids are BLAKE3 keyed by the File's own key, and the Vault's doc comment says no plain hash of the content is kept. So "same content hash" (spec) needs a new value.
2. **Every File has its own key, so the same bytes in two Files are stored twice**, in every Vault and every Store. Two Files share chunks only when they share a key. ADR 0011 already writes a second File under the first File's key (`folders.rs`, `record_file`).
3. **A Store never gives space back for a Version no longer wanted.** History is not thinned and the Trash does not empty. A Vault does give space back (`forget`, ADR 0025).
4. **A path in the Catalog is the absolute path on the Device that holds the file.** A Placeholder is a File whose newest Version is not in this Device's Vault (`get.rs`); nothing on disk stands for it. Without the Drive there is no way to show a Placeholder inside a folder.
5. **Jobs are Copy Jobs only**: the `jobs` table is `(version, store)`, and `Catalog::claim` takes a Store.
6. **`Origin` is ignored** (`Catalog::record(_by, …)`), and `Catalog::undo` does not exist.
7. **Nothing knows about git repositories.**

## Decided for this plan

- **Stored once.** A new File whose bytes the Library already holds is written under the key of the File that holds them, so it adds no chunk to a Vault and no pack to a Store. Nothing a person can see changes: both Files keep their paths, names and histories. It is not an Action and has nothing to undo. It is always on.
- **A Merge happens only between two Files that are both filed in the Managed area of the same Device** (`docs/plan/filing.md`, F1). The extra File goes to the Trash with the reason, its file is removed from that Device's disk after the checks in DU3, and Undo puts it back. The Managed area is the only place FriDrive may rename or remove a file on its own (GLOSSARY).
- **In the person's own watched folders FriDrive never removes, replaces or renames a file**, with or without the Drive. Duplicates there are stored once when identical, and reported. The person may delete one; it then goes to the Trash as any deleted File does.
- **Merging is off until the person turns it on** (`fri dedupe on`). Off, FriDrive still compares and `fri dedupe --dry-run` says what would happen.
- **A File in a git repository is never given a content id**, so it is never stored once with another File, never a candidate and never merged.
- **"The other location becomes a Placeholder" is not built here.** It needs the Drive, and it applies only to locations the Drive itself holds. It is a later ticket, after `docs/plan/drive.md`.
- **Only the Device that holds both files records a Merge.** So two Devices never merge the same pair in opposite directions.

## In and out

In: content ids, storing once, the dry run, Merges in the Managed area with their checks and Undo, Jobs that are not Copies, the Prover for PDFs and then photos, duplicate questions in the Review queue, the app's part.

Out: Placeholders in the Drive; freeing space in Stores; Versions stored twice before DU2 (reported only, see Decisions for Arjun); near matches found by similar text; Apple Photos; duplicates across Libraries; a preferred Device for Jobs; the weekly summary; video and audio beyond the spike DU8.

## Definition of done

- `fri dedupe --dry-run` on a Library with duplicates lists them, says what would be merged and what stays, and changes nothing.
- A folder added twice under two names adds no pack to any Store the second time.
- With merging on, two identical filed documents become one; `fri undo` within 30 days puts the file back at its path with its bytes and modified time.
- No test or manual check finds a file removed from disk whose Version did not meet its Rule with Copies that count.
- Nothing inside a git repository is touched or compared.

## Tickets

| # | Ticket | Size | Blocked by | Can run beside |
|---|---|---|---|---|
| DU1 | Every Version has a content id; `fri dedupe --dry-run` lists identical Files | M | Catalog format number (closed-beta plan) | filing F1, F2 |
| DU2 | A new File with bytes the Library holds is stored once | M | DU1; honest counting of Copies (closed-beta plan) | filing F1 to F4 |
| DU3 | Identical filed documents are merged, and the Merge can be undone | L | DU1, filing F1, filing F4 | DU4 |
| DU4 | Jobs that are not Copies; the Prover compares two PDFs | L | DU1, filing F2 | DU2, DU3 |
| DU5 | Same-content PDFs are merged; unprovable pairs are asked about | M | DU3, DU4 | DU6 |
| DU6 | The Prover compares photos | M | DU4 | DU5, DU7 |
| DU7 | The app: duplicate questions in Questions, Merges and Undo in This week | M | DU5, filing F11 | DU6 |
| DU8 | Spike: fingerprints for video and audio | S | none | all |

DU1 and DU2 need nothing from the filing plan and should go first. DU3 is the first ticket that removes a file; it needs the Managed area (F1) and Actions with Undo (F4).

---

## DU1: Every Version has a content id; `fri dedupe --dry-run` lists identical Files

**Problem.** Nothing can tell that two Files hold the same bytes (facts 1 and 7).

**Where.** `crates/vault/src/lib.rs` (a new `content_id`), `crates/catalog` (`Fact`, `log.rs` encode and decode, `apply.rs`, a new query), `crates/agent/src/folders.rs` (`record_file`), a new `crates/agent/src/duplicates.rs`, `crates/protocol`, `crates/fri/src/main.rs`.

**Behaviour.**

1. `Vault::content_id(content: impl Read) -> Result<[u8; 32]>`: BLAKE3 of the whole content, keyed by a subkey of the Library key derived with the context `"fridrive vault 2026 content id"`. Only a Device of the Library can compute it, so the Vault's promise holds: seeing a Catalog does not confirm that a known file is inside.
2. New Fact `ContentNamed { version: VersionId, content: [u8; 32] }`, a kind of op of its own. Recording it again changes nothing; a second, different id for a Version is ignored on merge and an error on this Device's own write. Raise the Catalog format number.
3. `folders.rs` records `ContentNamed` in the same write as `VersionAdded`, for a file that is not in a git repository. The id is computed while the Vault reads the file: wrap the reader given to `Vault::write` so the bytes are hashed as they pass. No second read.
4. **In a git repository** means: the file's folder or any folder above it, up to the watched folder, holds an entry named `.git` (a folder, or a file as in worktrees and submodules). Looked up once per folder per look, not per file. Such a Version gets no `ContentNamed`.
5. **Versions recorded before this ticket.** `duplicates.rs` runs one worker on the Agent: for each Version in this Device's Vault that has no content id and whose File is at home here and not in a git repository, it reads the Version from the Vault, computes the id and records `ContentNamed`. Newest Versions first, 50 a batch, sleeping while the folder thread has work. This is not a Catalog Job: only a Vault that holds the bytes can do it, and doing it twice records the same id.
6. Query `SameBytes`: groups of Files whose newest Version shares a content id and size with another File's newest Version; Files in the Trash are left out. Each entry gives the File, its Version, path, size, the Device that recorded it, and whether its Version's stored blob equals the group's first (stored once) or not (stored twice).
7. Protocol call `dedupe` with `{ dry_run: true, limit }` returning the report as data (counts, bytes, groups with their Files; ADR 0026 point 6: nothing in words only). `dry_run: false` is refused with a new `Reason` until DU3.
8. `fri dedupe --dry-run [--all]` prints, with the first 20 groups by size unless `--all`:

```
Looked at 41,203 Files. 212 Files in 97 groups have the same bytes as another File.

Stored once: 180 Files in 85 groups; 3.1 GB kept once instead of 7.4 GB.
Stored twice: 32 Files in 12 groups, 410 MB more than needed. Nothing is done about these yet.

Left as they are, because they are in folders of yours:
  /home/u/Photos/2024/img_0001.jpg  (4.2 MB)
    also at /home/u/Backup/Photos/img_0001.jpg
    also at /Users/u/Pictures/img_0001.jpg  (on Device "MacBook")

Not compared: 1,204 Files inside git repositories.
Still to be read: 3,410 Versions have no content id yet.
Nothing was changed.
```

Lines whose count is zero are left out. Until DU2, "Stored once" is always absent. `fri dedupe` with no flag prints `Use fri dedupe --dry-run.` and exits 2 until DU3.

**Edge cases.** A file of size 0 gets a content id but is never a group. A Version only another Device's Vault holds is named by that Device; one whose home Device is gone for good stays without an id and is counted under "still to be read". A file that changed while read is not recorded (existing torn-read check), so neither is its id. A File moved into a git repository keeps the ids of its earlier Versions; its later Versions get none.

**ADR to write.** "A content id is a keyed hash, and Files in git repositories have none": why keyed, what it does to the Vault's promise, the `.git` test, and that the id is a Fact of its own so old Versions can be named later.

**Glossary.** None.

**Out of scope.** Doing anything about a group. Similar but not identical files.

**Acceptance** (each is a test through the named interface).

- [ ] Vault: two reads of the same bytes give the same id; a Vault opened with another Library key gives another
- [ ] Catalog: `ContentNamed` round-trips through the log and `merge`; `SameBytes` lists two Files with one id and leaves out one in the Trash; the convergence property test still passes with the new Fact
- [ ] Agent: two files with the same bytes in one watched folder appear as one group in `dedupe`; one of them inside a folder with `.git` does not, and is counted under git repositories
- [ ] Agent: a Library made by the code before this ticket (a fixture Catalog and Vault) has every Version named after the worker ran, and nothing else changed
- [ ] Agent, two Devices: a group whose Files are at home on different Devices is listed on both, each naming the other Device
- [ ] `fri dedupe --dry-run` prints the report above for a fixture and changes no Fact (the Catalog's frontier is the same before and after)
- [ ] Adding 2,000 small files takes no more than 10% longer than before (the id is computed in the same read)

---

## DU2: A new File with bytes the Library holds is stored once

**Problem.** A folder copied to a second place, or held on two Devices, is stored twice everywhere (fact 2).

**Where.** `folders.rs`, `record_file`, at the `match (&last, self.new_keys.remove(path))` that picks the key: the `(None, None)` arm calls `new_file_key`. A new Catalog query. The Mover is not changed; a test proves it puts nothing twice.

**Behaviour.**

1. Only a file that would get a new key is looked at: no File at its path, no move, not in a git repository, size above 0.
2. Query `BytesOfSize(size)`: whether any Version with a content id has this size. If none, record as today (one read). This keeps the common case at one read.
3. Otherwise read the file once to compute its content id, then ask `HeldAs { content, size }`: the Versions with this id and size, oldest recorded first, ties by Version id, each with its stored blob. Take the first whose blob parses.
4. Write the file with `Vault::write` under that Version's key. If the returned Version equals the stored blob, the bytes are proven the same under that key: record `FileAdded`, `VersionAdded` with the same blob and a new Version id, and `ContentNamed`. The existing check that the file did not change while read covers both reads.
5. If it does not equal (a hash collision, or a blob written by other code), discard that write (`Written::discard`) and record under a new key as today.
6. The Copies of the new Version are made by the Planner and Mover as for any Version. In a Store that already holds the packs, the Copy is recorded without a put (`put_before` in `mover.rs`); in this Vault no chunk is added.

**Edge cases.** The matching Version belongs to a File in the Trash, or to an older Version of a File: still used; only bytes matter. The matching Version is held only by another Device: this Vault writes the chunks once, as it must to hold the file, and the blob still equals. Two files with the same bytes found in one look: the second finds the first in the Catalog, because each is recorded before the next is read. A later edit of either File is written under the shared key, as with ADR 0011; nothing is shared but chunks that are equal. Letting go of one of the two Versions in a Vault must keep the other readable (ADR 0025 counts puts by Version; check it with two Version ids over one blob).

**ADR to write.** "Files with the same bytes share a key": that it extends ADR 0011's shared key, that it is not a Merge and not an Action, and what must be revisited when keys are shared with a Space (two unrelated Files of one person share a key).

**Glossary.** None. The plan's phrase "stored once" is not a glossary term.

**Out of scope.** Versions already stored twice. An edit that makes one File equal to another.

**Acceptance.**

- [ ] Agent, fake Store that counts puts: a folder of 20 files added, then copied to a second watched folder; after the Rule is met for all 40 Files the Store received no pack after the first 20 were placed, and the Vault's size on disk did not grow by more than its index
- [ ] `fri dedupe --dry-run` then reports the 40 Files as stored once
- [ ] Two Devices: B adds a file A already added and synced; B's Version blob equals A's; the Copy in A's offsite Store is recorded for B's Version without a fetch or a put (assert on the fake Store and on the transit folder staying empty)
- [ ] Forget: Device B releases its Copy of one of two such Versions (by the Mover's own release of a last-resort Copy); the other still reads back whole from the Vault
- [ ] Restore and `fri get` of each of the two Files give the right bytes
- [ ] A file inside a git repository identical to one outside gets its own key
- [ ] A file of a size no Version has is read once (count reads through a test reader or by the file's access count in the test harness)
- [ ] A stored blob altered so the write does not equal it: the file is recorded under a new key and nothing is lost

---

## DU3: Identical filed documents are merged, and the Merge can be undone

**Problem.** The same document filed twice stays twice in the Managed area. This is the first ticket in which FriDrive removes a file.

**Needs.** F1 (the Managed area and the `Filed` Fact) and F4 (Actions, `Undone`, `fri actions`, `fri undo`) of `docs/plan/filing.md`. This ticket adds the Merge as a second kind of Action to what F4 built.

**Where.** `crates/catalog` (Facts `MergingSet`, `Merged`; `apply.rs`; the Actions query of F4), `crates/agent/src/duplicates.rs`, the folder thread in `folders.rs` (a new `Msg`, as `restore` has), `protocol`, `fri`.

**Behaviour.**

1. `MergingSet { on: bool }`: one setting for the Library, newest wins, off when never set. `fri dedupe on` and `fri dedupe off` set it. `fri dedupe on` prints: `Merging is on. FriDrive now merges documents it has proven the same, in the Managed area only. Every Merge is listed by fri actions and can be undone for 30 days.`
2. `Merged { action: ActionId, extra: FileId, extra_version: VersionId, kept: FileId, kept_version: VersionId, outcome: Outcome }`. For this ticket `outcome` is always identical. Applied in clock order, it takes effect only if at that point: both Files exist and are not in the Trash, `extra_version` is the newest Version of `extra` and `kept_version` of `kept`, both Files have a `Filed` record, and no earlier `Merged` in effect names either File as extra. Otherwise it changes nothing and is listed as "did not apply". In effect, `extra` is in the Trash with the Merge as its reason.
3. A `VersionAdded` or `FilePutBack` for `extra` later in clock order ends the Merge: the File is out of the Trash and the Merge is listed as "ended by a new save". `Undone { action }` (F4) does the same on the person's word.
4. **Which is extra.** Of two identical filed Files, the one whose `Filed` record is later by clock; a tie goes to the larger File id.
5. **When the Device merges.** The worker in `duplicates.rs` looks at each `SameBytes` group after a change, and merges a pair only when all of this holds, checked just before, by the folder thread:
   - merging is on;
   - both Files are at home on this Device, their paths are below this Device's Managed area and not in `To check`;
   - each file on disk has the size and times the folder thread last noted, and read now it gives exactly its newest Version (`Vault::version_of` under the File's key equals the stored blob);
   - the extra's newest Version reads back whole from this Vault;
   - the extra's newest Version and the kept one each meet their Rule with Copies that count: `Rule::missing` is 0 on `Placement::stores`, without `unmapped`. With no Rule set, nothing is merged.
6. **Carrying it out**, on the folder thread: record `Merged`; remove the extra's file from disk; note in `folders.sqlite` that the File is gone by a Merge, so the look does not record a second `FileTrashed`. If the Agent stops between the record and the removal, the next look finds a file at the path of a File trashed by a Merge: if it still gives exactly `extra_version`, it is removed; if not, it is a new save and ends the Merge (3).
7. **Undo.** `fri undo <id>` on any Device records `Undone`. The Device where the File is at home then writes `extra_version` back to the path the File has in the Catalog, from its Vault, fetching it first as `get` does if the Vault let it go, through a file beside it renamed into place, never over anything. The modified time is set to the Version's `modified_ms`. If something is at that path now, it is written as `name (put back).ext` and `FileMoved` is recorded. Where DR6 of `docs/plan/drive.md` is merged this is its put back: one step, not two. On another Device `fri undo` prints: `Undone. The file is put back on <Device name> the next time it runs.`
8. **Undo window.** 30 days from the Merge's clock time (F4). After that the File stays in the Trash and follows the Trash's own days.
9. `dedupe` with `dry_run: false` is still refused: nothing runs on demand, merging runs on its own. `fri dedupe` with no flag now prints the setting, the Merges of the last 30 days with their ids, and what waits and why. The dry-run report gains:

```
Would be merged with merging on (it is off; fri dedupe on):
  keep   /home/u/Paperwork/Tax/2026/2026-03-01 – Canton – Avis de taxation.pdf
  extra  /home/u/Paperwork/Tax/2026/2026-03-01 – Canton – Avis de taxation (2).pdf  (identical, 212 KB)
Waiting: 2 Files are short of the Rule; they are merged once their Copies are made.
```

**Edge cases.** The Rule cannot be met by the Stores: nothing is merged, and the report says so once. The extra is open in another program: the removal still succeeds on Mac and Linux; the bytes are in the Vault. The kept File is edited on another Device at the same moment: when both changes meet, the Merge did not apply (2), every Device takes the extra out of the Trash, and the home Device, finding the File not trashed and its file gone, writes it back as in 7. Removal fails (read-only folder): the Merge is undone by this Device at once with `Undone`, and the problem is listed in `fri status`. A third identical File: merged against the kept one in the next round. A File the person filed by hand is merged as any other.

**ADR to write.** "A Merge is the extra File in the Trash, in the Managed area only": why not in the person's own folders, why not Placeholders before the Drive, the conditions in 2 and 5, who records a Merge, how a concurrent save ends one, and that Undo is the Trash put back plus the file written back.

**Glossary.** Propose to Arjun (do not change before he agrees): **Merge**: "Keeping one stored copy of two **Files** proven equivalent. In the **Managed area** the extra **File** goes to the **Trash** and can be put back; elsewhere both stay as they are." The current text says the other location becomes a Placeholder.

**Out of scope.** Same content with different bytes (DU5). The app (DU7).

**Acceptance.**

- [ ] Catalog: `Merged` applies only under the conditions in 2; three Catalogs given the Merge, a concurrent `VersionAdded` for the kept File, and an `Undone`, in every order and duplicated, end equal (extend the convergence property test)
- [ ] Agent: with merging off, two identical filed documents stay and the dry run names keep and extra as above
- [ ] Agent: with merging on and the Rule met, the extra's file is gone from disk, the File is in the Trash with the Merge as reason, and `fri actions` lists it
- [ ] Agent: with the Rule not met for the extra's Version (fake offsite Store refusing puts), nothing is removed; once the Store takes the Copy, the Merge happens
- [ ] Agent: a Copy that is recorded but does not count yet (`unmapped`) does not allow the Merge
- [ ] Agent: the extra's file changed on disk after it was recorded: no Merge, and the change is recorded as a new Version
- [ ] Agent: stopped between record and removal (a test hook as `ForgetCrash` has), then started: the file is removed and no second trashing is recorded
- [ ] `fri undo <id>`: the file is back at its path, byte for byte, with its modified time; the File is out of the Trash; the pair is not merged again
- [ ] Undo with the path taken: written as `name (put back).ext`
- [ ] Undo given on a second Device is carried out by the home Device after they sync
- [ ] `fri undo` 31 days later (manual clock) is refused with the day the window ended
- [ ] Two identical Files in a watched folder that is not the Managed area are never merged, with merging on

---

## DU4: Jobs that are not Copies; the Prover compares two PDFs

**Problem.** A document saved twice by different programs has different bytes. Proving it the same needs heavy work that a Device should do once for the Library (ADR 0006), and Jobs today are Copy Jobs only (fact 5).

**Needs.** F2 of the filing plan, which finds and runs `pdftotext`. This ticket adds `pdftoppm` the same way (`FRIDRIVE_PDFTOPPM`, else on the `PATH`, else `/usr/local/bin` and `/opt/homebrew/bin`).

**Where.** `crates/catalog` (`JobKind`, the `jobs` table, a new claim), a new crate `crates/prover`, `crates/agent/src/duplicates.rs`, `protocol`, `fri`.

**Behaviour.**

1. `JobKind::Prove { a: VersionId, b: VersionId }` with `a < b` by id. Its Job id is the first 16 bytes of BLAKE3 over `"prove"`, `a`, `b`, so two Devices that want the same Job record the same one. The `jobs` table gets `kind` and a second Version column, and `store` may be NULL; a Catalog built before is built again from its log (a format step, ticket 11 of the closed-beta plan).
2. `Catalog::claim_work(pick, lease)`: as `claim`, over open Jobs that have no Store. `renew` and `finish` are unchanged.
3. New Fact `Fingerprinted { version, print }`, where `print` for this ticket is `Text { hash: [u8; 32], pages: u32 }`: the keyed hash (as the content id, context `"fridrive 2026 text id"`) of the normalised text, and the page count. Each Device computes it for PDF Versions (by the `%PDF-` start, not the name) in its Vault that have a content id and no fingerprint, in the worker of DU1, with `pdftotext -layout` and a 60 s limit. Normalised text: Unicode NFKC, every run of white space one space, trimmed. A PDF whose normalised text is under 200 characters, or that cannot be read, gets no fingerprint: it is a scan, and is never a candidate.
4. **Candidates stay inside the Catalog** (`docs/design/catalog.md`): when `Fingerprinted` is recorded on this Device and another File's newest Version has the same text hash and page count and another content id, the Catalog records `JobWanted` for the pair in the same write, unless a `Proved` for the pair exists.
5. **Who claims.** A Device claims a Prove Job only when its Vault holds both Versions and it has `pdftotext` and `pdftoppm`. Lease 10 minutes, renewed while it works. A Job no Device can do waits; the report counts it as "needs both documents on one Device".
6. `prover::compare(a: &Path, b: &Path, kind) -> Proof`, where `Proof { outcome: Outcome, measured: Measured }`. The Agent writes both Versions to `<home>/proving/` (mode 0600, removed whatever happens, and when the Agent starts) and calls it. For PDFs:
   - text of each whole document, normalised as in 3; page counts;
   - if the page counts differ or the texts differ: **different**;
   - render every page of both at 150 dpi, grey, with `pdftoppm -r 150 -gray -png`; pages of different pixel size: **different**;
   - SSIM of each page pair with the `image-compare` crate (MIT; check its API and that its SSIM is the mean structural similarity over 8×8 windows before relying on it);
   - every page at or above 0.995: **same content**; lowest page from 0.980 up to 0.995: **unprovable**; lower: **different**;
   - a document that needs a password, a render that fails or takes over 5 minutes, or more than 200 pages: **unprovable**, with the reason.
7. `Outcome` is the glossary's four: identical, same content, different, unprovable. `Measured { pages: (u32, u32), text_same: bool, lowest_ssim: Option<u16> (ten-thousandths), why: Option<Why> }`, `Why` a small enum of the reasons in 6.
8. `Proved { a, b, outcome, measured }` is recorded with `finish`. Of two for one pair, the earliest by clock is kept (as answers, ADR 0011): renders differ slightly between Devices, and the Library should hold one word.
9. The dry-run report gains a section per Outcome:

```
Proven the same document, different bytes: 3 pairs
  /home/u/Paperwork/Insurance/2026/2026-01-10 – Example Health – Police.pdf
  /home/u/Documents/police-2026.pdf
    same text, 4 pages, lowest page likeness 0.9987
Looked alike, proven different: 5 pairs
Could not be proven either way: 2 pairs
To compare: 14 pairs; 3 need both documents on one Device.
```

**Edge cases.** One of the two Versions stops being its File's newest while the Job waits: the Job is still done and recorded; DU5 acts only on newest Versions. The Agent stops mid-Job: the lease lapses, the folder `proving/` is emptied at start. A PDF in a git repository has no content id, so no fingerprint.

**ADR to write.** "Prove Jobs, and Jobs without a Store": the Job id from its pair, `claim_work`, who may claim, that the earliest `Proved` is kept, and the thresholds with the renderer named (they are the spec's, with 0.980 added as the lower edge of "just under").

**Glossary.** None.

**Out of scope.** Acting on an Outcome (DU5). Scans without text. Candidates by similar text. A preferred Device. Fetching a Version in order to compare it.

**Acceptance.**

- [ ] Catalog: a Prove Job recorded by two Devices is one Job; `claim_work` gives it to one, and to the other after the lease lapses; `Proved` twice keeps the earlier, in any order of arrival
- [ ] Prover, with PDFs made in the test (no real documents): the same pages saved twice with different metadata: same content; one with a stamp added: different; one with a page more: different; one re-compressed until its lowest page is between 0.980 and 0.995: unprovable; a password-protected one: unprovable with its reason
- [ ] Agent: two such PDFs in a watched folder end with one `Proved`, and the report shows the pair with its measured values
- [ ] Agent, two Devices each holding one of the pair: the Job waits, and the report says it needs both on one Device
- [ ] `<home>/proving/` is empty after a Job, after a failed Job, and after a restart
- [ ] With `pdftoppm` missing, no Prove Job is claimed and `fri status` says what to install
- [ ] The tests skip, saying so, where poppler is not installed; CI installs it on Linux

---

## DU5: Same-content PDFs are merged; unprovable pairs are asked about

**Problem.** DU4 proves; nothing acts, and nothing is asked.

**Where.** `duplicates.rs`, `crates/catalog` (Review queue, a new Fact), `protocol` (`review`, `answer`), `fri` (`render_review`, `answer`).

**Behaviour.**

1. A pair `Proved` **same content** whose two Files are both filed, at home on one Device and in its Managed area is merged by DU3's rules and checks, with `outcome: same content`. **Which is kept**: the larger file; a tie goes to the one filed first. The kept File keeps its own Filing.
2. A pair `Proved` **unprovable** under the same conditions is a question in the Review queue. So is nothing else: a pair with a File in the person's own folders is only reported.
3. The tagged list of questions that F3 of the filing plan made of the `review` reply gains a kind: `same_document { id, a, b, measured, seen }`, each side with path, size, modified time and Device. A new kind needs no raise: a client leaves out a kind it does not know (ADR 0026 point 12). `fri` shows it here, the app in DU7.
4. New Fact `PairAnswered { a, b, same: bool }`, earliest by clock kept. **same**: merged as in 1, by the person's word, still listed as an Action that can be undone. **different**: never asked or merged again.
5. `fri review` shows:

```
Two documents may be the same.
  /home/u/Paperwork/Health/2026/2026-02-03 – Example Clinic – Facture.pdf            212 KB
  /home/u/Paperwork/Health/2026/2026-02-03 – Example Clinic – Facture (2).pdf        1.4 MB
  same text, 2 pages, lowest page likeness 0.9871
  one document:  fri review 3f9a2c1e same      (keeps the larger, the other goes to the Trash)
  two documents: fri review 3f9a2c1e different
```

6. A pair **different** is listed in the report and nowhere else.

**Edge cases.** A question whose Files changed since: `answer` is refused with `ChangedSince`, as today. One of the two leaves the Managed area: the question goes away. Merging off: **same** is recorded and carried out once merging is on; the reply says so.

**ADR to write.** None; add the question and the kept-File rule to DU3's ADR.

**Glossary.** None.

**Acceptance.**

- [ ] Agent: two filed PDFs proven same content, merging on: the smaller is merged away with `outcome: same content`; `fri undo` puts it back byte for byte
- [ ] The same pair with one File in a plain watched folder: reported, not merged, not asked
- [ ] An unprovable filed pair appears in `fri review`; `same` merges it; `different` removes the question for good, on a second Device too
- [ ] Two Devices answer differently before they sync: both end with the earlier answer

---

## DU6: The Prover compares photos

**Problem.** The same photo exported twice differs in bytes.

**Where.** `crates/prover`, the fingerprint worker, `Fingerprinted`.

**Behaviour.**

1. `print: Image { hash: u64, width: u32, height: u32, taken_ms: Option<u64> }` for JPEG, PNG and TIFF Versions (by their first bytes), decoded with the `image` crate after applying the EXIF orientation. The hash is the gradient hash of `image_hasher` (MIT OR Apache-2.0), 8×8. Capture time from EXIF `DateTimeOriginal` with `kamadak-exif` (BSD-2-Clause; add it to the licence check).
2. Candidates: same width and height, hashes at most 4 bits apart, another content id. The Catalog compares against every image fingerprint directly; leave a comment naming the limit (about 200,000 images) as `docs/design/catalog.md` asks for search.
3. Compare: decode both, apply orientation; different size: **different**; every pixel equal: **same content**; else SSIM on grey: at or above 0.995 and capture times both present and within 2 s: **same content**; at or above 0.995 with a capture time missing, or from 0.980 up to 0.995: **unprovable**; lower: **different**. `Measured` gains `size`, `pixels_same`, `taken_apart_ms`.
4. Photos are not in the Managed area, so no photo is merged and none is asked about. The report lists them under the sections of DU4. Bursts are **different** or **unprovable** by these rules and are only reported.

**Edge cases.** HEIC and RAW: no fingerprint; say in the report how many photos were not compared and why. An image over 100 megapixels: not decoded, unprovable.

**ADR to write.** None; add the photo thresholds to DU4's ADR.

**Out of scope.** Apple Photos. HEIC (needs libheif, LGPL, or the Mac's own decoder: decide with the Drive's native helper). Acting on photos.

**Acceptance.**

- [ ] Prover, with images made in the test: the same pixels as PNG and as JPEG quality 98: same content when capture times agree, unprovable when one has none; a crop: different; a rotation flag only: same content
- [ ] Agent: 500 generated images, 20 of them re-encoded copies: exactly those 20 pairs become Prove Jobs
- [ ] The report lists photo pairs and the count of photos not compared
- [ ] No photo is ever in the Trash by a Merge

---

## DU7: The app: duplicate questions in Questions, Merges and Undo in This week

**Problem.** The app's Questions knows one kind of question (`app/lib/window/questions.dart`), and nothing shows a Merge.

**Needs.** F11 of the filing plan, which adds the Action list and its Undo to This week. This ticket adds the Merge rows and the question.

**Behaviour.** Questions shows a `same_document` question on the stage that is there (`question_stage.dart`: two sheets that pile or part): both paths, sizes, dates, and one line of what was measured, with the buttons **One document** and **Two documents**. Under **One document**: "Keeps the larger one. The other goes to the Trash for 30 days." This week lists each Merge of the last 30 days as "Merged: <name>, same as <name>" with **Undo**, and shows whether merging is on, with a switch that asks once: "Let FriDrive merge documents it has proven the same? Only in the Managed area. Every Merge can be undone for 30 days." Nothing is shown about photos or folders of the person's own beyond a count that opens the same list `fri dedupe --dry-run` prints. Loading, empty, error and "the Agent is not running" states, keyboard use and AA contrast as in #259.

**Acceptance.**

- [ ] Widget tests with fictional sample data for the question, both answers, a refused answer (`ChangedSince`), the Merge row and Undo
- [ ] Against a real Agent (ADR 0007): a Merge made by the Agent appears without a reload (`subscribe`), and Undo puts the file back

---

## DU8: Spike: fingerprints for video and audio

**Problem.** The spec asks for "duration within 0.1 s and matching fingerprints". No tool is chosen, and "matching" is not defined for video.

**Check first, none of this is settled.** Chromaprint's own code is MIT, but as a whole it is LGPL 2.1 while it includes FFmpeg parts (its `LICENSE.md` says so); `fpcalc` run as a separate program would be in line with how the Proton CLI is used. `rusty-chromaprint` (MIT) is a Rust port that needs decoded audio; `symphonia` decodes many formats but is MPL-2.0, which the licence rule (MIT or Apache-2.0) does not cover. For video there is no common fingerprint tool: candidates are the audio track's fingerprint plus hashes of frames taken at fixed times with `ffmpeg` as a separate program.

**Deliver.** A short note in `docs/design/` with: the tools tried on 20 files of the tester's own (a file re-muxed, re-encoded, trimmed by a second), what "matching" would mean in numbers, licences, what must be installed, and a recommendation to build it or leave video and audio at byte-identical. No product code.

---

## Decisions only Arjun can take

Work goes on with the default.

1. **Is merging off or on in a new Library?** Default: off, turned on with `fri dedupe on`. The spec (decision 4) says FriDrive acts on its own; off is the cautious start for a closed beta.
2. **The glossary's Merge.** Default: change it as DU3 proposes. Until agreed, the code and tests use "Merge" for the Trash form and no text promises Placeholders.
3. **Versions stored twice before DU2**, and those two Devices record at the same moment. Default: reported, not repaired, in the beta. Repairing means giving a Version another stored form after the fact and letting the old chunks go after the Undo window; a Store would still not give the space back (fact 3). A new Library made after DU2 has almost none.
4. **Should photos be compared before the beta (DU6)?** Default: after DU5, and it may follow the beta, since it only reports.
5. **A way to remove extras from folders of the person's own.** Default: none; the report lists them and the person deletes what they choose. A command that removes them after the same checks as DU3 could follow once the Drive exists.
6. **Thresholds.** Default: the spec's 0.995, with 0.980 as the lower edge of "unprovable". Change them only with measured pairs.

## Manual checks for Arjun

- On a copy of a real folder of yours with known duplicates, run `fri dedupe --dry-run` and read every line: is anything listed that you would not call a duplicate?
- Add a folder, copy it, add the copy; look at the Proton Drive folder's size before and after.
- With merging on, in a test Managed area: file one PDF twice, wait for the Merge, open the kept one, run `fri undo`, open the one put back, compare both with `cmp`.
- Pull the offsite disk, file a duplicate, and see that nothing is merged until the disk is back.
- Clone a git repository into a watched folder beside a copy of one of its files; see that the report counts it as not compared.
- On the Mac: the same checks, with file names that have accents and an en dash.
