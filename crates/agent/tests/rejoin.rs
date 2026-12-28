//! A Device whose Catalog is restored from a backup stops, and joins the
//! Library again as a new Device; a Device removed stops too (ADR 0010).
//! Through real Agents on this machine, reached on their direct addresses
//! only.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceId, DeviceKey, Fact, FileId, Frontier, LibraryId, LibraryRule, OpBatch,
    Origin, SystemClock,
};
use fridrive_protocol::{
    Approve, Client, ClientError, Cost, CostOf, Health, JoinCode, Next, ProblemKind, Reason,
    RpcError, Rule, Status, StopKind, StoreEntry, StoreStatus, socket_path,
};
use fridrive_store::{LocalDisk, catalog_copies};
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream, presets::Empty};
use iroh::{Endpoint, EndpointAddr, RelayMode};
use rustls::crypto::aws_lc_rs::{self, kx_group};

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

/// An Agent that syncs often and puts the Catalog's Copies at once.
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
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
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

/// Waits until `done`, for a minute at most: an Agent gives up a Link that
/// stands still after 30 seconds, then syncs again.
async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn status(agent: &RunningAgent) -> Status {
    agent.client().await.status().await.unwrap()
}

async fn rule(agent: &RunningAgent) -> Option<u32> {
    status(agent).await.rule.map(|r| r.min_copies)
}

fn rpc_code(err: ClientError) -> i64 {
    match err {
        ClientError::Rpc(RpcError { code, .. }) => code,
        other => panic!("expected an RPC error, got {other}"),
    }
}

fn device_of(home: &Path) -> String {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    let key = iroh::SecretKey::from_bytes(&key.try_into().unwrap()).public();
    data_encoding::HEXLOWER.encode(key.as_bytes())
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

/// Puts back the Catalog of the backup `from` in the Agent's folder `home`,
/// keys and everything else left as they are.
fn restore_catalog(from: &Path, home: &Path) {
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
        let _ = std::fs::remove_file(home.join(name));
        if from.join(name).exists() {
            std::fs::copy(from.join(name), home.join(name)).unwrap();
        }
    }
}

/// A Device with a new Library, and one more that joined it.
async fn two_devices(a: &Path, b: &Path) -> (RunningAgent, RunningAgent) {
    let a_agent = start(a).await;
    let mut a_client = a_agent.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let b_agent = start(b).await;
    let mut b_client = b_agent.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    // B replaces none, so naming one is refused, with the step as data.
    let ClientError::Rpc(refused) = a_client.approve(&code, Some("ab")).await.unwrap_err() else {
        panic!("expected an RPC error");
    };
    assert_eq!(refused.code, RpcError::JOIN_FAILED);
    assert_eq!(
        refused.next_step(),
        Some(&Next::Approve { code: code.clone() })
    );
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    // B takes A's records by syncing, once joined.
    wait_until("B holds A's records", async || {
        b_client.status().await.unwrap().devices == 2
    })
    .await;
    (a_agent, b_agent)
}

