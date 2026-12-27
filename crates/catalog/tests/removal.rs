//! Removing a Device, and a Device finding its Catalog rolled back
//! (ADR 0010).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Devices, Fact, FileId, Frontier, HeldIn, HoldersOf, JobId,
    JobKind, KeptInVaults, LastCopies, LastSent, LibraryId, LibraryRule, MergeReport, OpBatch,
    Origin, Placements, Removed, Stopped, StoreId, StoreKind, Stores, Summary, Unreached,
    VersionId, View, Waiting,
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
    let catalog = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[n; 32]),
        clock.clone(),
    )
    .unwrap();
    Device {
        catalog,
        clock,
        key: DeviceKey::from_bytes(&[n; 32]),
    }
}

async fn send(from: &Device, to: &Device) -> MergeReport {
    let batch = from
        .catalog
        .ops_after(&to.catalog.frontier().unwrap())
        .unwrap();
    to.catalog.merge(batch).await.unwrap()
}

/// A first Device that approved the others, each of which approved it and
/// holds its changes, as when they joined.
async fn library(n: u8) -> Vec<Device> {
    let devices: Vec<Device> = (1..=n).map(device).collect();
    let all = (devices.iter())
        .map(|d| Fact::DeviceApproved {
            device: d.key.device(),
        })
        .collect();
    devices[0].catalog.record(Origin::User, all).await.unwrap();
    for joined in &devices[1..] {
        let first = Fact::DeviceApproved {
            device: devices[0].key.device(),
        };
        joined
            .catalog
            .record(Origin::User, vec![first])
            .await
            .unwrap();
        send(&devices[0], joined).await;
    }
    devices
}

async fn rule(device: &Device, min_copies: u32) {
    device
        .catalog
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

fn rule_of(device: &Device) -> Option<u32> {
    device
        .catalog
        .read(LibraryRule)
        .unwrap()
        .map(|r| r.min_copies)
}

/// A File added on `device`: a change that is no change of authority.
async fn add_file(device: &Device) {
    let file = FileId::new();
    let fact = Fact::FileAdded {
        file,
        path: PathBuf::from(format!("/l/{file:?}")),
    };
    device
        .catalog
        .record(Origin::User, vec![fact])
        .await
        .unwrap();
}

fn files_of(device: &Device) -> u64 {
    device.catalog.read(Summary).unwrap().files
}

async fn remove(by: &Device, removed: &Device) {
    by.catalog
        .record(
            Origin::User,
            vec![Fact::DeviceRemoved {
                device: removed.key.device(),
            }],
        )
        .await
        .unwrap();
}

/// What applying every change `catalog` holds from the first gives, as a
/// new Catalog of Device `n` taking them all in at once.
async fn rebuilt(catalog: &Catalog, n: u8) -> (Option<u32>, u64, Vec<fridrive_catalog::DeviceId>) {
    let clock = Arc::new(ManualClock(AtomicU64::new(u64::MAX / 2)));
    let fresh = Catalog::open(Db::Memory, LIBRARY, DeviceKey::from_bytes(&[n; 32]), clock).unwrap();
    let report = fresh
        .merge(catalog.ops_after(&Frontier::default()).unwrap())
        .await
        .unwrap();
    assert_eq!((report.held_back, report.forged), (vec![], 0));
    (
        fresh.read(LibraryRule).unwrap().map(|r| r.min_copies),
        fresh.read(Summary).unwrap().files,
        fresh.read(Devices).unwrap(),
    )
}

#[tokio::test]
async fn nothing_a_removed_device_does_after_counts_whatever_its_clock_says() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    rule(b, 2).await;
    send(b, a).await;
    remove(a, b).await;
    // B's key, copied from a backup, goes on: stamped before its removal,
    // it changes the Rule and lets a new Device in, which changes it too.
    b.clock.0.store(1, Ordering::SeqCst);
    rule(b, 3).await;
    let c = device(3);
    b.catalog
        .record(
            Origin::User,
            vec![Fact::DeviceApproved {
                device: c.key.device(),
            }],
        )
        .await
        .unwrap();
    c.catalog
        .record(
            Origin::User,
            vec![Fact::DeviceApproved {
                device: b.key.device(),
            }],
        )
        .await
        .unwrap();
    send(b, &c).await;
    rule(&c, 4).await;
    send(b, a).await;
    send(&c, a).await;
    assert_eq!(rule_of(a), Some(2));
    assert_eq!(a.catalog.read(Devices).unwrap(), vec![a.key.device()]);
    assert_eq!(a.catalog.read(Removed).unwrap(), vec![b.key.device()]);
    assert_eq!(a.catalog.read(Summary).unwrap().devices, 1);
}

#[tokio::test]
async fn a_change_taken_in_before_the_removal_arrived_counts_everywhere() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    remove(a, b).await;
    // C takes in B's Files and Rule before the removal reaches it.
    b.clock.0.store(1, Ordering::SeqCst);
    add_file(b).await;
    rule(b, 5).await;
    send(b, c).await;
    assert_eq!((files_of(c), rule_of(c)), (1, Some(5)));
    send(a, c).await;
    // The File still counts; the Rule, a change of authority, no longer.
    assert_eq!((files_of(c), rule_of(c)), (1, None));
    assert_eq!(c.catalog.read(Removed).unwrap(), vec![b.key.device()]);
    send(c, a).await;
    assert_eq!((files_of(a), rule_of(a)), (1, None));
    assert_eq!(
        (rule_of(c), files_of(c), c.catalog.read(Devices).unwrap()),
        rebuilt(&c.catalog, 3).await
    );
}

#[tokio::test]
async fn a_device_removed_stops_writing() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    assert_eq!(b.catalog.stopped().unwrap(), None);
    remove(a, b).await;
    send(a, b).await;
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));
    let refused = b
        .catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 2,
                media: 1,
                offsite: 0,
            }],
        )
        .await;
    assert!(refused.is_err());
    // It still takes in the others' changes.
    rule(a, 3).await;
    send(a, b).await;
    assert_eq!(rule_of(b), Some(3));
}

