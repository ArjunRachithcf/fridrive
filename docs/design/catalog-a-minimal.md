# Catalog, design A: minimal interface

Three entry points: `open`, `write`, `read`. Every change enters through `write`; every question, including "what changed?", leaves through `read`.

## 1. Interface

```rust
pub struct Catalog { /* Arc inside; Clone + Send + Sync */ }

impl Catalog {
    pub fn open(cfg: Config) -> Result<Catalog, Error>;
    pub async fn write(&self, w: Write) -> Result<Receipt, Error>;
    pub async fn read<Q: Query>(&self, q: Q) -> Result<Q::Output, Error>;
}

pub struct Config { pub db: Db /* Path(PathBuf) | Memory */, pub device: DeviceId,
                    pub key: SigningKey, pub clock: Arc<dyn Clock> }
pub trait Clock: Send + Sync { fn now(&self) -> SystemTime; }

pub enum Write {
    Local { origin: Origin /* User | Automatic */, intents: Vec<Intent> },
    Remote(OpBatch),                      // signed ops received over a Link
}
pub enum Intent {
    FileSeen { source: SourceId, locator: String, meta: Observed },  // Sources
    VersionWritten { file: FileId, version: NewVersion },            // Vault
    CopyHeld { version: VersionId, store: StoreId, pack: PackId },   // Mover
    CopyGone { version: VersionId, store: StoreId },                 // Mover
    Filed { file: FileId, filing: Filing },                          // Filer
    Proved { a: FileId, b: FileId, outcome: Outcome },               // Prover
    Edit(UserEdit),          // rename, tag/untag, Rule, Category, Pin, Space, Member, answer
    Trash(FileId), Restore(FileId),
    ClaimJob { kinds: Vec<JobKind> }, RenewJob(Lease), FinishJob(Lease, JobResult),
    Undo(ActionId),
}
pub struct Receipt { pub action: ActionId, pub cursor: Cursor, pub results: Vec<IntentResult> }
//   IntentResult: Done | Created(RecordId) | Claimed(Option<Lease>)

pub trait Query: sealed::Sealed { type Output; }   // closed set:
pub struct Get(pub FileId);                         // -> FileView (Versions, Copies, Filing, tags, Trash)
pub struct Search { pub text: String, pub near: Option<Embedding>, pub filter: Filter, pub limit: u16 } // -> Vec<Hit>
pub struct Candidates(pub VersionId);               // -> Vec<Candidate> (same content / text / perceptual)
pub struct PlanInput { pub after: Cursor }          // -> PlanSlice: changed Files + Versions, Copies, Rules
pub struct Changes { pub after: Cursor, pub wait: bool } // -> ChangeSet { cursor, touched: Vec<RecordRef> }
pub struct OpsSince(pub Frontier);                  // -> OpBatch to send over a Link
pub struct List(pub Listing);                       // Review queue, Trash, Undo window, Jobs, Devices, Rules

pub enum Error { Invalid(Invalid), Untrusted(DeviceId), Locked, Storage(io::Error), Corrupt }
```

**Invariants.** One `write` is one transaction and one undoable action: all intents apply or none do. Convergence: any set of `Remote` batches, in any order, any number of times, gives the same state on every Device (newest HLC wins per field; tags and Space membership are add-wins). `Remote` is idempotent. Read-your-writes: a `read` after a `write` returns sees at least `Receipt.cursor`. Each `read` sees one consistent snapshot. Only Copies count toward a Rule's minimum (ADR 0001), so `PlanSlice` never counts originals in a Source.

**Ordering.** Call `open` first. One `Catalog` per database: a second `open` returns `Locked`. A `Lease` must be claimed before `RenewJob`/`FinishJob`. Cursors only increase, and a cursor is meaningful only on the Device that issued it.

**Errors.** `Invalid` covers an unknown record, a lost or expired lease, `Undo` outside the Undo window or of a `User` action, and an edit to a purged File. `Untrusted` means a batch carries an op from an unapproved Device or a bad signature, and the whole batch is rejected. A lost lease race is not an error: it returns `Claimed(None)`.

**Performance.** Reads run on WAL snapshots off the write path. `Search` and `Get` answer in under 20 ms at millions of Files (FTS5 prefix index; `limit` ≤ 500). Each `write` costs one fsync, so callers should batch (Sources: about 1,000 `FileSeen` per write). `Changes{wait:true}` wakes within milliseconds of a commit. `PlanInput` and `OpsSince` cost is proportional to the change, not to the Library.

