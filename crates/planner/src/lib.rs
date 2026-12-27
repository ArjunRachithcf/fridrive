//! The Planner: every placement decision, as a pure function of a Catalog
//! snapshot. It holds no state and touches no Store, so it reruns after
//! every change and its answer depends only on what the Catalog says.
//!
//! This cut meets the Library's Rule from this Device: for each Version it
//! works out what it is short of in Copies, offsite Copies and kinds of
//! media, then picks this Device's open Stores (not holding the Version,
//! not refused for it) in ADR 0022's order: offsite Stores
//! while offsite is short, then a Store of a new kind while kinds are
//! short, then any Store while Copies are short, each in the order the
//! Stores were added. A Store out of reach is passed for the next one this
//! Device can use; when only another Device's Store comes next, it keeps
//! its pick, so its Job waits in the Catalog. A Job open a day with no
//! Job ahead of it in its Store ended with its Copy for as long is stuck, and on every Device
//! the next Store gives that Copy, so a Store unplugged for good or full
//! holds up no Copy for long (ADR 0022, P4). The Copy comes from
//! this Device's Vault, the only place its packs can be made. A Version the
//! Vault does not hold is fetched for any part it is short of that no
//! Device whose Vault holds it has a Store of its own to lessen (ADR 0022):
//! the moves are marked `fetch`, the Version is downloaded from one that
//! holds it and passes through transit packs into the Store (ADR 0021), so
//! this Vault never holds a Copy of it and the Planner sees the Copy only
//! once it is in that Store. When several Devices could each give it, the
//! Stores are taken in the order they were added, the same on every
//! Device, and this Device fetches only for those of its own that come
//! first. When a Version is short of more Copies than every Store of every
//! current Device can take, the first Vaults not holding it keep one each,
//! as a last resort (ADR 0022): a fetch move into this Device's own Vault,
//! a download kept and recorded there, as after `fri get`.
//!
//! A Copy kept so is planned as if it were not there (`counted`), so once
//! a Store can take a Copy, it takes the one the Vault stood for; once that
//! one counts, its Store holding the Catalog Copy that reads it (#197), the
//! Vault lets its Copy go (`released`), as a Remove download (ADR 0017).
//! Both ask `Rule::helps`, `released` of no more Copies than the Planner,
//! so a Copy released is never wanted back, nor one wanted released, but
//! when another Device took away what it counted on before it heard of the
//! release (`needed_again`).

use std::collections::HashSet;

use fridrive_catalog::{
    DeviceId, FileId, Placement, Rule, StoreId, StoreKind, StoreRecord, VersionId,
};

/// What the Planner reads from the Catalog.
pub struct Snapshot {
    /// The Device that carries out the moves.
    pub device: DeviceId,
    /// The Library's Rule (`LibraryRule`).
    pub rule: Option<Rule>,
    /// Every Store (`Stores`).
    pub stores: Vec<StoreRecord>,
    /// Where every Version's Copies are (`Placements`).
    pub placements: Vec<Placement>,
    /// Stores the Device could not reach lately, such as a disk that is
    /// not connected: the next Store is used instead. When no Store of
    /// this Device's can, a move into one that comes first stays, so its
    /// Job waits where every Device sees it (see `stuck`).
    pub unreachable: Vec<StoreId>,
    /// Stores that lately held a different pack under a name a Version
    /// needs; that Version goes to the next Store instead.
    pub refused: HashSet<(VersionId, StoreId)>,
    /// Devices removed from the Library (`Removed`): their Vaults give no
    /// Version, and their Stores are no Device's to fill.
    pub removed: Vec<DeviceId>,
    /// Devices this one has not synced with for over `ALERT_AFTER` (a
    /// day): a Store of theirs that comes first does not hold up a fetch
    /// here (ADR 0022, P4). A Device whose Vault holds the Version is never
    /// passed over.
    pub passed_over: Vec<DeviceId>,
    /// Copy Jobs, by Version and Store, open for over `ALERT_AFTER` (a
    /// day) with no Job ahead of them in that Store ended with its Copy for as long
    /// (`Job::stuck_at`), as on a disk unplugged for good or full, a
    /// Proton account with no room, or a Device gone for weeks; a Store
    /// working through a backlog ends Jobs as it goes and has none. Such a Store,
    /// whichever Device reaches it, does not hold up the next one for that
    /// Version, nor a last-resort Copy (ADR 0022, P4), and keeps its own
    /// move; unless every Device whose Vault holds the Version is passed
    /// over, when no Store could fetch it either.
    pub stuck: HashSet<(VersionId, StoreId)>,
    /// Copies kept in Vaults as a last resort, by Version and Vault: those
    /// recorded while a Copy Job into that Vault was open (`KeptInVaults`).
    /// A Copy in this Device's Vault of a File at home here (one a folder
    /// it watches ever held) is left out: it is no last resort (ADR 0017).
    pub kept: HashSet<(VersionId, StoreId)>,
    /// Stores of current Devices whose Copies no release counts on, though the
    /// Planner does: those of a Device a recovery took as lost (ADR 0023).
    pub doubted: HashSet<StoreId>,
    /// Vaults whose Copies kept as a last resort no release counts on: those
    /// of Devices not heard of for long, which may have let them go since
    /// (ADR 0022, #406).
    pub silent: HashSet<StoreId>,
}

