//! A second Device joins a Library over iroh, through two real Agents on
//! this machine, reached on their direct addresses only.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_protocol::{
    Approve, Client, ClientError, Event, Health, JoinState, Reason, Refuse, RpcError, Rule, Status,
    socket_path,
};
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

/// One Copy. These tests are about joining and syncing: under the default
/// Rule, a joining Device's Vault would keep every File as a last resort
/// (ADR 0022), and the Jobs and Copies it records while downloading them
/// keep its Catalog changing, so its syncs end level only once it has
/// downloaded the whole Library.
const ONE_COPY: Rule = Rule {
    min_copies: 1,
    media: 1,
    offsite: 0,
};

/// An Agent with a new Library, under `ONE_COPY`.
async fn first_device(home: &Path) -> RunningAgent {
    let agent = start(home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    client.set_rule(ONE_COPY).await.unwrap();
    agent
}

fn rpc_error(err: ClientError) -> RpcError {
    match err {
        ClientError::Rpc(error) => error,
        other => panic!("expected an RPC error, got {other}"),
    }
}

fn rpc_code(err: ClientError) -> (i64, String) {
    match err {
        ClientError::Rpc(RpcError { code, message, .. }) => (code, message),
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

/// Waits until `done`, for a minute at most: an Agent gives up a Link that
/// stands still after 30 seconds, then syncs again.
async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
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

    // A approved B once B held the Library; B takes A's records by syncing.
    assert_eq!(a_client.status().await.unwrap().devices, 2);
    assert_eq!(b_client.status().await.unwrap().health, Health::Ok);
    wait_until("B holds A's records", async || {
        b_client.status().await.unwrap().devices == 2
    })
    .await;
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

/// `devices` lists each Device with its name, platform, Stores and sync,
/// named after its host name until renamed, on any Device, by whole key
/// (ADR 0026).
#[tokio::test]
async fn devices_are_listed_named_with_their_details_and_a_rename_reaches_every_device() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    let b_id = a_client.approve(&code, None).await.unwrap().device;
    let mut a_events = a.client().await;
    a_events.subscribe().await.unwrap();
    b_client.join_finish().await.unwrap();

    // B tells A what it is, over the Link, and A pushes it as soon as it
    // hears; its Vault reaches A too.
    let told = |e: &Event| matches!(e, Event::DeviceChanged { device } if device.device == b_id && device.platform.is_some());
    while !told(&next(&mut a_events).await) {}
    wait_until("A holds B's Vault", async || {
        let devices = a_client.devices().await.unwrap().devices;
        devices.len() == 2 && devices[1].stores.len() == 1
    })
    .await;
    let status = a_client.status().await.unwrap();
    let [here, there] = <[_; 2]>::try_from(a_client.devices().await.unwrap().devices).unwrap();
    assert!(here.this && !there.this);
    assert_eq!(there.device, b_id);
    // Both run on this machine, so both go by its host name, which no
    // one gave them.
    assert_eq!(here.name, there.name);
    for device in [&here, &there] {
        assert_eq!(device.platform.as_deref(), Some(std::env::consts::OS));
        assert!(!device.name_given);
    }
    // Each lists the Stores it reaches, by the ids `status` gives them.
    let vault_of = |device: &str| {
        (status.stores.iter())
            .find(|s| s.device.as_deref() == (device == b_id).then_some(device))
            .map(|s| s.id.clone())
            .unwrap()
    };
    assert_eq!(here.stores, vec![vault_of(&here.device)]);
    assert_eq!(there.stores, vec![vault_of(&b_id)]);
    // The Device asked has no sync of its own; the other has `syncs`'.
    assert_eq!((here.sync.as_ref(), here.last_heard_ms), (None, None));
    let sync = there.sync.as_ref().unwrap();
    assert_eq!(sync.device, b_id);
    assert!(there.last_heard_ms.is_some());

    // A renames B by its whole key; spaces around the name are dropped.
    let mut b_events = b.client().await;
    b_events.subscribe().await.unwrap();
    let renamed = a_client
        .rename_device(&b_id, "  Desk computer ")
        .await
        .unwrap();
    assert_eq!(renamed.device, b_id);
    assert_eq!(renamed.name.as_deref(), Some("Desk computer"));
    wait_until("B holds its new name", async || {
        let devices = b_client.devices().await.unwrap().devices;
        let b = devices.iter().find(|d| d.this).unwrap();
        b.name.as_deref() == Some("Desk computer") && b.name_given
    })
    .await;
    // And B pushes it to its clients.
    let renamed = |e: &Event| matches!(e, Event::DeviceChanged { device } if device.this && device.name.as_deref() == Some("Desk computer"));
    while !renamed(&next(&mut b_events).await) {}

    // A name it cannot have, or a Device not in the Library, is refused.
    let err = rpc_error(a_client.rename_device(&b_id, " ").await.unwrap_err());
    assert_eq!(err.code, RpcError::INVALID_PARAMS);
    assert_eq!(err.reason(), Reason::BadName);
    let err = rpc_error(
        a_client
            .rename_device(&"0".repeat(64), "Spare")
            .await
            .unwrap_err(),
    );
    assert_eq!(err.code, RpcError::NOT_FOUND);
    assert_eq!(err.reason(), Reason::NoSuchDevice);

    // A removing B is pushed to A's clients as B gone.
    a_client.remove_device(&b_id).await.unwrap();
    let gone = |e: &Event| matches!(e, Event::DeviceGone { device } if *device == b_id);
    while !gone(&next(&mut a_events).await) {}
    let devices = a_client.devices().await.unwrap().devices;
    assert!(devices.iter().all(|d| d.device != b_id), "{devices:?}");
}

/// A client that subscribes while a Device already asks to join finds it
/// in `status`, and hears it end once approved (ADR 0026).
#[tokio::test]
async fn a_client_subscribing_while_a_device_asks_finds_it_and_hears_it_end() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;

    let mut events = a.client().await;
    events.subscribe().await.unwrap();
    let asked = events.status().await.unwrap().joins_asked;
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].replaces, None);

    let approved = a_client.approve(&code, None).await.unwrap();
    assert_eq!(asked[0].device, approved.device);
    b_client.join_finish().await.unwrap();
    let ended = loop {
        let event = tokio::time::timeout(Duration::from_secs(30), events.next_event())
            .await
            .expect("the request never ended")
            .unwrap();
        if let Event::JoinAskEnded { device } = event {
            break device;
        }
    };
    assert_eq!(ended, approved.device);
    assert!(events.status().await.unwrap().joins_asked.is_empty());
}

