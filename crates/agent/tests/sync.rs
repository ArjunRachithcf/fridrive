//! Two Devices keep their Catalogs in sync over iroh and download Files
//! from each other, through two real Agents on this machine, reached on
//! their direct addresses only.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_protocol::{Client, ClientError, FileEntry, Reason, RpcError, Rule, socket_path};
use iroh::endpoint::presets::Empty;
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

async fn start(home: &Path) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            // A few changes a round, so syncs here take several.
            .env("FRIDRIVE_SYNC_BATCH_BYTES", "2000")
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

/// A Device's home and a folder it watches, in a resolved temporary
/// folder.
struct Dirs {
    _root: tempfile::TempDir,
    home: PathBuf,
    watched: PathBuf,
    elsewhere: PathBuf,
}

fn dirs() -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, elsewhere) = (real.join("h"), real.join("watched"), real.join("other"));
    for dir in [&home, &watched, &elsewhere] {
        std::fs::create_dir(dir).unwrap();
    }
    Dirs {
        _root: root,
        home,
        watched,
        elsewhere,
    }
}

const ONE_COPY: Rule = Rule {
    min_copies: 1,
    media: 1,
    offsite: 0,
};

/// A Device with a new Library under `ONE_COPY`, and one more that joined
/// it.
async fn two_devices(a: &Dirs, b: &Dirs) -> (RunningAgent, RunningAgent) {
    let a_agent = start(&a.home).await;
    let mut a_client = a_agent.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    // One Copy: under the default Rule, B's Vault would keep A's Files as
    // a last resort (ADR 0022), and none would stay a Placeholder.
    a_client.set_rule(ONE_COPY).await.unwrap();
    let b_agent = start(&b.home).await;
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

async fn files(client: &mut Client) -> Vec<FileEntry> {
    client.files().await.unwrap().files
}

fn paths(files: &[FileEntry]) -> Vec<&Path> {
    files.iter().map(|f| f.path.as_path()).collect()
}

/// Waits until `done`, for a minute at most: an Agent gives up a Link that
/// stands still after 30 seconds, then syncs again.
async fn wait_until(what: &str, done: impl AsyncFnMut() -> bool) {
    wait_within(Duration::from_secs(60), what, done).await;
}

async fn wait_within(within: Duration, what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + within;
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn rpc_code(err: ClientError) -> i64 {
    match err {
        ClientError::Rpc(RpcError { code, .. }) => code,
        other => panic!("expected an RPC error, got {other}"),
    }
}

#[tokio::test]
async fn a_file_is_a_placeholder_until_get_downloads_it() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a, &b).await;
    let (mut a_client, mut b_client) = (a_agent.client().await, b_agent.client().await);
    let saved = a.watched.join("letter.txt");
    let contents = b"Dear B, this came over the Link.".repeat(1000);
    std::fs::write(&saved, &contents).unwrap();
    a_client.add(&a.watched).await.unwrap();

    wait_until("B lists A's File", async || {
        paths(&files(&mut b_client).await) == [saved.as_path()]
    })
    .await;
    let on_b = files(&mut b_client).await;
    assert!(on_b[0].placeholder, "{on_b:?}");
    assert_eq!(on_b[0].size, contents.len() as u64);
    assert!(!files(&mut a_client).await[0].placeholder);

    let to = b.elsewhere.join("letter.txt");
    let got = b_client.get(&saved, &to).await.unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), contents);
    assert_eq!(got.size, contents.len() as u64);
    let a_device = std::fs::read(a.home.join("keys/device.key")).unwrap();
    let a_device = iroh::SecretKey::from_bytes(&a_device.try_into().unwrap()).public();
    assert_eq!(
        got.from,
        Some(data_encoding::HEXLOWER.encode(a_device.as_bytes()))
    );
    let downloads = std::fs::read_dir(b.home.join("downloads")).unwrap().count();
    assert_eq!(downloads, 0, "the download was cleared once in the Vault");
    // Fetched, it is on B now, so B no longer needs A for it.
    assert!(!files(&mut b_client).await[0].placeholder);
    drop(a_agent);
    let again = b.elsewhere.join("again.txt");
    let got = b_client.get(&saved, &again).await.unwrap();
    assert_eq!(got.from, None);
    assert_eq!(std::fs::read(&again).unwrap(), contents);

    // Got into a watched folder, it is a File of B's; the file filled
    // beside it on the way never is.
    b_client.add(&b.watched).await.unwrap();
    let into = b.watched.join("letter.txt");
    b_client.get(&saved, &into).await.unwrap();
    wait_until("B records what it got", async || {
        paths(&files(&mut b_client).await).contains(&into.as_path())
    })
    .await;
    let listed = files(&mut b_client).await;
    assert_eq!(listed.len(), 2, "{listed:?}");

    // Nothing already there is replaced.
    let err = b_client.get(&saved, &to).await.unwrap_err();
    assert_eq!(rpc_code(err), RpcError::INVALID_PARAMS);
    let leftovers = std::fs::read_dir(&b.elsewhere).unwrap().count();
    assert_eq!(leftovers, 2, "only the two Files written");
}

