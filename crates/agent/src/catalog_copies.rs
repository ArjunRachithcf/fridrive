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
//! connected, is tried again after `RETRY`. When a put fails and the
//! Store's marker does not read either, the Store is shown failing in
//! `fri status` (see `health`) at once, with what the Mover would say of
//! it; the next Copy put there clears that failure, and only that one, so
//! the Keeper never clears what the Mover found, such as a disk too full
//! for a pack. A put that fails while the Store is there, such as one for
//! a Catalog too large, is only logged.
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

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fridrive_catalog::{Catalog, DeviceId, Frontier, StoreId, StoreKind, Stores};
use fridrive_store::{CatalogCopy, put_catalog};
use fridrive_vault::Vault;

use crate::health::Health;
use crate::mover::{local_disk, ms_from_env, next_close};

/// The schedule Catalog Copies are put on.
/// `FRIDRIVE_CATALOG_WAIT_MS` overrides it; 0 puts them at once.
const CATALOG_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long until a Store that failed is tried again.
/// `FRIDRIVE_RETRY_MS` overrides it, as it does the Mover's.
const RETRY: Duration = Duration::from_secs(60);

/// Puts the Catalog's Copies in this Device's Stores until the Agent stops.
pub fn start(
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    device: DeviceId,
    library: String,
    library_key: [u8; 32],
    health: Arc<Health>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let wait = ms_from_env("FRIDRIVE_CATALOG_WAIT_MS", CATALOG_WAIT);
    let retry_after = ms_from_env("FRIDRIVE_RETRY_MS", RETRY);
    let mut keeper = Keeper {
        catalog: catalog.clone(),
        vault,
        device,
        library,
        library_key,
        health,
        written: HashMap::new(),
        failed: HashMap::new(),
        unreached: HashMap::new(),
    };
    tokio::spawn(async move {
        // Taken before the first read, so no change is missed.
        let mut changes = catalog.changes();
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next_close(wait).into()) => {}
                _ = stop.changed() => return,
            }
            // A Device that stopped writing leaves the Stores' Copies as
            // they are: they may hold changes of its own it lacks.
            if catalog.stopped().ok().flatten().is_some() {
                tokio::select! {
                    _ = changes.next() => continue,
                    _ = stop.changed() => return,
                }
            }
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
                    tokio::time::sleep(retry_after).await
                } else {
                    std::future::pending().await
                }
            };
            // The task holds the Catalog, so it lasts as long as the Agent.
            tokio::select! {
                _ = changes.next() => {}
                _ = stop.changed() => return,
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
    /// Where `fri status` learns how each Store does.
    health: Arc<Health>,
    /// What each Store was last given, by hash.
    written: HashMap<StoreId, blake3::Hash>,
    /// Why each Store failed last, so each failure is logged once.
    failed: HashMap<StoreId, String>,
    /// The Stores this Keeper showed failing, and why, so it clears only
    /// those failures.
    unreached: HashMap<StoreId, String>,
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
            match put_catalog(&store, &self.library_key, &copy) {
                Ok(()) => {
                    self.written.insert(record.store, hash);
                    self.failed.remove(&record.store);
                    let cleared = (self.unreached.remove(&record.store))
                        .is_some_and(|why| self.health.store_cleared(record.store, &why));
                    if cleared {
                        eprintln!("fridrive-agent: Store {} can be used again", record.store);
                    }
                }
                Err(e) => {
                    let why = e.to_string();
                    if let Err(gone) = store.reach() {
                        let gone = gone.to_string();
                        self.health.store_failed(record.store, &gone);
                        self.unreached.insert(record.store, gone);
                    }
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
