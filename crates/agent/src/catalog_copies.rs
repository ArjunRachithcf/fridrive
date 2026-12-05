//! Keeps the Catalog's Copies up to date in every Store this Device
//! reaches, so the Recovery phrase and one Store are enough to rebuild the
//! Library.
//!
//! Each Copy is the Catalog's change log and this Device's Vault's map of
//! which pack holds each chunk, sealed under the Library key (see
//! `fridrive_store::put_catalog`). It is added to whenever either has
//! changed, but no sooner than the next multiple of `CATALOG_WAIT` since
//! the Unix epoch after a change, as the Mover closes packs: one addition
//! then covers many saves, and when it is put says nothing about when a
//! File was saved. A Store that cannot be reached, such as a disk not
//! connected, is tried again after `RETRY`. When a put fails and the
//! Store's marker does not read either, the Store is shown failing in
//! `fri status` (see `health`) at once, with what the Mover would say of
//! it; the next Copy put there clears that failure, and only that one, so
//! the Keeper never clears what the Mover found, such as a disk too full
//! for a pack. A put that fails while the Store is there, such as one for
//! a Catalog too large, is only logged.
//!
//! Each Store is given only what changed since the last put there: the
//! changes after the Frontier it was given and the chunks placed since
//! (`fridrive_store::add_to_catalog`). The Copy is put whole the first
//! time after the Agent starts, after a put there failed, and once the
//! changes would outgrow the whole Copy they follow; only then is the
//! whole change log read (each lock taken only for its read, never during
//! the put). A whole Copy can be at most 999 packs (about 16 GB).
//!
//! Additions are made after the steps the Store holds by name alone; a
//! step damaged in place there is found by reading the Copy back, which
//! is done at most every `CHECK` for each Store, even when nothing
//! changes, and the Copy is then put whole. See ADR 0012.
//!
//! The Vault's own Store is left out: it is this Device's disk, which holds
//! the Catalog itself.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fridrive_catalog::{Catalog, DeviceId, Frontier, StoreId, StoreKind, Stores};
use fridrive_store::{CatalogCopy, Store, Written, add_to_catalog, holds, put_catalog};
use fridrive_vault::{PackMap, Vault};

use crate::health::Health;
use crate::mover::{local_disk, ms_from_env, next_close};

/// The schedule Catalog Copies are put on.
/// `FRIDRIVE_CATALOG_WAIT_MS` overrides it; 0 puts them at once.
const CATALOG_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long until a Store that failed is tried again.
/// `FRIDRIVE_RETRY_MS` overrides it, as it does the Mover's.
const RETRY: Duration = Duration::from_secs(60);
/// How often, at most, each Store's Catalog Copy is read back, to find a
/// change damaged in place there, which its name does not show, and put
/// the Copy whole again. `FRIDRIVE_CATALOG_CHECK_MS` overrides it.
const CHECK: Duration = Duration::from_secs(60 * 60);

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
    let check_every = ms_from_env("FRIDRIVE_CATALOG_CHECK_MS", CHECK);
    let mut keeper = Keeper {
        check_every,
        catalog: catalog.clone(),
        vault,
        device,
        library,
        library_key,
        health,
        sent: HashMap::new(),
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
                    // Woken to read the Copies back even when nothing
                    // changes.
                    tokio::time::sleep(check_every).await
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
    /// How often each Store's Copy is read back.
    check_every: Duration,
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    device: DeviceId,
    library: String,
    library_key: [u8; 32],
    /// Where `fri status` learns how each Store does.
    health: Arc<Health>,
    /// What each Store was last given, since this Agent started.
    sent: HashMap<StoreId, Sent>,
    /// Why each Store failed last, so each failure is logged once.
    failed: HashMap<StoreId, String>,
    /// The Stores this Keeper showed failing, and why, so it clears only
    /// those failures.
    unreached: HashMap<StoreId, String>,
}

/// What a Store was last given.
struct Sent {
    written: Written,
    /// The Catalog's Frontier when it was given; every change up to it is
    /// in the Store.
    frontier: Frontier,
    /// How many chunks of the Vault's map it was given.
    chunks: usize,
    /// When the Store was last found to hold all of it.
    checked: Instant,
}

/// The Catalog and the Vault's map as one round finds them.
struct Now {
    frontier: Frontier,
    map: PackMap,
}

/// Why a Store was not given the Catalog's Copy.
enum Failed {
    /// The Catalog could not be read.
    Catalog(String),
    Store(fridrive_store::Error),
}

