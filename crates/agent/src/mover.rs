//! The Mover: carries out the Planner's moves, putting a Version's packs
//! from this Device's Vault into a Store and recording each finished Copy
//! in the Catalog.
//!
//! The Planner reruns after every change to the Catalog, after each batch
//! of moves (`BATCH`, checked between packs, so a large Version is copied
//! over several batches), so a new Version or a changed Rule is taken up
//! while a long job runs, and after a wait when a move could not be done
//! yet. A
//! Copy is recorded only once every pack it needs is in the Store, and
//! putting a pack the Store already holds changes nothing: when the Agent
//! is killed mid-copy, nothing is recorded that is not there, and the next
//! run puts what is missing and records the Copy.
//!
//! A Store that fails, such as a disk that is not connected, is left out
//! of the plan for `RETRY`, so its moves go to the next Store at once, and
//! is shown failing in `fri status` (see `health`) until a put or a check
//! reaches it again; it is said in the log once when it fails and once
//! when it is back. Its Copies keep counting meanwhile, and what it missed
//! is put in once it is back, without anyone asking. When the Device wakes
//! from sleep (see `wake`), every Store is checked and tried again at once.
//!
//! A disk unplugged, full, or refusing writes (mounted read-only after a
//! cable fault) while nothing is written to it is found without waiting
//! for the next put or check: every `REACH` the Mover asks each Store
//! whether it could take a pack (`LocalDisk::usable`), which reads its
//! marker and what the system knows of its disk, and writes nothing. It is
//! asked too before the first check after the Mover starts or the Device
//! wakes, and when a put to a Store that is there fails. A Store found unusable is left out
//! until it is usable, and shown failing as if a put had failed, saying
//! the same whatever found it; only that question clears it, so a check
//! that still reads a disk that takes no writes, as after a restart, never
//! shows it fine for a while. Once it is usable again it is checked at
//! once, which clears it.
//! The reads are made between rounds, and only one that changed something
//! starts a round, so a quiet Library is not planned again for them.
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

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_catalog::{
    Catalog, DeviceId, Fact, LibraryRule, Origin, Placement, Placements, StoreId, StoreKind,
    Stores, VersionId, Versions,
};
use fridrive_planner::{Move, Snapshot, plan};
use fridrive_store::{LocalDisk, PackMap, PackName, Store, catalog_copies};
use fridrive_vault::Vault;
use tokio::sync::watch;

use crate::health::Health;

