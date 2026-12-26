use std::cmp::Reverse;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Answer, Catalog, Clock, Db, DeviceId, DeviceKey, Fact, FileAt, FileId, Files, FilesById,
    FilesFrom, Frontier, Get, HeldBack, JobId, JobKind, Jobs, LastSent, LibraryId, LibraryRule,
    Listed, Media, MergeReport, OpBatch, Origin, OutOfReach, OutOfReachWithout, Placements, Reason,
    Removed, ReviewQueue, StoreId, StoreKind, Stores, Summary, VersionId, Versions, Waiting,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);
use proptest::prelude::*;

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
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000 * u64::from(n))));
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

/// Sends `to` every change `from` holds that `to` lacks.
async fn send(from: &Device, to: &Device) -> MergeReport {
    let batch = from
        .catalog
        .ops_after(&to.catalog.frontier().unwrap())
        .unwrap();
    to.catalog.merge(batch).await.unwrap()
}

fn held_back(device: &Device, reason: Reason) -> Vec<HeldBack> {
    vec![HeldBack {
        device: device.key.device(),
        reason,
    }]
}

/// A first Device that approved the others, each of which approved it, as
/// when they joined, and that now hold its changes.
async fn library(n: u8) -> Vec<Device> {
    let devices: Vec<Device> = (1..=n).map(device).collect();
    let all = devices
        .iter()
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

const PATHS: [&str; 3] = ["/l/a", "/l/b", "/l/c"];
const DISKS: [&str; 2] = ["/mnt/x", "/mnt/y"];

/// Everything a Catalog answers about the records written in a run.
fn snapshot(catalog: &Catalog, ids: &Ids) -> String {
    let mut out = format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n",
        catalog.read(Jobs).unwrap(),
        catalog.read(ReviewQueue).unwrap(),
        catalog.read(Removed).unwrap(),
        catalog.read(Summary).unwrap(),
        catalog.read(Stores).unwrap(),
        catalog.read(LibraryRule).unwrap(),
        catalog.read(Placements).unwrap(),
    );
    // Kept in step by triggers, it is what a look at the whole Library finds.
    let unreached = catalog.read(OutOfReach).unwrap().versions;
    let looked_for = catalog.read(OutOfReachWithout(vec![])).unwrap();
    assert_eq!(unreached, looked_for);
    for file in &ids.files {
        out += &format!(
            "{:?} {:?}\n",
            catalog.read(Get(*file)).unwrap(),
            catalog.read(Versions(*file)).unwrap()
        );
    }
    for path in PATHS {
        out += &format!("{:?}\n", catalog.read(FileAt(PathBuf::from(path))).unwrap());
    }
    for trashed in [false, true] {
        out += &format!("{:?}\n", newest(catalog, ids, trashed));
    }
    out
}

/// The Files as `FilesFrom` lists them, the newest first, which must be as
/// what is known of each says, however the changes came in.
fn newest(catalog: &Catalog, ids: &Ids, trashed: bool) -> Vec<Listed> {
    let mut known: Vec<_> = (ids.files.iter())
        .filter_map(|&file| {
            // One that joined another is that one, listed once.
            let itself = catalog.read(FilesById(vec![file])).unwrap().pop()?;
            let since = catalog.read(Get(file)).unwrap()?.trashed_ms;
            let changed = catalog.read(Versions(file)).unwrap().pop();
            let at_ms = since.or(changed.map(|v| v.recorded_ms)).unwrap_or(0);
            (since.is_some() == trashed).then_some((at_ms, itself))
        })
        .collect();
    known.sort_by_key(|(at_ms, l)| (Reverse(*at_ms), l.path.clone(), l.file.0));
    let known: Vec<Listed> = known.into_iter().map(|(_, listed)| listed).collect();
    let listed = catalog.read(FilesFrom {
        after: None,
        query: None,
        trashed,
        newest: true,
        unreached: false,
        most: usize::MAX,
        within: usize::MAX,
    });
    let listed = listed.unwrap().files;
    assert_eq!(listed, known);
    listed
}

/// What a full rebuild of Device `n`'s `catalog` answers: a new Catalog of
/// that Device takes in every change `catalog` holds at once, so it applies
/// them all in order from the first.
async fn rebuilt(catalog: &Catalog, n: u8, ids: &Ids) -> String {
    let clock = Arc::new(ManualClock(AtomicU64::new(u64::MAX / 2)));
    let fresh = Catalog::open(Db::Memory, LIBRARY, DeviceKey::from_bytes(&[n; 32]), clock).unwrap();
    let all = catalog.ops_after(&Frontier::default()).unwrap();
    let report = fresh.merge(all).await.unwrap();
    assert_eq!(
        (report.held_back, report.forged, report.rewound),
        (vec![], 0, 0)
    );
    snapshot(&fresh, ids)
}

#[derive(Default)]
struct Ids {
    devices: Vec<DeviceId>,
    files: Vec<FileId>,
    versions: Vec<VersionId>,
    stores: Vec<StoreId>,
    jobs: Vec<JobId>,
}

#[derive(Debug, Clone)]
enum Write {
    AddFile(usize),
    /// A new File beside the `n`th one, at its path.
    AddBeside(usize),
    /// Answers the question about the `n`th File; true for the same File.
    Answer(usize, bool),
    Move(usize, usize),
    AddVersion(usize, u8),
    Trash(usize),
    PutBack(usize),
    AddVault,
    ReplaceVault(usize),
    AddDisk(usize),
    MoveDisk(usize, usize),
    /// Says the `n`th Store is on its Device's own disk, or not.
    StoreMedia(usize, bool),
    /// The writing Device now reaches the `n`th Store, at a disk path.
    Reach(usize, usize),
    CopyAdded(usize, usize),
    CopyLost(usize, usize),
    /// The Copies waiting in the `n`th Store count now.
    CopiesMapped(usize),
    Rule(u32, u32, u32),
    AddProton(usize),
    WantJob(usize, usize),
    /// Claims the `n`th Job until the given time.
    ClaimJob(usize, u64),
    EndJob(usize),
    Remove(usize),
}

#[derive(Debug, Clone)]
enum Step {
    Write(usize, Write),
    /// Wall clocks drift, and sometimes go backwards.
    Clock(usize, u64),
    /// `from` sends `to` its changes, shuffled by `seed`, some twice, cut
    /// into batches; changes after one not yet delivered wait for later.
    Send {
        from: usize,
        to: usize,
        seed: u64,
    },
}

fn write() -> impl Strategy<Value = Write> {
    prop_oneof![
        12 => any_write(),
        1 => (0..3usize).prop_map(Write::Remove),
    ]
}

