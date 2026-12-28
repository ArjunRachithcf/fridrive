//! Push events (ADR 0026): what changes in the Agent, sent to every client
//! that called `subscribe`, so none has to poll `status`.
//!
//! One task, `publish`, wakes when the Catalog, the health of Stores and
//! Devices, or the requests to join, asked of this Device or made by it,
//! change, and at least every
//! `LOOK_EVERY` for what changes with time alone, such as a Store failing
//! for over a day becoming an Alert; never more than once every
//! `LOOK_GAP`, so a busy Library costs one look a second at most. It works
//! out the Alerts, Stores, syncs, Rule, health, Review queue and requests to join as
//! `status` would, and sends what differs from what it last told, each
//! event numbered, all with the Library held: a `status` read after says
//! which events it already shows (`Status::events_seq`). On a Device with
//! no Library yet it tells only the requests to join it made. While no
//! client listens it only keeps since when Files have no Copy left. Each
//! connection that subscribed has its own `forward` task, which writes the
//! events to it as JSON-RPC notifications.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fridrive_catalog::{Devices, Jobs, LibraryRule, ReviewQueue, StoreId, Stores, WithoutCopy};
use fridrive_protocol::{
    Alert, AlertKind, DeviceEntry, Event, JoinAsking, JoinOut, MAX_LINE, Notification, Pushed,
    RpcError, Rule, StoreStatus, SyncStatus, Unmeetable,
};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, watch};

use crate::library::Library;
use crate::{
    Agent, AlertsOf, HealthNow, current_stores, device_entries, internal, joins_asked, now_ms,
    own_disk, rule_catching_up, rule_of, syncs, too_long, unmeetable, vault_disk,
};

/// How many events wait for the slowest client; one further behind is
/// sent `Event::Missed` and reads the state again.
pub const KEPT: usize = 256;
/// How many lines wait to be written to one client.
pub const QUEUED: usize = 64;
/// How often what changes with time alone is looked at again.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// The least time between two looks.
const LOOK_GAP: Duration = Duration::from_secs(1);
/// How far the date a Store is retired on may move before its Alert is
/// sent again: it moves a little at every look of the Mover, as the
/// notice is counted while the Agent runs (`retire::Retiring::due`).
const RETIRE_MOVES: u64 = 60 * 60 * 1000;

/// What the clients were last told, each by its id.
#[derive(Default)]
struct Told {
    alerts: BTreeMap<String, Alert>,
    stores: BTreeMap<String, StoreStatus>,
    syncs: BTreeMap<String, SyncStatus>,
    /// The Devices of the Library, by their keys, as `devices` lists them.
    devices: BTreeMap<String, DeviceEntry>,
    questions: u64,
    /// The Devices asking to join, by their keys.
    asking: BTreeMap<String, JoinAsking>,
    /// The requests to join this Device made, by their ids.
    joins_out: BTreeMap<String, JoinOut>,
    /// The Rule, once told.
    rule: Option<RuleNow>,
    /// This Device's health, once told.
    health: Option<HealthNow>,
}

/// The Rule as `status` says it and `Event::RuleChanged` tells it.
#[derive(Clone, PartialEq)]
struct RuleNow {
    rule: Option<Rule>,
    unmeetable: Option<Unmeetable>,
    rule_catching_up: bool,
}

/// Whether each Store is on this Device's own disk, found when it was
/// last found failing or not, since telling touches the disk.
#[derive(Default)]
struct OwnDisks {
    vault_disk: Option<String>,
    found: HashMap<StoreId, (Option<u64>, bool)>,
}

/// What `round` keeps from one to the next.
pub struct State {
    told: Told,
    own_disks: OwnDisks,
}

impl State {
    /// Nothing told yet, for the Agent in `home`.
    pub fn new(home: &std::path::Path) -> State {
        State {
            told: Told::default(),
            own_disks: OwnDisks {
                vault_disk: vault_disk(home),
                found: HashMap::new(),
            },
        }
    }
}

