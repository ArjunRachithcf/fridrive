//! The Planner, from snapshots alone: no Catalog, no Store.

use std::path::PathBuf;

use fridrive_catalog::{
    DeviceId, FileId, Media, Placement, Rule, StoreId, StoreKind, StoreRecord, VersionId,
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
        rule: Some(Rule {
            min_copies,
            media: 1,
            offsite: 0,
        }),
        stores: stores.iter().map(|&s| s.clone()).collect(),
        placements: placements.to_vec(),
        unreachable: Vec::new(),
        refused: Vec::new(),
        removed: Vec::new(),
    }
}

fn to(placement: &Placement, store: &StoreRecord) -> Move {
    Move {
        file: placement.file,
        version: placement.version,
        to: store.store,
        fetch: false,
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

fn proton(device: DeviceId) -> StoreRecord {
    StoreRecord {
        store: StoreId::new(),
        kind: StoreKind::Proton {
            device,
            folder: "/my-files/FriDrive".into(),
        },
    }
}

fn offsite(mut snapshot: Snapshot) -> Snapshot {
    snapshot.rule.as_mut().unwrap().offsite = 1;
    snapshot
}

#[test]
fn two_copies_one_offsite_is_met_by_the_vault_and_proton() {
    let (vault, disk, proton) = (vault(ME), disk(ME, "/media/a"), proton(ME));
    let short = held_by(&[&vault]);
    let stores = [&vault, &disk, &proton];

    // The disk was added first, but only Proton is offsite.
    let moves = plan(&offsite(snapshot(2, &stores, std::slice::from_ref(&short))));
    assert_eq!(moves, vec![to(&short, &proton)]);

    // Met: nothing moves.
    let met = held_by(&[&vault, &proton]);
    assert_eq!(plan(&offsite(snapshot(2, &stores, &[met]))), vec![]);
}

#[test]
fn two_copies_without_one_offsite_still_need_one_offsite() {
    let (vault, disk, proton) = (vault(ME), disk(ME, "/media/a"), proton(ME));
    let held = held_by(&[&vault, &disk]);
    let moves = plan(&offsite(snapshot(
        2,
        &[&vault, &disk, &proton],
        std::slice::from_ref(&held),
    )));
    assert_eq!(moves, vec![to(&held, &proton)]);
}

#[test]
fn three_copies_one_offsite_fills_the_rest_in_order() {
    let (vault, a, b, proton) = (
        vault(ME),
        disk(ME, "/media/a"),
        disk(ME, "/media/b"),
        proton(ME),
    );
    let short = held_by(&[&vault]);
    let moves = plan(&offsite(snapshot(
        3,
        &[&vault, &a, &b, &proton],
        std::slice::from_ref(&short),
    )));
    assert_eq!(moves, vec![to(&short, &proton), to(&short, &a)]);
}

#[test]
fn a_kind_of_media_short_goes_to_a_store_of_a_new_kind_not_the_next_disk() {
    let (vault, d1, d2, d3, proton) = (
        vault(ME),
        disk(ME, "/media/1"),
        disk(ME, "/media/2"),
        disk(ME, "/media/3"),
        proton(ME),
    );
    let stores = [&vault, &d1, &d2, &d3, &proton];
    let three_kinds = |placement: &Placement| {
        let mut s = snapshot(3, &stores, std::slice::from_ref(placement));
        s.rule.as_mut().unwrap().media = 3;
        plan(&s)
    };
    // 3 Copies on 2 kinds: only the cloud adds the third.
    let short = held_by(&[&vault, &d1, &d2]);
    assert_eq!(three_kinds(&short), vec![to(&short, &proton)]);
    // From the Vault alone: one disk and Proton, never a second disk.
    let alone = held_by(&[&vault]);
    assert_eq!(
        three_kinds(&alone),
        vec![to(&alone, &d1), to(&alone, &proton)]
    );
    assert_eq!(three_kinds(&held_by(&[&vault, &d1, &proton])), vec![]);
}

#[test]
fn a_store_that_gives_no_short_part_is_never_picked() {
    let (vault, d1, d2, d3, proton) = (
        vault(ME),
        disk(ME, "/media/1"),
        disk(ME, "/media/2"),
        disk(ME, "/media/3"),
        proton(ME),
    );
    let with = |rule: Rule, held: &Placement| {
        let mut s = snapshot(rule.min_copies, &[&vault, &d1, &d2, &d3, &proton], &[]);
        s.rule = Some(rule);
        s.placements = vec![held.clone()];
        s.unreachable = vec![proton.store];
        plan(&s)
    };
    // Only offsite short, Proton away: no other disk is any use.
    let rule = Rule {
        min_copies: 2,
        media: 2,
        offsite: 1,
    };
    assert_eq!(with(rule, &held_by(&[&vault, &d1])), vec![]);
    // Only kinds of media short, Proton away: a third disk adds no kind.
    let rule = Rule {
        min_copies: 3,
        media: 3,
        offsite: 0,
    };
    assert_eq!(with(rule, &held_by(&[&vault, &d1, &d2])), vec![]);
}

/// Every subset of `items`.
fn subsets<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    (0..1u32 << items.len())
        .map(|bits| {
            (items.iter().enumerate())
                .filter(|(i, _)| bits & (1 << i) != 0)
                .map(|(_, s)| s.clone())
                .collect()
        })
        .collect()
}

#[test]
fn every_move_planned_lessens_a_short_part_as_the_mover_checks_it() {
    let vault = vault(ME);
    let others = [
        disk(ME, "/media/1"),
        disk(ME, "/media/2"),
        proton(ME),
        proton(ME),
    ];
    let mut stores = vec![vault.clone()];
    stores.extend(others.iter().cloned());
    let mut rules = Vec::new();
    for n in 1..=4 {
        for m in 1..=n.min(3) {
            for k in 0..=n {
                rules.push(Rule {
                    min_copies: n,
                    media: m,
                    offsite: k,
                });
            }
        }
    }
    for rule in rules {
        for held in subsets(&others) {
            let mut held: Vec<&StoreRecord> = held.iter().collect();
            held.push(&vault);
            let placement = held_by(&held);
            for away in subsets(&others) {
                let snapshot = Snapshot {
                    device: ME,
                    rule: Some(rule),
                    stores: stores.clone(),
                    placements: vec![placement.clone()],
                    unreachable: away.iter().map(|s| s.store).collect(),
                    refused: Vec::new(),
                    removed: Vec::new(),
                };
                let moves = plan(&snapshot);
                for m in &moves {
                    assert!(
                        rule.helps(&placement, &stores, m.to),
                        "{rule:?} held {held:?}: {m:?}"
                    );
                }
                // A move for each Copy missing, unless no open Store helps.
                let open = (others.iter())
                    .filter(|s| !away.contains(s))
                    .any(|s| rule.helps(&placement, &stores, s.store));
                assert_eq!(moves.is_empty(), !open, "{rule:?} held {held:?}");
            }
        }
    }
}

#[test]
fn two_offsite_copies_go_to_the_first_two_offsite_stores() {
    let (vault, a, p1, p2) = (vault(ME), disk(ME, "/media/a"), proton(ME), proton(ME));
    let short = held_by(&[&vault]);
    let mut two_offsite = snapshot(3, &[&vault, &a, &p1, &p2], std::slice::from_ref(&short));
    two_offsite.rule.as_mut().unwrap().offsite = 2;
    assert_eq!(plan(&two_offsite), vec![to(&short, &p1), to(&short, &p2)]);
}

#[test]
fn without_an_offsite_store_the_count_is_still_met() {
    let (vault, disk) = (vault(ME), disk(ME, "/media/a"));
    let short = held_by(&[&vault]);
    let moves = plan(&offsite(snapshot(
        2,
        &[&vault, &disk],
        std::slice::from_ref(&short),
    )));
    assert_eq!(moves, vec![to(&short, &disk)]);

    // Proton out of reach: the same.
    let proton = proton(ME);
    let mut unreachable = offsite(snapshot(
        2,
        &[&vault, &disk, &proton],
        std::slice::from_ref(&short),
    ));
    unreachable.unreachable = vec![proton.store];
    assert_eq!(plan(&unreachable), vec![to(&short, &disk)]);
}

#[test]
fn another_devices_proton_store_is_not_this_devices_to_fill() {
    let (vault, theirs) = (vault(ME), proton(OTHER));
    let short = held_by(&[&vault]);
    assert_eq!(
        plan(&offsite(snapshot(2, &[&vault, &theirs], &[short]))),
        vec![]
    );
}

fn fetched(placement: &Placement, store: &StoreRecord) -> Move {
    Move {
        fetch: true,
        ..to(placement, store)
    }
}

#[test]
fn a_version_only_another_device_holds_gets_its_offsite_copy_here_fetched_first() {
    let (theirs, their_disk) = (vault(OTHER), disk(OTHER, "/media/a"));
    let (vault, proton) = (vault(ME), proton(ME));
    let held = held_by(&[&theirs, &their_disk]);
    let stores = [&vault, &proton, &theirs, &their_disk];

    let moves = plan(&offsite(snapshot(2, &stores, std::slice::from_ref(&held))));
    assert_eq!(moves, vec![fetched(&held, &proton)]);

    // Only the offsite Copy: a disk here is not filled from afar.
    let disk = disk(ME, "/media/b");
    let short = held_by(&[&theirs]);
    let stores = [&vault, &disk, &proton, &theirs];
    let moves = plan(&offsite(snapshot(3, &stores, std::slice::from_ref(&short))));
    assert_eq!(moves, vec![fetched(&short, &proton)]);

    // Once fetched, the Copy is in the offsite Store, not in this Vault
    // (ADR 0021): nothing more is fetched or put from here.
    let fetched_there = held_by(&[&theirs, &proton]);
    let moves = plan(&offsite(snapshot(
        3,
        &stores,
        std::slice::from_ref(&fetched_there),
    )));
    assert_eq!(moves, vec![]);
}

#[test]
fn a_version_another_device_holds_is_not_fetched_when_that_device_reaches_an_offsite_store() {
    let (theirs, their_proton) = (vault(OTHER), proton(OTHER));
    let (vault, proton) = (vault(ME), proton(ME));
    let held = held_by(&[&theirs]);
    let stores = [&vault, &proton, &theirs, &their_proton];

    assert_eq!(plan(&offsite(snapshot(1, &stores, &[held]))), vec![]);
}

#[test]
fn nothing_is_fetched_without_an_offsite_rule_or_store_or_a_vault_holding_it() {
    let theirs = vault(OTHER);
    let (vault, proton, disk) = (vault(ME), proton(ME), disk(ME, "/media/a"));
    let held = held_by(&[&theirs]);

    // No offsite asked for.
    let stores = [&vault, &proton, &theirs];
    assert_eq!(
        plan(&snapshot(2, &stores, std::slice::from_ref(&held))),
        vec![]
    );
    // No offsite Store here, or none in reach.
    let stores = [&vault, &disk, &theirs];
    assert_eq!(
        plan(&offsite(snapshot(2, &stores, std::slice::from_ref(&held)))),
        vec![]
    );
    let stores = [&vault, &proton, &theirs];
    let mut out = offsite(snapshot(2, &stores, std::slice::from_ref(&held)));
    out.unreachable = vec![proton.store];
    assert_eq!(plan(&out), vec![]);
    // No Vault holds it.
    let lost = held_by(&[]);
    assert_eq!(plan(&offsite(snapshot(2, &stores, &[lost]))), vec![]);
}

#[test]
fn a_removed_device_neither_gives_a_version_nor_holds_off_a_fetch() {
    const GONE: DeviceId = DeviceId([3; 32]);
    let (theirs, gone, gone_proton) = (vault(OTHER), vault(GONE), proton(GONE));
    let (vault, proton) = (vault(ME), proton(ME));
    let stores = [&vault, &proton, &theirs, &gone, &gone_proton];

    // Only a removed Device's Vault holds it: nothing to download it from.
    let only_gone = held_by(&[&gone]);
    let mut snapshot = offsite(snapshot(1, &stores, std::slice::from_ref(&only_gone)));
    snapshot.removed = vec![GONE];
    assert_eq!(plan(&snapshot), vec![]);

    // A current Device holds it too: the removed one's offsite Store does
    // not stop the fetch.
    let both = held_by(&[&theirs, &gone]);
    snapshot.placements = vec![both.clone()];
    assert_eq!(plan(&snapshot), vec![fetched(&both, &proton)]);
}

/// A snapshot with the Rule `--copies n --media m --offsite k`.
fn ruled(n: u32, m: u32, k: u32, stores: &[&StoreRecord], placement: &Placement) -> Snapshot {
    let mut s = snapshot(n, stores, std::slice::from_ref(placement));
    s.rule = Some(Rule {
        min_copies: n,
        media: m,
        offsite: k,
    });
    s
}

#[test]
fn three_copies_on_two_kinds_one_offsite_from_the_vault_go_offsite_then_to_the_disk() {
    let (vault, disk, proton) = (vault(ME), disk(ME, "/media/a"), proton(ME));
    let short = held_by(&[&vault]);
    let moves = plan(&ruled(3, 2, 1, &[&vault, &disk, &proton], &short));
    assert_eq!(moves, vec![to(&short, &proton), to(&short, &disk)]);
}

#[test]
fn two_copies_on_two_kinds_take_one_disk_not_two_on_device_disk_and_external_disk() {
    let (vault, a, b) = (vault(ME), disk(ME, "/media/a"), disk(ME, "/media/b"));
    let short = held_by(&[&vault]);
    let moves = plan(&ruled(2, 2, 0, &[&vault, &a, &b], &short));
    assert_eq!(moves, vec![to(&short, &a)]);
    assert_eq!(
        (vault.kind.media(), a.kind.media()),
        (Media::DeviceDisk, Media::ExternalDisk)
    );
}

#[test]
fn two_offsite_copies_fill_both_offsite_stores_or_the_only_one_and_stop() {
    let (vault, disk, p1, p2) = (vault(ME), disk(ME, "/media/a"), proton(ME), proton(ME));
    let short = held_by(&[&vault]);

    let moves = plan(&ruled(2, 1, 2, &[&vault, &disk, &p1, &p2], &short));
    assert_eq!(moves, vec![to(&short, &p1), to(&short, &p2)]);

    // One offsite Store: it is filled, and the disk adds no offsite Copy.
    let moves = plan(&ruled(2, 1, 2, &[&vault, &disk, &p1], &short));
    assert_eq!(moves, vec![to(&short, &p1)]);
    let filled = held_by(&[&vault, &p1]);
    assert_eq!(
        plan(&ruled(2, 1, 2, &[&vault, &disk, &p1], &filled)),
        vec![]
    );
}

#[test]
fn two_offsite_copies_go_to_the_first_two_of_three_offsite_stores_in_catalog_order() {
    let (vault, p1, p2, p3) = (vault(ME), proton(ME), proton(ME), proton(ME));
    let stores = [&vault, &p1, &p2, &p3];
    let short = held_by(&[&vault]);
    let moves = plan(&ruled(2, 1, 2, &stores, &short));
    assert_eq!(moves, vec![to(&short, &p1), to(&short, &p2)]);

    // The first holding it already: the second, not the third.
    let one = held_by(&[&vault, &p1]);
    assert_eq!(plan(&ruled(2, 1, 2, &stores, &one)), vec![to(&one, &p2)]);
}

#[test]
fn a_store_adding_nothing_short_is_never_picked_and_a_met_version_gets_nothing() {
    let theirs = vault(OTHER);
    let (vault, a, b, proton) = (
        vault(ME),
        disk(ME, "/media/a"),
        disk(ME, "/media/b"),
        proton(ME),
    );
    let stores = [&vault, &a, &b, &proton];

    // Copies met, offsite short: Proton, never the second disk.
    let held = held_by(&[&vault, &a]);
    assert_eq!(
        plan(&ruled(2, 1, 1, &stores, &held)),
        vec![to(&held, &proton)]
    );
    // Copies met by two Vaults, kinds short: one disk, not both.
    let held = held_by(&[&vault, &theirs]);
    assert_eq!(
        plan(&ruled(2, 2, 0, &[&vault, &a, &b, &theirs], &held)),
        vec![to(&held, &a)]
    );
    // Copies met, kinds short: Proton, the one new kind, never disk B.
    let held = held_by(&[&vault, &a, &b]);
    assert_eq!(
        plan(&ruled(3, 3, 0, &stores, &held)),
        vec![to(&held, &proton)]
    );
    // Met in every part: nothing, however many Stores are open.
    let all = held_by(&[&vault, &a, &b, &proton]);
    for (n, m, k) in [(1, 1, 0), (2, 2, 1), (3, 2, 1), (4, 3, 1)] {
        assert_eq!(plan(&ruled(n, m, k, &stores, &all)), vec![], "{n} {m} {k}");
    }
    let two = held_by(&[&vault, &proton]);
    assert_eq!(plan(&ruled(2, 2, 1, &stores, &two)), vec![]);
}
