//! How long the Vault holds whole the Versions this Device let go of in it
//! (ADR 0022, #406).
//!
//! A release is right by what this Device knew. Another may meanwhile remove
//! the Device, or retire the Store, whose Copies it counted on, and count on
//! the Copy released: neither heard of the other. So the Vault holds a Version
//! let go whole until each other Device was heard to hold its release, and
//! this one holds all that Device had recorded by then ([`Holding::over`]).
//! What any of these records after that, it records knowing the Copy is gone.
//! Until then the Copy is recorded again once the Rule needs it after all
//! ([`held_again`]).
//!
//! A Device that may never come back is waited for no longer than `HOLD`, and
//! then until this Agent ran for `LAST_CHANCE`, so one that was off or asleep
//! since hears of the others first.
//!
//! One that may not know of a release this Vault holds no longer counts on no
//! Copy another Vault keeps only as a last resort, neither when it tells what a
//! removal or a retirement costs nor when it releases one itself
//! (`doubtful::HeardOf`): one that heard nothing for half of `HOLD`, one that
//! holds changes of that Vault's Device back, and one that joined after and
//! still takes the Catalog.
//!
//! What is held gives way, the longest held first, to a Version that needs the
//! room to pass through into a Store the Rule lacks a Copy in ([`Room`]).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    DeviceId, Devices, Fact, Heads, Job, JobId, JobKind, KeptInVaults, LastHeard, LibraryRule,
    LostIn, Placements, Removed, StoreId, Stores, VersionById, VersionId, View,
};
use fridrive_planner::{Snapshot, lacks, needed_again};
use fridrive_vault::Boot;

use crate::doubtful::{HeardOf, lost_stores};
use crate::forget::ThisDevice;

/// How long at most a Version let go is held whole for a Device not heard of,
/// from its release. `FRIDRIVE_HOLD_MS` overrides it.
const HOLD: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How long the Agent runs on, the Device awake, once `HOLD` was found over,
/// before it is: a few syncs, and short enough for a Device never on for long
/// at a time, as this starts anew with the Agent and after each sleep.
const LAST_CHANCE: Duration = Duration::from_secs(10 * 60);

/// How much further the clock that runs on while the Device sleeps may move
/// than the one that does not, before it counts as having slept.
const NOT_ASLEEP: Duration = Duration::from_secs(5);

pub(crate) fn hold() -> Duration {
    crate::mover::ms_from_env("FRIDRIVE_HOLD_MS", HOLD)
}

/// The Versions let go that the Vault holds whole still.
pub(crate) struct Holding {
    hold: Duration,
    /// The newest change of this Device when each was first seen gone here, so
    /// one no older than its release. Not kept: after a restart, what the
    /// others must be heard to hold is only newer.
    since: HashMap<VersionId, Heads>,
    last_chance: Duration,
    /// Since when `hold` was found over for each, the Device awake: by a clock
    /// that stands still while it sleeps, and by one that runs on.
    over: HashMap<VersionId, (Instant, Boot)>,
    /// Those the Vault could not forget when it last tried.
    not_freed: HashSet<VersionId>,
}

/// What [`Holding::over`] found.
pub(crate) struct Over {
    /// The Versions the Vault need not hold whole any more.
    pub done: HashSet<VersionId>,
    /// Whether some wait for a Device to be heard of.
    pub waiting: bool,
}

/// The room on the Vault's disk that `version` lacks to pass through it into
/// `store`, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Room {
    pub version: VersionId,
    pub store: StoreId,
    pub short: u64,
}

impl Holding {
    pub fn new(hold: Duration) -> Holding {
        Holding {
            hold,
            since: HashMap::new(),
            last_chance: LAST_CHANCE.min(hold),
            over: HashMap::new(),
            not_freed: HashSet::new(),
        }
    }

    /// The Vault tried to forget `tried`, and could not read a pack that
    /// `unread` of them are in: none of those makes room.
    pub fn tried(
        &mut self,
        tried: &HashSet<VersionId>,
        unread: impl IntoIterator<Item = VersionId>,
    ) {
        self.not_freed.retain(|version| !tried.contains(version));
        self.not_freed.extend(unread);
    }

    /// Those of `let_go` the Vault need not hold any more: held here again, or
    /// gone from here with no Device left that may have counted on it, and not
    /// needed by all that is known now; and those that give way to `room`.
    /// `home` is where the Library is kept.
    pub fn over(
        &mut self,
        here: &ThisDevice,
        home: &Path,
        heard_of: &HeardOf,
        let_go: &HashSet<VersionId>,
        room: Option<Room>,
    ) -> Result<Over, String> {
        let gone = (here.catalog.read(LostIn {
            store: here.vault_store,
            versions: let_go.iter().copied().collect(),
        }))
        .map_err(fail)?;
        self.since.retain(|version, _| gone.contains_key(version));
        self.over.retain(|version, _| gone.contains_key(version));
        self.not_freed.retain(|version| gone.contains_key(version));
        let mut done: HashSet<VersionId> = (let_go.iter().copied())
            .filter(|version| !gone.contains_key(version))
            .collect();
        if gone.is_empty() {
            let waiting = false;
            return Ok(Over { done, waiting });
        }
        // Read after `gone`, so it names each release or a change after it.
        let newest = here.catalog.heads(Some(here.device)).map_err(fail)?;
        let heard = heard(here)?;
        let now = (here.now)();
        let mut may_go = HashSet::new();
        for (version, lost_ms) in &gone {
            let since = self.since.entry(*version).or_insert(newest.clone());
            let heard = (heard.as_ref()).is_some_and(|all| all.iter().all(|h| h.include(since)));
            let long = now.saturating_sub(*lost_ms) >= self.hold.as_millis() as u64;
            // Not, or no more, as after a clock that was ahead for a while:
            // should it be again, that starts anew.
            if !long {
                self.over.remove(version);
            }
            if heard || (long && self.last_chance_over(*version, (here.boot)())) {
                may_go.insert(*version);
            }
        }
        let waiting = may_go.len() < gone.len();
        if !may_go.is_empty() || room.is_some() {
            // Told from what is known after the others were heard, so nothing
            // they recorded before they held the release is missed.
            let now = (here.catalog)
                .look(|view| as_recorded(view, here.device, home, heard_of))
                .map_err(fail)?;
            let needed = needed_again(&now, &gone.keys().copied().collect());
            may_go.retain(|version| !needed.contains(version));
            if let Some(room) = room.filter(|room| lacks(&now, room.version, room.store)) {
                let mut held: Vec<(u64, VersionId)> = (gone.iter())
                    .filter(|(version, _)| !may_go.contains(version) && !needed.contains(version))
                    .filter(|(version, _)| !self.not_freed.contains(version))
                    .map(|(version, lost_ms)| (*lost_ms, *version))
                    .collect();
                held.sort_by_key(|(lost_ms, version)| (*lost_ms, version.0));
                let held = held.into_iter().map(|(_, version)| version).collect();
                let going = may_go.difference(&self.not_freed).copied().collect();
                may_go.extend(gives_way(here, room.short, &going, held)?);
            }
        }
        done.extend(may_go);
        Ok(Over { done, waiting })
    }