/// Sends every change to the clients that subscribed, for as long as the
/// Agent runs.
pub async fn publish(agent: Arc<Agent>) {
    // What wakes it, kept from one round to the next so no change is lost
    // between them, and taken again for each new Library.
    let mut watching: Option<(usize, Watching)> = None;
    let mut joins = agent.joins.changes();
    loop {
        let mut new_library = false;
        if let Some(library) = agent.library.lock().await.as_ref() {
            let which = Arc::as_ptr(&library.catalog) as usize;
            if watching.as_ref().is_none_or(|(w, _)| *w != which) {
                watching = Some((
                    which,
                    Watching {
                        catalog: library.catalog.changes(),
                        health: library.health.changes(),
                        links: library.links.changes(),
                    },
                ));
                new_library = true;
            }
        }
        let catalog_changed = match &mut watching {
            // What changed before it was watched is told at once.
            Some(_) if new_library => true,
            Some((_, w)) => w.woken(&agent, &mut joins).await,
            None => {
                tokio::select! {
                    () = agent.library_set.notified() => {}
                    Ok(()) = joins.changed() => {}
                    () = tokio::time::sleep(LOOK_EVERY) => {}
                }
                false
            }
        };
        if agent.events.receiver_count() > 0 {
            round(&agent, catalog_changed).await;
        } else {
            time_no_copy(&agent).await;
        }
        tokio::time::sleep(LOOK_GAP).await;
    }
}

/// Keeps since when Files have no Copy left, which `round` does as it works
/// out the Alerts: else the wait before that Alert would only start with the
/// first client to ask.
async fn time_no_copy(agent: &Agent) {
    if let Some(library) = agent.library.lock().await.as_ref() {
        let catching_up = rule_catching_up(library);
        let seen = (library.catalog.read(WithoutCopy))
            .and_then(|any| agent.no_copy_for_long(library, any, catching_up, now_ms()));
        if let Err(e) = seen {
            eprintln!("fridrive-agent: cannot tell which Files have no Copy: {e}");
        }
    }
}

/// What a Library tells of its changes.
struct Watching {
    catalog: fridrive_catalog::Changes,
    health: watch::Receiver<()>,
    links: watch::Receiver<()>,
}

impl Watching {
    /// Waits for a change, or for a new Library or `LOOK_EVERY`; says
    /// whether the Catalog changed. Checked first, so it is never left for
    /// a later round when another change comes with it.
    async fn woken(&mut self, agent: &Agent, joins: &mut watch::Receiver<()>) -> bool {
        tokio::select! {
            biased;
            // A Catalog gone waits for the next Library.
            true = self.catalog.next() => true,
            Ok(()) = self.health.changed() => false,
            Ok(()) = self.links.changed() => false,
            Ok(()) = joins.changed() => false,
            () = agent.library_set.notified() => false,
            () = tokio::time::sleep(LOOK_EVERY) => false,
        }
    }
}

/// Looks and tells, with the Library held throughout, so `status`, which
/// holds it too, reads `events_seq` level with what it shows.
/// Also run when a client subscribes, before it is answered: what was told
/// may be old, as nothing is looked at while no client listens, and the
/// client then reads `status`, so every change from then on must be
/// measured from now, such as a request to join ending.
pub async fn round(agent: &Agent, catalog_changed: bool) {
    let mut state = agent.publishing.lock().await;
    let State { told, own_disks } = &mut *state;
    let library = agent.library.lock().await;
    let send = |event| {
        let seq = agent.events_seq.fetch_add(1, Ordering::SeqCst) + 1;
        drop(agent.events.send(Pushed { seq, event }));
    };
    if let Some(library) = library.as_ref() {
        match look(agent, library, own_disks) {
            Ok(now) => tell(&send, told, now, catalog_changed),
            Err(e) => eprintln!("fridrive-agent: cannot work out the events: {e}"),
        }
    }
    tell_joins_out(&send, told, agent.joins.list());
}

/// The state the events are about, now.
struct Now {
    alerts: Vec<Alert>,
    stores: Vec<StoreStatus>,
    syncs: Vec<SyncStatus>,
    devices: Vec<DeviceEntry>,
    questions: u64,
    asking: BTreeMap<String, JoinAsking>,
    rule: RuleNow,
    /// None when it cannot be told now, as was logged.
    health: Option<HealthNow>,
}

