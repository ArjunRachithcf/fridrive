//! A File in the Trash stays there, listed with the path it was deleted
//! from and with its Versions, whatever takes that path later (#356).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileAt, FileId, Files, FilesFrom, Get, HoldersOf,
    LibraryId, Origin, Placements, ReviewQueue, StoreId, StoreKind, VersionId, Versions,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);
const A: &str = "/l/a.txt";
const B: &str = "/l/b.txt";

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

impl Device {
    async fn record(&self, facts: Vec<Fact>) {
        self.catalog.record(Origin::User, facts).await.unwrap();
    }

    async fn record_at(&self, ms: u64, facts: Vec<Fact>) {
        self.clock.0.store(ms, Ordering::SeqCst);
        self.record(facts).await;
    }
}

fn opened(db: Db, n: u8) -> Device {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let key = DeviceKey::from_bytes(&[n; 32]);
    let device = DeviceKey::from_bytes(&[n; 32]);
    let catalog = Catalog::open(db, LIBRARY, key, clock.clone()).unwrap();
    Device {
        catalog,
        clock,
        key: device,
    }
}

/// Devices of one Library, each approved by the first and approving it.
async fn library(n: u8) -> Vec<Device> {
    let devices: Vec<Device> = (1..=n).map(|n| opened(Db::Memory, n)).collect();
    let approve = |d: &Device| Fact::DeviceApproved {
        device: d.key.device(),
    };
    devices[0]
        .record(devices.iter().map(approve).collect())
        .await;
    for d in &devices[1..] {
        d.record(vec![approve(&devices[0])]).await;
        send(d, &devices[0]).await;
        send(&devices[0], d).await;
    }
    devices
}

async fn send(from: &Device, to: &Device) {
    let lacks = to.catalog.frontier().unwrap();
    let batch = from.catalog.ops_after(&lacks).unwrap();
    let report = to.catalog.merge(batch).await.unwrap();
    assert_eq!(report.held_back, vec![]);
}

fn added(file: FileId, path: &str) -> Vec<Fact> {
    vec![
        Fact::FileAdded {
            file,
            path: path.into(),
        },
        version(file, path),
    ]
}

fn version(file: FileId, path: &str) -> Fact {
    Fact::VersionAdded {
        file,
        version: VersionId::new(),
        path: path.into(),
        content: path.as_bytes().to_vec(),
        size: 1,
        modified_ms: 1,
    }
}

fn moved(file: FileId, path: &str) -> Fact {
    Fact::FileMoved {
        file,
        path: path.into(),
    }
}

fn trash(catalog: &Catalog) -> Vec<(PathBuf, FileId)> {
    let asked = FilesFrom {
        after: None,
        query: None,
        trashed: true,
        newest: false,
        unreached: false,
        most: 100,
        within: usize::MAX,
    };
    let listed = catalog.read(asked).unwrap().files;
    listed.into_iter().map(|l| (l.path, l.file)).collect()
}

fn files(catalog: &Catalog) -> Vec<(PathBuf, FileId)> {
    let listed = catalog.read(Files).unwrap();
    listed.into_iter().map(|l| (l.path, l.file)).collect()
}

fn at(path: &str, file: FileId) -> (PathBuf, FileId) {
    (path.into(), file)
}

fn file_at(catalog: &Catalog, path: &str) -> Option<FileId> {
    catalog.read(FileAt(path.into())).unwrap()
}

#[tokio::test]
async fn a_file_in_the_trash_stays_there_when_another_is_renamed_to_its_path() {
    let d = opened(Db::Memory, 1);
    let (a, b, store) = (FileId::new(), FileId::new(), StoreId::new());
    d.record(added(a, A)).await;
    d.record(added(b, B)).await;
    let kept = d.catalog.read(Versions(a)).unwrap();
    let kind = StoreKind::LocalDisk {
        device: d.key.device(),
        path: "/mnt/x".into(),
    };
    let copy = Fact::CopyAdded {
        version: kept[0].version,
        store,
    };
    d.record(vec![Fact::StoreAdded { store, kind }, copy]).await;
    d.record_at(2_000, vec![Fact::FileTrashed { file: a }])
        .await;
    let holders = d.catalog.read(HoldersOf(a)).unwrap();
    let placements = d.catalog.read(Placements).unwrap();

    d.record_at(3_000, vec![moved(b, A)]).await;
    assert_eq!(trash(&d.catalog), [at(A, a)]);
    assert_eq!(files(&d.catalog), [at(A, b)]);
    // The path is that of the File there now.
    assert_eq!(file_at(&d.catalog, A), Some(b));
    assert_eq!(
        d.catalog.read(Get(a)).unwrap().unwrap().trashed_ms,
        Some(2_000)
    );
    // It keeps its Versions, and the Planner sees each with its Copies.
    assert_eq!(d.catalog.read(Versions(a)).unwrap(), kept);
    assert_eq!(d.catalog.read(HoldersOf(a)).unwrap(), holders);
    assert_eq!(d.catalog.read(Placements).unwrap(), placements);

    // Both in the Trash: the path finds the one that went there last.
    d.record_at(4_000, vec![Fact::FileTrashed { file: b }])
        .await;
    let mut both = [at(A, a), at(A, b)];
    both.sort_by_key(|(_, file)| file.0);
    assert_eq!(trash(&d.catalog), both);
    assert_eq!(file_at(&d.catalog, A), Some(b));
}

