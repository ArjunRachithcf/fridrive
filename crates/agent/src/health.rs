//! What this Device last saw of the other Devices and its Stores, for
//! `fri status`: when it last synced with each other Device, and since when
//! it cannot reach one, or use one of its Stores, and why.
//!
//! Kept in `<home>/health.json`, so a Store unplugged or a Device away
//! since before the Agent restarted still shows since when. A Store's
//! failure is cleared by the next put or check that reaches it, a Device's
//! by the next sync this Device asks for and gets.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use fridrive_catalog::{DeviceId, StoreId};
use fridrive_protocol::Failing;
use serde::{Deserialize, Serialize};

pub struct Health {
    path: PathBuf,
    kept: Mutex<Kept>,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    /// By Device, as hex.
    #[serde(default)]
    devices: BTreeMap<String, Link>,
    /// By Store id.
    #[serde(default)]
    stores: BTreeMap<String, Outage>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Link {
    #[serde(default)]
    last_sync_ms: Option<u64>,
    #[serde(default)]
    failing: Option<Outage>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Outage {
    since_ms: u64,
    why: String,
}

impl From<Outage> for Failing {
    fn from(o: Outage) -> Failing {
        Failing {
            since_ms: o.since_ms,
            why: o.why,
        }
    }
}

impl Health {
    /// What `path` keeps; a missing or unreadable file is a clean slate.
    pub fn open(path: PathBuf) -> Health {
        let kept = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Health {
            path,
            kept: Mutex::new(kept),
        }
    }

    /// When this Device last synced with `device`, and since when it cannot
    /// reach it, if it cannot.
    pub fn device(&self, device: DeviceId) -> (Option<u64>, Option<Failing>) {
        let kept = self.lock();
        let link = kept.devices.get(&device.to_string()).cloned();
        let link = link.unwrap_or_default();
        (link.last_sync_ms, link.failing.map(Failing::from))
    }

    /// Since when this Device cannot use `store`, if it cannot.
    pub fn store(&self, store: StoreId) -> Option<Failing> {
        self.lock()
            .stores
            .get(&store.to_string())
            .cloned()
            .map(Failing::from)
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
            failed(&mut link.failing, why)
        })
    }

    /// `store` was used. Returns whether it was failing until now.
    pub fn store_reached(&self, store: StoreId) -> bool {
        self.change(|kept| kept.stores.remove(&store.to_string()).is_some())
    }

    /// `store` cannot be used. Returns whether that is news.
    pub fn store_failed(&self, store: StoreId, why: &str) -> bool {
        self.change(|kept| {
            let mut outage = kept.stores.remove(&store.to_string());
            let news = failed(&mut outage, why);
            kept.stores.insert(store.to_string(), outage.expect("set"));
            news
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Changes what is kept, and writes it out when that changed anything.
    /// A file that cannot be written is said each time; the Agent goes on
    /// without it.
    fn change<T>(&self, f: impl FnOnce(&mut Kept) -> T) -> T {
        let mut kept = self.lock();
        let before = serde_json::to_vec(&*kept).expect("health serialises");
        let result = f(&mut kept);
        let json = serde_json::to_vec(&*kept).expect("health serialises");
        if json == before {
            return result;
        }
        let aside = self.path.with_extension("json.new");
        let written = std::fs::File::create(&aside)
            .and_then(|mut f| f.write_all(&json))
            .and_then(|()| std::fs::rename(&aside, &self.path));
        if let Err(e) = written {
            eprintln!("fridrive-agent: cannot write {}: {e}", self.path.display());
        }
        result
    }
}

/// Notes a failure for `why`, keeping since when it has been failing.
/// Returns whether it is news.
fn failed(outage: &mut Option<Outage>, why: &str) -> bool {
    match outage {
        Some(o) if o.why == why => false,
        Some(o) => {
            o.why = why.to_owned();
            true
        }
        None => {
            *outage = Some(Outage {
                since_ms: now_ms(),
                why: why.to_owned(),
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
