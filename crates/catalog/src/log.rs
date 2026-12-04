//! The change log (ADR 0003): every change to the Catalog is a signed op,
//! stamped with a hybrid logical clock, kept in SQLite and exchanged with
//! other Devices through `ops_after` and `merge`.
//!
//! The Catalog's tables are what the log gives when its ops are applied in
//! clock order, so the newest change wins per field. Ops arriving older
//! than the newest one applied make the Catalog apply the whole log again
//! (`replay`), so every Device that holds the same ops holds the same
//! records, whatever order they came in.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{
    DeviceId, DeviceKey, Error, Fact, FileId, Result, StoreId, StoreKind, VersionId, to_i64,
};

/// A hybrid logical clock reading: the wall clock in milliseconds, and a
/// count that keeps readings apart within one millisecond or while the
/// wall clock is behind a reading already seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Hlc {
    ms: u64,
    count: u32,
}

impl Hlc {
    /// The reading after `last`, the newest one this Device has seen from
    /// any Device, by a wall clock reading `now`.
    fn after(last: Hlc, now: u64) -> Hlc {
        if now > last.ms {
            return Hlc { ms: now, count: 0 };
        }
        match last.count.checked_add(1) {
            Some(count) => Hlc { ms: last.ms, count },
            None => Hlc {
                ms: last.ms + 1,
                count: 0,
            },
        }
    }
}

/// What an op says. Every op but one carries a Fact; `FileKept` only comes
/// from logging a Catalog made before the log (`log_existing`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Body {
    Fact(Fact),
    /// A File known but at no path.
    FileKept(FileId),
}

/// One change, signed by the Device that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedOp {
    device: DeviceId,
    /// Counts this Device's ops from 1, with no gaps.
    seq: u64,
    hlc: Hlc,
    /// When it happened by its Device's wall clock, as `Versions` and `Get`
    /// show it.
    at_ms: u64,
    /// `Body`, encoded: what is signed and kept.
    body: Vec<u8>,
    sig: [u8; 64],
}

impl SignedOp {
    /// The order every Catalog applies ops in.
    fn key(&self) -> (Hlc, DeviceId, u64) {
        (self.hlc, self.device, self.seq)
    }

    fn signed_bytes(&self) -> Vec<u8> {
        signed_bytes(self.device, self.seq, self.hlc, self.at_ms, &self.body)
    }

    pub(crate) fn device(&self) -> DeviceId {
        self.device
    }

    pub(crate) fn at_ms(&self) -> u64 {
        self.at_ms
    }

    pub(crate) fn body(&self) -> Result<Body> {
        decode(&self.body)
    }

    /// Whether the Device it names signed it, unchanged.
    pub(crate) fn verified(&self) -> bool {
        let Ok(key) = VerifyingKey::from_bytes(&self.device.0) else {
            return false;
        };
        key.verify_strict(&self.signed_bytes(), &Signature::from_bytes(&self.sig))
            .is_ok()
    }
}

fn signed_bytes(device: DeviceId, seq: u64, hlc: Hlc, at_ms: u64, body: &[u8]) -> Vec<u8> {
    let mut w = Vec::with_capacity(70 + body.len());
    w.extend_from_slice(b"fridrive op 1");
    w.extend_from_slice(&device.0);
    w.extend_from_slice(&seq.to_le_bytes());
    w.extend_from_slice(&hlc.ms.to_le_bytes());
    w.extend_from_slice(&hlc.count.to_le_bytes());
    w.extend_from_slice(&at_ms.to_le_bytes());
    w.extend_from_slice(body);
    w
}

/// Ops one Catalog sends another, made by `ops_after`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpBatch(pub Vec<SignedOp>);

impl OpBatch {
    /// The batch as bytes, to carry over a Link.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Vec::new();
        put_u64(&mut w, self.0.len() as u64);
        for op in &self.0 {
            w.extend_from_slice(&op.device.0);
            put_u64(&mut w, op.seq);
            put_u64(&mut w, op.hlc.ms);
            w.extend_from_slice(&op.hlc.count.to_le_bytes());
            put_u64(&mut w, op.at_ms);
            put_bytes(&mut w, &op.body);
            w.extend_from_slice(&op.sig);
        }
        w
    }

    /// Reads a batch made by `to_bytes`. Signatures are checked by `merge`.
    pub fn from_bytes(bytes: &[u8]) -> Result<OpBatch> {
        let mut r = Reader(bytes);
        let n = r.u64()?;
        let mut ops = Vec::new();
        for _ in 0..n {
            ops.push(SignedOp {
                device: DeviceId(r.array()?),
                seq: r.u64()?,
                hlc: Hlc {
                    ms: r.u64()?,
                    count: u32::from_le_bytes(r.array()?),
                },
                at_ms: r.u64()?,
                body: r.bytes()?,
                sig: r.array()?,
            });
        }
        r.end()?;
        Ok(OpBatch(ops))
    }
}

