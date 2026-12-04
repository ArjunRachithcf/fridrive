# Catalog: interface optimised for the most common caller

The calls that happen most often: a **Source** reporting a **File** it saw (every File on every scan, millions), the app searching while the user types (every keystroke), **Link** exchanging ops (continuously). The callers with the most call sites: the JSON-RPC server (~15 calls), **Sources** (folder, Apple Photos, Paperless, mail, iCloud) and **Job** runners (scans, embeddings, proofs, uploads). So: one write verb, one search, one point read, one claim.

## 1. Interface

```rust
pub struct Catalog { /* Arc inside: Clone + Send + Sync */ }

impl Catalog {
    pub fn open(path: &Path, key: DeviceKey, clock: Arc<dyn Clock>) -> Result<Catalog>;
    pub fn open_in_memory(key: DeviceKey, clock: Arc<dyn Clock>) -> Result<Catalog>;

    // Writes: the common path
    pub async fn record(&self, fact: Fact) -> Result<Receipt>;            // automatic action
    pub async fn record_all(&self, facts: Vec<Fact>) -> Result<Vec<Receipt>>; // one transaction
    pub async fn edit(&self, fact: Fact) -> Result<Receipt>;              // user edit

    // Reads
    pub fn file(&self, id: FileId) -> Result<FileView>;
    pub fn search(&self, text: &str) -> Result<Vec<Hit>>;    // names + OCR text, best 50
    pub fn search_with(&self, q: &Query) -> Result<Vec<Hit>>; // filters, similar-to, paging
    pub fn review_queue(&self) -> Result<Vec<ReviewQuestion>>;
    pub fn snapshot(&self) -> Snapshot;
    pub fn subscribe(&self) -> Changes;

    // Jobs, Undo, sync
    pub async fn claim(&self, kinds: &[JobKind]) -> Result<Option<Lease>>;
    pub fn actions(&self, since: Timestamp) -> Result<Vec<ActionSummary>>;
    pub async fn undo(&self, action: ActionId) -> Result<UndoReport>;
    pub fn frontier(&self) -> Frontier;
    pub fn ops_after(&self, theirs: &Frontier, limit: usize) -> Result<Vec<SignedOp>>;
    pub async fn merge(&self, ops: Vec<SignedOp>) -> Result<MergeReport>;
}

#[non_exhaustive]
pub enum Fact {
    Seen { source: SourceId, locator: Locator, name: String, fingerprint: Fingerprint },
    Vanished { source: SourceId, locator: Locator },
    VersionWritten { file: FileId, version: NewVersion },   // chunk hashes + metadata
    CopyStored { version: VersionId, store: StoreId, pack: PackId },
    CopyDeleted { version: VersionId, store: StoreId },
    Filed { file: FileId, filing: Filing },
    Proven { a: FileId, b: FileId, outcome: Outcome },
    TextRead { version: VersionId, text: String },
    Embedded { version: VersionId, vector: Embedding },
    Renamed { file: FileId, name: String },
    Tagged { file: FileId, tag: String, on: bool },
    Trashed { file: FileId }, Restored { file: FileId },
    RuleSet { category: CategoryId, rule: Rule },
    Answered { question: QuestionId, answer: Answer },
    Asked { question: NewQuestion },
    JobWanted { kind: JobKind, subject: FileId },
}

pub struct Receipt { pub file: Option<FileId>, pub action: ActionId, pub changed: bool }

impl Lease {
    pub fn job(&self) -> &Job;
    pub async fn renew(&self) -> Result<()>;
    pub async fn finish(self, results: Vec<Fact>) -> Result<Receipt>;  // records + completes atomically
}   // drop without finish releases the claim

impl Snapshot {
    pub fn placements(&self) -> impl Iterator<Item = Placement> + '_; // live Version, its Rule, its Copies
    pub fn stores(&self) -> &[StoreView];
    pub fn devices(&self) -> &[DeviceView];
}

impl Changes { pub async fn next(&mut self) -> ChangeSet; } // coalesced FileIds + kinds

pub enum CatalogError {
    NotFound(RecordRef), Invalid(&'static str), UnknownDevice(DeviceId),
    BadSignature(DeviceId), LeaseLost(JobId), UndoExpired(ActionId), Storage(String),
}
```

