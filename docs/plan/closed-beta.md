# The closed beta: plan

Written 2026-12-24 against `main` at 91439d8, after the beta readiness review of the same day. This file is the entry point for everything the closed beta waits for. It holds the must-fix tickets in full. The four features the beta also waits for each have a plan of their own:

- [`drive.md`](drive.md): the Drive, in Finder and in Linux file managers
- [`duplicates.md`](duplicates.md): Merges of Files proven equivalent
- [`filing.md`](filing.md): Filing into the Managed area
- [`stores-s3-icloud-google.md`](stores-s3-icloud-google.md): S3, iCloud and Google Drive Stores

Line numbers are those at 91439d8 and are hints only: find the function by name.

## 1. Goal

A closed beta of FriDrive for a few people Arjun invites, on Mac and Linux.

**What the beta is.** Testers are comfortable with a terminal and keep the backup they already have. They install one package per Device, make a Library with `fri init`, add folders and Stores with `fri`, and use the app to see that all is well, search, look at history and manage Devices, Stores and the Rule. They report what goes wrong.

**What the beta is not.** No first run inside the app (slice 7 of #259): a Library is made, joined and recovered with `fri`. No Paperless, no Apple Photos, no Spaces or sharing, no phones. No automatic updates. Not a tester's only backup.

**The beta opens when all of this is true:**

1. Every ticket in section 3 is merged, and `main` is green on Linux for the merge commit.
2. The four feature plans above are done, each by its own definition of done.
3. Arjun's tasks in section 5 are done: the real Proton check (#178), the Mac hands-on checklist, and the unattended weeks on the final build with no failure.
4. A release made by the release workflow exists for Linux and for the Mac, the Mac one signed and notarised (section 4, decision 6, says what happens if the Apple account is late).
5. The getting-started guide and the list of known limits (section 6) match that release.

**The overall order.** The must-fix tickets come first, then the features. Arjun starts his unattended run on the must-fix build as soon as it exists (section 5), and starts the count again on the final build with the features in it, because the features touch his files.

**The features, in order.** Ticket ids: T1 to T8 in `stores-s3-icloud-google.md`, DR1 to DR11 in `drive.md`, DU1 to DU8 in `duplicates.md`, F1 to F12 in `filing.md`.

1. The Stores (T) and the Drive (DR), at the same time. The Stores stand on the Store interface and the Planner as they are. The Drive's Linux part goes first; on the Mac it needs the Apple Developer account for its extension, so DR7 waits until Arjun has made the account (section 5).
2. What only adds or reads: DU1 and DU2 (content ids, the dry run, the same bytes stored once), F1 and F2 (filing by hand, reading a PDF). They may be built beside the Drive.
3. Filing on its own: F3 to F6, then the test set and the model (F7 to F9) and Rules per Category (F10).
4. Merges: DU3 to DU7. DU3 needs F1 and F4, as it merges only filed documents in the Managed area and uses the same Actions and Undo. It does not need the Drive: no file in a person's own folder is ever replaced by a Placeholder.
5. The app's parts (T7, DR11, F11, DU7) as soon as what they show exists; the spikes (T5, DR7, F8, F12, DU8) as soon as what they need is there.

Each feature adds kinds of changes to the Catalog. Ticket 11 says how a later ticket raises the format number; only one such raise is merged at a time, and the number is taken at merge, not when the work starts.

### How to work through this plan

- **One ticket, one session, one pull request.** Branch from `main` as `<issue number>-<short name>`. File the ticket as a GitHub issue first (`docs/agents/issue-tracker.md`), with the ticket's text, as a sub-issue of one parent issue "Closed beta: the must-fix points"; a ticket that names an existing issue closes it.
- **Read first, every time:** `CLAUDE.md`, `GLOSSARY.md`, this file's head and the ticket, the ADRs the ticket names, and the code it names. Tickets that touch the Catalog also read `docs/design/catalog.md`; tickets that touch the socket protocol read ADR 0026; tickets that touch the app read ADR 0030.
- **Smallest complete change** (CLAUDE.md). Tests go through module interfaces: the Catalog's and the Vault's public calls, the Planner's `plan`, the Agent's socket (`crates/agent/tests`), `fri`'s rendered text, the app's widget tests. Each ticket lists tests that fail before the change and pass after. Write the test first and see it fail.
- **Verify before the pull request:**

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  # when app/ or the protocol changed:
  cargo build -p fridrive-agent
  cd app && flutter pub get --enforce-lockfile \
    && dart format --output=none --set-exit-if-changed lib test \
    && flutter analyze && flutter test
  ```

  Run as root (as in some containers), `a_store_folder_that_takes_no_writes_says_so` fails because root ignores read-only folders; that is not the ticket's fault. Any other failure is, until shown flaky; a flaky test is noted in ticket 21's issue with its log, never retried in silence.
- **The socket protocol.** A ticket adds calls and optional fields without raising `PROTOCOL_VERSION` (ADR 0026, point 12). The Agent, `fri` and the app ship in one package, and the release checklist (ticket 14) raises the version once per release when anything was added. A test in the app compares the names in the Dart client with the Rust source, so every new Alert kind, problem kind, reason and event must be added in `app/lib/agent/wire.dart` in the same pull request.
- **Arjun's Library must carry over.** Arjun runs FriDrive on real Devices. No ticket may need him to make a new Library, re-add a Store or run a command to migrate. Each ticket says what happens to an existing Library on upgrade. Until the first release, ADR 0028 holds for him: he updates all his Devices together.
- **Words.** Use GLOSSARY.md terms exactly in code, tests, `fri` text, issues and commits. The app's text follows the app's own plain words as it does today ("device", "place", "copy"). Texts given in quotes in a ticket are to be used as written.
- **Stop and ask Arjun** (comment on the issue, leave the pull request as a draft) when: a ticket's decided behaviour cannot be built as written, or conflicts with an ADR; a change would delete, move or rewrite anything in a Library, a Vault, a Store or a watched folder that the ticket does not name; a Catalog change beyond the ticket's is needed; a secret or an account is needed; or a test shows data loss the ticket does not cover. Do not work around any of these.

## 2. Order and dependencies

Sizes: S is a small change in one place, M touches several modules or needs care, L is the largest here.

| # | Ticket | Review | Size | After | Main files |
|---|---|---|---|---|---|
| 01 | Merge #275, protocol 13, merge #276 | PRs | S | none | `protocol`, `app/lib/agent/wire.dart` |
| 02 | After a recovery, a Copy whose packs are gone is recorded lost | A1 | S | none | `agent/src/mover.rs`, `vault` |
| 03 | A Copy in a Store whose Device was removed does not count | A2 | M | 01 | `catalog/src/lib.rs`, `agent/src/main.rs`, `fri`, app |
| 04 | A File whose newest Version has no Copy left is an Alert | A3 | S | 03 | `catalog`, `agent/src/main.rs`, `protocol`, `fri`, app |
| 05 | `status` stays readable however much is wrong | A4 | M | 04 | `agent/src/main.rs`, `events.rs`, `protocol`, `fri`, app |
| 06 | Removing a Device says what it does not do | A5 | S | 01 | `fri`, `app/lib/window/devices.dart`, ADR 0010 |
| 07 | What is skipped is narrower, and is said | B6 | M | none | `agent/src/folders.rs`, `protocol`, `fri` |
| 08 | `fri trash`, and `fri restore` of a folder | B7 | M | none | `fri` |
| 09 | `fri folders` and `fri unwatch` | B9 | M | 07 | `agent/src/folders.rs`, `protocol`, `fri` |
| 10 | Adding a folder never fills the disk | B8 | M | 09 | `agent/src/folders.rs`, `protocol`, `fri` |
| 11 | The Catalog and every Device's changes carry a format number | C10 | L | 03 | `catalog`, `agent`, `protocol`, `fri`, app, ADR 0031 |
| 12 | A Version records its file's mode | goes along | M | 11 | `catalog`, `agent/src/folders.rs`, `get.rs` |
| 13 | A damaged newest pack no longer stops the Agent | goes along | M | none | `vault` |
| 14 | A version number, `fri` finds its Agent, and says what to do when none runs | C11 | S | none | `Cargo.toml`, `fri/src/service.rs`, `protocol` |
| 15 | The release workflow and the Linux package | C11 | M | 14, 22 | `.github/workflows/release.yml`, `packaging/linux` |
| 16 | The Mac package | C11 | M | 15 | `release.yml`, `packaging/macos` |
| 17 | The Mac package is signed and notarised | C11 | S | 16, Arjun's secrets | `release.yml` |
| 18 | The getting-started guide and the known limits | C12 | S | 07 to 10, 15, 16 | `docs/`, `README.md`, `app/lib/window/status_line.dart` |
| 19 | A way to report a security problem | C13 | S | none | `SECURITY.md` |
| 20 | A restarted Agent takes its lock | D17 | S | none | `agent/src/main.rs` (`lock`), tests |
| 21 | The flaky tests: #240, #266 and two recovery tests | D17 | M | none | `crates/agent/tests` |
| 22 | CI is pinned and locked, and the Mac no longer blocks a merge | D17 | S | none | `.github/workflows/ci.yml` |

**What can run at the same time.** Six lanes, each in order inside itself; different lanes can be worked at once:

- **Counting:** 01, then 03, 04, 05, then 11, 12. (02 any time; it shares only `mover.rs` with nothing else here.)
- **Folders:** 07, 09, 10. All three change `folders.rs`.
- **`fri` only:** 06 (after 01) and 08.
- **Vault:** 13.
- **Release:** 14, 22, 15, 16, 17, then 18; 19 any time.
- **Tests:** 20, 21.

Four files are changed by most tickets, mostly by adding to them: `crates/protocol/src/lib.rs`, `crates/agent/src/main.rs`, `crates/fri/src/main.rs` (its `USAGE` text and command match) and `app/lib/agent/wire.dart`. Lanes will meet there. Rebase on `main` before asking for review and keep additions together, so the conflicts stay small.

Nothing waits for ticket 17 but the opening of the beta itself.

## 3. The tickets

---

### 01: Merge #275, raise the protocol to 13, merge #276

**The problem.** #276 (the Rules screen) and #275 before it add fields the new app cannot do without, while Agent and app both still say protocol 12. A new app with an older Agent drops the connection at "Let a device in" instead of saying which to update.

**Where.** `crates/protocol/src/lib.rs`: `PROTOCOL_VERSION`, `OLDEST_PROTOCOL` (lines 23 and 28). `app/lib/agent/wire.dart`: `protocolVersion`, `oldestProtocol` (lines 12 and 13). `crates/protocol/tests/wire.rs`. ADR 0026, points 12, 21 and 23.

**Decided.**

1. Merge #275 as it is.
2. On the branch of #276 (`274-rules`), rebased on `main`: set `PROTOCOL_VERSION` and `OLDEST_PROTOCOL` to 13 in Rust, `protocolVersion` and `oldestProtocol` to 13 in Dart, and change the sentence in #276's ADR 0026 point 23 and in #275's point 21 that says the version stays 12: the two together raise it to 13, because the app reads the cost returned with an approval and `rule_effect` without a fallback. Then merge #276.
3. `HELLO_WITHOUT_RANGE` stays 11.

**Edge cases.** An app or `fri` at 13 with an Agent at 12, and the reverse, must each say which side to update, as `WrongProtocol` does today. Nothing else changes.

**Tests.** The existing tests of `hello` with ranges (`crates/protocol/tests/wire.rs`, `app/test/agent/connection_test.dart`) pass with 13. Add nothing new.

**Out of scope.** The nit in the review (saving a Rule and picking another at once can show "changed elsewhere"): file it as an issue.

**Arjun's Library.** Unchanged. He installs Agent, `fri` and app from the same commit.

- [ ] #275 is merged unchanged
- [ ] Rust and Dart both say 13 for newest and oldest; ADR 0026 says why
- [ ] A client at 12 against this Agent, and this client against an Agent at 12, each get the update message
- [ ] #276 is merged; `cargo test --workspace` and `flutter test` pass on the merge

---

### 02: After a recovery, a Copy whose packs are gone from a Store is recorded lost

**The problem.** A recovered Device counts Copies in Stores whose packs it never held in its own Vault. The Store check skips exactly those. Reproduced: with every data pack deleted from both disks after `fri recover`, `fri status` stayed ok, nothing was short, no Alert came, and `fri get` failed. FriDrive said safe when nothing was.

**Where.** `crates/agent/src/mover.rs`, `Worker::lost` (near 4749):

```rust
let Some(names) = self.pack_names(copy) else { continue; };
if lost_versions.contains(&copy.version)
    || names.iter().all(|(_, name)| held.contains(name.as_str()))
{
    continue;
}
```

`pack_names` (near 4900) gives the packs of *this* Vault that hold a chunk of the Version. For a Version this Vault never held the list is empty, `all` is true, and the Copy is passed over. A Version that shares some chunks with one this Vault holds gives a list that is not empty but not complete, and is passed over too. `pack_names` already notes both in `self.unplaced` (a Version with a chunk this Vault holds in no pack). `put_before` (near 4009) guards the same case with `places.iter().all(|p| !p.is_empty())`. Below the skip, the code already does the right thing for such a Version: it asks this Vault's own map, then the maps in the Store's Catalog Copies (`fridrive_vault::mapped_into`), and records `CopyLost` when no map places every chunk in a pack the Store lists.

**Decided.**

1. The skip is taken only when this Vault places every chunk: the Version is not in `self.unplaced` and every name is held.

   ```rust
   let all_held = names.iter().all(|(_, name)| held.contains(name.as_str()));
   if lost_versions.contains(&copy.version)
       || (all_held && !self.unplaced.contains(&copy.version))
   {
       continue;
   }
   ```

   (Take `all_held` first; `names` borrows `self`.) An empty file has no chunks, is not unplaced, and is still skipped, which is right.
2. A pack another Vault put is checked for its length as well as its name, chunk by chunk. A mapped chunk is held when the Store lists its pack and the chunk ends within the length listed; a Copy is lost only when one of its chunks is held in no way any map gives, this Vault's own map and the Store's taken together. So a pack cut short costs only the Copies of Versions with a chunk cut off, and a Copy that can still be read is never recorded lost. `fridrive_vault::all_mapped_into` (`crates/vault/src/lib.rs`) is given the length the Store lists for a pack instead of whether it lists it; no other public call is needed.
3. The maps read from the Store's Catalog Copies are kept between checks. Today they are read at most once per check, and only when needed; after this change a recovered Device needs them at every check (every 10 minutes on a disk), and reading means decrypting whole Catalog Copies. Keep in the `Worker` the maps last read and the names of the `catalog-…` packs of other Vaults the Store listed then (their names carry the Vault id; this Vault's own are left out, since its own map comes from the Vault). Read again only when that set of names differs. A read that passes a Catalog Copy over (`passed_over` not empty), or finds none that reads, keeps nothing: the Copies the maps that did read place whole are told, the rest are left as they are, the log says so once, and the check counts as done, so Proton Drive is asked again only at the next one.

**Edge cases.**

- A Version whose content in the Catalog does not parse: `pack_names` gives `None` and it is passed over, as ADR 0029 decision 9 has it. Unchanged.
- A Store whose Catalog Copies cannot all be read: a Copy that no map read places whole is left as it is (point 3), so nothing is recorded lost on a doubt.
- A Copy that waits for its Catalog Copy (`Placement::unmapped`) is checked like any other, as today.
- This Device's own Versions, all in its own packs: the path taken is the same as before, so nothing gets slower for a Device that never recovered.
- Proton: the check runs once a day (`PROTON_CHECK`), so a pack gone from Proton is seen within a day. That is as for own packs.

**Tests.** Add to `crates/agent/tests/recover.rs` (it uses the helpers already there: `start`, `start_env`, `until_both_hold`, `data_packs`, `status_until`):

```rust
/// A recovered Device never held the packs of the Versions it recovered:
/// when they go from every Store, it finds out at the next check.
#[tokio::test]
async fn packs_gone_from_the_stores_after_a_recovery_are_found_without_any_fetch() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [home, watched, disk1, disk2, new_home] =
        ["home", "watched", "disk1", "disk2", "new"].map(|name| real.join(name));
    for dir in [&watched, &disk1, &disk2] {
        std::fs::create_dir(dir).unwrap();
    }
    let tax = watched.join("tax.pdf");
    let agent = start(&home).await;
    let mut client = agent.client().await;
    let phrase = client.init().await.unwrap().recovery_phrase;
    client.confirm_phrase().await.unwrap();
    client.add_store(&disk1, true).await.unwrap();
    client.add_store(&disk2, true).await.unwrap();
    client.set_rule(Rule { min_copies: 3, media: 1, offsite: 0 }).await.unwrap();
    std::fs::write(&tax, b"as filed".repeat(1000)).unwrap();
    client.add(&watched).await.unwrap();
    let key: [u8; 32] =
        std::fs::read(home.join("keys/library.key")).unwrap().try_into().unwrap();
    until_both_hold([&disk1, &disk2], &key, 1).await;
    drop(client);
    drop(agent);
    std::fs::remove_dir_all(&home).unwrap();

    // The recovered Device never fetches: nothing may be kept in its Vault.
    let env = [("FRIDRIVE_CHECK_MS", "100"), ("FRIDRIVE_KEEP_FREE_PERCENT", "100")];
    let agent = start_env(&new_home, &env).await;
    let mut client = agent.client().await;
    client.recover(&phrase, &[disk1.clone(), disk2.clone()]).await.unwrap();
    client.set_rule(Rule { min_copies: 2, media: 1, offsite: 0 }).await.unwrap();
    let before = client.versions(&tax).await.unwrap();
    assert_eq!(before.versions[0].stores.as_ref().unwrap().len(), 2);

    for disk in [&disk1, &disk2] {
        for pack in data_packs(disk) {
            std::fs::remove_file(pack).unwrap();
        }
    }
    // With a deadline, not a sleep: the checks run every 100 ms.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let after = client.versions(&tax).await.unwrap();
        if after.versions.iter().all(|v| v.stores.as_ref().unwrap().is_empty()) {
            break;
        }
        assert!(Instant::now() < deadline, "Copies still count on packs that are gone");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let status = status_until(&mut client, |s| s.files_short == 1).await;
    assert_eq!(status.short[0].copies, 0);
}
```

Also:

- The same with only one of the two disks emptied: that disk's Copy is recorded lost, the other's still counts.
- Two Versions in one pack, cut one byte short: the Copy whose last chunk is cut is recorded lost, the other still counts and `fri get` still reads it (point 2).
- A Vault test for `all_mapped_into`: from a pack cut short, it tells whole just the Versions that still read from it.
- Proton tests (`proton.rs`) that count the CLI's calls: with a Catalog Copy left half put, and with none that reads, a check is not run again before its interval, and nothing is recorded lost.
- An Agent test that the Store's Catalog Copies are not read again while their names are unchanged, shown from outside: after the first check has run, cut one `catalog-…` pack of the lost Device short (its name stays), then delete a data pack. The next check still records that Copy lost, which it could not if it had to read the Catalog Copies again (a Copy is not recorded lost while a Catalog Copy cannot be read).

**ADRs and docs.** ADR 0009 says the Rule "counts only what the Stores hold": add one sentence that a recovered Device checks the Copies it took over against the maps in the Stores' Catalog Copies. The `mover.rs` module docs where they describe the check.

**Out of scope.** Marking a Copy lost when a `get` proves a Store's pack does not decrypt (file an issue: "A `get` that finds a Store's Copy unreadable does not record it lost"). Checking another Vault's packs by hash: the Catalog Copy's map holds no pack hash.

**Arjun's Library.** No format change. On a Device of his that was recovered, the first check after the upgrade may record Copies lost that were gone all along; that is the fix working, and the Planner then copies them again where it can.

- [ ] The test above fails on 91439d8 and passes
- [ ] One emptied disk loses only its own Copies
- [ ] A pack cut short in a Store, put by another Vault, costs there the Copies with a chunk cut off, and no other
- [ ] A Device that never recovered runs the same checks as before; the existing `recover.rs`, `copies.rs` and `proton.rs` tests pass unchanged
- [ ] The Store's Catalog Copies are read once while unchanged, not at every check

---

### 03: A Copy in a Store whose Device was removed does not count until a Device takes the Store over

**The problem.** Removing a Device records the Copies in its Vault lost, but only those the removing Device knew of. If Device A removes B while a third Device C holds changes of B that A has not seen, B's newest Files arrive at A later with their Copies in B's Vault still counting, for good: the Rule reads as met by a Vault that is gone and the Copies are never made again. Reproduced at the Catalog. The same doubt holds for B's other Stores: a disk or a Proton folder only B reached is checked by no Device once B is removed, yet `plan`, `counted` and `fri status` count its Copies. Only the Planner's `released` leaves them out.

**Where.** `crates/catalog/src/lib.rs`: `Placements` (near 1450) and the other queries that read `copies.held = 1` (`HoldersOf` near 940, `HeldIn` near 910, `KeptInVaults`, `LastCopies`). `crates/planner/src/lib.rs`: `released` (near 177) already filters on `Snapshot::removed`. `crates/agent/src/library.rs`: `removal` (801). `crates/agent/src/main.rs`: `status`, `short_of_rule`, `stores_now`, `remove_store`. `StoreStatus` in the protocol.

**Decided.** One rule, read from the Catalog's tables as they are, with no new kind of change:

> A Copy in a Store whose Device is removed does not count. It counts again from the moment a current Device reaches the Store (`StoreReached`, `ProtonReached`: ADR 0023, ADR 0024). A Vault is never reached by another Device, so its Copies never count again.

1. **In the Catalog.** `Placements` leaves such a Copy out of both `Placement::stores` and `Placement::unmapped`: join `stores` and leave out rows whose `stores.device` is in `removed`. Do the same in every query that says which Copies count or can be used (`HoldersOf`, `KeptInVaults`, `LastCopies`). `HeldIn` says what a Store holds and keeps them. Add one query, `Unreached`, that gives these Copies (Version and Store), as `Waiting` gives the waiting ones, for `status` and for the guard in point 4.
2. **Nothing is recorded.** No `CopyLost` is written for them. Whether they count follows from `removed` and from which Device reaches the Store, so every Device with the same changes counts the same Copies, whatever order the changes came in and whatever any clock said. `removal()` in `library.rs` still writes its `CopyLost` facts; leave it as it is.
3. **The Planner and the Mover need no change**: they plan by `Placements`. `released` keeps its own filter. Because these Copies are not planned as held, the Planner makes the Copies again in the Stores of current Devices where the Rule needs them.
4. **`remove_store` of such a Store.** The guard that refuses to retire a Store holding the only Copy of a Version must still see these Copies: count from `Unreached` for a Store whose Device is removed. The refusal's text for that case: "{n} Versions have their only Copy in {store}, which Device {name} reached before it was removed. To keep them, add it on a Device it is connected to: `fri store add {path}` (or `fri store add --proton {folder}`). Retire it with --lost only if it is gone for good."
5. **`status`.** `StoreStatus` gets `device_removed: bool` (left out when false) and `copies_unreached: u64` (left out when zero). `fri status` adds under such a Store:

   ```
       its Device was removed: its 214 Copies do not count until a Device takes it over
       (`fri store add /media/backup` on the Device it is connected to), or it is retired
       (`fri store remove`)
   ```

   For a Proton Store the command shown is `fri store add --proton <folder>`. A removed Device's Vault is not listed as a Store today; keep that.
6. **The app.** The row of such a place says: "The device that used this place was removed. Its copies do not count until you add the place on another device." No button.

**Edge cases.**

- A Device that joins again in its own place (`--replacing`): its old self is removed, so the disks and Proton folders it reached stop counting until it adds them again. Check what `rejoin.rs` does today. If the Device joining again already reaches its former Stores as part of joining, nothing more is needed. If not, `fri join` on that Device ends with: "The Stores this Device reached before do not count until it adds them again: " followed by one `fri store add …` line per Store. Do not make it reach them on its own in this ticket.
- A recovered Device whose takeover waits for its code (ADR 0023): the lost Devices are current, not removed, so their Stores count as today.
- A removal applied, then taken back by a merge that changes whose changes count (`standing`): the rule reads the tables, so it follows.
- A Store that is retired is left out of everything already.
- `fri versions` and the app's history list only the Stores whose Copies count, so such a Store is not shown as holding the Version.

**Tests.** Add to `crates/catalog/tests/removal.rs`:

```rust
/// B's newest File reaches only C before A removes B: wherever it arrives
/// later, its Copy in B's Vault does not count.
#[tokio::test]
async fn a_copy_in_a_removed_devices_vault_the_remover_had_not_heard_of_does_not_count() {
    let ((a, da), (b, db), (c, dc)) = (open(1), open(2), open(3));
    let all = || vec![
        Fact::DeviceApproved { device: da },
        Fact::DeviceApproved { device: db },
        Fact::DeviceApproved { device: dc },
    ];
    for catalog in [&a, &b, &c] {
        catalog.record(Origin::User, all()).await.unwrap();
    }
    let (va, vb) = (StoreId::new(), StoreId::new());
    a.record(Origin::User, vec![
        Fact::StoreAdded { store: va, kind: StoreKind::Vault { device: da, vault: [1; 16] } },
        Fact::RuleSet { min_copies: 1, media: 1, offsite: 0 },
    ]).await.unwrap();
    b.record(Origin::User, vec![
        Fact::StoreAdded { store: vb, kind: StoreKind::Vault { device: db, vault: [2; 16] } },
    ]).await.unwrap();
    for _ in 0..2 {
        for (x, y) in [(&a, &b), (&b, &a), (&a, &c), (&c, &a), (&b, &c), (&c, &b)] {
            send(x, y).await;
        }
    }
    // B saves a File; only C hears of it before B is lost.
    let (file, version) = (FileId::new(), VersionId::new());
    b.record(Origin::User, vec![
        Fact::FileAdded { file, path: "/home/u/thesis.pdf".into() },
        Fact::VersionAdded {
            file, version, path: "/home/u/thesis.pdf".into(),
            content: b"x".to_vec(), size: 1, modified_ms: 1,
        },
        Fact::CopyAdded { version, store: vb },
    ]).await.unwrap();
    send(&b, &c).await;
    // A removes B knowing of no Copy in B's Vault.
    a.record(Origin::User, vec![Fact::DeviceRemoved { device: db }]).await.unwrap();
    for _ in 0..3 {
        send(&a, &c).await;
        send(&c, &a).await;
    }
    for catalog in [&a, &c] {
        let placements = catalog.read(Placements).unwrap();
        let stores = catalog.read(Stores).unwrap();
        let rule = catalog.read(LibraryRule).unwrap().unwrap();
        assert_eq!(placements.len(), 1, "the File itself is kept");
        assert!(placements[0].stores.is_empty(), "the Copy in the removed Device's Vault counts");
        assert_eq!(rule.missing(&placements[0], &stores), 1);
    }
}
```

`open` and `send` are, with the helpers that file has already or these:

```rust
fn open(n: u8) -> (Catalog, DeviceId) {
    let key = DeviceKey::from_bytes(&[n; 32]);
    let device = key.device();
    (Catalog::open(Db::Memory, LIBRARY, key, Arc::new(Fixed)).unwrap(), device)
}
async fn send(from: &Catalog, to: &Catalog) -> MergeReport {
    to.merge(from.ops_after(&to.frontier().unwrap()).unwrap()).await.unwrap()
}
```

Also:

- Catalog test: B has a local-disk Store holding a Copy. After B is removed the Copy is in neither `stores` nor `unmapped` and is in `Unreached`; after `StoreReached { store, device: A, path }` it is in `stores` again.
- Catalog test: the two tests above give the same `Placements` when the changes are merged in the opposite order.
- Planner test: a Version held in A's Vault and in removed B's disk Store, `--copies 2`, A with a disk of its own: A's disk gets a move.
- Agent test (three Agents, as `rejoin.rs` and `sync.rs` start them): A removes B without having B's newest File, C has it; after A and C sync, `status` on A and on C lists the File as short (`0 of 1 Copies`, with a Rule of one Copy).
- Agent test: `remove_store` of a removed Device's disk Store that holds the only Copy of a Version is refused with the text of point 4, and with `lost` retires it.
- `fri` test of the rendered Store lines of point 5; app test of the row of point 6.

**ADRs and docs.** ADR 0010, Consequences: replace "A removed Device's Vault no longer counts toward the Rule: removing it records its Copies there lost" with the rule above and why (a remover that is behind). ADR 0024, "A Store whose Device was removed is taken over": add that until it is, its Copies do not count. GLOSSARY.md, **Copy**: add "A **Copy** in a **Store** whose **Device** was removed does not count until another **Device** takes the **Store** over."

**Out of scope.** Files a removed Device saved that are only in its Store's Catalog Copy and never reached another Device (the review's second probe; ADR 0010 as decided; it is a known limit in section 6). Reaching a removed Device's Stores without the person adding them.

**Arjun's Library.** No format change and nothing rebuilt: the rule is applied when the Catalog is read. If he ever removed a Device that had a disk or Proton Store which no Device took over since, that Store's Copies stop counting on upgrade, `fri status` says so with the command, and the Planner copies what the Rule needs elsewhere. That is intended; say it in the pull request so he expects it.

- [ ] The Catalog test above fails on `main` and passes
- [ ] A disk Store of a removed Device counts again once another Device reaches it, with no Copy put again
- [ ] `plan`, `status`, `short_files`, `fri versions` and `released` all leave these Copies out; no place still counts them (search every read of `copies.held`)
- [ ] `fri status` and the app say what to do about such a Store
- [ ] Retiring such a Store still warns of the Versions whose only Copy it holds
- [ ] ADR 0010, ADR 0024 and the glossary say the rule

---

### 04: A File whose newest Version has no Copy left is an Alert

**The problem.** When every Copy of a Version is recorded lost, the File shows as short of the Rule like any other, Health stays ok and no Alert is raised. Reproduced with ticket 02's fix in place: `0 of 2 Copies`, `alerts=[]`. An Alert is "something FriDrive tells the person at once because data is at risk"; nothing is more at risk than this.

**Where.** `crates/agent/src/main.rs`: `alerts` (438), `unmeetable_since` on `Agent` as the pattern for "since when". `crates/protocol/src/lib.rs`: `AlertKind` (1611), `AlertData`. `crates/fri/src/main.rs`: `render` (the `Alert:` lines near 1890) and `next_step`. The app: `wire.dart` and the This week screen.

**Decided.**

1. A Catalog query, `WithoutCopy`, gives how many Files not in the Trash have a newest Version with no Copy that counts and none that waits (after ticket 03, a Copy in a removed Device's Store does neither), and how many of those Files have such a Copy only in a Store whose Device was removed (`Unreached`).
2. `AlertKind::NoCopy`, id `no_copy`, one Alert however many Files. `AlertData` gets `files: Option<u64>`. It is raised once the count has been above zero for 10 minutes without a break while this Agent ran (`NO_COPY_AFTER`; `FRIDRIVE_NO_COPY_MS` overrides it, as the other waits are overridden), kept in the Agent as `unmeetable_since` is. The wait is there because a Version and its first Copy can arrive in two batches of a sync. `since_ms` is when the count first rose.
3. Texts:
   - `what`: "1 File has no Copy left" or "{n} Files have no Copy left".
   - `why`: "Every Copy of their newest Version is recorded lost, so FriDrive cannot give them back. `fri rules` lists them. If a Store that held them is only unplugged, signed out or was reached by a Device that was removed, connect it or add it again and the Copies count again. A file that is still in its folder is recorded anew the next time it is changed and saved."
   - When some of them have a Copy in a removed Device's Store, `why` begins instead: "{m} of them have a Copy in a Store whose Device was removed: `fri status` names it and how to add it again."
   - The app: title "{n} files have no copy left", text "FriDrive cannot give these files back. If a place that held them is unplugged or signed out, connect it again. A file that is still in its folder is saved anew the next time you change it." It leads to the list of files short of the rule.
4. The Alert ends when the count is zero. Health is not changed by it: Health says whether this Device records what it should.

**Edge cases.**

- A File in the Trash, and an older Version with no Copy: not counted. `fri versions` already shows a Version's Stores; make it say "no Copy left" for a Version with none, in place of an empty list.
- A File just saved always has its Vault's Copy recorded in the same change as its Version, so it never counts here.
- The Agent restarts: the 10 minutes start again. Accepted.
- A Device still catching up after joining (`rule_catching_up`): raise nothing until it has caught up.

**Tests.**

- Catalog test for `WithoutCopy`: newest Version with no Copy counts; with a waiting Copy does not; an older Version with none does not; a File in the Trash does not; a Copy only in a removed Device's Store is reported apart.
- Agent test (extend ticket 02's test or add beside it, with `FRIDRIVE_NO_COPY_MS=200`): after the packs are gone and the Copies recorded lost, `status.alerts` holds one Alert of kind `no_copy` with `data.files == 1`; after the File is changed and saved in a watched folder on a Device that has it, the Alert ends.
- Agent test: no `no_copy` Alert while the count has been above zero for less than the wait.
- `fri` test of the rendered Alert line; protocol wire test for the new kind and field; app test that This week shows it.

**ADRs and docs.** ADR 0026 lists the Alert kinds in its text on `status`: add this one. `USAGE` needs no change.

**Out of scope.** Reading a File at home again when its newest Version lost every Copy (ADR 0029's last effect; a known limit, section 6). An Alert for older Versions lost. #212.

**Arjun's Library.** No format change. If any File of his has no Copy today, the Alert appears ten minutes after the upgrade; that is news he should have.

- [ ] With every Copy of a File's newest Version lost, `fri status` shows the Alert after the wait and the app shows it on This week
- [ ] The Alert names how many Files, and separates those a removed Device's Store may still hold
- [ ] It ends when no such File is left, and is never raised for a File in the Trash or for a Version that is not the newest
- [ ] The Dart client knows the new kind (the names test passes)

---

### 05: `status` stays readable however much is wrong

**The problem.** With many things wrong at once, the `status` reply grows past the 1 MiB line limit (`MAX_LINE`) and every client fails: reproduced with 6,000 unreadable files, the limit is passed at about 2,400 problems. The list is sent twice (`problems` as text and `why_incomplete` as data), and `Event::HealthChanged` carries it too. The Agent never checks the length of a line it writes. So exactly when much is wrong, `fri status` and the app show nothing.

**Where.** `crates/agent/src/main.rs`: `status` (181), `health` (271), `reply_line` (3847), `serve`'s writer (3740). `crates/agent/src/events.rs`: where `HealthChanged` is sent (345) and where an event line is made (410). `crates/agent/src/folders.rs`: `problems` (439). `crates/protocol/src/lib.rs`: `Status` (2014), `Event::HealthChanged` (386). `crates/fri/src/main.rs`: `render` (it shows the first 5 problems and "and N more", near 1872). `crates/agent/src/pages.rs`.

**Decided.**

1. **The list is cut and counted.** `Status::why_incomplete` and `Status::problems` hold the first `PROBLEMS_LISTED` (50) problems, in today's order (the takeover problem first, then the folder problems by path). `Status` gets `problems_total: u64` (left out when zero): how many there are in all. `HealthChanged` gets the same cut and the same `problems_total`. Health is worked out from the whole list, as today.
2. **The rest is read a page at a time.** A new call `problems`, paged as `short_files` is (`after`, `limit`, the reply's `next`; `pages::take` with the problem's place in the list as the cursor), returns `Problem`s.
3. **`fri status`** keeps showing the first 5 and now ends the list with "and {n} more; `fri status --problems` lists them all", where n comes from `problems_total`. `fri status --problems` prints only the problems, all of them, one per line, reading every page.
4. **The app** shows the problems it was given and, when `problems_total` is larger, the line "and {n} more. Type “fri status --problems” in a terminal to see them all."
5. **No line over the limit is ever written.** In `reply_line`: a reply whose line would be longer than `MAX_LINE` is replaced by an error reply for the same id, code `INTERNAL`, a new `Reason::ReplyTooLong`, message "the reply is too long to send ({n} bytes); this is a fault in FriDrive, please report it". In `events.rs` and `operations.rs`, an event whose line would be too long is not sent, and the Agent's log says once per kind of event "an event was too long to send". These are guards for faults, so nothing else in the Agent is changed to lean on them.
6. **Other lists in `status`.** Read `status` and `HealthChanged`, `stores`, `devices` and `alerts` for any other list that grows with the Library rather than with the number of Devices and Stores. `short` is already cut to `SHORT_LISTED`. `joins_asked` and `joins_out` are bounded by people. If another unbounded list is found, cut and count it the same way in this ticket and say so in the pull request.

**Edge cases.** A problem with a very long path: 50 problems of 4 KiB paths each are sent twice, about 400 KiB, within the limit. A client from before this reads the cut list and does not know more exist; nothing breaks. The cursor of `problems` must hold when a problem goes away between pages: name the place by the problem's path and kind, not by a count.

**Tests.**

- Agent test in `crates/agent/tests/folders.rs`: a watched folder with 6,000 files this user cannot read (create them, `chmod 000`; skip the test when run as root, as the read-only test should be). `status` answers; `why_incomplete.len() == 50`; `problems_total == 6000`; reading `problems` to the end gives 6,000 distinct paths.
- The same Agent, subscribed to events: a `HealthChanged` arrives with at most 50 problems and the same total.
- A test of `reply_line` through the socket is not possible without a fault; test it as a unit: a reply over the limit becomes the error reply, well under the limit, with the same id. (This one function is the exception to "through interfaces", because the guard exists for faults no interface can cause.)
- `fri` test: the rendered status with 6,000 problems ends with the new line; `--problems` prints 6,000 lines.
- Protocol wire test for the new field, call and reason; app test for point 4.

**ADRs and docs.** ADR 0026, point 16 ("`status` stays the summary") and point 15 (paged lists): add `problems`. `USAGE`: `status --problems`.

**Out of scope.** Changing what counts as a problem. Sending the problems once instead of twice (clients from before `why_incomplete` are gone after ticket 01, but removing the field is a protocol change of its own).

**Arjun's Library.** Nothing changes on disk.

- [ ] With 6,000 unreadable files, `fri status` and the app's This week both answer, and say how many more there are
- [ ] `fri status --problems` lists every one
- [ ] No reply or event line longer than `MAX_LINE` leaves the Agent, whatever it holds
- [ ] `HealthChanged` is cut the same way

---

### 06: Removing a Device says what it does not do

**The problem.** `fri devices remove` and the app say a removed Device can do nothing that counts from then on. True, and it reads as if the Device were locked out. It is not: a removed, lost or stolen Device still holds the Library key, which is what the Recovery phrase gives, and keys are never changed. Whoever has that Device can still read every Copy in its Vault and in any Store it can still get at, and its Proton Drive session still works.

**Where.** `crates/fri/src/main.rs`: `remove_device` (the question near 795 and the line printed after, near 815), `USAGE` (`devices remove`). `app/lib/window/devices.dart`: `_remove` (near 229). ADR 0010.

**Decided.** Removing does what it did. The words change.

1. `fri`, the question, after today's sentence, as a second paragraph:

   "Removing it does not lock it out of what it already has. It keeps the Library's key, so whoever holds it can still read the Copies in its own Vault and in any Store it can still get at. If it was lost or stolen: sign it out of Proton Drive (in your Proton account's settings, under Security and privacy, end its session), and keep disks that hold Copies away from it."

2. `fri`, after the removal, in place of today's last sentence order: keep today's text and add as a last line:

   "It still holds the Library's key. If it was lost or stolen, end its Proton Drive session in your Proton account's settings."

3. `USAGE`, `devices remove`: add "It keeps the Library's key: removing it does not take back what it can already read."
4. The app, in the panel of `_remove`, a line always shown among the costs, in the tone used for trouble:

   "Removing it does not lock it out. It can still read the copies it already has, and any place it can still get at. If it was lost or stolen, end its session in your Proton account and keep your backup disks away from it."

**Edge cases.** The same question is asked when the Device removed is this one's old self (`--replacing`): no added words there, since the person holds that Device. `--yes` prints only the line of point 2.

**Tests.** `fri` tests of the question and of the line after (where `fri`'s rendered texts are tested today); an app test in `app/test/window/devices_test.dart` that the panel shows the new line before the yes is typed.

**ADRs and docs.** ADR 0010, Consequences: add "A removal takes away authority, not what the Device already holds: its Library key still reads every Copy it can get at. Changing the Library's keys is not built." File an issue "Change the Library's keys after a Device is lost" and name it there.

**Out of scope.** Changing keys. Ending a Proton session from FriDrive.

**Arjun's Library.** Nothing changes.

- [ ] `fri devices remove` says, before the yes, that the Device keeps the key and what to do if it was stolen
- [ ] The app's panel says the same in its own words
- [ ] ADR 0010 says what a removal does not do, and an issue for changing keys exists

---

### 07: What is skipped is narrower, and is said

**The problem.** The folder Source skips, without a word, every folder named `target`, `tmp`, `venv` or `Caches` at any depth, eight more names, every file ending in `.tmp`, `.part`, `~` and others, and every symbolic link. `Sales/target/q4.xlsx` has no Copy and nothing says so. A backup that leaves files out in silence cannot be trusted.

**Where.** `crates/agent/src/folders.rs`: `EXCLUDED_FOLDERS` (103), `excluded_file` (121), `Source::excluded` (1186), `collect` (1215), `add` (969). `crates/agent/src/main.rs`: `add` (608). `crates/protocol/src/lib.rs`: `Watched` (1842). `crates/fri/src/main.rs`: `add` (1110), `render`.

**Decided.**

*Narrower.*

1. Folders skipped by name alone, at any depth: `node_modules`, `__pycache__`, `.cache`, `.next`, `.gradle`, `DerivedData`, `.tmp`. These names are only ever made by tools.
2. `target`, `tmp`, `venv`, `.venv` and `Caches` are no longer skipped by name. Instead a folder is skipped by what it holds or where it is:
   - a folder holding a file `CACHEDIR.TAG` that starts with `Signature: 8a477f597d28d172789f06886806bc55` (the cache directory tag that cargo writes into `target`, and other tools into their caches);
   - `bin`, `include`, `lib` and `lib64` directly in a folder holding a file `pyvenv.cfg` (a Python environment, whatever it is called and whatever the file holds): what tools put there. Everything else in that folder is recorded, the `pyvenv.cfg` too;
   - a folder named `Caches` directly inside a folder named `Library` (the Mac's).
3. Files skipped: unchanged (`excluded_file`). They are files that programs write while they work.
4. FriDrive's own storage and the leftovers of its own restores and gets are skipped as today and are not reported. Nor are the `.DS_Store` files Finder leaves in every folder: they hold nothing of the person's, and would hide what does.

*Said.*

5. The Source keeps, in memory, what it skipped: for each skipped folder, file or symbolic link its path and why (`cache_folder`, `temporary_file`, `link`). A skipped folder is one entry, whatever is in it. Before `collect` lists a folder it forgets the entries directly in it, then notes each entry it skips; a changed path that is gone is forgotten. Symbolic links are noted here too (justification for bringing a "fix during the beta" point in: it is the same report and the same line of code that today drops them in silence). Special files (sockets, pipes, devices) are not noted.
6. A new paged call `skipped` (`after`, `limit`, optional `folder` to list only what is below one watched folder) returns entries `{ path, kind }`. `Status` gets `skipped: u64` (left out when zero).
7. `Watched` (the reply of `add`) gets `skipped: u64`. `fri add` prints after its line, when it is not zero:

   "Not recorded: {n} items that look like caches, temporary files or links. `fri skipped` lists them."

   With one: "Not recorded: 1 item that looks like a cache, a temporary file or a link. `fri skipped` lists it."

8. `fri skipped [<folder>]` prints one line per entry: the path, then "(cache folder)", "(temporary file)" or "(link)". With none: "Nothing in the watched folders is skipped."
9. `fri status` prints, when not zero, after the Health lines: "Skipped:  {n} items in watched folders are not recorded; `fri skipped` lists them", or "Skipped:  1 item in watched folders is not recorded; `fri skipped` lists it". Health stays ok: skipping these is by design.

**Edge cases.**

- `excluded` is asked for any changed path and looks at every folder above it. The checks of point 2 read the file system for each of those folders. That is a few `stat` calls per change; do not add a cache of them unless a test shows the need.
- A `CACHEDIR.TAG` that comes into a watched folder, or goes from it, makes the Agent look at that folder again, and a `pyvenv.cfg` at the four folders beside it: they are skipped and listed, or, once they settled (next point), recorded again and off the list, the Files found there with the ids and history they had. On Linux a folder skipped whole since it was first looked at is not watched, so there a `CACHEDIR.TAG` that goes is seen at the next look at a folder above it, or at the next start. Accept that.
- **A mark may come after what it is about, and go before it**: `cp -r`, `rsync`, `tar` and `unzip` write in any order, and `rm -r` deletes in any. So a folder made while watched records no new File until nothing in it changed for 2 seconds, for a minute at most (a File moved into it is followed at once), and one whose mark went stays skipped until nothing in it changed for 2 seconds, for ten minutes at most, or it is gone; the four folders of a Python environment wait until all of it is quiet, as they are deleted one after the other. A folder that is renamed meanwhile goes on being waited for. One that holds Files already is not new, though macOS may report it as created again, and is not waited for. Just before a file is read, the folders above it are asked once more whether they are skipped. Edits in folders already there wait for none of this. What is still recorded before a mark comes (a copy that pauses longer or takes over a minute, or that runs while the Agent starts or the folder is added) follows the next point but one: it stays listed.
- Restoring a File that changed since its folder became skipped is refused (`folder_skipped`): what is there now is not recorded, so it is not overwritten. The refusal names `fri get`. Restoring one whose file was deleted there writes it back and says so (`was_gone`), as it was not in the Trash.
- **Nothing that happens in a skipped folder makes a File count as deleted** (decided by Arjun). A File recorded before its folder became skipped stays in the Library with its history and gets no new Versions, also when its file is deleted there, or when that folder or one above it is renamed or moved: no Trash, no question in the Review queue. A File whose file the person moves into a skipped folder on the same disk stays too, as it is still on disk: before a File gone from its path goes to the Trash, the Agent looks for its inode in the skipped folders, once per look for all such Files, unless the watcher said its file was deleted. That a folder was deleted says nothing of a file moved out of it before.
- The Source keeps that as a mark, `unrecorded`, on the File's row in `seen` (last seen where nothing is recorded), so it holds across a stop of the Agent and missed events. `trash_gone_below`, the one place that trashes, leaves marked rows alone, and they keep their inode. Only recording the File again takes the mark away. Another file moved to the path of a marked File is that File's next Version, as for any file renamed over another: the path keeps its File, or that File would be at no path in the Library.
- When the folder is no longer skipped, a File found there keeps its id and history, at its new path if the folder was renamed, by the rules for a move after the Agent was stopped (inode, size and modified time). One not found then stays in the Library, as when it went is not known.
- Accepted: a File really deleted in a skipped folder stays listed, and there is no command yet that puts a File in the Trash.
- A link to a folder is one entry; it is never followed.
- Paths that are not UTF-8 go on the wire as other paths do (`wire_path`).

**Tests.** In `crates/agent/tests/folders.rs`, through the socket:

- `Sales/target/q4.xlsx`, `notes/tmp/a.txt`, `proj/venv/readme.txt` (no `pyvenv.cfg`) and `Library2/Caches/x` are recorded: `files` lists them. (Fails today.)
- A folder with a valid `CACHEDIR.TAG`, the `bin` beside a `pyvenv.cfg`, `Library/Caches`, `node_modules`, a file `draft.docx~` and a symbolic link are not recorded, `add` returns `skipped == 6`, and `skipped` lists exactly those six with their kinds.
- A `CACHEDIR.TAG` with other content does not make its folder skipped.
- A skipped file that is deleted leaves the list after the next look; `status.skipped` follows.
- A folder recorded first and then given a `CACHEDIR.TAG`: after a restart its Files are still in the Library and not in the Trash, also once deleted there, and once the folder or one above it is renamed, with the Agent running and stopped; with the tag gone, those found keep their ids.
- A File renamed and edited in the moment a folder elsewhere loses its mark keeps its id.
- A folder copied slowly with its mark last records nothing of what is skipped, and a skipped folder deleted slowly with its mark first puts nothing of it in the Library or the Trash, nor does a Python environment whose `bin` sits untouched while its `lib` is deleted.
- A program that never stops writing in a skipped folder, as a build, keeps nothing else from being recorded.
- A folder renamed while it is copied is still waited for; one that never gets quiet is recorded after the longest wait; one that holds Files already is not waited for.
- A File moved into `node_modules` stays; one deleted in the same moment goes to the Trash, also where the folder both were in is deleted.
- With the first file moved into `node_modules`, or both in a folder skipped meanwhile, one file renamed to the path of another leaves both Files in the Library or its Trash.
- A `folders.sqlite` without the mark gets it at the start, with its Files kept.
- `fri` tests of the three texts.

**ADRs and docs.** The module docs of `folders.rs`. `USAGE`: `skipped`, and under `add` one sentence on what is skipped. The getting-started guide (ticket 18) lists the rules.

**Out of scope.** A way for the person to include a skipped folder or to skip one of their own (a known limit). Guarding `fri add /` or a home folder with network mounts. The app showing the skipped list.

**Arjun's Library.** No format change in the Catalog. `folders.sqlite` gets the column `unrecorded` at the first start (`ALTER TABLE ... ADD COLUMN`, no rebuild, every row unmarked); the first look then marks the Files below each folder it skips, before anything goes to the Trash. On upgrade, folders in his watched folders named `target`, `tmp`, `venv`, `.venv` or `Caches` that do not match point 2 are recorded for the first time at the next start, which can be a lot of data: say so in the pull request, so he can look with `fri skipped` on the old build's behaviour in mind and move such folders first if he wants. Ticket 10's reserve guards his disk once it is in.

- [ ] `Sales/target/q4.xlsx` gets a Copy
- [ ] A cargo `target`, the `bin`, `include`, `lib` and `lib64` of a Python environment, and `node_modules` are still left out
- [ ] `fri add` says how many items were not recorded; `fri skipped` names each with why; `fri status` gives the count
- [ ] Symbolic links are in that list
- [ ] Nothing already in the Library goes to the Trash because it is skipped now, or because of what happens in a skipped folder

---

### 08: `fri trash`, and `fri restore` of a folder

**The problem.** A deleted folder's Files are safe in the Trash, but `fri` cannot list the Trash, and can restore only one File at a time by its exact path. Someone who deleted a folder of 400 Files cannot get it back in practice. The app lists the Trash; the terminal, which the beta is run from, does not.

**Where.** `crates/fri/src/main.rs`: `files` (1636), `restore` (1732), `render_restored`, `USAGE`, the command match. The protocol already has what is needed: `ListFiles::trashed` and `query`, paged; `Restore { file, at_ms }`; the refusals `NoSuchFile`, `NoSuchVersion`, `NotInWatchedFolder`, `NotTheListedFile`. No Agent change is expected.

**Decided.**

1. **`fri trash [<text>]`** lists the Files in the Trash, or those whose path holds the text: one line each, the time it went to the Trash as `fri versions` shows times, the size, the path. Sorted by path, as the Agent gives them, read page by page. With none: "The Trash is empty." or "No File in the Trash has a path holding {text:?}". A last line when any are listed: "`fri restore <file or folder> --at now` puts them back; a folder restored to a time gets back only what went to the Trash after it."
2. **`--at now`** is accepted by `fri restore` wherever a time is, and means this moment.
3. **`fri restore <folder> --at <time>`.** Unless a regular file stands at the path given, `fri` first reads the Files whose path lies below it, both those in the Trash and those not, by paging through `files` with and without `trashed` (give the folder's path as `query` to narrow the pages, then keep only paths that have the folder as a prefix, component by component, compared as bytes). If there are none, the path is restored as one File, as today, with today's error. A File in the Trash that once had the folder's own path stays there, and the summary says so. A folder above the watched folders restores what lies below it in each of them. A path that now leads elsewhere through a symbolic link is refused, as the Agent would restore another File. A File already in the Trash at the time given (`trashed_ms` at or before it) stays there; `--at now` brings back every File below the folder. It restores each of the others in turn with the same `at_ms` and prints one summary:

   ```
   Restored /home/u/Tax to 2026-12-01 09:00:00.000:
     214 Files put back from the Trash
      12 Files restored to an earlier Version
     180 Files already as they were then
       3 Files first saved after that time, left as they are
      12 Files already in the Trash then, left there
   2 Files could not be restored:
     /home/u/Tax/a.pdf: <the Agent's reason>
     /home/u/Tax/b.pdf: <the Agent's reason>
   ```

   Lines with a count of zero are left out. A File refused with `NoSuchVersion` counts as "first saved after that time". Any other refusal is listed with the Agent's message and counts as could not be restored; `fri` ends with exit status 1 when there is at least one, after trying all. Nothing asks for a yes: a restore never loses anything, as what is there is recorded as a Version first (the module docs of `folders.rs`).
4. A path that names a File behaves exactly as today, unless no regular file stands there and other Files lie below it: then it is a folder (point 3).

**Edge cases.**

- Two Files in the Trash once held the same path: the Agent's `files` with `trashed` leaves out a File whose path another File took since, and `restore` takes the one in the Trash last. Restore each path once.
- Files below the folder that belong to another Device's folders and are Placeholders here: the Agent refuses them as it does today (`NotInWatchedFolder` or as it answers); they are listed as could not be restored with that reason.
- A File moved out of the folder since the time given is not below it now and is not touched. Say so in `USAGE`.
- Ctrl-C midway: the Files restored so far stay restored; running the command again finishes the rest and reports the first ones as already as they were.
- A folder path given with a trailing slash, or relative: resolved as `restore` resolves a File's path today.

**Tests.** In `crates/agent/tests/restore.rs`, driving the client as `fri` does, and `fri`'s own tests for the rendering:

- A watched folder with a sub-folder of three Files; the sub-folder is deleted; listing the Trash gives the three with their times; restoring the sub-folder `--at now` puts all three back with their contents, and the summary says "3 Files put back from the Trash".
- One File of the folder edited after time T, one deleted before T, one deleted after T, one created after T, one unchanged: restoring the folder at T gives one "restored to an earlier Version", one "already in the Trash then", one "put back", one "first saved after that time", one "already as they were", and the created File is untouched on disk; `--at now` then puts back the one deleted before T.
- A folder with no File below it gives today's error.
- A File that cannot be restored (make its folder read-only; skip as root) is listed, the others are still restored, and the exit status is 1.
- `fri trash` with a text narrows the list; an empty Trash prints its line.

**ADRs and docs.** `USAGE`: `trash`, `restore <file or folder> --at <time | now>`.

**Out of scope.** Emptying the Trash (it never empties yet; a known limit). A call in the Agent that restores a folder in one step: `fri` looping is enough for the beta, and the app has its own way.

**Arjun's Library.** Nothing changes on disk.

- [ ] `fri trash` lists what is in the Trash, with when each File went there
- [ ] `fri restore <folder> --at now` puts a deleted folder back whole
- [ ] `fri restore <folder> --at <time>` brings every File below it to its Version of then, leaves newer Files alone, and says how many of each
- [ ] One File that cannot be restored does not stop the others, and is named

---

### 09: `fri folders` and `fri unwatch`

**The problem.** A folder once added can never be un-watched: there is no command and no call. Nothing lists the watched folders either. Someone who adds the wrong folder, or a folder too large, has no way back.

**Where.** `crates/agent/src/folders.rs`: `Folders::add` (332), `Folders::added` (434), `Source::add` (969), `saved_folders` (1025), `unwatch_below` (1321), the `folders` table of `folders.sqlite`, `Msg`. `crates/agent/src/main.rs`: `handle` (the method match, 141), `add` (608), `add_store` (which refuses a Store that overlaps a watched folder). `crates/protocol/src/lib.rs`: `method`.

**Decided.**

1. **A call `folders`** returns every watched folder: `{ folder, missing: bool, files: u64, skipped: u64 }`, by path. `files` is how many Files the Library holds at paths below it, counted as `add` counts them; `skipped` is ticket 07's count below it.
2. **A call `remove_folder { folder }`** stops watching it. The folder must be one that was added, by its exact resolved path (`Reason::NoSuchFolder`, `NOT_FOUND`, otherwise, with the message "{folder} is not a watched folder; `fri folders` lists them" — the Agent names no command per ADR 0026, so the reason carries it and `fri` words the command). In the Source, on its own thread, through a new `Msg`: delete the row from `folders`, synced as `add` syncs its row; take it out of `self.folders`, `folder_volumes`, `missing` and the shared `added` list; stop watching it and everything below it; drop what is kept for paths below it in `later`, `deferred`, `retry`, `new_keys`, the problems and ticket 07's skipped entries. The call answers once that is done.
3. **Nothing in the Library changes.** The folder's Files stay Files, with every Version and every Copy, exactly as if this Device had gone to sleep: they are not put in the Trash, no change is recorded in the Catalog, and the rows in `seen` stay, those that no remaining watched folder covers marked `unrecorded` (ticket 07's mark: last seen where nothing is recorded), so that a File deleted while un-watched does not go to the Trash when the folder is added again. They stay at home on this Device (`at_home`), so this Vault keeps its Copies of them. New saves in the folder are no longer recorded. Adding the folder again later picks up where it left off: unchanged files are not read again, changed ones get a new Version.
4. **`fri folders`** prints one line per folder: the path, then "{n} Files", then ", {m} skipped" when not zero, then " (missing)" when it is. With none: "No folder is watched yet; `fri add <folder>` watches one."
5. **`fri unwatch <folder>`** prints:

   "No longer watching {folder}. Its {n} Files stay in the Library with their Versions and Copies; changes to them are no longer recorded. `fri add {folder}` watches it again."

   The folder is resolved as `fri add` resolves it, but need not exist on disk: a missing folder can be un-watched by the path `fri folders` shows.

**Edge cases.**

- A watched folder inside another watched folder: un-watching the inner one leaves its paths watched through the outer one; un-watching the outer one leaves the inner one watched. `excluded` picks the longest watched folder above a path, so both follow once `self.folders` is right. On Linux, where folders are watched one by one, stop watching only the folders that no remaining watched folder covers.
- A restore of a File below an un-watched folder is refused as `NotInWatchedFolder`, as for any path outside the watched folders. `fri get` still works.
- A file moved from the un-watched folder into a watched one is taken as that File, moved, as today's inode rule has it.
- Un-watching while the first scan of that folder still runs: the `Msg` is handled after the scan, as messages are today. Acceptable.
- After a restart the folder stays un-watched (it is gone from `folders.sqlite`).
- A local-disk Store may now be added at a path that overlapped the folder.

**Tests.** `crates/agent/tests/folders.rs`:

- Add two folders, save a File in each; `folders` lists both with one File each. Un-watch the first: `folders` lists only the second; the first folder's File is still in `files`, not in the Trash, with its Version and its Vault Copy; a new save in the first folder makes no new Version (wait as the tests wait for a save, then check); a save in the second still does.
- Restart the Agent: the first folder is still not watched.
- Add the first folder again: the unchanged File gets no new Version, the changed one gets one.
- Delete the un-watched folder from disk: its Files do not go to the Trash. Delete one File in it and add the folder again: that File does not either.
- Inner and outer watched folders, each un-watched in turn, as in the edge case.
- `remove_folder` of a path that was never added is refused with `NoSuchFolder`.
- `fri` tests of the texts; protocol wire tests of the two calls.

**ADRs and docs.** `USAGE`: `folders`, `unwatch <folder>`. The module docs of `folders.rs`. GLOSSARY.md needs no new term: a watched folder is a **Source**.

**Out of scope.** Taking a folder's Files out of the Library (to the Trash or for good). Listing or un-watching folders in the app.

**Arjun's Library.** `folders.sqlite` keeps its tables; nothing is migrated beyond ticket 07's mark.

- [ ] `fri folders` lists every watched folder with its Files
- [ ] `fri unwatch <folder>` stops recording there, at once and after a restart, and loses nothing: every File, Version and Copy stays
- [ ] `fri add` of the same folder later carries on without reading unchanged files again
- [ ] Nothing un-watched ever goes to the Trash

---

### 10: Adding a folder never fills the disk

**The problem.** The Vault keeps its own encrypted Copy of every File a Device records, so `fri add ~/Videos` needs as much room again on the disk that holds FriDrive's own storage. Nothing checks. Reproduced: adding a large folder filled the disk to zero, which breaks the Device for everything else.

**Where.** `crates/agent/src/folders.rs`: `Source::add` (969), `look_at_folders` (1050: `collect` gathers every file with its size before `record_all` stores any), `record_file` (1338, the `vault.write` near 1436), `Problem`. `crates/agent/src/get.rs`: `room_for` (479) shows how room is read (`rustix::fs::statvfs`). `crates/protocol/src/lib.rs`: `ProblemKind`, `Reason`.

**Decided.**

1. **The reserve.** FriDrive never records a File when doing so would leave the disk holding its Vault with less free room than the reserve: a tenth of the disk, but 5 GiB at most. `FRIDRIVE_RESERVE_BYTES` overrides it (tests). Room is what this user may still write (`f_bavail`).
2. **`fri add` asks first.** In `Source::add`, after the folder's files are collected and before any is recorded: add up the sizes of the files found that this Device has not seen at their size and time (those a look would read). If the free room less that sum is below the reserve, the add is refused and undone with ticket 09's removal, so the folder is not watched and nothing of it was recorded. `Reason::NoRoom`, with the numbers as data (`needed`, `free`, `reserve`, in bytes). `fri add` prints:

   "{folder} holds about {size} that FriDrive would keep an encrypted Copy of in its own storage, on the disk {home} is on, which has {free} free; FriDrive keeps {reserve} free there. Nothing was recorded and the folder is not watched. Free room there, or add a smaller folder."

   Sizes are shown in GB with one decimal (1 GB = 1,000,000,000 bytes), as `fri status` shows a disk's room.
3. **While recording, at any time.** Before `record_file` stores a file's contents, the same check is made for that file's size. If it fails, the Source stops recording new contents: it sets one problem, `ProblemKind::NoRoom` (no path), and from then on notes changed paths without reading them. It looks at the room again every 30 seconds; once storing the waiting file would leave the reserve, it clears the problem and looks at every watched folder again, as it does when a watcher comes back. The problem's text:

   "FriDrive's own storage has no room: the disk {home} is on has {free} free, and FriDrive keeps {reserve} free there. Nothing new is recorded until there is room; what changed meanwhile is recorded then."

   Moves, renames and deletions are still recorded while it waits: they need no room. Health is `Incomplete` with that one problem, not one per file.
4. `fri status` shows the problem as its text. The app shows it among the problems with the same text in its words: "FriDrive's own disk is nearly full. Nothing new is saved until there is room."

**Edge cases.**

- The sum in point 2 ignores that the Vault stores equal chunks once, so it can be too high for a folder full of copies. Accept: it is "about", and refusing too early is safe.
- A file that grows while it is read: the check used its size before the read; the reserve absorbs the difference.
- The Agent's home on the same disk as a local-disk Store added with `--same-disk`: the Store's own room check is the Mover's and is not changed here.
- A folder added while the problem of point 3 stands: refused by point 2 as any folder that does not fit.
- `statvfs` fails: do not refuse; log once and carry on as today. A wrong refusal would stop all recording on a file system that cannot say its room.
- Restores and `fri get` write to the person's folders, not the Vault; not changed here.

**Tests.** `crates/agent/tests/folders.rs`, with `FRIDRIVE_RESERVE_BYTES` set from the room the test's disk has now (read it with `statvfs` in the test), so the tests need no small disk:

- With the reserve set to the free room less 1 MiB, adding a folder holding 5 MiB is refused with `NoRoom` and its numbers; `folders` does not list it; `files` holds none of its Files; the free room is, within a few hundred KiB, what it was.
- With the reserve set to the free room less 50 MiB, the same folder is added and recorded.
- A watched folder with room at first; the Agent is started again with the reserve set to the free room; a new file saved: it is not recorded, `status` is `Incomplete` with exactly one `no_room` problem; a second new file adds no second problem; a rename of an existing File is recorded. Started again with a small reserve: both files are recorded and the problem is gone. (If changing the environment needs a restart, that is fine: the test is about what is recorded.)
- `fri` tests of the texts; wire tests of the new reason and problem kind; the Dart client knows both.

**ADRs and docs.** The module docs of `folders.rs`. `USAGE`, under `add`: "It keeps an encrypted Copy of every File in FriDrive's own storage, so the folder's size is needed again on that disk." The guide (ticket 18) says the same.

**Out of scope.** Keeping no Vault Copy of a File that has its Copies elsewhere (the Vault is where packs are made; ADR 0005, ADR 0022). Moving FriDrive's storage to another disk. Progress while adding.

**Arjun's Library.** Nothing changes on disk. If one of his Devices has less than the reserve free at upgrade, it stops recording new contents and says so; freeing room starts it again.

- [ ] `fri add` of a folder that does not fit is refused before anything is recorded, says the sizes, and leaves the disk as it was
- [ ] A Device whose disk runs low stops recording new contents with one clear problem, and starts again by itself when there is room
- [ ] At no point does FriDrive's own recording take the disk below the reserve
- [ ] Moves and deletions are still recorded while it waits

---

### 11: The Catalog and every Device's changes carry a format number

**The problem.** Nothing in a Catalog says which FriDrive wrote it, and nothing between Devices says which FriDrive made a change. An older FriDrive opens a newer Catalog file and writes to it. A release that changes what a change means leaves old tables as they were unless someone remembers to mark them for a rebuild, which today is done by looking for columns. ADR 0028 covers all this by having every Device update together, which outside testers will not do. This is cheap now and hard to add once Libraries exist that lack it.

**What is there already, and stays.** A change of a kind an Agent does not know is held back, with every later change of the Device that made it (`Reason::Unreadable`, `crates/catalog/src/log.rs`, `fresh`, near 727), and `fri status` says "changes from Device … are held back, as this version of FriDrive cannot read them: update FriDrive here". The tables are built again from the log whenever `rewind_upto` is emptied (`Catalog::open`, near 2140 to 2280). This ticket builds on both and replaces neither.

**Where.** `crates/catalog/src/lib.rs`: `Catalog::open` (1892), `write_in` (the one place this Device's changes are appended, near 2410), `Fact` (near 300), the queries. `crates/catalog/src/log.rs`: the kinds of change (`encode`, `decode`, near 940 to 1330; the highest kind in use at 91439d8 is 25). `crates/catalog/src/apply.rs`. `crates/agent/src/main.rs`: `health` (271), `syncs`, `devices`, `--version` (3554). `crates/agent/src/library.rs`: the recovery refusal (near 946). `crates/agent/src/health.rs`: `held_back`. `crates/fri/src/main.rs`: `held_back` (727), `render`, `--version`. `docs/design/catalog.md`. A new ADR.

**Decided.** One number, `fridrive_catalog::FORMAT`, starting at 1. It is raised whenever a release adds a kind of change, changes what a change means, or changes the Catalog's tables. It is kept in two places.

*In the file.*

1. `library.sqlite` carries the format of the FriDrive that last built its tables, in SQLite's `PRAGMA user_version`. `Catalog::open` reads it before it runs any statement that writes:
   - **0 and the file has no tables** (a new Catalog): the tables are made and the stamp set to `FORMAT`.
   - **0 and the file has tables** (every Catalog that exists today): today's checks for missing columns run exactly as they do now, with the rebuilds they ask for. After them the Catalog is format 1. This is the last time columns are looked for.
   - **Lower than `FORMAT`** (including the 1 just reached, when `FORMAT` is higher): for each format in between, in order, run that format's step from a list kept in one place in `open` (an `ALTER TABLE` or `CREATE TABLE`, or nothing), then empty `rewind_upto` so the tables are built again from the log, then set the stamp. One transaction for the steps, the mark and the stamp, so a crash leaves either the old format whole or the new one asked for.
   - **Higher than `FORMAT`**: `open` fails and writes nothing: "this Library was last opened by a newer FriDrive (format {stored}; this FriDrive reads up to format {FORMAT}); update FriDrive on this Device". The Agent logs that and exits as it does for any Library it cannot open. Ticket 14 makes `fri` point at the log when no Agent runs.
2. An in-memory Catalog (`Db::Memory`) follows the same code.

*In the log.*

3. A new kind of change, `Fact::FormatSet { format: u32 }`, with the next free kind number (26 at 91439d8; take the next free one at merge). It says: this Device's changes from here on are written by a FriDrive of this format.
4. **Writing it.** In `write_in`, when the Catalog holds no `FormatSet` of this Device or one lower than `FORMAT`, `FormatSet { format: FORMAT }` is appended in the same transaction, immediately before the first change this Device appends in that write. One exception: it is never a Device's change number 1. `OpBatch::founders` (`log.rs`, near 205) knows the Devices that made a Library by their change number 1 approving themselves, and recovery stands on that, so for a Device with no change yet the `FormatSet` goes right after the first change of that write instead. A Device's first change is always a `DeviceApproved` (of itself when it makes or rebuilds a Library, of the Device that let it in when it joined), a kind every format reads. A write that appends nothing appends no `FormatSet`. A Device that stopped writes nothing, as today.
5. **Reading it.** `decode` refuses a `FormatSet` whose format is higher than `FORMAT`, so `fresh` holds it back as `Unreadable`, with every later change of that Device, exactly as a change of an unknown kind. One at or below `FORMAT` is applied: a new table `formats (device BLOB PRIMARY KEY, format INTEGER NOT NULL)` keeps the highest each Device declared. A new query `Formats` reads it.
6. So, whatever path a change takes (a Link, a mailbox letter, a Catalog Copy in a Store, a recovery), an older FriDrive takes in a newer Device's changes up to the point where that Device was updated, and nothing after, until it is updated itself. A FriDrive from before this ticket does not know kind 26 and holds back at the same point. Nothing is lost: the changes are sent again at every sync and taken in once the older Device is updated.
7. **A newer FriDrive reads every older change.** A raise never removes a kind of change or makes an older change undecodable; the log is kept for good and the tables are built from it.
8. **The sync protocols do not change.** `fridrive/sync/1`, the join protocols, the letters and the Catalog Copies keep their form: the gate is in the changes themselves, so it holds on every path, including ones with no greeting. (The review proposed a number in the sync greeting; that would cover Links only.)

*What each side shows.*

9. **The older Device.** `SyncStatus::held_back` is `Unreadable`, as today, with today's line in `fri status` and `fri devices`. New: it is a problem, so Health is not "ok" above it. `ProblemKind::NewerDevice`, `Problem::device` naming the Device, text: "Device {name} runs a newer FriDrive: its changes are held back until FriDrive is updated on this Device". In `fri status`, when that is the only kind of problem, the Health line reads "Health:   this Device needs a newer FriDrive". The app shows the problem with: "{Name} runs a newer FriDrive. Update FriDrive on this device to get its changes." This is the part of #219 the beta needs; leave #219 open for the other reasons.
10. **The newer Device.** `DeviceEntry` gets `older: bool` (left out when false): true when this Catalog holds changes of that Device and the format it last declared (none counts as 0) is lower than this Device's `FORMAT`. `fri devices` and `fri status` add under that Device: "runs an older FriDrive: it takes in none of this Device's changes until FriDrive is updated there". The app's Devices screen: "Runs an older FriDrive. Update it there; until then it does not get this device's changes." It is as last heard: a Device updated since shows as older until its first change arrives.
11. **Recovery.** `fri recover` already refuses as a whole when any Device's changes in the Catalog Copies are held back. For `Unreadable` the reason becomes: "the changes of Device {id} in the Catalog Copies were written by a newer FriDrive than this one; update FriDrive on this Device and recover again; nothing was changed".
12. **`--version`.** `fridrive-agent --version` and `fri --version` print the format: `fri 0.1.0-beta.1 (protocol 14, format 1)`.

*How a later ticket raises the number.* Write this into `docs/design/catalog.md` as a section "Format numbers", with a table of formats (number, first release, what changed). A pull request that adds a kind of change, changes what one means or changes the tables must:

- raise `FORMAT` by one, once, and take the number when it merges (rebase if another raise merged first);
- add its step to the list in `open` (never a check for a column) and rely on the rebuild from the log;
- keep every older change decodable, and say in the table what an older change means under the new format when that changed;
- add the next fixture and extend the tests named below, so a Library of every earlier format opens under the new one with nothing lost;
- need nothing done by hand for an existing Library: the first start under the new FriDrive rebuilds the tables, and the pull request says how long that takes for 50,000 Files (measure it as `crates/catalog/tests/merge_speed.rs` measures);
- say in the release notes that every Device should be updated, and what the older ones show until then.

**Edge cases.**

- A Device updated, then put back to the older FriDrive: its file says a higher format, so the older Agent refuses to open it. That is the point; the message says to update.
- A FriDrive from before this ticket opening a stamped file: it does not look at the stamp. Not guarded. Only Arjun has such builds, and ADR 0028 holds for him until the first release; say so in the ADR.
- Two connections opening the file at once during the step (the Agent and a test or a tool): do the step under the write lock and read the stamp again inside it, as `open` does today before a rebuild.
- A Device that joins with an older FriDrive than the Library's: it takes the Catalog in, holds back the newer Devices from where they were updated, and says it needs a newer FriDrive. A Device that joins with a newer FriDrive: the others hold back its changes, including the one adding its Vault, and say so.
- A removed Device's `FormatSet` is a change like any other for whether it counts.
- The write that makes a Library (`init`), the first write of a Device that joined, and the first write of a recovered Device: in each the Device's change number 1 stays what it is today and the `FormatSet` is number 2. Do not change `founders` to look past a `FormatSet`: which Devices made a Library is a matter of trust (ADR 0009), and this ticket must not touch it.

**Tests.** A new `crates/catalog/tests/formats.rs`:

- A new Catalog is stamped `FORMAT`; a Catalog whose stamp is set back to 0 with its tables in place (how every Catalog looks today) opens, keeps every File, Version, Copy, Store and its Rule, and is stamped.
- A Catalog whose stamp is set to `FORMAT + 1` is refused with the message, and the file's bytes are unchanged.
- A Catalog stamped lower than `FORMAT` has its tables built again from the log: delete a row from `copies` by hand, set the stamp back, open, and the row is there again.
- A Device's first write holds its `FormatSet` as change number 2, right after its first change; a Device that already has changes and none declaring this format gets it immediately before the next change it records; a later write adds none.
- A Library made, then recovered from its Catalog Copy's bytes (`OpBatch::founders` on `ops_after` of an empty Frontier), still names the Device that made it as its founder.
- A batch holding `FormatSet { format: FORMAT + 1 }` of Device B followed by a File of B: merged, B is held back as `Unreadable`, the File is not there, and B's changes before the `FormatSet` are. Encode the op by hand as the existing test `a_change_of_an_unknown_kind_is_held_back_with_those_after_it` does.
- A fixture `crates/catalog/tests/fixtures/format-1.ops`: the bytes of a log (`ops_after` of an empty Frontier) holding at least one change of every kind, made once by a helper with fixed keys and a fixed clock and committed. The test merges it into a new Catalog and checks its Files, Versions, Copies, Stores, Rule, Devices and removals against values written in the test. Every later raise adds a fixture and keeps this test passing.

Agent tests (`crates/agent/tests/sync.rs`): two Agents, one started with a test-only override that makes it write `FORMAT + 1` (debug builds only, as the other `FRIDRIVE_TEST_` switches are): the other's `status` is `Incomplete` with one `newer_device` problem and the held-back line; the first's `devices` shows the other as `older`. `fri` tests of the texts; wire tests; the Dart client knows the new problem kind and field.

**ADRs and docs.** New ADR 0031, "Each Device says the format it writes, and an older FriDrive holds back what a newer one writes": the decision above, why one number, why in the changes and not in the greeting, what is not guarded. It amends ADR 0028: Devices are still best updated together, and need not be; from the first release, formats change only by a raise. `docs/design/catalog.md`: the section "Format numbers". GLOSSARY.md: no new term ("format" is not a domain word).

**Out of scope.** A number for the Vault's index, the packs, the Store marker or `folders.sqlite`: when one of those changes, its ticket adds its own. Refusing to sync at the greeting. Telling an older Agent more than it already says. The rest of #219.

**Arjun's Library.** His Catalogs have no stamp and take the second case of point 1: opened as today, then stamped, nothing rebuilt beyond what today's checks ask. On the first write after the upgrade each Device records its `FormatSet`; a Device of his still on an older build holds back that Device's changes from then on and says to update, which ADR 0028 already asks of him. Before he upgrades his real Devices he tries the new build on a copy of one `library.sqlite` (section 5).

- [ ] A Catalog from today opens under the new build with everything in it, and is stamped
- [ ] A Catalog stamped by a newer format is refused, untouched, with a message that says to update
- [ ] A stamped Catalog of a lower format is built again from its log when opened
- [ ] An older FriDrive, with or without this ticket, takes in nothing a Device wrote after that Device moved to a newer format, says so with Health not ok, and takes it all in once updated
- [ ] The newer Device shows which Devices run an older FriDrive
- [ ] `fri recover` with an older FriDrive than the Library's says to update, and changes nothing
- [ ] ADR 0031 exists, ADR 0028 points to it, and `docs/design/catalog.md` says how to raise the number
- [ ] The fixture test for format 1 exists

---

### 12: A Version records its file's mode; restore and get put the mode and the modified time back

*Goes along with ticket 11. Why now: a Version recorded without its mode never gets one, so every week of the beta without this leaves more of each tester's Files that restore without their executable bit for good. It is also the first raise of the format number, which proves ticket 11 on a small change before the features lean on it.*

**The problem.** A restored or fetched file loses its executable bit and gets the time of the restore as its modified time. Reproduced. Scripts and programs come back unusable, and tools that sort or sync by time see every restored file as new.

**Where.** `crates/catalog`: `Fact`, `log.rs`, `apply.rs`, the `versions` table, `Versions` and `VersionById`. `crates/agent/src/folders.rs`: `Stat` (669), `record_file` (1338), `record` (1637, which adds the Vault's `CopyAdded` to each `VersionAdded`), `write_back` (2144). `crates/agent/src/get.rs`: where a fetched Version is written to its path.

**Decided.**

1. **Format 2.** A new kind of change, `Fact::VersionMode { version, mode: u32 }` (next free kind), and a column `versions.mode INTEGER` (NULL when none was recorded), added by format 2's step. Applied, it sets the mode of that Version; the last one applied counts. `VersionAdded` is not changed, so nothing that makes one needs touching.
2. **Recording.** The folder Source records `VersionMode` in the same write as each `VersionAdded` it makes, with the file's permission bits: `st_mode & 0o777`. Set-user, set-group and sticky bits are never recorded.
3. **Restoring** (`write_back`): the file gets the Version's recorded mode. A Version with none keeps today's behaviour (the permissions of the file it replaces, or the default). The file's modified time is set to the Version's `modified_ms`, always: every Version has one. Both are set before the Source notes what the file looks like, so the restore is not taken for a change.
4. **`fri get`** to a path: the same mode and modified time.
5. `fri restore`'s help and the `Restore` docs in the protocol say today that the restored file "keeps the permissions of the one it replaces": change them to say it gets the mode and modified time its Version was recorded with, and the permissions of the one it replaces only when the Version has none.

**Edge cases.** A mode changed without the contents changing (`chmod +x`) makes no new Version and is recorded at the next change of contents; a known limit. The owner, extended attributes and ACLs are not kept, as today. A Version from another Device has the mode that Device recorded. A modified time before 1970 or far ahead: set what was recorded; if the file system refuses, leave the time and do not fail the restore.

**Tests.**

- Catalog: `VersionMode` round-trips through the log and a merge; `Versions` gives `None` for a Version without one; the format-1 fixture of ticket 11 opens under format 2 with nothing lost, and a Catalog stamped 1 is built again and stamped 2; a new fixture `format-2.ops`.
- Agent (`crates/agent/tests/restore.rs`): a file saved with mode `0o755` and a modified time set to a known moment in the past; changed; restored to the first Version: mode `0o755`, modified time that moment (to the second), and no further Version appears from the restore being seen as a change beyond the one a restore always adds.
- Agent: deleted, then `fri get` to a new path: the same mode and time.
- Agent: a set-user-id bit on the file is not on the restored one.
- A Version recorded without a mode restores as today (build that case in a Catalog test; through the Agent it cannot be made after this ticket).

**ADRs and docs.** The table in `docs/design/catalog.md`: format 2, "a Version's mode". The module docs of `folders.rs` ("it keeps the permissions of the file it replaces").

**Out of scope.** Owner, ACLs, extended attributes, a mode change as a Version of its own.

**Arjun's Library.** First start under this build rebuilds the tables from the log once (ticket 11's third case). His existing Versions have no mode and restore as before; new ones carry it. Older Devices hold back updated ones until updated.

- [ ] A script restored or fetched is executable again, and has the modified time it was saved with
- [ ] Versions from before restore as they did
- [ ] The format is 2, a Library of format 1 opens with nothing lost, and the fixture tests cover both
- [ ] No set-user, set-group or sticky bit is ever written back

---

### 13: A damaged or missing newest pack no longer stops the Agent

*Goes along with the must-fix points. Why now: an Agent that cannot start protects nothing and says nothing, on the very Device whose disk just showed a fault, and the unattended weeks and every tester's Device are exposed to it. ADR 0029 already decides what to do with a damaged pack; this closes the one case it leaves out.*

**The problem.** If the newest pack in a Device's Vault is cut short or gone, `Vault::open` fails ("… is shorter than its index", "… is missing"), the Agent exits at every start, and no status, Alert or mending happens, even when a Store holds that pack whole. Reproduced at the Vault with two closed packs, the second cut by one byte or deleted.

**Where.** `crates/vault/src/lib.rs`: `Vault::open` (near 950 to 1005), `cut_to_tail` (3022), `check_packs` (3061), the `damaged` and `closed` tables of the index, `find_tail`. ADR 0029, decision 1 ("The pack being filled is not either").

**Decided.**

1. `Vault::open` succeeds when the newest pack, closed or still being filled, is shorter than the index says or is not there. That pack is closed as it is, if it was not, and recorded as found damaged (the index's `damaged`, with the time), as a closed pack found damaged in use is. The next write starts a new pack. Nothing is deleted and the damaged pack's file, if any, is left as it is.
2. From there ADR 0029 applies unchanged: a pack that was given out is asked of the Stores and mended from a whole copy; one never given out cannot be told whole from any copy and is left unmended; the Copies in this Vault of the Versions that no longer read whole are recorded lost; `status` shows the `vault_damaged` Alert; a new write never leans on a chunk held only in a damaged pack (decision 6).
3. What stays an error at `open`, as today: an index that is missing or stale (a pack holds more than the index knows). What stays as today: a newest pack longer than the index says is cut back to it.
4. An older pack that is gone or cut short must not stop `open` either. If it does today, make it follow point 1; if it already opens, add only the test.

**Edge cases.** A crash during a write leaves the newest pack longer than the index, never shorter, so this path is only taken for real damage. The Vault of a Device with no Store: the Versions in the damaged pack have no other Copy; the Alert says so (`unmended`), and ticket 04's Alert counts the Files. A transit pack: unchanged (ADR 0021; leftover transit files are deleted at start).

**Tests.** A new test in `crates/vault/tests`:

```rust
use fridrive_vault::Vault;

