//! Links between Devices, over iroh. A Device's iroh key is its Device key,
//! so the Device at the other end of a connection is known from the
//! handshake itself.
//!
//! Every connection, in either direction, must have used the hybrid
//! post-quantum key exchange X25519MLKEM768; any other is closed before a
//! byte is read or written (ADR 0008).
//!
//! These protocols run over a Link:
//!
//! - `fridrive/join/2`: a Device without a Library asks to join (`join`
//!   and the invite secret from the ticket; a request without an open
//!   invite's secret is refused). Both ends work out a short code from the
//!   connection's keys; the Device asked says when it holds the request
//!   (`w`). Once the user approves that code there, which uses up the
//!   invite, it sends the new Device the Library root key, and nothing
//!   more; the new Device makes its Library from it and answers `ok`. Only
//!   then is the new Device recorded as approved, and told so (`in`): a
//!   join cut short before leaves no Device approved that holds nothing,
//!   and can be tried again with a new invite. A new Device that never
//!   hears `in` syncs to learn whether it was approved, and puts its
//!   Library aside if it was not. It takes the Catalog's changes through
//!   `fridrive/sync/1`, whose rounds
//!   are paced and pick up from its Frontier after any cut, however large
//!   the Library. A Device whose Library stopped (ADR 0010) asks with
//!   `rejn` instead, followed by its old key and that key's signature over
//!   the new one for this Library; approving it also removes the old
//!   Device. A recovered Device whose takeover waits for its code (ADR
//!   0023), or whose code was typed back while a Device it took as lost
//!   may still run, or that has no takeover it can read while the Device
//!   asked does not count it approved, asks with `rcvr` instead, followed by that code and a proof,
//!   bound to the connection, that it holds the Library key; that code is
//!   the one approved, and approving it records the Device approved and
//!   tells it so (`in`), handing nothing over.
//! - `fridrive/sync/1`: two approved Devices bring their Catalogs level.
//!   Each sends its address and Frontier, then the changes the other
//!   lacks; the Device asked answers last with how many were new to it,
//!   once it has taken them in, then with the newest of the asker's own
//!   changes it holds, by number and signature (ADR 0027), which a Device
//!   from before that sends not.
//! - `fridrive/get/1`: an approved Device asks for one Version's contents
//!   (its File's id and its own id) and the Device asked sends them from
//!   its Vault. The asker writes them into its own Vault and checks they
//!   make the very Version the Catalog records.
//! - `fridrive/about/1`: an approved Device asks another what it is.
//! - `fridrive/removed/1`: a Device shows one it was in sync with, removed
//!   since, the signed removal, and hears `ok` once it was taken in. Served
//!   apart from syncs, one from each Device at a time and only for a short
//!   while, so a removed Device holds up none.
//!
//! A Device not approved in the Library is refused on any before it
//! sends or is sent anything. A removed one may still sync to hand over
//! its changes, so a removal it made itself reaches the Library, but is
//! sent only the signed removal of it (`Catalog::removal_of`) in place of
//! changes, no address, and of what others changed since nothing but what
//! it hands over itself (`Catalog::frontier_for_removed`). It is then told
//! it was removed (`REMOVED`), in place of the answer, once it ended its
//! side of the stream. That word alone, unsigned, never stops it: `fri
//! status` shows it, and it stops only once its Catalog was shown a signed
//! removal of it (ADR 0010).
//!
//! # Keeping in sync
//!
//! Each other approved Device has its own worker, so one that cannot be
//! reached never holds up the others. It syncs when the Agent starts, after
//! every change to the Catalog, and every `SYNC_EVERY` (to catch a Device
//! that comes back). Every sync tells both ends the other's addresses, and
//! each Device keeps the last ones it heard in `<home>/addresses.json`, so
//! a Device restarted on a new port is found again as soon as it syncs.
//! A Device listens on the same port as before a restart when it can (kept
//! in `<home>/port`), so the others find it where they last heard it even
//! before it syncs, as it must when it never learned where they are.
//! Without address lookup (`FRIDRIVE_LINKS=direct`, or a network without
//! internet) those are the only way to reach a Device; with it, iroh also
//! finds a Device by its key.
//!
//! # Joining
//!
//! A Device that just joined takes the Catalog from the Device it joined
//! through over many rounds, and until it is level it holds the Library as
//! it was some time ago: a Device approved and removed since is listed
//! until the removal arrives. So until its first sync with that Device ends
//! level, it syncs with no other Device, neither asking nor answering, and
//! gives none a Version or a letter (see `mailbox`): any of them may be
//! removed by changes still to come (ADR 0010). `fri status` says it is
//! catching up meanwhile. The mark is kept in `<home>/joining`, so a
//! restart midway goes on holding, and it lapses after `JOINING_FOR`, or
//! once that Device is removed, so a Device joined through one that is
//! gone for good syncs with the others in the end.
//!
//! # Sleep and network changes
//!
//! A Device that sleeps, or is away, fails its syncs until it is back; its
//! worker says so once, keeps trying every `SYNC_EVERY`, and `fri status`
//! shows since when (see `health`). When this Device's own addresses change,
//! as on another Wi-Fi network, it syncs with every other Device at once,
//! which tells them where it is now. When it wakes from sleep (see `wake`),
//! it tells iroh the network may have changed and syncs at once.
//!
//! # When no Link goes through
//!
//! A Device that cannot be reached directly or through a relay is synced
//! with through a Store used as a mailbox (see `mailbox`): `unreached`
//! names the Devices whose last sync this Device asked for failed and with
//! which no sync went through the other way lately either, and
//! `level_with` what one said it holds in the last sync that went through.
//! The workers keep trying the Link meanwhile, so sync goes direct again
//! as soon as one goes through.
//!
//! Tests cannot cut a Link between two Agents on one machine, so while the
//! file `FRIDRIVE_TEST_NO_LINKS_FILE` names exists, this Device reaches no
//! other one (debug builds only).

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, DeviceId, Devices, Fact, FileId, Frontier, Heads, LastSent, MergeReport, OpBatch,
    Origin, Removed, StoreId, VersionId, Versions, View,
};
use fridrive_protocol::Cost;
use fridrive_vault::Vault;
use iroh::Watcher;
use iroh::endpoint::{
    AfterHandshakeOutcome, BindOpts, ConnectError, ConnectingError, Connection, ConnectionError,
    EndpointHooks, RecvStream, SendStream, presets::Empty,
};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use rustls::NamedGroup;
use rustls::crypto::aws_lc_rs::{self, kx_group};
use tokio::sync::{oneshot, watch};

use crate::about::{About, Told};
use crate::doubtful::{Doubtful, HeardOf, TRIES};
use crate::forget::Peers as _;
use crate::health::Health;

const JOIN_ALPN: &[u8] = b"fridrive/join/2";
const SYNC_ALPN: &[u8] = b"fridrive/sync/1";
const GET_ALPN: &[u8] = b"fridrive/get/1";
/// Asks an approved Device what it is (`About`); an Agent from before it
/// refuses the connection, and the Device is shown without.
const ABOUT_ALPN: &[u8] = b"fridrive/about/1";
/// Shows a Device the signed removal of it; an Agent from before it refuses
/// the connection, and learns it as it syncs.
const REMOVED_ALPN: &[u8] = b"fridrive/removed/1";
/// How long at most a Device tries to reach one removed to show it so; that
/// one learns it at its next sync after.
const SHOW_REMOVAL_FOR: Duration = Duration::from_secs(60 * 60);
/// How many Devices may show this one its removal at once: apart from
/// syncs, so a removed one never takes their place.
const MAX_REMOVALS: usize = 4;
/// How many Devices may ask this one what it is at once.
const MAX_ABOUTS: usize = 4;

/// Why a connection was closed, as its close code.
const NOT_POST_QUANTUM: u32 = 1;
const NOT_APPROVED: u32 = 2;
const TOO_MANY_REQUESTS: u32 = 3;
const NO_INVITE: u32 = 4;
const NOT_HELD: u32 = 5;
const TOO_SLOW: u32 = 6;
const REPLACED: u32 = 7;
const REMOVED: u32 = 8;
/// The user turned the request to join away (`Links::refuse`).
const REFUSED: u32 = 9;
/// The request to join was not approved in time, or its invite ran out.
const LAPSED: u32 = 10;

/// How long a request to join waits to be approved, and how long an
/// invite stays open.
const JOIN_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long a Device asking to join has to say so.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// How long an approved Device has to say it holds the Library key, and
/// then waits to hear it is in.
const HAND_OVER_WAIT: Duration = Duration::from_secs(60);
/// The most requests to join waiting at once; more are refused, never
/// put in place of one waiting.
const MAX_WAITING: usize = 8;
/// The most join connections served at once, including ones that have not
/// shown an invite yet; more are closed at once.
const MAX_JOIN_CONNECTIONS: usize = 32;
/// The most bytes of Catalog changes one batch may hold. A batch is
/// buffered whole, so this times `MAX_SYNCS` bounds what syncs take; more
/// changes than fit go over several rounds of one sync.
const MAX_OPS: usize = 256 << 20;
/// The most bytes of changes one sync round sends: a Device catching up,
/// as one that just joined, takes a large Catalog over many rounds, and a
/// Link cut midway loses only the round under way.
const SYNC_BATCH: usize = 4 << 20;
/// The file, in the Agent's home, that marks a Device still taking the
/// Catalog from the Device it joined through: that Device's key, then
/// since when, in milliseconds since the Unix epoch.
pub const JOINING: &str = "joining";
/// The file, in the Agent's home, naming the ports this Device listened on
/// last, which it listens on again after a restart if it can.
const PORT: &str = "port";

/// How long at most a Device that joined holds off the other Devices.
const JOINING_FOR: Duration = Duration::from_secs(60 * 60);

