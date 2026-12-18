//! The Rule's kinds of media and offsite counts (ADR 0022): how a `RuleSet`
//! is logged, so older Devices still read every Rule they can say, and how
//! a Version's Copies are counted against it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileId, LibraryId, LibraryRule, Media, OpBatch, Origin,
    Placement, Rule, Short, StoreId, StoreKind, StoreRecord, VersionId,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock(AtomicU64::new(1_000)))
}

fn key(n: u8) -> DeviceKey {
    DeviceKey::from_bytes(&[n; 32])
}

fn device(n: u8) -> Catalog {
    Catalog::open(Db::Memory, LIBRARY, key(n), clock()).unwrap()
}

fn rule(min_copies: u32, media: u32, offsite: u32) -> Rule {
    Rule {
        min_copies,
        media,
        offsite,
    }
}

fn rule_set(r: Rule) -> Fact {
    Fact::RuleSet {
        min_copies: r.min_copies,
        media: r.media,
        offsite: r.offsite,
    }
}

/// The body of the one op `batch` holds, as `OpBatch::to_bytes` carries
/// it: after the Device (32 bytes), its number, clock time and count, and
/// time (8, 8, 4 and 8), the body's length (8), then the body.
fn only_body(batch: &OpBatch) -> Vec<u8> {
    assert_eq!(batch.0.len(), 1);
    let bytes = batch.to_bytes();
    let at = 8 + 32 + 8 + 8 + 4 + 8;
    let len = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    bytes[at + 8..at + 8 + len].to_vec()
}

/// The body of the op recording `r`, as a lone Device logs it.
async fn logged(r: Rule) -> Vec<u8> {
    let catalog = device(1);
    catalog
        .record(Origin::User, vec![rule_set(r)])
        .await
        .unwrap();
    only_body(&catalog.ops_after(&Default::default()).unwrap())
}

/// How a FriDrive from before kinds of media read a `RuleSet` op's body
/// (`crates/catalog/src/log.rs` before ADR 0022): its kind, the Copies,
/// a byte that is 1 for an offsite Copy if any, and nothing after, or the
/// op cannot be read and is held back as `Reason::Unreadable`.
fn decoded_before_kinds_of_media(body: &[u8]) -> Option<(u32, bool)> {
    let (&9, rest) = body.split_first()? else {
        return None;
    };
    let min_copies = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?);
    match &rest[4..] {
        [] => Some((min_copies, false)),
        [b] => Some((min_copies, *b == 1)),
        _ => None,
    }
}

#[tokio::test]
async fn a_rule_older_devices_can_say_is_logged_as_they_logged_it() {
    assert_eq!(logged(rule(2, 1, 0)).await, [9, 2, 0, 0, 0]);
    assert_eq!(logged(rule(2, 1, 1)).await, [9, 2, 0, 0, 0, 1]);
    assert_eq!(logged(rule(1, 1, 1)).await, [9, 1, 0, 0, 0, 1]);
    for (r, offsite) in [(rule(2, 1, 0), false), (rule(2, 1, 1), true)] {
        assert_eq!(
            decoded_before_kinds_of_media(&logged(r).await),
            Some((2, offsite))
        );
        assert!(r.older_fridrive_reads());
    }
}

#[tokio::test]
async fn ops_of_the_old_form_read_as_one_kind_of_media() {
    for r in [rule(2, 1, 0), rule(3, 1, 1)] {
        let (a, b) = (device(1), device(2));
        for catalog in [&a, &b] {
            let approve = Fact::DeviceApproved {
                device: key(1).device(),
            };
            catalog.record(Origin::User, vec![approve]).await.unwrap();
        }
        a.record(Origin::User, vec![rule_set(r)]).await.unwrap();
        let report = b.merge(a.ops_after(&b.frontier().unwrap()).unwrap()).await;
        assert!(report.unwrap().held_back.is_empty());
        assert_eq!(b.read(LibraryRule).unwrap(), Some(r));
        assert_eq!(b.read(LibraryRule).unwrap().unwrap().media, 1);
    }
}

#[tokio::test]
async fn a_rule_of_kinds_of_media_or_offsite_counts_round_trips_and_older_devices_hold_it_back() {
    for r in [rule(3, 2, 0), rule(3, 1, 2), rule(3, 2, 2), rule(3, 3, 3)] {
        let body = logged(r).await;
        let mut expected = vec![9, 3, 0, 0, 0, 2];
        expected.extend_from_slice(&r.media.to_le_bytes());
        expected.extend_from_slice(&r.offsite.to_le_bytes());
        assert_eq!(body, expected, "{r:?}");
        assert_eq!(decoded_before_kinds_of_media(&body), None, "{r:?}");
        assert!(!r.older_fridrive_reads());

        // Through the log and `merge`, to a Device that takes in every op
        // from the first, and on to a third through the second only.
        let (a, b, c) = (device(1), device(2), device(3));
        for catalog in [&a, &b, &c] {
            let approve = (1..=3)
                .map(|n| Fact::DeviceApproved {
                    device: key(n).device(),
                })
                .collect();
            catalog.record(Origin::User, approve).await.unwrap();
        }
        a.record(Origin::User, vec![rule_set(r)]).await.unwrap();
        let report = b
            .merge(a.ops_after(&b.frontier().unwrap()).unwrap())
            .await
            .unwrap();
        assert!(report.held_back.is_empty(), "{r:?}");
        let report = c
            .merge(b.ops_after(&c.frontier().unwrap()).unwrap())
            .await
            .unwrap();
        assert!(report.held_back.is_empty(), "{r:?}");
        for catalog in [&a, &b, &c] {
            assert_eq!(catalog.read(LibraryRule).unwrap(), Some(r));
        }
    }
}

