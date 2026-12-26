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
//! connected, is left as the Mover leaves it (see `backoff`): tried again
//! after a minute, then twice as long after each try that fails again, up
//! to an hour, and at once when the Mover finds it works again, as a disk
//! plugged back in, or the Device wakes. A Copy put there has it tried
//! again at once by the Mover too, unless the Mover's last put there
//! failed: a Proton account with a few MB left takes a Catalog Copy but
//! not the packs, and is not tried every few minutes for that (fair use).
//! When a put fails and the Store's marker does not read either, the
//! Store is shown failing in `fri status` (see `health`) at once, with
//! what the Mover would say of it; the next Copy put there clears that failure, and only that one, so
//! the Keeper never clears what the Mover found, such as a disk too full
//! for a pack. A put that fails while the Store is there, such as one for
//! a Catalog too large, is logged and kept (`Health::catalog_refused`);
//! once that lasts an hour it is an Alert, until a Copy is put there.
//!
//! # A Copy counts once its Store reads it without this Device (#197)
//!
//! A Copy the Mover puts in a Store waits to count (`Placement::unmapped`)
//! until a Catalog Copy holding its record and the Vault's map of its
//! packs is in that Store: until then, should this Device be lost, the
//! Store holds packs no one can read. Each put here, the Mover's or the
//! Keeper's, then records `CopiesMapped` for every such Copy waiting in
//! that Store when the put read the Catalog, each named by when it was
//! recorded, and from then on they count, toward the Rule and toward
//! letting a Vault's Copy kept as a last resort go, once a map in the
//! Store, this Device's or one in its Catalog Copies, places its chunks in
//! packs the Store lists (`CatalogCopies::counted`): so too one another
//! Device recorded, as before the Store came to this Device. The Mover asks for a put once its Store's Jobs are
//! all done, and after every `PUTS_PER_CATALOG_COPY` puts of packs, so a
//! long upload adds a Catalog Copy every so often, not one per batch of
//! packs; the Keeper's own round counts whatever is left. See ADR 0012.
//!
//! Each Store is given only what changed since the last put there: the
//! changes after the Frontier it was given and the chunks placed since
//! (`fridrive_store::add_to_catalog`). The Copy is put whole the first
//! time after the Agent starts, after a put there failed, and once the
//! changes would outgrow the whole Copy they follow; only then is the
//! whole change log read (each lock taken only for its read, never during
//! the put). A whole Copy can be at most 999 packs (about 16 GB).
//!
//! Each addition is read back once it is put, and the Copy is put whole
//! next when it does not open; the steps before it are looked for by name
//! only. Nothing is read back while nothing changes, so an idle Keeper
//! wakes no disk: a step damaged in place later is passed by once the
//! Copy is next put whole. See ADR 0012.
//!
//! The Vault's own Store is left out: it is this Device's disk, which holds
//! the Catalog itself.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use std::collections::HashSet;

use fridrive_catalog::{
    Catalog, DeviceId, Fact, Frontier, Origin, StoreId, Stores, VersionById, VersionId, Waiting,
    WaitingCopy,
};
use fridrive_store::{CatalogCopy, Store, Written, add_to_catalog, catalog_copies, put_catalog};
use fridrive_vault::{PackMap, Vault};

use crate::backoff::Retries;
use crate::health::Health;
use crate::mover::{ms_from_env, next_close, retry};
use crate::reached::Reached;

/// The schedule Catalog Copies are put on.
/// `FRIDRIVE_CATALOG_WAIT_MS` overrides it; 0 puts them at once.
const CATALOG_WAIT: Duration = Duration::from_secs(5 * 60);

/// How long a Copy this Device recorded is looked at again at each round
/// when no map in its Store reads it, as a Store whose listing lags may
/// not list its packs yet.
const FRESH: Duration = Duration::from_secs(10 * 60);

