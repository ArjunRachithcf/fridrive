//! The Mover: carries out the Planner's moves, putting a Version's packs
//! from this Device's Vault into a Store and recording each finished Copy
//! in the Catalog.
//!
//! The Planner reruns after every change to the Catalog, and again after a
//! wait when a move could not be done yet, so the Mover is told the whole
//! job each time. A Copy is recorded only once every pack it needs is in
//! the Store, and putting a pack the Store already holds changes nothing:
//! when the Agent is killed mid-copy, nothing is recorded that is not
//! there, and the next run puts what is missing and records the Copy.
//!
//! # The pack being filled
//!
//! A small Version shares the Vault's pack being filled with the Versions
//! saved after it, and only a closed pack is given to a Store (ADR 0005).
//! The Mover closes that pack once a move has waited `PACK_WAIT` for it,
//! never because one File changed, so a pack in a Store does not show one
//! small File's size and time. The wait restarts when the Agent does.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, DeviceId, Fact, LibraryRule, Origin, Placements, StoreId, StoreKind, Stores, Versions,
};
use fridrive_planner::{Move, Snapshot, plan};
use fridrive_store::{LocalDisk, Store};
use fridrive_vault::Vault;

/// How long a move waits for the pack being filled before it is closed.
/// `FRIDRIVE_PACK_WAIT_MS` overrides it.
const PACK_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long until moves that failed, such as to a disk that is not
/// connected, are tried again.
const RETRY: Duration = Duration::from_secs(60);

/// Plans and carries out moves until the Agent stops.
pub fn start(catalog: Arc<Catalog>, vault: Arc<Mutex<Vault>>, device: DeviceId, library: String) {
    let pack_wait = std::env::var("FRIDRIVE_PACK_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(PACK_WAIT, Duration::from_millis);
    let mut mover = Mover {
        catalog: catalog.clone(),
        vault,
        library,
        pack_wait,
        waiting: None,
        failed: Vec::new(),
    };
    tokio::spawn(async move {
        // Taken before the first read, so no change is missed.
        let mut changes = catalog.changes();
        loop {
            let again = match snapshot(&catalog, device) {
                Ok(snapshot) => {
                    let moves = plan(&snapshot);
                    let ran = tokio::task::spawn_blocking(move || {
                        let again = mover.run(&moves);
                        (mover, again)
                    })
                    .await;
                    let Ok((back, again)) = ran else {
                        eprintln!("fridrive-agent: the Mover stopped");
                        return;
                    };
                    mover = back;
                    again
                }
                Err(e) => {
                    eprintln!("fridrive-agent: cannot plan: {e}");
                    Some(RETRY)
                }
            };
            let wait = async {
                match again {
                    Some(after) => tokio::time::sleep(after).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                open = changes.next() => if !open { return },
                () = wait => {}
            }
        }
    });
}

fn snapshot(catalog: &Catalog, device: DeviceId) -> fridrive_catalog::Result<Snapshot> {
    Ok(Snapshot {
        device,
        rule: catalog.read(LibraryRule)?,
        stores: catalog.read(Stores)?,
        placements: catalog.read(Placements)?,
    })
}

struct Mover {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    /// The Library's id, which every Store's marker starts with.
    library: String,
    pack_wait: Duration,
    /// The pack being filled that a move is waiting for, and since when.
    waiting: Option<(u32, Instant)>,
    /// What went wrong in the last run, so each problem is logged once.
    failed: Vec<String>,
}

/// Whether a move was done or has to wait.
enum Done {
    Yes,
    /// For the pack being filled, this much longer.
    Wait(Duration),
}

impl Mover {
    /// Carries out `moves` and records each finished Copy. Returns when to
    /// run again if some could not be done yet.
    fn run(&mut self, moves: &[Move]) -> Option<Duration> {
        let mut again: Option<Duration> = None;
        let mut failed = Vec::new();
        let mut put = HashSet::new();
        let mut waits = false;
        for m in moves {
            match self.carry_out(m, &mut put) {
                Ok(Done::Yes) => {}
                Ok(Done::Wait(wait)) => {
                    waits = true;
                    again = Some(again.map_or(wait, |a| a.min(wait)));
                }
                Err(e) => {
                    let why = format!("cannot copy a Version to Store {}: {e}", m.to);
                    if !failed.contains(&why) {
                        failed.push(why);
                    }
                    again = Some(again.map_or(RETRY, |a| a.min(RETRY)));
                }
            }
        }
        for why in failed.iter().filter(|why| !self.failed.contains(why)) {
            eprintln!("fridrive-agent: {why}");
        }
        self.failed = failed;
        if !waits {
            self.waiting = None;
        }
        again
    }

    /// Puts every pack `m`'s Version needs into its Store, then records the
    /// Copy. `put` lists the packs this run already put, by Store.
    fn carry_out(&mut self, m: &Move, put: &mut HashSet<(StoreId, u32)>) -> Result<Done, String> {
        let store = self.store(m.to)?;
        let version = self
            .catalog
            .read(Versions(m.file))
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|v| v.version == m.version)
            .ok_or("the Catalog has no such Version")?;
        let version: fridrive_vault::Version =
            serde_json::from_slice(&version.content).map_err(|e| e.to_string())?;
        let packs = {
            let mut vault = lock(&self.vault);
            let packs = vault.packs(&version).map_err(|e| e.to_string())?;
            if let Some(filling) = vault.filling().filter(|n| packs.contains(n)) {
                let since = match self.waiting {
                    Some((n, since)) if n == filling => since,
                    _ => self.waiting.insert((filling, Instant::now())).1,
                };
                let waited = since.elapsed();
                if waited < self.pack_wait {
                    return Ok(Done::Wait(self.pack_wait - waited));
                }
                vault.close().map_err(|e| e.to_string())?;
            }
            packs
        };
        for n in packs {
            if put.contains(&(m.to, n)) {
                continue;
            }
            // Not held while the Store writes, so the Vault takes new
            // Versions meanwhile.
            let pack = lock(&self.vault).pack(n).map_err(|e| e.to_string())?;
            store.put(&pack).map_err(|e| e.to_string())?;
            put.insert((m.to, n));
        }
        let copy = Fact::CopyAdded {
            version: m.version,
            store: m.to,
        };
        tokio::runtime::Handle::current()
            .block_on(self.catalog.record(Origin::Automatic, vec![copy]))
            .map_err(|e| e.to_string())?;
        Ok(Done::Yes)
    }

    /// The Store `id`, as the Catalog last recorded it.
    fn store(&self, id: StoreId) -> Result<LocalDisk, String> {
        let stores = self.catalog.read(Stores).map_err(|e| e.to_string())?;
        let record = stores
            .into_iter()
            .find(|s| s.store == id)
            .ok_or("the Catalog has no such Store")?;
        match record.kind {
            StoreKind::LocalDisk { path, .. } => {
                Ok(LocalDisk::open(path, &format!("{} {id}", self.library)))
            }
            StoreKind::Vault { .. } => Err("a Vault is only filled by its own Device".into()),
        }
    }
}

fn lock(vault: &Mutex<Vault>) -> MutexGuard<'_, Vault> {
    vault.lock().unwrap_or_else(|p| p.into_inner())
}