/// A client that subscribed hears a Device ask to join, with the code to
/// compare with the one that Device shows, and hears it stop asking once
/// approved (ADR 0026).
#[tokio::test]
async fn a_device_asking_to_join_is_heard_with_the_code_to_compare() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut events = a.client().await;
    events.subscribe().await.unwrap();
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;

    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    let asking = loop {
        if let Event::JoinAsked { asking } = next(&mut events).await {
            break asking;
        }
    };
    assert_eq!(asking.code, code);
    assert_eq!(asking.replaces, None);
    assert!(!asking.recovered && asking.gives_up.is_empty());
    assert!(
        asking.asked_ms > 0 && asking.until_ms > asking.asked_ms,
        "{asking:?}"
    );
    assert_eq!(
        a_client.status().await.unwrap().joins_asked,
        std::slice::from_ref(&asking)
    );

    let approved = a_client.approve(&asking.code, None).await.unwrap();
    assert_eq!(asking.device, approved.device);
    b_client.join_finish().await.unwrap();
    loop {
        if let Event::JoinAskEnded { device: ended } = next(&mut events).await {
            assert_eq!(ended, asking.device);
            break;
        }
    }
}

async fn next(events: &mut Client) -> Event {
    tokio::time::timeout(Duration::from_secs(30), events.next_event())
        .await
        .expect("the event never came")
        .unwrap()
}

/// The next `JoinChanged` told, skipping other events.
async fn next_join(events: &mut Client) -> fridrive_protocol::JoinOut {
    loop {
        if let Event::JoinChanged { join } = next(events).await {
            return join;
        }
    }
}

/// The Device asked turns a request away; the Device asking hears it was
/// refused, and says so in `status` and to `join_finish` (#164).
#[tokio::test]
async fn a_device_refused_hears_so_and_status_keeps_why() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let mut b_events = b.client().await;
    b_events.subscribe().await.unwrap();
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b.client().await.join(&ticket).await.unwrap().code;
    let asked = a_client.status().await.unwrap().joins_asked;
    let [asking] = &asked[..] else {
        panic!("{asked:?}")
    };

    // Turning away a Device not asking says so.
    let error = rpc_error(a_client.refuse(&"0".repeat(64)).await.unwrap_err());
    assert_eq!(error.code, RpcError::NOT_FOUND, "{}", error.message);
    assert_eq!(error.reason(), Reason::NoSuchJoinRequest);

    // Nor is this request turned away, or let in by its code, where another
    // was meant: one that was there before.
    let error = a_client.refuse_as(Refuse {
        device: asking.device.clone(),
        request: Some("before".into()),
    });
    let error = rpc_error(error.await.unwrap_err());
    assert_eq!(error.reason(), Reason::NoSuchJoinRequest);
    for seen in [None, Some("another cost".to_owned())] {
        let error = a_client.approve_as(Approve {
            code: asking.code.clone(),
            replacing: None,
            seen,
            request: Some("before".into()),
        });
        let error = rpc_error(error.await.unwrap_err());
        assert_eq!(error.reason(), Reason::NoSuchJoinRequest);
    }
    assert_eq!(a_client.status().await.unwrap().joins_asked, asked);

    a_client
        .refuse_as(Refuse {
            device: asking.device.clone(),
            request: Some(asking.id.clone()),
        })
        .await
        .unwrap();
    let refused = loop {
        let join = next_join(&mut b_events).await;
        if join.state == JoinState::Refused {
            break join;
        }
    };
    assert_eq!(refused.code, code);
    let error = refused.error.clone().expect("why it was refused");
    assert_eq!(error.reason(), Reason::JoinRefused, "{}", error.message);
    assert!(a_client.status().await.unwrap().joins_asked.is_empty());

    // A client that comes later reads it in `status`, and `join_finish`
    // says how it ended instead of that no request is out.
    let mut b_client = b.client().await;
    let status = b_client.status().await.unwrap();
    assert_eq!(status.health, Health::NoLibrary);
    assert_eq!(status.joins_out, [refused]);
    let error = rpc_error(b_client.join_finish().await.unwrap_err());
    assert_eq!(error.code, RpcError::JOIN_FAILED, "{}", error.message);
    assert_eq!(error.reason(), Reason::JoinRefused);
    assert!(!b_home.path().join("keys/library.key").exists());

    // Asked again with the same ticket, it is another request, and what was
    // meant for the first does nothing to it.
    let code = b_client.join(&ticket).await.unwrap().code;
    let again = a_client.status().await.unwrap().joins_asked;
    assert_ne!(again[0].id, asking.id);
    let error = a_client.refuse_as(Refuse {
        device: again[0].device.clone(),
        request: Some(asking.id.clone()),
    });
    let error = rpc_error(error.await.unwrap_err());
    assert_eq!(error.reason(), Reason::NoSuchJoinRequest);
    let approved = a_client.approve_as(Approve {
        code,
        replacing: None,
        seen: None,
        request: Some(again[0].id.clone()),
    });
    assert_eq!(approved.await.unwrap().device, again[0].device);
}

