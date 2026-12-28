//! `recover` through real Agents: once every Device is lost, the Recovery
//! phrase and the Stores give back every File, its Versions and their
//! contents, on a new Device.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Fact, LibraryId, OpBatch, Origin, Placements, StoreId, StoreKind,
    Stores, SystemClock,
};
use fridrive_protocol::{
    AlertKind, Approve, Client, ClientError, CostOf, FailingKind, Health, Reason, RpcError, Rule,
    Status, StoreEntry, StoreStatus, socket_path,
};
use fridrive_store::{CatalogCopy, LocalDisk, add_to_catalog, catalog_copies, put_catalog};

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

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

/// Starts an Agent that closes packs and puts the Catalog's Copies at once.
async fn start(home: &Path) -> RunningAgent {
    start_with(home, "0").await
}

/// Starts an Agent that puts the Catalog's Copies on the schedule
/// `catalog_wait_ms`.
async fn start_with(home: &Path, catalog_wait_ms: &str) -> RunningAgent {
    start_env(home, &[("FRIDRIVE_CATALOG_WAIT_MS", catalog_wait_ms)]).await
}

/// Starts an Agent that closes packs and puts the Catalog's Copies at
/// once, with more of its environment, or other values.
async fn start_env(home: &Path, env: &[(&str, &str)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .envs(env.iter().copied())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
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

fn rpc_error(err: ClientError) -> RpcError {
    match err {
        ClientError::Rpc(error) => error,
        other => panic!("expected an RPC error, got {other}"),
    }
}

/// How many Versions the Catalog Copies in `disk` hold with at least
/// `copies` Copies each.
async fn versions_in(disk: &Path, key: &[u8; 32], copies: usize) -> usize {
    let Some(marker) = LocalDisk::id_in(disk).unwrap() else {
        return 0;
    };
    let Ok(found) = catalog_copies(&LocalDisk::open(disk.to_owned(), &marker), key) else {
        return 0;
    };
    let library = library_id(key);
    let catalog = Catalog::open(
        Db::Memory,
        library,
        DeviceKey::from_bytes(&[42; 32]),
        Arc::new(SystemClock),
    )
    .unwrap();
    for copy in found.copies {
        let ops = OpBatch::from_bytes(&copy.catalog).unwrap();
        let founders = ops.founders(library);
        let approvals = founders
            .into_iter()
            .map(|device| Fact::DeviceApproved { device })
            .collect();
        catalog.record(Origin::User, approvals).await.unwrap();
        catalog.merge(ops).await.unwrap();
    }
    let placements = catalog.read(Placements).unwrap();
    placements
        .iter()
        .filter(|p| p.stores.len() >= copies)
        .count()
}

async fn until_both_hold(disks: [&Path; 2], key: &[u8; 32], versions: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    for disk in disks {
        while versions_in(disk, key, 3).await != versions {
            assert!(
                Instant::now() < deadline,
                "{} never held {versions} Versions",
                disk.display()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// Waits until the Catalog Copies in `disk` hold `versions` Versions with two
/// Copies each.
async fn until_held(disk: &Path, key: &[u8; 32], versions: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while versions_in(disk, key, 2).await != versions {
        assert!(
            Instant::now() < deadline,
            "no Catalog Copy with {versions} came"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The names of the Catalog Copy packs in `disk`, with their contents. What an
/// Agent killed while it put one left behind is none (its name ends in
/// `.partial`), and a Store passes it over too.
fn catalog_packs(disk: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut packs = Vec::new();
    for entry in std::fs::read_dir(disk).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name.starts_with("catalog-") && name.ends_with(".pack") {
            packs.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
    packs
}

/// Puts a pack of `bytes` in a disk that an Agent checks, whole at once as a
/// Store does: written beside the disk, then renamed to `to`. A check that read
/// half of a new Catalog Copy would go by an older one, rightly, and not read
/// again while the disk lists the same names.
fn put_whole(to: &Path, bytes: &[u8]) {
    let aside = to.parent().unwrap().with_file_name("aside");
    std::fs::write(&aside, bytes).unwrap();
    std::fs::rename(aside, to).unwrap();
}

fn names_in(folder: &Path) -> BTreeSet<PathBuf> {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

#[tokio::test]
async fn after_a_wipe_the_phrase_and_the_stores_give_back_the_library() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [home, watched, disk1, disk2, new_home, other_home, out] =
        ["home", "watched", "disk1", "disk2", "new", "other", "out"].map(|name| real.join(name));
    for dir in [&watched, &disk1, &disk2, &out] {
        std::fs::create_dir(dir).unwrap();
    }
    let tax = watched.join("tax-return-2026.pdf");

    // A Library with two Stores, each holding a Copy of every Version.
    let agent = start(&home).await;
    let mut client = agent.client().await;
    let phrase = client.init().await.unwrap().recovery_phrase;
    client.confirm_phrase().await.unwrap();
    client.add_store(&disk1, true).await.unwrap();
    client.add_store(&disk2, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(&tax, b"first draft").unwrap();
    client.add(&watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    until_both_hold([&disk1, &disk2], &key, 1).await;
    let older = catalog_packs(&disk2);
    let filed = b"as filed, with the late receipts".repeat(1000);
    std::fs::write(&tax, &filed).unwrap();
    until_both_hold([&disk1, &disk2], &key, 2).await;
    let history = client.versions(&tax).await.unwrap();
    assert_eq!(history.versions.len(), 2);

    // Every Device is lost, and one Store hides its newest Catalog Copy.
    drop(client);
    drop(agent);
    std::fs::remove_dir_all(&home).unwrap();
    std::fs::remove_dir_all(&watched).unwrap();
    for (path, _) in catalog_packs(&disk2) {
        std::fs::remove_file(path).unwrap();
    }
    for (path, bytes) in &older {
        std::fs::write(path, bytes).unwrap();
    }
    let stores_before = (names_in(&disk1), names_in(&disk2));

    // A wrong phrase fails clearly and changes nothing.
    let agent = start(&new_home).await;
    let mut client = agent.client().await;
    let mut mistyped = phrase.clone();
    mistyped[23] = if phrase[23] == "zoo" { "zone" } else { "zoo" }.into();
    let another: Vec<String> = bip39::Mnemonic::from_entropy(&[9; 32])
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    for wrong in [mistyped, another, phrase[..12].to_vec()] {
        let error = rpc_error(
            client
                .recover(&wrong, std::slice::from_ref(&disk1))
                .await
                .unwrap_err(),
        );
        assert_eq!(error.code, RpcError::RECOVER_FAILED, "{}", error.message);
        assert!(error.message.contains("phrase"), "{}", error.message);
        assert!(error.message.contains("nothing was changed"));
    }
    assert_eq!(client.status().await.unwrap().health, Health::NoLibrary);
    assert!(!new_home.join("keys").exists());
    assert!(!new_home.join("library.sqlite").exists());
    assert_eq!((names_in(&disk1), names_in(&disk2)), stores_before);

    // The Store that hides its newest Catalog Copy gives the older one
    // alone; recovered on another Device that puts no Copies of its own.
    let other = start_with(&other_home, "3600000").await;
    let from_one = other
        .client()
        .await
        .recover(&phrase, std::slice::from_ref(&disk2))
        .await
        .unwrap();
    assert_eq!((from_one.files, from_one.versions), (1, 1));
    drop(other);
    assert_eq!((names_in(&disk1), names_in(&disk2)), stores_before);

    // With both Stores, nothing is rolled back.
    let recovered = client
        .recover(&phrase, &[disk2.clone(), disk1.clone()])
        .await
        .unwrap();
    assert_eq!((recovered.files, recovered.versions), (1, 2));
    let status = client.status().await.unwrap();
    assert_eq!(status.devices, 2, "the lost Device, and this new one");
    // The lost Device's Vault went with it: only the two Stores count now.
    assert_eq!(status.files_short, 1, "{status:?}");
    assert_eq!(status.short[0].copies, 2);
    let files = client.files().await.unwrap().files;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, tax);
    assert!(files[0].placeholder);
    // The same history, but for what went with the lost Device: the file on
    // its disk, and its Vault's Copies.
    let mut left = history.clone();
    left.on_disk = None;
    left.on_disk_version = None;
    for version in &mut left.versions {
        let stores = version.stores.as_mut().unwrap();
        let kept = |s: &&StoreStatus| matches!(s.kind, StoreEntry::LocalDisk { .. });
        stores.retain(|id| status.stores.iter().filter(kept).any(|s| s.id == *id));
        assert_eq!(stores.len(), 2);
    }
    assert_eq!(client.versions(&tax).await.unwrap(), left);

    // Fetching a recovered File gives its contents, from a Store.
    let to = out.join("tax.pdf");
    let got = client.get(&tax, &to).await.unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), filed);
    assert_eq!(got.from, None);
    assert!(got.store.is_some(), "{got:?}");
    assert!(!client.files().await.unwrap().files[0].placeholder);

    // This Device is new: its key is none the lost Device had, and it keeps
    // the Catalog's Copies in the Stores from now on.
    let key_again: [u8; 32] = std::fs::read(new_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(key_again, key);
    let error = rpc_error(
        client
            .recover(&phrase, std::slice::from_ref(&disk1))
            .await
            .unwrap_err(),
    );
    assert_eq!(error.code, RpcError::LIBRARY_EXISTS);
}

/// The packs of Versions in `disk`, leaving out the Catalog's Copies.
fn data_packs(disk: &Path) -> BTreeSet<PathBuf> {
    names_in(disk)
        .into_iter()
        .filter(|p| {
            let name = p.file_name().unwrap().to_str().unwrap();
            name.ends_with(".pack") && !name.starts_with("catalog-")
        })
        .collect()
}

#[tokio::test]
async fn a_pack_lost_from_a_store_after_a_recovered_version_is_fetched_is_put_back() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [home, watched, disk1, disk2, new_home, new_watched, out] = [
        "home",
        "watched",
        "disk1",
        "disk2",
        "new",
        "new-watched",
        "out",
    ]
    .map(|name| real.join(name));
    for dir in [&watched, &disk1, &disk2, &new_watched, &out] {
        std::fs::create_dir(dir).unwrap();
    }
    let tax = watched.join("tax.pdf");
    let agent = start(&home).await;
    let mut client = agent.client().await;
    let phrase = client.init().await.unwrap().recovery_phrase;
    client.confirm_phrase().await.unwrap();
    client.add_store(&disk1, true).await.unwrap();
    client.add_store(&disk2, true).await.unwrap();
    let rule = Rule {
        min_copies: 3,
        media: 1,
        offsite: 0,
    };
    client.set_rule(rule).await.unwrap();
    std::fs::write(&tax, b"as filed".repeat(1000)).unwrap();
    client.add(&watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    until_both_hold([&disk1, &disk2], &key, 1).await;
    drop(client);
    drop(agent);
    std::fs::remove_dir_all(&home).unwrap();

    // A new Device, checking its Stores often, recovers. Its disk has no
    // room to keep Versions as a last resort, so its Vault holds none of
    // the Version while it checks the Stores.
    let env = [
        ("FRIDRIVE_CHECK_MS", "100"),
        ("FRIDRIVE_KEEP_FREE_PERCENT", "100"),
    ];
    let agent = start_env(&new_home, &env).await;
    let mut client = agent.client().await;
    client
        .recover(&phrase, &[disk1.clone(), disk2.clone()])
        .await
        .unwrap();
    // A check has run once a pack of a File of its own, lost, is put back.
    let recovered = data_packs(&disk1);
    std::fs::write(new_watched.join("photo.jpg"), b"a photo".repeat(1000)).unwrap();
    client.add(&new_watched).await.unwrap();
    let own = put_beyond(&disk1, &recovered).await;
    for pack in &own {
        std::fs::remove_file(pack).unwrap();
    }
    put_beyond(&disk1, &recovered).await;

    // It fetches the Version from a Store into its Vault: a plain write.
    client.get(&tax, &out.join("tax.pdf")).await.unwrap();

    // The packs of the Version go from one Store; nobody tells the Agent.
    let before = data_packs(&disk1);
    for pack in &recovered {
        std::fs::remove_file(pack).unwrap();
    }
    put_beyond(&disk1, &before).await;
}

/// Waits until `disk` holds packs of Versions besides `these`, and
/// returns them.
async fn put_beyond(disk: &Path, these: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let more: BTreeSet<PathBuf> = data_packs(disk).difference(these).cloned().collect();
        if !more.is_empty() {
            return more;
        }
        assert!(
            Instant::now() < deadline,
            "no pack was put in {}",
            disk.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn keys_left_without_a_catalog_are_never_replaced() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, disk) = (real.join("home"), real.join("disk"));
    std::fs::create_dir_all(home.join("keys")).unwrap();
    std::fs::create_dir(&disk).unwrap();
    std::fs::write(home.join("keys/library.key"), [5; 32]).unwrap();

    let agent = start(&home).await;
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&[9; 32])
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let error = agent
        .client()
        .await
        .recover(&phrase, &[disk])
        .await
        .unwrap_err();
    assert_eq!(rpc_error(error).code, RpcError::RECOVER_FAILED);
    assert_eq!(
        std::fs::read(home.join("keys/library.key")).unwrap(),
        [5; 32]
    );
    assert!(!home.join("keys/device.key").exists());
    assert!(!home.join("library.sqlite").exists());
}

#[tokio::test]
async fn a_change_that_cannot_be_taken_in_fails_the_whole_recovery() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, disk) = (real.join("home"), real.join("disk"));
    std::fs::create_dir(&disk).unwrap();
    let key = [6; 32];
    let library = library_id(&key);
    let marker = format!("{library} {}", fridrive_catalog::StoreId::new());
    let store = LocalDisk::create(disk.clone(), &marker).unwrap();

    // One Device's Catalog, and the same Device's again after it was
    // restored from a backup: two changes under one number.
    for (n, at) in [(1u8, 1_000u64), (2, 2_000)] {
        let catalog = Catalog::open(
            Db::Memory,
            library,
            DeviceKey::from_bytes(&[1; 32]),
            Arc::new(Fixed(at)),
        )
        .unwrap();
        let founder = DeviceKey::from_bytes(&[1; 32]).device();
        catalog
            .record(Origin::User, vec![Fact::DeviceApproved { device: founder }])
            .await
            .unwrap();
        let vault = fridrive_vault::Vault::open(&real.join(format!("vault{n}")), &key).unwrap();
        let copy = CatalogCopy {
            catalog: catalog.ops_after(&Default::default()).unwrap().to_bytes(),
            map: vault.map().unwrap(),
        };
        put_catalog(&store, &key, &copy).unwrap();
    }

    let agent = start(&home).await;
    let phrase: Vec<String> = bip39::Mnemonic::from_entropy(&key)
        .unwrap()
        .words()
        .map(str::to_owned)
        .collect();
    let error = rpc_error(
        agent
            .client()
            .await
            .recover(&phrase, &[disk])
            .await
            .unwrap_err(),
    );
    assert_eq!(error.code, RpcError::RECOVER_FAILED, "{}", error.message);
    assert!(
        error.message.contains("two different changes"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("nothing was changed"),
        "{}",
        error.message
    );
    assert!(!home.join("keys/library.key").exists());
    assert!(!home.join("library.sqlite").exists());
}

struct Fixed(u64);

impl fridrive_catalog::Clock for Fixed {
    fn now_ms(&self) -> u64 {
        self.0
    }
}

/// The id of the Library whose root key is `key`, as the Agent derives it.
fn library_id(key: &[u8; 32]) -> LibraryId {
    let derived = blake3::derive_key("fridrive 2026 library id", key);
    LibraryId(derived[..16].try_into().unwrap())
}

/// Syncs, and tries a Store again, often.
const OFTEN: [(&str, &str); 2] = [("FRIDRIVE_SYNC_MS", "200"), ("FRIDRIVE_RETRY_MS", "200")];

const TWO_COPIES: Rule = Rule {
    min_copies: 2,
    media: 1,
    offsite: 0,
};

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

/// The Store in the folder `disk`, as `status` lists it.
fn disk_in<'a>(status: &'a Status, disk: &Path) -> Option<&'a StoreStatus> {
    let there =
        |s: &&StoreStatus| matches!(&s.kind, StoreEntry::LocalDisk { path } if path == disk);
    status.stores.iter().find(there)
}

/// What the Catalog in `home` holds.
fn catalog_in(home: &Path) -> Catalog {
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    Catalog::open(
        Db::File(home.join("library.sqlite")),
        library_id(&key),
        DeviceKey::from_bytes(&[0; 32]),
        Arc::new(SystemClock),
    )
    .unwrap()
}

/// The Stores holding each Version, sorted, by the Version's id.
fn holders(home: &Path) -> Vec<(String, Vec<StoreId>)> {
    let mut held: Vec<_> = (catalog_in(home).read(Placements).unwrap().into_iter())
        .map(|mut p| {
            p.stores.sort();
            (p.version.to_string(), p.stores)
        })
        .collect();
    held.sort();
    held
}

/// The Store that is the Vault of `device`, in the Catalog in `home`.
fn vault_of(home: &Path, device: &str) -> StoreId {
    let stores = catalog_in(home).read(Stores).unwrap();
    (stores.iter())
        .find(|s| {
            matches!(s.kind, StoreKind::Vault { .. }) && s.kind.device().to_string() == device
        })
        .unwrap()
        .store
}

async fn this_device(client: &mut Client) -> String {
    let devices = client.devices().await.unwrap().devices;
    devices.into_iter().find(|d| d.this).unwrap().device
}

/// A runs, with a File in its Vault and on `disk`, and the Library is
/// recovered on R from that disk alone.
struct FromDisk {
    _root: tempfile::TempDir,
    real: PathBuf,
    disk: PathBuf,
    watched: PathBuf,
    a_home: PathBuf,
    a: RunningAgent,
    r_home: PathBuf,
    r: RunningAgent,
}

async fn recovered_from_a_disk_while_a_runs() -> FromDisk {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, r_home, watched, disk] = ["a", "r", "watched", "disk"].map(|name| real.join(name));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let a = start_env(&a_home, &OFTEN).await;
    let mut a_client = a.client().await;
    let phrase = a_client.init().await.unwrap().recovery_phrase;
    a_client.confirm_phrase().await.unwrap();
    a_client.add_store(&disk, true).await.unwrap();
    a_client.set_rule(TWO_COPIES).await.unwrap();
    std::fs::write(watched.join("tax.pdf"), b"as filed".repeat(1000)).unwrap();
    a_client.add(&watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(a_home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    until_held(&disk, &key, 1).await;
    let r = start_env(&r_home, &OFTEN).await;
    let mut r_client = r.client().await;
    let recovered = r_client
        .recover(&phrase, std::slice::from_ref(&disk))
        .await
        .unwrap();
    // As when no other Device runs: no code, and nothing to do.
    assert!(recovered.takeover.is_none() && recovered.warnings.is_empty());
    let status = r_client.status().await.unwrap();
    assert!(status.takeover.is_none());
    assert_eq!(status.health, Health::Ok, "{status:#?}");
    FromDisk {
        _root: root,
        real,
        disk,
        watched,
        a_home,
        a,
        r_home,
        r,
    }
}

/// A approves R, shown that it gives up its Store on a disk at `at`.
async fn a_approves_r(t: &FromDisk, at: &Path) {
    let (mut a_client, mut r_client) = (t.a.client().await, t.r.client().await);
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = r_client.join(&ticket).await.unwrap();
    assert!(asked.recovered);
    let status = a_client.status().await.unwrap();
    let id = &disk_in(&status, at).unwrap().id;
    let asking = &status.joins_asked[0];
    assert_eq!(asking.code, asked.code);
    let there = StoreEntry::LocalDisk { path: at.into() };
    let shown = |given: &[fridrive_protocol::TakenStore]| {
        let [one] = given else { panic!("{given:?}") };
        assert_eq!((&one.store, &one.place), (id, &there));
    };
    shown(&asking.gives_up);
    // Of that very request: the Device alone may ask with another by then.
    let of = |id: &str| CostOf::Joining(id.into());
    let refused = rpc_error(a_client.cost(&of(&asking.device)).await.unwrap_err());
    assert_eq!(refused.reason(), Reason::NoSuchJoinRequest);
    let cost = a_client.cost(&of(&asking.id)).await.unwrap();
    shown(&cost.stores);
    assert_eq!((cost.copies, cost.files_short), (0, 0));
    let approved = a_client
        .approve_as(Approve {
            code: asked.code,
            replacing: None,
            seen: Some(cost.seen),
            request: None,
        })
        .await
        .unwrap();
    shown(&approved.gives_up_stores);
    assert!(approved.gives_up[0].contains(at.to_str().unwrap()));
    r_client.join_finish().await.unwrap();
}

#[tokio::test]
async fn a_running_device_approves_one_recovered_from_a_disk_which_keeps_it_and_both_end_level() {
    let t = recovered_from_a_disk_while_a_runs().await;
    let (mut a_client, mut r_client) = (t.a.client().await, t.r.client().await);
    let a_id = this_device(&mut a_client).await;
    let r_id = this_device(&mut r_client).await;
    let a_vault = vault_of(&t.a_home, &a_id);
    let r_vault = vault_of(&t.r_home, &r_id);
    // R counts the Copy on the disk, never one in A's Vault, so no Copy of
    // its own is let go for one it cannot tell is there.
    let (tax, held) = holders(&t.r_home)[0].clone();
    assert!(held.len() == 1 && !held.contains(&a_vault), "{held:?}");
    let to = t.real.join("out");
    r_client.get(&t.watched.join("tax.pdf"), &to).await.unwrap();
    let before = holders(&t.r_home)[0].1.clone();
    assert!(before.len() == 2 && before.contains(&r_vault), "{before:?}");
    // Meanwhile A goes on putting Copies on the disk.
    let later = t.watched.join("later.pdf");
    std::fs::write(&later, b"written apart".repeat(1000)).unwrap();
    status_until(&mut a_client, |s| s.files == 2 && s.files_short == 0).await;

    a_approves_r(&t, &t.disk).await;

    // One Device reaches the disk: R, on both.
    let on_a = status_until(&mut a_client, |s| {
        disk_in(s, &t.disk).is_some_and(|d| d.device.as_deref() == Some(r_id.as_str()))
    })
    .await;
    assert_eq!(on_a.devices, 2);
    let on_r = status_until(&mut r_client, |s| s.files == 2 && s.files_short == 0).await;
    assert_eq!(disk_in(&on_r, &t.disk).unwrap().device, None);
    assert_eq!(on_r.health, Health::Ok, "{on_r:#?}");
    // Level: A's Vault counted again for what it holds, and no Copy gone.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (on_a, on_r) = (holders(&t.a_home), holders(&t.r_home));
        let counted = on_r.iter().all(|(_, held)| held.contains(&a_vault));
        if on_a == on_r && on_r.len() == 2 && counted {
            let (_, after) = on_r.iter().find(|(version, _)| *version == tax).unwrap();
            assert!(
                before.iter().all(|store| after.contains(store)),
                "{after:?}"
            );
            break;
        }
        assert!(Instant::now() < deadline, "A: {on_a:?}\nR: {on_r:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // R reads from the disk what A put there while they were apart.
    drop(t.a);
    let to = t.real.join("later-out");
    r_client.get(&later, &to).await.unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), b"written apart".repeat(1000));
}

/// The disk went back to A, where it is mounted elsewhere: what A told its
/// user it gives up, R still reaches where R has it.
#[tokio::test]
async fn a_disk_moved_on_the_running_device_since_the_recovery_is_still_the_recovered_ones() {
    let t = recovered_from_a_disk_while_a_runs().await;
    let (mut a_client, mut r_client) = (t.a.client().await, t.r.client().await);
    let r_id = this_device(&mut r_client).await;
    let elsewhere = t.real.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    // Again while an Agent, which still writes there, takes a file away
    // between the listing and its copy, as a Catalog Copy it replaced.
    let copied = |from: PathBuf| std::fs::copy(&from, elsewhere.join(from.file_name().unwrap()));
    let deadline = Instant::now() + Duration::from_secs(60);
    while let Some(e) = (names_in(&t.disk).into_iter()).find_map(|from| copied(from).err()) {
        assert!(e.kind() == std::io::ErrorKind::NotFound, "{e}");
        assert!(Instant::now() < deadline, "never still");
    }
    a_client.add_store(&elsewhere, true).await.unwrap();

    a_approves_r(&t, &elsewhere).await;
    // On both, R reaches it where R has it: A's move counts no more.
    let there = |s: &Status, device: Option<&str>| {
        disk_in(s, &t.disk).is_some_and(|d| d.device.as_deref() == device)
            && disk_in(s, &elsewhere).is_none()
    };
    status_until(&mut a_client, |s| there(s, Some(&r_id))).await;
    status_until(&mut r_client, |s| there(s, None)).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    while holders(&t.a_home) != holders(&t.r_home) {
        assert!(Instant::now() < deadline, "never level");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(there(&r_client.status().await.unwrap(), None));
}

/// A new Device's environment: it checks its Stores often, and its disk has
/// no room to keep Versions as a last resort, so its Vault holds only what
/// it is asked to `get`.
const CHECKS_OFTEN: [(&str, &str); 3] = [
    ("FRIDRIVE_CHECK_MS", "100"),
    ("FRIDRIVE_RETRY_MS", "100"),
    ("FRIDRIVE_KEEP_FREE_PERCENT", "100"),
];

/// The Stores counted as holding each Version of the File at `path`, by the
/// Version's id.
async fn stores_of(client: &mut Client, path: &Path) -> BTreeMap<String, Vec<String>> {
    let versions = client.versions(path).await.unwrap().versions;
    (versions.into_iter())
        .map(|v| (v.id, v.stores.unwrap()))
        .collect()
}

/// Waits until the Store in `disk` counts as holding none of Version `id`.
async fn until_lost(client: &mut Client, path: &Path, id: &str, disk: &Path) {
    let status = client.status().await.unwrap();
    let store = &disk_in(&status, disk).unwrap().id;
    let deadline = Instant::now() + Duration::from_secs(30);
    while stores_of(client, path).await[id].contains(store) {
        assert!(
            Instant::now() < deadline,
            "the Copy in {} still counts, its packs gone",
            disk.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A Library recovered from two disks, each holding a Copy of the one
/// Version of `tax`, on a Device that never fetched it.
struct FromTwoDisks {
    _root: tempfile::TempDir,
    disks: [PathBuf; 2],
    tax: PathBuf,
    /// The id of its Version.
    id: String,
    /// The packs of the Version in each disk.
    packs: [BTreeSet<PathBuf>; 2],
    /// The packs of the lost Device's Catalog Copies in each disk.
    catalog: [Vec<(PathBuf, Vec<u8>)>; 2],
    client: Client,
    home: PathBuf,
    agent: RunningAgent,
}

impl FromTwoDisks {
    async fn recovered() -> FromTwoDisks {
        FromTwoDisks::recovered_with(&[]).await
    }

    /// With `more` of the new Device's environment.
    async fn recovered_with(more: &[(&str, &str)]) -> FromTwoDisks {
        let root = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(root.path()).unwrap();
        let [home, watched, disk1, disk2, new_home, new_watched] =
            ["home", "watched", "disk1", "disk2", "new", "new-watched"].map(|name| real.join(name));
        for dir in [&watched, &disk1, &disk2, &new_watched] {
            std::fs::create_dir(dir).unwrap();
        }
        let tax = watched.join("tax.pdf");
        let agent = start(&home).await;
        let mut client = agent.client().await;
        let phrase = client.init().await.unwrap().recovery_phrase;
        client.confirm_phrase().await.unwrap();
        client.add_store(&disk1, true).await.unwrap();
        client.add_store(&disk2, true).await.unwrap();
        let rule = Rule {
            min_copies: 3,
            media: 1,
            offsite: 0,
        };
        client.set_rule(rule).await.unwrap();
        std::fs::write(&tax, b"as filed".repeat(1000)).unwrap();
        client.add(&watched).await.unwrap();
        let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
            .unwrap()
            .try_into()
            .unwrap();
        until_both_hold([&disk1, &disk2], &key, 1).await;
        drop(client);
        drop(agent);
        std::fs::remove_dir_all(&home).unwrap();

        let catalog = [&disk1, &disk2].map(|disk| catalog_packs(disk));
        let agent = start_env(&new_home, &[&CHECKS_OFTEN, more].concat()).await;
        let mut client = agent.client().await;
        client
            .recover(&phrase, &[disk1.clone(), disk2.clone()])
            .await
            .unwrap();
        let before = stores_of(&mut client, &tax).await;
        let (id, stores) = before.first_key_value().unwrap();
        assert_eq!((before.len(), stores.len()), (1, 2), "{before:?}");
        // Before any pack of its own is put.
        let packs = [&disk1, &disk2].map(|disk| data_packs(disk));
        // A File of its own, whose packs tell when a check has run.
        std::fs::write(new_watched.join("photo.jpg"), b"a photo".repeat(1000)).unwrap();
        client.add(&new_watched).await.unwrap();
        FromTwoDisks {
            packs,
            id: id.clone(),
            disks: [disk1, disk2],
            tax,
            catalog,
            client,
            home: new_home,
            agent,
            _root: root,
        }
    }

    /// Waits until a check of each disk has run: a pack of the Device's own
    /// File, lost from it, is put back.
    async fn checked(&self) {
        for (disk, packs) in self.disks.iter().zip(&self.packs) {
            for pack in put_beyond(disk, packs).await {
                std::fs::remove_file(pack).unwrap();
            }
            put_beyond(disk, packs).await;
        }
    }
}

#[tokio::test]
async fn packs_gone_from_the_stores_after_a_recovery_are_found_without_any_fetch() {
    let mut t = FromTwoDisks::recovered_with(&[("FRIDRIVE_NO_COPY_MS", "200")]).await;
    let no_copy = |s: &Status| {
        let mut alerts = s.alerts.iter().filter(|a| a.kind == AlertKind::NoCopy);
        let files = alerts.next().map(|a| a.data.files);
        assert!(alerts.next().is_none(), "one Alert at most: {s:#?}");
        files.flatten()
    };
    // While the packs are there the Copies count, check after check.
    let before = stores_of(&mut t.client, &t.tax).await;
    for _ in 0..3 {
        t.checked().await;
        assert_eq!(stores_of(&mut t.client, &t.tax).await, before);
    }
    // One Copy is enough, so none is put again from the other disk.
    let rule = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    t.client.set_rule(rule).await.unwrap();
    status_until(&mut t.client, |s| s.files == 2 && s.files_short == 0).await;

    // The packs of the Version go from one disk; nobody tells the Agent.
    // The Copy in the other still counts.
    for pack in &t.packs[0] {
        std::fs::remove_file(pack).unwrap();
    }
    until_lost(&mut t.client, &t.tax, &t.id, &t.disks[0]).await;
    let status = t.client.status().await.unwrap();
    let other = disk_in(&status, &t.disks[1]).unwrap().id.clone();
    assert_eq!(
        stores_of(&mut t.client, &t.tax).await[&t.id],
        [other],
        "only the emptied disk's Copy is lost"
    );
    assert_eq!(status.files_short, 0);
    assert_eq!(no_copy(&status), None);

    // Then from the other.
    for pack in &t.packs[1] {
        std::fs::remove_file(pack).unwrap();
    }
    until_lost(&mut t.client, &t.tax, &t.id, &t.disks[1]).await;
    let status = status_until(&mut t.client, |s| s.unreached.is_some()).await;
    let unreached = status.unreached.unwrap();
    assert_eq!((unreached.versions, unreached.gone), (1, 1));
    assert_eq!((status.files_short, unreached.newest_gone), (0, 1));
    status_until(&mut t.client, |s| no_copy(s) == Some(1)).await;

    // The very file saved in a watched folder is a Copy of it again.
    let watched = t.tax.parent().unwrap();
    t.client.add(watched).await.unwrap();
    let status = status_until(&mut t.client, |s| no_copy(s).is_none()).await;
    assert_eq!((status.files, status.unreached), (2, None));
}

/// A lost Device's second disk, not given to the recovery: once the Device
/// is removed its Copies count for nothing, and once this one takes it over
/// they count again, but for those whose packs are gone, which its checks
/// tell though no Version was ever in this Vault.
#[tokio::test]
async fn a_disk_taken_over_from_a_removed_device_after_a_recovery_counts_only_what_it_holds() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [home, watched, disk, other, new_home] =
        ["home", "watched", "disk", "other", "new"].map(|name| real.join(name));
    for dir in [&watched, &disk, &other] {
        std::fs::create_dir(dir).unwrap();
    }
    let agent = start(&home).await;
    let mut client = agent.client().await;
    let phrase = client.init().await.unwrap().recovery_phrase;
    client.confirm_phrase().await.unwrap();
    client.add_store(&disk, true).await.unwrap();
    client.add_store(&other, true).await.unwrap();
    let rule = |min_copies| Rule {
        min_copies,
        media: 1,
        offsite: 0,
    };
    client.set_rule(rule(3)).await.unwrap();
    client.add(&watched).await.unwrap();
    let key = std::fs::read(home.join("keys/library.key")).unwrap();
    let key: [u8; 32] = key.try_into().unwrap();
    // Each File in packs of its own.
    let [gone, kept] = ["gone.pdf", "kept.pdf"].map(|name| watched.join(name));
    std::fs::write(&gone, b"as filed".repeat(1000)).unwrap();
    until_both_hold([&disk, &other], &key, 1).await;
    let packs = data_packs(&other);
    std::fs::write(&kept, b"rent".repeat(1000)).unwrap();
    until_both_hold([&disk, &other], &key, 2).await;
    drop((client, agent));
    std::fs::remove_dir_all(&home).unwrap();

    let agent = start_env(&new_home, &CHECKS_OFTEN).await;
    let mut client = agent.client().await;
    (client.recover(&phrase, std::slice::from_ref(&disk)).await).unwrap();
    client.set_rule(rule(2)).await.unwrap();
    let status = client.status().await.unwrap();
    let lost = disk_in(&status, &other).unwrap().device.clone().unwrap();
    client.remove_device(&lost).await.unwrap();
    let status = client.status().await.unwrap();
    let store = disk_in(&status, &other).unwrap();
    assert!(store.device_removed);
    assert_eq!((store.copies_unreached, status.files_short), (2, 2));
    assert_eq!(status.unreached, None, "the first disk holds them");

    // Nobody tells the Agent what is gone from the disk it adds.
    for pack in &packs {
        std::fs::remove_file(pack).unwrap();
    }
    let added = client.add_store(&other, true).await.unwrap().unwrap().store;
    assert_eq!((added.device_removed, added.copies_unreached), (false, 0));
    let id = stores_of(&mut client, &gone).await.into_keys().next();
    until_lost(&mut client, &gone, &id.unwrap(), &other).await;
    let stores = stores_of(&mut client, &kept).await;
    let both = stores.into_values().next().unwrap();
    assert_eq!(both.len(), 2, "the Copy that is there counts");
    let status = client.status().await.unwrap();
    assert_eq!((status.files_short, &status.short[0].path), (1, &gone));
    assert!(disk_in(&status, &other).unwrap().failing.is_none());
}

#[tokio::test]
async fn catalog_copies_in_a_store_are_not_read_again_while_it_lists_the_same() {
    let mut t = FromTwoDisks::recovered().await;
    t.checked().await;
    // The lost Device's Catalog Copies are cut short under their names: a
    // check that read them again could tell nothing of the Copies.
    for (pack, bytes) in t.catalog.iter().flatten() {
        std::fs::write(pack, &bytes[..bytes.len() / 2]).unwrap();
    }
    t.checked().await;
    for pack in t.packs.iter().flatten() {
        std::fs::remove_file(pack).unwrap();
    }
    until_lost(&mut t.client, &t.tax, &t.id, &t.disks[0]).await;
    until_lost(&mut t.client, &t.tax, &t.id, &t.disks[1]).await;
}

/// Writes the last 1000 bytes of the file at `path` again, all `byte`.
fn write_end(path: &Path, byte: u8) {
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::End(-1000)).unwrap();
    file.write_all(&[byte; 1000]).unwrap();
}

#[tokio::test]
async fn a_version_with_chunks_in_packs_of_two_vaults_is_checked_in_both() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [home, watched, disk, new_home] =
        ["home", "watched", "disk", "new"].map(|name| real.join(name));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let film = watched.join("film.mov");
    let agent = start(&home).await;
    let mut client = agent.client().await;
    let phrase = client.init().await.unwrap().recovery_phrase;
    client.confirm_phrase().await.unwrap();
    client.add_store(&disk, true).await.unwrap();
    client.set_rule(TWO_COPIES).await.unwrap();
    // Three Versions that share all their chunks but the last ones: the
    // first one's packs hold those they share, too.
    let mut content = vec![0; 16 << 20];
    blake3::Hasher::new().finalize_xof().fill(&mut content);
    std::fs::write(&film, &content).unwrap();
    client.add(&watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let mut versions: Vec<(String, BTreeSet<PathBuf>)> = Vec::new();
    for n in 1..=3 {
        if n > 1 {
            write_end(&film, n);
        }
        until_held(&disk, &key, n.into()).await;
        let mut packs = data_packs(&disk);
        let mut ids = stores_of(&mut client, &film).await;
        for (id, earlier) in &versions {
            ids.remove(id);
            packs.retain(|pack| !earlier.contains(pack));
        }
        let [id] = &ids.into_keys().collect::<Vec<_>>()[..] else {
            panic!("not one new Version");
        };
        assert!(!packs.is_empty());
        versions.push((id.clone(), packs));
    }
    let [first, second, third] = &versions[..] else {
        unreachable!()
    };
    drop(client);
    drop(agent);
    std::fs::remove_dir_all(&home).unwrap();

    // The new Device gets the third Version, so its Vault holds the chunks
    // all share, and not the last ones of the others.
    let agent = start_env(&new_home, &CHECKS_OFTEN).await;
    let mut client = agent.client().await;
    client
        .recover(&phrase, std::slice::from_ref(&disk))
        .await
        .unwrap();
    client.get(&film, &real.join("out")).await.unwrap();

    // Without a pack of its own the third is put again, from this Vault.
    // The others still read from the lost Vault's packs.
    let remove = |packs: &BTreeSet<PathBuf>| {
        for pack in packs {
            std::fs::remove_file(pack).unwrap();
        }
    };
    let recovered = data_packs(&disk);
    remove(&third.1);
    put_beyond(&disk, &recovered).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let stores = stores_of(&mut client, &film).await;
        assert_eq!((stores[&first.0].len(), stores[&second.0].len()), (1, 1));
        if stores[&third.0].len() == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "never put again: {stores:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // The first one's packs go. The second has its last chunks in the lost
    // Vault's pack, and the rest in what this Vault put.
    remove(&first.1);
    until_lost(&mut client, &film, &first.0, &disk).await;
    let stores = stores_of(&mut client, &film).await;
    assert_eq!((stores[&second.0].len(), stores[&third.0].len()), (1, 2));

    // Its own pack goes: all the packs this Vault knows for it are there,
    // but none with its last chunks.
    remove(&second.1);
    until_lost(&mut client, &film, &second.0, &disk).await;
    assert_eq!(stores_of(&mut client, &film).await[&third.0].len(), 2);
}

#[tokio::test]
async fn a_pack_cut_short_costs_only_the_copy_whose_chunk_is_cut() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [home, watched, disk, new_home] =
        ["home", "watched", "disk", "new"].map(|name| real.join(name));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    // Two small Files, saved long before their pack closes, share it.
    let agent = start_env(&home, &[("FRIDRIVE_PACK_WAIT_MS", "3000")]).await;
    let mut client = agent.client().await;
    let phrase = client.init().await.unwrap().recovery_phrase;
    client.confirm_phrase().await.unwrap();
    client.add_store(&disk, true).await.unwrap();
    client.set_rule(TWO_COPIES).await.unwrap();
    let files = ["tax.pdf", "rent.pdf"].map(|name| watched.join(name));
    for file in &files {
        let name = file.file_name().unwrap().as_encoded_bytes();
        std::fs::write(file, name.repeat(1000)).unwrap();
    }
    client.add(&watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    until_held(&disk, &key, 2).await;
    let packs = Vec::from_iter(data_packs(&disk));
    let [pack] = &packs[..] else {
        panic!("not one pack: {packs:?}")
    };
    drop(client);
    drop(agent);
    std::fs::remove_dir_all(&home).unwrap();

    let agent = start_env(&new_home, &CHECKS_OFTEN).await;
    let mut client = agent.client().await;
    client
        .recover(&phrase, std::slice::from_ref(&disk))
        .await
        .unwrap();
    // Whole at once: a check of a half written pack finds both Copies lost.
    let whole = std::fs::read(pack).unwrap();
    put_whole(pack, &whole[..whole.len() - 1]);

    // Whichever File was written last has its end cut off. The other's Copy
    // counts, and gives it back.
    let deadline = Instant::now() + Duration::from_secs(30);
    let (kept, lost) = loop {
        let mut counted = Vec::new();
        for file in &files {
            let stores = stores_of(&mut client, file).await;
            counted.push(stores.into_values().map(|s| s.len()).sum::<usize>());
        }
        match counted[..] {
            [1, 0] => break (&files[0], &files[1]),
            [0, 1] => break (&files[1], &files[0]),
            [1, 1] => {}
            _ => panic!("{counted:?}"),
        }
        assert!(Instant::now() < deadline, "no Copy was found cut short");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let out = real.join("out.pdf");
    client.get(kept, &out).await.unwrap();
    let name = kept.file_name().unwrap().as_encoded_bytes();
    assert_eq!(std::fs::read(&out).unwrap(), name.repeat(1000));
    client.get(lost, &real.join("lost.pdf")).await.unwrap_err();
}

#[tokio::test]
async fn a_disk_that_fails_to_give_a_catalog_copy_shows_so_until_it_does_whatever_is_put() {
    let mut t = FromTwoDisks::recovered_with(&[("FRIDRIVE_ALERT_MS", "2000")]).await;
    // The lost Device's newest Catalog Copy there is no pack a Store takes,
    // so it fails to be read, as one on a bad sector does.
    let disk = t.disks[0].clone();
    let name = t.catalog[0][0].0.file_name().unwrap().to_str().unwrap();
    let lost = name.split('-').nth(1).unwrap();
    let unread = disk.join(format!("catalog-{lost}-00000099-000-001-001.pack"));
    put_whole(&unread, &vec![0; 20_000_000]);
    let failing = |s: &Status| {
        let failing = disk_in(s, &disk).unwrap().failing.clone()?;
        (failing.kind == FailingKind::Unchecked).then_some(failing)
    };
    let status = status_until(&mut t.client, |s| failing(s).is_some()).await;
    let since_ms = failing(&status).unwrap().since_ms;
    let id = disk_in(&status, &disk).unwrap().id.clone();
    // A pack of the lost Device's goes, which no check can tell now.
    for pack in &t.packs[0] {
        std::fs::remove_file(pack).unwrap();
    }

    // Packs are put there all the same, and what fails stays shown since the
    // same time, check after check.
    let folder = disk.with_file_name("new-watched");
    let mut tries = Vec::new();
    for n in 1..=3 {
        let there = data_packs(&disk);
        let since = Instant::now();
        std::fs::write(folder.join(format!("{n}.jpg")), [n; 5000]).unwrap();
        put_beyond(&disk, &there).await;
        assert!(since.elapsed() < Duration::from_secs(15), "put only late");
        // Each check that fails says anew when the next one is.
        let mut next = None;
        while tries.len() < usize::from(n) {
            assert!(since.elapsed() < Duration::from_secs(60), "not tried again");
            let status = t.client.status().await.unwrap();
            let failing = failing(&status).expect("still failing");
            assert_eq!(failing.since_ms, since_ms);
            if let Some(ms) = failing.retry_ms.filter(|&ms| next != Some(ms))
                && next.replace(ms).is_some()
            {
                tries.push(ms);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    // They come after 100 ms, then twice the wait each time: the last of
    // these is the fourth at least.
    let [.., before, last] = tries[..] else {
        unreachable!()
    };
    assert!(last - before >= 800, "{tries:?}");
    // It is an Alert by now, that says what does not work.
    let status = status_until(&mut t.client, |s| !s.alerts.is_empty()).await;
    let [alert] = &status.alerts[..] else {
        panic!("{:#?}", status.alerts)
    };
    assert_eq!(
        (alert.kind, alert.since_ms),
        (AlertKind::StoreFailing, since_ms)
    );
    let what = format!(
        "The Copies in {} (local disk) cannot be checked",
        disk.display()
    );
    assert_eq!(alert.what, what);
    assert!(stores_of(&mut t.client, &t.tax).await[&t.id].contains(&id));

    // It reads again: a check goes through, shows it well, and finds the
    // Copy lost.
    std::fs::remove_file(&unread).unwrap();
    until_lost(&mut t.client, &t.tax, &t.id, &disk).await;
    status_until(&mut t.client, |s| {
        disk_in(s, &disk).unwrap().failing.is_none()
    })
    .await;
}

impl FromTwoDisks {
    /// Has the lost Device's newest Catalog Copy in the first disk hold its
    /// map in a change after the whole Copy, which goes there as `change`
    /// makes it. Returns the change's pack, with its right bytes.
    fn map_in_a_change(&self, change: impl Fn(&Path, &[u8])) -> (PathBuf, Vec<u8>) {
        let key = std::fs::read(self.home.join("keys/library.key")).unwrap();
        let key: [u8; 32] = key.try_into().unwrap();
        // Made aside, from nothing but what the lost Device had put.
        let aside = tempfile::tempdir().unwrap();
        let marker = LocalDisk::id_in(&self.disks[0]).unwrap().unwrap();
        let store = LocalDisk::create(aside.path().to_owned(), &marker).unwrap();
        for (pack, bytes) in &self.catalog[0] {
            std::fs::write(aside.path().join(pack.file_name().unwrap()), bytes).unwrap();
        }
        let before = names_in(aside.path());
        let [copy] = &catalog_copies(&store, &key).unwrap().copies[..] else {
            panic!("not one Catalog Copy")
        };
        let whole = CatalogCopy {
            catalog: copy.catalog.clone(),
            map: copy.map.after(copy.map.len()),
        };
        let written = put_catalog(&store, &key, &whole).unwrap();
        let changes = CatalogCopy {
            catalog: Vec::new(),
            map: copy.map.clone(),
        };
        let added = add_to_catalog(&store, &key, &written, &changes).unwrap();
        assert!(added.is_some());
        let new = Vec::from_iter(names_in(aside.path()).difference(&before).cloned());
        let [whole, changes] = &new[..] else {
            panic!("not a whole Copy and a change: {new:?}")
        };
        let to = |pack: &Path| self.disks[0].join(pack.file_name().unwrap());
        let right = std::fs::read(changes).unwrap();
        // The change first, so that no check finds the whole Copy alone.
        change(&to(changes), &right);
        put_whole(&to(whole), &std::fs::read(whole).unwrap());
        (to(changes), right)
    }

    /// The pack `numbers` name of the lost Device's Catalog Copy in disk `n`.
    fn part(&self, n: usize, numbers: &str) -> PathBuf {
        let name = self.catalog[n][0].0.file_name().unwrap();
        let lost = name.to_str().unwrap().split('-').nth(1).unwrap();
        self.disks[n].join(format!("catalog-{lost}-{numbers}.pack"))
    }

    /// Damages every Catalog Copy the lost Device put in disk `n`, and leaves
    /// another half put, so that the next check reads them again.
    fn damage(&self, n: usize) {
        assert!(!self.catalog[n].is_empty());
        for (pack, bytes) in &self.catalog[n] {
            std::fs::write(pack, one_wrong(bytes)).unwrap();
        }
        self.half_put(n);
    }

    fn half_put(&self, n: usize) {
        std::fs::write(self.part(n, "00000099-000-001-002"), b"half").unwrap();
    }

    /// The id of the first disk's Store, and of the other.
    async fn ids(&mut self) -> [String; 2] {
        let status = self.client.status().await.unwrap();
        (self.disks.each_ref()).map(|disk| disk_in(&status, disk).unwrap().id.clone())
    }

    /// Waits until `copies` in the first disk cannot be checked, or none.
    async fn until_unchecked(&mut self, copies: Option<u64>) -> Status {
        let disk = self.disks[0].clone();
        let left = |s: &Status| (disk_in(s, &disk).unwrap().unchecked.as_ref()).map(|u| u.copies);
        status_until(&mut self.client, |s| left(s) == copies).await
    }

    /// Whether the Copy in the Store `id` waits: held, and not counted.
    fn waits(&self, id: &str) -> bool {
        let placements = catalog_in(&self.home).read(Placements).unwrap();
        let of = (placements.iter()).find(|p| p.version.to_string() == self.id);
        (of.unwrap().unmapped.iter()).any(|store| store.to_string() == id)
    }

    /// Gives this Device's Vault the Version, from the file that is still
    /// there, and a third disk its packs from there, so that they are closed
    /// and known, but not in the first disk. Returns the Stores that count.
    async fn known_here(&mut self) -> [String; 4] {
        self.client.add(self.tax.parent().unwrap()).await.unwrap();
        let [first, second] = self.ids().await;
        let vault = this_device(&mut self.client).await;
        let vault = vault_of(&self.home, &vault).to_string();
        self.until_counted(&[&first, &second, &vault]).await;
        let disk = self.home.with_file_name("disk3");
        std::fs::create_dir(&disk).unwrap();
        let added = self.client.add_store(&disk, true).await.unwrap().unwrap();
        let rule = Rule {
            min_copies: 4,
            media: 1,
            offsite: 0,
        };
        self.client.set_rule(rule).await.unwrap();
        let all = [first, second, vault, added.store.id];
        self.until_counted(&all.each_ref()).await;
        all
    }

    /// Has the Agent start again, once `meanwhile` was done.
    async fn restarted(&mut self, meanwhile: impl FnOnce(&FromTwoDisks)) {
        self.agent.child.kill().unwrap();
        self.agent.child.wait().unwrap();
        meanwhile(self);
        self.agent = start_env(&self.home, &CHECKS_OFTEN).await;
        self.client = self.agent.client().await;
    }

    /// Waits until exactly the Stores `ids` count as holding the Version.
    async fn until_counted(&mut self, ids: &[&String]) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let stores = stores_of(&mut self.client, &self.tax).await;
            let held = &stores[&self.id];
            if held.len() == ids.len() && ids.iter().all(|id| held.contains(id)) {
                return;
            }
            assert!(Instant::now() < deadline, "{held:?}, not {ids:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// `bytes` with one of them changed.
fn one_wrong(bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes[100] ^= 1;
    bytes
}

/// This Device's own Vault knows the packs it put, so a lost Device's Catalog
/// Copy that does not read keeps none of them from being put back.
#[tokio::test]
async fn a_pack_of_its_own_is_put_back_while_a_lost_devices_catalog_copy_does_not_read() {
    let mut t = FromTwoDisks::recovered().await;
    t.checked().await;
    for n in [0, 1] {
        t.half_put(n);
    }
    t.checked().await;
    // The one before the half put one says what the lost Device's packs are.
    assert_eq!(stores_of(&mut t.client, &t.tax).await[&t.id].len(), 2);
    for n in [0, 1] {
        t.damage(n);
    }
    t.checked().await;
}

/// A Catalog Copy that does not read, half put over one that does or damaged
/// with all the others, hides nothing while a map knows every pack there.
#[tokio::test]
async fn a_catalog_copy_that_does_not_read_hides_no_loss_while_every_pack_there_is_known() {
    for damaged in [false, true] {
        let mut t = FromTwoDisks::recovered().await;
        t.checked().await;
        t.half_put(0);
        t.checked().await;
        assert_eq!(stores_of(&mut t.client, &t.tax).await[&t.id].len(), 2);
        for pack in &t.packs[0] {
            std::fs::remove_file(pack).unwrap();
        }
        if damaged {
            t.damage(0);
        }
        until_lost(&mut t.client, &t.tax, &t.id, &t.disks[0]).await;
        t.until_unchecked(None).await;
        let status = t.client.status().await.unwrap();
        assert_eq!(disk_in(&status, &t.disks[0]).unwrap().copies_waiting, 0);
    }
}

/// Copies that cannot be told from ones that lost their packs: `status` counts
/// them and an Alert says so, the same after each check and a restart, no step
/// goes by them, and they count again once they can be told.
#[tokio::test]
async fn copies_no_check_can_tell_are_said_and_nothing_is_given_up_for_them() {
    let alerts = [("FRIDRIVE_CATALOG_ALERT_MS", "1000")];
    let mut t = FromTwoDisks::recovered_with(&alerts).await;
    t.checked().await;
    let [first, second] = t.ids().await;
    let packs = data_packs(&t.disks[0]);
    t.damage(0);
    t.until_counted(&[&second]).await;
    let status = t.until_unchecked(Some(1)).await;
    let said = disk_in(&status, &t.disks[0]).unwrap();
    let unchecked = said.unchecked.clone().unwrap();
    assert!(unchecked.why.contains("Catalog Copy"), "{}", unchecked.why);
    // The Store is used as ever, and holds the Copy still, which waits.
    assert!(said.failing.is_none() && said.copies_waiting >= 1);
    assert_eq!(status.unreached, None);

    // The Copy in the other disk is the last that is known to be there.
    let other = CostOf::Store(second.clone());
    let cost = t.client.cost(&other).await.unwrap();
    assert_eq!((cost.versions_lost, cost.files_lost), (1, 1));

    let alerted = |s: &Status| {
        let mut alerts = s.alerts.iter().cloned();
        alerts.find(|a| a.kind == AlertKind::CopiesUnchecked)
    };
    let status = status_until(&mut t.client, |s| alerted(s).is_some()).await;
    let alert = alerted(&status).unwrap();
    assert_eq!(alert.id, format!("copies_unchecked:{first}"));
    assert_eq!(alert.store.as_ref(), Some(&first));
    assert_eq!(alert.since_ms, unchecked.since_ms);
    assert_eq!(alert.data.unchecked, Some(1));
    for _ in 0..3 {
        t.checked().await;
        let status = t.client.status().await.unwrap();
        assert_eq!(alerted(&status).as_ref(), Some(&alert));
    }
    t.agent.child.kill().unwrap();
    t.agent.child.wait().unwrap();
    t.agent = start_env(&t.home, &[&CHECKS_OFTEN[..], &alerts].concat()).await;
    t.client = t.agent.client().await;
    for _ in 0..2 {
        let status = t.client.status().await.unwrap();
        assert_eq!(alerted(&status).as_ref(), Some(&alert));
        t.checked().await;
    }
    t.until_counted(&[&second]).await;

    // Right again under the same names: the Copy counts, with no pack of it
    // put again.
    for (pack, bytes) in &t.catalog[0] {
        std::fs::write(pack, bytes).unwrap();
    }
    t.until_counted(&[&first, &second]).await;
    let status = t.until_unchecked(None).await;
    assert_eq!(alerted(&status), None);
    assert_eq!(data_packs(&t.disks[0]).len(), packs.len());
    let cost = t.client.cost(&other).await.unwrap();
    assert_eq!(cost.versions_lost, 0);
}

/// A changed byte in a change of a lost Device's Catalog Copy says nothing of
/// the packs its map would have placed, whether or not this Vault holds the
/// Version too, and however often it changes.
#[tokio::test]
async fn a_damaged_change_of_a_catalog_copy_loses_no_copy_whose_packs_are_there() {
    let mut t = FromTwoDisks::recovered().await;
    // The pack of its own File is closed before the Version comes to this
    // Vault: in one pack with it, the first disk would be given a second Copy
    // of the Version, and nothing would be in doubt.
    t.checked().await;
    t.client.add(t.tax.parent().unwrap()).await.unwrap();
    t.checked().await;
    let [first, second] = t.ids().await;
    let vault = this_device(&mut t.client).await;
    let vault = vault_of(&t.home, &vault).to_string();
    let packs = data_packs(&t.disks[0]);
    let (change, right) = t.map_in_a_change(|to, right| {
        std::fs::write(to, one_wrong(right)).unwrap();
    });
    let status = t.until_unchecked(Some(1)).await;
    let unchecked = &disk_in(&status, &t.disks[0]).unwrap().unchecked;
    let why = &unchecked.as_ref().unwrap().why;
    assert!(why.contains("without its changes from 1 on"), "{why}");
    t.until_counted(&[&second, &vault]).await;
    // Not lost: it waits, check after check.
    for _ in 0..3 {
        t.checked().await;
        assert!(t.waits(&first));
    }
    std::fs::write(&change, &right).unwrap();
    t.until_counted(&[&first, &second, &vault]).await;
    t.until_unchecked(None).await;

    // Again, now that this Device was the last to record the Copy.
    std::fs::write(&change, one_wrong(&right)).unwrap();
    t.half_put(0);
    t.until_unchecked(Some(1)).await;
    t.checked().await;
    assert!(t.waits(&first));
    assert_eq!(data_packs(&t.disks[0]), packs, "none was put again");
}

/// With the change gone without a trace, nothing says that the Copy may be
/// there: it is recorded lost, and found again once the change is back.
#[tokio::test]
async fn a_copy_lost_for_want_of_a_catalog_change_is_found_again_with_it() {
    let mut t = FromTwoDisks::recovered().await;
    t.checked().await;
    let [first, second] = t.ids().await;
    let (change, right) = t.map_in_a_change(|_, _| {});
    until_lost(&mut t.client, &t.tax, &t.id, &t.disks[0]).await;
    t.until_unchecked(None).await;
    std::fs::write(&change, &right).unwrap();
    t.until_counted(&[&first, &second]).await;

    // This Device was the last to record it, and knows the Version in packs of
    // its own, but put none of them there: damaged, the change is a doubt.
    let [_, second, vault, third] = t.known_here().await;
    t.checked().await;
    let packs = data_packs(&t.disks[0]);
    std::fs::write(&change, one_wrong(&right)).unwrap();
    t.half_put(0);
    t.until_counted(&[&second, &vault, &third]).await;
    let status = t.until_unchecked(Some(1)).await;
    t.checked().await;
    assert!(t.waits(&first));
    assert_eq!(data_packs(&t.disks[0]), packs, "none was put again");
    // The change is why, not what was left half put after it.
    let why = disk_in(&status, &t.disks[0]).unwrap().unchecked.clone();
    let why = why.unwrap().why;
    assert!(why.contains("without its changes from 1 on"), "{why}");
}

/// A Copy of its own that this Device recorded lost is not found again by its
/// own Vault's map, whether it is read before or after a restart: only by a put
/// that checks the Version (#202).
#[tokio::test]
async fn a_lost_copy_is_never_found_again_by_this_vaults_own_map() {
    let mut t = FromTwoDisks::recovered().await;
    t.checked().await;
    let photo = t.home.with_file_name("new-watched").join("photo.jpg");
    let first = t.ids().await[0].clone();
    let counts = async |client: &mut Client| {
        let stores = stores_of(client, &photo).await;
        stores.into_values().next().unwrap().contains(&first)
    };
    let until = async |client: &mut Client, want: bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while counts(client).await != want {
            assert!(Instant::now() < deadline, "never {want}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    until(&mut t.client, true).await;
    // One Copy is enough, so none is put again.
    let rule = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    t.client.set_rule(rule).await.unwrap();
    status_until(&mut t.client, |s| s.files_short == 0).await;
    let own: Vec<(PathBuf, Vec<u8>)> = (data_packs(&t.disks[0]).difference(&t.packs[0]))
        .map(|pack| (pack.clone(), std::fs::read(pack).unwrap()))
        .collect();
    for (pack, _) in &own {
        std::fs::remove_file(pack).unwrap();
    }
    until(&mut t.client, false).await;
    // The packs are back by themselves.
    for restart in [false, true] {
        if restart {
            t.restarted(|_| {}).await;
        }
        for (pack, bytes) in &own {
            std::fs::write(pack, bytes).unwrap();
        }
        // Many checks.
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!counts(&mut t.client).await, "after a restart: {restart}");
    }
}

/// While a disk fails to give a Catalog Copy nothing is recorded lost, not even
/// what this Device put and is gone; that is found once a check goes through.
#[tokio::test]
async fn nothing_is_recorded_lost_while_a_disk_fails_to_give_a_catalog_copy() {
    let mut t = FromTwoDisks::recovered().await;
    t.checked().await;
    let first = t.ids().await[0].clone();
    let unread = t.part(0, "00000099-000-001-001");
    put_whole(&unread, &vec![0; 20_000_000]);
    let disk = t.disks[0].clone();
    let failing = |s: &Status| disk_in(s, &disk).unwrap().failing.is_some();
    // No check before needed the lost Device's Catalog Copies again.
    std::fs::remove_file(t.packs[0].first().unwrap()).unwrap();
    status_until(&mut t.client, failing).await;
    let own = Vec::from_iter(data_packs(&disk).difference(&t.packs[0]).cloned());
    for pack in &own {
        std::fs::remove_file(pack).unwrap();
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(own.iter().all(|pack| !pack.exists()), "put again");
    assert!(stores_of(&mut t.client, &t.tax).await[&t.id].contains(&first));
    std::fs::remove_file(&unread).unwrap();
    put_beyond(&disk, &t.packs[0]).await;
    until_lost(&mut t.client, &t.tax, &t.id, &disk).await;
}

/// What the Rule lacks without a Copy no check can tell is put again once,
/// from this Vault, after the day such a Copy is waited for; then it can be
/// told, whatever the lost Device's Catalog Copy says.
#[tokio::test]
async fn a_copy_no_check_can_tell_is_put_again_once() {
    let wait = [("FRIDRIVE_COPY_WAIT_MS", "3000")];
    let mut t = FromTwoDisks::recovered_with(&wait).await;
    t.checked().await;
    // The file is still there, and given to this Device: its Vault holds it.
    t.client.add(t.tax.parent().unwrap()).await.unwrap();
    let [first, second] = t.ids().await;
    let before = data_packs(&t.disks[0]);
    t.damage(0);
    t.until_unchecked(Some(1)).await;
    assert_eq!(data_packs(&t.disks[0]), before, "not put again at once");
    t.until_unchecked(None).await;
    let vault = this_device(&mut t.client).await;
    let vault = vault_of(&t.home, &vault).to_string();
    t.until_counted(&[&first, &second, &vault]).await;
    let after = data_packs(&t.disks[0]);
    assert!(after.len() > before.len());
    // Never again.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(data_packs(&t.disks[0]), after);
    t.until_unchecked(None).await;
}
