//! What this Device last saw of the other Devices and its Stores, for
//! `fri status`: when it last synced with each other Device, and since when
//! it cannot reach one, or use one of its Stores, and why.
//!
//! Kept in `<home>/health.json`, so a Store unplugged or a Device away
//! since before the Agent restarted still shows since when. A Store's
//! failure is cleared by the next put or check that reaches it (a Catalog
//! Copy's put clears only the failure it found itself, and never one since
//! which a put of Copies failed), a Device's
//! by the next sync this Device asks for and gets.
//!
//! Which Devices' changes this Catalog holds back, and why, is shown for
//! the run only (`Health::merged`), as the next sync or letter that
//! brings them says it again. That it holds some back is kept in the file
//! until it takes them in (`Health::lacks_changes_of`).
//!
//! A Store failing for over `ALERT_AFTER` (a day) is an Alert: `fri status`
//! shows it apart, as Copies that should go there have not for that long.
//! So is a Store there that has not taken a Catalog Copy for over
//! `CATALOG_ALERT_AFTER` (an hour): the Copies put there since do not count
//! (#197), and the Library cannot be recovered from it with the changes
//! since. So are Copies in a Store that no check could tell for as long
//! (`Health::left_unchecked`), which do not count either (#360).
//!
//! The file is written, off the async threads, when a failure starts,
//! changes or ends, or its next try is set, and at the first sync with a
//! Device; another sync going through alone writes it at most once every
//! `SYNCS_KEPT_EVERY`, so a busy Library does not write it at every sync.
//! A stop loses at most that much of when the last syncs were.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_catalog::{DeviceId, MergeReport, Reason, StoreId};
use fridrive_protocol::{Failing, FailingKind, HeldBack, Unchecked};
use serde::{Deserialize, Serialize};

/// How often, at most, the times of the last syncs alone are written.
const SYNCS_KEPT_EVERY: Duration = Duration::from_secs(60);
/// How often, at most, a failing Store found there all the same is kept
/// as seen (`Health::store_seen`).
const SEEN_KEPT_EVERY: Duration = Duration::from_secs(10 * 60);
/// How long a Store fails before it is an Alert.
/// `FRIDRIVE_ALERT_MS` overrides it.
const ALERT_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a Store that is there refuses Catalog Copies before it is an
/// Alert: past a few tries, as the Catalog Copies' waits grow to an hour
/// at most (see `backoff`). As long do checks leave Copies in a Store that
/// they cannot tell, past a few of them.
/// `FRIDRIVE_CATALOG_ALERT_MS` overrides it.
const CATALOG_ALERT_AFTER: Duration = Duration::from_secs(60 * 60);

pub struct Health(Arc<Inner>);

/// How the Stores did at one moment, for an answer that says it in more than
/// one place: a check or a put ending meanwhile changes none of it (#401).
pub struct StoresHealth {
    kept: Kept,
    alert_after: Duration,
    catalog_alert_after: Duration,
}

struct Inner {
    path: PathBuf,
    kept: Mutex<Kept>,
    /// Held while the file is written, so writes never cross.
    writing: Mutex<()>,
    /// When the file was last written.
    written: Mutex<Option<Instant>>,
    alert_after: Duration,
    catalog_alert_after: Duration,
    /// Woken whenever what is kept changes (`Health::changes`).
    changed: tokio::sync::watch::Sender<()>,
    /// Why the Vault still keeps the space of Versions let go (ADR 0027):
    /// for this run only.
    pinned: Mutex<Option<fridrive_protocol::Pinned>>,
    /// The old chunk wait, as the Vault keeps it, so `status` never waits
    /// on the Vault.
    old_chunk_wait: Mutex<Option<fridrive_protocol::OldChunkWait>>,
    /// The Vault's damaged packs that cost Copies here, as the Mover last
    /// found them, so `status` never waits on the Vault.
    vault_damaged: Mutex<Option<VaultDamaged>>,
    /// The Devices whose changes this Catalog holds back, and why, as the
    /// syncs and mailbox letters that brought them last found: for this
    /// run only, so an update that can read them starts clean.
    held_back: Mutex<BTreeMap<DeviceId, HeldBack>>,
}

/// The packs of this Device's Vault found damaged and not mended, and the
/// Copies here they cost (#201): an Alert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultDamaged {
    /// When the first of them was found damaged, in ms since the epoch.
    pub since_ms: u64,
    pub packs: u64,
    /// How many Versions' Copies in the Vault were recorded lost for them.
    pub lost: u64,
    /// Whether every one was found held whole nowhere, so it is not
    /// mended; otherwise a Store that could not answer yet may hold one.
    pub unmended: bool,
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// By Device, as hex.
    #[serde(default)]
    devices: BTreeMap<String, Link>,
    /// By Store id.
    #[serde(default)]
    stores: BTreeMap<String, Outage>,
    /// The Stores there that refuse Catalog Copies, by Store id.
    #[serde(default)]
    catalogs: BTreeMap<String, Refused>,
    /// The Stores there whose checks cannot be done, as they fail to give a
    /// Catalog Copy, by Store id.
    #[serde(default)]
    checks: BTreeMap<String, Outage>,
    /// The Copies the last check of each Store that was done could not tell,
    /// by Store id.
    #[serde(default)]
    unchecked: BTreeMap<String, Unchecked>,
}