fn any_write() -> impl Strategy<Value = Write> {
    let i = || 0..8usize;
    prop_oneof![
        (0..PATHS.len()).prop_map(Write::AddFile),
        i().prop_map(Write::AddBeside),
        (i(), any::<bool>()).prop_map(|(f, same)| Write::Answer(f, same)),
        (i(), 0..PATHS.len()).prop_map(|(f, p)| Write::Move(f, p)),
        (i(), any::<u8>()).prop_map(|(f, b)| Write::AddVersion(f, b)),
        i().prop_map(Write::Trash),
        i().prop_map(Write::PutBack),
        Just(Write::AddVault),
        i().prop_map(Write::ReplaceVault),
        (0..DISKS.len()).prop_map(Write::AddDisk),
        (i(), 0..DISKS.len()).prop_map(|(s, p)| Write::MoveDisk(s, p)),
        (i(), any::<bool>()).prop_map(|(s, own)| Write::StoreMedia(s, own)),
        (i(), 0..DISKS.len()).prop_map(|(s, p)| Write::Reach(s, p)),
        (i(), i()).prop_map(|(v, s)| Write::CopyAdded(v, s)),
        (i(), i()).prop_map(|(v, s)| Write::CopyLost(v, s)),
        i().prop_map(Write::CopiesMapped),
        (1..4u32, 1..4u32, 0..4u32).prop_map(|(n, m, k)| Write::Rule(n, m.min(n), k.min(n))),
        (0..DISKS.len()).prop_map(Write::AddProton),
        (i(), i()).prop_map(|(v, s)| Write::WantJob(v, s)),
        (i(), 0..6_000u64).prop_map(|(j, until)| Write::ClaimJob(j, until)),
        i().prop_map(Write::EndJob),
    ]
}

fn step(devices: usize) -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (0..devices, write()).prop_map(|(d, w)| Step::Write(d, w)),
        1 => (0..devices, 0..6_000u64).prop_map(|(d, ms)| Step::Clock(d, ms)),
        2 => (0..devices, 0..devices, any::<u64>())
            .prop_map(|(from, to, seed)| Step::Send { from, to, seed }),
    ]
}

/// Picks the `i`th of `ids`, wrapping, if there are any.
fn pick<T: Copy>(ids: &[T], i: usize) -> Option<T> {
    (!ids.is_empty()).then(|| ids[i % ids.len()])
}

fn fact(device: &Device, write: &Write, ids: &mut Ids) -> Option<Fact> {
    let me = device.key.device();
    Some(match write {
        Write::AddFile(p) => {
            let file = FileId::new();
            ids.files.push(file);
            Fact::FileAdded {
                file,
                path: PATHS[*p].into(),
            }
        }
        Write::AddBeside(f) => {
            let beside = pick(&ids.files, *f)?;
            let path = device.catalog.read(Get(beside)).unwrap()?.path?;
            let file = FileId::new();
            ids.files.push(file);
            Fact::FileAddedBeside { file, path, beside }
        }
        Write::Answer(f, same) => Fact::Answered {
            file: pick(&ids.files, *f)?,
            answer: match same {
                true => Answer::SameFile,
                false => Answer::DifferentFiles,
            },
        },
        Write::Move(f, p) => Fact::FileMoved {
            file: pick(&ids.files, *f)?,
            path: PATHS[*p].into(),
        },
        Write::AddVersion(f, b) => {
            let version = VersionId::new();
            ids.versions.push(version);
            Fact::VersionAdded {
                file: pick(&ids.files, *f)?,
                version,
                path: PATHS[usize::from(*b) % PATHS.len()].into(),
                content: vec![*b],
                size: 1,
                modified_ms: u64::from(*b),
            }
        }
        Write::Trash(f) => Fact::FileTrashed {
            file: pick(&ids.files, *f)?,
        },
        Write::PutBack(f) => Fact::FilePutBack {
            file: pick(&ids.files, *f)?,
        },
        Write::AddVault => {
            let store = StoreId::new();
            ids.stores.push(store);
            Fact::StoreAdded {
                store,
                kind: StoreKind::Vault {
                    device: me,
                    vault: [1; 16],
                },
            }
        }
        Write::ReplaceVault(s) => Fact::VaultReplaced {
            store: pick(&ids.stores, *s)?,
            vault: FileId::new().0,
        },
        Write::AddDisk(p) => {
            let store = StoreId::new();
            ids.stores.push(store);
            Fact::StoreAdded {
                store,
                kind: StoreKind::LocalDisk {
                    device: me,
                    path: DISKS[*p].into(),
                },
            }
        }
        Write::MoveDisk(s, p) => Fact::StoreMoved {
            store: pick(&ids.stores, *s)?,
            path: DISKS[*p].into(),
        },
        Write::StoreMedia(s, own) => Fact::StoreMedia {
            store: pick(&ids.stores, *s)?,
            media: match own {
                true => Media::DeviceDisk,
                false => Media::ExternalDisk,
            },
        },
        Write::Reach(s, p) => Fact::StoreReached {
            store: pick(&ids.stores, *s)?,
            device: me,
            path: DISKS[*p].into(),
        },
        Write::CopyAdded(v, s) => Fact::CopyAdded {
            version: pick(&ids.versions, *v)?,
            store: pick(&ids.stores, *s)?,
        },
        Write::CopyLost(v, s) => Fact::CopyLost {
            version: pick(&ids.versions, *v)?,
            store: pick(&ids.stores, *s)?,
        },
        Write::CopiesMapped(s) => {
            let store = pick(&ids.stores, *s)?;
            let mut waiting = device.catalog.read(Waiting).unwrap();
            waiting.retain(|w| w.store == store);
            let copies = waiting.iter().map(|w| (w.version, w.recorded_ms));
            Fact::CopiesMapped {
                store,
                copies: copies.collect(),
            }
        }
        Write::Rule(n, m, k) => Fact::RuleSet {
            min_copies: *n,
            media: *m,
            offsite: *k,
        },
        Write::AddProton(p) => {
            let store = StoreId::new();
            ids.stores.push(store);
            Fact::StoreAdded {
                store,
                kind: StoreKind::Proton {
                    device: me,
                    folder: format!("/my-files{}", DISKS[*p]),
                },
            }
        }
        Write::WantJob(v, s) => {
            let job = JobId::new();
            ids.jobs.push(job);
            Fact::JobWanted {
                job,
                kind: JobKind::Copy {
                    version: pick(&ids.versions, *v)?,
                    store: pick(&ids.stores, *s)?,
                },
            }
        }
        Write::ClaimJob(j, until_ms) => Fact::JobClaimed {
            job: pick(&ids.jobs, *j)?,
            until_ms: *until_ms,
        },
        Write::EndJob(j) => Fact::JobEnded {
            job: pick(&ids.jobs, *j)?,
        },
        Write::Remove(d) => Fact::DeviceRemoved {
            device: pick(&ids.devices, *d)?,
        },
    })
}

