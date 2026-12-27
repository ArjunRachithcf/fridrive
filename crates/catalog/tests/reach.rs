//! The Versions out of reach (`OutOfReach`, #391). That they are kept in step
//! whatever comes in, in any order, is seen in `reach_random.rs`.

use std::path::Path;
use std::sync::Arc;

use fridrive_catalog::{
    Catalog, Db, DeviceId, DeviceKey, Fact, FileId, FilesFrom, LibraryId, Origin, OutOfReach,
    OutOfReachOf, Placements, StoreId, StoreKind, SystemClock, Unreachable, VersionId, Waiting,
    WithoutCopy,
};

struct Device {
    catalog: Catalog,
    id: DeviceId,
    vault: StoreId,
    disk: StoreId,
}

fn open(db: Db, n: u8) -> Device {
    let key = DeviceKey::from_bytes(&[n; 32]);
    let id = key.device();
    Device {
        catalog: Catalog::open(db, LibraryId([3; 16]), key, Arc::new(SystemClock)).unwrap(),
        id,
        vault: StoreId::new(),
        disk: StoreId::new(),
    }
}

/// Two Devices of one Library, each with a Vault and a disk, both known to
/// both.
async fn two(db: Db) -> (Device, Device) {
    let (a, b) = (open(db, 1), open(Db::Memory, 2));
    for d in [&a, &b] {
        d.record(
            [a.id, b.id]
                .map(|device| Fact::DeviceApproved { device })
                .into(),
        )
        .await;
        let vault = StoreKind::Vault {
            device: d.id,
            vault: d.vault.0,
        };
        let disk = StoreKind::LocalDisk {
            device: d.id,
            path: "/media/backup".into(),
        };
        let stores = [(d.vault, vault), (d.disk, disk)];
        let stores = stores.map(|(store, kind)| Fact::StoreAdded { store, kind });
        d.record(stores.into()).await;
    }
    a.tell(&b).await;
    b.tell(&a).await;
    (a, b)
}

impl Device {
    async fn record(&self, facts: Vec<Fact>) {
        self.catalog.record(Origin::User, facts).await.unwrap();
    }

    async fn tell(&self, to: &Device) {
        let ops = self.catalog.ops_after(&to.catalog.frontier().unwrap());
        to.catalog.merge(ops.unwrap()).await.unwrap();
    }

    /// Saves `file` anew, its Version put in `stores`.
    async fn save(&self, file: FileId, stores: &[StoreId]) -> VersionId {
        let version = VersionId::new();
        let mut facts = vec![saved(file, version)];
        facts.extend((stores.iter()).map(|&store| Fact::CopyAdded { version, store }));
        self.record(facts).await;
        version
    }

    async fn add(&self, stores: &[StoreId]) -> (FileId, VersionId) {
        let file = FileId::new();
        self.record(vec![found(file)]).await;
        (file, self.save(file, stores).await)
    }

    /// The Copies waiting in its disk count.
    async fn map(&self) {
        let mut copies = self.catalog.read(Waiting).unwrap();
        copies.retain(|w| w.store == self.disk);
        let copies = copies.iter().map(|w| (w.version, w.recorded_ms)).collect();
        let store = self.disk;
        self.record(vec![Fact::CopiesMapped { store, copies }])
            .await;
    }

    async fn lose(&self, version: VersionId) {
        let store = self.vault;
        self.record(vec![Fact::CopyLost { version, store }]).await;
    }

    fn out(&self) -> Unreachable {
        self.catalog.read(OutOfReach).unwrap()
    }

    /// How many Files have no Copy left of their newest Version, and how
    /// many of them one in a Store left behind.
    fn without_copy(&self) -> (u64, u64) {
        let out = self.out();
        assert_eq!(self.catalog.read(WithoutCopy).unwrap(), out.newest > 0);
        (out.newest, out.newest - out.newest_gone)
    }

    /// How many Versions have no Copy that counts left without `stores`.
    fn versions_without(&self, stores: &[StoreId]) -> usize {
        let placements = self.catalog.read(Placements).unwrap();
        (placements.iter())
            .filter(|p| !p.left_without(stores))
            .count()
    }
}

fn path(file: FileId) -> std::path::PathBuf {
    format!("/l/{file}").into()
}

fn found(file: FileId) -> Fact {
    let path = path(file);
    Fact::FileAdded { file, path }
}

fn saved(file: FileId, version: VersionId) -> Fact {
    Fact::VersionAdded {
        file,
        version,
        path: path(file),
        content: version.0.to_vec(),
        size: 1,
        modified_ms: 1,
    }
}

