//! Planning a Version takes about as long however many others a Store is
//! stuck for, or refused: the Mover plans after every Catalog change, and
//! a disk unplugged for good can have a Job stuck for every Version.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    DeviceId, FileId, Placement, Rule, StoreId, StoreKind, StoreRecord, VersionId,
};
use fridrive_planner::{Snapshot, plan};

const ME: DeviceId = DeviceId([1; 32]);

/// A Library of `versions` Versions, all held only in this Device's Vault,
/// with a Rule of two Copies and two disks to take the second.
fn library(versions: usize) -> Snapshot {
    let vault = StoreKind::Vault {
        device: ME,
        vault: [9; 16],
    };
    let disk = |path| StoreKind::LocalDisk {
        device: ME,
        path: PathBuf::from(path),
    };
    let stores = [vault, disk("/media/a"), disk("/media/b")]
        .map(|kind| StoreRecord::new(StoreId::new(), kind));
    let placements: Vec<Placement> = (0..versions)
        .map(|_| Placement {
            file: FileId::new(),
            version: VersionId::new(),
            stores: vec![stores[0].store],
            unmapped: vec![],
        })
        .collect();
    Snapshot {
        device: ME,
        rule: Some(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        }),
        stores: stores.to_vec(),
        placements,
        unreachable: Vec::new(),
        refused: HashSet::new(),
        removed: Vec::new(),
        passed_over: Vec::new(),
        stuck: HashSet::new(),
        kept: HashSet::new(),
        doubted: HashSet::new(),
        silent: HashSet::new(),
    }
}

/// Every Version of `snapshot`, with its first disk.
fn on_first_disk(snapshot: &Snapshot) -> HashSet<(VersionId, StoreId)> {
    (snapshot.placements.iter())
        .map(|p| (p.version, snapshot.stores[1].store))
        .collect()
}

fn all_stuck(versions: usize) -> Snapshot {
    let mut snapshot = library(versions);
    snapshot.stuck = on_first_disk(&snapshot);
    snapshot
}

fn all_refused(versions: usize) -> Snapshot {
    let mut snapshot = library(versions);
    snapshot.refused = on_first_disk(&snapshot);
    snapshot
}

/// The time `plan` takes for each Version of `snapshot`, all of which go
/// to the second disk: the best of `batches` batches of `plans` plans.
fn time(snapshot: &Snapshot, batches: u32, plans: u32) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..batches {
        let start = Instant::now();
        for _ in 0..plans {
            let moves = plan(snapshot);
            assert_eq!(moves.len(), snapshot.placements.len());
            assert!(moves.iter().all(|m| m.to == snapshot.stores[2].store));
        }
        best = best.min(start.elapsed());
    }
    best / plans / snapshot.placements.len() as u32
}

/// Catches `plan` searching every Version stuck or refused for each
/// Version coming back, against the same plan of a small Library on the
/// same machine, so a slow or busy runner slows both.
#[test]
fn a_large_library_stuck_or_refused_is_planned_as_quickly_as_a_small_one() {
    for (what, library) in [
        ("stuck", all_stuck as fn(usize) -> Snapshot),
        ("refused", all_refused),
    ] {
        let small = time(&library(100), 5, 100);
        let large = time(&library(20_000), 5, 1);
        assert!(
            large < small * 10,
            "a Version took {large:?} with 20,000 {what}, {small:?} with 100"
        );
    }
}

/// Prints how long a plan takes with 10,000, 50,000 and 100,000 Versions,
/// none stuck, all stuck on one disk and all refused by it. Run with
/// `cargo test --release -p fridrive-planner --test plan_speed --
/// --ignored --nocapture`.
#[test]
#[ignore = "a benchmark: the test above catches the quadratic case"]
fn benchmark_planning() {
    for versions in [10_000, 50_000, 100_000] {
        for (what, snapshot) in [
            ("none stuck", library(versions)),
            ("all stuck", all_stuck(versions)),
            ("all refused", all_refused(versions)),
        ] {
            let start = Instant::now();
            assert_eq!(plan(&snapshot).len(), versions);
            eprintln!("{versions} Versions, {what}: {:?}", start.elapsed());
        }
    }
}
