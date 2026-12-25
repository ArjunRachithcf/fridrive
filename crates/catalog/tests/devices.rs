use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceDetail, DeviceDetails, DeviceId, DeviceKey, DeviceName, Fact, FileId,
    Frontier, LastHeard, LibraryId, Origin, Summary, SummaryOutput,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn catalog() -> (Catalog, DeviceKey) {
    let key = DeviceKey::from_bytes(&[7; 32]);
    let same = DeviceKey::from_bytes(&[7; 32]);
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    (
        Catalog::open(Db::Memory, LIBRARY, key, clock).unwrap(),
        same,
    )
}

#[test]
fn a_new_catalog_is_empty() {
    let (catalog, _) = catalog();
    assert_eq!(
        catalog.read(Summary).unwrap(),
        SummaryOutput {
            devices: 0,
            files: 0,
            trashed: 0,
            versions: 0
        }
    );
}

#[tokio::test]
async fn an_approved_device_is_counted_once() {
    let (catalog, key) = catalog();
    let fact = Fact::DeviceApproved {
        device: key.device(),
    };
    catalog
        .record(Origin::User, vec![fact.clone()])
        .await
        .unwrap();
    catalog.record(Origin::User, vec![fact]).await.unwrap();
    assert_eq!(catalog.read(Summary).unwrap().devices, 1);
}

#[tokio::test]
async fn records_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let clock: Arc<dyn Clock> = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let key = DeviceKey::from_bytes(&[1; 32]);
    let device = key.device();
    {
        let catalog = Catalog::open(Db::File(path.clone()), LIBRARY, key, clock.clone()).unwrap();
        catalog
            .record(Origin::User, vec![Fact::DeviceApproved { device }])
            .await
            .unwrap();
    }
    let catalog = Catalog::open(
        Db::File(path),
        LIBRARY,
        DeviceKey::from_bytes(&[1; 32]),
        clock,
    )
    .unwrap();
    assert_eq!(catalog.read(Summary).unwrap().devices, 1);
}

#[tokio::test]
async fn the_device_that_made_a_library_is_its_founder() {
    let open = |n: u8| {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
        let key = DeviceKey::from_bytes(&[n; 32]);
        (
            Catalog::open(Db::Memory, LIBRARY, key, clock).unwrap(),
            DeviceKey::from_bytes(&[n; 32]).device(),
        )
    };
    let ((made, founder), (joined, joiner)) = (open(1), open(2));
    made.record(Origin::User, vec![Fact::DeviceApproved { device: founder }])
        .await
        .unwrap();
    made.record(Origin::User, vec![Fact::DeviceApproved { device: joiner }])
        .await
        .unwrap();
    // A Device that joined approves the one that let it in first.
    joined
        .record(Origin::User, vec![Fact::DeviceApproved { device: founder }])
        .await
        .unwrap();
    joined
        .merge(made.ops_after(&Frontier::default()).unwrap())
        .await
        .unwrap();
    let all = joined.ops_after(&Frontier::default()).unwrap();
    assert_eq!(all.founders(LIBRARY), vec![founder]);
    // Only for the Library it was signed for.
    assert!(all.founders(LibraryId([4; 16])).is_empty());
}

