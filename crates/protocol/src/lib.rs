//! The protocol between the Agent and its clients (ADR 0002, ADR 0007):
//! JSON-RPC 2.0 over a local Unix socket, one JSON message per line.
//! Every capability is here as structured data, for a GUI as much as for
//! `fri` (ADR 0026). A client that calls `subscribe` is also sent events
//! as JSON-RPC notifications (`method::EVENT`); one that never does gets
//! only replies.
//!
//! It also holds the plumbing `fri` and the Agent share to find and trust
//! each other: the socket path, `resolve`, `wipe`, `proton_cli` and the
//! Agent's exit status when one already runs.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

/// The newest version of the socket protocol this build speaks. A change
/// that a client or Agent from before would misread raises it; one it can
/// skip, such as a field with a default, does not (ADR 0026).
pub const PROTOCOL_VERSION: u32 = 19;

/// The oldest version this build still speaks: an Agent serves a client of
/// any version from here to `PROTOCOL_VERSION`, and a client talks to such
/// an Agent, each in the newest version both speak (`hello`).
pub const OLDEST_PROTOCOL: u32 = 19;

/// The version a `hello` that names none speaks, as every client before
/// ranges sent none and spoke exactly this one. It never changes.
pub const HELLO_WITHOUT_RANGE: u32 = 11;

/// The Agent's exit status when another Agent already runs for its folder,
/// so a service manager can tell it from a crash and not restart it.
pub const EXIT_ALREADY_RUNNING: i32 = 3;

/// The fewest characters of a Device's key, or of a Store's id, that
/// `remove_device` and `remove_store` take as the start of it: as many as
/// a client shows of either, so a typo or a short start that happens to
/// fit one does not remove the wrong one for good (#223).
pub const REMOVAL_START: usize = 8;

/// The longest request or reply line either side accepts.
pub const MAX_LINE: usize = 1 << 20;

/// How many entries a page of a list call (`files`, `versions`, `review`)
/// holds when its `limit` is left out.
pub const PAGE_DEFAULT: u32 = 200;

/// The most entries a page holds: a larger `limit` reads as this.
pub const PAGE_MOST: u32 = 1000;

/// The most bytes a page's entries take, as JSON: a page ends before the
/// entry that would pass it, so every reply fits well within `MAX_LINE`,
/// however long its paths. A page holds one entry at least.
pub const PAGE_BYTES: usize = MAX_LINE / 2;

/// How a path goes on the wire (ADR 0026, point 17). A path that is UTF-8
/// is a JSON string, as always. One that is not, as an old Latin-1 name on
/// Linux, is `{"display": ..., "bytes": ...}`: `display` is the path with
/// each byte that is not UTF-8 shown as U+FFFD, for showing only, and
/// `bytes` the path's bytes in standard base64, padded, which is the path.
/// Every call that takes a path takes either form back, so a client hands
/// back the value it was given and acts on any File. Every protocol type
/// that carries a path uses this, through `#[serde(with = ...)]`.
pub mod wire_path {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use serde::de::{self, MapAccess, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize)]
    #[serde(untagged)]
    enum Out<'a> {
        Text(&'a str),
        Bytes { display: String, bytes: String },
    }

    fn out(path: &Path) -> Out<'_> {
        match path.to_str() {
            Some(text) => Out::Text(text),
            None => {
                let raw = path.as_os_str().as_bytes();
                Out::Bytes {
                    display: String::from_utf8_lossy(raw).into_owned(),
                    bytes: data_encoding::BASE64.encode(raw),
                }
            }
        }
    }

    /// A path read in either form.
    struct In(PathBuf);

    impl<'de> Deserialize<'de> for In {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<In, D::Error> {
            d.deserialize_any(Wire).map(In)
        }
    }

    struct Wire;

    impl<'de> Visitor<'de> for Wire {
        type Value = PathBuf;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str(
                "a path: a string, or an object with the path's `bytes` in base64 \
                 beside its `display`",
            )
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<PathBuf, E> {
            Ok(PathBuf::from(text))
        }

        /// Only `bytes` and `display`, each once: a path is acted on, so
        /// what it is never depends on which of two keys came last, nor
        /// on a key this side cannot read.
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<PathBuf, A::Error> {
            let (mut bytes, mut display) = (None, false);
            while let Some(key) = map.next_key::<String>()? {
                match key.as_str() {
                    "bytes" if bytes.is_some() => return Err(de::Error::duplicate_field("bytes")),
                    "bytes" => bytes = Some(map.next_value::<String>()?),
                    "display" if display => return Err(de::Error::duplicate_field("display")),
                    // For showing; the bytes are the path.
                    "display" => {
                        map.next_value::<String>()?;
                        display = true;
                    }
                    other => return Err(de::Error::unknown_field(other, &["bytes", "display"])),
                }
            }
            let bytes = bytes.ok_or_else(|| de::Error::missing_field("bytes"))?;
            data_encoding::BASE64
                .decode(bytes.as_bytes())
                .map(|raw| PathBuf::from(OsString::from_vec(raw)))
                .map_err(|e| de::Error::custom(format!("a path's bytes are not base64: {e}")))
        }
    }

    pub fn serialize<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
        out(path).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
        In::deserialize(d).map(|In(path)| path)
    }

    /// For an `Option<PathBuf>`.
    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(path: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
            path.as_deref().map(out).serialize(s)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
            Ok(Option::<In>::deserialize(d)?.map(|In(path)| path))
        }
    }

    /// For a `Vec<PathBuf>`.
    pub mod vec {
        use super::*;

        pub fn serialize<S: Serializer>(paths: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(paths.iter().map(|p| out(p)))
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
            Ok(Vec::<In>::deserialize(d)?
                .into_iter()
                .map(|In(path)| path)
                .collect())
        }
    }
}

/// The folder where the Agent keeps everything it owns on this Device.
/// `FRIDRIVE_HOME` overrides the platform default. Always absolute, so
/// `fri` and the Agent find the same folder whatever their working directory.
pub fn home() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("FRIDRIVE_HOME") {
        let dir = PathBuf::from(dir);
        if !dir.is_absolute() {
            return Err(format!(
                "FRIDRIVE_HOME must be an absolute path, not {}",
                dir.display()
            ));
        }
        return Ok(dir);
    }
    let user_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .ok_or("HOME is not set to an absolute path; set FRIDRIVE_HOME instead")?;
    if cfg!(target_os = "macos") {
        return Ok(user_home.join("Library/Application Support/FriDrive"));
    }
    // The XDG spec says to ignore a relative XDG_DATA_HOME.
    match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        Some(data) if data.is_absolute() => Ok(data.join("fridrive")),
        _ => Ok(user_home.join(".local/share/fridrive")),
    }
}

/// Unix sockets need short paths (104 bytes on macOS, 108 on Linux).
pub fn check_socket_path(socket: &Path) -> Result<(), String> {
    if socket.as_os_str().len() >= 104 {
        return Err(format!(
            "the socket path {} is too long; set FRIDRIVE_HOME to a shorter folder",
            socket.display()
        ));
    }
    Ok(())
}

/// Overwrites every string in `value` with zeros, as for parameters that
/// held the Recovery phrase. Best effort: copies made while parsing or
/// buffering are not reached.
pub fn wipe(value: &mut Value) {
    use zeroize::Zeroize;
    match value {
        Value::String(s) => s.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(wipe),
        Value::Object(fields) => fields.values_mut().for_each(wipe),
        _ => {}
    }
}

/// An absolute path with symbolic links resolved (`/var` becomes
/// `/private/var` on macOS), the way the Agent keeps watched folders: the
/// part that exists is resolved and the rest, such as a deleted File's
/// name, appended. The Agent resolves every path it is given this way.
pub fn resolve(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{} is not an absolute path", path.display()));
    }
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            return Ok(missing.iter().rev().fold(real, |p, name| p.join(name)));
        }
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name);
                existing = parent;
            }
            _ => return Err(format!("{}: cannot resolve this path", path.display())),
        }
    }
}

/// The Proton Drive CLI the Agent runs and `fri` signs in with:
/// `FRIDRIVE_PROTON_CLI` when set, otherwise the first `proton-drive` on
/// the `PATH` or in the folders installers put it in, which a service's
/// `PATH` may lack.
pub fn proton_cli() -> PathBuf {
    if let Some(cli) = std::env::var_os("FRIDRIVE_PROTON_CLI") {
        return cli.into();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/local/bin".into(), "/opt/homebrew/bin".into()])
        .map(|dir| dir.join("proton-drive"))
        .find(|cli| cli.is_file())
        .unwrap_or_else(|| "proton-drive".into())
}

/// The Agent's socket inside `home`.
pub fn socket_path(home: &Path) -> PathBuf {
    home.join("agent.sock")
}

pub mod method {
    pub const HELLO: &str = "hello";
    pub const STATUS: &str = "status";
    pub const INIT: &str = "init";
    pub const CONFIRM_PHRASE: &str = "confirm_phrase";
    pub const ADD: &str = "add";
    /// Every watched folder, by path (`FolderList`).
    pub const FOLDERS: &str = "folders";
    /// Stops watching a folder, taking nothing out of the Library
    /// (`RemoveFolder`, `Unwatched`).
    pub const REMOVE_FOLDER: &str = "remove_folder";
    /// A File's Version history, oldest first; paged (`VersionsOf`).
    pub const VERSIONS: &str = "versions";
    pub const RESTORE: &str = "restore";
    pub const ADD_STORE: &str = "add_store";
    pub const ADD_PROTON_STORE: &str = "add_proton_store";
    pub const SET_RULE: &str = "set_rule";
    /// Says what `set_rule` with a Rule would do, and sets nothing
    /// (`SetRule`, `RuleEffect`).
    pub const RULE_EFFECT: &str = "rule_effect";
    /// Sets how long after the Catalog is shown whole the Vault waits
    /// before it frees old pinned chunks (`OldChunkWait`); replies with it.
    pub const SET_OLD_CHUNK_WAIT: &str = "set_old_chunk_wait";
    pub const INVITE: &str = "invite";
    pub const JOIN: &str = "join";
    pub const JOIN_FINISH: &str = "join_finish";
    pub const APPROVE: &str = "approve";
    /// Turns a Device asking to join away (`Refuse`).
    pub const REFUSE: &str = "refuse";
    /// The Library's Files by path; paged and searched (`ListFiles`).
    pub const FILES: &str = "files";
    pub const GET: &str = "get";
    pub const RECOVER: &str = "recover";
    pub const DEVICES: &str = "devices";
    /// Every Store and how it is doing, as `status` lists them
    /// (`StoreList`); `NO_LIBRARY` on a Device with no Library yet.
    pub const STORES: &str = "stores";
    /// The Alerts, as `status` lists them (`AlertList`); `NO_LIBRARY` on
    /// a Device with no Library yet.
    pub const ALERTS: &str = "alerts";
    /// Everything wrong on this Device, of which `status` lists the first;
    /// paged (`ProblemsPage`); `NO_LIBRARY` on a Device with no Library yet.
    pub const PROBLEMS: &str = "problems";
    /// Every File short of the Rule; paged (`ShortFilesPage`);
    /// `NO_LIBRARY` on a Device with no Library yet.
    pub const SHORT_FILES: &str = "short_files";
    /// What was kept, day by day (`ActivitySince`, `Activity`);
    /// `NO_LIBRARY` on a Device with no Library yet.
    pub const ACTIVITY: &str = "activity";
    /// What the watched folders hold that is not recorded; paged
    /// (`SkippedPage`).
    pub const SKIPPED: &str = "skipped";
    /// Says what removing a Device or a Store, or letting in a Device in
    /// place of another, costs (`CostOf`, `Cost`).
    pub const COST: &str = "cost";
    pub const REMOVE_DEVICE: &str = "remove_device";
    /// Gives a Device a new name (`RenameDevice`).
    pub const RENAME_DEVICE: &str = "rename_device";
    pub const REMOVE_STORE: &str = "remove_store";
    /// The Review queue; paged (`ReviewPage`).
    pub const REVIEW: &str = "review";
    pub const ANSWER: &str = "answer";
    /// Signs the Proton Drive CLI in: the Agent runs its `auth login`,
    /// which opens the browser, and ends once the user signed in there.
    /// Runs only as an operation (`start`), which tells the page to sign
    /// in at (`Step::SigningIn`, `url`); a plain call is refused
    /// (`Reason::StartOnly`). FriDrive never sees the password.
    pub const PROTON_SIGN_IN: &str = "proton_sign_in";
    pub const SUBSCRIBE: &str = "subscribe";
    /// Runs a long call as an operation: replies at once with its id, then
    /// tells its progress and its end as events (ADR 0026).
    pub const START: &str = "start";
    /// Asks an operation this connection started to stop.
    pub const CANCEL: &str = "cancel";
    /// Not a call: the method of the notifications the Agent pushes to a
    /// client that subscribed, whose `params` are an `Event`.
    pub const EVENT: &str = "event";
}

/// Something that changed in the Agent, pushed to every client that called
/// `subscribe`, as the `params` of a notification named `method::EVENT`.
/// Events say what changed from then on: a client reads the state once
/// after subscribing (`status`), then follows the events, skipping those
/// that `status` already shows (`Pushed::seq`). Each carries
/// the whole changed thing, so it needs no call to show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The Catalog changed: Files, Versions, Devices, Stores, the Rule or
    /// the Review queue. Coalesced: one for many writes close together.
    CatalogChanged,
    /// An Alert was raised, or changed: one with an `id` already shown
    /// takes its place.
    AlertRaised { alert: Alert },
    /// The Alert with this `id` is over.
    AlertCleared { id: String },
    /// A Store was added or changed how it is doing, as with Copies put in
    /// it (progress) or failing to be.
    StoreChanged { store: StoreStatus },
    /// Syncing with another Device changed, as when it stops catching up.
    SyncChanged { sync: SyncStatus },
    /// The Rule, what the Stores lack to meet it, or whether this Device
    /// still catches up, as `status` says them, changed: once
    /// `rule_catching_up` is false, `rule` and `unmeetable` are the
    /// Library's.
    RuleChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<Rule>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unmeetable: Option<Unmeetable>,
        #[serde(default, skip_serializing_if = "is_false")]
        rule_catching_up: bool,
    },
    /// A Device of the Library, as `devices` lists it, is new or changed:
    /// its name, what it told of itself, its Stores, its sync, or when it
    /// was last heard of. One already shown with the same `device` takes
    /// its place.
    DeviceChanged { device: DeviceEntry },
    /// The Device with this key is no longer in the Library: removed.
    DeviceGone { device: String },
    /// `Status::health` changed, or what is wrong, all as `status` says it:
    /// a watched folder went missing or came back, or this Device stopped.
    /// One more problem past the first `PROBLEMS_LISTED` changes only
    /// `problems_total`; one in place of another there changes nothing here.
    HealthChanged {
        health: Health,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        why_incomplete: Vec<Problem>,
        #[serde(default, skip_serializing_if = "is_zero")]
        problems_total: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why_stopped: Option<Stop>,
    },
    /// How many questions wait in the Review queue changed.
    ReviewChanged { questions: u64 },
    /// A Device asks to join this Library, or what it asks changed: one
    /// already shown for the same `device` takes its place. It is let in
    /// with `approve` and its `code`, once the user saw that the Device
    /// asking shows the same code, or turned away with `refuse`.
    JoinAsked {
        #[serde(flatten)]
        asking: JoinAsking,
    },
    /// The Device no longer asks to join: approved, refused or gone.
    JoinAskEnded { device: String },
    /// A request to join that this Device made changed state, or is new:
    /// one already shown with the same `id` takes its place.
    JoinChanged { join: JoinOut },
    /// The request to join with this `id` is no longer listed, as a new
    /// `join` was asked.
    JoinCleared { id: String },
    /// This client fell behind and events were dropped: read the state
    /// again.
    Missed,
    /// How far an operation this connection started has got. Sent to that
    /// connection alone, subscribed or not, with `seq` 0, and only now and
    /// then: one may be dropped, never the operation's end.
    OperationProgress {
        operation: String,
        step: Step,
        /// How much of the step is done, in its unit: bytes when writing,
        /// Stores when reading them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done: Option<u64>,
        /// How much the step has to do, in the same unit, where known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<u64>,
        /// `signing_in`: the page to sign in at, for the client to show or
        /// open when no browser opened, as when the Agent runs as a
        /// service; it may be opened on another device. It holds a
        /// one-time request for this sign-in: show it to the user only,
        /// never log it. Never dropped, unlike other progress; one told
        /// later takes the place of the one before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// An operation this connection started is over: its `result` is what
    /// the call would have replied, or its `error`, which for one stopped
    /// by `cancel` is `RpcError::CANCELLED`. Sent to that connection
    /// alone, with `seq` 0, and never dropped while it is open.
    OperationEnded {
        operation: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<RpcError>,
    },
    /// An event this client does not know, from a newer Agent.
    #[serde(other)]
    Unknown,
}

/// Parameters of `start`: a long call, by its method and parameters as
/// it would be made itself. Only `add`, `remove_folder`, `restore`, `get`,
/// `recover`, `add_proton_store`, `proton_sign_in`, `join`, `join_finish` and
/// `approve` are started this way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    pub method: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

/// Result of `start`: the operation's id, which its events and `cancel`
/// name. Ids belong to the connection that started it, which alone hears
/// its events; closing that connection cancels it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub operation: String,
}

/// Parameters of `cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelOperation {
    pub operation: String,
}

/// Result of `cancel`. `stopping` when the operation will end as
/// `RpcError::CANCELLED` having changed nothing; otherwise it is past the
/// point where it can stop, or cannot stop at all (`add`: the folder is
/// watched from the moment it is asked), and ends with its result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cancelled {
    pub stopping: bool,
}

/// What an operation is doing (`Event::OperationProgress`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// `add`: the folder's Files are being recorded.
    Scanning,
    /// `get`: the Version is being fetched from a Store or another Device.
    Downloading,
    /// `get`: the File is being written out, `done` of `total` bytes.
    Writing,
    /// `recover`: the Stores named are being read, `done` of `total`.
    ReadingStores,
    /// `recover`: the Library is being written; it can no longer stop.
    MakingLibrary,
    /// `add_proton_store`: the folder in Proton Drive is being looked at.
    ReachingStore,
    /// `add_proton_store`: the folder and its marker are being made; it
    /// can no longer stop.
    CreatingStore,
    /// `join_finish`: the Device asked has yet to approve this one.
    WaitingForApproval,
    /// `proton_sign_in`: the Proton Drive CLI waits for the user to sign
    /// in, in the browser; `url` says where, once the CLI said it.
    SigningIn,
    /// A step this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