/// Put a Copy of `version`, a Version of `file`, into the Store `to`, from
/// this Device's Vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub file: FileId,
    pub version: VersionId,
    pub to: StoreId,
    /// The Vault does not hold the Version: it is downloaded from another
    /// Device's Vault and passes through transit packs (ADR 0021), or, when
    /// `to` is this Device's own Vault, kept there as a last resort.
    pub fetch: bool,
}

/// The moves that bring every Version up to the Rule, as far as this
/// Device's Stores allow, in the order the Versions were recorded. A
/// Version gets the first offsite Stores while offsite Copies are short,
/// then the first Stores of kinds it lacks while kinds of media are short,
/// then the next Stores while Copies are short; every pick lessens a short
/// part (`Rule::helps`). A Version only other
/// Devices' Vaults hold is fetched, in the same order, into the Stores
/// here that would lessen a part none of those Devices has a Store for,
/// as `fetches` says, or into this Vault as a last resort.
pub fn plan(snapshot: &Snapshot) -> Vec<Move> {
    let Some(rule) = snapshot.rule else {
        return Vec::new();
    };
    let mine = |kind: &StoreKind| kind.device() == snapshot.device;
    let Some(vault) = snapshot
        .stores
        .iter()
        .find(|s| matches!(s.kind, StoreKind::Vault { .. }) && mine(&s.kind))
    else {
        return Vec::new();
    };
    let targets: Vec<&StoreRecord> = snapshot
        .stores
        .iter()
        .filter(|s| s.store != vault.store && mine(&s.kind))
        .collect();
    let mut moves = Vec::new();
    for placement in &snapshot.placements {
        let placement = &held(placement);
        let counted = counted(snapshot, placement);
        if rule.missing(&counted, &snapshot.stores) == 0 {
            continue;
        }
        // Reached now or not: one out of reach keeps its place, as every
        // other Device ranks it (`ranked`).
        let open: Vec<&StoreRecord> = targets
            .iter()
            .filter(|s| !placement.stores.contains(&s.store))
            .filter(|s| !snapshot.refused.contains(&(placement.version, s.store)))
            .copied()
            .collect();
        if !placement.stores.contains(&vault.store) {
            moves.extend(fetches(snapshot, &rule, placement, &counted, &open));
            continue;
        }
        let picks = ranked(snapshot, &rule, placement, &counted, &open, Parts::ALL);
        moves.extend(picks.into_iter().map(|to| Move {
            file: placement.file,
            version: placement.version,
            to: to.store,
            fetch: false,
        }));
    }
    moves
}

