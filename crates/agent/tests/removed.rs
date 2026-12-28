//! What the Copies in a removed Device's Stores count for: nothing, until
//! a Device takes the Store over (ADR 0010, ADR 0024). Through real Agents
//! on this machine, reached on their direct addresses only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceId, DeviceKey, Fact, FileId, Jobs, KeptInVaults, LibraryId, Origin,
    Placements, StoreId, StoreKind, Stores, SystemClock, VersionId, Waiting,
};
use fridrive_protocol::{
    Alert, AlertData, AlertKind, Client, ClientError, Cost, CostOf, Event, FileEntry, Health,
    HeldThere, ListFiles, Next, Reason, RemoveDevice, Rule, Status, StoreEntry, StoreStatus,
    Unreached, socket_path,
};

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

    async fn status(&self) -> Status {
        self.client().await.status().await.unwrap()
    }
}

/// An Agent that syncs often and puts Copies and the Catalog's at once.
async fn start(home: &Path) -> RunningAgent {
    start_with(home, &[]).await
}

/// `start`, with more of the Agent's environment.
async fn start_with(home: &Path, env: &[(&str, &str)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_SYNC_MS", "200")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .envs(env.iter().copied())
            .spawn()
            .unwrap(),
        socket: socket_path(home),
    };
    wait_until("the Agent opens its socket", async || {
        Client::connect(&agent.socket).await.is_ok()
    })
    .await;
    agent
}

async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn copies(min_copies: u32) -> Rule {
    Rule {
        min_copies,
        media: 1,
        offsite: 0,
    }
}

/// An Agent at `home` with a new Library under `rule`.
async fn library(home: &Path, rule: Rule) -> RunningAgent {
    let agent = start(home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    client.set_rule(rule).await.unwrap();
    agent
}

/// An Agent at `home` that joined the Library of `through` and holds its
/// Rule; and its key.
async fn joined(home: &Path, through: &RunningAgent) -> (RunningAgent, String) {
    let agent = start(home).await;
    let (mut client, mut asked) = (agent.client().await, through.client().await);
    let ticket = asked.invite().await.unwrap().ticket;
    let code = client.join(&ticket).await.unwrap().code;
    let device = asked.approve(&code, None).await.unwrap().device;
    client.join_finish().await.unwrap();
    wait_until("it holds the Rule", async || {
        client.status().await.unwrap().rule.is_some()
    })
    .await;
    (agent, device)
}

fn refused<T: std::fmt::Debug>(result: Result<T, ClientError>) -> fridrive_protocol::RpcError {
    match result {
        Err(ClientError::Rpc(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The Store at the folder `path`, as `status` lists it.
fn disk_in<'a>(status: &'a Status, path: &Path) -> Option<&'a StoreStatus> {
    (status.stores.iter())
        .find(|s| matches!(&s.kind, StoreEntry::LocalDisk { path: p } if p == path))
}

/// The Catalog in `home`, whose Agent is stopped.
fn catalog(home: &Path) -> Catalog {
    catalog_by(home, Arc::new(SystemClock))
}

/// `catalog`, dated by `clock`.
fn catalog_by(home: &Path, clock: Arc<dyn Clock>) -> Catalog {
    let key = |name: &str| std::fs::read(home.join("keys").join(name)).unwrap();
    let library = blake3::derive_key("fridrive 2026 library id", &key("library.key"));
    Catalog::open(
        Db::File(home.join("library.sqlite")),
        LibraryId(library[..16].try_into().unwrap()),
        DeviceKey::from_bytes(&key("device.key").try_into().unwrap()),
        clock,
    )
    .unwrap()
}

/// Gives the Catalog in `to` the changes the one in `from` holds, as a
/// Store both reach would; both Agents are stopped.
async fn give(from: &Path, to: &Path) {
    let to = catalog(to);
    let ops = catalog(from).ops_after(&to.frontier().unwrap()).unwrap();
    to.merge(ops).await.unwrap();
}

/// The Files with a Version out of reach, as `files` lists them.
async fn listed_out_of_reach(client: &mut Client) -> Vec<FileEntry> {
    let asked = ListFiles {
        unreached: true,
        newest: true,
        ..ListFiles::default()
    };
    client.files_page(asked).await.unwrap().files
}

/// The Alert that Files have no Copy left, if there is one.
fn no_copy(status: &Status) -> Option<&Alert> {
    (status.alerts.iter()).find(|a| a.kind == AlertKind::NoCopy)
}

/// Those numbers of that Alert.
fn no_copy_of(files: u64, left_behind: u64) -> AlertData {
    AlertData {
        files: Some(files),
        left_behind: Some(left_behind),
        ..AlertData::default()
    }
}

/// The Vault of the Device whose Catalog this is.
fn vault_of(catalog: &Catalog, home: &Path) -> StoreId {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    let of = DeviceKey::from_bytes(&key.try_into().unwrap()).device();
    let stores = catalog.read(Stores).unwrap();
    (stores.iter())
        .find(|s| matches!(s.kind, StoreKind::Vault { device, .. } if device == of))
        .unwrap()
        .store
}

/// B's newest File reached only C when A removes B: on both its Copy in
/// B's Vault counts for nothing, so the File is said to be out of reach, and
/// not to wait. The same file saved at its path again brings it back.
#[tokio::test]
async fn a_file_only_a_removed_devices_vault_holds_is_out_of_reach_on_every_device() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, b_home, c_home, watched] = ["a", "b", "c", "watched"].map(|n| real.join(n));
    std::fs::create_dir(&watched).unwrap();
    let a = library(&a_home, copies(1)).await;
    let (b, b_key) = joined(&b_home, &a).await;
    let (c, _) = joined(&c_home, &a).await;
    wait_until("B and C know each other", async || {
        b.status().await.devices == 3 && c.status().await.devices == 3
    })
    .await;

    // With A off, B saves a File; C hears of it before B is lost.
    drop((a, c));
    std::fs::write(watched.join("thesis.pdf"), b"only in B's Vault").unwrap();
    let mut client = b.client().await;
    client.add(&watched).await.unwrap();
    assert_eq!(client.status().await.unwrap().files_short, 0);
    drop((client, b));
    give(&b_home, &c_home).await;

    // A removes B knowing nothing of the File.
    let a = start(&a_home).await;
    assert_eq!(a.status().await.files, 0);
    a.client().await.remove_device(&b_key).await.unwrap();
    let c = start(&c_home).await;
    for agent in [&a, &c] {
        wait_until("it holds the File and the removal", async || {
            let now = agent.status().await;
            now.files == 1 && now.devices == 2 && now.unreached.is_some()
        })
        .await;
        let now = agent.status().await;
        let gone = Unreached {
            versions: 1,
            files: 1,
            newest: 1,
            gone: 1,
            newest_gone: 1,
            ..Unreached::default()
        };
        assert_eq!((now.unreached, now.files_short), (Some(gone), 0));
        // The Vault is no Store any more, and no history says it holds it.
        assert_eq!(now.stores.len(), 2, "{:#?}", now.stores);
        let mut client = agent.client().await;
        let history = client.versions(&watched.join("thesis.pdf")).await.unwrap();
        assert_eq!(history.versions[0].stores, Some(vec![]));
        assert_eq!(history.versions[0].unreached, Some(vec![]));
        let files = listed_out_of_reach(&mut client).await;
        assert_eq!(files[0].path, watched.join("thesis.pdf"));
        assert_eq!((files[0].unreached, files[0].newest_unreached), (1, true));
    }

    let mut client = a.client().await;
    client.add(&watched).await.unwrap();
    for agent in [&a, &c] {
        wait_until("it is in reach again", async || {
            agent.status().await.unreached.is_none()
        })
        .await;
    }
    assert_eq!(client.status().await.unwrap().versions, 1);
    assert!(listed_out_of_reach(&mut client).await.is_empty());
    client
        .get(&watched.join("thesis.pdf"), &real.join("got"))
        .await
        .unwrap();
}

/// A Library of two Copies on A and B, B with a File in its Vault and on
/// its disk, both counted on A; B stopped, and its key.
async fn a_file_on_bs_disk(root: &Path) -> (RunningAgent, String, PathBuf, PathBuf) {
    let (a, _, b_key, file, disk) = with_b_running(root).await;
    (a, b_key, file, disk)
}

/// The same, and B.
async fn with_b_running(root: &Path) -> (RunningAgent, RunningAgent, String, PathBuf, PathBuf) {
    let [a_home, b_home, watched, disk] = ["a", "b", "watched", "disk"].map(|n| root.join(n));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let a = library(&a_home, copies(2)).await;
    let (b, b_key) = joined(&b_home, &a).await;
    let mut client = b.client().await;
    client.rename_device(&b_key, "Old laptop").await.unwrap();
    client.add_store(&disk, true).await.unwrap();
    let file = watched.join("tax.pdf");
    std::fs::write(&file, b"in B's Vault and on its disk").unwrap();
    client.add(&watched).await.unwrap();
    let mut on_a = a.client().await;
    wait_until("A counts both Copies", async || {
        let history = on_a.versions(&file).await;
        history.is_ok_and(|h| h.versions[0].stores.as_ref().is_some_and(|s| s.len() == 2))
    })
    .await;
    (a, b, b_key, file, disk)
}

/// What removing a Device costs is what then happens: the Copies on its
/// disk count no more either, until this Device adds the disk, with none put
/// again.
#[tokio::test]
async fn a_removed_devices_disk_counts_again_once_another_device_adds_it() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a, b_key, file, disk) = a_file_on_bs_disk(&real).await;
    let mut client = a.client().await;
    let cost = (client.cost(&CostOf::Device(b_key.clone())).await).unwrap();
    // The disk holds it still, for whoever adds it, but none here can make
    // it again.
    assert_eq!((cost.copies, cost.files_short), (2, 0));
    assert_eq!((cost.versions_unreached, cost.files_unreached), (1, 1));
    assert_eq!((cost.versions_lost, cost.stores.len()), (0, 1));
    let remove = RemoveDevice {
        device: b_key.clone(),
        seen: Some(cost.seen),
    };
    client.remove_device_as(remove).await.unwrap();

    let now = client.status().await.unwrap();
    let unreached = now.unreached.as_ref().unwrap();
    assert_eq!(
        (unreached.versions, unreached.files, unreached.gone),
        (cost.versions_unreached, cost.files_unreached, 0)
    );
    assert_eq!((now.files_short, unreached.newest), (0, 1));
    let vaults = now.stores.iter().filter(|s| s.kind == StoreEntry::Vault);
    assert_eq!(vaults.count(), 1, "{:#?}", now.stores);
    let store = disk_in(&now, &disk).unwrap().clone();
    assert_eq!(store.device, Some(b_key));
    assert!(store.device_removed);
    assert_eq!((store.copies_unreached, store.copies_waiting), (1, 0));
    assert_eq!(store.last_copy_ms, None);
    let there = HeldThere {
        store: store.id.clone(),
        versions: 1,
    };
    assert_eq!(unreached.stores, [there]);
    let history = client.versions(&file).await.unwrap();
    assert_eq!(history.versions[0].stores, Some(vec![]));
    let held = Some(vec![store.id.clone()]);
    assert_eq!(history.versions[0].unreached, held);

    let packs = |disk: &Path| {
        let all = std::fs::read_dir(disk).unwrap();
        let mut all: Vec<_> = (all.map(|e| e.unwrap().file_name().into_string().unwrap()))
            .filter(|name| name.ends_with(".pack") && !name.starts_with("catalog-"))
            .collect();
        all.sort();
        all
    };
    let before = packs(&disk);
    assert!(!before.is_empty());
    let added = client.add_store(&disk, true).await.unwrap().unwrap().store;
    assert_eq!((&added.id, added.device), (&store.id, None));
    assert_eq!((added.device_removed, added.copies_unreached), (false, 0));
    assert!(added.last_copy_ms.is_some());
    let history = client.versions(&file).await.unwrap();
    assert_eq!(history.versions[0].stores, Some(vec![store.id]));
    assert_eq!(history.versions[0].unreached, None);
    assert_eq!(client.status().await.unwrap().unreached, None);
    assert_eq!(packs(&disk), before, "nothing was put again");
    client.get(&file, &real.join("got")).await.unwrap();
}

