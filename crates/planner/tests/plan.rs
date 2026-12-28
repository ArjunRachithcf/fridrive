//! The Planner, from snapshots alone: no Catalog, no Store.

use std::collections::HashSet;
use std::path::PathBuf;

use fridrive_catalog::{
    DeviceId, FileId, Media, Placement, Rule, StoreId, StoreKind, StoreRecord, VersionId,
};
use fridrive_planner::{
    Move, Snapshot, counted, holders_passed_over, needed_again, plan, released, settled,
};

const ME: DeviceId = DeviceId([1; 32]);
const OTHER: DeviceId = DeviceId([2; 32]);

fn vault(device: DeviceId) -> StoreRecord {
    StoreRecord::new(
        StoreId::new(),
        StoreKind::Vault {
            device,
            vault: [9; 16],
        },
    )
}

fn disk(device: DeviceId, path: &str) -> StoreRecord {
    StoreRecord::new(
        StoreId::new(),
        StoreKind::LocalDisk {
            device,
            path: PathBuf::from(path),
        },
    )
}

fn held_by(stores: &[&StoreRecord]) -> Placement {
    Placement {
        file: FileId::new(),
        version: VersionId::new(),
        stores: stores.iter().map(|s| s.store).collect(),
        unmapped: vec![],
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
        refused: HashSet::new(),
        removed: Vec::new(),
        passed_over: Vec::new(),
        stuck: HashSet::new(),
        kept: HashSet::new(),
        doubted: HashSet::new(),
        silent: HashSet::new(),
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
fn a_version_no_current_devices_vault_holds_waits() {
    let (vault, disk) = (vault(ME), disk(ME, "/media/a"));
    let lost = held_by(&[]);

    assert_eq!(plan(&snapshot(2, &[&vault, &disk], &[lost])), vec![]);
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
    snapshot.refused = HashSet::from([(refused.version, a.store)]);

    assert_eq!(plan(&snapshot), vec![to(&refused, &b), to(&fine, &a)]);
}

fn proton(device: DeviceId) -> StoreRecord {
    StoreRecord::new(
        StoreId::new(),
        StoreKind::Proton {
            device,
            folder: "/my-files/FriDrive".into(),
        },
    )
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
fn a_store_on_the_devices_own_disk_adds_no_kind_of_media() {
    // Recorded on the Vault's disk (`Fact::StoreMedia`, #193): a Device
    // disk, as the Vault is.
    let mut same_disk = disk(ME, "/home/me/FriDrive-store");
    same_disk.media = Media::DeviceDisk;
    let (vault, external) = (vault(ME), disk(ME, "/media/a"));
    let stores = [&vault, &same_disk, &external];
    let two_kinds = |placement: &Placement| {
        let mut s = snapshot(2, &stores, std::slice::from_ref(placement));
        s.rule.as_mut().unwrap().media = 2;
        plan(&s)
    };
    // The Store added first, yet only the external disk adds a kind.
    let alone = held_by(&[&vault]);
    assert_eq!(two_kinds(&alone), vec![to(&alone, &external)]);
    // In the Vault and on the same disk: two Copies, one kind.
    let one_kind = held_by(&[&vault, &same_disk]);
    assert_eq!(two_kinds(&one_kind), vec![to(&one_kind, &external)]);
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
    // Only offsite short, Proton away: no other disk is any use, and the
    // move into Proton waits for it.
    let rule = Rule {
        min_copies: 2,
        media: 2,
        offsite: 1,
    };
    let held = held_by(&[&vault, &d1]);
    assert_eq!(with(rule, &held), vec![to(&held, &proton)]);
    // Only kinds of media short, Proton away: a third disk adds no kind.
    let rule = Rule {
        min_copies: 3,
        media: 3,
        offsite: 0,
    };
    let held = held_by(&[&vault, &d1, &d2]);
    assert_eq!(with(rule, &held), vec![to(&held, &proton)]);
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
                    refused: HashSet::new(),
                    removed: Vec::new(),
                    passed_over: Vec::new(),
                    stuck: HashSet::new(),
                    kept: HashSet::new(),
                    doubted: HashSet::new(),
                    silent: HashSet::new(),
                };
                let moves = plan(&snapshot);
                for m in &moves {
                    assert!(
                        rule.helps(&placement, &stores, m.to),
                        "{rule:?} held {held:?}: {m:?}"
                    );
                }
                // A move for each Copy missing, unless no Store helps; one
                // into a Store reached, unless no Store reached helps.
                let helps = |s: &StoreRecord| rule.helps(&placement, &stores, s.store);
                assert_eq!(
                    moves.is_empty(),
                    !others.iter().any(helps),
                    "{rule:?} held {held:?}"
                );
                let open = others.iter().filter(|s| !away.contains(s)).any(helps);
                let to_open = (moves.iter()).any(|m| !away.iter().any(|s| s.store == m.to));
                assert_eq!(to_open, open, "{rule:?} held {held:?} away {away:?}");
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

    // Three Copies, the other Device having no Store of its own: the
    // offsite Copy and the third both come from here (ADR 0022).
    let disk = disk(ME, "/media/b");
    let short = held_by(&[&theirs]);
    let stores = [&vault, &disk, &proton, &theirs];
    let moves = plan(&offsite(snapshot(3, &stores, std::slice::from_ref(&short))));
    assert_eq!(
        moves,
        vec![fetched(&short, &proton), fetched(&short, &disk)]
    );

    // Once fetched, the Copy is in the offsite Store, not in this Vault
    // (ADR 0021): only the disk's is still fetched, nothing put from here.
    let fetched_there = held_by(&[&theirs, &proton]);
    let moves = plan(&offsite(snapshot(
        3,
        &stores,
        std::slice::from_ref(&fetched_there),
    )));
    assert_eq!(moves, vec![fetched(&fetched_there, &disk)]);
    let both = held_by(&[&theirs, &proton, &disk]);
    let moves = plan(&offsite(snapshot(3, &stores, std::slice::from_ref(&both))));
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
fn nothing_is_fetched_without_an_open_store_here_that_helps_or_a_vault_holding_it() {
    let theirs = vault(OTHER);
    let (vault, proton, disk) = (vault(ME), proton(ME), disk(ME, "/media/a"));
    let held = held_by(&[&theirs]);

    // Met by the other Device's Vault: nothing.
    let stores = [&vault, &proton, &theirs];
    assert_eq!(
        plan(&snapshot(1, &stores, std::slice::from_ref(&held))),
        vec![]
    );
    // Only offsite short, and no offsite Store here, or none in reach.
    let stores = [&vault, &disk, &theirs];
    assert_eq!(
        plan(&offsite(snapshot(1, &stores, std::slice::from_ref(&held)))),
        vec![]
    );
    let stores = [&vault, &proton, &theirs];
    // Out of reach, its fetch waits for it.
    let mut out = offsite(snapshot(2, &stores, std::slice::from_ref(&held)));
    out.unreachable = vec![proton.store];
    assert_eq!(plan(&out), vec![fetched(&held, &proton)]);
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

    // A removed Device that does not hold it, with an offsite Store added
    // before this Device's, does not take this Device's turn either.
    let held = held_by(&[&theirs]);
    snapshot.stores = [&gone, &gone_proton, &vault, &proton, &theirs]
        .map(|s| s.clone())
        .to_vec();
    snapshot.placements = vec![held.clone()];
    assert_eq!(plan(&snapshot), vec![fetched(&held, &proton)]);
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

const A: DeviceId = DeviceId([10; 32]);
const B: DeviceId = DeviceId([11; 32]);
const C: DeviceId = DeviceId([12; 32]);
const D: DeviceId = DeviceId([13; 32]);

/// `snapshot`, as `device` plans it.
fn seen_from(device: DeviceId, mut snapshot: Snapshot) -> Snapshot {
    snapshot.device = device;
    snapshot
}

#[test]
fn a_kind_of_media_only_this_devices_disk_gives_is_fetched_onto_it() {
    let (a_vault, b_vault, b_disk) = (vault(A), vault(B), disk(B, "/media/b"));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_disk];

    let moves = plan(&seen_from(B, ruled(2, 2, 0, &stores, &held)));

    assert_eq!(moves, vec![fetched(&held, &b_disk)]);
}

#[test]
fn a_device_holding_the_version_with_a_disk_of_its_own_places_it_itself() {
    let (a_vault, a_disk) = (vault(A), disk(A, "/media/a"));
    let (b_vault, b_disk) = (vault(B), disk(B, "/media/b"));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &a_disk, &b_vault, &b_disk];

    assert_eq!(plan(&seen_from(B, ruled(2, 2, 0, &stores, &held))), vec![]);
    // Even while A's disk is out of A's reach: B cannot tell.
    let mut away = seen_from(B, ruled(2, 2, 0, &stores, &held));
    away.unreachable = vec![a_disk.store];
    assert_eq!(plan(&away), vec![]);
}

#[test]
fn todays_offsite_fetch_gives_the_same_single_move() {
    // `--copies 2 --offsite 1`, A with its Vault alone, B with a disk and
    // Proton: as since #94, one fetch into Proton, which meets both parts,
    // and none onto the disk.
    let a_vault = vault(A);
    let (b_vault, b_disk, b_proton) = (vault(B), disk(B, "/media/b"), proton(B));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_disk, &b_proton];

    let moves = plan(&seen_from(B, ruled(2, 1, 1, &stores, &held)));

    assert_eq!(moves, vec![fetched(&held, &b_proton)]);
}

#[test]
fn of_four_devices_only_the_one_with_the_offsite_store_fetches() {
    let (a_vault, b_vault) = (vault(A), vault(B));
    let (c_vault, c_disk) = (vault(C), disk(C, "/media/c"));
    let (d_vault, d_proton) = (vault(D), proton(D));
    let held = held_by(&[&a_vault, &b_vault]);
    let stores = [&a_vault, &b_vault, &c_vault, &c_disk, &d_vault, &d_proton];

    let rule = || ruled(2, 1, 1, &stores, &held);
    assert_eq!(plan(&seen_from(D, rule())), vec![fetched(&held, &d_proton)]);
    assert_eq!(plan(&seen_from(C, rule())), vec![]);
    assert_eq!(plan(&seen_from(A, rule())), vec![]);
}

#[test]
fn of_two_devices_that_could_fetch_the_one_whose_store_was_added_first_does() {
    let a_vault = vault(A);
    let (b_vault, b_proton) = (vault(B), proton(B));
    let (c_vault, c_proton) = (vault(C), proton(C));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_proton, &c_vault, &c_proton];

    let one = || ruled(2, 1, 1, &stores, &held);
    assert_eq!(plan(&seen_from(B, one())), vec![fetched(&held, &b_proton)]);
    assert_eq!(plan(&seen_from(C, one())), vec![]);

    // Two offsite Copies short: both act.
    let two = || ruled(2, 1, 2, &stores, &held);
    assert_eq!(plan(&seen_from(B, two())), vec![fetched(&held, &b_proton)]);
    assert_eq!(plan(&seen_from(C, two())), vec![fetched(&held, &c_proton)]);
}