/// A join goes on when the client that asked goes away; one that comes
/// later finds it waiting in `status`, follows it by events, and
/// `join_finish` then says it was approved (#164).
#[tokio::test]
async fn a_join_outlives_the_client_that_asked_and_a_later_one_follows_it() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = {
        let mut gone = b.client().await;
        gone.join(&ticket).await.unwrap()
    };

    let mut b_client = b.client().await;
    b_client.subscribe().await.unwrap();
    let status = b_client.status().await.unwrap();
    let [waiting] = &status.joins_out[..] else {
        panic!("{:?}", status.joins_out)
    };
    assert_eq!(waiting.state, JoinState::Waiting);
    assert_eq!(waiting.code, asked.code);
    assert!(!waiting.recovered && waiting.error.is_none());
    let a_device = device_of(a_home.path());
    assert_eq!(waiting.device, a_device);

    a_client.approve(&asked.code, None).await.unwrap();
    let approved = next_join(&mut b_client).await;
    assert_eq!(approved.id, waiting.id);
    assert_eq!(approved.state, JoinState::Approved);
    assert_eq!(b_client.status().await.unwrap().health, Health::Ok);
    b_client.join_finish().await.unwrap();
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
    // The room on the disk moves by itself.
    let roomless = |mut status: Status| {
        status.stores.iter_mut().for_each(|s| s.space = None);
        status
    };
    let before = roomless(client.status().await.unwrap());

    let stranger = endpoint(post_quantum(), Vec::new()).await;
    let answer = send(&stranger, to.clone(), b"fridrive/sync/1", b"anything").await;
    assert_eq!(answer, Err(2), "refused as not approved");
    // Nor can it download anything, nor learn what this Device is.
    let answer = send(&stranger, to.clone(), b"fridrive/get/1", &[0; 32]).await;
    assert_eq!(answer, Err(2), "refused as not approved");
    let answer = send(&stranger, to, b"fridrive/about/1", &[0]).await;
    assert_eq!(answer, Err(2), "refused as not approved");
    assert_eq!(roomless(client.status().await.unwrap()), before);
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
    // A sends what B lacks in small rounds, so the Catalog takes over a
    // hundred of them.
    let a = start_with(
        a_home.path(),
        &[
            ("FRIDRIVE_SYNC_BATCH_BYTES", "64000"),
            ("FRIDRIVE_TEST_ROUND_MS", "100"),
        ],
    )
    .await;
    let mut client = a.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    client.set_rule(ONE_COPY).await.unwrap();
    drop(client);
    let mut a_client = a.client().await;
    a_client.add(&watched).await.unwrap();
    wait_within(
        Duration::from_secs(120),
        "A records every File",
        async || file_count(&mut a_client).await == FILES,
    )
    .await;

    // A slow Link, so the Catalog takes some seconds in all; and B never
    // hears it was approved, so it learns so from the first round.
    let small = [
        ("FRIDRIVE_SYNC_BATCH_BYTES", "64000"),
        ("FRIDRIVE_TEST_ROUND_MS", "100"),
    ];
    let lost = [small[0], small[1], ("FRIDRIVE_TEST_JOIN_CUT", "lose_in")];
    let b = start_with(b_home.path(), &lost).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    // Joined once approved, before the Catalog is level.
    b_client.join_finish().await.unwrap();
    assert_eq!(a_client.status().await.unwrap().devices, 2);

    // Stopped while it takes the Catalog in, B goes on from where it got
    // once it starts again.
    let got = file_count(&mut b_client).await;
    assert!(got < FILES, "B was level before join returned");
    drop(b_client);
    drop(b);
    let b = start_with(b_home.path(), &small).await;
    let mut b_client = b.client().await;
    wait_within(Duration::from_secs(120), "B lists every File", async || {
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

/// A Device with a Library of three Files.
async fn first_device_with_files(home: &Path, watched: &Path) -> RunningAgent {
    let a = first_device(home).await;
    let mut client = a.client().await;
    client.add(watched).await.unwrap();
    wait_until("A records its Files", async || {
        file_count(&mut client).await == 3
    })
    .await;
    a
}

/// Two clients may wait on one join, but either one cancelling drops the
/// request for both, as there is one request (ADR 0026, point 10).
#[tokio::test]
async fn one_of_two_clients_waiting_on_a_join_cancelling_drops_it_for_both() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b.client().await.join(&ticket).await.unwrap().code;

    let (mut first, mut second) = (b.client().await, b.client().await);
    let join_finish = fridrive_protocol::method::JOIN_FINISH;
    let one = first
        .start(join_finish, serde_json::Value::Null)
        .await
        .unwrap();
    let two = second
        .start(join_finish, serde_json::Value::Null)
        .await
        .unwrap();
    assert!(first.cancel(&one).await.unwrap());
    for (client, operation) in [(&mut first, &one), (&mut second, &two)] {
        let ended = client.wait::<serde_json::Value>(operation, |_, _, _| {});
        let error = rpc_error(ended.await.unwrap_err());
        assert_eq!(error.reason(), Reason::Cancelled, "{}", error.message);
    }
    // Approving it now lets no one in.
    assert!(a_client.approve(&code, None).await.is_err());
    assert_eq!(a_client.status().await.unwrap().devices, 1);
    assert_eq!(
        b.client().await.status().await.unwrap().health,
        Health::NoLibrary
    );
}

/// A `join_finish` cancelled straight after `start` stops, even before
/// the call itself runs: `start` replies only once it follows the request
/// to join (#195).
#[tokio::test]
async fn a_join_finish_cancelled_before_it_runs_still_drops_the_request() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hold = tempfile::tempdir().unwrap();
    let held = hold.path().join("join-finish");
    let a = first_device(a_home.path()).await;
    let b = start_with(
        b_home.path(),
        &[(
            "FRIDRIVE_TEST_JOIN_FINISH_WAIT_FILE",
            held.to_str().unwrap(),
        )],
    )
    .await;
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;

    std::fs::write(&held, b"").unwrap();
    let operation = b_client
        .start(
            fridrive_protocol::method::JOIN_FINISH,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
    assert!(b_client.cancel(&operation).await.unwrap());
    std::fs::remove_file(&held).unwrap();
    let ended = b_client.wait::<serde_json::Value>(&operation, |_, _, _| {});
    let error = rpc_error(ended.await.unwrap_err());
    assert_eq!(error.reason(), Reason::Cancelled, "{}", error.message);
    assert!(a_client.approve(&code, None).await.is_err());
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);
}

/// A `join_finish` whose cancel was answered `true` ends cancelled even
/// when a new `join` replaced its request before the call ran: it does
/// not follow the new request, which stays out (#195).
#[tokio::test]
async fn a_join_finish_cancelled_then_replaced_ends_cancelled_and_leaves_the_new_request() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hold = tempfile::tempdir().unwrap();
    let held = hold.path().join("join-finish");
    let a = first_device(a_home.path()).await;
    let b = start_with(
        b_home.path(),
        &[(
            "FRIDRIVE_TEST_JOIN_FINISH_WAIT_FILE",
            held.to_str().unwrap(),
        )],
    )
    .await;
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    b_client.join(&ticket).await.unwrap();

    std::fs::write(&held, b"").unwrap();
    let operation = b_client
        .start(
            fridrive_protocol::method::JOIN_FINISH,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
    assert!(b_client.cancel(&operation).await.unwrap());
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b.client().await.join(&ticket).await.unwrap().code;
    std::fs::remove_file(&held).unwrap();

    let ended = b_client.wait::<serde_json::Value>(&operation, |_, _, _| {});
    let ended = tokio::time::timeout(Duration::from_secs(10), ended).await;
    let error = rpc_error(ended.expect("it followed the new request").unwrap_err());
    assert_eq!(error.reason(), Reason::Cancelled, "{}", error.message);
    let status = b_client.status().await.unwrap();
    assert!(
        (status.joins_out.iter()).any(|j| j.state == JoinState::Waiting && j.code == code),
        "{:?}",
        status.joins_out
    );
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    assert_eq!(a_client.status().await.unwrap().devices, 2);
}

