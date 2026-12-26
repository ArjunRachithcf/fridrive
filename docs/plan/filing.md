# Filing: plan

Plan for the Managed area, Inbox locations, reading documents, working out Category, sender, date and subject, naming, corrections, Undo and Rules per Category. Written on 2026-12-24 against `main` at 91439d8. One ticket is one session and one pull request. The format follows `docs/plan/rule-321-tickets.md`; file each ticket as a GitHub issue under one parent before work starts.

Read first: `CLAUDE.md`, `GLOSSARY.md`, `docs/spec.md` (decisions 4, 11, 12, 14, 20; "Organisation"; "Local AI models"; "Default copy rules"), `docs/design/catalog.md`, ADR 0002, 0003, 0006, 0011, 0022, 0026, 0028, issue #259, pull request #276, and `docs/plan/duplicates.md`, which shares tickets with this plan.

## Goal

A document that lands in Downloads or a scanner folder ends up in the Managed area under `Category / Subcategory / Year / YYYY-MM-DD – Sender – Subject.ext`, without the person doing anything, when FriDrive is sure; otherwise it waits in `To check` with a proposal. Every Filing FriDrive made on its own can be undone for 30 days. Nothing leaves the Device.

## What the code is today, and what follows from it

1. **A path in the Catalog is the absolute path on the Device that holds the file** (`FileAt`), and a File is at home on the Device that watches its folder (`Folders::at_home`). A File at home elsewhere is a Placeholder with nothing on disk. So before the Drive there cannot be one Managed area folder that looks the same on every Device.
2. **The folder thread owns everything on disk** (`crates/agent/src/folders.rs`): it records Files, follows moves by inode, and `restore` writes through it (a `Msg`). `move_without_replacing` renames without replacing.
3. **A file still being written is already handled**: `QUIET`, `being_written`, the check that a file did not change while read, and the excluded names `.part`, `.crdownload`, `.download`.
4. **There is one Rule** (`RuleSet`, `LibraryRule`, `Snapshot::rule` in the Planner); ADR 0022 says "until Categories arrive".
5. **`Origin` is ignored and `Catalog::undo` does not exist.** The Review queue holds one kind of question (`asked`, `ReviewQueue`, `SamePath` in the protocol).
6. **Outside programs are run as separate programs and found by a rule** (`proton_cli()` in `crates/protocol/src/lib.rs`: an environment variable, then the `PATH`, then `/usr/local/bin` and `/opt/homebrew/bin`).

## Decided for this plan

- **The Managed area is one folder per Device**, `~/Paperwork` unless another is given, watched like any folder. The Catalog records which folder it is on each Device. A document is filed on the Device it arrived on and is at home there. When the Drive gives the Managed area one place on every Device, the folders become one view; that belongs to `docs/plan/drive.md` or a ticket after it.
- **Filing moves the file** out of the Inbox location, by rename on one volume, else by copy, check and removal. The File keeps its identity (`FileMoved`). Nothing is ever replaced.
- **Only PDFs are taken from an ordinary Inbox location** such as Downloads. Images are taken only from an Inbox location added as a scanner folder. Everything else is never moved.
- **A document waits one hour** after it was recorded, unchanged, before FriDrive moves it.
- **Order of slices**: by hand first (F1), then a slice with no language model that files documents from senders the person has filed before (F2, F3), then Undo and corrections, then OCR, then a model for documents from unknown senders.
- **Learning is plain**: a Filing made or corrected by the person records the sender's marks found in the document (IBAN, company number, mail and web domain). A later document with those marks is from that sender. No training, no embeddings.
- **Reading and Filing are done by the Device the document arrived on**, not through Jobs in the Catalog. A Job another Device could do would need the document's text in the Catalog, which would grow it by several KB per document. This sets decision 14 aside for Filing in the beta; write it in the ADR of F3.
- **PDF text, page images and OCR come from separate programs** on both systems for the beta: `pdftotext` and `pdftoppm` (poppler) and `tesseract`. Apple Vision through a Swift helper is a spike (F12) and a later swap.
- **The model runs in `llama-server`, a separate program**, started only while documents wait.
- **Cloud AI is out of scope for the beta.**

## In and out

In: the above, plus Categories with their own Rule, and the app's part.

Out: mail, the share sheet, Paperless, Apple Photos, embeddings and search by meaning, suggesting to move a folder that looks like paperwork, translated folder names, discard reminders, the weekly summary, a Category for Files outside the Managed area (photos, code), moving the Managed area to another folder, cloud AI.

## Definition of done

- A bill from a sender filed twice by hand is filed on its own the third time, at the right path, within about an hour of being downloaded.
- A document FriDrive is unsure of is in `To check` and in the Review queue with a proposal; one command files it.
- `fri undo` puts a filed document back where it was in the Inbox location.
- With the model installed, documents from unknown senders are filed or proposed; on Arjun's test set, at least 95% of the documents filed without asking have the right Category and date (the threshold is set from that set in F8).
- No document, text or name leaves the Device; the only download is the model, by an explicit command, checked against a pinned SHA-256.
- No file of the test set, and nothing derived from it, is in the repository.

## Tickets

