# Catalog: chosen interface

Chosen after designing it three ways (`catalog-a-minimal.md`, `catalog-b-flexible.md`, `catalog-c-common.md`): C's `Fact` vocabulary and `Lease`, A's single typed `read`, one write method. B was rejected because it leaks the schema to callers and puts rules like ADR 0001 outside the Catalog.

```rust
impl Catalog {
    fn open(db: Db, library: LibraryId, key: DeviceKey, clock: Arc<dyn Clock>) -> Result<Catalog>; // every op names its Library
    async fn record(&self, by: Origin, facts: Vec<Fact>) -> Result<Receipt>; // every write, one Action
    fn read<Q: Query>(&self, q: Q) -> Result<Q::Output>;  // Summary, FileAt, Versions, Get, ReviewQueue; later Search, Actions, Placements
    fn changes(&self) -> Changes;                         // coalesced stream; Lagged means re-read
    async fn claim(&self, store: StoreId, pick: impl Fn(&Job) -> bool, lease: Duration) -> Result<Option<Lease>>; // ADR 0006
    async fn renew(&self, held: &mut Lease, lease: Duration) -> Result<bool>;   // false: another Device holds it now
    async fn finish(&self, lease: Lease, results: Vec<Fact>) -> Result<bool>; // results and the Job's end, one write
    async fn finish_held(&self, lease: Lease, results: Vec<Fact>) -> Result<bool>; // the same, but nothing once the Job is no longer held: for a last resort in a Vault
    async fn undo(&self, action: ActionId) -> Result<UndoReport>;
    fn frontier(&self) -> Result<Frontier>;               // what this Catalog holds, sent to a peer
    fn ops_after(&self, theirs: &Frontier) -> Result<OpBatch>;
    async fn merge(&self, batch: OpBatch) -> Result<MergeReport>;
    fn stopped(&self) -> Result<Option<Stopped>>;          // rolled back or removed: records nothing (ADR 0010)
}
```

Settled with it:

- **One write method.** `Origin` is `User` or `Automatic`; only automatic writes become **Actions** in the Undo window. A user's own edits are reversed through Versions and the Trash.
- **The Trash holds no path.** A File in the Trash keeps the path it was deleted from, but any File may take that path; a File another is moved over goes to the Trash (ADR 0011, #356). No File is ever in neither list. A Version recorded after the deletion takes a File out of the Trash (#372).
- **Duplicate candidates stay inside.** When a Version is written, the Catalog finds candidates (same content hash, same text hash, perceptual hash within a distance) and queues Prove **Jobs** itself; there is no `Candidates` query.
- **Notification is a stream.** The Planner and the JSON-RPC push both listen to `changes()`; a listener that falls behind gets `Lagged` and re-reads.
- **Meaning-based search, v1.** Only text-bearing Files get embeddings, searched by direct comparison in Rust; leave a comment at that code naming the limit (about 200,000 vectors) and the upgrade (a proper index).
- **Tests cross the interface only.** In-memory SQLite and a manual clock; a property test runs several Catalogs, exchanges `ops_after` output shuffled and duplicated, and asserts they converge.