/// A small deterministic shuffle, so a failing case replays exactly.
fn shuffled<T: Clone>(items: &[T], mut seed: u64) -> Vec<T> {
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut out = items.to_vec();
    for i in (1..out.len()).rev() {
        out.swap(i, (next() % (i as u64 + 1)) as usize);
    }
    // Some changes arrive twice.
    let twice: Vec<T> = out.iter().step_by(3).cloned().collect();
    out.extend(twice);
    out
}

async fn run(steps: Vec<Step>) {
    let devices = library(3).await;
    let mut ids = Ids {
        devices: devices.iter().map(|d| d.key.device()).collect(),
        ..Ids::default()
    };
    for step in steps {
        match step {
            Step::Write(d, write) => {
                if let Some(fact) = fact(&devices[d], &write, &mut ids) {
                    // A Fact this Device may not record is refused whole.
                    let _ = devices[d].catalog.record(Origin::User, vec![fact]).await;
                }
            }
            Step::Clock(d, ms) => devices[d].clock.0.store(ms, Ordering::SeqCst),
            Step::Send { from, to, seed } => {
                let n = to as u8 + 1;
                let (from, to) = (&devices[from], &devices[to]);
                let batch = from
                    .catalog
                    .ops_after(&to.catalog.frontier().unwrap())
                    .unwrap();
                let ops = shuffled(&batch.0, seed | 1);
                for part in ops.chunks(ops.len().div_ceil(3).max(1)) {
                    let report = to.catalog.merge(OpBatch(part.to_vec())).await.unwrap();
                    assert_eq!(report.held_back, vec![]);
                    // Taking back only the changes after an older one gives
                    // what applying every change from the first does.
                    assert_eq!(
                        snapshot(&to.catalog, &ids),
                        rebuilt(&to.catalog, n, &ids).await
                    );
                }
            }
        }
    }
    // Everyone sends everyone what they lack until nothing is new.
    loop {
        let mut added = 0;
        for from in &devices {
            for to in &devices {
                let report = send(from, to).await;
                assert_eq!(report.held_back, vec![]);
                added += report.added;
            }
        }
        if added == 0 {
            break;
        }
    }
    for (n, device) in (1..).zip(&devices) {
        assert_eq!(
            snapshot(&device.catalog, &ids),
            rebuilt(&device.catalog, n, &ids).await
        );
    }
    // Every File is in one of the two lists, and those not in the Trash
    // share a path only while a question about them waits.
    let catalog = &devices[0].catalog;
    let asked: Vec<FileId> = (catalog.read(ReviewQueue).unwrap().iter())
        .map(|q| q.file)
        .collect();
    let mut taken = std::collections::HashSet::new();
    for listed in catalog.read(Files).unwrap() {
        if !asked.contains(&listed.file) {
            assert!(taken.insert(listed.path.clone()), "{listed:?} shares it");
        }
    }
    for file in &ids.files {
        if let Some(record) = catalog.read(Get(*file)).unwrap() {
            assert!(record.path.is_some(), "{file} is in no list");
        }
    }
    let first = snapshot(&devices[0].catalog, &ids);
    for other in &devices[1..] {
        assert_eq!(snapshot(&other.catalog, &ids), first);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn catalogs_that_exchange_changes_in_any_order_converge(
        steps in prop::collection::vec(step(3), 1..60)
    ) {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(run(steps));
    }
}

#[tokio::test]
async fn the_newest_change_wins() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    a.clock.0.store(5_000, Ordering::SeqCst);
    b.clock.0.store(9_000, Ordering::SeqCst);
    b.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 3,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    a.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 2,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    send(a, b).await;
    send(b, a).await;
    for d in &devices {
        assert_eq!(d.catalog.read(LibraryRule).unwrap().unwrap().min_copies, 3);
    }
}

#[tokio::test]
async fn a_catalog_from_before_changes_could_be_taken_back_merges_older_ones_right() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let open = |clock: Arc<ManualClock>| {
        let key = DeviceKey::from_bytes(&[1; 32]);
        Catalog::open(Db::File(path.clone()), LIBRARY, key, clock).unwrap()
    };
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let mut a = Device {
        catalog: open(clock.clone()),
        clock,
        key: DeviceKey::from_bytes(&[1; 32]),
    };
    let b = device(2);
    let approve = |d: &Device| Fact::DeviceApproved {
        device: d.key.device(),
    };
    a.catalog
        .record(Origin::User, vec![approve(&a), approve(&b)])
        .await
        .unwrap();
    b.catalog
        .record(Origin::User, vec![approve(&a)])
        .await
        .unwrap();
    send(&a, &b).await;
    send(&b, &a).await;
    let ids = Ids {
        stores: (0..4).map(|_| StoreId::new()).collect(),
        ..Ids::default()
    };
    let disk = |store: StoreId, d: &Device| Fact::StoreAdded {
        store,
        kind: StoreKind::LocalDisk {
            device: d.key.device(),
            path: PathBuf::from(format!("/mnt/{store}")),
        },
    };
    a.clock.0.store(5_000, Ordering::SeqCst);
    let newer = disk(ids.stores[0], &a);
    a.catalog.record(Origin::User, vec![newer]).await.unwrap();
    // As an Agent from before the rewind log left it.
    a.catalog = device(9).catalog;
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE rewind; DROP TABLE rewind_upto;")
        .unwrap();
    drop(db);
    a.catalog = open(a.clock.clone());

    b.clock.0.store(4_000, Ordering::SeqCst);
    let older = disk(ids.stores[1], &b);
    b.catalog.record(Origin::User, vec![older]).await.unwrap();
    assert_eq!(send(&b, &a).await.rewound, 1);
    assert_eq!(
        snapshot(&a.catalog, &ids),
        rebuilt(&a.catalog, 1, &ids).await
    );

    // An older Agent merges a change older than the newest, building the
    // tables again without touching the rewind log.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE kept AS SELECT * FROM rewind;
         CREATE TABLE kept_upto AS SELECT * FROM rewind_upto;",
    )
    .unwrap();
    b.clock.0.store(3_000, Ordering::SeqCst);
    let oldest = disk(ids.stores[2], &b);
    b.catalog.record(Origin::User, vec![oldest]).await.unwrap();
    send(&b, &a).await;
    a.catalog = device(9).catalog;
    db.execute_batch(
        "DELETE FROM rewind; INSERT INTO rewind SELECT * FROM kept;
         DELETE FROM rewind_upto; INSERT INTO rewind_upto SELECT * FROM kept_upto;
         DROP TABLE kept; DROP TABLE kept_upto;",
    )
    .unwrap();
    drop(db);
    a.catalog = open(a.clock.clone());

    b.clock.0.store(2_000, Ordering::SeqCst);
    let older_still = disk(ids.stores[3], &b);
    b.catalog
        .record(Origin::User, vec![older_still])
        .await
        .unwrap();
    send(&b, &a).await;
    assert_eq!(
        snapshot(&a.catalog, &ids),
        rebuilt(&a.catalog, 1, &ids).await
    );
}

