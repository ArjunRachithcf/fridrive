//! What is out of reach (`OutOfReach`, #391) against its condition written a
//! second time and looked for in the whole Library, over random writes on three
//! Devices that hear of each other in parts and out of order; and that no step
//! leaves more out of reach than `Placement::left_without` says before.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Answer, Catalog, Clock, Db, DeviceKey, Fact, FileId, LibraryId, OpBatch, Origin, OutOfReach,
    OutOfReachOf, Placements, StoreId, StoreKind, Stores, VersionId, Waiting, WithoutCopy,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);

struct ManualClock(AtomicU64);
impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Dev {
    catalog: Option<Catalog>,
    clock: Arc<ManualClock>,
    n: u8,
    path: PathBuf,
}

impl Dev {
    fn open(&mut self) {
        self.catalog = Some(
            Catalog::open(
                Db::File(self.path.clone()),
                LIBRARY,
                DeviceKey::from_bytes(&[self.n; 32]),
                self.clock.clone(),
            )
            .unwrap(),
        );
    }
    fn c(&self) -> &Catalog {
        self.catalog.as_ref().unwrap()
    }
    fn id(&self) -> fridrive_catalog::DeviceId {
        DeviceKey::from_bytes(&[self.n; 32]).device()
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

type Rows = BTreeSet<(Vec<u8>, Vec<u8>, i64)>;

fn rows(db: &rusqlite::Connection, sql: &str) -> Rows {
    db.prepare(sql)
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A Version is in reach when a Copy of it is held in a Store whose Device is
/// not removed, and either counts or was put by the very Device that has the
/// Store; or when none was told of yet and its Device can still tell.
const CONDITION: &str = "SELECT v.id, v.file, v.seq FROM versions v WHERE
    (SELECT count(*) FROM copies c JOIN stores s ON s.id = c.store
     WHERE c.version = v.id AND c.held = 1
       AND (SELECT count(*) FROM removed r WHERE r.device = s.device) = 0
       AND (c.mapped = 1 OR (c.recorded_by IS NOT NULL AND c.recorded_by = s.device))) = 0
    AND ((SELECT count(*) FROM copies c WHERE c.version = v.id) > 0
       OR v.recorded_by IS NULL
       OR (SELECT count(*) FROM removed r WHERE r.device = v.recorded_by) = 1)";

fn check(dev: &Dev, what: &str) {
    let db = rusqlite::Connection::open(&dev.path).unwrap();
    let table = rows(&db, "SELECT version, file, seq FROM out_of_reach");
    let want = rows(&db, CONDITION);
    assert_eq!(table, want, "table differs from the condition after {what}");
    let out = dev.c().read(OutOfReach).unwrap();
    let ids: BTreeSet<Vec<u8>> = table.iter().map(|r| r.0.clone()).collect();
    let api: BTreeSet<Vec<u8>> = out.versions.iter().map(|v| v.0.to_vec()).collect();
    assert_eq!(api, ids, "OutOfReach after {what}");
    let held: BTreeSet<(Vec<u8>, Vec<u8>, i64)> = rows(
        &db,
        "SELECT c.version, c.store, 0 FROM copies c JOIN stores s ON s.id = c.store
         WHERE c.held = 1 AND c.mapped = 1 AND s.kind != 'vault' AND s.device IN (SELECT device FROM removed)",
    );
    let held_out: Vec<_> = held.iter().filter(|h| ids.contains(&h.0)).collect();
    let held_versions: BTreeSet<_> = held_out.iter().map(|h| h.0.clone()).collect();
    assert_eq!(
        out.gone as usize,
        ids.len() - held_versions.len(),
        "gone after {what}"
    );
    let total: u64 = out.stores.iter().map(|s| s.1).sum();
    assert_eq!(total as usize, held_out.len(), "stores after {what}");
    let newest = |trashed: u8| {
        let sql = format!(
            "SELECT o.id, o.file, o.seq FROM ({CONDITION}) o
             WHERE o.seq = (SELECT max(seq) FROM versions WHERE file = o.file)
               AND (SELECT count(*) FROM files f WHERE f.id = o.file AND f.path IS NOT NULL) = 1
               AND (SELECT count(*) FROM trash t WHERE t.file = o.file) = {trashed}"
        );
        rows(&db, &sql).len() as u64
    };
    let counts = (out.newest, out.newest_trashed);
    assert_eq!(counts, (newest(0), newest(1)), "newest after {what}");
    let without = dev.c().read(WithoutCopy).unwrap();
    assert_eq!(without, out.newest > 0, "WithoutCopy after {what}");
    let files: BTreeSet<Vec<u8>> = table.iter().map(|r| r.1.clone()).collect();
    assert_eq!(out.files.len(), files.len(), "files after {what}");
}

/// The Versions with no Copy that counts left without the Stores `given_up`.
fn left_none(dev: &Dev, given_up: &[StoreId]) -> HashSet<VersionId> {
    let placements = dev.c().read(Placements).unwrap();
    (placements.iter().filter(|p| !p.left_without(given_up)))
        .map(|p| p.version)
        .collect()
}

/// What the step `fact` leaves out of reach at most, and with no Copy.
fn told(dev: &Dev, fact: &Fact) -> Option<[HashSet<VersionId>; 2]> {
    let stores = dev.c().read(Stores).unwrap();
    let vault = |kind: &StoreKind| matches!(kind, StoreKind::Vault { .. });
    let (gone, lost): (Vec<_>, Vec<_>) = match fact {
        Fact::DeviceRemoved { device } => {
            let its = || stores.iter().filter(|s| s.kind.device() == *device);
            let vaults = its().filter(|s| vault(&s.kind));
            (
                its().map(|s| s.store).collect(),
                vaults.map(|s| s.store).collect(),
            )
        }
        Fact::StoreRetired { store } => (vec![*store], vec![*store]),
        _ => return None,
    };
    Some([left_none(dev, &gone), left_none(dev, &lost)])
}

fn no_worse(dev: &Dev, [out, lost]: &[HashSet<VersionId>; 2], what: &str) {
    let now = dev.c().read(OutOfReach).unwrap();
    for version in &now.versions {
        assert!(out.contains(version), "not told of before {what}");
    }
    for &file in &now.files {
        for (version, held) in dev.c().read(OutOfReachOf(file)).unwrap() {
            assert!(
                !held.is_empty() || lost.contains(&version),
                "not told lost before {what}"
            );
        }
    }
}

fn older(path: &Path) {
    let db = rusqlite::Connection::open(path).unwrap();
    let triggers: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for trigger in triggers.iter().filter(|t| t.starts_with("out_of_reach")) {
        db.execute_batch(&format!("DROP TRIGGER {trigger}"))
            .unwrap();
    }
    db.execute_batch("DROP TABLE out_of_reach").unwrap();
}

#[derive(Default)]
struct Ids {
    files: Vec<FileId>,
    versions: Vec<VersionId>,
    stores: Vec<StoreId>,
}

fn pick<T: Copy>(rng: &mut Rng, of: &[T]) -> Option<T> {
    (!of.is_empty()).then(|| of[rng.below(of.len())])
}

const PATHS: [&str; 4] = ["/l/a", "/l/b", "/l/c", "/l/d"];

fn fact(
    rng: &mut Rng,
    dev: &Dev,
    devs: &[fridrive_catalog::DeviceId],
    ids: &mut Ids,
) -> Option<Fact> {
    let me = dev.id();
    Some(match rng.below(40) {
        0..=2 => {
            let file = FileId::new();
            ids.files.push(file);
            Fact::FileAdded {
                file,
                path: PATHS[rng.below(4)].into(),
            }
        }
        3 => {
            let beside = pick(rng, &ids.files)?;
            let path = dev.c().read(fridrive_catalog::Get(beside)).unwrap()?.path?;
            let file = FileId::new();
            ids.files.push(file);
            Fact::FileAddedBeside { file, path, beside }
        }
        4 | 5 => Fact::Answered {
            file: pick(rng, &ids.files)?,
            answer: if rng.below(3) > 0 {
                Answer::SameFile
            } else {
                Answer::DifferentFiles
            },
        },
        6 => Fact::FileMoved {
            file: pick(rng, &ids.files)?,
            path: PATHS[rng.below(4)].into(),
        },
        7..=11 => {
            let version = VersionId::new();
            ids.versions.push(version);
            let b = rng.below(250) as u8;
            Fact::VersionAdded {
                file: pick(rng, &ids.files)?,
                version,
                path: PATHS[rng.below(4)].into(),
                content: vec![b],
                size: 1,
                modified_ms: u64::from(b),
            }
        }
        12 => Fact::FileTrashed {
            file: pick(rng, &ids.files)?,
        },
        13 => Fact::FilePutBack {
            file: pick(rng, &ids.files)?,
        },
        14 => {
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
        15 => Fact::VaultReplaced {
            store: pick(rng, &ids.stores)?,
            vault: FileId::new().0,
        },
        16 | 17 => {
            let store = StoreId::new();
            ids.stores.push(store);
            Fact::StoreAdded {
                store,
                kind: StoreKind::LocalDisk {
                    device: me,
                    path: "/mnt/x".into(),
                },
            }
        }
        18 => {
            let store = StoreId::new();
            ids.stores.push(store);
            Fact::StoreAdded {
                store,
                kind: StoreKind::Proton {
                    device: me,
                    folder: "/my-files/x".into(),
                },
            }
        }
        19 | 20 => Fact::StoreReached {
            store: pick(rng, &ids.stores)?,
            device: me,
            path: ["/mnt/x", "/mnt/y"][rng.below(2)].into(),
        },
        21 => Fact::ProtonReached {
            store: pick(rng, &ids.stores)?,
            device: me,
            folder: ["/my-files/x", "/my-files/y"][rng.below(2)].into(),
        },
        22 => Fact::StoreRetired {
            store: pick(rng, &ids.stores)?,
        },
        23..=30 => Fact::CopyAdded {
            version: pick(rng, &ids.versions)?,
            store: pick(rng, &ids.stores)?,
        },
        31..=33 => Fact::CopyLost {
            version: pick(rng, &ids.versions)?,
            store: pick(rng, &ids.stores)?,
        },
        34..=36 => {
            let store = pick(rng, &ids.stores)?;
            let mut waiting = dev.c().read(Waiting).unwrap();
            waiting.retain(|w| w.store == store);
            Fact::CopiesMapped {
                store,
                copies: waiting.iter().map(|w| (w.version, w.recorded_ms)).collect(),
            }
        }
        37 => Fact::CopyGot {
            version: pick(rng, &ids.versions)?,
            store: pick(rng, &ids.stores)?,
        },
        38 => Fact::RuleSet {
            min_copies: 2,
            media: 1,
            offsite: 0,
        },
        _ => {
            if rng.below(3) > 0 {
                return None;
            }
            Fact::DeviceRemoved {
                device: devs[rng.below(devs.len())],
            }
        }
    })
}

/// How many were out of reach at once at most, and how many writes were
/// refused whole.
async fn run(seed: u64, steps: usize) -> (usize, usize) {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut devs: Vec<Dev> = (1..=3u8)
        .map(|n| Dev {
            catalog: None,
            clock: Arc::new(ManualClock(AtomicU64::new(1_000 * u64::from(n)))),
            n,
            path: dir.path().join(format!("{n}.db")),
        })
        .collect();
    for d in &mut devs {
        d.open();
    }
    let all: Vec<_> = devs.iter().map(Dev::id).collect();
    let approve: Vec<Fact> = all
        .iter()
        .map(|&device| Fact::DeviceApproved { device })
        .collect();
    devs[0].c().record(Origin::User, approve).await.unwrap();
    for i in 1..3 {
        let first = Fact::DeviceApproved { device: all[0] };
        devs[i].c().record(Origin::User, vec![first]).await.unwrap();
        let batch = devs[0]
            .c()
            .ops_after(&devs[i].c().frontier().unwrap())
            .unwrap();
        devs[i].c().merge(batch).await.unwrap();
    }
    let mut ids = Ids::default();
    let (mut most, mut refused) = (0, 0);
    for step in 0..steps {
        let d = rng.below(3);
        let what;
        match rng.below(20) {
            0..=11 => {
                let Some(f) = fact(&mut rng, &devs[d], &all, &mut ids) else {
                    continue;
                };
                what = format!("seed {seed} step {step}: {d} records {f:?}");
                let told = told(&devs[d], &f);
                let done = devs[d].c().record(Origin::User, vec![f]).await;
                if let (Some(told), Ok(_)) = (told, done) {
                    no_worse(&devs[d], &told, &what);
                }
            }
            12 | 13 => {
                // Several in one write; sometimes the last is refused, so that
                // all of it is rolled back.
                let mut facts = Vec::new();
                for _ in 0..1 + rng.below(4) {
                    facts.extend(fact(&mut rng, &devs[d], &all, &mut ids));
                }
                if rng.below(2) == 0 {
                    // A replay that differs from what was recorded.
                    if let Some(&version) = ids.versions.first() {
                        facts.push(Fact::VersionAdded {
                            file: FileId::new(),
                            version,
                            path: "/nowhere".into(),
                            content: vec![251],
                            size: 9,
                            modified_ms: 9,
                        });
                    }
                }
                what = format!("seed {seed} step {step}: {d} records {facts:?}");
                if devs[d].c().record(Origin::User, facts).await.is_err() {
                    refused += 1;
                }
            }
            14 => {
                let ms = rng.below(6_000) as u64;
                devs[d].clock.0.store(ms, Ordering::SeqCst);
                continue;
            }
            15..=17 => {
                let to = rng.below(3);
                let batch = devs[d]
                    .c()
                    .ops_after(&devs[to].c().frontier().unwrap())
                    .unwrap();
                let mut ops = batch.0.clone();
                for i in (1..ops.len()).rev() {
                    ops.swap(i, rng.below(i + 1));
                }
                let twice: Vec<_> = ops.iter().step_by(3).cloned().collect();
                ops.extend(twice);
                what = format!("seed {seed} step {step}: {d} sends {to} {} ops", ops.len());
                for part in ops.chunks(ops.len().div_ceil(3).max(1)) {
                    devs[to].c().merge(OpBatch(part.to_vec())).await.unwrap();
                    check(&devs[to], &what);
                }
                continue;
            }
            _ => {
                let how = rng.below(4);
                what = format!("seed {seed} step {step}: {d} opened again, way {how}");
                devs[d].catalog = None;
                if how & 1 == 1 {
                    older(&devs[d].path);
                }
                if how & 2 == 2 {
                    let db = rusqlite::Connection::open(&devs[d].path).unwrap();
                    db.execute_batch("DELETE FROM rewind_upto").unwrap();
                }
                devs[d].open();
            }
        }
        check(&devs[d], &what);
        most = most.max(devs[d].c().read(OutOfReach).unwrap().versions.len());
    }
    (most, refused)
}

#[tokio::test]
async fn what_is_out_of_reach_is_so_after_any_writes() {
    let (mut most, mut refused) = (0, 0);
    for seed in 1..=5 {
        let (m, r) = run(seed, 150).await;
        most = most.max(m);
        refused += r;
    }
    assert!(most > 0 && refused > 0, "{most} {refused}");
}
