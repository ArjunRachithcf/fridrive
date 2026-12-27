//! How long the Vault holds whole the Versions this Device let go of in it
//! (ADR 0022, #406).
//!
//! A release is right by what this Device knew. Another may meanwhile remove
//! the Device, or retire the Store, whose Copies it counted on, and count on
//! the Copy released: neither heard of the other. So the Vault holds a Version
//! let go whole until each other Device was heard to hold its release, and
//! this one holds all that Device had recorded by then ([`Holding::over`]).
//! What any of them records after that, it records knowing the Copy is gone.
//! Until then the Copy is recorded again once the Rule needs it after all
//! ([`held_again`]).
//!
//! A Device that may never come back is waited for no longer than `HOLD`, and
//! then until this Agent ran for `LAST_CHANCE`, so one that was off or asleep
//! since hears of the others first.
//! One not heard of for half as long counts on no Copy another Vault keeps
//! only as a last resort when it tells what a removal or a retirement costs
//! (`doubtful`), so its person is told.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    DeviceId, Devices, Fact, Heads, Job, JobId, JobKind, KeptInVaults, LibraryRule, LostIn,
    Placements, Removed, StoreId, Stores, VersionId, View,
};
use fridrive_planner::{Snapshot, needed_again};

use crate::doubtful::lost_stores;
use crate::forget::ThisDevice;

/// How long at most a Version let go is held whole for a Device not heard of,
/// from its release. `FRIDRIVE_HOLD_MS` overrides it.
const HOLD: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How long the Agent runs on once `HOLD` was found over, before it is: a few
/// syncs, and short enough for a Device never on for long at a time, as this
/// starts anew with the Agent.
const LAST_CHANCE: Duration = Duration::from_secs(10 * 60);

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
    /// When `hold` was first found over for each, by a clock that stands still
    /// while the Device sleeps.
    over: HashMap<VersionId, Instant>,
}

/// What [`Holding::over`] found.
pub(crate) struct Over {
    /// The Versions the Vault need not hold whole any more.
    pub done: HashSet<VersionId>,
    /// Whether some wait for a Device to be heard of.
    pub waiting: bool,
}

impl Holding {
    pub fn new(hold: Duration) -> Holding {
        Holding {
            hold,
            since: HashMap::new(),
            last_chance: LAST_CHANCE.min(hold),
            over: HashMap::new(),
        }
    }

    /// Those of `let_go` the Vault need not hold any more: held here again, or
    /// gone from here with no Device left that may have counted on it, and not
    /// needed by all that is known now. `home` is where the Library is kept.
    pub fn over(
        &mut self,
        here: &ThisDevice,
        home: &Path,
        let_go: &HashSet<VersionId>,
    ) -> Result<Over, String> {
        let gone = (here.catalog.read(LostIn {
            store: here.vault_store,
            versions: let_go.iter().copied().collect(),
        }))
        .map_err(fail)?;
        self.since.retain(|version, _| gone.contains_key(version));
        self.over.retain(|version, _| gone.contains_key(version));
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
            let over = long && {
                let first = self.over.entry(*version).or_insert_with(Instant::now);
                first.elapsed() >= self.last_chance
            };
            if heard || over {
                may_go.insert(*version);
            }
        }
        let waiting = may_go.len() < gone.len();
        if !may_go.is_empty() {
            // Told from what is known after the others were heard, so nothing
            // they recorded before they held the release is missed.
            let needed = (here.catalog)
                .look(|view| as_recorded(view, here.device, home))
                .map(|now| needed_again(&now, &may_go))
                .map_err(fail)?;
            needed.iter().for_each(|version| {
                may_go.remove(version);
            });
        }
        done.extend(may_go);
        Ok(Over { done, waiting })
    }
}

/// What each other Device in the Library held at its last sync round, this
/// Catalog holding all of it; `None` while one was not heard so.
fn heard(here: &ThisDevice) -> Result<Option<Vec<Heads>>, String> {
    let others = || -> Result<Vec<DeviceId>, String> {
        let mut devices = here.catalog.read(Devices).map_err(fail)?;
        devices.retain(|device| *device != here.device);
        Ok(devices)
    };
    let devices = others()?;
    let mut all = Vec::new();
    for device in &devices {
        let Some((_, Some(heads))) = here.peers.last_round(*device) else {
            return Ok(None);
        };
        if !here.catalog.holds_heads(&heads).map_err(fail)? {
            return Ok(None);
        }
        all.push(heads);
    }
    // One approved by another is known by now, as that one's changes are held.
    let new = others()?.iter().any(|device| !devices.contains(device));
    Ok((!new).then_some(all))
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
        stores,
    })
}

