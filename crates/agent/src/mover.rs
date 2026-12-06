//! The Mover: carries out the Planner's moves, putting a Version's packs
//! from this Device's Vault into a Store and recording each finished Copy
//! in the Catalog.
//!
//! # Jobs, one worker per Store
//!
//! Every move is a Copy Job in the Catalog (ADR 0006), so what waits to be
//! put, and where, is a record that syncs and survives a restart, and
//! `fri status` shows it. The planning side reruns the Planner after every
//! change to the Catalog, and after a wait when a move could not be done
//! yet; each move that has no Job yet becomes one, and each Job of this
//! Device's Stores whose Version no longer needs it (it met the Rule, its
//! Store holds it already, or this Vault lost it) ends.
//!
//! Each Store this Device reaches has a worker of its own, which claims
//! that Store's Jobs one at a time, in the order they were wanted, with a
//! lease of `LEASE`, renewed between packs. So a slow Store, such as
//! Proton Drive, never holds up the others. A Job is safe to repeat:
//! putting a pack the Store already holds changes nothing, and a Copy is
//! recorded, ending its Job in the same write, only once every pack it
//! needs is in the Store. When the Agent is killed midway, the Job stays
//! claimed by this Device, which takes it up again at once when it starts;
//! the packs already there are not sent again.
//!
//! A Store that fails, such as a disk that is not connected, is left out
//! of the plan for `RETRY`, so its Versions get Jobs in the next Store at
//! once, and is shown failing in `fri status` (see `health`) until a put or
//! a check reaches it again; it is said in the log once when it fails and
//! once when it is back. Its Jobs wait, and its Copies keep counting
//! meanwhile; what it missed is put in once it is back, without anyone
//! asking, unless the Rule was met elsewhere first. When the Device wakes
//! from sleep (see `wake`), every Store is checked and tried again at once.
//!
//! A disk unplugged, full, or refusing writes (mounted read-only after a
//! cable fault) while nothing is written to it is found without waiting
//! for the next put or check: every `REACH` the Mover asks each disk
//! whether it could take a pack (`LocalDisk::usable`), which reads its
//! marker and what the system knows of its disk, and writes nothing. It is
//! asked too before the first check after the Mover starts or the Device
//! wakes, and when a put to a disk that is there fails. A Store found
//! unusable is left out until it is usable, and shown failing as if a put
//! had failed, saying the same whatever found it; only that question
//! clears it, so a check that still reads a disk that takes no writes, as
//! after a restart, never shows it fine for a while. Once it is usable
//! again it is checked at once, which clears it. The reads are made
//! between rounds, and only one that changed something starts a round, so
//! a quiet Library is not planned again for them. Proton Drive cannot be
//! asked without a call over the network, so it is found failing only when
//! a put or a check fails.
//!
//! A Store that holds a different pack under a name a Version needs is left
//! out for that Version alone, for `RETRY`, so it goes to the next Store.
//!
//! # Checking the Stores
//!
//! Every `CHECK`, and when the Agent starts, the Mover lists each Store
//! this Device reaches (besides its Vault), which tells whether it can be
//! used, and records every Copy there that lacks one of its packs as lost.
//! The Version is then short, so the Planner sends it back to a Store,
//! which puts the missing packs again. A
//! Store it cannot reach is not checked: an unplugged disk has lost
//! nothing. Each Version's pack names are found in the Vault once and
//! kept, so a check costs one listing per Store and no Vault lookups for
//! Versions already checked.
//!
//! A Version another Vault put in the Store, as one a Library recovered
//! on this Device holds there, counts as held when the packs that Vault's
//! map in the Store's Catalog Copies (see `catalog_copies`) places its
//! chunks in are all there, whatever this Vault holds of it.
//!
//! # Damaged packs
//!
//! A pack can also be damaged in place, such as one cut short by a power
//! cut on a disk without a journal. Each check looks at the packs this
//! Vault put in the Store that a Copy there needs:
//!
//! - their lengths, which the listing gives, against the Vault's, so a
//!   pack cut short or grown is found at the next check;
//! - and the bytes of one of them, in turn, hashed against the hash the
//!   Vault kept when it first gave that pack out (see
//!   [`fridrive_vault::Vault::given_hash`]), so damage that keeps the
//!   length is found within one check per such pack. The turn is kept in
//!   `checked-packs.json` beside the Library, so a restart does not start
//!   it over. Each check reads at most one pack from each Store, so a
//!   Store that is slow or costly to read (Proton) is never read whole.
//!
//! A damaged pack is deleted, so its Copies are recorded as lost as if it
//! had gone, and the Planner has it put again from the Vault. Only a pack
//! a recorded Copy needs is ever deleted: a Copy is recorded only once a
//! put found or left the very same bytes there, so anything else under
//! that name came after and is damage. A file under the name of a pack no
//! Copy in that Store needs, such as one that was there before the put
//! and made it meet `Differs`, is never touched.
//!
//! Nor is a Store's pack deleted unless the Vault's own is whole: it must
//! still have the hash it was first given out with, or, for a pack first
//! given out before the Vault kept hashes, every Version with a chunk in
//! it must read back from the Vault. Otherwise the Store's pack, damaged
//! or not, may be the only one left of some chunks, and it is kept.
//!
//! # The pack being filled
//!
//! A small Version shares the Vault's pack being filled with the Versions
//! saved after it, and only a closed pack is given to a Store (ADR 0005).
//! A move that needs that pack gets its Job once the pack is closed: the
//! Mover closes it at the next multiple of `PACK_WAIT` since the Unix epoch
//! after a move first needs it, on a schedule no save moves, so when a
//! pack closes says nothing about when a File in it was saved.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_catalog::{
    Catalog, DeviceId, Fact, JobId, JobKind, Jobs, Lease, LibraryRule, Origin, Placement,
    Placements, StoreId, StoreKind, StoreRecord, Stores, VersionById, VersionId, Versions,
};
use fridrive_planner::{Move, Snapshot, plan};
use fridrive_store::{LocalDisk, PackMap, PackName, Store, catalog_copies};
use fridrive_vault::Vault;
use tokio::sync::{Notify, watch};

