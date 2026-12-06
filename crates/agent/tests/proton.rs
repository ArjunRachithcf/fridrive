//! A Proton Drive Store, through a real Agent and a fake Proton Drive CLI
//! (`crates/store/tests/fake-proton-drive`): no test reaches a real Proton
//! account.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{Catalog, Db, DeviceKey, Jobs, LibraryId, Placements, SystemClock};
use fridrive_protocol::{
    Client, ClientError, RpcError, Rule, Status, StoreEntry, StoreStatus, socket_path,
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

/// Starts an Agent that reaches Proton Drive through `cli`, closes the
/// pack being filled as soon as a move needs it and tries a failed Store
/// again soon.
async fn start(home: &Path, cli: &Path) -> RunningAgent {
    start_with(home, cli, &[]).await
}

/// `start`, with more of the Agent's environment.
async fn start_with(home: &Path, cli: &Path, env: &[(&str, &str)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .envs(env.iter().copied())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PROTON_CLI", cli)
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .env("FRIDRIVE_RETRY_MS", "200")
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

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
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
            offsite: true,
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
            offsite: true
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
            offsite: true,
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
            offsite: true,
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
            offsite: true,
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
            offsite: true,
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

fn library_id(home: &Path) -> LibraryId {
    let key = std::fs::read(home.join("keys/library.key")).unwrap();
    let derived = blake3::derive_key("fridrive 2026 library id", &key);
    LibraryId(derived[..16].try_into().unwrap())
}
