//! Keeps the Catalog's Copies up to date in every Store this Device
//! reaches, so the Recovery phrase and one Store are enough to rebuild the
//! Library.
//!
//! Each Copy is the Catalog's whole change log and this Device's Vault's
//! map of which pack holds each chunk, sealed under the Library key (see
//! `fridrive_store::put_catalog`). It is put again whenever either has
//! changed, but no sooner than the next multiple of `CATALOG_WAIT` since
//! the Unix epoch after a change, as the Mover closes packs: one Copy then
//! covers many saves, and when it is put says nothing about when a File
//! was saved. A Store that cannot be reached, such as a disk not
//! connected, is tried again after `RETRY`.
//!
//! The Copy is made and put whole each time: the whole change log and the
//! whole map are read (each lock taken only for its read, never during the
//! put) and every part is put again, and a Copy can be at most 999 packs
//! (about 16 GB). That is cheap on a local disk at today's sizes; for
//! Stores where uploads are slow or counted (Proton, ticket 05), putting
//! only the changes since the last Copy is the next step if Catalogs grow
//! large.
//!
//! The Vault's own Store is left out: it is this Device's disk, which holds
//! the Catalog itself.
//!
//! Before its first Copy since the Agent started goes in a Store, the
//! Copies already there are read: one holding a change of this Device that
//! the Catalog lacks shows the Catalog was rolled back, as when it was
//! restored from a backup, and the Agent starts again to take a new key
//! (see `library`) rather than put a Copy that would bury the newer one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fridrive_catalog::OpBatch;
use fridrive_catalog::{Catalog, DeviceId, Frontier, StoreId, StoreKind, Stores};
use fridrive_store::{CatalogCopy, catalog_copies, put_catalog};
use fridrive_vault::Vault;

use crate::mover::{local_disk, ms_from_env, next_close};

/// The schedule Catalog Copies are put on.
/// `FRIDRIVE_CATALOG_WAIT_MS` overrides it; 0 puts them at once.
const CATALOG_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long until a Store that failed is tried again.
const RETRY: Duration = Duration::from_secs(60);

/// Puts the Catalog's Copies in this Device's Stores until the Agent stops.
pub fn start(
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    device: DeviceId,
    library: String,
    library_key: [u8; 32],
) {
    let wait = ms_from_env("FRIDRIVE_CATALOG_WAIT_MS", CATALOG_WAIT);
    let mut keeper = Keeper {
        catalog: catalog.clone(),
        vault,
        device,
        library,
        library_key,
        written: HashMap::new(),
        failed: HashMap::new(),
        checked: Default::default(),
    };
    tokio::spawn(async move {
        // Taken before the first read, so no change is missed.
        let mut changes = catalog.changes();
        loop {
            tokio::time::sleep_until(next_close(wait).into()).await;
            let ran = tokio::task::spawn_blocking(move || {
                let retry = keeper.round();
                (keeper, retry)
            })
            .await;
            let retry = match ran {
                Ok((back, retry)) => {
                    keeper = back;
                    retry
                }
                Err(e) => {
                    eprintln!("fridrive-agent: cannot keep the Catalog's Copies: {e}");
                    return;
                }
            };
            let wait = async {
                if retry {
                    tokio::time::sleep(RETRY).await
                } else {
                    std::future::pending().await
                }
            };
            // The task holds the Catalog, so it lasts as long as the Agent.
            tokio::select! {
                _ = changes.next() => {}
                () = wait => {}
            }
        }
    });
}

struct Keeper {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    device: DeviceId,
    library: String,
    library_key: [u8; 32],
    /// What each Store was last given, by hash.
    written: HashMap<StoreId, blake3::Hash>,
    /// Why each Store failed last, so each failure is logged once.
    failed: HashMap<StoreId, String>,
    /// The Stores whose Copies were read since the Agent started.
    checked: std::collections::HashSet<StoreId>,
}

impl Keeper {
    /// Puts the Catalog's Copy in every Store this Device reaches that does
    /// not hold it yet. Returns whether one has to be tried again.
    fn round(&mut self) -> bool {
        let copy = match self.copy() {
            Ok(copy) => copy,
            Err(e) => {
                eprintln!("fridrive-agent: cannot make a Copy of the Catalog: {e}");
                return true;
            }
        };
        let hash = {
            let mut hasher = blake3::Hasher::new();
            hasher.update(&(copy.catalog.len() as u64).to_le_bytes());
            hasher.update(&copy.catalog);
            hasher.update(&copy.map.to_bytes());
            hasher.finalize()
        };
        let stores = match self.catalog.read(Stores) {
            Ok(stores) => stores,
            Err(e) => {
                eprintln!("fridrive-agent: cannot keep the Catalog's Copies: {e}");
                return true;
            }
        };
        let mut retry = false;
        for record in stores {
            let StoreKind::LocalDisk { device, path } = record.kind else {
                continue;
            };
            if device != self.device || self.written.get(&record.store) == Some(&hash) {
                continue;
            }
            let store = local_disk(&self.library, record.store, path);
            if !self.checked.contains(&record.store) {
                match self.rolled_back(&store) {
                    Ok(true) => crate::library::restart(),
                    Ok(false) => {
                        self.checked.insert(record.store);
                    }
                    // Not reached now; it is read once it is.
                    Err(_) => {
                        retry = true;
                        continue;
                    }
                }
            }
            match put_catalog(&store, &self.library_key, &copy) {
                Ok(()) => {
                    self.written.insert(record.store, hash);
                    self.failed.remove(&record.store);
                }
                Err(e) => {
                    let why = e.to_string();
                    if self.failed.get(&record.store) != Some(&why) {
                        eprintln!(
                            "fridrive-agent: cannot put the Catalog in Store {}: {why}",
                            record.store
                        );
                    }
                    self.failed.insert(record.store, why);
                    retry = true;
                }
            }
        }
        retry
    }

    /// Whether the Catalog Copies in `store` show the Catalog was rolled
    /// back (`Catalog::check_own`). A Copy that cannot be read is passed
    /// over, as recovery would.
    fn rolled_back(&self, store: &fridrive_store::LocalDisk) -> Result<bool, String> {
        let found = catalog_copies(store, &self.library_key).map_err(|e| e.to_string())?;
        for copy in found.copies {
            if let Ok(ops) = OpBatch::from_bytes(&copy.catalog) {
                (self.catalog.check_own(&ops)).map_err(|e| e.to_string())?;
            }
        }
        self.catalog.rolled_back().map_err(|e| e.to_string())
    }

    /// The Catalog's whole change log and the Vault's map, as they are now.
    fn copy(&self) -> Result<CatalogCopy, String> {
        let ops = (self.catalog)
            .ops_after(&Frontier::default())
            .map_err(|e| e.to_string())?;
        let map = (self.vault.lock().unwrap_or_else(|p| p.into_inner()))
            .map()
            .map_err(|e| e.to_string())?;
        Ok(CatalogCopy {
            catalog: ops.to_bytes(),
            map,
        })
    }
}
