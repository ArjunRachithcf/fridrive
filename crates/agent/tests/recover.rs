//! `recover` through real Agents: once every Device is lost, the Recovery
//! phrase and the Stores give back every File, its Versions and their
//! contents, on a new Device.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Fact, LibraryId, OpBatch, Origin, Placements, StoreId, StoreKind,
    Stores, SystemClock,
};
use fridrive_protocol::{
    Approve, Client, ClientError, CostOf, Health, RpcError, Rule, Status, StoreEntry, StoreStatus,
    socket_path,
};
use fridrive_store::{CatalogCopy, LocalDisk, catalog_copies, put_catalog};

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
/// once, with more of its environment.
async fn start_env(home: &Path, env: &[(&str, &str)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .envs(env.iter().copied())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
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

/// The names of the Catalog Copy packs in `disk`, with their contents.
fn catalog_packs(disk: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut packs = Vec::new();
    for entry in std::fs::read_dir(disk).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name.starts_with("catalog-") {
            packs.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
    packs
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
    let deadline = Instant::now() + Duration::from_secs(60);
    while versions_in(&disk, &key, 2).await != 1 {
        assert!(Instant::now() < deadline, "A's Catalog Copy never came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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
    let of = CostOf::Joining(asking.device.clone());
    let cost = a_client.cost(&of).await.unwrap();
    shown(&cost.stores);
    assert_eq!((cost.copies, cost.files_short), (0, 0));
    let approved = a_client
        .approve_as(Approve {
            code: asked.code,
            replacing: None,
            seen: Some(cost.seen),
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