/// A `start join_finish` while a `join` is under way is answered at once,
/// and its connection reads on: a cancel meanwhile says it will not stop,
/// and once the request is out the operation follows it (#195).
#[tokio::test]
async fn a_join_finish_started_while_a_join_is_under_way_holds_up_nothing() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hold = tempfile::tempdir().unwrap();
    let held = hold.path().join("join");
    let a = first_device(a_home.path()).await;
    let b = start_with(
        b_home.path(),
        &[("FRIDRIVE_TEST_JOIN_WAIT_FILE", held.to_str().unwrap())],
    )
    .await;
    let mut a_client = a.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;

    std::fs::write(&held, b"").unwrap();
    let mut joining = b.client().await;
    let join = tokio::spawn(async move { joining.join(&ticket).await.unwrap().code });
    let waiting = hold.path().join("join.waiting");
    wait_until("the join is under way", async || waiting.exists()).await;

    let mut b_client = b.client().await;
    b_client.set_timeout(Duration::from_secs(5));
    let operation = b_client
        .start(
            fridrive_protocol::method::JOIN_FINISH,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
    assert!(!b_client.cancel(&operation).await.unwrap());
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);
    std::fs::remove_file(&held).unwrap();

    let code = join.await.unwrap();
    a_client.approve(&code, None).await.unwrap();
    let ended = b_client.wait::<serde_json::Value>(&operation, |_, _, _| {});
    ended.await.unwrap();
    assert_eq!(a_client.status().await.unwrap().devices, 2);
}

/// A `join` refused before it asks anything leaves the outcome of the
/// request before it listed, and `join_finish` still says how it ended.
#[tokio::test]
async fn a_join_refused_before_asking_keeps_the_last_outcome() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    b_client.join(&ticket).await.unwrap();
    let asking = a_client.status().await.unwrap().joins_asked;
    a_client.refuse(&asking[0].device).await.unwrap();
    wait_until("B hears it was refused", async || {
        let status = b_client.status().await.unwrap();
        status
            .joins_out
            .iter()
            .any(|j| j.state == JoinState::Refused)
    })
    .await;

    // A ticket that cannot be read is refused before anything is asked.
    assert!(b_client.join("not a ticket").await.is_err());
    let status = b_client.status().await.unwrap();
    assert_eq!(status.joins_out.len(), 1, "{:?}", status.joins_out);
    assert_eq!(status.joins_out[0].state, JoinState::Refused);
    let error = rpc_error(b_client.join_finish().await.unwrap_err());
    assert_eq!(error.reason(), Reason::JoinRefused, "{}", error.message);
}

#[tokio::test]
async fn a_join_cancelled_while_it_waits_for_approval_drops_the_request_and_makes_nothing() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let mut a_client = a.client().await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    b_client.join(&ticket).await.unwrap();

    // B waits for A's approval as an operation, and cancels it.
    let operation = b_client
        .start(
            fridrive_protocol::method::JOIN_FINISH,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
    assert!(b_client.cancel(&operation).await.unwrap());
    let (err, _) = rpc_code(
        b_client
            .wait::<serde_json::Value>(&operation, |_, _, _| {})
            .await
            .unwrap_err(),
    );
    assert_eq!(err, RpcError::CANCELLED);

    // Nothing is made on B, its request ended as cancelled, and A soon
    // no longer lists it.
    let status = b_client.status().await.unwrap();
    assert_eq!(status.health, Health::NoLibrary);
    let [cancelled] = &status.joins_out[..] else {
        panic!("{:?}", status.joins_out)
    };
    assert_eq!(cancelled.state, JoinState::Refused);
    let error = cancelled.error.clone().unwrap();
    assert_eq!(error.reason(), Reason::Cancelled, "{}", error.message);
    assert_eq!(a_client.status().await.unwrap().devices, 1);
    let error = rpc_error(b_client.join_finish().await.unwrap_err());
    assert_eq!(error.reason(), Reason::Cancelled, "{}", error.message);
    wait_within(
        Duration::from_secs(10),
        "A no longer lists B's request",
        async || a_client.status().await.unwrap().joins_asked.is_empty(),
    )
    .await;

    // Asked again, it joins; only the new request is listed.
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    let status = b_client.status().await.unwrap();
    let [asked] = &status.joins_out[..] else {
        panic!("{:?}", status.joins_out)
    };
    assert_eq!(
        (asked.state, asked.code.as_str()),
        (JoinState::Waiting, code.as_str())
    );
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    assert_eq!(b_client.status().await.unwrap().health, Health::Ok);
}

#[tokio::test]
async fn a_join_cut_short_leaves_no_device_approved_and_can_be_tried_again() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device_with_files(a_home.path(), &watched).await;
    let mut a_client = a.client().await;

    // B's Link is lost once it has made its Library, before it says so.
    let b = start_with(b_home.path(), &[("FRIDRIVE_TEST_JOIN_CUT", "before_ok")]).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    let (err, why) = rpc_code(a_client.approve(&code, None).await.unwrap_err());
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert!(why.contains("before it was approved"), "{why}");
    // No Device approved that holds nothing, for A to sync with in vain.
    let status = a_client.status().await.unwrap();
    assert_eq!(status.devices, 1, "{status:?}");
    // B learns it was not approved, and puts its Library aside.
    let (err, why) = rpc_code(b_client.join_finish().await.unwrap_err());
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert!(why.contains("did not approve"), "{why}");
    assert_eq!(b_client.status().await.unwrap().health, Health::NoLibrary);
    drop(b_client);
    drop(b);

    // Tried again with a new invite, B joins and takes every File.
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

#[tokio::test]
async fn a_device_never_told_it_was_approved_learns_it_by_syncing() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device_with_files(a_home.path(), &watched).await;
    let mut a_client = a.client().await;

    // B never hears that it was approved.
    let b = start_with(b_home.path(), &[("FRIDRIVE_TEST_JOIN_CUT", "lose_in")]).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    assert_eq!(b_client.status().await.unwrap().health, Health::Ok);
    wait_until("B lists every File", async || {
        file_count(&mut b_client).await == 3
    })
    .await;
    assert_eq!(a_client.status().await.unwrap().devices, 2);
    assert_eq!(b_client.status().await.unwrap().devices, 2);
}

#[tokio::test]
async fn a_device_that_cannot_learn_whether_it_was_approved_keeps_its_library() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device_with_files(a_home.path(), &watched).await;
    let mut a_client = a.client().await;

    // B never hears it was approved, and then cannot reach A to ask.
    let cut = b_home.path().join("no-links");
    let b = start_with(
        b_home.path(),
        &[
            ("FRIDRIVE_TEST_JOIN_CUT", "lose_in"),
            ("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap()),
            ("FRIDRIVE_TEST_HAND_OVER_MS", "2000"),
            ("FRIDRIVE_SYNC_MS", "500"),
        ],
    )
    .await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    std::fs::write(&cut, b"").unwrap();
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    // Kept, as A may well have approved it, which it did.
    assert_eq!(b_client.status().await.unwrap().health, Health::Ok);
    assert_eq!(file_count(&mut b_client).await, 0);

    // Once A can be reached, B takes the Library.
    std::fs::remove_file(&cut).unwrap();
    wait_within(Duration::from_secs(90), "B lists every File", async || {
        file_count(&mut b_client).await == 3
    })
    .await;
    assert_eq!(a_client.status().await.unwrap().devices, 2);
}