/// One Device deletes the File, another renames another File to its path:
/// whichever was first, and whichever change arrives first.
#[tokio::test]
async fn devices_taking_in_a_deletion_and_a_move_in_any_order_list_the_same_trash() {
    for (deleted_ms, moved_ms) in [(5_000, 6_000), (6_000, 5_000)] {
        let devices = library(4).await;
        let [one, two, three, four] = &devices[..] else {
            unreachable!()
        };
        let (a, b) = (FileId::new(), FileId::new());
        one.record(added(a, A)).await;
        one.record(added(b, B)).await;
        for d in &devices[1..] {
            send(one, d).await;
        }
        one.record_at(deleted_ms, vec![Fact::FileTrashed { file: a }])
            .await;
        two.record_at(moved_ms, vec![moved(b, A)]).await;

        send(one, three).await;
        send(two, three).await;
        send(two, four).await;
        // Known to be replaced, though not yet to be deleted: never hidden.
        assert_eq!(trash(&four.catalog), [at(A, a)]);
        send(one, four).await;
        send(one, two).await;
        send(two, one).await;
        for d in &devices {
            assert_eq!(trash(&d.catalog), [at(A, a)]);
            assert_eq!(files(&d.catalog), [at(A, b)]);
            let record = d.catalog.read(Get(a)).unwrap().unwrap();
            assert_eq!(record.trashed_ms, Some(deleted_ms));
        }
    }
}

#[tokio::test]
async fn a_file_added_at_a_trashed_files_path_by_an_unaware_device_leaves_it_there() {
    let devices = library(2).await;
    let (one, two) = (&devices[0], &devices[1]);
    let (a, new) = (FileId::new(), FileId::new());
    one.record(added(a, A)).await;
    one.record(vec![Fact::FileTrashed { file: a }]).await;
    two.record_at(5_000, added(new, A)).await;
    send(one, two).await;
    send(two, one).await;
    for d in &devices {
        assert_eq!(trash(&d.catalog), [at(A, a)]);
        assert_eq!(files(&d.catalog), [at(A, new)]);
    }
    // Nor does it keep one from being added by a Device that knows it.
    one.record(vec![moved(new, B)]).await;
    let newer = FileId::new();
    one.record(added(newer, A)).await;
    assert_eq!(trash(&one.catalog), [at(A, a)]);
    assert_eq!(file_at(&one.catalog, A), Some(newer));
}

#[tokio::test]
async fn a_file_another_is_moved_over_goes_to_the_trash_and_a_move_brings_it_back() {
    let d = opened(Db::Memory, 1);
    let (a, b) = (FileId::new(), FileId::new());
    d.record(added(a, A)).await;
    d.record(added(b, B)).await;
    d.record_at(2_000, vec![moved(b, A)]).await;
    assert_eq!(trash(&d.catalog), [at(A, a)]);
    assert_eq!(files(&d.catalog), [at(A, b)]);
    assert_eq!(
        d.catalog.read(Get(a)).unwrap().unwrap().trashed_ms,
        Some(2_000)
    );

    // It was only moved too, as when two files swap names.
    d.record(vec![moved(a, B)]).await;
    assert_eq!(trash(&d.catalog), []);
    assert_eq!(files(&d.catalog), [at(A, b), at(B, a)]);

    // Back over the other, at the path it has had in the Trash.
    d.record(vec![moved(b, "/l/c.txt")]).await;
    d.record(vec![moved(a, A)]).await;
    d.record(vec![moved(b, A)]).await;
    d.record(vec![moved(a, A)]).await;
    assert_eq!(trash(&d.catalog), [at(A, b)]);
    assert_eq!(files(&d.catalog), [at(A, a)]);

    // One deleted since stays in the Trash, wherever a Device moves it.
    d.record(vec![Fact::FileTrashed { file: b }]).await;
    d.record(vec![moved(b, B)]).await;
    assert_eq!(trash(&d.catalog), [at(B, b)]);
}

