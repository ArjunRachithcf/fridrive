//! The Planner, from snapshots alone: no Catalog, no Store.

use std::path::PathBuf;

use fridrive_catalog::{
    DeviceId, FileId, Placement, Rule, StoreId, StoreKind, StoreRecord, VersionId,
};
use fridrive_planner::{Move, Snapshot, plan};

const ME: DeviceId = DeviceId([1; 32]);
const OTHER: DeviceId = DeviceId([2; 32]);

fn vault(device: DeviceId) -> StoreRecord {
    StoreRecord {
        store: StoreId::new(),
        kind: StoreKind::Vault {
            device,
            vault: [9; 16],
        },
    }
}

fn disk(device: DeviceId, path: &str) -> StoreRecord {
    StoreRecord {
        store: StoreId::new(),
        kind: StoreKind::LocalDisk {
            device,
            path: PathBuf::from(path),
        },
    }
}

fn held_by(stores: &[&StoreRecord]) -> Placement {
    Placement {
        file: FileId::new(),
        version: VersionId::new(),
        stores: stores.iter().map(|s| s.store).collect(),
    }
}

fn snapshot(min_copies: u32, stores: &[&StoreRecord], placements: &[Placement]) -> Snapshot {
    Snapshot {
        device: ME,
        rule: Some(Rule { min_copies }),
        stores: stores.iter().map(|&s| s.clone()).collect(),
        placements: placements.to_vec(),
        unreachable: Vec::new(),
        refused: Vec::new(),
    }
}

fn to(placement: &Placement, store: &StoreRecord) -> Move {
    Move {
        file: placement.file,
        version: placement.version,
        to: store.store,
    }
}

#[test]
fn with_two_stores_and_a_rule_of_two_every_short_version_gets_its_second_copy() {
    let (vault, disk) = (vault(ME), disk(ME, "/media/a"));
    let short = [held_by(&[&vault]), held_by(&[&vault])];
    let met = held_by(&[&vault, &disk]);
    let placements = [short[0].clone(), met, short[1].clone()];

    let moves = plan(&snapshot(2, &[&vault, &disk], &placements));

    assert_eq!(moves, vec![to(&short[0], &disk), to(&short[1], &disk)]);
}

#[test]
fn without_a_rule_nothing_moves() {
    let (vault, disk) = (vault(ME), disk(ME, "/media/a"));
    let mut snapshot = snapshot(2, &[&vault, &disk], &[held_by(&[&vault])]);
    snapshot.rule = None;

    assert_eq!(plan(&snapshot), vec![]);
}

#[test]
fn a_rule_already_met_moves_nothing() {
    let (vault, disk) = (vault(ME), disk(ME, "/media/a"));
    let placements = [held_by(&[&vault])];

    assert_eq!(plan(&snapshot(1, &[&vault, &disk], &placements)), vec![]);
}

#[test]
fn only_as_many_copies_as_are_missing_go_out_in_the_order_stores_were_added() {
    let vault = vault(ME);
    let (a, b, c) = (
        disk(ME, "/media/a"),
        disk(ME, "/media/b"),
        disk(ME, "/media/c"),
    );
    let fresh = held_by(&[&vault]);
    let half = held_by(&[&vault, &a]);
    let stores = [&vault, &a, &b, &c];

    let moves = plan(&snapshot(3, &stores, &[fresh.clone(), half.clone()]));

    assert_eq!(moves, vec![to(&fresh, &a), to(&fresh, &b), to(&half, &b)]);
}

#[test]
fn a_rule_larger_than_the_stores_fills_every_store_it_can() {
    let (vault, disk) = (vault(ME), disk(ME, "/media/a"));
    let short = held_by(&[&vault]);

    let moves = plan(&snapshot(5, &[&vault, &disk], std::slice::from_ref(&short)));

    assert_eq!(moves, vec![to(&short, &disk)]);
}

#[test]
fn another_devices_stores_are_never_targets() {
    let (vault, theirs, their_disk) = (vault(ME), vault(OTHER), disk(OTHER, "/media/a"));
    let short = held_by(&[&vault]);

    let moves = plan(&snapshot(2, &[&vault, &theirs, &their_disk], &[short]));

    assert_eq!(moves, vec![]);
}

#[test]
fn a_version_this_devices_vault_does_not_hold_waits() {
    let (vault, theirs, disk) = (vault(ME), vault(OTHER), disk(ME, "/media/a"));
    let elsewhere = held_by(&[&theirs]);
    let lost = held_by(&[]);

    let moves = plan(&snapshot(2, &[&vault, &theirs, &disk], &[elsewhere, lost]));

    assert_eq!(moves, vec![]);
}

#[test]
fn copies_on_other_devices_count_toward_the_rule() {
    let (vault, theirs, disk) = (vault(ME), vault(OTHER), disk(ME, "/media/a"));
    let placements = [held_by(&[&vault, &theirs])];

    assert_eq!(
        plan(&snapshot(2, &[&vault, &theirs, &disk], &placements)),
        vec![]
    );
}

#[test]
fn a_store_out_of_reach_is_skipped_for_the_next_one() {
    let vault = vault(ME);
    let (unplugged, plugged) = (disk(ME, "/media/a"), disk(ME, "/media/b"));
    let short = held_by(&[&vault]);
    let mut snapshot = snapshot(
        2,
        &[&vault, &unplugged, &plugged],
        std::slice::from_ref(&short),
    );
    snapshot.unreachable = vec![unplugged.store];

    assert_eq!(plan(&snapshot), vec![to(&short, &plugged)]);
}

#[test]
fn a_store_that_refused_a_version_is_skipped_for_that_version_alone() {
    let vault = vault(ME);
    let (a, b) = (disk(ME, "/media/a"), disk(ME, "/media/b"));
    let (refused, fine) = (held_by(&[&vault]), held_by(&[&vault]));
    let mut snapshot = snapshot(2, &[&vault, &a, &b], &[refused.clone(), fine.clone()]);
    snapshot.refused = vec![(refused.version, a.store)];

    assert_eq!(plan(&snapshot), vec![to(&refused, &b), to(&fine, &a)]);
}
