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
//! - `fridrive/join/1`: a Device without a Library asks to join (`join`).
//!   Both ends work out a short code from the connection's keys; the Device
//!   asked says when it holds the request (`w`). Once the user approves
//!   that code there, it sends the Library root key and its Catalog's
//!   changes, and the new Device answers `ok` once it holds the Library.
//! - `fridrive/ops/1`: an approved Device sends Catalog changes. A Device
//!   not approved in the Library is refused before it sends any.

use std::sync::{Arc, Mutex};
use std::time::Duration;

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

/// How long a request to join waits to be approved.
const JOIN_WAIT: Duration = Duration::from_secs(10 * 60);
/// The most requests to join waiting at once; more are refused, never
/// put in place of one waiting.
const MAX_WAITING: usize = 8;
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

/// A ticket names a Device's key and addresses: `fri` and the base32 of
/// its iroh address as JSON.
fn ticket(addr: &EndpointAddr) -> String {
    let json = serde_json::to_vec(addr).expect("an address serialises");
    format!(
        "fri{}",
        data_encoding::BASE32_NOPAD.encode(&json).to_lowercase()
    )
}

fn read_ticket(ticket: &str) -> Result<EndpointAddr, String> {
    let bad = || format!("{ticket:?} is not a ticket from `fri invite`");
    let body = ticket.trim().strip_prefix("fri").ok_or_else(bad)?;
    let json = data_encoding::BASE32_NOPAD
        .decode(body.to_uppercase().as_bytes())
        .map_err(|_| bad())?;
    serde_json::from_slice(&json).map_err(|_| bad())
}

/// A request to join, waiting for the user to approve its code.
struct Waiting {
    id: u64,
    code: String,
    device: DeviceId,
    /// Takes where to say whether the new Device got the Library.
    approve: oneshot::Sender<oneshot::Sender<Result<(), String>>>,
}

/// This Device's Links, while it has a Library.
#[derive(Clone)]
pub struct Links {
    endpoint: Endpoint,
    waiting: Arc<Mutex<Vec<Waiting>>>,
}

impl Links {
    /// Binds this Device's endpoint and answers other Devices.
    pub async fn start(
        device_key: &[u8; 32],
        library_key: [u8; 32],
        catalog: Arc<Catalog>,
    ) -> Result<Links, String> {
        let endpoint = bind(device_key, vec![JOIN_ALPN.to_vec(), OPS_ALPN.to_vec()]).await?;
        let waiting: Arc<Mutex<Vec<Waiting>>> = Arc::default();
        let serving = Serving {
            catalog,
            library_key,
            waiting: waiting.clone(),
        };
        tokio::spawn(serving.run(endpoint.clone()));
        Ok(Links { endpoint, waiting })
    }

    /// How another Device reaches this one; see `ticket`. Waits a little
    /// for a relay, so a Device on another network can reach this one.
    pub async fn ticket(&self) -> String {
        if std::env::var_os("FRIDRIVE_LINKS").is_none_or(|v| v != "direct") {
            let _ = tokio::time::timeout(Duration::from_secs(5), self.endpoint.online()).await;
        }
        ticket(&self.endpoint.addr())
    }

    /// Lets the Device asking to join with `code` into the Library, once it
    /// holds it. Returns that Device.
    pub async fn approve(&self, code: &str) -> Result<DeviceId, Refusal> {
        let code = digits(code);
        let request = {
            let mut waiting = self.waiting.lock().expect("never poisoned");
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
    waiting: Arc<Mutex<Vec<Waiting>>>,
}

impl Serving {
    async fn run(self, endpoint: Endpoint) {
        while let Some(incoming) = endpoint.accept().await {
            let serving = self.clone();
            tokio::spawn(async move {
                // A connection the hook refused never gets here.
                let Ok(conn) = incoming.await else { return };
                let result = match conn.alpn() {
                    JOIN_ALPN => serving.join(&conn).await,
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
        let (mut send, mut recv) = conn.accept_bi().await.map_err(|e| e.to_string())?;
        let mut hello = [0; 4];
        recv.read_exact(&mut hello)
            .await
            .map_err(|e| e.to_string())?;
        if &hello != b"join" {
            return Err("not a request to join".into());
        }
        let code = digits(&join_code(conn)?);
        let (approve, approved) = oneshot::channel();
        let id = {
            let mut waiting = self.waiting.lock().expect("never poisoned");
            if waiting.len() >= MAX_WAITING {
                conn.close(
                    TOO_MANY_REQUESTS.into(),
                    b"too many Devices are asking to join",
                );
                return Ok(());
            }
            let id = waiting.iter().map(|w| w.id + 1).max().unwrap_or(0);
            waiting.push(Waiting {
                id,
                code,
                device,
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
        self.waiting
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

    /// Approves `device` and sends it the Library.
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
        match recv.read_to_end(16).await {
            Ok(ack) if ack == b"ok" => Ok(()),
            Ok(_) => Err("the joining Device could not take the Library".into()),
            Err(e) => Err(lost(&e)),
        }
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
        let to = read_ticket(ticket)?;
        let endpoint = bind(device_key, Vec::new()).await?;
        let asked = async {
            let conn = connect(&endpoint, to.clone(), JOIN_ALPN).await?;
            let failed = |e: &dyn std::fmt::Display| format!("asking to join failed: {e}");
            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| failed(&e))?;
            send.write_all(b"join").await.map_err(|e| failed(&e))?;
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
