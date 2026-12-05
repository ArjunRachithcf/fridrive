//! A Device whose Catalog was rolled back while its key survived finds out
//! from another Catalog, and takes over under a new key without losing a
//! change or reusing a number.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceId, DeviceKey, Fact, FileAt, FileId, LibraryId, MergeReport, OpBatch,
    Origin, Reason, StoreId, StoreKind, Stores, Summary, VersionId, Versions,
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
}

fn device(n: u8) -> Device {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let catalog = Catalog::open(Db::Memory, LIBRARY, key(n), clock.clone()).unwrap();
    Device { catalog, clock }
}

fn key(n: u8) -> DeviceKey {
    DeviceKey::from_bytes(&[n; 32])
}

fn id(n: u8) -> DeviceId {
    key(n).device()
}

async fn send(from: &Catalog, to: &Catalog) -> MergeReport {
    let batch = from.ops_after(&to.frontier().unwrap()).unwrap();
    to.merge(batch).await.unwrap()
}

async fn record(d: &Device, at: u64, facts: Vec<Fact>) {
    d.clock.0.store(at, Ordering::SeqCst);
    d.catalog.record(Origin::User, facts).await.unwrap();
}

fn file(path: &str, file: FileId, version: VersionId) -> Vec<Fact> {
    vec![
        Fact::FileAdded {
            file,
            path: path.into(),
        },
        Fact::VersionAdded {
            file,
            version,
            path: path.into(),
            content: b"opaque".to_vec(),
            size: 6,
            modified_ms: 1,
        },
    ]
}

fn at(catalog: &Catalog, path: &str) -> Option<FileId> {
    catalog.read(FileAt(PathBuf::from(path))).unwrap()
}

#[tokio::test]
async fn a_rolled_back_device_takes_over_under_a_new_key_and_every_change_reaches_everyone() {
    // A approved B and C. B's Catalog is restored from a backup after A
    // took in its change: `before` is B as it was, `after` as restored.
    // Signatures are deterministic, so both hold the same first changes.
    let (a, c) = (device(1), device(3));
    let (before, after) = (device(2), device(2));
    let approvals = [1, 2, 3].map(|n| Fact::DeviceApproved { device: id(n) });
    record(&a, 1_000, approvals.to_vec()).await;
    let vault = StoreId([9; 16]);
    for b in [&before, &after] {
        record(b, 1_000, vec![approvals[0].clone()]).await;
        let kind = StoreKind::Vault {
            device: id(2),
            vault: [7; 16],
        };
        record(b, 1_100, vec![Fact::StoreAdded { store: vault, kind }]).await;
    }
    record(&c, 1_000, vec![approvals[0].clone()]).await;
    send(&a.catalog, &c.catalog).await;
    send(&before.catalog, &a.catalog).await;
    send(&a.catalog, &c.catalog).await;

    let (lost, kept) = (FileId::new(), FileId::new());
    let (lost_v, kept_v) = (VersionId::new(), VersionId::new());
    record(&before, 2_000, file("/l/before.txt", lost, lost_v)).await;
    send(&before.catalog, &a.catalog).await;
    // Restored, B makes another change under the same numbers; C takes it
    // in first, so A and C now hold B differently.
    record(&after, 3_000, file("/l/after.txt", kept, kept_v)).await;
    send(&after.catalog, &c.catalog).await;
    assert_eq!(
        send(&after.catalog, &a.catalog).await.held_back[0].reason,
        Reason::Reused
    );
    assert!(!after.catalog.rolled_back().unwrap());

    // A tells B what it holds of B; B finds itself rolled back, and asks
    // again for every change of its own, as its next sync does.
    send(&a.catalog, &after.catalog).await;
    assert!(after.catalog.rolled_back().unwrap());
    send(&a.catalog, &after.catalog).await;

    let next = after.catalog.succeed(Db::Memory, key(22)).unwrap();
    assert!(!next.rolled_back().unwrap());
    for path in ["/l/before.txt", "/l/after.txt"] {
        assert!(at(&next, path).is_some(), "{path} is missing");
    }
    assert_eq!(next.read(Versions(lost)).unwrap()[0].version, lost_v);
    let devices = next.read(fridrive_catalog::Devices).unwrap();
    assert!(devices.contains(&id(22)) && !devices.contains(&id(2)));
    let stores = next.read(Stores).unwrap();
    assert_eq!(
        stores[0].kind,
        StoreKind::Vault {
            device: id(22),
            vault: [7; 16]
        },
        "B's Vault is the new Device's"
    );

    // A and C approve the new Device from its first change alone, with no
    // one asked, and each gets the changes it lacked.
    let introduction = next.introduction().unwrap().unwrap();
    assert_eq!(introduction.0.len(), 1);
    for other in [&a.catalog, &c.catalog] {
        let report = other.merge(introduction.clone()).await.unwrap();
        assert!(report.held_back.is_empty(), "{report:?}");
        let report = send(&next, other).await;
        assert!(
            report.held_back.iter().all(|h| h.device != id(22)),
            "{report:?}"
        );
        assert!(at(other, "/l/before.txt").is_some());
        assert!(at(other, "/l/after.txt").is_some());
        for twice in ["/l/before (conflict).txt", "/l/after (conflict).txt"] {
            assert_eq!(at(other, twice), None, "a change was applied twice");
        }
        assert_eq!(other.read(Versions(kept)).unwrap()[0].version, kept_v);
        assert_eq!(other.read(Versions(lost)).unwrap()[0].version, lost_v);
        let devices = other.read(fridrive_catalog::Devices).unwrap();
        assert!(devices.contains(&id(22)) && !devices.contains(&id(2)));
        assert_eq!(other.read(Summary).unwrap().devices, 3);
        assert_eq!(other.read(Stores).unwrap(), stores);
    }
    // The new Device takes in A's changes, B's earlier ones among them,
    // with nothing held back: it holds B as A does.
    let report = send(&a.catalog, &next).await;
    assert!(report.held_back.is_empty(), "{report:?}");
    assert_eq!(next.read(Stores).unwrap(), stores);
}