#[tokio::test]
async fn a_device_shown_a_change_of_its_own_it_lacks_stops_writing() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    rule(b, 2).await;
    send(b, a).await;
    // B's Catalog is restored from a backup made when it had just joined.
    let restored = device(2);
    restored
        .catalog
        .record(
            Origin::User,
            vec![Fact::DeviceApproved {
                device: a.key.device(),
            }],
        )
        .await
        .unwrap();
    send(a, &restored).await;
    assert_eq!(
        restored.catalog.stopped().unwrap(),
        Some(Stopped::RolledBack)
    );
    assert!(
        restored
            .catalog
            .record(
                Origin::User,
                vec![Fact::RuleSet {
                    min_copies: 4,
                    media: 1,
                    offsite: 0
                }]
            )
            .await
            .is_err()
    );
    // What it held and was shown is all there.
    assert_eq!(rule_of(&restored), Some(2));
}

#[tokio::test]
async fn a_device_that_reused_a_number_stops_writing() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let restored = device(2);
    restored
        .catalog
        .record(
            Origin::User,
            vec![Fact::DeviceApproved {
                device: a.key.device(),
            }],
        )
        .await
        .unwrap();
    rule(b, 2).await;
    send(b, a).await;
    // The restored Catalog makes a change under the number B already used.
    rule(&restored, 3).await;
    send(a, &restored).await;
    assert_eq!(
        restored.catalog.stopped().unwrap(),
        Some(Stopped::RolledBack)
    );
}

#[tokio::test]
async fn two_devices_removing_each_other_unaware_are_both_removed() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    remove(a, b).await;
    remove(b, a).await;
    for _ in 0..2 {
        for from in &devices {
            for to in &devices {
                send(from, to).await;
            }
        }
    }
    let mut both = vec![a.key.device(), b.key.device()];
    both.sort();
    for device in &devices {
        assert_eq!(device.catalog.read(Removed).unwrap(), both);
    }
    assert_eq!(a.catalog.stopped().unwrap(), Some(Stopped::Removed));
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));
    assert_eq!(c.catalog.stopped().unwrap(), None);
    assert_eq!(c.catalog.read(Devices).unwrap(), vec![c.key.device()]);
}

#[tokio::test]
async fn removing_itself_or_twice_and_approving_a_removed_device_are_refused() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let itself = Fact::DeviceRemoved {
        device: a.key.device(),
    };
    assert!(a.catalog.record(Origin::User, vec![itself]).await.is_err());
    remove(a, b).await;
    let again = Fact::DeviceRemoved {
        device: b.key.device(),
    };
    assert!(a.catalog.record(Origin::User, vec![again]).await.is_err());
    let back = Fact::DeviceApproved {
        device: b.key.device(),
    };
    assert!(a.catalog.record(Origin::User, vec![back]).await.is_err());
}

#[tokio::test]
async fn a_removal_by_a_device_behind_keeps_what_others_held_before_it() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    add_file(b).await;
    send(b, c).await;
    // A has not seen B's File when it removes B.
    remove(a, b).await;
    send(a, c).await;
    assert_eq!(files_of(c), 1, "C held it before it learned");
    send(c, a).await;
    assert_eq!(files_of(a), 1);
    // What B does once removed still counts nowhere.
    b.clock.0.store(1, Ordering::SeqCst);
    add_file(b).await;
    for to in [a, c] {
        send(b, to).await;
        assert_eq!(files_of(to), 1);
    }
    assert_eq!(
        (rule_of(c), files_of(c), c.catalog.read(Devices).unwrap()),
        rebuilt(&c.catalog, 3).await
    );
}

#[tokio::test]
async fn a_removal_by_a_device_behind_takes_nothing_back_unless_what_counts_is_written_with_it() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    add_file(b).await;
    send(b, c).await;
    remove(a, b).await;
    // C cannot write the change that keeps B's File counting, as when it
    // is killed between taking in the removal and writing it (#171).
    let was = c.clock.0.load(Ordering::SeqCst);
    c.clock.0.store(u64::MAX, Ordering::SeqCst);
    let batch = a.catalog.ops_after(&c.catalog.frontier().unwrap()).unwrap();
    assert!(c.catalog.merge(batch).await.is_err());
    assert_eq!(files_of(c), 1, "the removal is not taken in without it");
    assert!(c.catalog.read(Removed).unwrap().is_empty());
    c.clock.0.store(was, Ordering::SeqCst);
    send(a, c).await;
    assert_eq!(files_of(c), 1);
    assert_eq!(c.catalog.read(Removed).unwrap(), vec![b.key.device()]);
}

#[tokio::test]
async fn a_removed_key_cancels_no_removal_of_itself_and_approves_no_one() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    // A removes B, whose key goes on from a backup: it removes A back, then
    // C, and lets a new Device in.
    remove(a, b).await;
    remove(b, a).await;
    remove(b, c).await;
    let e = device(5);
    let approve_e = Fact::DeviceApproved {
        device: e.key.device(),
    };
    b.catalog
        .record(Origin::User, vec![approve_e])
        .await
        .unwrap();
    send(b, a).await;
    send(b, c).await;
    for _ in 0..2 {
        send(a, c).await;
        send(c, a).await;
    }
    // A and B removed each other, so both are; C, removed only by B after
    // A removed B, is not, and E is let in nowhere.
    let mut both = vec![a.key.device(), b.key.device()];
    both.sort();
    for device in [a, c] {
        assert_eq!(device.catalog.read(Removed).unwrap(), both);
        assert!(
            !device
                .catalog
                .read(Devices)
                .unwrap()
                .contains(&e.key.device())
        );
    }
    assert_eq!(c.catalog.stopped().unwrap(), None);
    assert_eq!(c.catalog.read(Devices).unwrap(), vec![c.key.device()]);
    rule(c, 4).await;
    send(c, a).await;
    assert_eq!(
        (rule_of(c), files_of(c), c.catalog.read(Devices).unwrap()),
        rebuilt(&c.catalog, 3).await
    );
    assert_eq!(
        rebuilt(&a.catalog, 1).await.2,
        a.catalog.read(Devices).unwrap()
    );
}