/// The Copies of `placement`'s Version the Rule is planned by: all but
/// those kept in Vaults as a last resort (`Snapshot::kept`), so a Store
/// that can take a Copy takes the one a Vault kept, which is then
/// released. A Copy Job is needed while its Store lessens a short part of
/// these, as `Rule::helps` says: the Mover asks it of the same Copies.
/// A Copy waiting for its Store's Catalog Copy (`Placement::unmapped`) is
/// planned by, so it is not put again elsewhere meanwhile; it counts for
/// nothing else, and lets no Vault's Copy go (`released`).
pub fn counted(snapshot: &Snapshot, placement: &Placement) -> Placement {
    let mut counted = held(placement);
    (counted.stores).retain(|&s| !snapshot.kept.contains(&(placement.version, s)));
    counted
}

/// `placement` with the Copies waiting for their Catalog Copy among those
/// held: what the Planner plans by.
fn held(placement: &Placement) -> Placement {
    let mut held = placement.clone();
    held.stores.append(&mut held.unmapped);
    held
}

/// The Versions whose Copy this Device's Vault kept as a last resort is
/// no longer needed, in the order they were recorded: the Rule is met
/// without it, by Copies recorded already, so it lessens no short part
/// (`Rule::helps`), and the Planner would not keep it again. Other Vaults
/// may let theirs go at the same time, before either hears of the other,
/// so the Copies kept in Vaults added after this one count as gone too:
/// the Vault added last lets go first, and whatever all of them release
/// together, the Rule stays met. Only Copies a current Device reaches
/// count: one in a Store of a removed Device may be out of every Device's
/// reach, and one whose Store may not hold the Catalog Copy that reads it
/// (`Placement::unmapped`) cannot be read there without the Device that
/// put it (#197), nor does one in a Store `doubted`, nor one kept in a Vault
/// that is `silent`. A Copy no Job kept, as one `fri get` downloaded, is never
/// released.
pub fn released(snapshot: &Snapshot) -> Vec<VersionId> {
    let Some(rule) = snapshot.rule else {
        return Vec::new();
    };
    in_this_vault(snapshot, rule, false, |p, vault| {
        p.stores.contains(&vault) && snapshot.kept.contains(&(p.version, vault))
    })
}

/// Those of `let_go`, the Versions this Device's Vault released and holds
/// whole still, whose Copy it would not release now: another Device removed
/// or retired, before it heard of the release, what the release counted on
/// (ADR 0022, #406). Held again, each is one `released` keeps. With no Rule,
/// as when the removal of the Device that set it left that out, those with no
/// other Copy.
pub fn needed_again(snapshot: &Snapshot, let_go: &HashSet<VersionId>) -> Vec<VersionId> {
    let one = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    in_this_vault(snapshot, snapshot.rule.unwrap_or(one), true, |p, vault| {
        let_go.contains(&p.version) && !p.stores.contains(&vault)
    })
}