/// A Copy that waits on the disk of the Device removed is lost with it, as no
/// Catalog Copy there reads it: that is what is told before and after, with no
/// advice to add the disk, which would not bring it back.
#[tokio::test]
async fn a_copy_that_only_waits_on_a_removed_devices_disk_is_lost_with_it() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, b_home, watched, disk] = ["a", "b", "watched", "disk"].map(|n| real.join(n));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    // One Copy is enough, so B puts none on its disk by itself.
    let a = library(&a_home, copies(1)).await;
    let (b, b_key) = joined(&b_home, &a).await;
    let file = watched.join("tax.pdf");
    std::fs::write(&file, b"on the disk, and nothing there reads it").unwrap();
    let mut on_b = b.client().await;
    on_b.add(&watched).await.unwrap();
    let store = on_b.add_store(&disk, true).await.unwrap().unwrap().store.id;
    drop((on_b, a, b));
    // As when B is lost right after it put the pack, before the Catalog Copy
    // that reads it.
    let on_b = catalog(&b_home);
    let version = on_b.read(Placements).unwrap()[0].version;
    let store = store.parse().unwrap();
    let copy = vec![Fact::CopyAdded { version, store }];
    on_b.record(Origin::User, copy).await.unwrap();
    drop(on_b);
    give(&b_home, &a_home).await;
    let a = start(&a_home).await;
    let mut client = a.client().await;
    let now = client.status().await.unwrap();
    assert_eq!(disk_in(&now, &disk).unwrap().copies_waiting, 1);
    assert_eq!(now.unreached, None);

    let cost = (client.cost(&CostOf::Device(b_key.clone())).await).unwrap();
    assert_eq!((cost.copies, cost.stores.len()), (2, 1));
    assert_eq!((cost.versions_lost, cost.files_lost), (1, 1));
    assert_eq!((cost.versions_unreached, cost.files_unreached), (1, 1));
    let remove = RemoveDevice {
        device: b_key,
        seen: Some(cost.seen),
    };
    client.remove_device_as(remove).await.unwrap();
    let gone = Unreached {
        versions: 1,
        files: 1,
        newest: 1,
        gone: 1,
        newest_gone: 1,
        ..Unreached::default()
    };
    let now = client.status().await.unwrap();
    assert_eq!(now.unreached.as_ref(), Some(&gone));

    client.add_store(&disk, true).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(client.status().await.unwrap().unreached, Some(gone));
    // What is told to help does.
    client.add(&watched).await.unwrap();
    assert_eq!(client.status().await.unwrap().unreached, None);
}