async fn gossip(devices: &[&Device]) {
    for _ in 0..2 {
        for from in devices {
            for to in devices {
                send(from, to).await;
            }
        }
    }
}

#[tokio::test]
async fn a_device_whose_approval_a_removal_cycle_cut_stops_and_says_so() {
    let devices = library(4).await;
    let (a, b, c, d) = (&devices[0], &devices[1], &devices[2], &devices[3]);
    // A lets E in, then removes B; B's key from a backup, which never saw
    // A's later changes, removes A back.
    let e = device(5);
    let approve = |device: &Device| Fact::DeviceApproved {
        device: device.key.device(),
    };
    a.catalog
        .record(Origin::User, vec![approve(&e)])
        .await
        .unwrap();
    e.catalog
        .record(Origin::User, vec![approve(a)])
        .await
        .unwrap();
    send(a, &e).await;
    assert_eq!(e.catalog.stopped().unwrap(), None);
    remove(a, b).await;
    remove(b, a).await;
    gossip(&[a, b, c, d, &e]).await;
    // A and B are both removed, so A's approval of E counts nowhere: E
    // stops rather than write changes no other Device applies.
    let mut left = vec![c.key.device(), d.key.device()];
    for x in [c, d] {
        let mut held = x.catalog.read(Devices).unwrap();
        held.sort();
        left.sort();
        assert_eq!(held, left);
        assert_eq!(x.catalog.stopped().unwrap(), None);
    }
    assert_eq!(e.catalog.stopped().unwrap(), Some(Stopped::NotApproved));
    assert!(
        e.catalog
            .record(Origin::User, vec![approve(c)])
            .await
            .is_err()
    );
    assert_eq!(
        (rule_of(c), files_of(c), c.catalog.read(Devices).unwrap()),
        rebuilt(&c.catalog, 3).await
    );
}

#[tokio::test]
async fn a_removed_key_that_removes_its_remover_back_approves_no_one_first() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    // B's key from a backup lets E in, and only then removes A back.
    remove(a, b).await;
    let e = device(5);
    let approve_e = Fact::DeviceApproved {
        device: e.key.device(),
    };
    b.catalog
        .record(Origin::User, vec![approve_e])
        .await
        .unwrap();
    remove(b, a).await;
    gossip(&[a, b, c]).await;
    for x in [a, c] {
        assert!(!x.catalog.read(Devices).unwrap().contains(&e.key.device()));
    }
    assert_eq!(c.catalog.read(Devices).unwrap(), vec![c.key.device()]);
}

#[tokio::test]
async fn the_first_device_removing_one_before_taking_in_its_changes_goes_on() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    // B's approval of A, made when it joined, reaches A only after A
    // removed B.
    remove(a, b).await;
    send(b, a).await;
    assert_eq!(a.catalog.stopped().unwrap(), None);
    rule(a, 2).await;
    assert_eq!(a.catalog.read(Devices).unwrap(), vec![a.key.device()]);
}

#[tokio::test]
async fn a_device_approved_and_removed_before_it_synced_leaves_the_others_going() {
    let devices = library(2).await;
    let (a, c) = (&devices[0], &devices[1]);
    // C lets D in and removes it before taking in anything D did.
    let d = device(4);
    let approve = |device: &Device| Fact::DeviceApproved {
        device: device.key.device(),
    };
    c.catalog
        .record(Origin::User, vec![approve(&d)])
        .await
        .unwrap();
    d.catalog
        .record(Origin::User, vec![approve(c)])
        .await
        .unwrap();
    send(c, &d).await;
    remove(c, &d).await;
    gossip(&[a, c, &d]).await;
    for x in [a, c] {
        assert_eq!(x.catalog.stopped().unwrap(), None);
    }
    assert_eq!(d.catalog.stopped().unwrap(), Some(Stopped::Removed));
    rule(c, 2).await;
    send(c, a).await;
    assert_eq!(rule_of(a), Some(2));
}

#[tokio::test]
async fn a_device_removed_before_its_approval_arrived_stays_out() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    // A approves D; C, not yet holding that, removes D, as when D's key
    // signed that a new Device replaces it.
    let d = device(4);
    let approve = Fact::DeviceApproved {
        device: d.key.device(),
    };
    a.catalog.record(Origin::User, vec![approve]).await.unwrap();
    remove(c, &d).await;
    assert_eq!(c.catalog.read(Removed).unwrap(), vec![d.key.device()]);
    gossip(&[a, b, c]).await;
    for x in [a, b, c] {
        assert!(!x.catalog.read(Devices).unwrap().contains(&d.key.device()));
        assert_eq!(x.catalog.stopped().unwrap(), None);
    }
}

/// What is decided from the Catalog is recorded in the write that read it,
/// or not at all.
#[tokio::test]
async fn facts_are_decided_in_the_write_that_records_them() {
    let devices = library(2).await;
    let a = &devices[0];
    let one_more = |view: &View| {
        let was = view.read(LibraryRule).unwrap().map_or(0, |r| r.min_copies);
        let rule = Fact::RuleSet {
            min_copies: was + 1,
            media: 1,
            offsite: 0,
        };
        Ok::<_, ()>((vec![rule], was + 1))
    };
    let had = rule_of(a).unwrap_or(0);
    // Several at once, each from what the one before it left.
    std::thread::scope(|scope| {
        for _ in 0..20 {
            scope.spawn(|| {
                let here = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap();
                let made = here.block_on(a.catalog.decide(Origin::User, one_more));
                made.unwrap().unwrap()
            });
        }
    });
    assert_eq!(rule_of(a), Some(had + 20));

    let at = a.catalog.frontier().unwrap();
    let refused = (a.catalog)
        .decide(Origin::User, |view| {
            one_more(view).unwrap();
            Err::<(Vec<Fact>, ()), _>("no")
        })
        .await;
    assert_eq!(refused.unwrap(), Err("no"));
    assert_eq!(a.catalog.frontier().unwrap(), at, "nothing recorded");
}