/// B, asking A through `a_client` to join, never learns whether it was
/// approved: its Link is cut once it holds the Library key, and `cut`, in
/// its home, keeps it from reaching A to ask. `before_ok` keeps A from
/// recording the approval; `lose_in` only loses the word that it did. B
/// keeps the Library it made, and returns with its Device's key.
async fn never_told(
    a_client: &mut Client,
    b_home: &Path,
    how: &str,
    env: &[(&str, &str)],
) -> (RunningAgent, String) {
    let cut = b_home.join("no-links");
    let mut all = vec![
        ("FRIDRIVE_TEST_JOIN_CUT", how),
        ("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap()),
        ("FRIDRIVE_TEST_HAND_OVER_MS", "2000"),
    ];
    all.extend_from_slice(env);
    let b = start_with(b_home, &all).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    std::fs::write(&cut, b"").unwrap();
    let approved = a_client.approve(&code, None).await;
    assert_eq!(approved.is_ok(), how == "lose_in", "{approved:?}");
    b_client.join_finish().await.unwrap();
    assert_eq!(b_client.status().await.unwrap().health, Health::Ok);
    assert_eq!(b_client.status().await.unwrap().devices, 1);
    (b, device_of(b_home))
}

fn device_of(home: &Path) -> String {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    let key = iroh::SecretKey::from_bytes(&key.try_into().unwrap()).public();
    data_encoding::HEXLOWER.encode(key.as_bytes())
}

/// The Libraries put aside in `home`, each by its Device's key.
fn put_aside(home: &Path) -> Vec<String> {
    match std::fs::read_dir(home.join("replaced")) {
        Ok(dir) => dir
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// B, still running or started again when `b` is `None`, joins A again
/// with a new invite, in place of `old`, naming it as told, and takes every
/// File; returns the Device A says was replaced.
async fn join_again(
    a_client: &mut Client,
    b: Option<RunningAgent>,
    b_home: &Path,
    old: &str,
) -> (RunningAgent, Option<String>) {
    std::fs::remove_file(b_home.join("no-links")).unwrap();
    let b = match b {
        Some(b) => b,
        None => start(b_home).await,
    };
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = b_client.join(&ticket).await.unwrap();
    assert_eq!(asked.replaces.as_deref(), Some(old));
    let approved = a_client
        .approve(&asked.code, Some(&old[..8]))
        .await
        .unwrap();
    b_client.join_finish().await.unwrap();
    wait_until("B lists every File", async || {
        file_count(&mut b_client).await == 3
    })
    .await;
    assert_eq!(a_client.status().await.unwrap().devices, 2);
    assert_eq!(b_client.status().await.unwrap().devices, 2);
    // The old Library is kept, put aside whole.
    let aside = put_aside(b_home);
    assert!(
        aside.len() == 1 && aside[0].starts_with(&format!("{old}-")),
        "{aside:?}"
    );
    let kept = b_home.join("replaced").join(&aside[0]);
    assert!(kept.join("library.sqlite").exists() && kept.join("keys/device.key").exists());
    // Approved now, B's Library is no longer replaced by joining.
    let ticket = a_client.invite().await.unwrap().ticket;
    let (err, _) = rpc_code(b_client.join(&ticket).await.unwrap_err());
    assert_eq!(err, RpcError::LIBRARY_EXISTS);
    (b, approved.replaced)
}

#[tokio::test]
async fn a_device_whose_approval_was_never_recorded_can_join_again() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device_with_files(a_home.path(), &watched).await;
    let mut a_client = a.client().await;

    // A never records B's approval, as when it stopped just then.
    let (b, old) = never_told(&mut a_client, b_home.path(), "before_ok", &[]).await;
    assert_eq!(a_client.status().await.unwrap().devices, 1);
    drop(b);

    // Joining again puts that Library aside; A removes the old Device,
    // which it never knew, so no approval of it arriving later lets it in.
    let (_b, replaced) = join_again(&mut a_client, None, b_home.path(), &old).await;
    assert_eq!(replaced, Some(old));
    // The old Device had no name given, so the new one is given none.
    let devices = a_client.devices().await.unwrap().devices;
    assert!(devices.iter().all(|d| !d.name_given), "{devices:?}");
}

#[tokio::test]
async fn a_device_approved_but_never_told_joins_again_in_its_own_place() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device_with_files(a_home.path(), &watched).await;
    let mut a_client = a.client().await;

    // A records B's approval, and B never hears it. It syncs only when its
    // Catalog changes, so it does not learn so before it joins again.
    let slow = [("FRIDRIVE_SYNC_MS", "3600000")];
    let (b, old) = never_told(&mut a_client, b_home.path(), "lose_in", &slow).await;
    assert_eq!(a_client.status().await.unwrap().devices, 2);

    // Joining again removes the old Device from A, leaving none behind.
    let (_b, replaced) = join_again(&mut a_client, Some(b), b_home.path(), &old).await;
    assert_eq!(replaced, Some(old));
}

#[tokio::test]
async fn a_device_told_it_was_approved_keeps_its_library_while_catching_up() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device_with_files(a_home.path(), &watched).await;
    let mut a_client = a.client().await;

    // B hears it was approved, then cannot reach A to take the Library.
    let cut = b_home.path().join("no-links");
    let env = [("FRIDRIVE_TEST_NO_LINKS_FILE", cut.to_str().unwrap())];
    let b = start_with(b_home.path(), &env).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    std::fs::write(&cut, b"").unwrap();
    a_client.approve(&code, None).await.unwrap();
    b_client.join_finish().await.unwrap();
    assert_eq!(b_client.status().await.unwrap().devices, 1);

    // Its Library holds no approval of it yet, but is never replaced, even
    // after a restart.
    let ticket = a_client.invite().await.unwrap().ticket;
    let (err, _) = rpc_code(b_client.join(&ticket).await.unwrap_err());
    assert_eq!(err, RpcError::LIBRARY_EXISTS);
    drop(b_client);
    drop(b);
    let b = start_with(b_home.path(), &env).await;
    let mut b_client = b.client().await;
    let (err, _) = rpc_code(b_client.join(&ticket).await.unwrap_err());
    assert_eq!(err, RpcError::LIBRARY_EXISTS);
    assert!(put_aside(b_home.path()).is_empty());
}