/// Since when a Store there refuses Catalog Copies, and what it said last.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Refused {
    since_ms: u64,
    why: String,
    /// How many puts in a row it refused.
    #[serde(default)]
    times: u32,
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
struct Link {
    #[serde(default)]
    last_sync_ms: Option<u64>,
    #[serde(default)]
    failing: Option<Outage>,
    /// Whether changes of it were held back here, and none taken in since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    held_back: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Outage {
    since_ms: u64,
    /// What fails, as `why` says; `Other` in a file from before kinds.
    #[serde(default)]
    kind: FailingKind,
    why: String,
    /// When it is tried next, if that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_ms: Option<u64>,
    /// A put of Copies failed since, for whatever reason: the network out,
    /// signed out, or no room left. Only a put the Store answers, a check
    /// finding no Copy waiting, or a disk usable again clears it (see
    /// `mover`). Kept, so a restart does not clear it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    put: bool,
    /// When the Store was last found there all the same, its marker read,
    /// as a disk that is full or takes no writes: it is not gone, only
    /// failing (see `unseen_since`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seen_ms: Option<u64>,
    /// For how long, counted while the Agent ran, `fri status` has warned
    /// that it is to be retired (see `retire`); `None` while it does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    noticed_ms: Option<u64>,
    /// Of how many Versions it held the only Copy, when it was last due to be
    /// retired, so was not; 0 if none, or never due.
    #[serde(default, skip_serializing_if = "is_zero")]
    only_copies: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl From<Outage> for Failing {
    fn from(o: Outage) -> Failing {
        Failing {
            since_ms: o.since_ms,
            kind: o.kind,
            why: o.why,
            retry_ms: o.retry_ms,
        }
    }
}

impl Health {
    /// What `path` keeps; a missing or unreadable file is a clean slate.
    pub fn open(path: PathBuf) -> Health {
        let mut kept: Kept = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // The waits are not kept: a Store failing before is tried at once.
        for outage in kept.stores.values_mut().chain(kept.checks.values_mut()) {
            outage.retry_ms = None;
        }
        Health(Arc::new(Inner {
            path,
            kept: Mutex::new(kept),
            writing: Mutex::new(()),
            written: Mutex::new(None),
            alert_after: crate::mover::ms_from_env("FRIDRIVE_ALERT_MS", ALERT_AFTER),
            catalog_alert_after: crate::mover::ms_from_env(
                "FRIDRIVE_CATALOG_ALERT_MS",
                CATALOG_ALERT_AFTER,
            ),
            changed: tokio::sync::watch::Sender::new(()),
            pinned: Mutex::new(None),
            old_chunk_wait: Mutex::new(None),
            vault_damaged: Mutex::new(None),
            held_back: Mutex::new(BTreeMap::new()),
        }))
    }

    /// Why the Vault still keeps the space of Versions let go, if it does.
    pub fn pinned(&self) -> Option<fridrive_protocol::Pinned> {
        lock(&self.0.pinned).clone()
    }

    /// The old chunk wait, once told.
    pub fn old_chunk_wait(&self) -> Option<fridrive_protocol::OldChunkWait> {
        *lock(&self.0.old_chunk_wait)
    }

    /// Says the old chunk wait the Vault keeps now.
    pub fn set_old_chunk_wait(&self, wait: fridrive_protocol::OldChunkWait) {
        *lock(&self.0.old_chunk_wait) = Some(wait);
        self.0.changed.send_replace(());
    }

    /// The Vault's damaged packs that cost Copies here, if there are any.
    pub fn vault_damaged(&self) -> Option<VaultDamaged> {
        *lock(&self.0.vault_damaged)
    }

    /// Says which of the Vault's damaged packs cost Copies here, if any.
    pub fn set_vault_damaged(&self, damaged: Option<VaultDamaged>) {
        let mut kept = lock(&self.0.vault_damaged);
        if *kept != damaged {
            *kept = damaged;
            drop(kept);
            self.0.changed.send_replace(());
        }
    }

    /// Says why the Vault still keeps the space of Versions let go, or
    /// that it does not.
    pub fn set_pinned(&self, pinned: Option<fridrive_protocol::Pinned>) {
        let mut kept = lock(&self.0.pinned);
        if *kept != pinned {
            *kept = pinned;
            drop(kept);
            self.0.changed.send_replace(());
        }
    }

    /// Why this Catalog holds back the changes of `device`, if it does.
    pub fn held_back(&self, device: DeviceId) -> Option<HeldBack> {
        lock(&self.0.held_back).get(&device).copied()
    }