#[test]
fn a_device_ranked_first_but_not_synced_with_for_a_day_is_passed_over() {
    let a_vault = vault(A);
    let (b_vault, b_proton) = (vault(B), proton(B));
    let (c_vault, c_proton) = (vault(C), proton(C));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_proton, &c_vault, &c_proton];

    let mut c = seen_from(C, ruled(2, 1, 1, &stores, &held));
    c.passed_over = vec![B];
    assert_eq!(plan(&c), vec![fetched(&held, &c_proton)]);

    // A Device holding the Version is never passed over: it places it
    // itself once back.
    let a_proton = proton(A);
    let stores = [&a_vault, &a_proton, &c_vault, &c_proton];
    let mut c = seen_from(C, ruled(2, 1, 1, &stores, &held));
    c.passed_over = vec![A];
    assert_eq!(plan(&c), vec![]);
}

#[test]
fn a_store_ranked_first_whose_copy_waited_a_day_does_not_hold_up_the_next() {
    // B, online, ranks first with a disk unplugged for good, or full: its
    // Job into it is never claimed, and after a day C's Store takes over.
    let a_vault = vault(A);
    let (b_vault, b_disk) = (vault(B), disk(B, "/media/b"));
    let (c_vault, c_proton) = (vault(C), proton(C));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_disk, &c_vault, &c_proton];
    let rule = |device| seen_from(device, ruled(2, 1, 0, &stores, &held));

    assert_eq!(plan(&rule(C)), vec![], "C waits for B's disk at first");
    // B, not reaching its disk, still wants the Copy there, so a Job waits
    // in the Catalog where every Device sees it.
    let mut b = rule(B);
    b.unreachable = vec![b_disk.store];
    assert_eq!(plan(&b), vec![fetched(&held, &b_disk)]);

    // That Job open a day with no Job ahead of it ended in B's disk: C's Store
    // takes the Copy, and B's move stays, so its Job is not ended and
    // wanted again.
    let stuck = |mut s: Snapshot| {
        s.stuck = HashSet::from([(held.version, b_disk.store)]);
        s
    };
    assert_eq!(plan(&stuck(rule(C))), vec![fetched(&held, &c_proton)]);
    assert_eq!(plan(&stuck(b)), vec![fetched(&held, &b_disk)]);
    // Unless A, holding the Version, is passed over: B's disk may only be
    // waiting for A, and C could not fetch it either.
    let mut asleep = stuck(rule(C));
    asleep.passed_over = vec![A];
    assert_eq!(plan(&asleep), vec![]);
}