/// Two stopped Agents of one Library that knows both, A's and B's; and the
/// key of B.
async fn two_stopped(real: &Path) -> (PathBuf, PathBuf, String) {
    let [a_home, b_home] = ["a", "b"].map(|n| real.join(n));
    let a = library(&a_home, copies(1)).await;
    let (b, b_key) = joined(&b_home, &a).await;
    drop((a, b));
    (a_home, b_home, b_key)
}

/// A File at `path` with a Version, as a Device records them.
fn a_file(path: &Path) -> (VersionId, Vec<Fact>) {
    let (file, version) = (FileId::new(), VersionId::new());
    let path = path.to_owned();
    let added = Fact::VersionAdded {
        file,
        version,
        path: path.clone(),
        content: b"{}".to_vec(),
        size: 1,
        modified_ms: 1,
    };
    (version, vec![Fact::FileAdded { file, path }, added])
}

/// A sync that ended between a Version and its Copy raises no alarm, but the
/// Version is lost with its Device, and said to be before.
#[tokio::test]
async fn a_version_whose_copy_was_not_told_of_yet_is_lost_with_its_device() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a_home, b_home, b_key) = two_stopped(&real).await;
    let (_, facts) = a_file(&real.join("tax.pdf"));
    let on_b = catalog(&b_home);
    on_b.record(Origin::User, facts).await.unwrap();
    drop(on_b);
    give(&b_home, &a_home).await;

    let a = start(&a_home).await;
    let mut client = a.client().await;
    let now = client.status().await.unwrap();
    assert_eq!((now.files, now.files_short, now.unreached), (1, 1, None));
    let cost = (client.cost(&CostOf::Device(b_key.clone())).await).unwrap();
    assert_eq!((cost.versions_lost, cost.versions_unreached), (1, 1));
    client.remove_device(&b_key).await.unwrap();
    let out = client.status().await.unwrap().unreached.unwrap();
    assert_eq!((out.versions, out.gone), (1, 1));
}

/// A Copy that waits on another Device's disk is no reason to give up the
/// Store that holds the only one that counts.
#[tokio::test]
async fn a_store_is_not_retired_for_a_copy_that_only_waits_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a_home, b_home, _) = two_stopped(&real).await;
    let (own, theirs) = (StoreId::new(), StoreId::new());
    let disk = |home: &Path, store, name: &str| {
        let key = std::fs::read(home.join("keys/device.key")).unwrap();
        let device = DeviceKey::from_bytes(&key.try_into().unwrap()).device();
        let path = real.join(name);
        let kind = StoreKind::LocalDisk { device, path };
        Fact::StoreAdded { store, kind }
    };
    let on_a = catalog(&a_home);
    let (version, mut facts) = a_file(&real.join("tax.pdf"));
    let copy = |store| Fact::CopyAdded { version, store };
    facts.extend([disk(&a_home, own, "own"), copy(own)]);
    on_a.record(Origin::User, facts).await.unwrap();
    let copies = on_a.read(Waiting).unwrap();
    let copies = copies.iter().map(|w| (w.version, w.recorded_ms)).collect();
    let mapped = Fact::CopiesMapped { store: own, copies };
    on_a.record(Origin::User, vec![mapped]).await.unwrap();
    drop(on_a);
    give(&a_home, &b_home).await;
    let on_b = catalog(&b_home);
    let facts = vec![disk(&b_home, theirs, "theirs"), copy(theirs)];
    on_b.record(Origin::User, facts).await.unwrap();
    drop(on_b);
    give(&b_home, &a_home).await;

    let a = start(&a_home).await;
    let mut client = a.client().await;
    let named = own.to_string();
    let cost = client.cost(&CostOf::Store(named.clone())).await.unwrap();
    assert_eq!((cost.versions_lost, cost.versions_unreached), (1, 1));
    let error = refused(client.remove_store(&named, false).await);
    assert_eq!(error.reason(), Reason::OnlyCopies);
}

/// A Copy the Device removed puts on its own disk takes the Version from
/// those lost with it, and leaves it out of reach all the same: a cost seen
/// before is no yes to more of them.
#[tokio::test]
async fn a_device_that_copies_onto_its_own_disk_is_not_removed_at_the_cost_before() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, b_home, watched, disk, away] =
        ["a", "b", "watched", "disk", "away"].map(|n| real.join(n));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let a = library(&a_home, copies(2)).await;
    let (b, b_key) = joined(&b_home, &a).await;
    let mut on_b = b.client().await;
    on_b.add_store(&disk, true).await.unwrap();
    // Unplugged, so that B's Vault alone holds the first.
    std::fs::rename(&disk, &away).unwrap();
    std::fs::write(watched.join("0.pdf"), b"the first").unwrap();
    on_b.add(&watched).await.unwrap();
    let mut client = a.client().await;
    let of = CostOf::Device(b_key.clone());
    let mut shown = Cost::default();
    wait_until("A counts the only Copy", async || {
        shown = client.cost(&of).await.unwrap();
        shown.copies == 1 && shown.stores.len() == 1
    })
    .await;
    assert_eq!((shown.versions_lost, shown.files_lost), (1, 1));
    assert_eq!((shown.versions_unreached, shown.files_unreached), (1, 1));

    std::fs::rename(&away, &disk).unwrap();
    for n in 1..6 {
        std::fs::write(watched.join(format!("{n}.pdf")), format!("file {n}")).unwrap();
    }
    let mut now = Cost::default();
    wait_until("all six are on B's disk", async || {
        now = client.cost(&of).await.unwrap();
        now.versions_lost == 0 && now.versions_unreached == 6
    })
    .await;
    assert_eq!((now.files_unreached, now.files_short), (6, 0));
    assert_eq!(
        (&now.stores, now.unmeetable),
        (&shown.stores, shown.unmeetable)
    );
    let remove = |seen: &str| RemoveDevice {
        device: b_key.clone(),
        seen: Some(seen.to_owned()),
    };
    let error = refused(client.remove_device_as(remove(&shown.seen)).await);
    assert_eq!(error.reason(), Reason::ChangedSince);
    assert_eq!(client.devices().await.unwrap().devices.len(), 2);
    client.remove_device_as(remove(&now.seen)).await.unwrap();
    let after = client.status().await.unwrap();
    let unreached = after.unreached.unwrap();
    assert_eq!((unreached.versions, unreached.files), (6, 6), "as it said");
    assert_eq!((after.files, after.files_short), (6, 0));
}

/// So is a Copy that was made elsewhere and is gone again: a Store of
/// another Device retired meanwhile leaves its Versions with the Device
/// removed alone.
#[tokio::test]
async fn a_store_retired_meanwhile_asks_anew_about_the_versions_it_held() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a, b, b_key, _, _) = with_b_running(&real).await;
    let own = real.join("own");
    std::fs::create_dir(&own).unwrap();
    let mut client = a.client().await;
    client.add_store(&own, true).await.unwrap();
    client.set_rule(copies(3)).await.unwrap();
    let of = CostOf::Device(b_key.clone());
    let mut shown = Cost::default();
    wait_until("A's disk holds it too", async || {
        shown = client.cost(&of).await.unwrap();
        shown.versions_unreached == 0 && shown.copies == 2
    })
    .await;
    // Off, so that nobody makes the Copy again.
    drop(b);
    let named = own.to_str().unwrap();
    client.remove_store(named, false).await.unwrap();
    let now = client.cost(&of).await.unwrap();
    assert_eq!((now.versions_lost, now.versions_unreached), (0, 1));
    assert_eq!(
        (&now.stores, now.unmeetable),
        (&shown.stores, shown.unmeetable)
    );
    let remove = RemoveDevice {
        device: b_key,
        seen: Some(shown.seen),
    };
    let error = refused(client.remove_device_as(remove).await);
    assert_eq!(error.reason(), Reason::ChangedSince);
}