#[test]
fn a_newest_pack_cut_short_or_gone_does_not_stop_the_vault_opening() {
    let key = [7u8; 32];
    for what in ["cut", "gone", "older_gone"] {
        let dir = tempfile::tempdir().unwrap();
        let mut versions = Vec::new();
        {
            let mut vault = Vault::open(dir.path(), &key).unwrap();
            for i in 0..2u8 {
                let file_key = vault.new_file_key().unwrap();
                let version = vault.write(&file_key, vec![i; 300_000].as_slice()).unwrap();
                vault.settle(&version);
                vault.close().unwrap(); // closes the pack being filled
                versions.push(version);
            }
        }
        let first = dir.path().join("packs/00000001.pack");
        let second = dir.path().join("packs/00000002.pack");
        assert!(first.exists() && second.exists());
        let (hit, spared) = match what {
            "cut" => {
                let file = std::fs::OpenOptions::new().write(true).open(&second).unwrap();
                file.set_len(file.metadata().unwrap().len() - 1).unwrap();
                (1, 0)
            }
            "gone" => {
                std::fs::remove_file(&second).unwrap();
                (1, 0)
            }
            _ => {
                std::fs::remove_file(&first).unwrap();
                (0, 1)
            }
        };
        let mut vault = Vault::open(dir.path(), &key)
            .unwrap_or_else(|e| panic!("{what}: the Vault does not open: {e}"));
        // The Version in the pack left alone reads; the other is refused.
        let mut out = Vec::new();
        vault.read(&versions[spared], &mut out).unwrap();
        assert_eq!(out, vec![spared as u8; 300_000]);
        assert!(vault.read(&versions[hit], Vec::new()).is_err());
        // The pack is found damaged, and a new write goes to a new pack.
        assert_eq!(vault.damaged().unwrap().len(), 1, "{what}");
        let file_key = vault.new_file_key().unwrap();
        let third = vault.write(&file_key, vec![9u8; 300_000].as_slice()).unwrap();
        vault.settle(&third);
        vault.close().unwrap();
        let mut out = Vec::new();
        vault.read(&third, &mut out).unwrap();
        assert_eq!(out, vec![9u8; 300_000]);
        assert!(dir.path().join("packs/00000003.pack").exists());
    }
}
```

Adapt the names to the Vault's calls as they are; the behaviour is what matters. Also: the same with the newest pack still being filled (no `close` after the second write); and an Agent test in `crates/agent/tests/resilience.rs`: an Agent with a disk Store that holds the newest pack whole is stopped, the pack in its Vault is cut short, and it starts, shows `vault_damaged`, mends the pack from the Store, and the Alert ends.

**ADRs and docs.** ADR 0029, decision 1: replace "The pack being filled is not either: it is checked as it is first given out" with what `open` does now; add the amendment to its status line.

**Out of scope.** Scrubbing the Vault on its own. #211, #212, #243.

**Arjun's Library.** The index gets no new table. A Vault that opens today opens the same.

- [ ] The test above passes for all three cases, and for a pack still being filled
- [ ] An Agent whose newest Vault pack is damaged starts, raises `vault_damaged`, and mends the pack when a Store holds it whole
- [ ] A stale or missing index is still refused
- [ ] ADR 0029 says it

---

### 14: A version number, `fri` finds its Agent, and says what to do when none runs

**The problem.** Everything says version 0.0.0. `fri service install` runs the `fridrive-agent` found next to `fri` as it was started, so a `fri` reached through a link (as a package puts one in `/usr/local/bin`) finds no Agent. And "the FriDrive Agent is not running (no socket at …)" names no remedy, which is the first thing a new tester sees.

**Where.** `Cargo.toml` (`[workspace.package] version`), `app/pubspec.yaml`. `crates/fri/src/service.rs`: `agent_exe` (105), `install`. `crates/protocol/src/lib.rs`: `ClientError::NotRunning`'s text (3070). `crates/fri/src/main.rs`: where errors are printed (near 270). `app/lib/window/status_line.dart` (52 to 56). A new `docs/release.md`.

**Decided.**

1. **Version** `0.1.0-beta.1` in `Cargo.toml` and `app/pubspec.yaml` (`0.1.0-beta.1+1`). `publish = false` stays.
2. **`agent_exe`.** Look for `fridrive-agent` next to `fri` as it was started, as today. If none is there, look next to `fri` with every link resolved (`std::fs::canonicalize` of `current_exe`). Use the first found; the job file names that path. The error when neither has one stays, naming both places.
3. **No Agent running.** `fri` prints, for `ClientError::NotRunning`, in place of today's line:

   ```
   fri: the FriDrive Agent is not running (no socket at {path}).
     To run it now and at every login: fri service install
     If it should be running, its log says why it is not:
       {where the log is}
   ```

   The last line is `journalctl --user -u fridrive-agent -e` on Linux and `~/Library/Logs/fridrive-agent.log` on the Mac (the path `service.rs` writes into the job). `fri service install` itself, and `fri --version`, never print it. Keep the text in `fri`, not in the protocol crate's `Display`, so the app's own wording stays its own.
4. **The app** keeps its two lines and adds a third under them: "If it should be running, type “fri status” in a terminal to see why it is not."
5. **`docs/release.md`**, the checklist for cutting a release, short: raise the version in both places; raise `PROTOCOL_VERSION` and `OLDEST_PROTOCOL` (Rust and Dart) by one if any call, field, reason, kind or event was added since the last release; check the format table in `docs/design/catalog.md` names this release for any new format; update `docs/known-limits.md`; tag `v<version>`; publish the draft release the workflow made; then try the package on a clean user account on each system.

**Edge cases.** `fri` started through a link on Linux already resolves (`/proc/self/exe`); the Mac does not, which is what point 2 is for. A Homebrew-style link next to which an Agent link also exists keeps using the links, so upgrades that move the real files still work.

**Tests.** `service.rs` has unit tests for the job files; add one for `agent_exe`'s search, with the two places as parameters of an inner function (a link to `fri` in one temp folder, the Agent beside the real `fri` in another). A `fri` test of the not-running text on each system's branch. An app test of the added line.

**ADRs and docs.** `README.md`: replace "Early development" with one paragraph on what exists and a link to the guide (ticket 18 fills it).

**Out of scope.** Publishing crates. Updating by itself.

**Arjun's Library.** Unchanged. His installed job files keep the path they name.

- [ ] `fri --version` and the app's version say `0.1.0-beta.1`
- [ ] `fri service install` works when `fri` is reached through a link and the Agent sits beside the real `fri`
- [ ] With no Agent running, `fri status` says how to start it and where its log is
- [ ] `docs/release.md` exists

---

### 15: The release workflow and the Linux package

**The problem.** There is nothing to install: no release, no workflow that makes one, and on Linux no desktop entry or icon.

**Where.** New `.github/workflows/release.yml`, new `packaging/linux/`. `app/linux/CMakeLists.txt` (the program is `fridrive-app`, the id `org.fridrive.app`). The icon: `app/macos/Runner/Assets.xcassets/AppIcon.appiconset/app_icon_256.png`; if that is still Flutter's default mark, stop and ask Arjun for the FriDrive icon (section 5).

**Decided.**

1. **When.** On a pushed tag `v*`, and by hand (`workflow_dispatch`) for a dry run that uploads the packages as workflow artifacts and makes no release. The tag must equal `v` plus the version in `Cargo.toml`, or the job fails.
2. **How.** Every action pinned to a commit, as the `app` job of `ci.yml` does. `cargo build --release --locked -p fridrive-agent -p fri`, `flutter pub get --enforce-lockfile`, `flutter build linux --release`. The workflow's permissions are `contents: read`, and only the job that makes the release has `contents: write`.
3. **Linux build machine.** `ubuntu-22.04`, x86_64, so the programs run on any distribution with glibc 2.35 or newer and GTK 3.
4. **The Linux package** is `fridrive-<version>-linux-x86_64.tar.gz`, holding one folder:

   ```
   fridrive-<version>/
     bin/fri
     bin/fridrive-agent
     app/                      the Flutter bundle: fridrive-app, lib/, data/
     share/org.fridrive.app.desktop
     share/org.fridrive.app.png
     install.sh
     uninstall.sh
     README.txt                five lines: run ./install.sh, then see the guide (its address)
     LICENSE-MIT, LICENSE-APACHE
   ```

   `install.sh` (POSIX sh, no root) copies the folder to `~/.local/lib/fridrive`, replacing an earlier one; links `~/.local/bin/fri` and `~/.local/bin/fridrive-app` to it; writes `~/.local/share/applications/org.fridrive.app.desktop` with the full path in `Exec=` and `Icon=org.fridrive.app`; copies the icon to `~/.local/share/icons/hicolor/256x256/apps/`; and, when a FriDrive service is installed already, runs `fri service install` again so the Agent that runs is the new one. It ends by saying whether `~/.local/bin` is on the `PATH` and what to type next (`fri service install`, then `fri init` or `fri join`). `uninstall.sh` runs `fri service remove` and removes what `install.sh` put there; it never touches the Library (`~/.local/share/fridrive`) and says so.
5. **The release** is a draft pre-release named by the tag, with the packages and a `SHA256SUMS` file. Arjun publishes it.
6. A job at the end installs the Linux package on a clean runner, runs `fri --version`, `fri service install` (if the runner has a user systemd; otherwise starts `fridrive-agent` directly), `fri init` with a temp `FRIDRIVE_HOME`, `fri add` of a small folder and `fri status`, and fails the release if any fails.

**Edge cases.** `install.sh` run twice; run from a path with spaces; run while the Agent runs (the service is restarted by `fri service install`; a running `fri` or app is not replaced under itself because the folder is copied whole and then swapped by rename). A distribution without `~/.local/bin` on the `PATH`: say the line to add. Wayland and X11 both use the same `.desktop` entry.

**Tests.** The job of point 6. `shellcheck` on the two scripts in `ci.yml`. A dry run by hand before the first tag.

**ADRs and docs.** `docs/release.md` (ticket 14) names this workflow. ADR 0030 says the Linux program is `fridrive-app`; nothing to change.

**Out of scope.** `.deb`, `.rpm`, Flatpak, AppImage, arm64 Linux. Updating by itself.

**Arjun's Library.** Unchanged. He moves his own Devices from `cargo` builds to the package by running `install.sh`, which installs the service again on the path of the packaged Agent; the Library's folder is the same.

- [ ] A tag makes a draft pre-release with the Linux package and its checksums
- [ ] On a clean Linux user account: unpack, `./install.sh`, `fri service install`, `fri init`, and the app starts from the applications menu with its icon
- [ ] Installing again over a running FriDrive leaves the new Agent running and the Library as it was
- [ ] `uninstall.sh` removes the programs and leaves the Library

---

### 16: The Mac package

**The problem.** The Mac has only what `flutter build macos` makes: an app with an ad hoc signature and no Agent or `fri` in it.

**Where.** `release.yml` (ticket 15), new `packaging/macos/`. `app/macos/` (bundle id `org.fridrive.app`, deployment target macOS 12, `Release.entitlements` empty: not sandboxed, ADR 0030). `crates/fri/src/service.rs` (the launchd job; ticket 14's `agent_exe`).

**Decided.**

1. **One app holds everything.** `FriDrive.app`, with `fri` and `fridrive-agent` copied into `Contents/MacOS/` beside the app's own program. Both are built for Apple silicon and Intel and joined (`cargo build --release --locked --target aarch64-apple-darwin` and `x86_64-apple-darwin`, then `lipo -create`); Flutter's release build is universal already. Runs on macOS 12 and later.
2. **The package** is `FriDrive-<version>.dmg`, made with `hdiutil`, holding `FriDrive.app` and a link to `/Applications`.
3. **The terminal command.** The guide tells the person to run once:

   `sudo mkdir -p /usr/local/bin && sudo ln -sf /Applications/FriDrive.app/Contents/MacOS/fri /usr/local/bin/fri`

   With ticket 14, `fri service install` then finds the Agent inside the app and the launchd job names `/Applications/FriDrive.app/Contents/MacOS/fridrive-agent`, which stays the same across updates.
4. **Until ticket 17**, the app and the two programs get an ad hoc signature (`codesign --force --deep -s -`), and the release notes say how to open an app that is not notarised (right-click, Open; or `xattr -dr com.apple.quarantine /Applications/FriDrive.app`). Arjun uses this build for his own Macs and the hands-on checklist.
5. **Updating** is dragging the new app over the old one, then `fri service install`, which restarts the Agent. Say so in the guide.
6. The job that makes the package also runs, on the Mac runner, the smoke steps of ticket 15's point 6 against the programs inside the built app.

**Edge cases.** The app moved out of `/Applications` after `fri service install`: the job file names a path that is gone and launchd cannot start the Agent; `fri status` then prints ticket 14's text, and the guide says to keep the app in `/Applications` or run `fri service install` again. A Mac where `/usr/local/bin` is not on the `PATH` (it is by default). The Mac runner not arriving (GitHub capacity): the release job waits and can be run again; nothing else depends on it.

**Tests.** The smoke steps. `lipo -archs` on both programs shows both. `codesign --verify --deep` passes on the app.

**ADRs and docs.** ADR 0030: add under Consequences that the app's bundle carries `fri` and the Agent, and that the Agent runs from inside it as a launchd job.

**Out of scope.** Signing with a Developer ID (ticket 17). A menu-bar item, a login item set by the app, a Homebrew formula. Anything the Drive needs in the bundle (its own plan).

**Arjun's Library.** Unchanged; its folder is `~/Library/Application Support/FriDrive` as before. He runs `fri service install` once from the packaged `fri` so the job names the Agent in the app.

- [ ] A tag adds `FriDrive-<version>.dmg` to the draft release
- [ ] On a Mac: drag to Applications, make the link, `fri service install`, `fri init`; the Agent runs from inside the app and the app shows the Library
- [ ] Both programs run on Apple silicon and Intel
- [ ] Replacing the app with a newer one and running `fri service install` leaves the Library as it was

---

### 17: The Mac package is signed and notarised

*Waits for Arjun's Apple Developer account and the secrets in section 5. No other ticket waits for this one.*

**The problem.** An app that is not notarised is blocked by macOS until the person works around it, and a program whose signature changes with every build loses the folder permissions the person gave it (Desktop, Documents, Downloads) at every update.

**Where.** `release.yml`, the Mac job.

**Decided.**

1. The Mac job runs in a GitHub environment named `release`, which holds the secrets and asks for Arjun's approval before it runs.
2. With the secrets present: make a temporary keychain, import the certificate (`MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`), and sign from the inside out with the hardened runtime and a timestamp (`codesign --force --options runtime --timestamp --sign "$MACOS_SIGNING_IDENTITY"`): first `fri` and `fridrive-agent`, then every framework and library in the bundle, then the app with `Release.entitlements`. Never `--deep` for the real signature.
3. Make the `.dmg`, sign it, submit it with `xcrun notarytool submit --wait` using the API key (`MACOS_NOTARY_KEY_P8`, `MACOS_NOTARY_KEY_ID`, `MACOS_NOTARY_ISSUER_ID`), and staple it (`xcrun stapler staple`). A refusal fails the job and prints `notarytool log`.
4. Check before upload: `spctl --assess --type open --context context:primary-signature` on the `.dmg` and `codesign --verify --strict` on the app both pass.
5. Without the secrets (a fork, or before they exist) the job falls back to ticket 16's ad hoc signature and names the package `FriDrive-<version>-unsigned.dmg`, so nobody takes one for the other.
6. The keychain is deleted at the end of the job, also when it fails. No secret is ever printed.

**Edge cases.** The hardened runtime with an empty entitlements file: Flutter's release build needs none; if notarisation or a start under the hardened runtime shows one is needed, add only that one and say why in the pull request. The Agent runs the Proton Drive CLI as a child: that needs no entitlement.

**Tests.** The checks of point 4 in the job. Arjun's hands-on checklist (section 5) on a Mac that never ran FriDrive.

**ADRs and docs.** ADR 0030 point 1 says signing and notarising do not need the sandbox; add that releases are signed with a Developer ID and notarised.

**Out of scope.** The Mac App Store. Signing the Linux package.

- [ ] A tag makes a `.dmg` that opens on a clean Mac with no warning beyond "downloaded from the Internet"
- [ ] The app, `fri` and the Agent carry the same Developer ID
- [ ] Without the secrets the job still makes a package, named unsigned
- [ ] After an update, the Agent is not asked again for folders it was already allowed (Arjun checks this by hand)

---

### 18: The getting-started guide and the known limits

**The problem.** The app sends a new person to `fri init` and `fri add` in a terminal without saying where `fri` comes from, and nothing says what FriDrive does not do yet.

**Where.** New `docs/getting-started.md` and `docs/known-limits.md`; `README.md`; `app/lib/window/status_line.dart` (the lines near 56, 108 and 229 that name `fri` commands).

**Decided.**

1. **`docs/getting-started.md`**, written for someone who uses a terminal and has never seen FriDrive. In this order, each step with the command and what it prints: what FriDrive is in three sentences and that it is a beta beside the backup you have; install on Linux; install on the Mac (with the link command, and the folder permissions macOS asks for, as Arjun's checklist found them); `fri service install`; `fri init` and the Recovery phrase (write it down; it is the only way back when every Device is lost; anyone who has it can read the Library); add a Store on a disk and one in Proton Drive, and why the default Rule wants both; `fri add`, what is skipped and `fri skipped`, and that the folder's size is needed again on FriDrive's own disk; `fri status` and what "ok" means; the app; a second Device (`fri invite`, `fri join`, `fri approve`); getting files back (`fri files`, `fri get`, `fri versions`, `fri restore`, `fri trash`); stopping (`fri unwatch`, `fri store remove`, `fri devices remove` and what removing does not do); when every Device is lost (`fri recover`); updating (every Device, and what an older one shows meanwhile); removing FriDrive; where the logs are; how to report a problem (a GitHub issue, what to attach, never the Recovery phrase or keys) and a security problem (`SECURITY.md`).
2. **`docs/known-limits.md`**: the list in section 6 of this plan, kept true at every release (`docs/release.md` names it).
3. **`README.md`**: what FriDrive is, that it is in closed beta, links to the guide, the limits, the spec, the glossary and `SECURITY.md`. Keep the section on building the app.
4. **The app**: where it names a `fri` command to a person with no Library or no Agent, add once per screen: "“fri” comes with FriDrive; the guide says how to set it up" with the guide's address shown as text the person can select (the app opens no web pages).
5. Every command in the guide is run as written on the released packages before the pull request, on both systems where Arjun's checklist allows; a command that does not behave as the guide says is a bug to file, not a sentence to soften.

**Tests.** An app test for point 4. A check in `ci.yml` that every `fri <command>` named in `docs/getting-started.md` appears in `fri`'s `USAGE` (a small script or test that reads both).

**ADRs and docs.** None beyond the files above.

**Out of scope.** First run inside the app. A website. Translations.

- [ ] Someone who has only the guide and a package gets from nothing to a File with Copies in two Stores, and gets a deleted File back
- [ ] The app says where `fri` comes from
- [ ] The known limits are in the repository and match section 6
- [ ] CI fails when the guide names a command `fri` does not have

---

### 19: A way to report a security problem

**The problem.** There is no `SECURITY.md` and GitHub's private reporting is off, so a tester who finds a way to read someone's files has only a public issue to write.

**Where.** New `SECURITY.md` at the root.

**Decided.** `SECURITY.md` says: report through GitHub's "Report a vulnerability" on this repository's Security tab, not in a public issue; what to include; that Arjun answers within a week; that the beta has no bounty; which versions are supported (the newest beta only); and what is in scope (the Agent, `fri`, the app, the formats in Stores) and what is already known and stated (`docs/known-limits.md`: a removed Device keeps the key, keys are plain files, the relay servers see a Device's key and address). Arjun turns private reporting on (section 5); the pull request is not merged before he has, so the file never points at a button that is not there.

- [ ] `SECURITY.md` is at the root and linked from the `README.md`
- [ ] Private vulnerability reporting is on for the repository

---

### 20: A restarted Agent takes its lock

**The problem.** `when_proton_was_last_checked_outlives_a_restart` failed in CI on `main`: the test killed its Agent, waited for it, started a new one on the same home, and the new one said "another Agent is already running" and exited with status 3. If that can happen in a test it can happen after a real crash, and there it is worse: the systemd job has `RestartPreventExitStatus=3`, so the Agent would stay down.

**Where.** `crates/agent/src/main.rs`: `lock` (3645), `run` (3573). `crates/agent/tests/proton.rs`: the test (704) and `RunningAgent` (its `Drop` kills and waits, line 26). `crates/fri/src/service.rs`: `unit` (`RestartPreventExitStatus`), `plist`. `crates/agent/src/reached.rs` and wherever the Agent starts other programs (the Proton Drive CLI, `xdg-open` is the app's, not the Agent's).

**Decided.**

1. **Find the cause first, and write it into the issue.** The guess to test: the lock is a `flock` on `agent.lock`, which belongs to the open file, and a child the Agent starts shares that open file between its fork and its exec (Rust opens files close-on-exec, so only until the exec). An Agent killed in that moment leaves a child that still holds the lock for an instant. To test it: make the old Agent start children in a tight loop (the fake Proton CLI the tests use, run by a `FRIDRIVE_TEST_` switch in debug builds), kill it with SIGKILL, start a new one at once, a few hundred times, on Linux and on the Mac; when the new Agent finds the lock held, log which processes have `agent.lock` open (`/proc/*/fd` on Linux, `lsof` on the Mac). If the guess is wrong, the log names the real holder; follow it.
2. **The fix, whatever the cause turns out to be:** when the lock is held, the Agent tries again every 100 ms for up to 3 seconds before it says another Agent runs and exits with status 3. A holder that is only passing is gone long before; two real Agents still end as today, three seconds later. If the cause is a child holding the open file, also close that door where it is cheap (for example by taking the lock on a file opened in a way the children cannot share), but the wait is the fix that must be there.
3. `fri service install`'s check that an Agent already runs is not changed.

**Edge cases.** Two Agents started at once by hand: one wins, the other waits three seconds and exits 3. An Agent stopping slowly (it holds the lock until all its threads are done, as `run` says): a restart within those seconds now waits for it instead of giving up, which is what a service manager wants.

**Tests.** A test in `crates/agent/tests/resilience.rs` that starts an Agent, kills it with SIGKILL while it runs children in a loop (the switch of point 1), and starts a new one on the same home at once, 50 times: every start must succeed. A test that a second Agent started while the first runs exits with status 3 and the message, after about three seconds and not before one.

**ADRs and docs.** The comment on `lock`. The issue's closing comment says what the cause was, or that it was not found and what was ruled out.

- [ ] The cause is written down, with how it was shown, or what was ruled out
- [ ] An Agent started right after another was killed starts, every time, on Linux and the Mac
- [ ] A second Agent beside a running one still exits with status 3
- [ ] `when_proton_was_last_checked_outlives_a_restart` passes 200 times in a row locally

---

### 21: The flaky tests: #240, #266 and two recovery tests

**The problem.** `main` is red about half the time. Apart from Mac runners that never arrive (ticket 22) and the lock (ticket 20), these tests have failed without a change that explains it: `a_call_past_the_most_a_connection_runs_is_refused_and_cancel_still_answered` (#240), `copies_another_device_put_in_a_store_count_once_the_device_taking_it_over_reads_them` (#266), `a_device_still_running_approves_a_recovered_one_which_then_takes_only_its_stores_over` (three times), and `a_recovered_device_rolled_back_after_its_code_was_typed_joins_again_in_its_place`. A red `main` hides real failures, and some of these may be real.

**Where.** `crates/agent/tests/operations.rs` (near 429), `proton.rs` (near 1680), `recover.rs`, `rejoin.rs`; the product code each one exercises.

**Decided.** One pull request per test is fine; one issue for the two recovery tests. For each:

1. **Make it fail on purpose.** Run it alone in a loop (`cargo test -p fridrive-agent --test <file> <name> -- --exact` a few hundred times), then under load (several loops at once, or `stress-ng --cpu`), on Linux; read the CI logs of its past failures.
2. **Say which it is:** a test that checks too early, or FriDrive doing something wrong. Write that into the issue with the evidence.
3. **Fix that.** A test that checks too early waits for what it checks, with a deadline, as the other tests do; it never gets a longer sleep or a retry. A product fault is fixed in the product, with the test left strict.
   - #240: the issue already names the likely cause (63 cancelled gets may still be deleting their temporary files): wait, with a deadline, until only `again.pdf` is left, and look at `closing_the_connection_cancels_its_operations` for the same check.
   - #266: the log line "cannot reach the other Device: it did not answer in time" came just before. Find whether one missed dial is retried later than the test waits, or lost for good. The second is a product fault in the Link: fix it there.
   - The two recovery tests: no cause is known. Start from their CI logs.
4. **When a cause cannot be found** after an honest try, do not mark the test ignored. Add what the failure needs to be understood next time (the Agents' logs printed on failure, if they are not) and write what was ruled out. Tell Arjun.

**Tests.** Each fixed test passes 200 times in a row alone and 50 times under load.

- [ ] #240 closed with its cause
- [ ] #266 closed with its cause, in the test or in the Link
- [ ] The two recovery tests each have a cause written down and fixed, or what was ruled out and better logs for next time
- [ ] No test was given a longer sleep, a retry or an ignore

---

### 22: CI is pinned and locked, and the Mac no longer blocks a merge

**The problem.** The `test` job names its actions by tag while the `app` job names them by commit. Builds do not pass `--locked`. Mac jobs are often cancelled after 15 minutes with "The job was not acquired by Runner", which is GitHub having no Mac runner free and which no change to the code cures; it makes `main` look broken and would block every merge once `main` is protected.

**Where.** `.github/workflows/ci.yml`.

**Decided.**

1. **Pinned.** Every action in `ci.yml` is named by commit with the version as a comment, as the `app` job does already. Justification for bringing this "fix during the beta" point in: the release workflow (ticket 15) builds what testers install from the same actions, and it must not be the only pinned one.
2. **Locked.** `cargo clippy`, `cargo test` and `cargo build` pass `--locked`.
3. **Linux on every pull request and every push to `main`:** the `test` and `app` jobs on `ubuntu-latest`. These are the checks a merge needs.
4. **The Mac once a night and on demand:** the same two jobs on `macos-latest` run on a schedule (once a night, on `main`), on `workflow_dispatch`, and on a pull request that carries the label `mac`. They no longer run on every push. A night run that fails opens (or comments on) one issue titled "The nightly Mac run failed", with the link; a run that never got a runner is run again once by the workflow before it counts as failed.
5. **One run at a time per branch:** `concurrency` with `cancel-in-progress` for pull requests, so pushes in a row do not queue.
6. `shellcheck` for `packaging/` once ticket 15 adds scripts (that ticket adds the step).
7. The pull request says which checks Arjun should require when he protects `main` (section 5): `test (ubuntu-latest)` and `app (ubuntu-latest, linux)`, by the names the jobs have after this change.

**Edge cases.** A change that only the Mac breaks is found the next morning instead of at once; anyone touching `folders.rs`'s watcher, `service.rs`'s launchd code, `disk.rs`, or `app/macos` puts the `mac` label on the pull request. Say that in `CLAUDE.md` under "How we build" in one line.

**Out of scope.** An advisory check (`cargo audit` or `cargo deny`) and updating `serde_json`: file one issue for both. Self-hosted Mac runners.

- [ ] Every action in `ci.yml` is pinned to a commit; every cargo step is `--locked`
- [ ] A pull request needs only Linux jobs to be green, and gets them without waiting for a Mac
- [ ] The Mac jobs run every night on `main`, and on a pull request labelled `mac`
- [ ] A failed night run leaves an issue

## 4. Decisions only Arjun can take

Each has a default. Work goes on with the default; an answer that differs changes only the ticket named.

1. **Copies in a removed Device's disk or Proton Store (ticket 03).** Default: they do not count until a Device takes the Store over, and `fri status` says how. The other way is to keep counting them and raise an Alert. The default is chosen because no Device checks such a Store, so counting it is saying "safe" on no evidence, and a lost laptop's disk would count for good; the price is Copies made again elsewhere when a takeover comes late.
2. **What is skipped (ticket 07).** Default: `target`, `tmp`, `venv`, `.venv` and `Caches` are no longer skipped by name; a folder is skipped when it carries a cache tag, is `Library/Caches`, or is the `bin`, `include`, `lib` or `lib64` of a Python environment (beside a `pyvenv.cfg`), whose other files are recorded. Decided by Arjun: nothing that happens in a skipped folder makes a File count as deleted, so one really deleted there stays listed. On his own Devices this records some folders for the first time. The other way keeps the names and only reports them.
3. **The reserve (ticket 10).** Default: a tenth of FriDrive's own disk, 5 GiB at most, and `fri add` refuses a folder that does not fit before recording anything.
4. **The no-Copy Alert (ticket 04).** Default: only for a File's newest Version, not for Files in the Trash or older Versions, after 10 minutes. Wider would mean an Alert that can never end for a Version lost for good.
5. **Command names.** Defaults: `fri trash`, `fri folders`, `fri unwatch`, `fri skipped`, `fri status --problems`, `fri restore … --at now`.
6. **The Mac and the Apple account (ticket 17).** Default: the beta does not open to Mac testers with an unsigned package; it waits for signing. If the account is late, the choice is to open for Linux testers first, or to hand Mac testers the unsigned package with the two lines that open it. The second costs each tester their folder permissions at every update.
7. **Formats (ticket 11).** Default: ADR 0031 as written there, amending ADR 0028: from the first release Devices may be updated one at a time, and an older one holds back what newer ones write until it is updated. Until the first release he still updates his own Devices together.
8. **The two tickets that go along (12 and 13).** Default: both in. Either can be dropped back to "fix during the beta" without touching another ticket, except that ticket 12 is the first proof of ticket 11's raise.
9. **Protecting `main` (ticket 22).** Default: pull requests only, with the two Linux checks required and the Mac checked nightly.
10. **What is built for.** Default: Linux x86_64 with glibc 2.35 or newer; macOS 12 or later, Apple silicon and Intel in one app. No arm64 Linux. If one of his own Devices is outside that, say so before ticket 15.
11. **The version.** Default: `0.1.0-beta.1`, then `-beta.2` and so on; tags `v0.1.0-beta.N`.
12. **The limit told to testers on Library size.** Default: 50,000 Files, a cautious number that is not measured (every Agent start puts the whole Catalog log in every Store).
13. **The order of the features** (section 1). Default: Stores and the Drive first and together, then filing, then Merges, with content ids and filing by hand beside the Drive.
14. **Security reports (ticket 19).** Default: GitHub's private reporting only, no e-mail address, an answer within a week.

## 5. Arjun's own tasks

None of these blocks a ticket except where it says so.

### The Apple Developer account (blocks ticket 17 only; needed by the Drive's Mac part)

1. Join the Apple Developer Program as an individual (developer.apple.com/programs; a yearly fee; approval can take a few days).
2. Make a **Developer ID Application** certificate: on a Mac, Keychain Access, Certificate Assistant, "Request a Certificate from a Certificate Authority", saved to disk; at developer.apple.com, Certificates, add "Developer ID Application" with that request; download it and open it so it joins its private key in the keychain; export the pair as a `.p12` with a password.
3. Make an **App Store Connect API key** for notarising: appstoreconnect.apple.com, Users and Access, Integrations, App Store Connect API, a team key with the Developer role; download the `.p8` once; note its Key ID and the Issuer ID shown on that page.
4. In the repository's settings, make an environment named `release`, with himself as required reviewer and limited to tags `v*`, holding these secrets, by these names:

   | Secret | What it is |
   |---|---|
   | `MACOS_CERTIFICATE_P12` | the `.p12`, base64 (`base64 -i cert.p12`) |
   | `MACOS_CERTIFICATE_PASSWORD` | the `.p12`'s password |
   | `MACOS_SIGNING_IDENTITY` | the certificate's name as the keychain shows it: `Developer ID Application: <name> (<team id>)` |
   | `MACOS_NOTARY_KEY_P8` | the `.p8`, base64 |
   | `MACOS_NOTARY_KEY_ID` | the key's Key ID |
   | `MACOS_NOTARY_ISSUER_ID` | the Issuer ID |

5. Keep the `.p12`, its password and the `.p8` somewhere safe outside the repository; the `.p8` cannot be downloaded twice.

### Repository settings

- Turn on private vulnerability reporting (Settings, Security, "Private vulnerability reporting") before ticket 19 merges.
- After ticket 22 merges, protect `main`: require a pull request, require the checks `test (ubuntu-latest)` and `app (ubuntu-latest, linux)` (by the names that ticket's pull request gives), no force pushes.
- If the app's icon in `app/macos/Runner/Assets.xcassets` is not yet FriDrive's mark, put the mark there as PNGs (16 to 1024) before ticket 15.

### Before upgrading his own Devices to a build with ticket 11

Stop the Agent on one Device, copy its whole FriDrive folder elsewhere, and start the new Agent on the copy with `FRIDRIVE_HOME` set to it and `FRIDRIVE_LINKS=direct`, with no Store connected. `fri status` and `fri files` on the copy must show what the Device showed before. Then upgrade every Device together and keep the copies for a week.

### The real Proton Drive CLI (#178)

Do the steps in #178 as written, once on Linux under the systemd user service and once on the Mac under launchd, with the packaged build. It passes when the sign-in page is printed while the CLI still waits, the Store is added after signing in, Ctrl-C leaves no `proton-drive auth login` running, and a Copy put there is listed by `fri status` the next day (the daily check ran). If the page only arrives when the CLI ends, file what #178 says and it becomes a must-fix ticket.

### The Mac hands-on checklist

On a Mac, from the package of ticket 16 (and again from ticket 17's on a Mac or user account that never ran FriDrive). Write down what happens at each step; each "no" is an issue.

1. Opening the `.dmg`, dragging the app, first start: what macOS asks or warns of.
2. The link command and `fri service install`: the Agent runs (`fri status`), survives a logout and login, and a restart.
3. `fri add ~/Documents`, `~/Desktop` and `~/Downloads`: which permission prompts appear, what they name, and what `fri status` says if one is refused. After an update of the app (signed build), are they asked again?
4. A folder inside iCloud Drive with files kept only online (the cloud icon): are they recorded, skipped, or downloaded by being read? What does `fri skipped` or `fri status` say?
5. File names with accents typed on the Mac (é as one letter and as letter plus accent), with emoji, and very long ones: recorded, listed by `fri files`, got back with `fri get` under the same name, and the same File on a Linux Device.
6. Sleep for a night with the lid closed, then wake: `fri status` shows syncs and Stores catching up within minutes.
7. An external disk Store: unplug it while Copies are put, plug it back the next day.
8. The app: every screen in light and dark, with VoiceOver on for the Devices screen and one removal, and with "Reduce transparency" on.
9. A scripted file with the executable bit, restored after ticket 12: runs.
10. Removing FriDrive as the guide says: nothing of it runs, the Library's folder is still there.

### The unattended weeks

**The first run** starts as soon as tickets 01 to 13 are merged and a package exists (tickets 14 to 16), on the must-fix build. **The count starts again** on the final build with the four features in it, because they touch his files, and that second run is the one the beta waits for.

Set-up: at least two Devices, one Mac and one Linux, installed from the packages, the Agent as a service, real folders, the default Rule (2 Copies, 2 kinds of media, 1 offsite) with one disk Store and the Proton Store. The backup he already has keeps running.

Every day, on each Device, two minutes, written into one dated line of a notes file:

- `fri status`: Health is ok; no Alert, or only one he can explain; no File short for longer than a day; each other Device synced within the last day it was awake; each Store's last Copy is newer than his last save.
- The Agent's log since yesterday holds no `panicked` and no line he cannot explain (`journalctl --user -u fridrive-agent --since yesterday`, or the tail of `~/Library/Logs/fridrive-agent.log`).

Every week:

- **Get back:** three Files picked without looking, one of them large, fetched with `fri get` to a temp folder and compared byte for byte with the original (`cmp`).
- **History:** one File he edited that week restored to its Version of a few days before (`fri restore --at`), looked at, and restored forward again.
- **Trash:** a small folder deleted, listed with `fri trash`, put back with `fri restore <folder> --at now`.
- **A fault on purpose, a different one each week:** the disk Store unplugged for a day; the laptop asleep for two days; both Devices restarted; Proton signed out and in again; a pack deleted from the disk Store by hand (the next check must record it and put it again); the Linux Device's clock left alone but its network off for a day. Each must show in `fri status` while it lasts and clear by itself after.
- **Room:** the size of FriDrive's folder and of each Store, noted, so growth is seen.

Once in each run:

- **A whole recovery** on a spare machine or a new user account: `fri recover` from the Recovery phrase with the disk alone, and again with Proton alone; `fri files` lists what the Devices list; a sample of 50 Files fetched and compared.
- **An update one Device at a time:** install the next build on one Device, see the older one say it needs a newer FriDrive and hold back, update it, see both level again.
- **A Device removed and joined again.**

**It fails, and the count starts again after the fix, when any of these happens:** a File or Version cannot be got back, or comes back different; `fri status` says ok, or shows no Alert and nothing short, while a Copy it counts is in fact not there (found by the weekly checks or the recovery); the Agent is not running without his having stopped it, or needs anything done by hand to its folder to run; FriDrive changes, moves or deletes a file of his that he did not ask it to; a disk is filled past the reserve; a fault made on purpose does not show, or does not clear.

**It passes** after three weeks in a row with none of those, on the final build, on both Devices. Anything smaller that he notices is an issue and does not restart the count.

### Inviting testers

After everything in section 1's list is true: pick the first three to five people, each with at least one Mac or Linux machine and a backup of their own; send them the release, the guide and the known limits; ask each to say after the first evening where they got stuck, before anything else; add more only after the first ones have a Library with Copies in two Stores and have got a file back.

## 6. What testers are told are known limits

This list becomes `docs/known-limits.md` (ticket 18) and is kept true at every release. The Drive, Merges of duplicates, Filing, and S3, iCloud and Google Stores are not on it: the beta waits for them, and their plans say what each leaves out.

**Not built yet**

- Paperless and Apple Photos as Sources. Spaces and sharing. Phones and tablets.
- Making, joining or recovering a Library inside the app: that is done with `fri` in a terminal.
- Updating by itself: a new release is installed by hand, on every Device.
- Thinning of old Versions: history is never thinned and the Trash never empties, so storage only grows. Large files that change often grow it fastest.

**Keep in mind**

- This is a beta. Keep the backup you have.
- The Recovery phrase is the only way back when every Device is lost, and anyone who has it can read the Library.
- A removed, lost or stolen Device keeps the Library's key and can still read what it can get at. The keys cannot be changed yet. End its Proton session and keep disks away from it.
- The keys on a Device are plain files in FriDrive's folder: turn on disk encryption (FileVault, LUKS).
- Devices find each other through public relay servers (iroh's), which see a Device's key, its address and when it is online, never file names or contents.
- A Library of more than about 50,000 Files is untested and will be slow to start: each start puts the whole Catalog in every Store.
- FriDrive keeps an encrypted Copy of every File in its own storage, so a watched folder needs its size again on that disk.

**Known gaps**

- Some folders and files are never recorded (caches, temporary files, symbolic links); `fri skipped` lists them, and there is no way yet to include one or to skip one of your own. A File recorded before its folder was skipped, or moved into one, stays in the Library even once its file is deleted there. So may some files of a cache or a Python environment that was copied into a watched folder slowly (over a minute, or with pauses of more than 2 seconds), or while the Agent started, that folder was added or a folder above it was renamed, if what marks it as one was copied last; nothing removes such Files yet. What is left of a skipped folder when the Agent restarts in the middle of its deletion may be recorded and go to the Trash.
- When a file is moved away, or is found gone after the Agent was stopped, FriDrive looks through every skipped folder for it each time, which takes longer the more files they hold.
- `fri add` of `/`, of a whole home folder, or of a folder with network mounts in it is not guarded against; add the folders you mean.
- A restored file gets back its contents, its mode and its modified time, not its owner, ACLs or extended attributes. A mode changed without the contents changing is recorded at the next change of contents.
- A File whose newest Version lost every Copy, while the file is still in its folder, is not stored again by itself; change and save it.
- Files a lost Device saved after its last sync do not appear when another Device takes its disk over.
- A Device whose clock was once set far ahead has its later changes held back by the others until their clocks reach that time.
- `fri recover` refuses as a whole when any one Device's changes cannot be taken in.
- On Linux, a folder tree with more sub-folders than the system lets one user watch misses changes until the Agent starts again.
- One very large file holds up other work while it is stored, and adding a large folder shows no progress until it is done.
- Stores are checked slowly: a pack gone from a disk is found within minutes, from Proton Drive within a day, and damage inside a pack only when it is used.
- A Store's damaged Copy found by `fri get` is not yet recorded as lost.
- The app does not show a Recovery phrase that was never confirmed, and does not list watched folders or what is skipped.
- `fri <command> --help` runs the command (#265). See also #212, #219 and #264.
