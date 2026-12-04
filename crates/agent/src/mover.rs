//! The Mover: carries out the Planner's moves, putting a Version's packs
//! from this Device's Vault into a Store and recording each finished Copy
//! in the Catalog.
//!
//! The Planner reruns after every change to the Catalog, after each batch
//! of moves (`BATCH`), so a new Version or a changed Rule is taken up while
//! a long job runs, and after a wait when a move could not be done yet. A
//! Copy is recorded only once every pack it needs is in the Store, and
//! putting a pack the Store already holds changes nothing: when the Agent
//! is killed mid-copy, nothing is recorded that is not there, and the next
//! run puts what is missing and records the Copy.
//!
//! A Store that fails, such as a disk that is not connected, is left out
//! of the plan for `RETRY`, so its moves go to the next Store at once.
//!
//! The moves of one batch run one after another, so a slow Store holds up
//! the others; Stores that are slow by nature (Proton, ticket 05) need
//! their own workers. Moves are not yet Catalog Jobs (ADR 0006), so only
//! this Device carries out its own plan.
//!
//! # The pack being filled
//!
//! A small Version shares the Vault's pack being filled with the Versions
//! saved after it, and only a closed pack is given to a Store (ADR 0005).
//! The Mover closes that pack at the next multiple of `PACK_WAIT` since the
//! Unix epoch after a move first needs it, on a schedule no save moves, so
//! when a pack closes says nothing about when a File in it was saved.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_catalog::{
    Catalog, DeviceId, Fact, LibraryRule, Origin, Placements, StoreId, StoreKind, Stores, Versions,
};
use fridrive_planner::{Move, Snapshot, plan};
use fridrive_store::{LocalDisk, Store};
use fridrive_vault::Vault;

/// The schedule the pack being filled is closed on.
/// `FRIDRIVE_PACK_WAIT_MS` overrides it; 0 closes it as soon as needed.
const PACK_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long a Store that failed is left out, and how long until moves
/// that failed for another reason are tried again.
const RETRY: Duration = Duration::from_secs(60);
/// How long one batch of moves runs before the Planner looks again.
const BATCH: Duration = Duration::from_secs(10);

