//! A second Device joins a Library over iroh, through two real Agents on
//! this machine, reached on their direct addresses only.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_protocol::{Client, ClientError, Health, RpcError, socket_path};
use iroh::endpoint::{ConnectionError, ReadToEndError, presets::Empty};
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

/// An Agent with a new Library.
async fn first_device(home: &Path) -> RunningAgent {
    let agent = start(home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    agent
}

fn rpc_code(err: ClientError) -> (i64, String) {
    match err {
        ClientError::Rpc(RpcError { code, message }) => (code, message),
        other => panic!("expected an RPC error, got {other}"),
    }
}

/// A test endpoint offering only these key exchange groups, on direct
/// addresses.
async fn endpoint(
    groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>,
    alpns: Vec<Vec<u8>>,
) -> Endpoint {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = groups;
    Endpoint::builder(Empty)
        .crypto_provider(Arc::new(provider))
        .relay_mode(RelayMode::Disabled)
        .alpns(alpns)
        .bind()
        .await
        .unwrap()
}

fn classical() -> Vec<&'static dyn rustls::crypto::SupportedKxGroup> {
    vec![kx_group::X25519, kx_group::SECP256R1]
}

fn post_quantum() -> Vec<&'static dyn rustls::crypto::SupportedKxGroup> {
    vec![kx_group::X25519MLKEM768, kx_group::X25519]
}

/// The address and invite secret in a ticket from `fri invite`: `fri`,
/// then the base32 of `{"addr": <iroh address>, "invite": <hex>}` as JSON.
fn read_ticket(ticket: &str) -> (EndpointAddr, Vec<u8>) {
    let body = ticket.strip_prefix("fri").unwrap().to_uppercase();
    let json = data_encoding::BASE32_NOPAD.decode(body.as_bytes()).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&json).unwrap();
    let invite = json["invite"].as_str().unwrap().as_bytes().to_vec();
    let invite = data_encoding::HEXLOWER.decode(&invite).unwrap();
    (serde_json::from_value(json["addr"].take()).unwrap(), invite)
}

fn address(ticket: &str) -> EndpointAddr {
    read_ticket(ticket).0
}

fn ticket(addr: &EndpointAddr, invite: &[u8; 16]) -> String {
    let json = serde_json::json!({
        "addr": addr,
        "invite": data_encoding::HEXLOWER.encode(invite),
    });
    let json = serde_json::to_vec(&json).unwrap();
    format!(
        "fri{}",
        data_encoding::BASE32_NOPAD.encode(&json).to_lowercase()
    )
}

/// Connects to `to` and sends `bytes` on a new stream; returns how the
/// Agent answered, or the close code it ended the connection with.
async fn send(
    from: &Endpoint,
    to: EndpointAddr,
    alpn: &[u8],
    bytes: &[u8],
) -> Result<Vec<u8>, u64> {
    let conn = from.connect(to, alpn).await.unwrap();
    let closed = |e: ConnectionError| match e {
        ConnectionError::ApplicationClosed(close) => close.error_code.into_inner(),
        other => panic!("the connection ended otherwise: {other}"),
    };
    let (mut tx, mut rx) = match conn.open_bi().await {
        Ok(streams) => streams,
        Err(e) => return Err(closed(e)),
    };
    let _ = tx.write_all(bytes).await;
    let _ = tx.finish();
    match rx.read_to_end(1 << 20).await {
        Ok(answer) => Ok(answer),
        Err(ReadToEndError::Read(iroh::endpoint::ReadError::ConnectionLost(e))) => Err(closed(e)),
        Err(other) => panic!("reading failed otherwise: {other}"),
    }
}

async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_device_joins_only_once_approved_with_its_code() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;

    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    assert_eq!(code.len(), 7, "{code}");

    // Not approved yet: B has no Library, and A still has one Device.
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);
    assert_eq!(a_client.status().await.unwrap().devices, 1);
    let wrong = if code == "000-000" {
        "000-001"
    } else {
        "000-000"
    };
    let (err, _) = rpc_code(a_client.approve(wrong, None).await.unwrap_err());
    assert_eq!(err, RpcError::NOT_FOUND);
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);

    // Typed without the dash, it still matches.
    let approved = a_client
        .approve(&code.replace('-', ""), None)
        .await
        .unwrap();
    b_client.join_finish().await.unwrap();

    let b_status = b_client.status().await.unwrap();
    assert_eq!(b_status.health, Health::Ok);
    assert_eq!(b_status.devices, 2);
    assert_eq!(a_client.status().await.unwrap().devices, 2);
    // Both hold the same Library.
    let key = |home: &Path| std::fs::read(home.join("keys/library.key")).unwrap();
    assert_eq!(key(a_home.path()), key(b_home.path()));
    let device = std::fs::read(b_home.path().join("keys/device.key")).unwrap();
    let device = iroh::SecretKey::from_bytes(&device.try_into().unwrap()).public();
    assert_eq!(
        approved.device,
        data_encoding::HEXLOWER.encode(device.as_bytes())
    );
    // B is not shown the Recovery phrase again.
    let (err, _) = rpc_code(b_client.init().await.unwrap_err());
    assert_eq!(err, RpcError::LIBRARY_EXISTS);
    // B's changes, such as its Vault, reach A.
    wait_until("A holds B's Vault", async || {
        a_client.status().await.unwrap().stores.len() == 2
    })
    .await;
}