    /// A batch of changes was taken in, as `report` says: each Device
    /// whose changes it held back is shown so, and each other whose
    /// changes it took in no longer is. A Device not approved here is
    /// left out: its changes wait for its approval, which comes with the
    /// changes of the Device that approved it.
    ///
    /// This Device, and Devices removed since, may stay in the map for the
    /// run: `status` lists neither. Two merges at once may tell this out of
    /// order, as when a clock passes the hour's limit between them; the
    /// next sync or letter that brings the Device's changes says it again.
    pub fn merged(&self, report: &MergeReport) {
        let mut kept = lock(&self.0.held_back);
        let before = kept.clone();
        for device in &report.taken_from {
            kept.remove(device);
        }
        for held in &report.held_back {
            let reason = match held.reason {
                Reason::Unreadable => HeldBack::Unreadable,
                Reason::Reused => HeldBack::Reused,
                Reason::Ahead => HeldBack::Ahead,
                Reason::NotApproved => continue,
            };
            kept.insert(held.device, reason);
        }
        let now = kept.clone();
        drop(kept);
        if now != before {
            self.0.changed.send_replace(());
        }
        // Those of an earlier run too.
        let lacks = |device: &DeviceId| now.contains_key(device);
        let told: Vec<&DeviceId> = (report.taken_from.iter())
            .chain(now.keys())
            .filter(|device| self.lacks_changes_of(**device) != lacks(device))
            .collect();
        if !told.is_empty() {
            self.change(|kept| {
                for device in told {
                    let link = kept.devices.entry(device.to_string()).or_default();
                    link.held_back = lacks(device);
                }
            });
        }
    }

    /// This Catalog holds every change `device` does.
    pub fn holds_changes_of(&self, device: DeviceId) {
        self.merged(&MergeReport {
            added: 0,
            rewound: 0,
            held_back: Vec::new(),
            forged: 0,
            taken_from: [device].into(),
        });
    }

    /// Whether `device` made changes that this Catalog was given and does not
    /// hold, as it held them back, in this run or an earlier one: a sync with
    /// it tells nothing of those, though it ends level.
    pub fn lacks_changes_of(&self, device: DeviceId) -> bool {
        (self.lock().devices.get(&device.to_string())).is_some_and(|link| link.held_back)
    }

    /// When this Device last synced with `device`, and since when it cannot
    /// reach it, if it cannot.
    pub fn device(&self, device: DeviceId) -> (Option<u64>, Option<Failing>) {
        let kept = self.lock();
        let link = kept.devices.get(&device.to_string()).cloned();
        let link = link.unwrap_or_default();
        (link.last_sync_ms, link.failing.map(Failing::from))
    }

    /// Whether no sync with any Device ended level yet, this Device having
    /// joined or been recovered not long ago, or made the Library.
    pub fn never_synced(&self) -> bool {
        (self.lock().devices.values()).all(|link| link.last_sync_ms.is_none())
    }

    /// How the Stores do now, all read at one moment.
    pub fn stores(&self) -> StoresHealth {
        StoresHealth {
            kept: self.lock().clone(),
            alert_after: self.0.alert_after,
            catalog_alert_after: self.0.catalog_alert_after,
        }
    }

    /// The Copy Jobs of `jobs` stuck now, by Version and Store, open
    /// `ALERT_AFTER` (a day) with no Job ahead of them in their Store ended
    /// with its Copy for as long (`Job::stuck_at`, `progress` from `JobProgress`),
    /// and how long until the next of the others is. A Copy stuck no
    /// longer holds up the next Store or Vault (ADR 0022, P4).
    pub fn stuck(
        &self,
        jobs: &[fridrive_catalog::Job],
        progress: &std::collections::HashMap<fridrive_catalog::JobId, u64>,
    ) -> (
        Vec<(fridrive_catalog::VersionId, StoreId)>,
        Option<Duration>,
    ) {
        let after = self.0.alert_after.as_millis() as u64;
        let now = now_ms();
        let mut stuck = Vec::new();
        let mut next: Option<Duration> = None;
        for j in jobs {
            let fridrive_catalog::JobKind::Copy { version, store } = j.kind;
            let at = j.stuck_at(progress.get(&j.job).copied(), after);
            match at.checked_sub(now).filter(|&left| left > 0) {
                None => stuck.push((version, store)),
                Some(left) => {
                    let left = Duration::from_millis(left);
                    next = Some(next.map_or(left, |n| n.min(left)));
                }
            }
        }
        (stuck, next)
    }

    /// `store`, which is there, refused a Catalog Copy, for `why`. Returns
    /// whether that is news.
    pub fn catalog_refused(&self, store: StoreId, why: &str) -> bool {
        let now = now_ms();
        self.change(|kept| match kept.catalogs.get_mut(&store.to_string()) {
            Some(r) => {
                r.times = r.times.saturating_add(1);
                let news = r.why != why;
                r.why = why.to_owned();
                news
            }
            None => {
                let refused = Refused {
                    since_ms: now,
                    why: why.to_owned(),
                    times: 1,
                };
                kept.catalogs.insert(store.to_string(), refused);
                true
            }
        })
    }

