//! Stores, the Library's Rule, and which Copies count toward it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    AllVersions, Catalog, Clock, Db, DeviceId, DeviceKey, Fact, FileId, HeldIn, LastCopies,
    LibraryId, LibraryRule, LostByAnother, LostIn, Origin, Placement, Placements, RecordedBy, Rule,
    StoreId, StoreKind, StoreRecord, Stores, VersionById, VersionId, VersionIds, Waiting,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_000
    }
}

fn catalog() -> Catalog {
    Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[7; 32]),
        Arc::new(FixedClock),
    )
    .unwrap()
}

const ME: DeviceId = DeviceId([1; 32]);

fn vault() -> StoreKind {
    StoreKind::Vault {
        device: ME,
        vault: [3; 16],
    }
}

fn disk(path: &str) -> StoreKind {
    StoreKind::LocalDisk {
        device: ME,
        path: PathBuf::from(path),
    }
}

/// A disk Store the Device of `catalog` reaches, so it records the
/// Catalog Copies it puts there (`Fact::CopiesMapped`).
fn own_disk(_catalog: &Catalog, path: &str) -> StoreKind {
    StoreKind::LocalDisk {
        device: DeviceKey::from_bytes(&[7; 32]).device(),
        path: PathBuf::from(path),
    }
}

async fn record(catalog: &Catalog, facts: Vec<Fact>) -> fridrive_catalog::Result<()> {
    catalog.record(Origin::User, facts).await.map(drop)
}

/// A File with one Version, as a watched folder records it.
async fn file_with_a_version(catalog: &Catalog, path: &str) -> (FileId, VersionId) {
    let (file, version) = (FileId::new(), VersionId::new());
    record(
        catalog,
        vec![
            Fact::FileAdded {
                file,
                path: PathBuf::from(path),
            },
            Fact::VersionAdded {
                file,
                version,
                path: PathBuf::from(path),
                content: b"opaque".to_vec(),
                size: 6,
                modified_ms: 500,
            },
        ],
    )
    .await
    .unwrap();
    (file, version)
}

#[tokio::test]
async fn stores_are_listed_in_the_order_they_were_added() {
    let catalog = catalog();
    let (a, b) = (StoreId::new(), StoreId::new());
    record(
        &catalog,
        vec![
            Fact::StoreAdded {
                store: a,
                kind: vault(),
            },
            Fact::StoreAdded {
                store: b,
                kind: disk("/media/backup/./FriDrive/"),
            },
        ],
    )
    .await
    .unwrap();
    assert_eq!(
        catalog.read(Stores).unwrap(),
        vec![
            StoreRecord::new(a, vault()),
            StoreRecord::new(b, disk("/media/backup/FriDrive")),
        ]
    );
}

#[tokio::test]
async fn a_store_is_recorded_once() {
    let catalog = catalog();
    let store = StoreId::new();
    let added = Fact::StoreAdded {
        store,
        kind: disk("/media/backup"),
    };
    record(&catalog, vec![added.clone()]).await.unwrap();
    record(&catalog, vec![added]).await.unwrap();
    assert_eq!(catalog.read(Stores).unwrap().len(), 1);

    // Its id with another kind, or the same folder under another id.
    let changed = Fact::StoreAdded {
        store,
        kind: disk("/media/other"),
    };
    assert!(record(&catalog, vec![changed]).await.is_err());
    let twin = Fact::StoreAdded {
        store: StoreId::new(),
        kind: disk("/media/backup/"),
    };
    let err = record(&catalog, vec![twin]).await.unwrap_err().to_string();
    assert!(err.contains("already recorded"), "{err}");

    // One Vault per Device.
    let vaults = |n| {
        (0..n)
            .map(|_| Fact::StoreAdded {
                store: StoreId::new(),
                kind: vault(),
            })
            .collect()
    };
    record(&catalog, vaults(1)).await.unwrap();
    assert!(record(&catalog, vaults(1)).await.is_err());
    assert_eq!(catalog.read(Stores).unwrap().len(), 2);
}

#[tokio::test]
async fn a_local_disk_store_needs_an_absolute_path() {
    let catalog = catalog();
    let relative = Fact::StoreAdded {
        store: StoreId::new(),
        kind: disk("backup"),
    };
    assert!(record(&catalog, vec![relative]).await.is_err());
}