| # | Ticket | Size | Blocked by | Can run beside |
|---|---|---|---|---|
| F1 | The Managed area, Categories, and filing a document by hand | M | Catalog format number (closed-beta plan) | DU1 |
| F2 | FriDrive reads a PDF: its date and its sender's marks | M | F1 | DU1, DU2 |
| F3 | Inbox locations: documents from known senders are filed, unsure ones go to To check | L | F2, DU1; stop watching a folder and disk room checks (closed-beta plan) | DU2 |
| F4 | Actions and Undo: an automatic Filing is undone | M | F3 | F5, F6 |
| F5 | Corrections | M | F3 | F4, F6 |
| F6 | Scans and images are read with Tesseract | M | F2 | F4, F5 |
| F7 | The test set tool | S | F3 | F4 to F6 |
| F8 | Spike: which model, and when is it sure | S | F7, Arjun's labelled documents | F10 |
| F9 | Documents from unknown senders are filed with the model | L | F4, F5, F8 | F10 |
| F10 | A Category has its own Rule | L | F1; honest counting of Copies (closed-beta plan); #276 merged | F2 to F9 |
| F11 | The app: To check in Questions, Filings and Undo in This week, Rules per Category | M | F4, F5, F10 | F9 |
| F12 | Spike: Apple Vision and PDFKit through a Swift helper | S | none | all |

DU1 to DU8 are the tickets of `docs/plan/duplicates.md`. Its DU3 needs F1 and F4.

---

## F1: The Managed area, Categories, and filing a document by hand

**Problem.** There is no Managed area, no Category and no Filing.

**Where.** `crates/catalog` (Facts, `log.rs`, `apply.rs`, queries), `crates/agent/src/folders.rs` (a `Msg` that moves a file, as `restore`), a new `crates/agent/src/filing.rs`, `protocol`, `fri`.

**Behaviour.**

1. `fri filing on [<folder>]`: makes the folder if missing (default `~/Paperwork`), watches it as `fri add` does, and records `ManagedAreaSet { device, path }`. Only the Device itself records its own; one signed by another Device changes nothing. Refused if the folder is inside another watched folder's excluded names, is an Inbox location, or the Device already has a Managed area with filed Files in it. Prints: `The Managed area on this Device is <folder>. FriDrive files documents there and renames them. Nothing outside it is ever renamed.` `fri filing` shows the folder, the Inbox locations and the counts.
2. **Categories.** Starter set, fixed in code, in English: `Tax`, `Insurance`, `Social insurance`, `Employment`, `Housing`, `Health`, `Identity`, `Children`, `Banking`. `fri categories` lists them; `fri categories add <name>` records `CategoryAdded { name }`. A name is cleaned as in 4, and may not be `To check` or a four-digit number. A Subcategory is free text, made by using it.
3. `Filed { file, category, subcategory: Option<String>, date: (year, month, day), sender: Option<String>, subject, from: PathBuf, marks: Vec<String>, by }`, `by` either `Person` or `FriDrive { action: ActionId, sure: bool }`. Newest by clock wins for a File. `from` is where the File was before it was first filed. `marks` is empty until F2. A kind of op of its own; raise the Catalog format number.
4. **The path.** `<Managed area>/<Category>[/<Subcategory>]/<YYYY>/<YYYY-MM-DD> – <Sender> – <Subject>.<ext>`:
   - the separators are space, en dash (U+2013), space;
   - with no sender: `<YYYY-MM-DD> – <Subject>.<ext>`;
   - `Identity` has no year folder;
   - the year folder is the year of the document's date;
   - `<ext>` is the file's own, in lower case; none if it has none;
   - each of Category, Subcategory, sender and subject is cleaned: Unicode NFC; `/`, `\`, `:` and control characters become a space; runs of white space become one space; spaces and dots are trimmed at both ends; cut to 80 characters. Empty after cleaning is refused. The subject is cut further if the file name would pass 255 bytes;
   - if the path is taken: ` (2)`, ` (3)`, up to ` (99)` before the extension, by exclusive rename, never by looking first.
5. `fri file <path> --category <Category>[/<Subcategory>] --date <YYYY-MM-DD> --subject <text> [--sender <text>]`: the file must be a File at home on this Device, recorded, unchanged since (size and times as the folder thread noted). The folder thread moves it (rename on one volume; on another volume copy beside the target, sync, check with `Vault::version_of` that the copy gives the File's newest Version, rename into place, then remove the source), and records `FileMoved` and `Filed { by: Person }` in one write. Prints the new path. Protocol call `file`, returning the path and the File's id (ADR 0026 point 7).
6. `fri file` on a File already filed is a correction: fields not given keep their value; the file is moved to its new path.

**Edge cases.** A file not yet recorded (still being written, or excluded): refused, saying why. A Category not in the list: refused, naming `fri categories add`. The file is in a git repository: refused. The Agent stops between the move and the record: the next look sees the move by inode and records `FileMoved`; the File is then in the Managed area without a `Filed`, which `fri filing` counts as "in the Managed area, not filed". A date that does not exist is refused.

**ADR to write.** "The Managed area is a folder on each Device until the Drive": fact 1, what it means for two Devices, the path rules of 4, and that Filing moves.

**Glossary.** **Managed area**: add "On each **Device** it is one folder, until the **Drive** shows it as one place." **Filing**: no change.

**Out of scope.** Reading the document. Inbox locations. Undo (a hand Filing is the person's own act).

**Acceptance** (each a test through the Catalog's interface or the Agent's socket and `fri`).

- [ ] Catalog: `Filed`, `ManagedAreaSet` and `CategoryAdded` round-trip through the log and `merge`; the convergence property test passes with them; of two `Filed` for one File the newer is kept
- [ ] `fri filing on` makes and watches `~/Paperwork`; a second Device sees which folder it is
- [ ] `fri file` moves `~/Downloads/x.pdf` to `…/Tax/2026/2026-03-01 – Canton – Avis de taxation.pdf`; the File keeps its id and Versions; `fri versions` on the new path shows its history
- [ ] The same again with another file and the same fields gives `… (2).pdf`; nothing is replaced
- [ ] Names with `/`, a trailing dot, 300 characters, and an accent given as NFD are cleaned as in 4
- [ ] `Identity` has no year folder; no sender gives the short form
- [ ] A source on another volume (a second temp file system in the test, or the copy path forced by a test hook) is copied, checked and removed
- [ ] A file changed since it was recorded is refused and stays where it is
- [ ] A correction moves the file and keeps one File

---

## F2: FriDrive reads a PDF: its date and its sender's marks

**Problem.** Nothing reads a document.

**Where.** A new crate `crates/reader`, `filing.rs`, `fri`.

**Behaviour.**

1. `reader::text(path, pages: 3) -> Result<String>` runs `pdftotext -l 3 -layout <path> -` with a 60 s limit and at most 1 MB of output. The program is `FRIDRIVE_PDFTOTEXT`, else `pdftotext` on the `PATH`, else in `/usr/local/bin` or `/opt/homebrew/bin`. A file is a PDF by its first bytes `%PDF-`. Missing program: `fri status` says once `FriDrive cannot read PDFs: pdftotext is not installed (poppler-utils on Linux, brew install poppler on a Mac).`
2. **Dates.** Every date in the text in these forms, day first where both orders are possible: `DD.MM.YYYY`, `DD/MM/YYYY`, `DD-MM-YYYY`, `YYYY-MM-DD`, `D. Month YYYY`, `D Month YYYY`, `Month D, YYYY`, with month names and their usual short forms in English, French and German. The document's date is the first one in the text that is not later than a day after the file's modified time and not more than two years before it. None: no date.
3. **Marks**, normalised to lower case without spaces, as strings: `iban:<IBAN>` (checked by its check digits), `uid:<CHE number>` (`CHE-123.456.789` in any spacing), `mail:<domain>` and `web:<domain>` (the registrable part as written, without `www.`), leaving out the domains of a short fixed list of public mail services. At most 20 per document.
4. `fri file <path>` with no fields changes nothing and prints what was read:

```
/home/u/Downloads/facture_2026_11.pdf
  date found:   2026-11-16
  marks:        iban:ch9300762011623852957  web:example.ch
  sender:       not known yet