#[tokio::test]
async fn a_request_never_approved_leaves_the_device_without_a_library() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let ticket = a.client().await.invite().await.unwrap().ticket;
    let mut b_client = b.client().await;
    b_client.join(&ticket).await.unwrap();
    drop(a);
    // B notices once its connection to A times out.
    let finished = tokio::time::timeout(Duration::from_secs(60), b_client.join_finish());
    let (err, _) = rpc_code(finished.await.expect("join_finish hung").unwrap_err());
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);
    assert!(!b_home.path().join("keys/library.key").exists());
}

#[tokio::test]
async fn a_device_not_approved_can_neither_sync_nor_download() {
    let a_home = tempfile::tempdir().unwrap();
    let a = first_device(a_home.path()).await;
    let mut client = a.client().await;
    let to = address(&client.invite().await.unwrap().ticket);
    let before = client.status().await.unwrap();

    let stranger = endpoint(post_quantum(), Vec::new()).await;
    let answer = send(&stranger, to.clone(), b"fridrive/sync/1", b"anything").await;
    assert_eq!(answer, Err(2), "refused as not approved");
    // Nor can it download anything.
    let answer = send(&stranger, to, b"fridrive/get/1", &[0; 32]).await;
    assert_eq!(answer, Err(2), "refused as not approved");
    assert_eq!(client.status().await.unwrap(), before);
}

#[tokio::test]
async fn a_classical_key_exchange_is_refused_both_ways() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let (to, invite) = read_ticket(&a.client().await.invite().await.unwrap().ticket);
    let hello = [b"join".as_slice(), &invite].concat();

    // Dialling the Agent.
    let old = endpoint(classical(), Vec::new()).await;
    let answer = send(&old, to.clone(), b"fridrive/join/2", &hello).await;
    assert_eq!(answer, Err(1), "refused as not post-quantum");
    // Offering it too, the same request is heard.
    let new = endpoint(post_quantum(), Vec::new()).await;
    let conn = new.connect(to, b"fridrive/join/2").await.unwrap();
    let (mut tx, mut rx) = conn.open_bi().await.unwrap();
    tx.write_all(&hello).await.unwrap();
    let mut heard = [0; 1];
    tokio::time::timeout(Duration::from_secs(10), rx.read_exact(&mut heard))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&heard, b"w");

    // Dialled by the Agent.
    let listening = endpoint(classical(), vec![b"fridrive/join/2".to_vec()]).await;
    tokio::spawn({
        let listening = listening.clone();
        async move {
            while let Some(incoming) = listening.accept().await {
                if let Ok(conn) = incoming.await {
                    conn.closed().await;
                }
            }
        }
    });
    let b = start(b_home.path()).await;
    let mut b_client = b.client().await;
    let (err, why) = rpc_code(
        b_client
            .join(&ticket(&listening.addr(), &[0; 16]))
            .await
            .unwrap_err(),
    );
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert!(why.contains("post-quantum"), "{why}");
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);
}

#[tokio::test]
async fn only_a_device_with_an_open_invite_may_ask_to_join() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let to = address(&a.client().await.invite().await.unwrap().ticket);

    // Knowing A's key and addresses is not enough.
    let mut b_client = b.client().await;
    let (err, why) = rpc_code(b_client.join(&ticket(&to, &[7; 16])).await.unwrap_err());
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert!(why.contains("invite"), "{why}");
    // Nor is staying silent: the request is dropped.
    let quiet = endpoint(post_quantum(), Vec::new()).await;
    let answer = send(&quiet, to.clone(), b"fridrive/join/2", b"").await;
    assert_eq!(answer, Err(0));
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);
}