#[tokio::test]
async fn a_file_put_back_where_another_is_moves_aside() {
    let d = opened(Db::Memory, 1);
    let (a, b) = (FileId::new(), FileId::new());
    d.record(added(a, A)).await;
    d.record(added(b, B)).await;
    d.record(vec![Fact::FileTrashed { file: a }]).await;
    d.record(vec![moved(b, A)]).await;
    d.record(vec![Fact::FilePutBack { file: a }]).await;
    assert_eq!(trash(&d.catalog), []);
    assert_eq!(
        files(&d.catalog),
        [at("/l/a (conflict).txt", a), at(A, b)],
        "both listed, each at a path of its own"
    );
}

/// Two Files share a path while the Review queue asks about them, also
/// after one was in the Trash.
#[tokio::test]
async fn a_file_put_back_beside_the_one_it_is_asked_about_shares_its_path() {
    let devices = library(2).await;
    let (one, two) = (&devices[0], &devices[1]);
    let (f, g) = (FileId::new(), FileId::new());
    one.record(added(f, A)).await;
    send(one, two).await;
    two.record(vec![
        Fact::FileAddedBeside {
            file: g,
            path: A.into(),
            beside: f,
        },
        version(g, A),
    ])
    .await;
    send(two, one).await;
    for file in [f, g] {
        one.record(vec![Fact::FileTrashed { file }]).await;
        assert_eq!(trash(&one.catalog), [at(A, file)]);
        one.record(vec![Fact::FilePutBack { file }]).await;
        assert_eq!(files(&one.catalog).len(), 2);
        assert!(files(&one.catalog).iter().all(|(p, _)| p == Path::new(A)));
    }
    assert_eq!(one.catalog.read(ReviewQueue).unwrap().len(), 1);
}

/// A File beside one in use is asked about, whatever else is in the Trash.
#[tokio::test]
async fn a_file_in_the_trash_does_not_stop_the_review_queue_asking() {
    let devices = library(2).await;
    let (one, two) = (&devices[0], &devices[1]);
    let (a, b, g) = (FileId::new(), FileId::new(), FileId::new());
    one.record(added(a, A)).await;
    one.record(added(b, B)).await;
    one.record(vec![Fact::FileTrashed { file: a }]).await;
    one.record(vec![moved(b, A)]).await;
    send(one, two).await;
    let beside = Fact::FileAddedBeside {
        file: g,
        path: A.into(),
        beside: b,
    };
    two.record(vec![beside, version(g, A)]).await;
    send(two, one).await;
    for d in &devices {
        let asked = d.catalog.read(ReviewQueue).unwrap();
        assert_eq!((asked[0].file, asked[0].beside), (g, b));
        assert_eq!(files(&d.catalog).len(), 2);
        assert_eq!(trash(&d.catalog), [at(A, a)]);
    }
}

/// As an Agent from before this left it: the tables without what was
/// lost, and the log, which has it all.
#[tokio::test]
async fn a_catalog_that_lost_files_from_the_trash_gets_them_back_when_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let (a, b, c) = (FileId::new(), FileId::new(), FileId::new());
    let d = opened(Db::File(path.clone()), 1);
    d.record(added(a, A)).await;
    d.record(added(b, B)).await;
    d.record(added(c, "/l/c.txt")).await;
    d.record_at(2_000, vec![Fact::FileTrashed { file: a }])
        .await;
    d.record_at(3_000, vec![moved(b, A)]).await;
    // One moved over another in use was in no list either.
    d.record_at(4_000, vec![moved(c, A)]).await;
    drop(d);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP INDEX trash_by_time;
         ALTER TABLE trash DROP COLUMN replaced;
         UPDATE files SET path = NULL WHERE id NOT IN
             (SELECT id FROM files ORDER BY rowid DESC LIMIT 1);",
    )
    .unwrap();
    db.execute("DELETE FROM trash WHERE file = ?1", [b.0.as_slice()])
        .unwrap();
    drop(db);

    let d = opened(Db::File(path), 1);
    let mut lost = [at(A, a), at(A, b)];
    lost.sort_by_key(|(_, file)| file.0);
    assert_eq!(trash(&d.catalog), lost);
    assert_eq!(files(&d.catalog), [at(A, c)]);
    let trashed_ms = |file| d.catalog.read(Get(file)).unwrap().unwrap().trashed_ms;
    assert_eq!((trashed_ms(a), trashed_ms(b)), (Some(2_000), Some(4_000)));
}