/// Three Devices that approved each other, the second with a Vault and a
/// disk, the first with a Vault, each holding all of it; the Vaults, and
/// the disk.
async fn three_with_stores() -> ([Device; 3], [StoreId; 2], StoreId) {
    let devices = [device(1), device(2), device(3)];
    for d in &devices {
        let all = (devices.iter())
            .map(|d| Fact::DeviceApproved {
                device: d.key.device(),
            })
            .collect();
        d.catalog.record(Origin::User, all).await.unwrap();
    }
    let [a, b, _] = &devices;
    let (vaults, disk) = ([StoreId::new(), StoreId::new()], StoreId::new());
    for (d, store) in [(a, vaults[0]), (b, vaults[1])] {
        let kind = StoreKind::Vault {
            device: d.key.device(),
            vault: store.0,
        };
        let added = Fact::StoreAdded { store, kind };
        d.catalog.record(Origin::User, vec![added]).await.unwrap();
    }
    let kind = StoreKind::LocalDisk {
        device: b.key.device(),
        path: "/media/backup".into(),
    };
    let added = Fact::StoreAdded { store: disk, kind };
    b.catalog.record(Origin::User, vec![added]).await.unwrap();
    rule(a, 1).await;
    gossip(&devices.each_ref()).await;
    (devices, vaults, disk)
}

/// A File saved on `device`, its Version put in `stores`.
async fn save(device: &Device, stores: &[StoreId]) -> (FileId, VersionId) {
    let (file, version) = (FileId::new(), VersionId::new());
    let path = PathBuf::from(format!("/l/{file:?}"));
    let mut facts = vec![
        Fact::FileAdded {
            file,
            path: path.clone(),
        },
        Fact::VersionAdded {
            file,
            version,
            path,
            content: b"x".to_vec(),
            size: 1,
            modified_ms: 1,
        },
    ];
    facts.extend((stores.iter()).map(|&store| Fact::CopyAdded { version, store }));
    device.catalog.record(Origin::User, facts).await.unwrap();
    (file, version)
}

/// B's newest File reaches only C before A removes B: wherever it arrives
/// later, its Copy in B's Vault does not count.
#[tokio::test]
async fn a_copy_in_a_removed_devices_vault_the_remover_had_not_heard_of_does_not_count() {
    let ([a, b, c], [_, vault], _) = three_with_stores().await;
    let (file, version) = save(&b, &[vault]).await;
    send(&b, &c).await;
    // A removes B knowing of no Copy in B's Vault.
    remove(&a, &b).await;
    gossip(&[&a, &c]).await;
    for d in [&a, &c] {
        let placements = d.catalog.read(Placements).unwrap();
        let stores = d.catalog.read(Stores).unwrap();
        let rule = d.catalog.read(LibraryRule).unwrap().unwrap();
        assert_eq!(placements.len(), 1, "the File itself is kept");
        assert!(
            placements[0].stores.is_empty(),
            "the Copy in the removed Device's Vault counts"
        );
        assert_eq!(rule.missing(&placements[0], &stores), 1);
        assert!(d.catalog.read(HoldersOf(file)).unwrap().is_empty());
        assert_eq!(d.catalog.read(LastCopies).unwrap().get(&vault), None);
        let unreached = d.catalog.read(Unreached).unwrap();
        assert_eq!(unreached, [(version, vault)]);
    }
}

