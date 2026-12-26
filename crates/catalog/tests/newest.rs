//! The Library's Files, those changed last first (`FilesFrom`, #380).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileId, FilesById, FilesFrom, FilesPart, LibraryId,
    NewestOf, Origin, Place, VersionId,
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
}

fn on(db: Db) -> Device {
    let clock = Arc::new(ManualClock(AtomicU64::new(0)));
    let key = DeviceKey::from_bytes(&[1; 32]);
    let catalog = Catalog::open(db, LibraryId([3; 16]), key, clock.clone()).unwrap();
    Device { catalog, clock }
}

impl Device {
    async fn at(&self, ms: u64, facts: Vec<Fact>) {
        self.clock.0.store(ms, Ordering::SeqCst);
        self.catalog.record(Origin::User, facts).await.unwrap();
    }
}

/// The newest first, from the start and with no bound.
fn newest() -> FilesFrom {
    FilesFrom {
        after: None,
        query: None,
        trashed: false,
        newest: true,
        unreached: false,
        most: usize::MAX,
        within: usize::MAX,
    }
}

fn paths(part: &FilesPart) -> Vec<&str> {
    let paths = part.files.iter().map(|l| l.path.to_str().unwrap());
    paths.collect()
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

fn found(file: FileId, path: &str) -> Fact {
    Fact::FileAdded {
        file,
        path: path.into(),
    }
}

fn added(file: FileId, path: &str) -> Vec<Fact> {
    vec![found(file, path), saved(file, path)]
}

#[tokio::test]
async fn what_changed_last_is_first_and_what_was_deleted_last_in_the_trash() {
    let d = on(Db::Memory);
    let [a, b, c, bare] = std::array::from_fn(|_| FileId::new());
    d.at(100, added(a, "/l/a")).await;
    // Of one moment, by path.
    let two = [added(c, "/l/c"), added(b, "/l/b")].concat();
    d.at(200, two).await;
    d.at(300, vec![found(bare, "/l/bare")]).await;
    let list = |asked| d.catalog.read(asked).unwrap();
    let all = list(newest());
    assert_eq!(paths(&all), ["/l/b", "/l/c", "/l/a", "/l/bare"]);
    assert_eq!(all.next, None);

    d.at(400, vec![saved(a, "/l/a")]).await;
    let moved = Fact::FileMoved {
        file: c,
        path: "/l/z".into(),
    };
    d.at(500, vec![moved]).await;
    assert_eq!(paths(&list(newest())), ["/l/a", "/l/b", "/l/z", "/l/bare"]);

    d.at(600, vec![Fact::FileTrashed { file: a }]).await;
    d.at(700, vec![Fact::FileTrashed { file: c }]).await;
    let trash = || FilesFrom {
        trashed: true,
        ..newest()
    };
    assert_eq!(paths(&list(newest())), ["/l/b", "/l/bare"]);
    assert_eq!(paths(&list(trash())), ["/l/z", "/l/a"]);
    d.at(800, vec![Fact::FilePutBack { file: c }]).await;
    assert_eq!(paths(&list(newest())), ["/l/b", "/l/z", "/l/bare"]);
    assert_eq!(paths(&list(trash())), ["/l/a"]);

    // Some by name, wherever they are; one not known is left out.
    let named = d.catalog.read(FilesById(vec![a, FileId::new(), b]));
    let named: Vec<_> = named.unwrap().into_iter().map(|l| l.file).collect();
    assert_eq!(named, [a, b]);
    let version = |file| d.catalog.read(NewestOf(file)).unwrap();
    assert_eq!(version(a).unwrap().recorded_ms, 400);
    assert_eq!(version(bare), None);
}

#[tokio::test]
async fn parts_give_each_file_once_while_others_change() {
    let d = on(Db::Memory);
    let files: Vec<FileId> = (0..40).map(|_| FileId::new()).collect();
    // Four of each moment.
    for (n, four) in files.chunks(4).enumerate() {
        let facts = (four.iter().enumerate())
            .flat_map(|(i, &file)| added(file, &format!("/l/{n}/{i}.{}", ["a", "b"][i % 2])));
        d.at(100 + n as u64, facts.collect()).await;
    }
    let before = d.catalog.read(newest()).unwrap();
    for (query, most, within) in [
        (None, 3, usize::MAX),
        (None, 5, 2),
        (Some(".B"), 3, usize::MAX),
        (Some(".B"), usize::MAX, 3),
    ] {
        let mut read: Vec<PathBuf> = vec![];
        let mut after = None;
        loop {
            let part = (d.catalog)
                .read(FilesFrom {
                    after,
                    query: query.map(str::to_owned),
                    most,
                    within,
                    ..newest()
                })
                .unwrap();
            assert!(part.files.len() <= most.min(within));
            read.extend(part.files.into_iter().map(|l| l.path));
            after = part.next;
            if after.is_none() {
                break;
            }
        }
        let holds = |path: &&str| query.is_none() || path.ends_with(".b");
        let all: Vec<&Path> = (paths(&before).into_iter().filter(holds))
            .map(Path::new)
            .collect();
        assert_eq!(read, all, "{query:?}, {most} within {within}");
    }

    // The sixth read, then one of those read, one still to come and that
    // sixth itself change: the others follow on, each once.
    let first = (d.catalog)
        .read(FilesFrom {
            most: 6,
            ..newest()
        })
        .unwrap();
    let still = before.files[6..].iter().map(|l| l.path.clone());
    let mut still: Vec<PathBuf> = still.collect();
    for n in [2, 5, 9] {
        let changed = &before.files[n];
        let path = changed.path.to_str().unwrap();
        d.at(900 + n as u64, vec![saved(changed.file, path)]).await;
    }
    still.retain(|path| *path != before.files[9].path);
    let rest = FilesFrom {
        after: first.next,
        ..newest()
    };
    let rest = d.catalog.read(rest).unwrap();
    let rest: Vec<PathBuf> = rest.files.into_iter().map(|l| l.path).collect();
    assert_eq!(rest, still);
}

#[tokio::test]
async fn a_catalog_made_before_the_list_gets_it_and_reads_only_the_part() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.db");
    let d = on(Db::File(path.clone()));
    let [a, b, c] = std::array::from_fn(|_| FileId::new());
    d.at(100, added(a, "/l/a")).await;
    d.at(200, added(b, "/l/b")).await;
    d.at(300, added(c, "/l/c")).await;
    d.at(400, vec![Fact::FileTrashed { file: c }]).await;
    drop(d);
    unlist(&path);

    let d = on(Db::File(path.clone()));
    assert_eq!(paths(&d.catalog.read(newest()).unwrap()), ["/l/b", "/l/a"]);
    let trash = FilesFrom {
        trashed: true,
        ..newest()
    };
    assert_eq!(paths(&d.catalog.read(trash).unwrap()), ["/l/c"]);
    d.at(500, vec![saved(a, "/l/a")]).await;
    assert_eq!(paths(&d.catalog.read(newest()).unwrap()), ["/l/a", "/l/b"]);

    let db = rusqlite::Connection::open(&path).unwrap();
    for query in [
        "SELECT file, at_ms, path FROM listed WHERE trashed = ?1 AND at_ms < ?2
         ORDER BY at_ms DESC, path, file",
        "SELECT file, at_ms, path FROM listed
         WHERE trashed = ?1 AND at_ms = ?2 AND (path, file) > (?3, ?4) ORDER BY path, file",
    ] {
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {query}")).unwrap();
        let plan: Vec<String> = stmt
            .raw_query()
            .mapped(|r| r.get(3))
            .collect::<Result<_, _>>()
            .unwrap();
        let [plan] = &plan[..] else {
            panic!("{plan:?}")
        };
        assert!(
            plan.starts_with("SEARCH listed USING COVERING INDEX listed_newest"),
            "{plan}"
        );
    }
}

