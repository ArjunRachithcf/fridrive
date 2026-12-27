//! Has the Vault forget the Versions this Device let go of in it (ADR
//! 0025) while holding it only briefly.
//!
//! Every other Version the Catalog knows is kept, whatever its File, as
//! Files added beside one another share a key and so chunks (ADR 0011).
//! Reading them all takes long on a large Library, so it is done first,
//! with the Vault free ([`read`]): only the chunks they share with the
//! Versions let go are kept in memory. Then, with the Vault held
//! ([`finish`]), what may have changed meanwhile is read again: whether
//! the Device stopped, the Jobs open, which Versions let go are held here
//! again or lost by another Device's word, and the Versions recorded since,
//! found by their ids alone. A Version written meanwhile is either
//! recorded by then, and so read again, or not settled yet, and so kept by
//! the Vault itself.
//!
//! Chunks the Vault pinned, as it held them before it counted its writes,
//! go only on the Catalog's word, and only once [`show_whole`] has shown
//! the Catalog lacks no change of this Device's that another Catalog holds,
//! the old chunk wait has gone by since, and it still holds what it held
//! then. Pinned chunks no Version names, left by crashes and torn reads,
//! go then too ([`forget_leftovers`]) (ADR 0027).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use fridrive_catalog::{
    AllVersions, Catalog, DeviceId, Devices, Frontier, Heads, HeldIn, JobKind, Jobs, LostByAnother,
    OpBatch, Removed, RemovedBy, RetiredStores, StoreId, StoreKind, StoreRecord, Stores,
    VersionById, VersionId, VersionIds,
};
use fridrive_vault::{Boot, Forgetting, Forgot, Naming, Vault, Version, WholeAt};

/// The Versions read from the Catalog a page at a time.
const PAGE: u32 = 1_000;
/// A day, in ms.
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// The most of the wall clock's time one try counts as waited: a clock
/// set forward, or a Device asleep or off, counts no more (ADR 0027).
const WAIT_STEP_MS: u64 = DAY_MS;
/// How far ahead of the wall clock the time the Catalog was shown whole
/// may be before the clock counts as set back.
const CLOCK_SLACK_MS: u64 = 60 * 60 * 1000;
/// What a try may count beyond the time since the Device started moved,
/// for the two clocks' ticks.
const STEP_SLACK_MS: u64 = 1000;

/// This Device, as forgetting in its Vault needs it.
pub(crate) struct ThisDevice<'a> {
    pub catalog: &'a Catalog,
    pub vault: &'a Mutex<Vault>,
    pub device: DeviceId,
    /// The Store that is this Device's Vault.
    pub vault_store: StoreId,
    /// Whether a Store other than the Vault is one this Device puts packs
    /// into, so a worker of its may be putting one of the Vault's now.
    pub reaches: &'a dyn Fn(&StoreRecord) -> bool,
    /// The wall clock, in ms since the epoch, as the Catalog dates changes.
    pub now: &'a dyn Fn() -> u64,
    /// The other Devices, as the Links know them in this run.
    pub peers: &'a dyn Peers,
    /// This start of the Device, and how long since it (`wake::boot`).
    pub boot: &'a dyn Fn() -> Boot,
}

/// The most of the wall clock's time a try may count as waited, at `now`,
/// since the last at `last` (ADR 0027): as much as the clock that runs on
/// while the Device sleeps moved, so a wall clock set back and forth counts
/// nothing more; up to `WAIT_STEP_MS` once a start, as nothing tells how
/// long the Device was off.
fn most_waited(last: &Boot, now: &Boot) -> u64 {
    match last.id == now.id {
        true => (now.ms.saturating_sub(last.ms))
            .saturating_add(STEP_SLACK_MS)
            .min(WAIT_STEP_MS),
        false => WAIT_STEP_MS,
    }
}

/// What forgetting did.
#[derive(Debug)]
pub(crate) struct Forgotten {
    pub forgot: Forgot,
    /// The Versions let go that leave the list: forgotten, or held here
    /// again.
    pub done: HashSet<VersionId>,
}

/// What [`read`] found with the Vault free.
pub(crate) struct Read {
    /// Versions let go, held here again.
    again: HashSet<VersionId>,
    /// Versions let go to forget, as far as was read.
    gone: HashSet<VersionId>,
    plan: Forgetting,
    /// The id of every Version read.
    seen: HashSet<VersionId>,
    /// Pinned chunks go on the Catalog's word.
    whole: bool,
}

/// Forgets the Versions of `let_go` it may: [`read`], then [`finish`].
/// `None` on a Device that stopped (ADR 0010) or was removed.
pub(crate) fn forget(
    here: &ThisDevice,
    let_go: &HashSet<VersionId>,
) -> Result<Option<Forgotten>, String> {
    match read(here, let_go)? {
        Waiting::Stopped => Ok(None),
        Waiting::Nothing(again) => Ok(Some(Forgotten {
            forgot: Forgot::default(),
            done: again,
        })),
        Waiting::Read(read) => finish(here, *read),
    }
}

/// What [`read`] leaves to do.
pub(crate) enum Waiting {
    Stopped,
    /// Nothing to forget now; these are held here again.
    Nothing(HashSet<VersionId>),
    Read(Box<Read>),
}

/// Reads the Catalog with the Vault free, but for a moment to start
/// forgetting.
pub(crate) fn read(here: &ThisDevice, let_go: &HashSet<VersionId>) -> Result<Waiting, String> {
    let catalog = here.catalog;
    if stopped(here)? {
        return Ok(Waiting::Stopped);
    }
    let held = (catalog.read(HeldIn {
        store: here.vault_store,
        versions: let_go.iter().copied().collect(),
    }))
    .map_err(fail)?;
    let (busy, lost) = (busy(here)?, lost_by_another(here)?);
    // Held here again, as when `fri get` brought it back, it is no longer
    // let go. One a worker may be putting, or that another Device's word
    // last says lost, waits on the list: this Device may record it again
    // (`held_again`).
    let again: HashSet<VersionId> = let_go.intersection(&held).copied().collect();
    let gone: HashSet<VersionId> = (let_go.iter().copied())
        .filter(|v| !held.contains(v) && !busy.contains(v) && !lost.contains(v))
        .collect();
    if gone.is_empty() {
        return Ok(Waiting::Nothing(again));
    }
    let whole = whole(here)?;
    let mut known = HashMap::new();
    for v in &gone {
        if let Some(recorded) = catalog.read(VersionById(*v)).map_err(fail)? {
            known.insert(*v, parsed(*v, &recorded.content)?);
        }
    }
    // Each by its id: two Versions with the same contents are two, and one
    // let go again after a crash is the same one (ADR 0025).
    let dropped: Vec<([u8; 16], Version)> = (known.iter())
        .map(|(v, version)| (v.0, version.clone()))
        .collect();
    let mut plan = (lock(here.vault).forgetting(&dropped, whole)).map_err(|e| e.to_string())?;
    // Every other Version the Catalog knows is kept, whatever its File: a
    // Version held here, lost by another Device's word, or nowhere at all
    // costs only space.
    let mut seen = HashSet::new();
    let mut after = None;
    loop {
        let page = (catalog.read(AllVersions { after, limit: PAGE })).map_err(fail)?;
        for recorded in &page {
            seen.insert(recorded.version);
            if !gone.contains(&recorded.version) {
                let version = parsed(recorded.version, &recorded.content)?;
                plan.keep(&version).map_err(|e| e.to_string())?;
            }
        }
        match page.last() {
            Some(last) if page.len() == PAGE as usize => after = Some(last.version),
            _ => break,
        }
    }
    Ok(Waiting::Read(Box::new(Read {
        again,
        gone,
        plan,
        seen,
        whole,
    })))
}

/// Holds the Vault, reads again what may have changed since `read`, and
/// forgets. `None` on a Device that stopped or was removed meanwhile.
pub(crate) fn finish(here: &ThisDevice, read: Read) -> Result<Option<Forgotten>, String> {
    let Read {
        mut again,
        gone,
        mut plan,
        seen,
        whole: was_whole,
    } = read;
    let catalog = here.catalog;
    if was_whole && !whole(here)? {
        return Err("the Catalog no longer holds what it held when shown whole".into());
    }
    let mut vault = lock(here.vault);
    if stopped(here)? {
        return Ok(None);
    }
    let held = (catalog.read(HeldIn {
        store: here.vault_store,
        versions: gone.iter().chain(&again).copied().collect(),
    }))
    .map_err(fail)?;
    let (busy, lost) = (busy(here)?, lost_by_another(here)?);
    // Held here now: one held when read but let go again since stays on
    // the list.
    again = held.clone();
    let mut still = HashSet::new();
    for v in gone {
        if !held.contains(&v) && !busy.contains(&v) && !lost.contains(&v) {
            still.insert(v);
        } else {
            // Held again, being put, or lost by another's word since: kept,
            // and not let go.
            plan.spare(v.0);
        }
    }
    // Recorded since, by this Device or another.
    for v in (catalog.read(VersionIds).map_err(fail)?).difference(&seen) {
        if let Some(recorded) = catalog.read(VersionById(*v)).map_err(fail)? {
            plan.keep(&parsed(*v, &recorded.content)?)
                .map_err(|e| e.to_string())?;
        }
    }
    let mut busy_versions = Vec::new();
    for v in &busy {
        let recorded = (catalog.read(VersionById(*v)).map_err(fail)?)
            .ok_or("the Catalog has no such Version")?;
        busy_versions.push(parsed(*v, &recorded.content)?);
    }
    let forgot = (vault.forget(plan, &busy_versions)).map_err(|e| e.to_string())?;
    drop(vault);
    // Forgotten, unless a read held some back, or a pack that could not be
    // read now holds chunks of theirs (#201): they wait for the next try.
    if !forgot.waiting {
        still.retain(|v| !forgot.unread_let_go.contains(&v.0));
        again.extend(still);
    }
    Ok(Some(Forgotten {
        forgot,
        done: again,
    }))
}

/// Whether pinned chunks go on the Catalog's word now: it was shown
/// whole, that still counts, and the Catalog holds every change it held
/// then, the very same (ADR 0027).
pub(crate) fn whole(here: &ThisDevice) -> Result<bool, String> {
    let Some(at) = shown(here)? else {
        return Ok(false);
    };
    Ok(waited(here, &at)? == Shown::Whole && rolled_back(here)?.is_none())
}

