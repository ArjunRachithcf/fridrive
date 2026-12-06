//! What two Devices that cannot reach each other say in their letters, and
//! when they write one: the mailbox's state machine (see `mailbox`, which
//! carries the letters, and ADR 0014, which argues it is right).
//!
//! Each Device keeps, for each other one, a [`Peer`]:
//!
//! - what the other holds at least (`holds`): its Frontier in its newest
//!   letter, or this Catalog's when the two last synced level directly;
//! - what it will hold once it takes in every letter this Device wrote it
//!   (`sent`), so a change goes out once;
//! - this Device's current run of letters to it, numbered from 1, and how
//!   far the other said it read them with none missing (`acked`), and the
//!   highest it saw;
//! - the same of the other's letters to this Device (`theirs`).
//!
//! A letter carries the writer's Frontier, the changes after `sent` (at
//! most `LETTER_OPS`), its run and number, how far the writer read the
//! reader's current run (and the highest number it saw), and whether it
//! asks for an answer.
//!
//! The reader answers a letter only when it is fresh (not one read before,
//! nor of an older run) and it asked, or it added something to the
//! Catalog, or it showed a letter before it missing (a number seen above
//! the ones read with none missing). A letter whose changes are held back
//! for good (`merge` refuses them, as a fork of a rolled-back Device's,
//! one from a newer FriDrive, or one from a clock far ahead) adds nothing
//! and gets no answer.
//!
//! The writer writes when there are changes after `sent` the other lacks,
//! when an answer is due, or when it asks: it asks when it knows nothing of
//! what the other holds, or when letters of its run went unread for
//! `RESEND_AFTER`, at most once each `RESEND_AFTER`. When the other says a
//! letter of this run is missing (it saw a later one), the writer starts a
//! new run: `sent` is forgotten and the letter carries every change after
//! `holds`, and asks. Answers never make it send again what it sent.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use fridrive_catalog::{Catalog, DeviceId, Frontier, MergeReport, OpBatch};
use fridrive_vault::SEALED_LIMIT;

/// The most bytes of changes one letter carries; the rest go in the next
/// ones.
pub const LETTER_OPS: usize = SEALED_LIMIT as usize - (1 << 20);

/// One letter, opened.
#[derive(Debug, Clone)]
pub struct Letter {
    pub from: DeviceId,
    pub to: DeviceId,
    /// What the writer holds.
    pub frontier: Frontier,
    /// Whether the writer asks for an answer.
    pub asks: bool,
    /// The writer's run of letters to the reader, and this letter's number
    /// in it, from 1.
    pub run: u64,
    pub n: u64,
    /// The reader's run the writer read, how far with none missing, and
    /// the highest number it saw.
    pub read_run: u64,
    pub read: u64,
    pub seen: u64,
    pub ops: OpBatch,
}

/// A letter to put, and what follows once it is put.
pub struct Outgoing {
    pub letter: Letter,
    /// What the reader holds once it takes it in, when known.
    covers: Option<Frontier>,
    new_run: bool,
    /// It carries changes or asks, so it waits for the reader to say it
    /// read it.
    waits: bool,
}

/// The other Device's letters this one read, in their current run.
#[derive(Default, Clone)]
struct Theirs {
    run: u64,
    /// Every number up to this one was read.
    read: u64,
    /// Numbers above `read` that were read.
    ahead: BTreeSet<u64>,
}

impl Theirs {
    fn seen(&self) -> u64 {
        self.ahead.last().copied().unwrap_or(self.read)
    }

    /// Whether letter `n` of `run` is new here; does not note it.
    fn fresh(&self, run: u64, n: u64) -> bool {
        run > self.run || (run == self.run && n > self.read && !self.ahead.contains(&n))
    }

    fn note(&mut self, run: u64, n: u64) {
        if run > self.run {
            *self = Theirs {
                run,
                ..Theirs::default()
            };
        }
        if run < self.run || n <= self.read {
            return;
        }
        self.ahead.insert(n);
        while self.ahead.remove(&(self.read + 1)) {
            self.read += 1;
        }
    }
}

