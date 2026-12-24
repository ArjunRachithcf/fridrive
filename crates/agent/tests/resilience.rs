//! The Agent keeps working through Store outages, Devices that sleep or
//! move to another address, and says how each is doing in `status`;
//! through real Agents on this machine, reached on their direct addresses
//! only.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_protocol::{
    AlertKind, Client, ClientError, EXIT_ALREADY_RUNNING, FailingKind, Health, ProblemKind, Reason,
    Status, StoreEntry, StoreStatus, SyncStatus, socket_path,
};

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
    start_with(home, sync_ms, &[]).await
}

/// `start`, with the environment variables `env` set too.
async fn start_with(home: &Path, sync_ms: u64, env: &[(&str, &str)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CHECK_MS", "100")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_SYNC_MS", sync_ms.to_string())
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
        .set_rule(fridrive_protocol::Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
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
/// `a_env` is set for A's Agent too.
async fn two_devices(
    a: &Path,
    b: &Path,
    sync_ms: u64,
    a_env: &[(&str, &str)],
) -> (RunningAgent, RunningAgent) {
    let a_agent = start_with(a, sync_ms, a_env).await;
    let mut a_client = a_agent.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let b_agent = start(b, sync_ms).await;
    let mut b_client = b_agent.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    // B takes A's records by syncing, once joined.
    wait_until("B holds A's records", async || {
        b_client.status().await.unwrap().devices == 2
    })
    .await;
    (a_agent, b_agent)
}

async fn files_on(agent: &RunningAgent) -> Vec<PathBuf> {
    let files = agent.client().await.files().await.unwrap().files;
    files.into_iter().map(|f| f.path).collect()
}

#[tokio::test]
async fn a_device_that_sleeps_catches_up_when_it_wakes() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a.home, &b.home, 300, &[]).await;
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
    let (a_agent, b_agent) = two_devices(&a.home, &b.home, 300, &[]).await;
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

/// How long the Agents in the next tests wait to sync, check their Stores
/// or try a failed Store again on their own: longer than any test.
const AN_HOUR: &str = "3600000";

/// Moves the wall clock an Agent's wake watch reads an hour on, as a night
/// asleep does; see `start_with`.
fn sleep_a_night(clock: &Path) {
    std::fs::write(clock, AN_HOUR).unwrap();
}

#[tokio::test]
async fn waking_from_sleep_tries_a_store_again_at_once() {
    let d = dirs();
    let clock = d.home.with_file_name("clock");
    let env = [
        ("FRIDRIVE_CHECK_MS", AN_HOUR),
        ("FRIDRIVE_RETRY_MS", AN_HOUR),
        ("FRIDRIVE_TEST_CLOCK_FILE", clock.to_str().unwrap()),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    client
        .set_rule(fridrive_protocol::Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(d.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&d.watched).await.unwrap();
    wait_until("the Rule is met", async || {
        agent.status().await.files_short == 0
    })
    .await;

    // Unplugged while a File is saved, then plugged in again during the
    // night: the Agent would not try the disk again for an hour.
    let away = d.disk.with_file_name("away");
    std::fs::rename(&d.disk, &away).unwrap();
    std::fs::create_dir(&d.disk).unwrap();
    std::fs::write(d.watched.join("photo.jpg"), b"second").unwrap();
    wait_until("the disk is shown failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_some()
    })
    .await;
    std::fs::remove_dir(&d.disk).unwrap();
    std::fs::rename(&away, &d.disk).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(agent.status().await.files_short, 1, "tried before waking");

    // Waking, it checks and tries the disk at once.
    sleep_a_night(&clock);
    wait_until("the disk has every Copy", async || {
        let status = agent.status().await;
        status.files_short == 0 && store_in(&status, &d.disk).failing.is_none()
    })
    .await;
}

#[tokio::test]
async fn waking_from_sleep_clears_a_disk_found_unplugged_while_nothing_was_written() {
    let d = dirs();
    let clock = d.home.with_file_name("clock");
    // The Stores are asked whether they are usable only as the Agent
    // starts and when it wakes, and nothing else checks or tries them.
    let env = [
        ("FRIDRIVE_CHECK_MS", AN_HOUR),
        ("FRIDRIVE_RETRY_MS", AN_HOUR),
        ("FRIDRIVE_REACH_MS", AN_HOUR),
        ("FRIDRIVE_CATALOG_WAIT_MS", AN_HOUR),
        ("FRIDRIVE_TEST_CLOCK_FILE", clock.to_str().unwrap()),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    drop(client);
    drop(agent);

    // Unplugged while the Agent was stopped: found as it starts.
    let away = unplug(&d);
    let agent = start_with(&d.home, 60_000, &env).await;
    shown_unplugged(&agent, &d).await;

    // Plugged in again during the night: nothing asks before waking.
    plug(&d, &away);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(store_in(&agent.status().await, &d.disk).failing.is_some());

    // Waking, it is asked and checked at once, which clears it.
    sleep_a_night(&clock);
    wait_until("the disk is no longer failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_none()
    })
    .await;
}

#[tokio::test]
async fn waking_from_sleep_syncs_at_once() {
    let (a, b) = (dirs(), dirs());
    let clock = a.home.with_file_name("clock");
    let a_env = [("FRIDRIVE_TEST_CLOCK_FILE", clock.to_str().unwrap())];
    let (a_agent, b_agent) = two_devices(&a.home, &b.home, 3_600_000, &a_env).await;
    wait_until("A has synced with B", async || {
        other(&a_agent.status().await).last_sync_ms.is_some()
    })
    .await;

    // A cannot reach B while B sleeps, and would not try again for an
    // hour: the File saved is one change to its Catalog, so one try.
    a_agent.client().await.add(&a.watched).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    b_agent.sleep();
    let saved = a.watched.join("letter.txt");
    std::fs::write(&saved, b"written while B slept").unwrap();
    wait_until("A shows B cannot be reached", async || {
        other(&a_agent.status().await).failing.is_some()
    })
    .await;
    b_agent.wake();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(files_on(&b_agent).await.is_empty(), "synced before waking");

    // A wakes too, and syncs at once.
    sleep_a_night(&clock);
    wait_until("B lists A's File", async || {
        files_on(&b_agent).await == [saved.clone()]
    })
    .await;
}

/// A's clock is set two hours ahead, so B holds back every change A makes
/// from then on, and A can no longer reach B: only B's syncs reach A. Each
/// shows the other synced all the same, once a round finds both holding
/// what they held at the one before.
#[tokio::test]
async fn a_device_holding_back_changes_is_still_shown_synced_by_both() {
    let (a, b) = (dirs(), dirs());
    let clock = a.home.with_file_name("clock");
    let cut = a.home.with_file_name("cut");
    let a_env = [
        ("FRIDRIVE_TEST_CLOCK_FILE", clock.to_str().unwrap()),
        ("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap()),
    ];
    let (a_agent, b_agent) = two_devices(&a.home, &b.home, 300, &a_env).await;
    wait_until("A has synced with B", async || {
        other(&a_agent.status().await).last_sync_ms.is_some()
    })
    .await;

    std::fs::write(&cut, b"").unwrap();
    std::fs::write(&clock, (2 * 3_600_000).to_string()).unwrap();
    let saved = a.watched.join("letter.txt");
    std::fs::write(&saved, b"dated two hours ahead").unwrap();
    a_agent.client().await.add(&a.watched).await.unwrap();
    assert_eq!(files_on(&a_agent).await, [saved]);
    let added_at = now_ms();

    // B, asking, is sent A's change at every round and holds it back.
    let shown_since =
        async |agent: &RunningAgent, at: u64| other(&agent.status().await).last_sync_ms >= Some(at);
    wait_until("B shows A synced", async || {
        shown_since(&b_agent, added_at).await
    })
    .await;
    // A, answering, sends it at every round of B's too.
    let later = now_ms();
    wait_until("A shows B synced", async || {
        shown_since(&a_agent, later).await
    })
    .await;
    assert!(files_on(&b_agent).await.is_empty(), "B took in A's change");
}

/// Moves the disk in `d` away, its mountpoint left as an empty folder, as
/// unplugging it does; returns where it went.
fn unplug(d: &Dirs) -> PathBuf {
    let away = d.disk.with_file_name("away");
    std::fs::rename(&d.disk, &away).unwrap();
    std::fs::create_dir(&d.disk).unwrap();
    away
}

fn plug(d: &Dirs, away: &Path) {
    std::fs::remove_dir(&d.disk).unwrap();
    std::fs::rename(away, &d.disk).unwrap();
}

/// Waits until the disk in `d` is shown failing for being unplugged, in
/// `status` and in `health.json` beside it.
async fn shown_unplugged(agent: &RunningAgent, d: &Dirs) {
    wait_until("the disk is shown failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_some()
    })
    .await;
    let why = store_in(&agent.status().await, &d.disk)
        .failing
        .unwrap()
        .why;
    assert!(why.contains("is its disk connected"), "{why}");
    let kind = store_in(&agent.status().await, &d.disk)
        .failing
        .unwrap()
        .kind;
    assert_eq!(kind, FailingKind::NotThere);
    wait_until("health.json says so", async || {
        let kept = std::fs::read_to_string(d.home.join("health.json")).unwrap_or_default();
        kept.contains("is its disk connected")
    })
    .await;
}

#[tokio::test]
async fn a_failed_catalog_copy_shows_the_disk_failing_at_once() {
    let d = dirs();
    // The Stores are neither checked nor their markers read during the
    // test, and the Rule needs no Copy on the disk: only the Catalog's
    // Copies are put there.
    let env = [
        ("FRIDRIVE_CATALOG_WAIT_MS", "0"),
        ("FRIDRIVE_CHECK_MS", AN_HOUR),
        ("FRIDRIVE_REACH_MS", AN_HOUR),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    client
        .set_rule(fridrive_protocol::Rule {
            min_copies: 1,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(d.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&d.watched).await.unwrap();
    wait_until("the Catalog has a Copy on the disk", async || {
        std::fs::read_dir(&d.disk).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("catalog-")
        })
    })
    .await;

    // Unplugged, and a File saved: only the Catalog's Copy is put there.
    let away = unplug(&d);
    std::fs::write(d.watched.join("photo.jpg"), b"second").unwrap();
    shown_unplugged(&agent, &d).await;

    // Plugged in again: the next Copy put there clears it, as nothing else
    // reaches the disk during the test.
    plug(&d, &away);
    wait_until("the disk is no longer failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_none()
    })
    .await;
}

#[tokio::test]
async fn a_disk_unplugged_while_nothing_is_written_is_shown_failing() {
    let d = dirs();
    // No timed check, no put tried again and no Catalog Copy put during
    // the test; only the markers are read.
    let env = [
        ("FRIDRIVE_CHECK_MS", AN_HOUR),
        ("FRIDRIVE_RETRY_MS", AN_HOUR),
        ("FRIDRIVE_CATALOG_WAIT_MS", AN_HOUR),
        ("FRIDRIVE_REACH_MS", "100"),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(store_in(&agent.status().await, &d.disk).failing, None);

    let away = unplug(&d);
    shown_unplugged(&agent, &d).await;

    // Plugged in again, nobody says so: its marker reads again, so it is
    // checked at once, which alone clears it here.
    plug(&d, &away);
    wait_until("the disk is no longer failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_none()
    })
    .await;
}

/// The names of the Catalog Copies' parts in the folder `disk`.
fn catalog_copies_in(disk: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(disk)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("catalog-"))
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_catalog_copy_refused_by_a_disk_that_is_there_does_not_show_it_failing() {
    let d = dirs();
    // The Stores are asked whether they are usable all along, and the
    // Catalog's Copies are put at once; no timed check.
    let env = [
        ("FRIDRIVE_CATALOG_WAIT_MS", "0"),
        ("FRIDRIVE_CHECK_MS", AN_HOUR),
        ("FRIDRIVE_REACH_MS", "100"),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    client
        .set_rule(fridrive_protocol::Rule {
            min_copies: 1,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(d.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&d.watched).await.unwrap();
    wait_until("the Catalog has a Copy on the disk", async || {
        !catalog_copies_in(&d.disk).is_empty()
    })
    .await;
    // Stopped, so no Copy it was putting meanwhile lands after the disk
    // is listed below: the File's pack closing changes the Catalog again.
    drop(client);
    drop(agent);

    // The disk is there and takes writes, but no Copy can be put, as with
    // a Catalog too large for a Store: a folder that is no Copy's part
    // sits under a Catalog Copy name
    // (catalog-<vault>-<generation>-<step>-<part>-<parts>.pack), under the
    // highest generation, where it cannot be read or removed. The Agent
    // puts the Copy whole first once started, so it never gets as far as
    // adding to one.
    let vault = catalog_copies_in(&d.disk)[0]
        .split('-')
        .nth(1)
        .unwrap()
        .to_owned();
    let highest = format!("catalog-{vault}-99999999-000-001-001.pack");
    std::fs::create_dir(d.disk.join(&highest)).unwrap();
    let held = catalog_copies_in(&d.disk);
    let agent = start_with(&d.home, 60_000, &env).await;
    std::fs::write(d.watched.join("photo.jpg"), b"second").unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(catalog_copies_in(&d.disk), held, "the Copy was not put");
    assert_eq!(store_in(&agent.status().await, &d.disk).failing, None);
}

#[tokio::test]
async fn a_disk_that_refuses_every_write_is_shown_failing_until_it_takes_writes() {
    use std::os::unix::fs::PermissionsExt;
    let d = dirs();
    // The Catalog's Copies are put at once and the Stores checked every
    // 100 ms; a Store that failed is tried again after 200 ms, as `start`
    // has it, sooner than the Stores are asked whether they are usable.
    // None of them may show the disk fine, or say another why, for a while.
    let env = [
        ("FRIDRIVE_CATALOG_WAIT_MS", "0"),
        ("FRIDRIVE_REACH_MS", "1000"),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    client
        .set_rule(fridrive_protocol::Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(d.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&d.watched).await.unwrap();
    wait_until("the disk holds a Version and the Catalog", async || {
        let held = std::fs::read_dir(&d.disk).unwrap().count();
        held > 1 + catalog_copies_in(&d.disk).len() && !catalog_copies_in(&d.disk).is_empty()
    })
    .await;
    assert_eq!(store_in(&agent.status().await, &d.disk).failing, None);

    // As a disk ext4 remounted read-only: there, its marker reads, but it
    // takes nothing. A File saved meanwhile needs a Copy there, and the
    // Catalog's Copy is put again.
    let read_only = std::fs::Permissions::from_mode(0o555);
    std::fs::set_permissions(&d.disk, read_only).unwrap();
    let writable = std::fs::Permissions::from_mode(0o755);
    if std::fs::write(d.disk.join("probe"), b"").is_ok() {
        std::fs::set_permissions(&d.disk, writable).unwrap();
        eprintln!("skipped: this user can write to a read-only folder");
        return;
    }
    std::fs::write(d.watched.join("photo.jpg"), b"second").unwrap();
    wait_until("the disk is shown failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_some()
    })
    .await;
    let failing = store_in(&agent.status().await, &d.disk).failing.unwrap();
    assert!(failing.why.contains("takes no writes"), "{}", failing.why);
    assert_eq!(failing.kind, FailingKind::TakesNoWrites);

    // Still failing, for the same reason and since the same moment, while
    // the Agent runs and after it restarts.
    let unchanged = async |agent: &RunningAgent| {
        let ends = Instant::now() + Duration::from_secs(3);
        while Instant::now() < ends {
            let now = store_in(&agent.status().await, &d.disk).failing;
            assert_eq!(now.as_ref(), Some(&failing), "it never flips");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    unchanged(&agent).await;
    drop(client);
    drop(agent);
    let agent = start_with(&d.home, 60_000, &env).await;
    unchanged(&agent).await;

    // It takes writes again: nobody says so, and it is cleared.
    std::fs::set_permissions(&d.disk, writable).unwrap();
    wait_until("the disk is no longer failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_none()
    })
    .await;
}

#[tokio::test]
async fn the_catalogs_copy_goes_to_a_disk_soon_after_it_is_back_from_a_long_outage() {
    let d = dirs();
    // The disk is asked whether it is usable every 100 ms; a Store that
    // failed is first left out 200 ms, then up to 12 s.
    let env = [
        ("FRIDRIVE_CATALOG_WAIT_MS", "0"),
        ("FRIDRIVE_CHECK_MS", AN_HOUR),
        ("FRIDRIVE_REACH_MS", "100"),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    std::fs::write(d.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&d.watched).await.unwrap();
    wait_until("the Catalog has a Copy on the disk", async || {
        !catalog_copies_in(&d.disk).is_empty()
    })
    .await;

    // Unplugged long enough for the waits to grow to seconds, with a
    // change the disk's Catalog Copy lacks.
    let away = d.disk.with_file_name("away");
    std::fs::rename(&d.disk, &away).unwrap();
    std::fs::create_dir(&d.disk).unwrap();
    std::fs::write(d.watched.join("photo.jpg"), b"second").unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    let held = catalog_copies_in(&away);

    // Plugged back in: the Mover finds it usable at once, and the Catalog's
    // Copy follows within moments, not after the wait that grew.
    std::fs::remove_dir(&d.disk).unwrap();
    std::fs::rename(&away, &d.disk).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while catalog_copies_in(&d.disk) == held {
        assert!(
            Instant::now() < deadline,
            "the Catalog's Copy waited after the disk was back"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_disk_back_after_a_failed_put_is_filled_soon_whatever_it_waited_for() {
    let d = dirs();
    // The disk is asked whether it is usable every 1.5 s; a Store that
    // failed is first left out 200 ms, then up to 12 s.
    let env = [
        ("FRIDRIVE_CHECK_MS", AN_HOUR),
        ("FRIDRIVE_REACH_MS", "1500"),
    ];
    let agent = start_with(&d.home, 60_000, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&d.disk, true).await.unwrap();
    client
        .set_rule(fridrive_protocol::Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(d.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&d.watched).await.unwrap();
    wait_until("the Rule is met", async || {
        agent.status().await.files_short == 0
    })
    .await;

    // Unplugged; a File saved at once gets a Job on the disk whose put
    // fails, and the wait grows while the disk is away.
    let away = unplug(&d);
    std::fs::write(d.watched.join("photo.jpg"), b"second").unwrap();
    wait_until("the disk is shown failing", async || {
        store_in(&agent.status().await, &d.disk).failing.is_some()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(12)).await;

    // Plugged back in: cleared and filled once it is found usable, not
    // after the wait that grew.
    plug(&d, &away);
    let plugged = Instant::now();
    wait_until("the disk is filled", async || {
        let status = agent.status().await;
        store_in(&status, &d.disk).failing.is_none() && status.files_short == 0
    })
    .await;
    assert!(
        plugged.elapsed() < Duration::from_secs(4),
        "took {:?}",
        plugged.elapsed()
    );
}

/// What a crash or a power cut could leave of a state file written in
/// place: nothing, or its start (#220).
const TORN: [&[u8]; 2] = [b"", b"{\"stores\": {\"0"];

#[tokio::test]
async fn a_torn_health_file_does_not_keep_the_agent_from_starting() {
    for torn in TORN {
        let d = dirs();
        let agent = start(&d.home, 60_000).await;
        let mut client = agent.client().await;
        client.init().await.unwrap();
        client.add_store(&d.disk, true).await.unwrap();
        drop(client);
        drop(agent);

        std::fs::write(d.home.join("health.json"), torn).unwrap();
        let agent = start(&d.home, 60_000).await;
        let status = agent.status().await;
        assert_eq!(store_in(&status, &d.disk).failing, None);
    }
}

#[tokio::test]
async fn a_torn_takeover_does_not_keep_the_agent_from_starting_nor_goes_unsaid() {
    let reason = |e: ClientError| match e {
        ClientError::Rpc(e) => (e.reason(), e.data.and_then(|d| d.path)),
        e => panic!("{e}"),
    };
    // The last is whole JSON, but damaged: its code is none.
    let damaged = b"{\"code\":\"12\",\"stores\":[]}";
    for torn in [&b""[..], b"{\"code\":\"123", damaged] {
        let d = dirs();
        let agent = start(&d.home, 60_000).await;
        let mut client = agent.client().await;
        client.init().await.unwrap();
        client.confirm_phrase().await.unwrap();
        drop(client);
        drop(agent);

        // A takeover cut short is neither dropped nor taken as none: the
        // Agent starts, keeps the file, and `status` answers, naming it.
        let file = d.home.join("takeover");
        std::fs::write(&file, torn).unwrap();
        let agent = start(&d.home, 60_000).await;
        let mut client = agent.client().await;
        let status = client.status().await.unwrap();
        assert_eq!(status.takeover, None);
        assert_eq!(status.health, Health::Incomplete);
        let [problem] = &status.why_incomplete[..] else {
            panic!("{status:#?}")
        };
        assert_eq!(problem.kind, ProblemKind::TakeoverUnreadable);
        assert_eq!(problem.path.as_ref(), Some(&file));
        assert!(!problem.what.contains("fri "), "{problem:?}");
        client.add_store(&d.disk, true).await.unwrap();

        // Only what may need the takeover is refused: a code no Device
        // asks to join with may be the takeover's.
        let unreadable = (Reason::TakeoverUnreadable, Some(file.clone()));
        let refused = client.approve("123-456", None).await.unwrap_err();
        assert_eq!(reason(refused), unreadable);
        let ticket = client.invite().await.unwrap().ticket;
        // A joining Device is approved as ever.
        let b = start(&d.home.with_file_name("b"), 60_000).await;
        let mut b_client = b.client().await;
        let code = b_client.join(&ticket).await.unwrap().code;
        client.approve(&code, None).await.unwrap();
        b_client.join_finish().await.unwrap();
        assert_eq!(client.status().await.unwrap().devices, 2);
        assert_eq!(std::fs::read(&file).unwrap(), torn);

        // Moved away by the user, all is well again.
        std::fs::rename(&file, file.with_file_name("away")).unwrap();
        let status = client.status().await.unwrap();
        assert_eq!(status.health, Health::Ok, "{status:#?}");
    }
}

#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn an_agent_started_right_after_another_was_killed_starts() {
    let d = dirs();
    // Each Agent is killed while it starts other programs: one just
    // started may hold the lock a moment longer than the Agent.
    let children = [("FRIDRIVE_TEST_CHILDREN", "true")];
    drop(start_with(&d.home, 60_000, &children).await);
    for _ in 0..50 {
        drop(start_with(&d.home, 60_000, &children).await);
    }
}

#[tokio::test]
async fn a_second_agent_beside_a_running_one_waits_a_little_and_says_so() {
    let d = dirs();
    let first = start(&d.home, 60_000).await;
    let began = Instant::now();
    let second = Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
        .env("FRIDRIVE_HOME", &d.home)
        .env("FRIDRIVE_LINKS", "direct")
        .output()
        .unwrap();
    let took = began.elapsed();
    assert_eq!(second.status.code(), Some(EXIT_ALREADY_RUNNING));
    let said = String::from_utf8(second.stderr).unwrap();
    assert!(said.contains("another Agent is already running"), "{said}");
    // It waits about three seconds; a busy machine may make it more.
    assert!(took >= Duration::from_secs(1), "gave up after {took:?}");
    first.status().await;
}

#[tokio::test]
async fn a_damaged_newest_pack_does_not_keep_the_agent_from_starting_and_is_mended() {
    for gone in [false, true] {
        let d = dirs();
        let agent = start(&d.home, 60_000).await;
        let mut client = agent.client().await;
        client.init().await.unwrap();
        std::fs::write(d.watched.join("tax.pdf"), b"the only File").unwrap();
        client.add(&d.watched).await.unwrap();
        client.add_store(&d.disk, true).await.unwrap();
        client
            .set_rule(fridrive_protocol::Rule {
                min_copies: 2,
                media: 1,
                offsite: 0,
            })
            .await
            .unwrap();
        wait_until("the Rule is met", async || {
            let status = agent.status().await;
            status.files_short == 0 && store_in(&status, &d.disk).last_copy_ms.is_some()
        })
        .await;
        drop(client);
        drop(agent);

        // Its only pack, so its newest, is damaged while the disk is away.
        let packs = d.home.join("vault/packs");
        let pack = packs.join("00000001.pack");
        assert_eq!(std::fs::read_dir(&packs).unwrap().count(), 1);
        let whole = std::fs::read(&pack).unwrap();
        match gone {
            true => std::fs::remove_file(&pack).unwrap(),
            false => std::fs::write(&pack, &whole[..whole.len() - 1]).unwrap(),
        }
        let away = unplug(&d);
        let agent = start_with(&d.home, 60_000, &[("FRIDRIVE_REACH_MS", "100")]).await;
        let alerted = async || {
            (agent.status().await.alerts.iter()).any(|a| a.kind == AlertKind::VaultDamaged)
        };
        wait_until("the Alert shows", alerted).await;

        // The disk is back: the pack is mended from it, and the Alert ends.
        plug(&d, &away);
        wait_until("the Alert ends", async || !alerted().await).await;
        assert_eq!(std::fs::read(&pack).unwrap(), whole);
        let out = d.home.with_file_name("out");
        let mut client = agent.client().await;
        (client.get(&d.watched.join("tax.pdf"), &out).await).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"the only File");
    }
}
