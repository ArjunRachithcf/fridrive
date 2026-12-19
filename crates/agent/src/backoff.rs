//! How long a Store that failed is left before it is tried again: `first`
//! after a failure, then twice as long after each failure in a row, up to
//! `LONGEST` times `first` (an hour, with the default minute). So a Store
//! that stays down, such as Proton Drive while the network is out or the
//! CLI signed out, is not called every minute all day (fair use), and one
//! that was out a moment is soon tried again. A Store that works again
//! starts over.
//!
//! The Mover and the Catalog Copies share one [`Retries`], so a Store that
//! works again for one, as a disk plugged back in that the Mover finds
//! usable, a Proton Drive a Catalog Copy got through to (unless the
//! Mover's last put there failed), or every Store after the Device wakes,
//! is tried again at once by both: neither waits out a wait that grew
//! while the Store was away, least of all the Catalog Copy, the one a
//! Library is recovered from.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fridrive_catalog::StoreId;
use tokio::sync::watch;

/// The waits of every Store, shared by all that use the Stores.
pub(crate) struct Retries {
    backoff: Mutex<Backoff>,
    /// Changed when a Store left out may be tried now.
    again: watch::Sender<()>,
}

impl Retries {
    pub(crate) fn new(first: Duration) -> Retries {
        Retries {
            backoff: Mutex::new(Backoff::new(first)),
            again: watch::channel(()).0,
        }
    }

    /// See [`Backoff::failed`].
    pub(crate) fn failed(&self, store: StoreId) -> Duration {
        self.lock().failed(store)
    }

    /// `store` worked: the next failure starts over, and it is tried again
    /// now by all that left it out.
    pub(crate) fn worked(&self, store: StoreId) {
        if self.lock().worked(store) {
            self.again.send_replace(());
        }
    }

    /// How long until `store` is tried again, if it is left out now.
    pub(crate) fn left(&self, store: StoreId) -> Option<Duration> {
        self.lock().left(store)
    }

    /// The Stores left out now.
    pub(crate) fn out(&self) -> Vec<StoreId> {
        self.lock().out().collect()
    }

    /// How long until the first Store left out is tried again.
    pub(crate) fn soonest(&self) -> Option<Duration> {
        self.lock().soonest()
    }

    /// See [`Backoff::try_now`].
    pub(crate) fn try_now(&self) {
        self.lock().try_now();
        self.again.send_replace(());
    }

    /// Wakes all that plan with the Stores, as when one is left out for
    /// another reason than its waits, such as refusing Catalog Copies.
    pub(crate) fn wake(&self) {
        self.again.send_replace(());
    }

    /// Changes each time a Store left out may be tried now.
    pub(crate) fn tried_again(&self) -> watch::Receiver<()> {
        self.again.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, Backoff> {
        self.backoff.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The longest wait, in waits after a first failure.
const LONGEST: u32 = 60;

struct Backoff {
    first: Duration,
    waits: HashMap<StoreId, Wait>,
}

struct Wait {
    /// Tried again from then on.
    until: Instant,
    /// How long it was last left out.
    wait: Duration,
}

impl Backoff {
    fn new(first: Duration) -> Backoff {
        Backoff {
            first,
            waits: HashMap::new(),
        }
    }

    /// `store` failed: it is left out for `first`, or twice as long as last
    /// time when it failed again once tried. A failure found while it is
    /// left out already, as by a call made before, changes nothing.
    /// Returns how long it is left out from now.
    fn failed(&mut self, store: StoreId) -> Duration {
        let now = Instant::now();
        let longest = self.first * LONGEST;
        let wait = match self.waits.get(&store) {
            Some(w) if w.until > now => return w.until - now,
            Some(w) => (w.wait * 2).min(longest),
            None => self.first.min(longest),
        };
        self.waits.insert(
            store,
            Wait {
                until: now + wait,
                wait,
            },
        );
        wait
    }

    /// `store` worked: the next failure starts over. Returns whether it had
    /// failed.
    fn worked(&mut self, store: StoreId) -> bool {
        self.waits.remove(&store).is_some()
    }

    /// How long until `store` is tried again, if it is left out now.
    fn left(&self, store: StoreId) -> Option<Duration> {
        let w = self.waits.get(&store)?;
        Some(w.until.saturating_duration_since(Instant::now())).filter(|left| !left.is_zero())
    }

    /// The Stores left out now.
    fn out(&self) -> impl Iterator<Item = StoreId> + '_ {
        self.waits
            .keys()
            .copied()
            .filter(|store| self.left(*store).is_some())
    }

    /// How long until the first Store left out is tried again.
    fn soonest(&self) -> Option<Duration> {
        self.waits
            .keys()
            .filter_map(|store| self.left(*store))
            .min()
    }

    /// Every Store is tried again now, as after the Device woke; one that
    /// fails again waits twice as long as last time all the same.
    fn try_now(&mut self) {
        let now = Instant::now();
        for w in self.waits.values_mut() {
            w.until = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: Duration = Duration::from_secs(60);

    #[test]
    fn each_failure_in_a_row_doubles_the_wait_up_to_an_hour() {
        let mut backoff = Backoff::new(FIRST);
        let store = StoreId::new();
        let mut waits = Vec::new();
        for _ in 0..9 {
            waits.push(backoff.failed(store));
            backoff.try_now();
        }
        let minutes: Vec<u64> = waits.iter().map(|w| w.as_secs() / 60).collect();
        assert_eq!(minutes, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[test]
    fn a_failure_while_left_out_changes_nothing_and_one_that_worked_starts_over() {
        let mut backoff = Backoff::new(FIRST);
        let (store, other) = (StoreId::new(), StoreId::new());
        backoff.failed(store);
        assert!(backoff.failed(store) <= FIRST);
        assert!(backoff.left(store).is_some());
        assert_eq!(backoff.out().collect::<Vec<_>>(), vec![store]);
        assert_eq!(backoff.left(other), None);

        backoff.try_now();
        assert_eq!(backoff.left(store), None);
        assert_eq!(backoff.soonest(), None);
        assert_eq!(backoff.failed(store), FIRST * 2);

        assert!(backoff.worked(store));
        assert!(!backoff.worked(store));
        assert_eq!(backoff.failed(store), FIRST);
    }
}