/// What `status` would say of it now.
fn look(
    agent: &Agent,
    library: &Library,
    own_disks: &mut OwnDisks,
) -> Result<Now, fridrive_catalog::Error> {
    let stores = library.catalog.read(Stores)?;
    let devices = library.catalog.read(Devices)?;
    let rule = library.catalog.read(LibraryRule)?;
    let jobs = library.catalog.read(Jobs)?;
    let questions = library.catalog.read(ReviewQueue)?.len() as u64;
    let now_ms = now_ms();
    let unmeetable = rule.and_then(|rule| unmeetable(rule, &current_stores(&stores, &devices)));
    let doing = library.health.stores();
    // Read once, so the Alerts and the Rule go by the same.
    let rule_catching_up = rule_catching_up(library);
    let of = AlertsOf {
        stores: &stores,
        doing: &doing,
        unmet: rule.zip(unmeetable.as_ref()),
        out: None,
        catching_up: rule_catching_up,
    };
    let alerts = agent.alerts(library, of, now_ms)?;
    let rule = RuleNow {
        rule: rule.map(rule_of),
        unmeetable,
        rule_catching_up,
    };
    let health = (agent.health(library))
        .map(|(health, _)| health)
        .inspect_err(|e| eprintln!("fridrive-agent: cannot work out the health: {e}"))
        .ok();
    let asking = (joins_asked(library)?.into_iter())
        .map(|j| (j.device.clone(), j))
        .collect();
    // Found again only once the Store starts or stops failing; a Store
    // gone is forgotten.
    own_disks
        .found
        .retain(|store, _| stores.iter().any(|s| s.store == *store));
    let own_disk = |s: &fridrive_catalog::StoreRecord| {
        let failing = doing.store(s.store).map(|f| f.since_ms);
        match own_disks.found.get(&s.store) {
            Some(&(was, own)) if was == failing => own,
            _ => {
                let own = own_disk(library, s, own_disks.vault_disk.as_deref());
                own_disks.found.insert(s.store, (failing, own));
                own
            }
        }
    };
    let stores = crate::listed(library, stores)?;
    Ok(Now {
        alerts,
        stores: agent.store_statuses(library, stores, &doing, &jobs, now_ms, own_disk)?,
        syncs: syncs(library, devices),
        devices: device_entries(library)?,
        questions,
        asking,
        rule,
        health,
    })
}

/// Whether `now` says what `told` said: the same, but for a retirement
/// date moved by less than `RETIRE_MOVES`, and the words saying it.
fn same(told: &Alert, now: &Alert) -> bool {
    if told.kind != AlertKind::StoreRetiring || now.kind != AlertKind::StoreRetiring {
        return told == now;
    }
    let (Some(a), Some(b)) = (told.data.retire_ms, now.data.retire_ms) else {
        return told == now;
    };
    let mut moved = now.clone();
    moved.data.retire_ms = told.data.retire_ms;
    moved.what = told.what.clone();
    moved == *told && a.abs_diff(b) < RETIRE_MOVES
}