/// Leaves the list and every trigger out, as an older Agent made a Catalog.
fn unlist(path: &Path) {
    let db = rusqlite::Connection::open(path).unwrap();
    let triggers: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!triggers.is_empty());
    for trigger in triggers {
        db.execute_batch(&format!("DROP TRIGGER {trigger}"))
            .unwrap();
    }
    db.execute_batch("DROP TABLE listed; DROP TABLE out_of_reach")
        .unwrap();
}

#[tokio::test]
async fn tables_built_again_from_the_log_have_the_list_kept_in_step_after() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.db");
    let d = on(Db::File(path.clone()));
    let [a, b, c] = std::array::from_fn(|_| FileId::new());
    d.at(100, added(a, "/l/a")).await;
    d.at(200, added(b, "/l/b")).await;
    d.at(300, added(c, "/l/c")).await;
    d.at(400, vec![Fact::FileTrashed { file: c }]).await;
    drop(d);
    // As when an Agent that keeps no rewind log wrote ops.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM rewind_upto").unwrap();
    drop(db);

    let d = on(Db::File(path));
    let trash = || FilesFrom {
        trashed: true,
        ..newest()
    };
    assert_eq!(paths(&d.catalog.read(newest()).unwrap()), ["/l/b", "/l/a"]);
    assert_eq!(paths(&d.catalog.read(trash()).unwrap()), ["/l/c"]);
    d.at(500, vec![saved(a, "/l/a")]).await;
    d.at(600, vec![Fact::FileTrashed { file: b }]).await;
    assert_eq!(paths(&d.catalog.read(newest()).unwrap()), ["/l/a"]);
    assert_eq!(paths(&d.catalog.read(trash()).unwrap()), ["/l/b", "/l/c"]);
    d.at(800, vec![Fact::FilePutBack { file: c }]).await;
    assert_eq!(paths(&d.catalog.read(newest()).unwrap()), ["/l/a", "/l/c"]);
}

