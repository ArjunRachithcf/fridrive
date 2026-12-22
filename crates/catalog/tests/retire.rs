//! Retiring a Store that is gone for good (#140): it no longer counts, its
//! Copies are lost, and older Devices hold the change back.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileId, Job, JobId, JobKind, Jobs, KeptInVaults,
    LibraryId, MergeReport, OpBatch, Origin, Placements, RetiredStores, StoreId, StoreKind, Stores,
    VersionId, Waiting,
};

/// A Copy kept in a Vault as a last resort is released once the Rule is
/// met without it (`fridrive_planner::released`), counting the Copies in
/// `Placements`. A retired Store's Copy is never among them, even one
/// recorded after the retirement, so it never lets a kept Copy go; the
/// kept Copy stays kept.
#[tokio::test]
async fn a_retired_stores_copy_never_counts_toward_releasing_a_kept_copy() {
    let a = device(1);
    let s = setup(&a).await;
    // The Version's Copy in this Vault is lost, then kept again by a Copy
    // Job into it, as a last resort.
    record(
        &a,
        vec![
            Fact::CopyLost {
                version: s.version,
                store: s.vault,
            },
            Fact::JobWanted {
                job: JobId::new(),
                kind: JobKind::Copy {
                    version: s.version,
                    store: s.vault,
                },
            },
        ],
    )
    .await
    .unwrap();
    let into_vault = |j: &Job| {
        j.kind
            == JobKind::Copy {
                version: s.version,
                store: s.vault,
            }
    };
    let lease = (a
        .catalog
        .claim(s.vault, into_vault, std::time::Duration::from_secs(60)))
    .await
    .unwrap()
    .unwrap();
    let kept_copy = Fact::CopyAdded {
        version: s.version,
        store: s.vault,
    };
    a.catalog.finish(lease, vec![kept_copy]).await.unwrap();
    let kept = vec![(s.version, s.vault)];
    assert_eq!(a.catalog.read(KeptInVaults).unwrap(), kept);
    assert_eq!(
        a.catalog.read(Placements).unwrap()[0].stores,
        vec![s.vault, s.disk]
    );

    // The disk is retired, and a Copy there arrives late.
    record(&a, vec![Fact::StoreRetired { store: s.disk }])
        .await
        .unwrap();
    let late = Fact::CopyAdded {
        version: s.version,
        store: s.disk,
    };
    record(&a, vec![late]).await.unwrap();
    assert_eq!(a.catalog.read(Placements).unwrap()[0].stores, vec![s.vault]);
    assert_eq!(a.catalog.read(KeptInVaults).unwrap(), kept);
    assert!(
        (a.catalog.read(Stores).unwrap().iter()).all(|r| r.store != s.disk),
        "a retired Store is no Store the Rule is counted against"
    );
}

const LIBRARY: LibraryId = LibraryId([3; 16]);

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
    let clock = Arc::new(ManualClock(AtomicU64::new(100_000 * u64::from(n))));
    let key = || DeviceKey::from_bytes(&[n; 32]);
    let catalog = Catalog::open(Db::Memory, LIBRARY, key(), clock.clone()).unwrap();
    Device {
        catalog,
        clock,
        key: key(),
    }
}

async fn record(device: &Device, facts: Vec<Fact>) -> fridrive_catalog::Result<()> {
    device.catalog.record(Origin::User, facts).await.map(drop)
}

async fn send(from: &Device, to: &Device) -> MergeReport {
    let batch = (from.catalog)
        .ops_after(&to.catalog.frontier().unwrap())
        .unwrap();
    to.catalog.merge(batch).await.unwrap()
}

/// A Device with a Vault, a disk Store and one Version held in both.
struct Setup {
    vault: StoreId,
    disk: StoreId,
    version: VersionId,
}

async fn setup(device: &Device) -> Setup {
    let (vault, disk) = (StoreId::new(), StoreId::new());
    let (file, version) = (FileId::new(), VersionId::new());
    let me = device.key.device();
    record(
        device,
        vec![
            Fact::DeviceApproved { device: me },
            Fact::StoreAdded {
                store: vault,
                kind: StoreKind::Vault {
                    device: me,
                    vault: [3; 16],
                },
            },
            Fact::StoreAdded {
                store: disk,
                kind: StoreKind::LocalDisk {
                    device: me,
                    path: PathBuf::from("/media/backup"),
                },
            },
            Fact::FileAdded {
                file,
                path: PathBuf::from("/home/me/tax.pdf"),
            },
            Fact::VersionAdded {
                file,
                version,
                path: PathBuf::from("/home/me/tax.pdf"),
                content: b"opaque".to_vec(),
                size: 6,
                modified_ms: 500,
            },
            Fact::CopyAdded {
                version,
                store: vault,
            },
            Fact::CopyAdded {
                version,
                store: disk,
            },
        ],
    )
    .await
    .unwrap();
    map_waiting(&device.catalog).await;
    Setup {
        vault,
        disk,
        version,
    }
}