#[tokio::test]
async fn a_change_made_after_another_wins_even_by_a_slower_clock() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    a.clock.0.store(9_000, Ordering::SeqCst);
    a.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 3,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    send(a, b).await;
    // B's clock is behind A's, but B saw A's change before making its own.
    b.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 1,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    send(b, a).await;
    for d in &devices {
        assert_eq!(d.catalog.read(LibraryRule).unwrap().unwrap().min_copies, 1);
    }
}

#[tokio::test]
async fn changes_from_a_device_not_approved_are_refused() {
    let devices = library(1).await;
    let a = &devices[0];
    let stranger = device(9);
    stranger
        .catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 4,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    let report = send(&stranger, a).await;
    assert_eq!(report.held_back, held_back(&stranger, Reason::NotApproved));
    assert_eq!(a.catalog.read(LibraryRule).unwrap(), None);
}

#[tokio::test]
async fn a_device_approved_by_an_approved_device_is_approved() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let c = device(3);
    let approve_c = Fact::DeviceApproved {
        device: c.key.device(),
    };
    b.catalog
        .record(Origin::User, vec![approve_c])
        .await
        .unwrap();
    let approve_b = Fact::DeviceApproved {
        device: b.key.device(),
    };
    c.catalog
        .record(Origin::User, vec![approve_b])
        .await
        .unwrap();
    send(b, &c).await;
    c.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 2,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    // A has not approved C itself, but C's changes come with B's approval.
    send(&c, a).await;
    assert_eq!(a.catalog.read(LibraryRule).unwrap().unwrap().min_copies, 2);
}

#[tokio::test]
async fn a_change_not_signed_by_the_device_it_names_is_refused() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    b.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 4,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    let mut bytes = b
        .catalog
        .ops_after(&a.catalog.frontier().unwrap())
        .unwrap()
        .to_bytes();
    *bytes.last_mut().unwrap() ^= 1; // the last change's signature
    let forged = OpBatch::from_bytes(&bytes).unwrap();
    let report = a.catalog.merge(forged).await.unwrap();
    assert_eq!((report.held_back, report.forged), (vec![], 1));
    assert_eq!(a.catalog.read(LibraryRule).unwrap(), None);
    // The genuine change still comes in, and a forged copy of a change
    // already held does not make B look like it reused a number.
    let genuine = send(b, a).await;
    assert_eq!((genuine.held_back, genuine.forged), (vec![], 0));
    let report = a
        .catalog
        .merge(OpBatch::from_bytes(&bytes).unwrap())
        .await
        .unwrap();
    assert_eq!((report.held_back, report.forged), (vec![], 1));
}

#[tokio::test]
async fn a_frontier_and_a_batch_survive_being_carried_as_bytes() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let file = FileId::new();
    b.catalog
        .record(
            Origin::User,
            vec![
                Fact::FileAdded {
                    file,
                    path: "/l/a".into(),
                },
                Fact::VersionAdded {
                    file,
                    version: VersionId::new(),
                    path: "/l/a".into(),
                    content: b"sealed".to_vec(),
                    size: 6,
                    modified_ms: 1,
                },
            ],
        )
        .await
        .unwrap();
    let frontier = a.catalog.frontier().unwrap();
    let carried = Frontier::from_bytes(&frontier.to_bytes()).unwrap();
    assert_eq!(carried, frontier);
    let batch = b.catalog.ops_after(&carried).unwrap();
    let carried = OpBatch::from_bytes(&batch.to_bytes()).unwrap();
    a.catalog.merge(carried).await.unwrap();
    assert_eq!(
        a.catalog.read(Versions(file)).unwrap(),
        b.catalog.read(Versions(file)).unwrap()
    );
}

/// A Library's Catalog as written before Catalogs kept a change log.
fn catalog_from_before_the_log(path: &std::path::Path, me: &DeviceKey, ids: &Ids) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE devices (id BLOB PRIMARY KEY, approved_at_ms INTEGER NOT NULL);
         CREATE TABLE files (id BLOB PRIMARY KEY, path BLOB UNIQUE, added_at_ms INTEGER NOT NULL);
         CREATE TABLE versions (seq INTEGER PRIMARY KEY, id BLOB NOT NULL UNIQUE,
             file BLOB NOT NULL REFERENCES files (id), path BLOB NOT NULL, content BLOB NOT NULL,
             size INTEGER NOT NULL, modified_ms INTEGER NOT NULL, recorded_ms INTEGER NOT NULL);
         CREATE TABLE trash (file BLOB PRIMARY KEY REFERENCES files (id), trashed_ms INTEGER NOT NULL);
         CREATE TABLE stores (id BLOB PRIMARY KEY, kind TEXT NOT NULL, device BLOB NOT NULL,
             path BLOB, vault BLOB, added_at_ms INTEGER NOT NULL);
         CREATE TABLE rule (one INTEGER PRIMARY KEY CHECK (one = 1), min_copies INTEGER NOT NULL);
         CREATE TABLE copies (version BLOB NOT NULL REFERENCES versions (id),
             store BLOB NOT NULL REFERENCES stores (id), recorded_ms INTEGER NOT NULL,
             held INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (version, store));",
    )
    .unwrap();
    let me = me.device().0;
    let [kept, moved_onto] = [ids.files[0].0, ids.files[1].0];
    let [v1, v2] = [ids.versions[0].0, ids.versions[1].0];
    let [vault, disk] = [ids.stores[0].0, ids.stores[1].0];
    db.execute("INSERT INTO devices VALUES (?1, 100)", [me.as_slice()])
        .unwrap();
    db.execute(
        "INSERT INTO stores VALUES (?1, 'vault', ?2, NULL, ?3, 110), (?4, 'local_disk', ?2, CAST('/mnt/x' AS BLOB), NULL, 120)",
        rusqlite::params![vault.as_slice(), me.as_slice(), [5u8; 16].as_slice(), disk.as_slice()],
    )
    .unwrap();
    // A File another was moved onto, so it is at no path, and the File now there.
    db.execute(
        "INSERT INTO files VALUES (?1, NULL, 200), (?2, CAST('/l/a' AS BLOB), 210)",
        [kept.as_slice(), moved_onto.as_slice()],
    )
    .unwrap();
    // Its Versions were recorded while the clock went backwards.
    db.execute(
        "INSERT INTO versions (id, file, path, content, size, modified_ms, recorded_ms)
         VALUES (?1, ?3, CAST('/l/a' AS BLOB), X'01', 1, 1, 300), (?2, ?3, CAST('/l/a' AS BLOB), X'02', 1, 2, 250)",
        [v1.as_slice(), v2.as_slice(), kept.as_slice()],
    )
    .unwrap();
    db.execute("INSERT INTO trash VALUES (?1, 400)", [kept.as_slice()])
        .unwrap();
    db.execute(
        "INSERT INTO copies VALUES (?1, ?3, 500, 1), (?2, ?3, 510, 0), (?2, ?4, 520, 1)",
        [
            v1.as_slice(),
            v2.as_slice(),
            vault.as_slice(),
            disk.as_slice(),
        ],
    )
    .unwrap();
    db.execute("INSERT INTO rule VALUES (1, 2)", []).unwrap();
}