fn reached(by: &Device, store: StoreId) -> Vec<Fact> {
    vec![Fact::StoreReached {
        store,
        device: by.id,
        path: "/media/found".into(),
    }]
}

/// A Device removed leaves out of reach just what would be without its
/// Stores: what its disk holds until another Device adds that, and what its
/// Vault alone held for good. A File whose newest Version is fine is told
/// from one that has none.
#[tokio::test]
async fn a_removed_device_leaves_what_it_alone_held_out_of_reach() {
    let (a, b) = two(Db::Memory).await;
    let (on_disk, _) = b.add(&[b.vault, b.disk]).await;
    b.map().await;
    let (in_vault, lost) = b.add(&[b.vault]).await;
    let (older, first) = b.add(&[b.vault]).await;
    b.tell(&a).await;
    a.save(older, &[a.vault]).await;
    let (_, kept) = a.add(&[a.vault]).await;
    a.record(vec![Fact::CopyAdded {
        version: kept,
        store: b.disk,
    }])
    .await;
    assert_eq!(a.out(), Unreachable::default());

    assert_eq!(a.versions_without(&[b.vault, b.disk]), 3);
    a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
    let out = a.out();
    assert_eq!((out.versions.len(), out.files.len()), (3, 3));
    assert_eq!((out.newest, out.gone, out.newest_gone), (2, 2, 1));
    assert_eq!(out.stores, [(b.disk, 1)]);
    let of = |file| a.catalog.read(OutOfReachOf(file)).unwrap();
    assert_eq!(of(on_disk)[0].1, [b.disk]);
    assert_eq!(of(in_vault), [(lost, vec![])]);
    assert_eq!(of(older), [(first, vec![])]);

    let list = |trashed| {
        let part = a.catalog.read(FilesFrom {
            after: None,
            query: None,
            trashed,
            newest: true,
            unreached: true,
            most: 9,
            within: 9,
        });
        part.unwrap().files.len()
    };
    assert_eq!((list(false), list(true)), (3, 0));
    a.record(vec![Fact::FileTrashed { file: in_vault }]).await;
    let out = a.out();
    assert_eq!((out.versions.len(), out.newest, out.newest_gone), (3, 1, 0));
    assert_eq!(out.newest_trashed, 1);
    assert_eq!((list(false), list(true)), (2, 1));

    a.record(reached(&a, b.disk)).await;
    let out = a.out();
    assert_eq!((out.versions.len(), out.newest, out.gone), (2, 0, 2));
    assert_eq!(out.stores, []);

    // Its contents saved again are a Copy of the Version they are of.
    let again = Fact::CopyAdded {
        version: lost,
        store: a.vault,
    };
    a.record(vec![again]).await;
    assert_eq!(of(in_vault), []);
}

/// A Store unplugged or a Device asleep is still one that reaches its Copies;
/// one retired holds none, and a Copy found damaged is none.
#[tokio::test]
async fn a_store_retired_and_a_damaged_copy_leave_versions_out_of_reach() {
    let (a, _) = two(Db::Memory).await;
    let (_, first) = a.add(&[a.vault, a.disk]).await;
    let (_, second) = a.add(&[a.vault]).await;
    a.map().await;
    let lost = |version| Fact::CopyLost {
        version,
        store: a.vault,
    };
    a.record(vec![lost(first), lost(second)]).await;
    let out = a.out();
    assert!(out.versions.contains(&second) && out.versions.len() == 1);
    a.record(vec![Fact::StoreRetired { store: a.disk }]).await;
    let out = a.out();
    assert_eq!((out.versions.len(), out.gone, out.newest_gone), (2, 2, 2));
}

/// A Copy waiting for its Catalog Copy is in reach of the Device that put it,
/// and of none other until it counts.
#[tokio::test]
async fn a_copy_that_only_waits_is_in_reach_of_the_device_that_put_it() {
    let (a, b) = two(Db::Memory).await;
    b.add(&[b.disk]).await;
    b.tell(&a).await;
    assert_eq!(a.out(), Unreachable::default());
    assert_eq!(a.versions_without(&[b.vault]), 1, "none could read it");
    a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
    let out = a.out();
    assert_eq!((out.stores, out.gone), (vec![], 1));
    a.record(reached(&a, b.disk)).await;
    assert_eq!(a.out().versions.len(), 1, "it cannot be read yet");
    let store = b.disk;
    let copies = a.catalog.read(Waiting).unwrap();
    let copies = copies.iter().map(|w| (w.version, w.recorded_ms)).collect();
    a.record(vec![Fact::CopiesMapped { store, copies }]).await;
    assert_eq!(a.out(), Unreachable::default());
}