#[tokio::test]
async fn the_rule_is_set_and_replaced() {
    let catalog = catalog();
    assert_eq!(catalog.read(LibraryRule).unwrap(), None);
    record(
        &catalog,
        vec![Fact::RuleSet {
            min_copies: 2,
            media: 1,
            offsite: 0,
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        catalog.read(LibraryRule).unwrap(),
        Some(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0
        })
    );
    record(
        &catalog,
        vec![Fact::RuleSet {
            min_copies: 3,
            media: 1,
            offsite: 0,
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        catalog.read(LibraryRule).unwrap(),
        Some(Rule {
            min_copies: 3,
            media: 1,
            offsite: 0
        })
    );
    assert!(
        record(
            &catalog,
            vec![Fact::RuleSet {
                min_copies: 0,
                media: 1,
                offsite: 0
            }]
        )
        .await
        .is_err()
    );
    assert_eq!(
        catalog.read(LibraryRule).unwrap(),
        Some(Rule {
            min_copies: 3,
            media: 1,
            offsite: 0
        })
    );
}

#[tokio::test]
async fn only_copies_in_a_store_count_toward_the_rule() {
    let catalog = catalog();
    let (vault_store, disk_store) = (StoreId::new(), StoreId::new());
    record(
        &catalog,
        vec![
            Fact::StoreAdded {
                store: vault_store,
                kind: vault(),
            },
            Fact::StoreAdded {
                store: disk_store,
                kind: own_disk(&catalog, "/media/backup"),
            },
            Fact::RuleSet {
                min_copies: 2,
                media: 1,
                offsite: 0,
            },
        ],
    )
    .await
    .unwrap();
    // The File's original sits in a watched folder, a Source: no Copy.
    let (file, version) = file_with_a_version(&catalog, "/home/me/tax.pdf").await;
    let rule = catalog.read(LibraryRule).unwrap().unwrap();
    let placement = || catalog.read(Placements).unwrap().remove(0);
    assert_eq!(
        placement(),
        Placement {
            file,
            version,
            stores: vec![],
            unmapped: vec![],
        }
    );
    assert_eq!(
        rule.missing(&placement(), &catalog.read(Stores).unwrap()),
        2
    );

    let copy = |store| Fact::CopyAdded { version, store };
    record(&catalog, vec![copy(vault_store)]).await.unwrap();
    assert_eq!(
        rule.missing(&placement(), &catalog.read(Stores).unwrap()),
        1
    );
    // The same Copy recorded again is still one Copy.
    record(&catalog, vec![copy(vault_store)]).await.unwrap();
    assert_eq!(
        rule.missing(&placement(), &catalog.read(Stores).unwrap()),
        1
    );

    // Not before the disk holds the Catalog Copy that reads it (#197).
    record(&catalog, vec![copy(disk_store)]).await.unwrap();
    assert_eq!(placement().stores, vec![vault_store]);
    assert_eq!(placement().unmapped, vec![disk_store]);
    assert_eq!(
        rule.missing(&placement(), &catalog.read(Stores).unwrap()),
        1
    );

    map_waiting(&catalog).await;
    assert_eq!(placement().stores, vec![vault_store, disk_store]);
    assert!(placement().unmapped.is_empty());
    assert_eq!(
        rule.missing(&placement(), &catalog.read(Stores).unwrap()),
        0
    );
}

#[tokio::test]
async fn a_copy_needs_a_known_version_and_store() {
    let catalog = catalog();
    let store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store,
            kind: vault(),
        }],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/a.txt").await;

    let unknown_store = Fact::CopyAdded {
        version,
        store: StoreId::new(),
    };
    assert!(record(&catalog, vec![unknown_store]).await.is_err());
    let unknown_version = Fact::CopyAdded {
        version: VersionId::new(),
        store,
    };
    assert!(record(&catalog, vec![unknown_version]).await.is_err());
    assert!(catalog.read(Placements).unwrap()[0].stores.is_empty());
}

#[tokio::test]
async fn every_version_has_a_placement_in_the_order_recorded() {
    let catalog = catalog();
    let store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store,
            kind: vault(),
        }],
    )
    .await
    .unwrap();
    let (a, a1) = file_with_a_version(&catalog, "/home/me/a.txt").await;
    let (b, b1) = file_with_a_version(&catalog, "/home/me/b.txt").await;
    let a2 = VersionId::new();
    record(
        &catalog,
        vec![
            Fact::VersionAdded {
                file: a,
                version: a2,
                path: PathBuf::from("/home/me/a.txt"),
                content: b"newer".to_vec(),
                size: 5,
                modified_ms: 600,
            },
            Fact::CopyAdded { version: b1, store },
            // A File in the Trash keeps its Versions, so they still need Copies.
            Fact::FileTrashed { file: b },
        ],
    )
    .await
    .unwrap();

    let placements: Vec<_> = catalog
        .read(Placements)
        .unwrap()
        .into_iter()
        .map(|p| (p.file, p.version, p.stores))
        .collect();
    assert_eq!(
        placements,
        vec![(a, a1, vec![]), (b, b1, vec![store]), (a, a2, vec![])]
    );
}