#[test]
fn a_copy_stuck_is_handed_on_only_while_a_device_holding_it_is_not_passed_over() {
    // What `fri status` asks too, so it says a Copy waited only when the
    // Planner hands it on.
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let stores = [a_vault.clone(), b_vault.clone(), c_vault.clone()];
    let by_a_and_b = held_by(&[&a_vault, &b_vault]);
    let away = |gone: &'static [DeviceId]| move |d: DeviceId| gone.contains(&d);
    assert!(holders_passed_over(&by_a_and_b, &stores, C, away(&[A, B])));
    assert!(!holders_passed_over(&by_a_and_b, &stores, C, away(&[A])));
    // This Device holding it is never passed over.
    assert!(!holders_passed_over(&by_a_and_b, &stores, A, away(&[A, B])));
    // Held by no Vault: nothing to wait for.
    assert!(!holders_passed_over(
        &held_by(&[]),
        &stores,
        C,
        away(&[A, B])
    ));
}

#[test]
fn a_store_of_the_device_holding_the_version_whose_copy_waited_a_day_is_passed_over() {
    let (a_vault, a_disk) = (vault(A), disk(A, "/media/a"));
    let (c_vault, c_proton) = (vault(C), proton(C));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &a_disk, &c_vault, &c_proton];

    let mut c = seen_from(C, ruled(2, 1, 0, &stores, &held));
    assert_eq!(plan(&c), vec![], "A places it itself");
    c.stuck = HashSet::from([(held.version, a_disk.store)]);
    assert_eq!(plan(&c), vec![fetched(&held, &c_proton)]);
    // A, whose disk is reached again, keeps its own move too.
    let mut a = seen_from(A, ruled(2, 1, 0, &stores, &held));
    a.stuck = HashSet::from([(held.version, a_disk.store)]);
    assert_eq!(plan(&a), vec![to(&held, &a_disk)]);
}

#[test]
fn a_device_not_reaching_its_first_store_fetches_into_its_next_at_once() {
    let a_vault = vault(A);
    let (b_vault, b_1, b_2) = (vault(B), disk(B, "/media/1"), disk(B, "/media/2"));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_1, &b_2];

    let mut b = seen_from(B, ruled(2, 1, 0, &stores, &held));
    b.unreachable = vec![b_1.store];
    // One Job, not two: B gives the Copy itself.
    assert_eq!(plan(&b), vec![fetched(&held, &b_2)]);
}

#[test]
fn a_vault_keeps_a_copy_when_the_only_store_that_could_take_it_waited_a_day() {
    let a_vault = vault(A);
    let (b_vault, b_disk) = (vault(B), disk(B, "/media/b"));
    let c_vault = vault(C);
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_disk, &c_vault];

    let mut c = seen_from(C, ruled(2, 1, 0, &stores, &held));
    c.stuck = HashSet::from([(held.version, b_disk.store)]);
    // B's Vault ranks first and is not stuck: C waits for it.
    assert_eq!(plan(&c), vec![]);
    let mut b = seen_from(B, ruled(2, 1, 0, &stores, &held));
    b.stuck = HashSet::from([(held.version, b_disk.store)]);
    assert_eq!(
        plan(&b),
        vec![fetched(&held, &b_disk), fetched(&held, &b_vault)]
    );
}

#[test]
fn every_fetch_move_lessens_a_short_part_as_the_mover_checks_it() {
    // This Device (ME) never holds the Version in its Vault; OTHER's Vault
    // does, and OTHER has some Stores of its own.
    let (mine_vault, theirs) = (vault(ME), vault(OTHER));
    let mine = [
        disk(ME, "/media/1"),
        disk(ME, "/media/2"),
        proton(ME),
        proton(ME),
    ];
    let their_own = [disk(OTHER, "/media/o"), proton(OTHER)];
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
    for theirs_has in subsets(&their_own) {
        let mut stores = vec![mine_vault.clone(), theirs.clone()];
        stores.extend(theirs_has.iter().cloned());
        stores.extend(mine.iter().cloned());
        let mut placeable = theirs_has.clone();
        placeable.extend(mine.iter().cloned());
        for rule in rules.iter().copied() {
            for held in subsets(&placeable) {
                let mut held: Vec<&StoreRecord> = held.iter().collect();
                held.push(&theirs);
                let placement = held_by(&held);
                // A disk or a Proton Store here stuck, or none.
                let stucks = [vec![], vec![mine[0].store], vec![mine[2].store]];
                for (away, stuck) in subsets(&mine)
                    .into_iter()
                    .flat_map(|a| stucks.iter().map(move |s| (a.clone(), s)))
                {
                    let snapshot = Snapshot {
                        device: ME,
                        rule: Some(rule),
                        stores: stores.clone(),
                        placements: vec![placement.clone()],
                        unreachable: away.iter().map(|s| s.store).collect(),
                        refused: HashSet::new(),
                        removed: Vec::new(),
                        passed_over: Vec::new(),
                        stuck: stuck.iter().map(|&s| (placement.version, s)).collect(),
                        kept: HashSet::new(),
                        doubted: HashSet::new(),
                        silent: HashSet::new(),
                    };
                    let moves = plan(&snapshot);
                    let why =
                        format!("{rule:?} held {held:?} theirs {theirs_has:?} stuck {stuck:?}");
                    for (i, m) in moves.iter().enumerate() {
                        assert!(!moves[..i].iter().any(|o| o.to == m.to), "{why}: {moves:?}");
                    }
                    for m in &moves {
                        assert!(m.fetch, "{why}: {m:?}");
                        assert!(rule.helps(&placement, &stores, m.to), "{why}: {m:?}");
                    }
                    // A Store away only keeps the move it would have had
                    // reached, so its Job waits where every Device sees it.
                    let reached = Snapshot {
                        unreachable: Vec::new(),
                        ..snapshot
                    };
                    let all_reached = plan(&reached);
                    for m in (moves.iter())
                        .filter(|_| stuck.is_empty())
                        .filter(|m| away.iter().any(|s| s.store == m.to))
                    {
                        assert!(all_reached.contains(m), "{why}: {m:?}");
                    }
                    // OTHER with no Store of its own: a fetch into a Store
                    // whenever a Store here helps, and into one reached
                    // whenever one reached helps.
                    let (kept, placed): (Vec<&Move>, Vec<&Move>) =
                        moves.iter().partition(|m| m.to == mine_vault.store);
                    if theirs_has.is_empty() {
                        let helps = |s: &StoreRecord| rule.helps(&placement, &stores, s.store);
                        let any = mine.iter().any(helps);
                        assert_eq!(placed.is_empty(), !any, "{why}");
                        // Not away and not stuck.
                        let open = (mine.iter())
                            .filter(|s| !away.contains(s) && !stuck.contains(&s.store))
                            .any(helps);
                        let placed_open = placed.iter().any(|m| {
                            !away.iter().any(|s| s.store == m.to) && !stuck.contains(&m.to)
                        });
                        assert!(placed_open || !open, "{why}");
                    }
                    if theirs_has.is_empty() && stuck.is_empty() {
                        let helps = |s: &StoreRecord| rule.helps(&placement, &stores, s.store);
                        let open = mine.iter().filter(|s| !away.contains(s)).any(helps);
                        let placed_open =
                            placed.iter().any(|m| !away.iter().any(|s| s.store == m.to));
                        assert_eq!(placed_open, open, "{why}");
                    }
                    // This Vault keeps a Copy only when more Copies are
                    // short than every Store not holding it can take, away
                    // or not (ADR 0022, last resort).
                    let can_take = (stores.iter())
                        .filter(|s| !matches!(s.kind, StoreKind::Vault { .. }))
                        .filter(|s| !placement.stores.contains(&s.store))
                        .filter(|s| !stuck.contains(&s.store))
                        .count();
                    let copies = rule.short(&placement, &stores).copies as usize;
                    assert_eq!(
                        kept.len(),
                        usize::from(copies > can_take),
                        "{why}: {moves:?}"
                    );
                    // OTHER with a Store that would lessen each short part
                    // places it itself: no fetch.
                    let short = rule.short(&placement, &stores);
                    let lessens = |part: &dyn Fn(&StoreRecord) -> bool| {
                        (theirs_has.iter()).any(|s| !placement.stores.contains(&s.store) && part(s))
                    };
                    let held_media: Vec<_> = (stores.iter())
                        .filter(|s| placement.stores.contains(&s.store))
                        .map(|s| s.media)
                        .collect();
                    if (short.offsite == 0 || lessens(&|s| s.kind.offsite()))
                        && (short.media == 0 || lessens(&|s| !held_media.contains(&s.media)))
                        && (short.copies == 0 || lessens(&|_| true))
                    {
                        assert_eq!(moves, vec![], "{why}");
                    }
                }
            }
        }
    }
}

