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
//!   and are not recorded lost yet (ADR 0029).
//!
//! What is damaged is read before the write that records the step, as others
//! wait for the Catalog then. More may be found damaged in between. A Version
//! found so by itself is left out too in the write. Which Versions a pack found
//! so costs is not known there, so [`Doubtful::uncounted`] tells nothing then:
//! it is read again first, [`TRIES`] times at most, as packs may go on being
//! found, and then no Copy in this Vault is counted on.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fridrive_catalog::{
    Catalog, ContentsIn, DeviceId, Devices, Placement, StoreId, StoreKind, StoreRecord, Stores,
    VersionId, View,
};
use fridrive_vault::{Finds, Vault};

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
}

impl Doubtful {
    /// Reads the packs of `vault` found damaged, so never call it where
    /// others wait for the Catalog, nor on an async thread.
    pub(crate) fn read(
        catalog: &Catalog,
        vault: &Mutex<Vault>,
        this: DeviceId,
        home: &Path,
    ) -> Result<Doubtful, String> {
        let finds = lock(vault).finds();
        let before = finds.count();
        Ok(Doubtful {
            this,
            home: home.to_owned(),
            damaged: not_whole(catalog, vault, this)?,
            finds: (finds, before),
        })
    }

    /// `read`, off the async threads.
    pub(crate) async fn read_async(
        catalog: Arc<Catalog>,
        vault: Arc<Mutex<Vault>>,
        this: DeviceId,
        home: PathBuf,
    ) -> Result<Doubtful, String> {
        tokio::task::spawn_blocking(move || Doubtful::read(&catalog, &vault, this, &home))
            .await
            .map_err(|e| e.to_string())?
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
        let mut in_doubt: HashSet<StoreId> = match takeover::read(&self.home) {
            Ok(Some(pending)) => {
                let current = view.read(Devices).map_err(|e| e.to_string())?;
                let lost = pending.unconfirmed(&current);
                let brought: Vec<StoreId> =
                    (pending.stores().into_iter().map(|(store, _)| store)).collect();
                (stores.iter())
                    .filter(|s| lost.contains(&s.kind.device()) && !brought.contains(&s.store))
                    .map(|s| s.store)
                    .collect()
            }
            Ok(None) => HashSet::new(),
            Err(_) => (stores.iter())
                .filter(|s| s.kind.device() != self.this)
                .map(|s| s.store)
                .collect(),
        };
        let vault = vault_of(&stores, self.this);
        if since.pack {
            in_doubt.extend(vault);
        }
        Ok(Some(Uncounted {
            in_doubt,
            vault,
            damaged: &self.damaged,
            since: since.versions.into_iter().map(VersionId).collect(),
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
}

impl Uncounted<'_> {
    /// Takes these out of the Copies of `placement` that count.
    pub(crate) fn leave_out(&self, placement: &mut Placement) {
        let version = &placement.version;
        let damaged = self.damaged.contains(version) || self.since.contains(version);
        (placement.stores)
            .retain(|s| !self.in_doubt.contains(s) && !(damaged && self.vault == Some(*s)));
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