    /// `store` took a Catalog Copy. Returns whether it refused them until
    /// now.
    pub fn catalog_taken(&self, store: StoreId) -> bool {
        self.change(|kept| kept.catalogs.remove(&store.to_string()).is_some())
    }

    /// Whether `store`, which is there, refused the last two Catalog
    /// Copies put in it, so not for a moment only: the Copies put there
    /// would not count (#197).
    pub fn catalog_refusing(&self, store: StoreId) -> bool {
        (self.lock().catalogs.get(&store.to_string())).is_some_and(|r| r.times >= 2)
    }

    /// A check of `store`, which is there, could not be done, for `why`, and
    /// is tried again at `retry_ms`. Only a check that goes through clears
    /// it, whatever is put there meanwhile. Returns whether that is news.
    pub fn check_failed(&self, store: StoreId, why: &str, retry_ms: u64) -> bool {
        self.change(|kept| {
            let mut outage = kept.checks.remove(&store.to_string());
            let news = failed(&mut outage, FailingKind::Unchecked, why);
            let mut outage = outage.expect("set");
            outage.retry_ms = Some(retry_ms);
            kept.checks.insert(store.to_string(), outage);
            news
        })
    }

    /// A check of `store` went through. Returns whether they failed until
    /// now.
    pub fn check_went_through(&self, store: StoreId) -> bool {
        self.change(|kept| kept.checks.remove(&store.to_string()).is_some())
    }

    /// A check of `store` was done, but for `left`: how many Copies there it
    /// could not tell, and why. Since when it could not is kept until one
    /// tells them all, across restarts. Returns whether they are news.
    pub fn left_unchecked(&self, store: StoreId, left: Option<(u64, String)>) -> bool {
        let id = store.to_string();
        self.change(|kept| {
            let before = kept.unchecked.remove(&id);
            let Some((copies, why)) = left else {
                return false;
            };
            let news = before.is_none();
            let since_ms = before.map_or_else(now_ms, |u| u.since_ms);
            let unchecked = Unchecked {
                copies,
                since_ms,
                why,
            };
            kept.unchecked.insert(id, unchecked);
            news
        })
    }

    /// Whether `device` is passed over when choosing which Device fetches a
    /// Version (ADR 0022, P4): it has not been heard of for over
    /// `ALERT_AFTER`, neither by a sync with this Device nor at `heard_ms`,
    /// when the Catalog last heard of it by any path (`LastHeard`). So
    /// Devices that only sync through a third judge each other by the
    /// changes it passes on, and one gone before they ever met is passed
    /// over all the same. With neither, it is away since this Device
    /// cannot reach it; an approved Device is always heard of at its
    /// approval at least, so that is left for one the Catalog lacks.
    /// A Device whose changes this Catalog holds back (from a newer
    /// FriDrive, say) may be passed over while it acts: at worst an extra
    /// Copy, as ADR 0022 accepts.
    pub fn passed_over(&self, device: DeviceId, heard_ms: Option<u64>) -> bool {
        self.passed_over_in(device, heard_ms)
            .is_some_and(|left| left.is_zero())
    }

    /// How long until `device` is passed over, as `passed_over` says: zero
    /// once it is, none while nothing says since when it is away.
    pub fn passed_over_in(&self, device: DeviceId, heard_ms: Option<u64>) -> Option<Duration> {
        let after = self.0.alert_after.as_millis() as u64;
        let (last_sync, failing) = self.device(device);
        let heard = last_sync.max(heard_ms);
        let since = heard.or(failing.map(|f| f.since_ms))?;
        let away = now_ms().saturating_sub(since);
        Some(Duration::from_millis(after.saturating_sub(away)))
    }

    /// A sync with `device` went through. Only one this Device asked for
    /// shows it can reach `device`, so only that clears a failure. Returns
    /// whether one was cleared.
    pub fn synced(&self, device: DeviceId, asked_here: bool) -> bool {
        self.change(|kept| {
            let link = kept.devices.entry(device.to_string()).or_default();
            link.last_sync_ms = Some(now_ms());
            asked_here && link.failing.take().is_some()
        })
    }

    /// This Device cannot sync with `device`. Returns whether that is news:
    /// it could before, or fails for another reason now.
    pub fn sync_failed(&self, device: DeviceId, why: &str) -> bool {
        self.change(|kept| {
            let link = kept.devices.entry(device.to_string()).or_default();
            failed(&mut link.failing, FailingKind::Unreachable, why)
        })
    }

    /// `store` was used. Returns whether it was failing until now.
    pub fn store_reached(&self, store: StoreId) -> bool {
        self.change(|kept| kept.stores.remove(&store.to_string()).is_some())
    }

    /// `store` was used, after it failed for `why`: that failure is
    /// cleared, and any other kept, as is one since which a put of Copies
    /// failed. Returns whether one was cleared.
    pub fn store_cleared(&self, store: StoreId, why: &str) -> bool {
        self.change(|kept| {
            let id = store.to_string();
            let failing = (kept.stores.get(&id)).is_some_and(|o| o.why == why && !o.put);
            failing && kept.stores.remove(&id).is_some()
        })
    }

