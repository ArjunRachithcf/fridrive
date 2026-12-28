//! A Proton Drive Store, through a real Agent and a fake Proton Drive CLI
//! (`crates/store/tests/fake-proton-drive`): no test reaches a real Proton
//! account.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Fact, Jobs, KeptInVaults, LibraryId, LibraryRule, OpBatch, Origin,
    Placements, RetiredStores, StoreId, StoreKind, Stores, SystemClock, VersionById,
};
use fridrive_protocol::{
    AlertKind, Client, ClientError, Cost, CostOf, FailingKind, Health, LeftOutKind, LetGo, Need,
    Next, ProblemKind, Reason, RemoveDevice, RpcError, Rule, SetRule, Status, StoreEntry,
    StoreStatus, Takeover, method, socket_path,
};
use fridrive_store::{LocalDisk, PackName, Store, catalog_copies};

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

/// Starts an Agent that reaches Proton Drive through `cli`, closes the
/// pack being filled as soon as a move needs it and tries a failed Store
/// again soon.
async fn start(home: &Path, cli: &Path) -> RunningAgent {
    start_with(home, cli, &[]).await
}

/// `start`, with more of the Agent's environment, or other values.
async fn start_with(home: &Path, cli: &Path, env: &[(&str, &str)]) -> RunningAgent {
    started(home, command(home, cli).envs(env.iter().copied())).await
}

fn command(home: &Path, cli: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fridrive-agent"));
    command
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_LINKS", "direct")
        .env("FRIDRIVE_PROTON_CLI", cli)
        .env("FRIDRIVE_PACK_WAIT_MS", "0")
        .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
        .env("FRIDRIVE_RETRY_MS", "200")
        .env("FRIDRIVE_SYNC_MS", "200");
    command
}

async fn started(home: &Path, command: &mut Command) -> RunningAgent {
    let agent = RunningAgent {
        child: command.spawn().unwrap(),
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

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }

    /// Asks the Agent to stop, with every program in its process group
    /// when `group`, as systemd does, and waits until it has.
    async fn stop(mut self, group: bool) {
        let pid = libc::pid_t::try_from(self.child.id()).unwrap();
        let to = if group { -pid } else { pid };
        // SAFETY: a signal to the child this test started and has not
        // waited for, or to the group it was started as the leader of.
        assert_eq!(unsafe { libc::kill(to, libc::SIGTERM) }, 0);
        let deadline = Instant::now() + Duration::from_secs(60);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the Agent never stopped");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// A home for the Agent, a folder to watch, a folder for a disk Store, a
/// fake Proton Drive account and a CLI that reaches it, signed in.
struct Dirs {
    _root: tempfile::TempDir,
    home: PathBuf,
    watched: PathBuf,
    disk: PathBuf,
    account: PathBuf,
    cli: PathBuf,
}

fn dirs() -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let dirs = Dirs {
        home: real.join("home"),
        watched: real.join("watched"),
        disk: real.join("disk"),
        account: real.join("account"),
        cli: real.join("account/proton-drive"),
        _root: root,
    };
    for dir in [&dirs.watched, &dirs.disk, &dirs.account] {
        std::fs::create_dir(dir).unwrap();
    }
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/tests/fake-proton-drive");
    std::os::unix::fs::symlink(fake, &dirs.cli).unwrap();
    std::fs::write(dirs.account.join("signed-in"), b"").unwrap();
    dirs
}

const FOLDER: &str = "/my-files/FriDrive";

impl Dirs {
    /// The Proton Drive folder of the Store, in the fake account.
    fn proton(&self) -> PathBuf {
        self.account.join("drive/my-files/FriDrive")
    }

    /// Makes uploads wait, as a slow one does, until `release`.
    fn hold(&self) {
        std::fs::write(self.account.join("hold"), b"").unwrap();
    }

    fn release(&self) {
        std::fs::remove_file(self.account.join("hold")).unwrap();
    }
}

fn catalog(home: &Path) -> Catalog {
    Catalog::open(
        Db::File(home.join("library.sqlite")),
        library_id(home),
        DeviceKey::from_bytes(&[0; 32]),
        Arc::new(SystemClock),
    )
    .unwrap()
}

/// How many Copies each Version has, as the Catalog records them.
fn copies(home: &Path) -> Vec<usize> {
    let placements = catalog(home).read(Placements).unwrap();
    placements.iter().map(|p| p.stores.len()).collect()
}

/// Waits until every one of `versions` Versions has `n` Copies.
async fn every_version_has(home: &Path, versions: usize, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let now = copies(home);
        if now.len() == versions && now.iter().all(|&c| c == n) {
            return;
        }
        assert!(Instant::now() < deadline, "Copies are still {now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Waits until `status` gives what `done` takes, and returns it.
async fn status_until(client: &mut Client, done: impl Fn(&Status) -> bool) -> Status {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = client.status().await.unwrap();
        if done(&status) {
            return status;
        }
        assert!(Instant::now() < deadline, "status is still {status:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn proton_of(status: &Status) -> &StoreStatus {
    status
        .stores
        .iter()
        .find(|s| matches!(s.kind, StoreEntry::Proton { .. }))
        .expect("a Proton Store")
}

/// The packs in `dir`, by name, leaving out the Catalog's Copies.
fn packs(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut packs: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "pack"))
        .map(|p| (p.file_name().unwrap().to_str().unwrap().to_owned(), p))
        .filter(|(name, _)| !name.starts_with("catalog-"))
        .map(|(name, p)| (name, std::fs::read(p).unwrap()))
        .collect();
    packs.sort();
    packs
}

#[tokio::test]
async fn two_copies_one_offsite_is_met_by_the_vault_and_proton() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    // Added again, it is the same Store.
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();

    every_version_has(&dirs.home, 1, 2).await;
    // The Proton folder holds the Vault's packs, byte for byte, each
    // named after the Vault.
    let named: Vec<(String, Vec<u8>)> = packs(&dirs.proton())
        .into_iter()
        .map(|(name, bytes)| (name.split_once('-').unwrap().1.to_owned(), bytes))
        .collect();
    assert_eq!(named, packs(&dirs.home.join("vault/packs")));
    let status = status_until(&mut client, |s| s.files_short == 0).await;
    assert_eq!(
        status.rule,
        Some(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1
        })
    );
    assert_eq!(status.stores.len(), 2, "{status:#?}");
    let proton = proton_of(&status);
    assert_eq!(
        proton.kind,
        StoreEntry::Proton {
            folder: FOLDER.into()
        }
    );
    assert!(proton.last_copy_ms.is_some());
    assert_eq!(proton.failing, None);
    assert_eq!(proton.copies_to_put, 0);
    // Every Job ended once its Copy was recorded.
    assert_eq!(catalog(&dirs.home).read(Jobs).unwrap(), vec![]);

    // The Catalog's Copy is kept there too, so the Recovery phrase and
    // Proton alone rebuild the Library.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !std::fs::read_dir(dirs.proton()).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_str()
            .unwrap()
            .starts_with("catalog-")
    }) {
        assert!(Instant::now() < deadline, "no Catalog Copy in Proton");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn while_the_proton_cli_is_signed_out_no_store_is_added() {
    let dirs = dirs();
    std::fs::remove_file(dirs.account.join("signed-in")).unwrap();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();

    let refused = client.add_proton_store(FOLDER).await.unwrap_err();
    let ClientError::Rpc(e) = refused else {
        panic!("{refused}")
    };
    assert_eq!(e.code, RpcError::SIGNED_OUT);
    assert!(
        e.message.contains("proton-drive auth login"),
        "{}",
        e.message
    );
    assert_eq!(client.status().await.unwrap().stores.len(), 1);
    assert!(!dirs.proton().exists());

    // Signed in, as `proton-drive auth login` does in the browser.
    std::fs::write(dirs.account.join("signed-in"), b"").unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    assert_eq!(client.status().await.unwrap().stores.len(), 2);
    assert!(dirs.proton().join("fridrive-store").exists());
}

/// The page the fake CLI says to sign in at.
const SIGN_IN_PAGE: &str = "https://account.proton.me/fake-sign-in?request=";

#[tokio::test]
async fn the_agent_signs_the_proton_cli_in_with_no_terminal_and_tells_the_page() {
    let dirs = dirs();
    std::fs::remove_file(dirs.account.join("signed-in")).unwrap();
    // The sign-in waits, as while the user signs in in the browser.
    let waits = dirs.account.join("sign-in-waits");
    std::fs::write(&waits, b"").unwrap();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;

    // No Library is needed: a Device recovered from Proton Drive signs in
    // before it has one. The page comes while the CLI still waits.
    let mut pages = Vec::new();
    client
        .proton_sign_in(|page| {
            pages.push(page.to_owned());
            std::fs::remove_file(&waits).unwrap();
        })
        .await
        .unwrap();
    assert_eq!(pages.len(), 1, "{pages:?}");
    assert!(pages[0].starts_with(SIGN_IN_PAGE), "{pages:?}");
    assert!(dirs.account.join("signed-in").exists());
    let calls = std::fs::read_to_string(dirs.account.join("calls")).unwrap();
    assert_eq!(calls.lines().collect::<Vec<_>>(), ["auth login"]);

    // Signed in, the Store is added.
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    assert!(dirs.proton().join("fridrive-store").exists());
}

#[tokio::test]
async fn a_cancelled_sign_in_ends_the_cli_and_leaves_it_signed_out() {
    let dirs = dirs();
    std::fs::remove_file(dirs.account.join("signed-in")).unwrap();
    let waits = dirs.account.join("sign-in-waits");
    std::fs::write(&waits, b"").unwrap();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;

    let operation = client
        .start(method::PROTON_SIGN_IN, serde_json::Value::Null)
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(dirs.account.join("calls"))
        .is_ok_and(|c| c.contains("auth login"))
    {
        assert!(Instant::now() < deadline, "the CLI was never run");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(client.cancel(&operation).await.unwrap());
    let ended = client
        .wait::<serde_json::Value>(&operation, |_, _, _| {})
        .await;
    let Err(ClientError::Rpc(e)) = ended else {
        panic!("{ended:?}")
    };
    assert_eq!(e.code, RpcError::CANCELLED);

    // The CLI was asked to end, and had, before the call ended: let go
    // now, it signs nothing in.
    let ended = std::fs::read_to_string(dirs.account.join("ended")).unwrap();
    assert_eq!(ended.trim(), "auth login");
    std::fs::remove_file(&waits).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!dirs.account.join("signed-in").exists());
}

#[tokio::test]
async fn a_plain_sign_in_is_refused_as_it_could_tell_no_page() {
    let dirs = dirs();
    std::fs::remove_file(dirs.account.join("signed-in")).unwrap();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;

    let refused = client
        .call::<serde_json::Value>(method::PROTON_SIGN_IN, serde_json::Value::Null)
        .await
        .unwrap_err();
    let ClientError::Rpc(e) = refused else {
        panic!("{refused}")
    };
    assert_eq!(e.code, RpcError::INVALID_PARAMS);
    assert_eq!(e.reason(), Reason::StartOnly);
    assert!(!dirs.account.join("calls").exists(), "the CLI was run");
}

#[tokio::test]
async fn a_sign_in_that_fails_says_why_and_names_no_page() {
    let dirs = dirs();
    std::fs::remove_file(dirs.account.join("signed-in")).unwrap();
    std::fs::write(dirs.account.join("sign-in-refused"), b"").unwrap();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;

    let refused = client.proton_sign_in(|_| {}).await.unwrap_err();
    let ClientError::Rpc(e) = refused else {
        panic!("{refused}")
    };
    assert_eq!(e.code, RpcError::SIGNED_OUT);
    assert_eq!(e.reason(), Reason::SignInFailed);
    assert!(e.message.contains("Authentication failed"), "{}", e.message);
    assert!(!e.message.contains("https://"), "{}", e.message);
    assert!(!dirs.account.join("signed-in").exists());
}

#[tokio::test]
async fn a_store_left_out_while_signed_out_is_tried_again_once_signed_in() {
    let dirs = dirs();
    // A failed Store waits ten minutes before it is tried again.
    let agent = start_with(&dirs.home, &dirs.cli, &[("FRIDRIVE_RETRY_MS", "600000")]).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    std::fs::remove_file(dirs.account.join("signed-in")).unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    status_until(&mut client, |s| {
        proton_of(s)
            .failing
            .as_ref()
            .is_some_and(|f| f.kind == FailingKind::SignedOut)
    })
    .await;

    // Signed in, it is tried again at once, not in ten minutes.
    client.proton_sign_in(|_| {}).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    status_until(&mut client, |s| proton_of(s).failing.is_none()).await;
}

#[tokio::test]
async fn a_proton_folder_that_cannot_be_used_is_refused() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    for bad in [
        "/my-files",
        "my-files/FriDrive",
        "/my-files/missing/FriDrive",
    ] {
        let refused = client.add_proton_store(bad).await.unwrap_err();
        let ClientError::Rpc(e) = refused else {
            panic!("{refused}")
        };
        assert_eq!(e.code, RpcError::INVALID_PARAMS, "{bad}: {}", e.message);
    }
    assert_eq!(client.status().await.unwrap().stores.len(), 1);
}

#[tokio::test]
async fn a_slow_proton_upload_holds_up_no_other_store() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client.add_store(&dirs.disk, true).await.unwrap();
    dirs.hold();
    client
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();

    // The disk gets its Copy while the upload to Proton hangs, which shows
    // as a Copy being put.
    every_version_has(&dirs.home, 1, 2).await;
    let status = status_until(&mut client, |s| proton_of(s).putting).await;
    assert_eq!(proton_of(&status).copies_to_put, 1);
    assert_eq!(status.files_short, 1);
    assert!(packs(&dirs.proton()).is_empty());

    dirs.release();
    every_version_has(&dirs.home, 1, 3).await;
    let status = status_until(&mut client, |s| proton_of(s).copies_to_put == 0).await;
    assert_eq!(status.files_short, 0);
}

#[tokio::test]
async fn an_upload_cut_short_by_a_restart_is_taken_up_again_from_its_job() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    dirs.hold();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    status_until(&mut client, |s| proton_of(s).putting).await;
    drop(client);
    drop(agent);

    // The Job is a record: it outlives the Agent, claimed by this Device.
    let jobs = catalog(&dirs.home).read(Jobs).unwrap();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert!(jobs[0].claim.is_some());
    assert_eq!(copies(&dirs.home), vec![1]);

    dirs.release();
    let _agent = start(&dirs.home, &dirs.cli).await;
    every_version_has(&dirs.home, 1, 2).await;
    assert_eq!(catalog(&dirs.home).read(Jobs).unwrap(), vec![]);
}

#[tokio::test]
async fn proton_out_of_reach_is_shown_failing_and_filled_once_back() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();

    let status = status_until(&mut client, |s| proton_of(s).failing.is_some()).await;
    let why = &proton_of(&status).failing.as_ref().unwrap().why;
    assert!(why.contains("offline"), "{why}");
    assert_eq!(copies(&dirs.home), vec![1]);

    std::fs::remove_file(dirs.account.join("offline")).unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    status_until(&mut client, |s| proton_of(s).failing.is_none()).await;
}

#[tokio::test]
async fn a_proton_upload_cut_short_records_no_copy_and_is_put_again() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    // Each pack's upload says it moved, and leaves it a byte short.
    std::fs::write(dirs.account.join("short"), b"").unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();

    let status = status_until(&mut client, |s| proton_of(s).failing.is_some()).await;
    let why = &proton_of(&status).failing.as_ref().unwrap().why;
    assert!(why.contains("trash"), "{why}");
    assert!(
        uploads(&dirs).iter().any(|&n| n > 0),
        "{:?}",
        uploads(&dirs)
    );
    assert_eq!(copies(&dirs.home), vec![1]);

    // The short file went to the trash, so the pack is put again whole.
    std::fs::remove_file(dirs.account.join("short")).unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    status_until(&mut client, |s| proton_of(s).failing.is_none()).await;
}

#[tokio::test]
async fn a_stalled_proton_check_holds_up_neither_planning_nor_the_disks() {
    let dirs = dirs();
    let agent = start_with(
        &dirs.home,
        &dirs.cli,
        &[
            ("FRIDRIVE_PROTON_CHECK_MS", "100"),
            ("FRIDRIVE_CHECK_MS", "100"),
            ("FRIDRIVE_REACH_MS", "100"),
        ],
    )
    .await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client.add_store(&dirs.disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    // Proton's checks list its folder, which now never answers.
    std::fs::write(dirs.account.join("hang"), b"").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    // A new Version still gets its Jobs, and the disk its Copy.
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;

    // A disk unplugged meanwhile is shown failing at once.
    std::fs::rename(&dirs.disk, dirs.disk.with_extension("away")).unwrap();
    status_until(&mut client, |s| {
        s.stores.iter().any(|store| {
            matches!(store.kind, StoreEntry::LocalDisk { .. }) && store.failing.is_some()
        })
    })
    .await;
    std::fs::remove_file(dirs.account.join("hang")).unwrap();
}

/// Deterministic incompressible bytes.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// The names of this Vault's packs in the Proton folder, numbers only.
fn pack_numbers(dirs: &Dirs) -> Vec<String> {
    packs(&dirs.proton())
        .into_iter()
        .map(|(name, _)| name.split_once('-').unwrap().1.to_owned())
        .collect()
}

#[tokio::test]
async fn a_pack_gone_since_an_earlier_job_put_it_is_put_again_before_a_copy_counts_on_it() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    let photo = dirs.watched.join("photo.jpg");
    let first = noise(20_000_000, 1);
    std::fs::write(&photo, &first).unwrap();
    client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    assert!(pack_numbers(&dirs).contains(&"00000001.pack".to_owned()));

    // Its packs go from Proton, unseen: Proton is checked only daily.
    for (name, _) in packs(&dirs.proton()) {
        std::fs::remove_file(dirs.proton().join(name)).unwrap();
    }
    // A new Version shares the first one's chunks, and so its first pack.
    let mut second = first;
    second.extend(noise(1_000_000, 2));
    std::fs::write(&photo, &second).unwrap();
    every_version_has(&dirs.home, 2, 2).await;
    assert!(
        pack_numbers(&dirs).contains(&"00000001.pack".to_owned()),
        "the second Version's Copy counts on a pack Proton no longer holds: {:?}",
        pack_numbers(&dirs)
    );
}