#[tokio::test]
async fn a_catalog_from_before_the_log_shares_all_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let key = DeviceKey::from_bytes(&[1; 32]);
    let ids = Ids {
        files: vec![FileId::new(), FileId::new()],
        versions: vec![VersionId::new(), VersionId::new()],
        stores: vec![StoreId::new(), StoreId::new()],
        ..Ids::default()
    };
    catalog_from_before_the_log(&path, &key, &ids);
    let clock = Arc::new(ManualClock(AtomicU64::new(9_000)));
    let old = Device {
        catalog: Catalog::open(
            Db::File(path),
            LIBRARY,
            DeviceKey::from_bytes(&[1; 32]),
            clock.clone(),
        )
        .unwrap(),
        clock,
        key,
    };
    let before = snapshot(&old.catalog, &ids);
    // Where it was when it went to the Trash, as its Versions tell.
    let kept = old.catalog.read(Get(ids.files[0])).unwrap().unwrap();
    assert_eq!(
        (kept.path, kept.trashed_ms),
        (Some("/l/a".into()), Some(400))
    );

    let new = device(2);
    let approve_old = Fact::DeviceApproved {
        device: old.key.device(),
    };
    new.catalog
        .record(Origin::User, vec![approve_old])
        .await
        .unwrap();
    let approve_new = Fact::DeviceApproved {
        device: new.key.device(),
    };
    old.catalog
        .record(Origin::User, vec![approve_new])
        .await
        .unwrap();
    send(&old, &new).await;
    // A change older than the new Device's own makes it take back the whole log.
    send(&new, &old).await;
    assert_eq!(
        snapshot(&old.catalog, &ids),
        before.replace("devices: 1", "devices: 2")
    );
    assert_eq!(snapshot(&new.catalog, &ids), snapshot(&old.catalog, &ids));
}

/// One not in the Trash either was in no list: another File was moved over
/// it, so it goes there, as of its newest Version.
#[tokio::test]
async fn a_file_a_catalog_from_before_the_log_has_at_no_path_is_in_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let key = || DeviceKey::from_bytes(&[1; 32]);
    let ids = Ids {
        files: vec![FileId::new(), FileId::new()],
        versions: vec![VersionId::new(), VersionId::new()],
        stores: vec![StoreId::new(), StoreId::new()],
        ..Ids::default()
    };
    catalog_from_before_the_log(&path, &key(), &ids);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("DELETE FROM trash", []).unwrap();
    drop(db);
    let clock = Arc::new(ManualClock(AtomicU64::new(9_000)));
    let catalog = Catalog::open(Db::File(path), LIBRARY, key(), clock).unwrap();
    let kept = catalog.read(Get(ids.files[0])).unwrap().unwrap();
    assert_eq!(
        (kept.path, kept.trashed_ms),
        (Some("/l/a".into()), Some(250))
    );
}

#[tokio::test]
async fn files_added_at_one_path_on_two_devices_are_both_kept() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let (older, newer) = (FileId::new(), FileId::new());
    a.clock.0.store(5_000, Ordering::SeqCst);
    b.clock.0.store(6_000, Ordering::SeqCst);
    for (d, file) in [(a, older), (b, newer)] {
        let added = Fact::FileAdded {
            file,
            path: "/l/notes.txt".into(),
        };
        d.catalog.record(Origin::User, vec![added]).await.unwrap();
    }
    send(a, b).await;
    send(b, a).await;
    for d in &devices {
        let at = |path: &str| d.catalog.read(FileAt(PathBuf::from(path))).unwrap();
        assert_eq!(at("/l/notes.txt"), Some(newer));
        assert_eq!(at("/l/notes (conflict).txt"), Some(older));
    }
}

#[tokio::test]
async fn a_device_reusing_its_change_numbers_is_refused() {
    let devices = library(1).await;
    let a = &devices[0];
    // B's Catalog is rolled back after A took in its change; its key survives.
    let first = device(2);
    let again = device(2);
    for d in [&first, &again] {
        let approve_a = Fact::DeviceApproved {
            device: a.key.device(),
        };
        d.catalog
            .record(Origin::User, vec![approve_a])
            .await
            .unwrap();
    }
    let rule = |min_copies| {
        vec![Fact::RuleSet {
            min_copies,
            media: 1,
            offsite: 0,
        }]
    };
    first.catalog.record(Origin::User, rule(2)).await.unwrap();
    again.catalog.record(Origin::User, rule(3)).await.unwrap();
    let approve_b = Fact::DeviceApproved {
        device: first.key.device(),
    };
    a.catalog
        .record(Origin::User, vec![approve_b])
        .await
        .unwrap();
    send(&first, a).await;
    let rolled_back = again.catalog.ops_after(&Default::default()).unwrap();
    let report = a.catalog.merge(rolled_back).await.unwrap();
    assert_eq!(report.held_back, held_back(&again, Reason::Reused));
    assert!(
        !report.taken_from.contains(&again.key.device()),
        "{report:?}"
    );
    assert_eq!(a.catalog.read(LibraryRule).unwrap().unwrap().min_copies, 2);
}

