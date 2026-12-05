//! The Agent keeps working through Store outages, Devices that sleep or
//! move to another address, and says how each is doing in `status`;
//! through real Agents on this machine, reached on their direct addresses
//! only.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_protocol::{Client, Status, StoreEntry, StoreStatus, SyncStatus, socket_path};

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

    /// Stops the Agent where it is, as a Device put to sleep: it answers
    /// nothing until `wake`.
    fn sleep(&self) {
        // SAFETY: a signal to a child process this test started.
        assert_eq!(
            unsafe { libc::kill(self.child.id() as i32, libc::SIGSTOP) },
            0
        );
    }

    fn wake(&self) {
        // SAFETY: as in `sleep`.
        assert_eq!(
            unsafe { libc::kill(self.child.id() as i32, libc::SIGCONT) },
            0
        );
    }
}

/// Starts an Agent that copies small Versions at once, checks its Stores
/// and tries a failed one again often, and syncs every `sync_ms`.
async fn start(home: &Path, sync_ms: u64) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CHECK_MS", "100")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_SYNC_MS", sync_ms.to_string())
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

/// A home, a watched folder and a folder for a Store, side by side, with
/// symbolic links resolved.
struct Dirs {
    _root: tempfile::TempDir,
    home: PathBuf,
    watched: PathBuf,
    disk: PathBuf,
}

