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
//! this Device's Vault, the only place its packs can be made; a Version the
//! Vault does not hold waits for a Device that does, but for its offsite
//! Copy: when no Device whose Vault holds it reaches an offsite Store of its
//! own, this Device's first offsite Store gets it, marked `fetch`: the
//! Version is downloaded from one that holds it and passes through transit
//! packs into that Store (ADR 0021), so this Vault never holds a Copy of it
//! and the Planner sees the Copy only once it is in the offsite Store.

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
}

/// Put a Copy of `version`, a Version of `file`, into the Store `to`, from
/// this Device's Vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub file: FileId,
    pub version: VersionId,
    pub to: StoreId,
    /// The Vault does not hold the Version: it is downloaded from another
    /// Device's Vault and passes through transit packs (ADR 0021).
    pub fetch: bool,
}

/// The moves that bring every Version up to the Rule, as far as this
/// Device's Stores allow, in the order the Versions were recorded. A
/// Version gets the first offsite Stores while offsite Copies are short,
/// then the first Stores of kinds it lacks while kinds of media are short,
/// then the next Stores while Copies are short; every pick lessens a short
/// part (`Rule::helps`). A Version only other
/// Devices' Vaults hold gets only its offsite Copy, marked `fetch`, and
/// only when none of them reaches an offsite Store.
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
        if rule.missing(placement, &snapshot.stores) == 0 {
            continue;
        }
        let open: Vec<&StoreRecord> = targets
            .iter()
            .filter(|s| !placement.stores.contains(&s.store))
            .filter(|s| !snapshot.refused.contains(&(placement.version, s.store)))
            .copied()
            .collect();
        if !placement.stores.contains(&vault.store) {
            if let Some(offsite) = open.iter().find(|s| s.kind.offsite())
                && fetchable(snapshot, &rule, placement)
            {
                moves.push(Move {
                    file: placement.file,
                    version: placement.version,
                    to: offsite.store,
                    fetch: true,
                });
            }
            continue;
        }
        // ADR 0022's order: offsite Stores while offsite Copies are short,
        // then Stores of a kind not held yet while kinds are short, then
        // any Store only while Copies are short. Each pick lessens a short
        // part, as `Rule::helps` says, which is how the mover tells a Job
        // still needed: a Store that would lessen none is never picked.
        let short = rule.short(placement, &snapshot.stores);
        let mut picks: Vec<StoreId> = (open.iter())
            .filter(|s| s.kind.offsite())
            .take(short.offsite as usize)
            .map(|s| s.store)
            .collect();
        // While kinds of media are short, a Store of a kind not held yet,
        // so a Store that adds no kind is never picked for one.
        let kind = |store: &StoreId| {
            (snapshot.stores.iter())
                .find(|s| s.store == *store)
                .map(|s| s.kind.media())
        };
        let mut kinds: Vec<_> = (placement.stores.iter().chain(&picks))
            .filter_map(kind)
            .collect();
        kinds.sort();
        kinds.dedup();
        for s in &open {
            if kinds.len() >= rule.media as usize {
                break;
            }
            if !picks.contains(&s.store) && !kinds.contains(&s.kind.media()) {
                picks.push(s.store);
                kinds.push(s.kind.media());
            }
        }
        for s in &open {
            if picks.len() >= short.copies as usize {
                break;
            }
            if !picks.contains(&s.store) {
                picks.push(s.store);
            }
        }
        moves.extend(picks.into_iter().map(|to| Move {
            file: placement.file,
            version: placement.version,
            to,
            fetch: false,
        }));
    }
    moves
}

/// Whether `placement`'s Version, which this Vault does not hold, is to be
/// downloaded here for its offsite Copy: it lacks one, another Device's
/// Vault holds it, and no Device whose Vault does reaches an offsite Store.
/// Removed Devices count for neither.
fn fetchable(snapshot: &Snapshot, rule: &Rule, placement: &Placement) -> bool {
    let current = |s: &&StoreRecord| !snapshot.removed.contains(&s.kind.device());
    let holders: Vec<DeviceId> = (snapshot.stores.iter().filter(current))
        .filter(|s| placement.stores.contains(&s.store))
        .filter(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .map(|s| s.kind.device())
        .collect();
    rule.lacks_offsite(placement, &snapshot.stores)
        && !holders.is_empty()
        && !(snapshot.stores.iter().filter(current))
            .any(|s| s.kind.offsite() && holders.contains(&s.kind.device()))
}