## 2. Usage example

```rust
// Sources: a scan batch
cat.write(Write::Local { origin: Origin::Automatic, intents: seen.map(Intent::FileSeen).collect() }).await?;

// Planner: incremental, notification-driven
let mut cur = Cursor::ZERO;
loop {
    let slice = cat.read(PlanInput { after: cur }).await?;
    planner.replan(&slice);  cur = slice.cursor;
    cat.read(Changes { after: cur, wait: true }).await?;
}

// Link: exchange ops with a peer
let out = cat.read(OpsSince(peer_frontier)).await?;   link.send(out).await?;
cat.write(Write::Remote(link.recv().await?)).await?;  // any order, duplicates fine

// Job runner
let r = cat.write(local(Automatic, [Intent::ClaimJob { kinds: vec![JobKind::Ocr] }])).await?;
if let IntentResult::Claimed(Some(lease)) = r.results[0] {
    let out = ocr(lease.job).await;   // periodic RenewJob(lease) meanwhile
    cat.write(local(Automatic, [Intent::FinishJob(lease, out)])).await?;
}

// JSON-RPC server: type-ahead, then push changes to the app
let hits = cat.read(Search { text: q, near: None, filter: Filter::All, limit: 50 }).await?;
let cs = cat.read(Changes { after: last, wait: true }).await?;  rpc.push(cs.touched);

// Undo (from the app's Undo window list)
cat.write(local(User, [Intent::Undo(action_id)])).await?;
```

## 3. What the implementation hides

- The SQLite schema, migrations, FTS5 tables, the embedding index and the perceptual-hash buckets.
- The op log: turning intents into field-level ops, HLC stamping, signing, verification, last-writer-wins and add-wins merge, frontiers, and compaction.
- Undo history: before-images per `ActionId`, inverse ops written as new ops so that an Undo syncs too, and the 30-day expiry.
- Trash and lease expiry, computed lazily from the `Clock`.
- Job claiming as a lease record that syncs (ADR 0006).
- Derived state: Copy counts per Rule, Review questions raised by `Outcome::Unprovable` or low-confidence Filings, and duplicate candidates kept current on `VersionWritten`.
- The change feed: the commit cursor, a notifier, and coalescing of `touched` records.

## 4. Dependency strategy and adapters

- **SQLite: local-substitutable.** `Db::Memory` in tests. The seam is internal and no port appears in the interface.
- **Clock: in-process, but injected.** It has two adapters: `SystemClock` and `ManualClock`, which tests advance to cross the Undo window, Trash or lease expiry. Two adapters make this a real seam.
- **Signing key: in-process.** It is a value in `Config`, not a port.
- **Links and Stores: not dependencies.** Ops are plain values in (`Write::Remote`) and out (`OpsSince`), so the Catalog needs no transport port.
- **Notification: no callback port.** Subscribers pull with `Changes { wait: true }`.

**Testing through the interface.** Every test uses `open`/`write`/`read` only. A convergence property test opens N in-memory Catalogs with different keys, applies random intents, then exchanges `OpsSince` batches shuffled and duplicated, and asserts that `read(Get)`/`read(List)` agree everywhere. Undo tests write an automatic action, `Undo` it, and compare `Get` before and after. Lease tests advance `ManualClock`. No test reaches the schema, so the schema can change freely.

## 5. Trade-offs

**High leverage.**
- `Write::Remote` + `OpsSince`: all of sync and convergence sits behind two values.
- `Undo(ActionId)`: one intent undoes every automatic action, because each `write` is already the undo unit.
- `Changes { wait }`: one mechanism serves both the Planner and UI push.
- `PlanInput`: incremental planning without the Planner knowing the schema.

**Thin leverage.**
- The three methods understate the interface. The real surface is the `Intent` and `Query` vocabularies (about 15 intents and 7 queries). `UserEdit` in particular is close to field-by-field and nearly mirrors the records it edits.
- Job leases squeezed into `write` are awkward: callers must dig `Claimed(Option<Lease>)` out of `results` by position.
- Each new app screen tends to push a new `Query` or `Filter` field through the seam.
- `Changes` returns only `touched` refs, so callers re-read. This costs an extra `Get` per push in exchange for one simple feed.