// The Vault as a Store of last resort (ADR 0022): a Copy the Rule needs
// that no Store of any current Device can take goes into a Vault that does
// not hold the Version, downloaded and kept there.

#[test]
fn an_offsite_copy_fetched_through_transit_and_a_third_copy_kept_in_the_vault() {
    // Two Devices, an offsite Store on B only, `--copies 3 --offsite`.
    let a_vault = vault(A);
    let (b_vault, b_proton) = (vault(B), proton(B));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_proton];

    let rule = || ruled(3, 1, 1, &stores, &held);
    assert_eq!(
        plan(&seen_from(B, rule())),
        vec![fetched(&held, &b_proton), fetched(&held, &b_vault)]
    );
    assert_eq!(plan(&seen_from(A, rule())), vec![]);

    // Once in Proton, the Vault Copy alone is still wanted, and once kept
    // nothing more.
    let in_proton = held_by(&[&a_vault, &b_proton]);
    assert_eq!(
        plan(&seen_from(B, ruled(3, 1, 1, &stores, &in_proton))),
        vec![fetched(&in_proton, &b_vault)]
    );
    let kept = held_by(&[&a_vault, &b_proton, &b_vault]);
    assert_eq!(plan(&seen_from(B, ruled(3, 1, 1, &stores, &kept))), vec![]);
}

#[test]
fn an_external_disk_takes_the_third_copy_instead_of_the_vault() {
    let a_vault = vault(A);
    let (b_vault, b_proton, b_disk) = (vault(B), proton(B), disk(B, "/media/b"));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_proton, &b_disk];

    assert_eq!(
        plan(&seen_from(B, ruled(3, 1, 1, &stores, &held))),
        vec![fetched(&held, &b_proton), fetched(&held, &b_disk)]
    );

    // Even while the disk is unplugged: it comes back, so the Vault waits.
    let mut away = seen_from(B, ruled(3, 1, 1, &stores, &held));
    away.unreachable = vec![b_disk.store];
    assert_eq!(plan(&away), vec![fetched(&held, &b_proton)]);
}

#[test]
fn two_copies_one_offsite_leave_the_vault_alone() {
    let a_vault = vault(A);
    let (b_vault, b_proton) = (vault(B), proton(B));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_proton];

    assert_eq!(
        plan(&seen_from(B, ruled(2, 1, 1, &stores, &held))),
        vec![fetched(&held, &b_proton)]
    );
}

#[test]
fn of_three_devices_with_only_their_vaults_the_first_other_keeps_the_second_copy() {
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &c_vault];

    let rule = || ruled(2, 1, 0, &stores, &held);
    assert_eq!(plan(&seen_from(B, rule())), vec![fetched(&held, &b_vault)]);
    assert_eq!(plan(&seen_from(C, rule())), vec![]);
    assert_eq!(plan(&seen_from(A, rule())), vec![]);

    // B passed over: C keeps it instead.
    let mut c = seen_from(C, rule());
    c.passed_over = vec![B];
    assert_eq!(plan(&c), vec![fetched(&held, &c_vault)]);

    // Three Copies: both others keep one.
    let three = || ruled(3, 1, 0, &stores, &held);
    assert_eq!(plan(&seen_from(B, three())), vec![fetched(&held, &b_vault)]);
    assert_eq!(plan(&seen_from(C, three())), vec![fetched(&held, &c_vault)]);

    // A removed Device's Vault keeps nothing.
    let mut gone = seen_from(C, rule());
    gone.removed = vec![B];
    assert_eq!(plan(&gone), vec![fetched(&held, &c_vault)]);
}

#[test]
fn a_store_of_a_device_passed_over_does_not_hold_up_a_vault_copy() {
    // B, with a disk, has been away for weeks; C has only its Vault.
    let a_vault = vault(A);
    let (b_vault, b_disk) = (vault(B), disk(B, "/media/b"));
    let c_vault = vault(C);
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &b_disk, &c_vault];

    let mut c = seen_from(C, ruled(2, 1, 0, &stores, &held));
    assert_eq!(plan(&c), vec![], "B's disk takes it once B is back");
    c.passed_over = vec![B];
    assert_eq!(plan(&c), vec![fetched(&held, &c_vault)]);
}

#[test]
fn a_vault_whose_copy_waited_a_day_does_not_hold_up_the_next() {
    // B ranks first but its Job has waited for over a day, as on a disk
    // with no room: C keeps the Copy too, and B's move stays, so its Job
    // is not ended and wanted again.
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let held = held_by(&[&a_vault]);
    let stores = [&a_vault, &b_vault, &c_vault];

    let stuck = |device| {
        let mut s = seen_from(device, ruled(2, 1, 0, &stores, &held));
        s.stuck = HashSet::from([(held.version, b_vault.store)]);
        s
    };
    assert_eq!(plan(&stuck(C)), vec![fetched(&held, &c_vault)]);
    assert_eq!(plan(&stuck(B)), vec![fetched(&held, &b_vault)]);
    // A Version wanted in B's Vault later waits its own day there: another
    // Version's Job stuck is no help to it, so it gets no Copy more.
    let later = held_by(&[&a_vault]);
    let mut s = stuck(C);
    s.placements = vec![later.clone()];
    assert_eq!(plan(&s), vec![]);
}