    /// Whether this Agent ran for `last_chance` on end since `hold` was found
    /// over for `version`, the Device not asleep since; `boot` is now.
    fn last_chance_over(&mut self, version: VersionId, boot: Boot) -> bool {
        let (awake, since) =
            (self.over.entry(version)).or_insert_with(|| (Instant::now(), boot.clone()));
        let on_end = awake.elapsed() + NOT_ASLEEP;
        if u128::from(boot.ms.saturating_sub(since.ms)) > on_end.as_millis() {
            (*awake, *since) = (Instant::now(), boot);
        }
        awake.elapsed() >= self.last_chance
    }
}

/// Those of `held`, in their order, whose space, with that of `going`, makes
/// up for the `short` bytes, as far as their sizes tell; none if all of them
/// would not.
fn gives_way(
    here: &ThisDevice,
    short: u64,
    going: &HashSet<VersionId>,
    held: Vec<VersionId>,
) -> Result<Vec<VersionId>, String> {
    let size = |version: &VersionId| -> Result<u64, String> {
        let recorded = here.catalog.read(VersionById(*version)).map_err(fail)?;
        Ok(recorded.map_or(0, |recorded| recorded.size))
    };
    let mut free: u64 = 0;
    for version in going {
        free = free.saturating_add(size(version)?);
    }
    let mut gives = Vec::new();
    for version in held {
        if free >= short {
            break;
        }
        free = free.saturating_add(size(&version)?);
        gives.push(version);
    }
    Ok(if free >= short { gives } else { Vec::new() })
}

/// What each other Device in the Library held at its last sync round, this
/// Catalog holding all of it; `None` while one was not heard so. Told of one
/// moment, so a Device one of them approved by then is among them.
fn heard(here: &ThisDevice) -> Result<Option<Vec<Heads>>, String> {
    let all = here.catalog.look(|view| {
        let mut all = Vec::new();
        for device in view.read(Devices)? {
            if device == here.device {
                continue;
            }
            match here.peers.last_round(device) {
                Some((_, Some(heads))) if view.holds_heads(&heads)? => all.push(heads),
                _ => return Ok(None),
            }
        }
        Ok(Some(all))
    });
    all.map_err(fail)
}

/// The Facts that record the Copy of `version` in `vault`, this Device's, held
/// again as a last resort, given the open `jobs`: as the Job that keeps one
/// does, so it is released once it is not needed. `now_ms` is the time.
pub(crate) fn held_again(
    version: VersionId,
    vault: StoreId,
    jobs: &[Job],
    now_ms: u64,
) -> Vec<Fact> {
    let kind = JobKind::Copy {
        version,
        store: vault,
    };
    let mut open: Vec<JobId> = (jobs.iter())
        .filter(|job| job.kind == kind)
        .map(|job| job.job)
        .collect();
    let mut facts = Vec::new();
    if open.is_empty() {
        let job = JobId::new();
        facts.push(Fact::JobWanted { job, kind });
        open.push(job);
    }
    facts.push(Fact::JobClaimed {
        job: open[0],
        until_ms: now_ms,
    });
    facts.push(Fact::CopyAdded {
        version,
        store: vault,
    });
    facts.extend(open.into_iter().map(|job| Fact::JobEnded { job }));
    facts
}

/// The Library as the Catalog records it in `view`, to tell which Copies in
/// the Vault of `device` the Rule needs. `home` is where the Library is kept.
pub(crate) fn as_recorded(
    view: &View,
    device: DeviceId,
    home: &Path,
    heard_of: &HeardOf,
) -> fridrive_catalog::Result<Snapshot> {
    let stores = view.read(Stores)?;
    Ok(Snapshot {
        device,
        rule: view.read(LibraryRule)?,
        placements: view.read(Placements)?,
        unreachable: Vec::new(),
        refused: HashSet::new(),
        removed: view.read(Removed)?,
        passed_over: Vec::new(),
        stuck: HashSet::new(),
        kept: view.read(KeptInVaults)?.into_iter().collect(),
        doubted: lost_stores(home, device, &stores, &view.read(Devices)?),
        silent: heard_of.silent_vaults(device, &view.read(LastHeard)?, &stores),
        stores,
    })
}