/// What a Rule would need is told without the Versions only a removed Device's
/// disk holds, as none can be made, and with them once another Device adds it.
#[tokio::test]
async fn a_rules_effect_counts_a_removed_devices_disk_only_once_it_is_added_again() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a, b_key, _, disk) = a_file_on_bs_disk(&real).await;
    let mut client = a.client().await;
    let mut short = async |min_copies| {
        let effect = client.rule_effect(copies(min_copies)).await.unwrap();
        (effect.files_short, effect.copies_short)
    };
    assert_eq!((short(1).await, short(2).await), ((0, 0), (0, 0)));
    a.client().await.remove_device(&b_key).await.unwrap();
    assert_eq!((short(1).await, short(2).await), ((0, 0), (0, 0)));
    a.client().await.add_store(&disk, true).await.unwrap();
    assert_eq!((short(1).await, short(2).await), ((0, 0), (1, 1)));
}

/// Files that B alone held are an Alert on A once B is removed and some time
/// went by, timed whether a client asks or not. It tells those apart that B's
/// disk holds, and changes as A adds the disk.
#[tokio::test]
async fn files_a_removed_device_alone_held_are_an_alert_after_a_while() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a, b_key, _, disk) = a_file_on_bs_disk(&real).await;
    drop(a);
    // Another File that B's Vault alone holds.
    let [a_home, b_home] = ["a", "b"].map(|n| real.join(n));
    let on_b = catalog(&b_home);
    let (first, mut facts) = a_file(&real.join("rent.pdf"));
    let store = vault_of(&on_b, &b_home);
    // In two Versions, which are one File.
    let mut newer = facts[1].clone();
    let Fact::VersionAdded { version, .. } = &mut newer else {
        unreachable!("the File, then its Version");
    };
    *version = VersionId::new();
    let copies = [first, *version].map(|version| Fact::CopyAdded { version, store });
    facts.push(newer);
    facts.extend(copies);
    on_b.record(Origin::User, facts).await.unwrap();
    drop(on_b);
    give(&b_home, &a_home).await;

    // Nothing is said before the ten minutes are over.
    let a = start(&a_home).await;
    let mut client = a.client().await;
    client.remove_device(&b_key).await.unwrap();
    let now = client.status().await.unwrap();
    let out = now.unreached.as_ref().unwrap();
    assert_eq!((out.newest, out.versions, out.gone), (2, 3, 2));
    assert_eq!(no_copy(&now), None);
    drop((client, a));

    // Timed from when the Agent saw them, before any client asked: how long
    // it takes to look is not known, so it is given longer each time.
    let soon = [("FRIDRIVE_NO_COPY_MS", "200")];
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut unasked = Duration::from_millis(500);
    let (a, now) = loop {
        let a = start_with(&a_home, &soon).await;
        tokio::time::sleep(unasked).await;
        let asked = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let asked_ms = asked.unwrap().as_millis() as u64;
        wait_until("it is an Alert", async || {
            no_copy(&a.status().await).is_some()
        })
        .await;
        let now = a.status().await;
        if no_copy(&now).unwrap().since_ms < asked_ms {
            break (a, now);
        }
        assert!(
            Instant::now() < deadline,
            "timed only once a client asked: {now:#?}"
        );
        unasked *= 2;
    };
    let alert = no_copy(&now).unwrap();
    assert_eq!((alert.id.as_str(), &alert.store), ("no_copy", &None));
    assert_eq!(alert.data, no_copy_of(2, 1));
    assert_eq!(
        alert.what,
        "2 Files have no Copy left that a Device is known to reach"
    );
    assert_eq!(
        alert.why,
        "a Store whose Device was removed still holds a Copy of the newest Version of 1 of them, \
         which counts again once a Device adds that Store; no Store is known to hold a Copy of \
         the newest Version of 1 of them that can still be read. A file you still have is kept \
         again once it is saved again at the same path in a watched folder"
    );

    let mut events = a.client().await;
    events.subscribe().await.unwrap();
    let mut client = a.client().await;
    assert_eq!(client.alerts().await.unwrap().alerts, now.alerts);
    client.add_store(&disk, true).await.unwrap();
    let raised = async {
        loop {
            match events.next_event().await.unwrap() {
                Event::AlertRaised { alert } if alert.data == no_copy_of(1, 0) => break alert,
                _ => {}
            }
        }
    };
    let raised = tokio::time::timeout(Duration::from_secs(60), raised).await;
    let raised = raised.expect("never told that one File has a Copy again");
    assert_eq!(raised.id, "no_copy");
    assert_eq!(raised.since_ms, no_copy(&now).unwrap().since_ms);
    assert_eq!(no_copy(&a.status().await), Some(&raised));
}

/// Once every File has a Copy or is in the Trash, the wait and `since_ms` of
/// the next one to lose its last start anew.
#[tokio::test]
async fn a_file_that_loses_its_copy_later_is_timed_anew() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a_home, b_home, _) = two_stopped(&real).await;
    let store = vault_of(&catalog(&b_home), &b_home);
    // B, stopped, records a File whose only Copy is lost; which one it is.
    let lost = async |name: &str| {
        let (version, mut facts) = a_file(&real.join(name));
        let Fact::FileAdded { file, .. } = facts[0] else {
            unreachable!("the File comes first");
        };
        facts.push(Fact::CopyAdded { version, store });
        facts.push(Fact::CopyLost { version, store });
        let on_b = catalog(&b_home);
        on_b.record(Origin::User, facts).await.unwrap();
        file
    };
    let file = lost("tax.pdf").await;
    give(&b_home, &a_home).await;
    let a = start_with(&a_home, &[("FRIDRIVE_NO_COPY_MS", "200")]).await;
    wait_until("the first is an Alert", async || {
        no_copy(&a.status().await).is_some()
    })
    .await;
    let first = no_copy(&a.status().await).unwrap().since_ms;

    let on_b = catalog(&b_home);
    let trashed = vec![Fact::FileTrashed { file }];
    on_b.record(Origin::User, trashed).await.unwrap();
    drop(on_b);
    let b = start(&b_home).await;
    wait_until("the Alert ends", async || {
        no_copy(&a.status().await).is_none()
    })
    .await;
    drop(b);
    let between = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let between = between.unwrap().as_millis() as u64;
    lost("rent.pdf").await;
    let _b = start(&b_home).await;
    wait_until("the second is an Alert", async || {
        no_copy(&a.status().await).is_some()
    })
    .await;
    let now = a.status().await;
    let alert = no_copy(&now).unwrap();
    assert_eq!(alert.data, no_copy_of(1, 0));
    assert!(
        first < between && alert.since_ms >= between,
        "timed since {first}, over at {between}: {alert:?}"
    );
}

