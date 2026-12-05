//! The Catalog: every record about a Library, behind the interface chosen in
//! `docs/design/catalog.md`. Callers write with `record` and read with `read`;
//! the SQLite schema stays inside this crate.
//!
//! This cut holds Devices, Files, their Versions, which Files are in the
//! Trash, the Stores, the Library's Rule and the Copies each Store holds,
//! tells listeners when it changes, and keeps every change in a signed log
//! that Devices exchange with `ops_after` and `merge` (ADR 0003). Jobs,
//! Undo and Trash expiry arrive with the tickets that need them.

mod apply;
mod log;

pub use log::{Frontier, HeldBack, MergeReport, OpBatch, Reason, SignedOp};

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use rusqlite::{Connection, OptionalExtension};

/// Where the Catalog keeps its records.
pub enum Db {
    File(PathBuf),
    /// For tests.
    Memory,
}

/// This Device's signing key; the Catalog signs every change with it.
pub struct DeviceKey(SigningKey);

impl DeviceKey {
    pub fn from_bytes(secret: &[u8; 32]) -> DeviceKey {
        DeviceKey(SigningKey::from_bytes(secret))
    }

    pub fn device(&self) -> DeviceId {
        DeviceId(self.0.verifying_key().to_bytes())
    }
}

/// A Library's identity, the same on every Device of it. Every change a
/// Device signs names it, so a change made in one Library is never taken
/// in by another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LibraryId(pub [u8; 16]);

impl std::fmt::Display for LibraryId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// A Device's identity: its public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub [u8; 32]);

impl std::fmt::Display for DeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// A File's identity: random, never derived from its path, so it survives
/// renames and moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(pub [u8; 16]);

impl FileId {
    #[allow(clippy::new_without_default)] // a fresh random id is not a default
    pub fn new() -> FileId {
        FileId(uuid::Uuid::new_v4().into_bytes())
    }
}

impl std::fmt::Display for FileId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

/// A Version's identity. Recording the same Version again changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VersionId(pub [u8; 16]);

impl VersionId {
    #[allow(clippy::new_without_default)] // a fresh random id is not a default
    pub fn new() -> VersionId {
        VersionId(uuid::Uuid::new_v4().into_bytes())
    }
}

impl std::fmt::Display for VersionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

/// A Store's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StoreId(pub [u8; 16]);

impl StoreId {
    #[allow(clippy::new_without_default)] // a fresh random id is not a default
    pub fn new() -> StoreId {
        StoreId(uuid::Uuid::new_v4().into_bytes())
    }
}

impl std::fmt::Display for StoreId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

impl std::str::FromStr for StoreId {
    type Err = Error;

    /// Reads a Store id as it is displayed.
    fn from_str(s: &str) -> Result<StoreId> {
        uuid::Uuid::parse_str(s)
            .map(|id| StoreId(id.into_bytes()))
            .map_err(|e| Error(format!("{s:?} is not a Store id: {e}")))
    }
}

/// What a Store is, and which Device reaches it. Only Stores hold Copies:
/// a Source, such as a watched folder, never does (ADR 0001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreKind {
    /// A Device's own Vault, on its disk; `vault` is the Vault's own random
    /// id, so a Vault made again is told from the one that held the Copies.
    Vault { device: DeviceId, vault: [u8; 16] },
    /// A folder on a disk a Device reaches, such as an external drive.
    /// `path` follows the rules on `FileAt`.
    LocalDisk { device: DeviceId, path: PathBuf },
}

/// Milliseconds since the Unix epoch. Tests pass a manual clock.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
}

/// Who made a write. Only automatic writes become Actions in the Undo window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    User,
    Automatic,
}