/// `versions` says where each Version was saved, which Stores hold it and
/// where the File is on this Device's disk; `get` brings any one of them
/// (ADR 0026, point 19).
#[tokio::test]
async fn an_older_version_is_got_on_another_device_which_then_holds_it() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a, &b).await;
    let (mut on_a, mut on_b) = (a_agent.client().await, b_agent.client().await);
    let file = a.watched.join("plan.txt");
    std::fs::write(&file, "first").unwrap();
    on_a.add(&a.watched).await.unwrap();
    std::fs::write(&file, "the second").unwrap();
    wait_until("both Versions on B", async || {
        (on_b.versions(&file).await).is_ok_and(|v| v.versions.len() == 2)
    })
    .await;

    let there = on_b.versions(&file).await.unwrap();
    let devices = on_b.devices().await.unwrap().devices;
    let key = |this| &devices.iter().find(|d| d.this == this).unwrap().device;
    let vault = |this| &devices.iter().find(|d| d.this == this).unwrap().stores[0];
    for version in &there.versions {
        assert_eq!(version.device.as_ref(), Some(key(false)));
        assert_eq!(version.stores.as_ref(), Some(&vec![vault(false).clone()]));
    }
    // The File is on A's disk. A file of B's own at that path is another.
    assert_eq!(there.on_disk, None);
    assert_eq!(on_a.versions(&file).await.unwrap().on_disk, Some(file));

    let to = b.watched.join("plan, as it was.txt");
    let first = &there.versions[0].id;
    let got = on_b.get_version(&there.id, first, &to).await.unwrap();
    assert_eq!((got.size, got.from.as_ref()), (5, Some(key(false))));
    assert_eq!(std::fs::read(&to).unwrap(), b"first");
    let after = on_b.versions_by_id(&there.id).await.unwrap();
    let held = |i: usize| after.versions[i].stores.as_ref().unwrap();
    assert!(held(0).contains(vault(true)), "{after:?}");
    assert!(!held(1).contains(vault(true)), "{after:?}");

    // Only a Version of that File, and never another in its place.
    let to = b.watched.join("none");
    let refused = (on_b.get_version(&there.id, &there.id, &to).await).unwrap_err();
    let ClientError::Rpc(refused) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(refused.reason(), Reason::NoSuchVersion);
    assert!(!to.exists());
}

#[tokio::test]
async fn a_placeholder_no_device_can_give_is_refused() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a, &b).await;
    let (mut a_client, mut b_client) = (a_agent.client().await, b_agent.client().await);
    let saved = a.watched.join("only-on-a.txt");
    std::fs::write(&saved, b"A alone").unwrap();
    a_client.add(&a.watched).await.unwrap();
    wait_until("B lists A's File", async || {
        !files(&mut b_client).await.is_empty()
    })
    .await;
    drop(a_agent);

    let to = b.elsewhere.join("only-on-a.txt");
    let err = b_client.get(&saved, &to).await.unwrap_err();
    assert_eq!(rpc_code(err), RpcError::UNREACHABLE);
    assert_eq!(std::fs::read_dir(&b.elsewhere).unwrap().count(), 0);
    assert!(files(&mut b_client).await[0].placeholder);
    let unknown = b_client.get(&a.watched.join("nothing"), &to).await;
    assert_eq!(rpc_code(unknown.unwrap_err()), RpcError::NOT_FOUND);
}