**Invariants.** Callers never supply clocks, ops or signatures; the Catalog stamps every change. Files are addressed by `FileId`; a `Locator` is meaningful only to its Source. `Seen` is idempotent: same locator and fingerprint gives `changed: false` and no op. `merge` is idempotent and order-free: any delivery order or duplication of the same ops yields the same state. Every `record` yields one `ActionId` in the **Undo window**; `edit` records the user's own changes, which are not offered as automatic actions. `undo` writes newer ops, so it syncs like any change; fields overwritten since are skipped and listed in `UndoReport`. Trashed Files drop out of `search`.

**Ordering.** `VersionWritten` needs a known File (from `Seen` or `merge`), `CopyStored` a known Version; otherwise `NotFound`. Ops from `merge` have no such constraint.

**Errors.** `merge` rejects the whole batch on `UnknownDevice` or `BadSignature`. `renew`/`finish` return `LeaseLost` once another Device holds the Job; the results are still recorded, because every Job is safe to repeat. `undo` after 30 days returns `UndoExpired`.

**Performance.** `file`: point read, under 1 ms. `search`: FTS5 prefix query, p99 under 20 ms over millions of Files. Writes go through one writer with group commit; `record` returns once durable; `record_all` is the scan path (~10k Facts per transaction). `snapshot` opens a read transaction in O(1); hold it briefly, it pins the WAL. `ops_after` walks an HLC index.

## 2. Usage example

```rust
// Source: one call per File seen; hand to the Vault only if it changed.
let r = cat.record(Fact::Seen { source, locator, name, fingerprint }).await?;
if r.changed { vault.write(r.file.unwrap(), &path).await?; }

// Mover: a Copy now exists.
cat.record(Fact::CopyStored { version, store, pack }).await?;

// JSON-RPC server: typing, then a user rename.
let hits = cat.search(&params.text)?;
cat.edit(Fact::Renamed { file, name }).await?;

// Job runner (Prover).
if let Some(lease) = cat.claim(&[JobKind::Prove]).await? {
    let outcome = prover.compare(lease.job()).await?;
    lease.finish(vec![Fact::Proven { a, b, outcome }]).await?;
}

// Link.
let ops = cat.ops_after(&peer_frontier, 5_000)?;
link.send(ops).await?;
cat.merge(link.receive().await?).await?;

// Undo, from the app's history list.
let report = cat.undo(action_id).await?;
```

## 3. What the implementation hides behind the seam

The SQLite schema and migrations; the op log; the hybrid logical clock; signing and verifying ops against Device records; newest-wins per field and add-wins sets for tags and Space membership; the materialised tables built from ops. Resolving a `Locator` to a stable `FileId`. FTS5 and nearest-neighbour index upkeep. Candidate discovery (content hash, text hash, perceptual distance), which enqueues Prove Jobs itself. Lease expiry. Trash and Undo-window expiry and history pruning, driven by the Clock. Group commit and change coalescing for `subscribe`.

## 4. Dependency strategy and adapters

- **SQLite: local-substitutable.** Internal seam only; no port. Tests use `open_in_memory`.
- **Clock: in-process, injected.** `trait Clock { fn now(&self) -> Timestamp; }` with two adapters, `SystemClock` and `ManualClock`, so it is a real seam.
- **Device signing key: in-process value** passed at `open`; tests generate keys.
- **Links and Stores: outside the seam.** Ops cross it as plain values (`SignedOp`), so no port is needed.

Tests cross the same interface callers use. Convergence: three in-memory Catalogs record Facts, exchange `ops_after` output shuffled and duplicated, and must return equal `file()` and `snapshot()` results. Undo: a `ManualClock` moved 31 days ahead must give `UndoExpired`. Leases: two Catalogs `claim` and `merge`; the loser sees `LeaseLost`. No test reads tables directly.

## 5. Trade-offs

**High leverage.** `record(Fact)` serves every writer: Sources, Vault, Mover, Filer and Prover never touch ops, clocks, history, indexes or notifications. A Source is one call per File. `search(&str)` is the whole typing path. Link needs three calls and no Catalog-side state per peer. Hiding candidate discovery removes a query the Planner and Prover would otherwise each repeat.

**Thin.** `Fact` is the wide part of the interface: it grows by one variant per new kind of change, and `record` vs `edit` is a distinction callers must get right. Rarer callers do more work: `search_with` needs a full `Query`, long Jobs must call `renew` themselves, and the Planner gets only `placements()`. Any read it needs beyond that widens `Snapshot`. Async writes tie callers to a runtime. Callers that want duplicate candidates directly cannot get them; they wait for Prove Jobs.