/// Result of the `invite` call: how another Device reaches this one to ask
/// to join its Library. It names this Device's key and addresses and the
/// secret of a new invite, open for 10 minutes and for one Device to join
/// with; a Device without it cannot ask. A Device that uses it still waits
/// for `approve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    /// A secret while it holds: whoever has it can ask to join. Show it to
    /// the user only, and never log it.
    pub ticket: String,
    /// Until when it holds, in milliseconds since the Unix epoch, unless a
    /// Device joined with it first.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub until_ms: u64,
    /// Names the invite, as `JoinAsking::invite` does, and is no secret.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

/// Parameters of the `join` call, on a Device without a Library: ask the
/// Device that gave `ticket` to let this one join its Library. The Agent
/// replies once that Device has the request; the join then waits for it to
/// be approved, which `join_finish` reports.
///
/// On a Device whose Library stopped (`Health::Stopped`), it joins that
/// Library again as a new Device: the request says, under the old key's
/// signature, which Device it replaces, and approving it removes that one.
/// Once the new Library is here, the old keys and Catalog are moved to
/// `replaced/` in the Agent's folder, never deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Join {
    pub ticket: String,
}

/// Result of the `join` call: the code to approve the request with, on the
/// Device asked. Both Devices work it out from their encrypted connection,
/// so it matches only this request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinCode {
    pub code: String,
    /// The Device this one joins in place of, by its key, when its Library
    /// stopped; the user names it when approving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// Set when this Device holds a recovered Library whose takeover waits
    /// for its code (`Takeover`): it asks the other Device to approve it
    /// with that code, and takes the Stores over once it does. Also when
    /// the code was typed back while a Device it took as lost may still
    /// run: that Device may still approve it with the same code. And when
    /// the takeover cannot be read (`ProblemKind::TakeoverUnreadable`): it
    /// then asks with a new code, for none of the Stores still waiting. So
    /// it does without any takeover, as after a recovery from disks alone,
    /// when the other Device does not count this one approved.
    #[serde(default, skip_serializing_if = "is_false")]
    pub recovered: bool,
}

/// Parameters of the `approve` call: let the Device asking to join with
/// this code into the Library. The Agent replies once that Device holds
/// the Library. On a recovered Device, the code of its own `Takeover`
/// confirms that takeover instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approve {
    pub code: String,
    /// The Device the one joining replaces, by its whole key, or the start
    /// of it for a person typing:
    /// needed, and must match, when it replaces one, which approving
    /// removes; refused otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacing: Option<String>,
    /// `Cost::seen` as the person saw it for this request
    /// (`CostOf::Joining`): refused (`Reason::ChangedSince`), with the
    /// request still waiting, if what approving it costs is another by now.
    /// What changes after that is said in `Approved::cost`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    /// `JoinAsking::id` of the request the person was shown: any other, and
    /// this Device's own takeover, is refused as
    /// `Reason::NoSuchJoinRequest`, whatever its code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// Parameters of the `refuse` call: turn away the Device asking to join,
/// by its whole key, as `Status::joins_asked` lists it. It hears that it
/// was refused (`Reason::JoinRefused`). Replies `null`; a Device not
/// asking is `NOT_FOUND`, `Reason::NoSuchJoinRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refuse {
    pub device: String,
    /// `JoinAsking::id` of the request the person was shown: one that this
    /// Device made since is left as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// Result of the `approve` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approved {
    /// The Device now in the Library, by its key.
    pub device: String,
    /// The Device it replaces, by its key, now removed from the Library,
    /// when it joined again in place of one that stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    /// What removing that one cost, counted in the write that did, as the
    /// joining Device may take a minute to be ready and more can change by
    /// then. Its `seen` is that of `CostOf::Joining` while nothing did, so a
    /// client that showed another says what it was. `None` from an Agent
    /// before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
    /// When the code was this Device's own `Takeover`'s: the Stores it
    /// reaches from now on, each said in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken_over: Vec<String>,
    /// `taken_over` as data, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken_over_stores: Vec<TakenStore>,
    /// Set when the code was this Device's own `Takeover`'s, typed back:
    /// the takeover is over, and the other Devices' Vaults, but those that
    /// approved this one, are counted lost. One of them still running may
    /// approve this one afterwards with the same code, and counts its own
    /// Vault's Copies again (ADR 0023).
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirmed: bool,
    /// When the Device approved is a recovered one: the Stores this Device
    /// reaches that it takes over, each in words. This Device stops
    /// reaching them once it syncs with it (ADR 0023).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gives_up: Vec<String>,
    /// `gives_up` as data, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gives_up_stores: Vec<TakenStore>,
}

/// A Store a recovered Device takes over (ADR 0023).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenStore {
    /// The Store, by its id (`StoreStatus::id`).
    pub store: String,
    /// Where it is: a folder in Proton Drive, or one on a disk, as the
    /// Device that gives it up reaches it.
    #[serde(flatten)]
    pub place: StoreEntry,
    /// The Device that reached it before, by its key, when that is not the
    /// Device asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// Result of the `devices` call: every Device in the Library, in the order
/// they were approved, each with all a client shows of it. Each change to
/// one is pushed as `Event::DeviceChanged`, and a removal as
/// `Event::DeviceGone`; `events_seq` and `events_run` say which events it
/// already shows, as `Status`'s do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceList {
    pub devices: Vec<DeviceEntry>,
    /// As `Status::events_seq`; 0 from an Agent before it.
    #[serde(default)]
    pub events_seq: u64,
    /// As `Status::events_run`; empty from an Agent before it.
    #[serde(default)]
    pub events_run: String,
}

/// Result of the `stores` call: every Store, as `Status::stores` lists
/// them, for a client's Stores screen. Each change to one is pushed as
/// `Event::StoreChanged`; `events_seq` and `events_run` say which events
/// it already shows, as `Status`'s do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreList {
    pub stores: Vec<StoreStatus>,
    /// As `Status::events_seq`.
    #[serde(default)]
    pub events_seq: u64,
    /// As `Status::events_run`.
    #[serde(default)]
    pub events_run: String,
}

/// Result of the `alerts` call: the Alerts, as `Status::alerts` lists
/// them, the most pressing first. Each one raised or changed is pushed as
/// `Event::AlertRaised`, and one over as `Event::AlertCleared`;
/// `events_seq` and `events_run` say which events it already shows, as
/// `Status`'s do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertList {
    pub alerts: Vec<Alert>,
    /// As `Status::events_seq`.
    #[serde(default)]
    pub events_seq: u64,
    /// As `Status::events_run`.
    #[serde(default)]
    pub events_run: String,
}

/// Parameters of the `short_files` call, always read a page at a time as
/// `ListFiles` says: with no `after`, or no params, the first page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortFilesPage {
    /// The `next` of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Result of the `short_files` call: a page of the Files short of the
/// Rule, as `Status::short` lists the first of them and in the same
/// order, by where each File's first short Version stands in history;
/// none while the Library has no Rule. How many there are is
/// `Status::files_short`. No event names a short File: what changes one
/// comes as `Event::CatalogChanged`, `Event::StoreChanged`,
/// `Event::SyncChanged` or `Event::RuleChanged`, after which a client
/// reads again the pages it shows; `events_seq` and `events_run` say
/// which events this page already shows, as `Status`'s do. Time alone
/// changes some of it with no event, such as `waited_in` once a Copy has
/// waited a day and a Device passed over once unheard of for long, so a
/// client showing it also reads it again now and then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortFiles {
    pub files: Vec<ShortFile>,
    /// Where the next page starts, when more follow (`ListFiles`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// As `Status::events_seq`.
    #[serde(default)]
    pub events_seq: u64,
    /// As `Status::events_run`.
    #[serde(default)]
    pub events_run: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceEntry {
    /// The Device, by its whole key: what every call naming a Device
    /// takes.
    pub device: String,
    /// Whether it is the Device asked.
    pub this: bool,
    /// The name the person knows it by: the one given it
    /// (`rename_device`, on any Device), else its host name, as it told
    /// this Device over a Link. `None` from an Agent before names, and for
    /// a Device neither named nor heard from since this Agent learned to
    /// ask, such as one running a FriDrive from before names or reached
    /// only through a mailbox; a client then shows its platform and the
    /// start of its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether `name` is one the person gave, not its host name.
    #[serde(default, skip_serializing_if = "is_false")]
    pub name_given: bool,
    /// The platform it runs on, as Rust names it: `macos` or `linux` for
    /// now, more later; a client shows one it does not know as it is.
    /// `None` until it told this Device over a Link, as for `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// When this Device last heard of it, by any path, directly or through
    /// another Device or a Store: the clock time of its newest change held
    /// here, or when it was approved, if later; milliseconds since the
    /// Unix epoch. `None` for the Device asked, and from an Agent before
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_heard_ms: Option<u64>,
    /// The Stores it reaches, by id (`StoreStatus::id`), its Vault first,
    /// then in the order they were added; retired ones left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<String>,
    /// How syncing with it goes, as `Status::syncs` says it; `None` for
    /// the Device asked, and from an Agent before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<SyncStatus>,
}

/// Parameters of the `cost` call: what a step costs that nothing undoes,
/// for a client to say before the person decides on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostOf {
    /// Of `remove_device`, named as that call takes it.
    Device(String),
    /// Of `remove_store`, named as that call takes it.
    Store(String),
    /// Of approving this very request to join (`JoinAsking::id`): the Device
    /// may take the place of another, which is removed, or take over Stores.
    Joining(String),
}

/// Result of the `cost` call, as far as this Device knows now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    /// How many Copies no longer count: recorded lost, or, in `stores` of a
    /// Device removed, not counting until another Device adds the Store.
    pub copies: u64,
    /// How many Versions have no Copy left then, and of how many Files. A Copy
    /// counts here only if it counts already (`StoreStatus::copies_waiting`):
    /// one that waits may be read by none once its Device is gone. Nor is one
    /// counted on that the Device asked has cause to think is gone or damaged,
    /// though it counts still: in its own Vault, one that does not read whole
    /// from a damaged pack, or, while pack after pack is found damaged, any;
    /// and those in a Store of `Takeover::devices` that the takeover does not
    /// bring here, after its code is typed back too, until that Device approves
    /// this one or is removed; and one a Vault keeps as a last resort while its
    /// Device was not heard of for 15 days or changes of it are held back, or,
    /// while the Device asked still catches up after it joined or was recovered,
    /// one any other Vault does.
    pub versions_lost: u64,
    pub files_lost: u64,
    /// How many Versions have no Copy left that a Device reaches, and of how
    /// many Files: those lost, and those whose only Copies left are in
    /// `stores` of a Device removed. FriDrive cannot make their Copies again;
    /// they count again once another Device adds the Store. After the step
    /// `Status::unreached` holds them, or fewer: never one not counted here.
    pub versions_unreached: u64,
    pub files_unreached: u64,
    /// How many other Files that meet the Rule now fall short of it, until
    /// the Copies are made again elsewhere, from those left.
    pub files_short: u64,
    /// Whether the Stores left cannot meet the Rule, though they can now.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unmeetable: bool,
    /// The Stores this one Device gives up by it: those the Device removed
    /// reaches but its Vault, which no Device reaches then, until another
    /// adds them; or, for a recovered Device, those of this Device it takes
    /// over (`JoinAsking::gives_up`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<TakenStore>,
    /// What the call that takes the step takes back, so that nothing the
    /// person did not see is lost or left out of reach: `versions_lost`,
    /// `files_lost`, `versions_unreached`, `files_unreached` and a mark, a
    /// space between each. The mark stands for what this is the cost of,
    /// `unmeetable` and `stores`, and means nothing else. The step is refused
    /// (`Reason::ChangedSince`) once the mark is another or any of the four
    /// is higher; a client asks the person anew just then. `copies` and
    /// `files_short` are not in it: they move with every Copy made, and each
    /// Version they speak of beyond those four keeps a Copy in reach. The
    /// Agent takes the four numbers as the client says they were shown, and
    /// the mark does not vouch for them: a client sends `seen` as it got it.
    pub seen: String,
}

/// Parameters of the `remove_device` call: remove a Device from the
/// Library for good, named by its whole key, as `devices` lists it, or
/// for a person typing, the start of it, at least `REMOVAL_START`
/// characters long (`Reason::TooShort` otherwise), refused as
/// `Reason::Ambiguous` when it fits more than one; a whole key always
/// names one. A client asks the person before it sends this, naming the
/// Device to remove, as nothing undoes it. Its changes
/// made before still count; none made after does, on any Device. The Copies
/// in its Stores no longer count toward the Rule: those in its Vault for
/// good, the others until another Device adds the Store. It cannot sync with
/// the other Devices again; it can come back only by joining as a new
/// Device. This Device cannot remove itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveDevice {
    pub device: String,
    /// `Cost::seen` as the person saw it (`CostOf::Device`): refused
    /// (`Reason::ChangedSince`) if removing it costs another by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

/// Parameters of the `rename_device` call: give the Device named as
/// `remove_device` takes it, this one or another, a new name, which
/// reaches every Device as it syncs; of two names given at once on two
/// Devices, the newer is kept. Spaces around it are dropped; one empty,
/// over 64 characters or with a control character such as a line break
/// is refused (`INVALID_PARAMS`, `Reason::BadName`). Replies with the
/// Device's `DeviceEntry`. A Device running a FriDrive from before names
/// holds back the changes of the Device renaming from then on, until
/// updated, so a client says so before the first rename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameDevice {
    pub device: String,
    pub name: String,
}

/// Result of the `remove_device` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRemoved {
    /// The Device removed, by its whole key.
    pub device: String,
}

/// Parameters of the `remove_store` call: retire a Store that is gone for
/// good, such as a disk lost or broken (ADR 0024). `store` names it as
/// `status` shows it, a folder on a disk or a folder in Proton Drive, or by
/// its id or the start of it, at least `REMOVAL_START` characters long
/// (`Reason::TooShort` when a shorter one starts some Store's id). Its Copies no longer count: each is recorded
/// lost, and the Copies the Rule still needs are made in other Stores, or
/// kept in a Vault as a last resort. Nothing in it is deleted, and the
/// place can be a Store again only as a new one. A Device's Vault is not a
/// Store to retire: its Device is removed instead. When a Version has its
/// only Copy there, it is refused unless `lost` says those Versions are
/// lost with it; a client asks the person before it sends `lost`, saying
/// how many Versions are lost (`Reason::OnlyCopies` tells it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveStore {
    pub store: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub lost: bool,
    /// `Cost::seen` as the person saw it (`CostOf::Store`): refused
    /// (`Reason::ChangedSince`) if retiring it costs another by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

/// Result of the `remove_store` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreRemoved {
    /// The Store retired, as `status` shows it.
    pub store: StoreEntry,
    /// How many Copies were recorded in it, each now lost.
    pub copies_lost: u64,
    /// How many Versions had their only Copy there, now none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub versions_lost: u64,
}

/// Parameters of the `review` call, read a page at a time as `ListFiles`
/// says. Left out, or with neither field, the whole queue is the reply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewPage {
    /// The `next` of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Result of the `review` call: the Review queue, the questions FriDrive
/// could not settle on its own, by when they were found
/// (`SamePath::asked_ms`, by the clock of the Device that found each, so
/// oldest first only as far as those clocks agree), then by id. Nothing
/// waits on them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub questions: Vec<SamePath>,
    /// Where the next page starts, when more follow (`ListFiles`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Two Files found at one path on two Devices with different contents
/// (ADR 0011): are they one File? Both are kept until it is answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SamePath {
    /// The question, named by the id of the File found second
    /// (`FileEntry::id`); `answer` takes it or the start of it.
    pub id: String,
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    /// The Device the File found second was found on, by its key.
    pub device: String,
    /// When it was found, in milliseconds since the Unix epoch.
    pub asked_ms: u64,
    /// The newest Version of the File found second.
    pub found: Newest,
    /// The newest Version of the File that was there first.
    pub there_first: Newest,
    /// The File that was there first, by its id (`FileEntry::id`); empty
    /// from an Agent before ids.
    #[serde(default)]
    pub there_first_file: String,
    /// Where the File there first is; none once another took its path, so
    /// that it is in the Trash.
    #[serde(
        default,
        with = "wire_path::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub there_first_path: Option<PathBuf>,
    /// Answered `SameFile`, the newest Version of the one File, by its id.
    #[serde(default)]
    pub on_top: String,
    /// Answered `DifferentFiles`, the new path of the File found second;
    /// none if both keep the paths they have.
    #[serde(
        default,
        with = "wire_path::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub apart: Option<PathBuf>,
    /// Stands for all this says of the two Files and of what each answer
    /// does; `AnswerQuestion::seen` takes it. It means nothing else.
    #[serde(default)]
    pub seen: String,
}

/// A File's newest Version, as `review` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Newest {
    /// Its id (`VersionEntry::id`); empty while there is none, and from an
    /// Agent before it.
    #[serde(default)]
    pub version: String,
    pub size: u64,
    /// The file's modified time, in milliseconds since the Unix epoch.
    pub modified_ms: u64,
    /// Whether the File is in the Trash.
    #[serde(default, skip_serializing_if = "is_false")]
    pub trashed: bool,
}

/// Parameters of the `answer` call: answers the question `id` names (as
/// `review` lists it, or the start of it). The answer syncs to every
/// Device; if two Devices answer at once, the first answer counts
/// everywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerQuestion {
    pub id: String,
    pub answer: SamePathAnswer,
    /// `SamePath::seen` of the question as the person saw it: refused
    /// (`ChangedSince`) if anything it stands for is another by now, as an
    /// answer is never taken back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamePathAnswer {
    /// One File: the one modified last becomes its newest Version, the
    /// other is kept as an older Version.
    SameFile,
    /// Two Files: both stay, and the one found second is renamed
    /// `name (<Device>).ext`, after the start of the key of the Device it
    /// was found on.
    DifferentFiles,
}

/// Result of the `answer` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    /// Where the File found second is now: its new name, or, joined, the
    /// path of the one File.
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    /// That File by its id (`FileEntry::id`): the File found second, or,
    /// joined, the one File, which is the File that was there first. Empty
    /// from an Agent before ids.
    #[serde(default)]
    pub file: String,
}

