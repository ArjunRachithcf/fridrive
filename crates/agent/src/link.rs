//! Links between Devices, over iroh. A Device's iroh key is its Device key,
//! so the Device at the other end of a connection is known from the
//! handshake itself.
//!
//! Every connection, in either direction, must have used the hybrid
//! post-quantum key exchange X25519MLKEM768; any other is closed before a
//! byte is read or written (ADR 0008).
//!
//! Two protocols run over a Link:
//!
//! - `fridrive/join/1`: a Device without a Library asks to join (`join`
//!   and the invite secret from the ticket; a request without an open
//!   invite's secret is refused). Both ends work out a short code from the
//!   connection's keys; the Device asked says when it holds the request
//!   (`w`). Once the user approves that code there, which uses up the
//!   invite, it records the new Device as approved and sends it the Library
//!   root key and its Catalog's changes; the new Device answers `ok` once
//!   it holds the Library. A Device approved that never takes the Library
//!   holds nothing: its random Device key is gone with the request.
//! - `fridrive/ops/1`: an approved Device sends Catalog changes. A Device
//!   not approved in the Library is refused before it sends any.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fridrive_catalog::{Catalog, DeviceId, Devices, Fact, Frontier, OpBatch, Origin};
use iroh::endpoint::{
    AfterHandshakeOutcome, ConnectError, ConnectingError, Connection, EndpointHooks, RecvStream,
    SendStream, presets::Empty,
};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use rustls::NamedGroup;
use rustls::crypto::aws_lc_rs::{self, kx_group};
use tokio::sync::oneshot;

const JOIN_ALPN: &[u8] = b"fridrive/join/1";
const OPS_ALPN: &[u8] = b"fridrive/ops/1";

/// Why a connection was closed, as its close code.
const NOT_POST_QUANTUM: u32 = 1;
const NOT_APPROVED: u32 = 2;
const TOO_MANY_REQUESTS: u32 = 3;
const NO_INVITE: u32 = 4;

/// How long a request to join waits to be approved, and how long an
/// invite stays open.
const JOIN_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long a Device asking to join has to say so, and to take the Library
/// once approved.
const HELLO_WAIT: Duration = Duration::from_secs(10);
const HAND_OVER_WAIT: Duration = Duration::from_secs(60);
/// The most requests to join waiting at once; more are refused, never
/// put in place of one waiting.
const MAX_WAITING: usize = 8;
/// The most join connections served at once, including ones that have not
/// shown an invite yet; more are closed at once.
const MAX_JOIN_CONNECTIONS: usize = 32;
/// The most bytes of Catalog changes one batch may hold.
const MAX_OPS: usize = 1 << 30;

/// Keeps every connection to the hybrid post-quantum key exchange.
#[derive(Debug)]
struct PostQuantumOnly;

impl EndpointHooks for PostQuantumOnly {
    async fn after_handshake<'a>(&'a self, conn: &'a Connection) -> AfterHandshakeOutcome {
        let group = conn
            .handshake_data()
            .and_then(|data| data.downcast::<noq::crypto::rustls::HandshakeData>().ok())
            .and_then(|data| data.negotiated_key_exchange_group);
        match group {
            Some(NamedGroup::X25519MLKEM768) => AfterHandshakeOutcome::Accept,
            _ => AfterHandshakeOutcome::Reject {
                error_code: NOT_POST_QUANTUM.into(),
                reason: b"FriDrive needs the post-quantum key exchange X25519MLKEM768".to_vec(),
            },
        }
    }
}

/// Binds this Device's endpoint. The post-quantum group is offered first,
/// so two FriDrive Devices always agree on it; the classical groups stay
/// in the list only for the relays' and address lookup's own TLS, which
/// carry Device connections without being able to read them.
///
/// `FRIDRIVE_LINKS=direct` keeps to direct addresses: no relay and no
/// address lookup, so nothing is sent to the internet (for tests).
async fn bind(device_key: &[u8; 32], alpns: Vec<Vec<u8>>) -> Result<Endpoint, String> {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![
        kx_group::X25519MLKEM768,
        kx_group::X25519,
        kx_group::SECP256R1,
        kx_group::SECP384R1,
    ];
    let mut builder = Endpoint::builder(Empty)
        .crypto_provider(Arc::new(provider))
        .secret_key(SecretKey::from_bytes(device_key))
        .alpns(alpns)
        .hooks(PostQuantumOnly);
    if std::env::var_os("FRIDRIVE_LINKS").is_some_and(|v| v == "direct") {
        builder = builder.relay_mode(RelayMode::Disabled);
    } else {
        use iroh::address_lookup::{DnsAddressLookup, PkarrPublisher, PkarrResolver};
        builder = builder
            .relay_mode(RelayMode::Default)
            .address_lookup(PkarrPublisher::n0_dns())
            .address_lookup(PkarrResolver::n0_dns())
            .address_lookup(DnsAddressLookup::n0_dns());
    }
    builder
        .bind()
        .await
        .map_err(|e| format!("cannot open a Link: {e}"))
}