#[tokio::test]
async fn a_retired_store_is_gone_and_its_copies_are_lost_for_good() {
    let a = device(1);
    let s = setup(&a).await;
    let job = JobId::new();
    record(
        &a,
        vec![Fact::JobWanted {
            job,
            kind: JobKind::Copy {
                version: s.version,
                store: s.disk,
            },
        }],
    )
    .await
    .unwrap();

    record(&a, vec![Fact::StoreRetired { store: s.disk }])
        .await
        .unwrap();

    let stores: Vec<StoreId> = (a.catalog.read(Stores).unwrap())
        .into_iter()
        .map(|s| s.store)
        .collect();
    assert_eq!(stores, vec![s.vault]);
    assert_eq!(a.catalog.read(RetiredStores).unwrap(), vec![s.disk]);
    assert_eq!(a.catalog.read(Placements).unwrap()[0].stores, vec![s.vault]);
    assert!(a.catalog.read(Jobs).unwrap().is_empty());

    // A Copy put there afterwards, as by a worker that was midway, does
    // not bring it back.
    let late = Fact::CopyAdded {
        version: s.version,
        store: s.disk,
    };
    record(&a, vec![late]).await.unwrap();
    assert_eq!(a.catalog.read(Placements).unwrap()[0].stores, vec![s.vault]);

    // Retired once; never a Vault, nor a Store the Catalog does not know.
    let again = record(&a, vec![Fact::StoreRetired { store: s.disk }]).await;
    assert!(again.unwrap_err().to_string().contains("retired"));
    let vault = record(&a, vec![Fact::StoreRetired { store: s.vault }]).await;
    assert!(vault.unwrap_err().to_string().contains("Vault"));
    let unknown = record(
        &a,
        vec![Fact::StoreRetired {
            store: StoreId::new(),
        }],
    )
    .await;
    assert!(unknown.is_err());
    // Nor is it reached anew; the place is added as a new Store instead.
    let moved = Fact::StoreMoved {
        store: s.disk,
        path: PathBuf::from("/media/other"),
    };
    assert!(record(&a, vec![moved]).await.is_err());
    let anew = StoreId::new();
    record(
        &a,
        vec![Fact::StoreAdded {
            store: anew,
            kind: StoreKind::LocalDisk {
                device: a.key.device(),
                path: PathBuf::from("/media/backup"),
            },
        }],
    )
    .await
    .unwrap();
    assert_eq!(a.catalog.read(Stores).unwrap().len(), 2);
}

#[tokio::test]
async fn a_retirement_and_a_copy_made_meanwhile_end_the_same_on_every_device() {
    let (a, b) = (device(1), device(2));
    let s = setup(&a).await;
    record(
        &b,
        vec![Fact::DeviceApproved {
            device: a.key.device(),
        }],
    )
    .await
    .unwrap();
    send(&a, &b).await;
    record(
        &a,
        vec![Fact::DeviceApproved {
            device: b.key.device(),
        }],
    )
    .await
    .unwrap();
    send(&a, &b).await;

    // B retires the disk; A, unaware, records a Copy lost and then found
    // again there, later by its clock.
    b.clock.0.store(300_000, Ordering::SeqCst);
    record(&b, vec![Fact::StoreRetired { store: s.disk }])
        .await
        .unwrap();
    a.clock.0.store(400_000, Ordering::SeqCst);
    let (lost, found) = (
        Fact::CopyLost {
            version: s.version,
            store: s.disk,
        },
        Fact::CopyAdded {
            version: s.version,
            store: s.disk,
        },
    );
    record(&a, vec![lost]).await.unwrap();
    record(&a, vec![found]).await.unwrap();

    assert!(send(&a, &b).await.held_back.is_empty());
    assert!(send(&b, &a).await.held_back.is_empty());
    for d in [&a, &b] {
        assert_eq!(d.catalog.read(Placements).unwrap()[0].stores, vec![s.vault]);
        assert_eq!(d.catalog.read(RetiredStores).unwrap(), vec![s.disk]);
    }
}

#[tokio::test]
async fn a_retirement_is_an_op_kind_of_its_own() {
    let a = device(1);
    let s = setup(&a).await;
    let before = a.catalog.frontier().unwrap();
    record(&a, vec![Fact::StoreRetired { store: s.disk }])
        .await
        .unwrap();
    let mut batch: OpBatch = a.catalog.ops_after(&before).unwrap();
    // The newest op is the retirement.
    batch.0.drain(..batch.0.len() - 1);
    // After the Device (32 bytes), its number, clock time and count, and
    // time (8, 8, 4 and 8), the body's length (8), then the body: a kind
    // no FriDrive before it knows, so it holds the op back as unreadable
    // (`log::decode`'s `unknown op kind`) instead of applying half of it.
    let bytes = batch.to_bytes();
    let at = 8 + 32 + 8 + 8 + 4 + 8;
    let len = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    let body = &bytes[at + 8..at + 8 + len];
    let mut expected = vec![21];
    expected.extend_from_slice(&s.disk.0);
    assert_eq!(body, expected);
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