fn fail(e: fridrive_catalog::Error) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use fridrive_catalog::{
        Catalog, Clock, Db, DeviceKey, FileId, Frontier, Jobs, LastSent, LibraryId, LostByAnother,
        Origin, OutOfReach, StoreKind, Waiting,
    };
    use fridrive_planner::released;
    use fridrive_vault::Vault;

    use super::*;
    use crate::forget::Peers;
    use crate::takeover;

    const DAY: u64 = 24 * 60 * 60 * 1000;

    #[derive(Clone)]
    struct Time(Arc<AtomicU64>);

    impl Clock for Time {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// What each Device held at the last round this one asked of it.
    #[derive(Default)]
    struct Heard(HashMap<DeviceId, Heads>);

    impl Peers for Heard {
        fn last_round(&self, device: DeviceId) -> Option<(Frontier, Option<Heads>)> {
            let heads = self.0.get(&device)?.clone();
            Some((Frontier::default(), Some(heads)))
        }

        fn heard(&self) -> Option<Vec<DeviceId>> {
            None
        }
    }

    /// One Device: its Catalog, what its Vault and its disk truly hold, and what
    /// its Agent knows.
    struct Dev {
        id: DeviceId,
        catalog: Catalog,
        vault: StoreId,
        disk: StoreId,
        in_vault: HashSet<VersionId>,
        on_disk: HashSet<VersionId>,
        let_go: HashSet<VersionId>,
        holding: Holding,
        heard: Heard,
        /// When a sync with each other one last ended level, as `Health` keeps.
        synced: BTreeMap<DeviceId, u64>,
        /// The Device it joined through, until a sync with that ends level: it
        /// syncs with no other meanwhile, as `Links` has it.
        through: Option<usize>,
        /// Recovered, and approved by none yet.
        alone: bool,
        /// Where its takeover is kept, if it was recovered.
        home: PathBuf,
    }

    /// A Library of four Devices at first, each with its Vault and a disk, and
    /// the last removal or retirement, by the changes its Device held then.
    struct Library {
        devs: Vec<Dev>,
        time: Time,
        /// For how long the Devices slept, in ms.
        slept: u64,
        /// How long what is let go is held: `HOLD`, or none, as before #406.
        hold: Duration,
        last_chance: Duration,
        /// No Device joins, is recovered, restarts or lacks room, and no days go
        /// by.
        plain: bool,
        step: Option<Heads>,
        /// How many Versions were saved.
        saved: usize,
        /// Who counted, in what it did, on last-resort Copies in whose Vault,
        /// and by when the two are to sync: past that, ADR 0022 covers nothing.
        counted: Vec<(usize, usize, u64)>,
        /// What each sent each other one in its last batches.
        sent: HashMap<(usize, usize), LastSent>,
        /// The Versions given up for room before the others were heard.
        gave_way: HashSet<VersionId>,
        /// Asked for by every Device alike, and never looked into.
        any_vault: Mutex<Vault>,
        dir: tempfile::TempDir,
    }

    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n
        }
    }

    fn rule(min_copies: u32) -> Fact {
        Fact::RuleSet {
            min_copies,
            media: 1,
            offsite: 0,
        }
    }

    impl Library {
        async fn new(hold: Duration) -> Library {
            let dir = tempfile::tempdir().unwrap();
            let any_vault = Mutex::new(Vault::open(dir.path(), &[5; 32]).unwrap());
            let mut library = Library {
                devs: Vec::new(),
                time: Time(Arc::new(AtomicU64::new(1_800_000_000_000))),
                slept: 0,
                hold,
                last_chance: LAST_CHANCE.min(hold),
                plain: false,
                step: None,
                saved: 0,
                counted: Vec::new(),
                sent: HashMap::new(),
                gave_way: HashSet::new(),
                any_vault,
                dir,
            };
            for _ in 0..4 {
                library.made();
            }
            let all = (library.devs.iter())
                .map(|d| Fact::DeviceApproved { device: d.id })
                .collect();
            library.record(0, all).await;
            let first = library.devs[0].id;
            for d in 1..4 {
                (library.record(d, vec![Fact::DeviceApproved { device: first }])).await;
                library.sync(d, 0).await;
            }
            for d in 0..4 {
                library.has_stores(d).await;
            }
            library.settle(false).await;
            library
        }

        /// A Device with an empty Catalog.
        fn made(&mut self) -> usize {
            let n = self.devs.len();
            let key = DeviceKey::from_bytes(&[n as u8 + 1; 32]);
            let home = self.dir.path().join(format!("home {n}"));
            std::fs::create_dir(&home).unwrap();
            let id = key.device();
            let clock = Arc::new(self.time.clone());
            self.devs.push(Dev {
                id,
                catalog: Catalog::open(Db::Memory, LibraryId([4; 16]), key, clock).unwrap(),
                vault: StoreId::new(),
                disk: StoreId::new(),
                in_vault: HashSet::new(),
                on_disk: HashSet::new(),
                let_go: HashSet::new(),
                holding: self.holding(),
                heard: Heard::default(),
                synced: BTreeMap::new(),
                through: None,
                alone: false,
                home,
            });
            n
        }

        fn holding(&self) -> Holding {
            let mut holding = Holding::new(self.hold);
            holding.last_chance = self.last_chance;
            holding
        }

        async fn has_stores(&self, d: usize) {
            let dev = &self.devs[d];
            let vault = StoreKind::Vault {
                device: dev.id,
                vault: [d as u8; 16],
            };
            let disk = StoreKind::LocalDisk {
                device: dev.id,
                path: PathBuf::from(format!("/media/{d}")),
            };
            let facts = [(dev.vault, vault), (dev.disk, disk)]
                .map(|(store, kind)| Fact::StoreAdded { store, kind });
            self.record(d, facts.to_vec()).await;
        }

        async fn record(&self, d: usize, facts: Vec<Fact>) {
            self.time.0.fetch_add(1, Ordering::SeqCst);
            let catalog = &self.devs[d].catalog;
            catalog.record(Origin::User, facts).await.unwrap();
        }

        /// A File saved on `d`, kept as a last resort in the Vaults of `kept`.
        async fn save(&mut self, d: usize, kept: &[usize]) {
            let (file, version) = (FileId::new(), VersionId::new());
            let path = PathBuf::from(format!("/{file}"));
            let facts = vec![
                Fact::FileAdded {
                    file,
                    path: path.clone(),
                },
                Fact::VersionAdded {
                    file,
                    version,
                    path,
                    content: b"{}".to_vec(),
                    size: 1,
                    modified_ms: 1,
                },
                Fact::CopyAdded {
                    version,
                    store: self.devs[d].vault,
                },
            ];
            self.record(d, facts).await;
            self.devs[d].in_vault.insert(version);
            self.saved += 1;
            for &k in kept {
                self.sync(k, d).await;
                self.hold(k, version).await;
            }
        }

        /// `d` keeps `version` as a last resort, which its Vault holds now.
        async fn hold(&mut self, d: usize, version: VersionId) {
            let dev = &mut self.devs[d];
            dev.in_vault.insert(version);
            let jobs = dev.catalog.read(Jobs).unwrap();
            let facts = held_again(version, dev.vault, &jobs, self.time.now_ms());
            self.record(d, facts).await;
        }

        /// Whether `d` runs as a Device of the Library.
        fn current(&self, d: usize) -> bool {
            !self.devs[d].alone && self.devs[d].catalog.stopped().unwrap().is_none()
        }

        /// Whether `d` and `e` sync: `d` asks none it takes as removed, and
        /// neither holds off the other, as while it joins.
        fn reach(&self, d: usize, e: usize) -> bool {
            let knows = |d: usize, e: usize| {
                let devices = self.devs[d].catalog.read(Devices).unwrap();
                devices.contains(&self.devs[e].id)
            };
            let removed = |d: usize, e: usize| {
                let removed = self.devs[d].catalog.read(Removed).unwrap();
                removed.contains(&self.devs[e].id)
            };
            // Joined through one that is gone, it lapses.
            let open = |d: usize, e: usize| {
                (self.devs[d].through).is_none_or(|by| by == e || !knows(d, by))
            };
            d != e
                && self.current(d)
                && !self.devs[e].alone
                && knows(d, e)
                && (knows(e, d) || removed(e, d))
                && open(d, e)
                && open(e, d)
        }

        /// Whether some Device `d` counts as in the Library does not sync with it,
        /// as one that took in that no approval of `d` counts any more.
        fn apart(&self, d: usize) -> bool {
            let devices = self.devs[d].catalog.read(Devices).unwrap();
            let mut others = (0..self.devs.len()).filter(|&e| e != d);
            others.any(|e| devices.contains(&self.devs[e].id) && !self.reach(d, e))
        }

        /// `d` syncs with `e` until level, as `Links::sync` does.
        async fn sync(&mut self, d: usize, e: usize) {
            for pair in [(d, e), (e, d)] {
                self.sent.remove(&pair);
            }
            while self.reach(d, e) && self.round_with(d, e, usize::MAX, None).await {}
        }

        /// One round `d` asks of `e`, as `Links::sync_round` does it: what each
        /// sends, at most `max` bytes, is chosen before it takes the other's
        /// in; between, `e` removes the Device given, if any. Returns whether
        /// either sent something the other lacked: if not, they are level.
        async fn round_with(
            &mut self,
            d: usize,
            e: usize,
            max: usize,
            removes: Option<usize>,
        ) -> bool {
            let (asking, asked) = (&self.devs[d].catalog, &self.devs[e].catalog);
            let (has, lacks) = (asking.frontier().unwrap(), asked.frontier().unwrap());
            let sent = self.sent.entry((d, e)).or_default();
            let to_asked = asking.next_batch(&lacks, max, sent).unwrap();
            let sent = self.sent.entry((e, d)).or_default();
            let to_asking = asked.next_batch(&has, max, sent).unwrap();
            let moved = lacks.lacks(&to_asked) + has.lacks(&to_asking) > 0;
            if let Some(removed) = removes {
                self.removes(e, removed).await;
            }
            let asked = &self.devs[e].catalog;
            asked.merge(to_asked).await.unwrap();
            let heads = asked.heads(None).unwrap();
            self.devs[d].catalog.merge(to_asking).await.unwrap();
            let ids = [d, e].map(|d| self.devs[d].id);
            self.devs[d].heard.0.insert(ids[1], heads);
            if !moved {
                let now = self.time.now_ms();
                for (d, e, id) in [(d, e, ids[1]), (e, d, ids[0])] {
                    self.devs[d].synced.insert(id, now);
                    if self.devs[d].through == Some(e) {
                        self.devs[d].through = None;
                    }
                }
            }
            moved
        }

        fn heard_of(&self, d: usize) -> HeardOf {
            let half = HOLD.as_millis() as u64 / 2;
            HeardOf {
                synced: self.devs[d].synced.clone(),
                since_ms: self.time.now_ms().saturating_sub(half),
                behind: self.devs[d].synced.is_empty(),
                held_back: BTreeSet::new(),
            }
        }

        /// The Library as `d` plans from it.
        fn now(&self, d: usize) -> Snapshot {
            let (dev, heard_of) = (&self.devs[d], self.heard_of(d));
            (dev.catalog)
                .look(|view| as_recorded(view, dev.id, &dev.home, &heard_of))
                .unwrap()
        }

        /// `d` counts on what it knows of the others' last-resort Copies now, so
        /// it is to sync with each such Device while that one holds them.
        fn counts(&mut self, d: usize) {
            let now = self.now(d);
            let by = self.time.now_ms() + HOLD.as_millis() as u64 / 2 - DAY;
            for e in 0..self.devs.len() {
                let vault = self.devs[e].vault;
                let kept = now.kept.iter().any(|(_, store)| *store == vault);
                if e != d && kept && !now.silent.contains(&vault) {
                    self.counted.push((d, e, by));
                }
            }
        }

        /// What the Mover does of its own on `d`: records again what another
        /// took as lost and what the Rule needs of what it let go, then
        /// releases, then forgets; all from what `d` knows.
        async fn round(&mut self, d: usize) {
            let dev = &self.devs[d];
            let vault = dev.vault;
            let lost = dev.catalog.read(LostByAnother {
                store: vault,
                device: dev.id,
            });
            let mut facts = Vec::new();
            for version in lost.unwrap() {
                assert!(!dev.let_go.contains(&version), "let go here, so not lost");
                if dev.in_vault.contains(&version) {
                    let jobs = dev.catalog.read(Jobs).unwrap();
                    let into = JobKind::Copy {
                        version,
                        store: vault,
                    };
                    facts.extend(
                        (jobs.iter().filter(|j| j.kind == into))
                            .map(|j| Fact::JobEnded { job: j.job }),
                    );
                    facts.push(Fact::CopyAdded {
                        version,
                        store: vault,
                    });
                }
            }
            if !facts.is_empty() {
                self.record(d, facts).await;
            }
            for version in needed_again(&self.now(d), &self.devs[d].let_go) {
                assert!(self.devs[d].in_vault.contains(&version), "held till now");
                self.hold(d, version).await;
            }
            let released = released(&self.now(d));
            if !released.is_empty() {
                self.counts(d);
                self.devs[d].let_go.extend(&released);
                let facts = (released.into_iter())
                    .map(|version| Fact::CopyLost {
                        version,
                        store: vault,
                    })
                    .collect();
                self.record(d, facts).await;
            }
            self.forget(d).await;
        }

        async fn forget(&mut self, d: usize) -> bool {
            self.forget_for(d, None).await
        }

        async fn forget_for(&mut self, d: usize, room: Option<Room>) -> bool {
            let heard_of = self.heard_of(d);
            let dev = &mut self.devs[d];
            let clock = || self.time.now_ms();
            let here = ThisDevice {
                catalog: &dev.catalog,
                vault: &self.any_vault,
                device: dev.id,
                vault_store: dev.vault,
                reaches: &|_| false,
                now: &clock,
                peers: &dev.heard,
                boot: &|| Boot {
                    id: "first".into(),
                    ms: 1 + self.slept,
                },
            };
            let gone = |versions: &HashSet<VersionId>| {
                let gone = dev.catalog.read(LostIn {
                    store: dev.vault,
                    versions: versions.iter().copied().collect(),
                });
                gone.unwrap().into_keys()
            };
            let mut over = |room| {
                (dev.holding
                    .over(&here, &dev.home, &heard_of, &dev.let_go, room))
                .unwrap()
            };
            let mut done = over(None);
            if room.is_some() {
                let free = done.done;
                done = over(room);
                self.gave_way.extend(done.done.difference(&free));
            }
            for version in gone(&done.done) {
                dev.in_vault.remove(&version);
            }
            dev.let_go.retain(|version| !done.done.contains(version));
            done.waiting
        }

        /// A disk of `d` takes a Copy of what its Vault holds, and counts.
        async fn put(&mut self, d: usize) {
            let dev = &self.devs[d];
            let (store, vault) = (dev.disk, dev.vault);
            let placements = dev.catalog.read(Placements).unwrap();
            let Some(version) = (placements.iter())
                .find(|p| p.stores.contains(&vault) && !p.stores.contains(&store))
                .map(|p| p.version)
            else {
                return;
            };
            if !dev.in_vault.contains(&version) {
                return;
            }
            self.devs[d].on_disk.insert(version);
            self.record(d, vec![Fact::CopyAdded { version, store }])
                .await;
            let copies = (self.devs[d].catalog.read(Waiting).unwrap().iter())
                .filter(|w| w.store == store)
                .map(|w| (w.version, w.recorded_ms))
                .collect();
            self.record(d, vec![Fact::CopiesMapped { store, copies }])
                .await;
        }

        /// The Vault of `d` keeps a Copy as a last resort, if its Planner wants
        /// one there and a Vault or disk has it to give.
        async fn keeps(&mut self, d: usize) {
            let vault = self.devs[d].vault;
            let moves = fridrive_planner::plan(&self.now(d));
            let wanted = moves.into_iter().find(|m| m.fetch && m.to == vault);
            if let Some(wanted) = wanted
                && (0..self.devs.len()).any(|e| self.has(e, wanted.version))
            {
                self.hold(d, wanted.version).await;
            }
        }

        fn has(&self, d: usize, version: VersionId) -> bool {
            self.devs[d].in_vault.contains(&version) || self.devs[d].on_disk.contains(&version)
        }

        /// Whether `d`, which holds every such step before, may give up
        /// `stores` at no cost, as a removal and a retirement are judged
        /// (`Doubtful`). Two that do not know of each other are what ADR 0024
        /// accepts, and one cannot tell of a Version `d` never heard of.
        fn free(&self, d: usize, stores: &[StoreId]) -> bool {
            let catalog = &self.devs[d].catalog;
            let now = self.now(d);
            let knows = |step: &Heads| catalog.holds_heads(step).unwrap();
            self.current(d)
                && self.step.as_ref().is_none_or(knows)
                && now.placements.len() == self.saved
                && now.placements.into_iter().all(|mut p| {
                    p.stores.retain(|s| {
                        let released =
                            now.silent.contains(s) && now.kept.contains(&(p.version, *s));
                        !now.doubted.contains(s) && !released
                    });
                    p.left_without(stores)
                })
        }

        async fn stepped(&mut self, d: usize, facts: Vec<Fact>) {
            self.counts(d);
            self.record(d, facts).await;
            self.step = Some(self.devs[d].catalog.heads(Some(self.devs[d].id)).unwrap());
        }

        async fn removes(&mut self, d: usize, e: usize) {
            let (device, stores) = {
                let e = &self.devs[e];
                (e.id, [e.vault, e.disk])
            };
            let there = self.devs[d].catalog.read(Devices).unwrap();
            if d != e && there.contains(&device) && there.len() > 2 && self.free(d, &stores) {
                let facts = (self.devs[d].catalog)
                    .look(|view| crate::library::removal(view, device))
                    .unwrap();
                self.stepped(d, facts).await;
            }
        }

        async fn retires(&mut self, d: usize, e: usize) {
            let store = self.devs[e].disk;
            let there = self.devs[d].catalog.read(Stores).unwrap();
            if there.iter().any(|s| s.store == store) && self.free(d, &[store]) {
                self.stepped(d, vec![Fact::StoreRetired { store }]).await;
            }
        }

        /// A new Device joins through `e`, and holds nothing of it yet.
        async fn joins(&mut self, e: usize) -> usize {
            let n = self.made();
            let ids = [n, e].map(|d| self.devs[d].id);
            (self.record(n, vec![Fact::DeviceApproved { device: ids[1] }])).await;
            (self.record(e, vec![Fact::DeviceApproved { device: ids[0] }])).await;
            self.has_stores(n).await;
            self.devs[n].through = Some(e);
            n
        }

        /// The Library is recovered on a new Device from what the Catalog of `e`
        /// holds, all others taken as lost, and the code is typed back there.
        async fn recovers(&mut self, e: usize) -> usize {
            let ops = self.devs[e]
                .catalog
                .ops_after(&Frontier::default())
                .unwrap();
            let r = self.made();
            let mut approved = vec![self.devs[r].id];
            approved.extend(ops.founders(LibraryId([4; 16])));
            let approved = approved.into_iter();
            let approved = approved.map(|device| Fact::DeviceApproved { device });
            self.record(r, approved.collect()).await;
            let dev = &self.devs[r];
            dev.catalog.merge(ops).await.unwrap();
            let mut lost = dev.catalog.read(Devices).unwrap();
            lost.retain(|device| *device != dev.id);
            let mut pending = takeover::Pending::new(&[], &lost).unwrap();
            pending.typed = true;
            takeover::write(&dev.home, &pending).unwrap();
            let facts = crate::library::lost_vaults(&dev.catalog, &lost).unwrap();
            self.record(r, facts).await;
            self.has_stores(r).await;
            self.devs[r].alone = true;
            r
        }

        /// `d` approves `r`, recovered, with its code.
        async fn approves(&mut self, d: usize, r: usize) {
            let device = self.devs[r].id;
            self.record(d, vec![Fact::DeviceApproved { device }]).await;
            let home = &self.devs[r].home;
            let mut pending = takeover::read(home).unwrap().unwrap();
            pending.approved.push(self.devs[d].id.to_string());
            takeover::write(home, &pending).unwrap();
            self.devs[r].alone = false;
        }

        /// The Agent of `d` starts again: what it kept in memory is gone.
        fn restarts(&mut self, d: usize) {
            self.devs[d].holding = self.holding();
            self.devs[d].heard = Heard::default();
        }

        /// `days` go by; but first those sync that are to by then, or none do.
        async fn passes(&mut self, days: u64) {
            let then = self.time.now_ms() + days * DAY;
            let due = |(_, _, by): &(usize, usize, u64)| *by < then;
            let (due, later) = std::mem::take(&mut self.counted).into_iter().partition(due);
            self.counted = later;
            let due: Vec<(usize, usize, u64)> = due;
            for (i, &(d, e, _)) in due.iter().enumerate() {
                if !self.current(d) || !self.current(e) {
                    continue;
                }
                self.sync(d, e).await;
                let level = |d: usize, e: usize| {
                    self.devs[d].synced.get(&self.devs[e].id) == Some(&self.time.now_ms())
                };
                if self.current(d) && self.current(e) && !level(d, e) {
                    self.counted.extend(&due[i..]);
                    return;
                }
            }
            self.time.0.store(then, Ordering::SeqCst);
        }

        /// The Vault's disk of `d` is short of `short` Versions' room for one to
        /// pass through into its disk.
        async fn short_of_room(&mut self, d: usize, short: u64) {
            let (now, store) = (self.now(d), self.devs[d].disk);
            let wanted = now
                .placements
                .iter()
                .find(|p| lacks(&now, p.version, store));
            if let Some(version) = wanted.map(|p| p.version) {
                let room = Room {
                    version,
                    store,
                    short,
                };
                self.forget_for(d, Some(room)).await;
            }
        }

        /// `d` takes in some of what `e` holds, and its person may remove a
        /// Device, or as many as cost nothing, or retire a Store then.
        async fn catches_up(&mut self, d: usize, e: usize, rng: &mut Rng) {
            for _ in 0..1 + rng.below(3) {
                if self.reach(d, e) {
                    let max = 200 + rng.below(800);
                    self.round_with(d, e, max, None).await;
                }
            }
            let n = self.devs.len();
            let of = rng.below(n);
            match rng.below(8) {
                0 | 1 => self.removes(d, of).await,
                2 => self.retires(d, of).await,
                3 => {
                    for of in (of..of + n).map(|of| of % n) {
                        self.removes(d, of).await;
                    }
                }
                _ => {}
            }
        }

        /// Something happens on a Device of the Library, whichever it hears of.
        async fn anything(&mut self, rng: &mut Rng) {
            let n = self.devs.len();
            let (d, e) = (rng.below(n), rng.below(n));
            if self.devs[d].alone {
                match rng.below(3) {
                    0 if self.current(e) && self.devs[e].through.is_none() => {
                        self.approves(e, d).await;
                    }
                    1 => self.round(d).await,
                    _ => {}
                }
                return;
            }
            if !self.current(d) {
                return;
            }
            match rng.below(if self.plain { 17 } else { 27 }) {
                0..=4 => self.sync(d, e).await,
                5 if self.reach(d, e) => {
                    let removes = Some(rng.below(n));
                    self.round_with(d, e, usize::MAX, removes).await;
                }
                6..=9 => self.round(d).await,
                10 | 11 => self.put(d).await,
                12 => self.removes(d, e).await,
                13 => self.retires(d, e).await,
                14 => (self.record(d, vec![rule(1 + rng.below(3) as u32)])).await,
                // Heard of others since its last round.
                15 => drop(self.forget(d).await),
                16 => self.keeps(d).await,
                17 | 18 => self.catches_up(d, e, rng).await,
                19 | 20 => {
                    self.passes(1 + rng.below(40) as u64).await;
                    self.catches_up(d, e, rng).await;
                }
                21 => self.restarts(d),
                22 | 23 => self.short_of_room(d, 1 + rng.below(2) as u64).await,
                24 if n < 6 && self.devs[d].through.is_none() => {
                    let n = self.joins(d).await;
                    self.catches_up(n, d, rng).await;
                }
                25 if n < 6
                    && self.devs[d].through.is_none()
                    && self.devs.iter().all(|d| d.home_is_new()) =>
                {
                    self.recovers(d).await;
                }
                26 if rng.below(3) == 0 => self.settle(true).await,
                _ => {}
            }
        }

        /// Every Device hears of every other, and with `rounds` does what it
        /// does of its own, until nothing changes.
        async fn settle(&mut self, rounds: bool) {
            let all = |library: &Library| -> Vec<Frontier> {
                (library.devs.iter())
                    .map(|d| d.catalog.frontier().unwrap())
                    .collect()
            };
            let n = self.devs.len();
            for _ in 0..50 {
                let before = all(self);
                for d in 0..n {
                    for e in 0..n {
                        self.sync(d, e).await;
                    }
                }
                for d in 0..n {
                    if rounds && self.current(d) {
                        self.round(d).await;
                    }
                }
                if all(self) == before {
                    return;
                }
            }
            panic!("never settles");
        }

        /// The Versions no Device of the Library truly holds, or whose Copy it
        /// says is somewhere it is not; where a removal left some apart (ADR
        /// 0010), so that none knows of all, those that no Device holds.
        fn lost(&self) -> Vec<VersionId> {
            let runs: Vec<usize> = (0..self.devs.len()).filter(|&d| self.current(d)).collect();
            let catalog = &self.devs[runs[0]].catalog;
            let truly = |store: &StoreId, version: &VersionId| {
                self.devs.iter().any(|d| {
                    (d.vault == *store && d.in_vault.contains(version))
                        || (d.disk == *store && d.on_disk.contains(version))
                })
            };
            let placements = catalog.read(Placements).unwrap();
            if runs.iter().any(|&d| self.apart(d)) {
                let lost = |version: &VersionId| !runs.iter().any(|&d| self.has(d, *version));
                let versions = placements.iter().map(|p| p.version);
                return versions.filter(lost).collect();
            }
            let lost: Vec<VersionId> = (placements.iter())
                .filter(|p| p.stores.is_empty() || !p.stores.iter().all(|s| truly(s, &p.version)))
                .map(|p| p.version)
                .collect();
            let out = catalog.read(OutOfReach).unwrap().versions.len();
            assert!(lost.len() >= out);
            lost
        }
    }

    impl Dev {
        /// Whether it was not recovered.
        fn home_is_new(&self) -> bool {
            takeover::read(&self.home).unwrap().is_none()
        }
    }

    /// How many Versions are lost that none gave up for room, and how many let
    /// go stay held, after random steps on Devices that hear of each other late:
    /// once all did, or, for one left apart, the month after.
    async fn after(seed: u64, hold: Duration) -> (usize, usize) {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut library = Library::new(hold).await;
        // What a Device back after long hears first is what `counted` has.
        library.last_chance = Duration::ZERO;
        (0..4).for_each(|d| library.restarts(d));
        (library.record(rng.below(4), vec![rule(1 + rng.below(3) as u32)])).await;
        for _ in 0..1 + rng.below(3) {
            let d = rng.below(4);
            let kept = [1 + rng.below(3), 1 + rng.below(3)].map(|n| (d + n) % 4);
            let n = 1 + rng.below(2);
            library.save(d, &kept[..n]).await;
        }
        library.plain = rng.below(2) == 0;
        match rng.below(if library.plain { 2 } else { 6 }) {
            0 => {}
            1 => library.settle(false).await,
            // One lets go while out of touch, and forgets after the month.
            2 | 3 => {
                library.put(rng.below(4)).await;
                library.settle(false).await;
                let away = rng.below(4);
                (library.record(away, vec![rule(1 + rng.below(2) as u32)])).await;
                library.round(away).await;
                library.passes(20 + rng.below(20) as u64).await;
                library.round(away).await;
                for d in 0..4 {
                    library.catches_up(d, (d + 1) % 4, &mut rng).await;
                }
            }
            // Some were released, and forgotten, all having heard; a Device may
            // join after.
            _ => {
                library.put(rng.below(4)).await;
                library.settle(false).await;
                (library.record(rng.below(4), vec![rule(1 + rng.below(2) as u32)])).await;
                library.settle(true).await;
                // Through the first, whose changes a new one takes in from
                // the start, more often.
                let by = rng.below(4) * rng.below(2);
                let n = library.joins(by).await;
                for _ in 0..8 {
                    library.catches_up(n, by, &mut rng).await;
                }
            }
        }
        for _ in 0..60 {
            library.anything(&mut rng).await;
        }
        let alone = library.devs.iter().position(|d| d.alone);
        if let Some(r) = alone {
            let by = |&d: &usize| library.current(d) && library.devs[d].through.is_none();
            let by = (0..library.devs.len()).find(by).unwrap();
            library.approves(by, r).await;
        }
        library.settle(true).await;
        library.settle(true).await;
        // Those a removal left apart from some they know wait for them.
        let runs = (0..library.devs.len()).filter(|&d| library.current(d));
        let runs: Vec<usize> = runs.collect();
        let held = |library: &Library, apart: bool| -> usize {
            (runs.iter().filter(|&&d| library.apart(d) == apart))
                .map(|&d| library.devs[d].let_go.len())
                .sum()
        };
        let at_once = held(&library, false);
        library.time.0.fetch_add(31 * DAY, Ordering::SeqCst);
        for &d in &runs {
            library.round(d).await;
        }
        let held = at_once + held(&library, true);
        let mut lost = library.lost();
        lost.retain(|version| !library.gave_way.contains(version));
        (lost.len(), held)
    }

    /// No order of releases, removals, retirements, syncs, joins, recoveries,
    /// restarts and days gone by takes the last Copy of a Version from the
    /// Library, but of one that gave way for room, and none keeps what was let go
    /// once all heard of each other, or for more than the month (#406).
    #[tokio::test]
    async fn no_order_of_releases_removals_and_syncs_costs_a_version_its_last_copy() {
        let mut without = 0;
        for seed in seeds() {
            assert_eq!(after(seed, HOLD).await, (0, 0), "seed {seed}");
            if without == 0 {
                without = after(seed, Duration::ZERO).await.0;
            }
        }
        assert!(without > 0, "forgotten at once, none was lost either");
    }

    /// The random orders tried; `FRIDRIVE_TEST_SEEDS`, as `1000..2000`, tries
    /// others.
    fn seeds() -> std::ops::Range<u64> {
        let asked = std::env::var("FRIDRIVE_TEST_SEEDS").ok();
        let asked = asked.as_deref().and_then(|s| s.split_once(".."));
        asked.map_or(1..25, |(from, to)| {
            from.parse().unwrap()..to.parse().unwrap()
        })
    }

    /// Four Devices that know the second let go of a Copy, but the third, as the
    /// first's Vault and disk have one.
    async fn let_go_unknown_to_the_third() -> Library {
        let mut library = Library::new(HOLD).await;
        library.save(0, &[1]).await;
        library.sync(2, 1).await;
        library.put(0).await;
        library.record(0, vec![rule(2)]).await;
        library.sync(1, 0).await;
        library.round(1).await;
        assert_eq!(library.devs[1].let_go.len(), 1);
        library.sync(1, 0).await;
        library.sync(1, 3).await;
        library
    }

    /// The third removes the first while it hears of the release, after it said
    /// what it holds: it was not heard yet (#406).
    #[tokio::test]
    async fn a_device_that_held_more_than_it_told_was_not_heard_yet() {
        let mut library = let_go_unknown_to_the_third().await;
        library.round_with(1, 2, usize::MAX, Some(0)).await;
        assert_eq!(library.devs[2].catalog.read(Devices).unwrap().len(), 3);
        assert!(library.forget(1).await, "its removal is not known here");
        library.settle(true).await;
        assert_eq!((library.lost().len(), library.devs[1].let_go.len()), (0, 0));
    }

    /// All were heard, and what one had done needs the Copy again: it is not
    /// forgotten, though nothing recorded it again yet (#406).
    #[tokio::test]
    async fn a_version_needed_again_is_held_though_all_were_heard() {
        let mut library = let_go_unknown_to_the_third().await;
        library.removes(2, 0).await;
        library.sync(1, 2).await;
        library.sync(1, 3).await;
        assert!(!library.forget(1).await, "none is waited for");
        assert_eq!(library.devs[1].in_vault.len(), 1);
        library.settle(true).await;
        assert_eq!((library.lost().len(), library.devs[1].let_go.len()), (0, 0));
    }

    /// One Device not heard of holds what was let go for `HOLD`, no longer.
    #[tokio::test]
    async fn a_version_let_go_is_held_no_longer_than_a_month_for_a_device_that_never_comes_back() {
        let mut library = Library::new(HOLD).await;
        library.save(0, &[1]).await;
        library.put(0).await;
        library.record(0, vec![rule(2)]).await;
        library.sync(1, 0).await;
        library.round(1).await;
        library.sync(1, 0).await;
        library.sync(1, 2).await;
        assert!(library.forget(1).await, "the fourth was not heard of");
        library.time.0.fetch_add(30 * DAY - DAY, Ordering::SeqCst);
        assert!(library.forget(1).await);
        assert_eq!(library.devs[1].in_vault.len(), 1);
        // As if asleep since: the others are heard first, if they are there.
        library.time.0.fetch_add(DAY, Ordering::SeqCst);
        library.devs[1].holding.last_chance = Duration::from_millis(50);
        assert!(library.forget(1).await);
        assert_eq!(library.devs[1].in_vault.len(), 1);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!library.forget(1).await);
        assert!(library.devs[1].in_vault.is_empty() && library.devs[1].let_go.is_empty());
    }

    /// A Device approved by another is waited for too, once that is known.
    #[tokio::test]
    async fn a_device_that_joined_meanwhile_is_waited_for() {
        let mut library = let_go_unknown_to_the_third().await;
        let n = library.joins(0).await;
        library.sync(1, 0).await;
        library.sync(1, 2).await;
        library.sync(1, 3).await;
        assert!(library.forget(1).await, "the new one was not heard");
        library.settle(false).await;
        assert!(library.devs[1].heard.0.contains_key(&library.devs[n].id));
        assert!(!library.forget(1).await);
        assert!(library.devs[1].in_vault.is_empty());
    }

    /// The last ten minutes are on end: they start anew after the Device slept,
    /// and after a clock that was ahead for a while.
    #[tokio::test]
    async fn the_last_wait_starts_anew_after_a_sleep_and_after_a_clock_that_was_ahead() {
        const CHANCE: Duration = Duration::from_millis(300);
        let mut library = let_go_unknown_to_the_third().await;
        library.devs[1].holding.last_chance = CHANCE;
        library.time.0.fetch_add(40 * DAY, Ordering::SeqCst);
        assert!(library.forget(1).await);
        std::thread::sleep(CHANCE);
        library.time.0.fetch_sub(40 * DAY, Ordering::SeqCst);
        assert!(library.forget(1).await, "the month is not over");
        library.time.0.fetch_add(31 * DAY, Ordering::SeqCst);
        assert!(library.forget(1).await, "over just now");
        std::thread::sleep(CHANCE);
        library.slept += DAY;
        assert!(library.forget(1).await, "awake just now");
        std::thread::sleep(CHANCE);
        assert!(!library.forget(1).await);
        assert!(library.devs[1].in_vault.is_empty());
    }

    /// The second lets go of its Copy while out of touch, and forgets it after
    /// the month. The third, having heard nothing of it for long, does not let
    /// go of its own for that one (#406).
    #[tokio::test]
    async fn no_copy_is_released_for_one_kept_by_a_device_not_heard_of_for_long() {
        let mut library = Library::new(HOLD).await;
        library.record(0, vec![rule(3)]).await;
        library.save(0, &[1, 2]).await;
        library.settle(false).await;
        library.devs[1].holding.last_chance = Duration::ZERO;
        library.record(1, vec![rule(1)]).await;
        library.round(1).await;
        assert_eq!(library.devs[1].let_go.len(), 1);
        library.time.0.fetch_add(10 * DAY, Ordering::SeqCst);
        // The fourth still counts on the second's, but the third's is there.
        library.removes(3, 0).await;
        library.sync(2, 3).await;
        library.time.0.fetch_add(25 * DAY, Ordering::SeqCst);
        library.round(1).await;
        assert!(library.devs[1].in_vault.is_empty(), "forgotten");
        library.record(2, vec![rule(1)]).await;
        library.round(2).await;
        assert!(library.devs[2].let_go.is_empty(), "the second is silent");
        library.settle(true).await;
        assert_eq!(library.lost().len(), 0);
    }

    /// A Device recovered, its code typed back, releases no Copy for one in a
    /// lost Device's Store, by the Catalog of the write that would record it,
    /// until that Device approves it.
    #[tokio::test]
    async fn what_is_recorded_tells_the_stores_of_a_lost_device() {
        let mut library = Library::new(HOLD).await;
        library.save(0, &[]).await;
        library.put(0).await;
        library.record(0, vec![rule(1)]).await;
        let version = *library.devs[0].on_disk.iter().next().unwrap();
        let r = library.recovers(0).await;
        library.hold(r, version).await;
        assert!(released(&library.now(r)).is_empty());
        library.approves(0, r).await;
        library.sync(r, 0).await;
        assert_eq!(released(&library.now(r)), [version]);
    }

    /// What is held gives way to a Copy the Rule lacks: the longest held first,
    /// no more than needed, nothing if all would not do, and none that is needed
    /// itself (#406).
    #[tokio::test]
    async fn what_is_held_gives_way_to_a_copy_the_rule_lacks() {
        let mut library = Library::new(HOLD).await;
        library.record(0, vec![rule(2)]).await;
        for _ in 0..4 {
            library.save(0, &[1]).await;
        }
        let mut held = Vec::new();
        for _ in 0..4 {
            library.put(0).await;
            library.sync(1, 0).await;
            library.round(1).await;
            let new = |version: &&VersionId| !held.contains(*version);
            let new = *library.devs[1].let_go.iter().find(new).unwrap();
            held.push(new);
        }
        library.save(0, &[]).await;
        library.sync(1, 0).await;
        let store = library.devs[1].disk;
        let lacking = library.now(1).placements.last().unwrap().version;
        let room = |version, short| Room {
            version,
            store,
            short,
        };
        let gave = |library: &Library| -> Vec<bool> {
            let gave = held.iter().map(|v| !library.devs[1].in_vault.contains(v));
            gave.collect()
        };
        library.forget_for(1, Some(room(lacking, 5))).await;
        assert_eq!(gave(&library), [false; 4], "all would not do");
        library.forget_for(1, Some(room(held[3], 1))).await;
        assert_eq!(gave(&library), [false; 4], "the Rule lacks none there");
        library.forget_for(1, Some(room(lacking, 1))).await;
        assert_eq!(gave(&library), [true, false, false, false]);
        // The second is needed again.
        let lost = Fact::CopyLost {
            version: held[1],
            store: library.devs[0].disk,
        };
        library.record(1, vec![lost]).await;
        library.forget_for(1, Some(room(lacking, 1))).await;
        assert_eq!(gave(&library), [true, false, true, false]);
        library.forget_for(1, Some(room(lacking, 2))).await;
        assert_eq!(gave(&library), [true, false, true, false]);
    }

    /// What the Vault cannot forget, as a pack it is in cannot be read, makes no
    /// room, be it held no more or given up for it: others go instead (#406).
    #[tokio::test]
    async fn what_cannot_be_forgotten_makes_no_room() {
        let mut library = Library::new(HOLD).await;
        library.record(0, vec![rule(2)]).await;
        for _ in 0..3 {
            library.save(0, &[1]).await;
        }
        let mut held = Vec::new();
        for _ in 0..3 {
            library.put(0).await;
            library.sync(1, 0).await;
            library.round(1).await;
            let new = |version: &&VersionId| !held.contains(*version);
            let new = *library.devs[1].let_go.iter().find(new).unwrap();
            held.push(new);
            // Only the first is held no more by the end.
            let days = if held.len() == 1 { 31 } else { 0 };
            library.time.0.fetch_add(days * DAY, Ordering::SeqCst);
        }
        library.save(0, &[]).await;
        library.sync(1, 0).await;
        let room = Some(Room {
            version: library.now(1).placements.last().unwrap().version,
            store: library.devs[1].disk,
            short: 1,
        });
        let heard_of = library.heard_of(1);
        let dev = &mut library.devs[1];
        dev.holding.last_chance = Duration::ZERO;
        let now = library.time.now_ms();
        let here = ThisDevice {
            catalog: &dev.catalog,
            vault: &library.any_vault,
            device: dev.id,
            vault_store: dev.vault,
            reaches: &|_| false,
            now: &|| now,
            peers: &dev.heard,
            boot: &|| Boot {
                id: "first".into(),
                ms: 1,
            },
        };
        let mut over = |tried: &[usize], unread: &[usize]| {
            let of = |which: &[usize]| which.iter().map(|&n| held[n]).collect::<HashSet<_>>();
            dev.holding.tried(&of(tried), of(unread));
            let over = (dev.holding).over(&here, &dev.home, &heard_of, &dev.let_go, room);
            let done = over.unwrap().done;
            held.iter().map(|v| done.contains(v)).collect::<Vec<_>>()
        };
        assert_eq!(over(&[], &[]), [true, false, false]);
        assert_eq!(over(&[0], &[0]), [true, true, false]);
        assert_eq!(over(&[0, 1], &[0, 1]), [true, false, true]);
        // Read again.
        assert_eq!(over(&[0], &[]), [true, false, false]);
    }

    /// A Version whose Copy was never recorded here, as one whose Job ended
    /// while it downloaded, was counted on by none: nothing holds it.
    #[tokio::test]
    async fn a_version_never_recorded_here_waits_for_no_device() {
        let mut library = Library::new(HOLD).await;
        library.save(0, &[]).await;
        library.sync(1, 0).await;
        let version = library.now(1).placements[0].version;
        library.restarts(1);
        library.devs[1].let_go.insert(version);
        assert!(!library.forget(1).await);
        assert!(library.devs[1].let_go.is_empty());
    }
}