To file it: fri file <path> --category <Category> --subject <text> [--sender <text>] [--date <YYYY-MM-DD>]
```

5. `fri file` with fields and no `--date` uses the date found; with none found it is refused, asking for `--date`. Every Filing by the person now carries the document's marks in `Filed::marks`.
6. Query `SenderOf(marks)`: over Filings by the person only. A mark names a sender when every such Filing that carries it has that sender. A mark carried by Filings of two senders names none (the person's own IBAN and mail domain are on documents from everyone). The document's sender is the one all its naming marks agree on; none, or disagreement, gives none. `fri file <path>` shows it under `sender:` when known.

**Edge cases.** A PDF with no text (a scan): no date, no marks; F6 reads it. A PDF that needs a password: read fails; said in the reply. Text is never logged and never stored; it is read again when needed.

**ADR to write.** None; the reader programs go into F3's ADR.

**Glossary.** None.

**Out of scope.** OCR. Inbox locations. A Mac helper.

**Acceptance.**

- [ ] Reader, with PDFs made in the test from text (no real documents): each date form is found in English, French and German; a date in the future relative to the file is passed over; the IBAN with wrong check digits is not a mark
- [ ] With `FRIDRIVE_PDFTOTEXT` set to a test program: a program that hangs is stopped after the limit; one that prints 10 MB is cut
- [ ] `fri file <path>` prints the lines above and records nothing
- [ ] After two Filings by hand for one sender, a third document with the same IBAN shows that sender; a mark shared by two senders names none
- [ ] Two Devices: Filings made on A name the sender for a document on B after they sync
- [ ] Tests that need poppler skip, saying so, where it is missing; CI installs it on Linux

---

## F3: Inbox locations: documents from known senders are filed, unsure ones go to To check

**Problem.** Nothing flows into the Managed area on its own.

**Where.** `filing.rs` (a worker), `folders.rs` (the move `Msg` of F1), `crates/catalog` (Fact `Proposed`, `LeftAlone`, the Review queue), `protocol` (`review`, `answer`, new calls), `fri`.

**Behaviour.**

1. `fri inbox add <folder>` watches the folder if it is not watched and notes it as an Inbox location in this Device's own `folders.sqlite`; `--scans` marks a scanner folder. `fri inbox` lists them with what waits; `fri inbox remove <folder>` stops the flow and keeps watching. Refused without a Managed area, for the Managed area itself, and for a folder in a git repository. Nothing is an Inbox location until added. `fri inbox add` prints: `FriDrive now moves documents it knows from <folder> into <Managed area>, an hour after they arrive. PDFs only. Other files stay.` (`PDFs and images` with `--scans`.)
2. **Which Files.** A File at home here, directly in an Inbox location or below it, a PDF by its first bytes, with a recorded Version at least one hour old (`INBOX_WAIT`, a constant) and the file unchanged since, that has no `Filed`, `Proposed` or `LeftAlone`. Files that were there before the folder became an Inbox location are left out: only Files first recorded after `fri inbox add`.
3. **The same bytes filed already** (a content id equal to a filed File's on this Device, DU1): record `LeftAlone { file, why: AlreadyFiled(other) }`; the file stays in the Inbox location. `fri inbox` lists it with the path of the filed one.
4. **Known sender** (`SenderOf`), a date found, and the newest two Filings by the person for that sender agree on Category, Subcategory and subject: FriDrive files it with those and the document's own date, by the move of F1, recording `FileMoved` and `Filed { by: FriDrive { action, sure: true } }` in one write.
5. **Known sender, but no date, fewer than two Filings by the person, or they disagree**: the file is moved to `<Managed area>/To check/<its own name>` and `Proposed { file, action, from, category, subcategory, date, sender, subject, moved: true }` is recorded with what is known (each field optional), taken from the newest Filing by the person for that sender.
6. **Unknown sender**: nothing is moved and nothing is asked. `fri inbox` counts them: `12 PDFs from senders FriDrive does not know. File one by hand (fri file) and the next from that sender is filed for you.` F9 changes this case.
7. **The Review queue.** The `review` reply's `questions` becomes a list of tagged kinds: `same_path` (today's fields, unchanged) and `to_check { id, file, path, from, proposed…, seen }`. In this pull request `wire.dart` reads the tagged list, the app's Questions leaves out kinds it does not show yet, and Rust and Dart raise the newest and the oldest protocol version together. `fri review` shows:

```
To check: /home/u/Paperwork/To check/scan_0042.pdf   (from /home/u/Downloads)
  proposed: Insurance / Health / 2026-11-16 – Example Health – Prime mensuelle     date: not found
  file it:        fri file 7c21e0aa --date 2026-11-16      (other fields as proposed)
  not paperwork:  fri review 7c21e0aa leave                (moves it back)