#[tokio::test]
async fn when_proton_was_last_checked_outlives_a_restart() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    drop(client);
    drop(agent);

    // Kept on disk in wall-clock time: due a day after the Store was
    // first reached here, not a day after each start.
    let kept = dirs.home.join("checked-stores.json");
    let checks: std::collections::HashMap<String, u64> =
        serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    assert_eq!(checks.len(), 1, "{checks:?}");
    let (store, &at) = checks.iter().next().unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(at <= now_ms && now_ms - at < 120_000, "{at} vs {now_ms}");

    // As if the last check was two days ago, the Device asleep or off
    // since: the next start checks Proton at once, finds the pack gone and
    // puts it again.
    let two_days = 2 * 24 * 60 * 60 * 1000;
    let back = serde_json::json!({ store.clone(): now_ms - two_days });
    std::fs::write(&kept, serde_json::to_vec(&back).unwrap()).unwrap();
    let gone = packs(&dirs.proton());
    assert_eq!(gone.len(), 1);
    std::fs::remove_file(dirs.proton().join(&gone[0].0)).unwrap();

    let _agent = start(&dirs.home, &dirs.cli).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    while packs(&dirs.proton()) != gone {
        assert!(
            Instant::now() < deadline,
            "the gone pack was never put again"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    every_version_has(&dirs.home, 1, 2).await;
    let checks: std::collections::HashMap<String, u64> =
        serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    assert!(checks[store] > now_ms - two_days, "the check was not kept");
}

fn device_of(home: &Path) -> String {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    let key = iroh::SecretKey::from_bytes(&key.try_into().unwrap()).public();
    data_encoding::HEXLOWER.encode(key.as_bytes())
}

#[tokio::test]
async fn the_jobs_of_a_removed_devices_proton_store_end() {
    // Device A, with a new Library, and B, which joined it and keeps a
    // Copy Job open for its Proton Store: its upload hangs.
    let dirs = dirs();
    let a_home = dirs.home.with_file_name("a");
    let a = start(&a_home, &dirs.cli).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let b = start(&dirs.home, &dirs.cli).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    // B takes A's records by syncing, once joined.
    status_until(&mut b_client, |s| s.devices == 2).await;
    b_client.add_proton_store(FOLDER).await.unwrap();
    dirs.hold();
    b_client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    b_client.add(&dirs.watched).await.unwrap();

    // A learns of the Job.
    status_until(&mut a_client, |s| {
        s.stores
            .iter()
            .any(|st| matches!(st.kind, StoreEntry::Proton { .. }) && st.copies_to_put == 1)
    })
    .await;

    // B is removed: no Device puts that Job any more, and it ends.
    let b_id = device_of(&dirs.home);
    a_client.remove_device(&b_id[..8]).await.unwrap();
    let status = status_until(&mut a_client, |s| {
        s.stores
            .iter()
            .any(|st| matches!(st.kind, StoreEntry::Proton { .. }) && st.copies_to_put == 0)
    })
    .await;
    assert!(
        (status.stores.iter()).all(|st| st.copies_to_put == 0),
        "{status:#?}"
    );
    dirs.release();
}

fn library_id(home: &Path) -> LibraryId {
    let key = std::fs::read(home.join("keys/library.key")).unwrap();
    let derived = blake3::derive_key("fridrive 2026 library id", &key);
    LibraryId(derived[..16].try_into().unwrap())
}

/// Runs an Agent until one Version is in the Vault and Proton, then stops
/// it, leaving the Proton check time it kept.
async fn checked_once(dirs: &Dirs) -> (std::path::PathBuf, String, u64) {
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    drop(client);
    drop(agent);
    let kept = dirs.home.join("checked-stores.json");
    let checks: std::collections::HashMap<String, u64> =
        serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    let store = checks.keys().next().unwrap().clone();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    (kept, store, now_ms)
}

fn kept_check(kept: &Path, store: &str) -> u64 {
    let checks: std::collections::HashMap<String, u64> =
        serde_json::from_slice(&std::fs::read(kept).unwrap()).unwrap();
    checks[store]
}

/// `kept_check` in the file of an Agent new to the Store, once it wrote it: it
/// does when it starts to put into the Store, before any check.
async fn first_kept_check(kept: &Path, store: &str) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !kept.exists() {
        assert!(Instant::now() < deadline, "no time of a check was kept");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    kept_check(kept, store)
}

#[tokio::test]
async fn a_proton_check_that_could_not_list_counts_as_not_done() {
    let dirs = dirs();
    let (kept, store, now_ms) = checked_once(&dirs).await;
    let two_days = 2 * 24 * 60 * 60 * 1000;
    let back = serde_json::json!({ store.clone(): now_ms - two_days });
    std::fs::write(&kept, serde_json::to_vec(&back).unwrap()).unwrap();
    std::fs::write(dirs.account.join("offline"), b"").unwrap();

    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    status_until(&mut client, |s| proton_of(s).failing.is_some()).await;
    assert_eq!(kept_check(&kept, &store), now_ms - two_days);

    // Back in reach: checked within a retry, not a day later.
    let gone = packs(&dirs.proton());
    std::fs::remove_file(dirs.proton().join(&gone[0].0)).unwrap();
    std::fs::remove_file(dirs.account.join("offline")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while packs(&dirs.proton()) != gone {
        assert!(Instant::now() < deadline, "Proton was not checked again");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(kept_check(&kept, &store) >= now_ms);
}

#[tokio::test]
async fn a_proton_check_time_ahead_of_the_clock_is_taken_as_now() {
    let dirs = dirs();
    let (kept, store, now_ms) = checked_once(&dirs).await;
    // Kept while the clock ran a year fast, since set right.
    let year = 365 * 24 * 60 * 60 * 1000;
    let ahead = serde_json::json!({ store.clone(): now_ms + year });
    std::fs::write(&kept, serde_json::to_vec(&ahead).unwrap()).unwrap();

    let _agent = start(&dirs.home, &dirs.cli).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    while kept_check(&kept, &store) > now_ms + year / 2 {
        assert!(Instant::now() < deadline, "the time ahead was kept");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The packs of Versions each upload to Proton carried, in order, by how
/// many: the Catalog's Copies and the marker are left out.
fn uploads(dirs: &Dirs) -> Vec<usize> {
    let calls = std::fs::read_to_string(dirs.account.join("calls")).unwrap();
    calls
        .lines()
        .filter(|c| c.starts_with("filesystem upload"))
        .map(|c| {
            c.split(' ')
                .filter_map(|arg| arg.rsplit('/').next())
                .filter(|name| name.ends_with(".pack") && !name.starts_with("catalog-"))
                .count()
        })
        .filter(|&packs| packs > 0)
        .collect()
}

#[tokio::test]
async fn uploads_to_proton_carry_a_few_packs_at_a_time() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    dirs.hold();
    std::fs::write(dirs.watched.join("file-0.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    status_until(&mut client, |s| proton_of(s).putting).await;

    // Saved one after another, each File gets a pack and a Job of its own
    // while the first upload hangs.
    for i in 1..=5 {
        std::fs::write(dirs.watched.join(format!("file-{i}.pdf")), format!("{i}")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while catalog(&dirs.home).read(Jobs).unwrap().len() < i + 1 {
            assert!(Instant::now() < deadline, "file-{i} has no Job");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    // Their five packs go in two uploads: four side by side, then one.
    dirs.release();
    every_version_has(&dirs.home, 6, 2).await;
    assert_eq!(uploads(&dirs), vec![1, 4, 1]);
    assert_eq!(packs(&dirs.proton()).len(), 6);
}

#[tokio::test]
async fn proton_failing_is_tried_less_often_shown_when_next_and_raised_as_an_alert() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &[("FRIDRIVE_ALERT_MS", "1500")]).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();

    // Failing, with when it is tried next; not an Alert yet.
    let status = status_until(&mut client, |s| {
        proton_of(s)
            .failing
            .as_ref()
            .is_some_and(|f| f.retry_ms.is_some())
    })
    .await;
    let seen_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let failing = proton_of(&status).failing.clone().unwrap();
    assert!(failing.retry_ms.unwrap() > failing.since_ms, "{failing:?}");
    // A time to try next shows only while that time is to come, so on a
    // busy machine the first one seen can be after the Alert's 1.5 s: an
    // Alert then is right, and only one seen sooner is wrong.
    if seen_ms < failing.since_ms + 1500 {
        assert_eq!(status.alerts, vec![]);
    }
    let tried = uploads(&dirs).len();

    // 200 ms after the first failure, then twice as long each time: a few
    // tries in 3 s, where a try every 200 ms would be 15.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let more = uploads(&dirs).len() - tried;
    assert!((1..=5).contains(&more), "tried {more} times more");

    // Failing for longer than the Alert waits: raised.
    let status = status_until(&mut client, |s| !s.alerts.is_empty()).await;
    let alert = &status.alerts[0];
    assert_eq!(alert.since_ms, failing.since_ms);
    assert!(alert.what.contains(FOLDER), "{alert:?}");
    assert!(alert.why.contains("offline"), "{alert:?}");

    // Still one after a restart, failing since the same time.
    drop(client);
    drop(agent);
    let agent = start_with(&dirs.home, &dirs.cli, &[("FRIDRIVE_ALERT_MS", "1500")]).await;
    let mut client = agent.client().await;
    let status = client.status().await.unwrap();
    assert_eq!(status.alerts.len(), 1, "{status:#?}");
    assert_eq!(status.alerts[0].since_ms, failing.since_ms);

    // Back: filled, and neither failing nor an Alert any more.
    std::fs::remove_file(dirs.account.join("offline")).unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let status = status_until(&mut client, |s| proton_of(s).failing.is_none()).await;
    assert_eq!(status.alerts, vec![]);
}

#[tokio::test]
async fn proton_that_lists_but_takes_no_uploads_is_raised_as_an_alert() {
    let dirs = dirs();
    // Checked every 100 ms, far more often than the Alert waits: a check
    // that lists the Store does not clear what the uploads found.
    let env = [
        ("FRIDRIVE_ALERT_MS", "1500"),
        ("FRIDRIVE_PROTON_CHECK_MS", "100"),
    ];
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    // As an account with no room left.
    std::fs::write(dirs.account.join("full"), b"").unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();

    let status = status_until(&mut client, |s| proton_of(s).failing.is_some()).await;
    let since = proton_of(&status).failing.as_ref().unwrap().since_ms;
    let status = status_until(&mut client, |s| !s.alerts.is_empty()).await;
    assert_eq!(status.alerts[0].since_ms, since);
    assert!(status.alerts[0].why.contains("storage"), "{status:#?}");
    let calls = std::fs::read_to_string(dirs.account.join("calls")).unwrap();
    assert!(
        calls
            .lines()
            .filter(|c| c.starts_with("filesystem list"))
            .count()
            > 2,
        "the Store was checked meanwhile: {calls}"
    );

    // A restart, with a check due at once, clears nothing either: the
    // Alert is still the same.
    drop(client);
    drop(agent);
    let tried = uploads(&dirs).len();
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while uploads(&dirs).len() <= tried {
        assert!(
            Instant::now() < deadline,
            "no upload tried since the restart"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let status = client.status().await.unwrap();
    assert_eq!(status.alerts.len(), 1, "{status:#?}");
    assert_eq!(status.alerts[0].since_ms, since);

    std::fs::remove_file(dirs.account.join("full")).unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let status = status_until(&mut client, |s| s.alerts.is_empty()).await;
    assert_eq!(proton_of(&status).failing, None);
}

#[tokio::test]
async fn a_catalog_copy_that_gets_through_does_not_cut_short_the_wait_of_failing_uploads() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    // Room for the Catalog's small Copies, not for the packs.
    std::fs::write(dirs.account.join("nearly-full"), b"").unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("file-0.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    status_until(&mut client, |s| proton_of(s).failing.is_some()).await;
    let tried = uploads(&dirs).len();
    let catalog_puts = |dirs: &Dirs| {
        let calls = std::fs::read_to_string(dirs.account.join("calls")).unwrap();
        (calls.lines())
            .filter(|c| c.starts_with("filesystem upload") && c.contains("/catalog-"))
            .count()
    };
    let catalogs = catalog_puts(&dirs);

    // A File saved every 100 ms changes the Catalog, whose Copy gets
    // through each time the Store is tried; the uploads still wait twice
    // as long after each failure: about 4 tries in 6 s, where a wait cut
    // short by each Copy would be about a dozen. Only the most is
    // asserted: a stalled machine may make none.
    for i in 1..=60 {
        std::fs::write(dirs.watched.join(format!("file-{i}.pdf")), format!("{i}")).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let more = uploads(&dirs).len() - tried;
    assert!(more <= 6, "tried {more} times more");
    assert!(
        catalog_puts(&dirs) > catalogs,
        "no Catalog Copy got through"
    );
    let status = client.status().await.unwrap();
    assert!(proton_of(&status).failing.is_some(), "{status:#?}");
}

#[tokio::test]
async fn a_pack_proton_holds_different_sends_only_its_versions_elsewhere() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("file-0.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let (first, _) = packs(&dirs.proton()).remove(0);
    let vault = first.split_once('-').unwrap().0.to_owned();

    // Three more Files, a pack each, wait while uploads hang; the first
    // one's upload is under way.
    dirs.hold();
    for i in 1..=3 {
        std::fs::write(dirs.watched.join(format!("file-{i}.pdf")), format!("{i}")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while catalog(&dirs.home).read(Jobs).unwrap().len() < i {
            assert!(Instant::now() < deadline, "file-{i} has no Job");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    // Something else sits under the third one's pack name.
    std::fs::write(
        dirs.proton().join(format!("{vault}-00000004.pack")),
        b"other",
    )
    .unwrap();
    dirs.release();

    // The last two go in one upload; only the File whose pack differs is
    // short.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut now = copies(&dirs.home);
        now.sort();
        if now == vec![1, 2, 2, 2] {
            break;
        }
        assert!(Instant::now() < deadline, "Copies are still {now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(uploads(&dirs).contains(&2), "{:?}", uploads(&dirs));
    let status = client.status().await.unwrap();
    assert_eq!(status.files_short, 1);
    assert_eq!(proton_of(&status).failing, None);
}

/// A Rule short only of an offsite Copy while A's Vault alone holds a
/// Version: two Copies would have B's Vault keep the second as a last
/// resort until an offsite Store is added (ADR 0022).
const OFFSITE_ONLY: Rule = Rule {
    min_copies: 1,
    media: 1,
    offsite: 1,
};

/// Device A, with a new Library, and B, joined through it and synced: B's
/// Agent in the home of `dirs`, started with `b_env` too, A's beside it,
/// in the home returned.
async fn two_devices(dirs: &Dirs, b_env: &[(&str, &str)]) -> (PathBuf, RunningAgent, RunningAgent) {
    let a_home = dirs.home.with_file_name("a");
    let a = start(&a_home, &dirs.cli).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let b = start_with(&dirs.home, &dirs.cli, b_env).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    status_until(&mut b_client, |s| s.devices == 2).await;
    (a_home, a, b)
}

/// A holds a File in its Vault alone, under `OFFSITE_ONLY`, and B, whose
/// Vault holds none of it, learns of it.
async fn held_by_a_alone(dirs: &Dirs, a: &RunningAgent) {
    let mut a_client = a.client().await;
    a_client.set_rule(OFFSITE_ONLY).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(100_000, 7)).unwrap();
    a_client.add(&dirs.watched).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies(&dirs.home) != vec![1] || catalog(&dirs.home).read(LibraryRule).unwrap().is_none()
    {
        assert!(Instant::now() < deadline, "B never learnt of the Version");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The Stores holding each Version, as the Catalog in `home` records them.
fn holders(home: &Path) -> Vec<Vec<StoreId>> {
    let placements = catalog(home).read(Placements).unwrap();
    placements.into_iter().map(|p| p.stores).collect()
}

/// Waits until `dir` holds no pack.
async fn emptied(dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !packs(dir).is_empty() {
        assert!(
            Instant::now() < deadline,
            "{} still holds packs",
            dir.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_device_reaching_the_offsite_store_puts_a_version_only_another_devices_vault_holds() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    held_by_a_alone(&dirs, &a).await;
    let [a_vault] = holders(&dirs.home)[0][..] else {
        panic!("only A's Vault holds it")
    };

    // Only B reaches Proton Drive: it downloads the Version from A's Vault
    // and passes it through transit packs into Proton, keeping none of it.
    b.client().await.add_proton_store(FOLDER).await.unwrap();

    every_version_has(&dirs.home, 1, 2).await;
    every_version_has(&a_home, 1, 2).await;
    let stores = catalog(&dirs.home).read(Stores).unwrap();
    let proton = (stores.iter())
        .find(|s| matches!(s.kind, StoreKind::Proton { .. }))
        .unwrap()
        .store;
    assert_eq!(holders(&dirs.home), vec![vec![a_vault, proton]]);
    assert_eq!(packs(&dirs.proton()).len(), 1, "one transit pack");
    emptied(&dirs.home.join("vault/transit")).await;
    assert!(packs(&dirs.home.join("vault/packs")).is_empty());
    let files = b.client().await.files().await.unwrap().files;
    assert_eq!(files.len(), 1);
    assert!(files[0].placeholder, "{files:?}");
    let status = status_until(&mut b.client().await, |s| s.files_short == 0).await;
    assert_eq!(proton_of(&status).copies_to_put, 0, "{status:#?}");
    assert_eq!(catalog(&dirs.home).read(Jobs).unwrap(), vec![]);
}

#[tokio::test]
async fn an_empty_files_version_fetched_for_its_offsite_copy_ends_its_job() {
    let dirs = dirs();
    let (_a_home, a, b) = two_devices(&dirs, &[]).await;
    let mut a_client = a.client().await;
    a_client.set_rule(OFFSITE_ONLY).await.unwrap();
    std::fs::write(dirs.watched.join("empty.pdf"), b"").unwrap();
    a_client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 1).await;

    // It cuts into no chunks, so no transit pack: its Copy is recorded all
    // the same.
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !catalog(&dirs.home).read(Jobs).unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the Job never ended");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(packs(&dirs.home.join("vault/transit")).is_empty());
}

#[tokio::test]
async fn several_small_versions_another_device_holds_travel_in_one_transit_pack() {
    let dirs = dirs();
    let (_a_home, a, b) = two_devices(&dirs, &[]).await;
    let mut a_client = a.client().await;
    a_client.set_rule(OFFSITE_ONLY).await.unwrap();
    for i in 0..3 {
        std::fs::write(
            dirs.watched.join(format!("small-{i}.pdf")),
            noise(20_000, 2 * i + 11),
        )
        .unwrap();
    }
    a_client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 3, 1).await;

    b.client().await.add_proton_store(FOLDER).await.unwrap();
    every_version_has(&dirs.home, 3, 2).await;
    assert_eq!(packs(&dirs.proton()).len(), 1, "{:?}", pack_numbers(&dirs));
    emptied(&dirs.home.join("vault/transit")).await;
    assert!(packs(&dirs.home.join("vault/packs")).is_empty());
}

#[tokio::test]
async fn the_offsite_copy_waits_while_the_device_holding_it_sleeps_and_is_put_once_it_wakes() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    held_by_a_alone(&dirs, &a).await;

    // A sleeps: B cannot download the Version meanwhile, and waits.
    drop(a);
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    let mut b_client = b.client().await;
    status_until(&mut b_client, |s| {
        s.stores
            .iter()
            .any(|st| matches!(st.kind, StoreEntry::Proton { .. }) && st.copies_to_put == 1)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(copies(&dirs.home), vec![1]);
    assert!(packs(&dirs.proton()).is_empty());

    // A wakes: the Rule is met, B's Vault holding none of it.
    let _a = start(&a_home, &dirs.cli).await;
    every_version_has(&dirs.home, 1, 2).await;
    status_until(&mut b_client, |s| s.files_short == 0).await;
}

#[tokio::test]
async fn a_version_only_another_device_holds_is_not_downloaded_onto_a_disk_short_of_room() {
    let dirs = dirs();
    // B's disk never has room to spare.
    let room = [("FRIDRIVE_KEEP_FREE_PERCENT", "100")];
    let (_a_home, a, b) = two_devices(&dirs, &room).await;
    held_by_a_alone(&dirs, &a).await;

    b.client().await.add_proton_store(FOLDER).await.unwrap();
    let mut b_client = b.client().await;
    status_until(&mut b_client, |s| {
        (s.stores.iter())
            .any(|st| matches!(st.kind, StoreEntry::Proton { .. }) && st.copies_to_put == 1)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(copies(&dirs.home), vec![1]);
    assert!(packs(&dirs.home.join("vault/packs")).is_empty());
    assert!(packs(&dirs.home.join("vault/transit")).is_empty());
    assert!(packs(&dirs.proton()).is_empty());
}

/// Joins a Device with its Agent in `home` to the Library through `a`,
/// and waits until it lists `devices` Devices.
async fn join(dirs: &Dirs, a: &RunningAgent, home: &Path, devices: u64) -> RunningAgent {
    let joining = start(home, &dirs.cli).await;
    let mut client = joining.client().await;
    let ticket = a.client().await.invite().await.unwrap().ticket;
    let code = client.join(&ticket).await.unwrap().code;
    a.client().await.approve(&code, None).await.unwrap();
    client.join_finish().await.unwrap();
    status_until(&mut client, |s| s.devices == devices).await;
    joining
}

/// Sets `rule` on `a` and has it hold one File in its Vault.
async fn a_holds_one_file(dirs: &Dirs, a: &RunningAgent, rule: Rule) {
    let mut a_client = a.client().await;
    a_client.set_rule(rule).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(100_000, 7)).unwrap();
    a_client.add(&dirs.watched).await.unwrap();
}

/// The Proton Store, or else the local-disk Store, in the Catalog in
/// `home`.
fn store_of(home: &Path, proton: bool) -> StoreId {
    let stores = catalog(home).read(Stores).unwrap();
    (stores.iter())
        .find(|s| match proton {
            true => matches!(s.kind, StoreKind::Proton { .. }),
            false => matches!(s.kind, StoreKind::LocalDisk { .. }),
        })
        .unwrap()
        .store
}

/// Waits until every Agent of `agents` says the Rule is met with one
/// Version recorded.
async fn met_on(agents: &[&RunningAgent]) {
    for agent in agents {
        status_until(&mut agent.client().await, |s| {
            s.versions == 1 && s.files_short == 0
        })
        .await;
    }
}

#[tokio::test]
async fn a_kind_of_media_only_another_devices_disk_gives_is_fetched_onto_it() {
    let dirs = dirs();
    let external = [("FRIDRIVE_TEST_DISKS", dirs.disk.to_str().unwrap())];
    let (a_home, a, b) = two_devices(&dirs, &external).await;
    // B reaches an external disk; A has only its Vault.
    b.client().await.add_store(&dirs.disk, false).await.unwrap();
    let rule = Rule {
        min_copies: 2,
        media: 2,
        offsite: 0,
    };
    a_holds_one_file(&dirs, &a, rule).await;

    every_version_has(&dirs.home, 1, 2).await;
    every_version_has(&a_home, 1, 2).await;
    let disk = store_of(&dirs.home, false);
    let [a_vault, held] = holders(&dirs.home)[0][..] else {
        panic!("two Copies")
    };
    assert_eq!(held, disk);
    assert_ne!(a_vault, disk);
    assert!(!packs(&dirs.disk).is_empty());
    emptied(&dirs.home.join("vault/transit")).await;
    assert!(packs(&dirs.home.join("vault/packs")).is_empty());
    met_on(&[&a, &b]).await;
}

/// Nor is Proton Drive in reach once the only Device that signs in to it is
/// removed: Copies put there meanwhile are no reason to go on.
#[tokio::test]
async fn a_device_that_copies_into_its_own_proton_drive_is_not_removed_at_the_cost_before() {
    let dirs = dirs();
    let (_, a, b) = two_devices(&dirs, &[]).await;
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    let mut client = a.client().await;
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 0,
    };
    client.set_rule(rule).await.unwrap();
    let mut on_b = b.client().await;
    status_until(&mut on_b, |s| s.rule == Some(rule)).await;
    dirs.hold();
    std::fs::write(dirs.watched.join("0.pdf"), b"the first").unwrap();
    on_b.add(&dirs.watched).await.unwrap();
    let device = (client.devices().await.unwrap().devices.into_iter())
        .find(|d| !d.this)
        .unwrap()
        .device;
    let of = CostOf::Device(device.clone());
    let shown = cost_until(&mut client, &of, |c| {
        c.versions_lost == 1 && c.stores.len() == 1
    })
    .await;
    assert_eq!(shown.versions_unreached, 1);

    std::fs::write(dirs.watched.join("1.pdf"), b"the second").unwrap();
    dirs.release();
    let now = cost_until(&mut client, &of, |c| {
        c.versions_lost == 0 && c.versions_unreached == 2
    })
    .await;
    assert_eq!(now.stores, shown.stores);
    let remove = RemoveDevice {
        device,
        seen: Some(shown.seen),
    };
    let Err(ClientError::Rpc(refused)) = client.remove_device_as(remove).await else {
        panic!("removed at a cost nobody saw");
    };
    assert_eq!(refused.reason(), Reason::ChangedSince);
}

async fn cost_until(client: &mut Client, of: &CostOf, done: impl Fn(&Cost) -> bool) -> Cost {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let cost = client.cost(of).await.unwrap();
        if done(&cost) {
            return cost;
        }
        assert!(Instant::now() < deadline, "the cost is still {cost:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn of_three_devices_each_store_takes_the_part_only_it_gives() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    let c_home = dirs.home.with_file_name("c");
    let c = join(&dirs, &a, &c_home, 3).await;
    // B reaches Proton Drive, C an external disk, A only its Vault.
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    c.client().await.add_store(&dirs.disk, true).await.unwrap();
    let rule = Rule {
        min_copies: 3,
        media: 2,
        offsite: 1,
    };
    a_holds_one_file(&dirs, &a, rule).await;

    for home in [&a_home, &dirs.home, &c_home] {
        every_version_has(home, 1, 3).await;
    }
    let held = &holders(&c_home)[0];
    for store in [store_of(&c_home, true), store_of(&c_home, false)] {
        assert!(held.contains(&store), "{held:?}");
    }
    assert!(!packs(&dirs.proton()).is_empty());
    assert!(!packs(&dirs.disk).is_empty());
    for home in [&dirs.home, &c_home] {
        emptied(&home.join("vault/transit")).await;
        assert!(packs(&home.join("vault/packs")).is_empty());
    }
    met_on(&[&a, &b, &c]).await;
}

#[tokio::test]
async fn a_copy_no_store_can_take_is_kept_in_the_vault_of_the_other_device() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    // B reaches Proton Drive, A only its Vault: three Copies, one offsite,
    // leave the third for B's Vault, as a last resort.
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    let rule = Rule {
        min_copies: 3,
        media: 1,
        offsite: 1,
    };
    a_holds_one_file(&dirs, &a, rule).await;

    every_version_has(&dirs.home, 1, 3).await;
    every_version_has(&a_home, 1, 3).await;
    met_on(&[&a, &b]).await;
    assert!(holders(&dirs.home)[0].contains(&store_of(&dirs.home, true)));
    assert!(!packs(&dirs.proton()).is_empty());
    assert!(!packs(&dirs.home.join("vault/packs")).is_empty());
    emptied(&dirs.home.join("vault/transit")).await;
    let files = b.client().await.files().await.unwrap().files;
    assert_eq!(files.len(), 1);
    assert!(!files[0].placeholder, "downloaded: {files:?}");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !catalog(&dirs.home).read(Jobs).unwrap().is_empty() {
        assert!(Instant::now() < deadline, "a Job never ended");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Two Copies and only Vaults: B's Vault keeps A's File as a last resort.
/// Returns A's Vault and B's.
async fn kept_in_b(dirs: &Dirs, a: &RunningAgent, b: &RunningAgent) -> (StoreId, StoreId) {
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 0,
    };
    a_holds_one_file(dirs, a, rule).await;
    every_version_has(&dirs.home, 1, 2).await;
    let [a_vault, b_vault] = holders(&dirs.home)[0][..] else {
        panic!("two Copies")
    };
    status_until(&mut b.client().await, |s| s.files_short == 0).await;
    (a_vault, b_vault)
}

/// Waits until the Version in the Catalog in `home` is held by `stores`
/// alone, in any order.
async fn held_by(home: &Path, stores: &[StoreId]) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut held = holders(home).concat();
        held.sort();
        let mut wanted = stores.to_vec();
        wanted.sort();
        if held == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "held by {held:?}, not {wanted:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_copy_kept_in_a_vault_is_released_once_a_store_holds_the_copy_it_stood_for() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    let (a_vault, _) = kept_in_b(&dirs, &a, &b).await;
    let files = b.client().await.files().await.unwrap().files;
    assert!(!files[0].placeholder, "kept: {files:?}");

    // A adds Proton Drive, which can take a Copy: it takes the one B's
    // Vault stood for, and then B's Vault lets its Copy go.
    a.client().await.add_proton_store(FOLDER).await.unwrap();
    let proton = store_of(&a_home, true);
    for home in [&a_home, &dirs.home] {
        held_by(home, &[a_vault, proton]).await;
    }
    assert!(!packs(&dirs.proton()).is_empty());
    met_on(&[&a, &b]).await;
    let files = b.client().await.files().await.unwrap().files;
    assert!(files[0].placeholder, "released: {files:?}");
    // B's Vault forgets it: its disk gets the space back (ADR 0025).
    emptied(&dirs.home.join("vault/packs")).await;

    // Nothing wants it back: no Job, and no Copy kept again.
    tokio::time::sleep(Duration::from_secs(2)).await;
    for home in [&a_home, &dirs.home] {
        assert!(catalog(home).read(Jobs).unwrap().is_empty());
        held_by(home, &[a_vault, proton]).await;
    }
}

/// What a Rule would do is said before it is set, as the Planner then does
/// it, and it is set as it was shown or not at all.
#[tokio::test]
async fn a_rule_is_set_as_what_it_does_was_shown_or_not_at_all() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    let (a_vault, b_vault) = kept_in_b(&dirs, &a, &b).await;
    let rule = |min_copies| Rule {
        min_copies,
        media: 1,
        offsite: 0,
    };
    let mut client = a.client().await;
    status_until(&mut client, |s| s.files_short == 0).await;
    let b_key = client.status().await.unwrap().syncs[0].device.clone();

    // As it is, it does nothing.
    let same = client.rule_effect(rule(2)).await.unwrap();
    assert_eq!(same.instead_of, Some(rule(2)));
    assert_eq!((same.files_short, same.copies_short), (0, 0));
    assert_eq!((&same.let_go, &same.unmeetable), (&Vec::new(), &None));

    // Raised, it needs one more Copy, which no Store can take.
    let more = client.rule_effect(rule(3)).await.unwrap();
    assert_eq!((more.files_short, more.copies_short), (1, 1));
    assert_eq!(more.let_go, []);
    assert_eq!(more.unmeetable.as_ref().unwrap().needs, [Need::Stores(1)]);

    // Lowered, B's Vault lets go of the Copy it kept as a last resort; A
    // keeps its own, as the File is at home there. Either Device says so.
    let less = client.rule_effect(rule(1)).await.unwrap();
    let gone = LetGo {
        device: b_key,
        copies: 1,
    };
    assert_eq!(less.let_go, [gone]);
    assert_eq!((less.files_short, less.copies_short), (0, 0));
    assert_eq!(less.unmeetable, None);
    let on_b = b.client().await.rule_effect(rule(1)).await.unwrap();
    assert_eq!(on_b.let_go, less.let_go);

    // Where a File saved there would have its Copies: in the Vault of the
    // Device asked first, and as many as there are Stores for.
    let vaults = [a_vault, b_vault].map(|s| s.to_string());
    assert_eq!(less.stores, vaults[..1]);
    assert_eq!(on_b.stores, vaults[1..]);
    assert_eq!(
        (&same.stores[..], &more.stores[..]),
        (&vaults[..], &vaults[..])
    );

    // How many Files are short, and how many Copies are let go of, moves by
    // itself while Copies are made, and is no other effect.
    std::fs::write(dirs.watched.join("more.pdf"), noise(1000, 8)).unwrap();
    every_version_has(&dirs.home, 2, 2).await;
    status_until(&mut client, |s| s.files == 2 && s.files_short == 0).await;
    let more_now = client.rule_effect(rule(3)).await.unwrap();
    assert_eq!((more_now.files_short, more_now.copies_short), (2, 2));
    assert_eq!(more_now.seen, more.seen);
    let less_now = client.rule_effect(rule(1)).await.unwrap();
    assert_eq!(less_now.let_go[0].copies, 2);
    assert_eq!(less_now.seen, less.seen);

    let set = async |client: &mut Client, min_copies, seen: &str| {
        let asked = SetRule {
            seen: Some(seen.to_owned()),
            ..rule(min_copies).into()
        };
        match client.set_rule(asked).await {
            Ok(_) => None,
            Err(ClientError::Rpc(e)) => Some(e.reason()),
            Err(e) => panic!("{e}"),
        }
    };
    let changed = Some(Reason::ChangedSince);
    // Not for another Rule than the one shown.
    assert_eq!(set(&mut client, 3, &less_now.seen).await, changed);
    // Nor once another Rule was set, here or elsewhere.
    b.client().await.set_rule(rule(4)).await.unwrap();
    status_until(&mut client, |s| s.rule == Some(rule(4))).await;
    assert_eq!(set(&mut client, 1, &less_now.seen).await, changed);
    let status = client.status().await.unwrap();
    assert_eq!(status.rule, Some(rule(4)), "nothing was set");

    let less = client.rule_effect(rule(1)).await.unwrap();
    assert_ne!(less.seen, less_now.seen);
    assert_eq!(less.instead_of, Some(rule(4)));
    assert_eq!(less.let_go[0].copies, 2);
    assert_eq!(set(&mut client, 1, &less.seen).await, None);
    // As it said: A's own Copies are all that is left.
    let left = async |home: &Path| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while holders(home) != [[a_vault], [a_vault]] {
            assert!(Instant::now() < deadline, "held by {:?}", holders(home));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    left(&a_home).await;
    left(&dirs.home).await;
}

/// Runs `puts`, which leads to a pack put in Proton, and has Proton refuse
/// Catalog Copies from once that pack is there, before its Copy is
/// recorded: the Copy waits for good.
async fn refuse_the_catalog_once_a_pack_is_in(
    dirs: &Dirs,
    puts: impl std::future::Future<Output = ()>,
) {
    std::fs::write(dirs.account.join("hold-after"), b"").unwrap();
    puts.await;
    holds_a_pack(&dirs.proton()).await;
    std::fs::write(dirs.account.join("no-catalog"), b"").unwrap();
    std::fs::remove_file(dirs.account.join("hold-after")).unwrap();
}

/// The Stores holding the Version in the Catalog in `home` whose Copies
/// count, and those whose Copies wait for their Catalog Copy (#197).
fn counted_and_waiting(home: &Path) -> (Vec<StoreId>, Vec<StoreId>) {
    let mut placement = catalog(home).read(Placements).unwrap().remove(0);
    placement.stores.sort();
    (placement.stores, placement.unmapped)
}

#[tokio::test]
async fn a_copy_put_by_a_device_lost_before_its_catalog_copy_counts_for_nothing() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    let (a_vault, b_vault) = kept_in_b(&dirs, &a, &b).await;

    // A adds Proton Drive, which takes the packs of the Copy B's Vault
    // stood for, but not the Catalog Copy that reads them.
    refuse_the_catalog_once_a_pack_is_in(&dirs, async {
        a.client().await.add_proton_store(FOLDER).await.unwrap();
    })
    .await;
    let proton = store_of(&a_home, true);
    let mut vaults = vec![a_vault, b_vault];
    vaults.sort();
    let deadline = Instant::now() + Duration::from_secs(60);
    while counted_and_waiting(&dirs.home) != (vaults.clone(), vec![proton]) {
        assert!(
            Instant::now() < deadline,
            "B never learnt of the Copy: {:?}",
            counted_and_waiting(&dirs.home)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!packs(&dirs.proton()).is_empty());
    // A later change of A's reaches B, so B has planned with the Copy.
    std::fs::write(dirs.watched.join("later.pdf"), noise(1_000, 8)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while catalog(&dirs.home).read(Placements).unwrap().len() < 2 {
        assert!(
            Instant::now() < deadline,
            "B never learnt of the later File"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // A is lost before Proton holds its Catalog Copy: Proton holds packs no
    // other Device can read. The Copy there counts for nothing, so B keeps
    // its own.
    drop(a);
    assert_eq!(counted_and_waiting(&dirs.home), (vaults, vec![proton]));
    let files = b.client().await.files().await.unwrap().files;
    let tax = (files.iter())
        .find(|f| f.path.ends_with("tax.pdf"))
        .unwrap();
    assert!(!tax.placeholder, "released: {files:?}");
    assert!(!packs(&dirs.home.join("vault/packs")).is_empty());
}

#[tokio::test]
async fn copies_another_device_put_in_a_store_count_once_the_device_taking_it_over_reads_them() {
    let dirs = dirs();
    let env = [("FRIDRIVE_COPY_WAIT_MS", "1000")];
    let (a_home, a, b) = two_devices(&dirs, &env).await;
    let (_, b_vault) = kept_in_b(&dirs, &a, &b).await;
    refuse_the_catalog_once_a_pack_is_in(&dirs, async {
        a.client().await.add_proton_store(FOLDER).await.unwrap();
    })
    .await;
    let proton = store_of(&a_home, true);
    let deadline = Instant::now() + Duration::from_secs(60);
    while counted_and_waiting(&dirs.home).1 != vec![proton] {
        assert!(Instant::now() < deadline, "B never learnt of the Copy");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // A is gone for good, its Catalog Copy never in Proton. B removes it
    // and takes Proton over, Copies and all.
    drop(a);
    std::fs::remove_file(dirs.account.join("no-catalog")).unwrap();
    let mut b_client = b.client().await;
    b_client.remove_device(&device_of(&a_home)).await.unwrap();
    b_client.add_proton_store(FOLDER).await.unwrap();
    assert_eq!(store_of(&dirs.home, true), proton);

    // No Catalog Copy in Proton reads A's packs, so the Copy waits; once
    // it waited too long, B puts its own packs there, which its Catalog
    // Copy reads, and the Copy counts.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (counted, waiting) = counted_and_waiting(&dirs.home);
        if counted.contains(&proton) && waiting.is_empty() {
            assert!(counted.contains(&b_vault));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "never counted: {counted:?} {waiting:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_store_refusing_the_catalog_copy_is_left_out_and_the_next_store_takes_the_copy() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    std::fs::write(dirs.account.join("no-catalog"), b"").unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client.add_store(&dirs.disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();

    // Proton comes first, but refuses the Catalog Copy, so a Copy there
    // would not count: the disk takes one that does.
    let disk = store_of(&dirs.home, false);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !counted_and_waiting(&dirs.home).0.contains(&disk) {
        assert!(
            Instant::now() < deadline,
            "the disk never took a Copy: {:?} {}",
            counted_and_waiting(&dirs.home),
            std::fs::read_to_string(dirs.home.join("health.json")).unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    status_until(&mut client, |s| s.files_short == 0).await;
}

#[tokio::test]
async fn a_store_refusing_the_catalog_copy_is_an_alert_and_its_copies_count_once_it_takes_one() {
    let dirs = dirs();
    let env = [("FRIDRIVE_CATALOG_ALERT_MS", "0")];
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    refuse_the_catalog_once_a_pack_is_in(&dirs, async {
        client.add(&dirs.watched).await.unwrap();
    })
    .await;

    // The packs go in, but the Copy does not count: the File is short,
    // and the Store refusing the Catalog is an Alert.
    let deadline = Instant::now() + Duration::from_secs(30);
    while counted_and_waiting(&dirs.home).1.is_empty() {
        assert!(Instant::now() < deadline, "the Copy was never recorded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!packs(&dirs.proton()).is_empty());
    assert_eq!(counted_and_waiting(&dirs.home).0.len(), 1, "the Vault's");
    let status = status_until(&mut client, |s| !s.alerts.is_empty()).await;
    let alert = &status.alerts[0];
    assert_eq!(alert.kind, fridrive_protocol::AlertKind::CatalogCopyFailing);
    assert_eq!(alert.store.as_deref(), Some(proton_of(&status).id.as_str()));
    assert_eq!(proton_of(&status).failing, None, "the Store is there");
    assert_eq!(status.files_short, 1);

    // Once Proton takes it, the Copy counts and the Alert ends.
    std::fs::remove_file(dirs.account.join("no-catalog")).unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let status = status_until(&mut client, |s| s.alerts.is_empty()).await;
    assert_eq!(status.files_short, 0);
    assert!(counted_and_waiting(&dirs.home).1.is_empty());
}

#[tokio::test]
async fn a_copy_recorded_waiting_long_before_the_agent_started_waits_its_time_from_then() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(100_000, 7)).unwrap();
    refuse_the_catalog_once_a_pack_is_in(&dirs, async {
        client.add(&dirs.watched).await.unwrap();
    })
    .await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while counted_and_waiting(&dirs.home).1.is_empty() {
        assert!(Instant::now() < deadline, "the Copy was never recorded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let [first] = &holds_a_pack(&dirs.proton()).await[..] else {
        panic!("one pack in Proton")
    };
    let first = first.clone();
    drop(client);
    drop(agent);

    // Started again once the Copy was recorded longer ago than a Copy
    // waits, as a Catalog built again by the update finds every Copy
    // recorded before: it waits its time from now, so it is not put again
    // before the Keeper's first round lets it count.
    std::fs::remove_file(dirs.account.join("no-catalog")).unwrap();
    // An Agent that never saw it wait, nor Proton refuse, as after the
    // update.
    let _ = std::fs::remove_file(dirs.home.join("waiting-copies.json"));
    let _ = std::fs::remove_file(dirs.home.join("health.json"));
    tokio::time::sleep(Duration::from_millis(5_500)).await;
    let env = [("FRIDRIVE_COPY_WAIT_MS", "5000")];
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    status_until(&mut client, |s| s.files_short == 0).await;
    assert!(counted_and_waiting(&dirs.home).1.is_empty());
    assert_eq!(uploads_of(&dirs, &first), 1, "put again");
}

#[tokio::test]
async fn a_restart_does_not_start_again_the_time_a_copy_waits() {
    let dirs = dirs();
    let env = [("FRIDRIVE_COPY_WAIT_MS", "10000")];
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client.add_store(&dirs.disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    // Proton takes the packs, then cannot be reached before the Catalog
    // Copy: the Copy waits, and the disk is not asked meanwhile.
    std::fs::write(dirs.account.join("then-offline"), b"").unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    holds_a_pack(&dirs.proton()).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while counted_and_waiting(&dirs.home).1.is_empty() {
        assert!(Instant::now() < deadline, "the Copy was never recorded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let waited_from = Instant::now();
    let disk = store_of(&dirs.home, false);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!counted_and_waiting(&dirs.home).0.contains(&disk));
    drop(client);
    drop(agent);

    // Started again, the Copy has waited since before: once its 10 s are
    // up, not 10 s after the start, the disk takes a Copy.
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let started = Instant::now();
    while !counted_and_waiting(&dirs.home).0.contains(&disk) {
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "the disk took no Copy {:?} after the first wait began",
            waited_from.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(agent);
}

/// Every Version recorded in the Catalog in `home` that its Vault reads
/// whole, by id; the Agent there is stopped.
fn readable(home: &Path) -> Vec<fridrive_catalog::VersionId> {
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let vault = fridrive_vault::Vault::open(&home.join("vault"), &key).unwrap();
    let catalog = catalog(home);
    let mut whole = Vec::new();
    for p in catalog.read(Placements).unwrap() {
        let recorded = catalog.read(VersionById(p.version)).unwrap().unwrap();
        let version: fridrive_vault::Version = serde_json::from_slice(&recorded.content).unwrap();
        if vault.read(&version, std::io::sink()).is_ok() {
            whole.push(p.version);
        }
    }
    whole
}

fn rusqlite_seen(home: &Path) -> Vec<Vec<u8>> {
    let db = rusqlite::Connection::open(home.join("folders.sqlite")).unwrap();
    let mut stmt = db.prepare("SELECT file FROM seen").unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[tokio::test]
async fn releasing_a_copy_keeps_the_chunks_a_file_added_beside_it_shares() {
    let dirs = dirs();
    let (_a_home, a, b) = two_devices(&dirs, &[]).await;
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 0,
    };
    let path = dirs.watched.join("tax.pdf");
    // Over a pack, so its packs close of themselves.
    let first = noise(17 * 1024 * 1024, 40);
    let mut a_client = a.client().await;
    a_client.set_rule(rule).await.unwrap();
    std::fs::write(&path, &first).unwrap();
    a_client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    status_until(&mut b.client().await, |s| s.files_short == 0).await;

    // While A is away, the file changes, and B finds it at the same path:
    // a File of its own beside A's, under A's File's key (ADR 0011), so the
    // two share chunks.
    drop(a);
    let mut second = first.clone();
    let end = second.len();
    second[end - 1000..].copy_from_slice(&[0xAA; 1000]);
    std::fs::write(&path, &second).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while catalog(&dirs.home).read(Placements).unwrap().len() < 2 {
        assert!(Instant::now() < deadline, "B never recorded its File");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let beside = catalog(&dirs.home).read(Placements).unwrap()[1].version;

    // One Copy is enough now: A's Vault holds A's File, so B releases the
    // Copy its Vault kept, with no Job of B's open and nothing reading.
    b.client()
        .await
        .set_rule(Rule {
            min_copies: 1,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    let b_vault = {
        let key = std::fs::read(dirs.home.join("keys/device.key")).unwrap();
        let b_device = DeviceKey::from_bytes(&key.try_into().unwrap()).device();
        (catalog(&dirs.home).read(Stores).unwrap().into_iter())
            .find(|s| matches!(s.kind, StoreKind::Vault { device, .. } if device == b_device))
            .unwrap()
            .store
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let placements = catalog(&dirs.home).read(Placements).unwrap();
        let released = (placements.iter())
            .filter(|p| p.version != beside)
            .all(|p| !p.stores.contains(&b_vault));
        if released && placements.len() >= 2 {
            break;
        }
        if Instant::now() >= deadline {
            let seen: Vec<Vec<u8>> = rusqlite_seen(&dirs.home);
            panic!(
                "B never released A's File: {placements:?} vault {b_vault:?} seen {seen:?} jobs {:?}",
                catalog(&dirs.home).read(Jobs).unwrap()
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    drop(b);
    assert!(
        readable(&dirs.home).contains(&beside),
        "B's own File no longer reads back"
    );
}

#[tokio::test]
async fn a_copy_another_device_records_lost_in_a_vault_is_never_forgotten_there() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    // One Copy is enough, A's; B downloads the File too, a Copy of its own
    // that nothing releases.
    let rule = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    a_holds_one_file(&dirs, &a, rule).await;
    every_version_has(&dirs.home, 1, 1).await;
    let got = dirs.home.with_file_name("got.pdf");
    b.client()
        .await
        .get(&dirs.watched.join("tax.pdf"), &got)
        .await
        .unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let [a_vault, b_vault] = holders(&dirs.home)[0][..] else {
        panic!("two Copies")
    };
    let b_packs = dirs.home.join("vault/packs");
    // B's Copy is damaged in place, so B cannot record it again
    // (`held_again` asks it whole): its bytes must still stay, as nothing
    // but B's own release may forget them.
    for (name, mut bytes) in packs(&b_packs) {
        *bytes.last_mut().unwrap() ^= 0xff;
        std::fs::write(b_packs.join(name), bytes).unwrap();
    }
    let before = packs(&b_packs);
    assert!(!before.is_empty());
    let version = catalog(&dirs.home).read(Placements).unwrap()[0].version;

    // A records B's Copy lost, as a recovery taking over B's Stores records
    // every Copy in another Device's Vault lost.
    drop(a);
    {
        let key = std::fs::read(a_home.join("keys/device.key")).unwrap();
        let a_catalog = Catalog::open(
            Db::File(a_home.join("library.sqlite")),
            library_id(&a_home),
            DeviceKey::from_bytes(&key.try_into().unwrap()),
            Arc::new(SystemClock),
        )
        .unwrap();
        (a_catalog.record(
            Origin::User,
            vec![Fact::CopyLost {
                version,
                store: b_vault,
            }],
        ))
        .await
        .unwrap();
    }
    // What A holds now, B is to take in.
    let sent = a_home.with_file_name("a-sent");
    std::fs::create_dir(&sent).unwrap();
    std::fs::copy(a_home.join("library.sqlite"), sent.join("library.sqlite")).unwrap();
    std::fs::create_dir(sent.join("keys")).unwrap();
    std::fs::copy(
        a_home.join("keys/library.key"),
        sent.join("keys/library.key"),
    )
    .unwrap();
    let sent = catalog(&sent).ops_after(&Default::default()).unwrap().0;
    let _a = start(&a_home, &dirs.cli).await;

    // B takes it in (and keeps the Copy again, as the Rule is short), and
    // its Vault keeps every byte: only what B itself lets go of is ever
    // forgotten.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let b_has = catalog(&dirs.home)
            .ops_after(&Default::default())
            .unwrap()
            .0;
        if sent.iter().all(|op| b_has.contains(op)) {
            break;
        }
        assert!(Instant::now() < deadline, "B never took in the loss");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(packs(&b_packs), before);
    assert!(holders(&dirs.home)[0].contains(&a_vault));
}

#[tokio::test]
async fn a_kept_copy_of_a_file_at_home_on_its_device_is_never_released() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    let (a_vault, b_vault) = kept_in_b(&dirs, &a, &b).await;
    // B watches the same folder: the File is at home on B too (ADR 0011),
    // so its Copy there is no last resort (ADR 0017).
    b.client().await.add(&dirs.watched).await.unwrap();
    // So no Rule has B let go of it, as B says; A knows only the most.
    let one = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !(b.client().await.rule_effect(one).await.unwrap().let_go).is_empty() {
        assert!(Instant::now() < deadline, "B would still let go of it");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let on_a = a.client().await.rule_effect(one).await.unwrap();
    assert_eq!(on_a.let_go[0].copies, 1);

    // A still counts B's Copy as kept, so Proton takes a Copy as well; B's
    // stays.
    a.client().await.add_proton_store(FOLDER).await.unwrap();
    let proton = store_of(&a_home, true);
    held_by(&dirs.home, &[a_vault, b_vault, proton]).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    held_by(&dirs.home, &[a_vault, b_vault, proton]).await;
    // A takes it to be let go of as the Rule is, so no other does that.
    let on_a = a.client().await.rule_effect(one).await.unwrap();
    assert_eq!(on_a.let_go, []);
    let files = b.client().await.files().await.unwrap().files;
    assert!(!files[0].placeholder, "at home: {files:?}");
    // Still held, so its chunks stay, and it reads back whole.
    assert!(!packs(&dirs.home.join("vault/packs")).is_empty());
    let got = dirs.home.with_file_name("got.pdf");
    b.client()
        .await
        .get(&dirs.watched.join("tax.pdf"), &got)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&got).unwrap(), noise(100_000, 7));
}

/// After `fri get` on B made B's kept Copy the person's: kept no more on
/// either Device, and once A adds a Store that could take the Copy, B's
/// Copy still counts, the Rule is met, and nothing releases it.
async fn theirs_for_good(dirs: &Dirs, a_home: &Path, a: &RunningAgent, b: &RunningAgent) {
    let [a_vault, b_vault] = holders(&dirs.home)[0][..] else {
        panic!("two Copies")
    };
    assert!(catalog(&dirs.home).read(KeptInVaults).unwrap().is_empty());
    let deadline = Instant::now() + Duration::from_secs(60);
    while !catalog(a_home).read(KeptInVaults).unwrap().is_empty() {
        assert!(Instant::now() < deadline, "A still counts it kept");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    a.client().await.add_proton_store(FOLDER).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    for home in [a_home, &dirs.home] {
        held_by(home, &[a_vault, b_vault]).await;
    }
    let files = b.client().await.files().await.unwrap().files;
    assert!(!files[0].placeholder, "released: {files:?}");
}

#[tokio::test]
async fn a_kept_copy_the_person_gets_is_theirs_and_never_released() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    kept_in_b(&dirs, &a, &b).await;
    assert_eq!(catalog(&dirs.home).read(KeptInVaults).unwrap().len(), 1);

    // `fri get` on B, which already holds the Copy: nothing to download,
    // but the Copy is the person's now, and `fri get` says so.
    let out = dirs.home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    let got = (b.client().await)
        .get(&dirs.watched.join("tax.pdf"), &out.join("tax.pdf"))
        .await
        .unwrap();
    assert_eq!((&got.from, &got.store, got.was_kept), (&None, &None, true));
    assert_eq!(
        std::fs::read(out.join("tax.pdf")).unwrap(),
        noise(100_000, 7)
    );
    theirs_for_good(&dirs, &a_home, &a, &b).await;
}

#[tokio::test]
async fn a_copy_its_job_keeps_while_the_person_gets_it_is_theirs_and_never_released() {
    let dirs = dirs();
    let wait = dirs.home.with_file_name("get-wait");
    let wait_env = wait.to_str().unwrap();
    let (a_home, a, b) = two_devices(&dirs, &[("FRIDRIVE_TEST_GET_WAIT_FILE", wait_env)]).await;
    // One Copy is enough: B learns of A's File and holds none of it.
    let one = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    a_holds_one_file(&dirs, &a, one).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies(&dirs.home) != vec![1] {
        assert!(Instant::now() < deadline, "B never learnt of the Version");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // `fri get` on B finds a Placeholder and waits there, before it
    // downloads.
    std::fs::write(&wait, b"").unwrap();
    let out = dirs.home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    let to = out.join("tax.pdf");
    let mut b_client = b.client().await;
    let (path, to_now) = (dirs.watched.join("tax.pdf"), to.clone());
    let get = tokio::spawn(async move { b_client.get(&path, &to_now).await });
    let waiting = out.join("tax.pdf.waiting");
    while !waiting.exists() {
        assert!(Instant::now() < deadline, "`fri get` never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Meanwhile the Rule asks for two Copies, and B's Job's worker keeps
    // the second in B's Vault, as a last resort.
    let two = Rule {
        min_copies: 2,
        media: 1,
        offsite: 0,
    };
    a.client().await.set_rule(two).await.unwrap();
    while catalog(&dirs.home).read(KeptInVaults).unwrap().is_empty() {
        assert!(Instant::now() < deadline, "B's Vault never kept the Copy");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // `fri get` goes on: the Copy is the person's.
    std::fs::remove_file(&wait).unwrap();
    let got = get.await.unwrap().unwrap();
    assert!(got.was_kept, "{got:?}");
    assert_eq!(std::fs::read(&to).unwrap(), noise(100_000, 7));
    theirs_for_good(&dirs, &a_home, &a, &b).await;
}

#[tokio::test]
async fn a_got_copy_that_was_never_kept_says_nothing_of_older_devices() {
    let dirs = dirs();
    let (_a_home, a, b) = two_devices(&dirs, &[]).await;
    let one = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    a_holds_one_file(&dirs, &a, one).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies(&dirs.home) != vec![1] {
        assert!(Instant::now() < deadline, "B never learnt of the Version");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let out = dirs.home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    let got = (b.client().await)
        .get(&dirs.watched.join("tax.pdf"), &out.join("tax.pdf"))
        .await
        .unwrap();
    assert!(got.from.is_some() && !got.was_kept, "{got:?}");
}

#[tokio::test]
async fn a_vault_with_no_room_says_so_and_the_next_vault_keeps_the_copy_after_a_day() {
    let dirs = dirs();
    // A day is 3 seconds here; B's disk never has room to spare.
    let alert = [("FRIDRIVE_ALERT_MS", "3000")];
    let full = [
        ("FRIDRIVE_ALERT_MS", "3000"),
        ("FRIDRIVE_KEEP_FREE_PERCENT", "100"),
    ];
    // B's Vault is recorded first, then A's, then C's; A joins through B
    // and C through A, so A, which holds the File, syncs with both.
    let b = start_with(&dirs.home, &dirs.cli, &full).await;
    let mut b_client = b.client().await;
    b_client.init().await.unwrap();
    b_client.confirm_phrase().await.unwrap();
    let join = async |through: &RunningAgent, home: &Path, devices: u64| {
        let joining = start_with(home, &dirs.cli, &alert).await;
        let mut client = joining.client().await;
        let ticket = through.client().await.invite().await.unwrap().ticket;
        let code = client.join(&ticket).await.unwrap().code;
        through.client().await.approve(&code, None).await.unwrap();
        client.join_finish().await.unwrap();
        status_until(&mut client, |s| s.devices == devices).await;
        joining
    };
    let (a_home, c_home) = (dirs.home.with_file_name("a"), dirs.home.with_file_name("c"));
    let a = join(&b, &a_home, 2).await;
    let c = join(&a, &c_home, 3).await;
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 0,
    };
    a_holds_one_file(&dirs, &a, rule).await;

    // B, ranked first, cannot make room, and says so on its Vault's line.
    let status = status_until(&mut b_client, |s| {
        (s.stores.iter()).any(|st| matches!(st.kind, StoreEntry::Vault) && st.failing.is_some())
    })
    .await;
    let vault = (status.stores.iter())
        .find(|st| matches!(st.kind, StoreEntry::Vault))
        .unwrap();
    let why = &vault.failing.as_ref().unwrap().why;
    assert!(why.contains("free"), "{why}");
    assert_eq!(vault.failing.as_ref().unwrap().kind, FailingKind::Full);
    // Once its Job has waited a day, C keeps the Copy instead.
    every_version_has(&c_home, 1, 2).await;
    assert!(!packs(&c_home.join("vault/packs")).is_empty());
    let files = c.client().await.files().await.unwrap().files;
    assert!(!files[0].placeholder, "{files:?}");
    assert!(packs(&dirs.home.join("vault/packs")).is_empty());
    met_on(&[&a, &c]).await;
    // B's Job ends once the Rule is met: its Vault no longer shows failing.
    status_until(&mut b_client, |s| {
        (s.stores.iter()).any(|st| matches!(st.kind, StoreEntry::Vault) && st.failing.is_none())
            && s.alerts.is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_vault_keeps_the_copies_it_can_while_the_holder_of_another_stays_out_of_reach() {
    let dirs = dirs();
    // B's Vault is recorded first; C joins through B and A through C, so
    // with direct Links alone B never reaches A. B's clock can be moved on.
    let clock = dirs.home.with_file_name("clock");
    let b = start_with(
        &dirs.home,
        &dirs.cli,
        &[("FRIDRIVE_TEST_CLOCK_FILE", clock.to_str().unwrap())],
    )
    .await;
    let mut b_client = b.client().await;
    b_client.init().await.unwrap();
    b_client.confirm_phrase().await.unwrap();
    let (a_home, c_home) = (dirs.home.with_file_name("a"), dirs.home.with_file_name("c"));
    let c = join(&dirs, &b, &c_home, 2).await;
    let a = join(&dirs, &c, &a_home, 3).await;
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 0,
    };

    // B's Vault is to keep A's File first, which it cannot download.
    a_holds_one_file(&dirs, &a, rule).await;
    let claimed = || {
        let jobs = catalog(&dirs.home).read(Jobs).unwrap();
        jobs.iter()
            .find_map(|j| j.claim.map(|claim| (j.job, claim)))
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let tried = loop {
        if let Some(tried) = claimed() {
            break tried;
        }
        assert!(Instant::now() < deadline, "B never tried its Job");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    // An hour on, B has tried it again many times, without claiming it
    // anew each time: each claim would be a change every Device syncs.
    std::fs::write(&clock, "3600000").unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(claimed(), Some(tried));

    // Then C's File, which it can: that Copy is kept all the same.
    let c_watched = dirs.watched.with_file_name("c-watched");
    std::fs::create_dir(&c_watched).unwrap();
    std::fs::write(c_watched.join("photo.jpg"), noise(50_000, 9)).unwrap();
    c.client().await.add(&c_watched).await.unwrap();
    let b_vault = (catalog(&dirs.home).read(Stores).unwrap().into_iter())
        .find(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .unwrap()
        .store;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !holders(&dirs.home).iter().any(|h| h.contains(&b_vault)) {
        assert!(
            Instant::now() < deadline,
            "B's Vault kept nothing: {:?}",
            holders(&dirs.home)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!packs(&dirs.home.join("vault/packs")).is_empty());
    let files = b_client.files().await.unwrap().files;
    let kept: Vec<_> = (files.iter())
        .filter(|f| !f.placeholder)
        .map(|f| f.path.file_name().unwrap())
        .collect();
    assert_eq!(kept, ["photo.jpg"], "{files:?}");
}

/// Waits until the one Version is held by the first Vault and the second
/// Proton Store, and by nothing else. On a busy computer that Store may
/// take longer than the 3 seconds that count as a day here: the next Vault
/// then keeps a Copy too, and lets it go again. B never hears of that, so
/// the space comes back only with a short `FRIDRIVE_HOLD_MS`.
async fn held_by_a_and_the_second_proton_store(c_home: &Path) {
    let stores = catalog(c_home).read(Stores).unwrap();
    let a_vault = (stores.iter()).find(|s| matches!(s.kind, StoreKind::Vault { .. }));
    let c_proton = (stores.iter())
        .filter(|s| matches!(s.kind, StoreKind::Proton { .. }))
        .nth(1);
    held_by(c_home, &[a_vault.unwrap().store, c_proton.unwrap().store]).await;
    emptied(&c_home.join("vault/packs")).await;
}

#[tokio::test]
async fn a_device_ranked_first_that_stays_away_is_passed_over_once_its_time_is_up() {
    let dirs = dirs();
    // Away for over 3 seconds counts as away for a day.
    let alert = [("FRIDRIVE_ALERT_MS", "3000"), ("FRIDRIVE_HOLD_MS", "1000")];
    let a_home = dirs.home.with_file_name("a");
    let a = start_with(&a_home, &dirs.cli, &alert).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let join = async |through: &RunningAgent, home: &Path, devices: u64| {
        let joining = start_with(home, &dirs.cli, &alert).await;
        let mut client = joining.client().await;
        let ticket = through.client().await.invite().await.unwrap().ticket;
        let code = client.join(&ticket).await.unwrap().code;
        through.client().await.approve(&code, None).await.unwrap();
        client.join_finish().await.unwrap();
        status_until(&mut client, |s| s.devices == devices).await;
        joining
    };
    // C joins through A and B through C, so C syncs with both itself: with
    // direct Links alone, B and A never meet.
    let c_home = dirs.home.with_file_name("c");
    let c = join(&a, &c_home, 2).await;
    let b = join(&c, &dirs.home, 3).await;
    // B's offsite Store is added first, C's second, once C knows of B's.
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(catalog(&c_home).read(Stores).unwrap().iter())
        .any(|s| matches!(s.kind, StoreKind::Proton { .. }))
    {
        assert!(Instant::now() < deadline, "C never learnt of B's Store");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    c.client()
        .await
        .add_proton_store("/my-files/FriDrive-C")
        .await
        .unwrap();
    let mut c_client = c.client().await;
    status_until(&mut c_client, |s| {
        s.stores
            .iter()
            .filter(|st| matches!(st.kind, StoreEntry::Proton { .. }))
            .count()
            == 2
            && s.syncs.len() == 2
            && s.syncs.iter().all(|d| d.last_sync_ms.is_some())
    })
    .await;

    // B goes away just as A records a File: C, ranked after B, waits.
    drop(b);
    a_holds_one_file(
        &dirs,
        &a,
        Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        },
    )
    .await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while copies(&c_home) != vec![1] {
        assert!(Instant::now() < deadline, "C never learnt of the Version");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(copies(&c_home), vec![1], "C waits for B at first");

    // Once B has been away long enough, with nothing else changing, C
    // passes it over and puts the Copy in its own Store.
    every_version_has(&c_home, 1, 2).await;
    held_by_a_and_the_second_proton_store(&c_home).await;
    status_until(&mut c_client, |s| s.versions == 1 && s.files_short == 0).await;
}

#[tokio::test]
async fn a_device_ranked_first_that_goes_away_is_passed_over_by_one_that_only_hears_of_it_through_a_third()
 {
    let dirs = dirs();
    // Away for over 3 seconds counts as away for a day.
    let alert = [("FRIDRIVE_ALERT_MS", "3000"), ("FRIDRIVE_HOLD_MS", "1000")];
    let a_home = dirs.home.with_file_name("a");
    let a = start_with(&a_home, &dirs.cli, &alert).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let join = async |home: &Path, devices: u64| {
        let joining = start_with(home, &dirs.cli, &alert).await;
        let mut client = joining.client().await;
        let ticket = a.client().await.invite().await.unwrap().ticket;
        let code = client.join(&ticket).await.unwrap().code;
        a.client().await.approve(&code, None).await.unwrap();
        client.join_finish().await.unwrap();
        status_until(&mut client, |s| s.devices == devices).await;
        joining
    };
    // B and C both join through A and only ever sync with A: neither
    // learns where the other is, so they never sync with each other.
    let b = join(&dirs.home, 2).await;
    let c_home = dirs.home.with_file_name("c");
    let c = join(&c_home, 3).await;
    // B's offsite Store is added first, C's second, once C knows of B's.
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(catalog(&c_home).read(Stores).unwrap().iter())
        .any(|s| matches!(s.kind, StoreKind::Proton { .. }))
    {
        assert!(Instant::now() < deadline, "C never learnt of B's Store");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    c.client()
        .await
        .add_proton_store("/my-files/FriDrive-C")
        .await
        .unwrap();
    let mut c_client = c.client().await;
    status_until(&mut c_client, |s| {
        (s.stores.iter())
            .filter(|st| matches!(st.kind, StoreEntry::Proton { .. }))
            .count()
            == 2
            && s.syncs.iter().filter(|d| d.last_sync_ms.is_some()).count() == 1
    })
    .await;

    // B goes away for good before A records a File. C never synced with
    // B, yet once C has heard of no change by B for a day, it passes B
    // over and puts the Copy in its own Store.
    drop(b);
    a_holds_one_file(
        &dirs,
        &a,
        Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        },
    )
    .await;
    every_version_has(&c_home, 1, 2).await;
    held_by_a_and_the_second_proton_store(&c_home).await;
    status_until(&mut c_client, |s| s.versions == 1 && s.files_short == 0).await;
}

#[tokio::test]
async fn a_store_ranked_first_unplugged_for_good_hands_its_copy_to_the_next_after_a_day() {
    let dirs = dirs();
    // Waiting over 3 seconds counts as waiting a day on C, which hands
    // over; B, which only has to keep its Job waiting, asks its disk often
    // whether it could take a pack.
    let alert = [("FRIDRIVE_ALERT_MS", "3000")];
    let b_env = [("FRIDRIVE_REACH_MS", "100")];
    let (_, a, b) = two_devices(&dirs, &b_env).await;
    let c_home = dirs.home.with_file_name("c");
    let c = start_with(&c_home, &dirs.cli, &alert).await;
    let mut c_client = c.client().await;
    let ticket = a.client().await.invite().await.unwrap().ticket;
    let code = c_client.join(&ticket).await.unwrap().code;
    a.client().await.approve(&code, None).await.unwrap();
    c_client.join_finish().await.unwrap();
    status_until(&mut c_client, |s| s.devices == 3).await;
    // B's disk is added first, C's Proton Store second, once C knows of it.
    b.client().await.add_store(&dirs.disk, true).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(catalog(&c_home).read(Stores).unwrap().iter())
        .any(|s| matches!(s.kind, StoreKind::LocalDisk { .. }))
    {
        assert!(Instant::now() < deadline, "C never learnt of B's disk");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    c_client.add_proton_store(FOLDER).await.unwrap();

    // B stays online, but its disk is unplugged for good, and B knows it.
    std::fs::rename(&dirs.disk, dirs.disk.with_file_name("unplugged")).unwrap();
    std::fs::create_dir(&dirs.disk).unwrap();
    status_until(&mut b.client().await, |s| {
        s.stores
            .iter()
            .any(|st| matches!(st.kind, StoreEntry::LocalDisk { .. }) && st.failing.is_some())
    })
    .await;
    a_holds_one_file(
        &dirs,
        &a,
        Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        },
    )
    .await;

    // Once B's Job into its disk has waited a day, C's Store takes the
    // Copy, and the Rule is met on every Device.
    every_version_has(&c_home, 1, 2).await;
    let held = &holders(&c_home)[0];
    assert!(held.contains(&store_of(&c_home, true)), "{held:?}");
    assert!(packs(&dirs.disk).is_empty());
    met_on(&[&a, &b, &c]).await;
}

/// The contents of the one Version the Library holds, read as a new Device
/// recovering from the Store in `dir` alone would: the Catalog and the
/// pack maps from the Catalog Copies there, the chunks from its packs, and
/// nothing else but the Library key. `None` until the Store holds all that
/// takes.
async fn read_back(dir: &Path, key: &[u8; 32], library: LibraryId) -> Option<Vec<u8>> {
    let marker = LocalDisk::id_in(dir).ok()??;
    let store = LocalDisk::open(dir.to_owned(), &marker);
    let found = catalog_copies(&store, key).ok()?;
    let catalog = Catalog::open(
        Db::Memory,
        library,
        DeviceKey::from_bytes(&[42; 32]),
        Arc::new(SystemClock),
    )
    .unwrap();
    let mut maps = Vec::new();
    for copy in found.copies {
        let ops = OpBatch::from_bytes(&copy.catalog).unwrap();
        let approvals = (ops.founders(library).into_iter())
            .map(|device| Fact::DeviceApproved { device })
            .collect();
        catalog.record(Origin::User, approvals).await.unwrap();
        catalog.merge(ops).await.unwrap();
        maps.push(copy.map);
    }
    let [placement] = &catalog.read(Placements).unwrap()[..] else {
        return None;
    };
    let recorded = catalog.read(VersionById(placement.version)).unwrap()?;
    let version: fridrive_vault::Version = serde_json::from_slice(&recorded.content).unwrap();
    let mut out = Vec::new();
    fridrive_vault::read_packed(
        key,
        &version,
        &maps,
        |name| {
            let name = PackName::new(name).map_err(|e| e.to_string())?;
            store.get(&name).map_err(|e| e.to_string())
        },
        &mut out,
    )
    .ok()?;
    Some(out)
}

#[tokio::test]
async fn the_offsite_store_alone_gives_back_a_version_another_device_passed_through() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    held_by_a_alone(&dirs, &a).await;
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    emptied(&dirs.home.join("vault/transit")).await;

    // Every Device is lost; Proton Drive's folder, downloaded, holds B's
    // Catalog Copy, whose map places the Version in B's transit pack.
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let library = library_id(&a_home);
    drop(a);
    let deadline = Instant::now() + Duration::from_secs(60);
    let read = loop {
        if let Some(read) = read_back(&dirs.proton(), &key, library).await {
            break read;
        }
        assert!(
            Instant::now() < deadline,
            "Proton never gave the Version back"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    drop(b);
    assert_eq!(read, noise(100_000, 7));
}

/// A and B, the Version only A's Vault holds put in B's Proton Store
/// through B's transit packs, B checking Proton every 300 ms. Returns A's
/// home, A, B, and the name of the transit pack in Proton.
async fn passed_through(dirs: &Dirs) -> (PathBuf, RunningAgent, RunningAgent, String) {
    let (a_home, a, b) = two_devices(dirs, &[("FRIDRIVE_PROTON_CHECK_MS", "300")]).await;
    held_by_a_alone(dirs, &a).await;
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    emptied(&dirs.home.join("vault/transit")).await;
    let [(name, _)] = &packs(&dirs.proton())[..] else {
        panic!("one transit pack in Proton")
    };
    (a_home, a, b, name.clone())
}

#[tokio::test]
async fn a_transit_pack_gone_from_the_store_is_found_and_its_version_fetched_again() {
    let dirs = dirs();
    let (a_home, a, b, first) = passed_through(&dirs).await;

    // A sleeps, so the Version cannot be fetched again meanwhile.
    drop(a);
    std::fs::remove_file(dirs.proton().join(&first)).unwrap();
    every_version_has(&dirs.home, 1, 1).await;

    // Once A wakes, it is fetched into a new transit pack and put again.
    let _a = start(&a_home, &dirs.cli).await;
    every_version_has(&dirs.home, 1, 2).await;
    let now = packs(&dirs.proton());
    assert_eq!(now.len(), 1, "{now:?}");
    assert_ne!(now[0].0, first, "a new transit pack");
    emptied(&dirs.home.join("vault/transit")).await;
    status_until(&mut b.client().await, |s| s.files_short == 0).await;
}

/// The names of the packs in the fake account's trash, where Proton keeps
/// what FriDrive deletes.
fn trashed(dirs: &Dirs) -> Vec<String> {
    std::fs::read_dir(dirs.account.join("trash"))
        .map(|dir| {
            dir.map(|e| e.unwrap().file_name().to_str().unwrap().to_owned())
                .filter(|name| !name.starts_with("catalog-"))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_transit_pack_damaged_in_place_is_kept_in_the_store_and_its_version_fetched_again() {
    let dirs = dirs();
    let (a_home, a, b, first) = passed_through(&dirs).await;

    // A sleeps; the pack is damaged in Proton, its length kept.
    drop(a);
    let path = dirs.proton().join(&first);
    let mut damaged = std::fs::read(&path).unwrap();
    for byte in &mut damaged[100..200] {
        *byte ^= 0xff;
    }
    std::fs::write(&path, &damaged).unwrap();
    every_version_has(&dirs.home, 1, 1).await;

    // Fetched again into a new transit pack once A wakes; the damaged one
    // stays as it is, as this Device has no whole copy of it.
    let _a = start(&a_home, &dirs.cli).await;
    every_version_has(&dirs.home, 1, 2).await;
    status_until(&mut b.client().await, |s| s.files_short == 0).await;
    // Several checks later, the Rule is still met by the new pack alone.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(copies(&dirs.home), vec![2]);
    let now = packs(&dirs.proton());
    assert_eq!(now.len(), 2, "{now:?}");
    assert!(now.contains(&(first.clone(), damaged)), "{now:?}");
    assert!(trashed(&dirs).is_empty(), "{:?}", trashed(&dirs));
    emptied(&dirs.home.join("vault/transit")).await;
}

/// How many uploads to Proton carried the pack `name`.
fn uploads_of(dirs: &Dirs, name: &str) -> usize {
    std::fs::read_to_string(dirs.account.join("calls"))
        .unwrap()
        .lines()
        .filter(|call| call.starts_with("filesystem upload") && call.contains(name))
        .count()
}

/// Waits until `dir` holds a pack, and returns their names.
async fn holds_a_pack(dir: &Path) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let now: Vec<String> = packs(dir).into_iter().map(|(name, _)| name).collect();
        if !now.is_empty() {
            return now;
        }
        assert!(Instant::now() < deadline, "{} holds no pack", dir.display());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn killed_after_the_put_the_copy_is_recorded_on_restart_without_fetching_or_putting_again() {
    let dirs = dirs();
    let (_a_home, a, b) = two_devices(&dirs, &[]).await;
    held_by_a_alone(&dirs, &a).await;

    // B is killed once the transit pack is in Proton, before the Copy is
    // recorded; A sleeps from then on, so nothing can be fetched again.
    std::fs::write(dirs.account.join("hold-after"), b"").unwrap();
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    let [name] = &holds_a_pack(&dirs.proton()).await[..] else {
        panic!("one transit pack in Proton")
    };
    let name = name.clone();
    drop(b);
    drop(a);
    std::fs::remove_file(dirs.account.join("hold-after")).unwrap();
    assert_eq!(copies(&dirs.home), vec![1]);
    assert_eq!(packs(&dirs.home.join("vault/transit")).len(), 1);

    let b = start(&dirs.home, &dirs.cli).await;
    assert!(packs(&dirs.home.join("vault/transit")).is_empty());
    every_version_has(&dirs.home, 1, 2).await;
    assert_eq!(catalog(&dirs.home).read(Jobs).unwrap(), vec![]);
    let held: Vec<String> = packs(&dirs.proton()).into_iter().map(|(n, _)| n).collect();
    assert_eq!(held, vec![name.clone()]);
    assert_eq!(uploads_of(&dirs, &name), 1);
    assert!(packs(&dirs.home.join("vault/transit")).is_empty());
    status_until(&mut b.client().await, |s| s.files_short == 0).await;
}

#[tokio::test]
async fn killed_before_the_put_the_version_is_fetched_again_on_restart_and_put() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    b.client().await.add_proton_store(FOLDER).await.unwrap();

    // B is killed once the Version is being written into a transit pack,
    // before its put. Killed before the pack was committed, its number was
    // never recorded, given out or put, so the fetch again may take it.
    dirs.hold();
    held_by_a_alone(&dirs, &a).await;
    holds_a_pack(&dirs.home.join("vault/transit")).await;
    drop(b);
    dirs.release();
    assert!(packs(&dirs.proton()).is_empty());

    let b = start(&dirs.home, &dirs.cli).await;
    every_version_has(&dirs.home, 1, 2).await;
    emptied(&dirs.home.join("vault/transit")).await;
    let put: Vec<String> = packs(&dirs.proton()).into_iter().map(|(n, _)| n).collect();
    assert_eq!(put.len(), 1, "{put:?}");
    assert_eq!(uploads_of(&dirs, &put[0]), 1, "put once");
    assert!(
        std::fs::read_dir(dirs.home.join("vault/transit"))
            .unwrap()
            .next()
            .is_none(),
        "nothing is left in the transit folder"
    );
    status_until(&mut b.client().await, |s| s.files_short == 0).await;

    // The pack put is whole: Proton alone gives the Version back.
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let library = library_id(&a_home);
    let deadline = Instant::now() + Duration::from_secs(60);
    let read = loop {
        if let Some(read) = read_back(&dirs.proton(), &key, library).await {
            break read;
        }
        assert!(
            Instant::now() < deadline,
            "Proton never gave the Version back"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(read, noise(100_000, 7));
}

/// A Copy in a removed Device's Proton Store counts for nothing, but a
/// Device whose CLI reads the folder still gets the Version from it.
#[tokio::test]
async fn a_version_only_a_removed_devices_proton_store_holds_is_still_got_from_it() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    held_by_a_alone(&dirs, &a).await;
    a.client().await.add_proton_store(FOLDER).await.unwrap();
    status_until(&mut b.client().await, |s| s.files_short == 0).await;
    drop(a);
    let mut client = b.client().await;
    client.remove_device(&device_of(&a_home)).await.unwrap();
    let now = client.status().await.unwrap();
    let unreached = now.unreached.as_ref().unwrap();
    assert_eq!(
        (now.files_short, unreached.versions, unreached.gone),
        (0, 1, 0)
    );
    assert_eq!(unreached.stores[0].store, proton_of(&now).id);
    assert_eq!(proton_of(&now).copies_unreached, 1);
    let to = dirs.home.with_file_name("got.pdf");
    let got = client.get(&dirs.watched.join("tax.pdf"), &to).await;
    assert_eq!(got.unwrap().store, Some(FOLDER.into()));
    assert_eq!(std::fs::read(&to).unwrap(), noise(100_000, 7));
}

/// Added on this Device, the Proton Store has what it holds in reach again.
#[tokio::test]
async fn a_removed_devices_proton_store_brings_back_what_was_out_of_reach_once_added() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    held_by_a_alone(&dirs, &a).await;
    a.client().await.add_proton_store(FOLDER).await.unwrap();
    status_until(&mut b.client().await, |s| s.files_short == 0).await;
    drop(a);
    let mut client = b.client().await;
    client.remove_device(&device_of(&a_home)).await.unwrap();
    assert!(client.status().await.unwrap().unreached.is_some());
    client.add_proton_store(FOLDER).await.unwrap();
    assert_eq!(client.status().await.unwrap().unreached, None);
    let to = dirs.home.with_file_name("got.pdf");
    (client.get(&dirs.watched.join("tax.pdf"), &to).await).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), noise(100_000, 7));
}

#[tokio::test]
async fn a_transit_pack_holding_a_copy_is_checked_after_the_version_is_got_into_the_vault() {
    let dirs = dirs();
    let (_a_home, _a, b, first) = passed_through(&dirs).await;

    // `fri get` on B puts the Version in B's own packs too; Proton's Copy
    // still rests on the transit pack alone.
    let out = dirs.home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    b.client()
        .await
        .get(&dirs.watched.join("tax.pdf"), &out.join("tax.pdf"))
        .await
        .unwrap();
    every_version_has(&dirs.home, 1, 3).await;
    assert_eq!(packs(&dirs.proton()).len(), 1);

    // Damaged in place, length kept: found, kept, and the Copy put again
    // from B's own pack.
    let path = dirs.proton().join(&first);
    let mut damaged = std::fs::read(&path).unwrap();
    for byte in &mut damaged[100..200] {
        *byte ^= 0xff;
    }
    std::fs::write(&path, &damaged).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while packs(&dirs.proton()).len() < 2 {
        assert!(
            Instant::now() < deadline,
            "the damaged transit pack was never found"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    every_version_has(&dirs.home, 1, 3).await;
    let now = packs(&dirs.proton());
    assert!(now.contains(&(first.clone(), damaged)), "{now:?}");
    assert!(trashed(&dirs).is_empty(), "{:?}", trashed(&dirs));
    status_until(&mut b.client().await, |s| s.files_short == 0).await;
}

/// The names in `dir`, Catalog Copies and the marker too.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Every file in `dir`, by name, with its contents.
fn contents(dir: &Path) -> Vec<(String, Vec<u8>)> {
    (names(dir).into_iter())
        .map(|name| {
            let bytes = std::fs::read(dir.join(&name)).unwrap();
            (name, bytes)
        })
        .collect()
}

/// How many Copies each Version has, as the Catalog Copies in `dir` record
/// them.
async fn copies_in(dir: &Path, key: &[u8; 32], library: LibraryId) -> Vec<usize> {
    let Some(marker) = LocalDisk::id_in(dir).unwrap() else {
        return Vec::new();
    };
    let found = catalog_copies(&LocalDisk::open(dir.to_owned(), &marker), key).unwrap();
    let catalog = Catalog::open(
        Db::Memory,
        library,
        DeviceKey::from_bytes(&[42; 32]),
        Arc::new(SystemClock),
    )
    .unwrap();
    for copy in found.copies {
        let ops = OpBatch::from_bytes(&copy.catalog).unwrap();
        let approvals = (ops.founders(library).into_iter())
            .map(|device| Fact::DeviceApproved { device })
            .collect();
        catalog.record(Origin::User, approvals).await.unwrap();
        catalog.merge(ops).await.unwrap();
    }
    let placements = catalog.read(Placements).unwrap();
    placements.iter().map(|p| p.stores.len()).collect()
}

fn rpc_error(error: ClientError) -> RpcError {
    match error {
        ClientError::Rpc(error) => error,
        other => panic!("expected an RPC error, got {other}"),
    }
}

#[tokio::test]
async fn a_new_device_recovers_from_the_offsite_store_alone_and_gets_a_version_passed_through() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    held_by_a_alone(&dirs, &a).await;
    b.client().await.add_proton_store(FOLDER).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    emptied(&dirs.home.join("vault/transit")).await;
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let library = library_id(&a_home);
    // A second Version, passed through the same way.
    let tax = dirs.watched.join("tax.pdf");
    std::fs::write(&tax, noise(80_000, 9)).unwrap();
    every_version_has(&dirs.home, 2, 2).await;
    emptied(&dirs.home.join("vault/transit")).await;
    let history = b.client().await.versions(&tax).await.unwrap();
    assert_eq!(history.versions.len(), 2);
    // Once B's Catalog Copy there records both Copies in Proton.
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library).await != [2, 2] {
        assert!(Instant::now() < deadline, "B's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Every Device is lost: only Proton Drive is left, and the phrase.
    drop(a);
    drop(b);
    std::fs::remove_dir_all(&a_home).unwrap();
    std::fs::remove_dir_all(&dirs.home).unwrap();
    std::fs::remove_dir_all(&dirs.watched).unwrap();
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let before = names(&dirs.proton());
    let held = contents(&dirs.proton());

    // A new Device, signed in to the same Proton account. A wrong phrase,
    // or a folder that is no Store, fails and changes nothing.
    let new_home = dirs.home.with_file_name("new");
    let agent = start(&new_home, &dirs.cli).await;
    let mut client = agent.client().await;
    let mut mistyped = phrase.clone();
    mistyped[23] = if phrase[23] == "zoo" { "zone" } else { "zoo" }.into();
    let another: Vec<String> = bip39::Mnemonic::from_entropy(&[9; 32])
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let wrong = [
        (mistyped, FOLDER),
        (another, FOLDER),
        (phrase.clone(), "/my-files/Elsewhere"),
    ];
    for (words, folder) in wrong {
        let error = client
            .recover_from(&words, &[], &[folder.to_owned()])
            .await
            .unwrap_err();
        let error = rpc_error(error);
        assert_eq!(error.code, RpcError::RECOVER_FAILED, "{}", error.message);
        assert!(
            error.message.contains("nothing was changed"),
            "{}",
            error.message
        );
    }
    assert!(!new_home.join("keys").exists());
    assert!(!new_home.join("library.sqlite").exists());
    assert_eq!(contents(&dirs.proton()), held);

    // Given a downloaded copy of the folder first, as well as the folder:
    // the Store is still reached in Proton Drive, not at the copy.
    let downloaded = dirs.home.with_file_name("downloaded");
    std::fs::create_dir(&downloaded).unwrap();
    for (name, bytes) in &held {
        std::fs::write(downloaded.join(name), bytes).unwrap();
    }
    // The copy alone recovers, on another Device, but does not reach the
    // Store, and says so.
    let other = start(&dirs.home.with_file_name("other"), &dirs.cli).await;
    let alone = other
        .client()
        .await
        .recover_from(&phrase, std::slice::from_ref(&downloaded), &[])
        .await
        .unwrap();
    assert_eq!((alone.files, alone.versions), (1, 2));
    assert!(alone.takeover.is_none());
    let [warning] = &alone.warnings[..] else {
        panic!("{:?}", alone.warnings)
    };
    assert!(
        warning.contains("records as a folder in Proton Drive"),
        "{warning}"
    );
    assert!(!warning.contains("--proton"), "{warning}");
    // Said as data: the place given, and what the Store is instead.
    let [left_out] = &alone.left_out[..] else {
        panic!("{:?}", alone.left_out)
    };
    assert_eq!(left_out.kind, LeftOutKind::OtherKind);
    assert_eq!(
        left_out.place,
        Some(StoreEntry::LocalDisk {
            path: downloaded.clone()
        })
    );
    assert_eq!(
        left_out.instead,
        Some(StoreEntry::Proton {
            folder: FOLDER.to_owned()
        })
    );
    assert!(left_out.store.is_some(), "{left_out:?}");
    drop(other);
    let recovered = client
        .recover_from(
            &phrase,
            std::slice::from_ref(&downloaded),
            &[FOLDER.to_owned()],
        )
        .await
        .unwrap();
    assert_eq!((recovered.files, recovered.versions), (1, 2));
    let [warning] = &recovered.warnings[..] else {
        panic!("{:?}", recovered.warnings)
    };
    assert_eq!(
        *warning,
        format!(
            "{} is the same Store as /my-files/FriDrive in Proton Drive, which this \
             Device reaches it at; its Catalog Copies were read too",
            downloaded.display()
        )
    );
    let [left_out] = &recovered.left_out[..] else {
        panic!("{:?}", recovered.left_out)
    };
    assert_eq!(left_out.kind, LeftOutKind::SameStore);
    assert_eq!(
        left_out.instead,
        Some(StoreEntry::Proton {
            folder: FOLDER.to_owned()
        })
    );
    // The lost Device's Store is not taken over yet: it waits for a code.
    let takeover = recovered.takeover.clone().expect("a takeover waiting");
    assert_eq!(takeover.code.len(), 7, "{}", takeover.code);
    let [store] = &takeover.stores[..] else {
        panic!("{:?}", takeover.stores)
    };
    assert!(store.starts_with("/my-files/FriDrive in Proton Drive, which Device "));
    // As data too: the Store, its folder and the Device that reached it.
    let [waiting] = &takeover.waiting[..] else {
        panic!("{:?}", takeover.waiting)
    };
    assert_eq!(waiting.place, proton_folder());
    assert_eq!(Some(&waiting.store), left_out.store.as_ref());
    assert!(
        waiting
            .device
            .as_ref()
            .is_some_and(|d| store.contains(&d[..8])),
        "{waiting:?}"
    );
    let files = client.files().await.unwrap().files;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, tax);
    assert!(files[0].placeholder);
    assert_eq!(client.versions(&tax).await.unwrap(), history);

    // Meanwhile it reads the Store: the Version B only passed through
    // comes back byte for byte.
    let out = dirs.home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    let to = out.join("tax.pdf");
    let got = client.get(&tax, &to).await.unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), noise(80_000, 9));
    assert!(got.store.is_some(), "{got:?}");

    // But it neither reaches the Store nor writes to it, and says so.
    let status = client.status().await.unwrap();
    assert!(proton_of(&status).device.is_some(), "{status:#?}");
    assert_eq!(status.takeover.as_ref(), Some(&takeover));
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(contents(&dirs.proton()), held);

    // A wrong code changes nothing. Typed back here, as when no other
    // Device runs, the code takes the Store over.
    let wrong = if takeover.code == "000-000" {
        "000-001"
    } else {
        "000-000"
    };
    let error = rpc_error(client.approve(wrong, None).await.unwrap_err());
    assert_eq!(error.code, RpcError::NOT_FOUND, "{}", error.message);
    assert!(client.status().await.unwrap().takeover.is_some());
    let approved = client
        .approve(&takeover.code.replace('-', ""), None)
        .await
        .unwrap();
    assert_eq!(approved.taken_over, takeover.stores);
    assert_eq!(approved.taken_over_stores, takeover.waiting);
    let status = client.status().await.unwrap();
    assert_eq!(status.takeover, None);
    assert_eq!(proton_of(&status).device, None, "{status:#?}");
    // Confirmed once, the code takes nothing more, and says so.
    let error = rpc_error(client.approve(&takeover.code, None).await.unwrap_err());
    assert_eq!(error.code, RpcError::JOIN_FAILED, "{}", error.message);
    assert!(
        error.message.contains("already typed back"),
        "{}",
        error.message
    );

    // This Device keeps its own Catalog Copy there from now on.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !(names(&dirs.proton()).iter()).any(|n| n.starts_with("catalog-") && !before.contains(n))
    {
        assert!(Instant::now() < deadline, "no Catalog Copy of this Device");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `FOLDER`, as a Store.
fn proton_folder() -> StoreEntry {
    StoreEntry::Proton {
        folder: FOLDER.to_owned(),
    }
}

/// This Device's key, as `devices` lists it.
async fn this_device(client: &mut Client) -> String {
    let devices = client.devices().await.unwrap().devices;
    devices.into_iter().find(|d| d.this).unwrap().device
}

/// The Proton Store in `folder`, as `status` lists it.
fn proton_at<'a>(status: &'a Status, folder: &str) -> &'a StoreStatus {
    status
        .stores
        .iter()
        .find(|s| matches!(&s.kind, StoreEntry::Proton { folder: f } if f == folder))
        .expect("that Proton Store")
}

#[tokio::test]
async fn a_device_still_running_approves_a_recovered_one_which_then_takes_only_its_stores_over() {
    const OTHER_FOLDER: &str = "/my-files/Other";
    let dirs = dirs();
    // A keeps a File in its Vault and its Proton Store; B, also running,
    // has a Proton Store of its own.
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    let mut a_client = a.client().await;
    a_client.add_proton_store(FOLDER).await.unwrap();
    b.client()
        .await
        .add_proton_store(OTHER_FOLDER)
        .await
        .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(50_000, 3)).unwrap();
    a_client.add(&dirs.watched).await.unwrap();
    every_version_has(&a_home, 1, 2).await;
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let library = library_id(&a_home);
    let other_folder = dirs.account.join("drive/my-files/Other");
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library).await != [2]
        || !(other_folder.exists()
            && (names(&other_folder).iter()).any(|n| n.starts_with("catalog-")))
    {
        assert!(Instant::now() < deadline, "the Catalog Copies never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let held = holders(&a_home);
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();

    // A and B still run, yet the Library is recovered on a new Device.
    let hold = dirs.account.join("hold-join-finish");
    let r_env = [(
        "FRIDRIVE_TEST_JOIN_FINISH_WAIT_FILE",
        hold.to_str().unwrap(),
    )];
    let r = start_with(&dirs.home.with_file_name("recovered"), &dirs.cli, &r_env).await;
    let mut r_client = r.client().await;
    let recovered = r_client
        .recover_from(&phrase, &[], &[FOLDER.to_owned(), OTHER_FOLDER.to_owned()])
        .await
        .unwrap();
    let takeover = recovered.takeover.expect("a takeover waiting");
    assert_eq!(takeover.stores.len(), 2, "{:?}", takeover.stores);
    let r_id = this_device(&mut r_client).await;

    // A ticket from a Device of another Library is refused.
    let other = start(&dirs.home.with_file_name("other"), &dirs.cli).await;
    let mut other_client = other.client().await;
    other_client.init().await.unwrap();
    let ticket = other_client.invite().await.unwrap().ticket;
    let error = rpc_error(r_client.join(&ticket).await.unwrap_err());
    assert_eq!(error.code, RpcError::JOIN_FAILED, "{}", error.message);
    assert!(
        error.message.contains("not a Device of this Library"),
        "{}",
        error.message
    );

    // Through A's ticket, R asks A to approve it with the takeover code.
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = r_client.join(&ticket).await.unwrap();
    assert_eq!(asked.code, takeover.code);
    assert!(asked.recovered);
    // R lists its request as a takeover waiting, and A lists it with
    // the Store approving it gives up.
    let status = r_client.status().await.unwrap();
    let [out] = &status.joins_out[..] else {
        panic!("{:?}", status.joins_out)
    };
    assert_eq!(out.state, fridrive_protocol::JoinState::TakeoverWaiting);
    assert!(out.recovered);
    assert_eq!(out.code, takeover.code);
    let asking = a_client.status().await.unwrap().joins_asked;
    let [asking] = &asking[..] else {
        panic!("{asking:?}")
    };
    assert_eq!(
        (asking.device.as_str(), asking.code.as_str()),
        (r_id.as_str(), takeover.code.as_str())
    );
    assert!(asking.recovered);
    let [gives_up] = &asking.gives_up[..] else {
        panic!("{:?}", asking.gives_up)
    };
    assert_eq!(gives_up.place, proton_folder());
    let wrong = if takeover.code == "000-000" {
        "000-001"
    } else {
        "000-000"
    };
    let error = rpc_error(a_client.approve(wrong, None).await.unwrap_err());
    assert_eq!(error.code, RpcError::NOT_FOUND, "{}", error.message);
    assert!(r_client.status().await.unwrap().takeover.is_some());
    // R waits for the approval as an operation, which no cancel stops: A
    // gives up its Stores as it approves, before R hears of it. A cancel
    // says so even before the call itself runs (#195).
    std::fs::write(&hold, b"").unwrap();
    let operation = r_client
        .start(
            fridrive_protocol::method::JOIN_FINISH,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
    assert!(!r_client.cancel(&operation).await.unwrap());
    std::fs::remove_file(&hold).unwrap();
    // A says which of its Stores it gives up.
    let approved = a_client.approve(&takeover.code, None).await.unwrap();
    assert_eq!(approved.device, r_id);
    assert_eq!(approved.gives_up, ["/my-files/FriDrive in Proton Drive"]);
    let [gives_up] = &approved.gives_up_stores[..] else {
        panic!("{:?}", approved.gives_up_stores)
    };
    assert_eq!(
        (&gives_up.place, &gives_up.device),
        (&proton_folder(), &None)
    );
    r_client
        .wait::<serde_json::Value>(&operation, |_, _, _| {})
        .await
        .unwrap();
    let status = r_client.status().await.unwrap();
    assert_eq!(status.joins_out.len(), 1, "{:?}", status.joins_out);
    assert_eq!(
        status.joins_out[0].state,
        fridrive_protocol::JoinState::Approved
    );

    // R reaches A's Store now, and A learns so and stops reaching it. B's
    // Store still waits: A's approval says nothing of B.
    let status = r_client.status().await.unwrap();
    assert_eq!(proton_at(&status, FOLDER).device, None, "{status:#?}");
    assert!(proton_at(&status, OTHER_FOLDER).device.is_some());
    let waiting = status.takeover.expect("B's Store still waiting");
    let [left] = &waiting.stores[..] else {
        panic!("{:?}", waiting.stores)
    };
    assert!(
        left.starts_with("/my-files/Other in Proton Drive"),
        "{left}"
    );
    status_until(&mut a_client, |s| {
        s.devices == 3 && proton_at(s, FOLDER).device.as_deref() == Some(r_id.as_str())
    })
    .await;
    // A's Vault still counts its Copy: R counted no Vault lost.
    assert_eq!(holders(&a_home), held);

    // Typed back on R, the code takes the rest over, and counts lost the
    // Vaults of the Devices that did not approve R, never A's.
    let typed = r_client.approve(&waiting.code, None).await.unwrap();
    assert_eq!(typed.taken_over, waiting.stores);
    let status = r_client.status().await.unwrap();
    assert_eq!(status.takeover, None);
    assert_eq!(proton_at(&status, OTHER_FOLDER).device, None);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(holders(&a_home), held);
}

#[tokio::test]
async fn a_second_join_never_drops_a_takeover_the_device_asked_approved_already() {
    let dirs = dirs();
    // A runs with its Proton Store, into which it passes C's File; C is
    // lost.
    let (a_home, a, c) = two_devices(&dirs, &[]).await;
    let mut a_client = a.client().await;
    a_client.add_proton_store(FOLDER).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(50_000, 8)).unwrap();
    c.client().await.add(&dirs.watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&a_home)).await != [2] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop(c);
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    // R never hears A's word that it approved it, and its Links can be cut,
    // so it learns of the approval only once a sync goes through.
    let r_home = dirs.home.with_file_name("recovered");
    let cut = dirs.home.with_file_name("r-links-cut");
    let r = start_with(
        &r_home,
        &dirs.cli,
        &[
            ("FRIDRIVE_TEST_JOIN_CUT", "lose_in"),
            ("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap()),
        ],
    )
    .await;
    let mut r_client = r.client().await;
    let takeover = (r_client.recover_from(&phrase, &[], &[FOLDER.to_owned()]))
        .await
        .unwrap()
        .takeover
        .expect("a takeover waiting");
    let ticket = a_client.invite().await.unwrap().ticket;
    assert!(r_client.join(&ticket).await.unwrap().recovered);
    std::fs::write(&cut, b"").unwrap();

    // A approves R and gives up its Store before R has heard of it.
    let approved = a_client.approve(&takeover.code, None).await.unwrap();
    assert_eq!(approved.gives_up_stores.len(), 1);
    // R asks again meanwhile. Asked again, A would refuse a second
    // request while the first still waits there, so R says so itself.
    let ticket = a_client.invite().await.unwrap().ticket;
    let error = rpc_error(r_client.join(&ticket).await.unwrap_err());
    assert_eq!(error.code, RpcError::JOIN_FAILED, "{}", error.message);
    assert_eq!(error.reason(), Reason::AlreadyAsked, "{}", error.message);
    assert_eq!(
        error.next_step(),
        Some(&Next::Approve {
            code: takeover.code.clone()
        })
    );
    // The first wait is still listed as running.
    let status = r_client.status().await.unwrap();
    let [out] = &status.joins_out[..] else {
        panic!("{:?}", status.joins_out)
    };
    assert_eq!(out.state, fridrive_protocol::JoinState::TakeoverWaiting);

    // The first wait ran on, and is still the request out: once a sync
    // tells R it was approved, R takes A's Store over, so some Device
    // still reaches it.
    let operation = r_client
        .start(
            fridrive_protocol::method::JOIN_FINISH,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
    std::fs::remove_file(&cut).unwrap();
    r_client
        .wait::<serde_json::Value>(&operation, |_, _, _| {})
        .await
        .unwrap();
    let status = status_until(&mut r_client, |s| proton_at(s, FOLDER).device.is_none()).await;
    let waiting = status.takeover.expect("C still unconfirmed");
    assert!(waiting.stores.is_empty(), "{:?}", waiting.stores);
}

#[tokio::test]
async fn a_lost_devices_vault_counts_until_the_code_is_typed_even_once_every_store_was_approved() {
    let dirs = dirs();
    // C keeps a File in its Vault; A passes it into A's Proton Store.
    let (a_home, a, c) = two_devices(&dirs, &[]).await;
    let mut a_client = a.client().await;
    a_client.add_proton_store(FOLDER).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(50_000, 5)).unwrap();
    c.client().await.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&a_home)).await != [2] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let c_id = this_device(&mut c.client().await).await;
    // C is lost; A still runs.
    drop(c);
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let r_home = dirs.home.with_file_name("recovered");
    let r = start(&r_home, &dirs.cli).await;
    let mut r_client = r.client().await;
    let takeover = (r_client.recover_from(&phrase, &[], &[FOLDER.to_owned()]))
        .await
        .unwrap()
        .takeover
        .expect("a takeover waiting");
    // Until the code is typed, C's Vault Copy still counts, and says so.
    assert_eq!(holders(&r_home)[0].len(), 2);
    assert_eq!(takeover.devices.len(), 2, "{:?}", takeover.devices);

    // A approves R and gives up its Store: no Store waits any more, but
    // C was never confirmed lost, so the code still waits for that.
    let ticket = a_client.invite().await.unwrap().ticket;
    r_client.join(&ticket).await.unwrap();
    a_client.approve(&takeover.code, None).await.unwrap();
    r_client.join_finish().await.unwrap();
    let status = r_client.status().await.unwrap();
    let waiting = status.takeover.expect("C's Vault still waits for the code");
    assert!(waiting.stores.is_empty(), "{:?}", waiting.stores);
    assert_eq!(waiting.devices, std::slice::from_ref(&c_id));
    assert_eq!(holders(&r_home)[0].len(), 2);

    // Typed back, C's Vault Copy is counted lost; A's Store's stays.
    let typed = r_client.approve(&waiting.code, None).await.unwrap();
    assert!(typed.confirmed);
    assert!(typed.taken_over.is_empty());
    assert_eq!(r_client.status().await.unwrap().takeover, None);
    assert_eq!(holders(&r_home)[0].len(), 1);
}

#[tokio::test]
async fn a_device_joined_since_recovery_is_never_taken_as_lost_and_one_removed_ends_the_wait() {
    let dirs = dirs();
    // A runs with its Proton Store; C is lost.
    let (a_home, a, c) = two_devices(&dirs, &[]).await;
    let mut a_client = a.client().await;
    a_client.add_proton_store(FOLDER).await.unwrap();
    let c_id = this_device(&mut c.client().await).await;
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    // C's File passes into A's Store, so A's Catalog Copy there holds C.
    std::fs::write(dirs.watched.join("tax.pdf"), noise(50_000, 6)).unwrap();
    c.client().await.add(&dirs.watched).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&a_home)).await != [2] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop(c);
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let r = start(&dirs.home.with_file_name("recovered"), &dirs.cli).await;
    let mut r_client = r.client().await;
    let takeover = (r_client.recover_from(&phrase, &[], &[FOLDER.to_owned()]))
        .await
        .unwrap()
        .takeover
        .expect("a takeover waiting");

    // D joins through A after the recovery, and A approves R.
    let d = start(&dirs.home.with_file_name("d"), &dirs.cli).await;
    let mut d_client = d.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = d_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    d_client.join_finish().await.unwrap();
    let ticket = a_client.invite().await.unwrap().ticket;
    r_client.join(&ticket).await.unwrap();
    a_client.approve(&takeover.code, None).await.unwrap();
    r_client.join_finish().await.unwrap();

    // R learns of D, yet takes only C as lost: D joined since.
    let status = status_until(&mut r_client, |s| s.devices == 4).await;
    let waiting = status.takeover.expect("C still unconfirmed");
    assert_eq!(waiting.devices, std::slice::from_ref(&c_id));

    // C removed, its Vault is counted lost by the removal: nothing is left
    // waiting, so the takeover ends without the code.
    r_client.remove_device(&c_id).await.unwrap();
    assert_eq!(r_client.status().await.unwrap().takeover, None);
}

/// A and B still run, B keeping a File in its Vault that A passed into
/// A's Proton Store, when the Library is recovered on R and the code typed
/// back there: R takes A's Store over and counts B's Vault lost.
struct TypedBack {
    a_home: PathBuf,
    a: RunningAgent,
    b: RunningAgent,
    r_home: PathBuf,
    r: RunningAgent,
    takeover: Takeover,
    r_id: String,
    /// The Stores holding the Version before the recovery, sorted.
    held: Vec<Vec<StoreId>>,
}

/// The Stores holding each Version, as the Catalog in `home` records
/// them, each sorted.
fn sorted_holders(home: &Path) -> Vec<Vec<StoreId>> {
    let mut held = holders(home);
    held.iter_mut().for_each(|stores| stores.sort());
    held
}

async fn typed_back_while_two_run(dirs: &Dirs) -> TypedBack {
    let (a_home, a, b) = two_devices(dirs, &[]).await;
    a.client().await.add_proton_store(FOLDER).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(50_000, 8)).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, 1, 2).await;
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&a_home)).await != [2] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let held = sorted_holders(&a_home);
    assert_eq!(held[0].len(), 2, "{held:?}");
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let r_home = dirs.home.with_file_name("recovered");
    let r = start(&r_home, &dirs.cli).await;
    let mut r_client = r.client().await;
    let takeover = (r_client.recover_from(&phrase, &[], &[FOLDER.to_owned()]))
        .await
        .unwrap()
        .takeover
        .expect("a takeover waiting");
    let r_id = this_device(&mut r_client).await;
    let typed = r_client.approve(&takeover.code, None).await.unwrap();
    assert!(typed.confirmed);
    assert_eq!(r_client.status().await.unwrap().takeover, None);
    assert_eq!(holders(&r_home)[0].len(), 1);
    TypedBack {
        a_home,
        a,
        b,
        r_home,
        r,
        takeover,
        r_id,
        held,
    }
}

/// A approves R with the code, a wrong one refused, and learns R reaches
/// its Store.
async fn a_approves_r(t: &TypedBack) {
    let (mut a_client, mut r_client) = (t.a.client().await, t.r.client().await);
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = r_client.join(&ticket).await.unwrap();
    assert!(asked.recovered);
    assert_eq!(asked.code, t.takeover.code);
    let wrong = if t.takeover.code == "000-000" {
        "000-001"
    } else {
        "000-000"
    };
    let error = rpc_error(a_client.approve(wrong, None).await.unwrap_err());
    assert_eq!(error.code, RpcError::NOT_FOUND, "{}", error.message);
    let approved = a_client.approve(&t.takeover.code, None).await.unwrap();
    assert_eq!(approved.device, t.r_id);
    assert_eq!(approved.gives_up, ["/my-files/FriDrive in Proton Drive"]);
    r_client.join_finish().await.unwrap();
    status_until(&mut a_client, |s| {
        s.devices == 3 && proton_at(s, FOLDER).device.as_deref() == Some(t.r_id.as_str())
    })
    .await;
}

#[tokio::test]
async fn a_running_device_approves_a_recovered_one_after_its_code_was_typed_and_no_vault_stays_lost()
 {
    let dirs = dirs();
    let t = typed_back_while_two_run(&dirs).await;
    let (mut a_client, mut r_client) = (t.a.client().await, t.r.client().await);
    // Typed again, the code says so rather than look for a join.
    let error = rpc_error(r_client.approve(&t.takeover.code, None).await.unwrap_err());
    assert_eq!(error.code, RpcError::JOIN_FAILED, "{}", error.message);
    assert!(
        error.message.contains("already typed back"),
        "{}",
        error.message
    );

    // A approves R all the same, with the same code and the same checks.
    a_approves_r(&t).await;

    // B, which takes in R's changes through A's approval, records its
    // Vault's Copy again: it counts on every Device.
    let homes = [&t.a_home, &dirs.home, &t.r_home];
    let deadline = Instant::now() + Duration::from_secs(60);
    while homes.iter().any(|home| sorted_holders(home) != t.held) {
        assert!(
            Instant::now() < deadline,
            "B's Vault Copy still counted lost: {:?}",
            sorted_holders(&t.r_home)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // B approves R too; with every Device it took as lost approved, R has
    // nothing left to ask with.
    let mut b_client = t.b.client().await;
    let ticket = b_client.invite().await.unwrap().ticket;
    assert!(r_client.join(&ticket).await.unwrap().recovered);
    let approved = b_client.approve(&t.takeover.code, None).await.unwrap();
    assert!(approved.gives_up.is_empty(), "{:?}", approved.gives_up);
    r_client.join_finish().await.unwrap();
    let ticket = a_client.invite().await.unwrap().ticket;
    let error = rpc_error(r_client.join(&ticket).await.unwrap_err());
    assert_eq!(error.code, RpcError::LIBRARY_EXISTS, "{}", error.message);

    // B removed later, its Vault is counted lost by the removal, and B,
    // stopped or never told, records nothing back.
    let b_id = this_device(&mut b_client).await;
    r_client.remove_device(&b_id).await.unwrap();
    assert_eq!(holders(&t.r_home)[0].len(), 1);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(holders(&t.r_home)[0].len(), 1);
    assert_eq!(holders(&t.a_home)[0].len(), 1);
}

#[tokio::test]
async fn a_vault_copy_counted_lost_is_not_recorded_again_once_its_packs_are_damaged() {
    let dirs = dirs();
    let t = typed_back_while_two_run(&dirs).await;
    // B's packs are damaged; its Vault's index still lists every chunk.
    for entry in std::fs::read_dir(dirs.home.join("vault/packs")).unwrap() {
        let path = entry.unwrap().path();
        let len = std::fs::metadata(&path).unwrap().len();
        std::fs::write(&path, vec![0; len as usize]).unwrap();
    }
    a_approves_r(&t).await;
    // B takes in R's changes, and leaves its Copy lost.
    let deadline = Instant::now() + Duration::from_secs(60);
    while holders(&dirs.home)[0].len() != 1 {
        assert!(Instant::now() < deadline, "B never took in R's changes");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    for home in [&t.a_home, &dirs.home, &t.r_home] {
        assert_eq!(holders(home)[0].len(), 1, "{}", home.display());
    }
}

#[tokio::test]
async fn a_recovered_device_rolled_back_after_its_code_was_typed_joins_again_in_its_place() {
    let dirs = dirs();
    let t = typed_back_while_two_run(&dirs).await;
    // A approves R; B never does, so R keeps its typed-back takeover.
    a_approves_r(&t).await;
    let TypedBack {
        a,
        a_home,
        r,
        r_home,
        r_id,
        ..
    } = t;
    let backup = r_home.with_file_name("backup");
    drop(r);
    copy(&r_home, &backup);

    // R goes on after the backup, then its Catalog is restored from it.
    let r = start(&r_home, &dirs.cli).await;
    let rule = Rule {
        min_copies: 3,
        media: 1,
        offsite: 0,
    };
    r.client().await.set_rule(rule).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while catalog(&a_home)
        .read(LibraryRule)
        .unwrap()
        .map(|r| r.min_copies)
        != Some(3)
    {
        assert!(Instant::now() < deadline, "A never took R's Rule");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop(r);
    restore_catalog(&backup, &r_home);
    let r = start(&r_home, &dirs.cli).await;
    let mut r_client = r.client().await;
    status_until(&mut r_client, |s| s.stopped.is_some()).await;
    // Even a takeover it cannot read is not said: it only joins again.
    std::fs::write(r_home.join("takeover"), TORN).unwrap();
    let status = r_client.status().await.unwrap();
    assert!(status.why_incomplete.is_empty(), "{status:#?}");

    // It joins again in its own place, not with the takeover's code.
    let ticket = a.client().await.invite().await.unwrap().ticket;
    let asked = r_client.join(&ticket).await.unwrap();
    assert!(!asked.recovered);
    assert_eq!(asked.replaces.as_deref(), Some(r_id.as_str()));
}

/// Copies the Agent's folder `from`, stopped, to `to`, as a backup would.
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (path, kind) = (entry.path(), entry.file_type().unwrap());
        let into = to.join(entry.file_name());
        if kind.is_dir() {
            copy(&path, &into);
        } else if kind.is_file() {
            std::fs::copy(&path, &into).unwrap();
        }
    }
}

/// Puts back the Catalog of the backup `from` in the Agent's folder `home`.
fn restore_catalog(from: &Path, home: &Path) {
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
        let _ = std::fs::remove_file(home.join(name));
        if from.join(name).exists() {
            std::fs::copy(from.join(name), home.join(name)).unwrap();
        }
    }
}

/// A, alone with its Proton Store, holding A's File under `rule`, is lost,
/// and its Library is recovered from that Store on a new Device R.
/// Returns R, its home, the takeover and A's key.
async fn recovered_from_lost_a(
    dirs: &Dirs,
    rule: Rule,
) -> (RunningAgent, PathBuf, Takeover, String) {
    let a = start(&dirs.home, &dirs.cli).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    a_client.add_proton_store(FOLDER).await.unwrap();
    a_holds_one_file(dirs, &a, rule).await;
    let key: [u8; 32] = std::fs::read(dirs.home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&dirs.home)).await != [2] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let a_id = this_device(&mut a_client).await;
    drop(a);
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let r_home = dirs.home.with_file_name("recovered");
    let r = start(&r_home, &dirs.cli).await;
    let takeover = (r.client().await)
        .recover_from(&phrase, &[], &[FOLDER.to_owned()])
        .await
        .unwrap()
        .takeover
        .expect("a takeover waiting");
    (r, r_home, takeover, a_id)
}

/// One Copy in A's Vault and one in Proton Drive.
const TWO_COPIES: Rule = Rule {
    min_copies: 2,
    media: 1,
    offsite: 0,
};

#[tokio::test]
async fn a_waiting_store_retired_meanwhile_is_never_taken_over() {
    let dirs = dirs();
    let (r, r_home, takeover, _) = recovered_from_lost_a(&dirs, TWO_COPIES).await;
    let mut r_client = r.client().await;
    // The Store is retired while it waits (ADR 0024).
    r_client.remove_store(FOLDER, true).await.unwrap();
    let status = r_client.status().await.unwrap();
    let waiting = status.takeover.expect("A still unconfirmed");
    assert!(waiting.stores.is_empty(), "{:?}", waiting.stores);
    // The code typed back takes nothing over, and reaches no retired Store.
    let typed = r_client.approve(&takeover.code, None).await.unwrap();
    assert!(typed.confirmed);
    assert!(typed.taken_over.is_empty(), "{:?}", typed.taken_over);
    let status = r_client.status().await.unwrap();
    assert_eq!(status.takeover, None);
    assert!(
        !(status.stores.iter()).any(|s| matches!(s.kind, StoreEntry::Proton { .. })),
        "{status:#?}"
    );
    assert!(
        !(catalog(&r_home).read(Stores).unwrap().iter())
            .any(|s| matches!(s.kind, StoreKind::Proton { .. }))
    );
}

#[tokio::test]
async fn adding_a_waiting_store_is_refused_until_its_device_is_removed_then_takes_it_over() {
    let dirs = dirs();
    let (r, _, _, a_id) = recovered_from_lost_a(&dirs, TWO_COPIES).await;
    let mut r_client = r.client().await;
    // A is current: adding its place does not get round the code.
    let error = rpc_error(r_client.add_proton_store(FOLDER).await.unwrap_err());
    assert!(
        error.message.contains("already a Store"),
        "{}",
        error.message
    );
    assert!(r_client.status().await.unwrap().takeover.is_some());
    // Removed, A is gone for good, which is the code's question answered:
    // adding the place takes the Store over (#127), and nothing waits.
    r_client.remove_device(&a_id).await.unwrap();
    r_client.add_proton_store(FOLDER).await.unwrap();
    let status = r_client.status().await.unwrap();
    assert_eq!(proton_of(&status).device, None, "{status:#?}");
    assert_eq!(status.takeover, None);
}

#[tokio::test]
async fn a_recovered_device_releases_no_kept_copy_while_its_takeover_waits() {
    let dirs = dirs();
    let (r, r_home, takeover, _) = recovered_from_lost_a(&dirs, TWO_COPIES).await;
    let mut r_client = r.client().await;
    let held = holders(&r_home)[0].clone();
    // Three Copies: no Store can take the third, so R's Vault keeps it.
    r_client
        .set_rule(Rule {
            min_copies: 3,
            ..TWO_COPIES
        })
        .await
        .unwrap();
    every_version_has(&r_home, 1, 3).await;
    // Two again: A's Vault and the waiting Store would meet it without the
    // Copy R keeps, but both may be gone, so R keeps it.
    r_client.set_rule(TWO_COPIES).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(holders(&r_home)[0].len(), 3);

    // Confirmed, A's Vault is counted lost, and R's Copy is needed.
    r_client.approve(&takeover.code, None).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let proton = store_of(&r_home, true);
    assert!(held.contains(&proton));
    assert_eq!(holders(&r_home)[0].len(), 2);
    assert!(holders(&r_home)[0].contains(&proton));
    // One Copy is enough now: R's kept Copy is released.
    r_client
        .set_rule(Rule {
            min_copies: 1,
            ..TWO_COPIES
        })
        .await
        .unwrap();
    held_by(&r_home, &[proton]).await;
}

/// What the Copies left would be is told as if the code were typed back: the
/// Vault of a Device taken as lost may be gone, so its Copy is no reason to
/// give up the only one that is there for sure (#390).
#[tokio::test]
async fn a_store_is_not_retired_for_a_copy_in_a_vault_that_waits_for_the_code() {
    let dirs = dirs();
    let (r, r_home, _, _) = recovered_from_lost_a(&dirs, TWO_COPIES).await;
    let mut r_client = r.client().await;
    let proton = store_of(&r_home, true);
    assert_eq!(holders(&r_home)[0].len(), 2, "A's Vault still counts");
    // Nor is it while nothing tells which Devices were taken as lost.
    for torn in [false, true] {
        if torn {
            std::fs::write(r_home.join("takeover"), TORN).unwrap();
        }
        let of = CostOf::Store(proton.to_string());
        let cost = r_client.cost(&of).await.unwrap();
        assert_eq!((cost.copies, cost.versions_lost), (1, 1), "torn: {torn}");
        let error = rpc_error(r_client.remove_store(FOLDER, false).await.unwrap_err());
        assert_eq!(error.reason(), Reason::OnlyCopies);
        assert!(holders(&r_home)[0].contains(&proton));
    }
}

/// So it is for a Device removed, until the Device whose Vault holds the
/// other Copy approves this one, and so shows that it runs (#390).
#[tokio::test]
async fn a_device_removed_leaves_no_copy_in_a_vault_that_waits_for_the_code() {
    let dirs = dirs();
    let (a, c, r_home, r, _) = recovered_while_two_run(&dirs).await;
    let (mut c_client, mut r_client) = (c.client().await, r.client().await);
    let a_id = this_device(&mut a.client().await).await;
    let c_vault = vault_of(&r_home, &this_device(&mut c_client).await);
    assert_eq!(sorted_holders(&r_home)[0].len(), 2);
    assert!(holders(&r_home)[0].contains(&c_vault));
    // A's Store holds the one Copy, C's Vault the other.
    let of = CostOf::Device(a_id);
    let cost = r_client.cost(&of).await.unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (1, 0));
    assert_eq!((cost.versions_unreached, cost.files_unreached), (1, 1));

    let ticket = c_client.invite().await.unwrap().ticket;
    let code = r_client.join(&ticket).await.unwrap().code;
    c_client.approve(&code, None).await.unwrap();
    r_client.join_finish().await.unwrap();
    assert!(r_client.status().await.unwrap().takeover.is_some());
    let cost = r_client.cost(&of).await.unwrap();
    assert_eq!((cost.versions_lost, cost.versions_unreached), (0, 0));
}

/// R, recovered from the Proton Store alone, of a Library whose lost Device A
/// kept its one File in its Vault, on its disk and there. A's home and disk
/// are those of `dirs`.
struct Recovered {
    agent: RunningAgent,
    home: PathBuf,
    /// The takeover's.
    code: String,
    proton: StoreId,
}

impl Recovered {
    /// How many Copies retiring the Proton Store costs, and how many Versions
    /// their last.
    async fn cost(&self) -> (u64, u64) {
        let of = CostOf::Store(self.proton.to_string());
        let cost = self.agent.client().await.cost(&of).await.unwrap();
        (cost.copies, cost.versions_lost)
    }

    async fn typed_back(&self) {
        let mut client = self.agent.client().await;
        let approved = client.approve(&self.code, None).await.unwrap();
        assert!(approved.confirmed);
        assert_eq!(client.status().await.unwrap().takeover, None);
    }
}

async fn recovered_beside_a_lost_disk(dirs: &Dirs, env: &[(&str, &str)]) -> Recovered {
    let a = start(&dirs.home, &dirs.cli).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    a_client.add_store(&dirs.disk, true).await.unwrap();
    a_client.add_proton_store(FOLDER).await.unwrap();
    let three = Rule {
        min_copies: 3,
        ..TWO_COPIES
    };
    a_holds_one_file(dirs, &a, three).await;
    let key: [u8; 32] = std::fs::read(dirs.home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&dirs.home)).await != [3] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop(a);
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let home = dirs.home.with_file_name("recovered");
    let agent = start_with(&home, &dirs.cli, env).await;
    let from = [FOLDER.to_owned()];
    let mut client = agent.client().await;
    let recovered = client.recover_from(&phrase, &[], &from).await.unwrap();
    Recovered {
        code: recovered.takeover.unwrap().code,
        proton: store_of(&home, true),
        agent,
        home,
    }
}

/// Nor do Copies on a disk of the lost Device count, that no recovery was given
/// and no running Device may reach, whether the code was typed back or not.
/// Told so, the person may retire the Store all the same (#390).
#[tokio::test]
async fn a_store_is_not_retired_for_a_copy_on_a_lost_devices_disk() {
    let dirs = dirs();
    let r = recovered_beside_a_lost_disk(&dirs, &[]).await;
    let mut client = r.agent.client().await;
    // The Store the takeover brings here is counted on for the disk; the disk
    // is not for that Store.
    let disk = CostOf::Store(store_of(&r.home, false).to_string());
    let cost = client.cost(&disk).await.unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (1, 0));
    assert_eq!(r.cost().await, (1, 1));
    let error = rpc_error(client.remove_store(FOLDER, false).await.unwrap_err());
    assert_eq!(error.reason(), Reason::OnlyCopies);

    r.typed_back().await;
    let cost = client.cost(&disk).await.unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (1, 0));
    assert_eq!(r.cost().await, (1, 1));
    let error = rpc_error(client.remove_store(FOLDER, false).await.unwrap_err());
    assert_eq!(error.reason(), Reason::OnlyCopies);
    let removed = client.remove_store(FOLDER, true).await.unwrap();
    assert_eq!((removed.copies_lost, removed.versions_lost), (1, 1));
}

/// That ends once the lost Device, running after all, approves this one with
/// the code typed back (#390).
#[tokio::test]
async fn a_lost_devices_disk_counts_again_once_it_approves_after_the_code() {
    let dirs = dirs();
    let r = recovered_beside_a_lost_disk(&dirs, &[]).await;
    r.typed_back().await;
    let a = start(&dirs.home, &dirs.cli).await;
    let mut a_client = a.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let mut client = r.agent.client().await;
    let code = client.join(&ticket).await.unwrap().code;
    assert_eq!(r.cost().await, (1, 1));
    a_client.approve(&code, None).await.unwrap();
    client.join_finish().await.unwrap();
    assert_eq!(r.cost().await, (1, 0));
    let removed = client.remove_store(FOLDER, false).await.unwrap();
    assert_eq!((removed.copies_lost, removed.versions_lost), (1, 0));
}

/// Nor does a Copy kept here as a last resort go for one on that disk, until the
/// lost Device, running after all, approves this one (#406).
#[tokio::test]
async fn a_kept_copy_is_not_released_for_one_on_a_lost_devices_disk_after_the_code() {
    let dirs = dirs();
    let r = recovered_beside_a_lost_disk(&dirs, &[]).await;
    let mut client = r.agent.client().await;
    let rule = |min_copies| Rule {
        min_copies,
        ..TWO_COPIES
    };
    // No Store can take the fourth, so R's Vault keeps it.
    client.set_rule(rule(4)).await.unwrap();
    every_version_has(&r.home, 1, 4).await;
    r.typed_back().await;
    client.remove_store(FOLDER, false).await.unwrap();
    let r_vault = vault_of(&r.home, &this_device(&mut client).await);
    let lost_disk = store_of(&r.home, false);
    held_by(&r.home, &[lost_disk, r_vault]).await;

    client.set_rule(rule(1)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    held_by(&r.home, &[lost_disk, r_vault]).await;

    let a = start(&dirs.home, &dirs.cli).await;
    let mut a_client = a.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    client.join_finish().await.unwrap();
    until("R's Copy is released", || {
        !holders(&r.home)[0].contains(&r_vault)
    })
    .await;
}

/// B runs, and syncs with R through A's approval, but has not approved R
/// itself: R's Vault keeps its last-resort Copy rather than count on B's, and
/// lets it go once B approves R too (#406).
#[tokio::test]
async fn a_copy_kept_for_a_device_that_runs_but_has_not_approved_goes_once_it_does() {
    let dirs = dirs();
    let t = typed_back_while_two_run(&dirs).await;
    a_approves_r(&t).await;
    let (mut b_client, mut r_client) = (t.b.client().await, t.r.client().await);
    let rule = |min_copies| Rule {
        min_copies,
        ..TWO_COPIES
    };
    let vault = vault_of(&t.r_home, &t.r_id);
    let b_vault = vault_of(&t.r_home, &this_device(&mut b_client).await);
    r_client.set_rule(rule(4)).await.unwrap();
    every_version_has(&t.r_home, 1, 4).await;
    r_client.remove_store(FOLDER, false).await.unwrap();
    r_client.set_rule(rule(1)).await.unwrap();
    // A's Vault lets its Copy go for B's; R's does not.
    for home in [&t.a_home, &dirs.home, &t.r_home] {
        held_by(home, &[b_vault, vault]).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    held_by(&t.r_home, &[b_vault, vault]).await;

    let ticket = b_client.invite().await.unwrap().ticket;
    assert!(r_client.join(&ticket).await.unwrap().recovered);
    b_client.approve(&t.takeover.code, None).await.unwrap();
    r_client.join_finish().await.unwrap();
    for home in [&t.a_home, &dirs.home, &t.r_home] {
        held_by(home, &[b_vault]).await;
    }
}

/// B lets go of a Copy it kept as a last resort, and holds it for S, asleep,
/// not having heard that R, recovered, took its Vault as lost before. Once it
/// hears, the Copy is let go still, not the person's, and B's Vault forgets it
/// in the end (#406).
#[tokio::test]
async fn a_copy_let_go_before_a_recovery_is_heard_of_stays_let_go() {
    let dirs = dirs();
    let (a_home, a, b) = two_devices(&dirs, &[]).await;
    let mut a_client = a.client().await;
    let s = join(&dirs, &a, &dirs.home.with_file_name("s"), 3).await;
    status_until(&mut b.client().await, |s| s.devices == 3).await;
    drop(s);
    a_client.add_proton_store(FOLDER).await.unwrap();
    let rule = |min_copies| Rule {
        min_copies,
        ..TWO_COPIES
    };
    a_client.set_rule(rule(3)).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), noise(50_000, 8)).unwrap();
    a_client.add(&dirs.watched).await.unwrap();
    every_version_has(&a_home, 1, 3).await;
    let b_vault = vault_of(&a_home, &this_device(&mut b.client().await).await);
    assert!(holders(&a_home)[0].contains(&b_vault));
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&a_home)).await != [3] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let r_home = dirs.home.with_file_name("recovered");
    let r = start(&r_home, &dirs.cli).await;
    let mut r_client = r.client().await;
    let takeover = (r_client.recover_from(&phrase, &[], &[FOLDER.to_owned()]))
        .await
        .unwrap()
        .takeover
        .unwrap();
    let typed = r_client.approve(&takeover.code, None).await.unwrap();
    assert!(typed.confirmed);

    a_client.set_rule(rule(2)).await.unwrap();
    until("B lets its Copy go", || {
        !holders(&dirs.home)[0].contains(&b_vault)
    })
    .await;
    let ticket = a_client.invite().await.unwrap().ticket;
    assert!(r_client.join(&ticket).await.unwrap().recovered);
    a_client.approve(&takeover.code, None).await.unwrap();
    r_client.join_finish().await.unwrap();
    status_until(&mut b.client().await, |s| s.devices == 4).await;
    let held = || {
        let list = std::fs::read(dirs.home.join("let-go.json")).unwrap();
        serde_json::from_slice::<Vec<[u8; 16]>>(&list)
            .unwrap()
            .len()
    };
    // Hearing that A's Copy is taken as lost too before A records it again, B
    // records its own again meanwhile: it lets that go once A has.
    let let_go = || !holders(&dirs.home)[0].contains(&b_vault);
    let mut since = Instant::now();
    let deadline = since + Duration::from_secs(60);
    while since.elapsed() < Duration::from_secs(5) {
        if !let_go() {
            since = Instant::now();
        }
        assert!(Instant::now() < deadline, "B's Copy is the person's now");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(held(), 1, "held for S still");

    drop(b);
    let _b = start_with(&dirs.home, &dirs.cli, &[("FRIDRIVE_HOLD_MS", "1000")]).await;
    until("B's Vault forgets it", || held() == 0).await;
    assert!(let_go());
}

/// B, whose disk, as large as `disk` says, is nearly full, holds the Versions
/// it let go of for S, asleep.
struct HoldsForS {
    a_home: PathBuf,
    a: RunningAgent,
    b: RunningAgent,
    b_vault: StoreId,
}

const MB: usize = 1_000_000;

/// A Library whose Rule asks for two Copies, in which A saved a File of each of
/// `sizes`. B's Vault kept a Copy of each, and let it go once `stores` gave B
/// its Stores; S does not hear of that.
async fn holds_for_s(
    dirs: &Dirs,
    env: &[(&str, &str)],
    sizes: &[usize],
    stores: impl AsyncFnOnce(&mut Client),
) -> HoldsForS {
    let (a_home, a, b) = two_devices(dirs, env).await;
    let mut a_client = a.client().await;
    let s = join(dirs, &a, &dirs.home.with_file_name("s"), 3).await;
    status_until(&mut b.client().await, |s| s.devices == 3).await;
    drop(s);
    a_client.set_rule(TWO_COPIES).await.unwrap();
    for (n, size) in sizes.iter().enumerate() {
        std::fs::write(
            dirs.watched.join(format!("{n}.bin")),
            noise(*size, 80 + n as u64),
        )
        .unwrap();
    }
    a_client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, sizes.len(), 2).await;
    let b_vault = vault_of(&a_home, &this_device(&mut b.client().await).await);
    let holding = HoldsForS {
        a_home,
        a,
        b,
        b_vault,
    };
    assert_eq!(holding.in_b(dirs), sizes.len());
    stores(&mut holding.b.client().await).await;
    until("B lets them go", || holding.in_b(dirs) == 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(held(dirs), sizes.len(), "held for S");
    holding
}

impl HoldsForS {
    /// How many Copies count in B's Vault.
    fn in_b(&self, dirs: &Dirs) -> usize {
        let held = holders(&dirs.home);
        (held.iter())
            .filter(|held| held.contains(&self.b_vault))
            .count()
    }
}

/// How many Versions B let go of and its Vault has not forgotten.
fn held(dirs: &Dirs) -> usize {
    let list = std::fs::read(dirs.home.join("let-go.json")).unwrap();
    serde_json::from_slice::<Vec<[u8; 16]>>(&list)
        .unwrap()
        .len()
}

/// They give way to a File of A's that needs the room to pass through B into
/// Proton Drive (#406): one, or both where they share a pack, as the Vault
/// gives a pack back only once half of it is let go (ADR 0025).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn held_versions_give_way_to_one_that_passes_through() {
    let dirs = dirs();
    let disk = [("FRIDRIVE_TEST_DISK_BYTES", "10000000")];
    let s = holds_for_s(&dirs, &disk, &[MB, MB], async |b| {
        b.add_proton_store(FOLDER).await.unwrap();
    })
    .await;
    std::fs::write(dirs.watched.join("new.bin"), noise(3 * MB + 5 * MB / 8, 10)).unwrap();
    every_version_has(&dirs.home, 3, 2).await;
    assert!(held(&dirs) < 2);
    assert_eq!(s.in_b(&dirs), 0);
}

/// They do not to one of a backlog that finds no room only as another is on its
/// way to Proton Drive: that one gives its room back once it is there (#406).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn held_versions_stay_where_a_backlog_fits_one_after_the_other() {
    let dirs = dirs();
    let disk = [("FRIDRIVE_TEST_DISK_BYTES", "10000000")];
    let s = holds_for_s(&dirs, &disk, &[3 * MB / 2], async |b| {
        b.add_proton_store(FOLDER).await.unwrap();
    })
    .await;
    // Saved while B is off, so it finds both to do at once.
    let HoldsForS {
        a_home, a: _a, b, ..
    } = s;
    drop(b);
    dirs.hold();
    for n in 0..2 {
        let new = noise(5 * MB / 2 + MB / 10, 20 + n);
        std::fs::write(dirs.watched.join(format!("new{n}.bin")), new).unwrap();
    }
    until("A holds them", || copies(&a_home).len() == 3).await;
    let _b = start_with(&dirs.home, &dirs.cli, &disk).await;
    until("one waits to be put", || {
        !packs(&dirs.home.join("vault/transit")).is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(held(&dirs), 1, "while one is on its way");
    dirs.release();
    every_version_has(&dirs.home, 3, 2).await;
    assert_eq!(held(&dirs), 1, "each fitted in turn");
}

/// But the room does not wait for ever for what never gets there (#406).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn held_versions_give_way_once_what_is_on_its_way_took_too_long() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_TEST_DISK_BYTES", "10000000"),
        ("FRIDRIVE_ROOM_WAIT_MS", "3000"),
    ];
    let s = holds_beside_two_stores(&dirs, &env).await;
    dirs.hold();
    for n in 0..2 {
        let new = noise(5 * MB / 2 + MB / 10, 20 + n);
        std::fs::write(dirs.watched.join(format!("new{n}.bin")), new).unwrap();
        until("it is on the disk", || on_disk(&dirs) == 2 + n as usize).await;
        // Gone from the Vault again, on its way to Proton Drive all the while.
        tokio::time::sleep(Duration::from_secs(1)).await;
        until("one waits to be put", || {
            !packs(&dirs.home.join("vault/transit")).is_empty()
        })
        .await;
    }
    assert_eq!(held(&dirs), 0);
    dirs.release();
    every_version_has(&s.a_home, 3, 3).await;
}

/// `holds_for_s` of one File, with the Rule asking for a Copy on B's disk and one
/// in Proton Drive too.
async fn holds_beside_two_stores(dirs: &Dirs, env: &[(&str, &str)]) -> HoldsForS {
    holds_for_s(dirs, env, &[3 * MB / 2], async |b| {
        // First: under the Rule of two B would let its Copy go for the disk's,
        // and record it again once the Rule asks for three.
        let rule = Rule {
            min_copies: 3,
            media: 1,
            offsite: 1,
        };
        b.set_rule(rule).await.unwrap();
        assert!(b.add_store(&dirs.disk, true).await.unwrap().is_some());
        b.add_proton_store(FOLDER).await.unwrap();
    })
    .await
}

/// How many Versions B's disk holds.
fn on_disk(dirs: &Dirs) -> usize {
    let disk = store_of(&dirs.home, false);
    let held = holders(&dirs.home);
    held.iter().filter(|held| held.contains(&disk)).count()
}

/// Whether an upload of a pack of Versions waited, as `hold` has it.
fn pack_waits(dirs: &Dirs) -> bool {
    let held = std::fs::read_to_string(dirs.account.join("held")).unwrap_or_default();
    held.lines()
        .any(|name| !name.starts_with("catalog-") && name.ends_with(".pack"))
}

/// Two Files of A's: both Stores have room for the first at once, but the disk
/// has none for the second while the first is here for Proton Drive, unless what
/// is held gives way.
fn save(dirs: &Dirs, second: bool) {
    let (name, len) = match second {
        false => ("first.bin", 8 * MB / 5),
        true => ("second.bin", 33 * MB / 10),
    };
    std::fs::write(dirs.watched.join(name), noise(len, 20 + len as u64)).unwrap();
}

/// Nor for what is left of a put that failed, which is not on its way (#415).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn held_versions_give_way_beside_what_a_failed_put_left() {
    let dirs = dirs();
    let env = [("FRIDRIVE_TEST_DISK_BYTES", "10000000")];
    let s = holds_beside_two_stores(&dirs, &env).await;
    dirs.hold();
    save(&dirs, false);
    until("the first is on the disk", || on_disk(&dirs) == 2).await;
    until("and being put", || pack_waits(&dirs)).await;
    save(&dirs, true);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!((on_disk(&dirs), held(&dirs)), (2, 1), "one is on its way");
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    dirs.release();
    until("the second is on the disk", || on_disk(&dirs) == 3).await;
    assert_eq!(held(&dirs), 0);
    std::fs::remove_file(dirs.account.join("offline")).unwrap();
    every_version_has(&s.a_home, 3, 3).await;
}

/// But once it is put again it is, though nothing is downloaded for it (#415).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn held_versions_stay_while_what_a_failed_put_left_is_put_again() {
    let dirs = dirs();
    let env = [("FRIDRIVE_TEST_DISK_BYTES", "10000000")];
    let s = holds_beside_two_stores(&dirs, &env).await;
    let before = uploads(&dirs).len();
    std::fs::write(dirs.account.join("full"), b"").unwrap();
    save(&dirs, false);
    until("the first is on the disk", || on_disk(&dirs) == 2).await;
    until("a put failed", || uploads(&dirs).len() > before + 1).await;
    dirs.hold();
    std::fs::remove_file(dirs.account.join("full")).unwrap();
    until("it is put again", || pack_waits(&dirs)).await;
    save(&dirs, true);
    until("B knows of the second", || copies(&dirs.home).len() == 3).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!((on_disk(&dirs), held(&dirs)), (2, 1), "one is on its way");
    dirs.release();
    every_version_has(&s.a_home, 3, 3).await;
    assert_eq!(held(&dirs), 1, "each fitted in turn");
}

/// Nor is one retired for it on its own once the code is typed back, which is
/// when this Device reaches it. Once the lost Device is removed, and its disk
/// added here, it is (#390).
#[tokio::test]
async fn a_store_is_not_retired_on_its_own_for_a_lost_devices_disk_after_the_code() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_REACH_MS", "100"),
        ("FRIDRIVE_RETIRE_MS", "3000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "2000"),
    ];
    let r = recovered_beside_a_lost_disk(&dirs, &env).await;
    let mut client = r.agent.client().await;
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    r.typed_back().await;
    // A put finds it out of reach.
    let own = dirs.home.with_file_name("own");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("new.pdf"), b"new").unwrap();
    client.add(&own).await.unwrap();
    status_until(&mut client, |s| {
        assert_eq!(s.unreached, None, "retired: {:?}", s.alerts);
        (s.alerts.iter())
            .any(|a| a.kind == AlertKind::StoreUnreached && a.data.only_copies == Some(1))
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let retired = || catalog(&r.home).read(RetiredStores).unwrap();
    assert!(retired().is_empty());

    // Without a `status`, which ends the takeover: only the Catalog changes.
    let devices = client.devices().await.unwrap().devices;
    let lost = devices.into_iter().find(|d| !d.this).unwrap().device;
    client.remove_device(&lost).await.unwrap();
    assert!(client.add_store(&dirs.disk, true).await.unwrap().is_some());
    until("the Store is retired", || !retired().is_empty()).await;
    assert!(r.home.join("takeover").exists());
    client.status().await.unwrap();
    assert!(!r.home.join("takeover").exists(), "over by itself");
}

/// A Store kept only as the takeover file cannot be read is judged again once
/// it is moved away, though nothing is recorded (#390).
#[tokio::test]
async fn a_store_kept_for_a_takeover_that_cannot_be_read_is_retired_without_it() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_REACH_MS", "100"),
        ("FRIDRIVE_RETIRE_MS", "3000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "2000"),
    ];
    let (_, a, b) = two_devices(&dirs, &env).await;
    let mut client = b.client().await;
    client.add_proton_store(FOLDER).await.unwrap();
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 1,
    };
    a_holds_one_file(&dirs, &a, rule).await;
    every_version_has(&dirs.home, 1, 2).await;
    drop(a);
    let file = dirs.home.join("takeover");
    std::fs::write(&file, TORN).unwrap();
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    let own = dirs.home.with_file_name("own");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("new.pdf"), b"new").unwrap();
    client.add(&own).await.unwrap();
    status_until(&mut client, |s| {
        (s.alerts.iter())
            .any(|a| a.kind == AlertKind::StoreUnreached && a.data.only_copies == Some(1))
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let retired = || catalog(&dirs.home).read(RetiredStores).unwrap();
    assert!(retired().is_empty());
    std::fs::remove_file(&file).unwrap();
    until("the Store is retired", || !retired().is_empty()).await;
}

/// What a damaged takeover file is left as.
const TORN: &[u8] = b"{\"code\":\"123";

/// `recovered_from_lost_a`, with a Copy in R's Vault that the Rule needs
/// no more if A's Vault and Store count, R's `takeover` torn, and a disk
/// added to R. Returns R, its home, the takeover file and A's key.
async fn torn_with_a_copy_to_release(dirs: &Dirs) -> (RunningAgent, PathBuf, PathBuf, String) {
    let (r, r_home, _, a_id) = recovered_from_lost_a(dirs, TWO_COPIES).await;
    let mut r_client = r.client().await;
    let three = Rule {
        min_copies: 3,
        ..TWO_COPIES
    };
    r_client.set_rule(three).await.unwrap();
    every_version_has(&r_home, 1, 3).await;
    let file = r_home.join("takeover");
    std::fs::write(&file, TORN).unwrap();
    r_client.set_rule(TWO_COPIES).await.unwrap();
    r_client.add_store(&dirs.disk, true).await.unwrap();
    (r, r_home, file, a_id)
}

/// Adds a File on R and waits until it has its second Copy, on R's disk:
/// the Mover has planned since, and with it released what it would.
async fn planned_since(dirs: &Dirs, r: &RunningAgent, r_home: &Path, name: &str) {
    let watched = dirs.home.with_file_name(name);
    std::fs::create_dir(&watched).unwrap();
    std::fs::write(watched.join(name), noise(20_000, name.len() as u64 + 20)).unwrap();
    let before = holders(r_home).len();
    r.client().await.add(&watched).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let held = holders(r_home);
        if held.len() > before && held[before..].iter().all(|h| h.len() == 2) {
            return;
        }
        assert!(Instant::now() < deadline, "never planned: {held:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_takeover_that_cannot_be_read_is_gone_on_without_once_the_lost_device_is_removed() {
    let dirs = dirs();
    let (r, r_home, file, a_id) = torn_with_a_copy_to_release(&dirs).await;
    let mut r_client = r.client().await;
    // While it cannot be read, no Copy is released, as while it waits.
    planned_since(&dirs, &r, &r_home, "one").await;
    assert_eq!(holders(&r_home)[0].len(), 3);

    let lost = vault_of(&r_home, &a_id);
    assert!(holders(&r_home)[0].contains(&lost));

    // As `fri status` says to: A, gone, is removed, its Store is added
    // again, and only then the file is moved away.
    r_client.remove_device(&a_id).await.unwrap();
    r_client.add_proton_store(FOLDER).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), TORN);
    std::fs::rename(&file, r_home.join("away")).unwrap();
    let status = r_client.status().await.unwrap();
    assert!(status.why_incomplete.is_empty(), "{status:#?}");
    assert_eq!(proton_of(&status).device, None, "{status:#?}");
    // Two Copies are left that A's Vault is none of.
    planned_since(&dirs, &r, &r_home, "three").await;
    let held = holders(&r_home)[0].clone();
    assert!(held.len() >= 2 && !held.contains(&lost), "{held:?}");
}

/// Why `fri status` says to move the file away last.
#[tokio::test]
async fn a_takeover_file_moved_away_before_the_lost_device_is_removed_lets_a_copy_go() {
    let dirs = dirs();
    let (r, r_home, file, _) = torn_with_a_copy_to_release(&dirs).await;
    std::fs::rename(&file, r_home.join("away")).unwrap();
    planned_since(&dirs, &r, &r_home, "one").await;
    let vault = vault_of(&r_home, &this_device(&mut r.client().await).await);
    let deadline = Instant::now() + Duration::from_secs(60);
    while holders(&r_home)[0].contains(&vault) {
        assert!(Instant::now() < deadline, "R's Copy was never released");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The Store that is the Vault of `device`, in the Catalog in `home`.
fn vault_of(home: &Path, device: &str) -> StoreId {
    let stores = catalog(home).read(Stores).unwrap();
    (stores.iter())
        .find(|s| {
            matches!(s.kind, StoreKind::Vault { .. }) && s.kind.device().to_string() == device
        })
        .unwrap()
        .store
}

/// A runs, reaching its Proton Store; C is lost; the Library is recovered
/// on R from that Store. Returns A, C's key, R's home, R and the takeover.
async fn recovered_while_a_runs(
    dirs: &Dirs,
) -> (RunningAgent, String, PathBuf, RunningAgent, Takeover) {
    let (a, c, r_home, r, takeover) = recovered_while_two_run(dirs).await;
    let c_id = this_device(&mut c.client().await).await;
    (a, c_id, r_home, r, takeover)
}

/// `recovered_while_a_runs`, with C still running, returned second.
async fn recovered_while_two_run(
    dirs: &Dirs,
) -> (RunningAgent, RunningAgent, PathBuf, RunningAgent, Takeover) {
    let (a_home, a, c) = two_devices(dirs, &[]).await;
    let mut a_client = a.client().await;
    a_client.add_proton_store(FOLDER).await.unwrap();
    // C's File passes into A's Store, so A's Catalog Copy there holds C.
    std::fs::write(dirs.watched.join("tax.pdf"), noise(50_000, 6)).unwrap();
    c.client().await.add(&dirs.watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies_in(&dirs.proton(), &key, library_id(&a_home)).await != [2] {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let r_home = dirs.home.with_file_name("recovered");
    let r = start(&r_home, &dirs.cli).await;
    let takeover = (r.client().await)
        .recover_from(&phrase, &[], &[FOLDER.to_owned()])
        .await
        .unwrap()
        .takeover
        .expect("a takeover waiting");
    (a, c, r_home, r, takeover)
}

#[tokio::test]
async fn a_running_device_approves_a_recovered_one_whose_takeover_cannot_be_read() {
    let dirs = dirs();
    let (a, c_id, r_home, r, _) = recovered_while_a_runs(&dirs).await;
    let (mut a_client, mut r_client) = (a.client().await, r.client().await);
    let r_id = this_device(&mut r_client).await;
    let file = r_home.join("takeover");
    std::fs::write(&file, TORN).unwrap();

    // R asks with a new code; asked again meanwhile, it names that one.
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = r_client.join(&ticket).await.unwrap();
    assert!(asked.recovered);
    let again = rpc_error(r_client.join(&ticket).await.unwrap_err());
    let code = asked.code.clone();
    assert_eq!(again.next_step(), Some(&Next::Approve { code }));
    // A approves it and keeps its own Store.
    let approved = a_client.approve(&asked.code, None).await.unwrap();
    assert_eq!(approved.device, r_id);
    assert!(approved.gives_up.is_empty(), "{:?}", approved.gives_up);
    r_client.join_finish().await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), TORN);
    let status = r_client.status().await.unwrap();
    assert_eq!(
        status.why_incomplete[0].kind,
        ProblemKind::TakeoverUnreadable
    );

    // C, gone, is removed, and A learns it from R: the two are level.
    r_client.remove_device(&c_id).await.unwrap();
    std::fs::rename(&file, r_home.join("away")).unwrap();
    let on_a = status_until(&mut a_client, |s| {
        s.devices == 2 && s.syncs.iter().any(|s| s.device == r_id)
    })
    .await;
    assert_eq!(proton_of(&on_a).device, None, "{on_a:#?}");
    let on_r = r_client.status().await.unwrap();
    assert_eq!(on_r.health, Health::Ok, "{on_r:#?}");
    assert_eq!(on_r.devices, 2);
    assert!(proton_of(&on_r).device.is_some(), "{on_r:#?}");
}

#[tokio::test]
async fn a_takeover_readable_again_before_the_approval_takes_no_store_the_approver_was_told_it_keeps()
 {
    let dirs = dirs();
    let (a, c_id, r_home, r, takeover) = recovered_while_a_runs(&dirs).await;
    let (mut a_client, mut r_client) = (a.client().await, r.client().await);
    let file = r_home.join("takeover");
    let good = std::fs::read(&file).unwrap();
    std::fs::write(&file, TORN).unwrap();
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = r_client.join(&ticket).await.unwrap();
    std::fs::write(&file, good).unwrap();
    let approved = a_client.approve(&asked.code, None).await.unwrap();
    assert!(approved.gives_up.is_empty(), "{:?}", approved.gives_up);
    r_client.join_finish().await.unwrap();

    // A keeps its Store: it waits no more, and the code typed back, for
    // C's Vault, does not take it either.
    let status = r_client.status().await.unwrap();
    assert!(proton_of(&status).device.is_some(), "{status:#?}");
    let waiting = status.takeover.expect("C still unconfirmed");
    assert!(waiting.stores.is_empty(), "{:?}", waiting.stores);
    assert_eq!(waiting.devices, std::slice::from_ref(&c_id));
    let typed = r_client.approve(&takeover.code, None).await.unwrap();
    assert!(typed.taken_over.is_empty(), "{:?}", typed.taken_over);
    // A took in R's changes, the last of them C's removal.
    r_client.remove_device(&c_id).await.unwrap();
    let on_a = status_until(&mut a_client, |s| s.devices == 2).await;
    assert_eq!(proton_of(&on_a).device, None, "{on_a:#?}");
}

#[tokio::test]
async fn a_takeover_damaged_after_it_was_asked_with_still_takes_over_what_was_given_up() {
    let dirs = dirs();
    let (a, _, r_home, r, takeover) = recovered_while_a_runs(&dirs).await;
    let (mut a_client, mut r_client) = (a.client().await, r.client().await);
    let r_id = this_device(&mut r_client).await;
    let ticket = a_client.invite().await.unwrap().ticket;
    r_client.join(&ticket).await.unwrap();
    let file = r_home.join("takeover");
    std::fs::write(&file, TORN).unwrap();

    let approved = a_client.approve(&takeover.code, None).await.unwrap();
    assert_eq!(approved.gives_up.len(), 1, "{:?}", approved.gives_up);
    r_client.join_finish().await.unwrap();
    let status = r_client.status().await.unwrap();
    assert_eq!(proton_of(&status).device, None, "{status:#?}");
    status_until(&mut a_client, |s| {
        proton_of(s).device.as_deref() == Some(r_id.as_str())
    })
    .await;
    assert_eq!(std::fs::read(&file).unwrap(), TORN);
}

/// Waits until the fake CLI has been asked to download a file.
async fn downloading(dirs: &Dirs) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let calls = std::fs::read_to_string(dirs.account.join("calls")).unwrap_or_default();
        if calls.lines().any(|l| l.starts_with("filesystem download")) {
            return;
        }
        assert!(Instant::now() < deadline, "nothing was ever downloaded");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_proton_store_cancelled_while_its_folder_is_looked_at_is_neither_made_nor_recorded() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    let before = client.status().await.unwrap().stores.len();

    // The folder is looked at, on a network that stalls.
    std::fs::write(dirs.account.join("hang-download"), b"").unwrap();
    let operation = client
        .start(
            fridrive_protocol::method::ADD_PROTON_STORE,
            serde_json::json!({"folder": FOLDER}),
        )
        .await
        .unwrap();
    downloading(&dirs).await;
    assert!(client.cancel(&operation).await.unwrap());
    let error = rpc_error(
        client
            .wait::<serde_json::Value>(&operation, |_, _, _| {})
            .await
            .unwrap_err(),
    );
    assert_eq!(error.code, RpcError::CANCELLED, "{}", error.message);

    // Once the network answers, nothing is made, nor recorded.
    std::fs::remove_file(dirs.account.join("hang-download")).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!dirs.proton().exists());
    assert_eq!(client.status().await.unwrap().stores.len(), before);

    // Added again, it is made as ever.
    let added = client.add_proton_store(FOLDER).await.unwrap().unwrap();
    assert!(!added.already_there);
    assert!(dirs.proton().exists());
}

#[tokio::test]
async fn a_recovery_cancelled_while_the_stores_are_read_changes_nothing() {
    let dirs = dirs();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&[9; 32])
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();

    std::fs::write(dirs.account.join("hang-download"), b"").unwrap();
    let params = serde_json::json!({"phrase": phrase, "stores": [], "proton": [FOLDER]});
    let operation = client
        .start(fridrive_protocol::method::RECOVER, params)
        .await
        .unwrap();
    downloading(&dirs).await;
    assert!(client.cancel(&operation).await.unwrap());
    let error = rpc_error(
        client
            .wait::<serde_json::Value>(&operation, |_, _, _| {})
            .await
            .unwrap_err(),
    );
    assert_eq!(error.code, RpcError::CANCELLED, "{}", error.message);

    std::fs::remove_file(dirs.account.join("hang-download")).unwrap();
    assert!(!dirs.home.join("keys").exists());
    assert!(!dirs.home.join("library.sqlite").exists());
    assert_eq!(
        client.status().await.unwrap().health,
        fridrive_protocol::Health::NoLibrary
    );
}

/// The Devices `status` says do not know this one as approved.
fn not_approved_by(status: &Status) -> Vec<&str> {
    (status.why_incomplete.iter())
        .filter(|p| p.kind == ProblemKind::NotApprovedBy)
        .map(|p| p.device.as_deref().unwrap())
        .collect()
}

/// R asks the Device `by` runs to approve it, which turns it away; R then
/// knows where that Device is, and that it refuses R's syncs.
async fn turned_away(r_client: &mut Client, by: &mut Client) {
    let r_id = this_device(r_client).await;
    let ticket = by.invite().await.unwrap().ticket;
    r_client.join(&ticket).await.unwrap();
    by.refuse(&r_id).await.unwrap();
    r_client.join_finish().await.unwrap_err();
}

#[tokio::test]
async fn a_device_apart_from_a_running_one_says_so_once_nothing_waits_and_until_it_is_approved() {
    let dirs = dirs();
    let (a, c_id, r_home, r, _) = recovered_while_a_runs(&dirs).await;
    let (mut a_client, mut r_client) = (a.client().await, r.client().await);
    let a_id = this_device(&mut a_client).await;
    turned_away(&mut r_client, &mut a_client).await;
    // Refused, but its takeover waits, as it should.
    let status = r_client.status().await.unwrap();
    assert!(status.takeover.is_some());
    assert_eq!(status.health, Health::Ok, "{status:#?}");
    // Nor is it said beside a takeover that cannot be read.
    let (file, away) = (r_home.join("takeover"), r_home.join("away"));
    std::fs::write(&file, TORN).unwrap();
    let status = r_client.status().await.unwrap();
    assert!(not_approved_by(&status).is_empty(), "{status:#?}");

    // Moved away too early, nothing waits, and the two are apart.
    std::fs::rename(&file, &away).unwrap();
    let status = r_client.status().await.unwrap();
    assert_eq!(status.health, Health::Incomplete);
    assert_eq!(not_approved_by(&status), [a_id.as_str()], "{status:#?}");
    let problem = &status.why_incomplete[0];
    assert!(!problem.what.contains("fri "), "{problem:?}");
    assert_eq!(problem.path, None);

    // N joins through R and so approves it, which A never hears.
    let n = start(&dirs.home.with_file_name("n"), &dirs.cli).await;
    let mut n_client = n.client().await;
    let ticket = r_client.invite().await.unwrap().ticket;
    let code = n_client.join(&ticket).await.unwrap().code;
    let n_id = r_client.approve(&code, None).await.unwrap().device;
    n_client.join_finish().await.unwrap();
    let status = status_until(&mut r_client, |s| {
        (s.syncs.iter()).any(|s| s.device == n_id && s.last_sync_ms.is_some())
    })
    .await;
    assert_eq!(not_approved_by(&status), [a_id.as_str()], "{status:#?}");

    // A approves R all the same, keeping its Store, which R only read, and
    // R is apart no more.
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = r_client.join(&ticket).await.unwrap().code;
    let approved = a_client.approve(&code, None).await.unwrap();
    assert!(approved.gives_up.is_empty(), "{:?}", approved.gives_up);
    r_client.join_finish().await.unwrap();
    assert!(!file.exists());
    r_client.remove_device(&c_id).await.unwrap();
    // A lists itself, R and N.
    let on_a = |s: &Status| s.devices == 3 && s.syncs.iter().any(|s| s.device == n_id);
    status_until(&mut a_client, on_a).await;
    let status = status_until(&mut r_client, |s| s.why_incomplete.is_empty()).await;
    assert_eq!(status.health, Health::Ok, "{status:#?}");
}

#[tokio::test]
async fn a_device_whose_code_was_typed_back_while_another_runs_says_so_until_it_is_approved() {
    let dirs = dirs();
    let (a, _, _, r, takeover) = recovered_while_a_runs(&dirs).await;
    let (mut a_client, mut r_client) = (a.client().await, r.client().await);
    let a_id = this_device(&mut a_client).await;
    turned_away(&mut r_client, &mut a_client).await;
    r_client.approve(&takeover.code, None).await.unwrap();
    let status = r_client.status().await.unwrap();
    assert_eq!(not_approved_by(&status), [a_id.as_str()], "{status:#?}");
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = r_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    r_client.join_finish().await.unwrap();
    status_until(&mut r_client, |s| s.why_incomplete.is_empty()).await;
}

#[tokio::test]
async fn a_device_whose_approval_has_not_reached_another_yet_is_not_said_to_be_apart() {
    let dirs = dirs();
    let (a, c, r_home, r, _) = recovered_while_two_run(&dirs).await;
    let (mut a_client, mut r_client) = (a.client().await, r.client().await);
    // C refuses R, then is off before it can learn of A's approval.
    turned_away(&mut r_client, &mut c.client().await).await;
    let c_id = this_device(&mut c.client().await).await;
    drop(c);
    let file = r_home.join("takeover");
    std::fs::write(&file, TORN).unwrap();
    std::fs::rename(&file, r_home.join("away")).unwrap();
    let status = r_client.status().await.unwrap();
    assert_eq!(not_approved_by(&status), [c_id.as_str()], "{status:#?}");
    std::fs::rename(r_home.join("away"), &file).unwrap();

    let ticket = a_client.invite().await.unwrap().ticket;
    let code = r_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    r_client.join_finish().await.unwrap();
    std::fs::remove_file(&file).unwrap();
    // R holds A's approval: C learns of it once it is back.
    let status = status_until(&mut r_client, |s| s.why_incomplete.is_empty()).await;
    assert_eq!(status.devices, 3);
}

/// The Agent's settings for the tests of a pack damaged in the Vault: what
/// a read finds damaged is looked at soon.
const MENDING: [(&str, &str); 1] = [("FRIDRIVE_REACH_MS", "100")];

/// A pack of the Vault that Proton Drive holds too.
struct Given {
    /// The File in it, and its contents.
    file: PathBuf,
    content: Vec<u8>,
    in_vault: PathBuf,
    in_proton: PathBuf,
    whole: Vec<u8>,
}

/// Has a Library with one Proton Store and a Rule that needs it.
async fn needing_proton(client: &mut Client) {
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
}

/// Saves File `n`, large enough for a pack of its own, and waits until
/// Proton Drive holds its pack and all `n` Versions have two Copies.
async fn given_to_proton(client: &mut Client, dirs: &Dirs, n: usize) -> Given {
    let before = packs(&dirs.proton());
    let file = dirs.watched.join(format!("{n}.pdf"));
    let content = noise(100_000, n as u64);
    std::fs::write(&file, &content).unwrap();
    client.add(&dirs.watched).await.unwrap();
    every_version_has(&dirs.home, n, 2).await;
    let mut new = packs(&dirs.proton());
    new.retain(|pack| !before.contains(pack));
    let [(name, whole)] = &new[..] else {
        panic!("one pack for one File")
    };
    let given = Given {
        file,
        content,
        in_vault: (dirs.home.join("vault/packs")).join(name.split_once('-').unwrap().1),
        in_proton: dirs.proton().join(name),
        whole: whole.clone(),
    };
    assert_eq!(&std::fs::read(&given.in_vault).unwrap(), whole);
    given
}

impl Given {
    /// Damages the pack in the Vault, and has a read find it so.
    async fn damaged(&self, client: &mut Client, dirs: &Dirs) {
        let mut bytes = self.whole.clone();
        bytes[1000] ^= 0xff;
        std::fs::write(&self.in_vault, &bytes).unwrap();
        let out = dirs.home.with_file_name("damaged");
        assert!(client.get(&self.file, &out).await.is_err());
    }

    fn is_whole(&self) -> bool {
        std::fs::read(&self.in_vault).unwrap() == self.whole
    }

    /// The temporary folder of each download of the pack from Proton Drive.
    fn downloads(&self, dirs: &Dirs) -> Vec<PathBuf> {
        let name = self.in_proton.file_name().unwrap().to_str().unwrap();
        (std::fs::read_to_string(dirs.account.join("calls")).unwrap())
            .lines()
            .filter(|call| call.starts_with("filesystem download") && call.contains(name))
            .map(|call| call.rsplit(' ').next().unwrap().into())
            .collect()
    }

    /// How often Proton Drive was asked for the pack.
    fn asked(&self, dirs: &Dirs) -> usize {
        self.downloads(dirs).len()
    }

    /// How often it was asked for it in `folder`.
    fn asked_in(&self, dirs: &Dirs, folder: &str) -> usize {
        let name = self.in_proton.file_name().unwrap().to_str().unwrap();
        (std::fs::read_to_string(dirs.account.join("calls")).unwrap())
            .lines()
            .filter(|call| {
                call.starts_with("filesystem download") && call.contains(&format!("{folder}{name}"))
            })
            .count()
    }

    async fn reads_whole(&self, client: &mut Client, dirs: &Dirs) {
        let out = dirs.home.with_file_name("read");
        client.get(&self.file, &out).await.unwrap();
        assert!(std::fs::read(&out).unwrap() == self.content);
        std::fs::remove_file(&out).unwrap();
    }
}

/// Waits until `done`, which `what` says.
async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until the Copies of the Versions, sorted, are `want`.
async fn copies_are(home: &Path, want: &[usize]) {
    until(&format!("Copies {want:?}"), || {
        let mut now = copies(home);
        now.sort();
        now == want
    })
    .await;
}

/// Whether the Alert of the damaged Vault says no Store holds its packs
/// whole; `None` with no such Alert.
fn unmended(status: &Status) -> Option<bool> {
    (status.alerts.iter())
        .find(|a| a.kind == AlertKind::VaultDamaged)
        .map(|a| a.data.unmended.unwrap())
}

/// Makes downloads of packs from Proton Drive wait, as slow ones do.
fn hang_downloads(dirs: &Dirs) {
    std::fs::write(dirs.account.join("hang-pack"), b"").unwrap();
}

fn let_downloads_go(dirs: &Dirs) {
    std::fs::remove_file(dirs.account.join("hang-pack")).unwrap();
}

#[tokio::test]
async fn planning_goes_on_while_proton_is_asked_for_a_damaged_vault_pack() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    hang_downloads(&dirs);
    pack.damaged(&mut client, &dirs).await;
    until("Proton asked", || pack.asked(&dirs) == 1).await;

    // Versions saved meanwhile are planned for and put, one after another,
    // over more rounds than one; the damaged one's Copy here counts no more,
    // and Proton is asked once.
    for n in 2..=4 {
        std::fs::write(dirs.watched.join(format!("{n}.pdf")), noise(1000, n)).unwrap();
        client.add(&dirs.watched).await.unwrap();
        let mut want = vec![2; n as usize];
        want[0] = 1;
        copies_are(&dirs.home, &want).await;
    }
    let status = client.status().await.unwrap();
    assert_eq!(unmended(&status), Some(false), "Proton has not answered");
    assert_eq!(pack.asked(&dirs), 1);
    assert!(!pack.is_whole());

    let_downloads_go(&dirs);
    copies_are(&dirs.home, &[2, 2, 2, 2]).await;
    assert!(pack.is_whole());
    // The Alert ended before the Copies counted again.
    assert_eq!(unmended(&client.status().await.unwrap()), None);
    pack.reads_whole(&mut client, &dirs).await;
    assert_eq!(pack.asked(&dirs), 1);
}

#[tokio::test]
async fn a_pack_is_left_unmended_only_once_proton_answered_without_it() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    // Damaged there too, at the same length.
    let mut bytes = pack.whole.clone();
    bytes[2000] ^= 0xff;
    std::fs::write(&pack.in_proton, &bytes).unwrap();
    hang_downloads(&dirs);
    pack.damaged(&mut client, &dirs).await;
    until("Proton asked", || pack.asked(&dirs) == 1).await;
    status_until(&mut client, |s| unmended(s).is_some()).await;
    // Rounds go by, and it stays open whether Proton holds it.
    std::fs::write(dirs.watched.join("2.pdf"), b"second").unwrap();
    client.add(&dirs.watched).await.unwrap();
    copies_are(&dirs.home, &[1, 2]).await;
    assert_eq!(unmended(&client.status().await.unwrap()), Some(false));

    let_downloads_go(&dirs);
    status_until(&mut client, |s| unmended(s) == Some(true)).await;
    assert!(!pack.is_whole());
    assert_eq!(copies(&dirs.home).iter().sum::<usize>(), 3);
}

#[tokio::test]
async fn proton_is_asked_for_one_damaged_pack_at_a_time_until_each_is_mended() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let mut given = Vec::new();
    for n in 1..=3 {
        given.push(given_to_proton(&mut client, &dirs, n).await);
    }
    hang_downloads(&dirs);
    for pack in &given {
        pack.damaged(&mut client, &dirs).await;
    }
    // Each was looked at, as its Copy here is lost, and one asked for.
    copies_are(&dirs.home, &[1, 1, 1]).await;
    let asked = || given.iter().map(|p| p.asked(&dirs)).collect::<Vec<_>>();
    until("Proton asked", || asked().iter().sum::<usize>() > 0).await;
    assert_eq!(asked().iter().sum::<usize>(), 1, "{:?}", asked());

    let_downloads_go(&dirs);
    copies_are(&dirs.home, &[2, 2, 2]).await;
    for pack in &given {
        assert!(pack.is_whole());
        pack.reads_whole(&mut client, &dirs).await;
    }
    assert_eq!(asked(), [1, 1, 1]);
    // The Alert ended before the Copies counted again.
    assert_eq!(unmended(&client.status().await.unwrap()), None);
}

#[tokio::test]
async fn a_late_answer_from_proton_leaves_a_pack_whole_again_as_it_is() {
    use std::os::unix::fs::MetadataExt;
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    hang_downloads(&dirs);
    pack.damaged(&mut client, &dirs).await;
    until("Proton asked", || pack.asked(&dirs) == 1).await;
    copies_are(&dirs.home, &[1]).await;

    // Whole again meanwhile: a mended pack would be another file.
    std::fs::write(&pack.in_vault, &pack.whole).unwrap();
    let file = std::fs::metadata(&pack.in_vault).unwrap().ino();
    let_downloads_go(&dirs);
    copies_are(&dirs.home, &[2]).await;
    // The Alert ended before the Copies counted again.
    assert_eq!(unmended(&client.status().await.unwrap()), None);
    assert_eq!(std::fs::metadata(&pack.in_vault).unwrap().ino(), file);
    pack.reads_whole(&mut client, &dirs).await;
}

#[tokio::test]
async fn a_disk_plugged_in_while_proton_is_asked_mends_a_pack_and_ends_its_download() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    client.add_store(&dirs.disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    every_version_has(&dirs.home, 1, 3).await;
    let away = dirs.disk.with_extension("away");
    std::fs::rename(&dirs.disk, &away).unwrap();
    status_until(&mut client, |s| {
        (s.stores.iter())
            .any(|s| matches!(s.kind, StoreEntry::LocalDisk { .. }) && s.failing.is_some())
    })
    .await;
    hang_downloads(&dirs);
    pack.damaged(&mut client, &dirs).await;
    until("Proton asked", || pack.asked(&dirs) == 1).await;
    copies_are(&dirs.home, &[2]).await;

    // Mended, and its Copy recorded again, with Proton still slow, and its
    // download ended.
    std::fs::rename(&away, &dirs.disk).unwrap();
    copies_are(&dirs.home, &[3]).await;
    assert!(pack.is_whole());
    assert_eq!(unmended(&client.status().await.unwrap()), None);
    let into = pack.downloads(&dirs).remove(0);
    until("its download ended", || !into.exists()).await;
    assert_eq!(pack.asked(&dirs), 1);
    let_downloads_go(&dirs);
}

/// The second pack was looked at as the try began, so it is neither read
/// here nor its Versions looked up again before its download starts.
#[tokio::test]
async fn a_pack_waiting_for_proton_is_asked_for_in_turn_without_being_read_again() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let first = given_to_proton(&mut client, &dirs, 1).await;
    let second = given_to_proton(&mut client, &dirs, 2).await;
    hang_downloads(&dirs);
    first.damaged(&mut client, &dirs).await;
    until("Proton asked", || first.asked(&dirs) == 1).await;
    second.damaged(&mut client, &dirs).await;
    copies_are(&dirs.home, &[1, 1]).await;
    let unreadable = Mode::set(&second.in_vault, 0o000);
    if std::fs::File::open(&second.in_vault).is_ok() {
        eprintln!("skipped: run as root, which every permission lets through");
        return;
    }
    let_downloads_go(&dirs);
    until("the second asked for", || second.asked(&dirs) == 1).await;
    drop(unreadable);
    copies_are(&dirs.home, &[2, 2]).await;
    assert!(first.is_whole() && second.is_whole());
}

/// Its copy, told whole by its hash, is as good as before.
#[tokio::test]
async fn a_pack_is_mended_from_a_proton_store_removed_while_it_was_asked() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    hang_downloads(&dirs);
    pack.damaged(&mut client, &dirs).await;
    until("Proton asked", || pack.asked(&dirs) == 1).await;
    copies_are(&dirs.home, &[1]).await;
    client.remove_store(FOLDER, true).await.unwrap();
    copies_are(&dirs.home, &[0]).await;

    let_downloads_go(&dirs);
    copies_are(&dirs.home, &[1]).await;
    assert!(pack.is_whole());
    // The Alert ended before the Copies counted again.
    assert_eq!(unmended(&client.status().await.unwrap()), None);
    pack.reads_whole(&mut client, &dirs).await;
    assert_eq!(pack.asked(&dirs), 1);
}

#[tokio::test]
async fn an_agent_stopped_while_proton_is_asked_leaves_no_file_and_asks_again_once_started() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    hang_downloads(&dirs);
    pack.damaged(&mut client, &dirs).await;
    until("Proton asked", || pack.asked(&dirs) == 1).await;
    copies_are(&dirs.home, &[1]).await;
    let into = pack.downloads(&dirs).remove(0);
    assert!(into.exists());

    // It stops without waiting for the download.
    agent.stop(false).await;
    assert!(!into.exists());
    assert!(!pack.is_whole());

    let_downloads_go(&dirs);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    copies_are(&dirs.home, &[2]).await;
    assert!(pack.is_whole());
    pack.reads_whole(&mut client, &dirs).await;
}

/// The calls the fake CLI ran.
fn calls(dirs: &Dirs) -> Vec<String> {
    (std::fs::read_to_string(dirs.account.join("calls")).unwrap_or_default())
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The folder of the files an upload `call` sends.
fn sent_from(call: &str) -> PathBuf {
    let file = call.split(' ').find(|arg| arg.ends_with(".pack")).unwrap();
    Path::new(file).parent().unwrap().to_owned()
}

/// Has an Agent stopped while calls to Proton Drive wait as `held`, a file
/// of the fake CLI's, says, once `waiting` takes the calls made since:
/// it stops all the same, nothing it was at is taken for done, and the
/// next Agent does it.
async fn stopped_while_held(held: &str, group: bool, waiting: impl Fn(&[String]) -> bool) {
    use std::os::unix::process::CommandExt;
    let dirs = dirs();
    let log = dirs.home.with_file_name("log");
    let agent = started(
        &dirs.home,
        command(&dirs.home, &dirs.cli)
            .process_group(0)
            .stderr(std::fs::File::create(&log).unwrap()),
    )
    .await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_proton_store(FOLDER).await.unwrap();
    std::fs::write(dirs.account.join(held), b"").unwrap();
    let before = calls(&dirs).len();
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 1,
    };
    client.set_rule(rule).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    until("Proton called", || waiting(&calls(&dirs)[before..])).await;

    agent.stop(group).await;
    assert_eq!(copies(&dirs.home), vec![1], "{held}");
    let said = std::fs::read_to_string(&log).unwrap();
    for failing in ["cannot use Store", "cannot put the Catalog"] {
        assert!(!said.contains(failing), "{held}: {said}");
    }
    let left = std::fs::read_dir(dirs.home.join("proton-transfers")).unwrap();
    assert_eq!(left.count(), 0, "{held}");

    std::fs::remove_file(dirs.account.join(held)).unwrap();
    let agent = start(&dirs.home, &dirs.cli).await;
    let mut client = agent.client().await;
    let status = client.status().await.unwrap();
    assert_eq!(proton_of(&status).failing, None, "{held}");
    every_version_has(&dirs.home, 1, 2).await;
    status_until(&mut client, |s| proton_of(s).copies_to_put == 0).await;
    assert_eq!(catalog(&dirs.home).read(Jobs).unwrap(), vec![]);
    assert_eq!(packs(&dirs.proton()).len(), 1, "{held}");
    // Only Catalog Copies since replaced went to the trash.
    let trashed = names(&dirs.account.join("trash"));
    assert!(
        trashed.iter().all(|name| name.starts_with("catalog-")),
        "{held}: {trashed:?}"
    );
}

/// Whether `calls` hold an upload of a Catalog Copy, or else of a pack.
fn uploading(calls: &[String], catalog: bool) -> bool {
    (calls.iter()).any(|c| {
        c.starts_with("filesystem upload")
            && c.contains(".pack")
            && c.contains("/catalog-") == catalog
    })
}

#[tokio::test]
async fn an_agent_stopped_while_a_pack_and_a_catalog_copy_go_up_takes_both_up_again() {
    let both = |calls: &[String]| uploading(calls, false) && uploading(calls, true);
    stopped_while_held("hold", false, both).await;
}

#[tokio::test]
async fn an_upload_ended_with_the_agent_by_its_service_manager_is_no_failure_of_the_store() {
    let both = |calls: &[String]| uploading(calls, false) && uploading(calls, true);
    stopped_while_held("hold", true, both).await;
}

#[tokio::test]
async fn an_agent_stopped_once_a_pack_is_up_but_not_checked_records_its_copy_only_after() {
    stopped_while_held("hold-after", false, |calls| uploading(calls, false)).await;
}

#[tokio::test]
async fn an_agent_stopped_while_proton_is_listed_or_read_for_a_catalog_copy_puts_it_again() {
    let calls_of =
        |what: &'static str| move |calls: &[String]| calls.iter().any(|c| c.starts_with(what));
    stopped_while_held("hang", false, calls_of("filesystem list")).await;
    stopped_while_held("hang-download", false, calls_of("filesystem download")).await;
}

#[tokio::test]
async fn an_agent_stopped_while_a_client_waits_on_proton_stops_at_once_and_makes_nothing() {
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&[9; 32])
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let add = serde_json::json!({"folder": FOLDER});
    let recover = serde_json::json!({"phrase": phrase, "stores": [], "proton": [FOLDER]});
    for (method, params) in [(method::ADD_PROTON_STORE, add), (method::RECOVER, recover)] {
        let dirs = dirs();
        let agent = start(&dirs.home, &dirs.cli).await;
        let mut client = agent.client().await;
        if method == method::ADD_PROTON_STORE {
            client.init().await.unwrap();
        }
        std::fs::write(dirs.account.join("hang-download"), b"").unwrap();
        client.start(method, params).await.unwrap();
        downloading(&dirs).await;
        agent.stop(false).await;
        assert!(!dirs.proton().exists());
        let left = std::fs::read_dir(dirs.home.join("proton-transfers")).unwrap();
        assert_eq!(left.count(), 0, "{method}");
    }
}

#[tokio::test]
async fn an_agent_stopped_during_the_last_look_before_retiring_a_store_does_not_retire_it() {
    let dirs = dirs();
    let log = dirs.home.with_file_name("log");
    let agent = started(
        &dirs.home,
        command(&dirs.home, &dirs.cli)
            .envs([
                ("FRIDRIVE_REACH_MS", "100"),
                ("FRIDRIVE_RETIRE_MS", "5000"),
                ("FRIDRIVE_RETIRE_NOTICE_MS", "5000"),
            ])
            .stderr(std::fs::File::create(&log).unwrap()),
    )
    .await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    given_to_proton(&mut client, &dirs, 1).await;

    // Out of reach until it is about to be retired, then there again, but
    // so slow that no call ends.
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    std::fs::write(dirs.watched.join("new.pdf"), b"new").unwrap();
    client.add(&dirs.watched).await.unwrap();
    status_until(&mut client, |s| {
        s.alerts.iter().any(|a| a.kind == AlertKind::StoreRetiring)
    })
    .await;
    let slow = ["hold", "hang", "hang-download"];
    for held in slow {
        std::fs::write(dirs.account.join(held), b"").unwrap();
    }
    std::fs::remove_file(dirs.account.join("offline")).unwrap();
    let before = calls(&dirs).len();
    until("the last look", || {
        (calls(&dirs)[before..].iter())
            .any(|c| c.starts_with("filesystem download") && c.contains("/fridrive-store "))
    })
    .await;
    agent.stop(false).await;
    let retired = catalog(&dirs.home).read(RetiredStores).unwrap();
    let said = std::fs::read_to_string(&log).unwrap();
    assert!(retired.is_empty(), "{said}");

    // The next Agent reaches it, and goes on with it.
    for held in slow {
        std::fs::remove_file(dirs.account.join(held)).unwrap();
    }
    let _agent = start(&dirs.home, &dirs.cli).await;
    every_version_has(&dirs.home, 2, 2).await;
}

/// Nor is one retired for a Copy here found damaged during that look (#390).
#[tokio::test]
async fn a_store_whose_other_copy_is_found_damaged_during_the_last_look_is_not_retired() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_REACH_MS", "100"),
        ("FRIDRIVE_RETIRE_MS", "5000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "5000"),
    ];
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let given = given_to_proton(&mut client, &dirs, 1).await;
    let slow = last_look_waits(&mut client, &dirs).await;
    given.damaged(&mut client, &dirs).await;
    last_look_fails(&dirs, slow);
    status_until(&mut client, |s| {
        assert_eq!(s.unreached, None, "retired: {:?}", s.alerts);
        (s.alerts.iter())
            .any(|a| a.kind == AlertKind::StoreUnreached && a.data.only_copies == Some(1))
    })
    .await;
    let retired = catalog(&dirs.home).read(RetiredStores).unwrap();
    assert!(retired.is_empty());
}

/// Puts Proton Drive out of reach, as a put finds, until it is about to be
/// retired; then has the last look at it wait. Returns what holds it up.
async fn last_look_waits(client: &mut Client, dirs: &Dirs) -> [&'static str; 3] {
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    let own = dirs.home.with_file_name("own");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("new.pdf"), b"new").unwrap();
    client.add(&own).await.unwrap();
    status_until(client, |s| {
        s.alerts.iter().any(|a| a.kind == AlertKind::StoreRetiring)
    })
    .await;
    let slow = ["hold", "hang", "hang-download"];
    for held in slow {
        std::fs::write(dirs.account.join(held), b"").unwrap();
    }
    std::fs::remove_file(dirs.account.join("offline")).unwrap();
    let before = calls(dirs).len();
    until("the last look", || {
        (calls(dirs)[before..].iter())
            .any(|c| c.starts_with("filesystem download") && c.contains("/fridrive-store "))
    })
    .await;
    slow
}

/// Has the last look `slow` holds up fail after all.
fn last_look_fails(dirs: &Dirs, slow: [&str; 3]) {
    std::fs::write(dirs.account.join("fail-download"), b"fridrive-store").unwrap();
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    for held in slow {
        std::fs::remove_file(dirs.account.join(held)).unwrap();
    }
}

/// The last look before a Store is retired can take long: a Device removed
/// meanwhile may leave it the only Copy, and then it stays (#390).
#[tokio::test]
async fn a_store_left_the_only_copy_during_the_last_look_is_not_retired() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_REACH_MS", "100"),
        ("FRIDRIVE_RETIRE_MS", "5000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "5000"),
    ];
    let (_, a, b) = two_devices(&dirs, &env).await;
    let mut client = b.client().await;
    client.add_proton_store(FOLDER).await.unwrap();
    let rule = Rule {
        min_copies: 2,
        media: 1,
        offsite: 1,
    };
    a_holds_one_file(&dirs, &a, rule).await;
    every_version_has(&dirs.home, 1, 2).await;
    let a_id = this_device(&mut a.client().await).await;
    drop(a);

    let slow = last_look_waits(&mut client, &dirs).await;
    let cost = client.cost(&CostOf::Device(a_id.clone())).await.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (1, 0));
    client.remove_device(&a_id).await.unwrap();

    last_look_fails(&dirs, slow);
    status_until(&mut client, |s| {
        assert_eq!(s.unreached, None, "retired: {:?}", s.alerts);
        (s.alerts.iter())
            .any(|a| a.kind == AlertKind::StoreUnreached && a.data.only_copies == Some(1))
    })
    .await;
    let retired = catalog(&dirs.home).read(RetiredStores).unwrap();
    assert!(retired.is_empty());
}

#[tokio::test]
async fn what_a_killed_agent_left_of_a_transfer_goes_when_it_starts_again_and_nothing_else() {
    // An Agent of another home, in the middle of an upload throughout.
    let (dirs, other) = (dirs(), dirs());
    let mut uploads = Vec::new();
    let mut agents = Vec::new();
    for dirs in [&dirs, &other] {
        let agent = start(&dirs.home, &dirs.cli).await;
        let mut client = agent.client().await;
        needing_proton(&mut client).await;
        dirs.hold();
        std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
        client.add(&dirs.watched).await.unwrap();
        until("a pack going up", || uploading(&calls(dirs), false)).await;
        let calls = calls(dirs);
        let upload = (calls.iter()).find(|c| uploading(std::slice::from_ref(c), false));
        uploads.push(sent_from(upload.unwrap()));
        agents.push(agent);
    }
    let theirs = agents.pop().unwrap();
    // Killed, as by a crash.
    drop(agents);
    assert!(uploads[0].exists() && uploads[1].exists());
    // A link in what is left leads out of it.
    let outside = dirs.watched.with_file_name("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("mine.txt"), b"mine").unwrap();
    std::os::unix::fs::symlink(&outside, uploads[0].join("link")).unwrap();

    dirs.release();
    let _agent = start(&dirs.home, &dirs.cli).await;
    assert!(!uploads[0].exists());
    assert_eq!(std::fs::read(outside.join("mine.txt")).unwrap(), b"mine");
    every_version_has(&dirs.home, 1, 2).await;

    // The other's upload lost nothing: it ends as it would have.
    assert!(uploads[1].exists());
    other.release();
    every_version_has(&other.home, 1, 2).await;
    drop(theirs);
}

#[tokio::test]
async fn a_download_from_proton_that_fails_is_tried_again_after_a_wait_twice_as_long() {
    let dirs = dirs();
    let retry = Duration::from_millis(1000);
    let env = [MENDING[0], ("FRIDRIVE_RETRY_MS", "1000")];
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    // A folder under the pack's name: its download leaves no file.
    std::fs::remove_file(&pack.in_proton).unwrap();
    std::fs::create_dir(&pack.in_proton).unwrap();
    pack.damaged(&mut client, &dirs).await;
    // When each download was last not there yet, and first seen: from the
    // first of one to the second of the next is never less than the wait,
    // however late this looks.
    let deadline = Instant::now() + Duration::from_secs(60);
    let (mut before, mut seen) = (vec![Instant::now(); 3], Vec::new());
    while seen.len() < 3 {
        let now = Instant::now();
        assert!(now < deadline, "asked only {} times", seen.len());
        let asked = pack.asked(&dirs).min(3);
        seen.resize(asked.max(seen.len()), Instant::now());
        before[seen.len()..].fill(now);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(seen[1] - before[0] >= retry, "{:?}", seen[1] - before[0]);
    assert!(
        seen[2] - before[1] >= 2 * retry,
        "{:?}",
        seen[2] - before[1]
    );
    assert_eq!(unmended(&client.status().await.unwrap()), Some(false));

    std::fs::remove_dir(&pack.in_proton).unwrap();
    std::fs::write(&pack.in_proton, &pack.whole).unwrap();
    copies_are(&dirs.home, &[2]).await;
    assert!(pack.is_whole());
}

/// When Proton Drive is next asked about packs left unmended, as the Agent
/// of `home` keeps it.
fn asks(home: &Path) -> serde_json::Value {
    std::fs::read(home.join("asked-again.json"))
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

/// The one Proton Store's time to be listed next, in ms since the epoch.
fn listed_next(home: &Path) -> Option<u64> {
    asks(home)["list_at"].as_object()?.values().next()?.as_u64()
}

/// How long the one pack Proton gave damaged is not downloaded again for,
/// in ms.
fn damaged_wait(home: &Path) -> Option<u64> {
    let kept = asks(home);
    let packs = kept["damaged"].as_object()?.values().next()?;
    packs.as_object()?.values().next()?["wait"].as_u64()
}

fn now_ms() -> u64 {
    (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .unwrap()
        .as_millis() as u64
}

const DAY: u64 = 24 * 60 * 60 * 1000;

/// Has the Agent of `home`, stopped, find its wait to list Proton over, as
/// if a day went by, and with `copies` that to download damaged copies too.
fn a_day_later(home: &Path, copies: bool) {
    let mut kept = asks(home);
    for at in kept["list_at"].as_object_mut().unwrap().values_mut() {
        *at = 1.into();
    }
    if copies {
        for packs in kept["damaged"].as_object_mut().unwrap().values_mut() {
            for copy in packs.as_object_mut().unwrap().values_mut() {
                copy["until"] = 1.into();
            }
        }
    }
    std::fs::write(
        home.join("asked-again.json"),
        serde_json::to_vec(&kept).unwrap(),
    )
    .unwrap();
}

/// Saves File `n` and waits until its Version has its two Copies, so rounds
/// went by.
async fn rounds_go_by(client: &mut Client, dirs: &Dirs, n: usize) {
    let met = |copies: Vec<usize>| copies.iter().filter(|&&c| c >= 2).count();
    let before = met(copies(&dirs.home));
    std::fs::write(dirs.watched.join(format!("{n}.pdf")), noise(1000, n as u64)).unwrap();
    client.add(&dirs.watched).await.unwrap();
    until("a new Version's Copies", || {
        met(copies(&dirs.home)) > before
    })
    .await;
}

#[tokio::test]
async fn a_pack_proton_once_said_it_had_not_is_mended_from_it_a_day_later_whatever_restarts() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    std::fs::remove_file(&pack.in_proton).unwrap();
    pack.damaged(&mut client, &dirs).await;
    status_until(&mut client, |s| unmended(s) == Some(true)).await;
    until("the next ask kept", || listed_next(&dirs.home).is_some()).await;
    let asked = pack.asked(&dirs);
    let next = listed_next(&dirs.home).unwrap();
    assert!(next > now_ms() + DAY - 120_000 && next <= now_ms() + DAY);

    // There all along. Neither time nor a start asks before the day is over,
    // and no start puts it off.
    std::fs::write(&pack.in_proton, &pack.whole).unwrap();
    rounds_go_by(&mut client, &dirs, 2).await;
    drop(client);
    drop(agent);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    rounds_go_by(&mut client, &dirs, 3).await;
    assert_eq!(listed_next(&dirs.home), Some(next));
    assert_eq!(pack.asked(&dirs), asked);
    assert!(!pack.is_whole());
    drop(client);
    drop(agent);

    a_day_later(&dirs.home, false);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    copies_are(&dirs.home, &[2, 2, 2]).await;
    assert!(pack.is_whole());
    assert_eq!(unmended(&client.status().await.unwrap()), None);
    pack.reads_whole(&mut client, &dirs).await;
    assert_eq!(pack.asked(&dirs), asked + 1);
    until("nothing kept", || listed_next(&dirs.home).is_none()).await;
}

/// Each listing puts the next off by a day, so all that is asked for here
/// came of one.
#[tokio::test]
async fn one_listing_has_every_unmended_pack_it_shows_at_its_length_asked_for_and_no_other() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let mut given = Vec::new();
    for n in 1..=4 {
        given.push(given_to_proton(&mut client, &dirs, n).await);
    }
    for pack in &given {
        std::fs::remove_file(&pack.in_proton).unwrap();
        pack.damaged(&mut client, &dirs).await;
    }
    status_until(&mut client, |s| {
        unmended(s) == Some(true) && s.alerts.iter().any(|a| a.data.packs == Some(4))
    })
    .await;
    until("the next ask kept", || listed_next(&dirs.home).is_some()).await;
    drop(client);
    drop(agent);

    let asked = || given.iter().map(|p| p.asked(&dirs)).collect::<Vec<_>>();
    let before = asked();
    // The first two whole, the third cut short, the fourth not there.
    let [first, second, short, _] = &given[..] else {
        panic!("four packs")
    };
    std::fs::write(&first.in_proton, &first.whole).unwrap();
    std::fs::write(&second.in_proton, &second.whole).unwrap();
    std::fs::write(&short.in_proton, &short.whole[1..]).unwrap();
    a_day_later(&dirs.home, false);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    until("both mended", || first.is_whole() && second.is_whole()).await;
    let status = status_until(&mut client, |s| {
        s.alerts.iter().any(|a| a.data.packs == Some(2))
    })
    .await;
    assert_eq!(unmended(&status), Some(true));
    let more: Vec<usize> = asked().iter().zip(before).map(|(a, b)| a - b).collect();
    assert_eq!(more, [1, 1, 0, 0]);
    assert!(listed_next(&dirs.home).unwrap() > now_ms());
}

#[tokio::test]
async fn a_copy_proton_gave_damaged_is_downloaded_again_only_after_a_wait_twice_as_long() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    let mut bytes = pack.whole.clone();
    bytes[2000] ^= 0xff;
    std::fs::write(&pack.in_proton, &bytes).unwrap();
    pack.damaged(&mut client, &dirs).await;
    status_until(&mut client, |s| unmended(s) == Some(true)).await;
    until("the next ask kept", || listed_next(&dirs.home).is_some()).await;
    assert_eq!(damaged_wait(&dirs.home), Some(DAY));
    drop(client);
    drop(agent);

    // Due to be listed, but the copy was given damaged not long ago.
    a_day_later(&dirs.home, false);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    rounds_go_by(&mut client, &dirs, 2).await;
    assert_eq!(pack.asked(&dirs), 1);
    drop(client);
    drop(agent);

    a_day_later(&dirs.home, true);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    until("a wait twice as long", || {
        damaged_wait(&dirs.home) == Some(2 * DAY)
    })
    .await;
    assert_eq!(pack.asked(&dirs), 2);
    assert!(!pack.is_whole());
    drop(agent);

    // Whole there after all, it is still found once that wait is over.
    std::fs::write(&pack.in_proton, &pack.whole).unwrap();
    a_day_later(&dirs.home, true);
    let _agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    copies_are(&dirs.home, &[2, 2]).await;
    assert!(pack.is_whole());
    assert_eq!(pack.asked(&dirs), 3);
}

#[tokio::test]
async fn planning_goes_on_while_proton_is_listed_for_an_unmended_pack() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    std::fs::remove_file(&pack.in_proton).unwrap();
    pack.damaged(&mut client, &dirs).await;
    status_until(&mut client, |s| unmended(s) == Some(true)).await;
    until("the next ask kept", || listed_next(&dirs.home).is_some()).await;
    // A disk takes the new Versions, as listings may hold up Proton's own.
    client.add_store(&dirs.disk, true).await.unwrap();
    drop(client);
    drop(agent);
    std::fs::write(&pack.in_proton, &pack.whole).unwrap();
    std::fs::write(dirs.account.join("hang"), b"").unwrap();
    a_day_later(&dirs.home, false);

    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    client
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 1,
        })
        .await
        .unwrap();
    until("the listing begun", || {
        listed_next(&dirs.home).unwrap() > now_ms()
    })
    .await;
    rounds_go_by(&mut client, &dirs, 2).await;
    rounds_go_by(&mut client, &dirs, 3).await;
    assert!(!pack.is_whole());

    std::fs::remove_file(dirs.account.join("hang")).unwrap();
    every_version_has(&dirs.home, 3, 3).await;
    assert!(pack.is_whole());
    pack.reads_whole(&mut client, &dirs).await;
}

#[tokio::test]
async fn a_listing_of_proton_that_fails_is_made_again_in_an_hour_then_less_and_less_often() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    std::fs::remove_file(&pack.in_proton).unwrap();
    pack.damaged(&mut client, &dirs).await;
    status_until(&mut client, |s| unmended(s) == Some(true)).await;
    until("the next ask kept", || listed_next(&dirs.home).is_some()).await;
    drop(client);
    drop(agent);

    // Its folder without the Store's marker cannot be listed.
    let marker = dirs.proton().join("fridrive-store");
    std::fs::rename(&marker, dirs.account.join("marker")).unwrap();
    a_day_later(&dirs.home, false);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    listed_again_in(&dirs.home, DAY / 24).await;
    drop(agent);
    // Failing again and again, it waits twice as long each time.
    a_day_later(&dirs.home, false);
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    listed_again_in(&dirs.home, DAY / 12).await;
    drop(agent);
    // Up to a day.
    a_day_later(&dirs.home, false);
    let mut kept = asks(&dirs.home);
    for wait in kept["failing"].as_object_mut().unwrap().values_mut() {
        *wait = (DAY - 1).into();
    }
    std::fs::write(dirs.home.join("asked-again.json"), kept.to_string()).unwrap();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    listed_again_in(&dirs.home, DAY).await;
    drop(agent);

    // Answered, it has failed no more.
    std::fs::rename(dirs.account.join("marker"), &marker).unwrap();
    a_day_later(&dirs.home, false);
    let _agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    until("no failure kept", || {
        asks(&dirs.home)["failing"].as_object().unwrap().is_empty()
    })
    .await;
    assert!(!pack.is_whole());
}

/// Waits until Proton is to be listed again `wait` from now, and no sooner
/// than three quarters of it.
async fn listed_again_in(home: &Path, wait: u64) {
    until(&format!("listed again in {wait} ms"), || {
        // Kept only a round after what Proton answered is.
        listed_next(home)
            .is_some_and(|next| next > now_ms() + wait / 4 * 3 && next <= now_ms() + wait)
    })
    .await;
}

/// Another mode for a file or folder until dropped, so a test that fails
/// leaves nothing that cannot be deleted.
struct Mode(PathBuf, std::fs::Permissions);

impl Mode {
    fn set(path: &Path, mode: u32) -> Mode {
        use std::os::unix::fs::PermissionsExt;
        let before = std::fs::metadata(path).unwrap().permissions();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        Mode(path.to_owned(), before)
    }
}

impl Drop for Mode {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, self.1.clone());
    }
}

/// Has Proton left without the pack a first time, so it is left unmended,
/// then hold it again, a day later, with the Agent stopped.
async fn unmended_then_there(dirs: &Dirs) -> Given {
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, dirs, 1).await;
    std::fs::remove_file(&pack.in_proton).unwrap();
    pack.damaged(&mut client, dirs).await;
    status_until(&mut client, |s| unmended(s) == Some(true)).await;
    until("the next ask kept", || listed_next(&dirs.home).is_some()).await;
    drop(client);
    drop(agent);
    std::fs::write(&pack.in_proton, &pack.whole).unwrap();
    a_day_later(&dirs.home, false);
    pack
}

#[tokio::test]
async fn a_download_cut_off_is_made_again_within_an_hour_not_a_day() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let pack = given_to_proton(&mut client, &dirs, 1).await;
    std::fs::write(dirs.account.join("cut-pack"), b"").unwrap();
    pack.damaged(&mut client, &dirs).await;
    status_until(&mut client, |s| unmended(s) == Some(true)).await;
    until("the wait kept", || {
        damaged_wait(&dirs.home) == Some(DAY / 24)
    })
    .await;
    listed_again_in(&dirs.home, DAY / 24).await;
    drop(client);
    drop(agent);

    std::fs::remove_file(dirs.account.join("cut-pack")).unwrap();
    a_day_later(&dirs.home, true);
    let _agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    copies_are(&dirs.home, &[2]).await;
    assert!(pack.is_whole());
}

#[tokio::test]
async fn a_whole_copy_that_cannot_be_written_is_asked_for_again_within_an_hour() {
    let dirs = dirs();
    let pack = unmended_then_there(&dirs).await;
    let folder = pack.in_vault.parent().unwrap().to_owned();
    let before = pack.asked(&dirs);
    hang_downloads(&dirs);
    let _agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    until("asked again", || pack.asked(&dirs) > before).await;
    let _read_only = Mode::set(&folder, 0o500);
    if std::fs::write(folder.join("probe"), b"").is_ok() {
        eprintln!("skipped: run as root, which every permission lets through");
        return;
    }
    let_downloads_go(&dirs);
    listed_again_in(&dirs.home, DAY / 24).await;
    assert!(!pack.is_whole());
}

#[tokio::test]
async fn a_pack_unreadable_as_its_listing_comes_is_asked_for_again_within_an_hour() {
    let dirs = dirs();
    let pack = unmended_then_there(&dirs).await;
    std::fs::write(dirs.account.join("hang"), b"").unwrap();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    until("the listing begun", || {
        listed_next(&dirs.home).unwrap() > now_ms()
    })
    .await;
    let unreadable = Mode::set(&pack.in_vault, 0o000);
    if std::fs::File::open(&pack.in_vault).is_ok() {
        eprintln!("skipped: run as root, which every permission lets through");
        return;
    }
    std::fs::remove_file(dirs.account.join("hang")).unwrap();
    listed_again_in(&dirs.home, DAY / 24).await;
    drop(unreadable);
    drop(agent);

    a_day_later(&dirs.home, false);
    let _agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    copies_are(&dirs.home, &[2]).await;
    assert!(pack.is_whole());
}

#[tokio::test]
async fn a_store_left_out_as_its_listing_comes_is_listed_again_within_an_hour() {
    let dirs = dirs();
    let pack = unmended_then_there(&dirs).await;
    std::fs::write(dirs.account.join("hang"), b"").unwrap();
    // Left out for long once it fails.
    let env = [MENDING[0], ("FRIDRIVE_RETRY_MS", "600000")];
    let agent = start_with(&dirs.home, &dirs.cli, &env).await;
    let mut client = agent.client().await;
    until("the listing begun", || {
        listed_next(&dirs.home).unwrap() > now_ms()
    })
    .await;
    std::fs::write(dirs.account.join("offline"), b"").unwrap();
    std::fs::write(dirs.watched.join("2.pdf"), b"second").unwrap();
    client.add(&dirs.watched).await.unwrap();
    status_until(&mut client, |s| proton_of(s).failing.is_some()).await;
    // The listing answers, while the Store is still left out.
    std::fs::remove_file(dirs.account.join("offline")).unwrap();
    std::fs::remove_file(dirs.account.join("hang")).unwrap();
    listed_again_in(&dirs.home, DAY / 24).await;
    assert!(!pack.is_whole());
}

/// #254: the answer of one must not stand for the other, whichever is asked
/// first.
#[tokio::test]
async fn a_pack_one_proton_store_has_not_and_another_cannot_give_is_not_left_unmended() {
    for failing in [0, 1] {
        let dirs = dirs();
        let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
        let mut client = agent.client().await;
        needing_proton(&mut client).await;
        let other = "/my-files/Other";
        client.add_proton_store(other).await.unwrap();
        client
            .set_rule(Rule {
                min_copies: 3,
                media: 1,
                offsite: 2,
            })
            .await
            .unwrap();
        std::fs::write(dirs.watched.join("1.pdf"), noise(100_000, 1)).unwrap();
        client.add(&dirs.watched).await.unwrap();
        every_version_has(&dirs.home, 1, 3).await;
        let folders = [dirs.proton(), dirs.account.join("drive/my-files/Other")];
        let (name, whole) = packs(&folders[0]).remove(0);
        // One no longer has it; a folder under its name in the other makes
        // its download fail.
        for folder in &folders {
            std::fs::remove_file(folder.join(&name)).unwrap();
        }
        std::fs::create_dir(folders[failing].join(&name)).unwrap();
        let pack = Given {
            file: dirs.watched.join("1.pdf"),
            content: noise(100_000, 1),
            in_vault: (dirs.home.join("vault/packs")).join(name.split_once('-').unwrap().1),
            in_proton: folders[failing].join(&name),
            whole,
        };
        pack.damaged(&mut client, &dirs).await;
        // Both asked, in more tries than one.
        until("both asked again", || {
            pack.asked_in(&dirs, "/my-files/FriDrive/") >= 3
                && pack.asked_in(&dirs, "/my-files/Other/") >= 3
        })
        .await;
        assert_eq!(unmended(&client.status().await.unwrap()), Some(false));

        std::fs::remove_dir(&pack.in_proton).unwrap();
        std::fs::write(&pack.in_proton, &pack.whole).unwrap();
        copies_are(&dirs.home, &[3]).await;
        assert!(pack.is_whole());
        assert_eq!(unmended(&client.status().await.unwrap()), None);
    }
}

/// While a disk away may hold it whole, a pack is tried again and again;
/// the damaged copy Proton gave is not downloaded at each try.
#[tokio::test]
async fn a_copy_proton_gave_damaged_is_not_downloaded_at_each_try_while_a_disk_is_away() {
    let dirs = dirs();
    let agent = start_with(&dirs.home, &dirs.cli, &MENDING).await;
    let mut client = agent.client().await;
    needing_proton(&mut client).await;
    let first = given_to_proton(&mut client, &dirs, 1).await;
    let second = given_to_proton(&mut client, &dirs, 2).await;
    client.add_store(&dirs.disk, true).await.unwrap();
    std::fs::rename(&dirs.disk, dirs.disk.with_extension("away")).unwrap();
    status_until(&mut client, |s| {
        (s.stores.iter())
            .any(|s| matches!(s.kind, StoreEntry::LocalDisk { .. }) && s.failing.is_some())
    })
    .await;
    let mut bytes = first.whole.clone();
    bytes[2000] ^= 0xff;
    std::fs::write(&first.in_proton, &bytes).unwrap();
    // The second's download fails, once a try, which counts the tries.
    std::fs::remove_file(&second.in_proton).unwrap();
    std::fs::create_dir(&second.in_proton).unwrap();
    first.damaged(&mut client, &dirs).await;
    second.damaged(&mut client, &dirs).await;
    until("more tries", || second.asked(&dirs) >= 4).await;
    assert_eq!(first.asked(&dirs), 1);
    assert_eq!(unmended(&client.status().await.unwrap()), Some(false));
}

/// How many times the CLI was run for `command`.
fn runs(dirs: &Dirs, command: &str) -> usize {
    let calls = std::fs::read_to_string(dirs.account.join("calls")).unwrap();
    calls.lines().filter(|l| l.starts_with(command)).count()
}

/// How often `Unread` has the new Device check Proton Drive.
const EVERY_MS: u64 = 2_000;

/// A Library recovered from a Proton Store that holds a Copy of each of two
/// Versions, on a Device whose disk has no room to keep them in its Vault.
struct Unread {
    dirs: Dirs,
    home: PathBuf,
    /// The first Version's pack.
    first: String,
    /// The lost Device's Vault, as in the names of its Catalog Copies.
    lost: String,
    /// What the Agent logs.
    log: PathBuf,
    _agent: RunningAgent,
}

impl Unread {
    /// `spoil` is given the names of the lost Device's Catalog Copies once
    /// the new Device has read them, before it first checks the Store.
    async fn recovered(spoil: impl Fn(&Dirs, Vec<String>)) -> Unread {
        let dirs = dirs();
        let agent = start(&dirs.home, &dirs.cli).await;
        let mut client = agent.client().await;
        let phrase = client.init().await.unwrap().recovery_phrase;
        client.confirm_phrase().await.unwrap();
        client.add_proton_store(FOLDER).await.unwrap();
        let rule = Rule {
            min_copies: 2,
            media: 1,
            offsite: 1,
        };
        client.set_rule(rule).await.unwrap();
        std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
        client.add(&dirs.watched).await.unwrap();
        every_version_has(&dirs.home, 1, 2).await;
        let first = packs(&dirs.proton())[0].0.clone();
        std::fs::write(dirs.watched.join("later.pdf"), b"second").unwrap();
        every_version_has(&dirs.home, 2, 2).await;
        let key = std::fs::read(dirs.home.join("keys/library.key")).unwrap();
        let (key, library) = (key.try_into().unwrap(), library_id(&dirs.home));
        let deadline = Instant::now() + Duration::from_secs(60);
        while copies_in(&dirs.proton(), &key, library).await != [2, 2] {
            assert!(Instant::now() < deadline, "its Catalog Copy never came");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        drop(client);
        agent.stop(false).await;
        std::fs::remove_dir_all(&dirs.home).unwrap();

        let home = dirs.home.with_file_name("new");
        let log = dirs.home.with_file_name("log");
        let agent = started(
            &home,
            command(&home, &dirs.cli)
                .env("FRIDRIVE_KEEP_FREE_PERCENT", "100")
                .env("FRIDRIVE_PROTON_CHECK_MS", EVERY_MS.to_string())
                .envs(MENDING)
                .stderr(std::fs::File::create(&log).unwrap()),
        )
        .await;
        let mut client = agent.client().await;
        let recovered = client
            .recover_from(&phrase, &[], &[FOLDER.to_owned()])
            .await
            .unwrap();
        // The Store is this Device's to check only once the code is typed.
        let names = catalog_names(&dirs);
        let lost = writer(&names).to_owned();
        spoil(&dirs, names);
        let code = recovered.takeover.expect("a takeover waiting").code;
        client.approve(&code, None).await.unwrap();
        every_version_has(&home, 2, 1).await;
        Unread {
            dirs,
            home,
            first,
            lost,
            log,
            _agent: agent,
        }
    }

    /// Waits until `n` more checks count as done.
    async fn checked(&self, n: usize) {
        let kept = self.home.join("checked-stores.json");
        let store = store_of(&self.home, true).to_string();
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut last = first_kept_check(&kept, &store).await;
        let mut done = 0;
        while done < n {
            assert!(Instant::now() < deadline, "only {done} checks count");
            tokio::time::sleep(Duration::from_millis(20)).await;
            let now = kept_check(&kept, &store);
            done += usize::from(now != last);
            last = now;
        }
    }

    /// Once the checks settled, each comes as late as any other does, and
    /// reads each Catalog Copy once at most.
    async fn checks_cost_no_more(&self) {
        // The first come sooner, each after twice the wait before.
        self.checked(6).await;
        let since = Instant::now();
        // Each Catalog Copy of its own the Agent tries to put lists the
        // Store first; one more may have been listed for than put yet.
        let ran = || {
            let catalog = "filesystem download -f remove /my-files/FriDrive/catalog-";
            ["filesystem list", "filesystem upload", catalog].map(|c| runs(&self.dirs, c))
        };
        let before = ran();
        self.checked(3).await;
        let after = ran();
        let due = since.elapsed().as_millis() as usize / EVERY_MS as usize + 1;
        let [listed, put, read] = std::array::from_fn(|n| after[n] - before[n]);
        assert!(
            listed <= 2 * due + put + 1 && read <= catalog_names(&self.dirs).len() * due,
            "{listed} listings, {put} uploads and {read} Catalog Copies read in {due} checks"
        );
    }
}

/// The names of the Catalog Copies' packs in the Proton folder.
fn catalog_names(dirs: &Dirs) -> Vec<String> {
    let mut names = names(&dirs.proton());
    names.retain(|name| name.starts_with("catalog-"));
    names
}

#[tokio::test]
async fn a_catalog_copy_a_lost_device_left_half_put_costs_no_more_proton_checks() {
    // The Device was lost while it put its Catalog Copy whole again: one of
    // the next generation's two parts is there.
    let half = |dirs: &Dirs, names: &[String]| {
        let lost = writer(names);
        (dirs.proton()).join(format!("catalog-{lost}-00000099-000-001-002.pack"))
    };
    let t = Unread::recovered(|dirs, names| {
        std::fs::write(half(dirs, &names), b"half").unwrap();
    })
    .await;
    // The one before it knows every pack there, so a pack gone is found.
    std::fs::remove_file(t.dirs.proton().join(&t.first)).unwrap();
    one_lost(&t.home).await;
    t.checks_cost_no_more().await;
    assert_eq!(copies(&t.home).iter().sum::<usize>(), 1);
}

#[tokio::test]
async fn a_proton_store_none_of_whose_catalog_copies_reads_costs_no_more_checks() {
    // The lost Device's are damaged, and the Store takes none of this one's.
    let t = Unread::recovered(|dirs, names| {
        std::fs::write(dirs.account.join("no-catalog"), b"").unwrap();
        for name in names {
            std::fs::write(dirs.proton().join(name), b"damaged").unwrap();
        }
    })
    .await;
    std::fs::remove_file(t.dirs.proton().join(&t.first)).unwrap();
    t.checks_cost_no_more().await;
    // Neither Copy can be told from one that lost its pack: they wait.
    assert_eq!(copies(&t.home), [0, 0]);
    let status = t._agent.client().await.status().await.unwrap();
    assert_eq!(proton_of(&status).unchecked.as_ref().unwrap().copies, 2);
    let said = std::fs::read_to_string(&t.log).unwrap();
    assert_eq!(said.matches("cannot be checked").count(), 1, "{said}");
}

/// Of the Copies that wait as the lost Device's Catalog Copies read damaged,
/// those whose packs are there count again once these read, and the others are
/// recorded lost.
#[tokio::test]
async fn a_catalog_copy_proton_gives_damaged_for_a_while_costs_no_upload() {
    let t = Unread::recovered(|dirs, names| {
        for name in names {
            let path = dirs.proton().join(name);
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[100] ^= 1;
            std::fs::write(&path, bytes).unwrap();
        }
    })
    .await;
    let mut client = t._agent.client().await;
    let left = |s: &Status| proton_of(s).unchecked.as_ref().map(|u| u.copies);
    status_until(&mut client, |s| left(s) == Some(2)).await;
    assert_eq!(copies(&t.home), [0, 0]);
    std::fs::remove_file(t.dirs.proton().join(&t.first)).unwrap();
    let data = || {
        let mut names: Vec<_> = packs(&t.dirs.proton()).into_iter().map(|p| p.0).collect();
        names.retain(|name| !name.starts_with("mail-"));
        names
    };
    let before = data();
    for name in catalog_names(&t.dirs) {
        if !name.contains(&t.lost) {
            continue;
        }
        let path = t.dirs.proton().join(name);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[100] ^= 1;
        std::fs::write(&path, bytes).unwrap();
    }
    one_lost(&t.home).await;
    status_until(&mut client, |s| {
        left(s).is_none() && proton_of(s).copies_waiting == 0
    })
    .await;
    assert_eq!(data(), before);
}

/// The id of the lost Device's Vault, as in the `names` of its Catalog
/// Copies' packs.
fn writer(names: &[String]) -> &str {
    names[0].split('-').nth(1).unwrap()
}

/// Waits until one of the two Copies in Proton Drive is recorded lost.
async fn one_lost(home: &Path) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while copies(home).iter().sum::<usize>() != 1 {
        assert!(Instant::now() < deadline, "the Copy still counts");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn while_proton_fails_to_give_a_catalog_copy_it_shows_so_and_still_takes_and_mends_packs() {
    let t = Unread::recovered(|dirs, names| {
        std::fs::write(dirs.account.join("fail-download"), writer(&names)).unwrap();
    })
    .await;
    std::fs::remove_file(t.dirs.proton().join(&t.first)).unwrap();
    let failing = |s: &Status| {
        let failing = proton_of(s).failing.clone()?;
        let unread = failing.kind == FailingKind::Unchecked && failing.why.contains("no answer");
        unread.then_some(failing.since_ms)
    };
    let mut client = t._agent.client().await;
    let status = status_until(&mut client, |s| failing(s).is_some()).await;
    let since_ms = failing(&status);

    let read = format!(
        "filesystem download -f remove /my-files/FriDrive/catalog-{}",
        t.lost
    );
    let ran = || [&read, "filesystem list", "filesystem upload"].map(|c| runs(&t.dirs, c));
    let (since, before) = (Instant::now(), ran());
    let kept = t.home.join("checked-stores.json");
    let store = store_of(&t.home, true).to_string();
    let checked = kept_check(&kept, &store);

    // The check is tried again 200 ms after it first failed, then twice as
    // long each time: of six tries more the last comes 6.4 s after the
    // fifth, and that 3.2 s after the fourth, where one every 200 ms would
    // take 1.2 s. Each try lists twice, and so may each put.
    until("6 tries more", || ran()[0] >= before[0] + 6).await;
    let took = since.elapsed();
    let [tries, listed, put] = std::array::from_fn(|n| ran()[n] - before[n]);
    assert!(
        took > Duration::from_millis(9_600) && listed <= 2 * (tries + put) + 2,
        "{tries} tries, {listed} listings and {put} uploads in {took:?}"
    );

    // A new File's pack is put all the same, not only once the check is
    // tried again 12.8 s later, and counts.
    let there = packs(&t.dirs.proton());
    let folder = t.home.with_file_name("new-watched");
    std::fs::create_dir(&folder).unwrap();
    let (file, content) = (folder.join("photo.jpg"), noise(100_000, 1));
    std::fs::write(&file, &content).unwrap();
    client.add(&folder).await.unwrap();
    let saved = Instant::now();
    let counted = || copies(&t.home).iter().sum::<usize>();
    until("the new Copy", || counted() == 4).await;
    assert!(saved.elapsed() < Duration::from_secs(10), "put only late");
    let mut new = packs(&t.dirs.proton());
    new.retain(|pack| !there.contains(pack) && !pack.0.starts_with("mail-"));
    let [(name, whole)] = &new[..] else {
        panic!("one pack for one File")
    };
    assert_eq!(failing(&client.status().await.unwrap()), since_ms);

    // And a pack of the Vault is mended from there.
    let pack = Given {
        file,
        content,
        in_vault: (t.home.join("vault/packs")).join(name.split_once('-').unwrap().1),
        in_proton: t.dirs.proton().join(name),
        whole: whole.clone(),
    };
    pack.damaged(&mut client, &t.dirs).await;
    until("the pack mended", || pack.is_whole()).await;
    until("the mended Copy", || counted() == 4).await;
    pack.reads_whole(&mut client, &t.dirs).await;
    assert_eq!(failing(&client.status().await.unwrap()), since_ms);

    // No such check counts as done, and nothing is lost. It is said once.
    assert_eq!(kept_check(&kept, &store), checked);
    assert_eq!(counted(), 4);
    assert_eq!(failing(&client.status().await.unwrap()), since_ms);
    let said = std::fs::read_to_string(&t.log).unwrap();
    assert_eq!(said.matches("cannot be checked").count(), 1, "{said}");

    // Once it answers, the check goes through and finds the pack gone.
    std::fs::remove_file(t.dirs.account.join("fail-download")).unwrap();
    until("the lost Copy", || counted() == 3).await;
    status_until(&mut client, |s| proton_of(s).failing.is_none()).await;
}

#[tokio::test]
async fn a_catalog_copy_of_its_own_half_put_does_not_put_a_proton_check_off() {
    let t = Unread::recovered(|_, _| {}).await;
    // This Device is putting its Catalog Copy whole: one of two parts is
    // there. The lost Device's are read again, as it has one pack more.
    let deadline = Instant::now() + Duration::from_secs(60);
    let lost = t.lost.clone();
    let own = loop {
        let names = catalog_names(&t.dirs);
        if let Some(name) = names.iter().find(|name| !name.contains(&lost)) {
            break writer(std::slice::from_ref(name)).to_owned();
        }
        assert!(Instant::now() < deadline, "no Catalog Copy of its own");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    for part in [
        format!("catalog-{own}-00000099-000-001-002.pack"),
        format!("catalog-{lost}-00000000-000-001-001.pack"),
    ] {
        std::fs::write(t.dirs.proton().join(part), b"half").unwrap();
    }
    t.checked(2).await;
    std::fs::remove_file(t.dirs.proton().join(&t.first)).unwrap();
    one_lost(&t.home).await;
}
