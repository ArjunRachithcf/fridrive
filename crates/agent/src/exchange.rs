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
//! the ones read with none missing). A letter whose changes `merge` holds
//! back (a fork of a rolled-back Device's for good; one from a newer
//! FriDrive or a clock far ahead for a while) adds nothing and gets no
//! answer, unless it asked; once the other read every letter yet lacks
//! them, the writer sends them again, right away, then after
//! `RESEND_AFTER`, twice and four times as long.
//!
//! The writer writes when there are changes after `sent` the other lacks,
//! when an answer is due, or when it asks: it asks when it knows nothing of
//! what the other holds, or when letters of its run went unread for
//! `RESEND_AFTER`, at most once each `RESEND_AFTER`. When the other says a
//! letter of this run is missing (it saw a later one), the writer starts a
//! new run: `sent` is forgotten and the letter carries every change after
//! `holds`, and asks. Answers never make it send again what it sent.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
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
    /// It sends again changes the reader held back.
    again: bool,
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
    /// The other read every letter that carried changes, yet lacks some
    /// it was sent: `merge` held them back.
    lacking: bool,
    /// When changes held back were last sent again, and how many times in
    /// a row.
    forgot_at: Option<Instant>,
    forgot: u32,
    theirs: Theirs,
}

/// Every other Device's [`Peer`], and when to ask again.
pub struct Exchange {
    peers: HashMap<DeviceId, Peer>,
    resend: Duration,
    /// The last run started, so each is numbered above the one before.
    last_run: u64,
    /// Where the last run is kept, so a run of a later Agent is numbered
    /// above it even when the clock was set back.
    kept: Option<PathBuf>,
}

impl Exchange {
    /// Asks again after `resend`; keeps the last run in `kept`, if given.
    pub fn new(resend: Duration, kept: Option<PathBuf>) -> Exchange {
        let last_run = (kept.as_ref())
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        Exchange {
            peers: HashMap::new(),
            resend,
            last_run,
            kept,
        }
    }

