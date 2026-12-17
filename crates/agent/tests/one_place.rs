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
use fridrive_protocol::{Client, ClientError, Next, Reason, RpcError, Rule, Status, socket_path};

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
            // The folder they all share is an external disk.
            .env("FRIDRIVE_TEST_DISKS", home.with_file_name("shared"))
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

/// The message of a refusal of a place that is already another current
/// Device's Store, which says so as its reason, with that Device and Store.
fn invalid<T: std::fmt::Debug>(result: Result<T, ClientError>) -> String {
    match result {
        Err(ClientError::Rpc(e)) if e.code == RpcError::INVALID_PARAMS => {
            assert_eq!(e.reason(), Reason::StoreOfAnotherDevice, "{}", e.message);
            let data = e.data.unwrap();
            assert!(data.device.is_some() && data.store.is_some(), "{data:?}");
            e.message
        }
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

fn busy<T: std::fmt::Debug>(result: Result<T, ClientError>) -> RpcError {
    match result {
        Err(ClientError::Rpc(e)) if e.code == RpcError::BUSY => {
            assert_eq!(e.reason(), Reason::StoreNotHereYet, "{}", e.message);
            e
        }
        other => panic!("expected BUSY, got {other:?}"),
    }
}

/// Why `place`, added by the Device in `home`, is not taken yet.
fn not_yet(place: &str, home: &Path) -> String {
    format!(
        "{place} is already a Store of this Library, added by Device {device}, whose \
         record of it has not reached this Device yet; its Copies count once. \
         Try again once that Device has synced with this one; if it is gone for \
         good, remove that Device and add the place again",
        device = device_of(home)
    )
}

/// The marker that a Store id minted by the Device whose key is `device`
/// gives a folder of the Library in `home`. It repeats how the Agent mints
/// Store ids: that form is held in every marker, so it never changes.
fn minted_marker(home: &Path, device: &[u8]) -> String {
    let hash = blake3::derive_key("fridrive 2026 store minted by", device);
    let mut id = StoreId::new().0;
    id[..8].copy_from_slice(&hash[..8]);
    id[6] = 0x80 | (hash[6] & 0x0f);
    id[8] = 0x80 | (id[8] & 0x3f);
    format!("{} {}", library_id(home), StoreId(id))
}

/// Two Devices where A added the shared folder and the Proton folder while
/// B was away, and B is back while A is away (#128). Returns B and the
/// shared folder's marker.
async fn added_while_away(dirs: &Dirs) -> (RunningAgent, String) {
    let mut agents = devices(dirs).await;
    drop(agents.pop());
    let mut a = agents[0].client().await;
    a.add_store(&dirs.shared, true).await.unwrap();
    a.add_proton_store(FOLDER).await.unwrap();
    let marker = std::fs::read_to_string(dirs.shared.join("fridrive-store")).unwrap();
    drop(a);
    drop(agents.pop());
    (start(&dirs.homes[1], &dirs.cli).await, marker)
}

/// Before A's Store records reach B, B finds A's markers in the shared
/// folder and the Proton folder, is told to wait for A, records no Store of
/// its own and changes neither marker. Once they sync, both Stores are A's.
#[tokio::test]
async fn a_place_another_device_added_waits_for_its_store_to_reach_this_one() {
    let dirs = dirs(2);
    let (a_home, b_home) = (&dirs.homes[0], &dirs.homes[1]);
    let (b, marker) = added_while_away(&dirs).await;

    let why = busy(b.client().await.add_store(&dirs.shared, true).await);
    assert_eq!(
        why.message,
        not_yet(&dirs.shared.display().to_string(), a_home)
    );
    // The step for a Device gone for good is said as data (ADR 0026).
    let remove_a = Next::RemoveDevice {
        device: device_of(a_home),
    };
    assert_eq!(why.next_step(), Some(&remove_a));
    let why = busy(b.client().await.add_proton_store(FOLDER).await);
    assert_eq!(
        why.message,
        not_yet(&format!("{FOLDER} in Proton Drive"), a_home)
    );
    assert_eq!(why.next_step(), Some(&remove_a));
    assert_eq!(stores_beyond_vaults(b_home), vec![]);
    assert_eq!(
        std::fs::read_to_string(dirs.shared.join("fridrive-store")).unwrap(),
        marker
    );

    let _a = start(a_home, &dirs.cli).await;
    for home in [a_home, b_home] {
        for store in knows_stores(home, 2).await {
            assert_eq!(store.kind.device().to_string(), device_of(a_home));
        }
    }
}

/// A place is not lost when the Device that added it is removed (or
/// replaced, which removes it) before its record reached anyone: B takes
/// up its markers as they are.
#[tokio::test]
async fn a_place_a_removed_device_added_is_taken_up() {
    let dirs = dirs(2);
    let (a_home, b_home) = (&dirs.homes[0], &dirs.homes[1]);
    let (b, marker) = added_while_away(&dirs).await;
    let mut b = b.client().await;
    busy(b.add_store(&dirs.shared, true).await);

    b.remove_device(&device_of(a_home)).await.unwrap();
    b.add_store(&dirs.shared, true).await.unwrap();
    b.add_proton_store(FOLDER).await.unwrap();
    let stores = stores_beyond_vaults(b_home);
    assert_eq!(stores.len(), 2, "{stores:?}");
    for store in &stores {
        assert_eq!(store.kind.device().to_string(), device_of(b_home));
    }
    assert!(
        stores
            .iter()
            .any(|s| marker.ends_with(&s.store.to_string()))
    );
    assert_eq!(
        std::fs::read_to_string(dirs.shared.join("fridrive-store")).unwrap(),
        marker
    );
}

/// A Store whose Device was removed after its record reached the others is
/// taken over by the Device that adds its place, Copies and all, rather
/// than refused for good naming a Device that is gone (#127).
#[tokio::test]
async fn a_store_whose_device_was_removed_is_taken_over() {
    let dirs = dirs(2);
    let mut agents = devices(&dirs).await;
    let (a_home, b_home) = (&dirs.homes[0], &dirs.homes[1]);
    let mut a = agents[0].client().await;
    a.add_store(&dirs.shared, true).await.unwrap();
    a.add_proton_store(FOLDER).await.unwrap();
    let before = knows_stores(b_home, 2).await;
    drop(a);
    drop(agents.remove(0));

    let mut b = agents[0].client().await;
    b.remove_device(&device_of(a_home)).await.unwrap();
    b.add_store(&dirs.shared, true).await.unwrap();
    b.add_proton_store(FOLDER).await.unwrap();
    let after = stores_beyond_vaults(b_home);
    assert_eq!(
        (after.iter()).map(|s| s.store).collect::<Vec<_>>(),
        (before.iter()).map(|s| s.store).collect::<Vec<_>>()
    );
    for store in &after {
        assert_eq!(store.kind.device().to_string(), device_of(b_home));
    }
}

/// A Device takes up a marker it minted itself and never recorded (it
/// stopped in between), and one minted by a Device it never heard of.
#[tokio::test]
async fn a_marker_minted_here_or_by_an_unknown_device_is_taken_up() {
    let dirs = dirs(1);
    let agents = devices(&dirs).await;
    let home = &dirs.homes[0];
    let device = data_encoding::HEXLOWER
        .decode(device_of(home).as_bytes())
        .unwrap();
    let other = dirs.shared.parent().unwrap().join("other");
    std::fs::create_dir(&other).unwrap();
    let own = minted_marker(home, &device);
    let unknown = minted_marker(home, &[7; 32]);
    std::fs::write(dirs.shared.join("fridrive-store"), &own).unwrap();
    std::fs::write(other.join("fridrive-store"), &unknown).unwrap();

    let mut client = agents[0].client().await;
    client.add_store(&dirs.shared, true).await.unwrap();
    client.add_store(&other, true).await.unwrap();
    let mut recorded: Vec<String> = (stores_beyond_vaults(home).iter())
        .map(|s| format!("{} {}", library_id(home), s.store))
        .collect();
    recorded.sort();
    let mut markers = vec![own, unknown];
    markers.sort();
    assert_eq!(recorded, markers);
}
