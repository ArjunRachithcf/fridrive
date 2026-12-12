//! The Planner: every placement decision, as a pure function of a Catalog
//! snapshot. It holds no state and touches no Store, so it reruns after
//! every change and its answer depends only on what the Catalog says.
//!
//! This cut meets the Library's Rule from this Device: for each Version it
//! works out what it is short of in Copies, offsite Copies and kinds of
//! media, then picks this Device's open Stores (reached now, not holding
//! the Version, not refused for it) in ADR 0022's order: offsite Stores
//! while offsite is short, then a Store of a new kind while kinds are
//! short, then any Store while Copies are short, each in the order the
//! Stores were added. The Copy comes from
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
//! one is recorded, the Vault lets its Copy go (`released`), as a Remove
//! download (ADR 0017). Both ask `Rule::helps` of the same Copies, so a
//! Copy released is never wanted back, nor one wanted released.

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
    /// not connected; no move goes to them, so the next Store is used.
    pub unreachable: Vec<StoreId>,
    /// Stores that lately held a different pack under a name a Version
    /// needs; that Version goes to the next Store instead.
    pub refused: Vec<(VersionId, StoreId)>,
    /// Devices removed from the Library (`Removed`): their Vaults give no
    /// Version, and their Stores are no Device's to fill.
    pub removed: Vec<DeviceId>,
    /// Devices this one has not synced with for over `ALERT_AFTER` (a
    /// day): a Store of theirs that comes first does not hold up a fetch
    /// here (ADR 0022, P4). A Device whose Vault holds the Version is never
    /// passed over.
    pub passed_over: Vec<DeviceId>,
    /// Copy Jobs into a Vault, by Version and Store, open for over
    /// `ALERT_AFTER` (a day) with no live lease (`Job::stuck_at`), as on a
    /// disk with no room or a Device gone for weeks (a Job tried while its
    /// holders sleep keeps its lease live): that Vault does
    /// not hold up the next one keeping a last-resort Copy (ADR 0022, P4).
    pub stuck: Vec<(VersionId, StoreId)>,
    /// Copies kept in Vaults as a last resort, by Version and Vault: those
    /// recorded while a Copy Job into that Vault was open (`KeptInVaults`).
    /// A Copy in this Device's Vault of a File at home here (one a folder
    /// it watches ever held) is left out: it is no last resort (ADR 0017).
    pub kept: HashSet<(VersionId, StoreId)>,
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
        .filter(|s| !snapshot.unreachable.contains(&s.store))
        .collect();
    let mut moves = Vec::new();
    for placement in &snapshot.placements {
        let counted = counted(snapshot, placement);
        if rule.missing(&counted, &snapshot.stores) == 0 {
            continue;
        }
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
        let picks = picks(snapshot, &rule, &counted, &open, Parts::ALL);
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
pub fn counted(snapshot: &Snapshot, placement: &Placement) -> Placement {
    let mut counted = placement.clone();
    (counted.stores).retain(|&s| !snapshot.kept.contains(&(placement.version, s)));
    counted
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
/// reach. A Copy no Job kept, as one `fri get` downloaded, is never
/// released.
pub fn released(snapshot: &Snapshot) -> Vec<VersionId> {
    let Some(rule) = snapshot.rule else {
        return Vec::new();
    };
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
    let unreached: Vec<StoreId> = (snapshot.stores.iter())
        .filter(|s| snapshot.removed.contains(&s.kind.device()))
        .map(|s| s.store)
        .collect();
    (snapshot.placements.iter())
        .filter(|p| p.stores.contains(&vault) && snapshot.kept.contains(&(p.version, vault)))
        .filter(|p| {
            let mut without = (*p).clone();
            (without.stores).retain(|&s| {
                !unreached.contains(&s)
                    && !(later.contains(&s) && snapshot.kept.contains(&(p.version, s)))
            });
            !rule.helps(&without, &snapshot.stores, vault)
        })
        .map(|p| p.version)
        .collect()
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
        .map(|s| s.kind.media())
        .collect();
    kinds.sort();
    kinds.dedup();
    for s in candidates.iter().filter(|_| parts.media) {
        if kinds.len() >= rule.media as usize {
            break;
        }
        if !picks.contains(s) && !kinds.contains(&s.kind.media()) {
            picks.push(s);
            kinds.push(s.kind.media());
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

/// The fetch moves for `placement`'s Version, which this Vault does not
/// hold (ADR 0022): for each part it is short of, when another current
/// Device's Vault holds it and none of those holder Devices has a Store of
/// its own, not holding it yet, that would lessen that part, even one away
/// for now. The Stores that could take it are every current Device's but
/// the holders', in the order they were added, leaving out those of a
/// Device passed over and, of this Device's, those not open; they are
/// picked as for a Version this Vault holds, and this Device fetches for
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
        .collect();
    let held_media: Vec<_> = (snapshot.stores.iter())
        .filter(|s| counted.stores.contains(&s.store))
        .map(|s| s.kind.media())
        .collect();
    let parts = Parts {
        offsite: !theirs.iter().any(|s| s.kind.offsite()),
        media: !theirs.iter().any(|s| !held_media.contains(&s.kind.media())),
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
    let mut to = picks(snapshot, rule, counted, &candidates, parts);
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
    let can_take = (snapshot.stores.iter().filter(current))
        .filter(|s| !vault(s) && !away(s) && !placement.stores.contains(&s.store))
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
        if !snapshot.stuck.contains(&(placement.version, s.store)) {
            beyond -= 1;
        }
    }
    picks
}