/// While a Device takes the Catalog in after joining, what it has so far is
/// no reason to say that a File has no Copy.
#[tokio::test]
async fn no_file_is_said_to_have_no_copy_while_a_device_catches_up() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, c_home] = ["a", "c"].map(|n| real.join(n));
    drop(library(&a_home, copies(1)).await);
    let on_a = catalog(&a_home);
    let store = vault_of(&on_a, &a_home);
    // The first File has lost its Copy; hundreds come after it.
    let (version, mut facts) = a_file(&real.join("tax.pdf"));
    facts.push(Fact::CopyAdded { version, store });
    facts.push(Fact::CopyLost { version, store });
    on_a.record(Origin::User, facts).await.unwrap();
    for n in 0..500 {
        let (version, mut facts) = a_file(&real.join(format!("{n}.txt")));
        facts.push(Fact::CopyAdded { version, store });
        on_a.record(Origin::User, facts).await.unwrap();
    }
    drop(on_a);

    // Small rounds, so that it takes many.
    let small = [
        ("FRIDRIVE_SYNC_BATCH_BYTES", "16000"),
        ("FRIDRIVE_TEST_ROUND_MS", "100"),
        ("FRIDRIVE_NO_COPY_MS", "0"),
    ];
    let a = start_with(&a_home, &small).await;
    let c = start_with(&c_home, &small).await;
    let (mut client, mut asked) = (c.client().await, a.client().await);
    let ticket = asked.invite().await.unwrap().ticket;
    let code = client.join(&ticket).await.unwrap().code;
    asked.approve(&code, None).await.unwrap();
    client.join_finish().await.unwrap();
    let mut held_back = false;
    wait_until("it is level, and says so", async || {
        let now = client.status().await.unwrap();
        if now.rule_catching_up {
            assert_eq!(no_copy(&now), None);
            held_back |= now.unreached.is_some();
        }
        no_copy(&now).is_some()
    })
    .await;
    assert!(held_back, "the File never came before the rest");
    let now = client.status().await.unwrap();
    assert_eq!(no_copy(&now).unwrap().data, no_copy_of(1, 0));
}

/// Retiring a removed Device's disk still warns of the Versions whose only
/// Copy it holds, though that Copy does not count.
#[tokio::test]
async fn a_removed_devices_disk_with_an_only_copy_is_retired_only_as_lost() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a, b_key, _, disk) = a_file_on_bs_disk(&real).await;
    let mut client = a.client().await;
    client.remove_device(&b_key).await.unwrap();
    let id = disk_in(&client.status().await.unwrap(), &disk)
        .unwrap()
        .id
        .clone();
    let cost = client.cost(&CostOf::Store(id.clone())).await.unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (1, 1));
    assert_eq!((cost.files_lost, cost.files_short), (1, 0));

    let named = disk.to_str().unwrap();
    let error = refused(client.remove_store(named, false).await);
    assert_eq!(error.reason(), Reason::OnlyCopies);
    assert_eq!(
        error.message,
        format!(
            "1 Versions have their only Copy in {named}, which Device Old laptop reached before \
             it was removed. To keep them, add it on a Device it is connected to"
        )
    );
    assert_eq!(
        error.next_step(),
        Some(&Next::RemoveStoreLost { store: id.clone() })
    );
    let data = error.data.unwrap();
    assert_eq!(
        (data.versions, data.store, data.device),
        (Some(1), Some(id), Some(b_key))
    );

    let removed = client.remove_store(named, true).await.unwrap();
    assert_eq!((removed.copies_lost, removed.versions_lost), (1, 1));
    assert!(disk_in(&client.status().await.unwrap(), &disk).is_none());
}

/// A Device removed still restores what its own Vault holds, though that
/// counts for nothing, and so raises no Alert that it cannot.
#[tokio::test]
async fn a_device_removed_still_restores_from_its_own_vault() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, b_home, watched] = ["a", "b", "watched"].map(|n| real.join(n));
    std::fs::create_dir(&watched).unwrap();
    let a = library(&a_home, copies(1)).await;
    let (b, _) = joined(&b_home, &a).await;
    let mut client = a.client().await;
    let a_key = client.devices().await.unwrap().devices.remove(0).device;
    let file = watched.join("note.txt");
    std::fs::write(&file, b"in A's Vault").unwrap();
    client.add(&watched).await.unwrap();
    wait_until("B holds the File", async || b.status().await.files == 1).await;
    drop((client, a, b));
    // The removal alone, as from a Device that knew of no Copy there.
    let device = DeviceId(
        data_encoding::HEXLOWER.decode(a_key.as_bytes()).unwrap()[..]
            .try_into()
            .unwrap(),
    );
    let removal = catalog(&b_home);
    let removal = removal.record(Origin::User, vec![Fact::DeviceRemoved { device }]);
    removal.await.unwrap();
    give(&b_home, &a_home).await;

    let a = start_with(&a_home, &[("FRIDRIVE_NO_COPY_MS", "0")]).await;
    let now = a.status().await;
    assert_eq!(now.health, Health::Stopped);
    assert_eq!(now.unreached.as_ref().unwrap().newest, 1);
    assert_eq!(no_copy(&now), None);
    let mut client = a.client().await;
    // Getting it would record the person's word, which it no longer can: that
    // is what it says, and not that nothing holds the Version.
    let error = refused(client.get(&file, &real.join("got")).await);
    assert!(
        error.message.contains("was removed from the Library"),
        "{error:?}"
    );
    let version = client.versions(&file).await.unwrap().versions[0].id.clone();
    std::fs::remove_file(&file).unwrap();
    client.restore_version(&file, &version).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"in A's Vault");
}

/// A's Vault keeps B's File as a last resort, and is about to let it go, as
/// B's disk took a Copy, when A removes B: its Copy is the only one left in
/// reach then, as was told, and stays (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_copy_about_to_be_released_stays_when_a_removal_comes_first() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, b_home, watched, disk] = ["a", "b", "watched", "disk"].map(|n| real.join(n));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let hold = real.join("hold");
    let env = [("FRIDRIVE_TEST_RELEASE_WAIT_FILE", hold.to_str().unwrap())];
    let a = start_with(&a_home, &env).await;
    let mut client = a.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    client.set_rule(copies(2)).await.unwrap();
    let (b, b_key) = joined(&b_home, &a).await;
    let mut on_b = b.client().await;
    let file = watched.join("tax.pdf");
    std::fs::write(&file, b"B's, and kept in A's Vault").unwrap();
    on_b.add(&watched).await.unwrap();
    let mut held = async |n| {
        wait_until("A counts the Copies", async || {
            let history = client.versions(&file).await;
            history.is_ok_and(|h| h.versions[0].stores.as_ref().is_some_and(|s| s.len() == n))
        })
        .await;
    };
    held(2).await;

    // The Rule is met without A's Copy once B's disk holds one.
    std::fs::write(&hold, b"").unwrap();
    on_b.add_store(&disk, true).await.unwrap();
    held(3).await;
    let waiting = real.join("hold.waiting");
    wait_until("A is about to release", async || waiting.exists()).await;
    let of = CostOf::Device(b_key.clone());
    let cost = client.cost(&of).await.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (2, 0));
    let remove = RemoveDevice {
        device: b_key,
        seen: Some(cost.seen),
    };
    client.remove_device_as(remove).await.unwrap();
    std::fs::remove_file(&hold).unwrap();

    // Long enough for the release, and for rounds after it.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let now = client.status().await.unwrap();
    assert_eq!(now.unreached, None, "none was told of");
    let history = client.versions(&file).await.unwrap();
    assert_eq!(history.versions[0].stores.as_ref().unwrap().len(), 1);
    client.get(&file, &real.join("got")).await.unwrap();
}

