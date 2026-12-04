//! The Catalog: every record about a Library, behind the interface chosen in
//! `docs/design/catalog.md`. Callers write with `record` and read with `read`;
//! the SQLite schema stays inside this crate.
//!
//! This first cut holds Devices only. Files, Versions, the signed change log,
//! Jobs and Undo arrive with the tickets that need them.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use rusqlite::{Connection, params};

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
    DeviceApproved { device: DeviceId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub facts: usize,
}

/// A question the Catalog can answer through `read`. Sealed: queries are
/// defined here, so the schema never leaves the Catalog.
pub trait Query: sealed::Run {}

mod sealed {
    pub trait Run {
        type Output;
        fn run(&self, db: &rusqlite::Connection) -> rusqlite::Result<Self::Output>;
    }
}

/// How many Devices and Files the Library has.
pub struct Summary;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryOutput {
    pub devices: u64,
    pub files: u64,
}

impl Query for Summary {}

impl sealed::Run for Summary {
    type Output = SummaryOutput;
    fn run(&self, db: &Connection) -> rusqlite::Result<SummaryOutput> {
        let devices: i64 = db.query_row("SELECT count(*) FROM devices", [], |r| r.get(0))?;
        Ok(SummaryOutput {
            devices: devices as u64,
            files: 0,
        })
    }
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
             CREATE TABLE IF NOT EXISTS devices (
                 id BLOB PRIMARY KEY,
                 approved_at_ms INTEGER NOT NULL
             );",
        )?;
        Ok(Catalog {
            db: Mutex::new(conn),
            clock,
            key,
        })
    }

    /// Every write goes through here, as one transaction.
    pub async fn record(&self, _by: Origin, facts: Vec<Fact>) -> Result<Receipt> {
        let mut db = self.lock();
        let tx = db.transaction()?;
        let now = self.clock.now_ms() as i64;
        for fact in &facts {
            match fact {
                Fact::DeviceApproved { device } => {
                    tx.execute(
                        "INSERT OR IGNORE INTO devices (id, approved_at_ms) VALUES (?1, ?2)",
                        params![device.0.as_slice(), now],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(Receipt { facts: facts.len() })
    }

    pub fn read<Q: Query>(&self, q: Q) -> Result<<Q as sealed::Run>::Output> {
        Ok(sealed::Run::run(&q, &self.lock())?)
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