impl Keeper {
    /// Puts the Catalog's changes in every Store this Device reaches that
    /// does not hold them yet. Returns whether one has to be tried again.
    fn round(&mut self) -> bool {
        let now = match self.now() {
            Ok(now) => now,
            Err(e) => {
                eprintln!("fridrive-agent: cannot make a Copy of the Catalog: {e}");
                return true;
            }
        };
        let stores = match self.catalog.read(Stores) {
            Ok(stores) => stores,
            Err(e) => {
                eprintln!("fridrive-agent: cannot keep the Catalog's Copies: {e}");
                return true;
            }
        };
        let mut whole = None;
        let mut retry = false;
        for record in stores {
            let StoreKind::LocalDisk { device, path } = record.kind else {
                continue;
            };
            if device != self.device {
                continue;
            }
            // Taken out, and put back only once the Store holds what it
            // names: after a failed put, the Copy is put whole.
            let sent = match self.sent.remove(&record.store) {
                Some(sent)
                    if sent.frontier == now.frontier
                        && sent.chunks == now.map.len()
                        && sent.checked.elapsed() < self.check_every =>
                {
                    self.sent.insert(record.store, sent);
                    continue;
                }
                sent => sent,
            };
            let store = local_disk(&self.library, record.store, path);
            match self.put(&store, record.store, sent, &now, &mut whole) {
                Ok(sent) => {
                    self.sent.insert(record.store, sent);
                    self.failed.remove(&record.store);
                    let cleared = (self.unreached.remove(&record.store))
                        .is_some_and(|why| self.health.store_cleared(record.store, &why));
                    if cleared {
                        eprintln!("fridrive-agent: Store {} can be used again", record.store);
                    }
                }
                Err(Failed::Catalog(e)) => {
                    eprintln!("fridrive-agent: cannot make a Copy of the Catalog: {e}");
                    retry = true;
                }
                Err(Failed::Store(e)) => {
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

    /// Gives `store`, Store `id`, what it lacks of the Catalog's Copy: the
    /// changes since `sent`, or else the whole Copy, made once a round
    /// into `whole`. First reads the Copy back when it is due, and puts it
    /// whole when the Store no longer holds all of it. Returns what the
    /// Store holds now.
    fn put(
        &self,
        store: &dyn Store,
        id: StoreId,
        sent: Option<Sent>,
        now: &Now,
        whole: &mut Option<CatalogCopy>,
    ) -> Result<Sent, Failed> {
        let mut sent = sent.filter(|s| s.chunks <= now.map.len());
        if let Some(due) = sent
            .as_mut()
            .filter(|s| s.checked.elapsed() >= self.check_every)
        {
            if holds(store, &self.library_key, &due.written).map_err(Failed::Store)? {
                due.checked = Instant::now();
            } else {
                eprintln!(
                    "fridrive-agent: Store {id} no longer holds all of the Catalog's Copy; \
                     putting it whole"
                );
                sent = None;
            }
        }
        if let Some(sent) = sent {
            if sent.frontier == now.frontier && sent.chunks == now.map.len() {
                return Ok(sent);
            }
            let ops = (self.catalog.ops_after(&sent.frontier))
                .map_err(|e| Failed::Catalog(e.to_string()))?;
            let changes = CatalogCopy {
                catalog: ops.to_bytes(),
                map: now.map.after(sent.chunks),
            };
            if let Some(written) = add_to_catalog(store, &self.library_key, &sent.written, &changes)
                .map_err(Failed::Store)?
            {
                return Ok(Sent {
                    written,
                    frontier: now.frontier.clone(),
                    chunks: now.map.len(),
                    checked: sent.checked,
                });
            }
        }
        let copy = match whole {
            Some(copy) => copy,
            None => {
                let ops = (self.catalog.ops_after(&Frontier::default()))
                    .map_err(|e| Failed::Catalog(e.to_string()))?;
                whole.insert(CatalogCopy {
                    catalog: ops.to_bytes(),
                    map: now.map.clone(),
                })
            }
        };
        let written = put_catalog(store, &self.library_key, copy).map_err(Failed::Store)?;
        Ok(Sent {
            written,
            frontier: now.frontier.clone(),
            chunks: now.map.len(),
            checked: Instant::now(),
        })
    }

    /// The Catalog's Frontier and the Vault's map, as they are now. The
    /// Frontier is taken first, so changes read after it hold every one it
    /// names.
    fn now(&self) -> Result<Now, String> {
        let frontier = self.catalog.frontier().map_err(|e| e.to_string())?;
        let map = (self.vault.lock().unwrap_or_else(|p| p.into_inner()))
            .map()
            .map_err(|e| e.to_string())?;
        Ok(Now { frontier, map })
    }
}