#[test]
fn one_device_with_only_its_vault_moves_nothing() {
    let vault = vault(ME);
    let held = held_by(&[&vault]);
    assert_eq!(plan(&ruled(2, 1, 0, &[&vault], &held)), vec![]);
}

#[test]
fn no_vault_copy_is_kept_for_a_version_short_only_of_media_or_offsite() {
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let held = held_by(&[&a_vault, &b_vault]);
    let stores = [&a_vault, &b_vault, &c_vault];

    for (n, m, k) in [(2, 2, 0), (2, 1, 1), (2, 2, 1)] {
        let snapshot = seen_from(C, ruled(n, m, k, &stores, &held));
        assert_eq!(plan(&snapshot), vec![], "{n} {m} {k}");
    }
    // Short of Copies too: one Vault Copy, for the Copies alone.
    assert_eq!(
        plan(&seen_from(C, ruled(3, 2, 1, &stores, &held))),
        vec![fetched(&held, &c_vault)]
    );
}

#[test]
fn a_vault_copy_is_kept_only_when_no_store_can_take_one_by_every_devices_plan() {
    // Every Library shape of three Devices, A holding the Version in its
    // Vault, each with some of a disk and an offsite Store, and the
    // Version in some of them: the moves of all three together.
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let pool = [
        disk(A, "/media/a"),
        proton(A),
        disk(B, "/media/b"),
        proton(B),
        disk(C, "/media/c"),
        proton(C),
    ];
    let vaults = [&a_vault, &b_vault, &c_vault];
    let is_vault = |id: StoreId| vaults.iter().any(|v| v.store == id);
    let mut rules = Vec::new();
    for n in 1..=4 {
        for m in 1..=n.min(3) {
            for k in 0..=n.min(2) {
                rules.push(Rule {
                    min_copies: n,
                    media: m,
                    offsite: k,
                });
            }
        }
    }
    for others in subsets(&pool) {
        let mut stores: Vec<StoreRecord> = vaults.iter().map(|&v| v.clone()).collect();
        stores.extend(others.iter().cloned());
        for in_stores in subsets(&others) {
            let mut held: Vec<&StoreRecord> = in_stores.iter().collect();
            held.push(&a_vault);
            let placement = held_by(&held);
            // B's Vault, ranked first, or B's first other Store, stuck or
            // not.
            let mut stucks = vec![vec![], vec![b_vault.store]];
            if let Some(b_store) = others.iter().find(|s| s.kind.device() == B) {
                stucks.push(vec![b_store.store]);
            }
            for (rule, stuck) in
                (rules.iter().copied()).flat_map(|r| stucks.iter().map(move |s| (r, s)))
            {
                let snapshot = |device| Snapshot {
                    device,
                    rule: Some(rule),
                    stores: stores.clone(),
                    placements: vec![placement.clone()],
                    unreachable: Vec::new(),
                    refused: HashSet::new(),
                    removed: Vec::new(),
                    passed_over: Vec::new(),
                    stuck: stuck.iter().map(|&s| (placement.version, s)).collect(),
                    kept: HashSet::new(),
                    doubted: HashSet::new(),
                    silent: HashSet::new(),
                };
                let moves: Vec<Move> = [A, B, C]
                    .into_iter()
                    .flat_map(|d| plan(&snapshot(d)))
                    .collect();
                let why =
                    format!("{rule:?} stuck {stuck:?} stores {others:?} held {held:?}: {moves:?}");
                for m in &moves {
                    assert!(rule.helps(&placement, &stores, m.to), "{why}");
                }
                let short = rule.short(&placement, &stores);
                let (kept, placed): (Vec<&Move>, Vec<&Move>) =
                    moves.iter().partition(|m| is_vault(m.to));
                assert!(kept.iter().all(|m| m.fetch), "{why}");
                // A Store stuck hands its Copy on, never adds one: all
                // Devices together place no more Copies in Stores not
                // stuck than they do with none stuck, or than it is short.
                let none_stuck: usize = [A, B, C]
                    .into_iter()
                    .map(|d| {
                        let mut s = snapshot(d);
                        s.stuck = HashSet::new();
                        plan(&s).len()
                    })
                    .sum();
                let counted = moves.iter().filter(|m| !stuck.contains(&m.to)).count();
                let missing = rule.missing(&placement, &stores) as usize;
                assert!(counted <= none_stuck.max(missing), "{why}");
                // Every Store not holding it and not stuck, whichever
                // Device reaches it.
                let can_take = (stores.iter())
                    .filter(|s| !is_vault(s.store) && !placement.stores.contains(&s.store))
                    .filter(|s| !stuck.contains(&s.store))
                    .count();
                // Vault Copies only for the Copies short beyond what every
                // Store can take, one for each, as far as the two Vaults
                // not holding it go; and then every such Store is filled,
                // at once when A has no Store of its own to fill first.
                // B stuck keeps its move, and C keeps one more.
                let beyond = (short.copies as usize).saturating_sub(can_take);
                let more = usize::from(beyond > 0 && stuck.contains(&b_vault.store));
                assert_eq!(kept.len(), (beyond + more).min(2), "{why}");
                if more == 1 {
                    assert!(kept.iter().any(|m| m.to == b_vault.store), "{why}");
                    assert!(kept.iter().any(|m| m.to == c_vault.store), "{why}");
                }
                let placed = placed.iter().filter(|m| !stuck.contains(&m.to)).count();
                if beyond > 0 && !others.iter().any(|s| s.kind.device() == A) {
                    assert_eq!(placed, can_take, "{why}");
                }
            }
        }
    }
}

// A Copy kept in a Vault as a last resort is released once the Rule is
// met without it, as a Remove download (ADR 0017, ADR 0022): the Planner
// plans as if it were not there, so a Store that can take a Copy takes
// it, and the Vault lets its Copy go once that one is recorded.

/// `snapshot`, with the Copies of `kept` kept in Vaults as a last resort.
fn kept(mut snapshot: Snapshot, kept: &[(&Placement, &StoreRecord)]) -> Snapshot {
    snapshot.kept = (kept.iter()).map(|(p, s)| (p.version, s.store)).collect();
    snapshot
}

/// `placement`'s Version, held by `stores`.
fn now_in(placement: &Placement, stores: &[&StoreRecord]) -> Placement {
    Placement {
        stores: stores.iter().map(|s| s.store).collect(),
        ..placement.clone()
    }
}