/// The Versions `of` picks, given this Device's Vault, whose Copy there
/// `rule` needs or not, as `needed` asks and `released` tells.
fn in_this_vault(
    snapshot: &Snapshot,
    rule: Rule,
    needed: bool,
    of: impl Fn(&Placement, StoreId) -> bool,
) -> Vec<VersionId> {
    let mine = |s: &&StoreRecord| {
        matches!(s.kind, StoreKind::Vault { .. }) && s.kind.device() == snapshot.device
    };
    let Some(at) = snapshot.stores.iter().position(|s| mine(&s)) else {
        return Vec::new();
    };
    let vault = snapshot.stores[at].store;
    let later: Vec<StoreId> = (snapshot.stores[at..].iter())
        .filter(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .map(|s| s.store)
        .collect();
    let given_up = given_up(snapshot);
    let is_needed = |p: &Placement| {
        let mut without = p.clone();
        (without.stores).retain(|&s| {
            !given_up.contains(&s)
                && !((later.contains(&s) || snapshot.silent.contains(&s))
                    && snapshot.kept.contains(&(p.version, s)))
        });
        rule.helps(&without, &snapshot.stores, vault)
    };
    (snapshot.placements.iter())
        .filter(|p| of(p, vault) && is_needed(p) == needed)
        .map(|p| p.version)
        .collect()
}

/// Whether the Rule lacks a Copy of `version` that `store` would give, by the
/// Copies recorded, those kept as a last resort among them: a Copy that only
/// takes the place of a kept one is none it lacks.
pub fn lacks(snapshot: &Snapshot, version: VersionId, store: StoreId) -> bool {
    let Some(rule) = snapshot.rule else {
        return false;
    };
    let given_up = given_up(snapshot);
    (snapshot.placements.iter().filter(|p| p.version == version)).any(|p| {
        let mut there = p.clone();
        there.stores.retain(|s| !given_up.contains(s));
        rule.helps(&there, &snapshot.stores, store)
    })
}

/// The Stores none of whose Copies counts to tell what is needed: those of
/// removed Devices, and those `doubted`.
fn given_up(snapshot: &Snapshot) -> HashSet<StoreId> {
    (snapshot.stores.iter())
        .filter(|s| snapshot.removed.contains(&s.kind.device()))
        .map(|s| s.store)
        .chain(snapshot.doubted.iter().copied())
        .collect()
}

/// The Stores that hold the Copies of a File saved on `device` from now on,
/// once every one of `stores`, those of the current Devices, was there to
/// take its own: that Device's Vault first, then as every Device's [`plan`]
/// adds to it. Fewer than `rule` asks for where the Stores cannot meet it.
pub fn settled(rule: Rule, device: DeviceId, stores: &[StoreRecord]) -> Vec<StoreId> {
    let vaults: Vec<&StoreRecord> = (stores.iter())
        .filter(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .collect();
    let own = vaults.iter().find(|s| s.kind.device() == device);
    let mut snapshot = Snapshot {
        device,
        rule: Some(rule),
        stores: stores.to_vec(),
        placements: vec![Placement {
            file: FileId::new(),
            version: VersionId::new(),
            stores: own.iter().map(|s| s.store).collect(),
            unmapped: Vec::new(),
        }],
        unreachable: Vec::new(),
        refused: HashSet::new(),
        removed: Vec::new(),
        passed_over: Vec::new(),
        stuck: HashSet::new(),
        kept: HashSet::new(),
        doubted: HashSet::new(),
        silent: HashSet::new(),
    };
    loop {
        let mut to = Vec::new();
        for vault in &vaults {
            snapshot.device = vault.kind.device();
            to.extend(plan(&snapshot).into_iter().map(|m| m.to));
        }
        if to.is_empty() {
            return snapshot.placements.remove(0).stores;
        }
        snapshot.placements[0].stores.extend(to);
    }
}

/// The parts of the Rule a pick may lessen.
#[derive(Clone, Copy)]
struct Parts {
    offsite: bool,
    media: bool,
    copies: bool,
}

impl Parts {
    const ALL: Parts = Parts {
        offsite: true,
        media: true,
        copies: true,
    };
}

/// The Stores of `candidates`, in their order, that bring `placement` up
/// to `rule` in ADR 0022's order: offsite Stores while offsite Copies are
/// short, then Stores of a kind not held yet while kinds are short, then
/// any Store only while Copies are short, each part only if `parts` lets
/// it. Each pick lessens a short part, as `Rule::helps` says, which is how
/// the mover tells a Job still needed: a Store that would lessen none is
/// never picked.
fn picks<'a>(
    snapshot: &Snapshot,
    rule: &Rule,
    placement: &Placement,
    candidates: &[&'a StoreRecord],
    parts: Parts,
) -> Vec<&'a StoreRecord> {
    let short = rule.short(placement, &snapshot.stores);
    let mut picks: Vec<&StoreRecord> = match parts.offsite {
        true => (candidates.iter())
            .filter(|s| s.kind.offsite())
            .take(short.offsite as usize)
            .copied()
            .collect(),
        false => Vec::new(),
    };
    // While kinds of media are short, a Store of a kind not held yet, so a
    // Store that adds no kind is never picked for one.
    let mut kinds: Vec<_> = (snapshot.stores.iter())
        .filter(|s| placement.stores.contains(&s.store))
        .chain(picks.iter().copied())
        .map(|s| s.media)
        .collect();
    kinds.sort();
    kinds.dedup();
    for s in candidates.iter().filter(|_| parts.media) {
        if kinds.len() >= rule.media as usize {
            break;
        }
        if !picks.contains(s) && !kinds.contains(&s.media) {
            picks.push(s);
            kinds.push(s.media);
        }
    }
    for s in candidates.iter().filter(|_| parts.copies) {
        if picks.len() >= short.copies as usize {
            break;
        }
        if !picks.contains(s) {
            picks.push(s);
        }
    }
    picks
}

/// The `picks` of those of `candidates` this Device can count on for
/// `placement` now: not out of its reach, if its own, and not `stuck`.
/// When those leave the Copy to another Device's Store, which waits for
/// the ones ranked ahead, or to none, the `picks` of every candidate
/// keep their moves too, so a Job waits in a Store out of reach where
/// every Device sees it; once it has waited a day with no Copy recorded
/// there, the Store is `stuck`, and on every Device the next Store gives
/// the Copy. When this Device's own Stores give it, a Store out of reach
/// gets no move, so a disk unplugged for a moment adds no second Job.
/// They are picked by the `counted` Copies of `placement`.
fn ranked<'a>(
    snapshot: &Snapshot,
    rule: &Rule,
    placement: &Placement,
    counted: &Placement,
    candidates: &[&'a StoreRecord],
    parts: Parts,
) -> Vec<&'a StoreRecord> {
    let usable: Vec<&StoreRecord> = (candidates.iter().copied())
        .filter(|s| !stuck(snapshot, placement, s))
        .filter(|s| s.kind.device() != snapshot.device || !snapshot.unreachable.contains(&s.store))
        .collect();
    let mut to = picks(snapshot, rule, counted, &usable, parts);
    if to.is_empty() || to.iter().any(|s| s.kind.device() != snapshot.device) {
        for s in picks(snapshot, rule, counted, candidates, parts) {
            if !to.contains(&s) {
                to.push(s);
            }
        }
    }
    to
}