/// A sync that ends between a Version and its Copy raises no alarm that the
/// rest takes back; but once its Device is removed, no Copy comes any more.
#[tokio::test]
async fn a_version_whose_copy_is_yet_to_be_told_of_is_not_out_of_reach() {
    let (a, b) = two(Db::Memory).await;
    let (_, version) = b.add(&[b.vault]).await;
    let mut cut = 0;
    loop {
        let more = (b.catalog).ops_after_within(&a.catalog.frontier().unwrap(), 1);
        let taken = a.catalog.merge(more.unwrap()).await.unwrap();
        assert_eq!(a.out(), Unreachable::default(), "after {cut} changes");
        if taken.added == 0 {
            break;
        }
        cut += taken.added;
    }
    assert_eq!(cut, 3);
    let (_, untold) = b.add(&[]).await;
    b.tell(&a).await;
    assert_eq!(a.out(), Unreachable::default());
    a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
    assert_eq!(a.out().versions, [version, untold].into());
}

/// A File is without a Copy by its newest Version alone, and not while it is
/// in the Trash or a Copy only waits; one whose Copy a removed Device's disk
/// holds is told apart.
#[tokio::test]
async fn files_whose_newest_version_has_no_copy_left_are_counted() {
    let (a, b) = two(Db::Memory).await;
    let (_, waits) = a.add(&[a.vault, a.disk]).await;
    a.lose(waits).await;
    let (older, first) = a.add(&[a.vault]).await;
    a.lose(first).await;
    assert_eq!(a.without_copy(), (1, 0), "the one Version it has is lost");
    a.save(older, &[a.vault]).await;
    assert_eq!(a.without_copy(), (0, 0), "it has a newer one");

    let (lost, version) = a.add(&[a.vault]).await;
    a.lose(version).await;
    b.add(&[b.vault, b.disk]).await;
    b.map().await;
    b.tell(&a).await;
    assert_eq!(a.without_copy(), (1, 0));
    a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
    assert_eq!(a.without_copy(), (2, 1));

    a.record(vec![Fact::FileTrashed { file: lost }]).await;
    assert_eq!(a.without_copy(), (1, 1));
    a.record(reached(&a, b.disk)).await;
    assert_eq!(a.without_copy(), (0, 0));
}

/// Many are looked for in another way than a few.
#[tokio::test]
async fn many_out_of_reach_are_told_as_a_few_are() {
    let (a, b) = two(Db::Memory).await;
    let many = 10_000;
    let facts = (0..many).flat_map(|n| {
        let (file, version) = (FileId::new(), VersionId::new());
        let store = [b.disk, b.vault, a.vault][n % 3];
        let copy = Fact::CopyAdded { version, store };
        [found(file), saved(file, version), copy]
    });
    b.record(facts.collect()).await;
    b.map().await;
    b.tell(&a).await;
    let held = many.div_ceil(3) as u64;
    a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
    let few = a.out();
    a.record(vec![Fact::StoreRetired { store: a.disk }]).await;
    let all = a.versions_without(&[a.vault]);
    assert_eq!((all, few.versions.len()), (many, many - many / 3));
    a.record(vec![Fact::VaultReplaced {
        store: a.vault,
        vault: [9; 16],
    }])
    .await;
    let out = a.out();
    assert_eq!(out.versions.len(), many);
    assert_eq!((&few.stores, few.newest), (&vec![(b.disk, held)], 6667));
    assert_eq!((out.stores, out.newest), (few.stores, many as u64));
    assert_eq!(out.gone, many as u64 - held);
    assert_eq!(out.newest_gone, out.gone);
}

/// Takes the table away with every trigger, as an older Agent made a Catalog.
fn older(path: &Path) {
    let db = rusqlite::Connection::open(path).unwrap();
    let triggers: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for trigger in triggers.iter().filter(|t| t.starts_with("out_of_reach")) {
        db.execute_batch(&format!("DROP TRIGGER {trigger}"))
            .unwrap();
    }
    db.execute_batch("DROP TABLE out_of_reach").unwrap();
}