use crate::health::Health;
use crate::reached::{Reached, marker};

/// The schedule the pack being filled is closed on.
/// `FRIDRIVE_PACK_WAIT_MS` overrides it; 0 closes it as soon as needed.
const PACK_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long a Store that failed is left out, and how long until moves
/// that failed for another reason are tried again.
/// `FRIDRIVE_RETRY_MS` overrides it.
const RETRY: Duration = Duration::from_secs(60);
/// How often the Stores are checked for lost Copies.
/// `FRIDRIVE_CHECK_MS` overrides it.
const CHECK: Duration = Duration::from_secs(10 * 60);
/// How often each disk is asked whether it could take a pack, to find one
/// unplugged, full or refusing writes while nothing is written to it: well
/// within a minute.
/// `FRIDRIVE_REACH_MS` overrides it.
const REACH: Duration = Duration::from_secs(30);
/// How long a worker holds a Job before another Device may claim it; it is
/// renewed between packs once half of it has passed.
const LEASE: Duration = Duration::from_secs(10 * 60);
/// Where the pack each Store's checks read last is kept, in the home.
const TURNS: &str = "checked-packs.json";

/// A duration in milliseconds from the environment variable `var`, or
/// `default`.
pub(crate) fn ms_from_env(var: &str, default: Duration) -> Duration {
    std::env::var(var)
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(default, Duration::from_millis)
}

/// Plans and carries out moves until the Agent stops, telling `health`
/// how each Store does, and trying every Store again when `woke` says the
/// Device woke from sleep. Keeps which pack each Store's checks read last
/// in `home`.
#[allow(clippy::too_many_arguments)]
pub fn start(
    home: &Path,
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    device: DeviceId,
    library: String,
    library_key: [u8; 32],
    health: Arc<Health>,
    mut woke: watch::Receiver<()>,
    mut stop: watch::Receiver<bool>,
) {
    let pack_wait = ms_from_env("FRIDRIVE_PACK_WAIT_MS", PACK_WAIT);
    let check_every = ms_from_env("FRIDRIVE_CHECK_MS", CHECK);
    let retry = ms_from_env("FRIDRIVE_RETRY_MS", RETRY);
    let reach_every = ms_from_env("FRIDRIVE_REACH_MS", REACH);
    let turns_path = home.join(TURNS);
    let shared = Arc::new(Shared {
        catalog: catalog.clone(),
        vault,
        device,
        library,
        health,
        retry,
        state: Mutex::new(State::default()),
        replan: Notify::new(),
        workers: Mutex::new(HashMap::new()),
        stop: stop.clone(),
    });
    let fresh = {
        let shared = shared.clone();
        move || Mover {
            shared: shared.clone(),
            library_key,
            pack_wait,
            check_every,
            reach_every,
            checked: None,
            reached_at: None,
            names_of: HashMap::new(),
            lens: HashMap::new(),
            turns: read_turns(&turns_path),
            turns_path: turns_path.clone(),
            waiting: None,
            failed: Vec::new(),
        }
    };
    let mut mover = fresh();
    tokio::spawn(async move {
        // Taken before the first read, so no change is missed.
        let mut changes = catalog.changes();
        loop {
            if *stop.borrow() {
                return;
            }
            // A Device that stopped writing records no Copy, so it puts none.
            if catalog.stopped().ok().flatten().is_some() {
                tokio::select! {
                    _ = changes.next() => continue,
                    _ = stop.changed() => return,
                }
            }
            let ran = tokio::task::spawn_blocking(move || {
                let again = mover.round();
                (mover, again)
            })
            .await;
            let again = match ran {
                Ok((back, again)) => {
                    mover = back;
                    again
                }
                // A bug, not the Store: start over after a wait. Catalog
                // writes are not waited for, so a bug that repeats does not
                // run at the rate of writes.
                Err(e) => {
                    eprintln!("fridrive-agent: the Mover failed, restarting it: {e}");
                    mover = fresh();
                    tokio::time::sleep(retry).await;
                    continue;
                }
            };
            let again = again.map(|after| tokio::time::Instant::now() + after);
            // Waits for the next round. The disks are asked whether they
            // are usable meanwhile, and a round follows only when an answer
            // changed something, so a quiet Library is not planned again
            // for them.
            loop {
                let wait = async {
                    match again {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                };
                let woken = async {
                    if woke.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                };
                let reach = tokio::time::sleep(due(mover.reached_at, mover.reach_every));
                // The task holds the Catalog, so it lasts as long as the Agent.
                tokio::select! {
                    _ = changes.next() => break,
                    _ = stop.changed() => return,
                    () = wait => break,
                    // A worker found its Store failing, or refusing a
                    // Version: planned again without it.
                    () = shared.replan.notified() => break,
                    () = woken => {
                        // Asked, checked and tried again now: a disk may
                        // have been plugged in, or a network come back,
                        // while asleep.
                        lock(&shared.state).unreachable.clear();
                        mover.reached_at = None;
                        mover.checked = None;
                        break;
                    }
                    () = reach => {
                        let ran = tokio::task::spawn_blocking(move || {
                            let changed = mover.reach();
                            (mover, changed)
                        })
                        .await;
                        match ran {
                            Ok((back, changed)) => {
                                mover = back;
                                if changed {
                                    break;
                                }
                            }
                            Err(e) => {
                                eprintln!("fridrive-agent: the Mover failed, restarting it: {e}");
                                mover = fresh();
                                tokio::time::sleep(retry).await;
                                break;
                            }
                        }
                    }
                }
            }
        }
    });
}

fn snapshot(
    catalog: &Catalog,
    device: DeviceId,
    unreachable: Vec<StoreId>,
    refused: Vec<(VersionId, StoreId)>,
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
        refused,
    })
}

