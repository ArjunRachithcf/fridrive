# Catalog, design B: maximise flexibility

The interface works on records, ops and queries in general, not on named record kinds. A new kind, query or caller needs only data (`KindSpec`, `Query`, `Filter`), not new methods.

## 1. Interface

```rust
pub struct Catalog { /* private */ }

impl Catalog {
    pub fn open(cfg: CatalogConfig) -> Result<Catalog, CatalogError>;
    pub fn read(&self) -> Snapshot;
    pub fn write<T>(&self, origin: Origin,
        f: impl FnOnce(&mut Txn) -> Result<T, CatalogError>) -> Result<Committed<T>, CatalogError>;
    pub fn merge(&self, ops: Vec<SignedOp>) -> Result<MergeReport, CatalogError>;   // from a Link
    pub fn ops_since(&self, have: &Frontier, limit: usize) -> Result<OpBatch, CatalogError>; // to a Link
    pub fn subscribe(&self, filter: Filter) -> Subscription;
    pub fn undo(&self, action: ActionId) -> Result<Committed<()>, CatalogError>;
}

pub struct CatalogConfig {
    pub path: Option<PathBuf>, pub device: DeviceId, pub signing_key: SigningKey,
    pub clock: Arc<dyn Clock>, pub kinds: Vec<KindSpec>,   // built-ins + extensions
}

pub struct KindSpec { pub name: &'static str, pub fields: Vec<FieldSpec>, pub unique: Vec<Vec<&'static str>> }
pub struct FieldSpec { pub name: &'static str, pub ty: ValueType, pub merge: MergeRule, pub index: IndexSpec }
pub enum MergeRule { Lww, AddWinsSet }
pub enum IndexSpec { None, Eq, Range, FullText, Vector { dims: u16 }, Hamming { bits: u16 } }
pub enum Value { Null, Bool(bool), Int(i64), Text(String), Bytes(Vec<u8>), Ref(RecordId), Time(Hlc), Vector(Vec<f32>) }

pub struct RecordId { pub kind: Kind, pub id: Ulid }

/// Typed views ship for File, Version, Copy, Rule, Category, Device, Space, Member, Filing, Outcome, ReviewQuestion, Job, Action.
pub trait Record: Sized {
    fn spec() -> KindSpec;
    fn from_row(row: &Row) -> Result<Self, CatalogError>;
    fn to_fields(&self) -> Vec<(&'static str, Value)>;
}

impl Snapshot {
    pub fn get<R: Record>(&self, id: Ulid) -> Result<Option<R>, CatalogError>;
    pub fn query(&self, q: &Query) -> Result<Rows, CatalogError>;   // iterator + cursor
    pub fn query_as<R: Record>(&self, q: &Query) -> Result<Vec<R>, CatalogError>;
    pub fn explain(&self, q: &Query) -> Plan;
}
impl Txn {   // also every Snapshot method, seeing its own writes
    pub fn put<R: Record>(&mut self, id: Ulid, r: &R) -> Result<(), CatalogError>;
    pub fn set(&mut self, id: RecordId, field: &str, v: Value) -> Result<(), CatalogError>;
    pub fn set_if(&mut self, id: RecordId, field: &str, expect: &Value, v: Value) -> Result<bool, CatalogError>;
    pub fn add(&mut self, id: RecordId, field: &str, v: Value) -> Result<(), CatalogError>;
    pub fn remove(&mut self, id: RecordId, field: &str, v: &Value) -> Result<(), CatalogError>;
    pub fn delete(&mut self, id: RecordId) -> Result<(), CatalogError>;   // tombstone
}

pub struct Query { pub kind: Kind, pub filter: Expr, pub order: Vec<(String, Dir)>,
                   pub limit: usize, pub after: Option<Cursor>, pub allow_scan: bool }
pub enum Expr { All, Eq(String, Value), In(String, Vec<Value>), Range(String, Bound<Value>, Bound<Value>),
    Text(String), Near { field: String, to: Vec<f32>, k: usize },
    Hamming { field: String, to: Vec<u8>, max: u32 }, Via { field: String, q: Box<Query> },
    And(Vec<Expr>), Or(Vec<Expr>), Not(Box<Expr>) }

pub struct Origin { pub actor: Actor, pub action: Option<ActionId> }
pub enum Actor { User, Automatic(&'static str), Device(DeviceId) }
pub struct Filter { pub kinds: Vec<Kind>, pub matching: Option<Expr>, pub origins: Vec<Actor> }
pub enum Event { Changed(ChangeSet), Lagged { resume_at: Seq } }

pub enum CatalogError { NotFound(RecordId), UnknownKind(String), UnknownField(String),
    TypeMismatch { field: String }, UniqueViolation, UnindexedQuery(Plan), BadSignature(OpId),
    UndoExpired, UndoSuperseded(Vec<RecordId>), Storage(String), Corrupt(String) }
```