#[tokio::test]
async fn a_device_restored_from_a_backup_stops_and_joins_again_in_its_place() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, backup, copied] =
        ["a", "b", "backup", "copied"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    let old_b = device_of(&b_home);
    let mut b_client = b.client().await;
    b_client
        .set_rule(Rule {
            min_copies: 5,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    wait_until("A holds B's Rule", async || rule(&a).await == Some(5)).await;
    drop(b_client);
    drop(b);
    copy(&b_home, &backup);

    // B goes on after the backup, then its Catalog is restored from it.
    let b = start(&b_home).await;
    b.client()
        .await
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    wait_until("A holds B's newer Rule", async || rule(&a).await == Some(3)).await;
    drop(b);
    restore_catalog(&backup, &b_home);
    let b = start(&b_home).await;
    wait_until("B stops", async || {
        status(&b).await.health == Health::Stopped
    })
    .await;
    let on_b = status(&b).await;
    let stopped = on_b.stopped.unwrap();
    assert!(stopped.contains("rolled back"), "{stopped}");
    assert!(!stopped.contains("fri "), "{stopped}");
    // Said as data: why, and that it joins again through A (ADR 0026).
    let why = on_b.why_stopped.unwrap();
    assert_eq!(why.kind, StopKind::RolledBack);
    assert_eq!(
        why.next,
        Next::Join {
            through: vec![device_of(&a_home)]
        }
    );
    // It records nothing more, and took in what A showed it.
    let mut b_client = b.client().await;
    let refused = b_client
        .set_rule(Rule {
            min_copies: 4,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap_err();
    assert_eq!(rpc_code(refused), RpcError::INTERNAL);
    assert_eq!(rule(&b).await, Some(3));

    // It joins again, approved on A, which removes its old key. The name
    // the person gave the old key goes to the new one.
    let mut a_client = a.client().await;
    a_client
        .rename_device(&old_b, "Desk computer")
        .await
        .unwrap();
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = b_client.join(&ticket).await.unwrap();
    assert_eq!(asked.replaces.as_deref(), Some(old_b.as_str()));
    let code = asked.code;
    // Only once the user names the Device it replaces.
    for wrong in [None, Some(&device_of(&a_home)[..8])] {
        let ClientError::Rpc(refused) = a_client.approve(&code, wrong).await.unwrap_err() else {
            panic!("expected an RPC error");
        };
        assert_eq!(refused.code, RpcError::JOIN_FAILED);
        assert!(!refused.message.contains("fri "), "{}", refused.message);
        assert_eq!(
            refused.next_step(),
            Some(&Next::ApproveReplacing {
                code: code.clone(),
                replacing: old_b.clone()
            })
        );
    }
    assert_eq!(status(&a).await.devices, 2, "nothing removed yet");
    // Nor at a cost other than the one the person saw.
    let asking = status(&a).await.joins_asked.remove(0).id;
    let cost = a_client.cost(&CostOf::Joining(asking)).await.unwrap();
    let approve = |seen: &str| Approve {
        code: code.clone(),
        replacing: Some(old_b.clone()),
        seen: Some(seen.to_owned()),
        request: None,
    };
    let ClientError::Rpc(refused) =
        (a_client.approve_as(approve("another cost")).await).unwrap_err()
    else {
        panic!("expected an RPC error");
    };
    assert_eq!(refused.reason(), Reason::ChangedSince);
    assert_eq!(status(&a).await.devices, 2, "nothing removed yet");
    let approved = a_client.approve_as(approve(&cost.seen)).await.unwrap();
    assert_eq!(approved.replaced.as_deref(), Some(old_b.as_str()));
    assert_eq!(approved.cost, Some(cost), "as it was shown");
    b_client.join_finish().await.unwrap();
    let new_b = device_of(&b_home);
    assert_ne!(new_b, old_b);
    assert_eq!(approved.device, new_b);
    // B takes the Library's records by syncing, once joined.
    wait_until("B holds the Rule", async || rule(&b).await == Some(3)).await;
    let on_b = status(&b).await;
    assert_eq!(
        (on_b.health, on_b.devices, on_b.rule),
        (
            Health::Ok,
            2,
            Some(Rule {
                min_copies: 3,
                media: 1,
                offsite: 0
            })
        )
    );
    let listed: Vec<String> = (a_client.devices().await.unwrap().devices)
        .into_iter()
        .map(|d| d.device)
        .collect();
    assert_eq!(listed, [device_of(&a_home), new_b.clone()]);
    let listed = a_client.devices().await.unwrap().devices;
    let b_entry = listed.iter().find(|d| d.device == new_b).unwrap();
    assert_eq!(
        (b_entry.name.as_deref(), b_entry.name_given),
        (Some("Desk computer"), true)
    );
    // The old Catalog and keys are kept, never deleted.
    let replaced: Vec<PathBuf> = std::fs::read_dir(b_home.join("replaced"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(replaced.len(), 1);
    assert!(replaced[0].join("library.sqlite").exists());
    // With how the old Device's syncs went: the new one had none yet.
    assert!(replaced[0].join("health.json").exists());
    assert_eq!(device_of(&replaced[0]), old_b);
    b_client
        .set_rule(Rule {
            min_copies: 1,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    wait_until("A holds the new B's Rule", async || {
        rule(&a).await == Some(1)
    })
    .await;

    // The old key, from another copy of the backup, is dead for good.
    copy(&backup, &copied);
    let ghost = start(&copied).await;
    assert_eq!(why_stopped(&ghost).await, StopKind::Removed);
    let refused = (ghost.client().await.set_rule(copies(9)).await).unwrap_err();
    assert_eq!(rpc_code(refused), RpcError::INTERNAL);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(rule(&a).await, Some(1));
}

/// A Device whose Library another joined, which has a Store on a disk and
/// stopped, as its Catalog was rolled back; that one asks the first to join
/// again in its own place.
async fn one_asking_in_its_place(root: &Path) -> (RunningAgent, RunningAgent, JoinCode) {
    let [a_home, b_home, backup, disk] = ["a", "b", "backup", "disk"].map(|name| root.join(name));
    std::fs::create_dir(&disk).unwrap();
    let (a, b) = two_devices(&a_home, &b_home).await;
    let mut b_client = b.client().await;
    b_client.add_store(&disk, true).await.unwrap();
    drop((b_client, b));
    copy(&b_home, &backup);
    let b = start(&b_home).await;
    let mut b_client = b.client().await;
    let three = Rule {
        min_copies: 3,
        media: 1,
        offsite: 0,
    };
    b_client.set_rule(three).await.unwrap();
    wait_until("A holds B's Rule", async || rule(&a).await == Some(3)).await;
    drop((b_client, b));
    restore_catalog(&backup, &b_home);
    let b = start(&b_home).await;
    wait_until("B stops", async || {
        status(&b).await.health == Health::Stopped
    })
    .await;
    let ticket = a.client().await.invite().await.unwrap().ticket;
    let asked = b.client().await.join(&ticket).await.unwrap();
    assert!(asked.replaces.is_some());
    (a, b, asked)
}

/// An approval that names no Device to replace reads the Catalog, and so
/// does the cost of one: many of both at once never wait for each other.
#[tokio::test(flavor = "multi_thread")]
async fn approvals_and_their_costs_asked_at_once_are_all_answered() {
    let root = tempfile::tempdir().unwrap();
    let (a, _b, asked) = one_asking_in_its_place(root.path()).await;
    let asking = status(&a).await.joins_asked.remove(0).id;
    let mut clients = tokio::task::JoinSet::new();
    for _ in 0..3 {
        let (mut client, code) = (a.client().await, asked.code.clone());
        clients.spawn(async move {
            for _ in 0..2000 {
                let refused = client.approve(&code, None).await.unwrap_err();
                assert_eq!(rpc_code(refused), RpcError::JOIN_FAILED);
            }
        });
        let (mut client, of) = (a.client().await, CostOf::Joining(asking.clone()));
        clients.spawn(async move {
            for _ in 0..2000 {
                client.cost(&of).await.unwrap();
            }
        });
    }
    let all = tokio::time::timeout(Duration::from_secs(90), clients.join_all()).await;
    assert!(all.is_ok(), "the Agent stopped answering");
}

/// A Device removed before it is replaced costs in the end what was shown:
/// its Stores are given up either way.
#[tokio::test]
async fn replacing_a_device_already_removed_costs_what_was_shown() {
    let root = tempfile::tempdir().unwrap();
    let (a, _b, asked) = one_asking_in_its_place(root.path()).await;
    let mut client = a.client().await;
    let old = asked.replaces.unwrap();
    client.remove_device(&old).await.unwrap();
    let asking = client.status().await.unwrap().joins_asked.remove(0).id;
    let shown = client.cost(&CostOf::Joining(asking)).await.unwrap();
    assert_eq!(shown.stores.len(), 1, "the disk of the Device removed");
    let approve = Approve {
        code: asked.code,
        replacing: Some(old),
        seen: Some(shown.seen.clone()),
        request: None,
    };
    let approved = client.approve_as(approve).await.unwrap();
    assert_eq!(approved.cost, Some(shown));
}

/// Nor is one let in to another's place at a cost seen before a Store that
/// held its Versions too was retired.
#[tokio::test]
async fn a_device_is_not_let_in_for_another_once_more_is_left_out_of_reach() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [a_home, b_home, backup, disk, own, watched] =
        ["a", "b", "backup", "disk", "own", "watched"].map(|name| real.join(name));
    for dir in [&disk, &own, &watched] {
        std::fs::create_dir(dir).unwrap();
    }
    let copies = |min_copies| Rule {
        min_copies,
        media: 1,
        offsite: 0,
    };
    let at_once = [("FRIDRIVE_PACK_WAIT_MS", "0"), ("FRIDRIVE_RETRY_MS", "200")];
    drop(two_devices(&a_home, &b_home).await);
    let a = start_with(&a_home, &at_once).await;
    let b = start_with(&b_home, &at_once).await;
    let mut client = a.client().await;
    let mut on_b = b.client().await;
    on_b.set_rule(copies(2)).await.unwrap();
    on_b.add_store(&disk, true).await.unwrap();
    std::fs::write(watched.join("tax.pdf"), b"on B").unwrap();
    on_b.add(&watched).await.unwrap();
    let old = device_of(&b_home);
    let of = CostOf::Device(old.clone());
    wait_until("B's Vault and disk hold it", async || {
        let cost = client.cost(&of).await.unwrap();
        cost.copies == 2 && cost.versions_lost == 0
    })
    .await;
    drop((on_b, b));
    copy(&b_home, &backup);

    let b = start_with(&b_home, &at_once).await;
    client.add_store(&own, true).await.unwrap();
    b.client().await.set_rule(copies(3)).await.unwrap();
    wait_until("A's own disk holds it too", async || {
        client.cost(&of).await.unwrap().versions_unreached == 0
    })
    .await;
    drop(b);
    restore_catalog(&backup, &b_home);
    let b = start(&b_home).await;
    wait_until("B stops", async || {
        status(&b).await.health == Health::Stopped
    })
    .await;
    let ticket = client.invite().await.unwrap().ticket;
    let asked = b.client().await.join(&ticket).await.unwrap();
    let asking = status(&a).await.joins_asked.remove(0).id;
    let of = CostOf::Joining(asking);
    let shown = client.cost(&of).await.unwrap();
    assert_eq!((shown.versions_lost, shown.versions_unreached), (0, 0));

    let named = own.to_str().unwrap();
    client.remove_store(named, false).await.unwrap();
    let now = client.cost(&of).await.unwrap();
    assert_eq!((now.versions_lost, now.versions_unreached), (0, 1));
    assert_eq!(
        (&now.stores, now.unmeetable),
        (&shown.stores, shown.unmeetable)
    );
    let approve = Approve {
        code: asked.code,
        replacing: Some(old),
        seen: Some(shown.seen),
        request: None,
    };
    let Err(ClientError::Rpc(refused)) = client.approve_as(approve).await else {
        panic!("let in at a cost nobody saw");
    };
    assert_eq!(refused.reason(), Reason::ChangedSince);
    assert_eq!(status(&a).await.devices, 2);
}

/// What replacing a Device costs is counted again as it is removed, as the
/// one joining first has to take the Library.
#[tokio::test]
async fn an_approval_says_what_the_device_replaced_cost_in_the_end() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, backup] = ["a", "b", "backup"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    let copies = |min_copies| Rule {
        min_copies,
        media: 1,
        offsite: 0,
    };
    drop(b);
    copy(&b_home, &backup);
    let b = start(&b_home).await;
    b.client().await.set_rule(copies(3)).await.unwrap();
    wait_until("A holds B's Rule", async || rule(&a).await == Some(3)).await;
    drop(b);
    restore_catalog(&backup, &b_home);
    let held = root.path().join("held");
    std::fs::write(&held, b"").unwrap();
    let env = [("FRIDRIVE_TEST_TAKEN_WAIT_FILE", held.to_str().unwrap())];
    let b = start_with(&b_home, &env).await;
    wait_until("B stops", async || {
        status(&b).await.health == Health::Stopped
    })
    .await;

    let mut client = a.client().await;
    let invite = client.invite().await.unwrap();
    client.invite().await.unwrap();
    let asked = b.client().await.join(&invite.ticket).await.unwrap();
    let asking = client.status().await.unwrap().joins_asked.remove(0);
    assert_eq!(asking.invite, invite.id, "the one of two it asked with");
    assert!(!invite.id.is_empty());
    let shown = (client.cost(&CostOf::Joining(asking.id)).await).unwrap();
    assert!(!shown.unmeetable, "two Vaults never held 3 Copies");
    let approve = Approve {
        code: asked.code,
        replacing: asked.replaces,
        seen: Some(shown.seen.clone()),
        request: None,
    };
    let mut other = a.client().await;
    let approving = tokio::spawn(async move { other.approve_as(approve).await });
    let taken = root.path().join("held.waiting");
    wait_until("B took the Library", async || taken.exists()).await;
    // One the two Vaults meet, and one alone does not.
    client.set_rule(copies(2)).await.unwrap();
    std::fs::remove_file(&held).unwrap();
    let cost = approving.await.unwrap().unwrap().cost.unwrap();
    assert!(cost.unmeetable);
    assert_ne!(cost.seen, shown.seen);
}

/// A, which holds Files in its Vault that B's disk holds too, and B, which
/// asks to join in its own place (`asked_beside_whole_copies`).
struct Beside {
    _root: tempfile::TempDir,
    /// While it is there, B waits once it took the Library.
    held: PathBuf,
    /// While it is there, A waits before it records B approved.
    approving: PathBuf,
    /// Each File with A's pack of it, its own.
    files: Vec<(PathBuf, PathBuf)>,
    a: RunningAgent,
    _b: RunningAgent,
    approve: Approve,
    shown: Cost,
}

impl Beside {
    /// Damages A's Copy of the File `n`, and has a read find it so.
    async fn damaged(&self, n: usize) {
        let (file, pack) = &self.files[n];
        let mut bytes = std::fs::read(pack).unwrap();
        bytes[100] ^= 0xff;
        std::fs::write(pack, &bytes).unwrap();
        let out = pack.with_file_name("out");
        let mut client = self.a.client().await;
        assert!(client.get(file, &out).await.is_err());
    }
}

/// Letting B in takes its disk out of reach, and is shown to leave every
/// Version A's Copy. A never records one lost.
async fn asked_beside_whole_copies(files: u64) -> Beside {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [
        a_home,
        b_home,
        backup,
        disk,
        stick,
        watched,
        held,
        approving,
    ] = [
        "a",
        "b",
        "backup",
        "disk",
        "stick",
        "watched",
        "held",
        "approving",
    ]
    .map(|name| real.join(name));
    for dir in [&disk, &stick, &watched] {
        std::fs::create_dir(dir).unwrap();
    }
    let copies = |min_copies| Rule {
        min_copies,
        media: 1,
        offsite: 0,
    };
    let at_once = [("FRIDRIVE_PACK_WAIT_MS", "0"), ("FRIDRIVE_RETRY_MS", "200")];
    drop(two_devices(&a_home, &b_home).await);
    let mut env = at_once.to_vec();
    env.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", real.to_str().unwrap()));
    let waits = approving.to_str().unwrap();
    env.push(("FRIDRIVE_TEST_APPROVED_WAIT_FILE", waits));
    let a = start_with(&a_home, &env).await;
    let b = start_with(&b_home, &at_once).await;
    let mut client = a.client().await;
    // The stick only has A close its pack: damage found in the one being
    // filled is not kept (ADR 0029).
    let mut on_b = b.client().await;
    on_b.add_store(&disk, true).await.unwrap();
    let stick = client.add_store(&stick, true).await.unwrap().unwrap();
    let stick = stick.store.id;
    client.set_rule(copies(3)).await.unwrap();
    wait_until("A knows B's disk", async || {
        let on_disk = |s: &StoreStatus| matches!(s.kind, StoreEntry::LocalDisk { .. });
        let stores = status(&a).await.stores;
        stores.iter().filter(|s| on_disk(s)).count() == 2
    })
    .await;
    client.add(&watched).await.unwrap();
    let old = device_of(&b_home);
    let mut saved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for i in 1..=files {
        let file = watched.join(format!("{i}.pdf"));
        std::fs::write(&file, format!("{i} in A's Vault").repeat(100)).unwrap();
        for of in [CostOf::Store(stick.clone()), CostOf::Device(old.clone())] {
            wait_until("it holds the File", async || {
                client.cost(&of).await.unwrap().copies == i
            })
            .await;
        }
        let mut packs = std::fs::read_dir(a_home.join("vault/packs"))
            .unwrap()
            .map(|pack| pack.unwrap().path())
            .filter(|pack| saved.iter().all(|(_, known)| known != pack));
        let pack = packs.next().unwrap();
        assert!(packs.next().is_none(), "one pack for one File");
        saved.push((file, pack));
    }
    client.set_rule(copies(2)).await.unwrap();
    client.remove_store(&stick, false).await.unwrap();
    drop((on_b, b));
    copy(&b_home, &backup);
    let b = start_with(&b_home, &at_once).await;
    b.client().await.set_rule(copies(1)).await.unwrap();
    wait_until("A holds B's Rule", async || rule(&a).await == Some(1)).await;
    drop(b);
    restore_catalog(&backup, &b_home);
    std::fs::write(&held, b"").unwrap();
    let env = [("FRIDRIVE_TEST_TAKEN_WAIT_FILE", held.to_str().unwrap())];
    let b = start_with(&b_home, &env).await;
    wait_until("B stops", async || {
        status(&b).await.health == Health::Stopped
    })
    .await;
    let ticket = client.invite().await.unwrap().ticket;
    let asked = b.client().await.join(&ticket).await.unwrap();
    let asking = status(&a).await.joins_asked.remove(0).id;
    let shown = client.cost(&CostOf::Joining(asking)).await.unwrap();
    assert_eq!((shown.copies, shown.versions_unreached), (files, 0));
    Beside {
        _root: root,
        held,
        approving,
        files: saved,
        a,
        _b: b,
        approve: Approve {
            code: asked.code,
            replacing: Some(old),
            seen: Some(shown.seen.clone()),
            request: None,
        },
        shown,
    }
}

/// Nor is one let in to another's place at a cost seen before this Device's
/// own Copy, the only other, was found damaged (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_device_is_not_let_in_for_another_once_the_copy_here_is_found_damaged() {
    let t = asked_beside_whole_copies(1).await;
    t.damaged(0).await;
    let mut client = t.a.client().await;
    let Err(ClientError::Rpc(refused)) = client.approve_as(t.approve).await else {
        panic!("let in at a cost nobody saw");
    };
    assert_eq!(refused.reason(), Reason::ChangedSince);
    assert_eq!(status(&t.a).await.devices, 2);
}

/// Found so only while the one joining took the Library, it is in what the
/// approval says it cost in the end (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn an_approval_says_the_copy_here_was_found_damaged_meanwhile() {
    let t = asked_beside_whole_copies(1).await;
    let (mut client, approve) = (t.a.client().await, t.approve.clone());
    let approving = tokio::spawn(async move { client.approve_as(approve).await });
    let taken = t.held.with_file_name("held.waiting");
    wait_until("B took the Library", async || taken.exists()).await;
    t.damaged(0).await;
    std::fs::remove_file(&t.held).unwrap();
    let cost = approving.await.unwrap().unwrap().cost.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (1, 1));
    assert_ne!(cost.seen, t.shown.seen);
}

/// While pack after pack is found damaged, the one joining is let in all the
/// same after a few tries, and no Copy here is counted on in what it cost
/// (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_device_is_let_in_though_packs_go_on_being_found_damaged() {
    let t = asked_beside_whole_copies(4).await;
    std::fs::write(&t.approving, b"").unwrap();
    let (mut client, approve) = (t.a.client().await, t.approve.clone());
    let approving = tokio::spawn(async move { client.approve_as(approve).await });
    let taken = t.held.with_file_name("held.waiting");
    wait_until("B took the Library", async || taken.exists()).await;
    std::fs::remove_file(&t.held).unwrap();
    let waiting = t.approving.with_file_name("approving.waiting");
    for n in 0..3 {
        wait_until("A is about to record it", async || waiting.exists()).await;
        std::fs::remove_file(&waiting).unwrap();
        t.damaged(n).await;
        std::fs::write(&t.approving, b"once").unwrap();
    }
    let approved = tokio::time::timeout(Duration::from_secs(30), approving).await;
    let approved = approved.expect("let in after three tries").unwrap();
    let cost = approved.unwrap().cost.unwrap();
    assert_eq!((cost.copies, cost.versions_unreached), (4, 4));
}

#[tokio::test]
async fn a_device_removed_learns_it_and_is_synced_with_no_more() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home] = ["a", "b"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    let mut a_client = a.client().await;
    let (a_id, b_id) = (device_of(&a_home), device_of(&b_home));

    let mine = rpc_code(a_client.remove_device(&a_id[..8]).await.unwrap_err());
    assert_eq!(mine, RpcError::INVALID_PARAMS);
    let unknown = rpc_code(a_client.remove_device("zzzzzzzz").await.unwrap_err());
    assert_eq!(unknown, RpcError::NOT_FOUND);
    // A start shorter than `fri` shows is refused, even one that fits only
    // B, as removing is for good (#223).
    let error = a_client.remove_device(&b_id[..7]).await.unwrap_err();
    let ClientError::Rpc(error) = error else {
        panic!("expected a refusal, got {error:?}");
    };
    assert_eq!(error.code, RpcError::INVALID_PARAMS);
    assert_eq!(error.reason(), Reason::TooShort);
    assert!(!error.message.contains("fri "), "{}", error.message);
    assert_eq!(status(&a).await.devices, 2);
    let error = a_client.remove_device(&a_id[..8]).await.unwrap_err();
    let ClientError::Rpc(error) = error else {
        panic!("expected a refusal, got {error:?}");
    };
    assert_eq!(error.reason(), Reason::RemovesItself);
    assert_eq!(error.data.unwrap().device, Some(a_id.clone()));
    let removed = a_client.remove_device(&b_id[..8]).await.unwrap();
    assert_eq!(removed.device, b_id);
    assert_eq!(status(&a).await.devices, 1);

    assert_eq!(why_stopped(&b).await, StopKind::Removed);
    // Nothing B did after counts on A.
    a_client
        .set_rule(Rule {
            min_copies: 5,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        rule(&b).await,
        Some(2),
        "B is synced with no more: it keeps the first Rule"
    );
    assert!(status(&a).await.syncs.is_empty());
}

/// The Library whose key is `key`.
fn library_of(key: &[u8; 32]) -> LibraryId {
    let derived = blake3::derive_key("fridrive 2026 library id", key);
    LibraryId(derived[..16].try_into().unwrap())
}

/// The Library rule in the Catalog Copies in `disk`, Library key `key`.
async fn rule_in(disk: &Path, key: &[u8; 32]) -> Option<u32> {
    let marker = LocalDisk::id_in(disk).ok()??;
    let found = catalog_copies(&LocalDisk::open(disk.to_owned(), &marker), key).ok()?;
    let library = library_of(key);
    let mut newest = None;
    for copy in found.copies {
        let ops = OpBatch::from_bytes(&copy.catalog).ok()?;
        // Read as the Device that wrote it, so its changes count.
        let writer = ops.founders(library);
        let reader = Catalog::open(
            Db::Memory,
            library,
            DeviceKey::from_bytes(&[42; 32]),
            Arc::new(SystemClock),
        )
        .unwrap();
        let approvals = (writer.into_iter())
            .map(|device| fridrive_catalog::Fact::DeviceApproved { device })
            .collect();
        reader
            .record(fridrive_catalog::Origin::User, approvals)
            .await
            .unwrap();
        reader.merge(ops).await.unwrap();
        newest = reader.read(LibraryRule).unwrap().map(|r| r.min_copies);
    }
    newest
}

#[tokio::test]
async fn a_lone_device_rolled_back_is_pointed_to_recover_which_replaces_it() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let [home, disk, backup] = ["home", "disk", "backup"].map(|name| real.join(name));
    std::fs::create_dir(&disk).unwrap();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    let phrase = client.init().await.unwrap().recovery_phrase;
    client.confirm_phrase().await.unwrap();
    client.add_store(&disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 5,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    wait_until("the Store holds the Rule", async || {
        rule_in(&disk, &key).await == Some(5)
    })
    .await;
    drop(client);
    drop(agent);
    copy(&home, &backup);
    let old = device_of(&home);

    let agent = start(&home).await;
    let mut client = agent.client().await;
    // Named before the newer Rule, so the Store's Catalog Copy holds it.
    client.rename_device(&old, "Desk computer").await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    wait_until("the Store holds the newer Rule", async || {
        rule_in(&disk, &key).await == Some(3)
    })
    .await;
    drop(client);
    drop(agent);
    restore_catalog(&backup, &home);

    // The Store shows it a change of its own it lacks, before it writes.
    let agent = start(&home).await;
    let mut client = agent.client().await;
    let stopped = client.status().await.unwrap();
    assert_eq!(stopped.health, Health::Stopped);
    assert!(!stopped.stopped.unwrap().contains("fri "));
    assert_eq!(stopped.why_stopped.unwrap().next, Next::Recover);
    assert_eq!(
        rule_in(&disk, &key).await,
        Some(3),
        "the Store's Copy is kept"
    );

    let recovered = client.recover(&phrase, std::slice::from_ref(&disk)).await;
    recovered.unwrap();
    let now = client.status().await.unwrap();
    assert_eq!(now.health, Health::Ok);
    assert_eq!(
        now.rule,
        Some(Rule {
            min_copies: 3,
            media: 1,
            offsite: 0
        })
    );
    let listed = client.devices().await.unwrap().devices;
    assert_eq!(listed.len(), 1);
    assert!(listed[0].this);
    assert_ne!(listed[0].device, old);
    // The new key takes the name the old one was given.
    assert_eq!(
        (listed[0].name.as_deref(), listed[0].name_given),
        (Some("Desk computer"), true)
    );
    assert!(home.join("replaced").read_dir().unwrap().next().is_some());
}

#[tokio::test]
async fn a_removed_device_hands_over_its_own_removal_and_both_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, d_home] = ["a", "b", "d"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    let d = start(&d_home).await;
    let mut a_client = a.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let mut d_client = d.client().await;
    let code = d_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    d_client.join_finish().await.unwrap();
    let (b_id, d_id) = (device_of(&b_home), device_of(&d_home));
    wait_until("B knows D", async || status(&b).await.devices == 3).await;
    // D, joined, takes the Library's records by syncing.
    wait_until("D knows B", async || status(&d).await.devices == 3).await;

    // B and D remove each other, each unaware of the other's removal:
    // A holds only D's.
    drop(b);
    d_client.remove_device(&b_id[..8]).await.unwrap();
    wait_until("A holds D's removal of B", async || {
        status(&a).await.devices == 2
    })
    .await;
    drop((d_client, d, a_client, a));
    let b = start(&b_home).await;
    b.client().await.remove_device(&d_id[..8]).await.unwrap();
    let a = start(&a_home).await;

    // A takes in B's removal of D: the two cut each other off, and both
    // count, so A is left the one current Device.
    wait_until("A counts both removed", async || {
        status(&a).await.devices == 1
    })
    .await;
    assert_eq!(why_stopped(&b).await, StopKind::Removed);
}

/// Why `agent` stopped, once it has.
async fn why_stopped(agent: &RunningAgent) -> StopKind {
    wait_until("it stops", async || {
        status(agent).await.health == Health::Stopped
    })
    .await;
    status(agent).await.why_stopped.unwrap().kind
}

fn copies(min_copies: u32) -> Rule {
    Rule {
        min_copies,
        media: 1,
        offsite: 0,
    }
}

/// Joins `agent`, removed as `old`, again through `through`.
async fn join_again(agent: &RunningAgent, old: &str, through: &RunningAgent) {
    let (mut client, mut asked) = (agent.client().await, through.client().await);
    let ticket = asked.invite().await.unwrap().ticket;
    let code = client.join(&ticket).await.unwrap();
    assert_eq!(code.replaces.as_deref(), Some(old));
    asked.approve(&code.code, Some(old)).await.unwrap();
    client.join_finish().await.unwrap();
}

/// Agents that sync as often as they do for a person: the one removed while
/// it runs hears so from the one that removed it, not at its next sync, and
/// `join` then works on it (#367).
#[tokio::test]
async fn a_device_removed_while_it_runs_learns_it_at_once_and_joins_again() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, cut] = ["a", "b", "cut"].map(|name| root.path().join(name));
    drop(two_devices(&a_home, &b_home).await);
    let slow = ("FRIDRIVE_SYNC_MS", "60000");
    let no_links = ("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap());
    let a = start_with(&a_home, &[slow, no_links]).await;
    let b = start_with(&b_home, &[slow, no_links]).await;
    let old = device_of(&b_home);
    let mut client = a.client().await;
    client.set_rule(copies(3)).await.unwrap();
    wait_until("B holds A's Rule", async || rule(&b).await == Some(3)).await;
    // A change B lacks comes before its removal.
    std::fs::write(&cut, b"").unwrap();
    client.set_rule(copies(5)).await.unwrap();
    std::fs::remove_file(&cut).unwrap();
    client.remove_device(&old).await.unwrap();

    assert_eq!(why_stopped(&b).await, StopKind::Removed);
    let on_b = status(&b).await;
    assert_eq!(on_b.why_incomplete, [], "it is no longer only told so");
    let refused = b.client().await.set_rule(copies(1)).await.unwrap_err();
    assert_eq!(rpc_code(refused), RpcError::INTERNAL);

    join_again(&b, &old, &a).await;
    wait_until("B holds the Library", async || rule(&b).await == Some(5)).await;
    assert_ne!(device_of(&b_home), old);
    let kept = std::fs::read_dir(b_home.join("replaced")).unwrap().next();
    assert_eq!(device_of(&kept.unwrap().unwrap().path()), old);
    // The removal of its old key says nothing of the new one.
    client.set_rule(copies(2)).await.unwrap();
    wait_until("B is synced with", async || rule(&b).await == Some(2)).await;
    assert_eq!(status(&b).await.health, Health::Ok);
    assert_eq!(status(&a).await.devices, 2);
}