/// What the planning side and the workers share.
struct Shared {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    /// This Device; only the Stores it reaches are filled and checked.
    device: DeviceId,
    /// The Library's id, which every Store's marker starts with.
    library: String,
    /// Where `fri status` learns how each Store does.
    health: Arc<Health>,
    retry: Duration,
    state: Mutex<State>,
    /// Wakes the planning side when a worker found its Store failing, or
    /// refusing a Version.
    replan: Notify,
    /// Each worker, by its Store, and how to wake it.
    workers: Mutex<HashMap<StoreId, watch::Sender<()>>>,
    stop: watch::Receiver<bool>,
}

#[derive(Default)]
struct State {
    /// Stores that failed, and when.
    unreachable: HashMap<StoreId, Instant>,
    /// Stores found unusable when asked every `REACH`, until they are
    /// usable again: only that clears their failure.
    unusable: HashSet<StoreId>,
    /// Stores that hold a different pack under a name a Version needs, and
    /// when that was found.
    refused: HashMap<(VersionId, StoreId), Instant>,
    /// How many times a check found packs gone from each Store, so its
    /// worker forgets which packs it put there.
    gone: HashMap<StoreId, u64>,
}

impl Shared {
    /// The Stores left out of the plan for now, and those left out for
    /// one Version. A Store found unusable stays out until it is usable,
    /// however long that takes and whatever wakes the Mover.
    fn left_out(&self) -> (Vec<StoreId>, Vec<(VersionId, StoreId)>) {
        let retry = self.retry;
        let mut state = lock(&self.state);
        state.unreachable.retain(|_, at| at.elapsed() < retry);
        state.refused.retain(|_, at| at.elapsed() < retry);
        (
            (state.unreachable.keys().chain(&state.unusable))
                .copied()
                .collect::<HashSet<_>>()
                .into_iter()
                .collect(),
            state.refused.keys().copied().collect(),
        )
    }

    /// How long until `store` is used again, if it is left out now.
    fn out_for(&self, store: StoreId) -> Option<Duration> {
        let state = lock(&self.state);
        if state.unusable.contains(&store) {
            return Some(self.retry);
        }
        let at = state.unreachable.get(&store)?;
        Some(self.retry.saturating_sub(at.elapsed())).filter(|left| !left.is_zero())
    }

    /// The Versions `store` is left out for.
    fn refused_in(&self, store: StoreId) -> HashSet<VersionId> {
        let retry = self.retry;
        let state = lock(&self.state);
        (state.refused.iter())
            .filter(|((_, s), at)| *s == store && at.elapsed() < retry)
            .map(|((version, _), _)| *version)
            .collect()
    }

    /// When the first Store left out is planned for again.
    fn back_in_reach(&self) -> Option<Duration> {
        let state = lock(&self.state);
        let since = (state.unreachable.values())
            .chain(state.refused.values())
            .map(Instant::elapsed)
            .max()?;
        Some(self.retry.saturating_sub(since))
    }

    /// `store` was used: it is planned for again, and `fri status` and the
    /// log say so if it had failed. A Store found unusable every `REACH`
    /// stays as it is until found usable: a check reads a disk that takes
    /// no writes as well as any other.
    fn reached(&self, store: StoreId) {
        let mut state = lock(&self.state);
        if state.unusable.contains(&store) {
            return;
        }
        state.unreachable.remove(&store);
        drop(state);
        if self.health.store_reached(store) {
            eprintln!("fridrive-agent: Store {store} can be used again");
        }
    }

    /// `store` failed: it is left out for a while, and `fri status` and,
    /// once, the log say why. A disk that is there but takes no writes is
    /// found unusable at once, and said so as the disks are asked every
    /// `REACH` would say it, so what `fri status` says of it does not
    /// change when they are next asked. Whether it is full is left to that
    /// question: a disk that just refused a large pack may not have given
    /// back its room yet, and would be shown full for a moment.
    fn store_failed(&self, id: StoreId, store: Option<&Reached>, why: &str) {
        let unusable = store
            .filter(|s| matches!(s, Reached::Disk(_)) && s.reach().is_ok())
            .and_then(|s| s.writable())
            .and_then(Result::err);
        match unusable {
            Some(e) => {
                lock(&self.state).unusable.insert(id);
                self.fails(id, &e.to_string());
            }
            None => self.fails(id, why),
        }
    }

    /// `store` is shown failing for `why`, and left out for a while.
    fn fails(&self, store: StoreId, why: &str) {
        lock(&self.state).unreachable.insert(store, Instant::now());
        if self.health.store_failed(store, why) {
            eprintln!("fridrive-agent: cannot use Store {store}, trying others: {why}");
        }
    }

    /// Packs may be gone from `store`: its worker puts each again rather
    /// than take it as there.
    fn lost_packs(&self, store: StoreId) {
        *lock(&self.state).gone.entry(store).or_default() += 1;
    }

    /// The Store `id`, as the Catalog last recorded it, if this Device
    /// reaches it.
    fn store(&self, id: StoreId) -> Result<Option<Reached>, String> {
        let stores = self.catalog.read(Stores).map_err(|e| e.to_string())?;
        Ok(stores
            .iter()
            .find(|s| s.store == id)
            .and_then(|record| Reached::of(&self.library, record, self.device)))
    }

