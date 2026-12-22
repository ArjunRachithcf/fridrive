//! Claiming a Job and finishing it take about as long however many Jobs
//! are open: a Store's worker claims each Job it carries out, so a backlog
//! was drained in time that grew with the square of its size.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileId, JobId, JobKind, LibraryId, Origin, StoreId,
    StoreKind, VersionId,
};

const LIBRARY: LibraryId = LibraryId([7; 16]);
const LEASE: Duration = Duration::from_secs(40 * 60);

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// A Library with `versions` Versions and a Copy Job of each into
/// each of two Proton Stores, wanted in turn.
async fn library(versions: usize) -> (Catalog, [StoreId; 2]) {
    let clock = Arc::new(ManualClock(AtomicU64::new(1)));
    let key = DeviceKey::from_bytes(&[1; 32]);
    let device = key.device();
    let catalog = Catalog::open(Db::Memory, LIBRARY, key, clock).unwrap();
    let (file, stores) = (FileId::new(), [StoreId::new(), StoreId::new()]);
    let mut facts = vec![
        Fact::DeviceApproved { device },
        Fact::FileAdded {
            file,
            path: "/home/me/tax.pdf".into(),
        },
    ];
    for (i, &store) in stores.iter().enumerate() {
        facts.push(Fact::StoreAdded {
            store,
            kind: StoreKind::Proton {
                device,
                folder: format!("/my-files/FriDrive{i}"),
            },
        });
    }
    catalog.record(Origin::User, facts).await.unwrap();
    for at in (0..versions).step_by(1_000) {
        let mut facts = Vec::new();
        for _ in at..versions.min(at + 1_000) {
            let version = VersionId::new();
            facts.push(Fact::VersionAdded {
                file,
                version,
                path: "/home/me/tax.pdf".into(),
                content: version.0.to_vec(),
                size: 1,
                modified_ms: 1,
            });
            for store in stores {
                facts.push(Fact::JobWanted {
                    job: JobId::new(),
                    kind: JobKind::Copy { version, store },
                });
            }
        }
        catalog.record(Origin::User, facts).await.unwrap();
    }
    (catalog, stores)
}

/// The time a Job of the second Store takes to claim and finish, the best
/// of `batches` batches of `jobs`, as its worker does while the first
/// Store is out of reach, its Jobs all open ahead of them. In memory, so
/// no write waits for the disk.
async fn time(catalog: &Catalog, store: StoreId, batches: u32, jobs: u32) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..batches {
        let start = Instant::now();
        for _ in 0..jobs {
            let lease = catalog
                .claim(store, |_| true, LEASE)
                .await
                .unwrap()
                .unwrap();
            let JobKind::Copy { version, store: to } = lease.job.kind;
            assert_eq!(to, store);
            let copy = Fact::CopyAdded { version, store };
            assert!(catalog.finish(lease, vec![copy]).await.unwrap());
        }
        best = best.min(start.elapsed() / jobs);
    }
    best
}

/// Catches claims reading every open Job coming back, against the same
/// claims in a small Library on the same machine, so a slow or busy
/// runner slows both: with 10,000 Versions a Job took about 50 times as
/// long as with 100 before the fix, and about as long after.
#[tokio::test]
async fn a_large_backlog_claims_its_jobs_as_quickly_as_a_small_one() {
    let (small, [_, in_small]) = library(100).await;
    let (large, [_, in_large]) = library(10_000).await;
    let small = time(&small, in_small, 3, 20).await;
    let large = time(&large, in_large, 3, 20).await;
    assert!(
        large < small * 10,
        "a Job took {large:?} with 10,000 Versions, {small:?} with 100"
    );
}

/// Prints how long claiming and finishing a Job takes with 10,000, 50,000
/// and 100,000 Versions, each with a Job open in the Store out of reach
/// ahead. Run with `cargo test --release -p fridrive-catalog --test
/// claim_speed -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a benchmark: the test above catches the quadratic case"]
async fn benchmark_claiming_jobs() {
    for versions in [10_000, 50_000, 100_000] {
        let (catalog, [_, store]) = library(versions).await;
        let took = time(&catalog, store, 1, 200).await;
        eprintln!("claimed and finished a Job of {versions} in {took:?}");
    }
}