#[tokio::test]
async fn a_change_vouched_for_by_a_device_not_approved_is_held_back() {
    let a = device(1);
    record(&a, 1_000, vec![Fact::DeviceApproved { device: id(1) }]).await;
    // B was never approved here; its Catalog, rolled back, makes C.
    let (before, after) = (device(2), device(2));
    for b in [&before, &after] {
        record(b, 1_000, vec![Fact::RuleSet { min_copies: 1 }]).await;
    }
    record(&before, 2_000, vec![Fact::RuleSet { min_copies: 2 }]).await;
    record(&after, 2_000, vec![Fact::RuleSet { min_copies: 3 }]).await;
    after
        .catalog
        .check_own(&before.catalog.ops_after(&Default::default()).unwrap())
        .unwrap();
    let next = after.catalog.succeed(Db::Memory, key(3)).unwrap();
    let report = a
        .catalog
        .merge(next.introduction().unwrap().unwrap())
        .await
        .unwrap();
    assert_eq!(report.held_back[0].reason, Reason::NotApproved);
    assert!(
        !a.catalog
            .read(fridrive_catalog::Devices)
            .unwrap()
            .contains(&id(3))
    );
}

#[tokio::test]
async fn a_device_that_only_lacks_its_newer_changes_takes_them_in_and_still_takes_over() {
    let (before, after) = (device(2), device(2));
    for b in [&before, &after] {
        record(b, 1_000, vec![Fact::DeviceApproved { device: id(2) }]).await;
    }
    let (file_id, version) = (FileId::new(), VersionId::new());
    record(&before, 2_000, file("/l/a.txt", file_id, version)).await;
    // Restored, nothing written yet: a Catalog Copy shows what it lacks.
    let copy: OpBatch = before.catalog.ops_after(&Default::default()).unwrap();
    assert!(after.catalog.check_own(&copy).unwrap());
    let next = after.catalog.succeed(Db::Memory, key(4)).unwrap();
    assert_eq!(at(&next, "/l/a.txt"), Some(file_id));
    // It holds B's changes as they are, so it still shows who made the
    // Library, for recovery.
    assert_eq!(
        next.ops_after(&Default::default())
            .unwrap()
            .founders(LIBRARY),
        [id(2)]
    );
    assert!(next.introduction().unwrap().is_some());
}
/// A, which approved B; B's Catalog rolled back after A took in a change
/// of it. Returns A, B as it was (`before`, its key still B's) and as
/// restored (`after`), and the Catalog B took over into, as Device 22,
/// which A has taken in.
async fn taken_over() -> (Device, Device, Device, Catalog) {
    let a = device(1);
    let approvals = [1, 2].map(|n| Fact::DeviceApproved { device: id(n) });
    record(&a, 1_000, approvals.to_vec()).await;
    let (before, after) = (device(2), device(2));
    for b in [&before, &after] {
        record(b, 1_000, vec![approvals[0].clone()]).await;
    }
    record(&before, 2_000, vec![Fact::RuleSet { min_copies: 2 }]).await;
    send(&before.catalog, &a.catalog).await;
    record(&after, 3_000, vec![Fact::RuleSet { min_copies: 3 }]).await;
    send(&a.catalog, &after.catalog).await;
    send(&a.catalog, &after.catalog).await;
    let next = after.catalog.succeed(Db::Memory, key(22)).unwrap();
    let first = next.introduction().unwrap().unwrap();
    assert!(a.catalog.take_introduction(id(22), first).await.unwrap());
    send(&next, &a.catalog).await;
    (a, before, after, next)
}

