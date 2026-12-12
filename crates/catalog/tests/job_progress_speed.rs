//! Reading every open Job's progress (`JobProgress`) takes about as long
//! as reading the Jobs, however large the backlog (#131): the Mover reads
//! it every round, and `fri status` on every call.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileId, JobId, JobKind, JobProgress, LibraryId, Origin,
    StoreId, StoreKind, VersionId,
};

const LIBRARY: LibraryId = LibraryId([7; 16]);

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Library {
    catalog: Catalog,
    clock: Arc<ManualClock>,
    file: FileId,
    stores: Vec<StoreId>,
}

/// A Library with one File, a Device and `stores` Proton Stores.
async fn library(db: Db, stores: usize) -> Library {
    let clock = Arc::new(ManualClock(AtomicU64::new(1)));
    let catalog =
        Catalog::open(db, LIBRARY, DeviceKey::from_bytes(&[1; 32]), clock.clone()).unwrap();
    let device = DeviceKey::from_bytes(&[1; 32]).device();
    let file = FileId::new();
    let stores: Vec<StoreId> = (0..stores).map(|_| StoreId::new()).collect();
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
    Library {
        catalog,
        clock,
        file,
        stores,
    }
}

/// How a Job in a backlog ends, if it does.
#[derive(Clone, Copy)]
enum End {
    Open,
    /// Ended with its Copy held.
    Copied,
    /// Ended with its Copy recorded lost since.
    Lost,
    /// Ended with no Copy: no longer wanted.
    Dropped,
}

impl Library {
    /// Wants a Job per entry of `jobs` at `at_ms`, each to put a new
    /// Version in the Store at that index, and ends it as told at
    /// `ended_ms`.
    async fn jobs(&self, at_ms: u64, ended_ms: u64, jobs: &[(usize, End)]) {
        let (mut facts, mut ends) = (Vec::new(), Vec::new());
        for &(store, end) in jobs {
            let (version, job, store) = (VersionId::new(), JobId::new(), self.stores[store]);
            facts.push(Fact::VersionAdded {
                file: self.file,
                version,
                path: "/home/me/tax.pdf".into(),
                content: version.0.to_vec(),
                size: 1,
                modified_ms: at_ms,
            });
            facts.push(Fact::JobWanted {
                job,
                kind: JobKind::Copy { version, store },
            });
            if !matches!(end, End::Open) {
                ends.push(Fact::JobEnded { job });
            }
            if matches!(end, End::Copied | End::Lost) {
                ends.push(Fact::CopyAdded { version, store });
            }
            if matches!(end, End::Lost) {
                ends.push(Fact::CopyLost { version, store });
            }
        }
        for (at, facts) in [(at_ms, facts), (ended_ms, ends)] {
            self.clock.0.store(at, Ordering::SeqCst);
            self.catalog.record(Origin::User, facts).await.unwrap();
        }
    }

    /// A backlog in one Store: `ended` Jobs ended with their Copies, then
    /// `open` Jobs wanted after them, the worst case for comparing every
    /// open Job with every ended one.
    async fn backlog(&self, ended: usize, open: usize) {
        let batch = 1_000;
        for (n, at) in (0..ended).step_by(batch).enumerate() {
            let jobs = vec![(0, End::Copied); batch.min(ended - at)];
            self.jobs(10 + n as u64, 10 + n as u64, &jobs).await;
        }
        for (n, at) in (0..open).step_by(batch).enumerate() {
            let jobs = vec![(0, End::Open); batch.min(open - at)];
            self.jobs(1_000_000 + n as u64, 1_000_000, &jobs).await;
        }
    }
}

/// Times reading `JobProgress` with `ended` and `open` Jobs in one Store.
async fn time(ended: usize, open: usize) -> Duration {
    let library = library(Db::Memory, 1).await;
    library.backlog(ended, open).await;
    let start = Instant::now();
    let progress = library.catalog.read(JobProgress).unwrap();
    let took = start.elapsed();
    assert_eq!(progress.len(), open);
    took
}

/// Catches the quadratic query coming back, fast enough for every run: the
/// join it replaced fails this many times over (see the benchmark below);
/// now it takes milliseconds. The bound leaves a slow CI runner room.
#[tokio::test]
async fn a_large_backlog_reads_its_progress_quickly() {
    let took = time(5_000, 5_000).await;
    assert!(took < Duration::from_secs(1), "took {took:?}");
}

/// Prints how long reading `JobProgress` takes with 10,000 ended and
/// 10,000 open Jobs in one Store: 46 s in release before #131's fix,
/// 10 ms after. Run with `cargo test --release -p fridrive-catalog --test
/// job_progress_speed -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a benchmark: the test above catches the quadratic case"]
async fn benchmark_reading_job_progress() {
    let took = time(10_000, 10_000).await;
    eprintln!("read the progress of 10,000 Jobs behind 10,000 in {took:?}");
}

/// The progress read is the one its definition gives, as a join of every
/// open Job with the ended Jobs ahead of it in its Store, over Jobs in
/// several Stores, wanted at the same and different times, ended with a
/// Copy, with a Copy lost since, or with none, and a Store with open Jobs
/// but none ended with a Copy held.
#[tokio::test]
async fn progress_is_the_newest_copy_of_a_job_ended_ahead_in_its_store() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    let library = library(Db::File(db.clone()), 4).await;
    let ends = [End::Open, End::Copied, End::Lost, End::Dropped, End::Copied];
    // Wanted at a time that rises and falls.
    for step in 0..40u64 {
        let at = 100 + (step * 37) % 23;
        let jobs: Vec<(usize, End)> = (0..4)
            .map(|i| {
                (
                    (step as usize + i) % 3,
                    ends[(step as usize * 3 + i) % ends.len()],
                )
            })
            .collect();
        // Ended at a time that falls as they are wanted later, so a Copy
        // recorded later can be of a Job wanted earlier.
        library.jobs(at, 2_000 - step * 7, &jobs).await;
    }
    // The fourth Store: Jobs open, ended with a Copy lost, or with none.
    let none = [
        (3, End::Open),
        (3, End::Lost),
        (3, End::Dropped),
        (3, End::Open),
    ];
    library.jobs(90, 95, &none).await;
    library.jobs(130, 2_100, &none).await;

    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT j.id, max(c.recorded_ms) FROM jobs j
             JOIN jobs k ON k.store = j.store AND k.ended = 1 AND k.wanted_ms <= j.wanted_ms
             JOIN copies c ON c.version = k.version AND c.store = k.store AND c.held = 1
             WHERE j.ended = 0 GROUP BY j.id",
        )
        .unwrap();
    let defined: HashMap<JobId, u64> = stmt
        .query_map([], |r| {
            Ok((JobId(r.get::<_, [u8; 16]>(0)?), r.get::<_, i64>(1)? as u64))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(defined.len() > 10, "{defined:?}");
    let progress = library.catalog.read(JobProgress).unwrap();
    assert_eq!(progress, defined);
    let mut stmt = conn
        .prepare("SELECT id FROM jobs WHERE store = ?1 AND ended = 0")
        .unwrap();
    let unprogressed: Vec<JobId> = stmt
        .query_map([library.stores[3].0], |r| Ok(JobId(r.get(0)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(unprogressed.len(), 4);
    assert!(unprogressed.iter().all(|job| !progress.contains_key(job)));
}