#[test]
fn a_kept_copy_is_released_once_a_store_holds_the_copy_it_stood_for() {
    // Two Devices with only their Vaults and two Copies: B's Vault kept
    // the second. Then A adds a disk.
    let (a_vault, b_vault, a_disk) = (vault(A), vault(B), disk(A, "/media/a"));
    let stores = [&a_vault, &b_vault, &a_disk];
    let held = held_by(&[&a_vault, &b_vault]);
    let seen = |placement: &Placement, device| {
        let snapshot = seen_from(device, ruled(2, 1, 0, &stores, placement));
        kept(snapshot, &[(placement, &b_vault)])
    };

    // The disk takes the Copy B's Vault stood for, from A's Vault, and B
    // keeps its own until that one is recorded.
    assert_eq!(plan(&seen(&held, A)), vec![to(&held, &a_disk)]);
    assert_eq!(plan(&seen(&held, B)), vec![]);
    assert_eq!(released(&seen(&held, B)), vec![]);

    let placed = now_in(&held, &[&a_vault, &b_vault, &a_disk]);
    assert_eq!(released(&seen(&placed, B)), vec![placed.version]);
    assert_eq!(released(&seen(&placed, A)), vec![], "only B lets go of B's");
    for device in [A, B] {
        assert_eq!(plan(&seen(&placed, device)), vec![]);
    }

    // Released, nothing comes back.
    let after = now_in(&held, &[&a_vault, &a_disk]);
    for device in [A, B] {
        assert_eq!(plan(&seen(&after, device)), vec![]);
        assert_eq!(released(&seen(&after, device)), vec![]);
    }
}

#[test]
fn under_the_default_rule_a_new_offsite_store_frees_the_vault_that_kept_the_copy() {
    // Two Copies, two kinds, one offsite, and only Vaults: B's Vault keeps
    // the second Copy, and the kinds and offsite cannot be met (P5). A
    // then adds Proton Drive.
    let (a_vault, b_vault, a_proton) = (vault(A), vault(B), proton(A));
    let stores = [&a_vault, &b_vault, &a_proton];
    let held = held_by(&[&a_vault, &b_vault]);
    let seen = |placement: &Placement, device| {
        let snapshot = seen_from(device, ruled(2, 2, 1, &stores, placement));
        kept(snapshot, &[(placement, &b_vault)])
    };

    assert_eq!(plan(&seen(&held, A)), vec![to(&held, &a_proton)]);
    assert_eq!(released(&seen(&held, B)), vec![]);
    let placed = now_in(&held, &[&a_vault, &b_vault, &a_proton]);
    assert_eq!(released(&seen(&placed, B)), vec![placed.version]);
}

#[test]
fn a_kept_copy_the_rule_still_needs_stays_and_no_other_vault_keeps_one() {
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let stores = [&a_vault, &b_vault, &c_vault];
    let held = held_by(&[&a_vault, &b_vault]);
    for device in [A, B, C] {
        let snapshot = seen_from(device, ruled(2, 1, 0, &stores, &held));
        let snapshot = kept(snapshot, &[(&held, &b_vault)]);
        assert_eq!(plan(&snapshot), vec![], "{device:?}");
        assert_eq!(released(&snapshot), vec![], "{device:?}");
    }
}

#[test]
fn a_copy_whose_store_lacks_its_catalog_copy_releases_nothing_and_is_not_put_again() {
    // A's disk took the Copy B's Vault stood for, but A was lost before the
    // disk held the Catalog Copy that reads it (#197): the disk holds packs
    // no other Device can read.
    let (a_vault, b_vault, a_disk) = (vault(A), vault(B), disk(A, "/media/a"));
    let stores = [&a_vault, &b_vault, &a_disk];
    let held = held_by(&[&a_vault, &b_vault]);
    let seen = |placement: &Placement, device| {
        let snapshot = seen_from(device, ruled(2, 1, 0, &stores, placement));
        kept(snapshot, &[(placement, &b_vault)])
    };
    let put = Placement {
        unmapped: vec![a_disk.store],
        ..held.clone()
    };
    // B keeps its Copy, and the disk is not given the Copy again.
    for device in [A, B] {
        assert_eq!(released(&seen(&put, device)), vec![]);
        assert_eq!(plan(&seen(&put, device)), vec![]);
    }

    // Once the disk holds it, B lets its Copy go.
    let counted = now_in(&held, &[&a_vault, &b_vault, &a_disk]);
    assert_eq!(released(&seen(&counted, B)), vec![counted.version]);
}

#[test]
fn a_copy_not_kept_as_a_last_resort_is_never_released_and_counts() {
    // B's Copy came from `fri get`, or is of a File at home on B: no Job
    // kept it, so it counts like any Copy and stays.
    let (a_vault, b_vault, a_disk) = (vault(A), vault(B), disk(A, "/media/a"));
    let stores = [&a_vault, &b_vault, &a_disk];
    let held = held_by(&[&a_vault, &b_vault]);
    for device in [A, B] {
        let snapshot = seen_from(device, ruled(2, 1, 0, &stores, &held));
        assert_eq!(plan(&snapshot), vec![]);
        assert_eq!(released(&snapshot), vec![]);
    }
    let more = now_in(&held, &[&a_vault, &b_vault, &a_disk]);
    let snapshot = seen_from(B, ruled(2, 1, 0, &stores, &more));
    assert_eq!(released(&snapshot), vec![]);
}

#[test]
fn of_two_kept_copies_one_store_frees_only_the_vault_added_last() {
    // Three Copies with only Vaults: B and C each kept one. A adds a
    // disk, which stands for one of them: C's, the Vault added last, so
    // the two never let go at once.
    let (a_vault, b_vault, c_vault, a_disk) = (vault(A), vault(B), vault(C), disk(A, "/a"));
    let stores = [&a_vault, &b_vault, &c_vault, &a_disk];
    let held = held_by(&[&a_vault, &b_vault, &c_vault, &a_disk]);
    let seen = |n, device| {
        let snapshot = seen_from(device, ruled(n, 1, 0, &stores, &held));
        kept(snapshot, &[(&held, &b_vault), (&held, &c_vault)])
    };
    assert_eq!(released(&seen(3, C)), vec![held.version]);
    assert_eq!(released(&seen(3, B)), vec![]);
    // Two Copies: both may go together, as A's Vault and the disk meet it.
    assert_eq!(released(&seen(2, C)), vec![held.version]);
    assert_eq!(released(&seen(2, B)), vec![held.version]);
}

#[test]
fn a_kept_copy_no_other_vault_holds_goes_to_a_store_of_its_own_device_first() {
    // A was removed; B's Vault kept the only Vault Copy, and B adds a disk.
    let (a_vault, b_vault, c_vault, b_disk) = (vault(A), vault(B), vault(C), disk(B, "/b"));
    let stores = [&a_vault, &b_vault, &c_vault, &b_disk];
    let held = held_by(&[&b_vault, &c_vault]);
    let seen = |placement: &Placement, device| {
        let mut snapshot = seen_from(device, ruled(2, 1, 0, &stores, placement));
        snapshot.removed = vec![A];
        kept(snapshot, &[(placement, &b_vault)])
    };
    assert_eq!(plan(&seen(&held, B)), vec![to(&held, &b_disk)]);
    assert_eq!(plan(&seen(&held, C)), vec![]);
    let placed = now_in(&held, &[&b_vault, &c_vault, &b_disk]);
    assert_eq!(released(&seen(&placed, B)), vec![placed.version]);
}