#[tokio::test]
async fn a_device_is_last_heard_of_at_its_newest_change_by_any_path() {
    let open = |n: u8| {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
        let key = DeviceKey::from_bytes(&[n; 32]);
        let catalog = Catalog::open(Db::Memory, LIBRARY, key, clock.clone()).unwrap();
        (catalog, DeviceKey::from_bytes(&[n; 32]).device(), clock)
    };
    let (a, a_id, a_clock) = open(1);
    let (b, b_id, b_clock) = open(2);
    let (c, c_id, _) = open(3);
    a.record(Origin::User, vec![Fact::DeviceApproved { device: a_id }])
        .await
        .unwrap();
    a_clock.0.store(2_000, Ordering::SeqCst);
    for device in [b_id, c_id] {
        a.record(Origin::User, vec![Fact::DeviceApproved { device }])
            .await
            .unwrap();
    }
    // B and C join through A, approving it first, as a joined Device does.
    for joined in [&b, &c] {
        (joined.record(Origin::User, vec![Fact::DeviceApproved { device: a_id }]))
            .await
            .unwrap();
        joined
            .merge(a.ops_after(&Frontier::default()).unwrap())
            .await
            .unwrap();
    }
    // B changes something at 5,000 and syncs with A alone; C syncs with A
    // alone, so it hears of B's change only through A.
    b_clock.0.store(5_000, Ordering::SeqCst);
    let file = Fact::FileAdded {
        file: FileId::new(),
        path: "/notes.txt".into(),
    };
    b.record(Origin::User, vec![file]).await.unwrap();
    a.merge(b.ops_after(&a.frontier().unwrap()).unwrap())
        .await
        .unwrap();
    c.merge(a.ops_after(&c.frontier().unwrap()).unwrap())
        .await
        .unwrap();
    let heard = c.read(LastHeard).unwrap();
    assert_eq!(heard.get(&b_id), Some(&5_000));
    // C itself made no change yet: it was heard of when it was approved.
    assert_eq!(heard.get(&c_id), Some(&2_000));
    assert_eq!(heard.get(&a_id), Some(&2_000));

    // B's clock falls far behind, but a change it makes after hearing of
    // A's at 9,000 is heard of at 9,000 at least: not as long gone.
    a_clock.0.store(9_000, Ordering::SeqCst);
    let file = Fact::FileAdded {
        file: FileId::new(),
        path: "/later.txt".into(),
    };
    a.record(Origin::User, vec![file]).await.unwrap();
    b.merge(a.ops_after(&b.frontier().unwrap()).unwrap())
        .await
        .unwrap();
    b_clock.0.store(100, Ordering::SeqCst);
    let file = Fact::FileAdded {
        file: FileId::new(),
        path: "/behind.txt".into(),
    };
    b.record(Origin::User, vec![file]).await.unwrap();
    a.merge(b.ops_after(&a.frontier().unwrap()).unwrap())
        .await
        .unwrap();
    c.merge(a.ops_after(&c.frontier().unwrap()).unwrap())
        .await
        .unwrap();
    assert!(c.read(LastHeard).unwrap()[&b_id] >= 9_000);

    // A removed Device is not heard of at all.
    a.record(Origin::User, vec![Fact::DeviceRemoved { device: b_id }])
        .await
        .unwrap();
    c.merge(a.ops_after(&c.frontier().unwrap()).unwrap())
        .await
        .unwrap();
    assert!(!c.read(LastHeard).unwrap().contains_key(&b_id));
}

fn open_at(n: u8, ms: u64) -> (Catalog, DeviceId, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock(AtomicU64::new(ms)));
    let key = DeviceKey::from_bytes(&[n; 32]);
    let catalog = Catalog::open(Db::Memory, LIBRARY, key, clock.clone()).unwrap();
    (catalog, DeviceKey::from_bytes(&[n; 32]).device(), clock)
}

fn name_of(catalog: &Catalog, device: DeviceId) -> Option<String> {
    let details = catalog.read(DeviceDetails).unwrap();
    details
        .into_iter()
        .find(|d| d.device == device)
        .unwrap()
        .name
}

async fn send(from: &Catalog, to: &Catalog) {
    to.merge(from.ops_after(&to.frontier().unwrap()).unwrap())
        .await
        .unwrap();
}

fn named(device: DeviceId, name: &str) -> Fact {
    Fact::DeviceNamed {
        device,
        name: name.into(),
    }
}

#[tokio::test]
async fn a_device_named_before_its_approval_arrives_and_renamed_apart_keeps_the_newer_name() {
    let (a, a_id, a_clock) = open_at(1, 1_000);
    let (b, b_id, b_clock) = open_at(2, 1_000);
    let approve = |device| Fact::DeviceApproved { device };
    a.record(Origin::User, vec![approve(a_id), approve(b_id)])
        .await
        .unwrap();
    // B is named before it learns it was approved.
    b_clock.0.store(2_000, Ordering::SeqCst);
    b.record(
        Origin::User,
        vec![approve(a_id), named(b_id, "Desk computer")],
    )
    .await
    .unwrap();
    send(&a, &b).await;
    send(&b, &a).await;
    for catalog in [&a, &b] {
        assert_eq!(
            catalog.read(DeviceDetails).unwrap(),
            vec![
                DeviceDetail {
                    device: a_id,
                    name: None,
                },
                DeviceDetail {
                    device: b_id,
                    name: Some("Desk computer".into()),
                },
            ]
        );
    }

    // Both rename B unaware of each other: the newer by clock is kept on
    // both, whichever arrives first.
    a_clock.0.store(5_000, Ordering::SeqCst);
    a.record(Origin::User, vec![named(b_id, "Study")])
        .await
        .unwrap();
    b_clock.0.store(4_000, Ordering::SeqCst);
    b.record(Origin::User, vec![named(b_id, "Office")])
        .await
        .unwrap();
    send(&b, &a).await;
    send(&a, &b).await;
    for catalog in [&a, &b] {
        assert_eq!(name_of(catalog, b_id).as_deref(), Some("Study"));
    }

    // At the same clock time, both still keep the same one.
    a_clock.0.store(9_000, Ordering::SeqCst);
    b_clock.0.store(9_000, Ordering::SeqCst);
    a.record(Origin::User, vec![named(b_id, "Left")])
        .await
        .unwrap();
    b.record(Origin::User, vec![named(b_id, "Right")])
        .await
        .unwrap();
    send(&a, &b).await;
    send(&b, &a).await;
    assert_eq!(name_of(&a, b_id), name_of(&b, b_id));
    assert!(matches!(
        name_of(&a, b_id).as_deref(),
        Some("Left" | "Right")
    ));
}