    /// `store` cannot be used, for `why`. Returns whether that is news.
    pub fn store_failed(&self, store: StoreId, why: &fridrive_store::Error) -> bool {
        let kind = kind_of(why);
        let why = why.to_string();
        self.change(|kept| {
            let mut outage = kept.stores.remove(&store.to_string());
            let news = failed(&mut outage, kind, &why);
            kept.stores.insert(store.to_string(), outage.expect("set"));
            news
        })
    }

    /// A put of Copies to `store`, which is failing, failed, whatever the
    /// reason: see [`Health::put_failing`].
    pub fn store_put_failed(&self, store: StoreId) {
        self.change(|kept| {
            if let Some(o) = kept.stores.get_mut(&store.to_string()) {
                o.put = true;
            }
        })
    }

    /// Whether `store` is failing since a put of Copies to it failed, and
    /// no put it answered followed.
    pub fn put_failing(&self, store: StoreId) -> bool {
        (self.lock().stores.get(&store.to_string())).is_some_and(|o| o.put)
    }

    /// `store` is no longer taken as failing a put of Copies, as a disk
    /// usable again: what it fails for is kept until it is used.
    pub fn put_forgotten(&self, store: StoreId) {
        self.change(|kept| {
            if let Some(o) = kept.stores.get_mut(&store.to_string()) {
                o.put = false;
            }
        })
    }

    /// `store`, which is failing, was found there all the same, as a disk
    /// that is full, or plugged back in: it is not gone, and no warning
    /// that it is to be retired stands. Kept at most every
    /// `SEEN_KEPT_EVERY` while nothing warns, so a disk asked every few
    /// seconds does not write the file each time.
    pub fn store_seen(&self, store: StoreId) {
        let now = now_ms();
        let every = SEEN_KEPT_EVERY.as_millis() as u64;
        self.change(|kept| {
            if let Some(o) = kept.stores.get_mut(&store.to_string())
                && (o.noticed_ms.is_some()
                    || o.seen_ms
                        .is_none_or(|seen| now.saturating_sub(seen) >= every))
            {
                o.seen_ms = Some(now);
                o.noticed_ms = None;
            }
        })
    }

    /// `fri status` warns that `store`, which is failing, is to be
    /// retired, and has for `ran` more of the Agent's running time. Returns
    /// for how long it has warned in all, and whether the warning is news.
    pub fn notice(&self, store: StoreId, ran: Duration) -> Option<(u64, bool)> {
        self.change(|kept| {
            let o = kept.stores.get_mut(&store.to_string())?;
            let news = o.noticed_ms.is_none();
            let total = o.noticed_ms.unwrap_or(0) + ran.as_millis() as u64;
            o.noticed_ms = Some(total);
            Some((total, news))
        })
    }

    /// `store`, due to be retired, holds the only Copy of `versions`
    /// Versions.
    pub fn holds_only(&self, store: StoreId, versions: u64) {
        self.change(|kept| {
            if let Some(o) = kept.stores.get_mut(&store.to_string()) {
                o.only_copies = versions;
            }
        })
    }

    /// Forgets every Store but `stores`, as those retired.
    pub fn keep_stores(&self, stores: &[StoreId]) {
        let keep: Vec<String> = stores.iter().map(StoreId::to_string).collect();
        self.change(|kept| {
            kept.stores.retain(|id, _| keep.contains(id));
            kept.catalogs.retain(|id, _| keep.contains(id));
            kept.checks.retain(|id, _| keep.contains(id));
            kept.unchecked.retain(|id, _| keep.contains(id));
        });
    }

    /// `store`, which is failing, is tried next at `retry_ms`, or at a time
    /// not known (`None`), as a disk is when it is usable again.
    pub fn store_retries(&self, store: StoreId, retry_ms: Option<u64>) {
        self.change(|kept| {
            if let Some(o) = kept.stores.get_mut(&store.to_string()) {
                o.retry_ms = retry_ms;
            }
        })
    }

    /// Wakes after anything kept here changes, coalesced as the Catalog's
    /// `changes` are.
    pub fn changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.0.changed.subscribe()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        lock(&self.0.kept)
    }

    /// Changes what is kept, and has it written out when a failure
    /// changed, or when only sync times did and `SYNCS_KEPT_EVERY` passed.
    fn change<T>(&self, f: impl FnOnce(&mut Kept) -> T) -> T {
        let (result, failures_changed, changed) = {
            let mut kept = self.lock();
            let before = kept.clone();
            let result = f(&mut kept);
            (result, !kept.same_failures(&before), *kept != before)
        };
        if changed {
            self.0.changed.send_replace(());
        }
        let due = lock(&self.0.written).is_none_or(|at| at.elapsed() >= SYNCS_KEPT_EVERY);
        if failures_changed || (changed && due) {
            *lock(&self.0.written) = Some(Instant::now());
            let inner = self.0.clone();
            match tokio::runtime::Handle::try_current() {
                Ok(runtime) => drop(runtime.spawn_blocking(move || inner.write())),
                Err(_) => inner.write(),
            }
        }
        result
    }
}