#[test]
fn without_a_rule_nothing_is_released() {
    let (a_vault, b_vault) = (vault(A), vault(B));
    let held = held_by(&[&a_vault, &b_vault]);
    let snapshot = seen_from(B, ruled(1, 1, 0, &[&a_vault, &b_vault], &held));
    let mut snapshot = kept(snapshot, &[(&held, &b_vault)]);
    assert_eq!(released(&snapshot), vec![held.version]);
    snapshot.rule = None;
    assert_eq!(released(&snapshot), vec![]);
}

/// A Library of Devices A, B and C with one Version, as the simulation
/// below records it.
#[derive(Clone)]
struct World {
    stores: Vec<StoreRecord>,
    placement: Placement,
    /// The Copies kept in Vaults as a last resort.
    kept: HashSet<(VersionId, StoreId)>,
    removed: Vec<DeviceId>,
}

impl World {
    fn vault_of(&self, device: DeviceId) -> StoreId {
        (self.stores.iter())
            .find(|s| matches!(s.kind, StoreKind::Vault { .. }) && s.kind.device() == device)
            .unwrap()
            .store
    }

    fn seen_by(&self, device: DeviceId, rule: Rule) -> Snapshot {
        Snapshot {
            device,
            rule: Some(rule),
            stores: self.stores.clone(),
            placements: vec![self.placement.clone()],
            unreachable: Vec::new(),
            refused: HashSet::new(),
            removed: self.removed.clone(),
            passed_over: Vec::new(),
            stuck: HashSet::new(),
            kept: self.kept.clone(),
            doubted: HashSet::new(),
            silent: HashSet::new(),
        }
    }

    /// How far the Version is from `rule` by the Copies a current Device
    /// can still reach.
    fn short(&self, rule: Rule) -> fridrive_catalog::Short {
        let mut reached = self.placement.clone();
        reached.stores.retain(|s| {
            (self.stores.iter()).any(|r| r.store == *s && !self.removed.contains(&r.kind.device()))
        });
        rule.short(&reached, &self.stores)
    }
}

/// Every current Device plans and releases, and all of it is recorded,
/// until nothing changes. With `stale`, B plans and releases from what the
/// Library was a round before, as when it has not heard of the others'
/// work yet. Panics if it never settles, or if the Copies released in a
/// round, on their own, leave the Version short of any part of `rule` by
/// the Copies that can still be reached more than before them.
fn settle(rule: Rule, world: &mut World, stale: bool) {
    let devices: Vec<DeviceId> = ([A, B, C].into_iter())
        .filter(|d| !world.removed.contains(d))
        .collect();
    let mut before = world.clone();
    for _ in 0..12 {
        let level = !stale || (before.placement == world.placement && before.kept == world.kept);
        let view = |d| match stale && d == B {
            true => before.seen_by(d, rule),
            false => world.seen_by(d, rule),
        };
        let moves: Vec<Move> = (devices.iter()).flat_map(|&d| plan(&view(d))).collect();
        // The Mover keeps each Job by the same test.
        let counted = counted(&world.seen_by(A, rule), &world.placement);
        for m in moves.iter().filter(|_| !stale) {
            assert!(rule.helps(&counted, &world.stores, m.to), "{rule:?} {m:?}");
        }
        let freed: Vec<StoreId> = (devices.iter())
            .filter(|&&d| !released(&view(d)).is_empty())
            .map(|&d| world.vault_of(d))
            .filter(|v| world.placement.stores.contains(v))
            .collect();
        if moves.is_empty() && freed.is_empty() && level {
            return;
        }
        let why = format!("{rule:?} {:?} {moves:?} freed {freed:?}", world.stores);
        before = world.clone();
        let was = world.short(rule);
        world.placement.stores.retain(|s| !freed.contains(s));
        let now = world.short(rule);
        assert!(now.copies <= was.copies, "{why}");
        assert!(now.media <= was.media, "{why}");
        assert!(now.offsite <= was.offsite, "{why}");
        let vaults: Vec<StoreId> = devices.iter().map(|&d| world.vault_of(d)).collect();
        for m in &moves {
            if !world.placement.stores.contains(&m.to) {
                world.placement.stores.push(m.to);
                if vaults.contains(&m.to) {
                    world.kept.insert((m.version, m.to));
                }
            }
        }
    }
    panic!(
        "{rule:?} with {:?} never settled: {:?}",
        world.stores, world.placement
    );
}

#[test]
fn keeping_and_releasing_settle_and_never_leave_a_version_shorter() {
    // Three Devices with only their Vaults: A holds a Version, and the
    // others keep Copies of it as the Rule needs. Then Stores are added,
    // some before C's Vault; then B is removed; then the Rule is lowered
    // to one Copy, which A's Vault meets alone.
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let pool = [disk(A, "/a"), proton(A), disk(B, "/b"), proton(C)];
    let one = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    for n in 1..=3 {
        for m in 1..=n {
            for k in 0..=n.min(2) {
                let rule = Rule {
                    min_copies: n,
                    media: m,
                    offsite: k,
                };
                for (others, stale, c_last) in subsets(&pool)
                    .into_iter()
                    .flat_map(|o| [false, true].map(|s| (o.clone(), s)))
                    .flat_map(|(o, s)| [false, true].map(|c| (o.clone(), s, c)))
                {
                    let why = format!("{rule:?} {others:?} stale {stale} C last {c_last}");
                    let mut world = World {
                        stores: vec![a_vault.clone(), b_vault.clone(), c_vault.clone()],
                        placement: held_by(&[&a_vault]),
                        kept: HashSet::new(),
                        removed: Vec::new(),
                    };
                    settle(rule, &mut world, stale);
                    assert_eq!(world.placement.stores.len(), n as usize, "{why}");

                    // Added Stores; C's Vault after them, as when C joined
                    // later.
                    world.stores = vec![a_vault.clone(), b_vault.clone()];
                    if c_last {
                        world.stores.extend(others.iter().cloned());
                        world.stores.push(c_vault.clone());
                    } else {
                        world.stores.push(c_vault.clone());
                        world.stores.extend(others.iter().cloned());
                    }
                    settle(rule, &mut world, stale);
                    assert_eq!(world.short(rule).copies, 0, "{why}");
                    // A kept Copy stays only for Copies no Store can give.
                    let kept_now = |w: &World| {
                        (w.placement.stores.iter())
                            .filter(|&&s| w.kept.contains(&(w.placement.version, s)))
                            .count()
                    };
                    if kept_now(&world) > 0 {
                        assert_eq!(world.placement.stores.len(), n as usize, "{why}");
                    }

                    // B removed: its Vault's Copies are lost, and its
                    // Stores no Device reaches.
                    let mut gone = world.clone();
                    let b = gone.vault_of(B);
                    gone.placement.stores.retain(|&s| s != b);
                    gone.removed = vec![B];
                    settle(rule, &mut gone, stale);
                    // A Rule lowered since: no Copy is released for one
                    // only B's Stores hold.
                    let lower = Rule {
                        min_copies: (n - 1).max(1),
                        media: m.min((n - 1).max(1)),
                        offsite: k.min(n - 1),
                    };
                    settle(lower, &mut gone, stale);

                    settle(one, &mut world, stale);
                    assert_eq!(world.placement.stores[0], a_vault.store, "{why}");
                    assert_eq!(kept_now(&world), 0, "{why}");
                }
            }
        }
    }
}

