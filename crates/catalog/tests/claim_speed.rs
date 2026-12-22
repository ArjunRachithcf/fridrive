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

/// A Library on disk with `versions` Versions and a Copy Job of each into
/// each of two Proton Stores, wanted in turn.
async fn library(dir: &std::path::Path, versions: usize) -> (Catalog, [StoreId; 2]) {
    let clock = Arc::new(ManualClock(AtomicU64::new(1)));
    let key = DeviceKey::from_bytes(&[1; 32]);
    let device = key.device();
    let catalog = Catalog::open(Db::File(dir.join("catalog.db")), LIBRARY, key, clock).unwrap();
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

/// Times claiming and finishing `jobs` Jobs of the second Store, as its
/// worker does while the first Store is out of reach, its Jobs all open
/// ahead of them, with `versions` Versions.
async fn time(versions: usize, jobs: u32) -> Duration {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, [_, store]) = library(dir.path(), versions).await;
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
    start.elapsed() / jobs
}

/// Catches claims reading every open Job coming back, fast enough for
/// every run: a Job took 60 ms to claim and finish with 10,000 Versions in
/// a debug build (9 ms in release, see the benchmark below); now about
/// 1 ms. The bound leaves a slow CI runner room.
#[tokio::test]
async fn a_large_backlog_claims_its_jobs_quickly() {
    let took = time(10_000, 50).await;
    assert!(took < Duration::from_millis(20), "took {took:?} a Job");
}

/// Prints how long claiming and finishing a Job takes with 10,000, 50,000
/// and 100,000 Versions, each with a Job open in the Store out of reach
/// ahead: 9 ms, 48 ms and 94 ms a Job in release before the fix, about
/// 0.5 ms each after. Run with `cargo test --release -p fridrive-catalog
/// --test claim_speed -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a benchmark: the test above catches the quadratic case"]
async fn benchmark_claiming_jobs() {
    for versions in [10_000, 50_000, 100_000] {
        let took = time(versions, 200).await;
        eprintln!("claimed and finished a Job of {versions} in {took:?}");
    }
}