#[tokio::test]
async fn a_moved_store_keeps_its_copies() {
    let catalog = catalog();
    let (store, other) = (StoreId::new(), StoreId::new());
    record(
        &catalog,
        vec![
            Fact::StoreAdded {
                store,
                kind: own_disk(&catalog, "/run/media/me/BACKUP"),
            },
            Fact::StoreAdded {
                store: other,
                kind: own_disk(&catalog, "/run/media/me/OTHER"),
            },
        ],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/a.txt").await;
    record(&catalog, vec![Fact::CopyAdded { version, store }])
        .await
        .unwrap();

    let moved = |path: &str| Fact::StoreMoved {
        store,
        path: PathBuf::from(path),
    };
    record(&catalog, vec![moved("/run/media/me/BACKUP1")])
        .await
        .unwrap();
    assert_eq!(
        catalog.read(Stores).unwrap()[0].kind,
        own_disk(&catalog, "/run/media/me/BACKUP1")
    );
    assert_eq!(catalog.read(Placements).unwrap()[0].unmapped, vec![store]);

    // A Device that does not reach a Store does not move it.
    let theirs = Fact::StoreAdded {
        store: StoreId::new(),
        kind: disk("/theirs"),
    };
    record(&catalog, vec![theirs.clone()]).await.unwrap();
    let Fact::StoreAdded { store: id, kind } = theirs else {
        unreachable!()
    };
    let path = PathBuf::from("/mine");
    record(&catalog, vec![Fact::StoreMoved { store: id, path }])
        .await
        .unwrap();
    let stores = catalog.read(Stores).unwrap();
    assert_eq!(stores.iter().find(|s| s.store == id).unwrap().kind, kind);

    // Not onto another Store's folder, and only a local disk moves.
    assert!(
        record(&catalog, vec![moved("/run/media/me/OTHER")])
            .await
            .is_err()
    );
    let vault_store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store: vault_store,
            kind: vault(),
        }],
    )
    .await
    .unwrap();
    let vault_moved = Fact::StoreMoved {
        store: vault_store,
        path: PathBuf::from("/elsewhere"),
    };
    assert!(record(&catalog, vec![vault_moved]).await.is_err());
}

#[tokio::test]
async fn a_store_reached_by_another_device_keeps_its_copies() {
    let catalog = catalog();
    let (store, theirs) = (StoreId::new(), StoreId::new());
    // The Device recording it: `catalog` signs with this key.
    let new = DeviceKey::from_bytes(&[7; 32]).device();
    record(
        &catalog,
        vec![
            Fact::StoreAdded {
                store,
                kind: disk("/run/media/me/BACKUP"),
            },
            Fact::StoreAdded {
                store: theirs,
                kind: StoreKind::LocalDisk {
                    device: new,
                    path: PathBuf::from("/mnt/backup"),
                },
            },
        ],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/a.txt").await;
    record(&catalog, vec![Fact::CopyAdded { version, store }])
        .await
        .unwrap();

    let reached = |path: &str| Fact::StoreReached {
        store,
        device: new,
        path: PathBuf::from(path),
    };
    // Only by the Device that reaches it.
    let for_another = Fact::StoreReached {
        store,
        device: ME,
        path: PathBuf::from("/media/backup"),
    };
    assert!(record(&catalog, vec![for_another]).await.is_err());
    // Not onto a folder that Device already has a Store in.
    assert!(
        record(&catalog, vec![reached("/mnt/backup")])
            .await
            .is_err()
    );
    record(&catalog, vec![reached("/media/backup")])
        .await
        .unwrap();
    assert_eq!(
        catalog.read(Stores).unwrap()[0].kind,
        StoreKind::LocalDisk {
            device: new,
            path: PathBuf::from("/media/backup")
        }
    );
    assert_eq!(catalog.read(Placements).unwrap()[0].unmapped, vec![store]);

    // Another Device takes it in the same way.
    let other = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[8; 32]),
        Arc::new(FixedClock),
    )
    .unwrap();
    let writer = DeviceKey::from_bytes(&[7; 32]).device();
    record(&other, vec![Fact::DeviceApproved { device: writer }])
        .await
        .unwrap();
    other
        .merge(catalog.ops_after(&Default::default()).unwrap())
        .await
        .unwrap();
    assert_eq!(other.read(Stores).unwrap(), catalog.read(Stores).unwrap());

    // Only a local disk is reached so.
    let vault_store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store: vault_store,
            kind: vault(),
        }],
    )
    .await
    .unwrap();
    let vault_reached = Fact::StoreReached {
        store: vault_store,
        device: new,
        path: PathBuf::from("/elsewhere"),
    };
    assert!(record(&catalog, vec![vault_reached]).await.is_err());
}