async fn connect(endpoint: &Endpoint, to: EndpointAddr, alpn: &[u8]) -> Result<Connection, String> {
    endpoint.connect(to, alpn).await.map_err(|e| match e {
        ConnectError::Connecting {
            source: ConnectingError::LocallyRejected { .. },
            ..
        } => "refused the other Device: it does not use the post-quantum key exchange \
              X25519MLKEM768"
            .to_owned(),
        e => format!("cannot reach the other Device: {e}"),
    })
}

fn device_of(conn: &Connection) -> DeviceId {
    DeviceId(*conn.remote_id().as_bytes())
}

/// The code both ends of a join show, from the connection's own keys: a
/// request made over another connection gets another code.
fn join_code(conn: &Connection) -> Result<String, String> {
    let mut bytes = [0; 8];
    conn.export_keying_material(&mut bytes, b"fridrive join code", b"")
        .map_err(|_| "cannot work out the join code".to_owned())?;
    let n = u64::from_le_bytes(bytes) % 1_000_000;
    Ok(format!("{:03}-{:03}", n / 1000, n % 1000))
}

/// The digits of a code as the user typed it.
fn digits(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

/// A ticket names a Device's key and addresses, and the secret of one
/// invite: `fri` and the base32 of `{"addr": <iroh address>, "invite":
/// <hex>}` as JSON.
fn ticket(addr: &EndpointAddr, invite: &[u8; 16]) -> String {
    let json = serde_json::json!({
        "addr": addr,
        "invite": data_encoding::HEXLOWER.encode(invite),
    });
    let json = serde_json::to_vec(&json).expect("a ticket serialises");
    format!(
        "fri{}",
        data_encoding::BASE32_NOPAD.encode(&json).to_lowercase()
    )
}

fn read_ticket(ticket: &str) -> Result<(EndpointAddr, [u8; 16]), String> {
    let bad = || format!("{ticket:?} is not a ticket from `fri invite`");
    let body = ticket.trim().strip_prefix("fri").ok_or_else(bad)?;
    let json = data_encoding::BASE32_NOPAD
        .decode(body.to_uppercase().as_bytes())
        .map_err(|_| bad())?;
    let mut json: serde_json::Value = serde_json::from_slice(&json).map_err(|_| bad())?;
    let addr = serde_json::from_value(json["addr"].take()).map_err(|_| bad())?;
    let invite = json["invite"].as_str().ok_or_else(bad)?;
    let invite = data_encoding::HEXLOWER
        .decode(invite.as_bytes())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(bad)?;
    Ok((addr, invite))
}

/// An invite `fri invite` opened: a Device that shows its secret may ask
/// to join until `until`, and join once.
struct Invite {
    secret: [u8; 16],
    until: Instant,
}

/// What `Links` and what answers other Devices share.
struct Shared {
    invites: Mutex<Vec<Invite>>,
    waiting: Mutex<Vec<Waiting>>,
    joins: Arc<tokio::sync::Semaphore>,
}

impl Default for Shared {
    fn default() -> Shared {
        Shared {
            invites: Mutex::default(),
            waiting: Mutex::default(),
            joins: Arc::new(tokio::sync::Semaphore::new(MAX_JOIN_CONNECTIONS)),
        }
    }
}

impl Shared {
    /// Whether `secret` is an open invite's.
    fn invited(&self, secret: &[u8; 16]) -> bool {
        let mut invites = self.invites.lock().expect("never poisoned");
        let now = Instant::now();
        invites.retain(|i| i.until > now);
        // Compared in full, whichever byte differs.
        invites
            .iter()
            .any(|i| i.secret.iter().zip(secret).fold(0, |d, (a, b)| d | (a ^ b)) == 0)
    }

    /// Uses up `secret`'s invite; returns whether it was still open.
    fn use_invite(&self, secret: &[u8; 16]) -> bool {
        let mut invites = self.invites.lock().expect("never poisoned");
        let now = Instant::now();
        let open = invites.iter().any(|i| i.until > now && i.secret == *secret);
        invites.retain(|i| i.until > now && i.secret != *secret);
        open
    }
}

/// A request to join, waiting for the user to approve its code.
struct Waiting {
    id: u64,
    code: String,
    device: DeviceId,
    /// The secret of the invite it came with.
    invite: [u8; 16],
    /// Takes where to say whether the new Device got the Library.
    approve: oneshot::Sender<oneshot::Sender<Result<(), String>>>,
}

/// This Device's Links, while it has a Library.
#[derive(Clone)]
pub struct Links {
    endpoint: Endpoint,
    shared: Arc<Shared>,
}

impl Links {
    /// Binds this Device's endpoint and answers other Devices.
    pub async fn start(
        device_key: &[u8; 32],
        library_key: [u8; 32],
        catalog: Arc<Catalog>,
    ) -> Result<Links, String> {
        let endpoint = bind(device_key, vec![JOIN_ALPN.to_vec(), OPS_ALPN.to_vec()]).await?;
        let shared: Arc<Shared> = Arc::default();
        let serving = Serving {
            catalog,
            library_key,
            shared: shared.clone(),
        };
        tokio::spawn(serving.run(endpoint.clone()));
        Ok(Links { endpoint, shared })
    }

    /// Opens an invite, for `JOIN_WAIT` or until a Device joins with it,
    /// and returns its ticket. Only a Device showing an open invite's
    /// secret may ask to join. Waits a little for a relay, so a Device on
    /// another network can reach this one.
    pub async fn invite(&self) -> Result<String, String> {
        let mut secret = [0; 16];
        getrandom::fill(&mut secret).map_err(|e| format!("no randomness available: {e}"))?;
        self.shared
            .invites
            .lock()
            .expect("never poisoned")
            .push(Invite {
                secret,
                until: Instant::now() + JOIN_WAIT,
            });
        if std::env::var_os("FRIDRIVE_LINKS").is_none_or(|v| v != "direct") {
            let _ = tokio::time::timeout(Duration::from_secs(5), self.endpoint.online()).await;
        }
        Ok(ticket(&self.endpoint.addr(), &secret))
    }

    /// Lets the Device asking to join with `code` into the Library, once it
    /// holds it. Returns that Device.
    pub async fn approve(&self, code: &str) -> Result<DeviceId, Refusal> {
        let code = digits(code);
        let request = {
            let mut waiting = self.shared.waiting.lock().expect("never poisoned");
            let matching: Vec<usize> = (0..waiting.len())
                .filter(|&i| waiting[i].code == code)
                .collect();
            match matching[..] {
                [] => return Err(Refusal::NotFound),
                [i] => waiting.remove(i),
                _ => {
                    // Never guess between two requests.
                    waiting.retain(|w| w.code != code);
                    return Err(Refusal::Failed(
                        "two Devices asked with this code; ask again from the Device joining"
                            .into(),
                    ));
                }
            }
        };
        // One Device per invite, and only while it is open.
        if !self.shared.use_invite(&request.invite) {
            return Err(Refusal::Failed(
                "the invite this Device asked with has expired or was used; \
                 run `fri invite` again"
                    .into(),
            ));
        }
        let (done, outcome) = oneshot::channel();
        let gone = || Refusal::Failed("the Device stopped asking to join".into());
        request.approve.send(done).map_err(|_| gone())?;
        outcome
            .await
            .map_err(|_| gone())?
            .map_err(Refusal::Failed)?;
        Ok(request.device)
    }

    /// Sends `to` every change this Device's Catalog holds. Returns how
    /// many were new there.
    pub async fn push(&self, catalog: &Catalog, to: EndpointAddr) -> Result<u64, String> {
        let conn = connect(&self.endpoint, to, OPS_ALPN).await?;
        let failed = |e: &dyn std::fmt::Display| format!("sending changes failed: {e}");
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| failed(&e))?;
        let ops = catalog
            .ops_after(&Frontier::default())
            .map_err(|e| failed(&e))?;
        send.write_all(&ops.to_bytes())
            .await
            .map_err(|e| failed(&e))?;
        send.finish().map_err(|e| failed(&e))?;
        let mut added = [0; 8];
        recv.read_exact(&mut added).await.map_err(|e| failed(&e))?;
        conn.close(0u32.into(), b"done");
        Ok(u64::from_le_bytes(added))
    }
}

