//! One place is one Store (ADR 0022 P3): a folder or Proton folder that
//! several Devices could reach is a Store of the one that added it, and its
//! Copies count once. Through real Agents, a shared temporary folder (as a
//! NAS share would be) and the fake Proton Drive CLI
//! (`crates/store/tests/fake-proton-drive`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, LibraryId, Placements, StoreId, StoreKind, StoreRecord, Stores,
    SystemClock,
};
use fridrive_protocol::{Client, ClientError, RpcError, Rule, Status, socket_path};

struct RunningAgent {
    child: Child,
    socket: PathBuf,
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn start(home: &Path, cli: &Path) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PROTON_CLI", cli)
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_SYNC_MS", "200")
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

/// Homes for `n` Devices, a folder A watches, a folder they all share and
/// a fake Proton Drive account they all sign in to.
struct Dirs {
    _root: tempfile::TempDir,
    homes: Vec<PathBuf>,
    watched: PathBuf,
    shared: PathBuf,
    cli: PathBuf,
}

const FOLDER: &str = "/my-files/FriDrive";

fn dirs(n: usize) -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let account = real.join("account");
    let dirs = Dirs {
        homes: (0..n).map(|i| real.join(format!("home{i}"))).collect(),
        watched: real.join("watched"),
        shared: real.join("shared"),
        cli: account.join("proton-drive"),
        _root: root,
    };
    for dir in [&dirs.watched, &dirs.shared, &account] {
        std::fs::create_dir(dir).unwrap();
    }
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/tests/fake-proton-drive");
    std::os::unix::fs::symlink(fake, &dirs.cli).unwrap();
    std::fs::write(account.join("signed-in"), b"").unwrap();
    dirs
}

/// A Library founded by the first Device of `dirs`, every other one joined
/// through it, all in sync.
async fn devices(dirs: &Dirs) -> Vec<RunningAgent> {
    let a = start(&dirs.homes[0], &dirs.cli).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let mut agents = vec![a];
    for home in &dirs.homes[1..] {
        let other = start(home, &dirs.cli).await;
        let mut client = other.client().await;
        let ticket = a_client.invite().await.unwrap().ticket;
        let code = client.join(&ticket).await.unwrap().code;
        a_client.approve(&code, None).await.unwrap();
        client.join_finish().await.unwrap();
        agents.push(other);
    }
    for agent in &agents {
        status_until(&mut agent.client().await, |s| {
            s.devices == dirs.homes.len() as u64
        })
        .await;
    }
    agents
}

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