#[tokio::test]
async fn a_proton_store_reached_by_another_device_keeps_its_copies() {
    let catalog = catalog();
    let (store, theirs) = (StoreId::new(), StoreId::new());
    let new = DeviceKey::from_bytes(&[7; 32]).device();
    let proton = |device, folder: &str| StoreKind::Proton {
        device,
        folder: folder.to_owned(),
    };
    record(
        &catalog,
        vec![
            Fact::StoreAdded {
                store,
                kind: proton(ME, "/my-files/FriDrive"),
            },
            Fact::StoreAdded {
                store: theirs,
                kind: proton(new, "/my-files/Other"),
            },
        ],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/a.txt").await;
    record(&catalog, vec![Fact::CopyAdded { version, store }])
        .await
        .unwrap();

    let reached = |folder: &str| Fact::ProtonReached {
        store,
        device: new,
        folder: folder.to_owned(),
    };
    // Only by the Device that reaches it, and only a Proton Store.
    let for_another = Fact::ProtonReached {
        store,
        device: ME,
        folder: "/my-files/FriDrive".into(),
    };
    assert!(record(&catalog, vec![for_another]).await.is_err());
    let not_proton = Fact::StoreReached {
        store,
        device: new,
        path: PathBuf::from("/media/backup"),
    };
    assert!(record(&catalog, vec![not_proton]).await.is_err());
    // Not onto a folder that Device already has a Proton Store in.
    assert!(
        record(&catalog, vec![reached("/my-files/Other")])
            .await
            .is_err()
    );
    record(&catalog, vec![reached("/my-files/FriDrive")])
        .await
        .unwrap();
    let stores = catalog.read(Stores).unwrap();
    let reached_now = stores.iter().find(|s| s.store == store).unwrap();
    assert_eq!(reached_now.kind, proton(new, "/my-files/FriDrive"));
    assert_eq!(catalog.read(Placements).unwrap()[0].unmapped, vec![store]);

    // Another Device takes it in the same way.
    let other = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[8; 32]),
        Arc::new(FixedClock),
    )
    .unwrap();
    let writer = DeviceKey::from_bytes(&[7; 32]).device();
    record(&other, vec![Fact::DeviceApproved { device: writer }])
        .await
        .unwrap();
    other
        .merge(catalog.ops_after(&Default::default()).unwrap())
        .await
        .unwrap();
    assert_eq!(other.read(Stores).unwrap(), catalog.read(Stores).unwrap());
}

#[tokio::test]
async fn a_vault_made_again_holds_none_of_the_old_copies() {
    let catalog = catalog();
    let store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store,
            kind: vault(),
        }],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/a.txt").await;
    record(&catalog, vec![Fact::CopyAdded { version, store }])
        .await
        .unwrap();

    record(
        &catalog,
        vec![Fact::VaultReplaced {
            store,
            vault: [4; 16],
        }],
    )
    .await
    .unwrap();
    assert!(catalog.read(Placements).unwrap()[0].stores.is_empty());
    assert_eq!(
        catalog.read(Stores).unwrap()[0].kind,
        StoreKind::Vault {
            device: ME,
            vault: [4; 16]
        }
    );
}