/// Whether `store` is stuck for `placement`'s Version (`Snapshot::stuck`):
/// not while every Device whose Vault holds it is passed over, as then
/// the Store may only be waiting for them, and no other could fetch it.
fn stuck(snapshot: &Snapshot, placement: &Placement, store: &StoreRecord) -> bool {
    let current = (snapshot.stores.iter()).filter(|s| !snapshot.removed.contains(&s.kind.device()));
    snapshot.stuck.contains(&(placement.version, store.store))
        && !holders_passed_over(placement, current, snapshot.device, |d| {
            snapshot.passed_over.contains(&d)
        })
}

/// Whether every Device of `current` (the Stores of current Devices)
/// whose Vault holds `placement`'s Version is `passed_over`, as seen from
/// `device`, which never is: then a Job stuck for it is not handed on, as
/// its Store may only be waiting for them (`Snapshot::stuck`). `false`
/// when no Vault holds it.
pub fn holders_passed_over<'a>(
    placement: &Placement,
    current: impl IntoIterator<Item = &'a StoreRecord>,
    device: DeviceId,
    passed_over: impl Fn(DeviceId) -> bool,
) -> bool {
    let mut holders = (current.into_iter())
        .filter(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .filter(|s| placement.stores.contains(&s.store))
        .map(|s| s.kind.device())
        .peekable();
    holders.peek().is_some() && holders.all(|d| d != device && passed_over(d))
}

/// The fetch moves for `placement`'s Version, which this Vault does not
/// hold (ADR 0022): for each part it is short of, when another current
/// Device's Vault holds it and none of those holder Devices has a Store of
/// its own, not holding it yet and not `stuck` for it, that would lessen
/// that part, even one away for now. The Stores that could take it are
/// every current Device's but the holders', in the order they were added,
/// leaving out those of a Device passed over and, of this Device's, those
/// not open; they are `ranked` as for a Version this Vault holds, and this Device fetches for
/// the picks that are its own (P4), and into its own Vault when it is one
/// of `last_resort`'s. Removed Devices count for neither side.
fn fetches(
    snapshot: &Snapshot,
    rule: &Rule,
    placement: &Placement,
    counted: &Placement,
    open: &[&StoreRecord],
) -> Vec<Move> {
    let current = |s: &&StoreRecord| !snapshot.removed.contains(&s.kind.device());
    let holders: Vec<DeviceId> = (snapshot.stores.iter().filter(current))
        .filter(|s| placement.stores.contains(&s.store))
        .filter(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .map(|s| s.kind.device())
        .collect();
    if holders.is_empty() {
        return Vec::new();
    }
    let theirs: Vec<&StoreRecord> = (snapshot.stores.iter().filter(current))
        .filter(|s| holders.contains(&s.kind.device()))
        .filter(|s| !placement.stores.contains(&s.store))
        .filter(|s| !stuck(snapshot, placement, s))
        .collect();
    let held_media: Vec<_> = (snapshot.stores.iter())
        .filter(|s| counted.stores.contains(&s.store))
        .map(|s| s.media)
        .collect();
    let parts = Parts {
        offsite: !theirs.iter().any(|s| s.kind.offsite()),
        media: !theirs.iter().any(|s| !held_media.contains(&s.media)),
        copies: theirs.is_empty(),
    };
    let candidates: Vec<&StoreRecord> = (snapshot.stores.iter().filter(current))
        .filter(|s| !matches!(s.kind, StoreKind::Vault { .. }))
        .filter(|s| !holders.contains(&s.kind.device()))
        .filter(|s| !placement.stores.contains(&s.store))
        .filter(|s| match s.kind.device() == snapshot.device {
            true => open.iter().any(|o| o.store == s.store),
            false => !snapshot.passed_over.contains(&s.kind.device()),
        })
        .collect();
    let mut to = ranked(snapshot, rule, placement, counted, &candidates, parts);
    to.extend(last_resort(snapshot, rule, placement, counted));
    to.into_iter()
        .filter(|s| s.kind.device() == snapshot.device)
        .map(|to| Move {
            file: placement.file,
            version: placement.version,
            to: to.store,
            fetch: true,
        })
        .collect()
}

/// The Vaults that keep a Copy of `placement`'s Version as a last resort
/// (ADR 0022): as many as it is short of Copies beyond what every current
/// Device's Stores not holding it can take, reached now or not, since each
/// of those takes one first; a Store of a Device passed over (P4) does not
/// count, as that Device may be away for weeks. They are the Vaults of
/// current Devices not holding it, in the order they were added, leaving
/// out those of a Device passed over. A Vault whose Copy of it is `stuck`
/// keeps its place, so its Job is not ended and wanted again, but the
/// next Vault keeps one too. A Vault adds only Device disk, so it is never
/// picked for kinds of media or offsite Copies. The Copies `counted` leaves
/// out, kept already, are short too, and are given first by the Vaults
/// holding them, in the order they were added, with no move: the first
/// keep theirs, and those after are released (`released`).
fn last_resort<'a>(
    snapshot: &'a Snapshot,
    rule: &Rule,
    placement: &Placement,
    counted: &Placement,
) -> Vec<&'a StoreRecord> {
    let current = |s: &&StoreRecord| !snapshot.removed.contains(&s.kind.device());
    let away = |s: &StoreRecord| {
        s.kind.device() != snapshot.device && snapshot.passed_over.contains(&s.kind.device())
    };
    let vault = |s: &StoreRecord| matches!(s.kind, StoreKind::Vault { .. });
    let is_stuck = |s: &StoreRecord| stuck(snapshot, placement, s);
    let can_take = (snapshot.stores.iter().filter(current))
        .filter(|s| !vault(s) && !away(s) && !is_stuck(s) && !placement.stores.contains(&s.store))
        .count();
    let kept = (placement.stores.iter())
        .filter(|s| !counted.stores.contains(s))
        .count();
    let mut beyond = (rule.short(counted, &snapshot.stores).copies as usize)
        .saturating_sub(can_take)
        .saturating_sub(kept);
    let mut picks = Vec::new();
    let vaults = (snapshot.stores.iter().filter(current))
        .filter(|s| vault(s) && !away(s) && !placement.stores.contains(&s.store));
    for s in vaults {
        if beyond == 0 {
            break;
        }
        picks.push(s);
        if !is_stuck(s) {
            beyond -= 1;
        }
    }
    picks
}