/// One that was off, or could not be reached, learns it as it next syncs,
/// from any Device that holds the removal: here from A, of a removal by D,
/// which it never heard of. It is given nothing else, and the others are
/// told nothing.
#[tokio::test]
async fn a_device_off_when_removed_learns_it_at_its_next_sync_and_nothing_else() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, d_home, cut] = ["a", "b", "d", "cut"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    drop((a, b));
    // A asks no other Device, so B is told only as it asks.
    std::fs::write(&cut, b"").unwrap();
    let no_links = [("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap())];
    let a = start_with(&a_home, &no_links).await;
    let d = start(&d_home).await;
    let mut on_a = a.client().await;
    on_a.set_rule(copies(5)).await.unwrap();
    let ticket = on_a.invite().await.unwrap().ticket;
    let mut on_d = d.client().await;
    let code = on_d.join(&ticket).await.unwrap().code;
    on_a.approve(&code, None).await.unwrap();
    on_d.join_finish().await.unwrap();
    wait_until("D knows B", async || status(&d).await.devices == 3).await;
    let old = device_of(&b_home);
    on_d.remove_device(&old).await.unwrap();
    wait_until("A holds the removal", async || {
        status(&a).await.devices == 2
    })
    .await;

    let b = start(&b_home).await;
    assert_eq!(why_stopped(&b).await, StopKind::Removed);
    let on_b = status(&b).await;
    assert_eq!((on_b.devices, on_b.rule.unwrap().min_copies), (2, 2));
    let listed = b.client().await.devices().await.unwrap().devices;
    assert!(listed.iter().all(|l| l.device != device_of(&d_home)));
    // It stays so with no other Device to ask.
    drop(b);
    let alone = [("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap())];
    let b = start_with(&b_home, &alone).await;
    assert_eq!(status(&b).await.health, Health::Stopped);
    for agent in [&a, &d] {
        assert_eq!(status(agent).await.stopped, None);
    }
    drop(b);
    let b = start(&b_home).await;
    join_again(&b, &old, &a).await;
    wait_until("B holds the Library", async || rule(&b).await == Some(5)).await;
}

/// A Device that cannot reach the others hears of its removal from one that
/// reaches it.
#[tokio::test]
async fn a_device_that_reaches_no_other_is_told_it_was_removed() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, cut] = ["a", "b", "cut"].map(|name| root.path().join(name));
    drop(two_devices(&a_home, &b_home).await);
    std::fs::write(&cut, b"").unwrap();
    let a = start(&a_home).await;
    let no_links = [("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap())];
    let b = start_with(&b_home, &no_links).await;
    let mut client = a.client().await;
    client.remove_device(&device_of(&b_home)).await.unwrap();
    assert_eq!(why_stopped(&b).await, StopKind::Removed);
}

/// Two Devices that removed each other while neither reached the other both
/// stop once one does, though neither asks the other to sync any more.
#[tokio::test]
async fn two_devices_that_removed_each_other_apart_both_stop() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, cut] = ["a", "b", "cut"].map(|name| root.path().join(name));
    drop(two_devices(&a_home, &b_home).await);
    std::fs::write(&cut, b"").unwrap();
    let no_links = [("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap())];
    let a = start_with(&a_home, &no_links).await;
    let b = start_with(&b_home, &no_links).await;
    for (from, removed) in [(&a, &b_home), (&b, &a_home)] {
        let mut client = from.client().await;
        client.remove_device(&device_of(removed)).await.unwrap();
        assert_eq!(status(from).await.stopped, None);
    }
    std::fs::remove_file(&cut).unwrap();
    for agent in [&a, &b] {
        assert_eq!(why_stopped(agent).await, StopKind::Removed);
        // With no other Device to let it join again.
        let why = status(agent).await.why_stopped.unwrap();
        assert_eq!(why.next, Next::Recover);
    }
}

/// Joins a new Agent in `home` to the Library through `through`.
async fn join_new(home: &Path, through: &RunningAgent) -> RunningAgent {
    let agent = start(home).await;
    let (mut client, mut asked) = (agent.client().await, through.client().await);
    let ticket = asked.invite().await.unwrap().ticket;
    let code = client.join(&ticket).await.unwrap().code;
    asked.approve(&code, None).await.unwrap();
    client.join_finish().await.unwrap();
    agent
}

/// Where `agent` is, from a ticket of its: `fri`, then the base32 of
/// `{"addr": <iroh address>, ...}` as JSON.
async fn address(agent: &RunningAgent) -> EndpointAddr {
    let ticket = agent.client().await.invite().await.unwrap().ticket;
    let body = ticket.strip_prefix("fri").unwrap().to_uppercase();
    let json = data_encoding::BASE32_NOPAD.decode(body.as_bytes()).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&json).unwrap();
    serde_json::from_value(json["addr"].take()).unwrap()
}

/// Whoever holds the keys in `home`, with a program of their own.
async fn thief(home: &Path) -> Endpoint {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![kx_group::X25519MLKEM768];
    Endpoint::builder(Empty)
        .crypto_provider(Arc::new(provider))
        .secret_key(iroh::SecretKey::from_bytes(&key.try_into().unwrap()))
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap()
}

/// How many changes of `device` a Catalog holding `frontier` holds: as
/// bytes, how many Devices, then each one's key and number.
fn held_of(frontier: &Frontier, device: DeviceId) -> u64 {
    let bytes = frontier.to_bytes();
    let of_it = bytes[8..].chunks(40).find(|e| e[..32] == device.0);
    of_it.map_or(0, |e| u64::from_le_bytes(e[32..].try_into().unwrap()))
}

async fn say(send: &mut SendStream, bytes: &[u8]) {
    let len = (bytes.len() as u64).to_le_bytes();
    send.write_all(&len).await.unwrap();
    send.write_all(bytes).await.unwrap();
}

async fn hear(recv: &mut RecvStream) -> Vec<u8> {
    let mut len = [0; 8];
    recv.read_exact(&mut len).await.unwrap();
    let mut bytes = vec![0; u64::from_le_bytes(len) as usize];
    recv.read_exact(&mut bytes).await.unwrap();
    bytes
}

/// The code the other Device closed `conn` with, once it did.
async fn closed_with(conn: &Connection) -> u64 {
    let closed = tokio::time::timeout(Duration::from_secs(20), conn.closed()).await;
    match closed.expect("the other Device closes it") {
        ConnectionError::ApplicationClosed(close) => close.error_code.into_inner(),
        other => panic!("closed otherwise: {other}"),
    }
}

/// As `link.rs` closes a Link with a Device removed.
const REMOVED: u64 = 8;

/// A removed Device that keeps many Links open to show a removal that never
/// comes whole holds up no sync between the others.
#[tokio::test]
async fn a_removed_device_cannot_keep_the_others_from_syncing() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, c_home] = ["a", "b", "c"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    let c = join_new(&c_home, &a).await;
    wait_until("C knows B", async || status(&c).await.devices == 3).await;
    drop(b);
    (a.client().await.remove_device(&device_of(&b_home)).await).unwrap();
    wait_until("C knows B was removed", async || {
        status(&c).await.devices == 2
    })
    .await;

    let b = thief(&b_home).await;
    let mut links = Vec::new();
    for to in [address(&a).await, address(&c).await] {
        for _ in 0..20 {
            // Refused at once where too many are open.
            let Ok(conn) = b.connect(to.clone(), b"fridrive/removed/1").await else {
                continue;
            };
            let Ok((mut send, recv)) = conn.open_bi().await else {
                continue;
            };
            let trickle = tokio::spawn(async move {
                let _ = send.write_all(&1000u64.to_le_bytes()).await;
                while send.write_all(&[0]).await.is_ok() {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            });
            links.push((conn, recv, trickle));
        }
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    a.client().await.set_rule(copies(6)).await.unwrap();
    let start = Instant::now();
    wait_until("C holds A's Rule", async || rule(&c).await == Some(6)).await;
    // At most one Link to each is still open, and not for long, however
    // steadily bytes arrive.
    let open = || {
        (links.iter())
            .filter(|(conn, ..)| conn.close_reason().is_none())
            .count()
    };
    assert!(open() <= 2, "{} are open", open());
    wait_until("none is open", async || open() == 0).await;
    assert!(start.elapsed() < Duration::from_secs(20));
}

/// A removed Device that says it holds far more than it does learns nothing
/// of what the others did since; and it hears that it was removed.
#[tokio::test]
async fn a_removed_device_that_lies_learns_nothing_of_what_was_done_since() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home] = ["a", "b"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    b.client().await.set_rule(copies(4)).await.unwrap();
    wait_until("A holds B's Rule", async || rule(&a).await == Some(4)).await;
    drop(b);
    let mut client = a.client().await;
    client.remove_device(&device_of(&b_home)).await.unwrap();
    client.set_rule(copies(1)).await.unwrap();

    let b = thief(&b_home).await;
    let conn = (b.connect(address(&a).await, b"fridrive/sync/1").await).unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let [of_a, of_b] = [&a_home, &b_home].map(|home| key_of(home).device());
    let mut claim = open(&b_home).frontier().unwrap().to_bytes();
    for device in claim[8..].chunks_mut(40) {
        device[32..].copy_from_slice(&1000u64.to_le_bytes());
    }
    say(&mut send, b"{}").await;
    say(&mut send, &claim).await;
    assert_eq!(hear(&mut recv).await, b"", "not where A is");
    let told = Frontier::from_bytes(&hear(&mut recv).await).unwrap();
    say(&mut send, &OpBatch::default().to_bytes()).await;
    let shown = OpBatch::from_bytes(&hear(&mut recv).await).unwrap();
    // B's own approval of A, its first change, and the removal: A held the
    // changes before that one when it removed B.
    assert_eq!(Frontier::default().lacks(&shown), 2);
    let removal = held_of(&Frontier::default().with(&shown), of_a);
    assert_eq!(held_of(&told, of_a), removal - 1);
    let on_a = open(&a_home).frontier().unwrap();
    assert_eq!(held_of(&told, of_b), held_of(&on_a, of_b));
    assert!(held_of(&on_a, of_a) > removal);
    send.finish().unwrap();
    // No end of the stream before that word, on which an Agent would close
    // the Link and miss it.
    let more = recv.read_to_end(1 << 20).await;
    assert!(more.is_err(), "told {more:?}");
    assert_eq!(closed_with(&conn).await, REMOVED);
}

/// A Device removed while it syncs is told so in place of the answer, which
/// would name the newest changes made since.
#[tokio::test]
async fn a_device_removed_while_it_syncs_is_not_told_the_newest_changes() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home] = ["a", "b"].map(|name| root.path().join(name));
    let (a, b) = two_devices(&a_home, &b_home).await;
    // Its first change, its approval of A, which A shows it with the removal.
    let of_b = key_of(&b_home).device();
    wait_until("A holds B's approval of it", async || {
        held_of(&open(&a_home).frontier().unwrap(), of_b) > 0
    })
    .await;
    drop(b);
    let held = open(&b_home).frontier().unwrap();
    let b = thief(&b_home).await;
    let conn = (b.connect(address(&a).await, b"fridrive/sync/1").await).unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    say(&mut send, b"{}").await;
    // Where A is, and what it holds, while B is still in the Library.
    assert_ne!(hear(&mut recv).await, b"");
    hear(&mut recv).await;
    let mut client = a.client().await;
    client.remove_device(&device_of(&b_home)).await.unwrap();
    client.set_rule(copies(7)).await.unwrap();

    say(&mut send, &held.to_bytes()).await;
    say(&mut send, &OpBatch::default().to_bytes()).await;
    let shown = OpBatch::from_bytes(&hear(&mut recv).await).unwrap();
    assert_eq!(Frontier::default().lacks(&shown), 2, "only its removal");
    send.finish().unwrap();
    let more = recv.read_to_end(1 << 20).await;
    assert!(more.is_err(), "told {more:?}");
    assert_eq!(closed_with(&conn).await, REMOVED);
}

fn key_of(home: &Path) -> DeviceKey {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    DeviceKey::from_bytes(&key.try_into().unwrap())
}

/// The Catalog of the Agent in `home`.
fn open(home: &Path) -> Catalog {
    let db = Db::File(home.join("library.sqlite"));
    catalog(home, db, key_of(home))
}

/// A Catalog of the Library `home` is in, for the Device whose key is `key`.
fn catalog(home: &Path, db: Db, key: DeviceKey) -> Catalog {
    let library = std::fs::read(home.join("keys/library.key")).unwrap();
    let library = library_of(&library.try_into().unwrap());
    Catalog::open(db, library, key, Arc::new(SystemClock)).unwrap()
}

/// Gives `to` every change `from` holds that it lacks.
async fn send_all(from: &Catalog, to: &Catalog) {
    let lacking = from.ops_after(&to.frontier().unwrap()).unwrap();
    to.merge(lacking).await.unwrap();
}

/// A Device whose removal does not count in its own Catalog is still told
/// in words that it was removed, and `status` says so, though it goes on:
/// here C removed B, and B alone holds a removal of C, by D, which was
/// itself removed before.
#[tokio::test]
async fn a_device_whose_removal_does_not_count_there_is_told_of_it_in_words() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home] = ["a", "b"].map(|name| root.path().join(name));
    drop(two_devices(&a_home, &b_home).await);
    let (a, b) = (open(&a_home), open(&b_home));
    let [c, d, e] = [51u8, 52, 53].map(|n| {
        let key = DeviceKey::from_bytes(&[n; 32]);
        catalog(&a_home, Db::Memory, key)
    });
    let [c_id, d_id, e_id] = [51u8, 52, 53].map(|n| DeviceKey::from_bytes(&[n; 32]).device());
    let approve = |device| vec![Fact::DeviceApproved { device }];
    let remove = |device| vec![Fact::DeviceRemoved { device }];
    for (joins, id) in [(&c, c_id), (&d, d_id), (&e, e_id)] {
        a.record(Origin::User, approve(id)).await.unwrap();
        let by = approve(key_of(&a_home).device());
        joins.record(Origin::User, by).await.unwrap();
    }
    for other in [&b, &c, &d, &e] {
        send_all(&a, other).await;
    }
    e.record(Origin::User, remove(d_id)).await.unwrap();
    // After a change B is to lack, so that E's removal of D cuts it off.
    let rule = Fact::RuleSet {
        min_copies: 3,
        media: 1,
        offsite: 0,
    };
    d.record(Origin::User, vec![rule]).await.unwrap();
    d.record(Origin::User, remove(c_id)).await.unwrap();
    send_all(&d, &b).await;
    send_all(&e, &c).await;
    let of_b = remove(key_of(&b_home).device());
    c.record(Origin::User, of_b).await.unwrap();
    send_all(&c, &a).await;
    drop((a, b));

    let a = start(&a_home).await;
    let b = start(&b_home).await;
    wait_until("B is told it was removed", async || {
        let told = status(&b).await.why_incomplete;
        told.iter().any(|p| p.kind == ProblemKind::RemovedBy)
    })
    .await;
    let on_b = status(&b).await;
    assert_eq!(on_b.stopped, None);
    let told = (on_b.why_incomplete.iter())
        .find(|p| p.kind == ProblemKind::RemovedBy)
        .expect("said as data");
    assert_eq!(told.device, Some(device_of(&a_home)));
    assert!(!told.what.contains("fri "), "{told:?}");
    drop(a);
}

