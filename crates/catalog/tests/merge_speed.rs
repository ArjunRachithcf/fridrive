//! How long `merge` takes in a large Library, when a change arrives older
//! than the newest one this Catalog holds, as it does whenever two Devices
//! both write.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileAt, FileId, Frontier, LibraryId, MergeReport, Origin,
};

const LIBRARY: LibraryId = LibraryId([5; 16]);

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Device {
    catalog: Catalog,
    clock: Arc<ManualClock>,
    key: DeviceKey,
}

fn device(n: u8, db: Db) -> Device {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let catalog =
        Catalog::open(db, LIBRARY, DeviceKey::from_bytes(&[n; 32]), clock.clone()).unwrap();
    Device {
        catalog,
        clock,
        key: DeviceKey::from_bytes(&[n; 32]),
    }
}

async fn send(from: &Device, to: &Device) -> MergeReport {
    let batch = from
        .catalog
        .ops_after(&to.catalog.frontier().unwrap())
        .unwrap();
    to.catalog.merge(batch).await.unwrap()
}

/// Two Devices that approved each other and hold each other's changes;
/// `a` then records `files` Files in batches, its clock moving on a
/// millisecond each batch, and ten more one at a time after them.
async fn large_library(files: usize, db: Db) -> (Device, Device) {
    let (a, b) = (device(1, db), device(2, Db::Memory));
    let approve = |d: &Device| Fact::DeviceApproved {
        device: d.key.device(),
    };
    a.catalog
        .record(Origin::User, vec![approve(&a), approve(&b)])
        .await
        .unwrap();
    b.catalog
        .record(Origin::User, vec![approve(&a)])
        .await
        .unwrap();
    send(&a, &b).await;
    send(&b, &a).await;
    let mut ms = 2_000;
    for chunk in (0..files).collect::<Vec<_>>().chunks(10_000) {
        ms += 1;
        a.clock.0.store(ms, Ordering::SeqCst);
        let facts = chunk
            .iter()
            .map(|i| Fact::FileAdded {
                file: FileId::new(),
                path: PathBuf::from(format!("/l/{i}")),
            })
            .collect();
        a.catalog.record(Origin::User, facts).await.unwrap();
    }
    for i in 0..10 {
        a.clock.0.store(ms + 10 + i, Ordering::SeqCst);
        let fact = Fact::FileAdded {
            file: FileId::new(),
            path: PathBuf::from(format!("/l/late {i}")),
        };
        a.catalog.record(Origin::User, vec![fact]).await.unwrap();
    }
    // `b` writes concurrently, by a clock just behind `a`'s last ten.
    b.clock.0.store(ms + 5, Ordering::SeqCst);
    (a, b)
}

/// `b` records a File and sends it to `a`, where it is older than the
/// newest change; returns how long `a` took to merge it.
async fn merge_concurrent_write(a: &Device, b: &Device) -> (MergeReport, Duration) {
    let file = FileId::new();
    let fact = Fact::FileAdded {
        file,
        path: PathBuf::from("/l/from b"),
    };
    b.catalog.record(Origin::User, vec![fact]).await.unwrap();
    let batch = b.catalog.ops_after(&a.catalog.frontier().unwrap()).unwrap();
    let started = Instant::now();
    let report = a.catalog.merge(batch).await.unwrap();
    let took = started.elapsed();
    assert_eq!(
        a.catalog.read(FileAt(PathBuf::from("/l/from b"))).unwrap(),
        Some(file)
    );
    (report, took)
}

/// The gate: a concurrent write is merged by taking back and applying
/// again only the ten changes newer than it, not the whole log.
#[tokio::test]
async fn a_concurrent_write_is_merged_without_replaying_the_log() {
    let (a, b) = large_library(20_000, Db::Memory).await;
    let (report, _) = merge_concurrent_write(&a, &b).await;
    assert_eq!(report.added, 1);
    assert_eq!(report.rewound, 10);
}

/// Prints merge times for a Library of a million Files on disk. Run with
/// `cargo test --release -p fridrive-catalog --test merge_speed -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a benchmark: takes a minute or so"]
async fn benchmark_merge_in_a_large_library() {
    for files in [100_000, 1_000_000] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.db");
        let (a, b) = large_library(files, Db::File(path.clone())).await;
        let (report, took) = merge_concurrent_write(&a, &b).await;
        println!(
            "{files} Files: merged a concurrent write in {took:?}, taking back {} changes",
            report.rewound
        );

        // A full rebuild: a new Catalog of `a`'s takes in every change at once.
        let all = a.catalog.ops_after(&Frontier::default()).unwrap();
        let fresh = device(1, Db::File(dir.path().join("fresh.db")));
        let started = Instant::now();
        fresh.catalog.merge(all).await.unwrap();
        println!("{files} Files: a full rebuild took {:?}", started.elapsed());
        drop(a);
        let size = std::fs::metadata(&path).unwrap().len();
        println!("{files} Files: the Catalog takes {} MB", size / 1_000_000);
    }
}