/// One thing that became true about the Library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    DeviceApproved {
        device: DeviceId,
    },
    /// A File appeared at `path` (see `FileAt` for which paths are accepted
    /// and how they are compared). Recording the same `file` at the same
    /// path again changes nothing; the same `file` at a different path, or a
    /// different File at a path another File holds, is an error.
    FileAdded {
        file: FileId,
        path: PathBuf,
    },
    /// A File was renamed or moved; it keeps its identity. `path` follows
    /// the rules on `FileAt`. A File already at `path` is no longer at any
    /// path; it keeps its Versions.
    /// Moving a File the Catalog does not know is an error.
    FileMoved {
        file: FileId,
        path: PathBuf,
    },
    /// A new, unchangeable Version of a File. `content` is the opaque blob the
    /// Vault returns; the Catalog keeps it without reading it. `path` is
    /// where the File was when this Version was made, so history shows what
    /// it was called; it follows the rules on `FileAt`. Recording the same Version again changes nothing;
    /// recording its id with any field different is an error.
    VersionAdded {
        file: FileId,
        version: VersionId,
        path: PathBuf,
        content: Vec<u8>,
        size: u64,
        modified_ms: u64,
    },
    /// A File was deleted: it goes to the Trash. It keeps its path and its
    /// Versions, so it can be put back where it was. Trashing a File already
    /// in the Trash changes nothing; it keeps the time it was first trashed.
    FileTrashed {
        file: FileId,
    },
    /// A File in the Trash is back. Putting back a File that is not in the
    /// Trash changes nothing.
    FilePutBack {
        file: FileId,
    },
    /// A new Store. Recording the same Store again changes nothing; its id
    /// with another kind, or a second Store of the same kind for the same
    /// Device (and folder), is an error.
    StoreAdded {
        store: StoreId,
        kind: StoreKind,
    },
    /// A local-disk Store is now reached at `path`, as when a drive is
    /// mounted somewhere else; it keeps its Copies. `path` follows the
    /// rules on `FileAt`. Another Store of the same Device at `path`, or a
    /// Store that is not a local disk, is an error.
    StoreMoved {
        store: StoreId,
        path: PathBuf,
    },
    /// A local-disk Store is now reached by `device`, at `path`, as when a
    /// Library is recovered on a new Device; it keeps its Copies. `path`
    /// follows the rules on `FileAt`. Only `device` itself records it: one
    /// signed by another Device changes nothing. Another Store of `device`
    /// at `path`, or a Store that is not a local disk, is an error.
    StoreReached {
        store: StoreId,
        device: DeviceId,
        path: PathBuf,
    },
    /// A Device's Vault was made again, empty, with the id `vault`: the
    /// Copies its Store held are gone. Unknown or other Stores are an error.
    VaultReplaced {
        store: StoreId,
        vault: [u8; 16],
    },
    /// The Library's Rule: every Version should have at least `min_copies`
    /// Copies. One Rule covers every File until Categories arrive; setting
    /// it again replaces it. Zero is an error.
    RuleSet {
        min_copies: u32,
    },
    /// A Store holds a Copy of a Version: every pack with its chunks is
    /// there, encrypted. Recording it again changes nothing; an unknown
    /// Version or Store is an error.
    CopyAdded {
        version: VersionId,
        store: StoreId,
    },
    /// The user chose `by` as the Device that took over from `old`, when
    /// more than one claims to (`Successions`): only `by` counts from now
    /// on, wherever this is taken in. The latest choice, by a Device that
    /// is neither claimed nor claiming, wins. `by` not claiming `old` is an
    /// error.
    TakeoverSettled {
        old: DeviceId,
        by: DeviceId,
    },
    /// A Store no longer holds a Copy of a Version, such as when a pack it
    /// needs is gone from the Store. The loss is kept, not forgotten, so a
    /// Copy recorded as held before it does not come back when Devices
    /// sync (ADR 0003); a `CopyAdded` after it does. Recording it again
    /// changes nothing; an unknown Version or Store is an error.
    CopyLost {
        version: VersionId,
        store: StoreId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    /// How many Facts were submitted, including replays that changed nothing.
    pub facts: usize,
}

/// A question the Catalog can answer through `read`. Sealed: queries are
/// defined here, so the schema never leaves the Catalog.
pub trait Query: sealed::Run {}

mod sealed {
    pub trait Run {
        type Output;
        fn run(&self, db: &rusqlite::Connection) -> crate::Result<Self::Output>;
    }
}

/// How many Devices, Files and Versions the Library has. Every File counts,
/// including one in the Trash or no longer at any path: it still has its
/// Versions.
pub struct Summary;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryOutput {
    pub devices: u64,
    pub files: u64,
    pub versions: u64,
}

impl Query for Summary {}

impl sealed::Run for Summary {
    type Output = SummaryOutput;
    fn run(&self, db: &Connection) -> Result<SummaryOutput> {
        let count = |table: &str| -> rusqlite::Result<u64> {
            let n: i64 =
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            Ok(n as u64)
        };
        Ok(SummaryOutput {
            devices: count(&format!("devices WHERE {CURRENT}"))?,
            files: count("files")?,
            versions: count("versions")?,
        })
    }
}

/// Every approved Device, in the order they were approved here. A Device
/// another took over from, when its Catalog was rolled back
/// (`Catalog::succeed`), is left out: its key is retired.
pub struct Devices;

/// Which rows of `devices` `Devices` and `Summary` count: not a Device
/// someone claims to take over from. A claimant that does not count is
/// never approved (`apply::replay`).
const CURRENT: &str = "id NOT IN (SELECT old FROM successors)";