fn library_id(home: &Path) -> LibraryId {
    let key = std::fs::read(home.join("keys/library.key")).unwrap();
    let derived = blake3::derive_key("fridrive 2026 library id", &key);
    LibraryId(derived[..16].try_into().unwrap())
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

fn device_of(home: &Path) -> String {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    let key = iroh::SecretKey::from_bytes(&key.try_into().unwrap()).public();
    data_encoding::HEXLOWER.encode(key.as_bytes())
}

/// The Stores the Catalog in `home` records, besides the Vaults.
fn stores_beyond_vaults(home: &Path) -> Vec<StoreRecord> {
    let stores = catalog(home).read(Stores).unwrap();
    (stores.into_iter())
        .filter(|s| !matches!(s.kind, StoreKind::Vault { .. }))
        .collect()
}

/// Waits until the Catalog in `home` records `n` Stores besides the Vaults.
async fn knows_stores(home: &Path, n: usize) -> Vec<StoreRecord> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let stores = stores_beyond_vaults(home);
        if stores.len() == n {
            return stores;
        }
        assert!(Instant::now() < deadline, "the Stores are {stores:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn invalid<T: std::fmt::Debug>(result: Result<T, ClientError>) -> String {
    match result {
        Err(ClientError::Rpc(RpcError {
            code: RpcError::INVALID_PARAMS,
            message,
        })) => message,
        other => panic!("expected INVALID_PARAMS, got {other:?}"),
    }
}

#[tokio::test]
async fn a_second_device_cannot_add_a_shared_folder_that_is_already_a_store() {
    let dirs = dirs(2);
    let agents = devices(&dirs).await;
    let (a_home, b_home) = (&dirs.homes[0], &dirs.homes[1]);
    agents[0]
        .client()
        .await
        .add_store(&dirs.shared, true)
        .await
        .unwrap();
    knows_stores(b_home, 1).await;

    // Asked or not to add it on the same disk, the place is refused first.
    for same_disk in [true, false] {
        let why = invalid(
            agents[1]
                .client()
                .await
                .add_store(&dirs.shared, same_disk)
                .await,
        );
        assert_eq!(
            why,
            format!(
                "{} is already a Store of this Library, reached by Device {}; \
                 its Copies count once",
                dirs.shared.display(),
                device_of(a_home)
            )
        );
    }

    for home in [a_home, b_home] {
        let stores = stores_beyond_vaults(home);
        assert_eq!(stores.len(), 1, "{stores:?}");
        assert_eq!(
            stores[0].kind,
            StoreKind::LocalDisk {
                device: stores[0].kind.device(),
                path: dirs.shared.clone()
            }
        );
        assert_eq!(stores[0].kind.device().to_string(), device_of(a_home));
    }
    // A may still add it again, as when its drive is mounted elsewhere.
    agents[0]
        .client()
        .await
        .add_store(&dirs.shared, true)
        .await
        .unwrap();
    assert_eq!(stores_beyond_vaults(a_home).len(), 1);
}

#[tokio::test]
async fn a_second_device_cannot_add_a_proton_folder_that_is_already_a_store() {
    let dirs = dirs(2);
    let agents = devices(&dirs).await;
    let (a_home, b_home) = (&dirs.homes[0], &dirs.homes[1]);
    agents[0]
        .client()
        .await
        .add_proton_store(FOLDER)
        .await
        .unwrap();
    knows_stores(b_home, 1).await;

    let why = invalid(agents[1].client().await.add_proton_store(FOLDER).await);
    assert_eq!(
        why,
        format!(
            "{FOLDER} in Proton Drive is already a Store of this Library, reached by \
             Device {}; its Copies count once",
            device_of(a_home)
        )
    );

    for home in [a_home, b_home] {
        let stores = stores_beyond_vaults(home);
        assert_eq!(stores.len(), 1, "{stores:?}");
        assert!(
            matches!(&stores[0].kind, StoreKind::Proton { folder, .. } if folder == FOLDER),
            "{stores:?}"
        );
        assert_eq!(stores[0].kind.device().to_string(), device_of(a_home));
    }
    agents[0]
        .client()
        .await
        .add_proton_store(FOLDER)
        .await
        .unwrap();
    assert_eq!(stores_beyond_vaults(a_home).len(), 1);
}

#[tokio::test]
async fn with_three_devices_a_copy_in_a_shared_store_counts_once_everywhere() {
    let dirs = dirs(3);
    let agents = devices(&dirs).await;
    let mut a = agents[0].client().await;
    a.add_store(&dirs.shared, true).await.unwrap();
    let [shared] = &knows_stores(&dirs.homes[2], 1).await[..] else {
        unreachable!()
    };
    knows_stores(&dirs.homes[1], 1).await;
    for other in &agents[1..] {
        let why = invalid(other.client().await.add_store(&dirs.shared, true).await);
        assert!(why.contains("its Copies count once"), "{why}");
    }
    a.set_rule(Rule {
        min_copies: 2,
        media: 2,
        offsite: 0,
    })
    .await
    .unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"a tax return").unwrap();
    a.add(&dirs.watched).await.unwrap();

    let a_vault: StoreId = (catalog(&dirs.homes[0]).read(Stores).unwrap().into_iter())
        .find(|s| {
            matches!(s.kind, StoreKind::Vault { .. })
                && s.kind.device().to_string() == device_of(&dirs.homes[0])
        })
        .unwrap()
        .store;
    let mut held = vec![a_vault, shared.store];
    held.sort();
    for (home, agent) in dirs.homes.iter().zip(&agents) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let placements = catalog(home).read(Placements).unwrap();
            if let [one] = &placements[..] {
                let mut stores = one.stores.clone();
                stores.sort();
                if stores == held {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "the Copies are {placements:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Two Copies meet a Rule of two: the shared Store's counts once.
        status_until(&mut agent.client().await, |s| {
            s.files_short == 0 && s.rule.is_some()
        })
        .await;
        assert_eq!(stores_beyond_vaults(home).len(), 1);
    }
}

/// Before A's Store records reach B (#128): B finds A's markers in the
/// shared folder and the Proton folder, records no Store of its own, and
/// changes neither marker. Once they sync, both Stores are A's.
#[tokio::test]
async fn a_place_another_device_added_is_refused_before_its_store_reaches_this_one() {
    let dirs = dirs(2);
    let mut agents = devices(&dirs).await;
    let (a_home, b_home) = (&dirs.homes[0], &dirs.homes[1]);
    // B is away while A adds both places, and A is away while B tries.
    drop(agents.pop());
    let mut a = agents[0].client().await;
    a.add_store(&dirs.shared, true).await.unwrap();
    a.add_proton_store(FOLDER).await.unwrap();
    let marker = std::fs::read_to_string(dirs.shared.join("fridrive-store")).unwrap();
    drop(a);
    drop(agents.pop());
    let b = start(b_home, &dirs.cli).await;

    let why = invalid(b.client().await.add_store(&dirs.shared, true).await);
    assert_eq!(
        why,
        format!(
            "{} is already a Store of this Library, added by a Device this one \
             has not heard from since; its Copies count once",
            dirs.shared.display()
        )
    );
    let why = invalid(b.client().await.add_proton_store(FOLDER).await);
    assert_eq!(
        why,
        format!(
            "{FOLDER} in Proton Drive is already a Store of this Library, added by a \
             Device this one has not heard from since; its Copies count once"
        )
    );
    assert_eq!(stores_beyond_vaults(b_home), vec![]);
    assert_eq!(
        std::fs::read_to_string(dirs.shared.join("fridrive-store")).unwrap(),
        marker
    );

    let _a = start(a_home, &dirs.cli).await;
    for home in [a_home, b_home] {
        let stores = knows_stores(home, 2).await;
        for store in stores {
            assert_eq!(store.kind.device().to_string(), device_of(a_home));
        }
    }
}