/// Nor does one kept there as a last resort.
#[tokio::test]
async fn a_copy_a_removed_devices_vault_kept_is_not_among_those_kept() {
    let ([a, b, _], [_, vault], _) = three_with_stores().await;
    let (_, version) = save(&a, &[]).await;
    let job = JobId::new();
    let kind = JobKind::Copy {
        version,
        store: vault,
    };
    let wanted = Fact::JobWanted { job, kind };
    a.catalog.record(Origin::User, vec![wanted]).await.unwrap();
    send(&a, &b).await;
    let lease = (b.catalog)
        .claim(vault, |_| true, std::time::Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let copied = Fact::CopyAdded {
        version,
        store: vault,
    };
    assert!(b.catalog.finish(lease, vec![copied]).await.unwrap());
    send(&b, &a).await;
    let kept = a.catalog.read(KeptInVaults).unwrap();
    assert_eq!(kept, [(version, vault)]);
    remove(&a, &b).await;
    assert_eq!(a.catalog.read(KeptInVaults).unwrap(), []);
}

/// A Copy on a removed Device's disk, waiting for its Catalog Copy or not,
/// counts from the moment another Device reaches the disk, with nothing put
/// again.
#[tokio::test]
async fn a_copy_in_a_removed_devices_disk_counts_once_another_device_reaches_it() {
    let ([a, b, _], _, disk) = three_with_stores().await;
    let (file, counted) = save(&b, &[disk]).await;
    let waiting = b.catalog.read(Waiting).unwrap().remove(0);
    let mapped = Fact::CopiesMapped {
        store: disk,
        copies: vec![(counted, waiting.recorded_ms)],
    };
    b.catalog.record(Origin::User, vec![mapped]).await.unwrap();
    let (_, waits) = save(&b, &[disk]).await;
    send(&b, &a).await;
    let placed = |stores: &[StoreId], unmapped: &[StoreId]| {
        let placements = a.catalog.read(Placements).unwrap();
        assert_eq!(placements.len(), 2);
        assert_eq!(placements[0].stores, stores);
        assert_eq!(placements[1].unmapped, unmapped);
        assert!(placements[0].unmapped.is_empty() && placements[1].stores.is_empty());
        let waiting = a.catalog.read(Waiting).unwrap();
        assert_eq!(waiting.len(), unmapped.len());
        let holders = a.catalog.read(HoldersOf(file)).unwrap();
        assert_eq!(holders.contains_key(&counted), !stores.is_empty());
        let last = a.catalog.read(LastCopies).unwrap();
        assert_eq!(last.contains_key(&disk), !stores.is_empty());
    };
    placed(&[disk], &[disk]);
    assert_eq!(a.catalog.read(Unreached).unwrap(), []);

    remove(&a, &b).await;
    placed(&[], &[]);
    let unreached = a.catalog.read(Unreached).unwrap();
    assert_eq!(unreached, [(counted, disk), (waits, disk)]);
    let held = HeldIn {
        store: disk,
        versions: vec![counted, waits],
    };
    assert_eq!(a.catalog.read(held).unwrap().len(), 2, "it holds them");

    let reached = Fact::StoreReached {
        store: disk,
        device: a.key.device(),
        path: "/mnt/backup".into(),
    };
    a.catalog.record(Origin::User, vec![reached]).await.unwrap();
    placed(&[disk], &[disk]);
    assert_eq!(a.catalog.read(Unreached).unwrap(), []);
}

/// Every Device with the same changes counts the same Copies, whichever
/// order they came in.
#[tokio::test]
async fn which_copies_of_a_removed_device_count_does_not_depend_on_the_order_changes_came_in() {
    let ([a, b, c], [_, vault], disk) = three_with_stores().await;
    let (d, e) = (device(4), device(5));
    let approved = [&d, &e].map(|new| Fact::DeviceApproved {
        device: new.key.device(),
    });
    let approved = a.catalog.record(Origin::User, approved.to_vec());
    approved.await.unwrap();
    let (_, version) = save(&b, &[vault, disk]).await;
    send(&b, &c).await;
    remove(&a, &b).await;
    // D hears of the removal first and the Copies after, E the other way.
    let first = Fact::DeviceApproved {
        device: a.key.device(),
    };
    for new in [&d, &e] {
        let facts = vec![first.clone()];
        new.catalog.record(Origin::User, facts).await.unwrap();
    }
    send(&a, &d).await;
    send(&c, &d).await;
    send(&c, &e).await;
    send(&a, &e).await;
    // E removes B again, naming what it held of B's by then.
    send(&e, &d).await;
    let of = |on: &Device| {
        let placements = on.catalog.read(Placements).unwrap();
        (placements, on.catalog.read(Unreached).unwrap())
    };
    assert_eq!(of(&d), of(&e));
    assert!(of(&d).0[0].stores.is_empty() && of(&d).0[0].unmapped.is_empty());
    assert_eq!(of(&d).1, [(version, vault), (version, disk)]);

    let reached = Fact::StoreReached {
        store: disk,
        device: a.key.device(),
        path: "/mnt/backup".into(),
    };
    a.catalog.record(Origin::User, vec![reached]).await.unwrap();
    send(&a, &d).await;
    send(&a, &e).await;
    assert_eq!(of(&d), of(&e));
    assert_eq!(of(&d).0[0].unmapped, [disk]);
    assert_eq!(of(&d).1, [(version, vault)]);
}

/// Shows `to` what `from` holds that shows it was removed.
async fn show(from: &Device, to: &Device) -> usize {
    let shown = from.catalog.removal_of(to.key.device()).unwrap();
    let n = shown.0.len();
    to.catalog.merge(shown).await.unwrap();
    n
}

/// A removal is shown to the Device removed without the changes before it
/// that it lacks, and it is given none of those (#367).
#[tokio::test]
async fn a_device_shown_its_removal_stops_and_is_given_nothing_else() {
    let root = tempfile::tempdir().unwrap();
    let devices = library(3).await;
    let (a, c) = (&devices[0], &devices[2]);
    // B's Catalog, in a file, so it can be opened again.
    let open = || {
        let clock = Arc::new(ManualClock(AtomicU64::new(200_000)));
        let db = Db::File(root.path().join("library.sqlite"));
        let key = DeviceKey::from_bytes(&[2; 32]);
        Device {
            catalog: Catalog::open(db, LIBRARY, key, clock.clone()).unwrap(),
            clock,
            key: DeviceKey::from_bytes(&[2; 32]),
        }
    };
    let b = open();
    let first = Fact::DeviceApproved {
        device: a.key.device(),
    };
    let first = b.catalog.record(Origin::User, vec![first]);
    first.await.unwrap();
    send(a, &b).await;
    add_file(a).await;
    rule(a, 5).await;
    // By C, which holds changes of A's that B lacks.
    send(a, c).await;
    add_file(c).await;
    remove(c, &b).await;
    add_file(c).await;
    send(c, a).await;

    let held = b.catalog.frontier().unwrap();
    // Twice over in one batch, as changes may arrive.
    let mut twice = a.catalog.removal_of(b.key.device()).unwrap();
    twice.0.extend(twice.0.clone());
    b.catalog.merge(twice).await.unwrap();
    assert!(show(a, &b).await > 0);
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));
    assert_eq!((files_of(&b), rule_of(&b)), (0, None));
    assert_eq!(
        b.catalog.frontier().unwrap(),
        held,
        "no change came with it"
    );
    let refused = Fact::RuleSet {
        min_copies: 2,
        media: 1,
        offsite: 0,
    };
    let refused = b.catalog.record(Origin::User, vec![refused]).await;
    assert!(refused.is_err());
    drop(b);
    let b = open();
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));
    // Nor once the changes before it do arrive.
    send(a, &b).await;
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));
    assert_eq!(b.catalog.read(Removed).unwrap(), vec![b.key.device()]);
    for other in [a, c] {
        assert_eq!(show(a, other).await, 0, "nothing for one not removed");
        assert_eq!(other.catalog.stopped().unwrap(), None);
    }
}