/// Puts the Catalog's Copies in this Device's Stores until the Agent stops,
/// leaving out a Store that failed as `copies` says.
pub fn start(
    copies: Arc<CatalogCopies>,
    library: String,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let wait = ms_from_env("FRIDRIVE_CATALOG_WAIT_MS", CATALOG_WAIT);
    let catalog = copies.catalog.clone();
    let retries = copies.retries.clone();
    let mut keeper = Keeper {
        copies,
        library,
        retry: retry(),
    };
    tokio::spawn(async move {
        // Taken before the first read, so no change is missed.
        let mut changes = catalog.changes();
        let mut tried_again = retries.tried_again();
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
                let again = keeper.round();
                (keeper, again)
            })
            .await;
            let again = match ran {
                Ok((back, again)) => {
                    keeper = back;
                    again
                }
                Err(e) => {
                    eprintln!("fridrive-agent: cannot keep the Catalog's Copies: {e}");
                    return;
                }
            };
            let wait = async {
                match again {
                    Some(after) => tokio::time::sleep(after).await,
                    None => std::future::pending().await,
                }
            };
            // The task holds the Catalog, so it lasts as long as the Agent.
            tokio::select! {
                _ = changes.next() => {}
                _ = stop.changed() => return,
                () = wait => {}
                // A Store left out works again: tried now, not after the
                // wait.
                _ = tried_again.changed() => {}
            }
        }
    });
}

/// Puts this Device's Catalog Copy in the Stores it reaches, for the
/// Keeper's rounds and for the Mover, and records the Copies each put
/// lets count.
pub struct CatalogCopies {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    device: DeviceId,
    library_key: [u8; 32],
    /// Where `fri status` learns how each Store does.
    health: Arc<Health>,
    /// How long each Store that failed is left before it is tried again.
    retries: Arc<Retries>,
    /// Counts the reads of what a Copy is to hold (`Now`), held while one
    /// is read: one read later holds all one read earlier does.
    reads: Mutex<u64>,
    /// What each Store was last given, since this Agent started, each held
    /// while it is given more, so two puts never cross.
    sent: Mutex<HashMap<StoreId, Arc<Mutex<Option<Sent>>>>>,
    /// Why each Store failed last, so each failure is logged once, and
    /// the Stores this showed failing, and why, so it clears only those
    /// failures.
    failed: Mutex<Failures>,
    /// The Copies waiting in a Store this Device reaches that no map in
    /// the Store was found to read, or whose Version's record does not
    /// read, as this Device last looked: looked at again only once the Mover
    /// put packs there, not at every round. One this Device recorded within
    /// `FRESH` is never put here.
    unread: Mutex<HashSet<(VersionId, StoreId, u64)>>,
}

#[derive(Default)]
struct Failures {
    said: HashMap<StoreId, String>,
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
    /// The read (`Now::read`) it was given from.
    read: u64,
}

/// The Catalog and the Vault's map as one read finds them, and the Copies
/// this Device recorded that wait for them.
pub(crate) struct Now {
    read: u64,
    frontier: Frontier,
    map: PackMap,
    waiting: Vec<WaitingCopy>,
}

/// Why a Store was not given the Catalog's Copy.
pub(crate) enum Failed {
    /// The Catalog could not be read or written.
    Catalog(String),
    Store(fridrive_store::Error),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Catalog(e) => write!(f, "{e}"),
            Failed::Store(e) => write!(f, "{e}"),
        }
    }
}

impl CatalogCopies {
    pub fn new(
        catalog: Arc<Catalog>,
        vault: Arc<Mutex<Vault>>,
        device: DeviceId,
        library_key: [u8; 32],
        health: Arc<Health>,
        retries: Arc<Retries>,
    ) -> CatalogCopies {
        CatalogCopies {
            catalog,
            vault,
            device,
            library_key,
            health,
            retries,
            reads: Mutex::new(0),
            sent: Mutex::new(HashMap::new()),
            failed: Mutex::new(Failures::default()),
            unread: Mutex::new(HashSet::new()),
        }
    }

