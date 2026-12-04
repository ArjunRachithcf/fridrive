//! The Planner: every placement decision, as a pure function of a Catalog
//! snapshot. It holds no state and touches no Store, so it reruns after
//! every change and its answer depends only on what the Catalog says.
//!
//! This cut meets the Library's Rule from this Device: a Version short of
//! Copies gets one in each Store this Device reaches that lacks it, in the
//! order the Stores were added, skipping those it cannot reach now and
//! those that refused that Version, until the Rule is met. The Copy comes from
//! this Device's Vault, the only place its packs can be made; a Version the
//! Vault does not hold waits for a Device that does.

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
}

/// Put a Copy of `version`, a Version of `file`, into the Store `to`, from
/// this Device's Vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub file: FileId,
    pub version: VersionId,
    pub to: StoreId,
}

/// The moves that bring every Version up to the Rule, as far as this
/// Device's Stores allow, in the order the Versions were recorded.
pub fn plan(snapshot: &Snapshot) -> Vec<Move> {
    let Some(rule) = snapshot.rule else {
        return Vec::new();
    };
    let mine = |kind: &StoreKind| match kind {
        StoreKind::Vault { device, .. } | StoreKind::LocalDisk { device, .. } => {
            *device == snapshot.device
        }
    };
    let Some(vault) = snapshot
        .stores
        .iter()
        .find(|s| matches!(s.kind, StoreKind::Vault { .. }) && mine(&s.kind))
    else {
        return Vec::new();
    };
    let targets: Vec<StoreId> = snapshot
        .stores
        .iter()
        .filter(|s| s.store != vault.store && mine(&s.kind))
        .filter(|s| !snapshot.unreachable.contains(&s.store))
        .map(|s| s.store)
        .collect();
    let mut moves = Vec::new();
    for placement in &snapshot.placements {
        if !placement.stores.contains(&vault.store) {
            continue;
        }
        let missing = rule.missing(placement) as usize;
        moves.extend(
            targets
                .iter()
                .filter(|to| !placement.stores.contains(to))
                .filter(|to| !snapshot.refused.contains(&(placement.version, **to)))
                .take(missing)
                .map(|&to| Move {
                    file: placement.file,
                    version: placement.version,
                    to,
                }),
        );
    }
    moves
}