#[tokio::test]
async fn a_catalog_made_before_kinds_of_media_opens_with_its_rule_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("catalog.db");
    {
        let catalog = Catalog::open(Db::File(path.clone()), LIBRARY, key(1), clock()).unwrap();
        catalog
            .record(Origin::User, vec![rule_set(rule(2, 1, 1))])
            .await
            .unwrap();
    }
    // As a Catalog made before the Rule had kinds of media.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("ALTER TABLE rule DROP COLUMN media", [])
        .unwrap();
    drop(db);

    let catalog = Catalog::open(Db::File(path), LIBRARY, key(1), clock()).unwrap();
    assert_eq!(catalog.read(LibraryRule).unwrap(), Some(rule(2, 1, 1)));
}

#[tokio::test]
async fn a_rule_that_cannot_mean_anything_is_refused_with_the_reason() {
    let catalog = device(1);
    for (bad, why) in [
        (rule(0, 1, 0), "at least 1 Copy"),
        (rule(2, 0, 0), "at least 1 kind of media"),
        (rule(4, 4, 0), "at most 3 kinds of media"),
        (rule(2, 3, 0), "3 kinds of media need at least 3 Copies"),
        (rule(2, 1, 3), "3 offsite Copies need at least 3 Copies"),
    ] {
        assert!(bad.check().unwrap_err().contains(why), "{bad:?}");
        let refused = catalog.record(Origin::User, vec![rule_set(bad)]).await;
        assert!(refused.unwrap_err().to_string().contains(why), "{bad:?}");
    }
    assert_eq!(catalog.read(LibraryRule).unwrap(), None);
    assert_eq!(rule(3, 3, 3).check(), Ok(()));
}

fn store(kind: StoreKind) -> StoreRecord {
    StoreRecord::new(StoreId::new(), kind)
}

fn held_by(stores: &[&StoreRecord]) -> Placement {
    Placement {
        file: FileId::new(),
        version: VersionId::new(),
        stores: stores.iter().map(|s| s.store).collect(),
        unmapped: vec![],
    }
}

#[test]
fn each_store_kind_has_its_kind_of_media_and_only_proton_is_offsite() {
    let device = key(1).device();
    let vault = StoreKind::Vault {
        device,
        vault: [9; 16],
    };
    let disk = StoreKind::LocalDisk {
        device,
        path: PathBuf::from("/media/backup"),
    };
    let proton = StoreKind::Proton {
        device,
        folder: "/my-files/FriDrive".into(),
    };
    assert_eq!(
        [
            vault.media_by_kind(),
            disk.media_by_kind(),
            proton.media_by_kind()
        ],
        [Media::DeviceDisk, Media::ExternalDisk, Media::Cloud]
    );
    assert_eq!(
        [vault.offsite(), disk.offsite(), proton.offsite()],
        [false, false, true]
    );
}

#[test]
fn missing_counts_copies_kinds_of_media_and_offsite_copies() {
    let (a, b) = (key(1).device(), key(2).device());
    let vault_a = store(StoreKind::Vault {
        device: a,
        vault: [1; 16],
    });
    let vault_b = store(StoreKind::Vault {
        device: b,
        vault: [2; 16],
    });
    let disk = store(StoreKind::LocalDisk {
        device: a,
        path: PathBuf::from("/media/backup"),
    });
    let proton = |device| {
        store(StoreKind::Proton {
            device,
            folder: "/my-files/FriDrive".into(),
        })
    };
    let (proton_a, proton_b) = (proton(a), proton(b));
    let stores: Vec<StoreRecord> = [&vault_a, &vault_b, &disk, &proton_a, &proton_b]
        .map(Clone::clone)
        .to_vec();
    let r = rule(3, 2, 2);
    let short = |held: &[&StoreRecord]| r.short(&held_by(held), &stores);

    // Two Vaults are one kind of media.
    assert_eq!(
        short(&[&vault_a, &vault_b]),
        Short {
            copies: 1,
            media: 1,
            offsite: 2
        }
    );
    assert_eq!(r.missing(&held_by(&[&vault_a, &vault_b]), &stores), 2);
    // Three Copies on two kinds, still short of an offsite one.
    assert_eq!(
        r.missing(&held_by(&[&vault_a, &disk, &proton_a]), &stores),
        1
    );
    assert_eq!(
        r.missing(&held_by(&[&vault_a, &proton_a, &proton_b]), &stores),
        0
    );
    assert_eq!(r.missing(&held_by(&[]), &stores), 3);
}