/// What the Vault kept of the Catalog being shown whole, if that still
/// counts and the Catalog still holds every change it held then, the very
/// same.
fn shown(here: &ThisDevice) -> Result<Option<WholeAt>, String> {
    let at = lock(here.vault).whole_at().map_err(|e| e.to_string())?;
    let Some(at) = at.filter(|w| w.counts) else {
        return Ok(None);
    };
    let heads = Heads::from_bytes(&at.heads).map_err(fail)?;
    Ok((here.catalog.holds_heads(&heads).map_err(fail)?).then_some(at))
}

/// Whether the old chunk wait has gone by since the Catalog was shown
/// whole, as `at` counted it waited: `Whole` if so, else when it will, if
/// ever and if the clock runs on.
fn waited(here: &ThisDevice, at: &WholeAt) -> Result<Shown, String> {
    let days = lock(here.vault)
        .old_chunk_wait()
        .map_err(|e| e.to_string())?;
    Ok(match days {
        None => Shown::Waiting(None),
        Some(days) => {
            let wait = u64::from(days) * DAY_MS;
            match at.waited_ms >= wait {
                true => Shown::Whole,
                false => Shown::Waiting(Some((here.now)().saturating_add(wait - at.waited_ms))),
            }
        }
    })
}

/// Has the Vault doubt the Catalog was shown whole, when it no longer
/// holds what it held then, as one restored from a backup: so it must be
/// shown whole again, and the wait starts again, even once it holds it
/// again. The Agent does it at every start, before any sync.
pub(crate) fn doubt_if_behind(catalog: &Catalog, vault: &mut Vault) -> Result<(), String> {
    let Some(at) = vault.whole_at().map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let heads = Heads::from_bytes(&at.heads).map_err(fail)?;
    if at.counts && !catalog.holds_heads(&heads).map_err(fail)? {
        vault.doubt_whole().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// How many Versions let go, some of whose chunks only a pin kept, wait
/// for the Catalog to be shown whole: none once it is.
pub(crate) fn waiting_on_whole(here: &ThisDevice) -> Result<usize, String> {
    let held = lock(here.vault).pin_held().map_err(|e| e.to_string())?;
    Ok(match held.is_empty() || whole(here)? {
        true => 0,
        false => held.len(),
    })
}

/// The Versions let go, some of whose chunks only a pin kept, once the
/// Catalog is whole: to list as let go again, so they are forgotten on its
/// word, then to give to `Vault::relisted`.
pub(crate) fn to_let_go_again(here: &ThisDevice) -> Result<Vec<VersionId>, String> {
    let held = lock(here.vault).pin_held().map_err(|e| e.to_string())?;
    if held.is_empty() || !whole(here)? {
        return Ok(Vec::new());
    }
    Ok(held.into_iter().map(VersionId).collect())
}

/// The Catalog Copies, and letters (ADR 0014), in the Stores this Device
/// reaches.
pub(crate) trait CatalogCopies {
    /// Fails unless `store` can be read now.
    fn reach(&self, store: &StoreRecord) -> Result<(), String>;
    /// Every Catalog Copy, of every generation, `store` holds that opens,
    /// and every letter in it that opens, each as the change log it gives.
    fn read(&self, store: &StoreRecord) -> Result<Vec<Vec<u8>>, String>;
}

/// The other Devices as this Device's Links know them in this run of the
/// Agent.
pub(crate) trait Peers {
    /// What `device` said at the last sync round this Device asked of it
    /// since the Agent started: its Frontier when the round started, and
    /// the newest change of each Device it held once it took this one's
    /// in, if it said (one from before #171 does not).
    fn last_round(&self, device: DeviceId) -> Option<(Frontier, Option<Heads>)>;
    /// Every Device heard of in this run that may hold a change this
    /// Catalog lacks, wherever it is named: every Device that asked to
    /// sync or wrote a letter, and every one kept in `addresses.json`;
    /// `None` when more were heard than the Links keep.
    fn heard(&self) -> Option<Vec<DeviceId>>;
}

/// Why the Catalog is not shown whole (ADR 0027).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotWhole {
    /// This Device stopped (ADR 0010).
    Stopped,
    /// The Catalog lacks what it held when it was last shown whole.
    Behind,
    /// A Device in the Library has not shown it in this run.
    NotShown(DeviceId),
    /// A Device seen or heard of that the Catalog does not name.
    Unknown(DeviceId),
    /// A Device removed by another, or whose removal does not tell.
    Removed(DeviceId),
    /// A Store seen that the Catalog does not name.
    UnknownStore(StoreId),
    /// More Devices were heard of in this run than the Links keep.
    HeardTooMany,
    /// The wall clock is well before when the Catalog was shown whole.
    ClockSetBack,
}

impl std::fmt::Display for NotWhole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotWhole::Stopped => write!(f, "this Device stopped"),
            NotWhole::Behind => write!(
                f,
                "the Catalog lacks changes it held when it was last shown whole, as when \
                 restored from a backup"
            ),
            NotWhole::NotShown(d) => write!(
                f,
                "Device {d} has not shown it holds no change this Catalog lacks since the \
                 Agent started"
            ),
            NotWhole::Unknown(d) => write!(
                f,
                "Device {d} was seen, but the Catalog does not name it, as when restored \
                 from a backup"
            ),
            NotWhole::Removed(d) => write!(
                f,
                "Device {d} was removed, and may hold a change of this Device's the Catalog \
                 lacks"
            ),
            NotWhole::UnknownStore(s) => write!(
                f,
                "Store {s} was seen, but the Catalog does not name it, as when restored \
                 from a backup"
            ),
            NotWhole::ClockSetBack => write!(
                f,
                "the clock was set back to before the Catalog was shown whole"
            ),
            NotWhole::HeardTooMany => write!(
                f,
                "more Devices asked to sync or wrote letters since the Agent started than \
                 it keeps"
            ),
        }
    }
}

/// What a try to show the Catalog whole found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shown {
    /// Shown whole, and the old chunk wait has gone by since.
    Whole,
    /// Shown whole, and the old chunk wait goes by at this time, in ms
    /// since the epoch, or never.
    Waiting(Option<u64>),
    /// Not whole, and whether every Catalog Copy was read to tell.
    Not(NotWhole, bool),
}

/// Keeps in the Vault, for good, every Device and Store the Catalog names,
/// removed and retired ones too, so a Catalog restored from a backup made
/// before one was named cannot leave it out of [`show_whole`] (ADR 0027).
/// The Mover does it whenever they change.
pub(crate) fn note_seen(here: &ThisDevice) -> Result<(), String> {
    let (devices, stores) = named(here)?;
    let devices: Vec<[u8; 32]> = devices.iter().map(|d| d.0).collect();
    let stores: Vec<[u8; 16]> = stores.iter().map(|s| s.0).collect();
    (lock(here.vault).saw(&devices, &stores)).map_err(|e| e.to_string())
}

/// Every Device and Store the Catalog names, removed and retired ones too.
pub(crate) fn named(here: &ThisDevice) -> Result<(Vec<DeviceId>, Vec<StoreId>), String> {
    let catalog = here.catalog;
    let mut devices = catalog.read(Devices).map_err(fail)?;
    devices.extend(catalog.read(Removed).map_err(fail)?);
    let mut stores: Vec<StoreId> = (catalog.read(Stores).map_err(fail)?.iter())
        .map(|s| s.store)
        .collect();
    stores.extend(catalog.read(RetiredStores).map_err(fail)?);
    Ok((devices, stores))
}

/// Shows the Catalog whole, and has the Vault keep that and when, when it
/// lacks no change that any other Catalog holds of a Device this Vault
/// was opened for (ADR 0027). The cheap checks come first, then every
/// Catalog Copy is read:
///
/// - the Device has not stopped (ADR 0010), and its Catalog holds what it
///   held when last shown whole, if it was;
/// - every Device the Vault, the Catalog or the Links ever saw is in the
///   Catalog, and every other one in the Library showed at its last sync
///   round this run that it holds no change this Catalog lacks (`peers`),
///   but one removed by this Device itself while the Vault was opened for
///   no other, which no Device sends this Device's changes made after that
///   removal, and holds none before it the Catalog lacks;
/// - every Store the Vault ever saw is in the Catalog;
/// - every Catalog Copy, of every generation, and every letter that opens
///   in each Store this Device reaches (`copies`) is taken in, and shows
///   none.
///
/// Once shown whole, pinned chunks wait the old chunk wait. Meanwhile each
/// try checks again only what shows a rollback: the Device has not
/// stopped, its Catalog still holds what it held then, and it names every
/// Device and Store seen or heard of. One that fails has the Vault doubt
/// it, so it must be shown whole again and the wait starts again.
///
/// A change no Catalog holds names Versions no Device can ever read, so
/// their chunks go on the Catalog's word as nobody's. Pinned chunks of the
/// others go only when the Catalog, which then names them, keeps them no
/// more.
pub(crate) async fn show_whole(
    here: &ThisDevice<'_>,
    copies: &dyn CatalogCopies,
) -> Result<Shown, String> {
    let catalog = here.catalog;
    let peers = here.peers;
    let at = lock(here.vault).whole_at().map_err(|e| e.to_string())?;
    if let Some(at) = at.filter(|w| w.counts) {
        let now = (here.now)();
        let heads = Heads::from_bytes(&at.heads).map_err(fail)?;
        let doubt = if !catalog.holds_heads(&heads).map_err(fail)? {
            Some(NotWhole::Behind)
        } else if at.since_ms > now.saturating_add(CLOCK_SLACK_MS) {
            Some(NotWhole::ClockSetBack)
        } else if stopped(here)? {
            Some(NotWhole::Stopped)
        } else {
            None
        };
        if let Some(not) = doubt {
            lock(here.vault).doubt_whole().map_err(|e| e.to_string())?;
            return Ok(Shown::Not(not, false));
        }
        let boot = (here.boot)();
        let at = (lock(here.vault).count_wait(now, most_waited(&at.boot, &boot), &boot))
            .map_err(|e| e.to_string())?
            .ok_or("the Vault no longer keeps the Catalog shown whole")?;
        // A Device or Store the Catalog does not name holds off what goes
        // while it is heard of: it hands over what it holds when it syncs,
        // and a change of this Device's then stops it (ADR 0010).
        note_seen(here)?;
        if let Some(not) = unknown(here, peers)? {
            return Ok(Shown::Not(not, false));
        }
        return waited(here, &at);
    }
    if let Some(not) = cheap_checks(here, peers)? {
        return Ok(Shown::Not(not, false));
    }
    let retired = catalog.read(RetiredStores).map_err(fail)?;
    let mut read = Vec::new();
    for store in catalog.read(Stores).map_err(fail)? {
        let vault = matches!(store.kind, StoreKind::Vault { .. });
        if !vault && !retired.contains(&store.store) && (here.reaches)(&store) {
            // All reached before any is read, as a read may be long.
            copies.reach(&store)?;
            read.push(store);
        }
    }
    for store in &read {
        for bytes in copies.read(store)? {
            let ops = OpBatch::from_bytes(&bytes).map_err(fail)?;
            // Not told to `Health`: what a Copy holds back, a sync or a
            // letter brings again and tells.
            catalog.merge(ops).await.map_err(fail)?;
        }
    }
    // A Copy may have shown this Device rolled back, or named another.
    note_seen(here)?;
    if let Some(not) = cheap_checks(here, peers)? {
        return Ok(Shown::Not(not, true));
    }
    let heads = catalog.heads(None).map_err(fail)?;
    // Timed once every Catalog Copy is read, which may take long.
    let mut vault = lock(here.vault);
    let now = (here.now)();
    (vault.shown_whole(&heads.to_bytes(), now)).map_err(|e| e.to_string())?;
    let at = (vault.count_wait(now, 0, &(here.boot)()))
        .map_err(|e| e.to_string())?
        .ok_or("not kept")?;
    drop(vault);
    waited(here, &at)
}