/// The Device that signed it may be one the Device removed never heard of:
/// the approvals that lead to it are shown too.
#[tokio::test]
async fn a_removal_by_a_device_not_heard_of_is_shown_with_what_approved_it() {
    let devices = library(2).await;
    let (a, b, d) = (&devices[0], &devices[1], device(4));
    add_file(a).await;
    let approve = |of: &Device| {
        vec![Fact::DeviceApproved {
            device: of.key.device(),
        }]
    };
    a.catalog.record(Origin::User, approve(&d)).await.unwrap();
    d.catalog.record(Origin::User, approve(a)).await.unwrap();
    send(a, &d).await;
    remove(&d, b).await;
    send(&d, a).await;
    show(a, b).await;
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));
    let mut known = vec![a.key.device(), b.key.device()];
    known.sort();
    let mut listed = b.catalog.read(Devices).unwrap();
    listed.sort();
    assert_eq!(listed, known);
}

/// No one but a Device of the Library makes another believe it was removed:
/// neither one never approved, nor one of another Library.
#[tokio::test]
async fn a_removal_by_a_device_not_of_the_library_shows_nothing() {
    let devices = library(2).await;
    let b = &devices[1];
    let removes_b = || {
        vec![Fact::DeviceRemoved {
            device: b.key.device(),
        }]
    };
    let stranger = device(9);
    let approves_b = vec![Fact::DeviceApproved {
        device: b.key.device(),
    }];
    let of_stranger = stranger.catalog.record(Origin::User, approves_b);
    of_stranger.await.unwrap();
    let of_stranger = stranger.catalog.record(Origin::User, removes_b());
    of_stranger.await.unwrap();
    show(&stranger, b).await;
    assert_eq!(b.catalog.stopped().unwrap(), None);
    // The first Device's own key, in another Library.
    let elsewhere = Catalog::open(
        Db::Memory,
        LibraryId([4; 16]),
        DeviceKey::from_bytes(&[1; 32]),
        Arc::new(ManualClock(AtomicU64::new(1))),
    )
    .unwrap();
    for _ in 0..5 {
        let file = FileId::new();
        let path = PathBuf::from(format!("/l/{file:?}"));
        let added = vec![Fact::FileAdded { file, path }];
        elsewhere.record(Origin::User, added).await.unwrap();
    }
    elsewhere.record(Origin::User, removes_b()).await.unwrap();
    for from in [&stranger.catalog, &elsewhere] {
        let all = from.ops_after(&Frontier::default()).unwrap();
        b.catalog.merge(all).await.unwrap();
        assert_eq!(b.catalog.stopped().unwrap(), None);
    }
}

/// A Device removed before can show no other that it was removed: not with
/// a removal it signs after, nor one under a number it used before.
#[tokio::test]
async fn a_removed_device_cannot_show_another_that_it_was_removed() {
    let devices = library(3).await;
    let (a, b, x) = (&devices[0], &devices[1], &devices[2]);
    add_file(x).await;
    add_file(x).await;
    send(x, a).await;
    remove(a, x).await;
    send(a, b).await;
    let held = b.catalog.frontier().unwrap();
    // With a change B lacks before it, so it does not follow on.
    add_file(x).await;
    remove(x, b).await;
    assert!(show(x, b).await > 0);
    assert_eq!(b.catalog.stopped().unwrap(), None);
    // From a second start of X's Catalog, which signs other changes under
    // the numbers B holds.
    let again = device(3);
    let first = vec![Fact::DeviceApproved {
        device: a.key.device(),
    }];
    again.catalog.record(Origin::User, first).await.unwrap();
    remove(&again, b).await;
    let forked = again.catalog.ops_after(&Frontier::default()).unwrap();
    b.catalog.merge(forked).await.unwrap();
    assert_eq!(b.catalog.stopped().unwrap(), None);
    assert_eq!(b.catalog.frontier().unwrap(), held);
}

/// A Device stopped by one whose own removal had not reached it yet goes on
/// once it has: whether a removal counts is worked out from all of them.
#[tokio::test]
async fn a_removal_shown_counts_no_more_once_its_signer_was_removed_before() {
    let devices = library(3).await;
    let (a, b, x) = (&devices[0], &devices[1], &devices[2]);
    remove(a, x).await;
    add_file(x).await;
    remove(x, b).await;
    show(x, b).await;
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));
    assert_eq!(show(a, b).await, 0, "A knows of no removal of B");
    send(a, b).await;
    assert_eq!(b.catalog.stopped().unwrap(), None);
    rule(b, 4).await;
}

/// Two Devices that removed each other are both shown it, and one that
/// joined again under a new key is not stopped by the removal of its old one.
#[tokio::test]
async fn both_that_removed_each_other_are_shown_it_and_a_new_key_is_not() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    add_file(a).await;
    remove(a, b).await;
    add_file(b).await;
    remove(b, a).await;
    let (of_a, of_b) = (
        b.catalog.removal_of(a.key.device()).unwrap(),
        a.catalog.removal_of(b.key.device()).unwrap(),
    );
    b.catalog.merge(of_b.clone()).await.unwrap();
    assert_eq!(b.catalog.stopped().unwrap(), Some(Stopped::Removed));

    let new = device(5);
    let approve = |of: &Device| {
        vec![Fact::DeviceApproved {
            device: of.key.device(),
        }]
    };
    a.catalog.record(Origin::User, approve(&new)).await.unwrap();
    new.catalog.record(Origin::User, approve(a)).await.unwrap();
    new.catalog.merge(of_b).await.unwrap();
    send(a, &new).await;
    assert_eq!(new.catalog.stopped().unwrap(), None);

    a.catalog.merge(of_a).await.unwrap();
    assert_eq!(a.catalog.stopped().unwrap(), Some(Stopped::Removed));
}

