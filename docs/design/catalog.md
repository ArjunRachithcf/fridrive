# Catalog: chosen interface

Chosen after designing it three ways (`catalog-a-minimal.md`, `catalog-b-flexible.md`, `catalog-c-common.md`): C's `Fact` vocabulary and `Lease`, A's single typed `read`, one write method. B was rejected because it leaks the schema to callers and puts rules like ADR 0001 outside the Catalog.

```rust
impl Catalog {
    fn open(db: Db, library: LibraryId, key: DeviceKey, clock: Arc<dyn Clock>) -> Result<Catalog>; // every op names its Library
    async fn record(&self, by: Origin, facts: Vec<Fact>) -> Result<Receipt>; // every write, one Action
    fn read<Q: Query>(&self, q: Q) -> Result<Q::Output>;  // Summary, FileAt, Versions, Get; later Search, ReviewQueue, Actions, Placements
    fn changes(&self) -> Changes;                         // coalesced stream; Lagged means re-read
    async fn claim(&self, kinds: &[JobKind]) -> Result<Option<Lease>>;
    async fn undo(&self, action: ActionId) -> Result<UndoReport>;
    fn frontier(&self) -> Result<Frontier>;               // what this Catalog holds, sent to a peer
    fn ops_after(&self, theirs: &Frontier) -> Result<OpBatch>;
    async fn merge(&self, batch: OpBatch) -> Result<MergeReport>;
    fn stopped(&self) -> Result<Option<Stopped>>;          // rolled back or removed: records nothing (ADR 0010)
    fn stop(&self, why: Stopped) -> Result<()>;
}
```

Settled with it:

- **One write method.** `Origin` is `User` or `Automatic`; only automatic writes become **Actions** in the Undo window. A user's own edits are reversed through Versions and the Trash.
- **Duplicate candidates stay inside.** When a Version is written, the Catalog finds candidates (same content hash, same text hash, perceptual hash within a distance) and queues Prove **Jobs** itself; there is no `Candidates` query.
- **Notification is a stream.** The Planner and the JSON-RPC push both listen to `changes()`; a listener that falls behind gets `Lagged` and re-reads.
- **Meaning-based search, v1.** Only text-bearing Files get embeddings, searched by direct comparison in Rust; leave a comment at that code naming the limit (about 200,000 vectors) and the upgrade (a proper index).
- **Tests cross the interface only.** In-memory SQLite and a manual clock; a property test runs several Catalogs, exchanges `ops_after` output shuffled and duplicated, and asserts they converge.