    /// Makes sure each Store this Device reaches among `stores` has a
    /// worker, and wakes each.
    fn wake_workers(self: &Arc<Self>, stores: &[StoreRecord]) {
        let mut workers = lock(&self.workers);
        workers.retain(|_, wake| !wake.is_closed());
        for record in stores {
            if Reached::of(&self.library, record, self.device).is_none() {
                continue;
            }
            if let Some(wake) = workers.get(&record.store) {
                wake.send_replace(());
                continue;
            }
            let (wake, woken) = watch::channel(());
            let worker = Worker {
                shared: self.clone(),
                store: record.store,
                put: HashMap::new(),
                gone: 0,
                said: None,
                skipped: HashMap::new(),
            };
            tokio::runtime::Handle::current().spawn(work(worker, woken, self.stop.clone()));
            workers.insert(record.store, wake);
        }
    }
}

/// The planning side: checks the Stores, plans, and turns moves into Jobs.
struct Mover {
    shared: Arc<Shared>,
    /// Opens the Catalog Copies in the Stores.
    library_key: [u8; 32],
    pack_wait: Duration,
    check_every: Duration,
    reach_every: Duration,
    /// When the Stores were last checked; `None` until the first check.
    checked: Option<Instant>,
    /// When the disks were last asked whether they are usable; `None`
    /// until the first time.
    reached_at: Option<Instant>,
    /// The numbers and names of the packs each Version needs, as the Vault
    /// found them for a check. They never change: a Version's chunks stay in the packs
    /// they were written to, and a Vault made again comes with a new Mover.
    names_of: HashMap<VersionId, Vec<(u32, String)>>,
    /// The lengths of the Vault's closed packs, by number; a closed pack
    /// never changes.
    lens: HashMap<u32, u64>,
    /// The name of the pack each Store's checks read last, by Store.
    turns: HashMap<String, String>,
    turns_path: PathBuf,
    /// The pack being filled that a move is waiting for, and when it
    /// closes. Kept until that pack closes, so no round puts its close off.
    /// An `Instant`, so a wall clock set back does not hold it open.
    waiting: Option<(u32, Instant)>,
    /// What else went wrong in the last round, so each problem is logged once.
    failed: Vec<String>,
}

impl Mover {
    /// Checks the Stores when due, then plans, records the Jobs the plan
    /// needs and wakes the workers. Returns when to plan again, if before
    /// the next change.
    fn round(&mut self) -> Option<Duration> {
        // Asked before the first check, so a Store `fri status` still shows
        // failing from before a restart is not shown fine by the check
        // that reads it.
        if self.reached_at.is_none() {
            self.reach();
        }
        if self.check_due().is_zero() {
            self.check();
        }
        let (unreachable, refused) = self.shared.left_out();
        let again = match snapshot(
            &self.shared.catalog,
            self.shared.device,
            unreachable,
            refused,
        ) {
            Ok(snapshot) => {
                let again = self.want(&snapshot, &plan(&snapshot));
                self.shared.wake_workers(&snapshot.stores);
                again
            }
            Err(e) => {
                eprintln!("fridrive-agent: cannot plan: {e}");
                Some(self.shared.retry)
            }
        };
        [again, self.shared.back_in_reach(), Some(self.check_due())]
            .into_iter()
            .flatten()
            .min()
    }

    /// Records a Job for each of `moves` that has none, once the packs it
    /// needs are closed, and ends each Job of this Device's Stores that no
    /// Version needs any more. Returns when to look again, if before the
    /// next change: when the pack a move waits for closes.
    fn want(&mut self, snapshot: &Snapshot, moves: &[Move]) -> Option<Duration> {
        let mut again: Option<Duration> = None;
        let mut failed = Vec::new();
        let jobs = match self.shared.catalog.read(Jobs) {
            Ok(jobs) => jobs,
            Err(e) => {
                eprintln!("fridrive-agent: cannot read the Jobs: {e}");
                return Some(self.shared.retry);
            }
        };
        let mine: HashSet<StoreId> = (snapshot.stores.iter())
            .filter(|s| Reached::of(&self.shared.library, s, self.shared.device).is_some())
            .map(|s| s.store)
            .collect();
        let open: HashMap<(VersionId, StoreId), JobId> = (jobs.iter())
            .filter_map(|j| match j.kind {
                JobKind::Copy { version, store } if mine.contains(&store) => {
                    Some(((version, store), j.job))
                }
                _ => None,
            })
            .collect();
        let mut facts = Vec::new();
        for m in moves {
            if open.contains_key(&(m.version, m.to)) {
                continue;
            }
            match self.closed(m) {
                Ok(None) => facts.push(Fact::JobWanted {
                    job: JobId::new(),
                    kind: JobKind::Copy {
                        version: m.version,
                        store: m.to,
                    },
                }),
                Ok(Some(wait)) => again = Some(again.map_or(wait, |a| a.min(wait))),
                Err(e) => {
                    let why = format!("cannot copy a Version to Store {}: {e}", m.to);
                    if !failed.contains(&why) {
                        failed.push(why);
                    }
                    again = Some(self.shared.retry);
                }
            }
        }
        let vault = (snapshot.stores.iter()).find(
            |s| matches!(s.kind, StoreKind::Vault { device, .. } if device == self.shared.device),
        );
        let placements: HashMap<VersionId, &Placement> = (snapshot.placements.iter())
            .map(|p| (p.version, p))
            .collect();
        for (&(version, store), &job) in &open {
            let needed = match (snapshot.rule, vault, placements.get(&version)) {
                (Some(rule), Some(vault), Some(p)) => {
                    p.stores.contains(&vault.store)
                        && !p.stores.contains(&store)
                        && rule.missing(p, &snapshot.stores) > 0
                }
                _ => false,
            };
            if !needed {
                facts.push(Fact::JobEnded { job });
            }
        }
        if !facts.is_empty() {
            let recorded = tokio::runtime::Handle::current()
                .block_on(self.shared.catalog.record(Origin::Automatic, facts));
            if let Err(e) = recorded {
                failed.push(format!("cannot record the Copy Jobs: {e}"));
                again = Some(self.shared.retry);
            }
        }
        for why in failed.iter().filter(|why| !self.failed.contains(why)) {
            eprintln!("fridrive-agent: {why}");
        }
        self.failed = failed;
        again
    }