#[tokio::test]
async fn a_change_stamped_far_ahead_waits_for_the_clock() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let year = 365 * 24 * 60 * 60 * 1000;
    b.clock.0.store(year, Ordering::SeqCst);
    b.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 4,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    let report = send(b, a).await;
    assert_eq!(report.added, 1, "only B's approval of A");
    assert_eq!(report.held_back, held_back(b, Reason::Ahead));
    // B's changes were taken in up to the one held back: B is in both.
    assert_eq!(report.taken_from, [b.key.device()].into());
    assert_eq!(a.catalog.read(LibraryRule).unwrap(), None);
    // A batch of only B's later changes, without the one held back, takes
    // none in and holds none back: they follow a change not received.
    let held = b.catalog.ops_after(&a.catalog.frontier().unwrap()).unwrap();
    b.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 5,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    let mut later = b.catalog.ops_after(&a.catalog.frontier().unwrap()).unwrap();
    later.0.retain(|op| !held.0.contains(op));
    assert_eq!(later.0.len(), 1);
    let report = a.catalog.merge(later).await.unwrap();
    assert_eq!((report.held_back, report.taken_from), (vec![], [].into()));
    a.clock.0.store(year, Ordering::SeqCst);
    let report = send(b, a).await;
    assert_eq!(
        (report.added, report.taken_from),
        (2, [b.key.device()].into())
    );
    assert_eq!(a.catalog.read(LibraryRule).unwrap().unwrap().min_copies, 5);
}

#[tokio::test]
async fn two_devices_given_different_changes_with_one_number_find_out() {
    let devices = library(3).await;
    let (b, c) = (&devices[1], &devices[2]);
    // A's Catalog is rolled back after B took in its change; its key survives.
    let first = device(1);
    let again = device(1);
    for (a, to, min_copies) in [(&first, b, 2), (&again, c, 4)] {
        for d in &devices {
            let approve = Fact::DeviceApproved {
                device: d.key.device(),
            };
            a.catalog.record(Origin::User, vec![approve]).await.unwrap();
        }
        a.catalog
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
        send(a, to).await;
    }
    // B holds more of A's changes than C does.
    first
        .catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 5,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    send(&first, b).await;
    c.catalog
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 3,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    // B's and C's Frontiers match, yet each learns A's changes differ, and
    // still takes in the other's.
    let report = send(c, b).await;
    assert_eq!(report.held_back, held_back(&first, Reason::Reused));
    assert_eq!(b.catalog.read(LibraryRule).unwrap().unwrap().min_copies, 3);
    let report = send(b, c).await;
    assert_eq!(report.held_back, held_back(&first, Reason::Reused));
}

#[tokio::test]
async fn a_catalog_that_reused_a_number_holds_not_the_heads_another_holds_of_it() {
    let b = device(2);
    // A's Catalog is rolled back after B took in its change, and makes as
    // many changes again: their Frontiers match.
    let first = device(1);
    let again = device(1);
    let rule = |min_copies| Fact::RuleSet {
        min_copies,
        media: 1,
        offsite: 0,
    };
    let approve = Fact::DeviceApproved {
        device: first.key.device(),
    };
    b.catalog.record(Origin::User, vec![approve]).await.unwrap();
    first
        .catalog
        .record(Origin::User, vec![rule(2)])
        .await
        .unwrap();
    send(&first, &b).await;
    again
        .catalog
        .record(Origin::User, vec![rule(3)])
        .await
        .unwrap();
    let held = again.catalog.frontier().unwrap();
    assert!(b.catalog.frontier().unwrap().includes(&held));
    assert!(held.includes(&first.catalog.frontier().unwrap()));

    let me = again.key.device();
    let theirs = b.catalog.heads(Some(me)).unwrap();
    let theirs = fridrive_catalog::Heads::from_bytes(&theirs.to_bytes()).unwrap();
    assert_eq!(theirs.of(&[me]), theirs);
    assert_eq!(b.catalog.heads(None).unwrap().of(&[me]), theirs);
    assert!(!again.catalog.holds_heads(&theirs).unwrap());
    assert!(first.catalog.holds_heads(&theirs).unwrap());
    assert!(
        first
            .catalog
            .holds_heads(&first.catalog.heads(None).unwrap())
            .unwrap()
    );
}

#[tokio::test]
async fn a_file_added_where_another_was_moved_meanwhile_is_kept() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let (moved, added) = (FileId::new(), FileId::new());
    let at = |path: &str| Fact::FileAdded {
        file: moved,
        path: path.into(),
    };
    a.catalog
        .record(Origin::User, vec![at("/l/old.txt")])
        .await
        .unwrap();
    send(a, b).await;
    b.clock.0.store(5_000, Ordering::SeqCst);
    let add = Fact::FileAdded {
        file: added,
        path: "/l/notes.txt".into(),
    };
    b.catalog.record(Origin::User, vec![add]).await.unwrap();
    a.clock.0.store(6_000, Ordering::SeqCst);
    let mv = Fact::FileMoved {
        file: moved,
        path: "/l/notes.txt".into(),
    };
    a.catalog.record(Origin::User, vec![mv]).await.unwrap();
    send(a, b).await;
    send(b, a).await;
    for d in &devices {
        let at = |path: &str| d.catalog.read(FileAt(PathBuf::from(path))).unwrap();
        assert_eq!(at("/l/notes.txt"), Some(moved));
        assert_eq!(at("/l/notes (conflict).txt"), Some(added));
    }
}

#[tokio::test]
async fn a_move_over_a_file_this_device_knew_replaces_it_everywhere() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let (moved, replaced) = (FileId::new(), FileId::new());
    let added = |file, path: &str| Fact::FileAdded {
        file,
        path: path.into(),
    };
    a.catalog
        .record(
            Origin::User,
            vec![added(moved, "/l/a.tar.gz"), added(replaced, "/l/b.tar.gz")],
        )
        .await
        .unwrap();
    let mv = Fact::FileMoved {
        file: moved,
        path: "/l/b.tar.gz".into(),
    };
    a.catalog.record(Origin::User, vec![mv]).await.unwrap();
    send(a, b).await;
    for d in &devices {
        let replaced = d.catalog.read(Get(replaced)).unwrap().unwrap();
        assert_eq!(replaced.path, Some("/l/b.tar.gz".into()));
        assert!(replaced.trashed_ms.is_some());
        let aside = FileAt(PathBuf::from("/l/b (conflict).tar.gz"));
        assert_eq!(d.catalog.read(aside).unwrap(), None);
    }
}