/// The first check of [`show_whole`] that fails, but the Catalog Copies.
fn cheap_checks(here: &ThisDevice, peers: &dyn Peers) -> Result<Option<NotWhole>, String> {
    if stopped(here)? {
        return Ok(Some(NotWhole::Stopped));
    }
    if !holds_last_shown(here)? {
        return Ok(Some(NotWhole::Behind));
    }
    note_seen(here)?;
    not_shown(here, peers)
}

/// The first sign that the Catalog shown whole was rolled back, checked
/// before anything pinned goes: this Device stopped (ADR 0010), or a
/// Device or Store seen or heard of is one it does not name.
fn rolled_back(here: &ThisDevice) -> Result<Option<NotWhole>, String> {
    if stopped(here)? {
        return Ok(Some(NotWhole::Stopped));
    }
    unknown(here, here.peers)
}

/// Whether the Catalog holds what it held when last shown whole, or never
/// was: one that does not was restored from before then, and may lack
/// what names Versions at risk.
fn holds_last_shown(here: &ThisDevice) -> Result<bool, String> {
    let at = lock(here.vault).whole_at().map_err(|e| e.to_string())?;
    let Some(at) = at else {
        return Ok(true);
    };
    let before = Heads::from_bytes(&at.heads).map_err(fail)?;
    here.catalog.holds_heads(&before).map_err(fail)
}

/// The pinned chunks no Version the Catalog holds names: left by a crash,
/// a torn read or a write discarded here, or named by a Version no
/// Catalog holds. Read with the Vault free; with the ids of the Versions
/// read.
fn named_leftovers(here: &ThisDevice) -> Result<(Naming, HashSet<VersionId>), String> {
    let mut naming = lock(here.vault).leftovers().map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let mut after = None;
    // A Vault from after #167 pins nothing: no Version to read.
    while naming.unnamed() > 0 {
        let page = (here.catalog.read(AllVersions { after, limit: PAGE })).map_err(fail)?;
        for recorded in &page {
            seen.insert(recorded.version);
            naming.name(&parsed(recorded.version, &recorded.content)?);
        }
        match page.last() {
            Some(last) if page.len() == PAGE as usize => after = Some(last.version),
            _ => break,
        }
    }
    Ok((naming, seen))
}

/// How many pinned chunks no Version the Catalog holds names.
pub(crate) fn leftovers(here: &ThisDevice) -> Result<usize, String> {
    Ok(named_leftovers(here)?.0.unnamed())
}

/// Gives back the space of the pinned chunks no Version the Catalog holds
/// names, once pinned chunks go on its word ([`whole`]): those a crash, a
/// torn read or a write discarded here left, and those of a Version no
/// Catalog holds (ADR 0027). `None` on a Device that stopped, or while
/// they do not go.
pub(crate) fn forget_leftovers(here: &ThisDevice) -> Result<Option<Forgot>, String> {
    if stopped(here)? || !whole(here)? {
        return Ok(None);
    }
    let (mut naming, seen) = named_leftovers(here)?;
    if naming.unnamed() == 0 {
        return Ok(Some(Forgot::default()));
    }
    let catalog = here.catalog;
    if !whole(here)? {
        return Ok(None);
    }
    let mut vault = lock(here.vault);
    if stopped(here)? {
        return Ok(None);
    }
    // Recorded since, by this Device or another.
    for v in (catalog.read(VersionIds).map_err(fail)?).difference(&seen) {
        if let Some(recorded) = catalog.read(VersionById(*v)).map_err(fail)? {
            naming.name(&parsed(*v, &recorded.content)?);
        }
    }
    let mut busy_versions = Vec::new();
    for v in &busy(here)? {
        let recorded = (catalog.read(VersionById(*v)).map_err(fail)?)
            .ok_or("the Catalog has no such Version")?;
        busy_versions.push(parsed(*v, &recorded.content)?);
    }
    let forgot = (vault.forget_leftovers(naming, &busy_versions)).map_err(|e| e.to_string())?;
    Ok(Some(forgot))
}

/// The Devices this Vault was opened for: kept by the Vault since #171,
/// and every Device the Catalog names as having this Vault, as one
/// recovered or rejoined before then.
fn owners(here: &ThisDevice) -> Result<Vec<DeviceId>, String> {
    let vault = lock(here.vault);
    let id = vault.id();
    let mut owners: Vec<DeviceId> = (vault.opened_by().map_err(|e| e.to_string())?)
        .into_iter()
        .map(DeviceId)
        .collect();
    drop(vault);
    for store in here.catalog.read(Stores).map_err(fail)? {
        if let StoreKind::Vault { device, vault } = store.kind
            && vault == id
            && !owners.contains(&device)
        {
            owners.push(device);
        }
    }
    if !owners.contains(&here.device) {
        owners.push(here.device);
    }
    Ok(owners)
}

/// Whether another Device shows, at a sync round this one asked, that it
/// holds no change `catalog` lacks that matters: every change its
/// Frontier named when the round started (`theirs`) is held here, and the
/// newest change of each Device of `owners` that it held once it took this
/// one's in (`heads`) is held here with the same signature, so every one
/// before it too, the very same.
pub(crate) fn shows_whole(
    catalog: &Catalog,
    owners: &[DeviceId],
    theirs: &Frontier,
    heads: &Heads,
) -> bool {
    catalog.holds_heads(&heads.of(owners)).unwrap_or(false)
        && (catalog.frontier()).is_ok_and(|ours| ours.includes(theirs))
}

/// The first Device or Store that keeps the Catalog from being shown
/// whole: one seen that the Catalog does not name, one in the Library
/// that did not show it at its last round, or one removed but by this
/// Device itself while the Vault was opened for no other.
fn not_shown(here: &ThisDevice, peers: &dyn Peers) -> Result<Option<NotWhole>, String> {
    let catalog = here.catalog;
    let current: HashSet<DeviceId> = catalog.read(Devices).map_err(fail)?.into_iter().collect();
    let removed: HashSet<DeviceId> = catalog.read(Removed).map_err(fail)?.into_iter().collect();
    let by_me: HashSet<DeviceId> = (catalog.read(RemovedBy(here.device)))
        .map_err(fail)?
        .into_iter()
        .collect();
    let owners = owners(here)?;
    let only_mine = owners == [here.device];
    let mut devices: Vec<DeviceId> = current.union(&removed).copied().collect();
    devices.sort();
    for device in devices {
        if device == here.device {
            continue;
        }
        let not = if removed.contains(&device) {
            (!(only_mine && by_me.contains(&device))).then_some(NotWhole::Removed(device))
        } else {
            let shown = match peers.last_round(device) {
                Some((theirs, Some(heads))) => shows_whole(catalog, &owners, &theirs, &heads),
                _ => false,
            };
            (!shown).then_some(NotWhole::NotShown(device))
        };
        if not.is_some() {
            return Ok(not);
        }
    }
    unknown(here, peers)
}

/// The first Device or Store seen or heard of that the Catalog does not
/// name: named by a change it lacks.
fn unknown(here: &ThisDevice, peers: &dyn Peers) -> Result<Option<NotWhole>, String> {
    let catalog = here.catalog;
    let Some(heard) = peers.heard() else {
        return Ok(Some(NotWhole::HeardTooMany));
    };
    let mut named: HashSet<DeviceId> = catalog.read(Devices).map_err(fail)?.into_iter().collect();
    named.extend(catalog.read(Removed).map_err(fail)?);
    named.insert(here.device);
    let (seen_devices, seen_stores) = lock(here.vault).seen().map_err(|e| e.to_string())?;
    let mut devices: Vec<DeviceId> = (seen_devices.into_iter().map(DeviceId))
        .chain(heard)
        .chain(owners(here)?)
        .filter(|d| !named.contains(d))
        .collect();
    devices.sort();
    if let Some(device) = devices.first() {
        return Ok(Some(NotWhole::Unknown(*device)));
    }
    let mut known: HashSet<StoreId> = (catalog.read(Stores).map_err(fail)?.iter())
        .map(|s| s.store)
        .collect();
    known.extend(catalog.read(RetiredStores).map_err(fail)?);
    Ok((seen_stores.into_iter().map(StoreId))
        .find(|s| !known.contains(s))
        .map(NotWhole::UnknownStore))
}

fn stopped(here: &ThisDevice) -> Result<bool, String> {
    let removed = here.catalog.read(Removed).map_err(fail)?;
    Ok(here.catalog.stopped().map_err(fail)?.is_some() || removed.contains(&here.device))
}

/// The Versions with a Job open in one of this Device's Stores, whose
/// packs a worker may be putting.
fn busy(here: &ThisDevice) -> Result<HashSet<VersionId>, String> {
    let stores = here.catalog.read(Stores).map_err(fail)?;
    let mine: HashSet<StoreId> = (stores.iter())
        .filter(|s| (here.reaches)(s))
        .map(|s| s.store)
        .chain([here.vault_store])
        .collect();
    Ok((here.catalog.read(Jobs).map_err(fail)?.iter())
        .filter_map(|j| {
            let JobKind::Copy { version, store } = j.kind;
            mine.contains(&store).then_some(version)
        })
        .collect())
}