/// Marks the Library in `home` as joined through `by` just now. Written
/// whole and synced to disk before it is put in place, so a power cut
/// never leaves a mark cut short, which would end joining unseen.
pub fn mark_joining(home: &Path, by: DeviceId) -> Result<(), String> {
    let mut mark = by.0.to_vec();
    mark.extend_from_slice(&now_ms().to_le_bytes());
    let path = home.join(JOINING);
    crate::durable::write(&path, &mark).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// A mark `mark_joining` left in `home`, if any.
fn read_joining(home: &Path) -> Option<JoinMark> {
    let file = home.join(JOINING);
    let mark = std::fs::read(&file).ok()?;
    let (by, since) = mark.split_first_chunk::<32>()?;
    Some(JoinMark {
        by: DeviceId(*by),
        since_ms: u64::from_le_bytes(since.try_into().ok()?),
        file,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// What one round sent another Device, asking (`true`) or answering, and
/// since when the sending to it has been noted.
type Sent = ((DeviceId, bool), (Instant, LastSent));

/// This Device joined through `by` at `since_ms`, and has not yet synced
/// level with it.
struct JoinMark {
    by: DeviceId,
    since_ms: u64,
    file: PathBuf,
}

/// The most rounds one sync makes.
const MAX_ROUNDS: usize = 10_000;
/// The most bytes a Device's address or Frontier may take.
const MAX_SMALL: usize = 1 << 20;
/// How often each other Device is synced with when nothing changed.
const SYNC_EVERY: Duration = Duration::from_secs(60);
/// The most Devices heard of that one run of the Agent keeps (ADR 0027).
const MAX_HEARD: usize = 10_000;
/// How long changes another Device took none of are left out of what is
/// sent it, before they go again in case it takes them in by then.
const LEAVE_OUT_FOR: Duration = SYNC_EVERY;
/// How long reaching another Device may take.
const CONNECT_WAIT: Duration = Duration::from_secs(15);
/// How long a sync or download may go without a byte moving, written or
/// read in pieces of `PIECE`, so it measures a stall, not a slow Link.
const STALL_WAIT: Duration = Duration::from_secs(30);
const PIECE: usize = 1 << 16;
/// How long the Device asked has to take in a sync's changes and answer.
const ANSWER_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long a Device that connected has to say what it wants.
const HANDSHAKE_WAIT: Duration = Duration::from_secs(10);
/// The most syncs, and apart from them downloads, served at once, for all
/// Devices together; downloads, which can last long, never take a sync's
/// place.
const MAX_SYNCS: usize = 16;
const MAX_DOWNLOADS: usize = 8;
/// How long this Device's addresses must stay the same after changing
/// before it syncs to tell the other Devices.
const ADDRESSES_SETTLE: Duration = Duration::from_secs(3);
/// How long a Device that was answered has to close the connection.
const CLOSE_WAIT: Duration = Duration::from_secs(10);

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

/// A number set in `var`, above 0, to make syncs smaller or shorter for
/// tests; only in debug builds, which tests use.
pub(crate) fn for_tests(var: &str) -> Option<usize> {
    #[cfg(debug_assertions)]
    return std::env::var(var)
        .ok()
        .and_then(|n| n.parse().ok())
        .filter(|n| *n > 0);
    #[cfg(not(debug_assertions))]
    {
        let _ = var;
        None
    }
}

/// Whether `FRIDRIVE_LINKS=direct` keeps Links to direct addresses.
fn direct() -> bool {
    std::env::var_os("FRIDRIVE_LINKS").is_some_and(|v| v == "direct")
}

/// Binds this Device's endpoint. The post-quantum group is offered first,
/// so two FriDrive Devices always agree on it; the classical groups stay
/// in the list only for the relays' and address lookup's own TLS, which
/// carry Device connections without being able to read them.
///
/// `FRIDRIVE_LINKS=direct` keeps to direct addresses: no relay and no
/// address lookup, so nothing is sent to the internet (for tests).
///
/// With `port_file`, the endpoint listens on the ports it names, IPv4 then
/// IPv6, the ones it had before, if they are still free, and names the
/// ports it got. Other
/// Devices keep where they last heard this one, so after a restart they
/// still find it there even with no address lookup to ask, as on a
/// network without internet, and even if it never learned where they are.
async fn bind(
    device_key: &[u8; 32],
    alpns: Vec<Vec<u8>>,
    port_file: Option<&Path>,
) -> Result<Endpoint, String> {
    let builder = || {
        let mut provider = aws_lc_rs::default_provider();
        provider.kx_groups = vec![
            kx_group::X25519MLKEM768,
            kx_group::X25519,
            kx_group::SECP256R1,
            kx_group::SECP384R1,
        ];
        let builder = Endpoint::builder(Empty)
            .crypto_provider(Arc::new(provider))
            .secret_key(SecretKey::from_bytes(device_key))
            .alpns(alpns.clone())
            .hooks(PostQuantumOnly);
        if direct() {
            return builder.relay_mode(RelayMode::Disabled);
        }
        use iroh::address_lookup::{DnsAddressLookup, PkarrPublisher, PkarrResolver};
        builder
            .relay_mode(RelayMode::Default)
            .address_lookup(PkarrPublisher::n0_dns())
            .address_lookup(PkarrResolver::n0_dns())
            .address_lookup(DnsAddressLookup::n0_dns())
    };
    // The IPv4 port, then the IPv6 one if there was one: iroh binds each
    // to a port of its own.
    let kept = port_file
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|ports| {
            let mut ports = ports.split_whitespace().map(|p| p.parse::<u16>().ok());
            Some((ports.next()??, ports.next().flatten()))
        });
    let mut endpoint = None;
    if let Some((v4, v6)) = kept {
        // IPv6 stays optional, as in iroh's own default: a host may have
        // none.
        let optional = BindOpts::default().set_is_required(false);
        let same_ports = builder()
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::UNSPECIFIED, v4))
            .and_then(|b| {
                b.bind_addr_with_opts((Ipv6Addr::UNSPECIFIED, v6.unwrap_or(0)), optional)
            });
        // Taken meanwhile by another program: any free port does.
        let bound = match same_ports {
            Ok(same_ports) => same_ports.bind().await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match bound {
            Ok(bound) => endpoint = Some(bound),
            Err(e) => eprintln!("fridrive-agent: cannot listen on port {v4} again: {e}"),
        }
    }
    let endpoint = match endpoint {
        Some(endpoint) => endpoint,
        None => (builder().bind().await).map_err(|e| format!("cannot open a Link: {e}"))?,
    };
    let bound = endpoint.bound_sockets();
    let port = |v6: bool| (bound.iter()).find(|s| s.is_ipv6() == v6).map(|s| s.port());
    if let Some((_, Some(was))) = kept
        && port(true) != Some(was)
    {
        eprintln!("fridrive-agent: cannot listen on IPv6 port {was} again");
    }
    if let (Some(file), Some(v4)) = (port_file, port(false))
        && kept != Some((v4, port(true)))
    {
        let ports = match port(true) {
            Some(v6) => format!("{v4} {v6}"),
            None => v4.to_string(),
        };
        if let Err(e) = crate::durable::write(file, ports.as_bytes()) {
            eprintln!(
                "fridrive-agent: cannot keep this Device's ports in {}: {e}",
                file.display()
            );
        }
    }
    Ok(endpoint)
}

async fn connect(endpoint: &Endpoint, to: EndpointAddr, alpn: &[u8]) -> Result<Connection, String> {
    // Only in debug builds, which tests use: a release build has no switch
    // that cuts its Links.
    #[cfg(debug_assertions)]
    if std::env::var_os("FRIDRIVE_TEST_NO_LINKS_FILE").is_some_and(|f| Path::new(&f).exists()) {
        return Err("cannot reach the other Device: Links are cut for a test".to_owned());
    }
    let connecting = tokio::time::timeout(CONNECT_WAIT, endpoint.connect(to, alpn));
    let Ok(connected) = connecting.await else {
        return Err("cannot reach the other Device: it did not answer in time".to_owned());
    };
    connected.map_err(|e| match e {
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

/// What a request to join asks after its invite.
enum Asks {
    /// To join, in place of the Device the claim names, if any.
    Join(Option<[u8; 96]>),
    /// To be approved, as a recovered Device: its takeover's code, the
    /// Stores waiting for it, and `recovered_proof` of both.
    Recovered {
        code: String,
        stores: Vec<StoreId>,
        proof: [u8; 32],
    },
}

/// The most Stores a recovered Device names when it asks to be approved,
/// those waiting and those it reaches: their count is one byte. One with
/// more does not ask.
const MAX_NAMED_STORES: usize = 255;

/// Shows that the Device asking over `conn` with `code`, naming `stores`,
/// holds the Library key `library_key`: bound to the connection, so it
/// cannot be replayed.
fn recovered_proof(
    conn: &Connection,
    library_key: &[u8; 32],
    code: &str,
    stores: &[StoreId],
) -> Result<blake3::Hash, String> {
    let mut bound = [0; 32];
    conn.export_keying_material(&mut bound, b"fridrive recovered device", b"")
        .map_err(|_| "cannot work out the proof of the Library key".to_owned())?;
    let key = blake3::derive_key("fridrive 2026 recovered device", library_key);
    let mut said = [bound.as_slice(), code.as_bytes()].concat();
    said.extend(stores.iter().flat_map(|s| s.0));
    Ok(blake3::keyed_hash(&key, &said))
}

/// The digits of a code as the user typed it.
pub(crate) fn digits(code: &str) -> String {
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
    let bad = || format!("{ticket:?} is not the ticket of an invite");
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

/// What an invite is named by, to anyone: its secret does not follow from it.
fn invite_id(secret: &[u8; 16]) -> String {
    blake3::derive_key("fridrive 2026-12-24 the id of an invite", secret)[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// An invite `fri invite` opened: a Device that shows its secret may ask
/// to join until `until`, and join once. By the clock too, in `until_ms`, as
/// a computer that sleeps stops the time `Instant` counts.
struct Invite {
    secret: [u8; 16],
    until: Instant,
    until_ms: u64,
}

impl Invite {
    /// How long it stays open at `now_ms` by the clock; none once it is not.
    fn left(&self, now_ms: u64) -> Duration {
        let by_clock = Duration::from_millis(self.until_ms.saturating_sub(now_ms));
        (self.until.saturating_duration_since(Instant::now())).min(by_clock)
    }

    fn open(&self) -> bool {
        !self.left(now_ms()).is_zero()
    }
}

/// What `Links` and what answers other Devices share.
struct Shared {
    invites: Mutex<Vec<Invite>>,
    waiting: Mutex<Vec<Waiting>>,
    joins: Arc<tokio::sync::Semaphore>,
    syncs: Arc<tokio::sync::Semaphore>,
    downloads: Arc<tokio::sync::Semaphore>,
    /// The Devices showing this one its removal (`REMOVED_ALPN`).
    removals: Arc<tokio::sync::Semaphore>,
    /// The sync being served to each Device, or the removal it shows: one
    /// each at a time, the newest, since a Device syncs with another one at
    /// a time and so has given up any earlier one (it was cut off, or
    /// restarted).
    syncing: Mutex<HashMap<DeviceId, Connection>>,
    /// Held while this Device syncs with each other one, so it asks one
    /// at a time: a worker woken mid-sync, as by the changes a joining
    /// Device takes in, waits rather than replacing the sync under way.
    asking: Mutex<HashMap<DeviceId, Arc<tokio::sync::Mutex<()>>>>,
    /// The last report of changes not taken in, per Device, so it is told
    /// once rather than at every sync.
    refused: Mutex<HashMap<DeviceId, String>>,
    /// The Devices that last refused this one's sync as `REMOVED` or
    /// `NOT_APPROVED`, and which it said, until a sync with them goes through.
    said_out: Mutex<std::collections::BTreeMap<DeviceId, u32>>,
    /// The Devices that, at the last sync this one asked of them, said it
    /// is not approved in the Library, or was removed from it.
    refused_by: Mutex<std::collections::BTreeSet<DeviceId>>,
    /// When a sync round this Device asked of each other one last went
    /// through, which only an approved Device's does.
    answered: Mutex<HashMap<DeviceId, Instant>>,
    /// The Devices whose last sync asked here failed.
    unreached: Mutex<std::collections::BTreeSet<DeviceId>>,
    /// What each Device said it holds in its last sync with this one that
    /// went through, either way.
    level: Mutex<HashMap<DeviceId, Frontier>>,
    /// When a sync with each Device last went through, either way.
    went_through: Mutex<HashMap<DeviceId, Instant>>,
    /// What each Device said at the last sync round this one asked of it
    /// since the Agent started: its Frontier then, and the newest change
    /// of each Device it held once it took this one's in, if it said
    /// (ADR 0027).
    last_round: Mutex<HashMap<DeviceId, (Frontier, Option<Heads>)>>,
    /// Every Device that asked to sync, or wrote a letter, since the Agent
    /// started, approved or not: kept for this run only, up to
    /// `MAX_HEARD`, and whether more were.
    heard: Mutex<(std::collections::BTreeSet<DeviceId>, bool)>,
    /// What this Device sent each other one in the rounds that went
    /// through, since when, asking (`true`) and answering apart: each is
    /// one round after another, so the other's Frontier at the next round
    /// says what it took of the last.
    sent: Mutex<HashMap<(DeviceId, bool), (Instant, LastSent)>>,
    /// The Device this one joined through, while it takes the Catalog.
    joining: Mutex<Option<JoinMark>>,
    /// Told once joining is over, so every other Device is synced with.
    joined: tokio::sync::Notify,
    /// Woken when `waiting` or `joining` changes, or what a Device told
    /// (`Links::changes`).
    changed: watch::Sender<()>,
    /// Asked of this Device by others (`ABOUT_ALPN`).
    abouts: Arc<tokio::sync::Semaphore>,
}

impl Default for Shared {
    fn default() -> Shared {
        Shared {
            invites: Mutex::default(),
            waiting: Mutex::default(),
            joins: Arc::new(tokio::sync::Semaphore::new(MAX_JOIN_CONNECTIONS)),
            syncs: Arc::new(tokio::sync::Semaphore::new(MAX_SYNCS)),
            downloads: Arc::new(tokio::sync::Semaphore::new(MAX_DOWNLOADS)),
            removals: Arc::new(tokio::sync::Semaphore::new(MAX_REMOVALS)),
            syncing: Mutex::default(),
            asking: Mutex::default(),
            refused: Mutex::default(),
            said_out: Mutex::default(),
            refused_by: Mutex::default(),
            answered: Mutex::default(),
            unreached: Mutex::default(),
            level: Mutex::default(),
            went_through: Mutex::default(),
            last_round: Mutex::default(),
            heard: Mutex::default(),
            sent: Mutex::default(),
            joining: Mutex::default(),
            joined: tokio::sync::Notify::new(),
            changed: watch::Sender::new(()),
            abouts: Arc::new(tokio::sync::Semaphore::new(MAX_ABOUTS)),
        }
    }
}

impl crate::forget::Peers for Links {
    fn last_round(&self, device: DeviceId) -> Option<(Frontier, Option<Heads>)> {
        (self.shared.last_round.lock().expect("never poisoned"))
            .get(&device)
            .cloned()
    }

    fn heard(&self) -> Option<Vec<DeviceId>> {
        let heard = self.shared.heard.lock().expect("never poisoned");
        if heard.1 {
            return None;
        }
        let mut heard: Vec<DeviceId> = heard.0.iter().copied().collect();
        // Every Device heard at an address, since before #171 too: the
        // file is never pruned.
        heard.extend(self.addresses.known.lock().expect("never poisoned").keys());
        Some(heard)
    }
}

/// Marks a sync being served to a Device until dropped, unless a newer
/// one took its place.
struct Syncing<'a>(&'a Shared, DeviceId, usize);

impl Drop for Syncing<'_> {
    fn drop(&mut self) {
        let mut syncing = self.0.syncing.lock().expect("never poisoned");
        if syncing.get(&self.1).map(Connection::stable_id) == Some(self.2) {
            syncing.remove(&self.1);
        }
    }
}

impl Shared {
    /// Whether `secret` is an open invite's.
    fn invited(&self, secret: &[u8; 16]) -> bool {
        let mut invites = self.invites.lock().expect("never poisoned");
        invites.retain(Invite::open);
        // Compared in full, whichever byte differs.
        invites
            .iter()
            .any(|i| i.secret.iter().zip(secret).fold(0, |d, (a, b)| d | (a ^ b)) == 0)
    }

    /// How long `secret`'s invite stays open; none once it is not.
    fn invite_left(&self, secret: &[u8; 16]) -> Duration {
        let invites = self.invites.lock().expect("never poisoned");
        (invites.iter().find(|i| i.secret == *secret)).map_or(Duration::ZERO, |i| i.left(now_ms()))
    }

    /// Uses up `secret`'s invite; returns whether it was still open.
    fn use_invite(&self, secret: &[u8; 16]) -> bool {
        let mut invites = self.invites.lock().expect("never poisoned");
        let open = invites.iter().any(|i| i.open() && i.secret == *secret);
        invites.retain(|i| i.open() && i.secret != *secret);
        open
    }
}

/// A request to join, waiting for the user to approve its code.
struct Waiting {
    /// Drawn at random, so that no other request ever has it.
    id: String,
    code: String,
    device: DeviceId,
    /// The Device it replaces, whose key signed that it does; perhaps not
    /// in the Library here, as one that never learned whether it was
    /// approved, and whose approval this Device may not hold yet.
    replaces: Option<DeviceId>,
    /// For a recovered Device, the Stores waiting for its code: those this
    /// Device reaches it takes over once approved (ADR 0023).
    stores: Vec<StoreId>,
    /// Asked as a recovered Device, to be approved for its takeover.
    recovered: bool,
    /// The secret of the invite it came with.
    invite: [u8; 16],
    /// When it asked, and when it lapses, in milliseconds since the epoch.
    asked_ms: u64,
    until_ms: u64,
    /// Takes what the user decided.
    decided: oneshot::Sender<Decision>,
}

/// What the user decided of a request to join.
enum Decision {
    /// Approved: takes where to say whether the new Device got the Library,
    /// and what removing the Device it replaces cost.
    Approve(oneshot::Sender<Result<Option<Cost>, String>>),
    /// Turned away (`Links::refuse`).
    Refuse,
    /// Approved too late: its invite ran out.
    Lapse,
}

/// A Device asking to join, as `Links::asking_to_join` lists it.
pub struct Asking {
    pub id: String,
    pub device: DeviceId,
    /// The Device it replaces, if any.
    pub replaces: Option<DeviceId>,
    /// The code to approve it with, as shown.
    pub code: String,
    /// A recovered Device asking to be approved for its takeover.
    pub recovered: bool,
    /// For a recovered Device, the Stores waiting for its code.
    pub stores: Vec<StoreId>,
    pub asked_ms: u64,
    pub until_ms: u64,
    /// The invite it came with, by its id.
    pub invite: String,
}

/// How a request to join, or a recovered Device's to be approved, ended
/// without going through, as the Device asking hears it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The Device asked turned it away.
    Refused(String),
    /// It was not approved in time, or its invite ran out.
    Lapsed(String),
    /// Anything else, said in words.
    Failed(String),
}

impl From<String> for Ended {
    fn from(why: String) -> Ended {
        Ended::Failed(why)
    }
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ended::Refused(why) | Ended::Lapsed(why) | Ended::Failed(why) => f.write_str(why),
        }
    }
}

/// How the Device asked ended a request, from how it closed `conn`,
/// with `why` in words.
fn ended(conn: &Connection, why: String) -> Ended {
    match conn.close_reason() {
        Some(ConnectionError::ApplicationClosed(close)) if close.error_code == REFUSED.into() => {
            Ended::Refused(why)
        }
        Some(ConnectionError::ApplicationClosed(close)) if close.error_code == LAPSED.into() => {
            Ended::Lapsed(why)
        }
        _ => Ended::Failed(why),
    }
}

/// A code's six digits as shown, `123-456`.
fn shown_code(digits: &str) -> String {
    match digits.len() {
        6 => format!("{}-{}", &digits[..3], &digits[3..]),
        _ => digits.to_owned(),
    }
}

/// The addresses each other Device was last heard at, kept in a file.
struct Addresses {
    path: PathBuf,
    known: Mutex<HashMap<DeviceId, EndpointAddr>>,
}

impl Addresses {
    /// The addresses kept in `path`; a missing or unreadable file is an
    /// empty book, since every sync fills it again.
    fn open(path: PathBuf) -> Addresses {
        let known: Vec<EndpointAddr> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let known = known
            .into_iter()
            .map(|addr| (DeviceId(*addr.id.as_bytes()), addr))
            .collect();
        Addresses {
            path,
            known: Mutex::new(known),
        }
    }

    /// Whether `device` was ever heard at an address.
    fn knows(&self, device: DeviceId) -> bool {
        self.known
            .lock()
            .expect("never poisoned")
            .contains_key(&device)
    }

    /// How to reach `device`: the addresses last heard, or only its key,
    /// for address lookup to find. Without lookup a Device never heard
    /// from cannot be reached: by its key alone, iroh would try where it
    /// last saw that key, such as the connection the Device asked to join
    /// over, gone once it joined, and wait there in vain.
    fn of(&self, device: DeviceId) -> Result<EndpointAddr, String> {
        if let Some(addr) = self.known.lock().expect("never poisoned").get(&device) {
            return Ok(addr.clone());
        }
        if direct() {
            return Err("cannot reach the other Device: not heard from yet".to_owned());
        }
        let id = iroh::PublicKey::from_bytes(&device.0)
            .map_err(|e| format!("Device {device} has no usable key: {e}"))?;
        Ok(EndpointAddr::new(id))
    }

    /// Keeps `addr` as where `device` is now; any other Device's address is
    /// ignored, so one Device never says where another one is.
    fn learn(&self, device: DeviceId, addr: EndpointAddr) {
        if addr.id.as_bytes() != &device.0 || addr.addrs.is_empty() {
            return;
        }
        let mut known = self.known.lock().expect("never poisoned");
        if known.get(&device) == Some(&addr) {
            return;
        }
        known.insert(device, addr);
        let all: Vec<&EndpointAddr> = known.values().collect();
        let json = serde_json::to_vec(&all).expect("addresses serialise");
        if let Err(e) = crate::durable::write(&self.path, &json) {
            eprintln!(
                "fridrive-agent: cannot keep Devices' addresses in {}: {e}",
                self.path.display()
            );
        }
    }
}

/// This Device's Links, while it has a Library.
#[derive(Clone)]
pub struct Links {
    endpoint: Endpoint,
    shared: Arc<Shared>,
    catalog: Arc<Catalog>,
    addresses: Arc<Addresses>,
    /// What each other Device told of itself.
    told: Arc<Told>,
    /// Where `fri status` learns how syncing with each Device goes.
    health: Arc<Health>,
    /// The most bytes of changes one sync round sends.
    batch_bytes: usize,
    /// Says when the Library closes.
    stop: watch::Receiver<bool>,
}

impl Links {
    /// Binds this Device's endpoint, answers other Devices and keeps this
    /// Catalog in sync with theirs, telling `health` how each sync goes and
    /// syncing again at once when `woke` says the Device woke from sleep,
    /// until `stop` says the Library closes. Addresses are kept in `home`.
    #[allow(clippy::too_many_arguments)] // each is a part of the Library
    pub async fn start(
        home: &Path,
        device_key: &[u8; 32],
        library_key: [u8; 32],
        catalog: Arc<Catalog>,
        vault: Arc<Mutex<Vault>>,
        health: Arc<Health>,
        woke: watch::Receiver<()>,
        stop: watch::Receiver<bool>,
    ) -> Result<Links, String> {
        let alpns = vec![
            JOIN_ALPN.to_vec(),
            SYNC_ALPN.to_vec(),
            GET_ALPN.to_vec(),
            ABOUT_ALPN.to_vec(),
            REMOVED_ALPN.to_vec(),
        ];
        let endpoint = bind(device_key, alpns, Some(&home.join(PORT))).await?;
        let shared: Arc<Shared> = Arc::default();
        *shared.joining.lock().expect("never poisoned") = read_joining(home);
        let addresses = Addresses::open(home.join("addresses.json"));
        let links = Links {
            endpoint: endpoint.clone(),
            shared: shared.clone(),
            catalog: catalog.clone(),
            addresses: Arc::new(addresses),
            told: Arc::new(Told::open(home.join("told.json"))),
            health,
            // `FRIDRIVE_SYNC_BATCH_BYTES` makes it smaller, for tests.
            batch_bytes: for_tests("FRIDRIVE_SYNC_BATCH_BYTES")
                .map_or(SYNC_BATCH, |n| n.min(MAX_OPS)),
            stop,
        };
        let serving = Serving {
            catalog,
            vault,
            library_key,
            shared,
            links: links.clone(),
            home: home.to_owned(),
        };
        tokio::spawn(serving.run(endpoint));
        tokio::spawn(links.clone().keep_in_sync(woke));
        Ok(links)
    }

    fn device(&self) -> DeviceId {
        DeviceId(*self.endpoint.id().as_bytes())
    }

    /// Closes this Device's endpoint, ending every Link, once the Library
    /// said it closes.
    pub async fn close(&self) {
        self.endpoint.close().await;
    }

    /// Wakes a worker for each other approved Device after every change to
    /// the Catalog, every `SYNC_EVERY`, when this Device's addresses change
    /// and when it wakes from sleep, starting one for each Device approved
    /// since.
    async fn keep_in_sync(self, mut woke: watch::Receiver<()>) {
        let every = crate::mover::ms_from_env("FRIDRIVE_SYNC_MS", SYNC_EVERY);
        // Taken before the first read, so no change is missed.
        let mut changes = self.catalog.changes();
        let mut addr = self.endpoint.watch_addr();
        let mut workers: HashMap<DeviceId, tokio::sync::watch::Sender<()>> = HashMap::new();
        let mut stop = self.stop.clone();
        loop {
            match self.catalog.read(Devices) {
                Ok(devices) => {
                    for device in devices {
                        if device == self.device() || workers.contains_key(&device) {
                            continue;
                        }
                        let (wake, woken) = tokio::sync::watch::channel(());
                        tokio::spawn(self.clone().sync_worker(device, woken));
                        workers.insert(device, wake);
                    }
                }
                Err(e) => eprintln!("fridrive-agent: cannot read the Devices to sync with: {e}"),
            }
            for wake in workers.values() {
                wake.send_replace(());
            }
            tokio::select! {
                open = changes.next() => if !open { return },
                _ = stop.changed() => return,
                () = tokio::time::sleep(every) => {}
                () = self.shared.joined.notified() => {}
                moved = addr.updated() => {
                    if moved.is_err() {
                        return;
                    }
                    // Addresses come and go in bursts (a new network, a
                    // relay, a NAT's ports): synced once they settle.
                    loop {
                        tokio::select! {
                            moved = addr.updated() => if moved.is_err() { return },
                            () = tokio::time::sleep(ADDRESSES_SETTLE) => break,
                        }
                    }
                }
                woken = woke.changed() => match woken {
                    Ok(()) => self.endpoint.network_change().await,
                    Err(_) => return,
                },
            }
        }
    }

    /// Syncs with `device` each time it is woken, one sync at a time; a
    /// wake during a sync makes one more. Says when `device` stops or
    /// starts being reached, not at every try. Once `device` is removed,
    /// shows it so, and ends.
    async fn sync_worker(self, device: DeviceId, mut woken: tokio::sync::watch::Receiver<()>) {
        let mut failing = false;
        let mut removed: Option<Instant> = None;
        let mut stop = self.stop.clone();
        loop {
            woken.borrow_and_update();
            if self.current(device) {
                removed = None;
                match self.sync(device).await {
                    Ok(()) if failing => {
                        failing = false;
                        eprintln!("fridrive-agent: in sync with Device {device} again");
                    }
                    Ok(()) => {}
                    Err(e) if !failing => {
                        failing = true;
                        eprintln!("fridrive-agent: cannot sync with Device {device}: {e}");
                    }
                    Err(_) => {}
                }
            }
            // Asked again, as it may have been removed during that sync.
            if !self.current(device) {
                let since = *removed.get_or_insert_with(Instant::now);
                if self.show_removal(device).await.is_ok() || since.elapsed() > SHOW_REMOVAL_FOR {
                    return;
                }
            }
            tokio::select! {
                woke = woken.changed() => if woke.is_err() { return },
                _ = stop.changed() => return,
            }
        }
    }

    /// Shows `device`, removed, the signed removal of it, so it learns it
    /// at once if it runs, even where it cannot reach this one. Ok once it
    /// took it in, or there is none it would count.
    async fn show_removal(&self, device: DeviceId) -> Result<(), String> {
        let removal = (self.catalog.removal_of(device)).map_err(|e| e.to_string())?;
        if removal.0.is_empty() {
            return Ok(());
        }
        let conn = connect(&self.endpoint, self.addresses.of(device)?, REMOVED_ALPN).await?;
        let shown = async {
            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
            write_blob(&mut send, &removal.to_bytes()).await?;
            send.finish().map_err(|e| e.to_string())?;
            match read_paced(&mut recv, 2).await? == b"ok" {
                true => Ok(()),
                false => Err("the other Device answered otherwise".to_owned()),
            }
        }
        .await;
        conn.close(0u32.into(), b"done");
        shown
    }

    /// The Devices that, at their last sync with this one, said it was
    /// removed from the Library. Unsigned, so only shown, never acted on.
    pub fn removed_by(&self) -> Vec<DeviceId> {
        self.said_out(REMOVED)
    }

    /// The Devices of the Library that, at their last sync with this one,
    /// said it is not approved in it. Unsigned, so only shown.
    pub fn not_approved_by(&self) -> Vec<DeviceId> {
        let mut by = self.said_out(NOT_APPROVED);
        by.retain(|d| self.current(*d));
        by
    }

    fn said_out(&self, code: u32) -> Vec<DeviceId> {
        let said_out = self.shared.said_out.lock().expect("never poisoned");
        (said_out.iter().filter(|(_, said)| **said == code))
            .map(|(device, _)| *device)
            .collect()
    }

    /// `device` said it approved this one: what it said before is over.
    pub fn approved_now(&self, device: DeviceId) {
        (self.shared.said_out.lock().expect("never poisoned")).remove(&device);
    }

    /// The Devices whose last sync this Device asked for failed, and with
    /// which no sync went through either way for three times `SYNC_EVERY`
    /// (and at least five seconds):
    /// they cannot be reached directly or through a relay now. A Device
    /// that reaches this one while this one cannot reach it is not
    /// unreached, as its syncs keep both level.
    ///
    /// While this Device joins, only the Device it joins through can be.
    pub fn unreached(&self) -> Vec<DeviceId> {
        let joining = self.joining();
        let every = crate::mover::ms_from_env("FRIDRIVE_SYNC_MS", SYNC_EVERY);
        let fresh = (3 * every).max(Duration::from_secs(5));
        let unreached = self.shared.unreached.lock().expect("never poisoned");
        let went = self.shared.went_through.lock().expect("never poisoned");
        (unreached.iter().copied())
            .filter(|d| went.get(d).is_none_or(|at| at.elapsed() > fresh))
            .filter(|d| joining.is_none_or(|by| by == *d))
            .collect()
    }

    /// What `device` said it holds in its last sync with this Device that
    /// went through, either way, since the Agent started: it holds at least
    /// every change this names.
    pub fn level_with(&self, device: DeviceId) -> Option<Frontier> {
        let level = self.shared.level.lock().expect("never poisoned");
        level.get(&device).cloned()
    }

    /// `device` asked to sync, or wrote a letter, approved or not: it may
    /// hold a change the Catalog lacks (ADR 0027).
    /// Past `MAX_HEARD`, none more is kept, and the Catalog is not shown
    /// whole in this run.
    pub fn heard_from(&self, device: DeviceId) {
        let mut heard = self.shared.heard.lock().expect("never poisoned");
        if heard.0.len() < MAX_HEARD || heard.0.contains(&device) {
            heard.0.insert(device);
        } else {
            heard.1 = true;
        }
    }

    /// Changes came another way, as in a mailbox letter, and were taken
    /// in as `report` says: `status` shows which Devices' changes are held
    /// back (`Health::merged`).
    pub fn merged(&self, report: &MergeReport) {
        self.health.merged(report);
    }

    /// A sync with `device` went through, in which it said it holds `holds`.
    fn went_through(&self, device: DeviceId, holds: Frontier) {
        (self.shared.level.lock().expect("never poisoned")).insert(device, holds);
        let mut went = self.shared.went_through.lock().expect("never poisoned");
        went.insert(device, Instant::now());
    }

    /// Whether `device` is still in the Library: a Device removed is synced
    /// with no more.
    fn current(&self, device: DeviceId) -> bool {
        (self.catalog.read(Devices)).is_ok_and(|current| current.contains(&device))
    }

    /// The Device this one joined through, while it still takes the Catalog
    /// from it: until a sync with it ends level, for at most `JOINING_FOR`,
    /// and while it is in the Library.
    pub fn joining(&self) -> Option<DeviceId> {
        let (by, since_ms) = {
            let joining = self.shared.joining.lock().expect("never poisoned");
            let joining = joining.as_ref()?;
            (joining.by, joining.since_ms)
        };
        let limit = for_tests("FRIDRIVE_TEST_JOINING_MS")
            .map_or(JOINING_FOR, |ms| Duration::from_millis(ms as u64));
        let lapsed = now_ms().saturating_sub(since_ms) > limit.as_millis() as u64;
        if lapsed || !self.current(by) {
            self.joined();
            return None;
        }
        Some(by)
    }

    /// How lately this Device heard of the others. Reads the Catalog, so never
    /// call it while that is held.
    pub(crate) fn heard_of(&self) -> Result<HeardOf, String> {
        // Read first: once level, what is read after is not behind.
        let behind = self.health.never_synced();
        let half = crate::let_go::hold().as_millis() as u64 / 2;
        let devices = self.catalog.read(Devices).map_err(|e| e.to_string())?;
        Ok(HeardOf {
            synced: (devices.iter())
                .filter_map(|&device| Some((device, self.health.device(device).0?)))
                .collect(),
            since_ms: now_ms().saturating_sub(half),
            behind,
            held_back: (devices.into_iter())
                .filter(|&device| self.health.lacks_changes_of(device))
                .collect(),
        })
    }

    /// Whether this Device holds off `device` while it joins through
    /// another.
    fn held_from(&self, device: DeviceId) -> bool {
        self.joining().is_some_and(|by| by != device)
    }

    /// Ends joining, and syncs with every other Device.
    fn joined(&self) {
        let Some(joining) = (self.shared.joining.lock().expect("never poisoned")).take() else {
            return;
        };
        if let Err(e) = std::fs::remove_file(&joining.file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "fridrive-agent: cannot remove {}: {e}",
                joining.file.display()
            );
        }
        self.shared.joined.notify_one();
        self.shared.changed.send_replace(());
    }

    /// Wakes after a Device starts or stops asking to join, joining
    /// through another ends (`joining`), or a Device told something new of
    /// itself (`told`), coalesced.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.shared.changed.subscribe()
    }

    /// The Devices asking to join now, oldest first.
    pub fn asking_to_join(&self) -> Vec<Asking> {
        (self.shared.waiting.lock().expect("never poisoned").iter())
            .map(|w| Asking {
                id: w.id.clone(),
                device: w.device,
                replaces: w.replaces,
                code: shown_code(&w.code),
                recovered: w.recovered,
                stores: w.stores.clone(),
                asked_ms: w.asked_ms,
                until_ms: w.until_ms,
                invite: invite_id(&w.invite),
            })
            .collect()
    }

    /// Turns away the request to join of `device`, by its whole key, and
    /// only `request` if it is given; the Device hears so. Whether it was
    /// asking.
    pub fn refuse(&self, device: &str, request: Option<&str>) -> bool {
        let request = {
            let mut waiting = self.shared.waiting.lock().expect("never poisoned");
            let Some(i) = waiting.iter().position(|w| {
                w.device.to_string() == device && request.is_none_or(|id| w.id == id)
            }) else {
                return false;
            };
            waiting.remove(i)
        };
        self.shared.changed.send_replace(());
        // Gone meanwhile, it was not asking any more.
        request.decided.send(Decision::Refuse).is_ok()
    }

    /// Keeps `to` as where its Device is.
    pub fn learn(&self, to: &EndpointAddr) {
        self.addresses
            .learn(DeviceId(*to.id.as_bytes()), to.clone());
    }

    /// Keeps `to` as where its Device is, and syncs with it.
    pub async fn sync_with(&self, to: EndpointAddr) -> Result<(), String> {
        self.learn(&to);
        self.sync(DeviceId(*to.id.as_bytes())).await
    }

    /// Whether the Device at `to` approved this one, for a Device that
    /// joined without hearing so (`in` was lost): it tries one sync round
    /// at a time, or watches the sync under way, until a round goes
    /// through, which only an approved Device's does, or it is refused as not approved (or removed) twice, a moment
    /// apart, so a refusal that came before the approval was recorded is
    /// not taken for its answer. Err once `HAND_OVER_WAIT` (or
    /// `FRIDRIVE_TEST_HAND_OVER_MS`) passes without either.
    pub async fn approved_by(&self, to: EndpointAddr) -> Result<bool, String> {
        let device = DeviceId(*to.id.as_bytes());
        self.addresses.learn(device, to);
        let wait = for_tests("FRIDRIVE_TEST_HAND_OVER_MS")
            .map_or(HAND_OVER_WAIT, |ms| Duration::from_millis(ms as u64));
        let start = Instant::now();
        let deadline = start + wait;
        let answered = || {
            let answered = self.shared.answered.lock().expect("never poisoned");
            answered.get(&device).is_some_and(|at| *at >= start)
        };
        let asking = (self.shared.asking.lock().expect("never poisoned"))
            .entry(device)
            .or_default()
            .clone();
        let mut refusals = 0;
        loop {
            // A sync under way, as the worker's, answers too: a round of
            // it that goes through is enough, not the whole sync.
            let Ok(held) = asking.try_lock() else {
                if answered() {
                    return Ok(true);
                }
                if Instant::now() > deadline {
                    return Err("the other Device did not answer in time".into());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let round = self.sync_round(device).await;
            drop(held);
            let refused =
                (self.shared.refused_by.lock().expect("never poisoned")).contains(&device);
            match round {
                Ok(_) => return Ok(true),
                Err(_) if answered() => return Ok(true),
                Err(_) if refused && refusals > 0 => return Ok(false),
                Err(e) if Instant::now() > deadline => return Err(e),
                Err(_) => refusals = if refused { refusals + 1 } else { 0 },
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Brings this Catalog and `device`'s level (`fridrive/sync/1`).
    /// Each round sends at most `batch_bytes` of changes each way, so
    /// rounds go on while either end took in something new; a Device back
    /// after long away catches up over several. `MAX_ROUNDS` keeps a
    /// Device that always claims news from holding the worker. `health`
    /// is told how it went.
    async fn sync(&self, device: DeviceId) -> Result<(), String> {
        let asking = (self.shared.asking.lock().expect("never poisoned"))
            .entry(device)
            .or_default()
            .clone();
        let _asking = asking.lock().await;
        let synced = async {
            for _ in 0..MAX_ROUNDS {
                if !self.current(device) {
                    return Err("that Device was removed from the Library".to_owned());
                }
                // Asked once joining is over.
                if self.held_from(device) {
                    return Ok(None);
                }
                // Level after a round in which neither end sent a change
                // the other lacked. Changes one end took none of are left
                // out of the next round, so changes held back, even a run
                // of them filling a whole batch, keep it level all the same
                // and keep no others from being sent (#108).
                let (_, moved, _, theirs) = self.sync_round(device).await?;
                if !moved {
                    return Ok(Some(theirs));
                }
            }
            Ok::<Option<Frontier>, String>(None)
        }
        .await;
        let mut unreached = self.shared.unreached.lock().expect("never poisoned");
        match synced.is_ok() {
            true => unreached.remove(&device),
            false => unreached.insert(device),
        };
        drop(unreached);
        match &synced {
            // Shown synced only once level, not after `MAX_ROUNDS`.
            Ok(Some(level)) => {
                // Joined only once this Catalog holds all it said it held,
                // not while this one holds some of its changes back.
                let holds = self
                    .catalog
                    .frontier()
                    .is_ok_and(|ours| ours.includes(level));
                if holds && self.joining() == Some(device) {
                    self.joined();
                }
                // Changes held back may have come since by a way that did not
                // tell so, as a Catalog Copy read.
                if self.health.lacks_changes_of(device)
                    && let Some((_, Some(heads))) = self.last_round(device)
                    && self.catalog.holds_heads(&heads).unwrap_or(false)
                {
                    self.health.holds_changes_of(device);
                }
                self.health.synced(device, true);
                self.went_through(device, level.clone());
                if self.told.to_ask(device) {
                    tokio::spawn(self.clone().ask_about(device));
                }
            }
            Ok(None) => {}
            // A Device never heard from, such as one that just joined, or
            // one whose address lookup is not ready yet at start, is not
            // shown failing: it has not synced yet.
            Err(e) if self.addresses.knows(device) => {
                self.health.sync_failed(device, e);
            }
            Err(_) => {}
        }
        synced.map(|_| ())
    }

    /// What `device` told of itself, now or at an earlier run.
    pub fn told(&self, device: DeviceId) -> Option<About> {
        self.told.of(device)
    }

    /// Asks `device` what it is, and keeps what it says. One that gives no
    /// answer is asked again an hour later (`Told::to_ask`), or at the
    /// next sync if it was only too busy.
    async fn ask_about(self, device: DeviceId) {
        let asked = async {
            let to = self.addresses.of(device).map_err(|e| (e, false))?;
            let conn = (connect(&self.endpoint, to, ABOUT_ALPN).await).map_err(|e| (e, false))?;
            let told = async {
                let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
                write_paced(&mut send, &[0]).await?;
                send.finish().map_err(|e| e.to_string())?;
                let bytes = read_blob(&mut recv, 4096).await?;
                serde_json::from_slice::<About>(&bytes).map_err(|e| e.to_string())
            }
            .await;
            let busy = matches!(conn.close_reason(),
                Some(ConnectionError::ApplicationClosed(close))
                    if close.error_code == TOO_MANY_REQUESTS.into());
            conn.close(0u32.into(), b"done");
            told.map_err(|e| (e, busy))
        }
        .await;
        let about = match asked {
            Ok(about) => about,
            Err((_, true)) => return self.told.ask_soon(device),
            // As from an Agent before `About`, which refuses the Link.
            Err((e, false)) => {
                eprintln!("fridrive-agent: Device {device} did not say what it is: {e}");
                return;
            }
        };
        // Only removed Devices are forgotten: one approved meanwhile is
        // never dropped for not being read yet.
        let Ok(removed) = self.catalog.read(Removed) else {
            return;
        };
        if self.told.learn(device, about, &removed) {
            // For the events, which tell the Device as `devices` lists it.
            self.shared.changed.send_replace(());
        }
    }

    /// One round of `sync`: how many changes were new here, whether either
    /// end sent one the other lacked, how many were new there, and what the
    /// other Device said it holds at its start.
    async fn sync_round(&self, device: DeviceId) -> Result<(usize, bool, u64, Frontier), String> {
        // A slow Link, for tests: each round waits this long first.
        if let Some(ms) = for_tests("FRIDRIVE_TEST_ROUND_MS") {
            tokio::time::sleep(Duration::from_millis(ms as u64)).await;
        }
        let conn = connect(&self.endpoint, self.addresses.of(device)?, SYNC_ALPN).await?;
        let failed = |e: &dyn std::fmt::Display| format!("syncing failed: {e}");
        let synced = async {
            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| failed(&e))?;
            let (here, moved, theirs, sent) =
                self.exchange(&conn, true, &mut send, &mut recv).await?;
            send.finish().map_err(|e| failed(&e))?;
            // Once the Device asked has taken in this one's changes.
            let mut added = [0; 8];
            tokio::time::timeout(ANSWER_WAIT, recv.read_exact(&mut added))
                .await
                .map_err(|_| failed(&"the other Device never answered"))?
                .map_err(|e| failed(&e))?;
            self.note(sent);
            // Then the newest of this Device's changes it holds; a Device
            // from before sends none, and shows nothing.
            let heads = tokio::time::timeout(CLOSE_WAIT, read_blob(&mut recv, MAX_SMALL))
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|bytes| Heads::from_bytes(&bytes).ok());
            (self.shared.last_round.lock().expect("never poisoned"))
                .insert(device, (theirs.clone(), heads));
            Ok((here, moved, u64::from_le_bytes(added), theirs))
        }
        .await;
        // Taken before closing, which would make it this Device's own.
        let reason = conn.close_reason();
        conn.close(0u32.into(), b"done");
        let refused = match &reason {
            Some(iroh::endpoint::ConnectionError::ApplicationClosed(close)) => {
                [NOT_APPROVED, REMOVED]
                    .into_iter()
                    .find(|code| close.error_code == (*code).into())
            }
            _ => None,
        };
        let mut said_out = self.shared.said_out.lock().expect("never poisoned");
        match refused {
            Some(code) => said_out.insert(device, code),
            None if synced.is_ok() => said_out.remove(&device),
            None => None,
        };
        drop(said_out);
        let mut refused_by = self.shared.refused_by.lock().expect("never poisoned");
        match refused.is_some() {
            true => refused_by.insert(device),
            false => refused_by.remove(&device),
        };
        drop(refused_by);
        if synced.is_ok() {
            let mut answered = self.shared.answered.lock().expect("never poisoned");
            answered.insert(device, Instant::now());
        }
        synced.map_err(|e: String| match reason {
            Some(reason) => format!("{e} ({reason})"),
            None => e,
        })
    }

    /// Both ends of a sync run this: send this Device's address and
    /// Frontier, hear the other's, then send the changes it lacks while
    /// taking in the ones it sends. Returns how many were new here,
    /// whether either end sent any the other lacked, what the other said it
    /// holds, and what was sent it, for `note` once the round went through.
    async fn exchange(
        &self,
        conn: &Connection,
        asking: bool,
        send: &mut SendStream,
        recv: &mut RecvStream,
    ) -> Result<(usize, bool, Frontier, Option<Sent>), String> {
        let failed = |e: &dyn std::fmt::Display| format!("syncing failed: {e}");
        let ours = self.catalog.frontier().map_err(|e| failed(&e))?;
        // A removed Device asking is told less, once it said what it holds.
        // Neither then waits for the other: the one asking writes first.
        let removed = !asking && !self.current(device_of(conn));
        if !removed {
            let addr = serde_json::to_vec(&self.endpoint.addr()).expect("an address serialises");
            write_blob(send, &addr).await.map_err(|e| failed(&e))?;
            write_blob(send, &ours.to_bytes())
                .await
                .map_err(|e| failed(&e))?;
        }
        let addr = read_blob(recv, MAX_SMALL).await.map_err(|e| failed(&e))?;
        if let Ok(addr) = serde_json::from_slice(&addr) {
            self.addresses.learn(device_of(conn), addr);
        }
        let theirs = read_blob(recv, MAX_SMALL).await.map_err(|e| failed(&e))?;
        let theirs = Frontier::from_bytes(&theirs).map_err(|e| failed(&e))?;
        if removed {
            let told = (self.catalog.frontier_for_removed(device_of(conn), &theirs))
                .map_err(|e| failed(&e))?;
            write_blob(send, b"").await.map_err(|e| failed(&e))?;
            write_blob(send, &told.to_bytes())
                .await
                .map_err(|e| failed(&e))?;
        }
        // Checked here, just before choosing what to send: a Device removed,
        // even while this sync was under way, is sent only what shows it so,
        // though its own changes are taken in.
        let key = (device_of(conn), asking);
        let mut noted = None;
        let lacking = match self.current(device_of(conn)) {
            true => {
                let sent = self.shared.sent.lock().expect("never poisoned");
                let (since, mut last) = match sent.get(&key) {
                    Some((since, last)) if since.elapsed() <= LEAVE_OUT_FOR => {
                        (*since, last.clone())
                    }
                    _ => (Instant::now(), LastSent::default()),
                };
                drop(sent);
                let batch = (self.catalog)
                    .next_batch(&theirs, self.batch_bytes, &mut last)
                    .map_err(|e| failed(&e))?;
                noted = Some((key, (since, last)));
                batch
            }
            false => {
                let mut sent = self.shared.sent.lock().expect("never poisoned");
                sent.remove(&(key.0, true));
                sent.remove(&(key.0, false));
                drop(sent);
                (self.catalog.removal_of(key.0)).map_err(|e| failed(&e))?
            }
        };
        let sent_new = theirs.lacks(&lacking) > 0;
        let lacking = lacking.to_bytes();
        let (sent, heard) = tokio::join!(write_blob(send, &lacking), read_blob(recv, MAX_OPS));
        sent.map_err(|e| failed(&e))?;
        let heard = OpBatch::from_bytes(&heard.map_err(|e| failed(&e))?).map_err(|e| failed(&e))?;
        let moved = sent_new || ours.lacks(&heard) > 0;
        let report = match removed {
            true => (self.catalog.merge_from_removed(device_of(conn), heard)).await,
            false => self.catalog.merge(heard).await,
        }
        .map_err(|e| failed(&e))?;
        self.health.merged(&report);
        // Told once while it stays the same, not at every sync.
        let refused = (report.forged > 0 || !report.held_back.is_empty())
            .then(|| format!("{:?} {}", report.held_back, report.forged));
        let mut told = self.shared.refused.lock().expect("never poisoned");
        let device = device_of(conn);
        if refused.as_ref() != told.get(&device) {
            if refused.is_some() {
                eprintln!("fridrive-agent: changes from Device {device} not taken in: {report:?}");
            }
            match refused {
                Some(refused) => told.insert(device, refused),
                None => told.remove(&device),
            };
        }
        Ok((report.added, moved, theirs, noted))
    }

    /// Keeps what a round sent, once it went through: on the asking side
    /// once the answer came, so the Device asked took the batch in.
    fn note(&self, sent: Option<Sent>) {
        if let Some((key, sent)) = sent {
            (self.shared.sent.lock().expect("never poisoned")).insert(key, sent);
        }
    }

    /// Writes the contents of `version`, a Version of `file`, as `device`'s
    /// Vault holds them, to `out` (`fridrive/get/1`). The caller checks
    /// them: whatever arrives is only what that Device sent.
    pub async fn fetch(
        &self,
        device: DeviceId,
        file: FileId,
        version: VersionId,
        size: u64,
        out: &mut tokio::fs::File,
    ) -> Result<(), String> {
        let conn = connect(&self.endpoint, self.addresses.of(device)?, GET_ALPN).await?;
        let failed = |e: &dyn std::fmt::Display| format!("downloading failed: {e}");
        let fetched = async {
            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| failed(&e))?;
            send.write_all(&[file.0, version.0].concat())
                .await
                .map_err(|e| failed(&e))?;
            send.finish().map_err(|e| failed(&e))?;
            // Never more than the Version's size, and never waiting on a
            // Device that stopped sending for longer than `STALL_WAIT`.
            let mut got = 0u64;
            let mut buf = vec![0; 1 << 16];
            loop {
                let read = tokio::time::timeout(STALL_WAIT, recv.read(&mut buf)).await;
                let read = read.map_err(|_| failed(&"the other Device stopped sending"))?;
                let Some(n) = read.map_err(|e| failed(&e))? else {
                    break;
                };
                got += n as u64;
                if got > size {
                    return Err(failed(&"the other Device sent more than the Version holds"));
                }
                tokio::io::AsyncWriteExt::write_all(out, &buf[..n])
                    .await
                    .map_err(|e| failed(&e))?;
            }
            if got != size {
                return Err(failed(&"the other Device sent less than the Version holds"));
            }
            tokio::io::AsyncWriteExt::flush(out)
                .await
                .map_err(|e| failed(&e))
        }
        .await;
        conn.close(0u32.into(), b"done");
        fetched.map_err(|e| match conn.close_reason() {
            Some(reason) => format!("{e} ({reason})"),
            None => e,
        })
    }

    /// Opens an invite, for `JOIN_WAIT` or until a Device joins with it,
    /// and returns its ticket. Only a Device showing an open invite's
    /// secret may ask to join. Waits a little for a relay, so a Device on
    /// another network can reach this one.
    pub async fn invite(&self) -> Result<fridrive_protocol::Invite, String> {
        let mut secret = [0; 16];
        getrandom::fill(&mut secret).map_err(|e| format!("no randomness available: {e}"))?;
        let until_ms = now_ms() + JOIN_WAIT.as_millis() as u64;
        self.shared
            .invites
            .lock()
            .expect("never poisoned")
            .push(Invite {
                secret,
                until: Instant::now() + JOIN_WAIT,
                until_ms,
            });
        if !direct() {
            let _ = tokio::time::timeout(Duration::from_secs(5), self.endpoint.online()).await;
        }
        Ok(fridrive_protocol::Invite {
            ticket: ticket(&self.endpoint.addr(), &secret),
            until_ms,
            id: invite_id(&secret),
        })
    }

    /// Lets the Device asking to join with `code` into the Library, once it
    /// holds it. A request to replace a Device is approved only
    /// when `replacing` names that Device (its key or the start of it), so
    /// the user sees which Device goes before it does; a request that
    /// replaces none, only when `replacing` is `None`. Where `asked` names
    /// a request, no other is approved, though it has the same code.
    pub async fn approve(
        &self,
        code: &str,
        replacing: Option<&str>,
        asked: Option<&str>,
    ) -> Result<Approved, Refusal> {
        let code = digits(code);
        let request = {
            let mut waiting = self.shared.waiting.lock().expect("never poisoned");
            let matching: Vec<usize> = (0..waiting.len())
                .filter(|&i| waiting[i].code == code)
                .collect();
            match matching[..] {
                [] => return Err(Refusal::NotFound),
                [i] if asked.is_some_and(|id| waiting[i].id != id) => {
                    return Err(Refusal::NotFound);
                }
                [i] => {
                    let named = replacing.map(|r| r.trim().to_lowercase());
                    match (waiting[i].replaces, named) {
                        (None, None) => {}
                        (Some(old), Some(named))
                            if !named.is_empty() && old.to_string().starts_with(&named) => {}
                        (Some(old), _) => {
                            let unlisted = match self.current(old) {
                                true => "",
                                false => " (not listed here)",
                            };
                            return Err(Refusal::Replacing {
                                why: format!(
                                    "this Device joins in place of Device {old}{unlisted}, \
                                     which approving it removes; to let it, approve it \
                                     naming that Device"
                                ),
                                old,
                            });
                        }
                        (None, Some(_)) => {
                            return Err(Refusal::ReplacesNone(
                                "this Device replaces none; approve it naming no Device".into(),
                            ));
                        }
                    }
                    waiting.remove(i)
                }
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
        // One Device per invite, and only while it is open, which its request
        // never outlasts.
        if !self.shared.use_invite(&request.invite) {
            let _ = request.decided.send(Decision::Lapse);
            return Err(Refusal::Failed(
                "the invite this Device asked with has expired or was used; \
                 it asks again with a new invite"
                    .into(),
            ));
        }
        let (done, outcome) = oneshot::channel();
        let gone = || Refusal::Failed("the Device stopped asking to join".into());
        (request.decided.send(Decision::Approve(done))).map_err(|_| gone())?;
        let cost = (outcome.await)
            .map_err(|_| gone())?
            .map_err(Refusal::Failed)?;
        Ok(Approved {
            device: request.device,
            replaced: request.replaces,
            cost,
            stores: request.stores,
        })
    }

    /// Asks the Device that gave `ticket`, which must be one of this
    /// Library's, to approve this recovered Device with `code`, the code
    /// of its takeover, naming the `stores` waiting for it, and showing it
    /// holds the Library key `library_key`. Returns once that Device holds
    /// the request.
    pub async fn ask_approval(
        &self,
        ticket: &str,
        code: &str,
        stores: &[StoreId],
        library_key: &[u8; 32],
    ) -> Result<Approval, String> {
        let (to, invite) = read_ticket(ticket)?;
        let by = DeviceId(*to.id.as_bytes());
        if by == self.device() || !self.current(by) {
            return Err(
                "the Device that showed this ticket is not a Device of this Library; \
                 ask with an invite from one of its Devices"
                    .into(),
            );
        }
        if stores.len() > MAX_NAMED_STORES {
            return Err(format!(
                "this Device reaches or waits for more than {MAX_NAMED_STORES} Stores, too \
                 many to name in one request"
            ));
        }
        let conn = connect(&self.endpoint, to.clone(), JOIN_ALPN).await?;
        let failed = |e: &dyn std::fmt::Display| format!("asking to be approved failed: {e}");
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| failed(&e))?;
        let proof = recovered_proof(&conn, library_key, code, stores)?;
        let mut hello = [
            b"rcvr".as_slice(),
            &invite,
            code.as_bytes(),
            &[stores.len() as u8],
        ]
        .concat();
        hello.extend(stores.iter().flat_map(|s| s.0));
        hello.extend(proof.as_bytes());
        send.write_all(&hello).await.map_err(|e| failed(&e))?;
        let mut heard = [0; 1];
        if recv.read_exact(&mut heard).await.is_err() || heard != *b"w" {
            let why = match conn.close_reason() {
                Some(reason) => format!("the other Device refused the request: {reason}"),
                None => "the other Device did not take the request".to_owned(),
            };
            conn.close(0u32.into(), b"done");
            return Err(why);
        }
        Ok(Approval {
            conn,
            _send: send,
            recv,
            to,
        })
    }
}

/// A recovered Device's request to be approved, held by the Device asked.
pub struct Approval {
    conn: Connection,
    /// Kept open until the answer comes.
    _send: SendStream,
    recv: RecvStream,
    /// The Device asked.
    pub to: EndpointAddr,
}

impl Approval {
    /// Waits until the Device asked says it approved this one (`in`).
    /// Fails when it ended the request first, or the word was lost: the
    /// caller learns which by syncing (`Links::approved_by`).
    pub async fn approved(mut self) -> Result<(), Ended> {
        let mut said = [0; 2];
        let heard = self.recv.read_exact(&mut said).await;
        // Only in debug builds, which tests use: drops the word that it
        // was approved (`lose_in`), as `Joining::finish` does.
        #[cfg(debug_assertions)]
        let lost = std::env::var("FRIDRIVE_TEST_JOIN_CUT").is_ok_and(|cut| cut == "lose_in");
        #[cfg(not(debug_assertions))]
        let lost = false;
        let result = match heard {
            Ok(()) if lost => Err("the word that it approved this one was lost"
                .to_owned()
                .into()),
            Ok(()) if said == *b"in" => Ok(()),
            Ok(()) => Err("the other Device answered otherwise".to_owned().into()),
            Err(e) => Err(match self.conn.close_reason() {
                Some(reason) => ended(
                    &self.conn,
                    format!("the other Device ended the request: {reason}"),
                ),
                None => format!("the request was not approved: {e}").into(),
            }),
        };
        self.conn.close(0u32.into(), b"done");
        result
    }
}

/// A Device `Links::approve` let in.
pub struct Approved {
    pub device: DeviceId,
    /// The Device it replaces, now removed, if any.
    pub replaced: Option<DeviceId>,
    /// What removing that one cost, counted as it was removed, unmarked.
    pub cost: Option<Cost>,
    /// For a recovered Device, the Stores waiting for its code: it takes
    /// over those this Device reaches.
    pub stores: Vec<StoreId>,
}

pub enum Refusal {
    NotFound,
    Failed(String),
    /// The Device asking replaces none, so the approval must name none.
    ReplacesNone(String),
    /// The Device asking replaces `old`, which the approval must name.
    Replacing {
        why: String,
        old: DeviceId,
    },
}

/// Why a Device joining holds off the others.
const HELD: &[u8] = b"this Device is still taking in the Library; try again soon";

/// What answers other Devices.
#[derive(Clone)]
struct Serving {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    library_key: [u8; 32],
    shared: Arc<Shared>,
    links: Links,
    /// Where the Library is kept.
    home: PathBuf,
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
                    SYNC_ALPN => match serving.shared.syncs.clone().try_acquire_owned() {
                        Ok(_serving_one) => serving.sync(&conn).await,
                        Err(_) => {
                            conn.close(TOO_MANY_REQUESTS.into(), b"too busy; try again");
                            Ok(())
                        }
                    },
                    REMOVED_ALPN => match serving.shared.removals.clone().try_acquire_owned() {
                        Ok(_serving_one) => serving.removed(&conn).await,
                        Err(_) => {
                            conn.close(TOO_MANY_REQUESTS.into(), b"too busy; try again");
                            Ok(())
                        }
                    },
                    ABOUT_ALPN => match serving.shared.abouts.clone().try_acquire_owned() {
                        Ok(_serving_one) => serving.about(&conn).await,
                        Err(_) => {
                            conn.close(TOO_MANY_REQUESTS.into(), b"too busy; try again");
                            Ok(())
                        }
                    },
                    GET_ALPN => match serving.shared.downloads.clone().try_acquire_owned() {
                        Ok(_serving_one) => serving.get(&conn).await,
                        Err(_) => {
                            conn.close(TOO_MANY_REQUESTS.into(), b"too busy; try again");
                            Ok(())
                        }
                    },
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
        // Held here, not in `hello`, so a request dropped is closed before
        // its stream goes: dropping a stream first would finish it, and the
        // other Device would read an empty answer instead of the close.
        let mut answer = None;
        let hello = async {
            let (send, mut recv) = conn.accept_bi().await.ok()?;
            answer = Some(send);
            let mut hello = [0; 20];
            recv.read_exact(&mut hello).await.ok()?;
            let invite: [u8; 16] = hello[4..].try_into().expect("16 bytes");
            let asks = match &hello[..4] {
                b"join" => Asks::Join(None),
                b"rejn" => {
                    let mut claim = [0; 96];
                    recv.read_exact(&mut claim).await.ok()?;
                    Asks::Join(Some(claim))
                }
                b"rcvr" => {
                    // Its code's six digits, how many Stores it names, each
                    // Store's id, then the proof.
                    let mut head = [0; 7];
                    recv.read_exact(&mut head).await.ok()?;
                    let n = head[6] as usize;
                    if n > MAX_NAMED_STORES || !head[..6].iter().all(u8::is_ascii_digit) {
                        return None;
                    }
                    let mut ids = vec![0; n * 16];
                    recv.read_exact(&mut ids).await.ok()?;
                    let mut proof = [0; 32];
                    recv.read_exact(&mut proof).await.ok()?;
                    Asks::Recovered {
                        code: String::from_utf8(head[..6].to_vec()).ok()?,
                        stores: (ids.chunks(16))
                            .map(|id| StoreId(id.try_into().expect("16 bytes")))
                            .collect(),
                        proof,
                    }
                }
                _ => return None,
            };
            Some((recv, invite, asks))
        };
        let Ok(Some((mut recv, invite, asks))) = tokio::time::timeout(HELLO_WAIT, hello).await
        else {
            conn.close(0u32.into(), b"not a request to join");
            return Ok(());
        };
        let mut send = answer.expect("the stream heard from");
        if !self.shared.invited(&invite) {
            conn.close(
                NO_INVITE.into(),
                b"this invite is unknown or expired; ask again with a new invite",
            );
            return Ok(());
        }
        // A recovered Device asks with the code of its takeover, and shows
        // it holds the Library key, bound to this connection.
        let (replacing, recovered) = match asks {
            Asks::Join(replacing) => (replacing, None),
            Asks::Recovered {
                code,
                stores,
                proof,
            } => {
                let expected = recovered_proof(conn, &self.library_key, &code, &stores)?;
                if blake3::Hash::from(proof) != expected {
                    conn.close(
                        NO_INVITE.into(),
                        b"this Device cannot show it holds the Library key",
                    );
                    return Ok(());
                }
                (None, Some((code, stores)))
            }
        };
        let replaces = match replacing {
            None => None,
            Some(claim) => match self.replaced(device, &claim) {
                Ok(old) => Some(old),
                Err(why) => {
                    conn.close(NO_INVITE.into(), why.as_bytes());
                    return Ok(());
                }
            },
        };
        let (code, stores) = match &recovered {
            Some((code, stores)) => (code.clone(), stores.clone()),
            None => (digits(&join_code(conn)?), Vec::new()),
        };
        let (decided, decision) = oneshot::channel();
        // It lapses once its invite could no longer let it in.
        let lapses_in = self.shared.invite_left(&invite).min(JOIN_WAIT);
        let mut drawn = [0; 16];
        getrandom::fill(&mut drawn).map_err(|e| format!("no randomness available: {e}"))?;
        let id: String = drawn.iter().map(|b| format!("{b:02x}")).collect();
        {
            let mut waiting = self.shared.waiting.lock().expect("never poisoned");
            if waiting.len() >= MAX_WAITING || waiting.iter().any(|w| w.device == device) {
                conn.close(
                    TOO_MANY_REQUESTS.into(),
                    b"too many requests to join are waiting",
                );
                return Ok(());
            }
            let asked_ms = now_ms();
            waiting.push(Waiting {
                id: id.clone(),
                code,
                device,
                replaces,
                stores,
                recovered: recovered.is_some(),
                invite,
                asked_ms,
                until_ms: asked_ms + lapses_in.as_millis() as u64,
                decided,
            });
        }
        self.shared.changed.send_replace(());
        // Tells the joining Device its code can be approved now. A
        // request ended here is closed saying why, before `send` goes.
        let done = match send.write_all(b"w").await {
            Err(_) => None,
            Ok(()) => tokio::select! {
                decision = decision => match decision {
                    Ok(Decision::Approve(done)) => Some(done),
                    Ok(Decision::Refuse) => {
                        conn.close(REFUSED.into(), b"the request to join was refused there");
                        None
                    }
                    Ok(Decision::Lapse) => {
                        conn.close(LAPSED.into(), b"the invite it came with ran out or was used");
                        None
                    }
                    Err(_) => None,
                },
                _ = conn.closed() => None,
                _ = tokio::time::sleep(lapses_in) => {
                    conn.close(LAPSED.into(), b"the request to join was not approved in time");
                    None
                }
            },
        };
        self.shared
            .waiting
            .lock()
            .expect("never poisoned")
            .retain(|w| w.id != id);
        self.shared.changed.send_replace(());
        let Some(done) = done else {
            return Ok(());
        };
        let handed = match recovered {
            None => self.hand_over(device, replaces, &mut send, &mut recv).await,
            Some(_) => (self.approve_recovered(device, &mut send).await).map(|()| None),
        };
        let went = handed.as_ref().map(|_| ()).map_err(String::clone);
        let _ = done.send(handed);
        // Until the joining Device has read that it is approved and closes.
        let _ = tokio::time::timeout(CLOSE_WAIT, conn.closed()).await;
        went
    }

    /// Approves `device`, a recovered Device that holds the Library already
    /// and asked with the code of its takeover, and tells it so (`in`): it
    /// then takes its Stores over (ADR 0023). Nothing is handed over.
    async fn approve_recovered(
        &self,
        device: DeviceId,
        send: &mut SendStream,
    ) -> Result<(), String> {
        self.catalog
            .record(Origin::User, vec![Fact::DeviceApproved { device }])
            .await
            .map_err(|e| e.to_string())?;
        if write_paced(send, b"in").await.is_ok() {
            let _ = send.finish();
        }
        Ok(())
    }

    /// The Device a request to join from `device` replaces, from `claim`:
    /// that Device's key, then its signature that `device` replaces it in
    /// this Library. It may be none this Device knows: one that joined
    /// whose approval this Device does not hold, or that was never
    /// recorded. It is never this Device, nor `device` itself.
    fn replaced(&self, device: DeviceId, claim: &[u8; 96]) -> Result<DeviceId, String> {
        let old = DeviceId(claim[..32].try_into().expect("32 bytes"));
        let sig = ed25519_dalek::Signature::from_bytes(claim[32..].try_into().expect("64 bytes"));
        let library = crate::library::library_id(&self.library_key);
        let signed = ed25519_dalek::VerifyingKey::from_bytes(&old.0)
            .and_then(|key| key.verify_strict(&crate::library::replacement(library, device), &sig));
        if signed.is_err() || old == self.links.device() || old == device {
            return Err("this Device asks to replace one it cannot show it may".into());
        }
        Ok(old)
    }

    /// Sends `device` the Library root key and, once it says it holds it,
    /// approves it, removing the Device it `replaces` unless it was
    /// removed already. One this Device does not know is removed too, so
    /// an approval of it that arrives later lets it in nowhere. It takes the
    /// Catalog's changes by syncing afterwards. Returns what removing it cost,
    /// counted in the write that did: the one approving saw it counted before
    /// the joining Device took the Library, which can take a while.
    async fn hand_over(
        &self,
        device: DeviceId,
        replaces: Option<DeviceId>,
        send: &mut SendStream,
        recv: &mut RecvStream,
    ) -> Result<Option<Cost>, String> {
        let lost = |e: &dyn std::fmt::Display| {
            format!(
                "the joining Device was lost before it was approved ({e}), though it may \
                 have been sent the Library key; join again from it"
            )
        };
        // Read before the joining Device is asked anything, as it can take a
        // while and that one waits only so long.
        let read = || {
            let (catalog, vault) = (self.catalog.clone(), self.vault.clone());
            let (home, links) = (self.home.clone(), self.links.clone());
            Doubtful::read_async(catalog, vault, links.device(), home, links)
        };
        let mut replaced = match replaces {
            Some(old) => Some((old, read().await?)),
            None => None,
        };
        write_paced(send, &self.library_key)
            .await
            .map_err(|e| lost(&e))?;
        let mut ack = [0; 2];
        match tokio::time::timeout(HAND_OVER_WAIT, recv.read_exact(&mut ack)).await {
            Ok(Ok(())) if ack == *b"ok" => {}
            Ok(Ok(())) => return Err(lost(&"it could not take the Library")),
            Ok(Err(e)) => return Err(lost(&e)),
            Err(_) => return Err(lost(&"it did not take the Library in time")),
        }
        let mut tries = 0;
        let cost = loop {
            tries += 1;
            crate::wait_for_test("FRIDRIVE_TEST_APPROVED_WAIT_FILE").await;
            let approved = |view: &View| {
                let mut facts = vec![Fact::DeviceApproved { device }];
                let Some((old, doubtful)) = &replaced else {
                    return Ok((facts, Some(None)));
                };
                let Some(uncounted) = doubtful.uncounted(view, tries == TRIES)? else {
                    return Ok((Vec::new(), None));
                };
                // As the one approving saw it, removed already or not.
                let cost = crate::without_device(view, *old, &uncounted).map_err(|e| e.message)?;
                let removed = view.read(Removed).map_err(|e| e.to_string())?;
                if !removed.contains(old) {
                    facts.extend(crate::library::removal(view, *old)?);
                    facts.extend(crate::library::name_carried(view, *old, device)?);
                }
                Ok::<_, String>((facts, Some(Some(cost))))
            };
            let made = self.catalog.decide(Origin::User, approved).await;
            match made.map_err(|e| e.to_string())?? {
                Some(cost) => break cost,
                // Another pack was found damaged since it was read.
                None => {
                    if let Some((_, doubtful)) = &mut replaced {
                        *doubtful = read().await?;
                    }
                }
            }
        };
        // The joining Device holds its Library already: one that never
        // hears this learns it was approved at its first sync instead.
        if write_paced(send, b"in").await.is_ok() {
            let _ = send.finish();
        }
        Ok(cost)
    }

    /// Whether the Device at the other end of `conn` is approved in the
    /// Library; one that is not is told so, or that it was removed, and
    /// the connection closed.
    fn approved(&self, conn: &Connection) -> Result<bool, String> {
        if self.links.current(device_of(conn)) {
            return Ok(true);
        }
        match self.was_removed(conn)? {
            true => tell_removed(conn),
            false => conn.close(
                NOT_APPROVED.into(),
                b"this Device is not approved in the Library",
            ),
        }
        Ok(false)
    }

    fn was_removed(&self, conn: &Connection) -> Result<bool, String> {
        let removed = self.catalog.read(Removed).map_err(|e| e.to_string())?;
        Ok(removed.contains(&device_of(conn)))
    }

    /// Makes `conn` the one served to its Device, until the guard is
    /// dropped: any earlier one it gave up, and that is closed.
    fn newest(&self, conn: &Connection) -> Syncing<'_> {
        let device = device_of(conn);
        let earlier =
            (self.shared.syncing.lock().expect("never poisoned")).insert(device, conn.clone());
        if let Some(earlier) = earlier {
            earlier.close(
                REPLACED.into(),
                b"a newer sync with this Device took its place",
            );
        }
        Syncing(&self.shared, device, conn.stable_id())
    }

    /// Takes in the signed removal of this Device that another shows it, one
    /// of the Library or removed from it: two that removed each other are
    /// both removed. `merge` counts only what the Library's Devices signed.
    async fn removed(&self, conn: &Connection) -> Result<(), String> {
        if !self.was_removed(conn)? && !self.approved(conn)? {
            return Ok(());
        }
        if self.links.held_from(device_of(conn)) {
            conn.close(TOO_MANY_REQUESTS.into(), HELD);
            return Ok(());
        }
        let _showing = self.newest(conn);
        // All of it in this time, however steadily it arrives: a removed
        // Device never holds a place here for long.
        let shown = async {
            let (send, mut recv) = accept(conn).await?;
            Ok::<_, String>((send, read_blob(&mut recv, MAX_SMALL).await?))
        };
        let (mut send, removal) = (tokio::time::timeout(HANDSHAKE_WAIT, shown).await)
            .map_err(|_| "the other Device did not show a removal in time".to_owned())??;
        let removal = OpBatch::from_bytes(&removal).map_err(|e| e.to_string())?;
        let report = (self.catalog.merge(removal).await).map_err(|e| e.to_string())?;
        self.links.merged(&report);
        write_paced(&mut send, b"ok").await?;
        send.finish().map_err(|e| e.to_string())?;
        let _ = tokio::time::timeout(CLOSE_WAIT, conn.closed()).await;
        Ok(())
    }

    /// Syncs with an approved Device that asked to. A removed one hands
    /// over its changes, is shown its removal, and is told it was removed.
    async fn sync(&self, conn: &Connection) -> Result<(), String> {
        // Whoever asks, approved or not, may hold a change this Catalog
        // lacks (ADR 0027): kept for this run, without the Vault.
        self.links.heard_from(device_of(conn));
        let removed = !self.links.current(device_of(conn)) && self.was_removed(conn)?;
        if !removed && !self.approved(conn)? {
            return Ok(());
        }
        let device = device_of(conn);
        if self.links.held_from(device) {
            conn.close(TOO_MANY_REQUESTS.into(), HELD);
            return Ok(());
        }
        let syncing = self.newest(conn);
        let (mut send, mut recv) = accept(conn).await?;
        let (added, moved, theirs, sent) = (self.links)
            .exchange(conn, false, &mut send, &mut recv)
            .await?;
        // The newest change of each Device held here, so the asker can
        // tell this Catalog holds none it lacks of the Devices its Vault
        // was opened for (ADR 0027). Read before asking whether the asker is
        // still in the Library, as it may have been removed meanwhile: so
        // they name no change made after its removal.
        let heads = self.links.catalog.heads(None);
        if !self.links.current(device) {
            // Closing drops what is still under way, so only once the asker
            // took in the removal shown, and ended its side. This side is
            // not ended before: the asker would take that for the answer,
            // close first and miss the word.
            let _ = tokio::time::timeout(CLOSE_WAIT, recv.read_to_end(0)).await;
            self.approved(conn)?;
            return Ok(());
        }
        // Let go before answering: the asker's next sync, once it has the
        // answer, then never closes this one as one it gave up.
        drop(syncing);
        write_paced(&mut send, &(added as u64).to_le_bytes()).await?;
        // Kept as sent once the round went through this far, all this end
        // learns of it: a batch the asker still failed to take in is one
        // lost, and `next_batch` leaves out only changes untaken twice.
        self.links.note(sent);
        // An asker from before reads no further, and may be gone already.
        let told = match heads {
            Ok(heads) => write_blob(&mut send, &heads.to_bytes()).await.is_ok(),
            Err(_) => true,
        };
        // An asker gone after the count, as one from before, went through.
        if let Err(e) = send.finish()
            && told
        {
            return Err(e.to_string());
        }
        // It reached this Device, and holds at least what it said, at
        // every round, level or not: that keeps it from counting as
        // unreached while it catches up.
        self.links.went_through(device, theirs.clone());
        // Shown synced only once level, as on the asking side: after a
        // round in which neither end sent a change the other lacked.
        if !moved {
            self.links.health.synced(device, false);
            // Asked from this side too, as the other may be reached only
            // when it calls.
            if self.links.told.to_ask(device) {
                tokio::spawn(self.links.clone().ask_about(device));
            }
        }
        // Until the asker has read the answer and closes.
        let _ = tokio::time::timeout(CLOSE_WAIT, conn.closed()).await;
        Ok(())
    }

    /// Tells an approved Device what this one is.
    async fn about(&self, conn: &Connection) -> Result<(), String> {
        if !self.approved(conn)? {
            return Ok(());
        }
        let (mut send, _recv) = accept(conn).await?;
        let about = serde_json::to_vec(&About::here()).expect("serialises");
        write_blob(&mut send, &about).await?;
        send.finish().map_err(|e| e.to_string())?;
        let _ = tokio::time::timeout(CLOSE_WAIT, conn.closed()).await;
        Ok(())
    }

    /// Sends an approved Device the contents of the Version it asks for,
    /// from this Device's Vault.
    async fn get(&self, conn: &Connection) -> Result<(), String> {
        if !self.approved(conn)? {
            return Ok(());
        }
        if self.links.held_from(device_of(conn)) {
            conn.close(TOO_MANY_REQUESTS.into(), HELD);
            return Ok(());
        }
        let (mut send, mut recv) = accept(conn).await?;
        let mut asked = [0; 32];
        tokio::time::timeout(HANDSHAKE_WAIT, recv.read_exact(&mut asked))
            .await
            .map_err(|_| "the other Device did not say what it wants".to_owned())?
            .map_err(|e| e.to_string())?;
        let file = FileId(asked[..16].try_into().expect("16 bytes"));
        let version = VersionId(asked[16..].try_into().expect("16 bytes"));
        let recorded = self
            .catalog
            .read(Versions(file))
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|v| v.version == version);
        let Some((stored, size)) = recorded.and_then(|v| {
            let stored: fridrive_vault::Version = serde_json::from_slice(&v.content).ok()?;
            Some((stored, v.size))
        }) else {
            conn.close(NOT_HELD.into(), b"this Device knows no such Version");
            return Ok(());
        };
        // The Vault is locked for one chunk at a time, never while sending,
        // so a slow Device never holds up this one's recording; and a
        // Device that stops reading is dropped after `STALL_WAIT`.
        let vault = self.vault.clone();
        let chunks = tokio::task::spawn_blocking(move || {
            let locked = vault.lock().unwrap_or_else(|p| p.into_inner());
            locked.chunks(&stored).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?;
        let mut chunks = match chunks {
            Ok(chunks) => chunks,
            Err(e) => {
                conn.close(
                    NOT_HELD.into(),
                    b"this Device's Vault cannot give that Version",
                );
                return Err(format!("cannot send a Version: {e}"));
            }
        };
        let mut sent = 0u64;
        loop {
            let vault = self.vault.clone();
            let (chunk, back) = tokio::task::spawn_blocking(move || {
                let locked = vault.lock().unwrap_or_else(|p| p.into_inner());
                let chunk = (chunks.next(&locked))
                    .inspect_err(|_| crate::mover::doubt(&locked, version))
                    .map_err(|e| e.to_string());
                drop(locked);
                (chunk, chunks)
            })
            .await
            .map_err(|e| e.to_string())?;
            chunks = back;
            let chunk = match chunk {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(e) => {
                    conn.close(
                        NOT_HELD.into(),
                        b"this Device's Vault cannot give that Version",
                    );
                    return Err(format!("cannot send a Version: {e}"));
                }
            };
            if let Err(e) = write_paced(&mut send, &chunk).await {
                conn.close(TOO_SLOW.into(), b"the download stopped moving");
                return Err(e);
            }
            sent += chunk.len() as u64;
        }
        if sent != size {
            conn.close(
                NOT_HELD.into(),
                b"this Device's Vault cannot give that Version",
            );
            return Err("a Version in the Vault is not the size recorded".into());
        }
        send.finish().map_err(|e| e.to_string())?;
        let _ = tokio::time::timeout(CLOSE_WAIT, conn.closed()).await;
        Ok(())
    }
}

/// Accepts the stream a Device that connected opens, within
/// `HANDSHAKE_WAIT`.
async fn accept(conn: &Connection) -> Result<(SendStream, RecvStream), String> {
    tokio::time::timeout(HANDSHAKE_WAIT, conn.accept_bi())
        .await
        .map_err(|_| "the other Device did not say what it wants".to_owned())?
        .map_err(|e| e.to_string())
}

/// Writes `bytes` in pieces, each within `STALL_WAIT`.
async fn write_paced(send: &mut SendStream, bytes: &[u8]) -> Result<(), String> {
    for piece in bytes.chunks(PIECE) {
        tokio::time::timeout(STALL_WAIT, send.write_all(piece))
            .await
            .map_err(|_| "the other Device stopped reading".to_owned())?
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Reads exactly `len` bytes, each piece within `STALL_WAIT`, growing the
/// buffer as they arrive rather than from what the other Device says.
async fn read_paced(recv: &mut RecvStream, len: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut piece = vec![0; PIECE.min(len)];
    while bytes.len() < len {
        let want = (len - bytes.len()).min(PIECE);
        let read = tokio::time::timeout(STALL_WAIT, recv.read(&mut piece[..want]))
            .await
            .map_err(|_| "the other Device stopped sending".to_owned())?
            .map_err(|e| e.to_string())?;
        match read {
            Some(n) => bytes.extend_from_slice(&piece[..n]),
            None => return Err("the other Device stopped sending early".into()),
        }
    }
    Ok(bytes)
}

/// Writes `bytes` with its length in front.
async fn write_blob(send: &mut SendStream, bytes: &[u8]) -> Result<(), String> {
    write_paced(send, &(bytes.len() as u64).to_le_bytes()).await?;
    write_paced(send, bytes).await
}

/// Reads what `write_blob` wrote, refusing more than `max` bytes.
async fn read_blob(recv: &mut RecvStream, max: usize) -> Result<Vec<u8>, String> {
    let len = read_paced(recv, 8).await?;
    let len = usize::try_from(u64::from_le_bytes(len.try_into().expect("8 bytes")))
        .ok()
        .filter(|len| *len <= max)
        .ok_or("the other Device sent too much")?;
    read_paced(recv, len).await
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

/// A request dropped before it ended, as when its join is cancelled or a
/// new one takes its place, is closed at once, so the Device asked stops
/// listing it, rather than once the connection times out.
impl Drop for Joining {
    fn drop(&mut self) {
        if self.conn.close_reason().is_some() {
            return;
        }
        self.conn
            .close(0u32.into(), b"the request to join was dropped");
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let endpoint = self.endpoint.clone();
            runtime.spawn(async move { endpoint.close().await });
        }
    }
}

/// What a Device joining gets once approved.
pub struct Handed {
    pub library_key: [u8; 32],
    /// The Device that approved it.
    pub by: DeviceId,
}

/// Closes `conn`, telling the Device at the other end it was removed.
fn tell_removed(conn: &Connection) {
    conn.close(
        REMOVED.into(),
        b"this Device was removed from the Library; join it again",
    );
}

/// Where the Device that gave `ticket` is.
pub fn ticket_addr(ticket: &str) -> Result<EndpointAddr, String> {
    Ok(read_ticket(ticket)?.0)
}

impl Joining {
    /// Asks the Device that gave `ticket`, as the Device whose key is
    /// `device_key`, in place of the Device `replacing` names with its
    /// signature (`Library::replaced_by`), if any.
    pub async fn ask(
        device_key: &[u8; 32],
        ticket: &str,
        replacing: Option<(DeviceId, [u8; 64])>,
    ) -> Result<Joining, String> {
        let (to, invite) = read_ticket(ticket)?;
        let endpoint = bind(device_key, Vec::new(), None).await?;
        let asked = async {
            let conn = connect(&endpoint, to.clone(), JOIN_ALPN).await?;
            let failed = |e: &dyn std::fmt::Display| format!("asking to join failed: {e}");
            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| failed(&e))?;
            let hello = match replacing {
                None => [b"join".as_slice(), &invite].concat(),
                Some((old, sig)) => [b"rejn".as_slice(), &invite, &old.0, &sig].concat(),
            };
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

    /// Waits for the approval: takes the Library key, has `take` make this
    /// Device's Library from it, and only then says it holds it, so a
    /// Library that cannot be made here leaves the other Device approving
    /// no one. Returns what `take` made, and whether the other Device said
    /// it approved this one: when that word was lost, the caller learns it
    /// by syncing (`Links::approved_by`). Approved, the Library holds none
    /// of the Catalog's changes yet: it syncs for them.
    pub async fn finish<T>(
        mut self,
        take: impl AsyncFnOnce(Handed) -> Result<T, String>,
    ) -> Result<(T, bool), Ended> {
        let joined = async {
            let mut library_key = [0; 32];
            if let Err(e) = self.recv.read_exact(&mut library_key).await {
                return Err(match self.conn.close_reason() {
                    Some(reason) => ended(
                        &self.conn,
                        format!("the other Device ended the request: {reason}"),
                    ),
                    None => format!("the request to join was not approved: {e}").into(),
                });
            }
            let handed = Handed {
                library_key,
                by: device_of(&self.conn),
            };
            let made = take(handed).await?;
            crate::wait_for_test("FRIDRIVE_TEST_TAKEN_WAIT_FILE").await;
            // Only in debug builds, which tests use: cuts the Link just before
            // this Device says it holds the key (`before_ok`), or drops the
            // word that it was approved (`lose_in`).
            #[cfg(debug_assertions)]
            let cut = std::env::var("FRIDRIVE_TEST_JOIN_CUT").unwrap_or_default();
            #[cfg(not(debug_assertions))]
            let cut = String::new();
            if cut == "before_ok" {
                return Ok((made, false));
            }
            let said = async {
                write_paced(&mut self.send, b"ok").await?;
                self.send.finish().map_err(|e| e.to_string())
            };
            if said.await.is_err() {
                return Ok((made, false));
            }
            let mut approved = [0; 2];
            let heard = tokio::time::timeout(HAND_OVER_WAIT, self.recv.read_exact(&mut approved));
            let heard = matches!(heard.await, Ok(Ok(()))) && approved == *b"in" && cut != "lose_in";
            Ok((made, heard))
        }
        .await;
        self.conn.close(0u32.into(), b"done");
        self.endpoint.close().await;
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A computer that sleeps stops the time `Instant` counts, so an invite
    /// runs out by the clock too, and no request with it is approved then.
    #[test]
    fn an_invite_runs_out_by_the_clock_as_well() {
        let ahead = Duration::from_secs(60);
        for (until, until_ms, open) in [
            (Instant::now() + ahead, now_ms() + 60_000, true),
            // As after a sleep.
            (Instant::now() + ahead, now_ms() - 1, false),
            // As with a clock set back.
            (Instant::now(), now_ms() + 60_000, false),
        ] {
            let shared = Shared::default();
            let secret = [7; 16];
            shared.invites.lock().unwrap().push(Invite {
                secret,
                until,
                until_ms,
            });
            assert_eq!(!shared.invite_left(&secret).is_zero(), open);
            // Asked before `invited`, which forgets those that ran out.
            assert_eq!(shared.use_invite(&secret), open);
            shared.invites.lock().unwrap().push(Invite {
                secret,
                until,
                until_ms,
            });
            assert_eq!(shared.invited(&secret), open);
        }
    }
}
