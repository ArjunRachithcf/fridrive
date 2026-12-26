# S3, Google Drive and iCloud Drive as Stores: plan

Written 24 Dec 2026 against `main` 91439d8. One ticket is one session and one pull request. The implementer knows only this repository and this plan.

## Goal

A Device keeps encrypted Copies in an S3-compatible bucket (at a provider, or on the user's own NAS), in a Google Drive folder and in the iCloud Drive folder of a Mac. Each counts toward the Rule as ADR 0022 P2 says, is shown in `fri status` and the app, and alone, with the Recovery phrase, rebuilds the Library.

## In

- rclone, run as a separate program, behind the existing `Store` interface (spec, "Cloud connections"), for S3 and Google Drive.
- The iCloud Drive folder on a Mac, written as a folder, with a Copy recorded only once iCloud says it is uploaded.
- Adding, signing in, giving keys, status, recovery and takeover after recovery, through the Agent, for `fri` and the app.

## Out

- iCloud and Google as **Sources** (reading originals from them). The spec names both; nothing here reads a user's own files from either.
- Mailbox letters (ADR 0014) in the new Stores, and reading another Device's S3 or Google Store. Both stay Proton only.
- SMB. A NAS share mounted as a folder is already a local-disk Store (ADR 0022, table of P2).
- iCloud reached directly from Linux (see T8: checked, not built, unless Arjun decides otherwise). A Linux Device's Versions reach iCloud through the Mac's Store, by the fetch moves of ADR 0021 and 0022, with no work here.
- More than one Google account on one Device. Google Workspace shared drives. S3 storage classes that cannot be read at once (Glacier and the like).
- Bundling rclone (decision A1).

## Done when

Every ticket's checklist holds, the manual checks at the end were run by Arjun with real accounts, and on two Devices `fri status` shows a Rule of 3 Copies, 2 kinds of media, 2 offsite met by a Vault, an S3 bucket at a provider and a Google Drive folder, and `fri recover` from the bucket alone gives back every File.

## Must be merged first (other plans)

From `docs/plan/closed-beta.md`, by name: the Catalog format number (T2, T3, T4 and T6 add kinds of record an older FriDrive cannot read; follow what that ticket says a new kind of record must do to the number), honest counting of Copies (a Copy in a new Store must count as that ticket decides), the disk room checks (uploads pass through files in the Agent's home), and packaging. Signing helps but nothing here waits for it (a stable signature is what lets the Agent read the Mac's keychain without a prompt at every update). Nothing here re-plans them.

## Facts checked, and not checked

Checked in rclone's own documentation (`docs/content` in its repository, December 2026):

- `rclone config create <name> <type> key=value … --non-interactive` answers with a JSON question, and `--continue --state --result` goes on; passwords given to it are obscured, which is not encryption.
- A remote can be defined by environment variables alone: `RCLONE_CONFIG_<NAME>_TYPE`, `RCLONE_CONFIG_<NAME>_<OPTION>`.
- The config file can be encrypted; the password comes from `RCLONE_CONFIG_PASS` or `--password-command`.
- Exit codes: 3 directory not found, 4 file not found, 5 temporary, 7 fatal.
- `rclone lsjson --stat --hash --hash-type md5 <path>` gives one object's `Size` and `Hashes`.
- S3: an object uploaded in one part has its MD5 as ETag; not so with SSE-KMS or SSE-C. Parts start above `upload_cutoff` (200 MiB by default), far above a pack. `no_check_bucket` stops rclone trying to make the bucket.
- Google Drive: MD5 for every file; `use_trash` is on by default; scopes include `drive.file` (only files the client made; **access is tied to the client id**: with another client id the files are not seen). **rclone's shared Google client id is being retired during 2026**, so a client id of one's own is required.
- iCloud Drive backend (`iclouddrive`, since rclone 1.69): signs in with the Apple ID password and a 2FA code, the trust token lasts 30 days, then sign in again. The documentation now says Advanced Data Protection is supported when "Access iCloud Data on the Web" is on. No hash is listed for it.

Check first (not verified; a ticket or a manual check settles each, and no ticket may build on one as fact before then):

- C1. What `rclone cat` and `rclone lsjson --stat` answer for an object that is not there, and for a folder that is not there. Settled in T1 against the real program with its `local` backend.
- C2. Which words rclone prints when S3 keys are refused, and when a Google token is revoked. Settled by manual checks M2 and M4; until then T2 and T4 match the strings listed there and treat anything else as a plain failure.
- C3. That a Google "Desktop app" client with only `drive.file` needs no security assessment, and what the cap and the warning screen are while the app is not verified. Decision A2.
- C4. That a file written into the iCloud Drive folder by a program outside the sandbox reports `NSURLUbiquitousItemIsUploadedKey` truthfully, that macOS 14 and later keep an evicted file under its own name with its size (a dataless file, not a `.icloud` stub), and whether macOS asks for consent when a launchd job opens `~/Library/Mobile Documents`. Spike T5, on Arjun's Mac.
- C5. That the `keyring` crate reaches the macOS Keychain and the Secret Service as D4 needs (its features and licence are checked when T2 adds it), and that a keychain item the Agent wrote under launchd is read back without a prompt after a restart, on a signed and on an ad hoc build. Manual check M1.
- C6. Whether a file removed from the iCloud Drive folder by `unlink` is kept in iCloud's Recently Deleted. Spike T5. Nothing is built on it.

## Decided for all tickets

**D1. Which Store reaches what.** One Store kind per place, whatever reaches it:

| Kind in the Catalog | Place | Reached through | Kind of media, offsite |
|---|---|---|---|
| `S3` | endpoint, bucket, prefix | rclone, remote defined by environment | stated when added (D5) |
| `GoogleDrive` | a folder at the top of My Drive | rclone, remote `google` in FriDrive's own rclone config | cloud, offsite |
| `ICloud` | a folder at the top of iCloud Drive | on a Mac, the folder `~/Library/Mobile Documents/com~apple~CloudDocs/<folder>` | cloud, offsite |

Each place holds what a local-disk or Proton Store holds: a marker file `fridrive-store` with `<library id> <store id>`, and each pack as `<name>.pack`. Catalog Copies go through `put_catalog` unchanged.

**D2. What makes an upload whole.** A Copy is recorded only when one of these holds, checked after the upload by a call of its own, never taken from the upload's own report:

- S3 and Google Drive: the Store reports the object's length and MD5, and both are the pack's (the MD5 is the server's, of what arrived). An object with no MD5 (SSE-KMS) falls to the next line.
- No hash from the Store: the pack is read back once and is byte for byte the pack.
- iCloud folder: the file is on disk, synced, with the pack's bytes, and iCloud reports it uploaded (T6).

A file under a pack's name with another length or hash, left by this very put, is removed (D3) and the put fails, to be tried again; one that was there before the put is `Differs`, as on every Store.

**D3. Removing a pack.** `Store::delete` is called only for a damaged pack a recorded Copy needs and for old Catalog Copy generations. S3: the object is deleted (as a file on a disk is; a bucket with versioning keeps it, which is the user's setting). Google Drive: to Google's trash, never emptied by FriDrive (ADR 0013 applies as written; Google empties it after 30 days). iCloud folder: the file is removed.

**D4. Credentials.** FriDrive never writes a key or token to a log, an error, an event, a command line or the Catalog.

- A small keeper in the Agent (`secrets.rs`): `put(name, value)`, `get(name)`, `delete(name)`. It uses the system keychain through the `keyring` crate (macOS Keychain; Secret Service on Linux) under the service `org.fridrive.agent`. Where no keychain answers (a server without a desktop), it keeps each value in `<home>/secrets/<name>`, mode 0600, and every client says so once, in the words of T2. Tests use the file form through `FRIDRIVE_SECRETS=file`.
- S3: the access key id and the secret access key are in the keeper as `s3-<store id>`. Each rclone run gets them in its environment only. No rclone config entry exists for S3.
- Google: the token is rclone's, in FriDrive's own rclone config `<home>/rclone/rclone.conf`, which rclone encrypts under a password of 32 random bytes kept in the keeper as `rclone-config` and given to each run as `RCLONE_CONFIG_PASS`. The user's own `~/.config/rclone` is never read or written: every run sets `RCLONE_CONFIG`.
- iCloud folder: none. The Mac is signed in to iCloud itself.
- What rclone says is cut to 500 characters before it goes into an error, and the access key id and secret of that Store are replaced by `***` in it first.

**D5. S3 states its kind of media and whether it is offsite** (ADR 0022 P2), in the `StoreAdded` record:

| The user says | Kind of media | Offsite |
|---|---|---|
| at a provider (`--provider`) | cloud | yes |
| on my own NAS, at home (`--nas`) | external disk | no |
| on my own NAS, in another building (`--nas --offsite`) | external disk | yes |

Exactly one of `--provider` and `--nas` is required; `--offsite` goes only with `--nas`. Changing it later is out of scope (retire the Store and add it again).

**D6. Signing in and giving keys go through the Agent** (ADR 0002, ADR 0026 point 8). `google_sign_in` is an operation as `proton_sign_in` is. S3 keys are parameters of `add_s3_store` and `set_store_keys`, sent once over the local socket, as the Recovery phrase is.

**D7. rclone is required, not bundled** (decision A1). Found as the Proton Drive CLI is: `FRIDRIVE_RCLONE`, else the first `rclone` on the `PATH`, `/usr/local/bin` or `/opt/homebrew/bin` (`fridrive_protocol::rclone()`). The Agent asks `rclone version` once per start and refuses one older than `RCLONE_MIN` (1.69, raised to the version T1's CI pins if T1 finds it must be) with: `rclone <found> is older than <min>, which FriDrive needs; update rclone`. Not found: `cannot run rclone (<path>); is it installed? See https://rclone.org/install/`.

**D8. The Mover treats S3 and Google as it treats Proton, and iCloud as a disk**, with the differences each ticket names. No behaviour of local-disk and Proton Stores changes in any ticket; their tests must pass untouched.

## Tickets

Tickets are T1 to T8; "S3" always means the storage. D1 to D8 are the decisions above.

| # | Ticket | Size | Blocked by | Runs beside |
|---|---|---|---|---|
| T1 | rclone behind the `Store` interface, with a fake rclone | M | — | T5 |
| T2 | `fri store add --s3`: Copies in a bucket, keys in the keychain | L | T1, closed-beta tickets above | T5 |
| T3 | Recover from an S3 Store, read from it, take it over | M | T2 | T4, T6 |
| T4 | `fri store add --google`: sign-in through the Agent, Copies in Google Drive, recovery | M | T2 (T3 for its last two checks) | T3, T6 |
| T5 | Spike on a Mac: what iCloud says of an upload | S | — (needs Arjun's Mac) | all |
| T6 | `fri store add --icloud` on a Mac: a Copy counts once iCloud has it | M | T2, T5 | T3, T4 |
| T7 | The app adds S3, Google Drive and iCloud places | M | T2, T4 (T6 for iCloud) | T3 |
| T8 | iCloud straight from Linux: checked and written down, not built | S | T1 | all |

Order when working alone: T1, T2, T3, T4, T7, then T5 and T6 when the Mac is at hand, T8 last.

---

## T1: rclone behind the `Store` interface, with a fake rclone

**Problem.** `fridrive-store` has `LocalDisk`, `ProtonDrive` and `Fake`. Nothing reaches a place through rclone.

**Where.** New `crates/store/src/rclone.rs`, exported from `lib.rs` beside `ProtonCli` and `ProtonDrive`. Model: `proton.rs` (`cli`, `Scratch`, the stop flag, the timeouts). New `crates/store/tests/fake-rclone`, model `tests/fake-proton-drive`. Tests in `crates/store/tests/store.rs` and `catalog.rs`. CI: `.github/workflows/ci.yml`.

**Decided behaviour.**

- `Rclone { program, transfers, stop, env: Vec<(String, String)> }`: how rclone is run. Every run: the given `env` added to the Agent's, `stdin` null, output read, killed on `stop` (`Error::Stopped`) or after `META_TIMEOUT` (2 minutes) or `TRANSFER_TIMEOUT` (30 minutes), as `ProtonDrive::cli` does. Always passed: `--retries 1 --low-level-retries 3 --contimeout 30s --timeout 5m`. Never passed: `-v`, `-vv`, any `--dump`.
- `RcloneStore { cli, at: String, id, hashed: bool, scrub: Vec<String> }`, where `at` is `<remote>:<path>` with no trailing slash and `scrub` holds strings replaced by `***` in whatever rclone said (D4).
- `create(cli, at, id)`: as `ProtonDrive::create`: marker there with this id, done; with another, `Unusable::AnotherStore`; none, write it (`rclone copyto <scratch>/fridrive-store <at>/fridrive-store --ignore-existing`), then read it back and compare. The folder or prefix is made by the upload; a bucket is never made (the caller sets `no_check_bucket`).
- `id_in(cli, at)`, `reach()`: the marker through `rclone cat <at>/fridrive-store`.
- `get(name)`: `rclone cat <at>/<name>.pack`, its output read up to `PACK_LIMIT + 1` bytes; more is `Failed("… is larger than any pack")`; not there is `None`.
- `list()`: `rclone lsjson --files-only --no-modtime --no-mimetype <at>`; each `<name>.pack` with its `Size`; fails with `Unusable::NotThere` unless the marker is in the listing; a name `PackName::new` refuses is left out.
- `delete(name)`: `rclone deletefile <at>/<name>.pack`; not there changes nothing.
- `put_all(packs)` (and `put` as one of them), for at most 4 packs (`Reached::batch`, T2):
  1. For each pack, `lsjson --stat` (with `--hash --hash-type md5` when `hashed`) on its name. There with the pack's length and MD5: `Ok`. There otherwise: `Differs`. With `hashed` false, or an empty hash: read it back (`get`) and compare bytes instead.
  2. The packs not there are written into one `Scratch` folder and sent in one run: `rclone copy <scratch> <at> --ignore-existing --no-traverse --transfers 4`.
  3. Each of those is looked at again as in step 1. Same: `Ok`. Not there: `Failed("<name>.pack was uploaded, but the Store holds no file of its name")`. Another length or hash: `delete` it, then `Failed("… the Store holds another length or hash for it; removed to put again")`.
- One writer: a Store is reached by one Device and one Agent, so "look, then send" replaces nothing, as `LocalDisk::put` reasons.
- Errors: exit 3 or 4 on the marker or the folder is `Unusable::NotThere` ("the Store <at> is not there; was its folder or bucket moved or removed?"); a new `Error::NoAccess(String)` when what rclone said holds one of `NO_ACCESS` (a constant list, starting with `AccessDenied`, `InvalidAccessKeyId`, `SignatureDoesNotMatch`, `invalid_grant`, `couldn't fetch token`, `401`); anything else `Failed`. `Error::SignedOut` stays Proton's.
- The fake: a bash script that answers `version`, `cat`, `lsjson` (plain and `--stat`), `copy`, `copyto`, `deletefile`, `config create`, `config update` over a folder of its own. Files there steer it, named as the Proton fake names its own: `offline`, `denied` (prints `AccessDenied`), `hang`, `hold`, `short` (an upload leaves a byte less and reports success), `lost` (leaves nothing, reports success), `wrong-hash`, `no-hash`, `full`, `old-version`. It adds every command line to `calls` and the names, never the values, of the `RCLONE_CONFIG_*` variables it was given to `env`.

**Edge cases.** A pack of 0 bytes cannot exist (the Vault never makes one). A put stopped between steps 2 and 3 leaves a whole or no object; the next put finds it by step 1. A listing while another run uploads never happens (one worker per Store).

**Tests** (through `Store`, `create`, `id_in`, `put_catalog`, `catalog_copies`; never a cloud service).

- The tests `store.rs` runs over `LocalDisk` and `Fake` also run over `RcloneStore` on the fake.
- With the real rclone, when `rclone` is on the `PATH` (CI installs a pinned release; the test is skipped with a printed line otherwise): the same tests over `RcloneStore` at a `:local:` path in a temporary folder. This settles C1; what it shows is written into the ADR and the fake is made to answer the same.
- Fake `short`, `lost`, `wrong-hash`: the put fails, no Copy could be recorded, and after `short` or `wrong-hash` the object is gone.
- Fake `no-hash`: the put reads the pack back and succeeds; with a byte changed in the object it fails.
- `denied`: `Error::NoAccess`. `offline`: `Failed`. `stop` set during `hold`: `Error::Stopped` and no rclone left running.
- A secret in `env` and in `scrub` appears in no error text and in no line of `calls`.

**ADR to write.** "Stores reached through rclone": D1's layout, D2, D3, one run per call and why not `rclone rcd`, what C1 showed, `RCLONE_MIN`. Next free number.

**Glossary.** None.

**Out of scope.** Any Agent wiring; any Store kind in the Catalog.

**Acceptance.**

- [ ] `RcloneStore` passes the shared Store tests on the fake and on the real rclone's `local` backend in CI
- [ ] A put counts only after the Store's own length and MD5, or a read back, matched the pack
- [ ] A different object under a pack's name is never replaced
- [ ] No secret given in `env` reaches a command line, an error or a log
- [ ] The ADR says what C1 showed

---

## T2: `fri store add --s3`: Copies in a bucket, keys in the keychain

**Problem.** The only offsite Store is Proton Drive. A bucket at a provider, or on the user's NAS, cannot hold Copies.

**Where.** Catalog: `StoreKind` and `media_by_kind`, `offsite` (`crates/catalog/src/lib.rs`), the op's bytes (`log.rs`, `StoreAdded`, kind byte 3), the `stores` table and `Stores` query. Agent: `reached.rs` (`Reached`, `batch`, `usable`), `main.rs` (`add_proton_store` is the model; `store_added`, `stores_now`, the `Next` steps near `Need::Offsite`), `mover.rs` (every `matches!(…, Reached::Proton(_))`, `PROTON_CHECK`, the mend's `ProtonDrive` parameters), `health.rs`, new `secrets.rs`. Protocol: `method`, `AddS3Store`, `StoreEntry`, `Reason`. `fri`: `main.rs` (usage, `add_proton_store`, `render_store`, `adding`). Tests: `crates/agent/tests/stores.rs`, `proton.rs` as model, `crates/fri/tests/stores.rs`, `crates/catalog/tests/store_media.rs`, `crates/planner/tests/plan.rs`.

**Decided behaviour.**

- `StoreKind::S3 { device, endpoint: String, region: String, bucket: String, prefix: String, media: Media, offsite: bool }`. `endpoint` is a URL with scheme `https` or `http`, no path, lower case host; `region` may be empty; `prefix` has no leading or trailing `/` and may be empty. `media` is `Cloud` or `ExternalDisk` only. `media_by_kind` and `offsite` read the fields. A second S3 Store of the same Device with the same endpoint, bucket and prefix is the same place.
- The rclone remote, by environment, name `fri`: `TYPE=s3`, `PROVIDER=Other`, `ENDPOINT`, `REGION` (when not empty), `ACCESS_KEY_ID`, `SECRET_ACCESS_KEY`, `NO_CHECK_BUCKET=true`. `at` is `fri:<bucket>/<prefix>`. `hashed` true.
- `add_s3_store { endpoint, region?, bucket, prefix?, access_key_id, secret_access_key, at: "provider" | "nas", offsite? }`, an operation with the steps `ReachingStore` and `CreatingStore`, cancelled as `add_proton_store` is. It follows `add_proton_store` line for line: the marker of a Store never recorded is taken up; a place that is a current Device's Store is refused (ADR 0022 P3, `already_a_store`); a retired Store's marker is refused (ADR 0024); a Store whose Device was removed is refused in this ticket, with `Reason::TakeoverLater` and the words "this bucket holds a Store of a Device no longer in the Library; this FriDrive cannot take it over yet"; ticket T3 replaces the refusal with the takeover. The keys go into the keeper only once the marker is written or found; on any failure before, nothing is kept.
- `set_store_keys { store, access_key_id, secret_access_key }`: reaches the Store with the new keys; only then replaces the keeper's entry and tries the Store again at once.
- Refusals, each with a `Reason`: `bad_endpoint`, `bad_bucket` (not 3 to 63 of lower case letters, digits, `.`, `-`), `offsite_without_nas`, `rclone_missing`, `rclone_too_old`, `store_no_access` (keys refused; `Next::GiveStoreKeys { store }` once the Store exists), and the existing ones.
- In the Mover, `Reached::Rclone(RcloneStore)` is handled wherever `Reached::Proton` is: batch of 4, never asked `usable` or `writable`, checked every `PROTON_CHECK` (rename the constant and its file's wording to say cloud; keep `FRIDRIVE_PROTON_CHECK_MS`), asked off the planning side for the mend. Where the Mover takes a `ProtonDrive` by type (`Asks`, `Get`, the mend), it takes a small enum of the two cloud Stores instead; no trait is added. `Error::NoAccess` is a failing Store, shown with its own `FailingKind` and no retry time shorter than an hour. An S3 Store is never a mailbox and is never read by another Device.
- A Store with `Error::NoAccess` is unseen for ADR 0024, as a signed-out Proton Store is.
- `status`: `StoreEntry::S3 { endpoint, bucket, prefix }`; `media` and `offsite` as recorded. An older client shows it as `Other`, as today.

**`fri` wording.**

Usage:

```
  store add --s3 <endpoint> <bucket>[/<prefix>] (--provider | --nas [--offsite])
            [--region <region>] [--key-id <id>]
                 keep encrypted Copies in an S3-compatible bucket, which must
                 exist, through rclone. --provider: the bucket is at a storage
                 provider; it counts as cloud and offsite. --nas: it is on your
                 own NAS; it counts as an external disk, and as offsite only
                 with --offsite, for a NAS in another building. The access key
                 id and the secret access key are asked for (or read from
                 FRIDRIVE_S3_KEY_ID and FRIDRIVE_S3_SECRET), and kept in the
                 system keychain; FriDrive writes them to no file or log
  store keys <store>
                 give new S3 keys for a Store whose keys are no longer accepted
```

- The secret is asked with no echo, as the Recovery phrase is. With standard input not a terminal and no `FRIDRIVE_S3_SECRET`: `the secret access key is needed: set FRIDRIVE_S3_SECRET, or run this in a terminal`.
- Added: `FriDrive now keeps Copies in <bucket>/<prefix> at <endpoint> (S3, <media><, offsite>).` then the Rule lines `added` prints today.
- Keys kept in a file: `This system has no keychain running, so the keys are kept in <path>, which only you can read.`
- `http` endpoint: `<endpoint> is not encrypted in transit. The Copies are encrypted before they leave this Device; the keys are not sent, only a signature.`
- `fri status`: `<bucket>/<prefix> at <host> (S3, cloud, offsite): last Copy …`.
- Keys refused, in `fri status`: `cannot be used: its keys are no longer accepted; give new ones with \`fri store keys <id>\``.
- `adding`, and the text after `fri init`: where `fri store add --proton` is offered as an offsite Store, list `fri store add --s3 … --provider` beside it. `Next::AddProtonStore` keeps its name and meaning ("add an offsite Store"); only clients' words change.

**Edge cases.** AWS endpoints need `--region`; without it rclone signs for `us-east-1` and AWS refuses: the refusal is passed on with `; for AWS, give --region`. A bucket with object lock or versioning works; deletes leave old versions, which FriDrive does not see. A prefix shared with other files: only `fridrive-store` and `*.pack` are FriDrive's; nothing else is listed or touched. The Agent stopped during an upload: as ADR 0005's section on Proton, with `<home>/rclone-transfers/` cleared at start under the home's lock.

**Tests.**

- Catalog: an `S3` Store round-trips through the log and the tables; `media` and `offsite` are as stated for each line of D5's table; a `StoreMedia` for it is refused; a Catalog from before reads as before.
- Planner: a Rule `--copies 3 --media 2 --offsite 2` is met by a Vault, a Proton Store and an S3 `--provider` Store; an S3 `--nas` Store adds the external-disk kind and no offsite Copy; `--nas --offsite` adds both.
- Agent (fake rclone, fake Proton untouched): adding, adding again, a second Device adding the same place refused, a cancel before the marker leaving nothing in the bucket or the keeper, Copies put and counted once the Catalog Copy is there (#197), the daily check finding a pack removed and putting it again, `denied` showing `store_no_access` and `set_store_keys` clearing it, an Agent stopped mid-upload leaving no rclone and taking the Job up again.
- The secret is in no reply, no event, no line of the Agent's log and no line of the fake's `calls`; a test searches each for it.
- `fri`: the wording above, the secret read from the variable and from a terminal, and refused without either.

**ADR to write.** Amend ADR 0022 (P2's table: the three S3 lines of D5, and that changing them later is retire and add). New ADR "Credentials of Stores": D4 whole, why the keeper, why the file form exists and what it says.

**Glossary.** In **Kind of media**, after "the user states when adding it": no change needed; check the sentence still holds and leave it.

**Out of scope.** Recovery and takeover (T3). The app (T7). Any other rclone backend.

**Acceptance.**

- [ ] `fri store add --s3 … --provider` puts Copies in the fake bucket, and `fri status` shows them counting as cloud and offsite
- [ ] `--nas` and `--nas --offsite` count as D5 says, on every Device
- [ ] The keys are in the keeper, in no file under `<home>` but the keeper's own fallback, and in no log, error, event or command line
- [ ] Keys that stop working show an Alert-ready failing Store with the step to give new ones, and `fri store keys` clears it
- [ ] A missing or too old rclone is said in D7's words
- [ ] Every existing test of local-disk and Proton Stores passes unchanged

---

## T3: Recover from an S3 Store, read from it, take it over

**Problem.** An offsite Store protects against losing every Device only if the Recovery phrase and that Store rebuild the Library, and the new Device can go on using it.

**Where.** `crates/agent/src/recover.rs` (`Place`), `main.rs` (`recover`, near 1889), `takeover.rs`, `get.rs` (the Proton branch near 673 to 700), `mailbox.rs` (only to keep it Proton only), Catalog `Fact` and `log.rs` (a new op), protocol `Recover`, `Takeover`, `fri recover`. ADR 0023 is the model throughout.

**Decided behaviour.**

- `Recover` gains `s3: Vec<S3Place>` with the fields of `add_s3_store` less `at` and `offsite` (the record holds them). `fri recover --s3 <endpoint> <bucket>[/<prefix>] [--region r] [--key-id id]`, the secret asked as in T2; it may be given several times and beside folders and `--proton`.
- `Place::S3`, read as `Place::Proton` is: the marker names the Store, its Catalog Copies are taken in. The keys go into the keeper as `s3-<store id>` once the marker was read.
- A new op, `StoreTaken { store, device }`, next free op kind (26 at 91439d8): a Store that is neither a Vault, a local disk nor a Proton Store is now reached by `device`; it keeps its place and its Copies. Only `device` itself records it; signed by another it changes nothing. An unknown or retired Store, or one of the three kinds named, is an error. A FriDrive from before it holds it back.
- The takeover waits for the code exactly as ADR 0023 decides for Proton Stores (decisions 2 to 5): until then the recovered Device reads the Store (`fri get`, recovery) and writes nothing to it. `<home>/takeover` and `Takeover` name each waiting Store by its `StoreEntry` instead of a Proton folder; a Proton entry reads and writes as before.
- `get` reads a Version from an S3 Store this Device reaches or waits to take over, after Devices and local disks, in the place Proton has today.
- A Store whose Device was removed is taken over by `add_s3_store` with `StoreTaken` (the branch T2 refused). From then on its Copies count again, as ticket 03 of the closed-beta plan has it for the other Stores, and the lines that ticket shows in `fri status` name the command of the Store's own kind (`--s3`, `--google`, `--icloud`).

**`fri` wording.** In `recover`'s usage, after the Proton sentence: `with --s3 a bucket, as \`store add --s3\` names it`. The lines about the code say "Store" where they say "Proton folder" only if the Store waiting is not a Proton one.

**Edge cases.** Wrong keys: `store_no_access`, nothing changed. The bucket holds another Library's Store: refused as a wrong place is today. Recovering from a disk and a bucket together: the union of their changes, as today.

**Tests.** Agent (`recover.rs`, `retire.rs` as models): recover from the fake bucket alone gives every File and Version; `fri get` reads a File from it with no Device reachable; before the code nothing is written to the bucket (the fake's `calls` hold no `copy`); after `fri approve`, and after the code typed back with no Device left, `StoreTaken` is recorded and Copies are put; an older Agent's Catalog holds the op back (the Catalog test other new ops have). Catalog: `StoreTaken` by another Device changes nothing; it converges in any order with `StoreRetired`.

**ADR to write.** Amend ADR 0023: the takeover covers every Store reached through an account or keys, by `StoreTaken`; `ProtonReached` stays for Proton.

**Glossary.** None.

**Out of scope.** Mailbox letters in S3.

**Acceptance.**

- [ ] `fri recover --s3 …` with the phrase and the fake bucket alone rebuilds the Library
- [ ] The recovered Device writes nothing to the bucket until the code is confirmed, and reaches it after
- [ ] A Device still running gives the Store up when it approves, as for Proton
- [ ] Devices running an older FriDrive hold `StoreTaken` back and lose nothing

---

## T4: `fri store add --google`: sign-in through the Agent, Copies in Google Drive, recovery

**Problem.** Google Drive cannot hold Copies.

**Where.** As T2 and S3, plus `crates/agent/src/sign_in.rs` (`sign_in`, `Pages`) and the protocol's `PROTON_SIGN_IN`, `Step::SigningIn`. The fake rclone's `config create`.

**Decided behaviour.**

- The OAuth client. `drive.file` is the only scope asked. The client id and secret come from, in this order: the parameters of `google_sign_in` (`client_id`, `client_secret`), else the values built in (`option_env!("FRIDRIVE_GOOGLE_CLIENT_ID")`, `…_SECRET`, set by the release build, decision A2). With neither: `Reason::NoGoogleClient`, "this build of FriDrive has no Google client id; give your own with --client-id and --client-secret (see docs/google-client.md)". The ticket writes `docs/google-client.md`: the steps to make a Desktop client with `drive.file`, taken from rclone's "Making your own client_id", shortened.
- `google_sign_in { client_id?, client_secret? }`, start-only as `proton_sign_in`. The Agent makes the config password if the keeper has none, then runs `rclone config create google drive scope=drive.file client_id=… client_secret=… config_is_local=true` with no terminal. rclone opens the browser and prints the page (`http://127.0.0.1:53682/auth?…`); the Agent tells it to the client through `tell_url`, only when its host is `127.0.0.1` or `localhost`. It ends when rclone ends; 15 minutes at most; a cancel ends rclone and removes the half-made remote (`rclone config delete google`). Signing in again replaces the token. A desktop client's secret is not confidential and may be on rclone's command line; the token never is.
- `StoreKind::GoogleDrive { device, folder: String }`, kind byte 4; `folder` is one name at the top of My Drive, 1 to 100 characters, no `/`; default `FriDrive`. Cloud, offsite, fixed. `at` is `google:<folder>`, `hashed` true, every run with `RCLONE_CONFIG` and `RCLONE_CONFIG_PASS`, and `--drive-use-trash=true` on `deletefile`.
- `add_google_store { folder }`: as `add_s3_store`. With no `google` remote in the config: `RpcError::SIGNED_OUT` with `Reason::GoogleSignedOut`, and `fri` signs in and tries again, as it does for Proton.
- A token Google no longer accepts: `Error::NoAccess`, shown as `store_no_access` with `Next::GoogleSignIn`; after `google_sign_in` every Google Store is tried again at once.
- Recovery: `Recover.google: Vec<String>`, `fri recover --google [<folder>]`, signing in first when needed; `Place::Google`; takeover by `StoreTaken` (T3). `get` reads from it as from S3.
- With `drive.file`, a folder the user made by hand is not seen: FriDrive makes its own, and two folders of one name may then exist. The marker tells them apart; `add` says nothing of the other.

**`fri` wording.**

```
  store add --google [<folder>] [--client-id <id> --client-secret <secret>]
                 keep encrypted Copies, offsite, in a folder of your Google
                 Drive (by default FriDrive), through rclone. Its sign-in opens
                 in your browser, on this computer; FriDrive asks Google only
                 for the files it makes itself, and never sees your password
```

- Signing in: `Google Drive is signed out; signing in, in your browser`, then `If no browser opened, open this page on this computer:\n  <page>`.
- Added: `FriDrive now keeps Copies in <folder> in Google Drive (cloud, offsite).`
- `fri status`: `<folder> (Google Drive, cloud, offsite): …`; signed out: `cannot be used: Google Drive is signed out; sign in with \`fri store add --google <folder>\``.

**Edge cases.** No browser on this computer (a server): the page cannot be opened elsewhere, as it is on `127.0.0.1`; the sign-in ends after 15 minutes with "sign in on a computer with a browser; a server cannot sign in to Google Drive yet". Google's rate limits: one run at a time per Store, 4 packs a run; a `403 … rate` answer is a plain failure and backs off as any. A trashed pack counts against the quota for 30 days (ADR 0013 accepts that). The user empties Google's trash: nothing of FriDrive's is lost. Another client id later: the packs are no longer seen (C3's fact); `docs/google-client.md` says to keep one client id for a Library's life.

**Tests.** Agent with the fake: sign-in tells the page and ends signed in; a page on another host is not told; a cancel leaves no remote; add, add again, Copies counted; a delete lands in the fake's trash; `denied` then sign-in then working again; recovery from the fake folder alone and takeover by code. The token and the config password are in no log, reply or `calls` line. `fri`: wording, and the sign-in started on `SIGNED_OUT`.

**ADR to write.** Amend the credentials ADR of T2 (the encrypted rclone config, the client id, `drive.file` and what it ties the packs to). Amend ADR 0013: it holds for Google Drive as written.

**Glossary.** None.

**Out of scope.** Google as a Source. Shared drives. Signing in from a server.

**Acceptance.**

- [ ] `fri store add --google` signs in through the Agent, with no terminal needed by the Agent, and puts Copies in the fake folder
- [ ] Only `drive.file` is asked for
- [ ] The token is only in the encrypted rclone config; its password only in the keeper
- [ ] A revoked token shows the Store signed out with the step to sign in, and signing in clears it
- [ ] `fri recover --google` with the phrase and the fake folder alone rebuilds the Library

---

## T5: Spike on a Mac: what iCloud says of an upload

**Problem.** T6 may record a Copy as offsite only if iCloud itself says the pack left the Mac. C4 and C6 are not verified, and the implementer has no Mac.

**What the implementer delivers.** A small command-line probe, `crates/store/examples/icloud_probe.rs` (macOS only, `objc2-foundation`; it builds on CI's Mac job), and a page `docs/spikes/icloud-upload.md` with the steps and a table to fill. The probe: writes a 16 MB file of random bytes into `~/Library/Mobile Documents/com~apple~CloudDocs/FriDrive-probe/`, then prints once a second, for the file's URL, `NSURLUbiquitousItemIsUploadedKey`, `IsUploadingKey`, `UploadingErrorKey`, `NSURLUbiquitousItemDownloadingStatusKey`, the file's `st_size` and `st_blocks`, and whether a `.icloud` stub exists beside it; with `--read` it reads the file and says how long that took; with `--remove` it unlinks it.

**What Arjun runs** (the page lists them): online; offline (must stay not uploaded); iCloud storage full if that can be arranged; after `brctl evict` or "Remove Download" in Finder (name kept? size kept? `--read` brings it back?); from a launchd job, to see whether macOS asks for consent or refuses; `--remove`, then a look at Recently Deleted on icloud.com; on a second Mac of the same Apple ID, whether the file appears. The macOS version is written down.

**Outcome.** The filled table is committed, and an ADR "A Copy in the iCloud folder counts once iCloud says it is uploaded" is written from it, or, if no key tells the truth, an ADR that says the iCloud Store is not built and why. T6 starts only after that.

**Acceptance.**

- [ ] The probe builds on the Mac CI job
- [ ] Arjun's results are in `docs/spikes/icloud-upload.md`
- [ ] The ADR states the signal T6 uses, the oldest macOS it holds on, and what happens to an evicted pack

---

## T6: `fri store add --icloud` on a Mac: a Copy counts once iCloud has it

**Problem.** The iCloud Drive folder is on the Mac's own disk. A pack written there is only a file on that disk until iCloud uploads it; counted at once, it would be an offsite Copy that is not offsite.

**Where.** New `crates/store/src/icloud.rs` (`#[cfg(target_os = "macos")]` for the part that asks iCloud; the rest builds everywhere so its tests run on Linux), wrapping `LocalDisk`. Catalog, Agent, protocol and `fri` as T2. `reached.rs`: `Reached::ICloud`.

**Decided behaviour** (the signal and the oldest macOS are T5's ADR; where this text and that ADR differ, the ADR holds).

- `StoreKind::ICloud { device, folder: String }`, kind byte 5; `folder` is one name at the top of iCloud Drive, default `FriDrive`. Cloud, offsite, fixed (ADR 0022). The path on a Mac is `~/Library/Mobile Documents/com~apple~CloudDocs/<folder>`, worked out on each Device, never recorded.
- `ICloudFolder { disk: LocalDisk, uploaded: Box<dyn Fn(&Path) -> Result<Uploaded>> }` where `Uploaded` is `Yes`, `NotYet` or `Failed(why)`. On a Mac the function reads the key T5 chose; tests pass their own. This is a test seam inside one type, not a swap point.
- `put_all(packs)` (batch of 4): each pack is put as `LocalDisk::put` does; then all are waited for, asked every 2 seconds, up to 10 minutes: all `Yes` gives `Ok`; one `Failed(why)` gives `Failed("iCloud could not upload <name>.pack: <why>")`; time over gives `Failed("iCloud has not uploaded <name>.pack yet; is iCloud Drive paused, offline or full?")`. The file stays; the next put finds the same bytes there and only asks again. So a Job stays open, and the Store shows failing, for as long as iCloud holds the pack back, and no Copy is recorded.
- `list`, `get`, `delete`, the marker, `usable` and `writable` are `LocalDisk`'s. The Mover treats it as a disk (asked every `REACH`, checked every `CHECK`), with a batch of 4. Reading an evicted pack makes macOS download it; a read that fails offline is a plain failure.
- `add_icloud_store { folder }`. Refused: not a Mac (`Reason::NotOnThisSystem`: "the iCloud folder is on a Mac; on this Device, Copies reach iCloud through a Mac of the Library that added it"), a macOS older than T5's ADR allows, iCloud Drive off (the `com~apple~CloudDocs` folder missing: "iCloud Drive is off on this Mac; turn it on in System Settings > Apple Account > iCloud"), consent refused by macOS (the words T5 found), and the existing ones. The folder is made if missing. No `--same-disk` question: it is its own kind.
- A second Mac of the same Apple ID sees the same folder and marker: adding it there is refused as a current Device's Store (ADR 0022 P3); after that Device is removed or lost it is taken over (`StoreTaken`).
- Recovery: `Recover.icloud: Vec<String>`, `fri recover --icloud [<folder>]`, on a Mac signed in to the same iCloud; `Place::ICloud`; takeover by `StoreTaken` with the code, as the old Mac may still run.
- iCloud's own conflict copies (`<name> 2.pack`) are not pack names and are left alone.

**`fri` wording.**

```
  store add --icloud [<folder>]
                 on a Mac: keep encrypted Copies, offsite, in a folder of your
                 iCloud Drive (by default FriDrive). A Copy counts once iCloud
                 has uploaded it. The folder shows on your other Apple devices;
                 leave what is in it alone
```

Added: `FriDrive now keeps Copies in <folder> in iCloud Drive (cloud, offsite). A Copy counts once iCloud has uploaded it.` Status: `<folder> (iCloud Drive, cloud, offsite): …`.

**Edge cases.** "Optimise Mac Storage" evicts packs: wanted, it frees the disk. iCloud full: puts fail in the words above and the Store is failing, then an Alert after a day, as any. The user deletes the folder on an iPhone: the marker goes, the Store is `NotThere`, then ADR 0024. A Mac restored from a backup with an old folder: the listing is what iCloud brings back; the check records what is missing.

**Tests** (Linux and Mac, the `uploaded` function given by the test): the shared Store tests; a pack `NotYet` records no Copy and leaves the Job open; turning to `Yes` records it without writing the pack again; `Failed` says why; Agent: add, refused off a Mac (the test sets the system through a parameter, not `cfg`), second Device refused, recovery and takeover. On the Mac CI job only: the real function compiles and answers for a file outside iCloud without crashing.

**ADR to write.** T5's, amended with what was built. Amend ADR 0022's table: `ICloud` is one kind for the place.

**Glossary.** **Store**: "the iCloud folder" stays. No change.

**Out of scope.** iCloud as a Source. iCloud from Linux (T8). Photos.

**Acceptance.**

- [ ] On a Mac `fri store add --icloud` writes packs into the iCloud folder, and a Copy is recorded only after iCloud says it is uploaded
- [ ] While iCloud holds a pack back, `fri status` shows the Store failing with the reason, and the File short of its offsite Copy
- [ ] On Linux the command is refused in the words above
- [ ] `fri recover --icloud` on a Mac rebuilds the Library from the folder alone

---

## T7: The app adds S3, Google Drive and iCloud places

**Problem.** The app adds a disk or Proton Drive (`app/lib/window/add_place.dart`); the new Stores can be added only from `fri`.

**Where.** `app/lib/window/add_place.dart` (`DiskPanel`, the Proton panel and its sign-in are the models), `places.dart`, `places_page.dart`, `app/lib/agent/wire.dart` and `link.dart`, `app/lib/desktop/desktop.dart` (`protonPage`), the test that compares names with the Rust source. The app's words say "copies" and "places", as it does today.

**Decided behaviour.**

- "Add a place" offers, beside the two there: "A bucket (S3)", "Google Drive", and on a Mac "iCloud Drive".
- S3 panel: fields "Address" (endpoint), "Bucket", "Folder in the bucket (optional)", "Region (optional)", "Access key ID", "Secret access key" (hidden as typed, never kept in the app's state after the call ends, never announced to a screen reader). One question with three answers, none chosen at first, and "Add" disabled until one is: "Where is this bucket?" "At a storage provider" / "On my own NAS, at home" / "On my own NAS, in another building". Under it, one line for the answer chosen: "Counts as cloud, away from home." / "Counts as an external disk, at home." / "Counts as an external disk, away from home."
- Google panel: as the Proton panel: "FriDrive keeps encrypted copies in a folder of your Google Drive. It can see only the files it makes itself." Field "The folder in Google Drive" (`FriDrive`). Sign-in opens the page the Agent tells, only if its host is `127.0.0.1` or `localhost` (the rule `protonPage` has for Proton's site). With `no_google_client`: "This build of FriDrive cannot sign in to Google Drive yet."
- iCloud panel: "FriDrive keeps encrypted copies in a folder of your iCloud Drive. A copy counts once iCloud has uploaded it." Field "The folder in iCloud Drive" (`FriDrive`).
- A place's slab and field show each new kind with its place, and a Store with `store_no_access` offers "Give new keys" (S3) or "Sign in again" (Google).
- Every panel has the busy, failed and cancelled states the Proton panel has, and its keyboard use.

**Tests** (`app/test/window`, against the fake Agent the app's tests use): each panel adds; the S3 panel cannot add with no answer to its question; the secret is not in the widget tree after success or failure; a page on another host is not opened; the names test passes.

**ADR.** None. **Glossary.** None.

**Out of scope.** Recovery in the app (it has none yet; first run is #259 slice 7).

**Acceptance.**

- [ ] Each of the three places can be added from the app with no terminal
- [ ] The S3 question must be answered, and the row shows what was stated
- [ ] A Store whose keys or sign-in lapsed can be mended from its row

---

## T8: iCloud straight from Linux: checked and written down, not built

**Problem.** Spec decision 17 says Linux reaches iCloud directly when possible, else through the Mac. rclone's `iclouddrive` backend exists, but: it needs the Apple ID password, which rclone then holds obscured; its trust token lasts 30 days, so an unattended Store signs out every month and needs a 2FA code; it gives no hash, so every pack is read back; and Apple may change the web interface it rides on.

**What the implementer delivers.** An ADR "Linux reaches iCloud through a Mac", recording those facts with their sources and the decision A4 Arjun takes. If Arjun decides to build it, this ticket is replaced by one that adds a two-step sign-in (`icloud_sign_in_begin { apple_id, password }` returning rclone's question, `icloud_sign_in_finish { state, code }`), the same `ICloud` kind reached at `icloud:<folder>` with `hashed` false, and an Alert five days before the token lapses; that ticket is not written here.

**Acceptance.**

- [ ] The ADR is merged with Arjun's decision in it
- [ ] `fri store add --icloud` on Linux says how Copies reach iCloud through a Mac

---

## Decisions only Arjun can take

Each has a default; work goes on with the default until he says otherwise.

| # | Decision | Default |
|---|---|---|
| A1 | Bundle rclone in the package, or require it | Require it, as the Proton Drive CLI is required; the getting-started guide says how to install it. Bundling adds about 60 MB a platform and makes FriDrive answer for rclone's updates. |
| A2 | Google OAuth client: FriDrive's own, or each user's | Arjun makes a Google Cloud project "FriDrive" with a Desktop client and only `drive.file`, publishes it (Google asks for a home page and a privacy page), and gives the id and secret to the release build. Until then T4 works with `--client-id`. Until Google verifies the app, sign-in shows a warning and is capped (about 100 users: C3). |
| A3 | Where keys are kept | The system keychain; a file only the user can read where there is none, said plainly. |
| A4 | iCloud straight from Linux | Not built. Through a Mac only. |
| A5 | The S3 question | Two flags, three answers, as D5. |
| A6 | Mailbox letters in S3 or Google, and reading another Device's bucket | Not in the beta. |
| A7 | Takeover after recovery for the new Stores (T3's second half) | Build it. Without it a recovered Device must add a new Store and upload everything again. |
| A8 | `http` endpoints for a NAS on the home network | Allowed, with the one line of T2. |

## Manual checks for Arjun (real accounts; none is run by a test)

- M1. On the Mac and on Linux with a desktop: add an S3 Store, restart the Agent (launchd, systemd), and see Copies still go with no prompt. On a server with no desktop: the file form is said and works. (C5)
- M2. S3 at three places: AWS (with `--region`), Backblaze B2 or another provider, and MinIO or Garage on a NAS over `http`. For each: add, 1 GB of Files, `fri status` met, delete a pack by hand and see it put again within a day (or with `FRIDRIVE_PROTON_CHECK_MS` lowered), revoke the key and see the words of T2, give a new key. Write down what rclone printed on the refusal. (C2)
- M3. `fri recover --s3` on a wiped Device from the bucket alone; type the code back; see Copies go again.
- M4. Google: sign in on Mac and Linux, add, 1 GB, see the folder in the web interface, delete a pack there and see it put again, remove FriDrive's access in the Google account and see "signed out" and the sign-in mend it; note the warning screen's words. (C2, C3)
- M5. `fri recover --google` on another machine with the same client id.
- M6. T5's probe, then T6 on the Mac: add, 1 GB, turn Wi-Fi off mid-upload (no Copy counted), fill iCloud (the words), evict a pack and `fri get` a File from the Store, and look at the folder on an iPhone.
- M7. A Linux Device and the Mac in one Library, Rule with 1 offsite, only the iCloud Store offsite: the Linux Device's Files get their offsite Copy through the Mac.
