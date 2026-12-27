//! The Copies the Catalog counts that this Device has cause to think are not
//! there, or not whole (#390). They count until it is known, but a step
//! nothing undoes, as removing a Device or retiring a Store, is told and
//! judged by what is left without them:
//!
//! - those in the Vault of a Device a recovery took as lost, while the
//!   takeover waits for its code (ADR 0023): typed back, it counts them lost.
//!   When the takeover cannot be read, it may be any other Device's;
//! - those in this Vault that do not read whole from a pack found damaged,
//!   and are not recorded lost yet (ADR 0029).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use fridrive_catalog::{Catalog, DeviceId, Placement, StoreId, StoreKind, Stores, VersionId};
use fridrive_vault::Vault;

use crate::{library, mover, takeover};

#[derive(Debug, Default)]
pub(crate) struct Doubtful {
    /// The Vaults that may be gone.
    vaults: HashSet<StoreId>,
    /// This Device's Vault, and the Versions it does not hold whole.
    damaged: Option<(StoreId, HashSet<VersionId>)>,
}

impl Doubtful {
    /// Those `this` Device, whose Library is in `home`, knows of now. Reads
    /// the packs found damaged, so never call it where others wait for the
    /// Catalog, nor on an async thread.
    pub(crate) fn of(
        catalog: &Catalog,
        vault: &Mutex<Vault>,
        this: DeviceId,
        home: &Path,
    ) -> Result<Doubtful, String> {
        let stores = catalog.read(Stores).map_err(|e| e.to_string())?;
        let vaults: Vec<(DeviceId, StoreId)> = (stores.iter())
            .filter(|s| matches!(s.kind, StoreKind::Vault { .. }))
            .map(|s| (s.kind.device(), s.store))
            .collect();
        let may_be_gone: Vec<DeviceId> = match takeover::read(home) {
            Ok(Some(pending)) if !pending.typed => library::unconfirmed(catalog, &pending)?,
            Ok(_) => Vec::new(),
            Err(_) => (vaults.iter().map(|(device, _)| *device))
                .filter(|device| *device != this)
                .collect(),
        };
        let own = vaults.iter().find(|(device, _)| *device == this);
        let damaged = match own {
            Some(&(_, store)) => Some((store, not_whole(catalog, vault, store)?)),
            None => None,
        };
        Ok(Doubtful {
            vaults: (vaults.into_iter())
                .filter(|(device, _)| may_be_gone.contains(device))
                .map(|(_, store)| store)
                .collect(),
            damaged,
        })
    }

    /// Takes these out of the Copies of `placement` that count.
    pub(crate) fn leave_out(&self, placement: &mut Placement) {
        let version = placement.version;
        let damaged = (self.damaged.as_ref())
            .filter(|(_, versions)| versions.contains(&version))
            .map(|(store, _)| *store);
        (placement.stores).retain(|s| !self.vaults.contains(s) && damaged != Some(*s));
    }
}

/// `Doubtful::of`, off the async threads.
pub(crate) async fn now(
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    this: DeviceId,
    home: PathBuf,
) -> Result<Doubtful, String> {
    tokio::task::spawn_blocking(move || Doubtful::of(&catalog, &vault, this, &home))
        .await
        .map_err(|e| e.to_string())?
}

/// The Versions the Catalog records in the Vault `store`, this Device's, that
/// do not read whole from its packs found damaged, or of which that cannot be
/// told now. One whose content in the Catalog cannot be read is none of them,
/// as it says nothing of the pack (ADR 0029, decision 9).
fn not_whole(
    catalog: &Catalog,
    vault: &Mutex<Vault>,
    store: StoreId,
) -> Result<HashSet<VersionId>, String> {
    let lock = || vault.lock().unwrap_or_else(PoisonError::into_inner);
    let damaged = lock().damaged().map_err(|e| e.to_string())?;
    if damaged.is_empty() {
        return Ok(HashSet::new());
    }
    let held = mover::held_in_vault(catalog, store)?;
    Ok((held.into_iter())
        .filter(|(_, content)| {
            // The Vault is let go between Versions, so saves go on.
            let vault = lock();
            vault.checking(content).is_ok_and(|checking| {
                (damaged.iter())
                    .any(|d| !matches!(vault.reads_whole_in(d.pack, &checking), Ok(true)))
            })
        })
        .map(|(version, _)| version)
        .collect())
}