/// Every Device another claimed to take over from, because its Catalog was
/// rolled back, in the order the first claim was taken in here.
pub struct Successions;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Succession {
    /// The Device taken over from; its key is retired.
    pub old: DeviceId,
    /// The Devices that claim to take over from it: one, or more when its
    /// key was copied or stolen.
    pub by: Vec<DeviceId>,
    /// The one that counts: the only one, or the one the user chose
    /// (`Fact::TakeoverSettled`). `None` while the user has not chosen
    /// between several: then none is approved, and nothing the claimed
    /// Device or a claimant signed counts.
    pub chosen: Option<DeviceId>,
}

impl Query for Successions {}

impl sealed::Run for Successions {
    type Output = Vec<Succession>;
    fn run(&self, db: &Connection) -> Result<Vec<Succession>> {
        let mut out: Vec<Succession> = Vec::new();
        let mut stmt = db.prepare("SELECT old, new, won FROM successors ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                DeviceId(r.get(0)?),
                DeviceId(r.get(1)?),
                r.get::<_, bool>(2)?,
            ))
        })?;
        for row in rows {
            let (old, new, won) = row?;
            let at = match out.iter().position(|s| s.old == old) {
                Some(at) => at,
                None => {
                    out.push(Succession {
                        old,
                        by: Vec::new(),
                        chosen: None,
                    });
                    out.len() - 1
                }
            };
            out[at].by.push(new);
            if won {
                out[at].chosen = Some(new);
            }
        }
        Ok(out)
    }
}

impl Query for Devices {}