/// What this Device knows of one other.
#[derive(Clone)]
struct Peer {
    holds: Option<Frontier>,
    sent: Option<Frontier>,
    /// The level the Links gave when this was made.
    level: Option<Frontier>,
    run: u64,
    /// The newest letter of `run` written.
    n: u64,
    /// How far the other read `run` with none missing.
    acked: u64,
    /// When the first letter of `run` not acked was written.
    unacked_since: Option<Instant>,
    /// The newest letter of `run` that carried changes or asked: until the
    /// other read it, the run is not acked.
    waiting: u64,
    /// It saw a letter of `run` above one it did not read.
    missing: bool,
    /// When this Device last asked it for an answer.
    asked_at: Option<Instant>,
    /// A letter of it needs an answer.
    answer: bool,
    theirs: Theirs,
}

/// Every other Device's [`Peer`], and when to ask again.
pub struct Exchange {
    peers: HashMap<DeviceId, Peer>,
    resend: Duration,
    /// The last run started, so each is numbered above the one before.
    last_run: u64,
}

impl Exchange {
    pub fn new(resend: Duration) -> Exchange {
        Exchange {
            peers: HashMap::new(),
            resend,
            last_run: 0,
        }
    }

    /// A run number above every one before: the wall clock in
    /// milliseconds, so it also stands above those of an earlier Agent.
    fn next_run(&mut self) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        self.last_run = now.max(self.last_run + 1);
        self.last_run
    }

    /// Notes that `device` and this Device were last level at `level`, as
    /// the Links say; when that changed since, everything known of it
    /// starts again from there, as a sync made the letters before moot.
    pub fn level(&mut self, device: DeviceId, level: Option<Frontier>) {
        if self.peers.get(&device).is_some_and(|p| p.level == level) {
            return;
        }
        let run = self.next_run();
        self.peers.insert(
            device,
            Peer {
                holds: level.clone(),
                sent: None,
                level,
                run,
                n: 0,
                acked: 0,
                unacked_since: None,
                waiting: 0,
                missing: false,
                asked_at: None,
                answer: false,
                theirs: Theirs::default(),
            },
        );
    }

    /// Takes `letter` into `catalog`. A letter from a Device not kept
    /// (`level` never named it, as one removed) is only merged.
    pub async fn take(&mut self, catalog: &Catalog, letter: Letter) -> Result<MergeReport, String> {
        let report = catalog.merge(letter.ops).await.map_err(|e| e.to_string())?;
        let Some(peer) = self.peers.get_mut(&letter.from) else {
            return Ok(report);
        };
        let fresh = peer.theirs.fresh(letter.run, letter.n);
        peer.theirs.note(letter.run, letter.n);
        // A Frontier older than one already known, as in a letter given
        // back from the trash, says nothing of what it holds now.
        let older = (peer.holds.as_ref())
            .is_some_and(|h| h.includes(&letter.frontier) && !letter.frontier.includes(h));
        if !older {
            peer.holds = Some(letter.frontier);
        }
        if letter.read_run == peer.run {
            peer.acked = peer.acked.max(letter.read);
            if peer.acked >= peer.waiting {
                peer.unacked_since = None;
            }
            if letter.seen > letter.read && fresh {
                peer.missing = true;
            }
        }
        let gap = peer.theirs.seen() > peer.theirs.read;
        if fresh && (letter.asks || report.added > 0 || gap) {
            peer.answer = true;
        }
        Ok(report)
    }

    /// The letter to write `to` now, if one is due; nothing changes until
    /// `wrote` says it was put.
    pub fn letter(
        &self,
        catalog: &Catalog,
        me: DeviceId,
        to: DeviceId,
        now: Instant,
    ) -> Result<Option<Outgoing>, String> {
        let Some(peer) = self.peers.get(&to) else {
            return Ok(None);
        };
        let new_run = peer.missing;
        let base = match new_run {
            true => peer.holds.clone(),
            false => match (&peer.sent, &peer.holds) {
                (Some(sent), Some(holds)) => Some(sent.joined(holds)),
                (sent, holds) => sent.clone().or_else(|| holds.clone()),
            },
        };
        let waited = |since: Option<Instant>| since.is_some_and(|t| now >= t + self.resend);
        let may_ask = peer.asked_at.is_none_or(|t| now >= t + self.resend);
        let asks = new_run || (may_ask && (base.is_none() || waited(peer.unacked_since)));
        let frontier = catalog.frontier().map_err(|e| e.to_string())?;
        let (ops, covers) = match &base {
            None => (OpBatch::default(), None),
            Some(base) => {
                let ops =
                    (catalog.ops_after_within(base, LETTER_OPS)).map_err(|e| e.to_string())?;
                let covers = base.with(&ops);
                (ops, Some(covers))
            }
        };
        let news = base.as_ref().is_some_and(|base| base.lacks(&ops) > 0);
        if !news && !peer.answer && !asks {
            return Ok(None);
        }
        let n = if new_run { 1 } else { peer.n + 1 };
        let run = if new_run { 0 } else { peer.run };
        Ok(Some(Outgoing {
            letter: Letter {
                from: me,
                to,
                frontier,
                asks,
                run,
                n,
                read_run: peer.theirs.run,
                read: peer.theirs.read,
                seen: peer.theirs.seen(),
                ops,
            },
            covers,
            new_run,
            waits: news || asks,
        }))
    }

    /// Gives `out` its run number, once, before it is sealed.
    pub fn number(&mut self, out: &mut Outgoing) {
        if out.new_run && out.letter.run == 0 {
            out.letter.run = self.next_run();
        }
    }

    /// `out` was put: what follows from it.
    pub fn wrote(&mut self, out: Outgoing, now: Instant) {
        let Some(peer) = self.peers.get_mut(&out.letter.to) else {
            return;
        };
        if out.new_run {
            peer.run = out.letter.run;
            peer.acked = 0;
            peer.waiting = 0;
            peer.sent = None;
            peer.unacked_since = None;
            peer.missing = false;
        }
        peer.n = out.letter.n;
        if out.waits {
            peer.waiting = out.letter.n;
            peer.unacked_since.get_or_insert(now);
        }
        if out.covers.is_some() {
            peer.sent = out.covers;
        }
        peer.answer = false;
        if out.letter.asks {
            peer.asked_at = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    //! Two Catalogs exchanging letters directly, round by round, as the
    //! mailbox does, with letters lost, changes held back and a Device
    //! restarted on the way.

    use std::sync::Arc;

    use fridrive_catalog::{Db, DeviceKey, Fact, FileId, LibraryId, Origin, SystemClock};

    use super::*;

    const EVERY: Duration = Duration::from_secs(300);
    const RESEND: Duration = Duration::from_secs(6 * 3600);

    struct Side {
        catalog: Catalog,
        me: DeviceId,
        exchange: Exchange,
    }

    async fn two() -> (Side, Side) {
        let library = LibraryId([9; 16]);
        let open = |n: u8| {
            let key = DeviceKey::from_bytes(&[n; 32]);
            let me = key.device();
            let catalog = Catalog::open(Db::Memory, library, key, Arc::new(SystemClock)).unwrap();
            Side {
                catalog,
                me,
                exchange: Exchange::new(RESEND),
            }
        };
        let (a, b) = (open(1), open(2));
        let approve = |d: DeviceId| Fact::DeviceApproved { device: d };
        let both = vec![approve(a.me), approve(b.me)];
        a.catalog.record(Origin::User, both).await.unwrap();
        b.catalog
            .record(Origin::User, vec![approve(a.me)])
            .await
            .unwrap();
        for (from, to) in [(&a, &b), (&b, &a)] {
            let ops = from
                .catalog
                .ops_after(&to.catalog.frontier().unwrap())
                .unwrap();
            to.catalog.merge(ops).await.unwrap();
        }
        let mut sides = (a, b);
        let level = sides.0.catalog.frontier().unwrap();
        let (a_me, b_me) = (sides.0.me, sides.1.me);
        sides.0.exchange.level(b_me, Some(level.clone()));
        sides.1.exchange.level(a_me, Some(level));
        sides
    }

    async fn save(side: &Side, path: &str) {
        let fact = Fact::FileAdded {
            file: FileId::new(),
            path: path.into(),
        };
        side.catalog.record(Origin::User, vec![fact]).await.unwrap();
    }

    /// Letters on their way, each to its Device.
    #[derive(Default)]
    struct Post {
        to_a: Vec<Letter>,
        to_b: Vec<Letter>,
        written: usize,
    }

    /// What a round may do to letters on the way, and to changes taken in.
    #[derive(Default)]
    struct Mischief {
        /// Letters from A lost before B reads them.
        lose_from_a: usize,
        /// A's changes B never takes in.
        refuse: Vec<fridrive_catalog::SignedOp>,
    }

    /// One round on each side: read what came, then write what is due.
    async fn round(a: &mut Side, b: &mut Side, post: &mut Post, now: Instant, m: &mut Mischief) {
        let came = std::mem::take(&mut post.to_a);
        if let Some(letter) = step(a, b.me, came, now, m).await {
            post.written += 1;
            if m.lose_from_a > 0 {
                m.lose_from_a -= 1;
            } else {
                post.to_b.push(letter);
            }
        }
        let came = std::mem::take(&mut post.to_b);
        if let Some(letter) = step(b, a.me, came, now, m).await {
            post.written += 1;
            post.to_a.push(letter);
        }
    }

    /// One side's half of a round: takes in `came`, less the changes it
    /// refuses, and writes what is due to `to`.
    async fn step(
        side: &mut Side,
        to: DeviceId,
        came: Vec<Letter>,
        now: Instant,
        m: &Mischief,
    ) -> Option<Letter> {
        for mut letter in came {
            letter.ops.0.retain(|op| !m.refuse.contains(op));
            side.exchange.take(&side.catalog, letter).await.unwrap();
        }
        let mut out = (side.exchange)
            .letter(&side.catalog, side.me, to, now)
            .unwrap()?;
        side.exchange.number(&mut out);
        let letter = out.letter.clone();
        side.exchange.wrote(out, now);
        Some(letter)
    }

    /// Runs `rounds` rounds from `start`, returning when the clock got to.
    async fn run(
        a: &mut Side,
        b: &mut Side,
        post: &mut Post,
        mut now: Instant,
        rounds: usize,
        m: &mut Mischief,
    ) -> Instant {
        for _ in 0..rounds {
            round(a, b, post, now, m).await;
            now += EVERY;
        }
        now
    }

    fn level(a: &Side, b: &Side) -> bool {
        a.catalog.frontier().unwrap() == b.catalog.frontier().unwrap()
    }

    #[tokio::test]
    async fn changes_on_both_sides_meet_and_then_nothing_is_written() {
        let (mut a, mut b) = two().await;
        let mut post = Post::default();
        save(&a, "/a1").await;
        save(&b, "/b1").await;
        let now = Instant::now();
        // Both write in the same round, so the letters cross.
        let now = run(&mut a, &mut b, &mut post, now, 10, &mut Mischief::default()).await;
        assert!(level(&a, &b));
        assert!(post.written <= 4, "{} letters", post.written);
        let before = post.written;
        // A day with nothing new: nothing written.
        run(
            &mut a,
            &mut b,
            &mut post,
            now,
            288,
            &mut Mischief::default(),
        )
        .await;
        assert_eq!(post.written, before);
    }

    #[tokio::test]
    async fn a_change_held_back_for_good_costs_no_letters_after_the_first() {
        let (mut a, mut b) = two().await;
        let mut post = Post::default();
        let before = a.catalog.frontier().unwrap();
        save(&a, "/forked").await;
        let refused = a.catalog.ops_after(&before).unwrap().0;
        let refused: Vec<_> = (refused.into_iter())
            .filter(|op| before.lacks(&OpBatch(vec![op.clone()])) == 1)
            .collect();
        assert_eq!(refused.len(), 1);
        let mut m = Mischief {
            refuse: refused,
            ..Mischief::default()
        };
        // Three days: B never takes it in, as a change of a fork.
        let now = run(&mut a, &mut b, &mut post, Instant::now(), 3 * 288, &mut m).await;
        assert!(!level(&a, &b));
        // The change, a question once its letter went unanswered, and the
        // answer to it.
        assert!(post.written <= 3, "{} letters", post.written);
        // A later change goes once (B cannot take it either: it follows the
        // one held back), the same question and answer follow, and then
        // nothing more for days.
        let written = post.written;
        save(&a, "/later").await;
        let now = run(&mut a, &mut b, &mut post, now, 288, &mut m).await;
        assert!(post.written <= written + 3, "{} letters", post.written);
        let written = post.written;
        run(&mut a, &mut b, &mut post, now, 3 * 288, &mut m).await;
        assert_eq!(post.written, written);
    }

    #[tokio::test]
    async fn a_letter_lost_is_sent_again_once_a_later_one_shows_it_missing() {
        let (mut a, mut b) = two().await;
        let mut post = Post::default();
        save(&a, "/lost").await;
        let mut m = Mischief {
            lose_from_a: 1,
            ..Mischief::default()
        };
        let now = run(&mut a, &mut b, &mut post, Instant::now(), 2, &mut m).await;
        assert!(!level(&a, &b));
        save(&a, "/after").await;
        let now = run(&mut a, &mut b, &mut post, now, 10, &mut m).await;
        assert!(level(&a, &b));
        assert!(post.written <= 6, "{} letters", post.written);
        quiet(&mut a, &mut b, &mut post, now).await;
    }

    #[tokio::test]
    async fn the_last_letter_lost_is_asked_about_and_sent_again() {
        let (mut a, mut b) = two().await;
        let mut post = Post::default();
        save(&a, "/lost").await;
        let mut m = Mischief {
            lose_from_a: 1,
            ..Mischief::default()
        };
        // Nothing else changes: after `RESEND` A asks, B says what it
        // missed, and A sends it again.
        let rounds = (RESEND.as_secs() / EVERY.as_secs()) as usize + 5;
        let now = run(&mut a, &mut b, &mut post, Instant::now(), rounds, &mut m).await;
        assert!(level(&a, &b));
        assert!(post.written <= 5, "{} letters", post.written);
        quiet(&mut a, &mut b, &mut post, now).await;
    }

    #[tokio::test]
    async fn a_device_away_for_days_is_asked_four_times_a_day_at_most() {
        let (mut a, mut b) = two().await;
        let mut post = Post::default();
        save(&a, "/while-away").await;
        // For two days B is off: none of A's letters reaches it.
        let mut m = Mischief {
            lose_from_a: usize::MAX,
            ..Mischief::default()
        };
        let now = run(&mut a, &mut b, &mut post, Instant::now(), 2 * 288, &mut m).await;
        // The change, then a question every six hours.
        assert!(post.written <= 1 + 8, "{} letters", post.written);
        // B is back: the next question shows what it missed, and it gets it.
        let rounds = (RESEND.as_secs() / EVERY.as_secs()) as usize + 5;
        let now = run(
            &mut a,
            &mut b,
            &mut post,
            now,
            rounds,
            &mut Mischief::default(),
        )
        .await;
        assert!(level(&a, &b));
        quiet(&mut a, &mut b, &mut post, now).await;
    }

    #[tokio::test]
    async fn a_device_restarted_mid_exchange_asks_and_catches_up() {
        let (mut a, mut b) = two().await;
        let mut post = Post::default();
        save(&a, "/before").await;
        let now = run(
            &mut a,
            &mut b,
            &mut post,
            Instant::now(),
            1,
            &mut Mischief::default(),
        )
        .await;
        // A restarts: it knows nothing of B, and B's letters in flight
        // are of runs it never started.
        a.exchange = Exchange::new(RESEND);
        a.exchange.level(b.me, None);
        save(&a, "/after").await;
        save(&b, "/from-b").await;
        let now = run(&mut a, &mut b, &mut post, now, 12, &mut Mischief::default()).await;
        assert!(level(&a, &b));
        assert!(post.written <= 8, "{} letters", post.written);
        quiet(&mut a, &mut b, &mut post, now).await;
    }

    /// Two days with nothing new write nothing.
    async fn quiet(a: &mut Side, b: &mut Side, post: &mut Post, now: Instant) {
        let written = post.written;
        run(a, b, post, now, 2 * 288, &mut Mischief::default()).await;
        assert_eq!(post.written, written, "letters went on");
    }
}
