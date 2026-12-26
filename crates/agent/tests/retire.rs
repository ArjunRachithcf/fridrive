//! Retiring a Store gone for good (#140, ADR 0024): by `fri store remove`,
//! and on its own once this Device has not reached it for long, after an
//! Alert. Through a real Agent, its socket and temporary folders standing
//! in for disks.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, LibraryId, Placements, RetiredStores, StoreId, StoreKind, Stores,
    SystemClock,
};
use fridrive_protocol::{
    AlertKind, Client, ClientError, Cost, CostOf, Event, Next, Reason, RemoveDevice, RemoveStore,
    RpcError, Rule, Status, StoreEntry, socket_path,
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

async fn start(home: &Path, env: &[(&str, &str)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_REACH_MS", "100")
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

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

struct Dirs {
    _root: tempfile::TempDir,
    home: PathBuf,
    watched: PathBuf,
    disks: [PathBuf; 2],
    /// Where a disk goes while it is unplugged.
    away: PathBuf,
}

fn dirs() -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let dirs = Dirs {
        home: real.join("home"),
        watched: real.join("watched"),
        disks: [real.join("disk1"), real.join("disk2")],
        away: real.join("away"),
        _root: root,
    };
    for dir in [&dirs.watched, &dirs.disks[0], &dirs.disks[1]] {
        std::fs::create_dir(dir).unwrap();
    }
    dirs
}

/// A Library whose Rule asks for 2 Copies on one kind of media, with a
/// watched File whose Version is in the Vault and in the first disk.
async fn library_with_a_copy_on_disk(dirs: &Dirs, env: &[(&str, &str)]) -> RunningAgent {
    let agent = start(&dirs.home, env).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    client.add_store(&dirs.disks[0], true).await.unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"first").unwrap();
    client.add(&dirs.watched).await.unwrap();
    let disk = store_at(&dirs.home, &dirs.disks[0]);
    until(|| held_in(&dirs.home).contains(&disk)).await;
    agent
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

/// The Store at the folder `path`.
fn store_at(home: &Path, path: &Path) -> StoreId {
    (catalog(home).read(Stores).unwrap().into_iter())
        .find(|s| matches!(&s.kind, StoreKind::LocalDisk { path: p, .. } if p == path))
        .unwrap()
        .store
}

/// The Stores holding the one Version.
fn held_in(home: &Path) -> Vec<StoreId> {
    let placements = catalog(home).read(Placements).unwrap();
    placements.first().map_or(Vec::new(), |p| p.stores.clone())
}

async fn until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "never came true");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn status_until(client: &mut Client, done: impl Fn(&Status) -> bool) -> Status {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = client.status().await.unwrap();
        if done(&status) {
            return status;
        }
        assert!(Instant::now() < deadline, "status is still {status:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn cost_until(client: &mut Client, of: &CostOf, done: impl Fn(&Cost) -> bool) -> Cost {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let cost = client.cost(of).await.unwrap();
        if done(&cost) {
            return cost;
        }
        assert!(Instant::now() < deadline, "the cost is still {cost:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn error<T: std::fmt::Debug>(result: Result<T, ClientError>, code: i64) -> String {
    match result {
        Err(ClientError::Rpc(RpcError {
            code: c, message, ..
        })) if c == code => message,
        other => panic!("expected error {code}, got {other:?}"),
    }
}

/// A Store the user says is gone is retired: it leaves `fri status`, its
/// Copies are lost, and the Planner makes them again in another Store.
#[tokio::test]
async fn a_store_removed_is_retired_and_its_copies_made_again_elsewhere() {
    let dirs = dirs();
    let agent = library_with_a_copy_on_disk(&dirs, &[]).await;
    let mut client = agent.client().await;
    let disk = store_at(&dirs.home, &dirs.disks[0]);

    // Named by nothing the Library has, or by the Vault, it is refused.
    let why = error(
        client.remove_store("/media/nothing", false).await,
        RpcError::NOT_FOUND,
    );
    assert!(why.contains("no Store"), "{why}");
    let vault = (catalog(&dirs.home).read(Stores).unwrap().into_iter())
        .find(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .unwrap()
        .store;
    // The start of an id shorter than `fri` shows is refused, as retiring
    // is for good (#223).
    let Err(ClientError::Rpc(short)) = client.remove_store(&vault.to_string()[..7], true).await
    else {
        panic!("a short start of an id retired a Store");
    };
    assert_eq!(short.code, RpcError::INVALID_PARAMS);
    assert_eq!(short.reason(), Reason::TooShort);
    let Err(ClientError::Rpc(refused)) = client.remove_store(&vault.to_string()[..8], false).await
    else {
        panic!("the Vault was retired");
    };
    assert_eq!(refused.code, RpcError::INVALID_PARAMS);
    assert_eq!(refused.reason(), Reason::VaultNotRetired);
    assert!(refused.message.contains("Vault"), "{}", refused.message);
    assert!(!refused.message.contains("fri "), "{}", refused.message);
    let this = (client.devices().await.unwrap().devices.into_iter())
        .find(|d| d.this)
        .unwrap()
        .device;
    assert_eq!(
        refused.next_step(),
        Some(&Next::RemoveDevice { device: this })
    );

    // The disk is lost; the second disk is added in its place.
    client.add_store(&dirs.disks[1], true).await.unwrap();
    let removed = client
        .remove_store(dirs.disks[0].to_str().unwrap(), false)
        .await
        .unwrap();
    assert_eq!(
        removed.store,
        StoreEntry::LocalDisk {
            path: dirs.disks[0].clone()
        }
    );
    assert_eq!((removed.copies_lost, removed.versions_lost), (1, 0));

    let status = client.status().await.unwrap();
    let listed: Vec<StoreEntry> = status.stores.into_iter().map(|s| s.kind).collect();
    assert!(
        !listed.contains(&StoreEntry::LocalDisk {
            path: dirs.disks[0].clone()
        }),
        "{listed:?}"
    );
    assert_eq!(catalog(&dirs.home).read(RetiredStores).unwrap(), vec![disk]);
    let second = store_at(&dirs.home, &dirs.disks[1]);
    until(|| held_in(&dirs.home).contains(&second)).await;
    assert!(!held_in(&dirs.home).contains(&disk));

    // Retired once; the folder is a Store again only as a new one.
    let why = error(
        client
            .remove_store(dirs.disks[0].to_str().unwrap(), false)
            .await,
        RpcError::NOT_FOUND,
    );
    assert!(why.contains("no Store"), "{why}");
    let why = error(
        client.add_store(&dirs.disks[0], true).await,
        RpcError::INVALID_PARAMS,
    );
    assert!(why.contains("retired"), "{why}");
}

fn reason<T: std::fmt::Debug>(result: Result<T, ClientError>) -> Reason {
    match result {
        Err(ClientError::Rpc(error)) => error.reason(),
        other => panic!("expected an error, got {other:?}"),
    }
}

/// What retiring a Store costs is said before, and nothing else is lost.
#[tokio::test]
async fn a_store_is_retired_at_the_cost_the_person_saw_or_not_at_all() {
    let dirs = dirs();
    let agent = library_with_a_copy_on_disk(&dirs, &[]).await;
    let mut client = agent.client().await;
    let store = store_at(&dirs.home, &dirs.disks[0]).to_string();
    let of = CostOf::Store(store.clone());
    let seen = client.cost(&of).await.unwrap();
    assert_eq!((seen.copies, seen.versions_lost), (1, 0));
    assert_eq!((seen.files_lost, seen.files_short), (0, 1));
    assert!(seen.unmeetable, "the Vault alone cannot hold 2 Copies");
    assert_eq!(client.cost(&of).await.unwrap(), seen);

    // A Copy made meanwhile, as in a long copy, is no other cost: nothing is
    // lost by it. It counts only once the Store holds the Catalog Copy that
    // reads it (#197).
    std::fs::write(dirs.watched.join("later.pdf"), b"later").unwrap();
    let settled = |c: &Cost| (c.copies, c.files_short) == (2, 2);
    let now = cost_until(&mut client, &of, settled).await;
    assert_eq!(now.seen, seen.seen);
    // That the Stores left can no longer meet the Rule, though it is not so
    // now, is.
    let one_copy = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    client.set_rule(one_copy).await.unwrap();
    let now = client.cost(&of).await.unwrap();
    assert!(!now.unmeetable);
    let retire = |seen: &str| RemoveStore {
        store: store.clone(),
        lost: false,
        seen: Some(seen.to_owned()),
    };
    let refused = client.remove_store_as(retire(&seen.seen)).await;
    assert_eq!(reason(refused), Reason::ChangedSince);
    assert_eq!(client.stores().await.unwrap().stores.len(), 2);
    let removed = client.remove_store_as(retire(&now.seen)).await.unwrap();
    assert_eq!(removed.copies_lost, now.copies);
    let gone = client.cost(&of).await;
    assert_eq!(reason(gone), Reason::NoSuchStore);
}

/// So is what removing a Device costs: what only its Vault holds, and the
/// Stores that no Device reaches then.
#[tokio::test]
async fn a_device_is_removed_at_the_cost_the_person_saw_or_not_at_all() {
    let dirs = dirs();
    let a = start(&dirs.home, &[]).await;
    let mut client = a.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    let one_copy = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    client.set_rule(one_copy).await.unwrap();
    let this = client.devices().await.unwrap().devices.remove(0).device;
    let itself = client.cost(&CostOf::Device(this)).await;
    assert_eq!(reason(itself), Reason::RemovesItself);

    let b_home = dirs.home.with_file_name("other");
    let b = start(&b_home, &[]).await;
    let mut other = b.client().await;
    let invite = client.invite().await.unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now_ms = now.unwrap().as_millis() as u64;
    assert!(invite.until_ms > now_ms, "it holds for a while");
    let code = other.join(&invite.ticket).await.unwrap().code;
    client.approve(&code, None).await.unwrap();
    other.join_finish().await.unwrap();
    status_until(&mut other, |s| s.rule == Some(one_copy)).await;
    std::fs::write(dirs.watched.join("own.pdf"), b"only here").unwrap();
    other.add(&dirs.watched).await.unwrap();
    other.add_store(&dirs.disks[1], true).await.unwrap();
    let on_a = status_until(&mut client, |s| s.files == 1 && s.stores.len() == 3).await;
    let device = (on_a.syncs[0].device).clone();

    let of = CostOf::Device(device.clone());
    let seen = cost_until(&mut client, &of, |c| c.copies == 1).await;
    assert_eq!((seen.versions_lost, seen.files_lost), (1, 1));
    assert_eq!((seen.versions_unreached, seen.files_unreached), (1, 1));
    assert_eq!((seen.files_short, seen.unmeetable), (0, false));
    let disk = StoreEntry::LocalDisk {
        path: dirs.disks[1].clone(),
    };
    assert_eq!(seen.stores.len(), 1);
    assert_eq!(seen.stores[0].place, disk);

    std::fs::write(dirs.watched.join("more.pdf"), b"here too").unwrap();
    let now = cost_until(&mut client, &of, |c| c.versions_lost == 2).await;
    let remove = |seen: &str| RemoveDevice {
        device: device.clone(),
        seen: Some(seen.to_owned()),
    };
    let refused = client.remove_device_as(remove(&seen.seen)).await;
    assert_eq!(reason(refused), Reason::ChangedSince);
    assert_eq!(client.devices().await.unwrap().devices.len(), 2);
    // Fewer lost than shown, as while their Copies are made here, are not
    // asked about again.
    client
        .get(
            &dirs.watched.join("own.pdf"),
            &dirs.home.with_file_name("got"),
        )
        .await
        .unwrap();
    let fewer = cost_until(&mut client, &of, |c| c.versions_lost == 1).await;
    assert_ne!(fewer.seen, now.seen);
    client.remove_device_as(remove(&now.seen)).await.unwrap();
    assert_eq!(client.devices().await.unwrap().devices.len(), 1);
    // As it said.
    let placements = catalog(&dirs.home).read(Placements).unwrap();
    assert_eq!(placements.len(), 2);
    let lost = placements.iter().filter(|p| p.stores.is_empty());
    assert_eq!(lost.count(), 1);
}

/// A disk this Device has not reached for long is an Alert first, then
/// retired on its own; one that comes back before then is kept.
#[tokio::test]
async fn a_store_unseen_for_long_is_retired_on_its_own_after_an_alert() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_RETIRE_MS", "4000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "2000"),
    ];
    let agent = library_with_a_copy_on_disk(&dirs, &env).await;
    let mut client = agent.client().await;
    let disk = store_at(&dirs.home, &dirs.disks[0]);
    let warned = |s: &Status| s.alerts.iter().any(|a| a.what.contains("will be retired"));

    // Unplugged, warned, plugged back in before its time: kept.
    std::fs::rename(&dirs.disks[0], &dirs.away).unwrap();
    let status = status_until(&mut client, warned).await;
    let alert = (status.alerts.iter())
        .find(|a| a.what.contains("will be retired"))
        .unwrap();
    // Said as data, naming the Store and when, and no command to run.
    assert_eq!(alert.kind, AlertKind::StoreRetiring);
    assert_eq!(alert.store, Some(disk.to_string()));
    assert!(alert.data.retire_ms.is_some_and(|ms| ms > alert.since_ms));
    assert!(!alert.why.contains("fri "), "{alert:?}");
    std::fs::rename(&dirs.away, &dirs.disks[0]).unwrap();
    status_until(&mut client, |s| !warned(s)).await;
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert!(catalog(&dirs.home).read(RetiredStores).unwrap().is_empty());
    assert!(held_in(&dirs.home).contains(&disk));

    // Unplugged for good: warned, then retired, its Copy lost.
    std::fs::rename(&dirs.disks[0], &dirs.away).unwrap();
    status_until(&mut client, warned).await;
    until(|| !catalog(&dirs.home).read(RetiredStores).unwrap().is_empty()).await;
    assert_eq!(catalog(&dirs.home).read(RetiredStores).unwrap(), vec![disk]);
    assert!(!held_in(&dirs.home).contains(&disk));
    status_until(&mut client, |s| !warned(s)).await;
}

/// The date a Store is retired on moves a little at every look of the
/// Mover, as the notice is counted while the Agent runs; its Alert is
/// pushed once all the same, not at every look, then cleared once it is
/// retired (ADR 0026).
#[tokio::test]
async fn a_retiring_alert_is_pushed_once_while_its_date_moves() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_RETIRE_MS", "6000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "4000"),
    ];
    let agent = library_with_a_copy_on_disk(&dirs, &env).await;
    let mut events = agent.client().await;
    events.subscribe().await.unwrap();
    let id = format!("store_retiring:{}", store_at(&dirs.home, &dirs.disks[0]));

    std::fs::rename(&dirs.disks[0], &dirs.away).unwrap();
    let (mut raised, mut dates) = (0, Vec::new());
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = tokio::time::timeout(left, events.next_event())
            .await
            .expect("the Alert was never cleared")
            .unwrap();
        match event {
            Event::AlertRaised { alert } if alert.id == id => {
                raised += 1;
                dates.push(alert.data.retire_ms);
            }
            Event::AlertCleared { id: cleared } if cleared == id => break,
            _ => {}
        }
    }
    assert_eq!(raised, 1, "{dates:?}");
    assert_eq!(catalog(&dirs.home).read(RetiredStores).unwrap().len(), 1);
}