/// The schedule the pack being filled is closed on.
/// `FRIDRIVE_PACK_WAIT_MS` overrides it; 0 closes it as soon as needed.
const PACK_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long a Store that failed is left out, and how long until moves
/// that failed for another reason are tried again.
/// `FRIDRIVE_RETRY_MS` overrides it.
const RETRY: Duration = Duration::from_secs(60);
/// How long one batch of moves runs before the Planner looks again.
const BATCH: Duration = Duration::from_secs(10);
/// How often the Stores are checked for lost Copies.
/// `FRIDRIVE_CHECK_MS` overrides it.
const CHECK: Duration = Duration::from_secs(10 * 60);
/// How often each Store is asked whether it could take a pack, to find a
/// disk unplugged, full or refusing writes while nothing is written to
/// it: well within a minute.
/// `FRIDRIVE_REACH_MS` overrides it.
const REACH: Duration = Duration::from_secs(30);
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
    let fresh = {
        let catalog = catalog.clone();
        move || Mover {
            catalog: catalog.clone(),
            vault: vault.clone(),
            device,
            library: library.clone(),
            library_key,
            health: health.clone(),
            pack_wait,
            check_every,
            retry,
            reach_every,
            checked: None,
            reached_at: None,
            unusable: HashSet::new(),
            names_of: HashMap::new(),
            lens: HashMap::new(),
            turns: read_turns(&turns_path),
            turns_path: turns_path.clone(),
            waiting: None,
            put: HashMap::new(),
            carried: HashMap::new(),
            cut_short: false,
            unreachable: HashMap::new(),
            refused: HashMap::new(),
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
            // Waits for the next round. The Stores are asked whether they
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
                    () = woken => {
                        // Asked, checked and tried again now: a disk may
                        // have been plugged in, or a network come back,
                        // while asleep.
                        mover.unreachable.clear();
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

struct Mover {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    /// This Device; only the Stores it reaches are checked.
    device: DeviceId,
    /// The Library's id, which every Store's marker starts with.
    library: String,
    /// Opens the Catalog Copies in the Stores.
    library_key: [u8; 32],
    /// Where `fri status` learns how each Store does.
    health: Arc<Health>,
    pack_wait: Duration,
    check_every: Duration,
    retry: Duration,
    reach_every: Duration,
    /// When the Stores were last checked; `None` until the first check.
    checked: Option<Instant>,
    /// When the Stores were last asked whether they are usable; `None`
    /// until the first time.
    reached_at: Option<Instant>,
    /// Stores found unusable when asked every `REACH`, until they are
    /// usable again: only that clears their failure.
    unusable: HashSet<StoreId>,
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
    /// closes. Kept until that pack closes, so no run puts its close off.
    /// An `Instant`, so a wall clock set back does not hold it open.
    waiting: Option<(u32, Instant)>,
    /// The packs this run put to each Store, and their names.
    put: HashMap<(StoreId, u32), PackName>,
    /// What the last run put, when it was cut short part-way through a
    /// Version, so this run goes on from there instead of comparing each
    /// pack put already. The Store is listed before a Copy counts on them,
    /// as it may have moved or lost them since.
    carried: HashMap<(StoreId, u32), PackName>,
    /// Whether the last run stopped part-way through a Version.
    cut_short: bool,
    /// Stores that failed, and when.
    unreachable: HashMap<StoreId, Instant>,
    /// Stores that hold a different pack under a name a Version needs, and
    /// when that was found.
    refused: HashMap<(VersionId, StoreId), Instant>,
    /// What else went wrong in the last run, so each problem is logged once.
    failed: Vec<String>,
}

/// Whether a move was done or has to wait.
enum Done {
    Yes,
    /// For the pack being filled, this much longer.
    Wait(Duration),
    /// The batch ran out part-way through the Version's packs.
    CutShort,
}

/// Why a move failed.
enum Failed {
    /// The Store failed; it is left out for a while.
    Store(String),
    /// The Store holds a different pack under a name the Version needs; it
    /// is left out for that Version for a while.
    Differs(String),
    Other(String),
}

impl Mover {
    /// Checks the Stores when due, then plans and carries out one batch of
    /// moves. Returns when to plan again, if before the next change.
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
        let (unreachable, refused) = self.left_out();
        let again = match snapshot(&self.catalog, self.device, unreachable, refused) {
            Ok(snapshot) => self.run(&plan(&snapshot)),
            Err(e) => {
                eprintln!("fridrive-agent: cannot plan: {e}");
                Some(self.retry)
            }
        };
        [again, self.back_in_reach(), Some(self.check_due())]
            .into_iter()
            .flatten()
            .min()
    }

    /// Carries out `moves`, for at most about `BATCH`, and records each
    /// finished Copy. Returns when to plan again, if before the next change.
    fn run(&mut self, moves: &[Move]) -> Option<Duration> {
        let ends = Instant::now() + BATCH;
        let mut again: Option<Duration> = None;
        let mut soon = |after: Duration| again = Some(again.map_or(after, |a| a.min(after)));
        let mut failed = Vec::new();
        let put = std::mem::take(&mut self.put);
        self.carried = if self.cut_short { put } else { HashMap::new() };
        self.cut_short = false;
        for m in moves {
            if Instant::now() >= ends {
                soon(Duration::ZERO);
                break;
            }
            if self.unreachable.contains_key(&m.to) || self.refused.contains_key(&(m.version, m.to))
            {
                continue;
            }
            match self.carry_out(m, ends) {
                Ok(Done::Yes) => self.reached(m.to),
                Ok(Done::Wait(wait)) => soon(wait),
                Ok(Done::CutShort) => {
                    self.reached(m.to);
                    self.cut_short = true;
                    soon(Duration::ZERO);
                    break;
                }
                Err(Failed::Store(e)) => {
                    self.store_failed(m.to, &e);
                    // Planned again at once, without it.
                    soon(Duration::ZERO);
                }
                Err(Failed::Differs(e)) => {
                    eprintln!(
                        "fridrive-agent: Store {} holds a different pack for Version {}, \
                         trying others: {e}",
                        m.to, m.version
                    );
                    self.refused.insert((m.version, m.to), Instant::now());
                    soon(Duration::ZERO);
                }
                Err(Failed::Other(e)) => {
                    let why = format!("cannot copy a Version to Store {}: {e}", m.to);
                    if !failed.contains(&why) {
                        failed.push(why);
                    }
                    soon(self.retry);
                }
            }
        }
        for why in failed.iter().filter(|why| !self.failed.contains(why)) {
            eprintln!("fridrive-agent: {why}");
        }
        self.failed = failed;
        again
    }

    /// The Stores left out of the plan for now, and those left out for
    /// one Version. A Store found unusable stays out until it is usable,
    /// however long that takes and whatever wakes the Mover.
    fn left_out(&mut self) -> (Vec<StoreId>, Vec<(VersionId, StoreId)>) {
        let retry = self.retry;
        self.unreachable.retain(|_, at| at.elapsed() < retry);
        self.refused.retain(|_, at| at.elapsed() < retry);
        (
            (self.unreachable.keys().chain(&self.unusable))
                .copied()
                .collect::<HashSet<_>>()
                .into_iter()
                .collect(),
            self.refused.keys().copied().collect(),
        )
    }

    /// When the first Store left out is planned for again.
    fn back_in_reach(&self) -> Option<Duration> {
        let since = (self.unreachable.values())
            .chain(self.refused.values())
            .map(Instant::elapsed)
            .max()?;
        Some(self.retry.saturating_sub(since))
    }

    /// `store` was used: it is planned for again, and `fri status` and the
    /// log say so if it had failed. A Store found unusable every `REACH`
    /// stays as it is until found usable: a check reads a disk that takes
    /// no writes as well as any other.
    fn reached(&mut self, store: StoreId) {
        if self.unusable.contains(&store) {
            return;
        }
        self.unreachable.remove(&store);
        if self.health.store_reached(store) {
            eprintln!("fridrive-agent: Store {store} can be used again");
        }
    }

    /// `store` failed: it is left out for a while, and `fri status` and,
    /// once, the log say why. A Store that is there but takes no writes is
    /// found unusable at once, and said so as the Stores are asked every
    /// `REACH` would say it, so what `fri status` says of it does not
    /// change when they are next asked. Whether it is full is left to that
    /// question: a disk that just refused a large pack may not have given
    /// back its room yet, and would be shown full for a moment.
    fn store_failed(&mut self, store: StoreId, why: &str) {
        let disk = self.store(store).ok();
        let unusable = disk
            .filter(|d| d.reach().is_ok())
            .and_then(|d| d.writable().err());
        match unusable {
            Some(e) => {
                self.unusable.insert(store);
                self.fails(store, &e.to_string());
            }
            None => self.fails(store, why),
        }
    }

    /// `store` is shown failing for `why`, and left out for a while.
    fn fails(&mut self, store: StoreId, why: &str) {
        self.unreachable.insert(store, Instant::now());
        if self.health.store_failed(store, why) {
            eprintln!("fridrive-agent: cannot use Store {store}, trying others: {why}");
        }
    }

    /// Puts every pack `m`'s Version needs into its Store, then records the
    /// Copy; stops part-way once `ends` has passed.
    fn carry_out(&mut self, m: &Move, ends: Instant) -> Result<Done, Failed> {
        let other = |e: &dyn std::fmt::Display| Failed::Other(e.to_string());
        let store = self.store(m.to).map_err(|e| other(&e))?;
        let versions = self.catalog.read(Versions(m.file)).map_err(|e| other(&e))?;
        let version = vault_version(&versions, m.version).map_err(|e| other(&e))?;
        let packs = {
            let mut vault = lock(&self.vault);
            let packs = vault.packs(&version).map_err(|e| other(&e))?;
            if let Some(filling) = vault.filling().filter(|n| packs.contains(n)) {
                let closes = match self.waiting {
                    Some((n, closes)) if n == filling => closes,
                    _ => self.waiting.insert((filling, next_close(self.pack_wait))).1,
                };
                let left = closes.saturating_duration_since(Instant::now());
                if !left.is_zero() {
                    return Ok(Done::Wait(left));
                }
                vault.close().map_err(|e| other(&e))?;
                self.waiting = None;
            }
            packs
        };
        let mut remembered = Vec::new();
        let mut packs: VecDeque<u32> = packs.into();
        loop {
            while let Some(n) = packs.pop_front() {
                if self.put.contains_key(&(m.to, n)) {
                    continue;
                }
                if let Some(name) = self.carried.remove(&(m.to, n)) {
                    remembered.push((n, name));
                    continue;
                }
                if Instant::now() >= ends {
                    // Kept for the next run, with what this one put.
                    self.put
                        .extend(remembered.drain(..).map(|(n, name)| ((m.to, n), name)));
                    return Ok(Done::CutShort);
                }
                // Not held while the Store writes, so the Vault takes new
                // Versions meanwhile.
                let pack = lock(&self.vault).pack(n).map_err(|e| other(&e))?;
                store.put(&pack).map_err(|e| match e {
                    fridrive_store::Error::Differs(_) => Failed::Differs(e.to_string()),
                    fridrive_store::Error::Failed(why) => Failed::Store(why),
                })?;
                let name = PackName::of(&pack).map_err(|e| other(&e))?;
                self.put.insert((m.to, n), name);
            }
            if remembered.is_empty() {
                break;
            }
            // What an earlier run put must still be there: the Store may
            // have moved, or lost packs, since.
            let held: HashSet<PackName> = store
                .list()
                .map_err(|e| Failed::Store(e.to_string()))?
                .into_iter()
                .map(|l| l.name)
                .collect();
            for (n, name) in remembered.drain(..) {
                if held.contains(&name) {
                    self.put.insert((m.to, n), name);
                } else {
                    packs.push_back(n);
                }
            }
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

    /// How long until the Stores are due to be checked; zero when they are.
    fn check_due(&self) -> Duration {
        due(self.checked, self.check_every)
    }

    /// Asks each Store this Device reaches whether it could take a pack:
    /// one that could not is failing; one that can again after that is due
    /// to be checked now. Returns whether the Mover has to plan again: a Store
    /// is newly left out, or due to be checked.
    fn reach(&mut self) -> bool {
        self.reached_at = Some(Instant::now());
        let stores = match self.catalog.read(Stores) {
            Ok(stores) => stores,
            Err(e) => {
                eprintln!("fridrive-agent: cannot reach the Stores: {e}");
                return false;
            }
        };
        self.unusable
            .retain(|id| stores.iter().any(|s| s.store == *id));
        let mut changed = false;
        for record in stores {
            let StoreKind::LocalDisk { device, path } = record.kind else {
                continue;
            };
            if device != self.device {
                continue;
            }
            match local_disk(&self.library, record.store, path).usable() {
                Ok(()) => {
                    if self.unusable.remove(&record.store) {
                        self.checked = None;
                        changed = true;
                    }
                }
                Err(e) => {
                    self.unusable.insert(record.store);
                    changed |= !self.unreachable.contains_key(&record.store);
                    self.fails(record.store, &e.to_string());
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
            }
        }
        let recorded = tokio::runtime::Handle::current()
            .block_on(self.catalog.record(Origin::Automatic, lost));
        if let Err(e) = recorded {
            eprintln!("fridrive-agent: cannot record lost Copies: {e}");
        }
    }

    /// The Copies in this Device's reachable Stores that lack a pack.
    fn lost(&mut self) -> Result<Vec<Fact>, String> {
        let placements = self.catalog.read(Placements).map_err(|e| e.to_string())?;
        let mut lost = Vec::new();
        let stores = self.catalog.read(Stores).map_err(|e| e.to_string())?;
        'stores: for record in stores.iter().cloned() {
            if !matches!(record.kind, StoreKind::LocalDisk { device, .. } if device == self.device)
            {
                continue;
            }
            let Ok(store) = self.store(record.store) else {
                continue;
            };
            // Not reachable, such as a disk not connected: not checked.
            let held = match store.list() {
                Ok(held) => held,
                Err(e) => {
                    self.store_failed(record.store, &e.to_string());
                    continue;
                }
            };
            self.reached(record.store);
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
                    self.store_failed(record.store, &e);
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
                    self.store_failed(record.store, &e);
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
                let versions = self
                    .catalog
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
    fn keep_turns(&mut self, stores: &[fridrive_catalog::StoreRecord]) {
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
        let given = lock(&self.vault).given_hash(n).map_err(|e| e.to_string())?;
        if given.is_none() {
            let mut checked = HashSet::new();
            for placement in placements {
                let needs = self
                    .pack_names(placement)
                    .is_some_and(|names| names.iter().any(|&(m, _)| m == n));
                if !needs {
                    continue;
                }
                let versions =
                    (self.catalog.read(Versions(placement.file))).map_err(|e| e.to_string())?;
                let version = vault_version(&versions, placement.version)?;
                // The Vault is let go between Versions, so saves go on.
                let ids = lock(&self.vault)
                    .check_in_pack(n, &version)
                    .map_err(|e| e.to_string())?;
                checked.extend(ids);
            }
            let ids = lock(&self.vault).chunks_in(n).map_err(|e| e.to_string())?;
            if ids.iter().any(|id| !checked.contains(id)) {
                return Err(format!(
                    "pack {n} holds a chunk of no Version known, which cannot be checked"
                ));
            }
        }
        // Refused when it no longer has the hash it was first given out
        // with; kept now when it had none.
        lock(&self.vault).pack(n).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Which of `needed`, this Vault's packs held in the Store `id` that
    /// its Copies need, differ there from what the Store was given: each
    /// whose length differs from the Vault's, and the next in turn when its
    /// hash differs. Fails only when the Store does.
    fn damaged(
        &mut self,
        id: StoreId,
        store: &LocalDisk,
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
        let given = match lock(&self.vault).given_hash(*n) {
            Ok(Some(given)) => Ok(given),
            Ok(None) => lock(&self.vault).pack(*n).map(|pack| pack.hash()),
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
            let len = lock(&self.vault).pack_len(n).ok()?;
            self.lens.insert(n, len);
        }
        self.lens.get(&n).copied()
    }

    /// The numbers and names of the packs `copy`'s Version needs, found in
    /// the Vault once per Version; `None` when the Vault cannot tell.
    fn pack_names(&mut self, copy: &Placement) -> Option<&[(u32, String)]> {
        if !self.names_of.contains_key(&copy.version) {
            let versions = self.catalog.read(Versions(copy.file)).ok()?;
            let version = vault_version(&versions, copy.version).ok()?;
            let vault = lock(&self.vault);
            let names = (vault.packs(&version).ok()?.into_iter())
                .map(|n| (n, vault.pack_name(n)))
                .collect();
            self.names_of.insert(copy.version, names);
        }
        self.names_of.get(&copy.version).map(Vec::as_slice)
    }

    /// The Store `id`, as the Catalog last recorded it.
    fn store(&self, id: StoreId) -> Result<LocalDisk, String> {
        let stores = self.catalog.read(Stores).map_err(|e| e.to_string())?;
        let record = stores
            .into_iter()
            .find(|s| s.store == id)
            .ok_or("the Catalog has no such Store")?;
        match record.kind {
            StoreKind::LocalDisk { path, .. } => Ok(local_disk(&self.library, id, path)),
            StoreKind::Vault { .. } => Err("a Vault is only filled by its own Device".into()),
        }
    }
}

/// How long until something done every `every`, last done `at`, is due
/// again; zero when it is, or was never done.
fn due(at: Option<Instant>, every: Duration) -> Duration {
    at.map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed()))
}

/// The local-disk Store `id` of `library`, in the folder `path`.
pub(crate) fn local_disk(library: &str, id: StoreId, path: std::path::PathBuf) -> LocalDisk {
    LocalDisk::open(path, &format!("{library} {id}"))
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

fn lock(vault: &Mutex<Vault>) -> MutexGuard<'_, Vault> {
    vault.lock().unwrap_or_else(|p| p.into_inner())
}