impl StoresHealth {
    /// Since when this Device cannot use `store`, or check it, if it cannot,
    /// and when it is tried next, if that is still to come. While both fail,
    /// what fails for the whole Store is said, since the first of them.
    pub fn store(&self, store: StoreId) -> Option<Failing> {
        let id = store.to_string();
        let used = self.kept.stores.get(&id).cloned();
        let checked = self.kept.checks.get(&id).cloned();
        let since_ms = (used.iter().chain(&checked)).map(|o| o.since_ms).min()?;
        let mut failing = Failing::from(used.or(checked)?);
        failing.since_ms = since_ms;
        failing.retry_ms = failing.retry_ms.filter(|&ms| ms > now_ms());
        Some(failing)
    }

    /// Since when this Device cannot use `store`, when that is over
    /// `ALERT_AFTER` ago: an Alert.
    pub fn alert(&self, store: StoreId) -> Option<Failing> {
        let after = self.alert_after.as_millis() as u64;
        self.store(store)
            .filter(|f| now_ms().saturating_sub(f.since_ms) >= after)
    }

    /// Since when `store`, which is there, has refused Catalog Copies, and
    /// why, when that is over `CATALOG_ALERT_AFTER` ago: an Alert.
    pub fn catalog_alert(&self, store: StoreId) -> Option<(u64, String)> {
        let after = self.catalog_alert_after.as_millis() as u64;
        let refused = self.kept.catalogs.get(&store.to_string()).cloned()?;
        (now_ms().saturating_sub(refused.since_ms) >= after)
            .then_some((refused.since_ms, refused.why))
    }

    /// The Copies in `store` that no check can tell now.
    pub fn unchecked(&self, store: StoreId) -> Option<Unchecked> {
        self.kept.unchecked.get(&store.to_string()).cloned()
    }

    /// Those of `unchecked`, when that is over `CATALOG_ALERT_AFTER` ago: an
    /// Alert.
    pub fn unchecked_alert(&self, store: StoreId) -> Option<Unchecked> {
        let after = self.catalog_alert_after.as_millis() as u64;
        self.unchecked(store)
            .filter(|u| now_ms().saturating_sub(u.since_ms) >= after)
    }

    /// Since when this Device has not reached `store`, while it fails: since
    /// it began failing, or since it was last found there all the same
    /// (`store_seen`). `None` while it does not fail.
    pub fn unseen_since(&self, store: StoreId) -> Option<u64> {
        let o = self.kept.stores.get(&store.to_string())?;
        Some(o.since_ms.max(o.seen_ms.unwrap_or(0)))
    }

    /// For how long, counted while the Agent ran, `fri status` has warned
    /// that `store` is to be retired, if it does.
    pub fn noticed(&self, store: StoreId) -> Option<u64> {
        self.kept.stores.get(&store.to_string())?.noticed_ms
    }

    /// Of how many Versions `store` holds the only Copy, as the Mover found
    /// when it was last due to be retired: 0 if none, or never due.
    pub fn only_copies(&self, store: StoreId) -> u64 {
        (self.kept.stores.get(&store.to_string())).map_or(0, |o| o.only_copies)
    }
}

impl Inner {
    /// Writes what is kept now, whole, to the file. A file that cannot be
    /// written is said each time; the Agent goes on without it.
    fn write(&self) {
        let _one_at_a_time = lock(&self.writing);
        let json = serde_json::to_vec(&*lock(&self.kept)).expect("health serialises");
        if let Err(e) = crate::durable::write(&self.path, &json) {
            eprintln!("fridrive-agent: cannot write {}: {e}", self.path.display());
        }
    }
}