/// Parameters of the `files` call (ADR 0026, point 15). Every list call
/// that can grow without end, `files`, `versions` and `review`, is read a
/// page at a time the same way: the first page is asked with no `after`,
/// and each next one with the `next` the page before gave, until a page
/// gives none. A page holds at most `limit` entries (`PAGE_DEFAULT` when
/// left out, at most `PAGE_MOST`; 0 is refused, `bad_params`), fewer when
/// they would pass `PAGE_BYTES`, and asking for one with any of `after`,
/// `limit` or `query` is what makes the reply a page. A cursor is opaque:
/// a client passes it back as it came, to the same call. It names where
/// the last entry given stands in the list's order, not how many came
/// before, so an entry added or taken away meanwhile shifts no other, and
/// each entry there all along is given once. One that cannot be read is
/// refused (`INVALID_PARAMS`, `bad_cursor`).
///
/// `query` keeps only the Files whose path holds it, whatever its case.
/// `trashed` lists the Files in the Trash instead, each with its
/// `FileEntry::trashed_ms`, at the path it was deleted from, though another
/// File may have that path now; an Agent from before it lists the others, which have none.
/// `newest` lists them by when each changed or, in the Trash, was deleted,
/// the last first. A File saved or deleted meanwhile goes to the front, before
/// every cursor. One put back goes where its newest Version was recorded, and
/// a Version that syncs in late where it was saved, which can be anywhere: a
/// client past that place gets it only once it reads from the start again. The
/// other Files neither repeat nor shift.
/// `unreached` keeps only the Files with a Version out of reach
/// (`Status::unreached`).
///
/// `ids` asks for those Files alone, in the Trash or not, in the order given
/// and at most `PAGE_MOST`, with none of the others but `after` and `limit`:
/// what a client that shows a part of a long list reads again when the
/// Catalog changes. Each is given once, and one the Library no longer has is
/// left out.
///
/// A call with none of these, as every client before paging made, is
/// answered with the whole list, as before, when it fits in one reply;
/// when it does not, it is refused (`INVALID_PARAMS`, `needs_paging`), as
/// such a client could not read the reply anyway.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListFiles {
    /// The `next` of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trashed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub newest: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreached: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
}

/// Result of the `files` call: every File at a path and not in the Trash
/// (or, asked with `trashed`, in it),
/// by path (as bytes) then id, whichever Device saved it; or one page, or
/// those of another order, as `ListFiles` says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileList {
    pub files: Vec<FileEntry>,
    /// Where the next page starts, when more follow (`ListFiles`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// The File's id, the same on every Device and through renames and
    /// moves: `versions` takes it, and `ShortFile::id` and
    /// `FileVersions::id` name the File by it. Empty from an Agent before
    /// ids.
    #[serde(default)]
    pub id: String,
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    /// Its newest Version's size, in bytes.
    pub size: u64,
    /// Whether it is a Placeholder here: its newest Version is not in this
    /// Device's Vault, so `get` downloads it from another Device first.
    pub placeholder: bool,
    /// When its newest Version was recorded, in milliseconds since the Unix
    /// epoch; `None` from an Agent before it, and for a File with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_ms: Option<u64>,
    /// When it went to the Trash, likewise, if it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_ms: Option<u64>,
    /// How many of its Versions are out of reach (`Status::unreached`), and
    /// whether its newest is.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unreached: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub newest_unreached: bool,
}

/// Parameters of the `get` call: write the newest Version of the File at
/// `file`, a path as `files` lists it, or, given `id`, of the File with
/// that id (`FileEntry::id`), and `file` is left out, to `to`, an absolute
/// path where nothing is yet. An Agent before ids reads only `file`. With
/// `version`, that Version of the File instead (`VersionEntry::id`), or
/// `NOT_FOUND`, `no_such_version`; an Agent before it ignores it and writes
/// the newest, so ask only one whose `versions` give `VersionEntry::stores`.
/// A Placeholder is downloaded first, from a Device whose
/// Vault holds it, into this Device's Vault, so it is a Placeholder no
/// more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetFile {
    #[serde(default, skip_serializing_if = "is_empty_path", with = "wire_path")]
    pub file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(with = "wire_path")]
    pub to: PathBuf,
}

/// Result of the `get` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Got {
    #[serde(with = "wire_path")]
    pub to: PathBuf,
    pub size: u64,
    /// The Device it was downloaded from, by its key; `None` when this
    /// Device's Vault held it already or a Store gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The folder of the Store it was read from, when a Store gave it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_path::option"
    )]
    pub store: Option<PathBuf>,
    /// This Device's Vault kept it as a last resort, and now keeps it for
    /// the person (`Fact::CopyGot`), which Devices running an older
    /// FriDrive cannot read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_kept: bool,
}

/// Parameters of the `recover` call, on a Device without a Library, or
/// whose Library stopped (`Health::Stopped`), whose old keys and Catalog
/// are then moved to `replaced/` and whose old Device is removed:
/// rebuild the Library whose Recovery phrase is `phrase` from the Stores
/// in `stores`, absolute paths of folders such as ones on external drives,
/// and in `proton`, folders in Proton Drive such as `/my-files/FriDrive`,
/// reached through the Proton Drive CLI this Device signed in to (fails
/// with `RpcError::SIGNED_OUT` while it has no session). This Device
/// reaches each of them from then on. Every Catalog Copy in every Store
/// given is taken in, so a Store that holds an older one rolls nothing
/// back. A wrong phrase, or a folder that is not one of its Library's
/// Stores, fails with `RECOVER_FAILED` and changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recover {
    pub phrase: Vec<String>,
    #[serde(with = "wire_path::vec")]
    pub stores: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proton: Vec<String>,
}

/// Result of the `recover` call. The Files are Placeholders on this
/// Device: `get` reads each from a Store when it is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovered {
    pub files: u64,
    pub versions: u64,
    /// What was left out, such as a Catalog Copy a Store holds damaged,
    /// each said in words.
    pub warnings: Vec<String>,
    /// `warnings` as data, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<LeftOut>,
    /// The Proton Stores another Device reached that this one takes over
    /// once their code is confirmed (ADR 0023).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover: Option<Takeover>,
}

/// Something a recovery left out, as `Recovered::warnings` says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    #[serde(default)]
    pub kind: LeftOutKind,
    /// The place given that it is about: a folder on a disk or in Proton
    /// Drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<StoreEntry>,
    /// The Store that place holds, by the id its marker names, whether
    /// or not the recovered Catalog knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    /// `SameStore`: the place this Device reaches that Store at instead.
    /// `OtherKind`: what the recovered Catalog records the Store as, such
    /// as a folder in Proton Drive, which a recovery naming that folder
    /// reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead: Option<StoreEntry>,
    /// In English, as `Recovered::warnings` says it.
    pub what: String,
}

/// What a recovery left out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftOutKind {
    /// A Catalog Copy in `LeftOut::place` could not be read whole, so an
    /// older one was read, or none of its Vault's was.
    CatalogCopyPassedOver,
    /// A Catalog Copy in `LeftOut::place` was read without some changes
    /// added to it: what it gives is right, but older.
    ChangesLeftOut,
    /// The recovered Catalog does not know the Store in `LeftOut::place`,
    /// so its Copies are not used.
    UnknownStore,
    /// `LeftOut::place` holds the same Store as `LeftOut::instead`, which
    /// this Device reaches it at; its Catalog Copies were read too.
    SameStore,
    /// `LeftOut::place` holds a Store the recovered Catalog records as
    /// `LeftOut::instead`, so this Device does not reach it there; its
    /// Catalog Copies were read.
    OtherKind,
    /// A kind this client does not know, from a newer Agent.
    #[default]
    #[serde(other)]
    Other,
}

/// Proton Stores a recovered Device reads but does not reach or write to
/// until `code` is confirmed: approved by another Device still running,
/// through `join`, or typed back on this one with `approve` when none
/// runs (ADR 0023).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Takeover {
    /// Six digits, shown as `123-456`.
    pub code: String,
    /// Each Store still waiting, with the Device that reaches it now, in
    /// words; none once every one was taken over by approvals.
    pub stores: Vec<String>,
    /// `stores` as data, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<TakenStore>,
    /// The other Devices, by their whole key, that have not
    /// approved this one: until the code is typed back, the Copies in
    /// their Vaults still count toward the Rule, though they may be gone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<String>,
}

/// Parameters of the `add_store` call: a folder, as an absolute path, to
/// keep encrypted packs in, such as one on an external drive. It must
/// exist, and must be neither inside nor around a watched folder or
/// FriDrive's own storage. The Agent writes a marker file there, so the
/// folder is never mistaken for the Store when its disk is unplugged.
/// Adding the same folder again changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddStore {
    #[serde(with = "wire_path")]
    pub folder: PathBuf,
    /// Accept a folder on the same disk as this Device's Vault. Its Copies
    /// count toward the Rule's Copies, though they are lost with that disk,
    /// and it is a Device disk, as the Vault is, so it adds no kind of
    /// media (#193).
    #[serde(default)]
    pub same_disk: bool,
}

/// Parameters of the `add_proton_store` call: a folder in the user's Proton
/// Drive, such as `/my-files/FriDrive`, to keep encrypted packs in, reached
/// through the Proton Drive CLI this Device signed in to. The Agent makes
/// the folder when it is not there (its parent must be) and writes a
/// marker file in it. Adding the same folder again changes nothing.
/// Fails with `RpcError::SIGNED_OUT` while the CLI has no session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddProtonStore {
    pub folder: String,
}

/// The Rule `status` reports, and the parameters of the `set_rule` call
/// (`SetRule`): every Version should have at least `min_copies` Copies,
/// counting only Copies held encrypted in a Store, on at least `media`
/// kinds of media (a Device's disk, an external disk, the cloud),
/// `offsite` of them offsite, such as in Proton Drive (ADR 0022). One Rule
/// covers every File for now. `set_rule` without `media` asks for 1 kind,
/// any, and without `offsite` for none offsite: the Agent fills them in
/// (ADR 0026, point 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub min_copies: u32,
    #[serde(default = "one")]
    pub media: u32,
    #[serde(default)]
    pub offsite: u32,
}

fn one() -> u32 {
    1
}

/// Parameters of the `set_rule` call: the Rule, with `media` and
/// `offsite` left out where the user gave none, for the Agent to fill in
/// as `Rule` says. A client offering offsite as yes or no sends 1 for yes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetRule {
    pub min_copies: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offsite: Option<u32>,
    /// `RuleEffect::seen` as the person saw it for this Rule: refused
    /// (`Reason::ChangedSince`), with nothing set, if it would do something
    /// else by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

impl From<Rule> for SetRule {
    fn from(rule: Rule) -> SetRule {
        SetRule {
            min_copies: rule.min_copies,
            media: Some(rule.media),
            offsite: Some(rule.offsite),
            seen: None,
        }
    }
}

/// Result of the `rule_effect` call: what setting a Rule would do, as far
/// as this Device knows now. No Rule removes a Copy from a Store that is not
/// a Vault, nor any Version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleEffect {
    /// The Rule it would take the place of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead_of: Option<Rule>,
    /// What the Stores lack for it, as `Status::unmeetable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmeetable: Option<Unmeetable>,
    /// How many Files would be short of it, as `Status::files_short`, and
    /// how many Copies at least they need to meet it, whether there is a
    /// Store for each or not; what is out of reach needs none. Both move by
    /// themselves as Copies are made.
    pub files_short: u64,
    pub copies_short: u64,
    /// The Copies that Vaults kept only as no other Store could
    /// (ADR 0022), and that it would let go of beyond what the Rule now
    /// does: they leave those Devices' disks, and what they hold stays in
    /// the Copies the new Rule counts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub let_go: Vec<LetGo>,
    /// The Stores, by id, that would hold the Copies of a File saved on this
    /// Device from now on, as the Planner places them once each Store was
    /// there to take its own: this Device's Vault first. Where the Stores
    /// cannot meet the Rule, only those that would hold one.
    pub stores: Vec<String>,
    /// Stands for the Rule, the one it would take the place of, what the
    /// Stores lack for it, the Devices that let Copies go, and `stores`; not
    /// for how many Files and Copies are short or let go of, which would
    /// change it all the time. `set_rule` takes it back (`SetRule::seen`).
    /// It means nothing else.
    pub seen: String,
}

/// The Copies a Device's Vault would let go of (`RuleEffect`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LetGo {
    /// The Device, by its key.
    pub device: String,
    /// How many; for another Device at most, as only that one knows which
    /// Files are its own and stay (ADR 0022).
    pub copies: u64,
}

/// The reply to `set_rule`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSet {
    /// Devices running a FriDrive from before kinds of media and offsite
    /// counts cannot read this Rule: they hold back this Device's changes
    /// until they are updated.
    #[serde(default)]
    pub older_fridrive_holds_back: bool,
}

/// What a Store is, as `status` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoreEntry {
    /// A Device's Vault, in its Agent's home folder.
    Vault,
    /// A folder on a disk a Device reaches.
    LocalDisk {
        #[serde(with = "wire_path")]
        path: PathBuf,
    },
    /// A folder in Proton Drive, which a Device reaches through the Proton
    /// Drive CLI. Offsite.
    Proton { folder: String },
    /// A kind this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

/// A Store and how it is doing, as `status` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreStatus {
    /// Its id, which Alerts and events name it by.
    #[serde(default)]
    pub id: String,
    #[serde(flatten)]
    pub kind: StoreEntry,
    /// The Device that reaches it, by its key, when that is not this one;
    /// only that Device knows whether it can be used now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Whether that Device was removed from the Library: its Copies do not
    /// count until a Device adds it (`add_store`, `add_proton_store`), and
    /// one that is gone is retired (`remove_store`). Another Device's Vault
    /// is not listed then, as no Device can add it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub device_removed: bool,
    /// How many Copies it holds that do not count for that reason.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub copies_unreached: u64,
    /// When a Copy was last put in it, by any Device; milliseconds since
    /// the Unix epoch. `None` while it holds none, or none that counts as
    /// its Device was removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_copy_ms: Option<u64>,
    /// Since when this Device cannot use it, and why, such as a disk that
    /// is not connected. Its Copies still count; the Agent keeps trying it
    /// and puts in what it missed once it is back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing: Option<Failing>,
    /// How many Copies wait to be put in it, as Jobs (ADR 0006); a Job
    /// stopped midway, as by a restart, is taken up again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub copies_to_put: u64,
    /// Whether a Device is putting one of them now: it holds that Job's
    /// lease.
    #[serde(default, skip_serializing_if = "is_false")]
    pub putting: bool,
    /// How many Copies it holds that do not count yet, as it may not hold
    /// the Catalog Copy that reads them without the Device that put them
    /// (#197): they count once that Device puts one there. Its Files may
    /// be short of the Rule meanwhile.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub copies_waiting: u64,
    /// The Copies there that this Device cannot check, if there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<Unchecked>,
    /// Its kind of media, by its Store kind (ADR 0022), except a local-disk
    /// Store its Device found on that Device's own disk, which is a Device
    /// disk like the Vault (#193). The same on every Device.
    pub media: Media,
    /// Whether it is offsite, such as in Proton Drive.
    #[serde(default, skip_serializing_if = "is_false")]
    pub offsite: bool,
    /// A Store this Device reaches that is on this Device's own disk, as
    /// one added with `AddStore::same_disk` may be: its Copies are lost with
    /// this Device's disk, so its `media` is a Device disk. Only the Device
    /// that reaches it can tell, and only while it is there.
    #[serde(default, skip_serializing_if = "is_false")]
    pub own_disk: bool,
    /// The room on its disk, when this Device reaches it and it is there
    /// now. Replies alone say it: it changes with every file,
    /// so no event is sent for it, and one of this Store says none. Never
    /// for Proton Drive, whose CLI does not tell it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Space>,
}

/// The room on a disk, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    /// What this user may still write.
    pub free: u64,
    pub total: u64,
}

/// A kind of media a Store keeps its Copies on (ADR 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    /// A Device's own disk, where its Vault is.
    DeviceDisk,
    /// A disk apart from the Device, such as an external drive.
    ExternalDisk,
    /// A cloud provider's storage.
    Cloud,
    /// A kind this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

/// What the Stores of every current Device, unplugged and asleep ones
/// included, give toward the Rule, when they are too few, of too few kinds
/// of media or too few offsite for it to be met (ADR 0022, P5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unmeetable {
    /// How many Stores there are: the most Copies a Version can have.
    pub stores: u32,
    /// Their kinds of media, each once.
    pub media: Vec<Media>,
    /// How many of them are offsite.
    pub offsite: u32,
    /// What the Library still needs for its Stores to meet the Rule, each
    /// counted after the ones before it, so adding them all meets it.
    #[serde(default)]
    pub needs: Vec<Need>,
    /// For each of `needs`, in the same order, the steps that add one of
    /// it, any one of them: `Next::AddStore`,
    /// `Next::AddProtonStore` or `Next::Invite`. Empty from an Agent
    /// before this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<Vec<Next>>,
    /// The most of the Rule these Stores can meet: the Rule lowered in
    /// each part to what they give, to offer in place of adding Stores.
    /// `None` from an Agent before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meetable: Option<Rule>,
}

/// One thing a Library still needs for its Stores to meet the Rule.
///
/// Each carries a count, so one a client does not know comes as
/// `{"new_need": 1}`, which `#[serde(other)]` cannot read: it is read
/// here instead, and anything that is not a known Need reads as `Other`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "snake_case")]
pub enum Need {
    /// This many more offsite Stores.
    Offsite(u32),
    /// This many more kinds of media, each one of `of`, the kinds the
    /// Library's Stores lack.
    Media { more: u32, of: Vec<Media> },
    /// This many more Stores, of any kind.
    Stores(u32),
    /// A Need this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

impl Serialize for Need {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Need::serialize(self, s)
    }
}

impl<'de> Deserialize<'de> for Need {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        Ok(Need::deserialize(value).unwrap_or(Need::Other))
    }
}

fn is_false(b: &bool) -> bool {
    !b
}

/// Another Device of the Library and how syncing with it is going, as
/// `status` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatus {
    /// The Device, by its key.
    pub device: String,
    /// When this Device and it last brought their Catalogs level, whichever
    /// asked; milliseconds since the Unix epoch. `None` until they have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_ms: Option<u64>,
    /// Since when this Device cannot reach it, and why, such as when it is
    /// asleep or off the network. The Agent keeps trying.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing: Option<Failing>,
    /// This Device is still taking in changes it holds, over many rounds,
    /// as one that just joined does. Until then what this Device shows
    /// may be out of date, such as a Device removed since still listed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub catching_up: bool,
    /// Why this Device holds back the other's changes, from the first it
    /// could not take in; the ones before were taken in. Set once a sync
    /// or a mailbox letter brings one that is held back, and kept while
    /// the Agent runs, until one brings them and they are taken in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_back: Option<HeldBack>,
}

