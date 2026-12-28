//! Long calls as operations (ADR 0026). Every call a connection makes runs
//! on its own task, so a slow one holds up no other; `start` runs a long
//! one as an operation, which replies at once with an id, tells its
//! progress and its end as events to that connection, and stops on
//! `cancel` or when the connection closes.
//!
//! A call stops only where stopping changes nothing: each long call says
//! where it `commit`s, past which a cancel comes too late and it ends with
//! its result. Before that it stops where it looks (`is_cancelled`,
//! `until`), undoing nothing because it did nothing yet that lasts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fridrive_protocol::{Event, Pushed, Reason, RpcError, Step};
use tokio::sync::{Notify, mpsc};

use crate::events;

/// Whether a call is to stop, and whether it is past stopping.
#[derive(Default)]
pub struct Gate {
    state: Mutex<GateState>,
    told: Notify,
}

#[derive(Default)]
struct GateState {
    stage: Stage,
    /// The gate that a cancel goes to instead (`hand_to`).
    handed: Option<Arc<Gate>>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    #[default]
    Running,
    Cancelled,
    Committed,
}

/// A call stopped by a cancel, having changed nothing.
#[derive(Debug, PartialEq, Eq)]
pub struct Stopped;

impl From<Stopped> for RpcError {
    fn from(_: Stopped) -> RpcError {
        cancelled()
    }
}

/// The error an operation stopped by a cancel ends with.
pub fn cancelled() -> RpcError {
    RpcError::new(
        RpcError::CANCELLED,
        "cancelled; nothing was changed".to_string(),
    )
    .because(Reason::Cancelled)
}

impl Gate {
    pub fn new() -> Arc<Gate> {
        Arc::new(Gate::default())
    }

