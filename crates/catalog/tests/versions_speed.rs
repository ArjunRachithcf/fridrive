//! Reading a File's Versions takes about as long in a large Library as in
//! a small one (#86): `fri files` reads them once per File.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileAt, FileId, LibraryId, Origin, Summary, VersionId,
    Versions,
};

const LIBRARY: LibraryId = LibraryId([6; 16]);

struct Fixed;

impl Clock for Fixed {
    fn now_ms(&self) -> u64 {
        1_000
    }
}

fn open(db: Db) -> Catalog {
    Catalog::open(
        db,
        LIBRARY,
        DeviceKey::from_bytes(&[1; 32]),
        Arc::new(Fixed),
    )
    .unwrap()
}

fn path(i: usize) -> PathBuf {
    PathBuf::from(format!("/l/{i}"))
}

/// Records `files` Files with one Version each, in batches; returns them.
async fn library(catalog: &Catalog, files: usize) -> Vec<FileId> {
    let ids: Vec<FileId> = (0..files).map(|_| FileId::new()).collect();
    for (n, chunk) in ids.chunks(1_000).enumerate() {
        let facts = chunk
            .iter()
            .enumerate()
            .flat_map(|(i, &file)| {
                let path = path(n * 1_000 + i);
                [
                    Fact::FileAdded {
                        file,
                        path: path.clone(),
                    },
                    Fact::VersionAdded {
                        file,
                        version: VersionId::new(),
                        path,
                        content: vec![1],
                        size: 1,
                        modified_ms: 500,
                    },
                ]
            })
            .collect();
        catalog.record(Origin::User, facts).await.unwrap();
    }
    ids
}

/// Prints how long reading every File's Versions takes, as `fri files`
/// does: about 0.5 s at 9,218 Files in release, 21.6 s without the index.
/// Run with `cargo test --release -p fridrive-catalog --test versions_speed
/// -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a benchmark: the query plan test below catches a lost index"]
async fn benchmark_reading_every_files_versions() {
    let catalog = open(Db::Memory);
    let files = library(&catalog, 9_218).await;
    let start = Instant::now();
    for &file in &files {
        assert_eq!(catalog.read(Versions(file)).unwrap().len(), 1);
    }
    let took = start.elapsed();
    eprintln!("read the Versions of {} Files in {took:?}", files.len());
}

#[tokio::test]
async fn a_catalog_made_before_the_index_gets_it_and_keeps_its_versions() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    let files = library(&open(Db::File(db.clone())), 3).await;
    // As an older Agent made it: no index on a Version's File.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DROP INDEX versions_by_file")
        .unwrap();

    let catalog = open(Db::File(db.clone()));
    let plan: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "EXPLAIN QUERY PLAN SELECT id FROM versions WHERE file = ?1 ORDER BY seq",
            [files[0].0.as_slice()],
            |r| r.get(3),
        )
        .unwrap();
    assert!(plan.contains("versions_by_file"), "{plan}");
    let summary = catalog.read(Summary).unwrap();
    assert_eq!((summary.files, summary.versions), (3, 3));
    for (i, &file) in files.iter().enumerate() {
        assert_eq!(catalog.read(FileAt(path(i))).unwrap(), Some(file));
        assert_eq!(catalog.read(Versions(file)).unwrap().len(), 1);
    }
}
