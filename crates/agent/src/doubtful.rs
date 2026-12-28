//! The Copies the Catalog counts that this Device has cause to think are not
//! there, or not whole (#390). They count until it is known, but a step
//! nothing undoes, as removing a Device or retiring a Store, is told and
//! judged by what is left without them:
//!
//! - those in the Stores of a Device a recovery took as lost, its Vault too,
//!   until it approves this one or is removed (ADR 0023): no running Device
//!   may reach them, and the code typed back is the person's word that none
//!   does. Not those in the Stores the takeover brings here, which this Device
//!   read. When the takeover cannot be read, those in every other Device's
//!   Stores;
//! - those in this Vault that do not read whole from a pack found damaged,
//!   and are not recorded lost yet (ADR 0029);
//! - those another Device's Vault keeps only as a last resort, when nothing it
//!   did for half of `let_go::hold` is known here, while changes of its are
//!   held back here, or while this Device, having joined or been recovered,
//!   still catches up ([`HeardOf`]): it may have released them, and may hold
//!   them no longer by the time it hears of the step (#406).
//!
//! What is damaged is read before the write that records the step, as others
//! wait for the Catalog then. More may be found damaged in between. A Version
//! found so by itself is left out too in the write. Which Versions a pack found
//! so costs is not known there, so [`Doubtful::uncounted`] tells nothing then:
//! it is read again first, [`TRIES`] times at most, as packs may go on being
//! found, and then no Copy in this Vault is counted on.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fridrive_catalog::{
    Catalog, ContentsIn, DeviceId, Devices, KeptInVaults, LastHeard, Placement, StoreId, StoreKind,
    StoreRecord, Stores, VersionId, View,
};
use fridrive_vault::{Finds, Vault};

use crate::link::Links;
use crate::takeover;

/// How many Versions are read from the Catalog at a time.
const AT_ONCE: u32 = 5_000;

/// How often at most a step is judged; the last time tells in any case.
pub(crate) const TRIES: u32 = 3;

/// What this Device knew of damage in its Vault when it was read.
#[derive(Debug)]
pub(crate) struct Doubtful {
    this: DeviceId,
    /// Where the Library, and so its takeover, is kept.
    home: PathBuf,
    /// The Versions this Vault does not hold whole.
    damaged: HashSet<VersionId>,
    /// `Vault::finds`, and their count before `damaged` was read.
    finds: (Arc<Finds>, u64),
    heard_of: HeardOf,
}

impl Doubtful {
    /// Reads the packs of `vault` found damaged, so never call it where
    /// others wait for the Catalog, nor on an async thread.
    pub(crate) fn read(
        catalog: &Catalog,
        vault: &Mutex<Vault>,
        this: DeviceId,
        home: &Path,
        links: &Links,
    ) -> Result<Doubtful, String> {
        let finds = lock(vault).finds();
        let before = finds.count();
        Ok(Doubtful {
            this,
            home: home.to_owned(),
            damaged: not_whole(catalog, vault, this)?,
            finds: (finds, before),
            heard_of: links.heard_of()?,
        })
    }

    /// `read`, off the async threads.
    pub(crate) async fn read_async(
        catalog: Arc<Catalog>,
        vault: Arc<Mutex<Vault>>,
        this: DeviceId,
        home: PathBuf,
        links: Links,
    ) -> Result<Doubtful, String> {
        let read = move || Doubtful::read(&catalog, &vault, this, &home, &links);
        (tokio::task::spawn_blocking(read).await).map_err(|e| e.to_string())?
    }