#[tokio::test]
async fn a_library_approved_while_joining_again_is_kept() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_root, watched) = many_files(3);
    let a = first_device_with_files(a_home.path(), &watched).await;
    let mut a_client = a.client().await;

    // B, approved but never told, syncs only when its Catalog changes.
    let slow = [("FRIDRIVE_SYNC_MS", "3600000")];
    let (b, old) = never_told(&mut a_client, b_home.path(), "lose_in", &slow).await;
    let mut b_client = b.client().await;
    std::fs::remove_file(b_home.path().join("no-links")).unwrap();

    // It asks to join again, then learns it was approved before A lets it.
    let ticket = a_client.invite().await.unwrap().ticket;
    let asked = b_client.join(&ticket).await.unwrap();
    let (_other, more) = many_files(1);
    b_client.add(&more).await.unwrap();
    wait_until("B learns it was approved", async || {
        b_client.status().await.unwrap().devices == 2
    })
    .await;
    assert!(
        a_client
            .approve(&asked.code, Some(&old[..8]))
            .await
            .is_err()
    );
    let (err, why) = rpc_code(b_client.join_finish().await.unwrap_err());
    assert_eq!(err, RpcError::JOIN_FAILED);
    assert!(why.contains("approved in its Library meanwhile"), "{why}");

    // Its Library is kept, and A still counts it.
    assert_eq!(device_of(b_home.path()), old);
    assert!(put_aside(b_home.path()).is_empty());
    assert_eq!(a_client.status().await.unwrap().devices, 2);
}

#[tokio::test]
async fn a_device_catching_up_says_so_while_it_still_lists_a_device_removed_since() {
    const FILES: usize = 500;
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, c_home] = ["a", "b", "c"].map(|name| root.path().join(name));
    let (_files, watched) = many_files(FILES);
    // Small rounds, so a Device joining takes the Catalog over many.
    let small = [
        ("FRIDRIVE_SYNC_BATCH_BYTES", "32000"),
        ("FRIDRIVE_TEST_ROUND_MS", "50"),
    ];
    let a = start_with(&a_home, &small).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    a_client.set_rule(ONE_COPY).await.unwrap();
    let devices = a_client.devices().await.unwrap().devices;
    let a_id = devices.iter().find(|d| d.this).unwrap().device.clone();

    // B joins, then A records many Files and only then removes B, so B's
    // approval comes long before its removal in A's changes.
    let b = start_with(&b_home, &small).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    let b_id = a_client.approve(&code, None).await.unwrap().device;
    b_client.join_finish().await.unwrap();
    wait_until("B holds A's records", async || {
        b_client.status().await.unwrap().devices == 2
    })
    .await;
    drop(b_client);
    drop(b);
    a_client.add(&watched).await.unwrap();
    wait_within(
        Duration::from_secs(120),
        "A records every File",
        async || file_count(&mut a_client).await == FILES,
    )
    .await;
    a_client.remove_device(&b_id).await.unwrap();

    // C joins. Midway it holds B's approval but not yet its removal, and
    // whenever it lists B it says it is catching up with A.
    let c = start_with(&c_home, &small).await;
    let mut c_client = c.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = c_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code, None).await.unwrap();
    c_client.join_finish().await.unwrap();
    // Followed throughout, as a client would, so no event waits unread:
    // the Rule once told caught up, or read again after events were
    // dropped, as `Event::Missed` asks.
    let mut c_events = c.client().await;
    c_events.subscribe().await.unwrap();
    let told = tokio::spawn(async move {
        loop {
            match c_events.next_event().await.unwrap() {
                Event::RuleChanged {
                    rule,
                    rule_catching_up: false,
                    ..
                } => return rule,
                Event::Missed => {
                    let status = c_events.status().await.unwrap();
                    if !status.rule_catching_up {
                        return status.rule;
                    }
                }
                _ => {}
            }
        }
    });
    let mut listed_b = false;
    wait_within(Duration::from_secs(120), "C lists every File", async || {
        let status = c_client.status().await.unwrap();
        if status.syncs.iter().any(|s| s.device == b_id) {
            listed_b = true;
            let on_a = status.syncs.iter().find(|s| s.device == a_id).unwrap();
            assert!(on_a.catching_up, "{status:?}");
            // So the Rule it holds may not be the Library's yet.
            assert!(status.rule_catching_up, "{status:?}");
        }
        file_count(&mut c_client).await == FILES
    })
    .await;
    assert!(listed_b, "C never held B's approval without its removal");
    wait_until("C is level with A, and lists only A", async || {
        let status = c_client.status().await.unwrap();
        status.syncs.len() == 1 && !status.syncs[0].catching_up
    })
    .await;
    let status = c_client.status().await.unwrap();
    assert_eq!(status.syncs[0].device, a_id);
    // Caught up, it holds the Library's Rule, and says so, as the event
    // telling it did.
    assert!(!status.rule_catching_up);
    assert_eq!(status.rule, Some(ONE_COPY));
    let told = tokio::time::timeout(Duration::from_secs(20), told).await;
    let told = told.expect("never told the Rule caught up").unwrap();
    assert_eq!(told, Some(ONE_COPY));
}

/// Small rounds, so a Device joining takes a Catalog of hundreds of Files
/// over many of them.
const SMALL: [(&str, &str); 2] = [
    ("FRIDRIVE_SYNC_BATCH_BYTES", "16000"),
    ("FRIDRIVE_TEST_ROUND_MS", "100"),
];

/// A Device with a new Library under `ONE_COPY`, started with `env`,
/// recording `watched`.
async fn first_device_with(home: &Path, env: &[(&str, &str)], watched: &Path) -> RunningAgent {
    let a = start_with(home, env).await;
    let mut client = a.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    client.set_rule(ONE_COPY).await.unwrap();
    client.add(watched).await.unwrap();
    a
}

/// `agent` joins the Library through `by`, and is approved.
async fn join_through(by: &mut Client, agent: &RunningAgent) {
    let mut client = agent.client().await;
    let ticket = by.invite().await.unwrap().ticket;
    let code = client.join(&ticket).await.unwrap().code;
    by.approve(&code, None).await.unwrap();
    client.join_finish().await.unwrap();
}

fn other_of(status: &fridrive_protocol::Status, device: &str) -> fridrive_protocol::SyncStatus {
    let found = status.syncs.iter().find(|s| s.device == device);
    found
        .unwrap_or_else(|| panic!("{device} not listed: {status:?}"))
        .clone()
}