pub enum Refusal {
    NotFound,
    Failed(String),
}

/// What answers other Devices.
#[derive(Clone)]
struct Serving {
    catalog: Arc<Catalog>,
    library_key: [u8; 32],
    shared: Arc<Shared>,
}

impl Serving {
    async fn run(self, endpoint: Endpoint) {
        while let Some(incoming) = endpoint.accept().await {
            let serving = self.clone();
            tokio::spawn(async move {
                // A connection the hook refused never gets here.
                let Ok(conn) = incoming.await else { return };
                let result = match conn.alpn() {
                    JOIN_ALPN => match serving.shared.joins.clone().try_acquire_owned() {
                        Ok(_serving_one) => serving.join(&conn).await,
                        Err(_) => {
                            conn.close(TOO_MANY_REQUESTS.into(), b"too many requests to join");
                            Ok(())
                        }
                    },
                    OPS_ALPN => serving.ops(&conn).await,
                    _ => Ok(()),
                };
                if let Err(e) = result {
                    eprintln!("fridrive-agent: Link with Device {}: {e}", device_of(&conn));
                }
            });
        }
    }

    /// Holds a request to join until the user approves its code, the
    /// joining Device leaves, or `JOIN_WAIT` passes.
    async fn join(&self, conn: &Connection) -> Result<(), String> {
        let device = device_of(conn);
        let hello = async {
            let (send, mut recv) = conn.accept_bi().await.ok()?;
            let mut hello = [0; 20];
            recv.read_exact(&mut hello).await.ok()?;
            let invite: [u8; 16] = hello[4..].try_into().expect("16 bytes");
            (&hello[..4] == b"join").then_some((send, recv, invite))
        };
        let Ok(Some((mut send, mut recv, invite))) = tokio::time::timeout(HELLO_WAIT, hello).await
        else {
            conn.close(0u32.into(), b"not a request to join");
            return Ok(());
        };
        if !self.shared.invited(&invite) {
            conn.close(
                NO_INVITE.into(),
                b"this invite is unknown or expired; run `fri invite` again",
            );
            return Ok(());
        }
        let code = digits(&join_code(conn)?);
        let (approve, approved) = oneshot::channel();
        let id = {
            let mut waiting = self.shared.waiting.lock().expect("never poisoned");
            if waiting.len() >= MAX_WAITING || waiting.iter().any(|w| w.device == device) {
                conn.close(
                    TOO_MANY_REQUESTS.into(),
                    b"too many requests to join are waiting",
                );
                return Ok(());
            }
            let id = waiting.iter().map(|w| w.id + 1).max().unwrap_or(0);
            waiting.push(Waiting {
                id,
                code,
                device,
                invite,
                approve,
            });
            id
        };
        // Tells the joining Device its code can be approved now.
        let done = match send.write_all(b"w").await {
            Err(_) => None,
            Ok(()) => tokio::select! {
                done = approved => done.ok(),
                _ = conn.closed() => None,
                _ = tokio::time::sleep(JOIN_WAIT) => None,
            },
        };
        self.shared
            .waiting
            .lock()
            .expect("never poisoned")
            .retain(|w| w.id != id);
        let Some(done) = done else {
            return Ok(());
        };
        let handed = self.hand_over(device, &mut send, &mut recv).await;
        let _ = done.send(handed.clone());
        handed
    }