    /// The Copies not to count on as the Catalog is in `view`. `None` once
    /// another pack was found damaged since this was read: read it again; or,
    /// if this is the `last` try, none in this Vault is one to count on.
    pub(crate) fn uncounted(
        &self,
        view: &View,
        last: bool,
    ) -> Result<Option<Uncounted<'_>>, String> {
        let (finds, before) = &self.finds;
        let since = finds.since(*before);
        if since.pack && !last {
            return Ok(None);
        }
        let stores = view.read(Stores).map_err(|e| e.to_string())?;
        let current = view.read(Devices).map_err(|e| e.to_string())?;
        let mut in_doubt = lost_stores(&self.home, self.this, &stores, &current);
        let last_heard = view.read(LastHeard).map_err(|e| e.to_string())?;
        let vaults = self.heard_of.silent_vaults(self.this, &last_heard, &stores);
        let mut maybe_released = HashSet::new();
        if !vaults.is_empty() {
            maybe_released.extend(view.read(KeptInVaults).map_err(|e| e.to_string())?);
            maybe_released.retain(|(_, vault)| vaults.contains(vault));
        }
        let vault = vault_of(&stores, self.this);
        if since.pack {
            in_doubt.extend(vault);
        }
        Ok(Some(Uncounted {
            in_doubt,
            vault,
            damaged: &self.damaged,
            since: since.versions.into_iter().map(VersionId).collect(),
            maybe_released,
        }))
    }
}

/// The Copies a step nothing undoes is judged without.
pub(crate) struct Uncounted<'a> {
    /// The Stores of which none counts.
    in_doubt: HashSet<StoreId>,
    /// This Device's, in which those of `damaged` and `since` do not.
    vault: Option<StoreId>,
    damaged: &'a HashSet<VersionId>,
    /// Those found so after `damaged` was read.
    since: HashSet<VersionId>,
    /// Kept as a last resort in the Vaults of silent Devices (`HeardOf`).
    maybe_released: HashSet<(VersionId, StoreId)>,
}

impl Uncounted<'_> {
    /// Takes these out of the Copies of `placement` that count.
    pub(crate) fn leave_out(&self, placement: &mut Placement) {
        let version = &placement.version;
        let damaged = self.damaged.contains(version) || self.since.contains(version);
        (placement.stores)
            .retain(|s| !self.in_doubt.contains(s) && !(damaged && self.vault == Some(*s)));
        (placement.stores).retain(|s| !self.maybe_released.contains(&(*version, *s)));
    }
}

/// The `stores` of the Devices a recovery took as lost, but those the takeover
/// in `home` brings here, while each is one of `current`, the Library's
/// Devices, and has not approved this one; every other Device's when the
/// takeover cannot be read.
pub(crate) fn lost_stores(
    home: &Path,
    this: DeviceId,
    stores: &[StoreRecord],
    current: &[DeviceId],
) -> HashSet<StoreId> {
    let of = |lost: &dyn Fn(&StoreRecord) -> bool| {
        (stores.iter().filter(|s| lost(s)).map(|s| s.store)).collect()
    };
    match takeover::read(home) {
        Ok(Some(pending)) => {
            let lost = pending.unconfirmed(current);
            let brought: Vec<StoreId> =
                (pending.stores().into_iter().map(|(store, _)| store)).collect();
            of(&|s| lost.contains(&s.kind.device()) && !brought.contains(&s.store))
        }
        Ok(None) => HashSet::new(),
        Err(_) => of(&|s| s.kind.device() != this),
    }
}

/// How lately this Device heard of the others, as [`Links::heard_of`] tells it
/// now: whether one may have let go of a Copy kept as a last resort, and hold
/// it no longer, with nothing known of it here.
#[derive(Debug, Default)]
pub(crate) struct HeardOf {
    /// When each Device was last synced with, if it was.
    pub synced: BTreeMap<DeviceId, u64>,
    /// Half of `let_go::hold` ago.
    pub since_ms: u64,
    /// No sync of this Device ended level yet, so, having joined or been
    /// recovered, it may hold the Library as it was some time ago: none waited
    /// for it to hear of a release from before it was approved.
    pub behind: bool,
    /// The Devices some of whose changes are held back here, which a sync that
    /// ends level does not tell of (`Health::lacks_changes_of`).
    pub held_back: BTreeSet<DeviceId>,
}