**Invariants.** Catalogs that merged the same ops have identical state, whatever the order or duplication. A Snapshot never changes. Each committed write becomes signed ops with this Device and a strictly increasing hybrid logical clock. `unique` keys (one Copy per Version per Store) hold locally; merge settles cross-Device clashes and raises a ReviewQuestion. Ops for unregistered kinds or fields are stored and relayed unchanged.

**Ordering.** Writes are serialised; the closure holds the writer and must not do I/O. `set_if` compares local state only, so two Devices can both win a Job lease (ADR 0006 accepts this). `undo` works only inside the Undo window. An undrained Subscription gets `Lagged`; the caller re-queries.

**Performance.** Indexed Eq, Range and `Via` cost O(log n) per row. `Text` (FTS5 prefix) returns a first page in under 10 ms over millions of Files. `Near` is approximate. Unindexed filters fail with `UnindexedQuery` unless `allow_scan`; `explain` checks first. Long-held Snapshots stall checkpoints.

## 2. Usage example

```rust
// Sources: a file was seen
cat.write(Origin::automatic("sources"), |tx| {
    let id = tx.query_as::<File>(&Query::eq(File::KIND, "source_path", path))?.pop().map_or_else(Ulid::new, |f| f.id);
    tx.set(RecordId::file(id), "seen_hash", h.into())
})?;

// Job runner: claim, renew, finish via set_if
cat.write(Origin::automatic("jobs"), |tx| {
    let open = tx.query_as::<Job>(&Query::new(Job::KIND)
        .filter(Expr::Range("lease_until".into(), Unbounded, Excluded(now.into()))).limit(1))?;
    for j in open { if tx.set_if(j.rid(), "lease_until", &j.lease_until, (now + LEASE).into())? { return Ok(Some(j)); } }
    Ok(None)
})?;

// Link: exchange ops
let batch = cat.ops_since(&peer_frontier, 5_000)?;
let report = cat.merge(received_ops)?;   // bad signatures rejected

// Planner: read one consistent Snapshot and rerun on change
let mut sub = cat.subscribe(Filter::kinds([Copy::KIND, Rule::KIND, Version::KIND]));
loop {
    let snap = cat.read();
    let under = snap.query_as::<Version>(&Query::new(Version::KIND)
        .filter(Expr::Via { field: "file".into(), q: Box::new(Query::eq(File::KIND, "category", tax)) }))?;
    plan(&snap, under);
    sub.next().await;
}

// JSON-RPC server: search while typing; undo an automatic action
let rows = cat.read().query(&Query::new(File::KIND).filter(Expr::Text(typed)).limit(50))?;
cat.undo(action_id)?;    // UndoExpired after 30 days
```

## 3. What the implementation hides behind the seam

- SQLite schema: per-kind tables generated from `KindSpec`, op log, frontiers, migrations.
- Hybrid logical clock, signing, and verification against Device records' keys.
- Merge: newest-wins per field, add-wins sets, tombstones, unique-key clashes, unknown kinds.
- Query planner and indexes: B-tree, FTS5 over names and OCR text, vector index, perceptual-hash multi-index.
- Action history and inverse ops (Undo writes new ops, so it converges); Undo window and Trash pruning.
- Lease expiry against the injected Clock; change coalescing and subscription sequence numbers.

## 4. Dependency strategy and adapters

- **SQLite**: local-substitutable; tests use in-memory SQLite (`path: None`). Internal seam, no port.
- **Clock**: in-process, injected; two adapters (`SystemClock`, `ManualClock`), so a real seam. `ManualClock` drives leases and the Undo window in tests.
- **Signing key**: in-process, given at open. Peer keys are Device records.
- **Links and Stores**: not behind the seam, no adapter. Ops cross it as values (`SignedOp`, `OpBatch`).

**Testing through the interface.** A property test runs N in-memory Catalogs with random writes, delivers ops shuffled, duplicated and partially, and asserts equal `Query` results everywhere. Further tests cover `explain`/`UnindexedQuery`, Undo with `ManualClock`, and `Lagged`. A test-only `KindSpec` proves an extension kind syncs, indexes and undoes unchanged. No test reaches the tables.

## 5. Trade-offs

**High leverage:**

- Sync, Undo, notification and indexing are written once for every kind, present and future; merge gets the locality it most needs.
- One query language serves the Planner, the app, `fri` and Job runners; new screens need no new methods.
- Ops are plain values any Link carries; older Devices relay unknown kinds.

**Thin leverage:**

- Field names are strings: `UnknownField`, `TypeMismatch` and `UnindexedQuery` appear at runtime, not compile time; `Record` views only partly help.
- The schema leaks: callers must know field names, indexes, and what `set_if` means under newest-wins. Rules like "only encrypted Copies count" (ADR 0001) live in callers, not behind the seam.
- `Expr` is a growing interface whose cost types do not show.
- It contradicts "build only what the need justifies": extension kinds, `Via`, `Or` and origin filters serve unstated needs. Named operations (`claim_job`, `record_copy`) would be deeper per method and checked at compile time.