#[tokio::test]
async fn a_device_joining_restarted_midway_holds_off_the_others_until_level_and_all_converge() {
    const FILES: usize = 500;
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, c_home] = ["a", "b", "c"].map(|name| root.path().join(name));
    let (_a_files, a_watched) = many_files(FILES);
    let (_b_files, b_watched) = many_files(20);
    let a = first_device_with(&a_home, &SMALL, &a_watched).await;
    let mut a_client = a.client().await;
    wait_within(
        Duration::from_secs(120),
        "A records every File",
        async || file_count(&mut a_client).await == FILES,
    )
    .await;
    let a_id = a_client.devices().await.unwrap().devices[0].device.clone();
    let b = start_with(&b_home, &SMALL).await;
    join_through(&mut a_client, &b).await;
    let mut b_client = b.client().await;
    wait_within(Duration::from_secs(120), "B lists A's Files", async || {
        file_count(&mut b_client).await == FILES
    })
    .await;

    // C joins through A; stopped midway, it still says so once started
    // again, before any sync.
    let c = start_with(&c_home, &SMALL).await;
    join_through(&mut a_client, &c).await;
    let mut c_client = c.client().await;
    assert!(other_of(&c_client.status().await.unwrap(), &a_id).catching_up);
    assert!(
        file_count(&mut c_client).await < FILES,
        "C was level at once"
    );
    drop(c_client);
    drop(c);
    let c = start_with(&c_home, &SMALL).await;
    let mut c_client = c.client().await;
    assert!(other_of(&c_client.status().await.unwrap(), &a_id).catching_up);

    // Meanwhile B records Files of its own. Each Device ends up holding
    // every File and every Vault, and C no longer catching up.
    b_client.add(&b_watched).await.unwrap();
    wait_within(Duration::from_secs(120), "C lists every File", async || {
        file_count(&mut c_client).await == FILES + 20
    })
    .await;
    wait_within(Duration::from_secs(60), "C is level with A", async || {
        !other_of(&c_client.status().await.unwrap(), &a_id).catching_up
    })
    .await;
    for client in [&mut a_client, &mut b_client, &mut c_client] {
        wait_within(
            Duration::from_secs(60),
            "every Vault is known",
            async || client.status().await.unwrap().stores.len() == 3,
        )
        .await;
    }
    assert_eq!(file_count(&mut a_client).await, FILES + 20);
}

#[tokio::test]
async fn a_device_joined_through_one_gone_stops_holding_off_the_others_in_the_end() {
    const FILES: usize = 500;
    let root = tempfile::tempdir().unwrap();
    let [a_home, c_home] = ["a", "c"].map(|name| root.path().join(name));
    let (_files, watched) = many_files(FILES);
    let a = first_device_with(&a_home, &SMALL, &watched).await;
    let mut a_client = a.client().await;
    wait_within(
        Duration::from_secs(120),
        "A records every File",
        async || file_count(&mut a_client).await == FILES,
    )
    .await;
    let a_id = a_client.devices().await.unwrap().devices[0].device.clone();
    let lapse = [SMALL[0], SMALL[1], ("FRIDRIVE_TEST_JOINING_MS", "3000")];
    let c = start_with(&c_home, &lapse).await;
    join_through(&mut a_client, &c).await;
    // A is gone before C is level.
    drop(a_client);
    drop(a);
    let mut c_client = c.client().await;
    assert!(
        file_count(&mut c_client).await < FILES,
        "C was level at once"
    );
    assert!(other_of(&c_client.status().await.unwrap(), &a_id).catching_up);
    wait_within(Duration::from_secs(30), "C stops holding off", async || {
        !other_of(&c_client.status().await.unwrap(), &a_id).catching_up
    })
    .await;
}

#[tokio::test]
async fn the_approving_device_shows_a_joiner_synced_only_once_both_are_level() {
    const FILES: usize = 500;
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home] = ["a", "b"].map(|name| root.path().join(name));
    let (_files, watched) = many_files(FILES);
    let a = first_device_with(&a_home, &SMALL, &watched).await;
    let mut a_client = a.client().await;
    wait_within(
        Duration::from_secs(120),
        "A records every File",
        async || file_count(&mut a_client).await == FILES,
    )
    .await;

    // B joins through A and takes the Catalog over many rounds, each of
    // which A serves. Whenever A shows B synced, B already lists every File.
    let b = start_with(&b_home, &SMALL).await;
    let mut b_client = b.client().await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    let b_id = a_client.approve(&code, None).await.unwrap().device;
    b_client.join_finish().await.unwrap();
    let mut seen_unsynced = false;
    wait_within(Duration::from_secs(120), "A shows B synced", async || {
        let synced = other_of(&a_client.status().await.unwrap(), &b_id)
            .last_sync_ms
            .is_some();
        let listed = file_count(&mut b_client).await;
        seen_unsynced |= !synced && listed < FILES;
        assert!(
            !synced || listed == FILES,
            "A shows B synced at {listed} Files"
        );
        synced
    })
    .await;
    assert!(seen_unsynced, "B was level at once");
}

#[tokio::test]
async fn a_device_restarted_before_one_that_joined_reached_it_is_found_again() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home] = ["a", "b"].map(|name| root.path().join(name));
    let (_files, watched) = many_files(3);
    let often = [("FRIDRIVE_SYNC_MS", "500")];
    let a = start_with(&a_home, &often).await;
    let mut a_client = a.client().await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let b = start_with(&b_home, &often).await;
    join_through(&mut a_client, &b).await;
    let before = address(&a_client.invite().await.unwrap().ticket);

    // A restarts before any sync from B reached it: it does not know
    // where B is, and B knows A only at the address in the ticket.
    // Without address lookup, as on a network without internet, only B
    // can bring them together.
    drop(a_client);
    drop(a);
    let _ = std::fs::remove_file(a_home.join("addresses.json"));
    let a = start_with(&a_home, &often).await;
    let mut a_client = a.client().await;
    // Every address A had, IPv4 and IPv6, is still A's.
    let after = address(&a_client.invite().await.unwrap().ticket);
    assert!(before.addrs.is_subset(&after.addrs), "{before:?} {after:?}");
    a_client.add(&watched).await.unwrap();
    let mut b_client = b.client().await;
    wait_within(Duration::from_secs(30), "B lists A's Files", async || {
        file_count(&mut b_client).await == 3
    })
    .await;
}

/// The keys of the Devices `client`'s Library lists, sorted.
async fn devices_of(client: &mut Client) -> Vec<String> {
    let mut devices: Vec<String> = (client.devices().await.unwrap().devices.into_iter())
        .map(|d| d.device)
        .collect();
    devices.sort();
    devices
}