fn dirs() -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (real.join("home"), real.join("watched"), real.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    Dirs {
        _root: root,
        home,
        watched,
        disk,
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

/// The Store in `folder`, as `status` lists it.
fn store_in(status: &Status, folder: &Path) -> StoreStatus {
    let kind = StoreEntry::LocalDisk {
        path: folder.to_owned(),
    };
    let found = status.stores.iter().find(|s| s.kind == kind);
    found
        .unwrap_or_else(|| panic!("no Store in {folder:?}: {status:?}"))
        .clone()
}

/// The one other Device, as `status` lists it.
fn other(status: &Status) -> SyncStatus {
    assert_eq!(status.syncs.len(), 1, "{status:?}");
    status.syncs[0].clone()
}

#[tokio::test]
async fn a_disk_unplugged_gets_what_it_missed_once_it_is_back() {
    let d = dirs();
    let agent = start(&d.home, 60_000).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    client
        .set_rule(fridrive_protocol::Rule { min_copies: 2 })
        .await
        .unwrap();
    std::fs::write(d.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&d.watched).await.unwrap();
    wait_until("the Rule is met", async || {
        agent.status().await.files_short == 0
    })
    .await;
    let status = agent.status().await;
    let disk = store_in(&status, &d.disk);
    let first_copy = disk.last_copy_ms.expect("a Copy was put in the disk");
    assert_eq!(disk.failing, None);
    assert_eq!(disk.device, None, "this Device reaches it");
    let vault = &status.stores[0];
    assert_eq!(vault.kind, StoreEntry::Vault);
    assert!(vault.last_copy_ms.is_some(), "{vault:?}");

    // Unplugged, its mountpoint left as an empty folder; a File saved
    // meanwhile has only the Vault's Copy.
    let away = d.disk.with_file_name("away");
    std::fs::rename(&d.disk, &away).unwrap();
    std::fs::create_dir(&d.disk).unwrap();
    std::fs::write(d.watched.join("photo.jpg"), b"second").unwrap();
    wait_until("the disk is shown failing", async || {
        let status = agent.status().await;
        store_in(&status, &d.disk).failing.is_some() && status.files_short == 1
    })
    .await;
    let disk = store_in(&agent.status().await, &d.disk);
    let failing = disk.failing.unwrap();
    assert!(failing.why.contains("is its disk connected"), "{failing:?}");
    // Its Copy still counts.
    assert_eq!(disk.last_copy_ms, Some(first_copy));
    assert_eq!(agent.status().await.files_short, 1);

    // The Agent restarts while the disk is out, now unmounted: it shows
    // failing since the same time.
    drop(client);
    drop(agent);
    std::fs::remove_dir(&d.disk).unwrap();
    let agent = start(&d.home, 60_000).await;
    wait_until("the disk is shown failing again", async || {
        store_in(&agent.status().await, &d.disk).failing.is_some()
    })
    .await;
    let again = store_in(&agent.status().await, &d.disk).failing.unwrap();
    assert_eq!(again.since_ms, failing.since_ms);

    // Plugged in again, nobody says so: it gets what it missed.
    let plugged_at = now_ms();
    std::fs::rename(&away, &d.disk).unwrap();
    wait_until("the disk has every Copy", async || {
        let status = agent.status().await;
        let disk = store_in(&status, &d.disk);
        status.files_short == 0 && disk.failing.is_none()
    })
    .await;
    let disk = store_in(&agent.status().await, &d.disk);
    assert!(disk.last_copy_ms.unwrap() >= plugged_at, "{disk:?}");
}

/// A Device with a new Library, and one more that joined it.
async fn two_devices(a: &Path, b: &Path, sync_ms: u64) -> (RunningAgent, RunningAgent) {
    let a_agent = start(a, sync_ms).await;
    let mut a_client = a_agent.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let b_agent = start(b, sync_ms).await;
    let mut b_client = b_agent.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code).await.unwrap();
    b_client.join_finish().await.unwrap();
    (a_agent, b_agent)
}

async fn files_on(agent: &RunningAgent) -> Vec<PathBuf> {
    let files = agent.client().await.files().await.unwrap().files;
    files.into_iter().map(|f| f.path).collect()
}

#[tokio::test]
async fn a_device_that_sleeps_catches_up_when_it_wakes() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a.home, &b.home, 300).await;
    wait_until("A has synced with B", async || {
        let b_seen = other(&a_agent.status().await);
        b_seen.last_sync_ms.is_some() && b_seen.failing.is_none()
    })
    .await;
    // Both know the other by its key.
    let b_key = other(&a_agent.status().await).device;
    let a_key = other(&b_agent.status().await).device;
    assert_ne!(a_key, b_key);

    // B sleeps; A saves a File and cannot reach B.
    b_agent.sleep();
    let saved = a.watched.join("letter.txt");
    std::fs::write(&saved, b"written while B slept").unwrap();
    a_agent.client().await.add(&a.watched).await.unwrap();
    wait_until("A shows B cannot be reached", async || {
        other(&a_agent.status().await).failing.is_some()
    })
    .await;

    // B wakes, and nobody does anything else.
    let woke_at = now_ms();
    b_agent.wake();
    wait_until("B lists A's File", async || {
        files_on(&b_agent).await == [saved.clone()]
    })
    .await;
    wait_until("A shows B in sync again", async || {
        let b_seen = other(&a_agent.status().await);
        b_seen.failing.is_none() && b_seen.last_sync_ms.unwrap() >= woke_at
    })
    .await;
}

#[tokio::test]
async fn a_device_back_on_another_address_is_reached_there() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a.home, &b.home, 300).await;
    wait_until("A has synced with B", async || {
        other(&a_agent.status().await).last_sync_ms.is_some()
    })
    .await;

    // B goes away and comes back on another port, as on another network,
    // and from then on syncs on its own only at start and every hour.
    drop(b_agent);
    let back_at = now_ms();
    let b_agent = start(&b.home, 3_600_000).await;
    wait_until("B told A where it is now", async || {
        other(&a_agent.status().await)
            .last_sync_ms
            .is_some_and(|ms| ms >= back_at)
    })
    .await;
    // B's own syncs, after taking in what it was told, are over.
    tokio::time::sleep(Duration::from_secs(1)).await;

    // Only A reaching B at its new address brings B this File.
    let saved = a.watched.join("after.txt");
    std::fs::write(&saved, b"sent to where B is now").unwrap();
    a_agent.client().await.add(&a.watched).await.unwrap();
    wait_until("B lists A's File", async || {
        files_on(&b_agent).await == [saved.clone()]
    })
    .await;
    wait_until("A shows B in sync", async || {
        other(&a_agent.status().await).failing.is_none()
    })
    .await;
}
