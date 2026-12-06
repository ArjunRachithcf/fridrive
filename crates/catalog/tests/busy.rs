//! A Catalog shares its file with other connections to it (a test, a
//! tool reading it): their reads, and their opening it, never make its
//! writes fail as locked, nor change what it holds.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Devices, Fact, LibraryId, Origin, Placements, SystemClock,
};

const LIBRARY: LibraryId = LibraryId([5; 16]);

fn open(path: &std::path::Path) -> Catalog {
    open_as(path, 1)
}

fn open_as(path: &std::path::Path, key: u8) -> Catalog {
    Catalog::open(
        Db::File(path.to_path_buf()),
        LIBRARY,
        DeviceKey::from_bytes(&[key; 32]),
        Arc::new(SystemClock),
    )
    .unwrap()
}

#[tokio::test]
async fn writes_are_never_refused_as_locked_while_another_connection_opens_and_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let catalog = open(&path);

    let stop = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (path, stop) = (path.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let other = open(&path);
                    other.read(Placements).unwrap();
                }
            })
        })
        .collect();

    let mut refused = Vec::new();
    for n in 0..300u32 {
        let mut key = [9; 32];
        key[..4].copy_from_slice(&n.to_le_bytes());
        let device = DeviceKey::from_bytes(&key).device();
        let facts = vec![Fact::DeviceApproved { device }];
        if let Err(e) = catalog.record(Origin::User, facts).await {
            refused.push(e.to_string());
        }
    }
    stop.store(true, Ordering::SeqCst);
    for reader in readers {
        reader.join().unwrap();
    }
    assert!(
        refused.is_empty(),
        "{} refused: {:?}",
        refused.len(),
        &refused[..refused.len().min(3)]
    );
}

#[tokio::test]
async fn a_connection_opened_with_another_key_never_builds_the_tables_again_while_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let catalog = open(&path);

    // As a test or tool reads it: opened with a key of its own, whose
    // Device would not count this Device's changes.
    let stop = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (path, stop) = (path.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    open_as(&path, 0).read(Devices).unwrap();
                }
            })
        })
        .collect();

    for n in 0..300u32 {
        let mut key = [9; 32];
        key[..4].copy_from_slice(&n.to_le_bytes());
        let device = DeviceKey::from_bytes(&key).device();
        let facts = vec![Fact::DeviceApproved { device }];
        catalog.record(Origin::User, facts).await.unwrap();
        let approved = catalog.read(Devices).unwrap().len();
        assert_eq!(approved, n as usize + 1, "approvals were lost");
    }
    stop.store(true, Ordering::SeqCst);
    for reader in readers {
        reader.join().unwrap();
    }
}