    /// Closes the Vault's pack being filled when `m`'s Version needs it and
    /// its time has come. Returns how much longer it stays open, if it does.
    fn closed(&mut self, m: &Move) -> Result<Option<Duration>, String> {
        let versions = self
            .shared
            .catalog
            .read(Versions(m.file))
            .map_err(|e| e.to_string())?;
        let version = vault_version(&versions, m.version)?;
        let mut vault = lock(&self.shared.vault);
        let packs = vault.packs(&version).map_err(|e| e.to_string())?;
        if let Some(filling) = vault.filling().filter(|n| packs.contains(n)) {
            let closes = match self.waiting {
                Some((n, closes)) if n == filling => closes,
                _ => self.waiting.insert((filling, next_close(self.pack_wait))).1,
            };
            let left = closes.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                return Ok(Some(left));
            }
            vault.close().map_err(|e| e.to_string())?;
            self.waiting = None;
        }
        Ok(None)
    }

    /// How long until the Stores are due to be checked; zero when they are.
    fn check_due(&self) -> Duration {
        due(self.checked, self.check_every)
    }

    /// Asks each disk this Device reaches whether it could take a pack:
    /// one that could not is failing; one that can again after that is due
    /// to be checked now. Returns whether the Mover has to plan again: a Store
    /// is newly left out, or due to be checked.
    fn reach(&mut self) -> bool {
        self.reached_at = Some(Instant::now());
        let stores = match self.shared.catalog.read(Stores) {
            Ok(stores) => stores,
            Err(e) => {
                eprintln!("fridrive-agent: cannot reach the Stores: {e}");
                return false;
            }
        };
        lock(&self.shared.state)
            .unusable
            .retain(|id| stores.iter().any(|s| s.store == *id));
        let mut changed = false;
        for record in stores {
            let Some(store) = Reached::of(&self.shared.library, &record, self.shared.device) else {
                continue;
            };
            let Some(usable) = store.usable() else {
                continue;
            };
            match usable {
                Ok(()) => {
                    if lock(&self.shared.state).unusable.remove(&record.store) {
                        self.checked = None;
                        changed = true;
                    }
                }
                Err(e) => {
                    let mut state = lock(&self.shared.state);
                    state.unusable.insert(record.store);
                    changed |= !state.unreachable.contains_key(&record.store);
                    drop(state);
                    self.shared.fails(record.store, &e.to_string());
                }
            }
        }
        changed
    }

    /// Records as lost every Copy in a Store this Device reaches that lacks
    /// one of its packs.
    fn check(&mut self) {
        self.checked = Some(Instant::now());
        let lost = match self.lost() {
            Ok(lost) => lost,
            Err(e) => {
                eprintln!("fridrive-agent: cannot check the Stores: {e}");
                return;
            }
        };
        if lost.is_empty() {
            return;
        }
        for fact in &lost {
            if let Fact::CopyLost { version, store } = fact {
                eprintln!(
                    "fridrive-agent: Store {store} lost a pack of Version {version}; \
                     copying it again"
                );
                self.shared.lost_packs(*store);
            }
        }
        let recorded = tokio::runtime::Handle::current()
            .block_on(self.shared.catalog.record(Origin::Automatic, lost));
        if let Err(e) = recorded {
            eprintln!("fridrive-agent: cannot record lost Copies: {e}");
        }
    }

    /// The Copies in this Device's reachable Stores that lack a pack.
    fn lost(&mut self) -> Result<Vec<Fact>, String> {
        let catalog = self.shared.catalog.clone();
        let placements = catalog.read(Placements).map_err(|e| e.to_string())?;
        let mut lost = Vec::new();
        let stores = catalog.read(Stores).map_err(|e| e.to_string())?;
        'stores: for record in stores.iter().cloned() {
            let Some(store) = Reached::of(&self.shared.library, &record, self.shared.device) else {
                continue;
            };
            // Not reachable, such as a disk not connected: not checked.
            let held = match store.list() {
                Ok(held) => held,
                Err(e) => {
                    self.shared
                        .store_failed(record.store, Some(&store), &e.to_string());
                    continue;
                }
            };
            self.shared.reached(record.store);
            let copies: Vec<&Placement> = placements
                .iter()
                .filter(|p| p.stores.contains(&record.store))
                .collect();
            if copies.is_empty() {
                continue;
            }
            let mut held: HashMap<&str, u64> =
                held.iter().map(|l| (l.name.as_str(), l.len)).collect();
            // The Versions whose Copies here are recorded lost already.
            let mut lost_versions = HashSet::new();
            // This Vault's packs held here that a Copy here needs, with
            // those Copies.
            let mut needed: BTreeMap<String, (u32, Vec<&Placement>)> = BTreeMap::new();
            for &copy in &copies {
                let names = self.pack_names(copy).map(<[_]>::to_vec);
                for (n, name) in names.unwrap_or_default() {
                    if held.contains_key(name.as_str()) {
                        needed.entry(name).or_insert((n, Vec::new())).1.push(copy);
                    }
                }
            }
            let damaged = match self.damaged(record.store, &store, &needed, &held) {
                Ok(damaged) => damaged,
                Err(e) => {
                    self.shared.store_failed(record.store, Some(&store), &e);
                    continue;
                }
            };
            for name in &damaged {
                let n = needed[name].0;
                if let Err(e) = self.vault_whole(n, &placements) {
                    eprintln!(
                        "fridrive-agent: pack {name} in Store {} differs from this Device's, \
                         but this Device's is damaged, so the Store's is kept: {e}",
                        record.store
                    );
                    continue;
                }
                eprintln!(
                    "fridrive-agent: Store {} holds pack {name} damaged; putting it again",
                    record.store
                );
                let deleted = PackName::new(name.as_str())
                    .map_err(|e| e.to_string())
                    .and_then(|n| store.delete(&n).map_err(|e| e.to_string()));
                if let Err(e) = deleted {
                    self.shared.store_failed(record.store, Some(&store), &e);
                    // The rest of the Store is not checked now.
                    continue 'stores;
                }
                held.remove(name.as_str());
                // Its Copies are lost now, whatever the names check below
                // can tell.
                for copy in &needed[name].1 {
                    if lost_versions.insert(copy.version) {
                        lost.push(Fact::CopyLost {
                            version: copy.version,
                            store: record.store,
                        });
                    }
                }
            }
            let held: HashSet<&str> = held.into_keys().collect();
            // The maps of the Vaults whose Catalog Copies the Store holds,
            // read once it is needed. When any of them cannot be read, the
            // Store is not checked this time: a Copy another Vault wrote
            // there cannot be told from one that lost its packs. A Copy read
            // without its last changes (`left_out`) still counts as read:
            // its map then lacks only chunks placed since, so at worst a
            // Copy held through them is recorded lost and put again.
            let mut maps: Option<Vec<PackMap>> = None;
            let mut lost_here = Vec::new();
            let mut unreadable = false;
            for copy in copies {
                // A Version this Vault does not hold cannot be checked, nor
                // copied again, from this Device.
                let Some(names) = self.pack_names(copy) else {
                    continue;
                };
                if lost_versions.contains(&copy.version)
                    || names.iter().all(|(_, name)| held.contains(name.as_str()))
                {
                    continue;
                }
                if maps.is_none() {
                    match catalog_copies(&store, &self.library_key) {
                        Ok(found) if found.passed_over.is_empty() => {
                            maps = Some(found.copies.into_iter().map(|c| c.map).collect());
                        }
                        _ => {
                            unreadable = true;
                            break;
                        }
                    }
                }
                let maps = maps.as_deref().unwrap_or_default();
                let versions = catalog
                    .read(Versions(copy.file))
                    .map_err(|e| e.to_string())?;
                let another = vault_version(&versions, copy.version).is_ok_and(|version| {
                    fridrive_vault::mapped_into(&version, maps, |name| held.contains(name))
                });
                if !another {
                    lost_here.push(Fact::CopyLost {
                        version: copy.version,
                        store: record.store,
                    });
                }
            }
            if !unreadable {
                lost.extend(lost_here);
            }
        }
        self.keep_turns(&stores);
        Ok(lost)
    }

    /// Keeps where each Store's turn is, for the Stores there still are,
    /// replacing what was kept whole.
    fn keep_turns(&mut self, stores: &[StoreRecord]) {
        let ids: HashSet<String> = stores.iter().map(|s| s.store.to_string()).collect();
        self.turns.retain(|id, _| ids.contains(id));
        let Ok(json) = serde_json::to_vec(&self.turns) else {
            return;
        };
        let partial = self.turns_path.with_extension("partial");
        let written = std::fs::write(&partial, json)
            .and_then(|()| std::fs::rename(&partial, &self.turns_path));
        if written.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
    }

    /// Whether the Vault's own pack `n` is whole, so a Store's pack that
    /// differs from it can be replaced by it: it still has the hash it was
    /// first given out with. A pack first given out before the Vault kept
    /// hashes is whole when every chunk in it decrypts, as part of a
    /// Version the Catalog knows; one that is part of none cannot be
    /// checked, so the pack is not taken as whole.
    fn vault_whole(&mut self, n: u32, placements: &[Placement]) -> Result<(), String> {
        let vault = self.shared.vault.clone();
        let given = lock(&vault).given_hash(n).map_err(|e| e.to_string())?;
        if given.is_none() {
            let mut checked = HashSet::new();
            for placement in placements {
                let needs = self
                    .pack_names(placement)
                    .is_some_and(|names| names.iter().any(|&(m, _)| m == n));
                if !needs {
                    continue;
                }
                let versions = (self.shared.catalog.read(Versions(placement.file)))
                    .map_err(|e| e.to_string())?;
                let version = vault_version(&versions, placement.version)?;
                // The Vault is let go between Versions, so saves go on.
                let ids = lock(&vault)
                    .check_in_pack(n, &version)
                    .map_err(|e| e.to_string())?;
                checked.extend(ids);
            }
            let ids = lock(&vault).chunks_in(n).map_err(|e| e.to_string())?;
            if ids.iter().any(|id| !checked.contains(id)) {
                return Err(format!(
                    "pack {n} holds a chunk of no Version known, which cannot be checked"
                ));
            }
        }
        // Refused when it no longer has the hash it was first given out
        // with; kept now when it had none.
        lock(&vault).pack(n).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Which of `needed`, this Vault's packs held in the Store `id` that
    /// its Copies need, differ there from what the Store was given: each
    /// whose length differs from the Vault's, and the next in turn when its
    /// hash differs. Fails only when the Store does.
    fn damaged(
        &mut self,
        id: StoreId,
        store: &Reached,
        needed: &BTreeMap<String, (u32, Vec<&Placement>)>,
        held: &HashMap<&str, u64>,
    ) -> Result<Vec<String>, String> {
        let mut damaged = Vec::new();
        for (name, &(n, _)) in needed {
            let Some(len) = self.pack_len(n) else {
                continue;
            };
            if held.get(name.as_str()) != Some(&len) {
                damaged.push(name.clone());
            }
        }
        // The next pack after the one read last, by name, starting over
        // past the last.
        let key = id.to_string();
        let after = self.turns.get(&key).cloned().unwrap_or_default();
        let next = (needed.range::<String, _>((Bound::Excluded(&after), Bound::Unbounded)))
            .chain(needed.iter())
            .find(|(name, _)| !damaged.contains(name));
        let Some((name, (n, _))) = next else {
            return Ok(damaged);
        };
        self.turns.insert(key, name.clone());
        let pack_name = PackName::new(name.as_str()).map_err(|e| e.to_string())?;
        let Some(bytes) = store.get(&pack_name).map_err(|e| e.to_string())? else {
            // Gone meanwhile: the names check finds it.
            return Ok(damaged);
        };
        // The hash the Store was given, kept by the Vault; read from the
        // Vault's pack only when it was first given out before hashes were.
        let vault = &self.shared.vault;
        let given = match lock(vault).given_hash(*n) {
            Ok(Some(given)) => Ok(given),
            Ok(None) => lock(vault).pack(*n).map(|pack| pack.hash()),
            Err(e) => Err(e),
        };
        match given {
            Ok(given) if *blake3::hash(&bytes).as_bytes() != given => damaged.push(name.clone()),
            Ok(_) => {}
            Err(e) => eprintln!("fridrive-agent: cannot check pack {name}: {e}"),
        }
        Ok(damaged)
    }

    /// The length of the Vault's closed pack `n`, found once.
    fn pack_len(&mut self, n: u32) -> Option<u64> {
        if !self.lens.contains_key(&n) {
            let len = lock(&self.shared.vault).pack_len(n).ok()?;
            self.lens.insert(n, len);
        }
        self.lens.get(&n).copied()
    }

    /// The numbers and names of the packs `copy`'s Version needs, found in
    /// the Vault once per Version; `None` when the Vault cannot tell.
    fn pack_names(&mut self, copy: &Placement) -> Option<&[(u32, String)]> {
        if !self.names_of.contains_key(&copy.version) {
            let versions = self.shared.catalog.read(Versions(copy.file)).ok()?;
            let version = vault_version(&versions, copy.version).ok()?;
            let vault = lock(&self.shared.vault);
            let names = (vault.packs(&version).ok()?.into_iter())
                .map(|n| (n, vault.pack_name(n)))
                .collect();
            self.names_of.insert(copy.version, names);
        }
        self.names_of.get(&copy.version).map(Vec::as_slice)
    }
}