#[tokio::test]
async fn one_invite_lets_one_device_in() {
    let homes: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let a = first_device(homes[0].path()).await;
    let (b, c) = (start(homes[1].path()).await, start(homes[2].path()).await);
    let mut a_client = a.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let (mut b_client, mut c_client) = (b.client().await, c.client().await);
    let b_code = b_client.join(&ticket).await.unwrap().code;
    let c_code = c_client.join(&ticket).await.unwrap().code;

    a_client.approve(&b_code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    let (err, why) = rpc_code(a_client.approve(&c_code, None).await.unwrap_err());
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert!(why.contains("invite"), "{why}");
    let finished = tokio::time::timeout(Duration::from_secs(60), c_client.join_finish());
    assert!(finished.await.expect("join_finish hung").is_err());
    assert_eq!(c_client.status().await.unwrap().health, Health::NoLibrary);
    assert_eq!(a_client.status().await.unwrap().devices, 2);
}

/// An Agent started with `env` set as well.
async fn start_with(home: &Path, env: &[(&str, &str)]) -> RunningAgent {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fridrive-agent"));
    command
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_LINKS", "direct")
        .envs(env.iter().copied());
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

/// A watched folder of `n` small Files, in a resolved temporary folder.
fn many_files(n: usize) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let watched = std::fs::canonicalize(root.path()).unwrap().join("watched");
    std::fs::create_dir(&watched).unwrap();
    for i in 0..n {
        std::fs::write(watched.join(format!("{i:05}.txt")), format!("File {i}")).unwrap();
    }
    (root, watched)
}

async fn file_count(client: &mut Client) -> usize {
    client.files().await.unwrap().files.len()
}

async fn wait_within(within: Duration, what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + within;
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_device_joining_a_large_library_takes_every_file_by_syncing() {
    const FILES: usize = 3000;
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(FILES);
    let a = first_device(a_home.path()).await;
    let mut a_client = a.client().await;
    a_client.add(&watched).await.unwrap();
    wait_within(
        Duration::from_secs(120),
        "A records every File",
        async || file_count(&mut a_client).await == FILES,
    )
    .await;

    // Small rounds, so the Catalog goes over many of them.
    let b = start_with(b_home.path(), &[("FRIDRIVE_SYNC_BATCH_BYTES", "65536")]).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();

    wait_within(Duration::from_secs(60), "B lists every File", async || {
        file_count(&mut b_client).await == FILES
    })
    .await;
    let (on_a, on_b) = (
        a_client.status().await.unwrap(),
        b_client.status().await.unwrap(),
    );
    assert_eq!(on_b.versions, on_a.versions);
    assert_eq!((on_a.devices, on_b.devices), (2, 2));
}

/// The code a join request over `conn` shows, worked out as both ends do.
fn code_of(conn: &iroh::endpoint::Connection) -> String {
    let mut bytes = [0; 8];
    conn.export_keying_material(&mut bytes, b"fridrive join code", b"")
        .unwrap();
    let n = u64::from_le_bytes(bytes) % 1_000_000;
    format!("{:03}-{:03}", n / 1000, n % 1000)
}

#[tokio::test]
async fn a_join_cut_short_leaves_no_device_approved_and_can_be_tried_again() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device(a_home.path()).await;
    let mut a_client = a.client().await;
    a_client.add(&watched).await.unwrap();
    wait_until("A records its Files", async || {
        file_count(&mut a_client).await == 3
    })
    .await;

    // A Device asks to join and is approved, then its Link is lost as soon
    // as the Library key reaches it, before it can say it holds it.
    let (to, invite) = read_ticket(&a_client.invite().await.unwrap().ticket);
    let lost = endpoint(post_quantum(), Vec::new()).await;
    let conn = lost.connect(to, b"fridrive/join/2").await.unwrap();
    let (mut tx, mut rx) = conn.open_bi().await.unwrap();
    tx.write_all(&[b"join".as_slice(), &invite].concat())
        .await
        .unwrap();
    let mut heard = [0; 1];
    rx.read_exact(&mut heard).await.unwrap();
    assert_eq!(&heard, b"w");
    let approving = tokio::spawn({
        let mut client = a.client().await;
        let code = code_of(&conn);
        async move { client.approve(&code, None).await }
    });
    let mut key = [0; 32];
    rx.read_exact(&mut key).await.unwrap();
    let library_key = std::fs::read(a_home.path().join("keys/library.key")).unwrap();
    assert_eq!(key.as_slice(), library_key);
    conn.close(0u32.into(), b"the Link was lost");
    lost.close().await;

    let (err, why) = rpc_code(approving.await.unwrap().unwrap_err());
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert!(why.contains("before it was approved"), "{why}");
    // No Device approved that holds nothing, for A to sync with in vain.
    let status = a_client.status().await.unwrap();
    assert_eq!(status.devices, 1, "{status:?}");

    // Tried again with a new invite, the Device joins and takes every File.
    let b = start(b_home.path()).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    wait_until("B lists every File", async || {
        file_count(&mut b_client).await == 3
    })
    .await;
    assert_eq!(a_client.status().await.unwrap().devices, 2);
    assert_eq!(b_client.status().await.unwrap().devices, 2);
}