impl sealed::Run for Devices {
    type Output = Vec<DeviceId>;
    fn run(&self, db: &Connection) -> Result<Vec<DeviceId>> {
        let mut stmt = db.prepare(&format!(
            "SELECT id FROM devices WHERE {CURRENT} ORDER BY rowid"
        ))?;
        Ok(stmt
            .query_map([], |r| r.get(0).map(DeviceId))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// The File now at this path, if any. A File in the Trash keeps its path,
/// so it is found here too; `Get` tells whether it is in the Trash.
///
/// Every path given to the Catalog must be absolute and must not contain
/// `..`; any other path is refused. Callers pass the spelling the file
/// system reports (as the watcher sees it). The Catalog only normalises it,
/// both when storing and when looking up: `.` segments and trailing slashes
/// are dropped, and on macOS the name is put in Unicode NFC, since APFS
/// treats NFC and NFD spellings as one name. Case is never folded: APFS
/// volumes can be case-sensitive.
pub struct FileAt(pub PathBuf);

impl Query for FileAt {}

impl sealed::Run for FileAt {
    type Output = Option<FileId>;
    fn run(&self, db: &Connection) -> Result<Option<FileId>> {
        holder(db, &canonical(&self.0)?)
    }
}

/// A File's Versions, oldest first, in the order of the changes that
/// recorded them; a clock that goes backwards does not reorder history.
pub struct Versions(pub FileId);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub version: VersionId,
    /// Where the File was when this Version was made, in canonical form.
    pub path: PathBuf,
    pub content: Vec<u8>,
    pub size: u64,
    pub modified_ms: u64,
    /// When the Catalog recorded it, by its clock.
    pub recorded_ms: u64,
}

impl Query for Versions {}

impl sealed::Run for Versions {
    type Output = Vec<Version>;
    fn run(&self, db: &Connection) -> Result<Vec<Version>> {
        let mut stmt = db.prepare(
            "SELECT id, path, content, size, modified_ms, recorded_ms FROM versions
             WHERE file = ?1 ORDER BY seq",
        )?;
        Ok(stmt
            .query_map([self.0.0.as_slice()], |r| {
                Ok(Version {
                    version: VersionId(r.get(0)?),
                    path: PathBuf::from(OsString::from_vec(r.get(1)?)),
                    content: r.get(2)?,
                    size: r.get::<_, i64>(3)? as u64,
                    modified_ms: r.get::<_, i64>(4)? as u64,
                    recorded_ms: r.get::<_, i64>(5)? as u64,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// What the Catalog knows about one File, if it knows it.
pub struct Get(pub FileId);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// Where it is, in canonical form; `None` once another File moved onto
    /// its path.
    pub path: Option<PathBuf>,
    /// When it went to the Trash, by the Catalog's clock, if it is there.
    pub trashed_ms: Option<u64>,
}

impl Query for Get {}

impl sealed::Run for Get {
    type Output = Option<FileRecord>;
    fn run(&self, db: &Connection) -> Result<Option<FileRecord>> {
        Ok(db
            .query_row(
                "SELECT files.path, trash.trashed_ms FROM files
                 LEFT JOIN trash ON trash.file = files.id
                 WHERE files.id = ?1",
                [self.0.0.as_slice()],
                |r| {
                    Ok(FileRecord {
                        path: r
                            .get::<_, Option<Vec<u8>>>(0)?
                            .map(|b| PathBuf::from(OsString::from_vec(b))),
                        trashed_ms: r.get::<_, Option<i64>>(1)?.map(|ms| ms as u64),
                    })
                },
            )
            .optional()?)
    }
}

/// Every File at a path and not in the Trash, by path (as bytes).
pub struct Files;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub file: FileId,
    /// In canonical form.
    pub path: PathBuf,
}

impl Query for Files {}

impl sealed::Run for Files {
    type Output = Vec<Listed>;
    fn run(&self, db: &Connection) -> Result<Vec<Listed>> {
        let mut stmt = db.prepare(
            "SELECT files.id, files.path FROM files
             WHERE files.path IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM trash WHERE trash.file = files.id)
             ORDER BY files.path",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Listed {
                    file: FileId(r.get(0)?),
                    path: PathBuf::from(OsString::from_vec(r.get(1)?)),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// Every Store, in the order they were added.
pub struct Stores;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRecord {
    pub store: StoreId,
    /// A `LocalDisk` path is in canonical form.
    pub kind: StoreKind,
}

impl Query for Stores {}

impl sealed::Run for Stores {
    type Output = Vec<StoreRecord>;
    fn run(&self, db: &Connection) -> Result<Vec<StoreRecord>> {
        let mut stmt =
            db.prepare("SELECT id, kind, device, path, vault FROM stores ORDER BY rowid")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    StoreId(r.get(0)?),
                    r.get::<_, String>(1)?,
                    DeviceId(r.get(2)?),
                    r.get::<_, Option<Vec<u8>>>(3)?,
                    r.get::<_, Option<[u8; 16]>>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(store, kind, device, path, vault)| {
                // Reached by the Device that took over from the one named.
                let device = apply::successor(db, device)?;
                let kind = match (kind.as_str(), path, vault) {
                    (VAULT, None, Some(vault)) => StoreKind::Vault { device, vault },
                    (LOCAL_DISK, Some(path), None) => StoreKind::LocalDisk {
                        device,
                        path: PathBuf::from(OsString::from_vec(path)),
                    },
                    _ => return Err(Error(format!("Store {store} has an unknown kind"))),
                };
                Ok(StoreRecord { store, kind })
            })
            .collect()
    }
}

const VAULT: &str = "vault";
const LOCAL_DISK: &str = "local_disk";

/// The Library's Rule, if one is set.
pub struct LibraryRule;

/// What every File in the Library should have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub min_copies: u32,
}

impl Rule {
    /// How many more Copies `placement`'s Version needs to meet this Rule.
    /// Only Copies in a Store count (ADR 0001); a File's original in a
    /// Source never does.
    pub fn missing(&self, placement: &Placement) -> u32 {
        let held = u32::try_from(placement.stores.len()).unwrap_or(u32::MAX);
        self.min_copies.saturating_sub(held)
    }
}

impl Query for LibraryRule {}

impl sealed::Run for LibraryRule {
    type Output = Option<Rule>;
    fn run(&self, db: &Connection) -> Result<Option<Rule>> {
        Ok(db
            .query_row("SELECT min_copies FROM rule", [], |r| {
                Ok(Rule {
                    min_copies: r.get(0)?,
                })
            })
            .optional()?)
    }
}

/// Where every Version's Copies are: each Version of every File, including
/// Files in the Trash, in the order they were recorded.
pub struct Placements;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub file: FileId,
    pub version: VersionId,
    /// The Stores holding a Copy, in the order each Store's Copy was first
    /// recorded; a Copy lost is left out.
    pub stores: Vec<StoreId>,
}

impl Query for Placements {}

impl sealed::Run for Placements {
    type Output = Vec<Placement>;
    fn run(&self, db: &Connection) -> Result<Vec<Placement>> {
        let mut stmt = db.prepare(
            "SELECT versions.file, versions.id, copies.store FROM versions
             LEFT JOIN copies ON copies.version = versions.id AND copies.held = 1
             ORDER BY versions.seq, copies.rowid",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                FileId(r.get(0)?),
                VersionId(r.get(1)?),
                r.get::<_, Option<[u8; 16]>>(2)?.map(StoreId),
            ))
        })?;
        let mut placements: Vec<Placement> = Vec::new();
        for row in rows {
            let (file, version, store) = row?;
            if placements.last().is_none_or(|p| p.version != version) {
                placements.push(Placement {
                    file,
                    version,
                    stores: Vec::new(),
                });
            }
            let last = placements.last_mut().expect("pushed above");
            last.stores.extend(store);
        }
        Ok(placements)
    }
}

/// When each Store last had a Copy put in it, by any Device: the newest
/// time a Copy it still holds was recorded, in milliseconds since the Unix
/// epoch. A Store holding no Copy is left out.
pub struct LastCopies;

impl Query for LastCopies {}

impl sealed::Run for LastCopies {
    type Output = HashMap<StoreId, u64>;
    fn run(&self, db: &Connection) -> Result<HashMap<StoreId, u64>> {
        let mut stmt =
            db.prepare("SELECT store, max(recorded_ms) FROM copies WHERE held = 1 GROUP BY store")?;
        let rows = stmt.query_map([], |r| Ok((StoreId(r.get(0)?), r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The canonical form of a path, as documented on `FileAt`. v1 runs on Mac
/// and Linux, where a path is bytes.
fn canonical(path: &Path) -> Result<Vec<u8>> {
    if path.as_os_str().is_empty() {
        return Err(Error("path is empty".into()));
    }
    if !path.is_absolute() {
        return Err(Error(format!("path {} is not absolute", path.display())));
    }
    let mut rebuilt = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(Error(format!("path {} contains ..", path.display())));
            }
            other => rebuilt.push(other),
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(s) = rebuilt.to_str() {
        use unicode_normalization::UnicodeNormalization;
        return Ok(s.nfc().collect::<String>().into_bytes());
    }
    Ok(rebuilt.into_os_string().into_vec())
}

/// `fact` with its paths in canonical form, as it is logged.
fn canonical_fact(fact: &Fact) -> Result<Fact> {
    let mut fact = fact.clone();
    match &mut fact {
        Fact::FileAdded { path, .. }
        | Fact::FileMoved { path, .. }
        | Fact::VersionAdded { path, .. }
        | Fact::StoreMoved { path, .. }
        | Fact::StoreReached { path, .. }
        | Fact::StoreAdded {
            kind: StoreKind::LocalDisk { path, .. },
            ..
        } => *path = PathBuf::from(OsString::from_vec(canonical(path)?)),
        _ => {}
    }
    Ok(fact)
}

fn shown(path: &[u8]) -> String {
    Path::new(OsStr::from_bytes(path)).display().to_string()
}

/// The File at a canonical path, if any.
fn holder(db: &Connection, path: &[u8]) -> Result<Option<FileId>> {
    Ok(db
        .query_row("SELECT id FROM files WHERE path = ?1", [path], |r| {
            r.get(0).map(FileId)
        })
        .optional()?)
}

/// Where a File is: `None` when the Catalog does not know it, `Some(None)`
/// when it is no longer at any path.
fn place(db: &Connection, file: FileId) -> Result<Option<Option<Vec<u8>>>> {
    Ok(db
        .query_row(
            "SELECT path FROM files WHERE id = ?1",
            [file.0.as_slice()],
            |r| r.get(0),
        )
        .optional()?)
}

fn to_i64(n: u64, what: &str) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error(format!("{what} {n} is out of range")))
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "catalog: {}", self.0)
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Wakes its listener after the Catalog changes, through `changes`. Writes
/// made while the listener is busy wake it once, so it never falls behind:
/// it re-reads what it needs each time it wakes.
pub struct Changes(tokio::sync::watch::Receiver<()>);

impl Changes {
    /// Waits for a write recorded since this was made or last woke.
    /// Returns `false` once the Catalog is gone.
    pub async fn next(&mut self) -> bool {
        self.0.changed().await.is_ok()
    }
}

pub struct Catalog {
    db: Mutex<Connection>,
    changed: tokio::sync::watch::Sender<()>,
    clock: Arc<dyn Clock>,
    library: LibraryId,
    key: DeviceKey,
}

impl Catalog {
    /// Opens the Catalog of `library`. A Catalog keeps the Library it was
    /// opened for; opening it for another is an error.
    pub fn open(
        db: Db,
        library: LibraryId,
        key: DeviceKey,
        clock: Arc<dyn Clock>,
    ) -> Result<Catalog> {
        let conn = match db {
            Db::File(path) => Connection::open(path)?,
            Db::Memory => Connection::open_in_memory()?,
        };
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS devices (
                 id BLOB PRIMARY KEY,
                 approved_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS files (
                 id BLOB PRIMARY KEY,
                 path BLOB UNIQUE, -- NULL once another File moved onto it
                 added_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS versions (
                 seq INTEGER PRIMARY KEY,
                 id BLOB NOT NULL UNIQUE,
                 file BLOB NOT NULL REFERENCES files (id),
                 path BLOB NOT NULL,
                 content BLOB NOT NULL,
                 size INTEGER NOT NULL,
                 modified_ms INTEGER NOT NULL,
                 recorded_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS trash (
                 file BLOB PRIMARY KEY REFERENCES files (id),
                 trashed_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS stores (
                 id BLOB PRIMARY KEY,
                 kind TEXT NOT NULL,     -- 'vault' or 'local_disk'
                 device BLOB NOT NULL,   -- the Device that reaches it
                 path BLOB,              -- a local disk's folder
                 vault BLOB,             -- a Vault's own id
                 added_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS rule (
                 one INTEGER PRIMARY KEY CHECK (one = 1),
                 min_copies INTEGER NOT NULL
             );
             -- A lost Copy keeps its row, with held = 0.
             CREATE TABLE IF NOT EXISTS copies (
                 version BLOB NOT NULL REFERENCES versions (id),
                 store BLOB NOT NULL REFERENCES stores (id),
                 recorded_ms INTEGER NOT NULL, -- when `held` last changed
                 held INTEGER NOT NULL DEFAULT 1,
                 PRIMARY KEY (version, store)
             );
             CREATE TABLE IF NOT EXISTS library (
                 one INTEGER PRIMARY KEY CHECK (one = 1),
                 id BLOB NOT NULL
             );
             -- Which Device took over from which (`Catalog::succeed`).
             -- Each claim to take over from a Device (`Catalog::succeed`).
             CREATE TABLE IF NOT EXISTS successors (
                 old BLOB NOT NULL,
                 new BLOB NOT NULL,
                 upto INTEGER NOT NULL,
                 last BLOB NOT NULL,
                 won INTEGER NOT NULL DEFAULT 0, -- the claim that counts
                 PRIMARY KEY (old, new)
             );",
        )?;
        conn.execute_batch(log::SCHEMA)?;
        let kept: Option<[u8; 16]> = conn
            .query_row("SELECT id FROM library", [], |r| r.get(0))
            .optional()?;
        match kept {
            Some(kept) if kept != library.0 => {
                return Err(Error(format!(
                    "this Catalog belongs to Library {}, not {library}",
                    LibraryId(kept)
                )));
            }
            Some(_) => {}
            None => {
                let tx = conn.unchecked_transaction()?;
                // A Catalog made before changes named their Library.
                log::sign_for(&tx, library, &key)?;
                tx.execute(
                    "INSERT INTO library (one, id) VALUES (1, ?1)",
                    [library.0.as_slice()],
                )?;
                tx.commit()?;
            }
        }
        // A Catalog made before Copies could be lost.
        let has_held: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('copies') WHERE name = 'held'",
            [],
            |r| r.get(0),
        )?;
        if !has_held {
            conn.execute(
                "ALTER TABLE copies ADD COLUMN held INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        // For `LastCopies`, which `fri status` reads.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS copies_by_store ON copies (store, held, recorded_ms)",
            [],
        )?;
        // A Catalog made before the change log: log what it holds.
        let has_records: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM devices) OR EXISTS (SELECT 1 FROM files)
                 OR EXISTS (SELECT 1 FROM stores) OR EXISTS (SELECT 1 FROM rule)",
            [],
            |r| r.get(0),
        )?;
        if has_records && log::empty(&conn)? {
            let tx = conn.unchecked_transaction()?;
            apply::log_existing(&tx, library, &key, clock.now_ms())?;
            tx.commit()?;
        }
        Ok(Catalog {
            db: Mutex::new(conn),
            changed: tokio::sync::watch::Sender::new(()),
            clock,
            library,
            key,
        })
    }

    /// Every write goes through here, as one transaction: if any Fact is
    /// refused, none of them are recorded. Each Fact that changes something
    /// becomes an op in the change log, signed by this Device; a replay that
    /// changes nothing leaves no op.
    ///
    /// The refusals (a path another File holds, a replay that differs from
    /// what was recorded) are invariants on this Device's own writes.
    /// Changes merged from other Devices follow ADR 0003 instead: the newest
    /// change wins per field.
    ///
    /// Once this Catalog was found rolled back, every write is refused: it
    /// could reuse a number, and the Device takes a new key (`succeed`).
    pub async fn record(&self, _by: Origin, facts: Vec<Fact>) -> Result<Receipt> {
        let mut db = self.lock();
        let tx = db.transaction()?;
        if log::rolled_back(&tx)? {
            return Err(Error(
                "this Device's Catalog was rolled back; nothing is recorded until it \
                 takes a new key"
                    .into(),
            ));
        }
        let now = self.clock.now_ms();
        to_i64(now, "clock time")?;
        let mut log = log::Writer::new(&tx, self.library, &self.key)?;
        let mut changed = false;
        for fact in &facts {
            let fact = canonical_fact(fact)?;
            apply::check(&tx, &fact, self.key.device())?;
            let body = apply::body(&tx, fact)?;
            if apply::apply(&tx, &body, now, self.key.device())? {
                log.append(&tx, &body, now, now)?;
                changed = true;
            }
        }
        if facts
            .iter()
            .any(|f| matches!(f, Fact::TakeoverSettled { .. }))
        {
            apply::replay(&tx, self.key.device())?;
        }
        tx.commit()?;
        drop(db);
        if changed {
            self.changed.send_replace(());
        }
        Ok(Receipt { facts: facts.len() })
    }

    /// What this Catalog holds of each Device's changes, for another
    /// Catalog's `ops_after`. Once it was rolled back, this Device's own
    /// are left out, so the other Catalog sends all it holds of them, for
    /// `succeed`.
    pub fn frontier(&self) -> Result<Frontier> {
        let db = self.lock();
        let unsure = log::rolled_back(&db)?.then(|| self.key.device());
        log::frontier(&db, unsure)
    }

    /// Every change this Catalog holds that `theirs` lacks.
    pub fn ops_after(&self, theirs: &Frontier) -> Result<OpBatch> {
        log::ops_after(&self.lock(), theirs)
    }

    /// The first of the changes `ops_after` gives, as many as fit in
    /// `max_bytes` as bytes (at least one): a receiver that merges them
    /// asks for the rest with its next Frontier.
    pub fn ops_after_within(&self, theirs: &Frontier, max_bytes: usize) -> Result<OpBatch> {
        log::ops_after_within(&self.lock(), theirs, max_bytes)
    }

    /// Takes in changes from another Catalog. Catalogs that hold the same
    /// changes hold the same records, whatever order and however many
    /// times the changes arrived.
    ///
    /// A change not signed by the Device it names, or made in another
    /// Library, is dropped and counted.
    /// A Device's changes are held back, from the first that cannot be
    /// taken in, when it gave this Catalog and another different changes
    /// with the same number, it is not approved here (nor by an approval
    /// taken in with it), or a change is stamped more than an hour ahead of
    /// this Device's clock; the report says which. The other Devices'
    /// changes are taken in. This Device is always approved here. How a
    /// Device taking over from another is approved, and the other retired,
    /// is in `succeed`.
    ///
    /// A change of this Device that this Catalog lacks or holds
    /// differently means it was rolled back: see `rolled_back`.
    pub async fn merge(&self, batch: OpBatch) -> Result<MergeReport> {
        let mut db = self.lock();
        let tx = db.transaction()?;
        let was_rolled_back = log::rolled_back(&tx)?;
        let rolled_back = log::keep_returned(&tx, self.library, self.key.device(), &batch.0)?;
        let (mut fresh, mut held_back, forged) =
            log::fresh(&tx, self.library, batch, self.clock.now_ms())?;
        let (taken, refused) = log::admit(&tx, self.library, self.key.device(), &fresh)?;
        let mut taken = taken.into_iter();
        fresh.retain(|_| taken.next().unwrap_or(false));
        held_back.extend(refused);
        if log::keep(&tx, &fresh)? && apply::plain(&tx, &fresh)? {
            apply::apply_all(&tx, &fresh)?;
        } else {
            apply::replay(&tx, self.key.device())?;
        }
        tx.commit()?;
        drop(db);
        if !fresh.is_empty() || rolled_back != was_rolled_back {
            self.changed.send_replace(());
        }
        Ok(MergeReport {
            added: fresh.len(),
            held_back,
            forged,
        })
    }

    /// Whether this Catalog was rolled back: another Catalog, or a Catalog
    /// Copy, holds a change of this Device that this one lacks or holds
    /// differently, as when it was restored from a backup while this
    /// Device's key survived. Its next change could then reuse a number
    /// the Device already used, which every other Catalog refuses
    /// (`Reason::Reused`), so the Device takes a new key (`succeed`).
    pub fn rolled_back(&self) -> Result<bool> {
        log::rolled_back(&self.lock())
    }

    /// Looks in `batch`, such as a Catalog Copy's changes, for changes of
    /// this Device that this Catalog lacks or holds differently, and keeps
    /// them for `succeed`, taking nothing in. Returns whether this Catalog
    /// was rolled back.
    pub fn check_own(&self, batch: &OpBatch) -> Result<bool> {
        let mut db = self.lock();
        let tx = db.transaction()?;
        let was_rolled_back = log::rolled_back(&tx)?;
        let rolled_back = log::keep_returned(&tx, self.library, self.key.device(), &batch.0)?;
        tx.commit()?;
        drop(db);
        if rolled_back != was_rolled_back {
            self.changed.send_replace(());
        }
        Ok(rolled_back)
    }

    /// Makes this Library's Catalog anew in `db`, empty until now, for the
    /// Device whose key is `key`, which takes over from this Device once
    /// its Catalog was rolled back. Nothing is lost: it holds every change
    /// this Catalog holds and every change of this Device found elsewhere
    /// (`check_own`, `merge`). Its first change carries this Device's
    /// signature naming the new one, so every Catalog where this Device is
    /// approved approves the new one when it takes the change in, with no
    /// one asked. The new Device reaches this Device's Stores, Vault
    /// included, and this Device is left out of `Devices` wherever the
    /// change is taken in.
    ///
    /// The new Device's claim names how many of this Device's changes
    /// count, and the last one, signed by this Device's key: everywhere the
    /// claim is taken in, this Device is retired, and nothing more its key
    /// signs, a claim included, is taken in. When two Devices claim to take
    /// over from one, neither is approved anywhere and `Successions` says
    /// so, for the user to settle. A Device someone already took over from
    /// is not taken over from again (`replaced_by`): this fails.
    ///
    /// This Catalog is left as it is.
    pub fn succeed(&self, db: Db, key: DeviceKey) -> Result<Catalog> {
        let by = self.replaced_by()?;
        if let Some(by) = by.first() {
            return Err(Error(format!(
                "Device {by} already took over from this Device, so this Catalog is an \
                 old one"
            )));
        }
        let next = Catalog::open(db, self.library, key, self.clock.clone())?;
        {
            let old = self.lock();
            let mut conn = next.lock();
            if !log::empty(&conn)? {
                return Err(Error("the Catalog to take over into is not empty".into()));
            }
            let tx = conn.transaction()?;
            let now = self.clock.now_ms();
            log::succeed(&old, &tx, self.library, &self.key, &next.key, now)?;
            apply::replay(&tx, next.key.device())?;
            tx.commit()?;
        }
        Ok(next)
    }

    /// The Devices that claim to take over from this one, as far as this
    /// Catalog and the changes `check_own` and `merge` kept show: when there
    /// is one, this Device's key was retired, and its Catalog is a backup
    /// restored again.
    pub fn replaced_by(&self) -> Result<Vec<DeviceId>> {
        log::replaced_by(&self.lock(), self.library, self.key.device())
    }

    /// Takes in a Device's first change, shown by `from` before it is
    /// approved (`introduction`): only one change, `from`'s own claim to
    /// take over from a Device approved here now. Returns whether `from`
    /// is approved now.
    pub async fn take_introduction(&self, from: DeviceId, batch: OpBatch) -> Result<bool> {
        let current = self.read(Devices)?;
        let claim = match &batch.0[..] {
            [op] if op.device() == from => op.claim(self.library),
            _ => None,
        };
        if !claim.is_some_and(|c| current.contains(&c.old)) {
            return Ok(false);
        }
        self.merge(batch).await?;
        Ok(self.read(Devices)?.contains(&from))
    }

    /// The claims to take over from `device` this Catalog holds, for a
    /// Device whose key they retired and that does not know it yet.
    pub fn claims_on(&self, device: DeviceId) -> Result<OpBatch> {
        Ok(OpBatch(log::claims_on(&self.lock(), self.library, device)?))
    }

    /// When this Device took over from another (`succeed`), its first
    /// change, which carries the other's signature naming it. A Catalog
    /// that has not taken it in does not know this Device yet, so this is
    /// what it is shown first.
    pub fn introduction(&self) -> Result<Option<OpBatch>> {
        let first = log::introduction(&self.lock(), self.key.device())?;
        Ok(first.map(|op| OpBatch(vec![op])))
    }

    /// Every write from now on, as a coalesced stream.
    pub fn changes(&self) -> Changes {
        Changes(self.changed.subscribe())
    }

    pub fn read<Q: Query>(&self, q: Q) -> Result<<Q as sealed::Run>::Output> {
        sealed::Run::run(&q, &self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