    /// The Catalog's Frontier and the Vault's map, as they are now, and the
    /// Copies that wait for a Catalog Copy. Those Copies are read first, so the changes after the Frontier hold their
    /// records, and the Frontier before the map, so changes read after it
    /// hold every one it names and the map every chunk their packs hold.
    pub(crate) fn now(&self) -> Result<Now, String> {
        let mut reads = lock(&self.reads);
        let waiting = self.catalog.read(Waiting).map_err(|e| e.to_string())?;
        let frontier = self.catalog.frontier().map_err(|e| e.to_string())?;
        let map = lock(&self.vault).map().map_err(|e| e.to_string())?;
        *reads += 1;
        Ok(Now {
            read: *reads,
            frontier,
            map,
            waiting,
        })
    }

    /// Gives `store` (`id`) what it lacks of `now`, the changes since what
    /// it was given or else the whole Copy, made once into `whole`; then
    /// records that the Copies `now` found waiting in it count
    /// (`counted`). Shows how the Store did in `fri status`, and leaves a
    /// Store that failed out for a while. `packs_put` says the Mover put
    /// packs there since, so Copies another Device recorded there are
    /// looked at again.
    pub(crate) fn give(
        &self,
        id: StoreId,
        store: &Reached,
        now: &Now,
        whole: &mut Option<CatalogCopy>,
        packs_put: bool,
    ) -> Result<(), Failed> {
        if packs_put {
            lock(&self.unread).retain(|(_, s, _)| *s != id);
        }
        let given = self.put(id, store, now, whole);
        match &given {
            Ok(()) => {
                lock(&self.failed).said.remove(&id);
                // A Store that takes a Catalog Copy but not the Mover's
                // last put is left out as the Mover left it.
                if !self.health.put_failing(id) {
                    self.retries.worked(id);
                }
                let unreached = lock(&self.failed).unreached.remove(&id);
                let cleared = unreached.is_some_and(|why| self.health.store_cleared(id, &why));
                if self.health.catalog_taken(id) || cleared {
                    eprintln!("fridrive-agent: Store {id} can be used again");
                }
            }
            Err(Failed::Catalog(e)) => {
                eprintln!("fridrive-agent: cannot make a Copy of the Catalog: {e}");
            }
            // The Agent stops: put whole by the next one.
            Err(Failed::Store(fridrive_store::Error::Stopped)) => {}
            Err(Failed::Store(e)) => {
                let why = e.to_string();
                match store.reach() {
                    // The Agent stops: whether it is there is not known.
                    Err(fridrive_store::Error::Stopped) => {}
                    Err(gone) => {
                        self.health.store_failed(id, &gone);
                        lock(&self.failed).unreached.insert(id, gone.to_string());
                    }
                    Ok(()) => {
                        self.health.catalog_refused(id, &why);
                        // The Mover leaves it out once it refused twice.
                        self.retries.wake();
                    }
                }
                let mut failed = lock(&self.failed);
                if failed.said.get(&id) != Some(&why) {
                    eprintln!("fridrive-agent: cannot put the Catalog in Store {id}: {why}");
                }
                failed.said.insert(id, why);
                drop(failed);
                self.retries.failed(id);
            }
        }
        given?;
        let copies = self.counted(id, store, now);
        if copies.is_empty() {
            return Ok(());
        }
        let mapped = vec![Fact::CopiesMapped { store: id, copies }];
        tokio::runtime::Handle::current()
            .block_on(self.catalog.record(Origin::Automatic, mapped))
            .map(drop)
            .map_err(|e| Failed::Catalog(e.to_string()))
    }