/// Lost here by another Device's word last, as a recovery's.
fn lost_by_another(here: &ThisDevice) -> Result<HashSet<VersionId>, String> {
    Ok((here.catalog.read(LostByAnother {
        store: here.vault_store,
        device: here.device,
    }))
    .map_err(fail)?
    .into_iter()
    .collect())
}

fn parsed(v: VersionId, content: &[u8]) -> Result<Version, String> {
    serde_json::from_slice(content).map_err(|e| format!("Version {v} cannot be read: {e}"))
}

fn fail(e: fridrive_catalog::Error) -> String {
    e.to_string()
}

fn lock(vault: &Mutex<Vault>) -> MutexGuard<'_, Vault> {
    vault
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use fridrive_catalog::{
        Db, DeviceKey, Fact, FileId, JobId, LibraryId, Origin, Placements, StoreKind, SystemClock,
        Versions,
    };
    use fridrive_vault::FileKey;

    use super::*;

    const LIBRARY_KEY: [u8; 32] = [5; 32];

    /// A Device with an empty Catalog and Vault; a disk Store of its own,
    /// and one of another Device's.
    struct World {
        catalog: Catalog,
        vault: Mutex<Vault>,
        device: DeviceId,
        store: StoreId,
        disk: StoreId,
        others: StoreId,
        reaches: Box<dyn Fn(&StoreRecord) -> bool>,
        /// The wall clock, in ms since the epoch, and read.
        now: Arc<std::sync::atomic::AtomicU64>,
        clock: Box<dyn Fn() -> u64>,
        /// The other Devices, as the last try was given them.
        peers: Mutex<FakePeers>,
        /// This start of the Device, as `wake::boot` gives it, and read.
        boot: Arc<Mutex<Boot>>,
        boot_clock: Box<dyn Fn() -> Boot>,
    }

    impl Peers for World {
        fn last_round(&self, device: DeviceId) -> Option<(Frontier, Option<Heads>)> {
            lock_peers(&self.peers).last_round(device)
        }

        fn heard(&self) -> Option<Vec<DeviceId>> {
            lock_peers(&self.peers).heard()
        }
    }

    fn lock_peers(peers: &Mutex<FakePeers>) -> MutexGuard<'_, FakePeers> {
        peers.lock().unwrap_or_else(|p| p.into_inner())
    }

    impl World {
        async fn new(dir: &Path) -> World {
            World::with(dir, Db::Memory).await
        }

        /// A World whose Catalog is kept in `db`.
        async fn with(dir: &Path, db: Db) -> World {
            let key = DeviceKey::from_bytes(&[7; 32]);
            let device = key.device();
            let catalog = World::catalog(db);
            let vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
            let (store, disk, others) = (StoreId::new(), StoreId::new(), StoreId::new());
            let other = DeviceKey::from_bytes(&[8; 32]).device();
            let disk_of = |device, path: &str| StoreKind::LocalDisk {
                device,
                path: PathBuf::from(path),
            };
            let facts = vec![
                Fact::StoreAdded {
                    store,
                    kind: StoreKind::Vault {
                        device,
                        vault: vault.id(),
                    },
                },
                Fact::StoreAdded {
                    store: disk,
                    kind: disk_of(device, "/media/a"),
                },
                Fact::StoreAdded {
                    store: others,
                    kind: disk_of(other, "/media/b"),
                },
            ];
            catalog.record(Origin::User, facts).await.unwrap();
            let now = Arc::new(std::sync::atomic::AtomicU64::new(1_800_000_000_000));
            let boot = Arc::new(Mutex::new(Boot {
                id: "first".into(),
                ms: 1_000,
            }));
            World {
                catalog,
                vault: Mutex::new(vault),
                device,
                store,
                disk,
                others,
                reaches: Box::new(move |s: &StoreRecord| s.kind.device() == device),
                now: now.clone(),
                clock: Box::new(move || now.load(std::sync::atomic::Ordering::SeqCst)),
                peers: Mutex::new(FakePeers(true, Some(Vec::new()))),
                boot: boot.clone(),
                boot_clock: Box::new(move || boot.lock().unwrap().clone()),
            }
        }

        fn catalog(db: Db) -> Catalog {
            let key = DeviceKey::from_bytes(&[7; 32]);
            Catalog::open(db, LibraryId([4; 16]), key, Arc::new(SystemClock)).unwrap()
        }

        fn here(&self) -> ThisDevice<'_> {
            ThisDevice {
                catalog: &self.catalog,
                vault: &self.vault,
                device: self.device,
                vault_store: self.store,
                reaches: &*self.reaches,
                now: &*self.clock,
                peers: self,
                boot: &*self.boot_clock,
            }
        }

        /// Moves the wall clock to `ms` since the epoch, and the clock
        /// since the Device started on as far, if it went on.
        fn at(&self, ms: u64) {
            let on = ms.saturating_sub(now(self));
            self.boot.lock().unwrap().ms += on;
            self.set_clock(ms);
        }

        /// The Device starts again.
        fn reboot(&self) {
            *self.boot.lock().unwrap() = Boot {
                id: "again".into(),
                ms: 1_000,
            };
        }

        /// Sets the wall clock to `ms` since the epoch, as a clock set wrong
        /// does: no time goes by.
        fn set_clock(&self, ms: u64) {
            self.now.store(ms, std::sync::atomic::Ordering::SeqCst);
        }

        async fn record(&self, facts: Vec<Fact>) {
            self.catalog.record(Origin::User, facts).await.unwrap();
        }

        /// A new File at `path`.
        async fn file(&self, path: &str) -> FileId {
            let file = FileId::new();
            (self.record(vec![Fact::FileAdded {
                file,
                path: PathBuf::from(path),
            }]))
            .await;
            file
        }

        /// Saves `content` as a Version of `file` under `key`, held in the
        /// Vault, as a watched folder does: written, recorded, settled.
        async fn save(&self, file: FileId, key: &FileKey, content: &[u8]) -> (VersionId, Version) {
            let written = lock(&self.vault).write(key, content).unwrap();
            let version = VersionId::new();
            (self.record(vec![
                Fact::VersionAdded {
                    file,
                    version,
                    path: PathBuf::from("/saved"),
                    content: serde_json::to_vec(&written).unwrap(),
                    size: content.len() as u64,
                    modified_ms: 1,
                },
                Fact::CopyAdded {
                    version,
                    store: self.store,
                },
            ]))
            .await;
            let mut vault = lock(&self.vault);
            vault.recorded(version.0, &written).unwrap();
            vault.settle(&written);
            drop(vault);
            (version, written)
        }

        /// This Device lets `version` go from its Vault.
        async fn release(&self, version: VersionId) {
            (self.record(vec![Fact::CopyLost {
                version,
                store: self.store,
            }]))
            .await;
        }

        fn reads(&self, version: &Version) -> Option<Vec<u8>> {
            let mut out = Vec::new();
            lock(&self.vault).read(version, &mut out).ok().map(|_| out)
        }
    }

    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        let mut out: Vec<u8> = (0..len.div_ceil(8))
            .flat_map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x.to_le_bytes()
            })
            .collect();
        out.truncate(len);
        out
    }

    /// Forgetting as the Mover did before #160: everything read again with
    /// the Vault held, every Version of every File placed kept.
    fn as_before(
        here: &ThisDevice,
        let_go: &HashSet<VersionId>,
    ) -> Result<Option<Forgotten>, String> {
        let catalog = here.catalog;
        let mut vault = lock(here.vault);
        if stopped(here)? {
            return Ok(None);
        }
        let placements = catalog.read(Placements).map_err(fail)?;
        let held: HashSet<VersionId> = (placements.iter())
            .filter(|p| p.stores.contains(&here.vault_store))
            .map(|p| p.version)
            .collect();
        let (busy, lost) = (busy(here)?, lost_by_another(here)?);
        let again: HashSet<VersionId> = let_go.intersection(&held).copied().collect();
        let gone: HashSet<VersionId> = (let_go.iter().copied())
            .filter(|v| !held.contains(v) && !busy.contains(v) && !lost.contains(v))
            .collect();
        if gone.is_empty() {
            return Ok(Some(Forgotten {
                forgot: Forgot::default(),
                done: again,
            }));
        }
        let files: HashSet<FileId> = placements.iter().map(|p| p.file).collect();
        let (mut dropped, mut keep, mut busy_versions) = (Vec::new(), Vec::new(), Vec::new());
        for file in &files {
            for recorded in catalog.read(Versions(*file)).map_err(fail)? {
                let version = parsed(recorded.version, &recorded.content)?;
                match gone.contains(&recorded.version) {
                    true => dropped.push((recorded.version.0, version)),
                    false => keep.push(version),
                }
            }
        }
        for v in &busy {
            let recorded = catalog.read(VersionById(*v)).map_err(fail)?.unwrap();
            busy_versions.push(parsed(*v, &recorded.content)?);
        }
        let mut plan = vault
            .forgetting(&dropped, false)
            .map_err(|e| e.to_string())?;
        for version in &keep {
            plan.keep(version).map_err(|e| e.to_string())?;
        }
        let forgot = vault
            .forget(plan, &busy_versions)
            .map_err(|e| e.to_string())?;
        let mut done = again;
        if !forgot.waiting {
            done.extend(gone);
        }
        Ok(Some(Forgotten { forgot, done }))
    }

    fn packs_on_disk(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        (std::fs::read_dir(dir.join("packs")).unwrap())
            .map(|e| e.unwrap().path())
            .map(|p| {
                (
                    p.display()
                        .to_string()
                        .replace(&dir.display().to_string(), ""),
                    p,
                )
            })
            .map(|(name, p)| (name, std::fs::read(p).unwrap()))
            .collect()
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else if entry.file_name() != "lock" {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_version_saved_while_the_catalog_is_read_keeps_the_chunks_it_shares() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let first = noise(3_000_000, 1);
        let (v1, _) = world.save(file, &key, &first).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;
        let let_go = HashSet::from([v1]);

        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        // Saved, recorded and settled while the Catalog was read: its
        // chunks are all the first Version's, and in its pack only.
        let (_, v2) = world.save(file, &key, &first).await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&v2), Some(first));
        assert_eq!(forgotten.done, HashSet::from([v1]));
    }

    #[tokio::test]
    async fn a_pack_that_cannot_be_read_now_keeps_its_versions_let_go_to_forget_later() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (_, kept) = world.save(file, &key, &noise(150_000, 1)).await;
        let (v1, gone) = world.save(file, &key, &noise(3_000_000, 2)).await;
        lock(&world.vault).close().unwrap();
        let [n] = lock(&world.vault).packs(&gone).unwrap()[..] else {
            panic!("one pack")
        };
        world.release(v1).await;
        let let_go = HashSet::from([v1]);
        let pack = dir.path().join("packs").join(format!("{n:08}.pack"));
        std::fs::set_permissions(&pack, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&pack).is_ok() {
            eprintln!("skipped: run as root, which every permission lets through");
            return;
        }

        let forgotten = forget(&world.here(), &let_go).unwrap().unwrap();
        assert_eq!(forgotten.forgot.unread, vec![n]);
        assert!(forgotten.done.is_empty(), "still let go, to forget later");

        std::fs::set_permissions(&pack, std::fs::Permissions::from_mode(0o644)).unwrap();
        let forgotten = forget(&world.here(), &let_go).unwrap().unwrap();
        assert_eq!(forgotten.done, HashSet::from([v1]));
        assert!(forgotten.forgot.freed > 1_000_000, "{:?}", forgotten.forgot);
        assert_eq!(world.reads(&kept), Some(noise(150_000, 1)));
    }

    /// Copies the Catalog's files in `dir` to `to`, as a backup does.
    fn back_up(dir: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(dir).unwrap() {
            let name = entry.unwrap().file_name();
            if name.to_string_lossy().starts_with("library.sqlite") {
                std::fs::copy(dir.join(&name), to.join(&name)).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_catalog_rolled_back_behind_a_later_version_never_loses_its_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let catalog = Db::File(home.join("library.sqlite"));
        let mut world = World::with(&dir.path().join("vault"), catalog).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let first = noise(3_000_000, 7);
        let (v1, _) = world.save(file, &key, &first).await;
        lock(&world.vault).close().unwrap();
        // Let go, and still waiting on the list, as on a read in progress.
        world.release(v1).await;
        let backup = dir.path().join("backup");
        back_up(&home, &backup);

        // The File's next Version, whose only Copy is this Vault's: it
        // shares every chunk of the first but one.
        let mut second = first.clone();
        second[..100].copy_from_slice(&[0; 100]);
        let (_, v2) = world.save(file, &key, &second).await;

        // `library.sqlite` restored: the Catalog no longer has the second
        // Version, and nothing has shown this Device it was rolled back.
        world.catalog = World::catalog(Db::File(backup.join("library.sqlite")));
        forget(&world.here(), &HashSet::from([v1]))
            .unwrap()
            .unwrap();

        assert_eq!(world.reads(&v2), Some(second));
    }

    #[tokio::test]
    async fn a_version_held_here_again_while_the_catalog_is_read_is_kept_whole() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, written) = world.save(file, &key, &noise(3_000_000, 2)).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;
        let let_go = HashSet::from([v1]);

        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        // As `fri get` records it held here again.
        (world.record(vec![Fact::CopyAdded {
            version: v1,
            store: world.store,
        }]))
        .await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&written), Some(noise(3_000_000, 2)));
        assert_eq!(forgotten.forgot.freed, 0);
        assert_eq!(forgotten.done, HashSet::from([v1]));
    }

    #[tokio::test]
    async fn a_copy_job_opened_while_the_catalog_is_read_keeps_its_version() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, written) = world.save(file, &key, &noise(3_000_000, 3)).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;

        let Waiting::Read(read) = read(&world.here(), &HashSet::from([v1])).unwrap() else {
            panic!("nothing to forget")
        };
        (world.record(vec![Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version: v1,
                store: world.disk,
            },
        }]))
        .await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&written), Some(noise(3_000_000, 3)));
        assert!(forgotten.done.is_empty());
    }

    #[tokio::test]
    async fn a_version_that_cannot_be_read_forgets_nothing_and_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, _) = world.save(file, &key, &noise(1_000_000, 4)).await;
        // A Version whose content cannot be read keeps everything.
        let broken = VersionId::new();
        (world.record(vec![Fact::VersionAdded {
            file,
            version: broken,
            path: PathBuf::from("/a"),
            content: b"not a Version".to_vec(),
            size: 1,
            modified_ms: 1,
        }]))
        .await;
        world.release(v1).await;
        let e = forget(&world.here(), &HashSet::from([v1])).unwrap_err();
        assert!(e.contains(&broken.to_string()), "{e}");
    }

    /// The new way and the one before #160 leave the same packs and the
    /// same list, from the same Catalog and copies of one Vault.
    #[tokio::test]
    async fn forgetting_keeps_what_reading_everything_with_the_vault_held_kept() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        let world = World::new(&a).await;
        let (mut let_go, mut order) = (HashSet::new(), Vec::new());
        let mut keys: Vec<FileKey> = Vec::new();
        let mut saved = Vec::new();
        for i in 0..6u64 {
            let file = world.file(&format!("/f{i}")).await;
            // Some Files added beside another, under its key (ADR 0011).
            let key = match i % 3 {
                2 => keys[0].clone(),
                _ => lock(&world.vault).new_file_key().unwrap(),
            };
            keys.push(key.clone());
            for j in 0..3u64 {
                // One File's Versions share nothing, so the chunks they
                // stored are each put once, and can go (ADR 0025).
                let base = match i {
                    1 => noise(1_500_000, 50 + j),
                    _ => noise(1_500_000, 10 + i % 3),
                };
                let content = [base, noise(400_000, 100 * i + j)].concat();
                // Its packs hold nothing else, so they go whole, however
                // the File keys cut the chunks.
                if i == 1 && j == 0 {
                    lock(&world.vault).close().unwrap();
                }
                let (v, written) = world.save(file, &key, &content).await;
                // Every Version of one File, so whole packs go.
                if i == 1 || (i + j) % 2 == 0 {
                    let_go.insert(v);
                    order.push(v);
                }
                saved.push(serde_json::to_vec(&written).unwrap());
                if j == 1 || (i == 1 && j == 2) {
                    lock(&world.vault).close().unwrap();
                }
            }
        }
        for v in &let_go {
            world.release(*v).await;
        }
        // More Versions than one page holds, held nowhere: copies of a
        // Version kept, and last of all, on the last page, one of the
        // first Version let go, whose chunks it then keeps.
        let mut facts = Vec::new();
        for n in 0..PAGE as usize + 200 {
            let (file, path) = (FileId::new(), PathBuf::from(format!("/many/{n}")));
            let (version, content) = match n {
                0 => (VersionId([0xff; 16]), saved[14].clone()),
                _ => (VersionId::new(), saved[1].clone()),
            };
            facts.push(Fact::FileAdded {
                file,
                path: path.clone(),
            });
            facts.push(Fact::VersionAdded {
                file,
                version,
                path,
                content,
                size: 1,
                modified_ms: 1,
            });
        }
        world.record(facts).await;
        // One let go is being put into another Store of this Device.
        let busy = order[0];
        (world.record(vec![Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version: busy,
                store: world.disk,
            },
        }]))
        .await;
        // and one held, into another Device's Store, which this Device
        // never puts.
        let other = order[1];
        (world.record(vec![Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version: other,
                store: world.others,
            },
        }]))
        .await;

        let vault_a = std::mem::replace(
            &mut *lock(&world.vault),
            Vault::open(&root.path().join("spare"), &LIBRARY_KEY).unwrap(),
        );
        drop(vault_a);
        copy_dir(&a, &b);
        *lock(&world.vault) = Vault::open(&a, &LIBRARY_KEY).unwrap();
        let before = as_before(&world.here(), &let_go).unwrap().unwrap();
        *lock(&world.vault) = Vault::open(&b, &LIBRARY_KEY).unwrap();
        let now = forget(&world.here(), &let_go).unwrap().unwrap();

        assert!(before.forgot.freed > 0);
        assert_eq!(before.forgot, now.forgot);
        assert_eq!(before.done, now.done);
        assert!(!now.done.contains(&busy));
        assert_eq!(packs_on_disk(&a), packs_on_disk(&b));
        // Kept by its copy on the last page.
        let first: Version = serde_json::from_slice(&saved[14]).unwrap();
        assert!(world.reads(&first).is_some());
    }

    #[tokio::test]
    async fn a_version_synced_below_the_page_read_while_the_catalog_is_read_keeps_its_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let first = noise(3_000_000, 5);
        let (v1, _) = world.save(file, &key, &first).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;

        let Waiting::Read(read) = read(&world.here(), &HashSet::from([v1])).unwrap() else {
            panic!("nothing to forget")
        };
        // Taken in from another Device meanwhile, under an id before every
        // page already read, and held nowhere here.
        let theirs = lock(&world.vault).write(&key, first.as_slice()).unwrap();
        lock(&world.vault).settle(&theirs);
        (world.record(vec![Fact::VersionAdded {
            file,
            version: VersionId([0; 16]),
            path: PathBuf::from("/a"),
            content: serde_json::to_vec(&theirs).unwrap(),
            size: first.len() as u64,
            modified_ms: 2,
        }]))
        .await;
        finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&theirs), Some(first));
    }

    #[tokio::test]
    async fn a_version_lost_by_another_devices_word_while_the_catalog_is_read_is_kept() {
        assert!(lost_by_another_meanwhile(true).await);
    }

    /// Taken as lost by another before this Device let it go, it is let go all
    /// the same, once that is heard of (#406).
    #[tokio::test]
    async fn a_version_another_device_took_as_lost_before_it_was_let_go_is_forgotten() {
        assert!(!lost_by_another_meanwhile(false).await);
    }

    /// Whether the Vault keeps a Version let go that another Device's word says
    /// is lost, heard of once the Catalog was read: from before it was let go,
    /// or, held here `again` meanwhile, from after.
    async fn lost_by_another_meanwhile(again: bool) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, written) = world.save(file, &key, &noise(3_000_000, 6)).await;
        lock(&world.vault).close().unwrap();
        // Another Device, as a recovered one taking this one's Stores
        // over, records it lost, unknown here until the Catalog has been
        // read.
        let other_key = DeviceKey::from_bytes(&[8; 32]);
        let them = other_key.device();
        let other = Catalog::open(
            Db::Memory,
            LibraryId([4; 16]),
            other_key,
            Arc::new(SystemClock),
        )
        .unwrap();
        (other.record(
            Origin::User,
            vec![Fact::DeviceApproved {
                device: world.device,
            }],
        ))
        .await
        .unwrap();
        (other.merge(world.catalog.ops_after(&Default::default()).unwrap()))
            .await
            .unwrap();
        let taken_as_lost = async || {
            tokio::time::sleep(Duration::from_millis(5)).await;
            (other.merge(world.catalog.ops_after(&Default::default()).unwrap()))
                .await
                .unwrap();
            let facts = vec![Fact::CopyLost {
                version: v1,
                store: world.store,
            }];
            other.record(Origin::User, facts).await.unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        if !again {
            taken_as_lost().await;
        }
        world.release(v1).await;
        let Waiting::Read(read) = read(&world.here(), &HashSet::from([v1])).unwrap() else {
            panic!("nothing to forget")
        };
        if again {
            let facts = vec![Fact::CopyAdded {
                version: v1,
                store: world.store,
            }];
            world.record(facts).await;
            taken_as_lost().await;
        }
        world
            .record(vec![Fact::DeviceApproved { device: them }])
            .await;
        (world
            .catalog
            .merge(other.ops_after(&Default::default()).unwrap()))
        .await
        .unwrap();
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        let kept = world.reads(&written) == Some(noise(3_000_000, 6));
        assert_eq!(forgotten.forgot.freed == 0, kept);
        assert_eq!(forgotten.done.is_empty(), kept);
        kept
    }

    #[tokio::test]
    async fn a_version_held_when_read_and_let_go_again_before_the_vault_is_held_stays_listed() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, _) = world.save(file, &key, &noise(1_000_000, 7)).await;
        let (v2, _) = world.save(file, &key, &noise(1_000_000, 8)).await;
        world.release(v1).await;
        // v2 is on the list but held here again, as after `fri get`.
        let let_go = HashSet::from([v1, v2]);

        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        world.release(v2).await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(forgotten.done, HashSet::from([v1]));
    }

    /// How long the Vault is held while forgetting one Version in a large
    /// Catalog, now and as before #160. Run with `cargo test --release -p
    /// fridrive-agent forget::tests::benchmark -- --ignored --nocapture`;
    /// `FRIDRIVE_BENCH_VERSIONS` sets how many Versions the Catalog holds.
    #[tokio::test]
    #[ignore = "a benchmark"]
    async fn benchmark_the_vault_is_held_briefly_in_a_large_catalog() {
        let n: usize = std::env::var("FRIDRIVE_BENCH_VERSIONS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(200_000);
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        let world = World::new(&a).await;
        // Versions in the Vault, whose contents the Catalog's many others
        // repeat, so each one read is as long to read and check.
        let mut contents = Vec::new();
        let mut let_go = HashSet::new();
        for i in 0..40u64 {
            let file = world.file(&format!("/held/{i}")).await;
            let key = lock(&world.vault).new_file_key().unwrap();
            let (v, written) = world.save(file, &key, &noise(600_000, i)).await;
            if i == 0 {
                let_go.insert(v);
            } else {
                contents.push(serde_json::to_vec(&written).unwrap());
            }
            lock(&world.vault).close().unwrap();
        }
        world.release(*let_go.iter().next().unwrap()).await;
        let start = Instant::now();
        for page in 0..n.div_ceil(1_000) {
            let mut facts = Vec::new();
            for i in page * 1_000..(page * 1_000 + 1_000).min(n) {
                let (file, path) = (FileId::new(), PathBuf::from(format!("/many/{i}")));
                facts.push(Fact::FileAdded {
                    file,
                    path: path.clone(),
                });
                facts.push(Fact::VersionAdded {
                    file,
                    version: VersionId::new(),
                    path,
                    content: contents[i % contents.len()].clone(),
                    size: 600_000,
                    modified_ms: 1,
                });
            }
            world.record(facts).await;
        }
        eprintln!("recorded {n} Versions in {:?}", start.elapsed());

        let vault_a = std::mem::replace(
            &mut *lock(&world.vault),
            Vault::open(&root.path().join("spare"), &LIBRARY_KEY).unwrap(),
        );
        drop(vault_a);
        copy_dir(&a, &b);
        *lock(&world.vault) = Vault::open(&a, &LIBRARY_KEY).unwrap();
        let start = Instant::now();
        let before = as_before(&world.here(), &let_go).unwrap().unwrap();
        let held_before = start.elapsed();

        *lock(&world.vault) = Vault::open(&b, &LIBRARY_KEY).unwrap();
        let start = Instant::now();
        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        let reading = start.elapsed();
        let start = Instant::now();
        let now = finish(&world.here(), *read).unwrap().unwrap();
        let held_now = start.elapsed();
        eprintln!(
            "{n} Versions: the Vault was held {held_before:?} before #160; now the Catalog is \
             read in {reading:?} with the Vault free, then the Vault is held {held_now:?}"
        );
        assert_eq!(before.forgot, now.forgot);
        assert!(now.forgot.freed > 0);
        assert!(held_now * 5 < held_before, "the Vault is held too long");
        assert!(
            held_now < Duration::from_secs(1),
            "the Vault is held too long"
        );
    }

    /// Two Versions of one File, the second the first with 6 MB more,
    /// written into the Vault in `dir` by an Agent from before the Vault
    /// counted its writes: every chunk of theirs is pinned once it opens
    /// again. Each with its contents.
    fn pinned_versions(dir: &Path) -> [(Version, Vec<u8>); 2] {
        let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        let first = noise(3_000_000, 91);
        let second = [first.clone(), noise(6_000_000, 92)].concat();
        let mut written = Vec::new();
        for content in [first, second] {
            let version = vault.write(&key, content.as_slice()).unwrap();
            vault.settle(&version);
            vault.close().unwrap();
            written.push((version, content));
        }
        drop(vault);
        // An index from before the Vault counted its writes.
        let index = rusqlite::Connection::open(dir.join("index.sqlite")).unwrap();
        (index.execute_batch(
            "DROP TABLE puts; DROP TABLE let_go; DROP TABLE counted; DROP TABLE pinned;",
        ))
        .unwrap();
        written.try_into().unwrap()
    }

    /// Other Devices that each showed the Catalog whole at their last
    /// round, or none did, and the Devices heard of, unless too many were.
    #[derive(Clone)]
    struct FakePeers(bool, Option<Vec<DeviceId>>);

    impl Peers for FakePeers {
        fn last_round(&self, _: DeviceId) -> Option<(Frontier, Option<Heads>)> {
            self.0
                .then(|| (Frontier::default(), Some(Heads::default())))
        }

        fn heard(&self) -> Option<Vec<DeviceId>> {
            self.1.clone()
        }
    }

    /// Catalog Copies, each as the change log it gives, in every Store.
    struct Copies(Vec<Vec<u8>>);

    impl CatalogCopies for Copies {
        fn reach(&self, _: &StoreRecord) -> Result<(), String> {
            Ok(())
        }

        fn read(&self, _: &StoreRecord) -> Result<Vec<Vec<u8>>, String> {
            Ok(self.0.clone())
        }
    }

    impl World {
        /// Records `version` of `file` held in the Vault, as an Agent from
        /// before the count did.
        async fn held_before(&self, file: FileId, version: &Version) -> VersionId {
            let id = VersionId::new();
            (self.record(vec![
                Fact::VersionAdded {
                    file,
                    version: id,
                    path: PathBuf::from("/saved"),
                    content: serde_json::to_vec(version).unwrap(),
                    size: 1,
                    modified_ms: 1,
                },
                Fact::CopyAdded {
                    version: id,
                    store: self.store,
                },
            ]))
            .await;
            id
        }

        /// Shows the Catalog whole, if it is, when every other Device
        /// showed it holds no change this one lacks, or none did, and the
        /// Store this Device reaches holds Catalog Copies of `copies`.
        /// The old chunk wait is let go by when it is shown whole.
        async fn show(&self, others_shown: bool, copies: Vec<Vec<u8>>) -> bool {
            let peers = FakePeers(others_shown, Some(Vec::new()));
            let shown = self.show_with(&peers, copies.clone()).await;
            self.wait_out(&peers, shown).await == Shown::Whole
        }

        /// Tries again, a day of the clock at a time, while `shown` waits
        /// for a time.
        async fn wait_out(&self, peers: &FakePeers, mut shown: Shown) -> Shown {
            while let Shown::Waiting(Some(at)) = shown {
                self.at(at.min(now(self) + DAY_MS));
                shown = self.show_with(peers, Vec::new()).await;
            }
            shown
        }

        /// What a try to show the Catalog whole finds, given `peers`.
        async fn show_with(&self, peers: &FakePeers, copies: Vec<Vec<u8>>) -> Shown {
            *lock_peers(&self.peers) = peers.clone();
            show_whole(&self.here(), &Copies(copies)).await.unwrap()
        }

        /// The Versions to let go again once the Catalog is whole, listed.
        fn let_go_again(&self) -> Vec<VersionId> {
            let again = to_let_go_again(&self.here()).unwrap();
            let ids: Vec<[u8; 16]> = again.iter().map(|v| v.0).collect();
            lock(&self.vault).relisted(&ids).unwrap();
            again
        }

        /// Forgets the Versions of `let_go`, returning how many bytes the
        /// Vault gave back.
        fn forget(&self, let_go: &[VersionId]) -> u64 {
            let let_go = let_go.iter().copied().collect();
            forget(&self.here(), &let_go)
                .unwrap()
                .map_or(0, |f| f.forgot.freed)
        }
    }

    /// The wall clock now, in a World.
    fn now(world: &World) -> u64 {
        world.now.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn pinned_chunks_go_only_once_the_old_chunk_wait_has_gone_by() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, first), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        lock(&world.vault).set_old_chunk_wait(Some(3)).unwrap();

        let peers = FakePeers(true, Some(Vec::new()));
        let start = now(&world);
        let free_at = start + 3 * DAY_MS;
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Waiting(Some(free_at)));
        // Tried a day apart; still waiting a moment before: nothing goes.
        for at in [start + DAY_MS, start + 2 * DAY_MS, free_at - 1] {
            world.at(at);
            assert_eq!(world.show_with(&peers, Vec::new()).await, shown);
        }
        assert_eq!(waiting_on_whole(&world.here()).unwrap(), 1);
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id2]), 0);
        // Then it has gone by.
        world.at(free_at);
        assert_eq!(world.show_with(&peers, Vec::new()).await, Shown::Whole);
        assert_eq!(world.let_go_again(), vec![id2]);
        assert!(world.forget(&[id2]) >= 5_000_000);
        assert_eq!(world.reads(&v1), Some(first));
    }

    #[tokio::test]
    async fn a_catalog_rolled_back_during_the_wait_must_be_shown_whole_again_and_wait_again() {
        let dir = tempfile::tempdir().unwrap();
        let (mut world, _, [(v1, first), _], id1) = rolled_back_world(dir.path(), true).await;
        let home = dir.path().join("home");
        back_up(&home, &dir.path().join("backup"));
        // A change the backup lacks.
        world.file("/b").await;
        let peers = FakePeers(true, Some(Vec::new()));
        let start = now(&world);
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Waiting(Some(start + 30 * DAY_MS)));

        // Restored from the backup while the Agent was stopped: found when
        // it starts again.
        world.catalog = World::catalog(Db::File(dir.path().join("backup/library.sqlite")));
        world.at(start + DAY_MS);
        doubt_if_behind(&world.catalog, &mut lock(&world.vault)).unwrap();
        assert!(!lock(&world.vault).whole_at().unwrap().unwrap().counts);
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Not(NotWhole::Behind, false));
        // The newer Catalog back, as by syncing: nothing goes when the
        // first wait would have gone by, and the wait starts again.
        world.catalog = World::catalog(Db::File(home.join("library.sqlite")));
        world.at(start + 30 * DAY_MS);
        assert!(world.let_go_again().is_empty());
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Waiting(Some(start + 60 * DAY_MS)));
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id1]), 0);
        assert_eq!(world.reads(&v1), Some(first));
    }

    #[tokio::test]
    async fn a_device_heard_of_during_the_wait_that_the_catalog_does_not_name_holds_it_off() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        let start = now(&world);
        let peers = FakePeers(true, Some(Vec::new()));
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Waiting(Some(start + 30 * DAY_MS)));

        // Heard of while the wait goes by, and after: nothing goes while
        // it is, but the wait goes on, and it need not be shown whole
        // again.
        let heard = DeviceKey::from_bytes(&[9; 32]).device();
        let with_heard = FakePeers(true, Some(vec![heard]));
        for day in 1..=31 {
            world.at(start + day * DAY_MS);
            let shown = world.show_with(&with_heard, Vec::new()).await;
            assert_eq!(shown, Shown::Not(NotWhole::Unknown(heard), false));
        }
        assert!(lock(&world.vault).whole_at().unwrap().unwrap().counts);
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id2]), 0);
        // No longer heard of, as once the Catalog names it.
        assert_eq!(world.show_with(&peers, Vec::new()).await, Shown::Whole);
        assert_eq!(world.let_go_again(), vec![id2]);
    }

    #[tokio::test]
    async fn a_clock_jumping_back_and_forth_counts_nothing_more_and_a_start_a_day_at_most() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        let peers = FakePeers(true, Some(Vec::new()));
        let start = now(&world);
        world.show_with(&peers, Vec::new()).await;
        let waited = || lock(&world.vault).whole_at().unwrap().unwrap().waited_ms;

        // A bad clock jumps a day on and back, again and again, as at each
        // start of the Agent or by a bad time server: only the moments that
        // really went by count.
        for _ in 0..40 {
            world.set_clock(start + DAY_MS);
            let shown = world.show_with(&peers, Vec::new()).await;
            assert!(matches!(shown, Shown::Waiting(Some(_))), "{shown:?}");
            world.set_clock(start);
            world.show_with(&peers, Vec::new()).await;
        }
        assert!(waited() < 60_000, "waited {}", waited());
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id2]), 0);
        // After the Device starts again, a day at most.
        world.reboot();
        world.set_clock(start + 5 * DAY_MS);
        world.show_with(&peers, Vec::new()).await;
        assert!(waited() < DAY_MS + 60_000, "waited {}", waited());
        assert!(waited() >= DAY_MS);
    }

    #[tokio::test]
    async fn a_clock_set_forward_counts_only_a_day_of_the_wait() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        let peers = FakePeers(true, Some(Vec::new()));
        let start = now(&world);
        world.show_with(&peers, Vec::new()).await;

        // A year on at once, as a clock set wrong, or a Device off.
        let later = start + 365 * DAY_MS;
        world.at(later);
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Waiting(Some(later + 29 * DAY_MS)));
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id2]), 0);
        // Set back well before it was shown whole: it must be shown whole
        // again.
        world.at(start - 2 * DAY_MS);
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Not(NotWhole::ClockSetBack, false));
        assert!(!lock(&world.vault).whole_at().unwrap().unwrap().counts);
    }

    #[tokio::test]
    async fn with_the_wait_set_to_never_pinned_chunks_stay_once_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, second)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        lock(&world.vault).set_old_chunk_wait(None).unwrap();

        let peers = FakePeers(true, Some(Vec::new()));
        assert_eq!(
            world.show_with(&peers, Vec::new()).await,
            Shown::Waiting(None)
        );
        world.at(now(&world) + 100_000 * DAY_MS);
        assert_eq!(
            world.show_with(&peers, Vec::new()).await,
            Shown::Waiting(None)
        );
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id2]), 0);
        assert!(forget_leftovers(&world.here()).unwrap().is_none());
        assert_eq!(world.reads(&v2), Some(second));
    }

    #[tokio::test]
    async fn pinned_chunks_go_on_the_catalogs_word_once_every_other_device_shows_it_whole() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, first), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let other = DeviceKey::from_bytes(&[8; 32]).device();
        world
            .record(vec![Fact::DeviceApproved { device: other }])
            .await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;

        // Let go while nothing showed the Catalog whole: its pins keep all,
        // and it leaves the list until then.
        assert_eq!(world.forget(&[id2]), 0);
        assert!(world.let_go_again().is_empty());

        assert!(world.show(true, Vec::new()).await);
        // Let go again, on the Catalog's word: only what no Version it
        // names needs goes, the second's own 6 MB.
        assert_eq!(world.let_go_again(), vec![id2]);
        let freed = world.forget(&[id2]);
        assert!(freed >= 5_000_000, "freed {freed}");
        assert_eq!(world.reads(&v1), Some(first));
        assert!(world.let_go_again().is_empty());
    }

    #[tokio::test]
    async fn a_device_offline_since_the_agent_started_keeps_the_catalog_from_being_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, second)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let other = DeviceKey::from_bytes(&[8; 32]).device();
        world
            .record(vec![Fact::DeviceApproved { device: other }])
            .await;
        let file = world.file("/a").await;
        let id1 = world.held_before(file, &v1).await;
        world.held_before(file, &v2).await;
        world.release(id1).await;
        assert_eq!(world.forget(&[id1]), 0);

        // It may hold a change of this Device's the Catalog lacks.
        assert!(!world.show(false, Vec::new()).await);
        assert_eq!(waiting_on_whole(&world.here()).unwrap(), 1);
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id1]), 0);
        assert_eq!(world.reads(&v2), Some(second));
    }

    #[tokio::test]
    async fn a_device_another_removed_keeps_the_catalog_from_being_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let (other, gone) = (other_device(), DeviceKey::from_bytes(&[9; 32]).device());
        let approve = |device| Fact::DeviceApproved { device };
        world
            .record(vec![
                approve(DeviceKey::from_bytes(&[8; 32]).device()),
                approve(gone),
            ])
            .await;
        // The other Device removed it, and this one took that in.
        let removal = other
            .record(Origin::User, vec![Fact::DeviceRemoved { device: gone }])
            .await;
        removal.unwrap();
        let ops = other.ops_after(&Default::default()).unwrap();
        world.catalog.merge(ops).await.unwrap();
        assert!(world.catalog.read(Removed).unwrap().contains(&gone));
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);

        // It may hold such a change, and still hand it over.
        assert!(!world.show(true, Vec::new()).await);
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id2]), 0);
    }

    #[tokio::test]
    async fn a_library_of_one_device_is_shown_whole_by_its_catalog_copies() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, first), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        // Its Store's Copy, as put before: nothing in it the Catalog lacks.
        let copy = world.catalog.ops_after(&Default::default()).unwrap();

        assert!(world.show(false, vec![copy.to_bytes()]).await);
        assert_eq!(world.let_go_again(), vec![id2]);
        assert!(world.forget(&[id2]) >= 5_000_000);
        assert_eq!(world.reads(&v1), Some(first));
    }

    #[tokio::test]
    async fn a_catalog_rolled_back_is_never_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let vault = dir.path().join("vault");
        let [(v1, first), (v2, _)] = pinned_versions(&vault);
        let catalog = Db::File(home.join("library.sqlite"));
        let mut world = World::with(&vault, catalog).await;
        let file = world.file("/a").await;
        let id1 = world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id1).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id1, id2]), 0);
        let backup = dir.path().join("backup");
        back_up(&home, &backup);
        // The first's contents restored as a new Version, recorded and put
        // in the Store's Catalog Copy, then lost with a restore: every
        // chunk of it is still named by a Version the Catalog holds.
        world.held_before(file, &v1).await;
        let copy = world.catalog.ops_after(&Default::default()).unwrap();
        world.catalog = World::catalog(Db::File(backup.join("library.sqlite")));

        // Every other Device may show nothing lacking, but the Copy does:
        // the Device stops (ADR 0010), and nothing pinned goes.
        assert!(!world.show(true, vec![copy.to_bytes()]).await);
        assert!(world.catalog.stopped().unwrap().is_some());
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.reads(&v1), Some(first));
    }

    #[tokio::test]
    async fn a_catalog_rolled_back_behind_where_it_was_shown_whole_frees_nothing_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let vault = dir.path().join("vault");
        let [(v1, _), (v2, second)] = pinned_versions(&vault);
        let catalog = Db::File(home.join("library.sqlite"));
        let mut world = World::with(&vault, catalog).await;
        let file = world.file("/a").await;
        let id1 = world.held_before(file, &v1).await;
        world.release(id1).await;
        assert_eq!(world.forget(&[id1]), 0);
        let backup = dir.path().join("backup");
        back_up(&home, &backup);
        world.held_before(file, &v2).await;
        assert!(world.show(true, Vec::new()).await);

        // Restored from before: the Catalog lacks what it held when shown
        // whole, the second Version, which shares the first's chunks.
        world.catalog = World::catalog(Db::File(backup.join("library.sqlite")));
        assert!(!whole(&world.here()).unwrap());
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id1]), 0);
        assert_eq!(world.reads(&v2), Some(second));
        // Nor is it shown whole again while it lacks that.
        assert!(!world.show(true, Vec::new()).await);
    }

    #[tokio::test]
    async fn a_device_holding_a_change_of_this_ones_the_catalog_lacks_shows_it_not_whole() {
        let me = DeviceKey::from_bytes(&[7; 32]).device();
        let other = DeviceKey::from_bytes(&[8; 32]).device();
        let theirs = Catalog::open(
            Db::Memory,
            LibraryId([4; 16]),
            DeviceKey::from_bytes(&[8; 32]),
            Arc::new(SystemClock),
        )
        .unwrap();
        let approve = Fact::DeviceApproved { device: me };
        theirs.record(Origin::User, vec![approve]).await.unwrap();
        let rule = |min_copies| Fact::RuleSet {
            min_copies,
            media: 1,
            offsite: 0,
        };
        // This Device made a change, the other took it in, and this one's
        // Catalog was then rolled back and made another under its number.
        let before = World::catalog(Db::Memory);
        before.record(Origin::User, vec![rule(2)]).await.unwrap();
        (theirs.merge(before.ops_after(&Default::default()).unwrap()))
            .await
            .unwrap();
        let catalog = World::catalog(Db::Memory);
        catalog.record(Origin::User, vec![rule(3)]).await.unwrap();
        let other_ops = theirs.ops_after(&catalog.frontier().unwrap()).unwrap();
        catalog.merge(other_ops).await.unwrap();

        let heads = theirs.heads(None).unwrap();
        let frontier = theirs.frontier().unwrap();
        assert!(!shows_whole(&catalog, &[me], &frontier, &heads));
        assert!(shows_whole(&before, &[me], &Frontier::default(), &heads));
        // Nor does one whose changes are not all held here yet.
        assert!(!shows_whole(&before, &[me], &frontier, &heads));
        // Nor one holding a change, this Catalog lacks, of another Device
        // the Vault was opened for.
        assert!(!shows_whole(
            &before,
            &[me, other],
            &Frontier::default(),
            &heads
        ));
    }

    /// Another Device's Catalog, in the Library of `World`.
    fn other_device() -> Catalog {
        Catalog::open(
            Db::Memory,
            LibraryId([4; 16]),
            DeviceKey::from_bytes(&[8; 32]),
            Arc::new(SystemClock),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_device_this_one_removed_itself_keeps_nothing_from_being_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, first), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let gone = DeviceKey::from_bytes(&[9; 32]).device();
        (world.record(vec![Fact::DeviceApproved { device: gone }])).await;
        (world.record(vec![Fact::DeviceRemoved { device: gone }])).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);

        // No Device sends it this one's changes made after the removal,
        // and the Catalog holds every one before it.
        assert!(world.show(false, Vec::new()).await);
        assert_eq!(world.let_go_again(), vec![id2]);
        assert!(world.forget(&[id2]) >= 5_000_000);
        assert_eq!(world.reads(&v1), Some(first));
    }

    /// A Library of one Device whose Catalog is kept in `home`, with two
    /// Versions written before the Vault counted, the second sharing the
    /// first's chunks; the first recorded, held and let go, and the second
    /// too if `both`.
    async fn rolled_back_world(
        dir: &Path,
        both: bool,
    ) -> (World, FileId, [(Version, Vec<u8>); 2], VersionId) {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let vault = dir.join("vault");
        let versions = pinned_versions(&vault);
        let world = World::with(&vault, Db::File(home.join("library.sqlite"))).await;
        let file = world.file("/a").await;
        let mut ids = vec![world.held_before(file, &versions[0].0).await];
        if both {
            ids.push(world.held_before(file, &versions[1].0).await);
        }
        for id in &ids {
            world.release(*id).await;
        }
        assert_eq!(world.forget(&ids), 0);
        (world, file, versions, ids[0])
    }

    #[tokio::test]
    async fn a_device_approved_and_lost_with_a_restore_keeps_the_catalog_from_being_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let (mut world, file, [(v1, first), _], id1) = rolled_back_world(dir.path(), true).await;
        back_up(&dir.path().join("home"), &dir.path().join("backup"));
        // A Device approved, which then took in the first's contents
        // restored as a new Version, and went offline; the Mover saw it.
        let d2 = DeviceKey::from_bytes(&[9; 32]).device();
        (world.record(vec![Fact::DeviceApproved { device: d2 }])).await;
        world.held_before(file, &v1).await;
        note_seen(&world.here()).unwrap();
        world.catalog = World::catalog(Db::File(dir.path().join("backup/library.sqlite")));

        // The Catalog names neither, and every pinned chunk is still named
        // by a Version it holds, but the Vault saw the Device.
        assert_eq!(leftovers(&world.here()).unwrap(), 0);
        assert!(!world.show(true, Vec::new()).await);
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.forget(&[id1]), 0);
        assert_eq!(world.reads(&v1), Some(first));
    }

    #[tokio::test]
    async fn a_store_added_and_lost_with_a_restore_keeps_the_catalog_from_being_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let (mut world, file, [(v1, first), _], _) = rolled_back_world(dir.path(), true).await;
        back_up(&dir.path().join("home"), &dir.path().join("backup"));
        // A Store added, whose Catalog Copy took in the first's contents
        // restored as a new Version.
        let store = StoreId::new();
        (world.record(vec![Fact::StoreAdded {
            store,
            kind: StoreKind::LocalDisk {
                device: world.device,
                path: PathBuf::from("/media/c"),
            },
        }]))
        .await;
        world.held_before(file, &v1).await;
        note_seen(&world.here()).unwrap();
        world.catalog = World::catalog(Db::File(dir.path().join("backup/library.sqlite")));

        assert_eq!(leftovers(&world.here()).unwrap(), 0);
        assert!(!world.show(true, Vec::new()).await);
        assert!(world.let_go_again().is_empty());
        assert_eq!(world.reads(&v1), Some(first));
    }

    #[tokio::test]
    async fn a_version_a_restore_took_from_the_catalog_goes_only_once_the_wait_has_gone_by() {
        let dir = tempfile::tempdir().unwrap();
        let (mut world, file, [_, (v2, second)], _) = rolled_back_world(dir.path(), false).await;
        back_up(&dir.path().join("home"), &dir.path().join("backup"));
        // Approved and recorded before this Agent kept what it saw: only
        // the second Version's own chunks, named by nothing now, tell.
        let d2 = DeviceKey::from_bytes(&[9; 32]).device();
        (world.record(vec![Fact::DeviceApproved { device: d2 }])).await;
        world.held_before(file, &v2).await;
        world.catalog = World::catalog(Db::File(dir.path().join("backup/library.sqlite")));
        assert!(leftovers(&world.here()).unwrap() > 0);

        // Shown whole but for those chunks, taken as left by a crash: they
        // wait the old chunk wait, 30 days unless set.
        let peers = FakePeers(true, Some(Vec::new()));
        let start = world.now.load(std::sync::atomic::Ordering::SeqCst);
        let free_at = start + 30 * DAY_MS;
        let shown = world.show_with(&peers, Vec::new()).await;
        assert_eq!(shown, Shown::Waiting(Some(free_at)));
        for day in 1..30 {
            world.at(start + day * DAY_MS);
            world.show_with(&peers, Vec::new()).await;
        }
        world.at(free_at - 1);
        assert_eq!(world.show_with(&peers, Vec::new()).await, shown);
        assert!(forget_leftovers(&world.here()).unwrap().is_none());
        assert_eq!(world.reads(&v2), Some(second));
        // Once it has gone by, they go: the risk ADR 0027 takes.
        world.at(free_at);
        assert_eq!(world.show_with(&peers, Vec::new()).await, Shown::Whole);
        let forgot = forget_leftovers(&world.here()).unwrap().unwrap();
        assert!(forgot.freed >= 5_000_000, "freed {}", forgot.freed);
        assert_eq!(world.reads(&v2), None);
    }

    #[tokio::test]
    async fn a_device_that_asked_to_sync_unknown_to_the_catalog_keeps_it_from_being_shown_whole() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        // As the Link keeps any Device that asks.
        let stranger = DeviceKey::from_bytes(&[9; 32]).device();
        lock(&world.vault).saw(&[stranger.0], &[]).unwrap();

        assert!(!world.show(true, Vec::new()).await);
    }

    #[tokio::test]
    async fn a_device_removed_from_a_vault_it_had_before_keeps_the_catalog_from_being_shown_whole()
    {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        // The Vault was another Device's, as before a recovery that this
        // Device made, removing it.
        let old = DeviceKey::from_bytes(&[9; 32]).device();
        Vault::open(dir.path(), &LIBRARY_KEY)
            .unwrap()
            .opened_for(old.0)
            .unwrap();
        let world = World::new(dir.path()).await;
        (world.record(vec![Fact::DeviceApproved { device: old }])).await;
        (world.record(vec![Fact::DeviceRemoved { device: old }])).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);

        // It recorded the Versions held here, and may hand them over still.
        let shown = world
            .show_with(&FakePeers(true, Some(Vec::new())), Vec::new())
            .await;
        assert_eq!(shown, Shown::Not(NotWhole::Removed(old), false));
        assert!(world.let_go_again().is_empty());
    }

    #[tokio::test]
    async fn a_vault_named_in_the_catalog_as_another_devices_tells_it_was_had_before() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let old = DeviceKey::from_bytes(&[9; 32]).device();
        let vault = lock(&world.vault).id();
        (world.record(vec![
            Fact::DeviceApproved { device: old },
            Fact::StoreAdded {
                store: StoreId::new(),
                kind: StoreKind::Vault { device: old, vault },
            },
        ]))
        .await;
        (world.record(vec![Fact::DeviceRemoved { device: old }])).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);

        let shown = world
            .show_with(&FakePeers(true, Some(Vec::new())), Vec::new())
            .await;
        assert_eq!(shown, Shown::Not(NotWhole::Removed(old), false));
    }

    #[tokio::test]
    async fn a_device_heard_of_that_the_catalog_does_not_name_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let [(v1, _), (v2, _)] = pinned_versions(dir.path());
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        world.held_before(file, &v1).await;
        let id2 = world.held_before(file, &v2).await;
        world.release(id2).await;
        assert_eq!(world.forget(&[id2]), 0);
        // As one in `addresses.json`, or that asked to sync or wrote a
        // letter in this run.
        let heard = DeviceKey::from_bytes(&[9; 32]).device();

        let shown = world
            .show_with(&FakePeers(true, Some(vec![heard])), Vec::new())
            .await;
        assert_eq!(shown, Shown::Not(NotWhole::Unknown(heard), false));
        assert_eq!(waiting_on_whole(&world.here()).unwrap(), 1);

        // Too many heard to keep: none can be checked.
        let shown = world.show_with(&FakePeers(true, None), Vec::new()).await;
        assert_eq!(shown, Shown::Not(NotWhole::HeardTooMany, false));
    }
}