/// Three Devices of a Library whose Rule asks for two Copies, all stopped: B
/// saved a File, of which K keeps a Copy in its Vault as a last resort, and R
/// knows both. No Device has another Store.
struct KeptByK {
    k_home: PathBuf,
    b_home: PathBuf,
    r_home: PathBuf,
    b_key: String,
    file: PathBuf,
    disk: PathBuf,
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

const BYTES: &[u8] = b"B's, and kept in K's Vault";

async fn kept_by_k(real: &Path) -> KeptByK {
    let [k_home, b_home, r_home] = ["k", "b", "r"].map(|n| real.join(n));
    let [watched, disk] = ["watched", "disk"].map(|n| real.join(n));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let k = library(&k_home, copies(2)).await;
    let (b, b_key) = joined(&b_home, &k).await;
    let (r, _) = joined(&r_home, &k).await;
    let file = watched.join("tax.pdf");
    std::fs::write(&file, BYTES).unwrap();
    b.client().await.add(&watched).await.unwrap();
    for agent in [&k, &b, &r] {
        counts(agent, &file, 2).await;
    }
    // Until a sync ended level, R, just joined, counts on no last-resort Copy;
    // and that one did is to outlast its Agent.
    wait_until("R is level with K", async || {
        let kept = std::fs::read(r_home.join("health.json")).unwrap_or_default();
        serde_json::from_slice(&kept).is_ok_and(|kept: serde_json::Value| {
            let devices = kept["devices"].as_object();
            devices.is_some_and(|all| all.values().any(|d| d["last_sync_ms"].is_u64()))
        })
    })
    .await;
    KeptByK {
        k_home,
        b_home,
        r_home,
        b_key,
        file,
        disk,
    }
}

/// Waits until `agent` counts `n` Copies of the one Version of `file`.
async fn counts(agent: &RunningAgent, file: &Path, n: usize) {
    let mut client = agent.client().await;
    wait_until(&format!("{n} Copies are counted"), async || {
        let history = client.versions(file).await;
        history.is_ok_and(|h| h.versions[0].stores.as_ref().map_or(0, Vec::len) == n)
    })
    .await;
}

/// How many Versions the Vault in `home` was let go of and has not forgotten.
fn let_go(home: &Path) -> usize {
    let list = std::fs::read(home.join("let-go.json")).unwrap_or(b"[]".to_vec());
    serde_json::from_slice::<Vec<[u8; 16]>>(&list)
        .unwrap()
        .len()
}

impl KeptByK {
    /// B's disk takes a Copy, and K lets go of its own, which R, asleep, does
    /// not hear of.
    async fn k_releases(&self) {
        let (k, b) = (start(&self.k_home).await, start(&self.b_home).await);
        let mut on_b = b.client().await;
        on_b.add_store(&self.disk, true).await.unwrap();
        wait_until("K lets go of its Copy", async || {
            !held_by_k(&self.k_home) && copies_in(&self.k_home) == 2
        })
        .await;
        // Long enough for its Vault to forget the Version, were it to.
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(k);
    }

    /// R, hearing of no other Device, removes B: K's Copy is left, as it is
    /// told.
    async fn r_removes_b(&self) {
        let r = start_with(&self.r_home, &NO_ROOM).await;
        let mut client = r.client().await;
        let of = CostOf::Device(self.b_key.clone());
        let cost = client.cost(&of).await.unwrap();
        assert_eq!((cost.copies, cost.versions_unreached), (1, 0));
        client.remove_device(&self.b_key).await.unwrap();
    }

    /// K and R hear of each other: K's Copy is there, and still kept only as a
    /// last resort, so it goes for good once one is enough and a Store of K's
    /// can take it.
    async fn k_still_holds_it(&self) {
        let (k, r) = (start(&self.k_home).await, start(&self.r_home).await);
        let mut on_k = k.client().await;
        wait_until("K hears of the removal", async || {
            on_k.devices().await.unwrap().devices.len() == 2
        })
        .await;
        for agent in [&k, &r] {
            // R's Vault keeps the second the Rule asks for.
            counts(agent, &self.file, 2).await;
            assert_eq!(agent.status().await.unreached, None);
        }
        let got = self.disk.with_file_name("got");
        r.client().await.get(&self.file, &got).await.unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), BYTES);

        on_k.set_rule(copies(1)).await.unwrap();
        let own = self.disk.with_file_name("own");
        std::fs::create_dir(&own).unwrap();
        on_k.add_store(&own, true).await.unwrap();
        wait_until("K's Vault forgets it", async || {
            !held_by_k(&self.k_home) && let_go(&self.k_home) == 0
        })
        .await;
    }
}

/// The environment of an Agent whose Vault never has room for another Device's
/// Version.
const NO_ROOM: [(&str, &str); 1] = [("FRIDRIVE_KEEP_FREE_PERCENT", "100")];

/// Whether K's Vault, the first of the Library, holds the one Version, as the
/// Catalog in `home` says.
fn held_by_k(home: &Path) -> bool {
    let catalog = catalog(home);
    let stores = catalog.read(Stores).unwrap();
    let vault = (stores.iter()).find(|s| matches!(s.kind, StoreKind::Vault { .. }));
    let vault = vault.unwrap().store;
    let placements = catalog.read(Placements).unwrap();
    placements[0].stores.contains(&vault)
}

/// How many Copies of the one Version count, as the Catalog in `home` says.
fn copies_in(home: &Path) -> usize {
    catalog(home).read(Placements).unwrap()[0].stores.len()
}

/// R counts on the Copy K let go of, which it did not hear of yet (#406).
#[tokio::test]
async fn a_copy_let_go_before_a_removal_that_counts_on_it_is_held_again() {
    let root = tempfile::tempdir().unwrap();
    let kept = kept_by_k(&std::fs::canonicalize(root.path()).unwrap()).await;
    kept.k_releases().await;
    kept.r_removes_b().await;
    kept.k_still_holds_it().await;
}

/// K lets go of the Copy a removal counted on, which it did not hear of yet
/// (#406).
#[tokio::test]
async fn a_copy_let_go_after_a_removal_not_heard_of_is_held_again() {
    let root = tempfile::tempdir().unwrap();
    let kept = kept_by_k(&std::fs::canonicalize(root.path()).unwrap()).await;
    kept.r_removes_b().await;
    kept.k_releases().await;
    kept.k_still_holds_it().await;
}

/// K's Agent records its Copy again on its own, as a last resort still, when no
/// other Vault can take one (#406).
#[tokio::test]
async fn the_agent_holds_again_a_copy_it_let_go_when_no_other_device_can_keep_one() {
    let root = tempfile::tempdir().unwrap();
    let kept = kept_by_k(&std::fs::canonicalize(root.path()).unwrap()).await;
    kept.k_releases().await;
    kept.r_removes_b().await;
    let k = start(&kept.k_home).await;
    let r = start_with(&kept.r_home, &NO_ROOM).await;
    for agent in [&k, &r] {
        let mut client = agent.client().await;
        wait_until("it holds the removal and K's Copy", async || {
            let history = client.versions(&kept.file).await.unwrap();
            client.devices().await.unwrap().devices.len() == 2
                && history.versions[0].stores.as_ref().map_or(0, Vec::len) == 1
        })
        .await;
        assert_eq!(agent.status().await.unreached, None);
    }
    assert!(held_by_k(&kept.k_home));
    let got = kept.disk.with_file_name("got");
    r.client().await.get(&kept.file, &got).await.unwrap();
    assert_eq!(std::fs::read(&got).unwrap(), BYTES);
    let last_resort = catalog(&kept.k_home).read(KeptInVaults).unwrap();
    assert_eq!(last_resort.len(), 1);
}

