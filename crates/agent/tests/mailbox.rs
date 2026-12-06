//! Two Devices that cannot reach each other sync through a Proton Drive
//! Store used as a mailbox; through real Agents on this machine and a fake
//! Proton Drive CLI (`crates/store/tests/fake-proton-drive`) both are
//! signed in to: no test reaches a real Proton account.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_protocol::{Client, Rule, Status, SyncStatus, socket_path};

struct RunningAgent {
    child: Child,
    socket: PathBuf,
}

/// Kills the Agent outright, as a crash or power cut would.
impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }

    async fn status(&self) -> Status {
        self.client().await.status().await.unwrap()
    }
}

/// One Device's folders, in a place both Devices share: the fake Proton
/// Drive account, and the file that cuts every Link while it exists.
struct Dirs {
    home: PathBuf,
    watched: PathBuf,
    elsewhere: PathBuf,
}

struct Shared {
    _root: tempfile::TempDir,
    account: PathBuf,
    cli: PathBuf,
    no_links: PathBuf,
    a: Dirs,
    b: Dirs,
}

fn shared() -> Shared {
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
        account,
        cli,
        no_links: real.join("no-links"),
        _root: root,
    }
}

const FOLDER: &str = "/my-files/FriDrive";

impl Shared {
    async fn start(&self, home: &Path) -> RunningAgent {
        let agent = RunningAgent {
            child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
                .env("FRIDRIVE_HOME", home)
                .env("FRIDRIVE_LINKS", "direct")
                .env("FRIDRIVE_PROTON_CLI", &self.cli)
                .env("FRIDRIVE_TEST_NO_LINKS_FILE", &self.no_links)
                .env("FRIDRIVE_PACK_WAIT_MS", "0")
                .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
                .env("FRIDRIVE_RETRY_MS", "200")
                .env("FRIDRIVE_SYNC_MS", "200")
                .env("FRIDRIVE_MAIL_MS", "100")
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
        let a_agent = self.start(&self.a.home).await;
        let mut a_client = a_agent.client().await;
        a_client.init().await.unwrap();
        a_client.confirm_phrase().await.unwrap();
        a_client.add_proton_store(FOLDER).await.unwrap();
        let rule = Rule {
            min_copies: 2,
            offsite: true,
        };
        a_client.set_rule(rule).await.unwrap();
        let b_agent = self.start(&self.b.home).await;
        let mut b_client = b_agent.client().await;
        let ticket = a_client.invite().await.unwrap().ticket;
        let code = b_client.join(&ticket).await.unwrap().code;
        a_client.approve(&code, None).await.unwrap();
        b_client.join_finish().await.unwrap();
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
            .map(|(name, p)| (name, std::fs::read(p).unwrap()))
            .collect();
        letters.sort();
        letters
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The one other Device, as `status` lists it.
fn other(status: &Status) -> SyncStatus {
    assert_eq!(status.syncs.len(), 1, "{status:?}");
    status.syncs[0].clone()
}

async fn files_on(agent: &RunningAgent) -> Vec<PathBuf> {
    let files = agent.client().await.files().await.unwrap().files;
    files.into_iter().map(|f| f.path).collect()
}

#[tokio::test]
async fn devices_that_cannot_reach_each_other_sync_through_proton_and_go_direct_once_they_can() {
    let s = shared();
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
    std::fs::write(&s.no_links, b"").unwrap();
    wait_until("each shows the other cannot be reached", async || {
        other(&a_agent.status().await).failing.is_some()
            && other(&b_agent.status().await).failing.is_some()
    })
    .await;

    // A change on A reaches B, and one on B reaches A.
    let from_a = s.a.watched.join("through-proton.txt");
    let contents = b"Dear B, this came through Proton.".repeat(100);
    std::fs::write(&from_a, &contents).unwrap();
    a_agent.client().await.add(&s.a.watched).await.unwrap();
    wait_until("B lists A's File", async || {
        files_on(&b_agent).await.contains(&from_a)
    })
    .await;
    let from_b = s.b.watched.join("answer.txt");
    std::fs::write(&from_b, b"Dear A, so did this.").unwrap();
    b_agent.client().await.add(&s.b.watched).await.unwrap();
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
    std::fs::remove_file(&s.no_links).unwrap();
    wait_until(
        "each is in sync with the other directly again",
        async || {
            in_sync_since(&other(&a_agent.status().await), back_at)
                && in_sync_since(&other(&b_agent.status().await), back_at)
        },
    )
    .await;
    // A round under way when the Link came back may still write one.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let written = s.letters().len();
    let direct = s.a.watched.join("direct.txt");
    std::fs::write(&direct, b"over the Link").unwrap();
    a_agent.client().await.add(&s.a.watched).await.unwrap();
    wait_until("B lists the File sent directly", async || {
        files_on(&b_agent).await.contains(&direct)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s.letters().len(), written);
}

fn in_sync_since(seen: &SyncStatus, ms: u64) -> bool {
    seen.failing.is_none() && seen.last_sync_ms.is_some_and(|last| last >= ms)
}

/// Gets the File at `path` into `to`, once its Copy in Proton Drive is
/// recorded and B has heard of it.
async fn wait_for_copy(agent: &RunningAgent, path: &Path, to: &Path) -> fridrive_protocol::Got {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match agent.client().await.get(path, to).await {
            Ok(got) => return got,
            Err(e) => assert!(Instant::now() < deadline, "B cannot get it: {e:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