#[tokio::test]
async fn a_lost_copy_no_longer_counts() {
    let catalog = catalog();
    let (vault_store, disk_store) = (StoreId::new(), StoreId::new());
    record(
        &catalog,
        vec![
            Fact::StoreAdded {
                store: vault_store,
                kind: vault(),
            },
            Fact::StoreAdded {
                store: disk_store,
                kind: own_disk(&catalog, "/media/backup"),
            },
            Fact::RuleSet {
                min_copies: 2,
                media: 1,
                offsite: 0,
            },
        ],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/tax.pdf").await;
    let copy = |store| Fact::CopyAdded { version, store };
    record(&catalog, vec![copy(vault_store), copy(disk_store)])
        .await
        .unwrap();
    map_waiting(&catalog).await;

    let lost = Fact::CopyLost {
        version,
        store: disk_store,
    };
    record(&catalog, vec![lost.clone()]).await.unwrap();
    let placement = catalog.read(Placements).unwrap().remove(0);
    assert_eq!(placement.stores, vec![vault_store]);
    let rule = catalog.read(LibraryRule).unwrap().unwrap();
    assert_eq!(rule.missing(&placement, &catalog.read(Stores).unwrap()), 1);

    // Lost again changes nothing; an unknown Version is an error.
    record(&catalog, vec![lost]).await.unwrap();
    let unknown = Fact::CopyLost {
        version: VersionId::new(),
        store: disk_store,
    };
    assert!(record(&catalog, vec![unknown]).await.is_err());
    assert_eq!(
        catalog.read(Placements).unwrap()[0].stores,
        vec![vault_store]
    );

    // Copied again, it counts again once its Catalog Copy is there.
    record(&catalog, vec![copy(disk_store)]).await.unwrap();
    assert_eq!(
        catalog.read(Placements).unwrap()[0].unmapped,
        vec![disk_store]
    );
    map_waiting(&catalog).await;
    assert_eq!(
        catalog.read(Placements).unwrap()[0].stores,
        vec![vault_store, disk_store]
    );
}

#[tokio::test]
async fn a_vault_copy_another_device_recorded_lost_is_told_apart_until_recorded_again() {
    // The Vault's own Device holds a Copy in it.
    let catalog = catalog();
    let own = DeviceKey::from_bytes(&[7; 32]).device();
    let vault_store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store: vault_store,
            kind: StoreKind::Vault {
                device: own,
                vault: [3; 16],
            },
        }],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/a.txt").await;
    let copy = Fact::CopyAdded {
        version,
        store: vault_store,
    };
    record(&catalog, vec![copy.clone()]).await.unwrap();
    let lost_by_another = |catalog: &Catalog, device| {
        (catalog.read(LostByAnother {
            store: vault_store,
            device,
        }))
        .unwrap()
    };
    assert!(lost_by_another(&catalog, own).is_empty());

    // Another Device, as a recovered one taking every other as lost,
    // records it lost.
    let other = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[8; 32]),
        Arc::new(FixedClock),
    )
    .unwrap();
    let them = DeviceKey::from_bytes(&[8; 32]).device();
    record(&other, vec![Fact::DeviceApproved { device: own }])
        .await
        .unwrap();
    (other.merge(catalog.ops_after(&Default::default()).unwrap()))
        .await
        .unwrap();
    record(
        &other,
        vec![Fact::CopyLost {
            version,
            store: vault_store,
        }],
    )
    .await
    .unwrap();
    // Its own loss, to the Device that recorded it.
    assert!(lost_by_another(&other, them).is_empty());

    // Taken in by the Vault's Device, it is told apart from one of its own.
    record(&catalog, vec![Fact::DeviceApproved { device: them }])
        .await
        .unwrap();
    (catalog.merge(other.ops_after(&Default::default()).unwrap()))
        .await
        .unwrap();
    assert!(catalog.read(Placements).unwrap()[0].stores.is_empty());
    assert_eq!(lost_by_another(&catalog, own), [version]);

    // Recorded again by the Vault's Device, it counts again on both.
    record(&catalog, vec![copy]).await.unwrap();
    assert!(lost_by_another(&catalog, own).is_empty());
    (other.merge(catalog.ops_after(&Default::default()).unwrap()))
        .await
        .unwrap();
    for catalog in [&catalog, &other] {
        assert_eq!(catalog.read(Placements).unwrap()[0].stores, [vault_store]);
    }

    // A loss the Vault's Device records itself is its own.
    record(
        &catalog,
        vec![Fact::CopyLost {
            version,
            store: vault_store,
        }],
    )
    .await
    .unwrap();
    assert!(lost_by_another(&catalog, own).is_empty());
}