    /// The Copies `now` found waiting in `store` (`id`) that count now that
    /// it holds this Device's Catalog Copy as of `now`, by Version and when
    /// each was recorded. `now`'s changes hold their records.
    ///
    /// A Copy counts once a map in the Store places every chunk of its
    /// Version in packs the Store lists: this Device's own, as for the
    /// Copies it put there from this Vault, or one in the Store's Catalog
    /// Copies, read once for all of them, as for Copies another Device put
    /// there before a disk moved here or a recovered Device took over a
    /// Proton Store (ADR 0023), or this Device put from a Vault since
    /// replaced. One no map reads, or whose Version's record does not
    /// read, is not looked at again until the Mover puts packs there. When
    /// the Store cannot be listed or its Catalog Copies read, the Copies
    /// not counted yet are left for the next put.
    fn counted(&self, id: StoreId, store: &Reached, now: &Now) -> Vec<(VersionId, u64)> {
        let unread = lock(&self.unread).clone();
        let here: Vec<&WaitingCopy> = (now.waiting.iter())
            .filter(|w| w.store == id && !unread.contains(&(w.version, id, w.recorded_ms)))
            .collect();
        if here.is_empty() {
            return Vec::new();
        }
        let Ok(listed) = store.list() else {
            return Vec::new();
        };
        let held: HashMap<String, u64> = (listed.into_iter())
            .map(|l| (l.name.as_str().to_owned(), l.len))
            .collect();
        let mut versions = Vec::new();
        for w in here {
            let version = (self.catalog.read(VersionById(w.version)).ok().flatten())
                .and_then(|r| serde_json::from_slice::<fridrive_vault::Version>(&r.content).ok());
            match version {
                Some(version) => versions.push((w, version)),
                None => {
                    lock(&self.unread).insert((w.version, id, w.recorded_ms));
                }
            }
        }
        let mut copies = Vec::new();
        let read = |versions: &[(&WaitingCopy, fridrive_vault::Version)], maps: &[PackMap]| {
            let all: Vec<&fridrive_vault::Version> = versions.iter().map(|(_, v)| v).collect();
            fridrive_vault::all_mapped_into(&all, maps, |n| held.get(n).copied())
        };
        let own = std::slice::from_ref(&now.map);
        let mut rest = Vec::new();
        for ((w, version), read) in versions.iter().zip(read(&versions, own)) {
            match read {
                true => copies.push((w.version, w.recorded_ms)),
                false => rest.push((*w, version.clone())),
            }
        }
        if rest.is_empty() {
            return copies;
        }
        let Ok(found) = catalog_copies(store as &dyn Store, &self.library_key) else {
            return copies;
        };
        let mut maps = vec![now.map.clone()];
        maps.extend(found.copies.into_iter().map(|c| c.map));
        // A Copy this Device put a moment ago, in packs its own map knows, may
        // not be listed yet by a Store whose listing lags: tried again at the
        // next round. One it made wait as no check could tell it is not: the
        // check that can asks for it (`Checked::reads_waiting`).
        let all: Vec<&fridrive_vault::Version> = rest.iter().map(|(_, v)| v).collect();
        let known = fridrive_vault::all_mapped_into(&all, own, |_| Some(u64::MAX));
        let fresh = |w: &WaitingCopy, known: bool| {
            known
                && w.recorded_by == Some(self.device)
                && now_ms().saturating_sub(w.recorded_ms) < FRESH.as_millis() as u64
        };
        for (((w, _), read), known) in rest.iter().zip(read(&rest, &maps)).zip(known) {
            match read {
                true => copies.push((w.version, w.recorded_ms)),
                false if fresh(w, known) => {}
                false => {
                    lock(&self.unread).insert((w.version, id, w.recorded_ms));
                }
            }
        }
        copies
    }

    /// Whether `store` had Copies this Device recorded within `FRESH`
    /// waiting when `now` was read.
    fn fresh_waiting(&self, store: StoreId, now: &Now) -> bool {
        let fresh = now_ms().saturating_sub(FRESH.as_millis() as u64);
        (now.waiting.iter()).any(|w| {
            w.store == store && w.recorded_by == Some(self.device) && w.recorded_ms > fresh
        })
    }

    /// Whether `store` has Copies waiting that a put there may count.
    fn countable(&self, store: StoreId, now: &Now) -> bool {
        let unread = lock(&self.unread);
        (now.waiting.iter())
            .any(|w| w.store == store && !unread.contains(&(w.version, store, w.recorded_ms)))
    }

    /// Forgets what was given to Stores no longer recorded.
    fn keep(&self, stores: &[StoreId]) {
        lock(&self.sent).retain(|id, _| stores.contains(id));
    }

    /// Whether `store` holds `now` already, as far as this Agent gave it.
    fn holds(&self, store: StoreId, now: &Now) -> bool {
        let slot = lock(&self.sent).get(&store).cloned();
        slot.is_some_and(|slot| lock(&slot).as_ref().is_some_and(|sent| sent.holds(now)))
    }

