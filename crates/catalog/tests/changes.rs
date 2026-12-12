use std::sync::Arc;
use std::time::Duration;

use fridrive_catalog::{Catalog, Changes, Db, DeviceKey, Fact, LibraryId, Origin, SystemClock};

const LIBRARY: LibraryId = LibraryId([3; 16]);

fn catalog() -> Catalog {
    let key = DeviceKey::from_bytes(&[7; 32]);
    Catalog::open(Db::Memory, LIBRARY, key, Arc::new(SystemClock)).unwrap()
}

/// Whether `changes` wakes within a short wait.
async fn wakes(changes: &mut Changes) -> bool {
    tokio::time::timeout(Duration::from_millis(50), changes.next())
        .await
        .is_ok_and(|open| open)
}

#[tokio::test]
async fn writes_wake_a_listener_once_however_many_were_made() {
    let catalog = catalog();
    let mut changes = catalog.changes();
    assert!(!wakes(&mut changes).await, "nothing was written yet");

    for min_copies in 1..=3 {
        catalog
            .record(
                Origin::User,
                vec![Fact::RuleSet {
                    min_copies,
                    media: 1,
                    offsite: 0,
                }],
            )
            .await
            .unwrap();
    }
    assert!(wakes(&mut changes).await);
    assert!(!wakes(&mut changes).await, "the writes were coalesced");
}

#[tokio::test]
async fn a_refused_write_wakes_no_one() {
    let catalog = catalog();
    let mut changes = catalog.changes();
    catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 0,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap_err();
    assert!(!wakes(&mut changes).await);
}