#[tokio::test]
async fn a_name_that_is_blank_padded_too_long_or_holds_a_control_or_invisible_character_is_refused()
{
    let (a, a_id, _) = open_at(1, 1_000);
    a.record(Origin::User, vec![Fact::DeviceApproved { device: a_id }])
        .await
        .unwrap();
    let long = "n".repeat(65);
    for name in [
        "",
        "   ",
        " Laptop",
        "Lap\ntop",
        "esc\u{1b}[2J",
        "look\u{202e}alike",
        "zero\u{200b}width",
        long.as_str(),
    ] {
        let refused = a.record(Origin::User, vec![named(a_id, name)]).await;
        assert!(refused.is_err(), "{name:?}");
    }
    a.record(Origin::User, vec![named(a_id, &"n".repeat(64))])
        .await
        .unwrap();
    assert_eq!(name_of(&a, a_id), Some("n".repeat(64)));
}

/// What real names need is allowed: zero-width joiners in emoji sequences
/// and non-joiners in Persian, direction marks beside digits, and the tag
/// characters of a subdivision flag.
#[tokio::test]
async fn names_that_need_joiners_marks_or_tags_are_taken() {
    let (a, a_id, _) = open_at(1, 1_000);
    a.record(Origin::User, vec![Fact::DeviceApproved { device: a_id }])
        .await
        .unwrap();
    for name in [
        "👨\u{200d}💻 Work",
        "👩\u{200d}👩\u{200d}👧 Family iPad",
        "لپ\u{200c}تاپ",
        "מחשב\u{200f} 2",
        "🏴\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f} Laptop",
    ] {
        a.record(Origin::User, vec![named(a_id, name)])
            .await
            .unwrap_or_else(|e| panic!("{name:?}: {e:?}"));
        assert_eq!(name_of(&a, a_id).as_deref(), Some(name));
    }
}

#[tokio::test]
async fn a_removed_device_is_named_no_more_and_keeps_the_name_it_had() {
    let (a, a_id, _) = open_at(1, 1_000);
    let b_id = DeviceKey::from_bytes(&[2; 32]).device();
    a.record(
        Origin::User,
        vec![
            Fact::DeviceApproved { device: a_id },
            Fact::DeviceApproved { device: b_id },
            named(b_id, "Old laptop"),
        ],
    )
    .await
    .unwrap();
    a.record(Origin::User, vec![Fact::DeviceRemoved { device: b_id }])
        .await
        .unwrap();
    let again = a.record(Origin::User, vec![named(b_id, "Gone")]).await;
    assert!(again.is_err());
    assert_eq!(
        a.read(DeviceName(b_id)).unwrap().as_deref(),
        Some("Old laptop")
    );
}

/// A Catalog whose tables are built again from its log, as after a
/// migration or an older Agent's write, names its Devices as one that
/// took the same changes one by one.
#[tokio::test]
async fn a_catalog_built_again_names_devices_as_one_built_change_by_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let a_clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let open_a = || {
        let key = DeviceKey::from_bytes(&[1; 32]);
        Catalog::open(Db::File(path.clone()), LIBRARY, key, a_clock.clone()).unwrap()
    };
    let a = open_a();
    let a_id = DeviceKey::from_bytes(&[1; 32]).device();
    let (b, b_id, b_clock) = open_at(2, 1_000);
    let (c, c_id, c_clock) = open_at(3, 1_000);
    let approve = |device| Fact::DeviceApproved { device };
    a.record(
        Origin::User,
        vec![approve(a_id), approve(b_id), approve(c_id)],
    )
    .await
    .unwrap();
    for joined in [&b, &c] {
        joined
            .record(Origin::User, vec![approve(a_id)])
            .await
            .unwrap();
        send(&a, joined).await;
    }
    // B removes C; C, unaware, names A, and A takes that in first.
    b_clock.0.store(2_000, Ordering::SeqCst);
    b.record(Origin::User, vec![Fact::DeviceRemoved { device: c_id }])
        .await
        .unwrap();
    c_clock.0.store(3_000, Ordering::SeqCst);
    c.record(Origin::User, vec![named(a_id, "Taken over")])
        .await
        .unwrap();
    send(&c, &a).await;
    assert_eq!(name_of(&a, a_id).as_deref(), Some("Taken over"));

    // A's tables are built again from its log, then it hears of the
    // removal, which cuts C's naming off.
    drop(a);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM rewind_upto;").unwrap();
    drop(db);
    let a = open_a();
    send(&b, &a).await;
    assert_eq!(name_of(&a, a_id), None);

    let fresh = open_at(1, u64::MAX / 2).0;
    send(&a, &fresh).await;
    assert_eq!(
        fresh.read(DeviceDetails).unwrap(),
        a.read(DeviceDetails).unwrap()
    );
}