/// K, asleep, holds what it let go of whole still when R removes B, whose Copy
/// was the last that counts: R's Alert that no Store is known to hold one ends
/// by itself once K wakes (#287, #406).
#[tokio::test]
async fn the_alert_of_no_copy_ends_once_the_device_that_holds_one_still_wakes() {
    let root = tempfile::tempdir().unwrap();
    let kept = kept_by_k(&std::fs::canonicalize(root.path()).unwrap()).await;
    let (k, b) = (start(&kept.k_home).await, start(&kept.b_home).await);
    b.client().await.set_rule(copies(1)).await.unwrap();
    wait_until("B hears K let go of its Copy", async || {
        !held_by_k(&kept.b_home)
    })
    .await;
    drop((k, b));
    give(&kept.b_home, &kept.r_home).await;
    let r = start_with(&kept.r_home, &[("FRIDRIVE_NO_COPY_MS", "200")]).await;
    let mut client = r.client().await;
    client.remove_device(&kept.b_key).await.unwrap();
    wait_until("it is an Alert", async || {
        no_copy(&r.status().await).is_some()
    })
    .await;
    let now = r.status().await;
    let alert = no_copy(&now).unwrap();
    assert_eq!(alert.data, no_copy_of(1, 0));
    // Said only where there is another Device.
    let may = "A Device that has not synced since may still hold one";
    assert!(alert.why.contains(may), "{}", alert.why);
    assert_eq!(let_go(&kept.k_home), 1);

    let _k = start(&kept.k_home).await;
    wait_until("the Alert ends", async || {
        no_copy(&r.status().await).is_none()
    })
    .await;
    assert_eq!(r.status().await.unreached, None);
    let got = kept.disk.with_file_name("got");
    client.get(&kept.file, &got).await.unwrap();
    assert_eq!(std::fs::read(&got).unwrap(), BYTES);
}

/// The Rule needs many Copies again that K let go of and holds for R, asleep:
/// reading them back holds up nothing else K has to do (#406).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn many_copies_held_again_hold_up_no_other_plan() {
    const MANY: usize = 150;
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [k_home, b_home, r_home, watched, disk] =
        ["k", "b", "r", "watched", "disk"].map(|n| real.join(n));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let k = library(&k_home, copies(2)).await;
    let (b, _) = joined(&b_home, &k).await;
    let (r, _) = joined(&r_home, &k).await;
    // Heard of here: no Vault of its takes a Copy, as it sleeps from now on.
    drop(r);
    for i in 0..MANY {
        std::fs::write(watched.join(format!("{i}.txt")), format!("File {i}")).unwrap();
    }
    let mut on_b = b.client().await;
    on_b.add(&watched).await.unwrap();
    let in_k = || {
        let catalog = catalog(&k_home);
        let stores = catalog.read(Stores).unwrap();
        let vault = (stores.iter()).find(|s| matches!(s.kind, StoreKind::Vault { .. }));
        let vault = vault.unwrap().store;
        let placements = catalog.read(Placements).unwrap();
        placements
            .iter()
            .filter(|p| p.stores.contains(&vault))
            .count()
    };
    wait_until("K keeps a Copy of each", async || in_k() == MANY).await;
    on_b.add_store(&disk, true).await.unwrap();
    wait_until("K lets go of all", async || in_k() == 0).await;
    drop(k);
    let k = start_with(&k_home, &[("FRIDRIVE_TEST_HELD_AGAIN", "1")]).await;
    let new = watched.join("new.txt");
    std::fs::write(&new, "saved meanwhile").unwrap();
    on_b.set_rule(copies(3)).await.unwrap();
    counts(&k, &new, 3).await;
    let held = in_k();
    assert!(held < MANY, "only after all {held}");
    wait_until("K records each again", async || in_k() == MANY + 1).await;
}

/// K let go of its Copy, and forgot it once all had heard. N joins after, and
/// while it takes the Catalog it holds the Library as it was before: it counts
/// on no last-resort Copy when it tells what removing B costs (#406).
#[tokio::test]
async fn a_device_still_catching_up_after_joining_counts_on_no_last_resort_copy() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [k_home, b_home, n_home, watched, disk] =
        ["k", "b", "n", "watched", "disk"].map(|n| real.join(n));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let k = library(&k_home, copies(2)).await;
    let (b, b_key) = joined(&b_home, &k).await;
    let file = watched.join("tax.pdf");
    std::fs::write(&file, BYTES).unwrap();
    let mut on_b = b.client().await;
    on_b.add(&watched).await.unwrap();
    counts(&k, &file, 2).await;
    // Changes between, which N takes a while to take in.
    for i in 0..60 {
        (on_b
            .rename_device(&b_key, &format!("Laptop of the year {i}"))
            .await)
            .unwrap();
    }
    on_b.add_store(&disk, true).await.unwrap();
    wait_until("K's Vault forgets it", async || {
        !held_by_k(&k_home) && let_go(&k_home) == 0
    })
    .await;
    drop(k);
    // A slow Link and small batches: a large Library in small.
    let slow = [
        ("FRIDRIVE_SYNC_BATCH_BYTES", "3000"),
        ("FRIDRIVE_TEST_ROUND_MS", "700"),
    ];
    let k = start_with(&k_home, &slow).await;
    let n = start_with(&n_home, &slow).await;
    let (mut on_n, mut on_k) = (n.client().await, k.client().await);
    let ticket = on_k.invite().await.unwrap().ticket;
    let code = on_n.join(&ticket).await.unwrap().code;
    on_k.approve(&code, None).await.unwrap();
    on_n.join_finish().await.unwrap();
    wait_until(
        "N hears K kept a Copy, not yet that it let go",
        async || !catalog(&n_home).read(KeptInVaults).unwrap().is_empty(),
    )
    .await;
    let cost = on_n.cost(&CostOf::Device(b_key.clone())).await.unwrap();
    let kept = catalog(&n_home).read(KeptInVaults).unwrap();
    assert!(!kept.is_empty(), "N caught up before it told");
    assert_eq!(cost.versions_unreached, 1);
}

/// K, not heard of for long, may have let go of its Copy and hold it no longer
/// by the time it hears of B's removal, so it is not counted on (#406).
#[tokio::test]
async fn a_last_resort_copy_of_a_device_not_heard_of_for_long_is_not_counted_on() {
    let root = tempfile::tempdir().unwrap();
    let kept = kept_by_k(&std::fs::canonicalize(root.path()).unwrap()).await;
    let r = start_with(&kept.r_home, &[("FRIDRIVE_HOLD_MS", "20000")]).await;
    let mut client = r.client().await;
    let of = CostOf::Device(kept.b_key.clone());
    let cost = client.cost(&of).await.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (1, 0));
    tokio::time::sleep(Duration::from_secs(10)).await;
    let cost = client.cost(&of).await.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (1, 1));
    // Heard of again, it is, though it has nothing new to tell.
    let _k = start(&kept.k_home).await;
    wait_until("K's Copy is counted on", async || {
        client.cost(&of).await.unwrap().versions_unreached == 0
    })
    .await;
}