impl Kept {
    /// Whether `other` holds the same failures, whatever its sync times, but
    /// for a Device's first.
    fn same_failures(&self, other: &Kept) -> bool {
        let failures = |kept: &Kept| {
            let devices: Vec<_> = (kept.devices.iter())
                .map(|(d, link)| {
                    let synced = link.last_sync_ms.is_some();
                    (d.clone(), synced, link.failing.clone(), link.held_back)
                })
                .collect();
            // What is seen and noticed of a Store is kept with the sync
            // times, as it changes at every look while a Store fails.
            let mut stores = kept.stores.clone();
            for o in stores.values_mut() {
                o.seen_ms = None;
                o.noticed_ms = o.noticed_ms.map(|_| 0);
            }
            (
                devices,
                stores,
                kept.catalogs.clone(),
                kept.checks.clone(),
                kept.unchecked.clone(),
            )
        };
        failures(self) == failures(other)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a Store failing for `why` is said to fail for.
fn kind_of(why: &fridrive_store::Error) -> FailingKind {
    use fridrive_store::{Error, Unusable};
    match why {
        Error::Unusable(Unusable::NotThere, _) => FailingKind::NotThere,
        Error::Unusable(Unusable::AnotherStore, _) => FailingKind::AnotherStore,
        Error::Unusable(Unusable::TakesNoWrites, _) => FailingKind::TakesNoWrites,
        Error::Unusable(Unusable::Full, _) => FailingKind::Full,
        Error::SignedOut => FailingKind::SignedOut,
        Error::Differs(_) | Error::Stopped | Error::NoCatalogCopy(_) | Error::Failed(_) => {
            FailingKind::Other
        }
    }
}

/// Notes a failure of `kind`, for `why`, keeping since when it has been
/// failing. Returns whether it is news: the kind alone is not, as for a
/// failure kept from before kinds, which takes its kind here.
fn failed(outage: &mut Option<Outage>, kind: FailingKind, why: &str) -> bool {
    match outage {
        Some(o) if o.why == why => {
            o.kind = kind;
            false
        }
        Some(o) => {
            o.why = why.to_owned();
            o.kind = kind;
            true
        }
        None => {
            *outage = Some(Outage {
                since_ms: now_ms(),
                kind,
                why: why.to_owned(),
                retry_ms: None,
                put: false,
                seen_ms: None,
                noticed_ms: None,
                only_copies: 0,
            });
            true
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_failing_for_another_reason_is_not_cleared() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("health.json");
        let health = Health::open(path.clone());
        let store = StoreId::new();

        // The Catalog's Copy found the disk gone; the Mover then found it
        // too full for a pack. A Catalog Copy put since clears nothing.
        assert!(health.store_failed(store, &fridrive_store::Error::Failed("not there".into())));
        assert!(health.store_failed(store, &fridrive_store::Error::Failed("disk full".into())));
        assert!(!health.store_cleared(store, "not there"));
        assert_eq!(health.stores().store(store).unwrap().why, "disk full");

        // What failed for that reason is cleared, and the file says so.
        assert!(health.store_cleared(store, "disk full"));
        assert_eq!(health.stores().store(store), None);
        assert_eq!(Health::open(path).stores().store(store), None);
    }

    #[test]
    fn a_failure_kept_from_before_kinds_takes_its_kind_when_it_fails_again() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("health.json");
        let store = StoreId::new();
        let why = "the Store /media/b is not there; is its disk connected?";
        std::fs::write(
            &path,
            serde_json::json!({"stores": {store.to_string(): {"since_ms": 1, "why": why}}})
                .to_string(),
        )
        .unwrap();
        let health = Health::open(path.clone());
        assert_eq!(
            health.stores().store(store).unwrap().kind,
            FailingKind::Other
        );

        let again = fridrive_store::Error::Unusable(fridrive_store::Unusable::NotThere, why.into());
        assert!(
            !health.store_failed(store, &again),
            "the same failure is no news"
        );
        let failing = health.stores().store(store).unwrap();
        assert_eq!((failing.kind, failing.since_ms), (FailingKind::NotThere, 1));
        assert_eq!(
            Health::open(path).stores().store(store).unwrap().kind,
            FailingKind::NotThere
        );
    }

    #[test]
    fn a_failed_put_is_kept_until_the_store_is_used() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("health.json");
        let health = Health::open(path.clone());
        let store = StoreId::new();

        // A put failed; the Catalog's Copy then found the Store gone. A
        // Catalog Copy put since clears neither, nor does a restart.
        assert!(health.store_failed(store, &fridrive_store::Error::Failed("no room left".into())));
        health.store_put_failed(store);
        assert!(health.store_failed(store, &fridrive_store::Error::Failed("not there".into())));
        assert!(!health.store_cleared(store, "not there"));
        let health = Health::open(path.clone());
        assert!(health.put_failing(store));

        // Forgotten, the put no longer holds the failure; used, nothing is
        // left.
        health.put_forgotten(store);
        assert!(!health.put_failing(store));
        assert_eq!(health.stores().store(store).unwrap().why, "not there");
        health.store_put_failed(store);
        assert!(health.store_reached(store));
        assert!(!Health::open(path).put_failing(store));
    }

    #[test]
    fn a_failed_check_is_kept_since_it_began_until_one_goes_through() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("health.json");
        let store = StoreId::new();
        let kept = serde_json::json!({"since_ms": 1, "kind": "unchecked", "why": "no answer"});
        std::fs::write(
            &path,
            serde_json::json!({"checks": {store.to_string(): kept}}).to_string(),
        )
        .unwrap();
        let health = Health::open(path);
        assert!(!health.check_failed(store, "no answer", now_ms() + 60_000));
        assert!(health.stores().store(store).unwrap().retry_ms.is_some());

        // A put that fails is what is said, with no later beginning; used
        // again, the Store still cannot be checked.
        let full = fridrive_store::Error::Unusable(fridrive_store::Unusable::Full, "full".into());
        assert!(health.store_failed(store, &full));
        let failing = |kind| {
            let failing = health.stores().store(store).unwrap();
            assert_eq!((failing.kind, failing.since_ms), (kind, 1));
        };
        failing(FailingKind::Full);
        assert!(health.store_reached(store));
        failing(FailingKind::Unchecked);

        assert!(health.check_went_through(store));
        assert_eq!(health.stores().store(store), None);
    }