fn fail(e: fridrive_catalog::Error) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use fridrive_catalog::{
        Catalog, Clock, Db, DeviceKey, FileId, Frontier, Jobs, LibraryId, Origin, OutOfReach,
        StoreKind, Waiting,
    };
    use fridrive_planner::released;
    use fridrive_vault::{Boot, Vault};

    use super::*;
    use crate::forget::Peers;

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

    /// One Device: its Catalog, and what its Vault and its disk truly hold.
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
    }

    /// Four Devices of one Library, each with its Vault and a disk, and the
    /// last removal or retirement, by the changes its Device held then.
    struct Library {
        devs: Vec<Dev>,
        time: Time,
        step: Option<Heads>,
        /// How many Versions were saved.
        saved: usize,
        /// Asked for by every Device alike, and never looked into.
        any_vault: Mutex<Vault>,
        _dir: tempfile::TempDir,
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

    impl Library {
        async fn new(hold: Duration) -> Library {
            let time = Time(Arc::new(AtomicU64::new(1_800_000_000_000)));
            let dir = tempfile::tempdir().unwrap();
            let any_vault = Mutex::new(Vault::open(dir.path(), &[5; 32]).unwrap());
            let key = |n: u8| DeviceKey::from_bytes(&[n; 32]);
            let devs: Vec<Dev> = (1..=4)
                .map(|n| Dev {
                    id: key(n).device(),
                    catalog: Catalog::open(
                        Db::Memory,
                        LibraryId([4; 16]),
                        key(n),
                        Arc::new(time.clone()),
                    )
                    .unwrap(),
                    vault: StoreId::new(),
                    disk: StoreId::new(),
                    in_vault: HashSet::new(),
                    on_disk: HashSet::new(),
                    let_go: HashSet::new(),
                    holding: Holding::new(hold),
                    heard: Heard::default(),
                })
                .collect();
            let mut library = Library {
                devs,
                time,
                step: None,
                saved: 0,
                any_vault,
                _dir: dir,
            };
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
                let (device, vault, disk) = {
                    let dev = &library.devs[d];
                    (dev.id, dev.vault, dev.disk)
                };
                let kind = StoreKind::Vault {
                    device,
                    vault: [d as u8; 16],
                };
                let on_disk = StoreKind::LocalDisk {
                    device,
                    path: PathBuf::from(format!("/media/{d}")),
                };
                let facts = [(vault, kind), (disk, on_disk)]
                    .map(|(store, kind)| Fact::StoreAdded { store, kind });
                library.record(d, facts.to_vec()).await;
            }
            library.settle(false).await;
            library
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

        fn current(&self, d: usize) -> bool {
            self.devs[d].catalog.stopped().unwrap().is_none()
        }

        /// One round `d` asks of `e`, as `Links::sync_round` does it: what each
        /// sends is chosen before it takes the other's in.
        async fn sync(&mut self, d: usize, e: usize) {
            self.half_way(d, e, None).await;
        }

        /// `sync`; between, `e` removes the Device given, if any.
        async fn half_way(&mut self, d: usize, e: usize, removes: Option<usize>) {
            let (asking, asked) = (&self.devs[d].catalog, &self.devs[e].catalog);
            let to_asked = asking.ops_after(&asked.frontier().unwrap()).unwrap();
            let to_asking = asked.ops_after(&asking.frontier().unwrap()).unwrap();
            if let Some(removed) = removes {
                self.removes(e, removed).await;
            }
            let asked = &self.devs[e].catalog;
            asked.merge(to_asked).await.unwrap();
            let heads = asked.heads(None).unwrap();
            self.devs[d].catalog.merge(to_asking).await.unwrap();
            let e = self.devs[e].id;
            self.devs[d].heard.0.insert(e, heads);
        }

        /// What the Mover does of its own on `d`: records again what the Rule
        /// needs of what it let go, then releases, then forgets; all three
        /// from what `d` knows.
        async fn round(&mut self, d: usize) {
            let home = Path::new("/no takeover here");
            let dev = &self.devs[d];
            let now = |dev: &Dev| {
                (dev.catalog)
                    .look(|view| as_recorded(view, dev.id, home))
                    .unwrap()
            };
            for version in needed_again(&now(dev), &dev.let_go) {
                assert!(self.devs[d].in_vault.contains(&version), "held till now");
                self.hold(d, version).await;
            }
            let vault = self.devs[d].vault;
            let released = released(&now(&self.devs[d]));
            if !released.is_empty() {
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
                    ms: 1,
                },
            };
            let home = Path::new("/no takeover here");
            let over = dev.holding.over(&here, home, &dev.let_go).unwrap();
            let gone = dev.catalog.read(LostIn {
                store: dev.vault,
                versions: over.done.iter().copied().collect(),
            });
            for version in gone.unwrap().keys() {
                dev.in_vault.remove(version);
            }
            dev.let_go.retain(|version| !over.done.contains(version));
            over.waiting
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

        /// Whether `d`, which holds every such step before, may give up
        /// `stores` at no cost, as a removal and a retirement are judged. Two
        /// that do not know of each other are what ADR 0024 accepts, and one
        /// cannot tell of a Version `d` never heard of.
        fn free(&self, d: usize, stores: &[StoreId]) -> bool {
            let catalog = &self.devs[d].catalog;
            let placements = catalog.read(Placements).unwrap();
            let knows = |step: &Heads| catalog.holds_heads(step).unwrap();
            self.current(d)
                && self.step.as_ref().is_none_or(knows)
                && placements.len() == self.saved
                && placements.iter().all(|p| p.left_without(stores))
        }

        async fn stepped(&mut self, d: usize, facts: Vec<Fact>) {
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

        /// Something happens on a Device of the Library, whichever it hears of.
        async fn anything(&mut self, rng: &mut Rng) {
            let (d, e) = (rng.below(4), rng.below(4));
            if !self.current(d) {
                return;
            }
            match rng.below(17) {
                0..=4 if d != e => self.sync(d, e).await,
                5 if d != e => self.half_way(d, e, Some(rng.below(4))).await,
                6..=10 => self.round(d).await,
                11..=12 => self.put(d).await,
                13 => self.removes(d, e).await,
                14 => self.retires(d, e).await,
                15 => {
                    let rule = Fact::RuleSet {
                        min_copies: 1 + rng.below(3) as u32,
                        media: 1,
                        offsite: 0,
                    };
                    self.record(d, vec![rule]).await;
                }
                // Heard of others since its last round.
                16 => drop(self.forget(d).await),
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
            for _ in 0..50 {
                let before = all(self);
                for d in 0..4 {
                    for e in 0..4 {
                        if d != e && self.current(d) {
                            self.sync(d, e).await;
                        }
                    }
                }
                for d in 0..4 {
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
        /// says is somewhere it is not.
        fn lost(&self) -> usize {
            let d = (0..4).find(|&d| self.current(d)).unwrap();
            let catalog = &self.devs[d].catalog;
            let truly = |store: &StoreId, version: &VersionId| {
                self.devs.iter().any(|d| {
                    (d.vault == *store && d.in_vault.contains(version))
                        || (d.disk == *store && d.on_disk.contains(version))
                })
            };
            let placements = catalog.read(Placements).unwrap();
            let lost = (placements.iter())
                .filter(|p| p.stores.is_empty() || !p.stores.iter().all(|s| truly(s, &p.version)))
                .count();
            let out = catalog.read(OutOfReach).unwrap().versions.len();
            assert!(lost >= out);
            lost
        }
    }

    /// How many Versions are lost, and how many let go stay held, after random
    /// steps on four Devices that hear of each other late, once all did.
    async fn after(seed: u64, hold: Duration) -> (usize, usize) {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut library = Library::new(hold).await;
        let rule = Fact::RuleSet {
            min_copies: 1 + rng.below(3) as u32,
            media: 1,
            offsite: 0,
        };
        library.record(rng.below(4), vec![rule]).await;
        for _ in 0..3 {
            let d = rng.below(4);
            let kept = [1 + rng.below(3), 1 + rng.below(3)].map(|n| (d + n) % 4);
            let n = 1 + rng.below(2);
            library.save(d, &kept[..n]).await;
        }
        if rng.below(2) == 0 {
            library.settle(false).await;
        }
        for _ in 0..60 {
            library.anything(&mut rng).await;
        }
        library.settle(true).await;
        library.settle(true).await;
        let held = (0..4).filter(|&d| library.current(d));
        let held = held.map(|d| library.devs[d].let_go.len()).sum();
        (library.lost(), held)
    }

    /// No order of releases, removals, retirements and syncs between Devices
    /// takes the last Copy of a Version from the Library, and none keeps what
    /// was let go once all heard of each other (#406).
    #[tokio::test]
    async fn no_order_of_releases_removals_and_syncs_costs_a_version_its_last_copy() {
        let mut without = 0;
        for seed in 1..=40 {
            assert_eq!(after(seed, HOLD).await, (0, 0), "seed {seed}");
            if without == 0 {
                without = after(seed, Duration::ZERO).await.0;
            }
        }
        assert!(without > 0, "forgotten at once, none was lost either");
    }

    /// Four Devices that know the second let go of a Copy, but the third, as the
    /// first's Vault and disk have one.
    async fn let_go_unknown_to_the_third() -> Library {
        let mut library = Library::new(HOLD).await;
        library.save(0, &[1]).await;
        library.sync(2, 1).await;
        library.put(0).await;
        let two = Fact::RuleSet {
            min_copies: 2,
            media: 1,
            offsite: 0,
        };
        library.record(0, vec![two]).await;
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
        library.half_way(1, 2, Some(0)).await;
        assert_eq!(library.devs[2].catalog.read(Devices).unwrap().len(), 3);
        assert!(library.forget(1).await, "its removal is not known here");
        library.settle(true).await;
        assert_eq!((library.lost(), library.devs[1].let_go.len()), (0, 0));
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
        assert_eq!((library.lost(), library.devs[1].let_go.len()), (0, 0));
    }

    /// One Device not heard of holds what was let go for `HOLD`, no longer.
    #[tokio::test]
    async fn a_version_let_go_is_held_no_longer_than_a_month_for_a_device_that_never_comes_back() {
        let mut library = Library::new(HOLD).await;
        library.save(0, &[1]).await;
        library.put(0).await;
        let rule = Fact::RuleSet {
            min_copies: 2,
            media: 1,
            offsite: 0,
        };
        library.record(0, vec![rule]).await;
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
}
