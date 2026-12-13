use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceDetail, DeviceDetails, DeviceId, DeviceKey, Fact, FileId, Frontier,
    LastHeard, LibraryId, Origin, Summary, SummaryOutput,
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

fn named(catalog: &Catalog, device: DeviceId) -> (Option<String>, Option<String>) {
    let details = catalog.read(DeviceDetails).unwrap();
    let detail = details.into_iter().find(|d| d.device == device).unwrap();
    (detail.name, detail.platform)
}

async fn level(a: &Catalog, b: &Catalog) {
    a.merge(b.ops_after(&a.frontier().unwrap()).unwrap())
        .await
        .unwrap();
    b.merge(a.ops_after(&b.frontier().unwrap()).unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_device_joining_names_itself_and_any_device_renames_it_the_newer_name_kept() {
    let (a, a_id, a_clock) = open_at(1, 1_000);
    let (b, b_id, b_clock) = open_at(2, 1_000);
    a.record(Origin::User, vec![Fact::DeviceApproved { device: a_id }])
        .await
        .unwrap();
    a.record(Origin::User, vec![Fact::DeviceApproved { device: b_id }])
        .await
        .unwrap();
    // B names itself before it learns it was approved, as a Device
    // joining does.
    b_clock.0.store(2_000, Ordering::SeqCst);
    b.record(
        Origin::User,
        vec![
            Fact::DeviceApproved { device: a_id },
            Fact::DeviceNamed {
                device: b_id,
                name: "Desk computer".into(),
            },
            Fact::DeviceRuns {
                device: b_id,
                platform: "linux".into(),
            },
        ],
    )
    .await
    .unwrap();
    level(&a, &b).await;
    for catalog in [&a, &b] {
        assert_eq!(
            catalog.read(DeviceDetails).unwrap(),
            vec![
                DeviceDetail {
                    device: a_id,
                    name: None,
                    platform: None,
                },
                DeviceDetail {
                    device: b_id,
                    name: Some("Desk computer".into()),
                    platform: Some("linux".into()),
                },
            ]
        );
    }

    // Both rename B unaware of each other: the newer by clock is kept on
    // both, whichever arrives first.
    a_clock.0.store(5_000, Ordering::SeqCst);
    a.record(
        Origin::User,
        vec![Fact::DeviceNamed {
            device: b_id,
            name: "Study".into(),
        }],
    )
    .await
    .unwrap();
    b_clock.0.store(4_000, Ordering::SeqCst);
    b.record(
        Origin::User,
        vec![Fact::DeviceNamed {
            device: b_id,
            name: "Office".into(),
        }],
    )
    .await
    .unwrap();
    level(&b, &a).await;
    for catalog in [&a, &b] {
        assert_eq!(
            named(catalog, b_id),
            (Some("Study".into()), Some("linux".into()))
        );
    }
}

#[tokio::test]
async fn only_a_device_itself_records_its_platform() {
    let (a, a_id, _) = open_at(1, 1_000);
    let b_id = DeviceKey::from_bytes(&[2; 32]).device();
    a.record(
        Origin::User,
        vec![
            Fact::DeviceApproved { device: a_id },
            Fact::DeviceApproved { device: b_id },
        ],
    )
    .await
    .unwrap();
    let theirs = Fact::DeviceRuns {
        device: b_id,
        platform: "macos".into(),
    };
    assert!(a.record(Origin::User, vec![theirs]).await.is_err());
    for platform in ["", "Mac OS", "linux\n", &"x".repeat(33)] {
        let fact = Fact::DeviceRuns {
            device: a_id,
            platform: platform.into(),
        };
        assert!(
            a.record(Origin::User, vec![fact]).await.is_err(),
            "{platform:?}"
        );
    }
    assert_eq!(named(&a, b_id), (None, None));
}

#[tokio::test]
async fn a_name_that_is_blank_padded_too_long_or_holds_a_line_break_is_refused() {
    let (a, a_id, _) = open_at(1, 1_000);
    a.record(Origin::User, vec![Fact::DeviceApproved { device: a_id }])
        .await
        .unwrap();
    let long = "n".repeat(65);
    for name in ["", "   ", " Laptop", "Lap\ntop", long.as_str()] {
        let fact = Fact::DeviceNamed {
            device: a_id,
            name: name.into(),
        };
        assert!(
            a.record(Origin::User, vec![fact]).await.is_err(),
            "{name:?}"
        );
    }
    let fact = Fact::DeviceNamed {
        device: a_id,
        name: "n".repeat(64),
    };
    a.record(Origin::User, vec![fact]).await.unwrap();
    assert_eq!(named(&a, a_id).0, Some("n".repeat(64)));
}

#[tokio::test]
async fn a_removed_device_is_named_no_more() {
    let (a, a_id, _) = open_at(1, 1_000);
    let b_id = DeviceKey::from_bytes(&[2; 32]).device();
    a.record(
        Origin::User,
        vec![
            Fact::DeviceApproved { device: a_id },
            Fact::DeviceApproved { device: b_id },
        ],
    )
    .await
    .unwrap();
    a.record(Origin::User, vec![Fact::DeviceRemoved { device: b_id }])
        .await
        .unwrap();
    let fact = Fact::DeviceNamed {
        device: b_id,
        name: "Old laptop".into(),
    };
    assert!(a.record(Origin::User, vec![fact]).await.is_err());
}
