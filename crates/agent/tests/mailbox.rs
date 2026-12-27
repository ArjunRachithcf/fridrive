//! Two Devices that cannot reach each other sync through a Proton Drive
//! Store used as a mailbox; through real Agents on this machine and a fake
//! Proton Drive CLI (`crates/store/tests/fake-proton-drive`) both are
//! signed in to: no test reaches a real Proton account.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_catalog::DeviceKey;
use fridrive_protocol::{Client, FailingKind, HeldBack, Rule, Status, SyncStatus, socket_path};

struct RunningAgent {
    child: Child,
    socket: PathBuf,
}

/// Kills the Agent outright, as a crash or power cut would; one stopped
/// by `sleep` is continued first, even when the test failed meanwhile.
impl Drop for RunningAgent {
    fn drop(&mut self) {
        self.signal(libc::SIGCONT);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl RunningAgent {
    async fn client(&self) -> Client {
        let connect = Client::connect(&self.socket);
        (tokio::time::timeout(ANSWER, connect).await)
            .expect("the Agent did not take the connection in time")
            .unwrap()
    }

    async fn status(&self) -> Status {
        let mut client = self.client().await;
        (tokio::time::timeout(ANSWER, client.status()).await)
            .expect("the Agent did not answer `status` in time")
            .unwrap()
    }
}

/// How long an Agent may take to answer, so a test that would hang fails
/// and says where.
const ANSWER: Duration = Duration::from_secs(30);

/// What the Agent answers to `asked`, within `ANSWER`.
async fn answer<T>(asked: impl std::future::Future<Output = T>) -> T {
    (tokio::time::timeout(ANSWER, asked).await).expect("the Agent did not answer in time")
}

/// One Device's folders, in a place both Devices share: the fake Proton
/// Drive account, and the file that cuts every Link while it exists.
struct Dirs {
    home: PathBuf,
    watched: PathBuf,
    elsewhere: PathBuf,
}

struct Shared {
    /// Dropped last, after the Agents.
    _turn: tokio::sync::SemaphorePermit<'static>,
    _root: tempfile::TempDir,
    account: PathBuf,
    cli: PathBuf,
    no_links: PathBuf,
    /// Cuts only the Links B asks for.
    no_links_from_b: PathBuf,
    a: Dirs,
    b: Dirs,
    c: Dirs,
}

/// Tests that may run at once: each runs two Agents, each starting the
/// Proton CLI every round, which a small machine (a CI runner) cannot
/// keep up with many of at once.
static TURNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn shared() -> Shared {
    let turn = TURNS.acquire().await.expect("never closed");
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let device = |name: &str| {
        let dirs = Dirs {
            home: real.join(name).join("home"),
            watched: real.join(name).join("watched"),
            elsewhere: real.join(name).join("elsewhere"),
        };
        std::fs::create_dir_all(&dirs.watched).unwrap();
        std::fs::create_dir_all(&dirs.elsewhere).unwrap();
        dirs
    };
    let account = real.join("account");
    std::fs::create_dir(&account).unwrap();
    let cli = account.join("proton-drive");
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/tests/fake-proton-drive");
    std::os::unix::fs::symlink(fake, &cli).unwrap();
    std::fs::write(account.join("signed-in"), b"").unwrap();
    Shared {
        a: device("a"),
        b: device("b"),
        c: device("c"),
        account,
        cli,
        no_links: real.join("no-links"),
        no_links_from_b: real.join("no-links-from-b"),
        _root: root,
        _turn: turn,
    }
}

const FOLDER: &str = "/my-files/FriDrive";

impl Shared {
    async fn start(&self, home: &Path) -> RunningAgent {
        self.start_with(home, &[]).await
    }

    /// `start`, with `env` set as well.
    async fn start_with(&self, home: &Path, env: &[(&str, &str)]) -> RunningAgent {
        let agent = RunningAgent {
            child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
                .env("FRIDRIVE_HOME", home)
                .env("FRIDRIVE_LINKS", "direct")
                .env("FRIDRIVE_PROTON_CLI", &self.cli)
                .env("FRIDRIVE_TEST_NO_LINKS_FILE", self.no_links_of(home))
                .env("FRIDRIVE_PACK_WAIT_MS", "0")
                .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
                .env("FRIDRIVE_RETRY_MS", "200")
                .env("FRIDRIVE_SYNC_MS", "200")
                .env("FRIDRIVE_MAIL_MS", "100")
                .envs(env.iter().copied())
                .spawn()
                .unwrap(),
            socket: socket_path(home),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Client::connect(&agent.socket).await.is_err() {
            assert!(
                Instant::now() < deadline,
                "the Agent never opened its socket"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        agent
    }

    /// A Device with a new Library and a Proton Drive Store, its Rule two
    /// Copies with one offsite, and one more Device that joined it.
    async fn two_devices(&self) -> (RunningAgent, RunningAgent) {
        self.two_devices_with(&[]).await
    }

    /// `two_devices`, each started with `env` set as well.
    async fn two_devices_with(&self, env: &[(&str, &str)]) -> (RunningAgent, RunningAgent) {
        let a_agent = self.start_with(&self.a.home, env).await;
        let mut a_client = a_agent.client().await;
        answer(a_client.init()).await.unwrap();
        answer(a_client.confirm_phrase()).await.unwrap();
        answer(a_client.add_proton_store(FOLDER)).await.unwrap();
        let rule = Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        };
        answer(a_client.set_rule(rule)).await.unwrap();
        let b_agent = self.start_with(&self.b.home, env).await;
        let mut b_client = b_agent.client().await;
        let ticket = answer(a_client.invite()).await.unwrap().ticket;
        let code = answer(b_client.join(&ticket)).await.unwrap().code;
        answer(a_client.approve(&code, None)).await.unwrap();
        answer(b_client.join_finish()).await.unwrap();
        (a_agent, b_agent)
    }

    /// Every letter in the Store and in the account's trash, by name.
    fn letters(&self) -> Vec<(String, Vec<u8>)> {
        let folders = [
            self.account.join("drive/my-files/FriDrive"),
            self.account.join("trash"),
        ];
        let mut letters: Vec<(String, Vec<u8>)> = (folders.iter())
            .flat_map(|dir| std::fs::read_dir(dir).unwrap())
            .map(|e| e.unwrap().path())
            .map(|p| (p.file_name().unwrap().to_str().unwrap().to_owned(), p))
            .filter(|(name, _)| name.starts_with("mail-"))
            // A letter moved to the trash between listing and reading is
            // read in the next listing.
            .filter_map(|(name, p)| match std::fs::read(&p) {
                Ok(bytes) => Some((name, bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => panic!("cannot read {}: {e}", p.display()),
            })
            .collect();
        letters.sort();
        letters
    }

    /// The file that, while it exists, cuts the Links the Agent in `home`
    /// asks for.
    fn no_links_of(&self, home: &Path) -> &Path {
        match home == self.b.home {
            true => &self.no_links_from_b,
            false => &self.no_links,
        }
    }

    /// Cuts every Link, both ways.
    fn cut_links(&self) {
        std::fs::write(&self.no_links, b"").unwrap();
        std::fs::write(&self.no_links_from_b, b"").unwrap();
    }

    fn mend_links(&self) {
        std::fs::remove_file(&self.no_links).unwrap();
        let _ = std::fs::remove_file(&self.no_links_from_b);
    }

    fn store(&self) -> PathBuf {
        self.account.join("drive/my-files/FriDrive")
    }

    /// The names of the letters in the Store itself, not its trash.
    fn in_store(&self) -> Vec<String> {
        letters_in(&self.store())
    }

    /// How many letters are in the trash.
    fn trashed(&self) -> usize {
        std::fs::read_dir(self.account.join("trash"))
            .unwrap()
            .filter(|e| {
                (e.as_ref().unwrap().file_name().to_str()).is_some_and(|n| n.starts_with("mail-"))
            })
            .count()
    }

    /// How many times the CLI downloaded `name`.
    fn downloads_of(&self, name: &str) -> usize {
        let calls = std::fs::read_to_string(self.account.join("calls")).unwrap();
        (calls.lines())
            .filter(|l| l.starts_with("filesystem download") && l.contains(name))
            .count()
    }

    /// Cuts every Link, and waits until each Device shows it cannot reach
    /// the other.
    async fn cut(&self, a: &RunningAgent, b: &RunningAgent) {
        wait_until("A and B have synced", async || {
            other(&a.status().await).last_sync_ms.is_some()
                && other(&b.status().await).last_sync_ms.is_some()
        })
        .await;
        self.cut_links();
        wait_until("each shows the other cannot be reached", async || {
            other(&a.status().await).failing.is_some() && other(&b.status().await).failing.is_some()
        })
        .await;
        let failing = other(&a.status().await).failing.unwrap();
        assert_eq!(failing.kind, FailingKind::Unreachable);
    }
}

/// The names of the letters in the Store in `folder`.
fn letters_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("mail-"))
        .collect();
    names.sort();
    names
}

impl RunningAgent {
    /// Stops the Agent where it is, as a Device asleep or off: it does
    /// nothing until `wake`, or until it is dropped.
    fn sleep(&mut self) {
        assert!(self.signal(libc::SIGSTOP), "the Agent is not running");
    }

    fn wake(&mut self) {
        assert!(self.signal(libc::SIGCONT), "the Agent is not running");
    }

    /// Sends `signal` to this Agent's process alone, while it has not been
    /// waited for: until then its pid cannot be another process's.
    /// Whether it was sent.
    fn signal(&mut self, signal: libc::c_int) -> bool {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return false;
        }
        let Ok(pid) = libc::pid_t::try_from(self.child.id()) else {
            return false;
        };
        // Never 0 or negative, which would signal a process group.
        if pid <= 0 {
            return false;
        }
        // SAFETY: a signal to one child process this test started and has
        // not waited for.
        unsafe { libc::kill(pid, signal) == 0 }
    }
}

/// Waits a while, many rounds of letters long.
async fn rounds() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// Waits until `done`, for a minute at most, even when `done` itself
/// hangs.
async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let waiting = async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    (tokio::time::timeout(Duration::from_secs(60), waiting).await)
        .unwrap_or_else(|_| panic!("timed out waiting until {what}"));
}

/// The one other Device, as `status` lists it.
fn other(status: &Status) -> SyncStatus {
    assert_eq!(status.syncs.len(), 1, "{status:?}");
    status.syncs[0].clone()
}

async fn files_on(agent: &RunningAgent) -> Vec<PathBuf> {
    let files = answer(agent.client().await.files()).await.unwrap().files;
    files.into_iter().map(|f| f.path).collect()
}

#[tokio::test]
async fn devices_that_cannot_reach_each_other_sync_through_proton_and_go_direct_once_they_can() {
    let s = shared().await;
    let (a_agent, b_agent) = s.two_devices().await;
    wait_until("A and B have synced", async || {
        let (a_seen, b_seen) = (
            other(&b_agent.status().await),
            other(&a_agent.status().await),
        );
        a_seen.last_sync_ms.is_some() && b_seen.last_sync_ms.is_some()
    })
    .await;

    // Neither reaches the other, directly or through a relay.
    s.cut_links();
    wait_until("each shows the other cannot be reached", async || {
        other(&a_agent.status().await).failing.is_some()
            && other(&b_agent.status().await).failing.is_some()
    })
    .await;

    // A change on A reaches B, and one on B reaches A.
    let from_a = s.a.watched.join("through-proton.txt");
    let contents = b"Dear B, this came through Proton.".repeat(100);
    std::fs::write(&from_a, &contents).unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    wait_until("B lists A's File", async || {
        files_on(&b_agent).await.contains(&from_a)
    })
    .await;
    let from_b = s.b.watched.join("answer.txt");
    std::fs::write(&from_b, b"Dear A, so did this.").unwrap();
    answer(b_agent.client().await.add(&s.b.watched))
        .await
        .unwrap();
    wait_until("A lists B's File", async || {
        files_on(&a_agent).await.contains(&from_b)
    })
    .await;
    assert!(other(&a_agent.status().await).failing.is_some());
    assert!(other(&b_agent.status().await).failing.is_some());

    // A's File's contents come from its Copy in Proton Drive.
    let to = s.b.elsewhere.join("through-proton.txt");
    let got = wait_for_copy(&b_agent, &from_a, &to).await;
    assert_eq!(std::fs::read(&to).unwrap(), contents);
    assert_eq!(got.from, None);
    assert_eq!(got.store, Some(PathBuf::from(FOLDER)));

    // The letters are sealed like any pack: neither a File's name nor a
    // Device's key shows in them or their names, and their sizes are
    // padded.
    let letters = s.letters();
    assert!(letters.len() >= 2, "{letters:?}");
    let a_key = other(&b_agent.status().await).device;
    let b_key = other(&a_agent.status().await).device;
    for (name, bytes) in &letters {
        assert!(
            !name.contains(&a_key[..16]) && !name.contains(&b_key[..16]),
            "{name}"
        );
        // Padded to a multiple of 64 KB, then sealed (a nonce and a tag).
        assert_eq!(
            bytes.len() % (64 * 1024),
            40,
            "{name}: {} bytes",
            bytes.len()
        );
        for plain in [&b"through-proton"[..], b"answer.txt", b"Dear"] {
            assert!(!bytes.windows(plain.len()).any(|w| w == plain), "{name}");
        }
    }

    // Once the Link is back, sync goes direct again, and no more letters
    // are written.
    let back_at = now_ms();
    s.mend_links();
    wait_until(
        "each is in sync with the other directly again",
        async || {
            in_sync_since(&other(&a_agent.status().await), back_at)
                && in_sync_since(&other(&b_agent.status().await), back_at)
        },
    )
    .await;
    // A round under way when the Link came back may still write one; the
    // round after it clears every letter away.
    wait_until("no letter is left in the Store", async || {
        s.in_store().is_empty()
    })
    .await;
    rounds().await;
    let written = s.letters().len();
    let direct = s.a.watched.join("direct.txt");
    std::fs::write(&direct, b"over the Link").unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    wait_until("B lists the File sent directly", async || {
        files_on(&b_agent).await.contains(&direct)
    })
    .await;
    rounds().await;
    assert_eq!(s.letters().len(), written);
    // And none is left in the Store.
    assert_eq!(s.in_store(), Vec::<String>::new());
}

#[tokio::test]
async fn each_change_goes_out_once_while_a_device_is_away_and_one_lost_is_sent_again() {
    let s = shared().await;
    let (a_agent, mut b_agent) = s.two_devices().await;
    s.cut(&a_agent, &b_agent).await;

    // B is off. A's changes (the File, then its Copies) each go out once,
    // and no more letters are written while nothing else changes.
    b_agent.sleep();
    let first = s.a.watched.join("first.txt");
    std::fs::write(&first, b"written while B was off").unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    let lost = settled(&s, &a_agent).await;
    assert!((1..=4).contains(&lost.len()), "{lost:?}");

    // Those letters are lost (someone removed them); A's next change goes
    // out alone, and B, finding changes missing before it, says so and gets
    // them all.
    for name in &lost {
        std::fs::rename(s.store().join(name), s.b.elsewhere.join(name)).unwrap();
    }
    let second = s.a.watched.join("second.txt");
    std::fs::write(&second, b"and this one later").unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    let next = settled(&s, &a_agent).await;
    assert!((1..=4).contains(&next.len()), "{next:?}");
    b_agent.wake();
    wait_until("B lists both of A's Files", async || {
        let on_b = files_on(&b_agent).await;
        on_b.contains(&first) && on_b.contains(&second)
    })
    .await;
    // Once level, the letters stop: a handful, not one per round.
    let trashed = quiet(&s).await;
    assert!(trashed <= next.len() + 8, "{trashed} letters");
    assert_eq!(s.in_store(), Vec::<String>::new());

    // A letter given back from the trash is taken in again, changes
    // nothing and is answered by none; one under B's name that does not
    // open is put in the trash unread, and fetched once.
    let back = s.b.elsewhere.join(&lost[0]);
    std::fs::rename(&back, s.store().join(&lost[0])).unwrap();
    let (to, from) = split(&lost[0]);
    let junk = format!("mail-{to}-{from}-0000000000000000.pack");
    std::fs::write(s.store().join(&junk), b"not a letter").unwrap();
    wait_until("B took in or put aside both", async || {
        s.in_store().is_empty()
    })
    .await;
    assert_eq!(quiet(&s).await, trashed + 2);
    assert_eq!(s.downloads_of(&junk), 1);
    let on_b = files_on(&b_agent).await;
    assert!(on_b.contains(&first) && on_b.contains(&second), "{on_b:?}");
}

#[tokio::test]
async fn a_device_restarted_while_apart_asks_what_the_other_holds_and_catches_up() {
    let s = shared().await;
    let (a_agent, b_agent) = s.two_devices().await;
    s.cut(&a_agent, &b_agent).await;
    let first = s.a.watched.join("first.txt");
    std::fs::write(&first, b"before A restarted").unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    wait_until("B lists A's first File", async || {
        files_on(&b_agent).await.contains(&first)
    })
    .await;

    // A restarts mid-exchange: it knows nothing of what B holds, so it
    // asks, and B's answer says what to send.
    drop(a_agent);
    let a_agent = s.start(&s.a.home).await;
    let second = s.a.watched.join("second.txt");
    std::fs::write(&second, b"after A restarted").unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    let from_b = s.b.watched.join("from-b.txt");
    std::fs::write(&from_b, b"from B meanwhile").unwrap();
    answer(b_agent.client().await.add(&s.b.watched))
        .await
        .unwrap();
    wait_until("B lists A's second File", async || {
        files_on(&b_agent).await.contains(&second)
    })
    .await;
    wait_until("A lists B's File", async || {
        files_on(&a_agent).await.contains(&from_b)
    })
    .await;
    // Then the letters stop, within a few rounds.
    let mut written = s.letters().len();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        rounds().await;
        let now = s.letters().len();
        if now == written {
            break;
        }
        assert!(Instant::now() < deadline, "letters go on: {now}");
        written = now;
    }
}

#[tokio::test]
async fn a_device_reached_one_way_only_is_not_written_to() {
    let s = shared().await;
    let (a_agent, b_agent) = s.two_devices().await;
    wait_until("A and B have synced", async || {
        other(&a_agent.status().await).last_sync_ms.is_some()
            && other(&b_agent.status().await).last_sync_ms.is_some()
    })
    .await;
    quiet(&s).await;
    let before = s.letters().len();
    // B cannot reach A, but A reaches B: A's syncs keep both level.
    std::fs::write(&s.no_links_from_b, b"").unwrap();
    wait_until("B shows it cannot reach A", async || {
        other(&b_agent.status().await).failing.is_some()
    })
    .await;
    for (agent, dirs, name) in [
        (&a_agent, &s.a, "from-a.txt"),
        (&b_agent, &s.b, "from-b.txt"),
    ] {
        std::fs::write(dirs.watched.join(name), name).unwrap();
        answer(agent.client().await.add(&dirs.watched))
            .await
            .unwrap();
    }
    wait_until("each lists the other's File", async || {
        files_on(&b_agent)
            .await
            .contains(&s.a.watched.join("from-a.txt"))
            && files_on(&a_agent)
                .await
                .contains(&s.b.watched.join("from-b.txt"))
    })
    .await;
    // Many rounds later, no letter was written since (one A may write while
    // B is joining, before either synced, and clear away once they have).
    rounds().await;
    rounds().await;
    assert_eq!(s.letters().len(), before);
    assert_eq!(s.in_store(), Vec::<String>::new());
}

#[tokio::test]
async fn letters_never_read_are_cleared_away_once_the_devices_sync_directly() {
    let s = shared().await;
    let (a_agent, mut b_agent) = s.two_devices().await;
    wait_until("A and B have synced", async || {
        other(&a_agent.status().await).last_sync_ms.is_some()
            && other(&b_agent.status().await).last_sync_ms.is_some()
    })
    .await;
    // B is off before the Links are cut, so it never finds A unreached
    // and never looks in the mailbox.
    b_agent.sleep();
    s.cut_links();
    wait_until("A shows B cannot be reached", async || {
        other(&a_agent.status().await).failing.is_some()
    })
    .await;
    let saved = s.a.watched.join("while-off.txt");
    std::fs::write(&saved, b"written while B was off").unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    let waiting = settled(&s, &a_agent).await;
    assert!(!waiting.is_empty());

    // B comes back on a Link that works, before it ever reads them.
    s.mend_links();
    b_agent.wake();
    wait_until("B lists A's File", async || {
        files_on(&b_agent).await.contains(&saved)
    })
    .await;
    wait_until("A cleared its letters away", async || {
        s.in_store().is_empty()
    })
    .await;
    // Those, and any A wrote before it found B back, are in the trash.
    assert!(s.trashed() >= waiting.len());
}

#[tokio::test]
async fn letters_are_cleared_away_once_the_store_works_again_after_the_devices_go_direct() {
    cleared_once_the_store_works_again(true).await;
}

/// B has no Proton Store of its own: it writes its letters into A's, which
/// its CLI reaches, and must reach it again to clear them away.
#[tokio::test]
async fn letters_in_another_devices_store_are_cleared_away_once_it_works_again() {
    cleared_once_the_store_works_again(false).await;
}

/// The writer (A, whose Store it is, or B) writes letters while the other
/// is off; the Store fails just as the Devices reach each other again, and
/// once it works again a later round clears the letters away.
async fn cleared_once_the_store_works_again(a_writes: bool) {
    let s = shared().await;
    let (a_agent, b_agent) = s.two_devices().await;
    wait_until("A and B have synced", async || {
        other(&a_agent.status().await).last_sync_ms.is_some()
            && other(&b_agent.status().await).last_sync_ms.is_some()
    })
    .await;
    let (writer, mut reader, dirs) = match a_writes {
        true => (a_agent, b_agent, &s.a),
        false => (b_agent, a_agent, &s.b),
    };
    // The reader is off while apart, so the letters wait unread.
    reader.sleep();
    s.cut_links();
    wait_until("the writer shows the other cannot be reached", async || {
        other(&writer.status().await).failing.is_some()
    })
    .await;
    let saved = dirs.watched.join("while-off.txt");
    std::fs::write(&saved, b"written while the other was off").unwrap();
    answer(writer.client().await.add(&dirs.watched))
        .await
        .unwrap();
    wait_until("the writer wrote a letter", async || {
        !s.in_store().is_empty()
    })
    .await;

    // The Store fails just as the Devices reach each other again, so the
    // rounds that would clear the letters away cannot reach or list it.
    std::fs::write(s.account.join("offline"), b"").unwrap();
    s.mend_links();
    reader.wake();
    wait_until("the other lists the writer's File", async || {
        files_on(&reader).await.contains(&saved)
    })
    .await;
    // Rounds go by meanwhile, every one failing.
    rounds().await;

    std::fs::remove_file(s.account.join("offline")).unwrap();
    wait_until("the writer cleared its letters away", async || {
        s.in_store().is_empty()
    })
    .await;
}

/// While B cannot read its `takeover` file, any other Device's Store may be
/// one it has yet to take over (ADR 0023): it writes letters into its own
/// Store only, and into A's too once the file is gone.
#[tokio::test]
async fn a_device_that_cannot_read_its_takeover_writes_letters_to_its_own_store_only() {
    let s = shared().await;
    let (a_agent, b_agent) = s.two_devices().await;
    let mut b_client = b_agent.client().await;
    answer(b_client.add_proton_store("/my-files/Other"))
        .await
        .unwrap();
    wait_until("A and B have synced", async || {
        other(&a_agent.status().await).last_sync_ms.is_some()
            && other(&b_agent.status().await).last_sync_ms.is_some()
    })
    .await;
    // Any written before their first sync are cleared away.
    quiet(&s).await;
    let file = s.b.home.join("takeover");
    std::fs::write(&file, b"{").unwrap();
    s.cut(&a_agent, &b_agent).await;
    drop(a_agent);
    // A is off, so a letter that comes now is B's. One goes into every
    // Store B uses, so one in its own shows that it left A's out.
    let own = || letters_in(&s.account.join("drive/my-files/Other"));
    let before = own();
    let new = || own().into_iter().find(|name| !before.contains(name));
    std::fs::write(s.b.watched.join("apart.txt"), b"written while apart").unwrap();
    answer(b_client.add(&s.b.watched)).await.unwrap();
    wait_until("B wrote a letter in its own Store", async || {
        new().is_some()
    })
    .await;
    let letter = new().unwrap();
    let b_tag = split(&letter).1;
    let in_as = || (s.in_store().iter()).any(|name| split(name).1 == b_tag);
    assert!(!in_as(), "{:?}", s.in_store());

    std::fs::remove_file(&file).unwrap();
    std::fs::write(s.b.watched.join("later.txt"), b"written later").unwrap();
    wait_until("B writes into A's Store too", async || in_as()).await;
}

/// The letters in the Store once A has placed every Copy and the letters
/// stopped changing.
async fn settled(s: &Shared, a: &RunningAgent) -> Vec<String> {
    wait_until("A placed every Copy", async || {
        a.status().await.files_short == 0
    })
    .await;
    wait_until("A wrote a letter", async || !s.in_store().is_empty()).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut now = s.in_store();
    loop {
        rounds().await;
        let later = s.in_store();
        if later == now {
            return now;
        }
        assert!(
            Instant::now() < deadline,
            "A's letters keep changing: {later:?}"
        );
        now = later;
    }
}

/// Waits until no letter is in the Store or goes to the trash for a while,
/// as on a slow machine the last answers may take a few rounds; returns
/// how many are in the trash.
async fn quiet(s: &Shared) -> usize {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut trashed = s.trashed();
    loop {
        rounds().await;
        let now = s.trashed();
        if now == trashed && s.in_store().is_empty() {
            return now;
        }
        assert!(
            Instant::now() < deadline,
            "letters go on: {now} in the trash"
        );
        trashed = now;
    }
}

/// The tags in a letter's name, `mail-<to>-<from>-<random>.pack`.
fn split(name: &str) -> (&str, &str) {
    let mut parts = name.strip_prefix("mail-").unwrap().split('-');
    (parts.next().unwrap(), parts.next().unwrap())
}

/// The tag of the Device in `home`, as letters to it and from it are named.
fn tag_of(home: &Path) -> String {
    let key = |name: &str| -> [u8; 32] {
        (std::fs::read(home.join("keys").join(name)).unwrap())
            .try_into()
            .unwrap()
    };
    let device = DeviceKey::from_bytes(&key("device.key")).device();
    let tags = blake3::derive_key("fridrive 2026 mailbox tag", &key("library.key"));
    let tag = blake3::keyed_hash(&tags, &device.0);
    tag.as_bytes()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn in_sync_since(seen: &SyncStatus, ms: u64) -> bool {
    seen.failing.is_none() && seen.last_sync_ms.is_some_and(|last| last >= ms)
}

/// Gets the File at `path` into `to`, once its Copy in Proton Drive is
/// recorded and B has heard of it.
async fn wait_for_copy(agent: &RunningAgent, path: &Path, to: &Path) -> fridrive_protocol::Got {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match answer(agent.client().await.get(path, to)).await {
            Ok(got) => return got,
            Err(e) => assert!(Instant::now() < deadline, "B cannot get it: {e:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_device_joining_writes_letters_only_to_the_device_it_joined_through() {
    const FILES: usize = 300;
    let s = shared().await;
    // Small rounds, so C takes the Catalog over many.
    let small = [
        ("FRIDRIVE_SYNC_BATCH_BYTES", "8000"),
        ("FRIDRIVE_TEST_ROUND_MS", "300"),
    ];
    let (a, b) = s.two_devices_with(&small).await;
    for i in 0..FILES {
        std::fs::write(s.a.watched.join(format!("{i:04}.txt")), format!("File {i}")).unwrap();
    }
    answer(a.client().await.add(&s.a.watched)).await.unwrap();
    wait_until("B lists every File", async || {
        files_on(&b).await.len() == FILES
    })
    .await;

    // C joins through A, and once it knows B and the Proton Store, but
    // is not level yet, C's and A's Links are cut. B still reaches A.
    let c = s.start_with(&s.c.home, &small).await;
    let mut c_client = c.client().await;
    let mut a_client = a.client().await;
    let ticket = answer(a_client.invite()).await.unwrap().ticket;
    let code = answer(c_client.join(&ticket)).await.unwrap().code;
    answer(a_client.approve(&code, None)).await.unwrap();
    answer(c_client.join_finish()).await.unwrap();
    wait_until("C knows B and the Proton Store", async || {
        let status = c.status().await;
        status.syncs.len() == 2 && status.stores.len() >= 2
    })
    .await;
    std::fs::write(&s.no_links, b"").unwrap();
    let status = c.status().await;
    assert!(
        status.syncs.iter().any(|d| d.catching_up),
        "C was level before its Links were cut: {status:?}"
    );

    // A and C write each other letters, and B, which never reached C,
    // writes C some. C, still joining, writes to A alone, even once B has
    // been unreached long enough to be written to. A and B may write to each
    // other too, should a Link between them stall.
    let letters = || {
        let mut to_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (name, _) in s.letters() {
            let (to, from) = split(&name);
            to_of
                .entry(from.to_owned())
                .or_default()
                .insert(to.to_owned());
        }
        to_of
    };
    let [a_tag, b_tag, c_tag] = [&s.a, &s.b, &s.c].map(|d| tag_of(&d.home));
    wait_until("A and B write to C, and C writes", async || {
        let to_of = letters();
        let writes_to_c = |from| to_of.get(from).is_some_and(|to| to.contains(&c_tag));
        writes_to_c(&a_tag) && writes_to_c(&b_tag) && to_of.contains_key(&c_tag)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let to_of = letters();
    assert_eq!(
        to_of[&c_tag],
        BTreeSet::from([a_tag]),
        "C wrote to B: {to_of:?}"
    );
    // Nor does C read B's letters meanwhile: they wait in the Store.
    let in_store = s.in_store();
    for (name, _) in s.letters() {
        if split(&name) == (c_tag.as_str(), b_tag.as_str()) {
            assert!(in_store.contains(&name), "C read B's letter {name}");
        }
    }
    let status = c.status().await;
    assert!(status.syncs.iter().any(|d| d.catching_up), "{status:?}");
}

/// Changes a letter brings and the Catalog holds back are shown held back
/// in `status` and `devices`, until a sync brings them and they are taken
/// in.
#[tokio::test]
async fn changes_a_letter_brings_and_held_back_are_shown_until_taken_in() {
    let s = shared().await;
    let root = s.account.parent().unwrap();
    let (a_clock, b_clock) = (root.join("a-clock"), root.join("b-clock"));
    std::fs::write(&a_clock, "0").unwrap();
    std::fs::write(&b_clock, "0").unwrap();
    let clock = |file: &Path| file.to_str().unwrap().to_owned();
    let b_env = [("FRIDRIVE_TEST_CLOCK_FILE", &*clock(&b_clock))];
    let (a_agent, b_agent) = s.two_devices_with(&b_env).await;
    s.cut(&a_agent, &b_agent).await;
    // A starts again with its clock two hours ahead: B holds back the
    // changes it makes from then on.
    drop(a_agent);
    std::fs::write(&a_clock, (2 * 60 * 60 * 1000).to_string()).unwrap();
    let a_env = [("FRIDRIVE_TEST_CLOCK_FILE", &*clock(&a_clock))];
    let a_agent = s.start_with(&s.a.home, &a_env).await;
    let ahead = s.a.watched.join("ahead.txt");
    std::fs::write(&ahead, b"made two hours ahead").unwrap();
    answer(a_agent.client().await.add(&s.a.watched))
        .await
        .unwrap();
    wait_until("B shows A's changes held back", async || {
        other(&b_agent.status().await).held_back == Some(HeldBack::Ahead)
    })
    .await;
    let devices = answer(b_agent.client().await.devices()).await.unwrap();
    let a_entry = (devices.devices.iter()).find(|d| !d.this).unwrap();
    assert_eq!(
        a_entry.sync.as_ref().unwrap().held_back,
        Some(HeldBack::Ahead)
    );
    assert!(!files_on(&b_agent).await.contains(&ahead));

    // B keeps it for the run only, but started again while apart it is
    // sent A's changes again in the next letters, and shows it again.
    drop(b_agent);
    let b_agent = s.start_with(&s.b.home, &b_env).await;
    wait_until(
        "B, started again, shows A's changes held back",
        async || other(&b_agent.status().await).held_back == Some(HeldBack::Ahead),
    )
    .await;

    // Once B's clock agrees and they sync, B takes them in.
    std::fs::write(&b_clock, (2 * 60 * 60 * 1000).to_string()).unwrap();
    s.mend_links();
    wait_until("B takes in A's changes", async || {
        other(&b_agent.status().await).held_back.is_none()
            && files_on(&b_agent).await.contains(&ahead)
    })
    .await;
}