/// Sends what differs in `now` from what was `told`, and keeps `now` as
/// told.
fn tell(send: &impl Fn(Event), told: &mut Told, now: Now, catalog_changed: bool) {
    if catalog_changed {
        send(Event::CatalogChanged);
    }
    let mut alerts = BTreeMap::new();
    for alert in now.alerts {
        let alert = match told.alerts.get(&alert.id) {
            // Kept as told, so small moves never add up unseen.
            Some(was) if same(was, &alert) => was.clone(),
            _ => {
                send(Event::AlertRaised {
                    alert: alert.clone(),
                });
                alert
            }
        };
        alerts.insert(alert.id.clone(), alert);
    }
    for id in told.alerts.keys().filter(|id| !alerts.contains_key(*id)) {
        send(Event::AlertCleared { id: id.clone() });
    }
    let stores: BTreeMap<_, _> = (now.stores.into_iter())
        .map(|s| (s.id.clone(), s))
        .collect();
    for (id, store) in &stores {
        if told.stores.get(id) != Some(store) {
            send(Event::StoreChanged {
                store: store.clone(),
            });
        }
    }
    let syncs: BTreeMap<_, _> = (now.syncs.into_iter())
        .map(|s| (s.device.clone(), s))
        .collect();
    for (device, sync) in &syncs {
        if told.syncs.get(device) != Some(sync) {
            send(Event::SyncChanged { sync: sync.clone() });
        }
    }
    let devices: BTreeMap<_, _> = (now.devices.into_iter())
        .map(|d| (d.device.clone(), d))
        .collect();
    for (key, device) in &devices {
        if told.devices.get(key) != Some(device) {
            send(Event::DeviceChanged {
                device: device.clone(),
            });
        }
    }
    for key in told.devices.keys().filter(|k| !devices.contains_key(*k)) {
        send(Event::DeviceGone {
            device: key.clone(),
        });
    }
    if told.rule.as_ref() != Some(&now.rule) {
        send(Event::RuleChanged {
            rule: now.rule.rule,
            unmeetable: now.rule.unmeetable.clone(),
            rule_catching_up: now.rule.rule_catching_up,
        });
    }
    if let Some(health) = now.health
        && told.health.as_ref() != Some(&health)
    {
        send(Event::HealthChanged {
            health: health.health,
            why_incomplete: health.why_incomplete.clone(),
            problems_total: health.problems_total,
            stopped: health.stopped.clone(),
            why_stopped: health.why_stopped.clone(),
        });
        told.health = Some(health);
    }
    if now.questions != told.questions {
        send(Event::ReviewChanged {
            questions: now.questions,
        });
    }
    for (device, asking) in &now.asking {
        if told.asking.get(device) != Some(asking) {
            send(Event::JoinAsked {
                asking: asking.clone(),
            });
        }
    }
    for device in told.asking.keys().filter(|d| !now.asking.contains_key(*d)) {
        send(Event::JoinAskEnded {
            device: device.clone(),
        });
    }
    told.alerts = alerts;
    told.stores = stores;
    told.syncs = syncs;
    told.devices = devices;
    told.questions = now.questions;
    told.asking = now.asking;
    told.rule = Some(now.rule);
}

/// Sends what differs in the requests to join this Device made, `now`,
/// from what was `told`, and keeps them as told.
fn tell_joins_out(send: &impl Fn(Event), told: &mut Told, now: Vec<JoinOut>) {
    let now: BTreeMap<_, _> = now.into_iter().map(|j| (j.id.clone(), j)).collect();
    for (id, join) in &now {
        if told.joins_out.get(id) != Some(join) {
            send(Event::JoinChanged { join: join.clone() });
        }
    }
    for id in told.joins_out.keys().filter(|id| !now.contains_key(*id)) {
        send(Event::JoinCleared { id: id.clone() });
    }
    told.joins_out = now;
}

/// The line that pushes `pushed`, or why it cannot be sent: one longer than a
/// client reads (`MAX_LINE`) would end its connection.
pub fn line(pushed: Pushed) -> Result<Vec<u8>, RpcError> {
    let mut line = serde_json::to_vec(&Notification::pushed(pushed))
        .map_err(|e| internal(format!("the event cannot be written: {e}")))?;
    if line.len() > MAX_LINE {
        /// The kinds the log named, each once.
        static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
        let event: serde_json::Value = serde_json::from_slice(&line).unwrap_or_default();
        let kind = event["params"]["event"].as_str().unwrap_or_default();
        if (SAID.lock().unwrap_or_else(|e| e.into_inner())).insert(kind.to_owned()) {
            eprintln!("fridrive-agent: an event was too long to send: {kind}");
        }
        return Err(too_long(line.len()));
    }
    line.push(b'\n');
    Ok(line)
}

/// Writes the events `heard` to one client's connection, through `out`,
/// until it closes.
pub async fn forward(
    mut heard: tokio::sync::broadcast::Receiver<Pushed>,
    out: mpsc::Sender<Vec<u8>>,
) {
    loop {
        let pushed = match heard.recv().await {
            Ok(pushed) => pushed,
            Err(RecvError::Lagged(_)) => Pushed {
                seq: 0,
                event: Event::Missed,
            },
            Err(RecvError::Closed) => return,
        };
        // One that cannot be written is dropped; `status` still says it.
        let Ok(line) = line(pushed) else {
            continue;
        };
        if out.send(line).await.is_err() {
            return;
        }
    }
}