#[tokio::test]
async fn a_conflict_name_keeps_the_extension() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    for (path, aside) in [
        (
            "/l/Shot at 10.15.32.png",
            "/l/Shot at 10.15.32 (conflict).png",
        ),
        ("/l/a.tar.gz", "/l/a (conflict).tar.gz"),
        ("/l/.profile", "/l/.profile (conflict)"),
    ] {
        let (older, newer) = (FileId::new(), FileId::new());
        for (d, file) in [(a, older), (b, newer)] {
            let added = Fact::FileAdded {
                file,
                path: path.into(),
            };
            d.catalog.record(Origin::User, vec![added]).await.unwrap();
        }
        send(a, b).await;
        let at = FileAt(PathBuf::from(aside));
        assert_eq!(b.catalog.read(at).unwrap(), Some(older), "{path}");
    }
}

#[tokio::test]
async fn changes_made_in_another_library_are_dropped() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    // The same Device key, in a Catalog of another Library.
    let elsewhere = Catalog::open(
        Db::Memory,
        LibraryId([9; 16]),
        DeviceKey::from_bytes(&[2; 32]),
        b.clock.clone(),
    )
    .unwrap();
    elsewhere
        .record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 4,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    let batch = elsewhere.ops_after(&a.catalog.frontier().unwrap()).unwrap();
    let report = a.catalog.merge(batch).await.unwrap();
    assert_eq!((report.added, report.forged), (0, 1));
    assert_eq!(a.catalog.read(LibraryRule).unwrap(), None);
}

#[test]
fn a_catalog_opens_only_for_its_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let key = || DeviceKey::from_bytes(&[1; 32]);
    drop(Catalog::open(Db::File(path.clone()), LIBRARY, key(), clock.clone()).unwrap());
    let other = Catalog::open(
        Db::File(path.clone()),
        LibraryId([9; 16]),
        key(),
        clock.clone(),
    );
    assert!(other.is_err());
    Catalog::open(Db::File(path), LIBRARY, key(), clock).unwrap();
}

#[tokio::test]
async fn a_catalog_from_before_changes_named_their_library_signs_them_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let key = || DeviceKey::from_bytes(&[1; 32]);
    {
        let old = Catalog::open(
            Db::File(path.clone()),
            LibraryId([9; 16]),
            key(),
            clock.clone(),
        )
        .unwrap();
        let me = key().device();
        old.record(Origin::User, vec![Fact::DeviceApproved { device: me }])
            .await
            .unwrap();
        old.record(
            Origin::User,
            vec![Fact::RuleSet {
                min_copies: 2,
                media: 1,
                offsite: 0,
            }],
        )
        .await
        .unwrap();
    }
    // As a Catalog made before it kept its Library.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("DROP TABLE library", []).unwrap();
    drop(db);

    let old = Device {
        catalog: Catalog::open(Db::File(path), LIBRARY, key(), clock.clone()).unwrap(),
        clock,
        key: key(),
    };
    let new = device(2);
    let approve_old = Fact::DeviceApproved {
        device: old.key.device(),
    };
    new.catalog
        .record(Origin::User, vec![approve_old])
        .await
        .unwrap();
    let report = send(&old, &new).await;
    assert_eq!((report.added, report.forged), (2, 0));
    assert_eq!(
        new.catalog.read(LibraryRule).unwrap().map(|r| r.min_copies),
        Some(2)
    );
}

/// D's Catalog is rolled back after B took in its first change, and the
/// copy that carries on gives C more changes than one batch holds, all
/// older than A's after them. B holds D's back for good, yet A's still
/// reach it before a round sends B nothing it lacks and B takes in
/// nothing, which is when a sync shows the two level (#108).
#[tokio::test]
async fn changes_held_back_filling_a_batch_keep_no_others_out() {
    let devices = library(4).await;
    let (a, b, c, d) = (&devices[0], &devices[1], &devices[2], &devices[3]);
    send(d, b).await;
    let again = device(4);
    for n in 0..8u8 {
        let file = FileId::new();
        let path = format!("/l/d{n}");
        let facts = vec![
            Fact::FileAdded {
                file,
                path: path.clone().into(),
            },
            Fact::VersionAdded {
                file,
                version: VersionId::new(),
                path: path.into(),
                content: vec![n; 100],
                size: 100,
                modified_ms: 0,
            },
        ];
        again.catalog.record(Origin::User, facts).await.unwrap();
    }
    send(&again, c).await;
    a.clock.0.store(100_000, Ordering::SeqCst);
    for n in 0..3 {
        let fact = Fact::FileAdded {
            file: FileId::new(),
            path: format!("/l/a{n}").into(),
        };
        a.catalog.record(Origin::User, vec![fact]).await.unwrap();
    }
    send(a, c).await;
    assert!(
        c.catalog
            .frontier()
            .unwrap()
            .includes(&a.catalog.frontier().unwrap())
    );

    let mut last = LastSent::default();
    let mut level = false;
    for _ in 0..100 {
        let theirs = b.catalog.frontier().unwrap();
        let batch = c.catalog.next_batch(&theirs, 400, &mut last).unwrap();
        let lacked = theirs.lacks(&batch);
        let report = b.catalog.merge(batch).await.unwrap();
        assert_eq!(report.held_back, held_back(d, Reason::Reused));
        if lacked == 0 && report.added == 0 {
            level = true;
            break;
        }
    }
    assert!(level, "never level");
    assert!(
        (b.catalog.frontier().unwrap()).includes(&a.catalog.frontier().unwrap()),
        "B shown level without A's changes"
    );
    // Left out only by what C noted: noted anew, D's changes go again.
    let theirs = b.catalog.frontier().unwrap();
    let batch = (c.catalog)
        .next_batch(&theirs, 400, &mut LastSent::default())
        .unwrap();
    assert!(theirs.lacks(&batch) > 0);
}

/// A batch B never took in, as when it restarted midway, is no change it
/// holds back: the next goes all the same, and B is never level while it
/// lacks one of A's changes (#108).
#[tokio::test]
async fn a_batch_lost_on_the_way_goes_again() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    send(b, a).await;
    for n in 0..3 {
        let fact = Fact::FileAdded {
            file: FileId::new(),
            path: format!("/l/{n}").into(),
        };
        a.catalog.record(Origin::User, vec![fact]).await.unwrap();
    }
    let mut last = LastSent::default();
    let theirs = b.catalog.frontier().unwrap();
    let lost = a.catalog.next_batch(&theirs, 1 << 20, &mut last).unwrap();
    assert!(theirs.lacks(&lost) > 0);
    loop {
        let theirs = b.catalog.frontier().unwrap();
        let batch = a.catalog.next_batch(&theirs, 1 << 20, &mut last).unwrap();
        if theirs.lacks(&batch) == 0 {
            break;
        }
        b.catalog.merge(batch).await.unwrap();
    }
    assert!(
        (b.catalog.frontier().unwrap()).includes(&a.catalog.frontier().unwrap()),
        "B shown level without A's changes"
    );
}