#[tokio::test]
async fn changes_on_either_device_reach_the_other_and_both_converge_after_offline_edits() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a, &b).await;
    let mut a_client = a_agent.client().await;
    let mut b_client = b_agent.client().await;
    std::fs::write(a.watched.join("a1"), b"from A").unwrap();
    std::fs::write(b.watched.join("b1"), b"from B").unwrap();
    a_client.add(&a.watched).await.unwrap();
    b_client.add(&b.watched).await.unwrap();
    // Listed by path, and which temporary folder sorts first is chance.
    let mut both = [a.watched.join("a1"), b.watched.join("b1")];
    both.sort();
    wait_until("each Device lists the other's File", async || {
        paths(&files(&mut a_client).await) == both.each_ref().map(PathBuf::as_path)
            && paths(&files(&mut b_client).await) == both.each_ref().map(PathBuf::as_path)
    })
    .await;

    // Both edit while they cannot reach each other: B is stopped, and its
    // own edit waits for it in its watched folder.
    drop(b_client);
    drop(b_agent);
    std::fs::write(a.watched.join("a2"), b"A, alone").unwrap();
    std::fs::write(b.watched.join("b2"), b"B, alone").unwrap();
    std::fs::write(a.watched.join("a1"), b"from A, edited").unwrap();
    wait_until("A recorded its edits", async || {
        files(&mut a_client).await.len() == 3
    })
    .await;
    let b_agent = start(&b.home).await;
    let mut b_client = b_agent.client().await;

    let mut all = [
        a.watched.join("a1"),
        a.watched.join("a2"),
        b.watched.join("b1"),
        b.watched.join("b2"),
    ];
    all.sort();
    wait_until("both Devices list every File", async || {
        let (on_a, on_b) = (files(&mut a_client).await, files(&mut b_client).await);
        paths(&on_a) == all.each_ref().map(PathBuf::as_path)
            && paths(&on_b) == all.each_ref().map(PathBuf::as_path)
            && a_client.status().await.unwrap().versions == 5
            && b_client.status().await.unwrap().versions == 5
    })
    .await;
    // B has A's newest Version of the File A edited.
    let on_b = files(&mut b_client).await;
    let a1 = on_b
        .iter()
        .find(|f| f.path == a.watched.join("a1"))
        .unwrap();
    assert_eq!(a1.size, b"from A, edited".len() as u64);
}

/// The address in a ticket from `fri invite`: `fri`, then the base32 of
/// `{"addr": <iroh address>, ...}` as JSON.
fn address(ticket: &str) -> EndpointAddr {
    let body = ticket.strip_prefix("fri").unwrap().to_uppercase();
    let json = data_encoding::BASE32_NOPAD.decode(body.as_bytes()).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&json).unwrap();
    serde_json::from_value(json["addr"].take()).unwrap()
}

#[tokio::test]
async fn a_device_restarted_mid_sync_syncs_again_at_once() {
    let (a, b) = (dirs(), dirs());
    let (a_agent, b_agent) = two_devices(&a, &b).await;
    let mut a_client = a_agent.client().await;
    let to_a = address(&a_client.invite().await.unwrap().ticket);
    drop(b_agent);

    // B as it was when it stopped: a sync to A begun, then nothing more,
    // the connection never closed (as when a Device is killed or loses
    // its network mid-sync).
    let key = std::fs::read(b.home.join("keys/device.key")).unwrap();
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![kx_group::X25519MLKEM768];
    let old_b = Endpoint::builder(Empty)
        .crypto_provider(Arc::new(provider))
        .secret_key(iroh::SecretKey::from_bytes(&key.try_into().unwrap()))
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let cut_off = old_b.connect(to_a, b"fridrive/sync/1").await.unwrap();
    let (mut send, mut recv) = cut_off.open_bi().await.unwrap();
    // The length of an address that never comes.
    send.write_all(&100u64.to_le_bytes()).await.unwrap();
    // A is serving it once it sends its own address.
    recv.read_exact(&mut [0; 8]).await.unwrap();

    std::fs::write(a.watched.join("a1"), b"while B was away").unwrap();
    a_client.add(&a.watched).await.unwrap();
    let b_agent = start(&b.home).await;
    let mut b_client = b_agent.client().await;
    // Well within the time A would wait for the sync cut off to move.
    wait_within(Duration::from_secs(10), "B lists A's File", async || {
        !files(&mut b_client).await.is_empty()
    })
    .await;
    drop(cut_off);
}