/// Why this Device holds back another Device's changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldBack {
    /// A change cannot be read by this Device's FriDrive, as one a newer
    /// FriDrive made: they are taken in once this Device is updated.
    Unreadable,
    /// The other Device numbered two different changes the same, as when
    /// its Catalog was rolled back while its key survived: they stay held
    /// back until it joins again as a new Device (ADR 0010).
    Reused,
    /// A change is dated more than an hour ahead of this Device's clock:
    /// they are taken in once the clocks agree.
    Ahead,
    /// A reason this client does not know, from a newer Agent.
    #[default]
    #[serde(other)]
    Other,
}

/// Something that has not worked since a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failing {
    /// Milliseconds since the Unix epoch.
    pub since_ms: u64,
    /// What fails, for a client to show; `why` says it in English, as the
    /// Store or the connection answered.
    #[serde(default)]
    pub kind: FailingKind,
    pub why: String,
    /// When the Agent tries it next, in milliseconds since the Unix epoch,
    /// if that is known. A Store that failed is tried again after a minute,
    /// then twice as long after each try that fails, up to an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_ms: Option<u64>,
}

/// The Copies in a Store that this Device cannot tell from Copies that lost
/// their packs, as another Device's Catalog Copy there, or a change of it,
/// which would say what their packs are, is damaged or not whole. The Store
/// itself is used as ever (`StoreStatus::failing` says when it is not). They
/// do not count, and are among `StoreStatus::copies_waiting`, until a check
/// can tell them again; what the Rule lacks without them is copied again
/// after a day, from another Copy where there is one (ADR 0012).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unchecked {
    pub copies: u64,
    /// Milliseconds since the Unix epoch.
    pub since_ms: u64,
    /// Which Catalog Copy does not read, and why, in English.
    pub why: String,
}

/// Why a Store or another Device cannot be used. The Store or Device is
/// the one whose status holds the `Failing`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailingKind {
    /// The Store is not there: its folder is missing or holds no marker of
    /// it, as when its disk is not connected.
    NotThere,
    /// The Store's folder holds another Store, of this or another Library.
    AnotherStore,
    /// The Store's disk takes no writes: mounted read-only, or this user
    /// may not write there.
    TakesNoWrites,
    /// The Store's disk, or the Vault's, has no room left.
    Full,
    /// The Proton Drive CLI has no session; the user signs in again
    /// (`proton_sign_in`), and the Store is tried again at once.
    SignedOut,
    /// Another Device cannot be reached, as when it is asleep or off the
    /// network.
    Unreachable,
    /// The Store fails to give a Catalog Copy, so the Copies there cannot be
    /// checked. It is used all the same, and they still count.
    Unchecked,
    /// Anything else, or a kind this client does not know.
    #[default]
    #[serde(other)]
    Other,
}

/// Something the user is told at once, as data is at risk: for now, a
/// Store this Device uses that has failed for over a day, so the Copies
/// that should go there have not, a Store there that refuses the Catalog
/// Copy that reads its Copies, a Store not reached for long, a Rule
/// the Library's Stores cannot meet, one Alert however many Files it
/// leaves short (ADR 0022, P5), Versions damaged in this Device's
/// Vault and not mended (#201), Copies in a Store that cannot be checked
/// (#360), or Files with no Copy left of their newest Version (#287). A
/// client shows it from `kind`, `store` and `data`; `what` and `why` say it
/// in English for one that does not know the kind, and name no command to
/// run (ADR 0026).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    /// The same while the Alert lasts, and for the same thing wrong, such
    /// as `store_failing:<store id>`: how events and clients tell Alerts
    /// apart.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: AlertKind,
    /// What is wrong, such as `Copies cannot be put in /my-files/FriDrive
    /// (Proton Drive)`.
    pub what: String,
    /// Since when, in milliseconds since the Unix epoch.
    pub since_ms: u64,
    pub why: String,
    /// The Store it is about, by its id (`StoreStatus::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    #[serde(default, skip_serializing_if = "AlertData::is_empty")]
    pub data: AlertData,
}

/// What an Alert is about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    /// Copies cannot be put in `Alert::store`, or those there cannot be
    /// checked (`FailingKind::Unchecked`), for over a day; `why` says what
    /// the Store answered.
    StoreFailing,
    /// `Alert::store` has not been reached since `since_ms`, and is retired
    /// at `AlertData::retire_ms` at the earliest unless it comes back; the
    /// user may retire it now with `remove_store`.
    StoreRetiring,
    /// `Alert::store` has not been reached since `since_ms` and holds the
    /// only Copy of `AlertData::only_copies` Versions, so it is not retired
    /// on its own; `remove_store` with `lost` gives them up.
    StoreUnreached,
    /// The Library's Stores cannot meet `AlertData::rule`;
    /// `AlertData::unmeetable` says what they give and what they need.
    RuleUnmeetable,
    /// `Alert::store` is there but has not taken this Device's Catalog
    /// Copy since `since_ms`, for over an hour; `why` says what it
    /// answered. The Copies put there since do not count yet, and the
    /// Library cannot be recovered from it with the changes since.
    CatalogCopyFailing,
    /// `AlertData::packs` packs of this Device's Vault, `Alert::store`, are
    /// damaged on its disk and not mended, since `since_ms`: the Copies
    /// there of `AlertData::lost` Versions that no longer read whole are
    /// recorded lost, and copied again from their other Copies where there
    /// are any (#201). `AlertData::unmended` says whether no Store holds
    /// them whole, or one that could not answer yet may. A pack mended
    /// has its Copies recorded again, and the Alert ends.
    VaultDamaged,
    /// `AlertData::unchecked` Copies in `Alert::store` cannot be checked, for
    /// over an hour, and so do not count (`StoreStatus::unchecked`); `why`
    /// says which Catalog Copy there does not read.
    CopiesUnchecked,
    /// `AlertData::files` Files, those in the Trash left out, have no Copy
    /// left of their newest Version that a Device of the Library reaches
    /// (`Unreached::newest`). One Alert however many they are, raised once
    /// there have been such Files for ten minutes on end while this Agent ran,
    /// not each of them for that long: `Alert::since_ms` is when it saw the
    /// first. `ListFiles::unreached` lists them. A Device that has not synced
    /// since may hold a Copy it let go of whole still, and records it again
    /// once it does (ADR 0022): the Alert ends then.
    NoCopy,
    /// A kind this client does not know, from a newer Agent.
    #[default]
    #[serde(other)]
    Other,
}

/// The numbers an Alert is about, by its kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertData {
    /// `StoreRetiring`: when it is retired at the earliest, in
    /// milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retire_ms: Option<u64>,
    /// `StoreUnreached`: how many Versions it holds the only Copy of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_copies: Option<u64>,
    /// `RuleUnmeetable`: the Rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
    /// `RuleUnmeetable`: what the Stores give, and what they need.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmeetable: Option<Unmeetable>,
    /// `VaultDamaged`: how many Versions' Copies in the Vault were
    /// recorded lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost: Option<u64>,
    /// `VaultDamaged`: how many of the Vault's packs are damaged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packs: Option<u64>,
    /// `VaultDamaged`: whether every one was found held whole by no Store,
    /// so it is not mended; `false` while a Store that could not answer
    /// yet may hold one, and it is mended once it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmended: Option<bool>,
    /// `CopiesUnchecked`: how many Copies cannot be checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<u64>,
    /// `NoCopy`: how many Files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    /// `NoCopy`: how many of `files` have a Copy in a Store whose Device was
    /// removed (`Unreached::stores`), which counts again once a Device adds
    /// that Store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_behind: Option<u64>,
}

impl AlertData {
    fn is_empty(&self) -> bool {
        *self == AlertData::default()
    }
}

/// Parameters of the `versions` call: the File now (or, if only Files in
/// the Trash were there, the one deleted last) at this absolute path, or, given `id`, the File with that
/// id (`FileEntry::id`) wherever it is, and `file` is left out. An Agent
/// before ids reads only `file`. Read a page at a time with `after` and
/// `limit`, as `ListFiles` says; with neither, the whole history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionsOf {
    #[serde(default, skip_serializing_if = "is_empty_path", with = "wire_path")]
    pub file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The `next` of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

fn is_empty_path(path: &Path) -> bool {
    path.as_os_str().is_empty()
}

/// Result of the `versions` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersions {
    /// The File's id (`FileEntry::id`); empty from an Agent before ids.
    #[serde(default)]
    pub id: String,
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    /// When the File went to the Trash, if it is there; milliseconds since
    /// the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_ms: Option<u64>,
    /// Where the File itself is on this Device's disk, if it is: a file a
    /// watched folder of this Device holds, to open or to `restore` over.
    /// It is `path`, unless the Library alone renamed it
    /// (`Answer::DifferentFiles`). What is at `path` otherwise is another
    /// file, which only happens to be there.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_path::option"
    )]
    pub on_disk: Option<PathBuf>,
    /// The id of the Version the file at `on_disk` holds, told by its size
    /// and modified time, without reading it. It is not always the newest: a
    /// File that joined another (`SamePathAnswer::SameFile`) can be older
    /// here. `None` when that does not tell, and from an Agent before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_disk_version: Option<String>,
    /// Oldest first; the last one is the newest, on the last page.
    pub versions: Vec<VersionEntry>,
    /// Where the next page starts, when more follow (`ListFiles`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// One Version in the `versions` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionEntry {
    /// The Version's id, the same on every Device: `restore` picks it by
    /// this exactly. Empty from an Agent before ids.
    #[serde(default)]
    pub id: String,
    /// When it was recorded, in milliseconds since the Unix epoch. `restore`
    /// can pick Versions by this time too.
    pub recorded_ms: u64,
    pub size: u64,
    /// Where the File was when this Version was made.
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    /// The Device that recorded it, by its key: where it was saved. `None`
    /// from an Agent before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The Stores that hold a Copy of it, by id (`StoreStatus::id`), those
    /// whose Copy does not count yet left out: with this Device's own Vault
    /// among them it can be restored now, else once `get` brought it here.
    /// Always sent, also when empty; `None` from an Agent before it, which
    /// cannot `get` a Version by its id either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stores: Option<Vec<String>>,
    /// Set when it is out of reach (`Status::unreached`): the Stores of Devices
    /// removed that hold it, by id, each of which counts again once a Device
    /// adds it; none when no Store is known to hold it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreached: Option<Vec<String>>,
}

/// Parameters of the `restore` call: bring back a Version of the File at
/// this absolute path, picked by exactly one of `version`, its id
/// (`VersionEntry::id`), or `at_ms` (milliseconds since the Unix epoch),
/// the last Version in history whose recorded time is at or before then.
/// History is in the order every Catalog applies changes in, and times can
/// run out of that order under clock skew or after a File joins another
/// (`SamePathAnswer::SameFile`): a Version timed later than the one after
/// it is then reached only by `version`, which picks a Version exactly.
/// Versions are timed by when the
/// Agent recorded them, not by the file's modified time, so changes made
/// while the Agent was stopped carry the time it started again. An Agent
/// before ids reads only `at_ms`. The current
/// contents are kept as a Version first; the restored contents become the
/// newest Version. A File in the Trash is put back first. The restored file
/// keeps the permissions of the one it replaces, not its owner, extended
/// attributes or ACLs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restore {
    #[serde(with = "wire_path")]
    pub file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The File's id: refused (`FileNotThere`) unless that is the File at
    /// `file`, as another can have taken the path since a client read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// A Version's id: refused (`ChangedSince`) unless it is still the
    /// File's newest and the File is not in the Trash. With
    /// `Restored::newest`, what undoes a restore undoes nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<String>,
}

/// Result of the `restore` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restored {
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    /// The Version that was brought back, by its id; empty from an Agent
    /// before ids. The restored contents are a new Version, with an id of
    /// its own, unless `already_newest`.
    #[serde(default)]
    pub version: String,
    /// When the Version that was brought back was recorded.
    pub from_ms: u64,
    /// Whether the File was in the Trash and was put back.
    pub put_back: bool,
    /// Whether that Version was already the newest, so no Version was added.
    pub already_newest: bool,
    /// The Version the file on this Device's disk held until then, by its
    /// id: restoring it undoes this. `None` when no file was there or it
    /// held these contents already, and from an Agent before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    /// The File's newest Version from then on, by its id (`Restore::newest`):
    /// the one this restore added, unless `already_newest`. `None` from an
    /// Agent before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<String>,
    /// Whether no file was at `path`, so that one is there again. So it is
    /// for a File in the Trash, unless only another Device deleted its file,
    /// and for one whose file went from a folder that is skipped. False from an Agent before it.
    #[serde(default)]
    pub was_gone: bool,
}

/// Parameters of the `add` call: the folder to watch, as an absolute path.
/// The Agent replies once the Files already in the folder are recorded;
/// from then on it records every saved change as a new Version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Add {
    #[serde(with = "wire_path")]
    pub folder: PathBuf,
}

/// Result of the `add` call: the folder now watched, as the Agent resolved
/// it, and how many Files in it the Library holds once it is scanned; a
/// file still being written is counted once it is recorded. `folders` lists
/// each watched folder as one, with the Files the Library holds now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watched {
    #[serde(with = "wire_path")]
    pub folder: PathBuf,
    pub files: u64,
    /// How many entries `skipped` lists for this folder.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped: u64,
    /// Whether it is gone, or another disk is in its place
    /// (`ProblemKind::FolderMissing`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub missing: bool,
}

/// Result of the `folders` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderList {
    /// By path. A folder inside another one is counted in both.
    pub folders: Vec<Watched>,
}

/// Parameters of the `remove_folder` call: a watched folder, by the path
/// `folders` gives it, whether it is there or not; any other is refused
/// (`NOT_FOUND`, `no_such_folder`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveFolder {
    #[serde(with = "wire_path")]
    pub folder: PathBuf,
}

/// Result of the `remove_folder` call: the folder no longer watched. Its
/// Files stay in the Library, with every Version and Copy; none goes to the
/// Trash, whatever becomes of the folder, unless a folder in `within` or
/// `inner` holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unwatched {
    #[serde(with = "wire_path")]
    pub folder: PathBuf,
    /// How many Files the Library holds in it, those in `inner` left out.
    pub files: u64,
    /// Whether it was missing, as `folders` says it: gone, or another disk is
    /// in its place.
    #[serde(default, skip_serializing_if = "is_false")]
    pub missing: bool,
    /// The watched folder it is in, whose Files these are still, so that what
    /// is there now is recorded, unless that one is missing itself; `None`
    /// when they no longer are. The folder is no longer looked for on its own:
    /// with `missing`, that its disk is back may be noticed only at the next
    /// look at the whole of this one, as when the Agent starts, or on `add`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_path::option"
    )]
    pub within: Option<PathBuf>,
    /// Whether the folder in `within` is missing, so that nothing in it is
    /// recorded until it is back, or accepted as it is with `add`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub within_missing: bool,
    /// The folders in it that are watched on their own, and still are.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "wire_path::vec"
    )]
    pub inner: Vec<PathBuf>,
}

/// Parameters of the `activity` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySince {
    /// When each day asked about starts, in milliseconds since the Unix
    /// epoch, the earliest first; the last goes on until now. Given by the
    /// client, as days start by the clock of who reads them. One at least
    /// and `DAYS_MOST` at most; others are refused (`INVALID_PARAMS`,
    /// `bad_params`).
    pub days: Vec<u64>,
}

/// The most days `activity` is asked about at once.
pub const DAYS_MOST: usize = 31;

/// Result of the `activity` call: what the Library kept on every Device,
/// as this one knows it. It changes with the Catalog
/// (`Event::CatalogChanged`), after which a client showing it reads it
/// again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// Since the start of the first day.
    pub all: Done,
    /// One for each day asked about, in the same order, also when nothing
    /// was done.
    pub days: Vec<Done>,
}

/// What was kept in a span of time, by the clocks of the Devices that kept
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// When the span starts, as asked.
    pub from_ms: u64,
    /// How many Versions were recorded, and of how many Files.
    pub versions: u64,
    pub files: u64,
    /// How many Files were new.
    pub added: u64,
    /// How many Files went to the Trash, and are there still.
    pub trashed: u64,
    /// Where the File is that all the Versions are of; of several Files,
    /// the deepest folder that holds them all. With no Versions, the same
    /// of the Files in `trashed`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_path::option"
    )]
    pub path: Option<PathBuf>,
    /// The key of the Device that recorded every one of the Versions, if
    /// one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// Parameters of the `skipped` call, always read a page at a time as
/// `ListFiles` says: with no `after`, or no params, the first page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedPage {
    /// Only what is below this watched folder; one that is not watched is
    /// refused (`NOT_FOUND`, `not_in_watched_folder`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_path::option"
    )]
    pub folder: Option<PathBuf>,
    /// The `next` of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Result of the `skipped` call: a page of what the watched folders hold
/// that is not recorded, by path, as when each was last looked at.
/// FriDrive's own storage and temporary files are not listed. How many
/// there are is `Status::skipped`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub entries: Vec<SkippedEntry>,
    /// Where the next page starts, when more follow (`ListFiles`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// One thing not recorded; a folder is one entry, whatever is in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedEntry {
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    #[serde(default)]
    pub kind: SkippedKind,
}

/// Why something in a watched folder is not recorded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkippedKind {
    /// A folder only tools make or that a tool marked as its cache, as a
    /// package or build folder or the `lib` of a Python environment.
    CacheFolder,
    /// A file a program writes while it works, named as those are.
    TemporaryFile,
    /// A symbolic link, to a file or a folder; it is never followed.
    Link,
    /// A kind this client does not know, from a newer Agent.
    #[default]
    #[serde(other)]
    Other,
}

/// Result of the `add_store` and `add_proton_store` calls: the Store, as
/// `status` lists it, with its id, media and whether it is offsite, and
/// the Rule with what the Library's Stores still lack to meet it, as
/// `status` gives them, now that it is added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreAdded {
    pub store: StoreStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmeetable: Option<Unmeetable>,
    /// Whether this Device already reached it there, so nothing changed;
    /// it may be failing or being retired all the same, as `store` says.
    /// A Store moved to this place, or taken over, is not already there.
    #[serde(default, skip_serializing_if = "is_false")]
    pub already_there: bool,
}

/// Result of the `init` call: the Recovery phrase. `init` keeps returning it
/// until the client calls `confirm_phrase` after showing it; from then on
/// `init` refuses with `LIBRARY_EXISTS` (ADR 0026, point 11).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Init {
    pub recovery_phrase: Vec<String>,
    /// The positions, counted from 1 and in order, of the words
    /// `confirm_phrase` asks back, so the user shows they wrote the phrase
    /// down. Picked at random at each `init`, replacing those picked
    /// before; empty from an Agent that asks for no words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub check: Vec<u32>,
}

