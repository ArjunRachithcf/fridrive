//! Push events (ADR 0026): what changes in the Agent, sent to every client
//! that called `subscribe`, so none has to poll `status`.
//!
//! One task, `publish`, wakes when the Catalog, the health of Stores and
//! Devices, or the requests to join change, and at least every
//! `LOOK_EVERY` for what changes with time alone, such as a Store failing
//! for over a day becoming an Alert. It works out the Alerts, Stores,
//! syncs, Review queue and requests to join as `status` would, and sends
//! what differs from what it last told. While no client listens it does
//! nothing. Each connection that subscribed has its own `forward` task,
//! which writes the events to it as JSON-RPC notifications.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use fridrive_catalog::{Devices, Jobs, LibraryRule, ReviewQueue, Stores};
use fridrive_protocol::{Alert, Event, Notification, StoreStatus, SyncStatus};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, watch};

use crate::{Agent, current_stores, now_ms, syncs, unmeetable};

/// How many events wait for the slowest client; one further behind is
/// sent `Event::Missed` and reads the state again.
pub const KEPT: usize = 256;
/// How many lines wait to be written to one client.
pub const QUEUED: usize = 64;
/// How often what changes with time alone is looked at again.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// What the clients were last told, each by its id.
#[derive(Default)]
struct Told {
    alerts: BTreeMap<String, Alert>,
    stores: BTreeMap<String, StoreStatus>,
    syncs: BTreeMap<String, SyncStatus>,
    questions: u64,
    /// The Devices asking to join, with the Device each replaces.
    asking: BTreeMap<String, Option<String>>,
}

/// Sends every change to the clients that subscribed, for as long as the
/// Agent runs.
pub async fn publish(agent: Arc<Agent>) {
    let mut told = Told::default();
    let mut catalog_changed = false;
    loop {
        // Taken before looking, so a change made while looking wakes the
        // next round.
        let (catalog, health, links) = match agent.library.lock().await.as_ref() {
            Some(library) => (
                Some(library.catalog.changes()),
                Some(library.health.changes()),
                Some(library.links.changes()),
            ),
            None => (None, None, None),
        };
        if agent.events.receiver_count() > 0 {
            match look(&agent).await {
                Ok(Some(now)) => tell(&agent.events, &mut told, now, catalog_changed),
                Ok(None) => {}
                Err(e) => eprintln!("fridrive-agent: cannot work out the events: {e}"),
            }
        }
        catalog_changed = tokio::select! {
            () = async {
                // A Catalog gone waits for the next Library.
                if let Some(mut c) = catalog
                    && c.next().await
                {
                    return;
                }
                std::future::pending().await
            } => true,
            () = woken(health) => false,
            () = woken(links) => false,
            () = agent.library_set.notified() => false,
            () = tokio::time::sleep(LOOK_EVERY) => false,
        };
    }
}

async fn woken(changes: Option<watch::Receiver<()>>) {
    if let Some(mut c) = changes
        && c.changed().await.is_ok()
    {
        return;
    }
    std::future::pending().await
}

/// The state the events are about, now.
struct Now {
    alerts: Vec<Alert>,
    stores: Vec<StoreStatus>,
    syncs: Vec<SyncStatus>,
    questions: u64,
    asking: BTreeMap<String, Option<String>>,
}

/// What `status` would say of it now; `None` without a Library.
async fn look(agent: &Agent) -> Result<Option<Now>, fridrive_catalog::Error> {
    let library = agent.library.lock().await;
    let Some(library) = library.as_ref() else {
        return Ok(None);
    };
    let stores = library.catalog.read(Stores)?;
    let devices = library.catalog.read(Devices)?;
    let rule = library.catalog.read(LibraryRule)?;
    let jobs = library.catalog.read(Jobs)?;
    let questions = library.catalog.read(ReviewQueue)?.len() as u64;
    let now_ms = now_ms();
    let unmeetable = rule.and_then(|rule| unmeetable(rule, &current_stores(&stores, &devices)));
    let alerts = agent.alerts(library, &stores, rule, unmeetable.as_ref(), now_ms)?;
    let asking = (library.links.asking_to_join().into_iter())
        .map(|(device, replaces)| (device.to_string(), replaces.map(|d| d.to_string())))
        .collect();
    Ok(Some(Now {
        alerts,
        stores: agent.store_statuses(library, stores, &jobs, now_ms)?,
        syncs: syncs(library, devices),
        questions,
        asking,
    }))
}

/// Sends what differs in `now` from what was `told`, and keeps `now` as
/// told.
fn tell(events: &broadcast::Sender<Event>, told: &mut Told, now: Now, catalog_changed: bool) {
    let send = |event| drop(events.send(event));
    if catalog_changed {
        send(Event::CatalogChanged);
    }
    let alerts: BTreeMap<_, _> = (now.alerts.into_iter())
        .map(|a| (a.id.clone(), a))
        .collect();
    for (id, alert) in &alerts {
        if told.alerts.get(id) != Some(alert) {
            send(Event::AlertRaised {
                alert: alert.clone(),
            });
        }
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
    if now.questions != told.questions {
        send(Event::ReviewChanged {
            questions: now.questions,
        });
    }
    for (device, replaces) in &now.asking {
        if !told.asking.contains_key(device) {
            send(Event::JoinAsked {
                device: device.clone(),
                replaces: replaces.clone(),
            });
        }
    }
    for device in told.asking.keys().filter(|d| !now.asking.contains_key(*d)) {
        send(Event::JoinAskEnded {
            device: device.clone(),
        });
    }
    *told = Told {
        alerts,
        stores,
        syncs,
        questions: now.questions,
        asking: now.asking,
    };
}

/// Writes the events `heard` to one client's connection, through `out`,
/// until it closes.
pub async fn forward(mut heard: broadcast::Receiver<Event>, out: mpsc::Sender<Vec<u8>>) {
    loop {
        let event = match heard.recv().await {
            Ok(event) => event,
            Err(RecvError::Lagged(_)) => Event::Missed,
            Err(RecvError::Closed) => return,
        };
        let mut line = serde_json::to_vec(&Notification::event(event))
            .expect("protocol types always serialise");
        line.push(b'\n');
        if out.send(line).await.is_err() {
            return;
        }
    }
}