    fn state(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Asks the call to stop. Whether it will: not once it committed.
    pub fn cancel(&self) -> bool {
        let handed = {
            let mut state = self.state();
            match (&state.handed, state.stage) {
                (Some(handed), _) => handed.clone(),
                (None, Stage::Committed) => return false,
                (None, Stage::Cancelled) => return true,
                (None, Stage::Running) => {
                    state.stage = Stage::Cancelled;
                    drop(state);
                    self.told.notify_waiters();
                    return true;
                }
            }
        };
        handed.cancel()
    }

    /// Past this point the call no longer stops; `Stopped` if it was
    /// cancelled first.
    pub fn commit(&self) -> Result<(), Stopped> {
        let mut state = self.state();
        match state.stage {
            Stage::Cancelled => Err(Stopped),
            _ => {
                state.stage = Stage::Committed;
                Ok(())
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.state().stage == Stage::Cancelled
    }

    /// From now on a cancel goes to `to`, and what it says goes: for a
    /// call that waits on work another gate guards. One cancelled already
    /// cancels `to`.
    pub fn hand_to(&self, to: Arc<Gate>) {
        let cancelled = {
            let mut state = self.state();
            state.handed = Some(to.clone());
            state.stage == Stage::Cancelled
        };
        if cancelled {
            to.cancel();
        }
    }

    /// The gate a cancel goes to instead, once handed one.
    pub fn handed(&self) -> Option<Arc<Gate>> {
        self.state().handed.clone()
    }

    /// Ends once the call is cancelled.
    pub async fn cancelled(&self) {
        loop {
            let told = self.told.notified();
            tokio::pin!(told);
            told.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            told.await;
        }
    }

    /// `work`, or `Stopped` once cancelled, dropping it: only for work that
    /// leaves nothing behind when dropped.
    pub async fn until<T>(&self, work: impl Future<Output = T>) -> Result<T, Stopped> {
        tokio::select! {
            biased;
            () = self.cancelled() => Err(Stopped),
            done = work => Ok(done),
        }
    }
}

/// How often, at most, an operation tells how far one step has got.
const TOLD_EVERY: Duration = Duration::from_millis(250);

/// What a call is given to stop by and to tell its progress through.
#[derive(Clone)]
pub struct Op {
    pub gate: Arc<Gate>,
    told: Option<Arc<Teller>>,
}

struct Teller {
    operation: String,
    out: mpsc::Sender<Vec<u8>>,
    /// The step last told, and when.
    last: Mutex<Option<(Step, Instant)>>,
}

impl Op {
    /// For a plain call: it stops when its connection closes, and tells
    /// no one its progress.
    pub fn plain() -> Op {
        Op {
            gate: Gate::new(),
            told: None,
        }
    }

    /// Whether this call was started as an operation, so its progress
    /// reaches a client.
    pub fn is_started(&self) -> bool {
        self.told.is_some()
    }

    /// Tells the connection that started this operation how far it got:
    /// at once for a new step or one done, otherwise now and then. Dropped
    /// if the connection is behind, never waited for.
    pub fn tell(&self, step: Step, done: Option<u64>, total: Option<u64>) {
        let Some(teller) = &self.told else { return };
        {
            let mut last = teller.last.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let due = match *last {
                Some((was, at)) => was != step || done == total || now - at >= TOLD_EVERY,
                None => true,
            };
            if !due {
                return;
            }
            *last = Some((step, now));
        }
        let _ = teller.out.try_send(line(Event::OperationProgress {
            operation: teller.operation.clone(),
            step,
            done,
            total,
            url: None,
        }));
    }

    /// Tells the connection that started this operation the page `url`
    /// to go to in `step`: waited for, never dropped, as the client
    /// cannot go on without it.
    pub async fn tell_url(&self, step: Step, url: String) {
        let Some(teller) = &self.told else { return };
        *teller.last.lock().unwrap_or_else(|e| e.into_inner()) = Some((step, Instant::now()));
        let _ = (teller.out)
            .send(line(Event::OperationProgress {
                operation: teller.operation.clone(),
                step,
                done: None,
                total: None,
                url: Some(url),
            }))
            .await;
    }
}

/// An event as a line for one connection, unnumbered. An operation's end
/// that cannot be sent ends it with why instead, as its client waits for it;
/// any other such event is dropped.
pub fn line(event: Event) -> Vec<u8> {
    let operation = match &event {
        Event::OperationEnded { operation, .. } => Some(operation.clone()),
        _ => None,
    };
    let line = |event| events::line(Pushed { seq: 0, event });
    line(event)
        .or_else(|why| match operation {
            Some(operation) => line(Event::OperationEnded {
                operation,
                result: None,
                error: Some(why),
            }),
            None => Err(why),
        })
        .unwrap_or_default()
}

/// The calls one connection is running.
#[derive(Default)]
pub struct Calls {
    inner: Mutex<CallsInner>,
}

#[derive(Default)]
struct CallsInner {
    next: u64,
    /// Each running call by its key, with its operation's id if started.
    running: HashMap<u64, (Option<String>, Arc<Gate>)>,
}

impl Calls {
    fn inner(&self) -> std::sync::MutexGuard<'_, CallsInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A plain call, with its key for `end`.
    pub fn plain(&self) -> (u64, Op) {
        let op = Op::plain();
        let mut inner = self.inner();
        inner.next += 1;
        let key = inner.next;
        inner.running.insert(key, (None, op.gate.clone()));
        (key, op)
    }

    /// An operation telling its progress through `out`: its key, its id
    /// and what it runs with. One that cannot stop is committed from the
    /// start, so a cancel never says it will.
    pub fn start(&self, out: mpsc::Sender<Vec<u8>>, stoppable: bool) -> (u64, String, Op) {
        let mut inner = self.inner();
        inner.next += 1;
        let key = inner.next;
        let operation = key.to_string();
        let op = Op {
            gate: Gate::new(),
            told: Some(Arc::new(Teller {
                operation: operation.clone(),
                out,
                last: Mutex::new(None),
            })),
        };
        if !stoppable {
            let _ = op.gate.commit();
        }
        inner
            .running
            .insert(key, (Some(operation.clone()), op.gate.clone()));
        (key, operation, op)
    }

    pub fn end(&self, key: u64) {
        self.inner().running.remove(&key);
    }

    /// Cancels the running operation `operation`: whether it will stop;
    /// `None` if none runs by that id.
    pub fn cancel(&self, operation: &str) -> Option<bool> {
        let gate = (self.inner().running.values())
            .find(|(id, _)| id.as_deref() == Some(operation))
            .map(|(_, gate)| gate.clone())?;
        Some(gate.cancel())
    }

    /// Cancels every call, as when the connection closes.
    pub fn cancel_all(&self) {
        let gates: Vec<_> = (self.inner().running.values())
            .map(|(_, gate)| gate.clone())
            .collect();
        for gate in gates {
            gate.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use fridrive_protocol::{MAX_LINE, Notification};

    use super::*;

    #[test]
    fn a_cancel_before_the_commit_stops_the_call_and_the_commit_fails() {
        let gate = Gate::new();
        assert!(gate.cancel());
        assert!(gate.is_cancelled());
        assert_eq!(gate.commit(), Err(Stopped));
        assert!(gate.cancel(), "cancelled twice, it still stops");
    }

    #[test]
    fn a_cancel_after_the_commit_comes_too_late() {
        let gate = Gate::new();
        assert_eq!(gate.commit(), Ok(()));
        assert!(!gate.cancel());
        assert!(!gate.is_cancelled());
        assert_eq!(gate.commit(), Ok(()));
    }

    #[test]
    fn a_handed_gate_says_whether_the_call_stops() {
        let (outer, inner) = (Gate::new(), Gate::new());
        inner.commit().unwrap();
        outer.hand_to(inner.clone());
        assert!(!outer.cancel(), "the work it waits on is past stopping");

        let (outer, inner) = (Gate::new(), Gate::new());
        outer.hand_to(inner.clone());
        assert!(outer.cancel());
        assert!(inner.is_cancelled());
    }

    #[test]
    fn a_committed_gate_handed_to_a_running_one_passes_a_cancel_on() {
        let (outer, inner) = (Gate::new(), Gate::new());
        outer.commit().unwrap();
        assert!(!outer.cancel(), "not handed on yet, it does not stop");
        outer.hand_to(inner.clone());
        assert!(!inner.is_cancelled());
        assert!(outer.cancel());
        assert!(inner.is_cancelled());
    }

    #[test]
    fn a_gate_cancelled_before_it_is_handed_on_cancels_the_next() {
        let (outer, inner) = (Gate::new(), Gate::new());
        outer.cancel();
        outer.hand_to(inner.clone());
        assert!(inner.is_cancelled());
    }

    #[tokio::test]
    async fn until_drops_the_work_once_cancelled() {
        let gate = Gate::new();
        let canceller = gate.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            canceller.cancel();
        });
        let never = std::future::pending::<()>();
        assert_eq!(gate.until(never).await, Err(Stopped));
        assert_eq!(gate.until(async { 7 }).await, Err(Stopped));
        assert_eq!(Gate::new().until(async { 7 }).await, Ok(7));
    }

    #[test]
    fn an_end_too_long_to_send_ends_the_operation_with_why() {
        let long = "x".repeat(MAX_LINE);
        let ended = line(Event::OperationEnded {
            operation: "7".into(),
            result: Some(long.clone().into()),
            error: None,
        });
        assert!(ended.len() < 1000);
        let ended: Notification = serde_json::from_slice(&ended).unwrap();
        let Event::OperationEnded {
            operation,
            result: None,
            error: Some(error),
        } = ended.params.event
        else {
            panic!("{ended:?}");
        };
        assert_eq!(operation, "7");
        assert_eq!(error.reason(), Reason::ReplyTooLong);

        let other = line(Event::DeviceGone { device: long });
        assert!(other.is_empty(), "any other is not sent");
    }

    #[test]
    fn closing_cancels_every_call_and_ended_ones_are_not_found() {
        let calls = Calls::default();
        let (out, _lines) = mpsc::channel(4);
        let (plain_key, plain) = calls.plain();
        let (key, operation, op) = calls.start(out.clone(), true);
        let (_, stuck, _) = calls.start(out, false);
        assert_eq!(calls.cancel(&stuck), Some(false));
        calls.cancel_all();
        assert!(plain.gate.is_cancelled());
        assert!(op.gate.is_cancelled());
        calls.end(key);
        calls.end(plain_key);
        assert_eq!(calls.cancel(&operation), None);
    }
}