/// A removed Device hands over all it alone holds, however many batches it
/// takes and though the Agent asked starts again midway: here what C did
/// while only B was there, then B's own removal of C.
#[tokio::test]
async fn a_removed_device_hands_over_all_it_alone_holds() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home] = ["a", "b"].map(|name| root.path().join(name));
    drop(two_devices(&a_home, &b_home).await);
    let (a, b) = (open(&a_home), open(&b_home));
    let c_id = DeviceKey::from_bytes(&[51; 32]).device();
    let c = catalog(&a_home, Db::Memory, DeviceKey::from_bytes(&[51; 32]));
    let approve = |device| vec![Fact::DeviceApproved { device }];
    let remove = |device| vec![Fact::DeviceRemoved { device }];
    a.record(Origin::User, approve(c_id)).await.unwrap();
    let by = approve(key_of(&a_home).device());
    c.record(Origin::User, by).await.unwrap();
    for (from, to) in [(&a, &c), (&a, &b), (&b, &a), (&c, &a)] {
        send_all(from, to).await;
    }
    for n in 0..300 {
        let added = Fact::FileAdded {
            file: FileId::new(),
            path: format!("/l/{n}").into(),
        };
        c.record(Origin::User, vec![added]).await.unwrap();
    }
    send_all(&c, &b).await;
    b.record(Origin::User, remove(c_id)).await.unwrap();
    let of_b = remove(key_of(&b_home).device());
    a.record(Origin::User, of_b).await.unwrap();
    let all = b.ops_after(&Frontier::default()).unwrap();
    let before = held_of(&a.frontier().unwrap(), c_id);
    drop((a, b));

    let held = || open(&a_home).frontier().unwrap();
    let a = start(&a_home).await;
    let small = [("FRIDRIVE_SYNC_BATCH_BYTES", "8000")];
    let b = start_with(&b_home, &small).await;
    wait_until("A holds some", async || held_of(&held(), c_id) > before).await;
    // B too: left waiting on a Link cut midway, it would sync again only
    // once that timed out.
    drop((b, a));
    assert!(held().lacks(&all) > 0, "more than one batch");
    let _a = start(&a_home).await;
    let _b = start_with(&b_home, &small).await;
    wait_until("A holds all", async || held().lacks(&all) == 0).await;
}