/// What a Catalog holds of each Device's ops: all of them up to a count.
/// A Catalog sends its Frontier to another, which answers with `ops_after`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frontier(BTreeMap<DeviceId, u64>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeReport {
    /// How many ops were new here. Duplicates are left out, and so are ops
    /// that follow one not received yet: they come again in a later batch.
    pub added: usize,
}

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS ops (
        device BLOB NOT NULL,
        seq INTEGER NOT NULL,
        ms INTEGER NOT NULL,
        count INTEGER NOT NULL,
        at_ms INTEGER NOT NULL,
        body BLOB NOT NULL,
        sig BLOB NOT NULL,
        PRIMARY KEY (device, seq)
    );
    CREATE INDEX IF NOT EXISTS ops_order ON ops (ms, count, device, seq);";

const COLUMNS: &str = "device, seq, ms, count, at_ms, body, sig";
const ORDER: &str = "ORDER BY ms, count, device, seq";

fn row(r: &rusqlite::Row) -> rusqlite::Result<SignedOp> {
    Ok(SignedOp {
        device: DeviceId(r.get(0)?),
        seq: r.get::<_, i64>(1)? as u64,
        hlc: Hlc {
            ms: r.get::<_, i64>(2)? as u64,
            count: r.get(3)?,
        },
        at_ms: r.get::<_, i64>(4)? as u64,
        body: r.get(5)?,
        sig: r.get(6)?,
    })
}