/// The Vault's own Device let its Copy go before it heard that another had
/// taken it as lost, first by the clock: the loss is its own, from when it let
/// go, whichever Catalog hears of which first (#406).
#[tokio::test]
async fn a_copy_its_own_device_let_go_is_lost_by_its_word_though_another_took_it_as_lost_before() {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let open = |n| {
        let key = DeviceKey::from_bytes(&[n; 32]);
        Catalog::open(Db::Memory, LIBRARY, key, clock.clone()).unwrap()
    };
    let (vault, other) = (open(7), open(8));
    let [own, them] = [7, 8].map(|n| DeviceKey::from_bytes(&[n; 32]).device());
    let store = StoreId::new();
    let kind = StoreKind::Vault {
        device: own,
        vault: [3; 16],
    };
    let facts = vec![
        Fact::DeviceApproved { device: them },
        Fact::StoreAdded { store, kind },
    ];
    record(&vault, facts).await.unwrap();
    let (_, version) = file_with_a_version(&vault, "/home/me/a.txt").await;
    record(&vault, vec![Fact::CopyAdded { version, store }])
        .await
        .unwrap();
    let approved = vec![Fact::DeviceApproved { device: own }];
    record(&other, approved).await.unwrap();
    let hear = async |to: &Catalog, from: &Catalog| {
        let all = from.ops_after(&Default::default()).unwrap();
        to.merge(all).await.unwrap();
    };
    hear(&other, &vault).await;

    let lost = Fact::CopyLost { version, store };
    clock.0.store(2_000, Ordering::SeqCst);
    record(&other, vec![lost.clone()]).await.unwrap();
    clock.0.store(5_000, Ordering::SeqCst);
    record(&vault, vec![lost]).await.unwrap();
    hear(&vault, &other).await;
    hear(&other, &vault).await;
    for catalog in [&vault, &other] {
        let device = own;
        let by_another = catalog.read(LostByAnother { store, device }).unwrap();
        assert!(by_another.is_empty());
        let versions = vec![version];
        let since = catalog.read(LostIn { store, versions }).unwrap();
        assert_eq!(since[&version], 5_000);
    }
}