#[tokio::test]
async fn a_catalog_from_before_finds_what_is_out_of_reach_and_keeps_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.db");
    let (a, b) = two(Db::File(path.clone())).await;
    let (_, lost) = a.add(&[a.vault]).await;
    a.lose(lost).await;
    drop(a);
    older(&path);
    let a = open(Db::File(path.clone()), 1);
    assert_eq!(a.out().gone, 1);
    a.add(&[b.vault]).await;
    a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
    assert_eq!(a.out().gone, 2);
    drop(a);
    // As when an Agent that keeps no rewind log wrote ops: built again.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM rewind_upto").unwrap();
    drop(db);
    let a = open(Db::File(path.clone()), 1);
    assert_eq!(a.out().gone, 2);
    a.add(&[b.vault]).await;
    assert_eq!(a.out().gone, 3);
    // As when another FriDrive made a trigger by other words.
    drop(a);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP TRIGGER out_of_reach_3;
         CREATE TRIGGER out_of_reach_3 AFTER INSERT ON copies BEGIN SELECT 1; END;
         DELETE FROM out_of_reach;",
    )
    .unwrap();
    drop(db);
    let a = open(Db::File(path), 1);
    assert_eq!(a.out().gone, 3);
    a.add(&[b.vault]).await;
    assert_eq!(a.out().gone, 4);
}

/// Prints how long it takes to tell what is out of reach in a Library of
/// 300,000 Files on disk, with none, with a few and with all of them, and what
/// keeping it costs each write. Run with `cargo test --release -p
/// fridrive-catalog --test reach -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a benchmark"]
async fn benchmark_what_is_out_of_reach_in_a_large_library() {
    for with in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.db");
        let (a, b) = two(Db::File(path.clone())).await;
        if !with {
            older(&path);
        }
        let time = |what: &str, start: std::time::Instant, of: u32| {
            eprintln!("kept {with}, {what}: {:?}", start.elapsed() / of);
        };
        let start = std::time::Instant::now();
        for n in 0..300 {
            let facts = (0..1_000).flat_map(|i| {
                let (file, version) = (FileId::new(), VersionId::new());
                // Six that B's Vault alone holds; the others on its disk too.
                let stores = match (n, i) {
                    (7, 0..6) => vec![b.vault],
                    _ => vec![a.vault, b.disk],
                };
                let copies = (stores.into_iter())
                    .map(move |store| Fact::CopyAdded { version, store })
                    .collect::<Vec<_>>();
                [vec![found(file), saved(file, version)], copies].concat()
            });
            a.record(facts.collect()).await;
        }
        time("300,000 Files recorded", start, 1);
        let start = std::time::Instant::now();
        for _ in 0..1_000 {
            a.add(&[a.vault]).await;
        }
        time("a File found and saved", start, 1_000);
        if !with {
            let start = std::time::Instant::now();
            a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
            time("a Device removed", start, 1);
            let start = std::time::Instant::now();
            a.record(vec![Fact::VaultReplaced {
                store: a.vault,
                vault: [9; 16],
            }])
            .await;
            time("every Copy in a Vault lost", start, 1);
            let start = std::time::Instant::now();
            a.record(reached(&a, b.disk)).await;
            time("its disk added", start, 1);
            continue;
        }
        let tell = |what: &str| {
            for _ in 0..3 {
                let start = std::time::Instant::now();
                let out = a.out();
                time(
                    &format!("{what} ({} Versions)", out.versions.len()),
                    start,
                    1,
                );
            }
            for _ in 0..3 {
                let start = std::time::Instant::now();
                a.catalog.read(WithoutCopy).unwrap();
                time("  whether a File has no Copy", start, 1);
            }
            let start = std::time::Instant::now();
            a.catalog.read(Placements).unwrap();
            time("  every placement, as `status` reads them", start, 1);
        };
        tell("none");
        let start = std::time::Instant::now();
        a.record(vec![Fact::DeviceRemoved { device: b.id }]).await;
        time("a Device removed", start, 1);
        tell("a few");
        let start = std::time::Instant::now();
        a.record(vec![Fact::VaultReplaced {
            store: a.vault,
            vault: [9; 16],
        }])
        .await;
        time("every Copy in a Vault lost", start, 1);
        tell("all");
        drop(a);
        older(&path);
        let start = std::time::Instant::now();
        let a = open(Db::File(path), 1);
        time("made when an older Catalog is opened", start, 1);
        assert_eq!(a.out().versions.len(), 301_000);
        let start = std::time::Instant::now();
        a.record(vec![Fact::StoreReached {
            store: b.disk,
            device: a.id,
            path: "/x".into(),
        }])
        .await;
        time("its disk added", start, 1);
    }
}