```

   `fri file <id or path>` on a proposed File takes the proposal for every field not given, needs Category, date and subject in the end, and records `Filed { by: Person }`. `leave` records `LeftAlone { file, why: Person }` and moves the file back to `from` (as `name (put back).ext` if that is taken).
8. A File with `LeftAlone` is never filed or proposed by FriDrive again; `fri file` by the person still works.

**Edge cases.** The file changed or vanished between the decision and the move: nothing is recorded, and it is looked at again an hour after its next Version. The Managed area's disk is missing: nothing is moved; said in `fri status`. Too little room for a move across volumes: use the room check of the closed-beta plan; the document waits. A browser's unfinished download is excluded by name and is never a recorded File. A file the person moved out of the Inbox location within the hour is no longer in it. Two Devices download the same document: each files its own file in its own Managed area; with DU2 the bytes are stored once; the Library lists two Files. A Device with no Inbox location files nothing. The person's `fri undo` and corrections: F4 and F5.

**ADR to write.** "Filing runs on the Device the document arrived on, with separate reader programs": amends ADR 0006 (reading a document is no Job), sets decision 14 aside for Filing in the beta and says why (text would have to be in the Catalog); the one-hour wait; PDFs only outside scanner folders; what counts as sure without a model; that only the person's Filings teach.

**Glossary.** **Inbox location**: add "Nothing is one until the person adds it." Add nothing for `To check`: it is a folder name, not a term.

**Out of scope.** Undo by command (F4). The model. Images (F6). Desktop as a default.

**Acceptance.**

- [ ] Agent, manual clock: a PDF from a sender filed twice by hand, dropped into the Inbox location, is still there after 59 minutes and at its Managed area path after 61, with `Filed { by: FriDrive, sure }`
- [ ] The same with the two hand Filings in different Categories: it is in `To check`, and `fri review` shows the proposal
- [ ] No date in the document: `To check`; `fri file <id> --date …` files it with the proposed fields
- [ ] `fri review <id> leave` moves it back and it is never proposed again
- [ ] An unknown sender's PDF stays, is counted by `fri inbox`, and is not in the Review queue
- [ ] A `.docx`, a `.dmg` and a `.jpg` in Downloads are never moved
- [ ] A PDF that was in Downloads before `fri inbox add` is never moved
- [ ] A PDF still growing (written to every 20 minutes) is not moved until an hour after it stops
- [ ] A second copy of a filed document stays in the Inbox location, listed as already filed
- [ ] `fri review` still lists and answers a `same_path` question; a client on the protocol version before is told to update
- [ ] Two Devices, each with an Inbox location and Managed area: the proposal made on A is listed by `fri review` on B, and answering on B is carried out by A

---

## F4: Actions and Undo: an automatic Filing is undone

**Problem.** FriDrive now moves files on its own, and nothing lists or reverses that (fact 5).

**Where.** `crates/catalog` (Fact `Undone`, query `Actions`, `Catalog::undo`), `filing.rs`, `protocol`, `fri`.

**Behaviour.**

1. An **Action** is a Fact that carries an `ActionId`: a `Filed` by FriDrive, a `Proposed` with `moved: true`, and from DU3 a `Merged`. `Origin` stays as it is; the Action is told by the Fact.
2. Query `Actions { since_ms }`: each with its id, kind, File, what it did (from where to where), when, and its state: in effect, undone, ended by the person's later change, or past the Undo window.
3. `Catalog::undo(action) -> Result<UndoReport>` records `Undone { action }` if the Action is in effect and its clock time is less than 30 days ago (`UNDO_WINDOW`, a constant); otherwise it is refused with the reason. `Undone` twice changes nothing. Applied, an undone Filing or proposal: the File has no Filing and no proposal, and has `LeftAlone { why: Undone }`.
4. An Action is **ended by the person's later change** when a `Filed { by: Person }` for the File is later by clock. It cannot be undone; the reply says: `You changed this Filing on <date>; it is yours now.`
5. The Device where the File is at home carries an Undo out: it moves the file back to `from`, by the move of F1, as `name (put back).ext` if `from` is taken, and records `FileMoved`. If the folder `from` was in is gone, it is made again. If the file is no longer at its filed path (the person moved it since), nothing is moved.
6. `fri actions [--all]`: the Actions of the last 30 days, newest first:

```
3f9a2c1e  23 Dec 14:02  filed   facture_2026_11.pdf → Insurance/Health/2026/2026-11-16 – Example Health – Prime mensuelle.pdf   undo until 22 Jan
7c21e0aa  23 Dec 09:40  to check  scan_0042.pdf                                                                          undone
```

   `fri undo <id>` (the id or its start, 8 characters at least) prints `Undone. <path> is back in <folder>.`, or, on another Device, `Undone. The file is put back on <Device name> the next time it runs.` Protocol calls `actions` (paged, as `files`) and `undo`.

**Edge cases.** Undo given on two Devices at once: one `Undone` in effect. An Undo and a correction by the person on two Devices before they sync: the earlier by clock holds; if the correction is earlier, the `Undone` changes nothing. The home Device is off: the Catalog shows the Action undone at once, the file moves when the Device runs.

**ADR to write.** "Actions are Facts with an id; Undo is a Fact that the home Device carries out": what an Action is, the 30 days, what ends an Action, and that `Origin` on `record` is not what marks one (amend `docs/design/catalog.md` in the same pull request).

**Glossary.** **Action**: no change. **Undo window**: no change.

**Out of scope.** Merges (DU3 adds them). An Alert before a window ends.

**Acceptance.**

- [ ] Catalog: `Undone` round-trips; an Action is undone once; after 30 days (manual clock) `undo` is refused; convergence holds with `Undone` and a concurrent `Filed { by: Person }` in every order
- [ ] Agent: a document filed by F3 and undone is back at its Inbox path with its bytes and modified time, has no Filing, and is not filed again an hour later
- [ ] The Inbox path taken meanwhile: put back as `name (put back).pdf`
- [ ] Undo given on Device B for a File at home on A is carried out by A after they sync
- [ ] A Filing the person corrected cannot be undone, with the message above
- [ ] `fri actions` lists filed, to check and undone rows as above

---

## F5: Corrections

**Problem.** A wrong Filing must be easy to put right, and FriDrive should not repeat it.

**Where.** `filing.rs`, `folders.rs` (where a move is recorded), `fri`.

**Behaviour.**

1. `fri file <path or id> [fields]` on a File filed by FriDrive records `Filed { by: Person }` with the fields given and the others kept, moves the file to its new path, and carries the document's marks. That is the whole lesson: `SenderOf` and the "newest two Filings by the person" of F3 now see it.
2. **A move by the person inside the Managed area** is a correction too. When the folder thread records a move of a filed File whose new path is below the Managed area: the first folder below the Managed area, if it is a Category's name, is the Category; the next, if there is one and it is not a four-digit number, the Subcategory. If either differs from the Filing, `Filed { by: Person }` is recorded with them; the name the person gave is kept and FriDrive does not rename it. A move into a folder that is no Category changes nothing in the Filing.
3. A rename by the person in place keeps the Filing; FriDrive never renames the file back.
4. A move out of the Managed area records `LeftAlone { why: Person }`.
5. A correction applies to that File and to documents filed later. Documents filed earlier from the same sender are not moved.
6. After a correction that changes the sender, the marks now belong to Filings of two senders and name none until the person's Filings agree again: FriDrive proposes instead of filing.

**Edge cases.** The person moves a file from `To check` into a Category folder by hand: Category from the path; date, sender and subject from the proposal if complete, and then it is filed and renamed to the path of F1; if not complete it stays as the person named it, with the Category recorded. A whole Category folder renamed by the person: the Files are in a folder that is no Category; nothing changes in their Filings, and `fri filing` says how many filed Files are outside their Category's folder.

**ADR to write.** None; add "only the person's Filings teach, and a correction is one" to F3's ADR.

**Acceptance.**

- [ ] A document filed by FriDrive under the wrong Subcategory, corrected with `fri file`: moved, one File, and the next document from that sender is filed with the corrected Subcategory once the newest two agree
- [ ] Dragging (renaming on disk in the test) a filed file from `Tax/2026/` to `Insurance/2026/` records the Category; its name is kept
- [ ] Renaming a filed file in place changes no Filing and is not renamed back after an Agent restart
- [ ] Moving a filed file to `~/Desktop` records `LeftAlone`; putting it into the Inbox location again does not file it
- [ ] Changing a sender makes the next document from those marks a proposal

---

## F6: Scans and images are read with Tesseract

**Problem.** A scan has no text, so F2 finds nothing in it.

**Where.** `crates/reader`, `filing.rs`.

**Behaviour.**

1. When `pdftotext` gives under 200 characters for the first three pages, the reader renders them with `pdftoppm -r 300 -gray -png -l 3` into `<home>/reading/` (mode 0600, emptied after each document and at start) and runs `tesseract <image> stdout -l fra+deu+eng` on each, with a limit of 120 s a page. Programs are found as in F2 (`FRIDRIVE_PDFTOPPM`, `FRIDRIVE_TESSERACT`).
2. In an Inbox location added with `--scans`, JPEG, PNG and TIFF files (by their first bytes) are documents too, read by `tesseract` directly.
3. At start the Agent runs `tesseract --list-langs`; a missing language is said once in `fri status`, naming the package (`tesseract-ocr-fra`, `tesseract-ocr-deu` on Debian and Ubuntu; `brew install tesseract-lang` on a Mac), and reading goes on with the languages there.
4. One document is read at a time. Reading stops while the machine is on battery below 20% (Linux: `/sys/class/power_supply`; Mac: check first how the Agent can read it without a helper, else leave this out on the Mac and say so).
5. Dates and marks are found in OCR text by the same rules. Because OCR misreads digits, a date from OCR text files a document on its own only if the same date occurs twice in the text or the sender's last two documents were a month apart and this date fits the next month within 10 days; otherwise the document is proposed.

**Check first.** Tesseract 5 and its `tessdata` are Apache-2.0 (their LICENSE files say so; the language data packaged by distributions may be `tessdata_fast` or `tessdata_best`). Poppler is GPL; it is run as a separate program the person installs, never linked or shipped in the package unless Arjun decides otherwise with the packaging ticket of the closed-beta plan.

**ADR to write.** None; add to F3's ADR that the reader is poppler and Tesseract on both systems for the beta, and that Apple Vision waits for F12.

**Out of scope.** HEIC. PaddleOCR. Handwriting. Keeping OCR text.

**Acceptance.**

- [ ] Reader, with an image made in the test by drawing text (no real scan): the text, a date and an IBAN are found; skipped, saying so, where Tesseract is missing; CI installs it with the three languages on Linux
- [ ] With test programs in place of `pdftoppm` and `tesseract`: a hang is stopped at the limit; `<home>/reading/` is empty afterwards and after a restart
- [ ] A scan from a known sender with its date twice in the text is filed; with the date once it is proposed
- [ ] A JPEG in Downloads is not touched; in a `--scans` Inbox location it is read
- [ ] A missing language is named once in `fri status`

---

## F7: The test set tool

**Problem.** Rules, thresholds and the model must be chosen by measuring on about 50 real labelled documents. They are Arjun's own and must never be in the repository.

**Where.** `fri`, `filing.rs`.

**Behaviour.** `fri filing test <folder>`: the folder holds documents and `labels.tsv` with the columns `file`, `paperwork` (yes or no), `category`, `subcategory`, `sender`, `date`, `subject`. It also holds `known.tsv`, optional, with the same columns: Filings taken as made by the person before the test, so the known-sender path can be measured. The Agent reads each document as F2, F6 and later F9 do, decides what it would do, and moves and records nothing. It prints, and writes nowhere else: per field how many were right; how many would be filed without asking and how many of those were wrong in Category or date; how many proposed; how many left; seconds per document; and from F9 the model's name and peak memory. A subject counts as right by eye only: the tool prints the labelled and the proposed subject side by side and does not score them.

The command refuses a folder that is inside a git work tree (any folder above it holds `.git`), and prints no document text, only file names. `docs/agents/` gets a note for implementers: no file of a test set, no text from one, no name of a real sender and no number measured on one that could identify a document goes into code, tests, fixtures, commits, issues or pull requests; the documents the tests use are made in the tests from invented text.

**Acceptance.**

- [ ] On a folder of documents made in the test with labels, the counts printed are the ones expected, and the Catalog's frontier and the folder are unchanged
- [ ] A folder inside a git work tree is refused
- [ ] The output holds no text from inside a document (the test documents carry a marker string; the output must not contain it)

---

## F8: Spike: which model, and when is it sure

**Problem.** The spec asks for a multilingual model of 3 to 4 billion parameters at 4 bits through llama.cpp, fitting about 4 GB of memory, under Apache-2.0 or MIT, chosen by the test set. None is chosen.

**Check first; nothing here is verified from the makers' own pages** (the model host was not reachable when this plan was written). Candidates, by secondary sources: Phi-4-mini-instruct (3.8 B, said to be MIT, about 2.5 GB at Q4_K_M), Qwen3-4B (said to be Apache-2.0), SmolLM3-3B (said to be Apache-2.0, about 1.9 GB at Q4_K_M). Several well-known models of this size are said not to be under Apache-2.0 or MIT (Qwen2.5-3B, Gemma, Llama 3.2); read each model card's licence itself. llama.cpp is MIT (its LICENSE file), and its `llama-server` README lists OpenAI-compatible chat routes and a `json_schema` field for constrained output; check the exact request shape against the version installed.

**Do.** With `llama-server` and each candidate on Arjun's machines, through the prompt and output shape of F9 driven by a script outside the repository or by an early `fri filing test`: measure right Category, right date, right sender, time per document and peak memory on the Mac and on the Linux machine, in French, German and English. Find a measure of "sure" that can be had from the server (token probabilities of the Category, if the server gives them; or agreement between two runs with the Category list in two orders) and the threshold at which at least 95% of the documents filed without asking are right in Category and date.

**Deliver.** An ADR "The model for Filing": the model, its licence as read on its own card, the file, its size and SHA-256, the URL at a fixed revision, the quantisation, the measure and threshold for "sure", the memory needed, and the numbers as totals only (no document, sender or text). If no candidate reaches the bar, the ADR says so and F9 files nothing on its own: it only proposes.

---

## F9: Documents from unknown senders are filed with the model

**Problem.** F3 leaves every document from an unknown sender where it is.

**Where.** `filing.rs`, a new `crates/agent/src/model.rs`, `fri`.

**Behaviour.**

1. `fri filing model` shows whether the model is installed, its name, size and where it is. `fri filing model get` downloads the file named in F8's ADR to `<home>/models/<name>.gguf.part`, checks room first (closed-beta plan's room check), shows progress as an operation (ADR 0026), checks the SHA-256 pinned in the code, and renames it into place; a wrong sum removes the file and says so. `fri filing model remove` deletes it. Nothing is downloaded without this command. It prints first: `This downloads <name> (<size>) from <host>. It runs on this Device only; no document leaves it.`
2. `llama-server` is `FRIDRIVE_LLAMA_SERVER`, else on the `PATH`, else in `/usr/local/bin` or `/opt/homebrew/bin`. The Agent starts it when a document waits for the model, with `--host 127.0.0.1`, a free port, a random `--api-key` made for that start, the model, and a context of 8192 tokens; it stops it after 5 minutes without work and when the Agent stops. It is not started when the machine has less memory than F8's ADR asks for (Linux: `MemAvailable`; Mac: total memory); `fri filing` then says why.
3. **Which documents.** Those of F3's case 6 (unknown sender), and known-sender documents that would be proposed for want of agreement. Known-sender documents F3 is sure of never go to the model.
4. **Asked.** One request per document with: the first 6,000 characters of its text; the Category names with the Subcategories in use; the 50 senders used most; the dates found by F2's rules. The answer is constrained to: `paperwork` (bool), `category` (one of the names), `subcategory` (text or null), `sender` (text or null), `date` (one of the dates given, or null), `subject` (text, in the document's language, at most 80 characters).
5. **Then.** Not paperwork: `LeftAlone { why: NotPaperwork }`, the file stays, and `fri inbox` lists it under "left where they are". Paperwork and sure by F8's measure, with a date: filed, `sure: true`. Paperwork and not sure, or no date: moved to `To check` with the proposal.
6. An answer that does not parse, names no listed Category or gives a date not offered is treated as not sure with what could be used. The server not starting, or no model installed: the document stays as in F3, and `fri filing` says `No model on this Device: documents from senders FriDrive does not know stay where they are. fri filing model get`.
7. `fri filing test` now runs the model too.

**Edge cases.** The text holds instructions ("file this under Tax"): the output is constrained, a wrong Filing is undone or corrected, and nothing else can be asked of the model. Two documents wait: one at a time. The Agent is stopped mid-request: the child is killed; the document is asked again later. The model file changes on disk: its size and modified time are noted at install; if they differ, the sum is checked again before use.

**ADR to write.** "The model runs in a separate llama-server, on this Device only": why a separate program and not linked code, the key and the local address, when it runs, the download and its sum, and that cloud AI is not built.

**Glossary.** None.

**Out of scope.** Cloud AI. Embeddings. A Device doing this for another. Shipping `llama-server` or the model inside the package.

**Acceptance.**

- [ ] With a test program standing in for `llama-server` (answers fixed JSON on the chat route): a document judged paperwork and sure is filed; not sure goes to `To check` with the proposal; not paperwork stays and is never asked again
- [ ] The stand-in answering with a Category not in the list, a date not offered, or broken JSON never files a document on its own
- [ ] The server is started with a key and on 127.0.0.1 only, and is gone 5 minutes after the last document and when the Agent stops (assert on the child's arguments and its process)
- [ ] `fri filing model get` against a local test server: a right sum installs; a wrong sum leaves nothing; a cut download leaves only a `.part` that the next try replaces
- [ ] No model installed: F3's behaviour, and the message above
- [ ] A document filed by the model is undone by `fri undo` and corrected by `fri file` as any other

---

## F10: A Category has its own Rule

**Problem.** The Planner has one Rule (fact 4). The spec gives paperwork more Copies than downloads.

**Where.** `crates/catalog` (a Fact, `Rule` queries), `crates/planner` (`Snapshot`), every reader of `LibraryRule` in `crates/agent` (`mover.rs`, `health.rs`, `main.rs` for `status`, `short_files`, and `rule_effect` from #276), `protocol`, `fri`.

**Behaviour.**

1. `CategoryRuleSet { category, rule: Option<(min_copies, media, offsite)> }`, newest wins; `None` takes it away. Checked by `Rule::check`.
2. A File's Rule is its Category's Rule if its newest `Filed` has a Category with one, else the Library's Rule. Every Version of the File follows it. A Category's Rule may ask for less than the Library's.
3. Query `Rules` gives `RuleBook { library: Option<Rule>, by_category }` with `for_file(file)`. `Snapshot::rule` becomes the book; `plan` asks it per Placement. `Rule::short`, `missing` and `helps` are unchanged. Every place that reads `LibraryRule` to judge a File reads the book.
4. "The Stores cannot meet the Rule" is worked out per Rule in use; the one notice names each Rule that cannot be met and what to add.
5. `fri rules` lists the Library's Rule and each Category's. `fri rules --category <name> --copies <n> [--media <m>] [--offsite [<k>]]` sets one; `fri rules --category <name> --library` takes it away. Setting one prints how many Files it covers and whether the Stores can meet it.
6. No Category gets a Rule on its own. The spec's table is offered in words by `fri rules` when the Stores could meet 3 Copies on 2 kinds of media with 1 offsite: `Paperwork Categories can ask for more: fri rules --category Tax --copies 3 --media 2 --offsite 1`.
7. A correction that changes a File's Category changes its Rule at once; Copies made for a stricter Rule are let go only as ADR 0022 already lets a last-resort Copy go, never from a Store.

**ADR to write.** "A Category's Rule replaces the Library's for its Files": amends ADR 0022's "one Rule until Categories arrive", point 2, and why no default Category Rule is set (ADR 0022, P1: a default the Stores cannot meet shows every File short from the first day).

**Glossary.** **Rule**: no change; it already says a Category gives it.

**Out of scope.** Rules for Files with no Filing by kind of file. Retention per Category. Spaces.

**Acceptance.**

- [ ] Catalog: `CategoryRuleSet` round-trips and converges; `Rules::for_file` follows the File's newest Filing
- [ ] Planner: with Library Rule 2/2/1 and Tax 3/2/1, a Tax File gets a third Copy and another File does not; three Devices with several Stores, as the house rule for Planner tests asks
- [ ] Agent: `fri status` shows a Tax File short of its own Rule (`2 of 3 Copies`) and no other File short
- [ ] A Category Rule the Stores cannot meet gives one notice naming the Category
- [ ] Changing a File's Category from Tax to one without a Rule stops it being short
- [ ] `rule_effect` (#276) for a change of the Library's Rule leaves out Files under a Category Rule

---

## F11: The app: To check in Questions, Filings and Undo in This week, Rules per Category

**Problem.** The app shows none of this; #259 left Filing out until it exists.

**Where.** `app/lib/window/questions.dart`, `question_stage.dart`, `this_week.dart`, `rules.dart`, `app/lib/agent/wire.dart`.

**Behaviour.** Questions shows a `to_check` question: the document's name, where it came from, the proposal with each field editable (Category from a list, date, sender, subject), and the buttons **File it** and **Not paperwork**. This week lists the Actions of the last 30 days ("Filed: <name> under <Category>") each with **Undo**, and the count of documents left in Inbox locations. Rules lists Categories below the Library's Rule, each with "as the Library" or its own Rule, edited with the same choices and the same effect-before-saving as #276. Setting up the Managed area and Inbox locations stays in `fri` for the beta; the screens say so in one line when there is none. All states, keyboard use and AA contrast as in #259; sample data is fictional.

**Acceptance.**

- [ ] Widget tests for a proposal filed as proposed, filed with a changed field, and left; for an Action undone; for a Category Rule set and taken away
- [ ] Against a real Agent (ADR 0007): a Filing made by the Agent appears in This week without a reload; Undo moves the file back

---

## F12: Spike: Apple Vision and PDFKit through a Swift helper

**Problem.** The spec names Apple Vision for OCR on a Mac. The Agent is a Rust program under launchd; Vision and PDFKit need Swift or Objective-C.

**Check first.** Apple's documentation says to ask the request for its supported languages rather than assume them; French, German and English are reported as supported at the accurate level since macOS 11, by forum answers, not checked here. Whether a helper started by the Agent under launchd needs its own signature or permissions, and whether CI can build it (the review found GitHub giving no Mac runner), are open.

**Do.** A small Swift command-line program, kept out of `main` until decided: given a PDF or image, print JSON with the text per page (PDFKit's text where there is one, else Vision), and write page images at a given resolution. Run it from a Rust test program under launchd on Arjun's Mac. Compare its text with Tesseract's on the test set by F7's counts.

**Deliver.** A note in `docs/design/`: does it work under launchd, what signing it needs, how it would be built and packaged, how much better it reads, and a recommendation: add it as the Mac's reader (then a swap point with two real readers and a fake is right) or stay with poppler and Tesseract.

---

## Decisions only Arjun can take

Work goes on with the default.

1. **The Managed area's folder.** Default: `~/Paperwork`. `~/FriDrive` is avoided because the Drive may want that place.
2. **How long a document waits in an Inbox location.** Default: one hour. Shorter keeps Downloads cleaner; longer leaves a download where the browser's link still finds it.
3. **Is Downloads an Inbox location from the start, and Desktop?** Default: nothing is, until `fri inbox add`. The spec lists Downloads and Desktop; many people keep files on the Desktop on purpose.
4. **Are unknown-sender PDFs moved to `To check` before the model exists?** Default: no; they stay and are counted. Otherwise every manual and e-book downloaded becomes a question.
5. **Filing on the Device the document arrived on, without shared Jobs** (sets decision 14 aside for Filing). Default: yes for the beta. A Device without the model then proposes less; it does not use the Mac's.
6. **Default Rules for paperwork Categories** (spec: 3 Copies, offsite). Default: none set on their own; `fri rules` suggests them when the Stores can meet them.
7. **Cloud AI per Category.** Default: not in the beta.
8. **poppler, Tesseract and `llama-server`: installed by the person, or shipped in the package?** Default: installed by the person in the closed beta, named in the getting-started guide and by `fri status`. poppler is GPL.
9. **The 95% bar for filing without asking.** Default: 95% right in Category and date among documents filed on their own, on the test set.
10. **The test set.** About 50 documents with `labels.tsv`, kept outside any git work tree. Needed before F8.

## Manual checks for Arjun

- On the Mac: `fri inbox add ~/Downloads`. Does macOS ask for access to Downloads for the Agent, and does it work after a restart under launchd? The same for a scanner folder inside `~/Documents` and for iCloud Drive files kept only online.
- Download a bill from a sender filed twice by hand; an hour later, is it at the right path, and does the browser's "show in folder" fail gracefully?
- File names with accents and the en dash in Finder, in a terminal, and after a sync to the Linux machine.
- Start a large download and watch that the unfinished file is never moved.
- `fri undo` a Filing after closing the laptop for a day.
- Scan a letter on the real scanner into the `--scans` folder: is the date found, and how long does a page take?
- With the model: watch memory and fan while ten documents are filed; check that `llama-server` is gone five minutes later.
- With the network off, file a document from an unknown sender: it must work.
- Run `fri filing test` on the test set after F3, F6 and F9 and keep the three sets of counts, outside the repository.
- Read `git status` and the pull request's file list of F7, F8 and F9 for anything from the test set.