/// K let go of its Copy, with its clock far ahead, and holds it no longer. R
/// syncs with K, and holds those changes back: it counts on no last-resort Copy
/// of K's, nor once it started again and K sleeps (#406).
#[tokio::test]
async fn a_last_resort_copy_of_a_device_whose_changes_are_held_back_is_not_counted_on() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let kept = kept_by_k(&real).await;
    let clock = real.join("clock");
    std::fs::write(&clock, (40 * DAY_MS).to_string()).unwrap();
    let ahead = [("FRIDRIVE_TEST_CLOCK_FILE", clock.to_str().unwrap())];
    let k = start_with(&kept.k_home, &ahead).await;
    let b = start(&kept.b_home).await;
    let r = start(&kept.r_home).await;
    let mut client = r.client().await;
    let of = CostOf::Device(kept.b_key.clone());
    b.client().await.add_store(&kept.disk, true).await.unwrap();
    wait_until("K lets go of its Copy", async || !held_by_k(&kept.k_home)).await;
    let device = |s: &fridrive_protocol::SyncStatus| s.held_back.is_some();
    wait_until("R holds K's changes back", async || {
        r.status().await.syncs.iter().any(device)
    })
    .await;
    // B's disk took a Copy, and goes with B.
    let cost = client.cost(&of).await.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (2, 1));

    drop((client, k, b, r));
    let r = start(&kept.r_home).await;
    let cost = r.client().await.cost(&of).await.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (2, 1));
}

/// A clock as far ahead as K's.
struct Ahead;

impl Clock for Ahead {
    fn now_ms(&self) -> u64 {
        SystemClock.now_ms() + 40 * DAY_MS
    }
}

/// Changes held back that come another way, as in a Catalog Copy read, are known
/// all the same: K, which kept its Copy, counts as heard once a sync with it
/// shows that none is lacking (#406).
#[tokio::test]
async fn a_device_whose_changes_came_another_way_after_all_is_counted_on_again() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let kept = kept_by_k(&real).await;
    let clock = real.join("clock");
    std::fs::write(&clock, (40 * DAY_MS).to_string()).unwrap();
    let ahead = [("FRIDRIVE_TEST_CLOCK_FILE", clock.to_str().unwrap())];
    let k = start_with(&kept.k_home, &ahead).await;
    let r = start(&kept.r_home).await;
    let mut on_k = k.client().await;
    let devices = on_k.devices().await.unwrap().devices;
    let this = devices.iter().find(|d| d.this).unwrap();
    on_k.rename_device(&this.device, "Upstairs").await.unwrap();
    let of = CostOf::Device(kept.b_key.clone());
    let mut client = r.client().await;
    wait_until("K's Copy is not counted on", async || {
        client.cost(&of).await.unwrap().versions_unreached == 1
    })
    .await;

    drop((client, r));
    let changes = catalog(&kept.k_home);
    let there = catalog_by(&kept.r_home, Arc::new(Ahead));
    let changes = changes.ops_after(&there.frontier().unwrap()).unwrap();
    assert!(there.merge(changes).await.unwrap().held_back.is_empty());
    drop(there);
    let r = start(&kept.r_home).await;
    let mut client = r.client().await;
    wait_until("K's Copy is counted on again", async || {
        client.cost(&of).await.unwrap().versions_unreached == 0
    })
    .await;
}

/// Waits until R says the Vaults of K, B and R and the disk, as `named`, hold
/// the one Version, no others, and no Job is open.
async fn held_in(kept: &KeptByK, named: &[&str]) {
    wait_until(&format!("only {named:?} hold it"), async || {
        let catalog = catalog(&kept.r_home);
        let stores = catalog.read(Stores).unwrap();
        // Added in this order.
        let names = ["k", "b", "r", "disk"];
        let of = |store: &StoreId| names[stores.iter().position(|s| s.store == *store).unwrap()];
        let held = catalog.read(Placements).unwrap().remove(0).stores;
        let held: BTreeSet<&str> = held.iter().map(of).collect();
        held == named.iter().copied().collect() && catalog.read(Jobs).unwrap().is_empty()
    })
    .await;
}

/// R's Vault does not let its own Copy go for that one either, until K is heard
/// of again, though K has nothing new to tell (#406).
#[tokio::test]
async fn a_copy_is_not_let_go_for_one_of_a_device_not_heard_of_for_long() {
    let root = tempfile::tempdir().unwrap();
    let kept = kept_by_k(&std::fs::canonicalize(root.path()).unwrap()).await;
    let (k, b, r) = (
        start(&kept.k_home).await,
        start(&kept.b_home).await,
        start(&kept.r_home).await,
    );
    r.client().await.set_rule(copies(3)).await.unwrap();
    held_in(&kept, &["k", "b", "r"]).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    drop((k, b, r));

    let env = [("FRIDRIVE_HOLD_MS", "8000"), ("FRIDRIVE_REACH_MS", "100")];
    let r = start_with(&kept.r_home, &env).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut client = r.client().await;
    // Nor is the person told that it would.
    let this = (client.devices().await.unwrap().devices.into_iter())
        .find(|d| d.this)
        .unwrap();
    let effect = client.rule_effect(copies(2)).await.unwrap();
    assert!(effect.let_go.iter().all(|l| l.device != this.device));
    client.set_rule(copies(2)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    held_in(&kept, &["k", "b", "r"]).await;
    let _k = start(&kept.k_home).await;
    held_in(&kept, &["k", "b"]).await;
}

/// Nor is a Store retired on its own for it, until that Device is heard of
/// again (#406).
#[tokio::test]
async fn a_store_is_not_retired_for_a_last_resort_copy_of_a_device_not_heard_of_for_long() {
    let root = tempfile::tempdir().unwrap();
    let kept = kept_by_k(&std::fs::canonicalize(root.path()).unwrap()).await;
    let (k, r) = (start(&kept.k_home).await, start(&kept.r_home).await);
    let mut client = r.client().await;
    // R's Vault keeps the third; its disk takes it from there; and once B is
    // removed the Vault keeps one again, until two are enough. Each is waited
    // for, as a Copy whose Job ends under way is the person's.
    client.set_rule(copies(3)).await.unwrap();
    held_in(&kept, &["k", "b", "r"]).await;
    client.add_store(&kept.disk, true).await.unwrap();
    held_in(&kept, &["k", "b", "disk"]).await;
    client.remove_device(&kept.b_key).await.unwrap();
    held_in(&kept, &["k", "r", "disk"]).await;
    client.set_rule(copies(2)).await.unwrap();
    held_in(&kept, &["k", "disk"]).await;
    // Else R would record it again once K is silent.
    wait_until("R's Vault forgets it", async || let_go(&kept.r_home) == 0).await;
    drop((k, r));

    std::fs::rename(&kept.disk, kept.disk.with_file_name("unplugged")).unwrap();
    let env = [
        ("FRIDRIVE_HOLD_MS", "4000"),
        ("FRIDRIVE_REACH_MS", "100"),
        ("FRIDRIVE_RETIRE_MS", "4000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "3000"),
    ];
    let r = start_with(&kept.r_home, &env).await;
    let disk = async || disk_in(&r.status().await, &kept.disk).cloned();
    wait_until("the disk is due to be retired, and kept", async || {
        let alerts = r.status().await.alerts;
        alerts.iter().any(|a| a.data.only_copies == Some(1))
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(disk().await.is_some());
    let _k = start(&kept.k_home).await;
    wait_until("the disk is retired", async || disk().await.is_none()).await;
    assert_eq!(r.status().await.unreached, None);
}