impl HeardOf {
    /// The other Devices of which nothing is known since `since_ms`, neither a
    /// sync that ended level nor a change it made, `last_heard` being when the
    /// Catalog last heard of each; those with changes held back here, whenever
    /// they were heard of; and all of them while `behind`. What one released
    /// before is known here, as its changes come in order, also to a Device
    /// catching up after long; so what it released since it holds whole for as
    /// long again at least.
    pub fn silent(
        &self,
        this: DeviceId,
        last_heard: &BTreeMap<DeviceId, u64>,
    ) -> BTreeSet<DeviceId> {
        let heard = |device, heard| self.synced.get(device).max(Some(heard));
        (last_heard.iter())
            .filter(|(device, _)| **device != this)
            .filter(|(device, at)| {
                self.behind
                    || self.held_back.contains(device)
                    || heard(device, at) < Some(&self.since_ms)
            })
            .map(|(device, _)| *device)
            .collect()
    }

    /// The Vaults of those, of `stores`.
    pub fn silent_vaults(
        &self,
        this: DeviceId,
        last_heard: &BTreeMap<DeviceId, u64>,
        stores: &[StoreRecord],
    ) -> HashSet<StoreId> {
        (self.silent(this, last_heard).into_iter())
            .filter_map(|device| vault_of(stores, device))
            .collect()
    }
}

fn vault_of(stores: &[StoreRecord], device: DeviceId) -> Option<StoreId> {
    (stores.iter())
        .find(|s| matches!(s.kind, StoreKind::Vault { device: of, .. } if of == device))
        .map(|s| s.store)
}

/// The Versions the Catalog records in the Vault of `this` Device that do not
/// read whole from its packs found damaged, or of which that cannot be told
/// now. One whose content in the Catalog cannot be read is none of them, as it
/// says nothing of the pack (ADR 0029, decision 9). Only those with a chunk in
/// such a pack are read, with neither the Vault nor the Catalog held.
fn not_whole(
    catalog: &Catalog,
    vault: &Mutex<Vault>,
    this: DeviceId,
) -> Result<HashSet<VersionId>, String> {
    let mut packs = Vec::new();
    {
        let vault = lock(vault);
        for damaged in vault.damaged().map_err(|e| e.to_string())? {
            packs.push(vault.in_pack(damaged.pack).map_err(|e| e.to_string())?);
        }
    }
    let mut not_whole = HashSet::new();
    if packs.is_empty() {
        return Ok(not_whole);
    }
    let stores = catalog.read(Stores).map_err(|e| e.to_string())?;
    let Some(store) = vault_of(&stores, this) else {
        return Ok(not_whole);
    };
    each_held(catalog, store, |version, content| {
        if !(packs.iter_mut()).all(|pack| matches!(pack.reads_whole(&content), Ok(true))) {
            not_whole.insert(version);
        }
    })?;
    Ok(not_whole)
}

/// Gives `each` every Version whose Copy counts in the Vault `store`, with its
/// content, but those whose content cannot be read.
pub(crate) fn each_held(
    catalog: &Catalog,
    store: StoreId,
    mut each: impl FnMut(VersionId, fridrive_vault::Version),
) -> Result<(), String> {
    let mut after = None;
    loop {
        let limit = AT_ONCE;
        let contents = ContentsIn {
            store,
            after,
            limit,
        };
        let contents = catalog.read(contents).map_err(|e| e.to_string())?;
        after = match contents.last() {
            Some((last, _)) => Some(*last),
            None => return Ok(()),
        };
        for (version, content) in contents {
            if let Ok(content) = serde_json::from_slice(&content) {
                each(version, content);
            }
        }
    }
}

fn lock(vault: &Mutex<Vault>) -> MutexGuard<'_, Vault> {
    vault.lock().unwrap_or_else(PoisonError::into_inner)
}
