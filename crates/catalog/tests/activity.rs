//! What was recorded in the Library, day by day (`Activity`, #379).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Activity, Catalog, Clock, Db, DeviceKey, Done, Fact, FileId, LibraryId, Origin, VersionId,
};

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

fn device(n: u8) -> Device {
    on(Db::Memory, n)
}

fn on(db: Db, n: u8) -> Device {
    let clock = Arc::new(ManualClock(AtomicU64::new(0)));
    let library = LibraryId([3; 16]);
    let catalog =
        Catalog::open(db, library, DeviceKey::from_bytes(&[n; 32]), clock.clone()).unwrap();
    Device {
        catalog,
        clock,
        key: DeviceKey::from_bytes(&[n; 32]),
    }
}

impl Device {
    async fn at(&self, ms: u64, facts: Vec<Fact>) {
        self.clock.0.store(ms, Ordering::SeqCst);
        self.catalog.record(Origin::User, facts).await.unwrap();
    }

    fn since(&self, starts: &[u64]) -> (Done, Vec<Done>) {
        let starts = starts.to_vec();
        let done = self.catalog.read(Activity { starts }).unwrap();
        (done.all, done.spans)
    }
}

fn saved(file: FileId, path: &str) -> Fact {
    let version = VersionId::new();
    Fact::VersionAdded {
        file,
        version,
        path: path.into(),
        content: version.0.to_vec(),
        size: 1,
        modified_ms: 1,
    }
}

fn added(file: FileId, path: &str) -> Vec<Fact> {
    vec![
        Fact::FileAdded {
            file,
            path: path.into(),
        },
        saved(file, path),
    ]
}

#[tokio::test]
async fn each_day_says_what_was_kept_of_which_files_and_where() {
    let d = device(1);
    let [plan, a, b] = [FileId::new(), FileId::new(), FileId::new()];
    // Before what is asked about.
    d.at(50, added(plan, "/l/work/plan.odt")).await;
    // The first day: one File, saved twice.
    d.at(100, vec![saved(plan, "/l/work/plan.odt")]).await;
    d.at(199, vec![saved(plan, "/l/work/plan.odt")]).await;
    // The second: nothing. The third: two added, one in a folder below.
    d.at(300, added(a, "/l/pictures/a.jpg")).await;
    d.at(301, added(b, "/l/pictures/walk/b.jpg")).await;
    // The fourth: one deleted.
    d.at(400, vec![Fact::FileTrashed { file: a }]).await;

    let (all, days) = d.since(&[100, 200, 300, 400]);
    let me = Some(d.key.device());
    let on = |from_ms, versions, files, added, trashed, path: Option<&str>, device| Done {
        from_ms,
        versions,
        files,
        added,
        trashed,
        path: path.map(|p| Path::new(p).to_owned()),
        device,
    };
    assert_eq!(all, on(100, 4, 3, 2, 1, Some("/l"), me));
    assert_eq!(
        days,
        [
            on(100, 2, 1, 0, 0, Some("/l/work/plan.odt"), me),
            on(200, 0, 0, 0, 0, None, None),
            on(300, 2, 2, 2, 0, Some("/l/pictures"), me),
            on(400, 0, 0, 0, 1, Some("/l/pictures/a.jpg"), None),
        ]
    );
    assert_eq!(d.since(&[]), (Done::default(), vec![]));
}

#[tokio::test]
async fn versions_of_two_devices_name_neither_and_a_file_is_where_it_is_now() {
    let (x, y) = (device(1), device(2));
    let approve = |d: &Device| Fact::DeviceApproved {
        device: d.key.device(),
    };
    x.at(1, vec![approve(&x), approve(&y)]).await;
    y.at(1, vec![approve(&x)]).await;
    let file = FileId::new();
    x.at(100, added(file, "/l/a.txt")).await;
    let send = async |from: &Device, to: &Device| {
        let batch = from
            .catalog
            .ops_after(&to.catalog.frontier().unwrap())
            .unwrap();
        assert_eq!(to.catalog.merge(batch).await.unwrap().held_back, vec![]);
    };
    send(&x, &y).await;
    y.at(110, vec![saved(file, "/l/a.txt")]).await;
    y.at(
        120,
        vec![Fact::FileMoved {
            file,
            path: "/l/b.txt".into(),
        }],
    )
    .await;
    send(&y, &x).await;
    let (all, _) = x.since(&[100]);
    assert_eq!((all.versions, all.files, all.added), (2, 1, 1));
    assert_eq!(all.path.as_deref(), Some(Path::new("/l/b.txt")));
    assert_eq!(all.device, None);
}