fn insert(db: &Connection, op: &SignedOp) -> Result<()> {
    db.execute(
        &format!("INSERT INTO ops ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
        params![
            op.device.0.as_slice(),
            to_i64(op.seq, "op number")?,
            to_i64(op.hlc.ms, "clock time")?,
            op.hlc.count,
            to_i64(op.at_ms, "clock time")?,
            op.body,
            op.sig.as_slice()
        ],
    )?;
    Ok(())
}

/// The newest op in the log, by the order ops are applied in.
fn newest(db: &Connection) -> Result<Option<SignedOp>> {
    Ok(db
        .query_row(
            &format!("SELECT {COLUMNS} FROM ops ORDER BY ms DESC, count DESC, device DESC, seq DESC LIMIT 1"),
            [],
            row,
        )
        .optional()?)
}

/// How many ops of `device` the log holds; they are numbered 1 to this.
fn held(db: &Connection, device: DeviceId) -> Result<u64> {
    let n: Option<i64> = db.query_row(
        "SELECT max(seq) FROM ops WHERE device = ?1",
        [device.0.as_slice()],
        |r| r.get(0),
    )?;
    Ok(n.unwrap_or(0) as u64)
}

pub(crate) fn frontier(db: &Connection) -> Result<Frontier> {
    let mut stmt = db.prepare("SELECT device, max(seq) FROM ops GROUP BY device")?;
    let held = stmt
        .query_map([], |r| {
            Ok((DeviceId(r.get(0)?), r.get::<_, i64>(1)? as u64))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Frontier(held))
}

pub(crate) fn ops_after(db: &Connection, theirs: &Frontier) -> Result<OpBatch> {
    let mut stmt = db.prepare(&format!(
        "SELECT {COLUMNS} FROM ops WHERE device = ?1 AND seq > ?2 {ORDER}"
    ))?;
    let mut ops = Vec::new();
    for device in frontier(db)?.0.keys() {
        let have = to_i64(theirs.0.get(device).copied().unwrap_or(0), "op number")?;
        for op in stmt.query_map(params![device.0.as_slice(), have], row)? {
            ops.push(op?);
        }
    }
    ops.sort_by_key(SignedOp::key);
    Ok(OpBatch(ops))
}

/// Every op in the log, in the order they are applied.
pub(crate) fn all(db: &Connection) -> Result<Vec<SignedOp>> {
    let mut stmt = db.prepare(&format!("SELECT {COLUMNS} FROM ops {ORDER}"))?;
    Ok(stmt.query_map([], row)?.collect::<rusqlite::Result<_>>()?)
}

/// Whether the log holds no op yet.
pub(crate) fn empty(db: &Connection) -> Result<bool> {
    Ok(newest(db)?.is_none())
}

/// How far ahead of this Device's wall clock an op may be stamped. An op
/// further ahead waits, with the ops of its Device after it, until the
/// clock catches up, so one Device's wrong clock cannot pull every other
/// Device's clock forward and win every change.
const MAX_AHEAD_MS: u64 = 60 * 60 * 1000;

/// The ops of `batch` the log lacks and that follow on from what it holds
/// of each Device, in the order they are applied. `now` is this Device's
/// wall clock.
///
/// Refuses the batch if it holds an op numbered like one already held or
/// sent alongside it, but different: the Device that signed both reused
/// its numbers (its Catalog rolled back while its key survived), and the
/// Catalogs holding one or the other would never converge.
pub(crate) fn fresh(db: &Connection, batch: OpBatch, now: u64) -> Result<Vec<SignedOp>> {
    let limit = now.saturating_add(MAX_AHEAD_MS);
    let mut ops = batch.0;
    ops.sort_by_key(|op| (op.device, op.seq));
    let mut fresh: Vec<SignedOp> = Vec::new();
    let mut next = BTreeMap::new();
    let mut seen: BTreeMap<(DeviceId, u64), [u8; 64]> = BTreeMap::new();
    for op in ops {
        let numbered = match seen.get(&(op.device, op.seq)) {
            Some(sig) => Some(*sig),
            None => stored_sig(db, op.device, op.seq)?,
        };
        if numbered.is_some_and(|sig| sig != op.sig) {
            return Err(Error(format!(
                "Device {} made two different changes numbered {}",
                op.device, op.seq
            )));
        }
        seen.insert((op.device, op.seq), op.sig);
        let want = match next.get(&op.device) {
            Some(want) => *want,
            None => held(db, op.device)? + 1,
        };
        let ahead = op.hlc.ms > limit || op.at_ms > limit;
        if op.seq == want && !ahead {
            next.insert(op.device, want + 1);
            fresh.push(op);
        } else {
            next.insert(op.device, want);
        }
    }
    fresh.sort_by_key(SignedOp::key);
    Ok(fresh)
}

fn stored_sig(db: &Connection, device: DeviceId, seq: u64) -> Result<Option<[u8; 64]>> {
    Ok(db
        .query_row(
            "SELECT sig FROM ops WHERE device = ?1 AND seq = ?2",
            params![device.0.as_slice(), to_i64(seq, "op number")?],
            |r| r.get(0),
        )
        .optional()?)
}

/// Adds the ops `fresh` chose to the log. Returns whether they all come
/// after every op already applied.
pub(crate) fn keep(db: &Connection, fresh: &[SignedOp]) -> Result<bool> {
    let newest = newest(db)?.map(|op| op.key());
    for op in fresh {
        insert(db, op)?;
    }
    Ok(match (newest, fresh.first()) {
        (Some(newest), Some(first)) => first.key() > newest,
        _ => true,
    })
}

/// Stamps and signs this Device's ops, in one transaction.
pub(crate) struct Writer<'k> {
    key: &'k DeviceKey,
    last: Hlc,
    seq: u64,
}

impl<'k> Writer<'k> {
    pub(crate) fn new(db: &Connection, key: &'k DeviceKey) -> Result<Writer<'k>> {
        Ok(Writer {
            key,
            last: newest(db)?.map_or(Hlc { ms: 0, count: 0 }, |op| op.hlc),
            seq: held(db, key.device())?,
        })
    }

    /// Logs `body`, which happened at `at_ms` by a wall clock now reading
    /// `now`. It comes after every op in the log.
    pub(crate) fn append(
        &mut self,
        db: &Connection,
        body: &Body,
        at_ms: u64,
        now: u64,
    ) -> Result<()> {
        let hlc = Hlc::after(self.last, now);
        let seq = self.seq + 1;
        let device = self.key.device();
        let body = encode(body);
        let signing: &SigningKey = &self.key.0;
        let sig = signing
            .sign(&signed_bytes(device, seq, hlc, at_ms, &body))
            .to_bytes();
        insert(
            db,
            &SignedOp {
                device,
                seq,
                hlc,
                at_ms,
                body,
                sig,
            },
        )?;
        self.last = hlc;
        self.seq = seq;
        Ok(())
    }
}

fn encode(body: &Body) -> Vec<u8> {
    let mut w = Vec::new();
    let fact = match body {
        Body::FileKept(file) => {
            w.push(12);
            w.extend_from_slice(&file.0);
            return w;
        }
        Body::Fact(fact) => fact,
    };
    match fact {
        Fact::DeviceApproved { device } => {
            w.push(0);
            w.extend_from_slice(&device.0);
        }
        Fact::FileAdded { file, path } => {
            w.push(1);
            w.extend_from_slice(&file.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
        }
        Fact::FileMoved { file, path } => {
            w.push(2);
            w.extend_from_slice(&file.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
        }
        Fact::VersionAdded {
            file,
            version,
            path,
            content,
            size,
            modified_ms,
        } => {
            w.push(3);
            w.extend_from_slice(&file.0);
            w.extend_from_slice(&version.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
            put_bytes(&mut w, content);
            put_u64(&mut w, *size);
            put_u64(&mut w, *modified_ms);
        }
        Fact::FileTrashed { file } => {
            w.push(4);
            w.extend_from_slice(&file.0);
        }
        Fact::FilePutBack { file } => {
            w.push(5);
            w.extend_from_slice(&file.0);
        }
        Fact::StoreAdded { store, kind } => {
            w.push(6);
            w.extend_from_slice(&store.0);
            match kind {
                StoreKind::Vault { device, vault } => {
                    w.push(0);
                    w.extend_from_slice(&device.0);
                    w.extend_from_slice(vault);
                }
                StoreKind::LocalDisk { device, path } => {
                    w.push(1);
                    w.extend_from_slice(&device.0);
                    put_bytes(&mut w, path.as_os_str().as_bytes());
                }
            }
        }
        Fact::StoreMoved { store, path } => {
            w.push(7);
            w.extend_from_slice(&store.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
        }
        Fact::VaultReplaced { store, vault } => {
            w.push(8);
            w.extend_from_slice(&store.0);
            w.extend_from_slice(vault);
        }
        Fact::RuleSet { min_copies } => {
            w.push(9);
            w.extend_from_slice(&min_copies.to_le_bytes());
        }
        Fact::CopyAdded { version, store } => {
            w.push(10);
            w.extend_from_slice(&version.0);
            w.extend_from_slice(&store.0);
        }
        Fact::CopyLost { version, store } => {
            w.push(11);
            w.extend_from_slice(&version.0);
            w.extend_from_slice(&store.0);
        }
    }
    w
}

fn decode(bytes: &[u8]) -> Result<Body> {
    let mut r = Reader(bytes);
    let fact = match r.array::<1>()?[0] {
        0 => Fact::DeviceApproved {
            device: DeviceId(r.array()?),
        },
        1 => Fact::FileAdded {
            file: FileId(r.array()?),
            path: r.path()?,
        },
        2 => Fact::FileMoved {
            file: FileId(r.array()?),
            path: r.path()?,
        },
        3 => Fact::VersionAdded {
            file: FileId(r.array()?),
            version: VersionId(r.array()?),
            path: r.path()?,
            content: r.bytes()?,
            size: r.u64()?,
            modified_ms: r.u64()?,
        },
        4 => Fact::FileTrashed {
            file: FileId(r.array()?),
        },
        5 => Fact::FilePutBack {
            file: FileId(r.array()?),
        },
        6 => {
            let store = StoreId(r.array()?);
            let kind = match r.array::<1>()?[0] {
                0 => StoreKind::Vault {
                    device: DeviceId(r.array()?),
                    vault: r.array()?,
                },
                1 => StoreKind::LocalDisk {
                    device: DeviceId(r.array()?),
                    path: r.path()?,
                },
                other => return Err(Error(format!("unknown Store kind {other} in an op"))),
            };
            Fact::StoreAdded { store, kind }
        }
        7 => Fact::StoreMoved {
            store: StoreId(r.array()?),
            path: r.path()?,
        },
        8 => Fact::VaultReplaced {
            store: StoreId(r.array()?),
            vault: r.array()?,
        },
        9 => Fact::RuleSet {
            min_copies: u32::from_le_bytes(r.array()?),
        },
        10 => Fact::CopyAdded {
            version: VersionId(r.array()?),
            store: StoreId(r.array()?),
        },
        11 => Fact::CopyLost {
            version: VersionId(r.array()?),
            store: StoreId(r.array()?),
        },
        12 => {
            let file = FileId(r.array()?);
            r.end()?;
            return Ok(Body::FileKept(file));
        }
        other => return Err(Error(format!("unknown op kind {other}"))),
    };
    r.end()?;
    Ok(Body::Fact(fact))
}

fn put_u64(w: &mut Vec<u8>, n: u64) {
    w.extend_from_slice(&n.to_le_bytes());
}

fn put_bytes(w: &mut Vec<u8>, b: &[u8]) {
    put_u64(w, b.len() as u64);
    w.extend_from_slice(b);
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        if self.0.len() < n {
            return Err(Error("an op is cut short".into()));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("took N bytes"))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn bytes(&mut self) -> Result<Vec<u8>> {
        let n = usize::try_from(self.u64()?).map_err(|_| Error("an op is too long".into()))?;
        Ok(self.take(n)?.to_vec())
    }

    fn path(&mut self) -> Result<PathBuf> {
        Ok(PathBuf::from(OsString::from_vec(self.bytes()?)))
    }

    fn end(&self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error("an op has bytes left over".into()))
        }
    }
}
