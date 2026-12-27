//! Jobs and their leases (ADR 0006), Proton Stores, and the offsite Copy
//! a Rule can ask for.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileId, Job, JobId, JobKind, JobProgress, Jobs,
    KeptInVaults, LibraryId, LibraryRule, Origin, Placements, Rule, StoreId, StoreKind, Stores,
    VersionId, Waiting, WaitingCopy,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);
const LEASE: Duration = Duration::from_secs(60);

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

impl Device {
    fn at(&self, ms: u64) {
        self.clock.0.store(ms, Ordering::SeqCst);
    }

    async fn record(&self, facts: Vec<Fact>) -> fridrive_catalog::Result<()> {
        self.catalog.record(Origin::User, facts).await.map(drop)
    }
}

fn device(n: u8) -> Device {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let catalog = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[n; 32]),
        clock.clone(),
    )
    .unwrap();
    Device { catalog, clock }
}

fn id(n: u8) -> fridrive_catalog::DeviceId {
    DeviceKey::from_bytes(&[n; 32]).device()
}

/// Two Devices of one Library that hold each other's changes so far.
async fn two() -> (Device, Device) {
    let (a, b) = (device(1), device(2));
    let both = || {
        vec![
            Fact::DeviceApproved { device: id(1) },
            Fact::DeviceApproved { device: id(2) },
        ]
    };
    a.record(both()).await.unwrap();
    b.record(both()).await.unwrap();
    (a, b)
}

async fn send(from: &Device, to: &Device) {
    let batch = from
        .catalog
        .ops_after(&to.catalog.frontier().unwrap())
        .unwrap();
    to.catalog.merge(batch).await.unwrap();
}

/// A File with one Version, a Vault, a Proton Store and a Copy Job of the
/// Version to it.
async fn copy_job(device: &Device) -> (VersionId, StoreId, JobId) {
    let (file, version, proton, job) = (
        FileId::new(),
        VersionId::new(),
        StoreId::new(),
        JobId::new(),
    );
    device
        .record(vec![
            Fact::FileAdded {
                file,
                path: "/home/me/tax.pdf".into(),
            },
            Fact::VersionAdded {
                file,
                version,
                path: "/home/me/tax.pdf".into(),
                content: vec![1],
                size: 1,
                modified_ms: 1,
            },
            Fact::StoreAdded {
                store: proton,
                kind: StoreKind::Proton {
                    device: id(1),
                    folder: "/my-files/FriDrive".into(),
                },
            },
            Fact::JobWanted {
                job,
                kind: JobKind::Copy {
                    version,
                    store: proton,
                },
            },
        ])
        .await
        .unwrap();
    (version, proton, job)
}

#[tokio::test]
async fn a_proton_store_is_recorded_offsite_and_syncs() {
    let (a, b) = two().await;
    let (_, proton, _) = copy_job(&a).await;
    send(&a, &b).await;
    for device in [&a, &b] {
        let stores = device.catalog.read(Stores).unwrap();
        assert_eq!(stores.len(), 1);
        assert_eq!(stores[0].store, proton);
        assert_eq!(
            stores[0].kind,
            StoreKind::Proton {
                device: id(1),
                folder: "/my-files/FriDrive".into()
            }
        );
        assert!(stores[0].kind.offsite());
        assert_eq!(stores[0].kind.device(), id(1));
    }
    // The same folder again, by the same Device, is the same Store.
    let twin = a
        .record(vec![Fact::StoreAdded {
            store: StoreId::new(),
            kind: StoreKind::Proton {
                device: id(1),
                folder: "/my-files/FriDrive".into(),
            },
        }])
        .await
        .unwrap_err()
        .to_string();
    assert!(twin.contains("already recorded"), "{twin}");
}