#[tokio::test]
async fn a_device_rejoining_through_one_that_never_heard_of_its_approval_leaves_no_ghost() {
    let root = tempfile::tempdir().unwrap();
    let [a_home, b_home, c_home] = ["a", "b", "c"].map(|name| root.path().join(name));
    let (_files, watched) = many_files(3);
    // A and C sync only when their Catalogs change, and reach no other
    // Device while their `no-links` file exists.
    let (a_cut, c_cut) = (a_home.join("no-links"), c_home.join("no-links"));
    let env = |cut: &Path| {
        [
            ("FRIDRIVE_SYNC_MS", "3600000".to_owned()),
            (
                "FRIDRIVE_TEST_NO_LINKS_FILE",
                cut.to_str().unwrap().to_owned(),
            ),
        ]
    };
    let (a_env, c_env) = (env(&a_cut), env(&c_cut));
    let a_env = a_env.each_ref().map(|(k, v)| (*k, v.as_str()));
    let c_env = c_env.each_ref().map(|(k, v)| (*k, v.as_str()));
    let a = first_device_with(&a_home, &a_env, &watched).await;
    let mut a_client = a.client().await;
    let c = start_with(&c_home, &c_env).await;
    join_through(&mut a_client, &c).await;
    let mut c_client = c.client().await;
    wait_until("C lists every File", async || {
        file_count(&mut c_client).await == 3
    })
    .await;
    let (a_id, c_id) = (device_of(&a_home), device_of(&c_home));
    wait_until("A and C list each other", async || {
        devices_of(&mut a_client).await.len() == 2 && devices_of(&mut c_client).await.len() == 2
    })
    .await;

    // A records B's approval; neither B nor C hears it.
    std::fs::write(&a_cut, b"").unwrap();
    std::fs::write(&c_cut, b"").unwrap();
    let slow = [("FRIDRIVE_SYNC_MS", "3600000")];
    let (b, old) = never_told(&mut a_client, &b_home, "lose_in", &slow).await;
    assert!(devices_of(&mut a_client).await.contains(&old));
    assert!(!devices_of(&mut c_client).await.contains(&old));

    // B joins again through C, in place of the old Device C never knew.
    std::fs::remove_file(b_home.join("no-links")).unwrap();
    let mut b_client = b.client().await;
    let ticket = c_client.invite().await.unwrap().ticket;
    let asked = b_client.join(&ticket).await.unwrap();
    assert_eq!(asked.replaces.as_deref(), Some(old.as_str()));
    // C removes it, so the user must name it, though C never listed it.
    let (_, why) = rpc_code(c_client.approve(&asked.code, None).await.unwrap_err());
    assert!(
        why.contains("not listed here") && why.contains("naming that Device"),
        "{why}"
    );
    let approved = c_client
        .approve(&asked.code, Some(&old[..8]))
        .await
        .unwrap();
    assert_eq!(approved.replaced.as_deref(), Some(old.as_str()));
    b_client.join_finish().await.unwrap();
    let new = device_of(&b_home);

    // Once A and C sync, A's approval of the old Device leaves it no
    // Device either lists.
    std::fs::remove_file(&a_cut).unwrap();
    std::fs::remove_file(&c_cut).unwrap();
    let (_more, more) = many_files(1);
    c_client.add(&more).await.unwrap();
    let mut want = vec![a_id, c_id, new];
    want.sort();
    wait_until("A and C list the same three Devices", async || {
        devices_of(&mut a_client).await == want && devices_of(&mut c_client).await == want
    })
    .await;
}

#[tokio::test]
async fn a_device_claiming_to_replace_itself_is_refused() {
    let a_home = tempfile::tempdir().unwrap();
    let a = first_device(a_home.path()).await;
    let to = address(&a.client().await.invite().await.unwrap().ticket);
    let (_, invite) = read_ticket(&a.client().await.invite().await.unwrap().ticket);

    // A joining Device signs, with its own key, that it replaces itself.
    let secret = [9; 32];
    let me = iroh::SecretKey::from_bytes(&secret);
    let library_key = std::fs::read(a_home.path().join("keys/library.key")).unwrap();
    let library = blake3::derive_key("fridrive 2026 library id", &library_key);
    let own = me.public();
    let signed = [
        b"fridrive replace".as_slice(),
        &library[..16],
        own.as_bytes(),
    ]
    .concat();
    let sig = ed25519_dalek::Signer::sign(&ed25519_dalek::SigningKey::from_bytes(&secret), &signed);
    let hello = [b"rejn".as_slice(), &invite, own.as_bytes(), &sig.to_bytes()].concat();

    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = post_quantum();
    let joiner = Endpoint::builder(Empty)
        .secret_key(me)
        .crypto_provider(Arc::new(provider))
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let answer = tokio::time::timeout(
        Duration::from_secs(10),
        send(&joiner, to, b"fridrive/join/2", &hello),
    )
    .await
    .expect("the request is refused at once, never held for approval");
    assert_eq!(answer, Err(4));
}

/// `join` and `approve` started as operations never stop: `cancel` says
/// `stopping: false`, and the client going away stops neither, so the
/// Device joins all the same (ADR 0026, point 5).
#[tokio::test]
async fn a_started_join_and_approval_go_on_past_a_cancel_and_their_clients_close() {
    let (a_home, b_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = first_device(a_home.path()).await;
    let b = start(b_home.path()).await;
    let ticket = a.client().await.invite().await.unwrap().ticket;

    // Cancelled, then left: the connection closes with the call running.
    async fn cancelled_and_left(agent: &RunningAgent, method: &str, params: serde_json::Value) {
        let mut client = agent.client().await;
        let operation = client.start(method, params).await.unwrap();
        match client.cancel(&operation).await {
            Ok(stopping) => assert!(!stopping, "{method} said it would stop"),
            // It may well be over already.
            Err(e) => assert_eq!(rpc_error(e).reason(), Reason::NoSuchOperation),
        }
    }
    cancelled_and_left(&b, "join", serde_json::json!({"ticket": ticket})).await;
    let mut b_client = b.client().await;
    let mut code = String::new();
    wait_until("B asks to join", async || {
        let status = b_client.status().await.unwrap();
        match &status.joins_out[..] {
            [asked] if asked.state == JoinState::Waiting => {
                code = asked.code.clone();
                true
            }
            _ => false,
        }
    })
    .await;

    cancelled_and_left(&a, "approve", serde_json::json!({"code": code})).await;
    wait_until("B holds the Library", async || {
        b_client.status().await.unwrap().health == Health::Ok
    })
    .await;
    wait_until("A lists B", async || {
        a.client().await.status().await.unwrap().devices == 2
    })
    .await;
}
