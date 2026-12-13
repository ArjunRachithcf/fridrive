//! The requests to join that this Device made (`Status::joins_out`), and
//! how each ended, so a client that went away meanwhile finds where its
//! join stands and how it ended (#164). Kept in memory for this run of the
//! Agent: a restart ends every request anyway, as its connection goes.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::DeviceId;
use fridrive_protocol::{JoinOut, JoinState, RpcError};
use tokio::sync::watch;

use crate::now_ms;

pub struct Joins {
    list: Mutex<Vec<JoinOut>>,
    next: AtomicU64,
    changed: watch::Sender<()>,
}

impl Joins {
    pub fn new() -> Joins {
        Joins {
            list: Mutex::new(Vec::new()),
            next: AtomicU64::new(1),
            changed: watch::Sender::new(()),
        }
    }

    fn list_mut(&self) -> std::sync::MutexGuard<'_, Vec<JoinOut>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wakes after any request changed.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Every request listed, oldest first.
    pub fn list(&self) -> Vec<JoinOut> {
        self.list_mut().clone()
    }

    /// Forgets every request but the takeover waits still running, as a
    /// new request is made: those that ended, including one a new `join`
    /// dropped; never request `keep`.
    pub fn clear(&self, keep: Option<u64>) {
        let keep = keep.map(|id| id.to_string());
        self.list_mut()
            .retain(|j| j.state == JoinState::TakeoverWaiting || Some(&j.id) == keep.as_ref());
        self.changed.send_replace(());
    }

    /// Lists a request being made to `device`; returns its id.
    pub fn asked(&self, device: DeviceId, replaces: Option<DeviceId>, recovered: bool) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.list_mut().push(JoinOut {
            id: id.to_string(),
            state: JoinState::Asked,
            device: device.to_string(),
            code: String::new(),
            replaces: replaces.map(|d| d.to_string()),
            recovered,
            since_ms: now_ms(),
            error: None,
        });
        self.changed.send_replace(());
        id
    }

    /// Request `id` is held by the Device asked, to approve with `code`.
    pub fn waiting(&self, id: u64, code: &str) {
        self.change(id, |j| {
            j.state = match j.recovered {
                true => JoinState::TakeoverWaiting,
                false => JoinState::Waiting,
            };
            j.code = code.to_owned();
        });
    }

    /// Request `id` ended: approved, or refused with why. A request that
    /// ended already keeps how.
    pub fn ended(&self, id: u64, outcome: Result<(), RpcError>) {
        self.change(id, |j| {
            if matches!(j.state, JoinState::Approved | JoinState::Refused) {
                return;
            }
            match outcome {
                Ok(()) => j.state = JoinState::Approved,
                Err(e) => {
                    j.state = JoinState::Refused;
                    j.error = Some(e);
                }
            }
        });
    }

    fn change(&self, id: u64, change: impl FnOnce(&mut JoinOut)) {
        let id = id.to_string();
        let mut list = self.list_mut();
        let Some(join) = list.iter_mut().find(|j| j.id == id) else {
            return;
        };
        let was = join.clone();
        change(join);
        if *join != was {
            join.since_ms = now_ms();
            drop(list);
            self.changed.send_replace(());
        }
    }

    /// How request `id` ended, once it did; `None` while it runs, or once
    /// it is no longer listed.
    pub fn outcome(&self, id: u64) -> Option<Result<(), RpcError>> {
        let id = id.to_string();
        let list = self.list_mut();
        let join = list.iter().find(|j| j.id == id)?;
        match join.state {
            JoinState::Approved => Some(Ok(())),
            JoinState::Refused => Some(Err(join.error.clone().unwrap_or_else(|| {
                RpcError::new(RpcError::JOIN_FAILED, "the join did not go through")
            }))),
            _ => None,
        }
    }

    /// Whether request `id` is still listed.
    pub fn listed(&self, id: u64) -> bool {
        let id = id.to_string();
        self.list_mut().iter().any(|j| j.id == id)
    }

    /// Ends request `id` with `error` if it is dropped while still being
    /// asked, as when the client making it goes away.
    pub fn guard(&self, id: u64, error: RpcError) -> Guard<'_> {
        Guard {
            joins: self,
            id,
            error: Some(error),
        }
    }
}

/// See `Joins::guard`.
pub struct Guard<'a> {
    joins: &'a Joins,
    id: u64,
    error: Option<RpcError>,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let id = self.id.to_string();
        let asked =
            (self.joins.list_mut().iter()).any(|j| j.id == id && j.state == JoinState::Asked);
        if asked && let Some(error) = self.error.take() {
            self.joins.ended(self.id, Err(error));
        }
    }
}
