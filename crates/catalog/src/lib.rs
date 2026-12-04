//! The Catalog: every record about a Library, behind the interface chosen in
//! `docs/design/catalog.md`. Callers write with `record` and read with `read`;
//! the SQLite schema stays inside this crate.
//!
//! This cut holds Devices, Files, their Versions and which Files are in the
//! Trash. The signed change log, Jobs, Undo and Trash expiry arrive with the
//! tickets that need them.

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

pub struct Catalog {
    db: Mutex<Connection>,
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
             );",
        )?;
        Ok(Catalog {
            db: Mutex::new(conn),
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
            }
        }
        tx.commit()?;
        Ok(Receipt { facts: facts.len() })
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