/// Plans and carries out moves until the Agent stops.
pub fn start(catalog: Arc<Catalog>, vault: Arc<Mutex<Vault>>, device: DeviceId, library: String) {
    let pack_wait = std::env::var("FRIDRIVE_PACK_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(PACK_WAIT, Duration::from_millis);
    let fresh = {
        let catalog = catalog.clone();
        move || Mover {
            catalog: catalog.clone(),
            vault: vault.clone(),
            library: library.clone(),
            pack_wait,
            waiting: None,
            unreachable: HashMap::new(),
            failed: Vec::new(),
        }
    };
    let mut mover = fresh();
    tokio::spawn(async move {
        // Taken before the first read, so no change is missed.
        let mut changes = catalog.changes();
        loop {
            let again = match snapshot(&catalog, device, mover.unreachable()) {
                Ok(snapshot) => {
                    let moves = plan(&snapshot);
                    let ran = tokio::task::spawn_blocking(move || {
                        let again = mover.run(&moves);
                        (mover, again)
                    })
                    .await;
                    match ran {
                        Ok((back, again)) => {
                            mover = back;
                            again
                        }
                        // A bug, not the Store: start over, after a wait so
                        // a bug that repeats does not spin.
                        Err(e) => {
                            eprintln!("fridrive-agent: the Mover failed, restarting it: {e}");
                            mover = fresh();
                            Some(RETRY)
                        }
                    }
                }
                Err(e) => {
                    eprintln!("fridrive-agent: cannot plan: {e}");
                    Some(RETRY)
                }
            };
            let again = [again, mover.back_in_reach()].into_iter().flatten().min();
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

fn snapshot(
    catalog: &Catalog,
    device: DeviceId,
    unreachable: Vec<StoreId>,
) -> fridrive_catalog::Result<Snapshot> {
    // Three reads, not one: a write between them makes the plan stale, and
    // that write wakes the Planner again. A move to a Store that is gone
    // fails, and a Copy recorded twice changes nothing.
    Ok(Snapshot {
        device,
        rule: catalog.read(LibraryRule)?,
        stores: catalog.read(Stores)?,
        placements: catalog.read(Placements)?,
        unreachable,
    })
}

struct Mover {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    /// The Library's id, which every Store's marker starts with.
    library: String,
    pack_wait: Duration,
    /// The pack being filled that a move is waiting for, and when it closes.
    waiting: Option<(u32, SystemTime)>,
    /// Stores that failed, and when.
    unreachable: HashMap<StoreId, Instant>,
    /// What else went wrong in the last run, so each problem is logged once.
    failed: Vec<String>,
}

/// Whether a move was done or has to wait.
enum Done {
    Yes,
    /// For the pack being filled, this much longer.
    Wait(Duration),
}

/// Why a move failed.
enum Failed {
    /// The Store failed; it is left out for a while.
    Store(String),
    Other(String),
}

impl Mover {
    /// Carries out `moves`, for at most about `BATCH`, and records each
    /// finished Copy. Returns when to plan again, if before the next change.
    fn run(&mut self, moves: &[Move]) -> Option<Duration> {
        let started = Instant::now();
        let mut again: Option<Duration> = None;
        let mut soon = |after: Duration| again = Some(again.map_or(after, |a| a.min(after)));
        let mut failed = Vec::new();
        let mut put = HashSet::new();
        let mut waits = false;
        for m in moves {
            if started.elapsed() >= BATCH {
                soon(Duration::ZERO);
                break;
            }
            if self.unreachable.contains_key(&m.to) {
                continue;
            }
            match self.carry_out(m, &mut put) {
                Ok(Done::Yes) => {}
                Ok(Done::Wait(wait)) => {
                    waits = true;
                    soon(wait);
                }
                Err(Failed::Store(e)) => {
                    eprintln!(
                        "fridrive-agent: cannot copy to Store {}, trying others: {e}",
                        m.to
                    );
                    self.unreachable.insert(m.to, Instant::now());
                    // Planned again at once, without it.
                    soon(Duration::ZERO);
                }
                Err(Failed::Other(e)) => {
                    let why = format!("cannot copy a Version to Store {}: {e}", m.to);
                    if !failed.contains(&why) {
                        failed.push(why);
                    }
                    soon(RETRY);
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

    /// The Stores left out of the plan for now.
    fn unreachable(&mut self) -> Vec<StoreId> {
        self.unreachable.retain(|_, at| at.elapsed() < RETRY);
        self.unreachable.keys().copied().collect()
    }

    /// When the first Store left out is planned for again.
    fn back_in_reach(&self) -> Option<Duration> {
        let since = self.unreachable.values().map(Instant::elapsed).max()?;
        Some(RETRY.saturating_sub(since))
    }

    /// Puts every pack `m`'s Version needs into its Store, then records the
    /// Copy. `put` lists the packs this run already put, by Store.
    fn carry_out(&mut self, m: &Move, put: &mut HashSet<(StoreId, u32)>) -> Result<Done, Failed> {
        let other = |e: &dyn std::fmt::Display| Failed::Other(e.to_string());
        let store = self.store(m.to).map_err(|e| other(&e))?;
        let version = self
            .catalog
            .read(Versions(m.file))
            .map_err(|e| other(&e))?
            .into_iter()
            .find(|v| v.version == m.version)
            .ok_or_else(|| other(&"the Catalog has no such Version"))?;
        let version: fridrive_vault::Version =
            serde_json::from_slice(&version.content).map_err(|e| other(&e))?;
        let packs = {
            let mut vault = lock(&self.vault);
            let packs = vault.packs(&version).map_err(|e| other(&e))?;
            if let Some(filling) = vault.filling().filter(|n| packs.contains(n)) {
                let closes = match self.waiting {
                    Some((n, closes)) if n == filling => closes,
                    _ => self.waiting.insert((filling, next_close(self.pack_wait))).1,
                };
                if let Ok(left) = closes.duration_since(SystemTime::now())
                    && !left.is_zero()
                {
                    return Ok(Done::Wait(left));
                }
                vault.close().map_err(|e| other(&e))?;
            }
            packs
        };
        for n in packs {
            if put.contains(&(m.to, n)) {
                continue;
            }
            // Not held while the Store writes, so the Vault takes new
            // Versions meanwhile.
            let pack = lock(&self.vault).pack(n).map_err(|e| other(&e))?;
            store.put(&pack).map_err(|e| Failed::Store(e.to_string()))?;
            put.insert((m.to, n));
        }
        let copy = Fact::CopyAdded {
            version: m.version,
            store: m.to,
        };
        tokio::runtime::Handle::current()
            .block_on(self.catalog.record(Origin::Automatic, vec![copy]))
            .map_err(|e| other(&e))?;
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

/// The next multiple of `every` since the Unix epoch: when the pack being
/// filled closes. Now, when `every` is zero.
fn next_close(every: Duration) -> SystemTime {
    let now = SystemTime::now();
    let every_ms = every.as_millis();
    if every_ms == 0 {
        return now;
    }
    let since = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let next = (since / every_ms + 1) * every_ms;
    UNIX_EPOCH + Duration::from_millis(next as u64)
}

fn lock(vault: &Mutex<Vault>) -> MutexGuard<'_, Vault> {
    vault.lock().unwrap_or_else(|p| p.into_inner())
}