#[tokio::test]
async fn a_rule_can_ask_for_an_offsite_copy() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, proton, _) = copy_job(&a).await;
    let (vault, disk) = (StoreId::new(), StoreId::new());
    a.record(vec![
        Fact::StoreAdded {
            store: vault,
            kind: StoreKind::Vault {
                device: id(1),
                vault: [1; 16],
            },
        },
        Fact::StoreAdded {
            store: disk,
            kind: StoreKind::LocalDisk {
                device: id(1),
                path: "/media/backup".into(),
            },
        },
        Fact::RuleSet {
            min_copies: 2,
            media: 1,
            offsite: 1,
        },
        Fact::CopyAdded {
            version,
            store: vault,
        },
        Fact::CopyAdded {
            version,
            store: disk,
        },
    ])
    .await
    .unwrap();
    // The disk holds the Catalog Copy that reads it (#197).
    map_waiting(&a.catalog).await;
    let rule = a.catalog.read(LibraryRule).unwrap().unwrap();
    assert_eq!(
        rule,
        Rule {
            min_copies: 2,
            media: 1,
            offsite: 1
        }
    );
    let stores = a.catalog.read(Stores).unwrap();
    let placement = || a.catalog.read(Placements).unwrap().remove(0);
    // Two Copies, but none offsite: one more is needed, offsite.
    assert!(rule.lacks_offsite(&placement(), &stores));
    assert_eq!(rule.missing(&placement(), &stores), 1);

    a.record(vec![Fact::CopyAdded {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    map_waiting(&a.catalog).await;
    assert!(!rule.lacks_offsite(&placement(), &stores));
    assert_eq!(rule.missing(&placement(), &stores), 0);

    // Without the offsite part, two Copies anywhere meet it again.
    a.record(vec![Fact::RuleSet {
        min_copies: 2,
        media: 1,
        offsite: 0,
    }])
    .await
    .unwrap();
    let rule = a.catalog.read(LibraryRule).unwrap().unwrap();
    assert_eq!(rule.offsite, 0);
}

/// The Copies waiting in `device`'s Catalog, by Version and Store.
fn waiting(device: &Device) -> Vec<(VersionId, StoreId)> {
    (device.catalog.read(Waiting).unwrap().into_iter())
        .map(|w| (w.version, w.store))
        .collect()
}

/// `CopiesMapped` for every Copy waiting in `device`'s Catalog in `store`,
/// as it names them now.
fn mapped(device: &Device, store: StoreId) -> Fact {
    let copies = (device.catalog.read(Waiting).unwrap().into_iter())
        .filter(|w| w.store == store)
        .map(|w| (w.version, w.recorded_ms))
        .collect();
    Fact::CopiesMapped { store, copies }
}

/// A Copy in a Store counts on every Device once the Device that reaches
/// the Store says the Store holds the Catalog Copy that reads it (#197),
/// and only that Device can say so.
#[tokio::test]
async fn a_copy_in_a_store_counts_once_its_catalog_copy_is_there() {
    let (a, b) = two().await;
    let (version, proton, _) = copy_job(&a).await;
    a.record(vec![Fact::CopyAdded {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    send(&a, &b).await;
    for device in [&a, &b] {
        let placement = device.catalog.read(Placements).unwrap().remove(0);
        assert_eq!(placement.stores, vec![]);
        assert_eq!(placement.unmapped, vec![proton]);
        assert_eq!(waiting(device), vec![(version, proton)]);
    }
    let recorded_ms = a.catalog.read(Waiting).unwrap()[0].recorded_ms;
    assert_eq!(
        a.catalog.read(Waiting).unwrap(),
        vec![WaitingCopy {
            version,
            store: proton,
            recorded_ms,
            recorded_by: Some(id(1)),
        }]
    );
    // B does not reach the Store, so cannot say what it holds.
    assert!(b.record(vec![mapped(&b, proton)]).await.is_err());

    a.record(vec![mapped(&a, proton)]).await.unwrap();
    send(&a, &b).await;
    for device in [&a, &b] {
        let placement = device.catalog.read(Placements).unwrap().remove(0);
        assert_eq!(placement.stores, vec![proton]);
        assert_eq!(placement.unmapped, vec![]);
        assert_eq!(waiting(device), vec![]);
    }

    // Lost and put again, it waits for a Catalog Copy again.
    a.at(2_000);
    a.record(vec![Fact::CopyLost {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    a.at(3_000);
    a.record(vec![Fact::CopyAdded {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    assert_eq!(waiting(&a), vec![(version, proton)]);
}

/// A Catalog Copy put while its Copy was lost and put again names the
/// Copy as it was when read: the Copy put again, whose map it may lack,
/// still waits.
#[tokio::test]
async fn a_catalog_copy_read_before_a_copy_was_put_again_does_not_count_it() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, proton, _) = copy_job(&a).await;
    let copy = Fact::CopyAdded {
        version,
        store: proton,
    };
    a.record(vec![copy.clone()]).await.unwrap();
    let read = mapped(&a, proton);
    a.at(2_000);
    let lost = Fact::CopyLost {
        version,
        store: proton,
    };
    a.record(vec![lost]).await.unwrap();
    a.at(3_000);
    a.record(vec![copy]).await.unwrap();
    a.record(vec![read]).await.unwrap();
    assert_eq!(waiting(&a), vec![(version, proton)]);
}

/// A Store reached by another Device now, as a disk moved to it or a
/// recovered Device taking over a Proton Store (ADR 0023): the Device
/// reaching it now counts the Copies the other recorded there (#197).
#[tokio::test]
async fn the_device_reaching_a_store_now_counts_the_copies_another_recorded_there() {
    let (a, b) = two().await;
    let (version, proton, _) = copy_job(&a).await;
    a.record(vec![Fact::CopyAdded {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    send(&a, &b).await;
    b.at(2_000);
    b.record(vec![Fact::ProtonReached {
        store: proton,
        device: id(2),
        folder: "/my-files/FriDrive".into(),
    }])
    .await
    .unwrap();
    send(&b, &a).await;
    // A reaches it no more.
    assert!(a.record(vec![mapped(&a, proton)]).await.is_err());

    b.record(vec![mapped(&b, proton)]).await.unwrap();
    send(&b, &a).await;
    for device in [&a, &b] {
        assert_eq!(waiting(device), vec![]);
        let placement = device.catalog.read(Placements).unwrap().remove(0);
        assert_eq!(placement.stores, vec![proton]);
    }
}

/// Another Device's loss of the Copy, merged after the Copy was counted
/// but stamped between, leaves it lost on every Device.
#[tokio::test]
async fn a_loss_merged_out_of_order_between_a_copy_and_its_count_leaves_it_lost() {
    let (a, b) = two().await;
    let (version, proton, _) = copy_job(&a).await;
    a.record(vec![Fact::CopyAdded {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    send(&a, &b).await;
    b.at(2_000);
    b.record(vec![Fact::CopyLost {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    a.at(3_000);
    a.record(vec![mapped(&a, proton)]).await.unwrap();
    send(&a, &b).await;
    send(&b, &a).await;
    for device in [&a, &b] {
        let placement = device.catalog.read(Placements).unwrap().remove(0);
        assert_eq!(placement.stores, vec![]);
        assert_eq!(placement.unmapped, vec![]);
    }
}

#[tokio::test]
async fn a_catalog_made_before_copies_waited_for_their_catalog_copy_makes_them_wait() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let open = || {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
        let catalog = Catalog::open(
            Db::File(path.clone()),
            LIBRARY,
            DeviceKey::from_bytes(&[1; 32]),
            clock.clone(),
        )
        .unwrap();
        Device { catalog, clock }
    };
    let a = open();
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, proton, _) = copy_job(&a).await;
    a.record(vec![Fact::CopyAdded {
        version,
        store: proton,
    }])
    .await
    .unwrap();
    drop(a);
    // As a Catalog made before Copies waited, where the Copy counted.
    let db = rusqlite::Connection::open(&path).unwrap();
    // Nor did it keep what is out of reach.
    for n in 0..9 {
        db.execute_batch(&format!("DROP TRIGGER out_of_reach_{n}"))
            .unwrap();
    }
    db.execute_batch("DROP TABLE out_of_reach").unwrap();
    db.execute_batch("DROP INDEX copies_waiting; ALTER TABLE copies DROP COLUMN mapped")
        .unwrap();
    drop(db);

    // Built again from the log, as on every Device: the Copy waits until
    // the Device reaching its Store puts its Catalog Copy there.
    let again = open();
    assert_eq!(waiting(&again), vec![(version, proton)]);
    again.record(vec![mapped(&again, proton)]).await.unwrap();
    let placement = again.catalog.read(Placements).unwrap().remove(0);
    assert_eq!(placement.stores, vec![proton]);
}

#[tokio::test]
async fn a_job_is_claimed_renewed_and_finished_with_its_results() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, proton, job) = copy_job(&a).await;
    let jobs = a.catalog.read(Jobs).unwrap();
    assert_eq!(
        jobs,
        vec![Job {
            job,
            kind: JobKind::Copy {
                version,
                store: proton
            },
            wanted_ms: 1_000,
            claim: None,
        }]
    );

    // Only a Job into the Store named, that `pick` takes, is claimed.
    let elsewhere = a.catalog.claim(StoreId::new(), |_| true, LEASE).await;
    assert_eq!(elsewhere.unwrap(), None);
    let none = a.catalog.claim(proton, |_| false, LEASE).await.unwrap();
    assert_eq!(none, None);
    let mut lease = a
        .catalog
        .claim(proton, |_| true, LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lease.job.job, job);
    assert_eq!(lease.until_ms, 61_000);
    // Claimed again soon after, as when taken up again after a failure: the
    // same lease, and nothing new to sync.
    let frontier = a.catalog.frontier().unwrap();
    a.at(20_000);
    let again = a
        .catalog
        .claim(proton, |_| true, LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.until_ms, 61_000);
    assert_eq!(a.catalog.frontier().unwrap(), frontier);
    a.at(1_000);
    assert_eq!(
        a.catalog.read(Jobs).unwrap()[0].claim,
        Some((id(1), 61_000))
    );

    a.at(31_000);
    assert!(a.catalog.renew(&mut lease, LEASE).await.unwrap());
    assert_eq!(lease.until_ms, 91_000);

    let still_held = a
        .catalog
        .finish(
            lease,
            vec![Fact::CopyAdded {
                version,
                store: proton,
            }],
        )
        .await
        .unwrap();
    assert!(still_held);
    assert_eq!(a.catalog.read(Jobs).unwrap(), vec![]);
    // Counted once Proton holds the Catalog Copy that reads it (#197).
    assert_eq!(
        a.catalog.read(Placements).unwrap()[0].unmapped,
        vec![proton]
    );
    // An ended Job is claimed by no one again.
    assert_eq!(
        a.catalog.claim(proton, |_| true, LEASE).await.unwrap(),
        None
    );
}

/// A claim takes a Store's Jobs in the order they were wanted, and none of
/// a retired Store, which no longer wants them.
#[tokio::test]
async fn a_claim_takes_the_job_wanted_first_and_none_of_a_retired_store() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, proton, first) = copy_job(&a).await;
    let second = JobId::new();
    a.record(vec![Fact::JobWanted {
        job: second,
        kind: JobKind::Copy {
            version,
            store: proton,
        },
    }])
    .await
    .unwrap();

    let lease = a.catalog.claim(proton, |_| true, LEASE).await.unwrap();
    assert_eq!(lease.unwrap().job.job, first);
    let lease = a.catalog.claim(proton, |j| j.job != first, LEASE).await;
    assert_eq!(lease.unwrap().unwrap().job.job, second);

    a.record(vec![Fact::StoreRetired { store: proton }])
        .await
        .unwrap();
    assert_eq!(
        a.catalog.claim(proton, |_| true, LEASE).await.unwrap(),
        None
    );
}

/// A Job whose Store was retired since it was claimed is held no more:
/// it is neither renewed nor finished as held.
#[tokio::test]
async fn a_job_of_a_store_retired_since_it_was_claimed_is_held_no_more() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (_, proton, _) = copy_job(&a).await;
    let mut lease = (a.catalog.claim(proton, |_| true, LEASE).await)
        .unwrap()
        .unwrap();
    a.record(vec![Fact::StoreRetired { store: proton }])
        .await
        .unwrap();
    assert!(!a.catalog.renew(&mut lease, LEASE).await.unwrap());
    assert!(!a.catalog.finish(lease, vec![]).await.unwrap());
}

#[tokio::test]
async fn a_job_held_elsewhere_waits_until_its_lease_lapses() {
    let (a, b) = two().await;
    let (_, proton, job) = copy_job(&a).await;
    send(&a, &b).await;

    let mut by_a = a
        .catalog
        .claim(proton, |_| true, LEASE)
        .await
        .unwrap()
        .unwrap();
    send(&a, &b).await;
    // Held by A until 61 s.
    assert_eq!(
        b.catalog.claim(proton, |_| true, LEASE).await.unwrap(),
        None
    );

    // A disappears; once its lease lapses, B takes the Job.
    b.at(61_000);
    let by_b = b
        .catalog
        .claim(proton, |_| true, LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_b.job.job, job);
    assert_eq!(by_b.until_ms, 121_000);

    // A comes back and learns it lost the Job: it renews nothing.
    send(&b, &a).await;
    a.at(62_000);
    assert!(!a.catalog.renew(&mut by_a, LEASE).await.unwrap());
    assert_eq!(
        a.catalog.read(Jobs).unwrap()[0].claim,
        Some((id(2), 121_000))
    );
    // Its results still count, as every Job is safe to do twice.
    assert!(!a.catalog.finish(by_a, vec![]).await.unwrap());
    send(&a, &b).await;
    assert_eq!(b.catalog.read(Jobs).unwrap(), vec![]);
}

#[tokio::test]
async fn a_copy_kept_after_its_job_ended_is_not_recorded() {
    let d = device(1);
    d.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, _, _) = copy_job(&d).await;
    let vault = StoreId::new();
    let kind = StoreKind::Vault {
        device: id(1),
        vault: [1; 16],
    };
    let job = JobId::new();
    d.record(vec![
        Fact::StoreAdded { store: vault, kind },
        Fact::JobWanted {
            job,
            kind: JobKind::Copy {
                version,
                store: vault,
            },
        },
    ])
    .await
    .unwrap();
    let lease = (d.catalog.claim(vault, |j| j.job == job, LEASE).await)
        .unwrap()
        .unwrap();
    // While the Vault downloads it, a Store gives the Copy after all.
    d.record(vec![Fact::JobEnded { job }]).await.unwrap();
    let before = d.catalog.read(Placements).unwrap();

    let copy = Fact::CopyAdded {
        version,
        store: vault,
    };
    assert!(!d.catalog.finish_held(lease, vec![copy]).await.unwrap());
    assert_eq!(d.catalog.read(Placements).unwrap(), before);
}

#[tokio::test]
async fn of_two_claims_made_at_once_the_newer_holds_the_job_everywhere() {
    let (a, b) = two().await;
    let (_, proton, _) = copy_job(&a).await;
    send(&a, &b).await;
    a.at(5_000);
    b.at(6_000);
    let mut by_a = a
        .catalog
        .claim(proton, |_| true, LEASE)
        .await
        .unwrap()
        .unwrap();
    let mut by_b = b
        .catalog
        .claim(proton, |_| true, LEASE)
        .await
        .unwrap()
        .unwrap();
    send(&a, &b).await;
    send(&b, &a).await;
    for device in [&a, &b] {
        assert_eq!(
            device.catalog.read(Jobs).unwrap()[0].claim,
            Some((id(2), 66_000))
        );
    }
    assert!(!a.catalog.renew(&mut by_a, LEASE).await.unwrap());
    assert!(b.catalog.renew(&mut by_b, LEASE).await.unwrap());
}

#[tokio::test]
async fn a_job_needs_a_known_version_store_and_id() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, proton, job) = copy_job(&a).await;
    for refused in [
        Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version: VersionId::new(),
                store: proton,
            },
        },
        Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version,
                store: StoreId::new(),
            },
        },
        Fact::JobWanted {
            job,
            kind: JobKind::Copy {
                version,
                store: StoreId::new(),
            },
        },
        Fact::JobClaimed {
            job: JobId::new(),
            until_ms: 1,
        },
        Fact::JobEnded { job: JobId::new() },
    ] {
        assert!(
            a.record(vec![refused.clone()]).await.is_err(),
            "{refused:?}"
        );
    }
    // Wanted again, it is the same Job.
    a.record(vec![Fact::JobWanted {
        job,
        kind: JobKind::Copy {
            version,
            store: proton,
        },
    }])
    .await
    .unwrap();
    assert_eq!(a.catalog.read(Jobs).unwrap().len(), 1);
}

#[tokio::test]
async fn a_job_is_stuck_once_it_and_its_stores_progress_on_the_jobs_ahead_are_a_day_old() {
    const DAY: u64 = 86_400_000;
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (_, proton, first) = copy_job(&a).await;
    let file = a.catalog.read(Placements).unwrap()[0].file;
    let stuck_at = |a: &Device, job: JobId| {
        let jobs = a.catalog.read(Jobs).unwrap();
        let job = jobs.iter().find(|j| j.job == job).unwrap();
        let progress = a.catalog.read(JobProgress).unwrap().get(&job.job).copied();
        job.stuck_at(progress, DAY)
    };
    // A new Version of the File, and a Job to put it in Proton if asked.
    let version = async |a: &Device, n: u8, job: Option<JobId>| {
        let version = VersionId::new();
        let mut facts = vec![Fact::VersionAdded {
            file,
            version,
            path: "/home/me/tax.pdf".into(),
            content: vec![n],
            size: 1,
            modified_ms: u64::from(n),
        }];
        if let Some(job) = job {
            facts.push(Fact::JobWanted {
                job,
                kind: JobKind::Copy {
                    version,
                    store: proton,
                },
            });
        }
        a.record(facts).await.unwrap();
        version
    };

    // Never claimed: stuck a day after it was wanted.
    assert_eq!(stuck_at(&a, first), 1_000 + DAY);
    // Claimed and tried again, as on a full Store its Device keeps trying:
    // claims are not progress.
    a.at(DAY / 4);
    a.catalog
        .claim(proton, |_| true, LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stuck_at(&a, first), 1_000 + DAY);
    // Nor is a Copy recorded there with no Job, as each Version saved into
    // a Device's own Vault.
    let saved = version(&a, 2, None).await;
    a.record(vec![Fact::CopyAdded {
        version: saved,
        store: proton,
    }])
    .await
    .unwrap();
    assert_eq!(stuck_at(&a, first), 1_000 + DAY);

    // A Job wanted later waits a day itself, however old the first, and
    // the Store taking it, but not the first, is no progress on the first:
    // a Store with room for small Versions but not a large one.
    a.at(DAY / 2);
    let (second, third) = (JobId::new(), JobId::new());
    let small = version(&a, 3, Some(second)).await;
    a.at(DAY / 2 + 1);
    version(&a, 4, Some(third)).await;
    assert_eq!(stuck_at(&a, third), DAY / 2 + 1 + DAY);
    a.at(DAY - 10);
    let lease = a
        .catalog
        .claim(proton, |j| j.job == second, LEASE)
        .await
        .unwrap()
        .unwrap();
    let copy = Fact::CopyAdded {
        version: small,
        store: proton,
    };
    a.catalog.finish(lease, vec![copy]).await.unwrap();
    assert_eq!(stuck_at(&a, first), 1_000 + DAY);
    // A Store working through a backlog: each Job ended with its Copy puts
    // off the Jobs behind it, however old.
    assert_eq!(stuck_at(&a, third), 2 * DAY - 10);

    // A Copy lost is no progress, as on a failing disk.
    a.at(DAY);
    a.record(vec![Fact::CopyLost {
        version: small,
        store: proton,
    }])
    .await
    .unwrap();
    assert!(stuck_at(&a, third) <= 2 * DAY - 10);
}

#[tokio::test]
async fn a_copy_is_kept_in_a_vault_only_when_recorded_while_a_copy_job_into_it_was_open() {
    let (a, b) = two().await;
    let (version, proton, _) = copy_job(&a).await;
    let vault = StoreId::new();
    a.record(vec![Fact::StoreAdded {
        store: vault,
        kind: StoreKind::Vault {
            device: id(1),
            vault: [1; 16],
        },
    }])
    .await
    .unwrap();
    let kept = |d: &Device| d.catalog.read(KeptInVaults).unwrap();
    let job_into = |store| Fact::JobWanted {
        job: JobId::new(),
        kind: JobKind::Copy { version, store },
    };
    let copy = |store| Fact::CopyAdded { version, store };
    let lost = Fact::CopyLost {
        version,
        store: vault,
    };
    let finish = async |d: &Device, store: StoreId| {
        let pick = |j: &Job| j.kind == JobKind::Copy { version, store };
        let lease = d.catalog.claim(store, pick, LEASE).await.unwrap().unwrap();
        d.catalog.finish(lease, vec![copy(store)]).await.unwrap();
    };

    // A Copy a Job put in another Store is no Vault's.
    finish(&a, proton).await;
    assert_eq!(kept(&a), vec![]);

    // A Job into the Vault ended unneeded, as once a Store could take the
    // Copy; the person then downloads the Version (`fri get`): not kept.
    a.record(vec![job_into(vault)]).await.unwrap();
    let open = a.catalog.read(Jobs).unwrap()[0].job;
    a.record(vec![Fact::JobEnded { job: open }]).await.unwrap();
    a.record(vec![copy(vault)]).await.unwrap();
    assert_eq!(kept(&a), vec![]);

    // Got by the person while a Job into the Vault is open but held by no
    // one: not kept.
    a.record(vec![lost.clone(), job_into(vault)]).await.unwrap();
    a.record(vec![copy(vault)]).await.unwrap();
    assert_eq!(kept(&a), vec![]);

    // Gone, then kept by its Job: kept, on every Device.
    a.record(vec![lost.clone()]).await.unwrap();
    finish(&a, vault).await;
    assert_eq!(kept(&a), vec![(version, vault)]);
    send(&a, &b).await;
    assert_eq!(kept(&b), vec![(version, vault)]);

    // Released, then got again by the person: not kept.
    a.record(vec![lost.clone()]).await.unwrap();
    assert_eq!(kept(&a), vec![]);
    a.record(vec![copy(vault)]).await.unwrap();
    assert_eq!(kept(&a), vec![]);
    send(&a, &b).await;
    assert_eq!(kept(&b), vec![]);

    // Counted lost, then recorded again by its Vault's Device while it
    // holds a Job into it, which the same change ends first, as the Mover
    // does: not kept.
    a.record(vec![lost, job_into(vault)]).await.unwrap();
    let pick = |j: &Job| {
        j.kind
            == JobKind::Copy {
                version,
                store: vault,
            }
    };
    let lease = a.catalog.claim(vault, pick, LEASE).await.unwrap().unwrap();
    a.record(vec![Fact::JobEnded { job: lease.job.job }, copy(vault)])
        .await
        .unwrap();
    assert_eq!(kept(&a), vec![]);
    send(&a, &b).await;
    assert_eq!(kept(&b), vec![]);
}

#[tokio::test]
async fn a_catalog_made_before_kept_copies_were_told_apart_finds_them_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let open = || {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
        let catalog = Catalog::open(
            Db::File(path.clone()),
            LIBRARY,
            DeviceKey::from_bytes(&[1; 32]),
            clock.clone(),
        )
        .unwrap();
        Device { catalog, clock }
    };
    let a = open();
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, _, _) = copy_job(&a).await;
    let vault = StoreId::new();
    let kind = JobKind::Copy {
        version,
        store: vault,
    };
    a.record(vec![
        Fact::StoreAdded {
            store: vault,
            kind: StoreKind::Vault {
                device: id(1),
                vault: [1; 16],
            },
        },
        Fact::JobWanted {
            job: JobId::new(),
            kind,
        },
    ])
    .await
    .unwrap();
    let lease = (a.catalog.claim(vault, |j| j.kind == kind, LEASE).await)
        .unwrap()
        .unwrap();
    let copy = Fact::CopyAdded {
        version,
        store: vault,
    };
    a.catalog.finish(lease, vec![copy]).await.unwrap();
    drop(a);
    // As a Catalog made before kept Copies were told apart.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP INDEX copies_kept; ALTER TABLE copies DROP COLUMN kept")
        .unwrap();
    drop(db);

    let again = open();
    assert_eq!(
        again.catalog.read(KeptInVaults).unwrap(),
        vec![(version, vault)]
    );
}

/// A Vault of Device 1, holding the Version as a last resort: its Copy
/// recorded by the Job keeping it there.
async fn kept_in_vault(d: &Device, version: VersionId) -> StoreId {
    let vault = StoreId::new();
    d.record(vec![Fact::StoreAdded {
        store: vault,
        kind: StoreKind::Vault {
            device: id(1),
            vault: [1; 16],
        },
    }])
    .await
    .unwrap();
    kept_by_job(d, version, vault).await;
    vault
}

/// Keeps `version` in `vault` through a Copy Job, as the last resort does.
async fn kept_by_job(d: &Device, version: VersionId, vault: StoreId) {
    let kind = JobKind::Copy {
        version,
        store: vault,
    };
    d.record(vec![Fact::JobWanted {
        job: JobId::new(),
        kind,
    }])
    .await
    .unwrap();
    let lease = (d.catalog.claim(vault, |j| j.kind == kind, LEASE).await)
        .unwrap()
        .unwrap();
    let copy = Fact::CopyAdded {
        version,
        store: vault,
    };
    assert!(d.catalog.finish_held(lease, vec![copy]).await.unwrap());
    assert_eq!(
        d.catalog.read(KeptInVaults).unwrap(),
        vec![(version, vault)]
    );
}

/// What a Device reads of one Version: its kept Copies and its Stores.
type Seen = (Vec<(VersionId, StoreId)>, Vec<StoreId>);

/// A's Vault keeps a Version at 2_000 (B hears of it); at 3_000 `fri get`
/// on A finds the Copy its Job's worker recorded while it downloaded, so
/// its own `CopyAdded` changes nothing, and it records `CopyGot`. B, not
/// hearing of that, records `b_facts` at `b_at`. Then they sync, A's ops
/// reaching B first when `a_first`. Returns what each Device reads.
async fn got_while_b_acts(
    b_facts: fn(VersionId, StoreId) -> Vec<Fact>,
    b_at: u64,
    a_first: bool,
) -> [Seen; 2] {
    let (a, b) = two().await;
    let (version, _, _) = copy_job(&a).await;
    a.at(2_000);
    let vault = kept_in_vault(&a, version).await;
    send(&a, &b).await;
    a.at(3_000);
    let added = Fact::CopyAdded {
        version,
        store: vault,
    };
    let got = Fact::CopyGot {
        version,
        store: vault,
    };
    a.record(vec![added, got]).await.unwrap();
    assert_eq!(a.catalog.read(KeptInVaults).unwrap(), vec![]);
    b.at(b_at);
    b.record(b_facts(version, vault)).await.unwrap();
    if a_first {
        send(&a, &b).await;
        send(&b, &a).await;
    } else {
        send(&b, &a).await;
        send(&a, &b).await;
    }
    [&a, &b].map(|d| {
        let stores = d.catalog.read(Placements).unwrap()[0].stores.clone();
        (d.catalog.read(KeptInVaults).unwrap(), stores)
    })
}

#[tokio::test]
async fn a_kept_copy_the_person_gets_is_kept_no_more_on_every_device_in_any_order() {
    let lost = |version, store| vec![Fact::CopyLost { version, store }];
    let again = |version, store| {
        vec![
            Fact::CopyLost { version, store },
            Fact::CopyAdded { version, store },
        ]
    };
    for a_first in [true, false] {
        // B records the Copy gone, before `CopyGot` by clock or after: it
        // is gone on both Devices, kept nowhere.
        for at in [2_500, 3_500] {
            let [on_a, on_b] = got_while_b_acts(lost, at, a_first).await;
            assert_eq!(on_a, on_b);
            assert_eq!(on_a, (vec![], vec![]), "B at {at}");
        }
        // B records it gone and held again, holding no Job into the Vault:
        // held, kept nowhere.
        for at in [2_500, 3_500] {
            let [on_a, on_b] = got_while_b_acts(again, at, a_first).await;
            assert_eq!(on_a, on_b);
            assert!(
                on_a.0.is_empty() && on_a.1.len() == 1,
                "B at {at}: {on_a:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_release_planned_before_the_person_got_the_copy_is_dropped() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, _, _) = copy_job(&a).await;
    let vault = kept_in_vault(&a, version).await;
    let held = |d: &Device| d.catalog.read(Placements).unwrap()[0].stores.clone();

    // The Mover planned the release from a snapshot taken before `fri get`
    // recorded `CopyGot`, and records it after: nothing changes.
    assert!(a.catalog.got(version, vault).await.unwrap());
    (a.catalog.release(vault, |_| Ok(vec![version])).await).unwrap();
    assert_eq!(held(&a), vec![vault]);
    // Got already: nothing more to get.
    assert!(!a.catalog.got(version, vault).await.unwrap());

    // A Copy still kept is released.
    a.record(vec![Fact::CopyLost {
        version,
        store: vault,
    }])
    .await
    .unwrap();
    kept_by_job(&a, version, vault).await;
    (a.catalog.release(vault, |_| Ok(vec![version])).await).unwrap();
    assert_eq!(held(&a), vec![]);
}

#[tokio::test]
async fn the_person_gets_no_copy_released_first() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, _, _) = copy_job(&a).await;
    let vault = kept_in_vault(&a, version).await;

    // The Mover's release commits between `fri get` reading the Copy kept
    // and recording `CopyGot`: nothing is got, and `fri get` says nothing
    // of keeping it.
    (a.catalog.release(vault, |_| Ok(vec![version])).await).unwrap();
    assert!(!a.catalog.got(version, vault).await.unwrap());
    assert_eq!(a.catalog.read(Placements).unwrap()[0].stores, vec![]);
    let ops = a.catalog.ops_after(&Default::default()).unwrap().0.len();
    assert!(!a.catalog.got(version, vault).await.unwrap());
    assert_eq!(
        a.catalog.ops_after(&Default::default()).unwrap().0.len(),
        ops
    );
}

#[tokio::test]
async fn a_copy_got_is_an_op_kind_of_its_own() {
    let a = device(1);
    a.record(vec![Fact::DeviceApproved { device: id(1) }])
        .await
        .unwrap();
    let (version, _, _) = copy_job(&a).await;
    let vault = kept_in_vault(&a, version).await;
    let before = a.catalog.frontier().unwrap();
    a.record(vec![Fact::CopyGot {
        version,
        store: vault,
    }])
    .await
    .unwrap();
    let mut batch = a.catalog.ops_after(&before).unwrap();
    // The newest op is the claim.
    batch.0.drain(..batch.0.len() - 1);
    // After the Device (32 bytes), its number, clock time and count, and
    // time (8, 8, 4 and 8), the body's length (8), then the body: a kind
    // no FriDrive before it knows, so it holds the op back as unreadable
    // (`log::decode`'s `unknown op kind`), and keeps counting the Copy as
    // kept, which loses nothing.
    let bytes = batch.to_bytes();
    let at = 8 + 32 + 8 + 8 + 4 + 8;
    let len = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    let mut expected = vec![22];
    expected.extend_from_slice(&version.0);
    expected.extend_from_slice(&vault.0);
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
