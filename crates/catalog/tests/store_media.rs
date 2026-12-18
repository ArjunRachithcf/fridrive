//! A local-disk Store on its Device's own disk is a Device disk, as the
//! Vault is, so it adds no kind of media (#193, ADR 0022). Only the Device
//! that reaches it says so, and every Device then counts it alike.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileId, LibraryId, Media, MergeReport, OpBatch, Origin,
    Placements, Rule, StoreId, StoreKind, Stores, VersionId, Waiting,
};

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

/// Device 1 with its Vault and a disk Store, a Version held in both, and
/// Device 2, which holds all of it.
struct Setup {
    a: Device,
    b: Device,
    vault: StoreId,
    disk: StoreId,
}

async fn setup() -> Setup {
    let (a, b) = (device(1), device(2));
    let (vault, disk) = (StoreId::new(), StoreId::new());
    let (file, version) = (FileId::new(), VersionId::new());
    let (me, other) = (a.key.device(), b.key.device());
    let path = PathBuf::from("/home/me/tax.pdf");
    record(
        &a,
        vec![
            Fact::DeviceApproved { device: me },
            Fact::DeviceApproved { device: other },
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
                    path: PathBuf::from("/home/me/FriDrive-store"),
                },
            },
            Fact::FileAdded {
                file,
                path: path.clone(),
            },
            Fact::VersionAdded {
                file,
                version,
                path,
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
    map_waiting(&a.catalog).await;
    record(&b, vec![Fact::DeviceApproved { device: me }])
        .await
        .unwrap();
    send(&a, &b).await;
    Setup { a, b, vault, disk }
}

fn media(device: &Device) -> Vec<Media> {
    (device.catalog.read(Stores).unwrap().iter())
        .map(|s| s.media)
        .collect()
}

/// The Rule with media 2 and no offsite, as the Version held in the Vault
/// and the disk Store meets it or not on `device`.
fn short_of_media(device: &Device) -> u32 {
    let rule = Rule {
        min_copies: 2,
        media: 2,
        offsite: 0,
    };
    let stores = device.catalog.read(Stores).unwrap();
    let placement = device.catalog.read(Placements).unwrap().remove(0);
    rule.short(&placement, &stores).media
}

#[tokio::test]
async fn a_store_on_the_devices_own_disk_adds_no_kind_of_media_on_any_device() {
    let s = setup().await;
    // Recorded before, a local-disk Store counts as an external disk.
    for d in [&s.a, &s.b] {
        assert_eq!(media(d), [Media::DeviceDisk, Media::ExternalDisk]);
        assert_eq!(short_of_media(d), 0);
    }

    let own = Fact::StoreMedia {
        store: s.disk,
        media: Media::DeviceDisk,
    };
    record(&s.a, vec![own]).await.unwrap();
    send(&s.a, &s.b).await;

    for d in [&s.a, &s.b] {
        assert_eq!(media(d), [Media::DeviceDisk, Media::DeviceDisk]);
        assert_eq!(short_of_media(d), 1, "two Copies on one kind");
    }

    // Moved off the Device's own disk, it is an external disk again.
    s.a.clock.0.store(500_000, Ordering::SeqCst);
    let off = Fact::StoreMedia {
        store: s.disk,
        media: Media::ExternalDisk,
    };
    record(&s.a, vec![off]).await.unwrap();
    send(&s.a, &s.b).await;
    for d in [&s.a, &s.b] {
        assert_eq!(media(d), [Media::DeviceDisk, Media::ExternalDisk]);
        assert_eq!(short_of_media(d), 0);
    }
}

#[tokio::test]
async fn only_the_device_that_reaches_a_local_disk_says_what_it_is_on() {
    let s = setup().await;
    let says = |store, media| Fact::StoreMedia { store, media };

    // Another Device may not record it.
    let refused = record(&s.b, vec![says(s.disk, Media::DeviceDisk)]).await;
    assert!(refused.unwrap_err().to_string().contains("reaches"));
    // Nor is a Vault's or a Proton Store's kind of media anything but its
    // kind's, nor a local disk in the cloud.
    let vault = record(&s.a, vec![says(s.vault, Media::ExternalDisk)]).await;
    assert!(vault.unwrap_err().to_string().contains("local-disk"));
    let cloud = record(&s.a, vec![says(s.disk, Media::Cloud)]).await;
    assert!(cloud.unwrap_err().to_string().contains("external disk"));
    let unknown = record(&s.a, vec![says(StoreId::new(), Media::DeviceDisk)]).await;
    assert!(unknown.is_err());
    assert_eq!(media(&s.a), [Media::DeviceDisk, Media::ExternalDisk]);

    // Retired, it is said no more.
    record(&s.a, vec![Fact::StoreRetired { store: s.disk }])
        .await
        .unwrap();
    let retired = record(&s.a, vec![says(s.disk, Media::DeviceDisk)]).await;
    assert!(retired.unwrap_err().to_string().contains("retired"));
}

#[tokio::test]
async fn a_change_of_media_arriving_older_than_others_ends_the_same_everywhere() {
    let s = setup().await;
    // A says the disk is on its own disk; B, unaware and later by its
    // clock, sets a Rule. Each takes in the other's change out of order.
    s.a.clock.0.store(300_000, Ordering::SeqCst);
    let own = Fact::StoreMedia {
        store: s.disk,
        media: Media::DeviceDisk,
    };
    record(&s.a, vec![own]).await.unwrap();
    s.b.clock.0.store(400_000, Ordering::SeqCst);
    let rule = Fact::RuleSet {
        min_copies: 2,
        media: 2,
        offsite: 0,
    };
    record(&s.b, vec![rule]).await.unwrap();
    send(&s.b, &s.a).await;
    send(&s.a, &s.b).await;
    for d in [&s.a, &s.b] {
        assert_eq!(media(d), [Media::DeviceDisk, Media::DeviceDisk]);
    }
}

#[tokio::test]
async fn a_stores_media_is_an_op_kind_of_its_own() {
    let s = setup().await;
    let before = s.a.catalog.frontier().unwrap();
    let own = Fact::StoreMedia {
        store: s.disk,
        media: Media::DeviceDisk,
    };
    record(&s.a, vec![own]).await.unwrap();
    let mut batch: OpBatch = s.a.catalog.ops_after(&before).unwrap();
    // The newest op is the Store's media.
    batch.0.drain(..batch.0.len() - 1);
    // After the Device (32 bytes), its number, clock time and count, and
    // time (8, 8, 4 and 8), the body's length (8), then the body: a kind
    // no FriDrive before it knows, so it holds the op back as unreadable
    // instead of counting the Store as it did.
    let bytes = batch.to_bytes();
    let at = 8 + 32 + 8 + 8 + 4 + 8;
    let len = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    let mut expected = vec![24];
    expected.extend_from_slice(&s.disk.0);
    expected.push(0);
    assert_eq!(&bytes[at + 8..at + 8 + len], expected);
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