/// Records `files` Files with one Version each, in batches.
async fn many(d: &Device, under: &str, ms: u64, files: usize) -> Vec<FileId> {
    let ids: Vec<FileId> = (0..files).map(|_| FileId::new()).collect();
    for (n, chunk) in ids.chunks(1_000).enumerate() {
        let facts = (chunk.iter().enumerate())
            .flat_map(|(i, &file)| added(file, &format!("{under}/{n}/{i}.jpg")))
            .collect();
        d.at(ms, facts).await;
    }
    ids
}

#[tokio::test]
async fn many_files_at_once_are_told_as_a_few_are() {
    let d = device(1);
    // More of the Library than are looked up one by one.
    let old = many(&d, "/l/old", 50, 30).await;
    let new = many(&d, "/l/new", 100, 20).await;
    d.at(150, vec![Fact::FileTrashed { file: old[7] }]).await;
    let (all, days) = d.since(&[100, 140]);
    assert_eq!((all.versions, all.files, all.added), (20, 20, 20));
    assert_eq!(all.trashed, 1);
    assert_eq!(all.path.as_deref(), Some(Path::new("/l/new/0")));
    assert_eq!(days[0].files, new.len() as u64);
    assert_eq!(days[1].versions, 0);
    assert_eq!(days[1].path.as_deref(), Some(Path::new("/l/old/0/7.jpg")));
    // Fewer.
    d.at(200, vec![saved(old[3], "/l/old/0/3.jpg")]).await;
    let (all, _) = d.since(&[200]);
    assert_eq!(all.path.as_deref(), Some(Path::new("/l/old/0/3.jpg")));
}

/// Every write waits while the Catalog is read, so no query may go through
/// the whole Library for what a few days hold.
#[tokio::test]
async fn a_catalog_made_before_the_indexes_gets_them_and_reads_only_the_days() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("catalog.db");
    let open = || on(Db::File(file.clone()), 1);
    let d = open();
    many(&d, "/l", 100, 3).await;
    drop(d);
    // As an older Agent made it.
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch(
            "DROP INDEX versions_by_time; DROP INDEX files_by_time; DROP INDEX trash_by_time;",
        )
        .unwrap();
    let (all, _) = open().since(&[100]);
    assert_eq!((all.versions, all.added), (3, 3));
    let db = rusqlite::Connection::open(&file).unwrap();
    for (query, index) in [
        (
            "SELECT recorded_ms, file, recorded_by FROM versions WHERE recorded_ms >= ?1",
            "COVERING INDEX versions_by_time",
        ),
        (
            "SELECT added_at_ms FROM files WHERE added_at_ms >= ?1 AND path IS NOT NULL",
            "INDEX files_by_time",
        ),
        (
            "SELECT trashed_ms, file FROM trash WHERE trashed_ms >= ?1 AND replaced = 0",
            "INDEX trash_by_time",
        ),
    ] {
        let plan: String = db
            .query_row(&format!("EXPLAIN QUERY PLAN {query}"), [0], |r| r.get(3))
            .unwrap();
        assert!(plan.starts_with("SEARCH") && plan.contains(index), "{plan}");
    }
}

/// Prints how long a week takes in a Library of 300,000 Files on disk. Run
/// with `cargo test --release -p fridrive-catalog --test activity --
/// --ignored --nocapture`.
#[tokio::test]
#[ignore = "a benchmark: the query plans above catch a lost index"]
async fn benchmark_a_week_of_a_large_library() {
    let dir = tempfile::tempdir().unwrap();
    let d = on(Db::File(dir.path().join("catalog.db")), 1);
    let files = many(&d, "/l", 1_000, 300_000).await;
    let week = |from: u64| (0..7).map(|day| from + day).collect::<Vec<_>>();
    let time = |what: &str, from: u64| {
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let (all, _) = d.since(&week(from));
            eprintln!("{what}: {:?}, {} Versions", start.elapsed(), all.versions);
        }
    };
    time("nothing this week", 2_000);
    time("all on its first day", 1_000);
    let some = |n: usize, ms| {
        let facts = files.iter().take(n).map(|&f| saved(f, "/l/x")).collect();
        d.at(ms, facts)
    };
    some(1_000, 3_000).await;
    time("1,000 saved this week", 3_000);
    d.at(
        4_000,
        (files.iter().take(9_000))
            .map(|&file| Fact::FileTrashed { file })
            .collect(),
    )
    .await;
    time("9,000 deleted this week", 4_000);
}