#[test]
fn a_copy_only_a_removed_device_reaches_frees_no_kept_copy() {
    // B was removed with its disk; the Rule, lowered to two Copies, is met
    // only with the disk's Copy, which no Device can reach.
    let (a_vault, b_vault, c_vault, b_disk) = (vault(A), vault(B), vault(C), disk(B, "/b"));
    let stores = [&a_vault, &b_vault, &c_vault, &b_disk];
    let held = held_by(&[&a_vault, &b_disk, &c_vault]);
    let mut snapshot = kept(
        seen_from(C, ruled(2, 1, 0, &stores, &held)),
        &[(&held, &c_vault)],
    );
    assert_eq!(released(&snapshot), vec![held.version]);
    snapshot.removed = vec![B];
    assert_eq!(released(&snapshot), vec![]);
}

#[test]
fn a_copy_in_a_doubted_store_frees_no_kept_copy_but_is_planned_by() {
    // B was taken as lost by a recovery (#406).
    let (a_vault, b_vault, c_vault, b_disk) = (vault(A), vault(B), vault(C), disk(B, "/b"));
    let c_disk = disk(C, "/c");
    let stores = [&a_vault, &b_vault, &c_vault, &b_disk, &c_disk];
    let held = held_by(&[&a_vault, &b_disk, &c_vault]);
    let mut snapshot = kept(
        seen_from(C, ruled(2, 1, 0, &stores, &held)),
        &[(&held, &c_vault)],
    );
    snapshot.doubted = HashSet::from([b_disk.store]);
    assert_eq!(released(&snapshot), vec![]);
    assert_eq!(plan(&snapshot), vec![]);
    snapshot.doubted = HashSet::new();
    assert_eq!(released(&snapshot), vec![held.version]);
}

/// A Copy let go is needed again just when it would not be let go: so neither
/// undoes the other, whatever changed in between (#406).
#[test]
fn a_copy_let_go_is_needed_again_exactly_when_it_would_not_be_released() {
    let (a_vault, b_vault, c_vault) = (vault(A), vault(B), vault(C));
    let pool = [disk(A, "/a"), proton(A), disk(B, "/b"), proton(C)];
    let (mut again, mut gone) = (0, 0);
    for others in subsets(&pool) {
        for (n, m, k) in [(1, 1, 0), (2, 1, 0), (2, 2, 1), (3, 1, 0), (3, 2, 2)] {
            for (removed, c_kept) in [(vec![], false), (vec![A], true), (vec![B], true)] {
                let mut stores = vec![&a_vault, &b_vault, &c_vault];
                stores.extend(&others);
                let mut holding = vec![&a_vault, &b_vault, &c_vault];
                holding.extend(&others);
                let held = held_by(&holding);
                let mut kept_in = vec![(&held, &b_vault)];
                if c_kept {
                    kept_in.push((&held, &c_vault));
                }
                let mut now = kept(seen_from(B, ruled(n, m, k, &stores, &held)), &kept_in);
                now.removed = removed;
                let released = released(&now);
                assert_eq!(needed_again(&now, &HashSet::from([held.version])), vec![]);

                now.placements[0].stores.retain(|s| *s != b_vault.store);
                now.kept.remove(&(held.version, b_vault.store));
                assert_eq!(needed_again(&now, &HashSet::new()), vec![]);
                let needed = needed_again(&now, &HashSet::from([held.version]));
                assert_ne!(released.is_empty(), needed.is_empty(), "{n} {m} {k}");
                again += needed.len();
                gone += released.len();
            }
        }
    }
    assert!(again > 0 && gone > 0);
}

/// A Copy in a removed Device's disk is in no `Placement`, so it is made
/// again in a Store of this Device's.
#[test]
fn a_version_only_a_removed_devices_disk_held_too_is_put_in_this_devices_disk() {
    let (vault, mine, gone) = (vault(ME), disk(ME, "/media/a"), disk(OTHER, "/media/b"));
    let short = held_by(&[&vault]);
    let mut snapshot = snapshot(2, &[&vault, &gone, &mine], std::slice::from_ref(&short));
    snapshot.removed = vec![OTHER];
    assert_eq!(plan(&snapshot), [to(&short, &mine)]);
}

/// Where the Copies of a File saved here end, whichever Device puts them.
#[test]
fn a_rule_settles_in_the_stores_every_devices_plan_leads_to() {
    let (a_vault, b_vault) = (vault(A), vault(B));
    let (a_disk, b_disk, b_proton) = (disk(A, "/a"), disk(B, "/b"), proton(B));
    let stores: Vec<StoreRecord> = [&a_vault, &b_vault, &a_disk, &b_proton, &b_disk]
        .map(Clone::clone)
        .to_vec();
    let rule = |min_copies, media, offsite| Rule {
        min_copies,
        media,
        offsite,
    };
    let ids = |of: &[&StoreRecord]| of.iter().map(|s| s.store).collect::<Vec<_>>();
    let ends = |rule, from| settled(rule, from, &stores);

    assert_eq!(ends(rule(1, 1, 0), A), ids(&[&a_vault]));
    assert_eq!(ends(rule(2, 1, 0), A), ids(&[&a_vault, &a_disk]));
    // The Device asked puts it in its own first.
    assert_eq!(ends(rule(2, 1, 0), B), ids(&[&b_vault, &b_proton]));
    // Only the other Device reaches one in another location.
    let mut offsite = ends(rule(2, 2, 1), A);
    assert_eq!(offsite.remove(0), a_vault.store);
    assert!(offsite.contains(&b_proton.store));
    // Another's Vault only once every other Store has one.
    let four = ends(rule(4, 1, 0), A);
    assert_eq!(four.len(), 4);
    assert!(!four.contains(&b_vault.store));
    assert_eq!(ends(rule(5, 1, 0), A).len(), 5);
    // One that cannot be met fills what there is, and no Store twice.
    assert_eq!(ends(rule(9, 3, 2), A).len(), 5);
}