    /// Approves `device` and sends it the Library, so the changes it makes
    /// as soon as it holds it are taken in here.
    async fn hand_over(
        &self,
        device: DeviceId,
        send: &mut SendStream,
        recv: &mut RecvStream,
    ) -> Result<(), String> {
        self.catalog
            .record(Origin::User, vec![Fact::DeviceApproved { device }])
            .await
            .map_err(|e| e.to_string())?;
        let handed = async {
            let ops = self
                .catalog
                .ops_after(&Frontier::default())
                .map_err(|e| e.to_string())?;
            let lost = |e: &dyn std::fmt::Display| format!("the joining Device was lost: {e}");
            send.write_all(&self.library_key)
                .await
                .map_err(|e| lost(&e))?;
            send.write_all(&ops.to_bytes())
                .await
                .map_err(|e| lost(&e))?;
            send.finish().map_err(|e| lost(&e))?;
            match tokio::time::timeout(HAND_OVER_WAIT, recv.read_to_end(16)).await {
                Ok(Ok(ack)) if ack == b"ok" => Ok(()),
                Ok(Ok(_)) => Err("the joining Device could not take the Library".to_owned()),
                Ok(Err(e)) => Err(lost(&e)),
                Err(_) => Err("the joining Device did not take the Library in time".to_owned()),
            }
        };
        handed.await.map_err(|e| {
            format!(
                "{e}. It was approved first, so `fri status` counts it, though it may \
                 hold nothing; join again from it"
            )
        })
    }