impl std::fmt::Debug for Init {
    /// Leaves the phrase out, so no log or failed test names it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Init")
            .field("check", &self.check)
            .finish_non_exhaustive()
    }
}

/// Parameters of `confirm_phrase`: the words of the Recovery phrase at the
/// positions the last `init` asked for (`Init::check`), every one of them.
/// A word is matched whatever its case and the spaces around it. A word
/// wrong or missing fails with `INVALID_PARAMS`, reason `wrong_words`,
/// naming in `positions` those to ask again, and leaves the phrase
/// unconfirmed, so `init` still gives it out; the client sends every word
/// again, the right ones too. With no words, as from a client before the
/// check, the phrase is confirmed on the client's word.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmPhrase {
    #[serde(default)]
    pub words: Vec<PhraseWord>,
}

/// One word of the Recovery phrase, typed back. Wiped when dropped, and
/// left out of `Debug`, so no log names it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhraseWord {
    /// Counted from 1, as `Init::check` says it.
    pub position: u32,
    pub word: String,
}

impl Drop for PhraseWord {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.word);
    }
}

impl std::fmt::Debug for PhraseWord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhraseWord")
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

/// The versions of the protocol one side speaks, `min` to `max`, both
/// included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolRange {
    pub min: u32,
    pub max: u32,
}

impl ProtocolRange {
    /// The versions this build speaks.
    pub const OURS: ProtocolRange = ProtocolRange {
        min: OLDEST_PROTOCOL,
        max: PROTOCOL_VERSION,
    };

    /// Only `version`.
    pub fn only(version: u32) -> ProtocolRange {
        ProtocolRange {
            min: version,
            max: version,
        }
    }

    pub fn contains(&self, version: u32) -> bool {
        (self.min..=self.max).contains(&version)
    }

    /// The newest version an Agent speaking `self` and a client speaking
    /// `client` both speak; if none, which of them to update.
    pub fn newest_shared(&self, client: ProtocolRange) -> Result<u32, Update> {
        let newest = self.max.min(client.max);
        if newest >= self.min.max(client.min) {
            Ok(newest)
        } else if self.max < client.min {
            Err(Update::Agent)
        } else {
            Err(Update::Client)
        }
    }
}

impl std::fmt::Display for ProtocolRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.min == self.max {
            write!(f, "protocol {}", self.min)
        } else {
            write!(f, "protocols {} to {}", self.min, self.max)
        }
    }
}

/// Which side to update when the Agent and a client share no version of
/// the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Update {
    /// The Agent is older than the client.
    Agent,
    /// The client is older than the Agent.
    Client,
    /// A side this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

/// Parameters of the `hello` call: the versions the client speaks. A
/// `hello` without them, with no params or `{}`, speaks only
/// `HELLO_WITHOUT_RANGE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocols: Option<ProtocolRange>,
}

/// Result of the `hello` call, made once per connection, first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The version this connection speaks: the newest both sides speak.
    /// An Agent from before ranges sends the one version it speaks.
    pub protocol: u32,
    /// The versions the Agent speaks; none from an Agent before ranges,
    /// which speaks only `protocol`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocols: Option<ProtocolRange>,
}

/// Result of the `status` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// The newest version of the protocol the Agent speaks, which is not
    /// always the one the connection speaks (`Client::protocol`).
    pub protocol: u32,
    pub devices: u64,
    /// Every File, those in the Trash too.
    pub files: u64,
    /// How many of `files` are in the Trash.
    #[serde(default)]
    pub trashed: u64,
    pub versions: u64,
    pub health: Health,
    /// Every other Device of the Library, in the order they were approved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub syncs: Vec<SyncStatus>,
    /// Every Store, in the order they were added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<StoreStatus>,
    /// The Alerts, the most pressing first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alerts: Vec<Alert>,
    /// The Library's Rule, once one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
    /// This Device is still catching up with the Device it joined
    /// through, so `rule` and `unmeetable` may be an older Rule's, or none
    /// though the Library has one, until it has: a client shows them as
    /// not known yet, and `Event::RuleChanged` tells when they are.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rule_catching_up: bool,
    /// Set when the Library's Stores cannot meet the Rule at all, whatever
    /// is placed: what they give, so the client can say once what to add
    /// instead of listing every File as short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmeetable: Option<Unmeetable>,
    /// How many Files have a Version short of the Rule that waits: of
    /// Copies, kinds of media or offsite Copies. A Version in `unreached` is
    /// not among them, as nothing makes its Copies meanwhile, though its File
    /// is while another Version of it waits; the Rule is met when there are
    /// none of either. A File just saved counts until its pack closes and is copied, up to
    /// the Agent's pack wait (5 minutes): it really has only the Vault's
    /// Copy until then.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub files_short: u64,
    /// The first of those Files, at most `SHORT_LISTED`, in the order their
    /// first short Versions were recorded; `short_files` lists them all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub short: Vec<ShortFile>,
    /// The Versions with no Copy left that a Device reaches, if there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreached: Option<Unreached>,
    /// How many questions wait in the Review queue; `review` lists them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub questions: u64,
    /// How many folders, files and links in the watched folders are not
    /// recorded, by design; `skipped` lists them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped: u64,
    /// With `Health::Incomplete`, the first of what is wrong, one line each,
    /// in English, for a client that does not know `why_incomplete`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// `problems` as data, in the same order: at most `PROBLEMS_LISTED`, and
    /// fewer where their paths are very long. What another Device says of
    /// this one comes first, then what is wrong in the watched folders, by
    /// path, and last the files that only keep changing, by path: where all
    /// of these are such, so are those left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub why_incomplete: Vec<Problem>,
    /// How many problems there are in all; `problems`, the call, lists them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub problems_total: u64,
    /// With `Health::Stopped`, why this Device stopped writing and what to
    /// do, in English, for a client that does not know `why_stopped`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    /// `stopped` as data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_stopped: Option<Stop>,
    /// A recovered Device's takeover still waiting for its code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover: Option<Takeover>,
    /// Space of Versions this Device let go that the Vault keeps until
    /// the Catalog is shown whole (ADR 0027), and why it is not yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Pinned>,
    /// The old chunk wait (`OldChunkWait`); none on a Device with no
    /// Library yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_chunk_wait: Option<OldChunkWait>,
    /// The Devices asking to join this Library now, as `Event::JoinAsked`
    /// says them, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins_asked: Vec<JoinAsking>,
    /// The requests to join this Device made since the last `join`, and
    /// takeover waits still running, oldest first, as `Event::JoinChanged`
    /// says them. Also on a Device with no Library yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins_out: Vec<JoinOut>,
    /// The `Pushed::seq` of the last event sent when this was read: events
    /// up to it are already in it (ADR 0026). `Client::status` keeps it,
    /// and `Client::next_event` skips them. It counts only within one run
    /// of the Agent, `events_run`.
    #[serde(default)]
    pub events_seq: u64,
    /// Names this run of the Agent: random, new each time it starts, when
    /// `events_seq` starts again from 0. A client that keeps a `seq` across
    /// connections compares this first, and throws the `seq` away when it
    /// differs.
    #[serde(default)]
    pub events_run: String,
}

/// The Versions with no Copy left that a Device of the Library reaches, which
/// is not to say that they wait: FriDrive cannot make their Copies again by
/// itself. They come about as a Device is removed, a Store is retired or a Copy
/// is found damaged; `Cost::versions_unreached` says before how many at
/// most a step adds. A Version whose Copies no change told of yet is not here. A Store unplugged and a Device asleep still reach theirs.
/// `ListFiles::unreached` lists the Files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreached {
    pub versions: u64,
    /// How many Files they are of, those in the Trash too.
    pub files: u64,
    /// How many of `Status::files_short` are among `files`, as another Version
    /// of theirs waits.
    pub waiting: u64,
    /// How many Files, those in the Trash left out, have their newest Version
    /// among these.
    pub newest: u64,
    /// How many Files in the Trash do. What is out of reach of the others is
    /// older.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub newest_trashed: u64,
    /// The Stores of Devices removed that hold some of them, which count again
    /// once a Device adds the Store.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<HeldThere>,
    /// How many Versions no such Store holds either, or none can read there,
    /// as the Device was removed before the Copy counted. What brings them back
    /// is a file with their very contents saved at their File's path again, or a
    /// Device that has not synced since and holds one still
    /// (`AlertKind::NoCopy`).
    pub gone: u64,
    /// How many of `newest` are among `gone`.
    pub newest_gone: u64,
}

/// How many of the Versions out of reach a Store holds (`Unreached`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldThere {
    /// Its id (`StoreStatus::id`).
    pub store: String,
    /// A Version can be in several.
    pub versions: u64,
}

/// The most problems `status` and `Event::HealthChanged` list; the
/// `problems` call lists them all.
pub const PROBLEMS_LISTED: usize = 50;

/// Parameters of the `problems` call, always read a page at a time as
/// `ListFiles` says: with no `after`, or no params, the first page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemsPage {
    /// The `next` of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Result of the `problems` call: a page of everything wrong on this Device,
/// as `Status::why_incomplete` lists the first of it and in the same order.
/// How much there is, is `Status::problems_total`. `Event::HealthChanged`
/// tells only of the first and of how many there are, so a client showing
/// the rest also reads it again now and then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemList {
    pub problems: Vec<Problem>,
    /// Where the next page starts, when more follow (`ListFiles`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// As `Status::events_seq`.
    #[serde(default)]
    pub events_seq: u64,
    /// As `Status::events_run`.
    #[serde(default)]
    pub events_run: String,
}

/// Something added that is not fully watched, or another thing wrong on
/// this Device, as `status` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    #[serde(default)]
    pub kind: ProblemKind,
    /// The watched folder, or the folder or File in one, it is about; or
    /// the Agent's own file, for `TakeoverUnreadable`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_path::option"
    )]
    pub path: Option<PathBuf>,
    /// The Device it is about, by its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// In English, as `Status::problems` says it.
    pub what: String,
}

/// What is not fully watched, or else wrong. The next step follows from
/// the kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// The folder watcher has stopped; nothing is recorded until the Agent
    /// starts again.
    WatcherStopped,
    /// `Problem::path` cannot be watched, or, without a path, no folder
    /// can; the Agent tries again.
    CannotWatch,
    /// The watched folder `Problem::path` is missing, or another disk is
    /// there; once the right one is, `add` it again.
    FolderMissing,
    /// The folder `Problem::path` cannot be listed.
    CannotList,
    /// The File `Problem::path` cannot be recorded.
    CannotRecord,
    /// The File `Problem::path` keeps changing; it is recorded once it
    /// stops long enough to be read whole.
    KeepsChanging,
    /// `Problem::device` says this Device was removed from the Library; if
    /// so, it stops once it sees the removal, and can then join again as a
    /// new Device.
    RemovedBy,
    /// The Agent's file `Problem::path`, which says what a recovered Device
    /// waits to take over (`Takeover`), cannot be read, so
    /// `Status::takeover` is none. While it is there this Device releases
    /// no Copy and writes to no other Device's Store. The Agent never
    /// removes it. The user, in this order:
    /// - has each Device that still runs but does not sync with this one
    ///   approve it (`invite` there, `join` here, `approve` there); one that
    ///   has itself stopped (`Status::why_stopped`) cannot before it joined
    ///   again;
    /// - removes each Device gone for good (`remove_device`), never one that
    ///   still runs, which may not learn of it;
    /// - adds the Stores a removed Device reached (`add_proton_store`,
    ///   `add_store`);
    /// - only then moves the file away: moved before, Copies on Devices that
    ///   are gone count.
    ///
    /// Not said while this Device is stopped, as joining again is then all
    /// it needs.
    TakeoverUnreadable,
    /// `Problem::device` says this Device is not approved in the Library,
    /// and no Device it knows approved it, so the two do not sync and
    /// nothing will end that by itself: this Device recovered the Library,
    /// and that one still runs. Not said while `Status::takeover` waits for
    /// its code or cannot be read, which say what to do.
    ///
    /// That Device approves this one (`invite` there, `join` here, `approve`
    /// there), once it has joined again if it has itself stopped. It gives
    /// up the Stores both reach, which this one keeps. It is never removed
    /// while it still runs: it would not learn of it, and would keep
    /// writing to its Stores.
    NotApprovedBy,
    /// A kind this client does not know, from a newer Agent.
    #[default]
    #[serde(other)]
    Other,
}

/// Space the Vault keeps, as it held the chunks before it counted its
/// writes, until the Catalog is shown to lack no change of this Device's
/// that another Catalog holds, and the old chunk wait has gone by since
/// (ADR 0027): of Versions let go, and of chunks no Version names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pinned {
    /// How many Versions let go wait on it.
    pub versions: u64,
    #[serde(default)]
    pub why: PinnedWhy,
    /// The Device it waits on, by its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The Store it waits on, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    /// How many old chunks no Version names, as a crash or a torn read
    /// leaves, wait on it too, as counted once a run; none until counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunks: Option<u64>,
    /// With `PinnedWhy::WaitingForTime`, when they start to go, in ms
    /// since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_at_ms: Option<u64>,
    /// In English.
    pub what: String,
}

/// How long after the Catalog is shown whole the Vault waits before it
/// frees old pinned chunks and what crashes left (ADR 0027): kept by each
/// Device for its own Vault, as `status` reports it and `set_old_chunk_wait`
/// sets it. `{"days": 30}`, or `{"never": true}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OldChunkWait {
    /// From `OldChunkWait::MIN_DAYS` to `OldChunkWait::MAX_DAYS`; left out
    /// with `never`.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub days: u32,
    /// They are never freed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub never: bool,
}

impl OldChunkWait {
    /// The shortest wait in days: a rollback needs time to show.
    pub const MIN_DAYS: u32 = 1;
    /// The longest wait in days.
    pub const MAX_DAYS: u32 = 3650;
    /// The wait until one is set.
    pub const DEFAULT: OldChunkWait = OldChunkWait {
        days: 30,
        never: false,
    };
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// Why the Catalog is not shown whole yet. Each but `Other` stays until
/// what it names changes: a Device syncs, a Store is reached, and so on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinnedWhy {
    /// This Device stopped writing.
    Stopped,
    /// The Catalog lacks changes it held when it was last shown whole, as
    /// when restored from a backup: the space stays kept for good.
    Behind,
    /// `Pinned::device` has not synced with this Device, as asked by it,
    /// since the Agent started, or runs a FriDrive from before #171.
    DeviceNotShown,
    /// `Pinned::device` was seen, but the Catalog does not name it.
    DeviceUnknown,
    /// `Pinned::device` was removed, by another Device or from a Vault
    /// another Device had before: it may hold a change this Catalog lacks.
    DeviceRemoved,
    /// `Pinned::store` was seen, but the Catalog does not name it.
    StoreUnknown,
    /// The Catalog was shown whole; the space goes at `Pinned::free_at_ms`,
    /// once the old chunk wait has gone by.
    WaitingForTime,
    /// The Catalog was shown whole, but the old chunk wait is set to never.
    WaitIsNever,
    /// More Devices asked to sync since the Agent started than it keeps.
    HeardTooMany,
    /// The clock was set back to well before the Catalog was shown whole:
    /// it must be shown whole again, and the wait starts again.
    ClockSetBack,
    /// A Store could not be read, or a kind this client does not know.
    #[default]
    #[serde(other)]
    Other,
}

/// Why this Device stopped writing, and what the user can do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    #[serde(default)]
    pub kind: StopKind,
    /// What the user can do: join again through another Device, or, with
    /// none left, recover from the Stores.
    pub next: Next,
}

/// Why this Device stopped writing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopKind {
    /// Its Catalog was rolled back, as when restored from a backup, so it
    /// stopped rather than reuse its change numbers.
    RolledBack,
    /// Another Device removed it from the Library.
    Removed,
    /// The Device that let it in was removed before it did, so no
    /// approval of it counts.
    NotApproved,
    /// A kind this client does not know, from a newer Agent.
    #[default]
    #[serde(other)]
    Other,
}

/// A step the user can take next, as data, for each client to word and
/// offer in its own way: no Agent reply names a `fri` command (ADR 0026).
/// Each names the call that takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Next {
    /// Ask to join the Library: an `invite` on one of `through`, by their
    /// keys (any Device of the Library when empty), `join` here with its
    /// ticket, then `approve` there.
    Join {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        through: Vec<String>,
    },
    /// Rebuild the Library here from its Stores with the Recovery phrase
    /// (`recover`).
    Recover,
    /// `approve` the request with `code`, naming no Device it replaces.
    Approve { code: String },
    /// `approve` the request with `code`, naming the Device it replaces,
    /// by its key, as `Approve::replacing`.
    ApproveReplacing { code: String, replacing: String },
    /// Remove this Device from the Library, by its key (`remove_device`).
    RemoveDevice { device: String },
    /// Retire this Store, by its id, losing the Versions only it holds
    /// (`remove_store` with `lost`).
    RemoveStoreLost { store: String },
    /// Download the File at this path (`get`), then try again.
    Get {
        #[serde(with = "wire_path")]
        file: PathBuf,
    },
    /// List the Versions of the File at this path (`versions`).
    Versions {
        #[serde(with = "wire_path")]
        file: PathBuf,
    },
    /// Add a folder on an external disk as a Store (`add_store`): a
    /// Store, of the kind of media external disk.
    AddStore,
    /// Add a folder in Proton Drive as a Store (`add_proton_store`): a
    /// Store, offsite, of the kind of media cloud.
    AddProtonStore,
    /// Add another Device to the Library (`invite` here, `join` there with
    /// its ticket, then `approve` here): a Store, its Vault, of the kind
    /// of media Device disk.
    Invite,
    /// A step this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

/// A Device asking to join this Library, as `status` lists it and
/// `Event::JoinAsked` tells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinAsking {
    /// Names this very request, and no other, also not one that the same
    /// Device makes later: `Approve::request`, `Refuse::request` and `CostOf::Joining` take
    /// it.
    pub id: String,
    /// The Device asking, by its key.
    pub device: String,
    /// The Device it joins in place of, by its key, if any: approving it
    /// removes that Device, and `approve` names it (`Approve::replacing`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// The code the Device asking shows, as `123-456`, which `approve`
    /// takes. Show it for the user to compare with that Device's before
    /// approving: a request made by anyone else shows another code. Empty
    /// from an Agent before this field.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// A recovered Device asking to be approved for its takeover (ADR
    /// 0023), whose code is its takeover's.
    #[serde(default, skip_serializing_if = "is_false")]
    pub recovered: bool,
    /// When `recovered`: the Stores this Device reaches that approving it
    /// gives up to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gives_up: Vec<TakenStore>,
    /// When it asked, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub asked_ms: u64,
    /// When the request lapses unless approved or refused first.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub until_ms: u64,
    /// The invite whose ticket it asked with (`Invite::id`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub invite: String,
}