/// #372: the newest change wins, as for any two (ADR 0003). An edit made on
/// a Device that still holds the file is of a File in use, whether or not
/// that Device knew of the deletion, and whichever change arrives first.
#[tokio::test]
async fn a_version_recorded_after_the_deletion_puts_the_file_back_on_every_device() {
    for (edited_ms, aware, back) in [
        (6_000, false, true),
        (6_000, true, true),
        (4_000, false, false),
    ] {
        let devices = library(4).await;
        let [one, two, three, four] = &devices[..] else {
            unreachable!()
        };
        let a = FileId::new();
        one.record(added(a, A)).await;
        for d in &devices[1..] {
            send(one, d).await;
        }
        one.record_at(5_000, vec![Fact::FileTrashed { file: a }])
            .await;
        if aware {
            send(one, two).await;
        }
        two.record_at(edited_ms, vec![version(a, A)]).await;

        send(one, three).await;
        assert_eq!(trash(&three.catalog), [at(A, a)]);
        send(two, three).await;
        send(two, four).await;
        send(one, four).await;
        send(one, two).await;
        send(two, one).await;
        for d in &devices {
            let (in_use, in_trash) = match back {
                true => (vec![at(A, a)], vec![]),
                false => (vec![], vec![at(A, a)]),
            };
            assert_eq!(files(&d.catalog), in_use, "edited at {edited_ms}");
            assert_eq!(trash(&d.catalog), in_trash, "edited at {edited_ms}");
            assert_eq!(d.catalog.read(Versions(a)).unwrap().len(), 2);
        }
        // Deleted again, it is in the Trash again.
        if back {
            two.record_at(7_000, vec![Fact::FileTrashed { file: a }])
                .await;
            assert_eq!(trash(&two.catalog), [at(A, a)]);
        }
    }
}

#[tokio::test]
async fn a_file_edited_after_another_took_its_path_is_listed_beside_it() {
    let d = opened(Db::Memory, 1);
    for deleted in [true, false] {
        let (a, b) = (FileId::new(), FileId::new());
        let dir = format!("/l/{deleted}");
        let (at_a, at_b) = (format!("{dir}/a.txt"), format!("{dir}/b.txt"));
        d.record(added(a, &at_a)).await;
        d.record(added(b, &at_b)).await;
        if deleted {
            d.record(vec![Fact::FileTrashed { file: a }]).await;
        }
        d.record(vec![moved(b, &at_a)]).await;
        assert_eq!(trash(&d.catalog), [at(&at_a, a)]);
        d.record(vec![version(a, &at_a)]).await;
        assert_eq!(trash(&d.catalog), []);
        assert_eq!(file_at(&d.catalog, &at_a), Some(b));
        assert_eq!(
            file_at(&d.catalog, &format!("{dir}/a (conflict).txt")),
            Some(a)
        );
    }
}

/// As an Agent from before this left it: edited, but still in the Trash.
#[tokio::test]
async fn a_file_edited_while_in_the_trash_is_back_when_an_older_catalog_is_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let (a, b) = (FileId::new(), FileId::new());
    let d = opened(Db::File(path.clone()), 1);
    d.record(added(a, A)).await;
    d.record(added(b, B)).await;
    d.record_at(2_000, vec![Fact::FileTrashed { file: a }])
        .await;
    d.record(vec![Fact::FileTrashed { file: b }]).await;
    d.record_at(3_000, vec![version(a, A)]).await;
    drop(d);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("DELETE FROM trash WHERE file = ?1", [a.0.as_slice()])
        .unwrap();
    db.execute(
        "INSERT INTO trash (file, trashed_ms) VALUES (?1, 2000)",
        [a.0.as_slice()],
    )
    .unwrap();
    db.execute_batch("PRAGMA user_version = 0").unwrap();
    drop(db);

    let d = opened(Db::File(path), 1);
    assert_eq!(files(&d.catalog), [at(A, a)]);
    assert_eq!(trash(&d.catalog), [at(B, b)]);
    assert_eq!(d.catalog.read(Versions(a)).unwrap().len(), 2);
}