/// What `asker`, removed, still hands `to`, told what `to` holds.
async fn hand_over(asker: &Device, to: &Device) -> MergeReport {
    let theirs = asker.catalog.frontier().unwrap();
    let told = to.catalog.frontier_for_removed(asker.key.device(), &theirs);
    let batch = asker.catalog.ops_after(&told.unwrap()).unwrap();
    let by = asker.key.device();
    to.catalog.merge_from_removed(by, batch).await.unwrap()
}

/// `hand_over` in small batches, as over a Link: each round ends before the
/// asker hears that it went through, so it notes nothing of it. `rounds` of
/// them, or until `to` holds all that `asker` does; whether it does.
async fn hand_over_in(asker: &Device, to: &Device, rounds: usize) -> bool {
    let (by, theirs) = (asker.key.device(), asker.catalog.frontier().unwrap());
    let all = || to.catalog.frontier().unwrap().includes(&theirs);
    for _ in 0..rounds {
        if all() {
            break;
        }
        let told = to.catalog.frontier_for_removed(by, &theirs).unwrap();
        let mut none_noted = LastSent::default();
        let batch = asker.catalog.next_batch(&told, 4_000, &mut none_noted);
        let taken = to.catalog.merge_from_removed(by, batch.unwrap()).await;
        taken.unwrap();
    }
    all()
}

/// What `by` tells `asker`, removed, that says it holds any number of every
/// Device's changes.
fn told(by: &Device, asker: &Device) -> Frontier {
    let mut most = asker.catalog.frontier().unwrap().to_bytes();
    for device in most[8..].chunks_mut(40) {
        device[32..].copy_from_slice(&u64::MAX.to_le_bytes());
    }
    let most = Frontier::from_bytes(&most).unwrap();
    let asker = asker.key.device();
    by.catalog.frontier_for_removed(asker, &most).unwrap()
}

/// A removed Device hands over its own changes and those of others it alone
/// holds, and is told the same however much is done after.
#[tokio::test]
async fn a_removed_device_hands_over_what_is_lacking_and_learns_no_more_with_time() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    add_file(c).await;
    send(c, b).await;
    add_file(b).await;
    remove(a, b).await;
    let first = files_of(a);
    assert_eq!(hand_over(b, a).await.added, 4, "with both approvals of A");
    // C's File; B's own is past what A held of B's changes when it removed B.
    assert_eq!(files_of(a), first + 1);
    let before = told(a, b);
    for by in [a, c] {
        add_file(by).await;
        send(c, a).await;
    }
    assert_eq!(told(a, b), before);
}

/// A Catalog restored from a backup hears of the changes it lost, its own,
/// from a removed Device too, and stops (ADR 0027 relies on it).
#[tokio::test]
async fn a_removed_device_shows_a_catalog_rolled_back_what_it_lost() {
    let root = tempfile::tempdir().unwrap();
    let [now, backup] = ["now", "backup"].map(|name| root.path().join(name));
    let open = |path: &PathBuf| {
        let clock = Arc::new(ManualClock(AtomicU64::new(100_000)));
        let key = DeviceKey::from_bytes(&[1; 32]);
        let db = Db::File(path.clone());
        Device {
            catalog: Catalog::open(db, LIBRARY, key, clock.clone()).unwrap(),
            clock,
            key: DeviceKey::from_bytes(&[1; 32]),
        }
    };
    let (a, b, c) = (open(&now), device(2), device(3));
    let approve = |of: &Device| Fact::DeviceApproved {
        device: of.key.device(),
    };
    let both = vec![approve(&b), approve(&c)];
    a.catalog.record(Origin::User, both).await.unwrap();
    for joined in [&b, &c] {
        let first = vec![approve(&a)];
        joined.catalog.record(Origin::User, first).await.unwrap();
        send(&a, joined).await;
    }
    drop(a);
    std::fs::copy(&now, &backup).unwrap();
    let a = open(&now);
    for _ in 0..60 {
        add_file(&a).await;
    }
    send(&a, &b).await;
    drop(a);
    // Restored, A hears that C removed B, which alone holds the Files.
    let a = open(&backup);
    remove(&c, &b).await;
    send(&c, &a).await;
    assert_eq!(a.catalog.stopped().unwrap(), None);
    hand_over_in(&b, &a, 1).await;
    assert_eq!(a.catalog.stopped().unwrap(), Some(Stopped::RolledBack));
    assert!(hand_over_in(&b, &a, 40).await);
    assert_eq!(files_of(&a), 60);
}

/// What does not fit in one batch arrives over several, though the asker is
/// told it was removed at the end of each: its own changes too, such as a
/// removal, which come last by clock. So with each Device it asks, and one opened again midway.
#[tokio::test]
async fn a_removed_device_hands_over_more_than_one_batch() {
    let root = tempfile::tempdir().unwrap();
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    let open = || {
        let clock = Arc::new(ManualClock(AtomicU64::new(500_000)));
        let db = Db::File(root.path().join("library.sqlite"));
        let key = DeviceKey::from_bytes(&[5; 32]);
        Device {
            catalog: Catalog::open(db, LIBRARY, key, clock.clone()).unwrap(),
            clock,
            key: DeviceKey::from_bytes(&[5; 32]),
        }
    };
    let e = open();
    let approve = |of: &Device| {
        vec![Fact::DeviceApproved {
            device: of.key.device(),
        }]
    };
    a.catalog.record(Origin::User, approve(&e)).await.unwrap();
    e.catalog.record(Origin::User, approve(a)).await.unwrap();
    // B alone holds what C did, and that it removed C; A removed B.
    for _ in 0..60 {
        add_file(c).await;
    }
    send(c, b).await;
    remove(b, c).await;
    remove(a, b).await;
    send(a, &e).await;

    assert!(!hand_over_in(b, &e, 2).await);
    drop(e);
    let e = open();
    for asked in [a, &e] {
        assert!(hand_over_in(b, asked, 12).await);
    }
}