    /// Puts what `store` lacks of `now`, unless it holds it already, with
    /// its Store held throughout.
    fn put(
        &self,
        id: StoreId,
        store: &Reached,
        now: &Now,
        whole: &mut Option<CatalogCopy>,
    ) -> Result<(), Failed> {
        let slot = lock(&self.sent).entry(id).or_default().clone();
        let mut slot = lock(&slot);
        // Taken out, and put back only once the Store holds what it
        // names: after a failed put, the Copy is put whole.
        match slot.take() {
            Some(sent) if sent.holds(now) => {
                *slot = Some(sent);
                Ok(())
            }
            sent => {
                *slot = Some(self.put_from(store, sent, now, whole)?);
                Ok(())
            }
        }
    }

    /// Gives `store` what it lacks of the Catalog's Copy: the changes since
    /// `sent`, or else the whole Copy, made once into `whole`. Returns
    /// what the Store holds now.
    fn put_from(
        &self,
        store: &Reached,
        sent: Option<Sent>,
        now: &Now,
        whole: &mut Option<CatalogCopy>,
    ) -> Result<Sent, Failed> {
        let holds = |written| Sent {
            written,
            frontier: now.frontier.clone(),
            chunks: now.map.len(),
            read: now.read,
        };
        if let Some(sent) = sent.filter(|s| s.chunks <= now.map.len()) {
            let ops = (self.catalog.ops_after(&sent.frontier))
                .map_err(|e| Failed::Catalog(e.to_string()))?;
            let changes = CatalogCopy {
                catalog: ops.to_bytes(),
                map: now.map.after(sent.chunks),
            };
            if let Some(written) = add_to_catalog(store, &self.library_key, &sent.written, &changes)
                .map_err(Failed::Store)?
            {
                return Ok(holds(written));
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
        Ok(holds(written))
    }
}

impl Sent {
    /// Whether what was given holds all of `now`: given from it or from a
    /// later read, or from one that found the same.
    fn holds(&self, now: &Now) -> bool {
        self.read >= now.read || (self.frontier == now.frontier && self.chunks == now.map.len())
    }
}

struct Keeper {
    copies: Arc<CatalogCopies>,
    library: String,
    /// How soon a round that could not read the Catalog is tried again.
    retry: Duration,
}

impl Keeper {
    /// Puts the Catalog's changes in every Store this Device reaches that
    /// does not hold them yet, and lets the Copies waiting for them count.
    /// Returns when to try again, if one has to be.
    fn round(&mut self) -> Option<Duration> {
        let copies = &self.copies;
        let now = match copies.now() {
            Ok(now) => now,
            Err(e) => {
                eprintln!("fridrive-agent: cannot make a Copy of the Catalog: {e}");
                return Some(self.retry);
            }
        };
        let stores = match copies.catalog.read(Stores) {
            Ok(stores) => stores,
            Err(e) => {
                eprintln!("fridrive-agent: cannot keep the Catalog's Copies: {e}");
                return Some(self.retry);
            }
        };
        copies.keep(&stores.iter().map(|s| s.store).collect::<Vec<_>>());
        let mut whole = None;
        let mut again: Option<Duration> = None;
        let mut retry_in = |after: Duration| again = Some(again.map_or(after, |a| a.min(after)));
        for record in stores {
            let Some(store) = Reached::of(&self.library, &record, copies.device) else {
                continue;
            };
            if let Some(left) = copies.retries.left(record.store) {
                retry_in(left);
                continue;
            }
            if !copies.countable(record.store, &now) && copies.holds(record.store, &now) {
                continue;
            }
            match copies.give(record.store, &store, &now, &mut whole, false) {
                // Copies just put that the Store did not list yet are
                // looked at again soon.
                Ok(()) if copies.fresh_waiting(record.store, &now) => retry_in(self.retry),
                Ok(()) => {}
                Err(Failed::Catalog(_)) => retry_in(self.retry),
                Err(Failed::Store(_)) => {
                    retry_in(copies.retries.left(record.store).unwrap_or(self.retry));
                }
            }
        }
        again
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
