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
//! Stores were added. A Store out of reach keeps its pick, so its Job
//! waits in the Catalog, and the next Store reached is picked too; a Job
//! that waits a day with no live lease is stuck, and on every Device the
//! next Store gives that Copy, so a Store unplugged for good or full holds
//! up no Copy for long (ADR 0022, P4). The Copy comes from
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
    /// not connected: the next Store is used too, and a move into one that
    /// comes first stays, so its Job waits where every Device sees it.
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
    /// Copy Jobs, by Version and Store, open for over `ALERT_AFTER` (a
    /// day) with no live lease (`Job::stuck_at`), as on a disk unplugged
    /// for good or with no room, or a Device gone for weeks (a Job tried
    /// while its holders sleep keeps its lease live): that Store, whichever
    /// Device reaches it, does not hold up the next one, nor a last-resort
    /// Copy (ADR 0022, P4), and keeps its own move.
    pub stuck: Vec<(VersionId, StoreId)>,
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
        if rule.missing(placement, &snapshot.stores) == 0 {
            continue;
        }
        // Reached now or not: one out of reach keeps its place, as every
        // other Device ranks it, so its Job waits there (`Snapshot::stuck`).
        let open: Vec<&StoreRecord> = targets
            .iter()
            .filter(|s| !placement.stores.contains(&s.store))
            .filter(|s| !snapshot.refused.contains(&(placement.version, s.store)))
            .copied()
            .collect();
        if !placement.stores.contains(&vault.store) {
            moves.extend(fetches(snapshot, &rule, placement, &open));
            continue;
        }
        let picks = ranked(snapshot, &rule, placement, &open, Parts::ALL);
        moves.extend(picks.into_iter().map(|to| Move {
            file: placement.file,
            version: placement.version,
            to: to.store,
            fetch: false,
        }));
    }
    moves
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

/// `picks` of `candidates`, and of those this Device can use for
/// `placement` now, as many as the Rule is short of: not out of its reach,
/// if its own, and not `stuck`. A pick it cannot use keeps its move, so
/// its Job waits, or stays, where every Device sees it, and is ended once
/// the next Store gives the Copy; a Job that waits a day with no live
/// lease is `stuck`, and the next Store gives it on every Device.
fn ranked<'a>(
    snapshot: &Snapshot,
    rule: &Rule,
    placement: &Placement,
    candidates: &[&'a StoreRecord],
    parts: Parts,
) -> Vec<&'a StoreRecord> {
    let usable: Vec<&StoreRecord> = (candidates.iter().copied())
        .filter(|s| !snapshot.stuck.contains(&(placement.version, s.store)))
        .filter(|s| s.kind.device() != snapshot.device || !snapshot.unreachable.contains(&s.store))
        .collect();
    let mut to = picks(snapshot, rule, placement, candidates, parts);
    for s in picks(snapshot, rule, placement, &usable, parts) {
        if !to.contains(&s) {
            to.push(s);
        }
    }
    to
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
        .filter(|s| !snapshot.stuck.contains(&(placement.version, s.store)))
        .collect();
    let held_media: Vec<_> = (snapshot.stores.iter())
        .filter(|s| placement.stores.contains(&s.store))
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
    let mut to = ranked(snapshot, rule, placement, &candidates, parts);
    to.extend(last_resort(snapshot, rule, placement));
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
/// picked for kinds of media or offsite Copies.
fn last_resort<'a>(
    snapshot: &'a Snapshot,
    rule: &Rule,
    placement: &Placement,
) -> Vec<&'a StoreRecord> {
    let current = |s: &&StoreRecord| !snapshot.removed.contains(&s.kind.device());
    let away = |s: &StoreRecord| {
        s.kind.device() != snapshot.device && snapshot.passed_over.contains(&s.kind.device())
    };
    let vault = |s: &StoreRecord| matches!(s.kind, StoreKind::Vault { .. });
    let stuck = |s: &StoreRecord| snapshot.stuck.contains(&(placement.version, s.store));
    let can_take = (snapshot.stores.iter().filter(current))
        .filter(|s| !vault(s) && !away(s) && !stuck(s) && !placement.stores.contains(&s.store))
        .count();
    let mut beyond =
        (rule.short(placement, &snapshot.stores).copies as usize).saturating_sub(can_take);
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