/// Changes that can never be taken in, as of a Catalog rolled back that then
/// went another way, keep no others from arriving.
#[tokio::test]
async fn changes_never_taken_in_hold_up_no_hand_over() {
    let devices = library(4).await;
    let (a, b, c, d) = (&devices[0], &devices[1], &devices[2], &devices[3]);
    // D from its start again, and what each did since: B holds the one, A
    // the other.
    let again = device(4);
    let first = vec![Fact::DeviceApproved {
        device: a.key.device(),
    }];
    again.catalog.record(Origin::User, first).await.unwrap();
    for _ in 0..60 {
        add_file(&again).await;
    }
    for _ in 0..5 {
        add_file(d).await;
    }
    send(&again, b).await;
    send(d, a).await;
    add_file(c).await;
    send(c, b).await;
    remove(a, b).await;
    let before = files_of(a);
    hand_over_in(b, a, 12).await;
    assert_eq!(files_of(a), before + 1, "C's File");
    let theirs = b.catalog.frontier().unwrap();
    let sent = a.catalog.frontier_for_removed(b.key.device(), &theirs);
    assert_eq!(sent.unwrap(), theirs, "and nothing is sent again");
}

/// A removed Device is told what it handed over itself, and only that: the
/// very same whether the one it asks got more from others meanwhile or not.
#[tokio::test]
async fn what_a_removed_device_hands_over_shows_nothing_of_what_others_did() {
    let mut heard = Vec::new();
    for others_sync in [false, true] {
        let devices = library(3).await;
        let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
        send(b, a).await;
        send(c, a).await;
        for _ in 0..10 {
            add_file(c).await;
        }
        send(c, b).await;
        remove(a, b).await;
        if others_sync {
            add_file(c).await;
            send(c, a).await;
        }
        let first = told(a, b);
        let by = b.key.device();
        let all = b.catalog.ops_after(&first).unwrap();
        let lacking = |op: &_| first.lacks(&OpBatch(vec![Clone::clone(op)])) == 1;
        let of_c: Vec<_> = all.0.into_iter().filter(lacking).collect();
        assert_eq!(of_c.len(), 10);
        // Its signature is its last bytes.
        let mut forged = OpBatch(of_c[..4].to_vec()).to_bytes();
        *forged.last_mut().unwrap() ^= 1;
        let mut said = vec![first.to_bytes()];
        for sent in [
            OpBatch(of_c[9..].to_vec()),
            OpBatch::from_bytes(&forged).unwrap(),
            OpBatch(of_c[5..].to_vec()),
            OpBatch(of_c.clone()),
        ] {
            a.catalog.merge_from_removed(by, sent).await.unwrap();
            said.push(told(a, b).to_bytes());
        }
        // Not past a gap, nor past what is not signed.
        assert_eq!(said[0], said[1]);
        assert_eq!(told(a, b), first.with(&OpBatch(of_c.clone())));
        assert_eq!(said[2], first.with(&OpBatch(of_c[..3].to_vec())).to_bytes());
        assert_eq!(said[2], said[3]);
        heard.push(said);
    }
    assert_eq!(heard[0], heard[1]);
}

/// The numbers told stay the same where the removal first taken in stops
/// counting and a later one does not.
#[tokio::test]
async fn a_removed_device_is_told_the_same_whichever_removal_counts() {
    let devices = library(5).await;
    let [a, b, c, d, e] = &devices[..] else {
        unreachable!()
    };
    remove(d, c).await;
    remove(c, b).await;
    remove(e, b).await;
    send(c, a).await;
    let before = told(a, b);
    add_file(a).await;
    send(e, a).await;
    send(d, a).await;
    assert!(a.catalog.read(Removed).unwrap().contains(&c.key.device()));
    assert_eq!(told(a, b), before);
    // One not removed, as when its approval stopped counting: only what it
    // says itself.
    let mut said = a.catalog.frontier().unwrap().to_bytes();
    for device in said[8..].chunks_mut(40) {
        device[32..].copy_from_slice(&u64::MAX.to_le_bytes());
    }
    assert_eq!(told(a, a).to_bytes(), said);
}

/// A Device the one asked never heard of, let in by the one removed: all it
/// did arrives, over several batches too.
#[tokio::test]
async fn a_removed_device_hands_over_what_a_device_not_heard_of_did() {
    let devices = library(2).await;
    let (a, b, d) = (&devices[0], &devices[1], device(4));
    let approve = |of: &Device| {
        vec![Fact::DeviceApproved {
            device: of.key.device(),
        }]
    };
    b.catalog.record(Origin::User, approve(&d)).await.unwrap();
    d.catalog.record(Origin::User, approve(b)).await.unwrap();
    for _ in 0..60 {
        add_file(&d).await;
    }
    send(&d, b).await;
    remove(a, b).await;
    assert!(!hand_over_in(b, a, 2).await);
    assert!(hand_over_in(b, a, 12).await);
}

/// What a Device sent while no removal named it is not taken as handed over:
/// it was told just what it said, and removed later it still hands over all.
#[tokio::test]
async fn nothing_is_noted_of_a_device_before_a_removal_names_it() {
    let devices = library(3).await;
    let (a, b, c) = (&devices[0], &devices[1], &devices[2]);
    send(c, a).await;
    for _ in 0..20 {
        add_file(c).await;
    }
    send(c, b).await;
    hand_over(b, a).await;
    assert!(
        !a.catalog
            .frontier()
            .unwrap()
            .includes(&b.catalog.frontier().unwrap())
    );
    remove(a, b).await;
    assert!(hand_over_in(b, a, 12).await);
}