/// A request to join another Device's Library, or to be approved by
/// another Device for a takeover (ADR 0023), that this Device made, as
/// `status` lists it and `Event::JoinChanged` tells it. It is listed until
/// the next request is made, outcome included, so a client that went
/// away meanwhile finds how it ended; not across a restart of the Agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinOut {
    /// Names the request within this run of the Agent (`events_run`).
    pub id: String,
    pub state: JoinState,
    /// The Device asked, by its key.
    pub device: String,
    /// The code to approve it with there, as `123-456`, once it is held
    /// there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// The Device this one joins in place of, by its key, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// Asked as a recovered Device, to be approved for its takeover.
    #[serde(default, skip_serializing_if = "is_false")]
    pub recovered: bool,
    /// When it took its state, in milliseconds since the Unix epoch.
    pub since_ms: u64,
    /// `refused`: why, with its `reason` (`join_refused`, `join_lapsed`,
    /// `cancelled`, `join_failed` and the rest) as `join_finish` would end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

/// Where a request to join this Device made stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinState {
    /// Being made: the Device asked does not hold it yet.
    Asked,
    /// Held by the Device asked, for the user to approve there with
    /// `code`; a cancel of `join_finish`, or a new `join`, drops it.
    Waiting,
    /// A recovered Device's request held by the Device asked (ADR 0023):
    /// nothing here stops it, as that Device gives up its Stores as it
    /// approves, before this one hears of it.
    TakeoverWaiting,
    /// Approved: the Library is here (it then catches up, as
    /// `SyncStatus::catching_up` says), or the takeover was done.
    Approved,
    /// It did not go through: `error` says why.
    Refused,
    /// A state this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

/// The most Files `status` lists in `Status::short`; `short_files` lists
/// them all.
pub const SHORT_LISTED: usize = 5;

/// A File short of the Rule, as `status` lists it. Each count is the
/// fewest any of its short Versions has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortFile {
    /// The File's id (`FileEntry::id`), which `versions` takes; empty from
    /// an Agent before ids.
    #[serde(default)]
    pub id: String,
    /// Where it is, or, once no longer at any path, where its newest
    /// Version was made.
    #[serde(with = "wire_path")]
    pub path: PathBuf,
    /// Copies held.
    pub copies: u32,
    /// Kinds of media among the Stores holding them.
    pub media: u32,
    /// Offsite Copies held.
    pub offsite: u32,
    /// When it is short only because the Device that must act is asleep
    /// or unreached: that Device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<WaitsFor>,
    /// A Store whose Copy of it has waited over a day, untried, as on a
    /// disk unplugged for good or full: the next Store takes the Copy
    /// instead (ADR 0022, P4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_in: Option<WaitedIn>,
}

/// A Store a short File's Copy has waited in over a day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitedIn {
    /// The Store's id (`StoreStatus::id`); empty from an Agent before ids.
    #[serde(default)]
    pub id: String,
    /// The Store's place and kind in English: its path or Proton Drive
    /// folder followed by `(local disk)` or `(Proton Drive)`, such as
    /// `/media/b (local disk)`, or `the Vault`.
    pub store: String,
    /// The Device that reaches it, by its key.
    pub device: String,
}

/// The Device a short File waits for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitsFor {
    /// The Device, by its key.
    pub device: String,
    /// When this Device last synced with it; milliseconds since the Unix
    /// epoch. `None` if it never has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<u64>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// No Library on this Device yet; the `init` call creates one.
    NoLibrary,
    Ok,
    /// Something added is not fully watched, or something else is wrong;
    /// see `Status::problems`.
    Incomplete,
    /// This Device stopped writing to the Library, as when its Catalog was
    /// restored from a backup or another Device removed it; see
    /// `Status::stopped`. It records nothing until it joins again.
    Stopped,
    /// A health this client does not know, from a newer Agent.
    #[serde(other)]
    Other,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub jsonrpc: String,
    pub id: Value,
    pub method: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

/// A JSON-RPC notification the Agent pushes: an `Event`, numbered.
#[derive(Debug, Serialize, Deserialize)]
pub struct Notification {
    pub jsonrpc: String,
    pub method: String,
    pub params: Pushed,
}

/// An event as pushed: `{"seq": 7, "event": "alert_cleared", ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pushed {
    /// Counts up from 1 with every event the Agent sends, whichever
    /// clients hear it, within one run of the Agent (`Status::events_run`):
    /// it starts again when the Agent restarts, so it means nothing across
    /// a reconnection without that check. An event whose `seq` is at most the
    /// `Status::events_seq` of a `status` read after it is already in that
    /// `status`, and older: it is skipped. `Event::Missed` has 0 and is
    /// never skipped.
    pub seq: u64,
    #[serde(flatten)]
    pub event: Event,
}

impl Notification {
    pub fn pushed(pushed: Pushed) -> Self {
        Notification {
            jsonrpc: "2.0".into(),
            method: method::EVENT.into(),
            params: pushed,
        }
    }
}

impl Response {
    pub fn ok(id: Value, result: Value) -> Self {
        Response {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, error: RpcError) -> Self {
        Response {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    /// In English; it names no `fri` command (ADR 0026).
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Box<ErrorData>>,
}

/// What an error carries besides its code and message: which case it is,
/// what it is about, and the step to take, if any (ADR 0026). Each field
/// beside `reason` is there only where the reason's docs name it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorData {
    /// Which case it is, of the many one code covers. Every error the
    /// Agent sends names one.
    #[serde(default, skip_serializing_if = "Reason::is_other")]
    pub reason: Reason,
    /// What the user can do about it, when there is a step to take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Next>,
    /// The path it is about, as its reason says.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_path::option"
    )]
    pub path: Option<PathBuf>,
    /// The Store it is about, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    /// The Device it is about, by its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// What a name or the start of an id given fits, more than one, by
    /// their ids or keys, for the user to pick from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    /// How many Versions it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versions: Option<u64>,
    /// The Version it is about, by its id (`VersionEntry::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// When the Version it is about was recorded, in milliseconds since
    /// the Unix epoch (`VersionEntry::recorded_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_ms: Option<u64>,
    /// The positions of words of the Recovery phrase it is about, counted
    /// from 1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<u32>,
    /// The versions of the protocol the Agent speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocols: Option<ProtocolRange>,
    /// Which side to update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<Update>,
    /// The days a wait may be, and its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_range: Option<DaysRange>,
}

/// The days a wait may be, and the one it is until set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaysRange {
    pub min: u32,
    pub max: u32,
    pub default: u32,
}

/// Which case an error is, of the many its code covers: stable, so a
/// client can point at the field at fault or offer the fix, and word it in
/// its own language (ADR 0026). What each comes with in `ErrorData` is
/// said beside it; `path` is the path given unless said otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    // The request itself.
    /// The line is not JSON (`PARSE_ERROR`).
    NotJson,
    /// The line is JSON but not a JSON-RPC 2.0 request (`INVALID_REQUEST`).
    NotJsonRpc,
    /// The line is over the length the Agent reads (`INVALID_REQUEST`).
    TooLong,
    /// No such method (`METHOD_NOT_FOUND`).
    UnknownMethod,
    /// The parameters do not fit the method (`INVALID_PARAMS`).
    BadParams,
    /// A list call's `after` is no cursor that call gave (`INVALID_PARAMS`).
    BadCursor,
    /// The whole list asked for does not fit in one reply: it is read a
    /// page at a time (`ListFiles`; `INVALID_PARAMS`).
    NeedsPaging,

    // The Library.
    /// There is no Library on this Device yet (`NO_LIBRARY`).
    NoLibrary,
    /// This Device already has a Library (`LIBRARY_EXISTS`).
    LibraryExists,

    // A folder or place given.
    /// Not an absolute path.
    NotAbsolute,
    /// It cannot be opened, as when it is not there.
    CannotOpen,
    /// Not a folder; `path` is the folder that should be one.
    NotAFolder,
    /// In or around FriDrive's own storage.
    OwnStorage,
    /// It overlaps a Store of this Device: `store`, and its folder as
    /// `path`.
    OverlapsStore,
    /// It overlaps a watched folder, as `path`.
    OverlapsWatchedFolder,
    /// `path` is not a watched folder (`remove_folder`; `NOT_FOUND`).
    NoSuchFolder,
    /// On the same disk as this Device's Vault, its system or another of
    /// its Stores; asking for a Store on the same disk adds it anyway.
    SameDisk,
    /// It was a Store of this Library, retired since: `store`.
    RetiredStore,
    /// It is already a Store of this Library, which another Device
    /// reaches: `store`, `device`.
    StoreOfAnotherDevice,
    /// It is a Store of this Library that another Device added, whose
    /// record has not reached this Device yet (`BUSY`): `store`, `device`.
    StoreNotHereYet,
    /// It holds the marker of another Library's Store.
    OtherLibraryStore,
    /// It is not there, or its marker cannot be read, as on a disk not
    /// connected (as `FailingKind::NotThere`).
    StoreNotThere,
    /// Its disk takes no writes: mounted read-only, or this user may not
    /// write there (as `FailingKind::TakesNoWrites`).
    TakesNoWrites,
    /// Its disk has no room left (as `FailingKind::Full`).
    StoreFull,
    /// It cannot be used as a Store for another reason, said in words, as
    /// when the Proton Drive CLI refused it (as `FailingKind::Other`).
    StoreUnusable,
    /// The Proton Drive CLI has no session (`SIGNED_OUT`): sign it in
    /// with `proton_sign_in`, then try again.
    SignedOut,
    /// `proton_sign_in` did not sign the CLI in: the sign-in was not
    /// finished in time, or the CLI failed or is not there, as said in
    /// words (`SIGNED_OUT`).
    SignInFailed,
    /// Something is already there.
    AlreadyExists,
    /// It names no file, such as `/`.
    NamesNoFile,
    /// It cannot be written.
    CannotWrite,

    // The Rule.
    /// The Rule asked for cannot hold, such as 0 Copies.
    BadRule,
    /// `set_old_chunk_wait` asked for a wait out of range: `days_range`.
    BadOldChunkWait,

    // Devices, Stores and questions named.
    /// No Device of the Library fits what was given (`NOT_FOUND`).
    NoSuchDevice,
    /// The Device asked cannot remove itself: `device`.
    RemovesItself,
    /// A Device's name cannot be that: empty, over 64 characters, or with
    /// a control character such as a line break (`rename_device`).
    BadName,
    /// What was given fits more than one: `candidates`.
    Ambiguous,
    /// The start of a Device's key or a Store's id given to remove it is
    /// shorter than `REMOVAL_START` characters (`INVALID_PARAMS`).
    TooShort,
    /// No Store of the Library fits what was given (`NOT_FOUND`).
    NoSuchStore,
    /// A Vault is not retired; its Device is removed instead: `store`,
    /// `device`.
    VaultNotRetired,
    /// The Store holds the only Copy of some Versions, lost if it is
    /// retired: `store`, `versions`.
    OnlyCopies,
    /// No question in the Review queue fits what was given (`NOT_FOUND`).
    NoSuchQuestion,

    // Files and Versions.
    /// FriDrive has no File at `path` (`NOT_FOUND`).
    NoSuchFile,
    /// FriDrive has no Version of the File at `path` at the time asked
    /// (`NOT_FOUND`). Asked by time, of a File with Versions, its earliest
    /// Version comes with it, as `version` and `recorded_ms`.
    NoSuchVersion,
    /// `path` is in no watched folder (`NOT_FOUND`).
    NotInWatchedFolder,
    /// The file at `path` here is not the File FriDrive lists there,
    /// which is at the path as said in words, if any (`NOT_FOUND`).
    NotTheListedFile,
    /// The File asked for by its id is not at `path` now: another took its
    /// place, also while it is in the Trash, or it was renamed or moved
    /// (`NOT_FOUND`).
    FileNotThere,
    /// The Version asked for is not on this Device (`NOT_FOUND`):
    /// `version` and `recorded_ms`.
    NotOnDevice,
    /// The file at `path` is being written; try again once it stops
    /// (`BUSY`).
    BeingWritten,
    /// The file at `path` changed since the folder it is in became skipped
    /// (`SkippedKind::CacheFolder`), so what is there is not recorded and is
    /// not overwritten (`INVALID_PARAMS`).
    FolderSkipped,
    /// The watched folder `path` is missing (`BUSY`).
    WatchedFolderMissing,
    /// The disk the file at `path` was on is not connected (`BUSY`).
    DiskMissing,
    /// The file at `path` changed while it was being written to; try again
    /// (`BUSY`).
    ChangedMeanwhile,
    /// A File, the one at `path` if given, has a newer Version than the one
    /// it was asked to have still, or went to the Trash; or what the person
    /// was shown (`seen`) is no longer so (`BUSY`).
    ChangedSince,
    /// `path` is no longer a file, as when a folder took its place
    /// (`INVALID_PARAMS`).
    NotAFile,
    /// No Device or Store holding it could be reached (`UNREACHABLE`).
    Unreachable,

    // Joining and recovering.
    /// No Device is asking to join with the code given (`NOT_FOUND`).
    NoSuchJoinRequest,
    /// No join request of this Device is out (`JOIN_FAILED`).
    NoJoinRequestOut,
    /// The code was already typed back here (`JOIN_FAILED`).
    AlreadyTypedBack,
    /// No Device asks to join with the code given to `approve`, and whether
    /// it is this recovered Device's own cannot be told, as its file, `path`,
    /// cannot be read (`JOIN_FAILED`); see `ProblemKind::TakeoverUnreadable`.
    TakeoverUnreadable,
    /// This recovered Device's request to the Device named is still
    /// waiting there, to be approved with its code (`JOIN_FAILED`).
    AlreadyAsked,
    /// The request replaces no Device, though one was named
    /// (`JOIN_FAILED`).
    ReplacesNone,
    /// The request replaces a Device, `device`, which was not named or
    /// not named rightly (`JOIN_FAILED`).
    ReplacesDevice,
    /// The join did not go through, as said in words (`JOIN_FAILED`).
    JoinFailed,
    /// The Device asked turned the request away (`refuse`) (`JOIN_FAILED`).
    JoinRefused,
    /// The request was neither approved nor refused in time, or the
    /// invite it came with ran out first (`JOIN_FAILED`).
    JoinLapsed,
    /// Not a Recovery phrase (`RECOVER_FAILED`).
    NotAPhrase,
    /// Words typed back to `confirm_phrase` are wrong or missing: those at
    /// `positions`, to ask again; the phrase stays unconfirmed
    /// (`INVALID_PARAMS`).
    WrongWords,
    /// The recovery did not go through, as said in words
    /// (`RECOVER_FAILED`).
    RecoverFailed,

    // Operations.
    /// The operation was stopped by `cancel`, or by its connection
    /// closing, having changed nothing (`CANCELLED`).
    Cancelled,
    /// `start` was given a method that is not a long call
    /// (`INVALID_PARAMS`).
    NotAnOperation,
    /// The call runs only as an operation, by `start`, as a plain call
    /// could not tell what it needs to, such as the page to sign in at
    /// (`INVALID_PARAMS`).
    StartOnly,
    /// No operation this connection started and still running has the id
    /// given (`NOT_FOUND`).
    NoSuchOperation,
    /// The connection already runs as many calls as it may; try again
    /// once one ends (`BUSY`).
    TooManyCalls,

    // The connection.
    /// The Agent and the client share no version of the protocol: the
    /// Agent's are `protocols`, and `update` says which side to update
    /// (`WRONG_PROTOCOL`).
    WrongProtocol,

    // The Agent itself.
    /// Watching folders has stopped (`INTERNAL`).
    WatcherStopped,
    /// The Library changed while the call ran (`INTERNAL`).
    LibraryChanged,
    /// The reply, or how an operation ended, does not fit in one line
    /// (`MAX_LINE`), so this error takes its place: a fault in FriDrive
    /// (`INTERNAL`). What was asked may be done.
    ReplyTooLong,
    /// Something failed inside the Agent, as said in words (`INTERNAL`).
    Internal,

    /// A reason this client does not know, from a newer Agent, or none.
    #[default]
    #[serde(other)]
    Other,
}

impl Reason {
    fn is_other(&self) -> bool {
        *self == Reason::Other
    }
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn data_mut(&mut self) -> &mut ErrorData {
        self.data.get_or_insert_with(Box::default)
    }

    /// This error, as the case `reason`.
    pub fn because(mut self, reason: Reason) -> RpcError {
        self.data_mut().reason = reason;
        self
    }

    /// This error, with `next` as the step the user can take.
    pub fn next(mut self, next: Next) -> RpcError {
        self.data_mut().next = Some(next);
        self
    }

    /// This error, about the path `path`.
    pub fn path(mut self, path: impl Into<PathBuf>) -> RpcError {
        self.data_mut().path = Some(path.into());
        self
    }

    /// This error, about the Store `store`, by its id.
    pub fn store(mut self, store: impl ToString) -> RpcError {
        self.data_mut().store = Some(store.to_string());
        self
    }

    /// This error, about the Device `device`, by its key.
    pub fn device(mut self, device: impl ToString) -> RpcError {
        self.data_mut().device = Some(device.to_string());
        self
    }

    /// This error, with what a name given fits.
    pub fn candidates(mut self, candidates: Vec<String>) -> RpcError {
        self.data_mut().candidates = candidates;
        self
    }

    /// This error, about `versions` Versions.
    pub fn versions(mut self, versions: u64) -> RpcError {
        self.data_mut().versions = Some(versions);
        self
    }

    /// This error, about the Version with this id, recorded at
    /// `recorded_ms`.
    pub fn version(mut self, version: impl ToString, recorded_ms: u64) -> RpcError {
        let data = self.data_mut();
        data.version = Some(version.to_string());
        data.recorded_ms = Some(recorded_ms);
        self
    }

    /// This error, about the words of the Recovery phrase at `positions`.
    pub fn positions(mut self, positions: Vec<u32>) -> RpcError {
        self.data_mut().positions = positions;
        self
    }