fn devices(catalog: &Catalog) -> Vec<DeviceId> {
    catalog.read(fridrive_catalog::Devices).unwrap()
}

#[tokio::test]
async fn a_retired_key_adds_nothing_more() {
    let (a, before, _, _) = taken_over().await;
    // Whoever holds B's old key, as in the backup, signs another change.
    record(&before, 4_000, vec![Fact::RuleSet { min_copies: 9 }]).await;
    let report = send(&before.catalog, &a.catalog).await;
    assert_eq!(
        report.held_back,
        [fridrive_catalog::HeldBack {
            device: id(2),
            reason: Reason::Retired
        }]
    );
    assert_eq!(
        a.catalog
            .read(fridrive_catalog::LibraryRule)
            .unwrap()
            .unwrap()
            .min_copies,
        3,
        "B's last change, made after the rollback, through 22"
    );
}

#[tokio::test]
async fn a_retired_key_cannot_name_another_successor_unseen() {
    let (a, before, after, next) = taken_over().await;
    // The old key names Device 33 too.
    assert!(
        before
            .catalog
            .check_own(&after.catalog.ops_after(&Default::default()).unwrap())
            .unwrap()
    );
    let thief = before.catalog.succeed(Db::Memory, key(33)).unwrap();
    let claim = thief.introduction().unwrap().unwrap();
    // Shown by a Device not approved, it is refused outright.
    assert!(
        !a.catalog
            .take_introduction(id(33), claim.clone())
            .await
            .unwrap()
    );
    assert!(!devices(&a.catalog).contains(&id(33)));
    // Passed on by an approved Device that took it in before B's key was
    // retired there, the claims contest each other: neither Device is
    // approved, and the user is told.
    a.catalog.merge(claim).await.unwrap();
    let listed = devices(&a.catalog);
    assert!(!listed.contains(&id(22)) && !listed.contains(&id(33)) && !listed.contains(&id(2)));
    let successions = a.catalog.read(fridrive_catalog::Successions).unwrap();
    assert_eq!(successions.len(), 1);
    assert_eq!(successions[0].old, id(2));
    assert_eq!(successions[0].by, [id(22), id(33)]);
    let fact = Fact::RuleSet { min_copies: 4 };
    next.record(Origin::User, vec![fact]).await.unwrap();
    let report = send(&next, &a.catalog).await;
    assert!(
        report
            .held_back
            .iter()
            .any(|h| h.device == id(22) && h.reason == Reason::Contested),
        "{report:?}"
    );
}

#[tokio::test]
async fn a_catalog_restored_again_after_its_device_took_over_does_not_take_over_twice() {
    let (a, _, after, _) = taken_over().await;
    // The same backup restored once more, with the old key: A shows it
    // the claim on its key.
    send(&a.catalog, &after.catalog).await;
    assert_eq!(after.catalog.replaced_by().unwrap(), [id(22)]);
    assert!(after.catalog.succeed(Db::Memory, key(44)).is_err());
    // A Catalog Copy shows it as well.
    let (_, _, again, next) = taken_over().await;
    again
        .catalog
        .check_own(&next.ops_after(&Default::default()).unwrap())
        .unwrap();
    assert_eq!(again.catalog.replaced_by().unwrap(), [id(22)]);
}