/// What a worker does next.
enum Next {
    /// Claim the next Job now.
    Again,
    /// Wait to be woken: no Job is free.
    Idle,
    /// Wait to be woken, or this long.
    After(Duration),
    /// This Device no longer reaches the Store.
    Gone,
}

/// Why a Job was not done.
enum Failed {
    /// The Store failed; it is left out for a while.
    Store(String),
    /// The Store holds a different pack under a name the Version needs; it
    /// is left out for that Version for a while.
    Differs(String),
    /// Another Device claimed the Job, or it ended.
    Lost,
    Other(String),
}

/// Carries out the Copy Jobs of one Store, one at a time.
struct Worker {
    shared: Arc<Shared>,
    store: StoreId,
    /// The packs this worker put in its Store, and their names, so a pack
    /// several Versions share is put once. Forgotten when the Store fails
    /// or a check finds packs gone from it.
    put: HashMap<u32, PackName>,
    /// `State::gone` for this Store when `put` was last trusted.
    gone: u64,
    /// The last problem logged, so each is logged once.
    said: Option<String>,
    /// Jobs that failed for another reason than the Store, and when, so
    /// the others go first until `RETRY` has passed.
    skipped: HashMap<JobId, Instant>,
}

/// Runs `worker` until the Agent stops or this Device no longer reaches
/// its Store; `woken` says there may be Jobs.
async fn work(mut worker: Worker, mut woken: watch::Receiver<()>, mut stop: watch::Receiver<bool>) {
    loop {
        if *stop.borrow() {
            return;
        }
        woken.borrow_and_update();
        let ran = tokio::task::spawn_blocking(move || {
            let next = worker.step();
            (worker, next)
        })
        .await;
        let wait = match ran {
            Ok((back, next)) => {
                worker = back;
                match next {
                    Next::Again => continue,
                    Next::Idle => None,
                    Next::After(after) => Some(after),
                    Next::Gone => return,
                }
            }
            // A bug, not the Store: the planning side starts another.
            Err(e) => {
                eprintln!("fridrive-agent: a Store's worker failed: {e}");
                return;
            }
        };
        let wait = async {
            match wait {
                Some(after) => tokio::time::sleep(after).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = woken.changed() => {}
            _ = stop.changed() => return,
            () = wait => {}
        }
    }
}

impl Worker {
    /// Claims this Store's next Job and carries it out.
    fn step(&mut self) -> Next {
        let shared = self.shared.clone();
        let store = match shared.store(self.store) {
            Ok(Some(store)) => store,
            Ok(None) => return Next::Gone,
            Err(e) => {
                self.say(format!("cannot read Store {}: {e}", self.store));
                return Next::After(shared.retry);
            }
        };
        if let Some(wait) = shared.out_for(self.store) {
            return Next::After(wait);
        }
        let gone = lock(&shared.state).gone.get(&self.store).copied();
        if gone.unwrap_or(0) != self.gone {
            self.put.clear();
            self.gone = gone.unwrap_or(0);
        }
        let refused = shared.refused_in(self.store);
        self.skipped.retain(|_, at| at.elapsed() < shared.retry);
        let pick = |job: &fridrive_catalog::Job| {
            matches!(job.kind, JobKind::Copy { version, store }
                if store == self.store && !refused.contains(&version))
                && !self.skipped.contains_key(&job.job)
        };
        let claimed = tokio::runtime::Handle::current().block_on(shared.catalog.claim(pick, LEASE));
        let lease = match claimed {
            Ok(Some(lease)) => lease,
            Ok(None) if self.skipped.is_empty() => return Next::Idle,
            Ok(None) => return Next::After(shared.retry),
            Err(e) => {
                self.say(format!("cannot claim a Job for Store {}: {e}", self.store));
                return Next::After(shared.retry);
            }
        };
        let JobKind::Copy { version, .. } = lease.job.kind;
        match self.carry_out(&store, lease) {
            Ok(()) => {
                shared.reached(self.store);
                self.said = None;
                Next::Again
            }
            Err(Failed::Lost) => Next::Again,
            Err(Failed::Store(e)) => {
                self.put.clear();
                shared.store_failed(self.store, Some(&store), &e);
                shared.replan.notify_one();
                Next::After(shared.retry)
            }
            Err(Failed::Differs(e)) => {
                eprintln!(
                    "fridrive-agent: Store {} holds a different pack for Version {version}, \
                     trying others: {e}",
                    self.store
                );
                lock(&shared.state)
                    .refused
                    .insert((version, self.store), Instant::now());
                shared.replan.notify_one();
                Next::Again
            }
            Err(Failed::Other(e)) => {
                self.say(format!(
                    "cannot copy a Version to Store {}: {e}",
                    self.store
                ));
                self.skipped.insert(lease.job.job, Instant::now());
                Next::Again
            }
        }
    }

    /// Logs `why`, unless it was the last thing logged.
    fn say(&mut self, why: String) {
        if self.said.as_ref() != Some(&why) {
            eprintln!("fridrive-agent: {why}");
            self.said = Some(why);
        }
    }

    /// Puts every pack the Job's Version needs into `store`, renewing the
    /// lease as it goes, then records the Copy and ends the Job.
    fn carry_out(&mut self, store: &Reached, mut lease: Lease) -> Result<(), Failed> {
        let other = |e: &dyn std::fmt::Display| Failed::Other(e.to_string());
        let catalog = self.shared.catalog.clone();
        let JobKind::Copy { version, store: to } = lease.job.kind;
        let recorded = (catalog.read(VersionById(version)))
            .map_err(|e| other(&e))?
            .ok_or_else(|| other(&"the Catalog has no such Version"))?;
        let stored: fridrive_vault::Version =
            serde_json::from_slice(&recorded.content).map_err(|e| other(&e))?;
        let packs = {
            let mut vault = lock(&self.shared.vault);
            let packs = vault.packs(&stored).map_err(|e| other(&e))?;
            // Closed before its Job was wanted; a Vault taken back to an
            // older state, as from a backup, may have it open again.
            if vault.filling().is_some_and(|n| packs.contains(&n)) {
                vault.close().map_err(|e| other(&e))?;
            }
            packs
        };
        let handle = tokio::runtime::Handle::current();
        let mut packs: VecDeque<u32> = packs.into();
        while let Some(n) = packs.pop_front() {
            if self.put.contains_key(&n) {
                continue;
            }
            if lease.until_ms.saturating_sub(now_ms()) < (LEASE / 2).as_millis() as u64 {
                let renewed = handle
                    .block_on(catalog.renew(&mut lease, LEASE))
                    .map_err(|e| other(&e))?;
                if !renewed {
                    return Err(Failed::Lost);
                }
            }
            // Not held while the Store writes, so the Vault takes new
            // Versions meanwhile.
            let pack = lock(&self.shared.vault).pack(n).map_err(|e| other(&e))?;
            store.put(&pack).map_err(|e| match e {
                fridrive_store::Error::Differs(_) => Failed::Differs(e.to_string()),
                e => Failed::Store(e.to_string()),
            })?;
            let name = PackName::of(&pack).map_err(|e| other(&e))?;
            self.put.insert(n, name);
        }
        let copy = Fact::CopyAdded { version, store: to };
        handle
            .block_on(catalog.finish(lease, vec![copy]))
            .map_err(|e| other(&e))?;
        Ok(())
    }
}

/// How long until something done every `every`, last done `at`, is due
/// again; zero when it is, or was never done.
fn due(at: Option<Instant>, every: Duration) -> Duration {
    at.map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed()))
}