#[tokio::test]
async fn a_catalog_made_before_it_kept_who_recorded_a_copy_lost_finds_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let open = || {
        Catalog::open(
            Db::File(path.clone()),
            LIBRARY,
            DeviceKey::from_bytes(&[7; 32]),
            Arc::new(FixedClock),
        )
        .unwrap()
    };
    let own = DeviceKey::from_bytes(&[7; 32]).device();
    let them = DeviceKey::from_bytes(&[8; 32]).device();
    let catalog = open();
    let vault_store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store: vault_store,
            kind: StoreKind::Vault {
                device: own,
                vault: [3; 16],
            },
        }],
    )
    .await
    .unwrap();
    let (_, version) = file_with_a_version(&catalog, "/home/me/a.txt").await;
    let other = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[8; 32]),
        Arc::new(FixedClock),
    )
    .unwrap();
    record(&other, vec![Fact::DeviceApproved { device: own }])
        .await
        .unwrap();
    (other.merge(catalog.ops_after(&Default::default()).unwrap()))
        .await
        .unwrap();
    record(
        &other,
        vec![Fact::CopyLost {
            version,
            store: vault_store,
        }],
    )
    .await
    .unwrap();
    record(&catalog, vec![Fact::DeviceApproved { device: them }])
        .await
        .unwrap();
    (catalog.merge(other.ops_after(&Default::default()).unwrap()))
        .await
        .unwrap();
    drop(catalog);
    // As a Catalog made before it kept who last changed a Copy.
    // Nor who recorded a Version (#267).
    let db = rusqlite::Connection::open(&path).unwrap();
    // Nor did it keep what is out of reach.
    for n in 0..9 {
        db.execute_batch(&format!("DROP TRIGGER out_of_reach_{n}"))
            .unwrap();
    }
    db.execute_batch("DROP TABLE out_of_reach").unwrap();
    db.execute("DROP INDEX versions_by_time", []).unwrap();
    for table in ["copies", "versions"] {
        db.execute(&format!("ALTER TABLE {table} DROP COLUMN recorded_by"), [])
            .unwrap();
    }
    drop(db);

    let again = open();
    let lost = again.read(LostByAnother {
        store: vault_store,
        device: own,
    });
    assert_eq!(lost.unwrap(), [version]);
    let recorded = again.read(VersionById(version)).unwrap().unwrap();
    assert_eq!(recorded.recorded_by, Some(own));
}

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn each_store_tells_when_it_last_had_a_copy_put_in_it() {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let catalog = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[7; 32]),
        clock.clone(),
    )
    .unwrap();
    let (vault_store, disk_store, empty) = (StoreId::new(), StoreId::new(), StoreId::new());
    record(
        &catalog,
        vec![
            Fact::StoreAdded {
                store: vault_store,
                kind: vault(),
            },
            Fact::StoreAdded {
                store: disk_store,
                kind: disk("/mnt/disk"),
            },
            Fact::StoreAdded {
                store: empty,
                kind: disk("/mnt/empty"),
            },
        ],
    )
    .await
    .unwrap();
    let (_, first) = file_with_a_version(&catalog, "/w/a").await;
    let (_, second) = file_with_a_version(&catalog, "/w/b").await;
    let copy = |version, store| Fact::CopyAdded { version, store };
    record(
        &catalog,
        vec![copy(first, vault_store), copy(first, disk_store)],
    )
    .await
    .unwrap();
    clock.0.store(2_000, Ordering::SeqCst);
    record(&catalog, vec![copy(second, vault_store)])
        .await
        .unwrap();
    // Recorded again, it was not put again.
    clock.0.store(3_000, Ordering::SeqCst);
    record(&catalog, vec![copy(first, disk_store)])
        .await
        .unwrap();
    assert_eq!(
        catalog.read(LastCopies).unwrap(),
        HashMap::from([(vault_store, 2_000), (disk_store, 1_000)])
    );

    // A Copy lost no longer counts; one put back does, from then.
    record(
        &catalog,
        vec![Fact::CopyLost {
            version: first,
            store: disk_store,
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        catalog.read(LastCopies).unwrap(),
        HashMap::from([(vault_store, 2_000)])
    );
    clock.0.store(4_000, Ordering::SeqCst);
    record(&catalog, vec![copy(first, disk_store)])
        .await
        .unwrap();
    assert_eq!(catalog.read(LastCopies).unwrap()[&disk_store], 4_000);
}

#[tokio::test]
async fn every_version_is_read_a_page_at_a_time_and_its_id_at_once() {
    let catalog = catalog();
    let mut made = Vec::new();
    for i in 0..7 {
        made.push(file_with_a_version(&catalog, &format!("/l/{i}")).await.1);
    }
    let mut read = Vec::new();
    let mut after = None;
    loop {
        let page = catalog.read(AllVersions { after, limit: 3 }).unwrap();
        assert!(page.len() <= 3);
        read.extend(page.iter().map(|v| v.version));
        if page.len() < 3 {
            break;
        }
        after = page.last().map(|v| v.version);
    }
    let mut expected = made.clone();
    expected.sort_by_key(|v| v.0);
    assert_eq!(read, expected);
    assert_eq!(
        catalog.read(VersionIds).unwrap(),
        made.iter().copied().collect::<HashSet<_>>()
    );
}

#[tokio::test]
async fn held_in_tells_which_versions_a_store_holds_a_copy_of() {
    let catalog = catalog();
    let store = StoreId::new();
    record(
        &catalog,
        vec![Fact::StoreAdded {
            store,
            kind: vault(),
        }],
    )
    .await
    .unwrap();
    let (_, kept) = file_with_a_version(&catalog, "/a").await;
    let (_, lost) = file_with_a_version(&catalog, "/b").await;
    let (_, never) = file_with_a_version(&catalog, "/c").await;
    let copy = |version| Fact::CopyAdded { version, store };
    record(&catalog, vec![copy(kept), copy(lost)])
        .await
        .unwrap();
    record(
        &catalog,
        vec![Fact::CopyLost {
            version: lost,
            store,
        }],
    )
    .await
    .unwrap();
    let held = (catalog.read(HeldIn {
        store,
        versions: vec![kept, lost, never, VersionId::new()],
    }))
    .unwrap();
    assert_eq!(held, HashSet::from([kept]));
}

/// A Copy recorded lost and there again in one go, as when no Catalog Copy
/// in its Store that reads explains it any more, waits as a new one does, on
/// every Device, and is this Device's to explain from then on.
#[tokio::test]
async fn a_counted_copy_recorded_lost_and_there_again_waits_on_every_device() {
    let open = |n| {
        let key = DeviceKey::from_bytes(&[n; 32]);
        (
            key.device(),
            Catalog::open(Db::Memory, LIBRARY, key, Arc::new(FixedClock)).unwrap(),
        )
    };
    let ((lost, theirs), (device, catalog)) = (open(1), open(2));
    let sync = async |from: &Catalog, to: &Catalog| {
        let ops = from.ops_after(&to.frontier().unwrap()).unwrap();
        to.merge(ops).await.unwrap();
    };
    let approved = || {
        let approve = |device| Fact::DeviceApproved { device };
        vec![approve(lost), approve(device)]
    };
    record(&theirs, approved()).await.unwrap();
    record(&catalog, approved()).await.unwrap();
    let (_, version) = file_with_a_version(&theirs, "/home/u/tax.pdf").await;
    let store = StoreId::new();
    let path = PathBuf::from("/media/backup");
    let kind = StoreKind::LocalDisk {
        device: lost,
        path: path.clone(),
    };
    let there = Fact::CopyAdded { version, store };
    record(
        &theirs,
        vec![Fact::StoreAdded { store, kind }, there.clone()],
    )
    .await
    .unwrap();
    map_waiting(&theirs).await;
    sync(&theirs, &catalog).await;
    let reached = Fact::StoreReached {
        store,
        device,
        path,
    };
    record(&catalog, vec![reached]).await.unwrap();
    let placed = |c: &Catalog| {
        let [p] = &c.read(Placements).unwrap()[..] else {
            panic!("not one Version")
        };
        (p.stores.len(), p.unmapped.len())
    };
    let by = |device, held| {
        catalog
            .read(RecordedBy {
                store,
                device,
                held,
            })
            .unwrap()
    };
    assert_eq!(placed(&catalog), (1, 0));
    assert_eq!(
        (by(lost, true), by(device, true)),
        ([version].into(), HashSet::new())
    );

    let gone = Fact::CopyLost { version, store };
    record(&catalog, vec![gone, there]).await.unwrap();
    sync(&catalog, &theirs).await;
    for c in [&catalog, &theirs] {
        assert_eq!(placed(c), (0, 1));
    }
    assert_eq!(
        (by(lost, true), by(device, true)),
        (HashSet::new(), [version].into())
    );

    // Once a Catalog Copy there reads it again it counts, on every Device.
    map_waiting(&catalog).await;
    sync(&catalog, &theirs).await;
    for c in [&catalog, &theirs] {
        assert_eq!(placed(c), (1, 0));
    }

    // Lost for good, it is by the word of the Device that says so.
    let gone = Fact::CopyLost { version, store };
    record(&catalog, vec![gone]).await.unwrap();
    assert_eq!(by(device, true), HashSet::new());
    assert_eq!(
        (by(lost, false), by(device, false)),
        (HashSet::new(), [version].into())
    );
}

/// Records that every Copy waiting in `catalog` holds its Catalog Copy
/// (#197), as the Device reaching their Stores does after a put.
async fn map_waiting(catalog: &Catalog) {
    let mut by_store: Vec<(StoreId, Vec<(VersionId, u64)>)> = Vec::new();
    for w in catalog.read(Waiting).unwrap() {
        match by_store.iter_mut().find(|(s, _)| *s == w.store) {
            Some((_, copies)) => copies.push((w.version, w.recorded_ms)),
            None => by_store.push((w.store, vec![(w.version, w.recorded_ms)])),
        }
    }
    let facts = (by_store.into_iter())
        .map(|(store, copies)| Fact::CopiesMapped { store, copies })
        .collect();
    catalog.record(Origin::User, facts).await.unwrap();
}