    #[test]
    fn copies_left_unchecked_are_kept_since_the_first_until_a_check_leaves_none() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("health.json");
        let store = StoreId::new();
        let kept = serde_json::json!({"since_ms": 1, "copies": 3, "why": "damaged"});
        std::fs::write(
            &path,
            serde_json::json!({"unchecked": {store.to_string(): kept}}).to_string(),
        )
        .unwrap();
        let health = Health::open(path.clone());
        assert_eq!(health.stores().unchecked_alert(store).unwrap().since_ms, 1);
        // Fewer, and for another reason: still the same.
        assert!(!health.left_unchecked(store, Some((2, "half put".into()))));
        let left = Health::open(path.clone())
            .stores()
            .unchecked_alert(store)
            .unwrap();
        assert_eq!((left.since_ms, left.copies), (1, 2));
        assert_eq!(left.why, "half put");
        // The Store itself is used as ever.
        assert_eq!(health.stores().store(store), None);

        let before = health.stores();
        health.left_unchecked(store, None);
        // One answer goes by one moment, whatever a check finds meanwhile.
        assert_eq!(before.unchecked(store), before.unchecked_alert(store));
        assert_eq!(before.unchecked(store), Some(left));
        assert_eq!(Health::open(path).stores().unchecked(store), None);
        // Anew, it is no Alert at once.
        assert!(health.left_unchecked(store, Some((1, "damaged".into()))));
        assert_eq!(health.stores().unchecked(store).unwrap().copies, 1);
        assert_eq!(health.stores().unchecked_alert(store), None);
    }

    #[test]
    fn a_device_heard_of_through_a_third_is_not_passed_over() {
        let home = tempfile::tempdir().unwrap();
        let health = Health::open(home.path().join("health.json"));
        let device = DeviceId([9; 32]);
        let day = ALERT_AFTER.as_millis() as u64;

        // Never synced with here, nor failing: only what the Catalog heard
        // of it by any path counts.
        let recent = health.passed_over_in(device, Some(now_ms() - 1_000));
        assert!(recent.is_some_and(|left| !left.is_zero()), "{recent:?}");
        assert!(!health.passed_over(device, Some(now_ms() - 1_000)));
        assert!(health.passed_over(device, Some(now_ms() - 2 * day)));

        // Not reached from here, a change heard of through a third keeps
        // it from being passed over; a sync here does too.
        assert!(health.sync_failed(device, "not reached"));
        assert!(!health.passed_over(device, Some(now_ms() - 1_000)));
        health.synced(device, false);
        assert!(!health.passed_over(device, Some(now_ms() - 2 * day)));
    }

    /// A Device that joined counts on no last-resort Copy until a sync ended
    /// level, so that one did outlasts a stop right after; when the last one was
    /// need not.
    #[test]
    fn the_first_sync_with_a_device_is_written_at_once() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("health.json");
        let health = Health::open(path.clone());
        let device = DeviceId([9; 32]);
        // Written now, so not again soon for a time alone.
        assert!(health.sync_failed(device, "not reached"));
        assert!(Health::open(path.clone()).never_synced());
        // It reached this one, which still cannot reach it.
        health.synced(device, false);
        assert!(!Health::open(path).never_synced());
    }

    /// Shown for the run only, but known at the next too, until its changes are
    /// taken in.
    #[test]
    fn that_changes_of_a_device_are_held_back_outlasts_the_run() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("health.json");
        let device = DeviceId([9; 32]);
        let report = |held_back: Vec<Reason>, taken: &[DeviceId]| MergeReport {
            added: 0,
            rewound: 0,
            held_back: (held_back.into_iter())
                .map(|reason| fridrive_catalog::HeldBack { device, reason })
                .collect(),
            forged: 0,
            taken_from: taken.iter().copied().collect(),
        };
        let health = Health::open(path.clone());
        health.synced(device, false);
        health.merged(&report(vec![Reason::NotApproved], &[]));
        assert!(!health.lacks_changes_of(device));
        health.merged(&report(vec![Reason::Ahead], &[device]));
        assert!(health.lacks_changes_of(device));

        let health = Health::open(path.clone());
        assert_eq!(health.held_back(device), None);
        assert!(health.lacks_changes_of(device));
        // A sync that brings none of them says nothing of them.
        health.synced(device, false);
        health.merged(&report(vec![], &[DeviceId([8; 32])]));
        assert!(health.lacks_changes_of(device));
        health.merged(&report(vec![], &[device]));
        assert!(!health.lacks_changes_of(device));
        assert!(!Health::open(path).lacks_changes_of(device));
        health.merged(&report(vec![Reason::Unreadable], &[]));
        health.holds_changes_of(device);
        assert!(!health.lacks_changes_of(device));
        assert_eq!(health.held_back(device), None);
    }
}