/// The notice before a Store is retired is counted while the Agent runs:
/// an Agent stopped after warning, and started again long past the date it
/// named, warns again rather than retiring at once. And a disk plugged
/// back in while it was stopped is kept, though no worker used it yet.
#[tokio::test]
async fn a_restart_long_after_the_warning_neither_retires_a_disk_back_nor_one_away_at_once() {
    let dirs = dirs();
    let env = [
        ("FRIDRIVE_RETIRE_MS", "4000"),
        ("FRIDRIVE_RETIRE_NOTICE_MS", "2000"),
    ];
    let agent = library_with_a_copy_on_disk(&dirs, &env).await;
    let disk = store_at(&dirs.home, &dirs.disks[0]);
    let warned = |s: &Status| s.alerts.iter().any(|a| a.what.contains("will be retired"));
    let not_retired = || catalog(&dirs.home).read(RetiredStores).unwrap().is_empty();

    // Warned, then the Agent is stopped well past the date it named; the
    // disk is plugged back in meanwhile.
    std::fs::rename(&dirs.disks[0], &dirs.away).unwrap();
    status_until(&mut agent.client().await, warned).await;
    drop(agent);
    tokio::time::sleep(Duration::from_millis(3500)).await;
    std::fs::rename(&dirs.away, &dirs.disks[0]).unwrap();
    let agent = start(&dirs.home, &env).await;
    status_until(&mut agent.client().await, |s| !warned(s)).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(not_retired());
    assert!(held_in(&dirs.home).contains(&disk));

    // Warned, stopped past its date with the disk still away: started
    // again, it warns before it retires.
    std::fs::rename(&dirs.disks[0], &dirs.away).unwrap();
    status_until(&mut agent.client().await, warned).await;
    drop(agent);
    tokio::time::sleep(Duration::from_millis(3500)).await;
    let agent = start(&dirs.home, &env).await;
    status_until(&mut agent.client().await, warned).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(not_retired());
    until(|| !not_retired()).await;
    assert!(!held_in(&dirs.home).contains(&disk));
    drop(agent);
}
