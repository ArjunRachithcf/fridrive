//! The Catalog: every record about a Library, behind the interface chosen in
//! `docs/design/catalog.md`. Callers write with `record` and read with `read`;
//! the SQLite schema stays inside this crate.
//!
//! This cut holds Devices, Files, their Versions, which Files are in the
//! Trash, the Stores, the Library's Rule and the Copies each Store holds,
//! and tells listeners when it changes. The signed change log, Jobs, Undo
//! and Trash expiry arrive with the tickets that need them.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use rusqlite::{Connection, OptionalExtension, params};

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

/// A Device's identity: its public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceId(pub [u8; 32]);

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
            devices: count("devices")?,
            files: count("files")?,
            versions: count("versions")?,
        })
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

/// A File's Versions, oldest first, in the order this Device recorded
/// them; a clock that goes backwards does not reorder history.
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

fn known(db: &Connection, file: FileId) -> Result<()> {
    match place(db, file)? {
        Some(_) => Ok(()),
        None => Err(Error(format!("no File {file}"))),
    }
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
    #[allow(dead_code)] // signs changes once they sync (ticket 06a)
    key: DeviceKey,
}

impl Catalog {
    pub fn open(db: Db, key: DeviceKey, clock: Arc<dyn Clock>) -> Result<Catalog> {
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
             -- A row is never deleted: a lost Copy keeps it with held = 0,
             -- so it is still newer than an older change saying it is held
             -- when changes sync (ADR 0003).
             CREATE TABLE IF NOT EXISTS copies (
                 version BLOB NOT NULL REFERENCES versions (id),
                 store BLOB NOT NULL REFERENCES stores (id),
                 recorded_ms INTEGER NOT NULL, -- when `held` last changed, always after
                                               -- the change before, whatever the clock says
                 held INTEGER NOT NULL DEFAULT 1,
                 PRIMARY KEY (version, store)
             );",
        )?;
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
        Ok(Catalog {
            db: Mutex::new(conn),
            changed: tokio::sync::watch::Sender::new(()),
            clock,
            key,
        })
    }

    /// Every write goes through here, as one transaction: if any Fact is
    /// refused, none of them are recorded.
    ///
    /// The refusals (a path another File holds, a replay that differs from
    /// what was recorded) are invariants on this Device's own writes.
    /// Merging changes from other Devices (ticket 06a) follows ADR 0003
    /// instead: the newest change wins per field.
    pub async fn record(&self, _by: Origin, facts: Vec<Fact>) -> Result<Receipt> {
        let mut db = self.lock();
        let tx = db.transaction()?;
        let now = to_i64(self.clock.now_ms(), "clock time")?;
        for fact in &facts {
            match fact {
                Fact::DeviceApproved { device } => {
                    tx.execute(
                        "INSERT OR IGNORE INTO devices (id, approved_at_ms) VALUES (?1, ?2)",
                        params![device.0.as_slice(), now],
                    )?;
                }
                Fact::FileAdded { file, path } => {
                    let path = canonical(path)?;
                    match place(&tx, *file)? {
                        Some(Some(at)) if at == path => {}
                        Some(Some(at)) => {
                            return Err(Error(format!(
                                "File {file} is already at {}; record a move to change it",
                                shown(&at)
                            )));
                        }
                        Some(None) => {
                            return Err(Error(format!(
                                "File {file} is no longer at any path; record a move to place it"
                            )));
                        }
                        None => {
                            if let Some(other) = holder(&tx, &path)? {
                                return Err(Error(format!(
                                    "path {} is held by File {other}",
                                    shown(&path)
                                )));
                            }
                            tx.execute(
                                "INSERT INTO files (id, path, added_at_ms) VALUES (?1, ?2, ?3)",
                                params![file.0.as_slice(), path, now],
                            )?;
                        }
                    }
                }
                Fact::FileMoved { file, path } => {
                    let path = canonical(path)?;
                    known(&tx, *file)?;
                    tx.execute(
                        "UPDATE files SET path = NULL WHERE path = ?2 AND id != ?1",
                        params![file.0.as_slice(), path],
                    )?;
                    tx.execute(
                        "UPDATE files SET path = ?2 WHERE id = ?1",
                        params![file.0.as_slice(), path],
                    )?;
                }
                Fact::VersionAdded {
                    file,
                    version,
                    path,
                    content,
                    size,
                    modified_ms,
                } => {
                    let path = canonical(path)?;
                    known(&tx, *file)?;
                    let size = to_i64(*size, "size")?;
                    let modified_ms = to_i64(*modified_ms, "modified time")?;
                    let inserted = tx.execute(
                        "INSERT INTO versions
                             (id, file, path, content, size, modified_ms, recorded_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT (id) DO NOTHING",
                        params![
                            version.0.as_slice(),
                            file.0.as_slice(),
                            path,
                            content,
                            size,
                            modified_ms,
                            now
                        ],
                    )?;
                    if inserted == 0 {
                        let same: bool = tx.query_row(
                            "SELECT file = ?2 AND path = ?3 AND content = ?4
                                 AND size = ?5 AND modified_ms = ?6
                             FROM versions WHERE id = ?1",
                            params![
                                version.0.as_slice(),
                                file.0.as_slice(),
                                path,
                                content,
                                size,
                                modified_ms
                            ],
                            |r| r.get(0),
                        )?;
                        if !same {
                            return Err(Error(format!(
                                "Version {version} was already recorded differently"
                            )));
                        }
                    }
                }
                Fact::FileTrashed { file } => {
                    known(&tx, *file)?;
                    tx.execute(
                        "INSERT OR IGNORE INTO trash (file, trashed_ms) VALUES (?1, ?2)",
                        params![file.0.as_slice(), now],
                    )?;
                }
                Fact::FilePutBack { file } => {
                    known(&tx, *file)?;
                    tx.execute("DELETE FROM trash WHERE file = ?1", [file.0.as_slice()])?;
                }
                Fact::StoreAdded { store, kind } => {
                    let (name, device, path, vault) = match kind {
                        StoreKind::Vault { device, vault } => (VAULT, device, None, Some(vault)),
                        StoreKind::LocalDisk { device, path } => {
                            (LOCAL_DISK, device, Some(canonical(path)?), None)
                        }
                    };
                    let id = store.0.as_slice();
                    let fields = params![id, name, device.0.as_slice(), path];
                    let same: Option<bool> = tx
                        .query_row(
                            "SELECT kind = ?2 AND device = ?3 AND path IS ?4 AND vault IS ?5
                             FROM stores WHERE id = ?1",
                            params![id, name, device.0.as_slice(), path, vault],
                            |r| r.get(0),
                        )
                        .optional()?;
                    match same {
                        Some(true) => {}
                        Some(false) => {
                            return Err(Error(format!(
                                "Store {store} was already recorded differently"
                            )));
                        }
                        None => {
                            let twin: Option<[u8; 16]> = tx
                                .query_row(
                                    "SELECT id FROM stores
                                     WHERE kind = ?2 AND device = ?3 AND path IS ?4 AND id != ?1",
                                    fields,
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if let Some(twin) = twin {
                                return Err(Error(format!(
                                    "that Store is already recorded, as Store {}",
                                    StoreId(twin)
                                )));
                            }
                            tx.execute(
                                "INSERT INTO stores (id, kind, device, path, vault, added_at_ms)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                                params![id, name, device.0.as_slice(), path, vault, now],
                            )?;
                        }
                    }
                }
                Fact::StoreMoved { store, path } => {
                    let path = canonical(path)?;
                    let kind: Option<String> = tx
                        .query_row(
                            "SELECT kind FROM stores WHERE id = ?1",
                            [store.0.as_slice()],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if kind.as_deref() != Some(LOCAL_DISK) {
                        return Err(Error(format!("no local-disk Store {store}")));
                    }
                    let twin: Option<[u8; 16]> = tx
                        .query_row(
                            "SELECT id FROM stores
                             WHERE kind = ?2 AND path = ?3 AND id != ?1
                               AND device = (SELECT device FROM stores WHERE id = ?1)",
                            params![store.0.as_slice(), LOCAL_DISK, path],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(twin) = twin {
                        return Err(Error(format!(
                            "that folder is already Store {}",
                            StoreId(twin)
                        )));
                    }
                    tx.execute(
                        "UPDATE stores SET path = ?2 WHERE id = ?1",
                        params![store.0.as_slice(), path],
                    )?;
                }
                Fact::VaultReplaced { store, vault } => {
                    let updated = tx.execute(
                        "UPDATE stores SET vault = ?2 WHERE id = ?1 AND kind = ?3",
                        params![store.0.as_slice(), vault, VAULT],
                    )?;
                    if updated == 0 {
                        return Err(Error(format!("no Vault Store {store}")));
                    }
                    tx.execute(
                        "UPDATE copies SET held = 0, recorded_ms = max(?2, recorded_ms + 1)
                         WHERE store = ?1 AND held = 1",
                        params![store.0.as_slice(), now],
                    )?;
                }
                Fact::RuleSet { min_copies } => {
                    if *min_copies == 0 {
                        return Err(Error("a Rule needs at least 1 Copy".into()));
                    }
                    tx.execute(
                        "INSERT INTO rule (one, min_copies) VALUES (1, ?1)
                         ON CONFLICT (one) DO UPDATE SET min_copies = excluded.min_copies",
                        [min_copies],
                    )?;
                }
                Fact::CopyAdded { version, store } | Fact::CopyLost { version, store } => {
                    let exists = |sql: &str, id: &[u8]| -> Result<bool> {
                        Ok(tx.query_row(sql, [id], |_| Ok(())).optional()?.is_some())
                    };
                    if !exists("SELECT 1 FROM versions WHERE id = ?1", &version.0)? {
                        return Err(Error(format!("no Version {version}")));
                    }
                    if !exists("SELECT 1 FROM stores WHERE id = ?1", &store.0)? {
                        return Err(Error(format!("no Store {store}")));
                    }
                    let held = matches!(fact, Fact::CopyAdded { .. });
                    tx.execute(
                        "INSERT INTO copies (version, store, recorded_ms, held)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT (version, store) DO UPDATE
                         SET held = excluded.held,
                             recorded_ms = max(excluded.recorded_ms, copies.recorded_ms + 1)
                         WHERE held != excluded.held",
                        params![version.0.as_slice(), store.0.as_slice(), now, held],
                    )?;
                }
            }
        }
        tx.commit()?;
        drop(db);
        self.changed.send_replace(());
        Ok(Receipt { facts: facts.len() })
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