#[tokio::test]
async fn batches_cut_to_a_size_converge_over_several_rounds() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let mut ids = Ids::default();
    for (n, device) in [(0u64, a), (1, b), (2, a), (3, b), (4, a), (5, b)] {
        device.clock.0.store(10_000 + n, Ordering::SeqCst);
        let file = FileId::new();
        ids.files.push(file);
        let path = format!("/l/{n}");
        device
            .catalog
            .record(
                Origin::User,
                vec![
                    Fact::FileAdded {
                        file,
                        path: path.clone().into(),
                    },
                    Fact::VersionAdded {
                        file,
                        version: VersionId::new(),
                        path: path.into(),
                        content: vec![n as u8; 100],
                        size: 100,
                        modified_ms: n,
                    },
                ],
            )
            .await
            .unwrap();
    }
    // Room for about one change per batch, carried as bytes.
    let mut rounds = 0;
    loop {
        let mut added = 0;
        for (from, to) in [(a, b), (b, a)] {
            let batch = from
                .catalog
                .ops_after_within(&to.catalog.frontier().unwrap(), 400)
                .unwrap();
            let carried = OpBatch::from_bytes(&batch.to_bytes()).unwrap();
            let report = to.catalog.merge(carried).await.unwrap();
            assert_eq!((report.held_back, report.forged), (vec![], 0));
            added += report.added;
        }
        if added == 0 {
            break;
        }
        rounds += 1;
    }
    assert!(rounds > 2, "the changes took {rounds} rounds");
    assert_eq!(snapshot(&a.catalog, &ids), snapshot(&b.catalog, &ids));
    assert_eq!(a.catalog.read(Summary).unwrap().files, 6);
}

/// As the mailbox keeps track of what another Catalog holds without asking
/// it: what it lacks of a batch, what it holds once it takes one in, and
/// whether one Frontier holds all of another.
#[tokio::test]
async fn a_frontier_says_what_a_batch_brings_and_where_it_leads() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    send(b, a).await;
    let level = b.catalog.frontier().unwrap();
    assert_eq!(level, a.catalog.frontier().unwrap());
    for n in 0..5u64 {
        let file = FileId::new();
        let path = format!("/l/{n}");
        let fact = Fact::FileAdded {
            file,
            path: path.into(),
        };
        a.catalog.record(Origin::User, vec![fact]).await.unwrap();
    }
    let now = a.catalog.frontier().unwrap();
    assert!(now.includes(&level) && !level.includes(&now));
    // Level, nothing to bring, though the batch names where both stand.
    let nothing = a.catalog.ops_after(&now).unwrap();
    assert_eq!(now.lacks(&nothing), 0);
    assert_eq!(now.with(&nothing), now);
    // Cut short, the batch leads part of the way, and the next one the rest.
    let part = a.catalog.ops_after_within(&level, 400).unwrap();
    let lacked = level.lacks(&part);
    assert!(lacked > 0 && lacked < 5, "{lacked}");
    let after = level.with(&part);
    b.catalog.merge(part).await.unwrap();
    assert_eq!(b.catalog.frontier().unwrap(), after);
    let rest = a.catalog.ops_after(&after).unwrap();
    assert_eq!(after.lacks(&rest), 5 - lacked);
    assert_eq!(after.with(&rest), now);
}

/// As a Catalog Copy holds the log: whole once, then each change after it.
#[tokio::test]
async fn a_whole_log_and_the_changes_after_it_read_as_one_batch_rebuild_the_catalog() {
    let devices = library(2).await;
    let (a, b) = (&devices[0], &devices[1]);
    let mut bytes = a
        .catalog
        .ops_after(&Frontier::default())
        .unwrap()
        .to_bytes();
    let file = FileId::new();
    let facts = [
        Fact::FileAdded {
            file,
            path: "/l/a".into(),
        },
        Fact::FileMoved {
            file,
            path: "/l/b".into(),
        },
    ];
    for fact in facts {
        let then = a.catalog.frontier().unwrap();
        b.catalog.record(Origin::User, vec![fact]).await.unwrap();
        send(b, a).await;
        bytes.extend(a.catalog.ops_after(&then).unwrap().to_bytes());
    }

    let fresh = device(3);
    let founder = Fact::DeviceApproved {
        device: a.key.device(),
    };
    fresh
        .catalog
        .record(Origin::User, vec![founder])
        .await
        .unwrap();
    let report = fresh
        .catalog
        .merge(OpBatch::from_bytes(&bytes).unwrap())
        .await
        .unwrap();
    assert_eq!((report.held_back, report.forged), (vec![], 0));
    let moved = fresh.catalog.read(Get(file)).unwrap().unwrap();
    assert_eq!(moved.path, Some(PathBuf::from("/l/b")));
    bytes.pop();
    assert!(OpBatch::from_bytes(&bytes).is_err(), "cut short");
}

#[tokio::test]
async fn stores_added_on_two_devices_at_once_read_in_one_order_on_both() {
    // Whichever Device hears of the other's Store first, both list them in
    // the order of their changes, as the Planner ranks them (ADR 0022, P4):
    // an op older than one applied is applied again in its place.
    for a_hears_first in [true, false] {
        let devices = library(2).await;
        let (a, b) = (&devices[0], &devices[1]);
        a.clock.0.store(5_000, Ordering::SeqCst);
        b.clock.0.store(6_000, Ordering::SeqCst);
        for d in [b, a] {
            let added = Fact::StoreAdded {
                store: StoreId::new(),
                kind: StoreKind::Proton {
                    device: d.key.device(),
                    folder: "/my-files/FriDrive".into(),
                },
            };
            d.catalog.record(Origin::User, vec![added]).await.unwrap();
        }
        match a_hears_first {
            true => {
                send(b, a).await;
                send(a, b).await;
            }
            false => {
                send(a, b).await;
                send(b, a).await;
            }
        }
        let order = |d: &Device| -> Vec<DeviceId> {
            (d.catalog.read(Stores).unwrap().iter())
                .map(|s| s.kind.device())
                .collect()
        };
        assert_eq!(order(a), vec![a.key.device(), b.key.device()]);
        assert_eq!(order(b), order(a));
    }
}