    /// Takes in the changes an approved Device sends.
    async fn ops(&self, conn: &Connection) -> Result<(), String> {
        let device = device_of(conn);
        let devices = self.catalog.read(Devices).map_err(|e| e.to_string())?;
        if !devices.contains(&device) {
            conn.close(
                NOT_APPROVED.into(),
                b"this Device is not approved in the Library",
            );
            return Ok(());
        }
        let (mut send, mut recv) = conn.accept_bi().await.map_err(|e| e.to_string())?;
        let bytes = recv.read_to_end(MAX_OPS).await.map_err(|e| e.to_string())?;
        let batch = OpBatch::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let report = self.catalog.merge(batch).await.map_err(|e| e.to_string())?;
        send.write_all(&(report.added as u64).to_le_bytes())
            .await
            .map_err(|e| e.to_string())?;
        send.finish().map_err(|e| e.to_string())?;
        // Until the sender has read the answer and closes.
        conn.closed().await;
        Ok(())
    }
}

/// A request to join another Device's Library, made from a Device without
/// one.
pub struct Joining {
    endpoint: Endpoint,
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
    /// The Device asked.
    pub to: EndpointAddr,
    /// The code to approve it with there.
    pub code: String,
}

/// What a Device joining gets once approved.
pub struct Handed {
    pub library_key: [u8; 32],
    pub ops: OpBatch,
    /// The Device that approved it.
    pub by: DeviceId,
}

impl Joining {
    /// Asks the Device that gave `ticket`, as the Device whose key is
    /// `device_key`.
    pub async fn ask(device_key: &[u8; 32], ticket: &str) -> Result<Joining, String> {
        let (to, invite) = read_ticket(ticket)?;
        let endpoint = bind(device_key, Vec::new()).await?;
        let asked = async {
            let conn = connect(&endpoint, to.clone(), JOIN_ALPN).await?;
            let failed = |e: &dyn std::fmt::Display| format!("asking to join failed: {e}");
            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| failed(&e))?;
            let hello = [b"join".as_slice(), &invite].concat();
            send.write_all(&hello).await.map_err(|e| failed(&e))?;
            let code = join_code(&conn)?;
            // Once the other Device holds the request, so the code can be
            // approved as soon as the user sees it.
            let mut heard = [0; 1];
            if recv.read_exact(&mut heard).await.is_err() || heard != *b"w" {
                return Err(match conn.close_reason() {
                    Some(reason) => format!("the other Device refused the request: {reason}"),
                    None => "the other Device did not take the request".to_owned(),
                });
            }
            Ok::<_, String>((conn, send, recv, code))
        }
        .await;
        match asked {
            Ok((conn, send, recv, code)) => Ok(Joining {
                endpoint,
                conn,
                send,
                recv,
                to,
                code,
            }),
            Err(e) => {
                endpoint.close().await;
                Err(e)
            }
        }
    }

    /// Waits for the approval; `take` then makes this Device's Library
    /// from what was handed over, and the other Device is told once it has.
    pub async fn finish<T>(
        mut self,
        take: impl AsyncFnOnce(Handed) -> Result<T, String>,
    ) -> Result<T, String> {
        let result = async {
            let mut library_key = [0; 32];
            if let Err(e) = self.recv.read_exact(&mut library_key).await {
                return Err(match self.conn.close_reason() {
                    Some(reason) => format!("the other Device ended the request: {reason}"),
                    None => format!("the request to join was not approved: {e}"),
                });
            }
            let ops = self
                .recv
                .read_to_end(MAX_OPS)
                .await
                .map_err(|e| format!("receiving the Library failed: {e}"))?;
            let ops = OpBatch::from_bytes(&ops).map_err(|e| e.to_string())?;
            let handed = Handed {
                library_key,
                ops,
                by: device_of(&self.conn),
            };
            let made = take(handed).await?;
            let told = async {
                self.send.write_all(b"ok").await.ok()?;
                self.send.finish().ok()?;
                // The other Device closes once it has read it.
                tokio::time::timeout(Duration::from_secs(10), self.conn.closed())
                    .await
                    .ok()
            };
            told.await;
            Ok(made)
        }
        .await;
        self.endpoint.close().await;
        result
    }
}