/// Prints how long parts of the list take in a Library of 300,000 Files on
/// disk, wherever they start, and a search that fits none. Run with `cargo
/// test --release -p fridrive-catalog --test newest -- --ignored
/// --nocapture`.
#[tokio::test]
#[ignore = "a benchmark: the query plans above catch a lost index"]
async fn benchmark_the_files_of_a_large_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.db");
    let d = on(Db::File(path.clone()));
    let files: Vec<FileId> = (0..300_000).map(|_| FileId::new()).collect();
    let start = std::time::Instant::now();
    for (n, chunk) in files.chunks(1_000).enumerate() {
        let facts = (chunk.iter().enumerate())
            .flat_map(|(i, &file)| added(file, &format!("/home/ada/Pictures/{n}/lake {i}.jpg")));
        d.at(1_000 + n as u64 / 3, facts.collect()).await;
    }
    eprintln!("recorded: {:?}", start.elapsed());
    let place = |n: usize| {
        Some(Place {
            at_ms: 1_000 + n as u64 / 3,
            path: format!("/home/ada/Pictures/{n}/lake 500.jpg").into(),
            file: files[0],
        })
    };
    for (what, after) in [("first", None), ("middle", place(150)), ("last", place(0))] {
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let asked = FilesFrom {
                after: after.clone(),
                most: 200,
                ..newest()
            };
            let part = d.catalog.read(asked).unwrap();
            eprintln!("{what}: {:?}, {}", start.elapsed(), part.files.len());
        }
    }
    let start = std::time::Instant::now();
    let mut longest = std::time::Duration::ZERO;
    let mut after = None;
    loop {
        let look = std::time::Instant::now();
        let asked = FilesFrom {
            after,
            query: Some("nothing like it".into()),
            within: 4096,
            ..newest()
        };
        after = d.catalog.read(asked).unwrap().next;
        longest = longest.max(look.elapsed());
        if after.is_none() {
            break;
        }
    }
    eprintln!(
        "a search of all: {:?}, at most {longest:?} at once",
        start.elapsed()
    );
    drop(d);
    unlist(&path);
    for what in ["opened, the list made", "opened again"] {
        let start = std::time::Instant::now();
        on(Db::File(path.clone()));
        eprintln!("{what}: {:?}", start.elapsed());
    }
}

/// Prints what keeping the list costs each write in a Library of 300,000
/// Files on disk, with its triggers and without them. Run as the benchmark
/// above.
#[tokio::test]
#[ignore = "a benchmark"]
async fn benchmark_what_the_list_costs_a_write() {
    for with in [true, false, true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.db");
        let d = on(Db::File(path.clone()));
        if !with {
            unlist(&path);
        }
        let files: Vec<FileId> = (0..300_000).map(|_| FileId::new()).collect();
        let name = |n: usize| format!("/home/ada/Pictures/{}/lake {}.jpg", n / 1_000, n % 1_000);
        let mut now = 1_000;
        let tell = |what: &str, start: std::time::Instant, of: u32| {
            eprintln!("list {with}, {what}: {:?}", start.elapsed() / of);
        };
        let start = std::time::Instant::now();
        for (n, chunk) in files.chunks(1_000).enumerate() {
            now += 1;
            let facts =
                (chunk.iter().enumerate()).flat_map(|(i, &file)| added(file, &name(n * 1_000 + i)));
            d.at(now, facts.collect()).await;
        }
        tell("first scan", start, 1);
        let start = std::time::Instant::now();
        for n in 0..2_000 {
            now += 1;
            d.at(now, vec![saved(files[n * 149], &name(n * 149))]).await;
        }
        tell("a Version", start, 2_000);
        let start = std::time::Instant::now();
        for n in 0..20 {
            now += 1;
            let of = (0..1_000).map(|i| i * 300 + n);
            d.at(now, of.map(|i| saved(files[i], &name(i))).collect())
                .await;
        }
        tell("1000 Versions", start, 20);
        let start = std::time::Instant::now();
        for n in 0..2_000 {
            now += 1;
            let file = files[n * 149];
            d.at(now, vec![Fact::FileTrashed { file }]).await;
        }
        tell("to the Trash", start, 2_000);
        let start = std::time::Instant::now();
        for n in 0..2_000 {
            now += 1;
            let file = files[n * 149];
            d.at(now, vec![Fact::FilePutBack { file }]).await;
        }
        tell("put back", start, 2_000);
        let start = std::time::Instant::now();
        for _ in 0..20 {
            now += 1;
            let of = (0..1_000).map(|_| saved(files[7], &name(7)));
            d.at(now, of.collect()).await;
        }
        tell("20,000 Versions of one File", start, 1);
        drop(d);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); DELETE FROM rewind_upto")
            .unwrap();
        drop(db);
        let size = std::fs::metadata(&path).unwrap().len() / 1_000_000;
        eprintln!("list {with}, size: {size} MB");
        let start = std::time::Instant::now();
        on(Db::File(path.clone()));
        tell("built again from the log", start, 1);
    }
}