    /// The refusal of a client speaking `client` by an Agent speaking
    /// `agent`, as `update` says which to update.
    pub fn wrong_protocol(agent: ProtocolRange, client: ProtocolRange, update: Update) -> RpcError {
        let mut error = RpcError::new(
            RpcError::WRONG_PROTOCOL,
            format!(
                "the Agent speaks {agent} but this client speaks {client}; update {}",
                match update {
                    Update::Agent => "the Agent",
                    Update::Client => "this client",
                    Update::Other => "one of them",
                }
            ),
        )
        .because(Reason::WrongProtocol);
        let data = error.data_mut();
        data.protocols = Some(agent);
        data.update = Some(update);
        error
    }

    /// The positions of words of the Recovery phrase the error is about.
    pub fn phrase_positions(&self) -> &[u32] {
        self.data.as_ref().map_or(&[], |d| &d.positions)
    }

    /// Which case the error is; `Reason::Other` if it names none.
    pub fn reason(&self) -> Reason {
        self.data.as_ref().map_or(Reason::Other, |d| d.reason)
    }

    /// The step the user can take, if the error names one.
    pub fn next_step(&self) -> Option<&Next> {
        self.data.as_ref()?.next.as_ref()
    }

    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    /// `init`, `join` or `recover` on a Device that already has a Library,
    /// one that has not stopped for `join` and `recover`.
    pub const LIBRARY_EXISTS: i64 = -32001;
    /// A call that needs a Library, on a Device without one.
    pub const NO_LIBRARY: i64 = -32002;
    /// No File at the path asked for, or no Version of it at the time asked for.
    pub const NOT_FOUND: i64 = -32003;
    /// Not possible right now: the File is being written, or its watched
    /// folder is missing, or a Store to add is another Device's whose
    /// record has not reached this one; try again later.
    pub const BUSY: i64 = -32004;
    /// A join that did not go through: the other Device could not be
    /// reached, refused the connection, or the request was not approved.
    pub const JOIN_FAILED: i64 = -32005;
    /// No Device that holds what was asked for could be reached.
    pub const UNREACHABLE: i64 = -32006;
    /// A recovery that did not go through: the Recovery phrase is wrong, or
    /// a folder given is not one of its Library's Stores. Nothing changed.
    pub const RECOVER_FAILED: i64 = -32007;
    /// The Proton Drive CLI has no session; the user signs in, in the
    /// browser, through `proton_sign_in`, and the client then makes the
    /// call that failed again, unchanged: one refused this way changed
    /// nothing a second one would not do the same (ADR 0026, point 14).
    pub const SIGNED_OUT: i64 = -32008;
    /// The operation was cancelled and changed nothing.
    pub const CANCELLED: i64 = -32009;
    /// The Agent and the client share no version of the protocol.
    pub const WRONG_PROTOCOL: i64 = -32010;
}

#[derive(Debug)]
pub enum ClientError {
    /// No Agent is listening at this socket.
    NotRunning(PathBuf),
    Io(std::io::Error),
    Rpc(RpcError),
    BadReply(String),
    /// The socket path cannot be used.
    BadSocket(String),
    /// The Agent and this client share no version of the protocol: the
    /// Agent speaks `agent`, and `update` says which side to update.
    WrongProtocol {
        agent: ProtocolRange,
        update: Update,
    },
    /// The Agent did not answer a plain call within this long
    /// (`CALL_TIMEOUT`); the call may still complete.
    NoAnswer(std::time::Duration),
    /// An earlier call on this connection was not answered in time, so it
    /// takes no more calls; a new connection does.
    Unanswered,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::NotRunning(path) => {
                write!(
                    f,
                    "the FriDrive Agent is not running (no socket at {})",
                    path.display()
                )
            }
            ClientError::BadSocket(why) => write!(f, "{why}"),
            ClientError::Io(e) => write!(f, "talking to the Agent failed: {e}"),
            ClientError::Rpc(e) => write!(f, "{} (code {})", e.message, e.code),
            ClientError::WrongProtocol { agent, update } => write!(
                f,
                "{}",
                RpcError::wrong_protocol(*agent, ProtocolRange::OURS, *update).message
            ),
            ClientError::BadReply(why) => write!(f, "the Agent sent a reply we cannot read: {why}"),
            ClientError::NoAnswer(waited) => write!(
                f,
                "the FriDrive Agent did not answer within {} seconds: it may be busy with \
                 a long call, such as a recovery, or stuck; what was asked may still be done",
                waited.as_secs()
            ),
            ClientError::Unanswered => write!(
                f,
                "an earlier call to the FriDrive Agent was not answered in time, so this \
                 connection takes no more; connect again"
            ),
        }
    }
}

impl std::error::Error for ClientError {}

/// A connection to the Agent.
pub struct Client {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    next_id: u64,
    /// Events that came while a call waited for its reply, oldest first,
    /// at most `QUEUED_EVENTS`.
    events: std::collections::VecDeque<Pushed>,
    /// `Status::events_seq` of the last `status` read: events up to it
    /// are already shown by it.
    read_at: u64,
    /// How the operations that ended while nothing waited for them ended,
    /// by id, until `wait` takes them.
    ended: std::collections::HashMap<String, Result<Value, RpcError>>,
    /// Whether the Agent runs operations, once asked (`knows_operations`).
    operations: Option<bool>,
    /// The version of the protocol this connection speaks (`hello`).
    protocol: u32,
    /// How long a plain call waits for its reply (`CALL_TIMEOUT`).
    timeout: std::time::Duration,
    /// A call was not answered in time: the connection may be part way
    /// through a line, so it takes no more calls.
    timed_out: bool,
}

/// How long the `Client` waits for the reply to a plain call. Every call
/// that can take long is an operation, which replies at once (ADR 0026,
/// point 5) and is waited for without a limit; a plain call answered
/// this late is stuck in the Agent, or waits behind a long call holding
/// the Library, such as `recover`, and the client says so rather than
/// wait forever.
pub const CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The most events a `Client` keeps while calls wait; past it the oldest
/// make way for one `Event::Missed`.
const QUEUED_EVENTS: usize = 1024;

/// One message from the Agent: the reply to a call, or an event.
enum Incoming {
    Reply(Response),
    Event(Box<Pushed>),
}