/// The local-disk Store `id` of `library`, in the folder `path`.
pub(crate) fn local_disk(library: &str, id: StoreId, path: PathBuf) -> LocalDisk {
    LocalDisk::open(path, &marker(library, id))
}

/// What the Vault needs to find the packs of `version`, one of `versions`.
fn vault_version(
    versions: &[fridrive_catalog::Version],
    version: VersionId,
) -> Result<fridrive_vault::Version, String> {
    let recorded = versions
        .iter()
        .find(|v| v.version == version)
        .ok_or("the Catalog has no such Version")?;
    serde_json::from_slice(&recorded.content).map_err(|e| e.to_string())
}

/// The pack each Store's checks read last, as kept at `path`; none when
/// it cannot be read, so the turn starts over.
fn read_turns(path: &Path) -> HashMap<String, String> {
    std::fs::read(path)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

/// The next multiple of `every` since the Unix epoch: when the pack being
/// filled closes. Now, when `every` is zero. Never more than `every` away,
/// whatever the wall clock says.
pub(crate) fn next_close(every: Duration) -> Instant {
    let every_ms = every.as_millis();
    if every_ms == 0 {
        return Instant::now();
    }
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let left = every_ms - since % every_ms;
    Instant::now() + Duration::from_millis(left as u64)
}

/// Milliseconds since the Unix epoch, as the Catalog's clock gives them.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}