    /// A run number above every one before, in this Agent or an earlier
    /// one: the wall clock in milliseconds, or one more than the last.
    fn next_run(&mut self) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        self.last_run = now.max(self.last_run + 1);
        if let Some(path) = &self.kept {
            let aside = path.with_extension("new");
            let kept = std::fs::write(&aside, self.last_run.to_string())
                .and_then(|()| std::fs::rename(&aside, path));
            if let Err(e) = kept {
                eprintln!(
                    "fridrive-agent: cannot keep the mailbox's run in {}: {e}",
                    path.display()
                );
            }
        }
        self.last_run
    }

    /// Forgets every Device not in `others`, as one removed.
    pub fn keep_only(&mut self, others: &BTreeSet<DeviceId>) {
        self.peers.retain(|d, _| others.contains(d));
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
                lacking: false,
                forgot_at: None,
                forgot: 0,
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
        // A new run of the other's (an Agent started again, maybe on a
        // Catalog restored from a backup, ADR 0010): what it holds is what
        // this letter says, and nothing sent before counts.
        if letter.run > peer.theirs.run {
            peer.sent = None;
        }
        peer.theirs.note(letter.run, letter.n);
        // A fresh letter says what it holds now, even less than before (a
        // Catalog restored); an older Frontier in a letter read before, as
        // one given back from the trash, says nothing.
        let older = (peer.holds.as_ref())
            .is_some_and(|h| h.includes(&letter.frontier) && !letter.frontier.includes(h));
        if fresh || !older {
            peer.holds = Some(letter.frontier.clone());
        }
        if letter.read_run == peer.run {
            peer.acked = peer.acked.max(letter.read);
            if peer.acked >= peer.waiting {
                peer.unacked_since = None;
            }
            if letter.seen > letter.read && fresh {
                peer.missing = true;
            }
            // It read every letter that carried changes, yet lacks some it
            // was sent: `merge` held them back, for good (a fork) or for a
            // while (a clock ahead, an approval not there yet). `letter`
            // sends them again, while it still lacks them.
            let lacks_sent =
                (peer.sent.as_ref()).is_some_and(|sent| !letter.frontier.includes(sent));
            if fresh && peer.waiting > 0 && letter.read >= peer.waiting && lacks_sent {
                peer.lacking = true;
            } else if fresh && !lacks_sent {
                peer.lacking = false;
                peer.forgot = 0;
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
        // Changes held back go again with every change after what it
        // holds, asking, once it read every letter: right away the first
        // time, then after `resend`, twice and four times as long.
        let wait = self.resend * 2u32.pow(peer.forgot.saturating_sub(1).min(2));
        let again = !new_run
            && peer.lacking
            && peer.acked >= peer.waiting
            && (peer.forgot == 0 || peer.forgot_at.is_none_or(|at| now >= at + wait));
        let base = match new_run || again {
            true => peer.holds.clone(),
            false => match (&peer.sent, &peer.holds) {
                (Some(sent), Some(holds)) => Some(sent.joined(holds)),
                (sent, holds) => sent.clone().or_else(|| holds.clone()),
            },
        };
        let waited = |since: Option<Instant>| since.is_some_and(|t| now >= t + self.resend);
        let may_ask = peer.asked_at.is_none_or(|t| now >= t + self.resend);
        let asks = new_run || again || (may_ask && (base.is_none() || waited(peer.unacked_since)));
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
            again,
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
        if out.again {
            peer.forgot_at = Some(now);
            peer.forgot += 1;
        }
        if out.letter.asks {
            peer.asked_at = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    //! Catalogs exchanging letters directly, round by round, as the mailbox
    //! does, on clocks the test moves: with letters lost, read twice or
    //! out of order, changes `merge` holds back (a fork, a clock ahead),
    //! Devices restarted or restored, and the Links coming and going.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use fridrive_catalog::{Clock, Db, DeviceKey, Fact, FileId, LibraryId, Origin};

    use super::*;

    const EVERY: Duration = Duration::from_secs(300);
    const RESEND: Duration = Duration::from_secs(6 * 3600);
    const DAY: usize = 288;
    const LIBRARY: LibraryId = LibraryId([9; 16]);

    /// A clock the test moves, as the rounds go by.
    struct TestClock(AtomicU64);

    impl Clock for TestClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct Side {
        catalog: Catalog,
        clock: Arc<TestClock>,
        me: DeviceId,
        exchange: Exchange,
        /// Where its Exchange keeps its run.
        kept: PathBuf,
    }

    impl Side {
        fn new(n: u8, dir: &tempfile::TempDir) -> Side {
            let key = DeviceKey::from_bytes(&[n; 32]);
            let me = key.device();
            let clock = Arc::new(TestClock(AtomicU64::new(1_000_000_000)));
            let catalog = Catalog::open(Db::Memory, LIBRARY, key, clock.clone()).unwrap();
            let kept = dir.path().join(format!("run-{n}"));
            Side {
                catalog,
                clock,
                me,
                exchange: Exchange::new(RESEND, Some(kept.clone())),
                kept,
            }
        }

        /// The Agent restarts: everything in memory is gone.
        fn restart(&mut self, other: DeviceId) {
            self.exchange = Exchange::new(RESEND, Some(self.kept.clone()));
            self.exchange.level(other, None);
        }

        fn tick(&self) {
            self.clock
                .0
                .fetch_add(EVERY.as_millis() as u64, Ordering::SeqCst);
        }
    }

    struct Pair {
        a: Side,
        b: Side,
        post: Post,
        now: Instant,
        _dir: tempfile::TempDir,
    }

    /// A and B, approved and level, and apart from now on.
    async fn pair() -> Pair {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (Side::new(1, &dir), Side::new(2, &dir));
        let x = DeviceKey::from_bytes(&[3; 32]).device();
        let approve = |d: DeviceId| Fact::DeviceApproved { device: d };
        let all = vec![approve(a.me), approve(b.me), approve(x)];
        a.catalog.record(Origin::User, all).await.unwrap();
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
        let level = a.catalog.frontier().unwrap();
        assert_eq!(level, b.catalog.frontier().unwrap());
        a.exchange.level(b.me, Some(level.clone()));
        b.exchange.level(a.me, Some(level));
        Pair {
            a,
            b,
            post: Post::default(),
            now: Instant::now(),
            _dir: dir,
        }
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

    /// What happens to A's letters on their way.
    #[derive(Default, Clone, Copy, PartialEq)]
    enum Way {
        #[default]
        Delivered,
        /// The next this many are lost.
        Lost(usize),
        /// Each arrives twice.
        Twice,
        /// Each arrives a round late, after the next one.
        Late,
        /// None arrives: B is off.
        Off,
    }

    impl Pair {
        /// Runs `rounds` rounds: each side reads what came, then writes
        /// what is due; A's letters go as `way` says.
        async fn run(&mut self, rounds: usize, mut way: Way) {
            let mut late: Vec<Letter> = Vec::new();
            for _ in 0..rounds {
                let came = std::mem::take(&mut self.post.to_a);
                if let Some(letter) = step(&mut self.a, self.b.me, came, self.now).await {
                    self.post.written += 1;
                    match way {
                        Way::Delivered => self.post.to_b.push(letter),
                        Way::Lost(n) if n > 0 => way = Way::Lost(n - 1),
                        Way::Lost(_) => self.post.to_b.push(letter),
                        Way::Twice => {
                            self.post.to_b.push(letter.clone());
                            self.post.to_b.push(letter);
                        }
                        Way::Late => late.push(letter),
                        Way::Off => {}
                    }
                }
                if way == Way::Late && late.len() > 1 {
                    // The newer first, then the one held up.
                    late.reverse();
                    self.post.to_b.append(&mut late);
                }
                let came = std::mem::take(&mut self.post.to_b);
                if way == Way::Off {
                    // B is off: it reads and writes nothing.
                } else if let Some(letter) = step(&mut self.b, self.a.me, came, self.now).await {
                    self.post.written += 1;
                    self.post.to_a.push(letter);
                }
                self.now += EVERY;
                self.a.tick();
                self.b.tick();
            }
            self.post.to_b.append(&mut late);
        }

        fn level(&self) -> bool {
            self.a.catalog.frontier().unwrap() == self.b.catalog.frontier().unwrap()
        }

        /// Runs until A and B are level, at most `rounds`; then two quiet
        /// days write nothing. Returns how many letters it took.
        async fn converge(&mut self, rounds: usize) -> usize {
            for _ in 0..rounds {
                if self.level() && self.post.to_a.is_empty() && self.post.to_b.is_empty() {
                    break;
                }
                self.run(1, Way::Delivered).await;
            }
            assert!(self.level(), "not level after {rounds} rounds");
            // The answers still due.
            self.run(2, Way::Delivered).await;
            let written = self.post.written;
            self.run(2 * DAY, Way::Delivered).await;
            assert_eq!(self.post.written, written, "letters went on");
            written
        }
    }

    /// One side's half of a round: takes in `came` and writes what is due.
    async fn step(
        side: &mut Side,
        to: DeviceId,
        came: Vec<Letter>,
        now: Instant,
    ) -> Option<Letter> {
        for letter in came {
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

    /// Rounds in `RESEND`, and a few more.
    fn resend_rounds() -> usize {
        (RESEND.as_secs() / EVERY.as_secs()) as usize + 5
    }

    #[tokio::test]
    async fn changes_on_both_sides_meet_even_when_their_letters_cross() {
        let mut p = pair().await;
        save(&p.a, "/a1").await;
        save(&p.b, "/b1").await;
        // Both write in the same round, so the letters cross.
        let written = p.converge(10).await;
        assert!(written <= 4, "{written} letters");
    }

    #[tokio::test]
    async fn a_letter_read_twice_or_out_of_order_changes_nothing_more() {
        let mut p = pair().await;
        save(&p.a, "/1").await;
        p.run(1, Way::Twice).await;
        save(&p.a, "/2").await;
        p.run(1, Way::Late).await;
        save(&p.a, "/3").await;
        p.run(2, Way::Late).await;
        let written = p.converge(resend_rounds() * 2).await;
        assert!(written <= 10, "{written} letters");
    }

    #[tokio::test]
    async fn a_letter_lost_is_sent_again_once_a_later_one_shows_it_missing() {
        let mut p = pair().await;
        save(&p.a, "/lost").await;
        p.run(2, Way::Lost(1)).await;
        assert!(!p.level());
        save(&p.a, "/after").await;
        let written = p.converge(10).await;
        assert!(written <= 6, "{written} letters");
    }

    #[tokio::test]
    async fn the_last_letter_lost_is_asked_about_and_sent_again() {
        let mut p = pair().await;
        save(&p.a, "/lost").await;
        p.run(1, Way::Lost(1)).await;
        // Nothing else changes: after `RESEND` A asks, B says what it
        // missed, and A sends it again.
        let written = p.converge(resend_rounds()).await;
        assert!(written <= 5, "{written} letters");
    }

    #[tokio::test]
    async fn a_device_away_for_days_is_asked_four_times_a_day_at_most() {
        let mut p = pair().await;
        save(&p.a, "/while-away").await;
        p.run(2 * DAY, Way::Off).await;
        // The change, then a question every six hours.
        assert!(p.post.written <= 1 + 8, "{} letters", p.post.written);
        // B is back: the next question shows what it missed.
        p.converge(resend_rounds()).await;
    }

    #[tokio::test]
    async fn a_change_from_a_clock_ahead_is_sent_again_once_it_can_be_taken_in() {
        let mut p = pair().await;
        // Letters already go both ways.
        save(&p.a, "/a").await;
        save(&p.b, "/b").await;
        p.converge(10).await;
        // B clock is six hours fast: A holds B's change back as from
        // the future, and every later one of B's after it.
        p.b.clock.0.fetch_add(6 * 3600 * 1000, Ordering::SeqCst);
        save(&p.b, "/from-the-future").await;
        p.run(1, Way::Delivered).await;
        assert!(!p.level());
        save(&p.b, "/later").await;
        p.run(2, Way::Delivered).await;
        // A writes in the meantime, so B sees A read its letters yet lacks
        // the changes: B sends them again, asking, and A holds them back
        // again and answers. B's clock stays fast for four hours.
        save(&p.a, "/meanwhile").await;
        p.run(48, Way::Delivered).await;
        assert!(!p.level());
        // Its clock is right again and A's passed the change's time too;
        // with nothing more written on either side, B sends them again
        // six hours after the last time, and A takes them in.
        p.b.clock.0.fetch_sub(6 * 3600 * 1000, Ordering::SeqCst);
        let before = p.post.written;
        let written = p.converge(2 * resend_rounds()).await - before;
        assert!(written <= 6, "{written} letters");
    }

    #[tokio::test]
    async fn a_fork_held_back_for_good_costs_a_few_letters_a_day() {
        let mut p = pair().await;
        // Device X was restored from a backup and made another change under
        // the same number: A holds one, B the other, and each holds the
        // other's back for good (`Reused`).
        let x_key = [3; 32];
        let forks: [(&Side, &[&str]); 2] = [(&p.a, &["/fork-1", "/fork-1b"]), (&p.b, &["/fork-2"])];
        for (side, paths) in forks {
            let x = Catalog::open(
                Db::Memory,
                LIBRARY,
                DeviceKey::from_bytes(&x_key),
                Arc::new(TestClock(AtomicU64::new(side.clock.now_ms()))),
            )
            .unwrap();
            let ops = side.catalog.ops_after(&Frontier::default()).unwrap();
            x.merge(ops).await.unwrap();
            for path in paths {
                let fact = Fact::FileAdded {
                    file: FileId::new(),
                    path: (*path).into(),
                };
                x.record(Origin::User, vec![fact]).await.unwrap();
            }
            let ops = x.ops_after(&side.catalog.frontier().unwrap()).unwrap();
            side.catalog.merge(ops).await.unwrap();
        }
        save(&p.a, "/a").await;
        save(&p.b, "/b").await;
        p.run(DAY, Way::Delivered).await;
        let first_day = p.post.written;
        p.run(DAY, Way::Delivered).await;
        let second_day = p.post.written - first_day;
        p.run(DAY, Way::Delivered).await;
        let third_day = p.post.written - first_day - second_day;
        // The fork goes again right away, then after 6, 12, and every 24
        // hours, asking, and is answered: a few letters on the first day,
        // a round trip a day after that, never one a round.
        assert!(first_day <= 12, "{first_day} letters on the first day");
        assert!(second_day <= 4, "{second_day} letters on the second day");
        assert!(third_day <= 4, "{third_day} letters on the third day");
        // Everything else got through.
        let has = |side: &Side, path: &str| {
            (side.catalog.read(fridrive_catalog::FileAt(path.into())))
                .unwrap()
                .is_some()
        };
        assert!(has(&p.b, "/a") && has(&p.a, "/b"));
        assert!(has(&p.a, "/fork-1") && !has(&p.a, "/fork-2"));
        assert!(has(&p.b, "/fork-2") && !has(&p.b, "/fork-1"));
    }

    #[tokio::test]
    async fn a_writer_restarted_mid_exchange_asks_and_catches_up() {
        let mut p = pair().await;
        save(&p.a, "/before").await;
        p.run(1, Way::Delivered).await;
        let b = p.b.me;
        p.a.restart(b);
        save(&p.a, "/after").await;
        save(&p.b, "/from-b").await;
        let written = p.converge(12).await;
        assert!(written <= 9, "{written} letters");
    }

    #[tokio::test]
    async fn a_reader_restarted_mid_exchange_catches_up() {
        let mut p = pair().await;
        save(&p.a, "/1").await;
        p.run(1, Way::Delivered).await;
        save(&p.a, "/2").await;
        let a = p.a.me;
        p.b.restart(a);
        let written = p.converge(resend_rounds()).await;
        assert!(written <= 9, "{written} letters");
    }

    #[tokio::test]
    async fn a_catalog_restored_from_a_backup_is_sent_what_it_lost() {
        let mut p = pair().await;
        let backup = p.b.catalog.ops_after(&Frontier::default()).unwrap();
        for n in 0..3 {
            save(&p.a, &format!("/lost-in-the-restore-{n}")).await;
        }
        p.converge(10).await;
        // B's Catalog comes back from the backup: it lacks A's change, and
        // its Agent starts again.
        let key = DeviceKey::from_bytes(&[2; 32]);
        p.b.catalog = Catalog::open(Db::Memory, LIBRARY, key, p.b.clock.clone()).unwrap();
        p.b.catalog.merge(backup).await.unwrap();
        let a = p.a.me;
        p.b.restart(a);
        assert!(!p.level());
        p.converge(12).await;
    }

    #[tokio::test]
    async fn a_new_level_from_the_links_starts_over_from_there() {
        let mut p = pair().await;
        save(&p.a, "/1").await;
        p.run(1, Way::Lost(1)).await;
        // A sync went through for a moment, then the Links went again:
        // both start over from what it left.
        let ops =
            p.a.catalog
                .ops_after(&p.b.catalog.frontier().unwrap())
                .unwrap();
        p.b.catalog.merge(ops).await.unwrap();
        let level = p.b.catalog.frontier().unwrap();
        let (a, b) = (p.a.me, p.b.me);
        p.a.exchange.level(b, Some(level.clone()));
        p.b.exchange.level(a, Some(level));
        save(&p.b, "/2").await;
        p.converge(10).await;
    }

    #[test]
    fn a_run_is_numbered_above_the_last_kept_whatever_the_clock_says() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("run");
        // A run numbered by a clock far ahead, since set right.
        let ahead = u64::MAX / 2;
        std::fs::write(&kept, ahead.to_string()).unwrap();
        let mut exchange = Exchange::new(RESEND, Some(kept.clone()));
        let run = exchange.next_run();
        assert!(run > ahead);
        let mut again = Exchange::new(RESEND, Some(kept));
        assert!(again.next_run() > run);
    }
}