impl Client {
    pub async fn connect(socket: &Path) -> Result<Client, ClientError> {
        check_socket_path(socket).map_err(ClientError::BadSocket)?;
        let stream = UnixStream::connect(socket)
            .await
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                    ClientError::NotRunning(socket.to_owned())
                }
                _ => ClientError::Io(e),
            })?;
        let (read, writer) = stream.into_split();
        let mut client = Client {
            reader: BufReader::new(read),
            writer,
            next_id: 1,
            events: std::collections::VecDeque::new(),
            read_at: 0,
            ended: std::collections::HashMap::new(),
            operations: None,
            protocol: 0,
            timeout: CALL_TIMEOUT,
            timed_out: false,
        };
        let params = serde_json::to_value(HelloParams {
            protocols: Some(ProtocolRange::OURS),
        })
        .expect("serialises");
        let hello: Hello = match client.call(method::HELLO, params).await {
            // A refusal that says too little to name a side stays as sent.
            Err(ClientError::Rpc(e)) if e.reason() == Reason::WrongProtocol => {
                let data = e.data.as_deref();
                return Err(match data.map(|d| (d.protocols, d.update)) {
                    Some((Some(agent), Some(update))) => {
                        ClientError::WrongProtocol { agent, update }
                    }
                    _ => ClientError::Rpc(e),
                });
            }
            reply => reply?,
        };
        // An Agent from before ranges ignores the client's, and sends the
        // one version it speaks.
        if !ProtocolRange::OURS.contains(hello.protocol) {
            return Err(ClientError::WrongProtocol {
                agent: hello
                    .protocols
                    .unwrap_or(ProtocolRange::only(hello.protocol)),
                update: if hello.protocol < OLDEST_PROTOCOL {
                    Update::Agent
                } else {
                    Update::Client
                },
            });
        }
        client.protocol = hello.protocol;
        Ok(client)
    }

    /// The version of the protocol this connection speaks: the newest the
    /// Agent and this client both speak.
    pub fn protocol(&self) -> u32 {
        self.protocol
    }

    /// How long each plain call waits for its reply from now on, in
    /// place of `CALL_TIMEOUT`.
    pub fn set_timeout(&mut self, timeout: std::time::Duration) {
        self.timeout = timeout;
    }

    /// Makes a plain call and waits for its reply, at most as long as
    /// `set_timeout` says.
    pub async fn call<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<T, ClientError> {
        let timeout = self.timeout;
        self.call_within(method, params, Some(timeout)).await
    }

    async fn call_within<T: DeserializeOwned>(
        &mut self,
        method: &str,
        mut params: Value,
        within: Option<std::time::Duration>,
    ) -> Result<T, ClientError> {
        if self.timed_out {
            wipe(&mut params);
            return Err(ClientError::Unanswered);
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut request = Request {
            jsonrpc: "2.0".into(),
            id: id.into(),
            method: method.into(),
            params,
        };
        // Wiped once sent: a request can carry the Recovery phrase.
        let line = zeroize::Zeroizing::new(
            serde_json::to_string(&request).expect("a request always serialises"),
        );
        wipe(&mut request.params);
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(ClientError::Io)?;
        self.writer
            .write_all(b"\n")
            .await
            .map_err(ClientError::Io)?;

        // Events that come first wait for `next_event`.
        let replied = async {
            loop {
                match self.incoming().await? {
                    Incoming::Reply(response) => break Ok::<_, ClientError>(response),
                    Incoming::Event(pushed) => self.keep(*pushed),
                }
            }
        };
        let response = match within {
            None => replied.await?,
            Some(within) => match tokio::time::timeout(within, replied).await {
                Ok(replied) => replied?,
                Err(_) => {
                    self.timed_out = true;
                    return Err(ClientError::NoAnswer(within));
                }
            },
        };
        // Replies may come out of order (ADR 0026); this client waits for
        // each, so another's is a fault. One with no id refuses a line the
        // Agent could not read, which can only be this one.
        if response.id != id && !response.id.is_null() {
            return Err(ClientError::BadReply(format!(
                "a reply to call {} came while call {id} waited",
                response.id
            )));
        }
        if let Some(error) = response.error {
            return Err(ClientError::Rpc(error));
        }
        serde_json::from_value(response.result.unwrap_or(Value::Null))
            .map_err(|e| ClientError::BadReply(e.to_string()))
    }

    /// Reads the next message from the Agent.
    async fn incoming(&mut self) -> Result<Incoming, ClientError> {
        // The line a call stopped waiting for may be part read.
        if self.timed_out {
            return Err(ClientError::Unanswered);
        }
        let line = match read_line(&mut self.reader).await.map_err(ClientError::Io)? {
            Line::Text(line) => line,
            Line::Closed => {
                return Err(ClientError::BadReply(
                    "the Agent closed the connection".into(),
                ));
            }
            Line::TooLong => return Err(ClientError::BadReply("the reply is too long".into())),
        };
        let message: Value =
            serde_json::from_slice(&line).map_err(|e| ClientError::BadReply(e.to_string()))?;
        let bad = |e: serde_json::Error| ClientError::BadReply(e.to_string());
        if message.get("id").is_none() {
            let notification: Notification = serde_json::from_value(message).map_err(bad)?;
            return Ok(Incoming::Event(Box::new(notification.params)));
        }
        serde_json::from_value(message)
            .map(Incoming::Reply)
            .map_err(bad)
    }

    /// Asks the Agent to push every event from now on (ADR 0026). Calls
    /// still work as before; `next_event` reads the events.
    pub async fn subscribe(&mut self) -> Result<(), ClientError> {
        self.call::<Value>(method::SUBSCRIBE, Value::Null)
            .await
            .map(drop)
    }

    /// Keeps an event that came while a call waited. An operation's end
    /// is kept for `wait`; its progress, which nothing watches meanwhile,
    /// is dropped.
    fn keep(&mut self, pushed: Pushed) {
        match pushed.event {
            Event::OperationEnded {
                operation,
                result,
                error,
            } => {
                let ended = match error {
                    Some(error) => Err(error),
                    None => Ok(result.unwrap_or(Value::Null)),
                };
                self.ended.insert(operation, ended);
                return;
            }
            Event::OperationProgress { .. } => return,
            _ => {}
        }
        if self.events.len() >= QUEUED_EVENTS {
            self.events.clear();
            self.events.push_back(Pushed {
                seq: 0,
                event: Event::Missed,
            });
        }
        self.events.push_back(pushed);
    }

    /// The next event, waiting for one; only after `subscribe`. Events
    /// the last `status` read already shows are skipped; an operation's
    /// end is kept for `wait`, and its progress dropped.
    pub async fn next_event(&mut self) -> Result<Event, ClientError> {
        loop {
            let pushed = match self.events.pop_front() {
                Some(pushed) => pushed,
                None => match self.incoming().await? {
                    Incoming::Event(pushed) => match pushed.event {
                        Event::OperationEnded { .. } | Event::OperationProgress { .. } => {
                            self.keep(*pushed);
                            continue;
                        }
                        _ => *pushed,
                    },
                    Incoming::Reply(_) => {
                        return Err(ClientError::BadReply("a reply came to no call".into()));
                    }
                },
            };
            if pushed.event == Event::Missed || pushed.seq > self.read_at {
                return Ok(pushed.event);
            }
        }
    }

    /// Starts `method` as an operation (ADR 0026): returns its id at once;
    /// `wait` follows it and `cancel` stops it.
    pub async fn start(&mut self, method: &str, params: Value) -> Result<String, ClientError> {
        let start = Start {
            method: method.into(),
            params,
        };
        let value = serde_json::to_value(&start).expect("serialises");
        // `start`'s parameters can carry the Recovery phrase; `call` wipes
        // what it sends.
        let mut start = start;
        wipe(&mut start.params);
        let started: Started = self.call(method::START, value).await?;
        Ok(started.operation)
    }

    /// Asks the operation `operation` to stop; whether it will, having
    /// changed nothing (`Cancelled::stopping`).
    pub async fn cancel(&mut self, operation: &str) -> Result<bool, ClientError> {
        let params = CancelOperation {
            operation: operation.into(),
        };
        let cancelled: Cancelled = self
            .call(
                method::CANCEL,
                serde_json::to_value(params).expect("serialises"),
            )
            .await?;
        Ok(cancelled.stopping)
    }

    /// Waits for the operation `operation` to end, telling `progress` how
    /// far it got along the way; returns what it ended with. Events of
    /// another kind wait for `next_event`.
    pub async fn wait<T: DeserializeOwned>(
        &mut self,
        operation: &str,
        mut progress: impl FnMut(Step, Option<u64>, Option<u64>),
    ) -> Result<T, ClientError> {
        self.follow(operation, |step, done, total, _| {
            progress(step, done, total)
        })
        .await
    }

    /// `wait`, telling `progress` also the page an operation names
    /// (`Event::OperationProgress::url`).
    async fn follow<T: DeserializeOwned>(
        &mut self,
        operation: &str,
        mut progress: impl FnMut(Step, Option<u64>, Option<u64>, Option<&str>),
    ) -> Result<T, ClientError> {
        let ended = loop {
            if let Some(ended) = self.ended.remove(operation) {
                break ended;
            }
            let pushed = match self.incoming().await? {
                Incoming::Event(pushed) => *pushed,
                Incoming::Reply(_) => {
                    return Err(ClientError::BadReply("a reply came to no call".into()));
                }
            };
            match pushed.event {
                Event::OperationProgress {
                    operation: of,
                    step,
                    done,
                    total,
                    url,
                } if of == operation => progress(step, done, total, url.as_deref()),
                _ => self.keep(pushed),
            }
        };
        let result = ended.map_err(ClientError::Rpc)?;
        serde_json::from_value(result).map_err(|e| ClientError::BadReply(e.to_string()))
    }

    /// `method` as an operation, waited for; made as a plain call to an
    /// Agent from before operations, which knows no `start`, or from
    /// before `method` was one, which refuses to start it
    /// (`Reason::NotAnOperation`), as one not restarted since `fri` was
    /// updated does for `restore`, `join` and `approve`. Whether it runs
    /// operations is asked first, so `recover`'s Recovery phrase never goes
    /// to an Agent that would drop it unwiped.
    async fn operation<T: DeserializeOwned>(
        &mut self,
        method: &str,
        mut params: Value,
    ) -> Result<T, ClientError> {
        let knows = match self.knows_operations().await {
            Ok(knows) => knows,
            Err(e) => {
                wipe(&mut params);
                return Err(e);
            }
        };
        // A long call made plainly may take as long as it takes.
        if !knows {
            return self.call_within(method, params, None).await;
        }
        // Kept for the plain call, and wiped if none is made.
        let mut kept = params.clone();
        match self.start(method, params).await {
            Ok(operation) => {
                wipe(&mut kept);
                self.wait(&operation, |_, _, _| {}).await
            }
            Err(ClientError::Rpc(e)) if e.reason() == Reason::NotAnOperation => {
                self.call_within(method, kept, None).await
            }
            Err(e) => {
                wipe(&mut kept);
                Err(e)
            }
        }
    }

    /// Whether the Agent runs operations: one from before knows no
    /// `cancel`. Asked once per connection, by cancelling none.
    async fn knows_operations(&mut self) -> Result<bool, ClientError> {
        if let Some(knows) = self.operations {
            return Ok(knows);
        }
        let knows = match self.cancel("").await {
            Err(ClientError::Rpc(e)) if e.code == RpcError::METHOD_NOT_FOUND => false,
            Ok(_) | Err(ClientError::Rpc(_)) => true,
            Err(e) => return Err(e),
        };
        self.operations = Some(knows);
        Ok(knows)
    }

    pub async fn status(&mut self) -> Result<Status, ClientError> {
        let status: Status = self.call(method::STATUS, Value::Null).await?;
        self.read_at = status.events_seq;
        Ok(status)
    }

    pub async fn init(&mut self) -> Result<Init, ClientError> {
        self.call(method::INIT, Value::Null).await
    }

    /// The folder watched; `None` from an Agent that returns nothing, as
    /// before ADR 0026's errors slice.
    pub async fn add(&mut self, folder: &Path) -> Result<Option<Watched>, ClientError> {
        let params = Add {
            folder: folder.to_owned(),
        };
        self.operation(
            method::ADD,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// Every watched folder, by path.
    pub async fn folders(&mut self) -> Result<FolderList, ClientError> {
        self.call(method::FOLDERS, Value::Null).await
    }

    /// Stops watching `folder`. An operation, as it waits for a scan that
    /// runs, such as that of the very folder.
    pub async fn remove_folder(&mut self, folder: &Path) -> Result<Unwatched, ClientError> {
        let params = RemoveFolder {
            folder: folder.to_owned(),
        };
        self.operation(
            method::REMOVE_FOLDER,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// The whole history of the File at `file`, read page by page.
    pub async fn versions(&mut self, file: &Path) -> Result<FileVersions, ClientError> {
        self.all_versions(VersionsOf {
            file: file.to_owned(),
            ..VersionsOf::default()
        })
        .await
    }

    /// The whole history of the File with this id (`FileEntry::id`), read
    /// page by page.
    pub async fn versions_by_id(&mut self, id: &str) -> Result<FileVersions, ClientError> {
        self.all_versions(VersionsOf {
            id: Some(id.to_owned()),
            ..VersionsOf::default()
        })
        .await
    }

    /// One page of a File's history, as `VersionsOf` asks.
    pub async fn versions_page(&mut self, of: VersionsOf) -> Result<FileVersions, ClientError> {
        self.call(
            method::VERSIONS,
            serde_json::to_value(of).expect("serialises"),
        )
        .await
    }

    async fn all_versions(&mut self, mut of: VersionsOf) -> Result<FileVersions, ClientError> {
        of.limit = Some(PAGE_MOST);
        let mut all = self.versions_page(of.clone()).await?;
        while let Some(after) = all.next.take() {
            same_page(&of.after, &after)?;
            of.after = Some(after);
            let mut page = self.versions_page(of.clone()).await?;
            all.versions.append(&mut page.versions);
            all.next = page.next;
        }
        Ok(all)
    }

    /// Restores the Version of `file` picked by `at_ms`, as `Restore` says.
    pub async fn restore(&mut self, file: &Path, at_ms: u64) -> Result<Restored, ClientError> {
        self.restore_as(Restore {
            file: file.to_owned(),
            at_ms: Some(at_ms),
            ..Restore::default()
        })
        .await
    }

    /// Restores the Version of `file` with this id (`VersionEntry::id`).
    pub async fn restore_version(
        &mut self,
        file: &Path,
        version: &str,
    ) -> Result<Restored, ClientError> {
        self.restore_as(Restore {
            file: file.to_owned(),
            version: Some(version.to_owned()),
            ..Restore::default()
        })
        .await
    }

    /// Restores as `params` say.
    pub async fn restore_as(&mut self, params: Restore) -> Result<Restored, ClientError> {
        self.operation(
            method::RESTORE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// The Store added; `None` from an Agent that returns nothing, as
    /// before ADR 0026's errors slice.
    pub async fn add_store(
        &mut self,
        folder: &Path,
        same_disk: bool,
    ) -> Result<Option<StoreAdded>, ClientError> {
        let params = AddStore {
            folder: folder.to_owned(),
            same_disk,
        };
        self.call(
            method::ADD_STORE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// The Store added; `None` from an Agent that returns nothing, as
    /// before ADR 0026's errors slice.
    pub async fn add_proton_store(
        &mut self,
        folder: &str,
    ) -> Result<Option<StoreAdded>, ClientError> {
        let params = AddProtonStore {
            folder: folder.to_owned(),
        };
        self.operation(
            method::ADD_PROTON_STORE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// Signs the Proton Drive CLI in through the Agent, which runs its
    /// `auth login`; ends once the user signed in, in the browser. `shown`
    /// is told the page to sign in at, for when no browser opened; a page
    /// told later takes the place of the one before. An
    /// Agent from before this call refuses it, with `METHOD_NOT_FOUND`
    /// (one from before operations, asked plainly) or, started,
    /// `Reason::NotAnOperation`.
    pub async fn proton_sign_in(&mut self, mut shown: impl FnMut(&str)) -> Result<(), ClientError> {
        if !self.knows_operations().await? {
            return self
                .call::<Value>(method::PROTON_SIGN_IN, Value::Null)
                .await
                .map(drop);
        }
        let operation = self.start(method::PROTON_SIGN_IN, Value::Null).await?;
        self.follow::<Value>(&operation, |_, _, _, url| {
            if let Some(url) = url {
                shown(url);
            }
        })
        .await
        .map(drop)
    }

    pub async fn set_rule(&mut self, rule: impl Into<SetRule>) -> Result<RuleSet, ClientError> {
        self.call(
            method::SET_RULE,
            serde_json::to_value(rule.into()).expect("serialises"),
        )
        .await
    }

    pub async fn rule_effect(
        &mut self,
        rule: impl Into<SetRule>,
    ) -> Result<RuleEffect, ClientError> {
        self.call(
            method::RULE_EFFECT,
            serde_json::to_value(rule.into()).expect("serialises"),
        )
        .await
    }

    pub async fn set_old_chunk_wait(
        &mut self,
        wait: OldChunkWait,
    ) -> Result<OldChunkWait, ClientError> {
        self.call(
            method::SET_OLD_CHUNK_WAIT,
            serde_json::to_value(wait).expect("serialises"),
        )
        .await
    }

    pub async fn invite(&mut self) -> Result<Invite, ClientError> {
        self.call(method::INVITE, Value::Null).await
    }

    pub async fn join(&mut self, ticket: &str) -> Result<JoinCode, ClientError> {
        let params = Join {
            ticket: ticket.to_owned(),
        };
        self.operation(
            method::JOIN,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// Waits until the join `join` started is approved and this Device
    /// holds the Library, or fails. Once it ended, says how again.
    pub async fn join_finish(&mut self) -> Result<(), ClientError> {
        self.operation::<Value>(method::JOIN_FINISH, Value::Null)
            .await
            .map(drop)
    }

    /// Turns away the Device asking to join, by its whole key.
    pub async fn refuse(&mut self, device: &str) -> Result<(), ClientError> {
        self.refuse_as(Refuse {
            device: device.to_owned(),
            request: None,
        })
        .await
    }

    /// Turns away as `params` say.
    pub async fn refuse_as(&mut self, params: Refuse) -> Result<(), ClientError> {
        self.call::<Value>(
            method::REFUSE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
        .map(drop)
    }

    pub async fn approve(
        &mut self,
        code: &str,
        replacing: Option<&str>,
    ) -> Result<Approved, ClientError> {
        let params = Approve {
            code: code.to_owned(),
            replacing: replacing.map(str::to_owned),
            seen: None,
            request: None,
        };
        self.approve_as(params).await
    }

    /// Approves as `params` say.
    pub async fn approve_as(&mut self, params: Approve) -> Result<Approved, ClientError> {
        // It waits for the Device joining to take the Library.
        self.operation(
            method::APPROVE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    pub async fn devices(&mut self) -> Result<DeviceList, ClientError> {
        self.call(method::DEVICES, Value::Null).await
    }

    /// Every Store. An Agent from before this call refuses it with
    /// `METHOD_NOT_FOUND`; `status` lists them there.
    pub async fn stores(&mut self) -> Result<StoreList, ClientError> {
        self.call(method::STORES, Value::Null).await
    }

    /// The Alerts. An Agent from before this call refuses it with
    /// `METHOD_NOT_FOUND`; `status` lists them there.
    pub async fn alerts(&mut self) -> Result<AlertList, ClientError> {
        self.call(method::ALERTS, Value::Null).await
    }

    /// Everything wrong on this Device, read page by page. An Agent from
    /// before this call refuses it with `METHOD_NOT_FOUND`; `status` lists
    /// all of it there.
    pub async fn problems(&mut self) -> Result<Vec<Problem>, ClientError> {
        let mut asked = ProblemsPage {
            after: None,
            limit: Some(PAGE_MOST),
        };
        let mut all = Vec::new();
        loop {
            let mut page = self.problems_page(asked.clone()).await?;
            all.append(&mut page.problems);
            let Some(after) = page.next else {
                return Ok(all);
            };
            same_page(&asked.after, &after)?;
            asked.after = Some(after);
        }
    }

    /// One page of what is wrong on this Device.
    pub async fn problems_page(&mut self, page: ProblemsPage) -> Result<ProblemList, ClientError> {
        self.call(
            method::PROBLEMS,
            serde_json::to_value(page).expect("serialises"),
        )
        .await
    }

    /// Every File short of the Rule, read page by page, each once;
    /// `events_seq` is the first page's. A File that moved later in the
    /// list while it was read, as when a Copy of its first short Version
    /// landed, comes twice, and only the later, fresher entry is kept. An
    /// Agent from before this call refuses it with `METHOD_NOT_FOUND`;
    /// `status` lists the first `SHORT_LISTED` there.
    pub async fn short_files(&mut self) -> Result<ShortFiles, ClientError> {
        let mut asked = ShortFilesPage {
            after: None,
            limit: Some(PAGE_MOST),
        };
        let mut all = self.short_files_page(asked.clone()).await?;
        while let Some(after) = all.next.take() {
            same_page(&asked.after, &after)?;
            asked.after = Some(after);
            let mut page = self.short_files_page(asked.clone()).await?;
            all.files.append(&mut page.files);
            all.next = page.next;
        }
        let mut seen = std::collections::HashSet::new();
        all.files.reverse();
        all.files.retain(|f| seen.insert(f.id.clone()));
        all.files.reverse();
        Ok(all)
    }

    /// What was kept since the first of `days`, and on each.
    pub async fn activity(&mut self, days: Vec<u64>) -> Result<Activity, ClientError> {
        self.call(
            method::ACTIVITY,
            serde_json::to_value(ActivitySince { days }).expect("serialises"),
        )
        .await
    }

    /// What is not recorded in the watched folders, or in `folder`, one of
    /// them, read page by page. An Agent from before this call refuses it
    /// with `METHOD_NOT_FOUND`.
    pub async fn skipped(
        &mut self,
        folder: Option<&Path>,
    ) -> Result<Vec<SkippedEntry>, ClientError> {
        let mut asked = SkippedPage {
            folder: folder.map(Path::to_owned),
            after: None,
            limit: Some(PAGE_MOST),
        };
        let mut all = Vec::new();
        loop {
            let mut page = self.skipped_page(asked.clone()).await?;
            all.append(&mut page.entries);
            let Some(after) = page.next else {
                return Ok(all);
            };
            same_page(&asked.after, &after)?;
            asked.after = Some(after);
        }
    }

    /// One page of what is not recorded, as `SkippedPage` asks.
    pub async fn skipped_page(&mut self, page: SkippedPage) -> Result<Skipped, ClientError> {
        self.call(
            method::SKIPPED,
            serde_json::to_value(page).expect("serialises"),
        )
        .await
    }

    /// One page of the Files short of the Rule.
    pub async fn short_files_page(
        &mut self,
        page: ShortFilesPage,
    ) -> Result<ShortFiles, ClientError> {
        self.call(
            method::SHORT_FILES,
            serde_json::to_value(page).expect("serialises"),
        )
        .await
    }

    pub async fn cost(&mut self, of: &CostOf) -> Result<Cost, ClientError> {
        self.call(method::COST, serde_json::to_value(of).expect("serialises"))
            .await
    }

    pub async fn remove_device(&mut self, device: &str) -> Result<DeviceRemoved, ClientError> {
        let params = RemoveDevice {
            device: device.to_owned(),
            seen: None,
        };
        self.remove_device_as(params).await
    }

    /// Removes a Device as `params` say.
    pub async fn remove_device_as(
        &mut self,
        params: RemoveDevice,
    ) -> Result<DeviceRemoved, ClientError> {
        self.call(
            method::REMOVE_DEVICE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    pub async fn rename_device(
        &mut self,
        device: &str,
        name: &str,
    ) -> Result<DeviceEntry, ClientError> {
        let params = RenameDevice {
            device: device.to_owned(),
            name: name.to_owned(),
        };
        self.call(
            method::RENAME_DEVICE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    pub async fn remove_store(
        &mut self,
        store: &str,
        lost: bool,
    ) -> Result<StoreRemoved, ClientError> {
        let params = RemoveStore {
            store: store.to_owned(),
            lost,
            seen: None,
        };
        self.remove_store_as(params).await
    }

    /// Retires a Store as `params` say.
    pub async fn remove_store_as(
        &mut self,
        params: RemoveStore,
    ) -> Result<StoreRemoved, ClientError> {
        self.call(
            method::REMOVE_STORE,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// The whole Review queue, read page by page.
    pub async fn review(&mut self) -> Result<Review, ClientError> {
        let mut asked = ReviewPage {
            after: None,
            limit: Some(PAGE_MOST),
        };
        let mut all = self.review_page(asked.clone()).await?;
        while let Some(after) = all.next.take() {
            same_page(&asked.after, &after)?;
            asked.after = Some(after);
            let mut page = self.review_page(asked.clone()).await?;
            all.questions.append(&mut page.questions);
            all.next = page.next;
        }
        Ok(all)
    }

    /// One page of the Review queue.
    pub async fn review_page(&mut self, page: ReviewPage) -> Result<Review, ClientError> {
        self.call(
            method::REVIEW,
            serde_json::to_value(page).expect("serialises"),
        )
        .await
    }

    pub async fn answer(
        &mut self,
        id: &str,
        answer: SamePathAnswer,
    ) -> Result<Answered, ClientError> {
        let params = AnswerQuestion {
            id: id.to_owned(),
            answer,
            seen: None,
        };
        self.answer_as(params).await
    }

    /// Answers as `params` say.
    pub async fn answer_as(&mut self, params: AnswerQuestion) -> Result<Answered, ClientError> {
        self.call(
            method::ANSWER,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// Every File of the Library, read page by page.
    pub async fn files(&mut self) -> Result<FileList, ClientError> {
        self.search(None).await
    }

    /// Every File whose path holds `query`, whatever its case (every File
    /// for `None`), read page by page. An Agent from before paging ignores
    /// `query` and lists every File.
    pub async fn search(&mut self, query: Option<&str>) -> Result<FileList, ClientError> {
        self.all_files(query, false).await
    }

    /// Every File in the Trash, or those `query` finds as `search` does,
    /// read page by page. An Agent from before `ListFiles::trashed` lists
    /// the others, which are left out: none tells when it went there.
    pub async fn trash(&mut self, query: Option<&str>) -> Result<FileList, ClientError> {
        let mut all = self.all_files(query, true).await?;
        all.files.retain(|f| f.trashed_ms.is_some());
        Ok(all)
    }

    async fn all_files(
        &mut self,
        query: Option<&str>,
        trashed: bool,
    ) -> Result<FileList, ClientError> {
        let mut asked = ListFiles {
            after: None,
            limit: Some(PAGE_MOST),
            query: query.map(str::to_owned),
            trashed,
            ..ListFiles::default()
        };
        let mut all = self.files_page(asked.clone()).await?;
        while let Some(after) = all.next.take() {
            same_page(&asked.after, &after)?;
            asked.after = Some(after);
            let mut page = self.files_page(asked.clone()).await?;
            all.files.append(&mut page.files);
            all.next = page.next;
        }
        Ok(all)
    }

    /// One page of the Library's Files, as `ListFiles` asks.
    pub async fn files_page(&mut self, asked: ListFiles) -> Result<FileList, ClientError> {
        self.call(
            method::FILES,
            serde_json::to_value(asked).expect("serialises"),
        )
        .await
    }

    pub async fn get(&mut self, file: &Path, to: &Path) -> Result<Got, ClientError> {
        let params = GetFile {
            file: file.to_owned(),
            id: None,
            version: None,
            to: to.to_owned(),
        };
        self.operation(
            method::GET,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    /// Writes the newest Version of the File with this id
    /// (`FileEntry::id`) to `to`.
    pub async fn get_by_id(&mut self, id: &str, to: &Path) -> Result<Got, ClientError> {
        self.get_picked(id, None, to).await
    }

    /// Writes the Version with the id `version` (`VersionEntry::id`) of that
    /// File to `to`.
    pub async fn get_version(
        &mut self,
        id: &str,
        version: &str,
        to: &Path,
    ) -> Result<Got, ClientError> {
        self.get_picked(id, Some(version.to_owned()), to).await
    }

    async fn get_picked(
        &mut self,
        id: &str,
        version: Option<String>,
        to: &Path,
    ) -> Result<Got, ClientError> {
        let params = GetFile {
            file: PathBuf::new(),
            id: Some(id.to_owned()),
            version,
            to: to.to_owned(),
        };
        self.operation(
            method::GET,
            serde_json::to_value(params).expect("serialises"),
        )
        .await
    }

    pub async fn recover(
        &mut self,
        phrase: &[String],
        stores: &[PathBuf],
    ) -> Result<Recovered, ClientError> {
        self.recover_from(phrase, stores, &[]).await
    }

    /// `recover`, from the folders `stores` and the Proton Drive folders
    /// `proton`.
    pub async fn recover_from(
        &mut self,
        phrase: &[String],
        stores: &[PathBuf],
        proton: &[String],
    ) -> Result<Recovered, ClientError> {
        let mut params = Recover {
            phrase: phrase.to_vec(),
            stores: stores.to_vec(),
            proton: proton.to_vec(),
        };
        let value = serde_json::to_value(&params).expect("serialises");
        zeroize::Zeroize::zeroize(&mut params.phrase);
        self.operation(method::RECOVER, value).await
    }

    /// Confirms the Recovery phrase on the client's word, checking no
    /// words, as clients did before `Init::check`.
    pub async fn confirm_phrase(&mut self) -> Result<(), ClientError> {
        self.call::<Value>(method::CONFIRM_PHRASE, Value::Null)
            .await
            .map(drop)
    }

    /// Confirms the Recovery phrase with the words at the positions
    /// `Init::check` asked for. What is sent is wiped once sent.
    pub async fn confirm_phrase_with(&mut self, words: &[PhraseWord]) -> Result<(), ClientError> {
        let params = ConfirmPhrase {
            words: words.to_vec(),
        };
        let value = serde_json::to_value(&params).expect("serialises");
        self.call::<Value>(method::CONFIRM_PHRASE, value)
            .await
            .map(drop)
    }
}

/// Refuses a `next` that is the cursor the page was asked with, which would
/// read the same page for ever.
fn same_page(asked: &Option<String>, next: &str) -> Result<(), ClientError> {
    match asked.as_deref() == Some(next) {
        true => Err(ClientError::BadReply(
            "the Agent gave the same page again".into(),
        )),
        false => Ok(()),
    }
}

/// One line read from the socket.
pub enum Line {
    Text(Vec<u8>),
    Closed,
    TooLong,
}

/// Reads one newline-terminated line of at most `MAX_LINE` bytes.
pub async fn read_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Line> {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let read = (&mut *reader)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    if read == 0 {
        return Ok(Line::Closed);
    }
    if buf.last() != Some(&b'\n') {
        return Ok(if buf.len() > MAX_LINE {
            Line::TooLong
        } else {
            Line::Closed
        });
    }
    buf.pop();
    Ok(Line::Text(buf))
}
