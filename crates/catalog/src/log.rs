//! The change log (ADR 0003): every change to the Catalog is a signed op,
//! stamped with a hybrid logical clock, kept in SQLite and exchanged with
//! other Devices through `ops_after` and `merge`.
//!
//! The Catalog's tables are what the log gives when its ops are applied in
//! clock order, so the newest change wins per field. Ops arriving older
//! than the newest one applied make the Catalog take back the ops after
//! them and apply those again (`rewind`), so every Device that holds the
//! same ops holds the same records, whatever order they came in.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{
    Answer, DeviceId, DeviceKey, Error, Fact, FileId, JobId, JobKind, LibraryId, Media, Result,
    StoreId, StoreKind, VersionId, to_i64,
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

/// What an op says: a Fact, or one of the changes only the Catalog makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Body {
    /// Any Fact but `FileMoved`, which is logged as `Moved`.
    Fact(Fact),
    /// A `FileMoved`, naming the File it replaced at `path` when it was
    /// recorded, if any. Another File found there when it is applied got
    /// there concurrently, and moves aside instead of being replaced.
    Moved {
        file: FileId,
        path: PathBuf,
        replaces: Option<FileId>,
    },
    /// A File known but at no path; only from logging a Catalog made
    /// before the log (`log_existing`).
    FileKept(FileId),
    /// A `DeviceRemoved`, naming how many of the Device's ops count: as
    /// many as the Device removing it held (see `standing`).
    Removed { device: DeviceId, upto: u64 },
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
    /// The signature of this Device's op before it; zeros for its first.
    prev: [u8; 64],
    sig: [u8; 64],
}

/// Where an op stands in the order ops are applied, as the ops table
/// holds it: clock time, clock count, Device, number.
pub(crate) type Position = (i64, u32, [u8; 32], i64);

fn position(hlc: Hlc, device: DeviceId, seq: u64) -> Result<Position> {
    Ok((
        to_i64(hlc.ms, "clock time")?,
        hlc.count,
        device.0,
        to_i64(seq, "op number")?,
    ))
}

impl SignedOp {
    /// The order every Catalog applies ops in.
    fn key(&self) -> (Hlc, DeviceId, u64) {
        (self.hlc, self.device, self.seq)
    }

    pub(crate) fn position(&self) -> Result<Position> {
        position(self.hlc, self.device, self.seq)
    }

    pub(crate) fn device(&self) -> DeviceId {
        self.device
    }

    pub(crate) fn seq(&self) -> u64 {
        self.seq
    }

    pub(crate) fn at_ms(&self) -> u64 {
        self.at_ms
    }

    pub(crate) fn body(&self) -> Result<Body> {
        decode(&self.body)
    }

    /// Whether the Device it names signed it, unchanged, for `library`.
    pub(crate) fn verified(&self, library: LibraryId) -> bool {
        let Ok(key) = VerifyingKey::from_bytes(&self.device.0) else {
            return false;
        };
        let signed = signed_bytes(
            library,
            self.device,
            &self.prev,
            self.seq,
            self.hlc,
            self.at_ms,
            &self.body,
        );
        key.verify_strict(&signed, &Signature::from_bytes(&self.sig))
            .is_ok()
    }
}

/// What a Device signs. Each op names the signature of the Device's op
/// before it (`prev`, zeros for the first), so two Catalogs whose newest op
/// of a Device is the same hold the same ops of it, and the Library it was
/// made in, so a Device's ops cannot be replayed into another Library.
fn signed_bytes(
    library: LibraryId,
    device: DeviceId,
    prev: &[u8; 64],
    seq: u64,
    hlc: Hlc,
    at_ms: u64,
    body: &[u8],
) -> Vec<u8> {
    let mut w = Vec::with_capacity(160 + body.len());
    w.extend_from_slice(b"fridrive op 3");
    w.extend_from_slice(&library.0);
    w.extend_from_slice(&device.0);
    w.extend_from_slice(prev);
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

impl SignedOp {
    /// How many bytes it takes in `OpBatch::to_bytes`.
    fn encoded_len(&self) -> usize {
        32 + 8 + 8 + 4 + 8 + 8 + self.body.len() + self.prev.len() + self.sig.len()
    }
}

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
            w.extend_from_slice(&op.prev);
            w.extend_from_slice(&op.sig);
        }
        w
    }

    /// The Devices that made a Library, as far as this batch tells: each
    /// one's first change, signed by it for `library`, approves itself.
    /// A Device that joined approved the Device that let it in first, so
    /// every Device's approvals lead back to these.
    pub fn founders(&self, library: LibraryId) -> Vec<DeviceId> {
        let mut founders = Vec::new();
        for op in &self.0 {
            let approves_itself = matches!(
                op.body(),
                Ok(Body::Fact(Fact::DeviceApproved { device })) if device == op.device
            );
            let first = op.seq == 1 && approves_itself && op.verified(library);
            if first && !founders.contains(&op.device) {
                founders.push(op.device);
            }
        }
        founders
    }

    /// Reads a batch made by `to_bytes`, or several such batches one after
    /// another as one, as a Catalog Copy holds them (a whole log, then the
    /// changes after it). Signatures are checked by `merge`.
    pub fn from_bytes(bytes: &[u8]) -> Result<OpBatch> {
        let mut r = Reader(bytes);
        let mut ops = Vec::new();
        loop {
            let n = r.u64()?;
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
                    prev: r.array()?,
                    sig: r.array()?,
                });
            }
            if r.end().is_ok() {
                return Ok(OpBatch(ops));
            }
        }
    }
}

/// What a Catalog holds of each Device's ops: all of them up to a count.
/// A Catalog sends its Frontier to another, which answers with `ops_after`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frontier(BTreeMap<DeviceId, u64>);

impl Frontier {
    /// The Frontier as bytes, to carry over a Link.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Vec::new();
        put_u64(&mut w, self.0.len() as u64);
        for (device, held) in &self.0 {
            w.extend_from_slice(&device.0);
            put_u64(&mut w, *held);
        }
        w
    }

    /// What a Catalog holding this Frontier holds once it takes in `batch`,
    /// a batch `ops_after` or `ops_after_within` made for it: each Device's
    /// ops come as a run with no gap, so the newest of each is how far it
    /// goes.
    pub fn with(&self, batch: &OpBatch) -> Frontier {
        let mut held = self.0.clone();
        for op in &batch.0 {
            let n = held.entry(op.device).or_default();
            *n = (*n).max(op.seq);
        }
        Frontier(held)
    }

    /// Whether a Catalog holding this Frontier holds any op of `device`.
    pub(crate) fn names(&self, device: DeviceId) -> bool {
        self.0.contains_key(&device)
    }

    /// Whether a Catalog holding this Frontier holds every op `other` names.
    pub fn includes(&self, other: &Frontier) -> bool {
        (other.0.iter()).all(|(device, n)| self.0.get(device).copied().unwrap_or(0) >= *n)
    }

    /// What a Catalog holds once it holds what either Frontier names.
    pub fn joined(&self, other: &Frontier) -> Frontier {
        let mut held = self.0.clone();
        for (device, n) in &other.0 {
            let mine = held.entry(*device).or_default();
            *mine = (*mine).max(*n);
        }
        Frontier(held)
    }

    /// How many ops of `batch` a Catalog holding this Frontier lacks.
    pub fn lacks(&self, batch: &OpBatch) -> usize {
        let held = |op: &SignedOp| op.seq <= self.0.get(&op.device).copied().unwrap_or(0);
        batch.0.iter().filter(|op| !held(op)).count()
    }

    /// Reads a Frontier made by `to_bytes`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Frontier> {
        let mut r = Reader(bytes);
        let n = r.u64()?;
        let mut held = BTreeMap::new();
        for _ in 0..n {
            held.insert(DeviceId(r.array()?), r.u64()?);
        }
        r.end()?;
        Ok(Frontier(held))
    }
}

/// The newest change a Catalog holds of each Device, by number and
/// signature. Each change names the signature of the one before it, so a
/// Catalog that holds these holds every change before them too, the very
/// same ones (ADR 0027).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heads(BTreeMap<DeviceId, (u64, [u8; 64])>);

impl Heads {
    /// The Heads as bytes, to keep or carry over a Link.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Vec::new();
        put_u64(&mut w, self.0.len() as u64);
        for (device, (seq, sig)) in &self.0 {
            w.extend_from_slice(&device.0);
            put_u64(&mut w, *seq);
            w.extend_from_slice(sig);
        }
        w
    }

    /// Reads Heads made by `to_bytes`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Heads> {
        let mut r = Reader(bytes);
        let n = r.u64()?;
        let mut heads = BTreeMap::new();
        for _ in 0..n {
            heads.insert(DeviceId(r.array()?), (r.u64()?, r.array()?));
        }
        r.end()?;
        Ok(Heads(heads))
    }

    /// Whether a Catalog whose newest changes these are holds every change
    /// `other` names, by number.
    pub fn include(&self, other: &Heads) -> bool {
        (other.0.iter()).all(|(d, (seq, _))| self.0.get(d).is_some_and(|(held, _)| held >= seq))
    }

    /// These, of `devices` only.
    pub fn of(&self, devices: &[DeviceId]) -> Heads {
        let mut heads = self.0.clone();
        heads.retain(|d, _| devices.contains(d));
        Heads(heads)
    }
}

/// The newest op of each Device the log holds, or only of `device`.
pub(crate) fn heads(db: &Connection, device: Option<DeviceId>) -> Result<Heads> {
    let mut heads = BTreeMap::new();
    for (device, seq) in frontier(db)?.0 {
        if let Some(sig) = stored_sig(db, device, seq)? {
            heads.insert(device, (seq, sig));
        }
    }
    if let Some(only) = device {
        heads.retain(|d, _| *d == only);
    }
    Ok(Heads(heads))
}

/// The Devices a removal signed by `by` removes, in the log.
pub(crate) fn removed_by(db: &Connection, by: DeviceId) -> Result<Vec<DeviceId>> {
    let mut stmt = db.prepare("SELECT body FROM ops WHERE device = ?1 ORDER BY seq")?;
    let bodies = stmt.query_map([by.0.as_slice()], |r| r.get::<_, Vec<u8>>(0))?;
    let mut removed = Vec::new();
    for body in bodies {
        if let Ok(Body::Removed { device, .. }) = decode(&body?) {
            removed.push(device);
        }
    }
    Ok(removed)
}

/// Whether the log holds every op `heads` names, each with its signature.
pub(crate) fn holds(db: &Connection, heads: &Heads) -> Result<bool> {
    for (device, (seq, sig)) in &heads.0 {
        if stored_sig(db, *device, *seq)? != Some(*sig) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeReport {
    /// How many ops were new here. Duplicates are left out, and so are ops
    /// that follow one not received yet: they come again in a later batch.
    pub added: usize,
    /// How many ops held already were taken back and applied again, because
    /// ops older than them came in: a few when Devices write at once, all
    /// of them only when an op older than every other arrives.
    pub rewound: usize,
    /// Devices whose ops in the batch were not taken in, from the first
    /// one that could not be. The rest of the batch was.
    pub held_back: Vec<HeldBack>,
    /// How many ops were dropped as not signed by the Device they name for
    /// this Library: the Catalog that sent the batch is to blame, not that
    /// Device.
    pub forged: usize,
    /// The Devices some of whose ops in the batch were new here and taken
    /// in.
    pub taken_from: BTreeSet<DeviceId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldBack {
    pub device: DeviceId,
    pub reason: Reason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The Device made two different ops with the same number, as when its
    /// Catalog was rolled back while its key survived. Its ops stay held
    /// back until it is repaired.
    Reused,
    /// The op cannot be read, as when a newer Agent made it.
    Unreadable,
    /// The op is stamped more than an hour ahead of this Device's clock;
    /// it is taken in once the clock catches up.
    Ahead,
    /// The Device is not approved here, nor by an op taken in with it.
    NotApproved,
}

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS ops (
        device BLOB NOT NULL,
        seq INTEGER NOT NULL,
        ms INTEGER NOT NULL,
        count INTEGER NOT NULL,
        at_ms INTEGER NOT NULL,
        body BLOB NOT NULL,
        prev BLOB NOT NULL,
        sig BLOB NOT NULL,
        PRIMARY KEY (device, seq)
    );
    CREATE INDEX IF NOT EXISTS ops_order ON ops (ms, count, device, seq);
    -- Ops that show this Device was removed (`standing::shown_removed`),
    -- signed as any other, taken without those before them: never applied.
    CREATE TABLE IF NOT EXISTS removal_shown (
        device BLOB NOT NULL,
        seq INTEGER NOT NULL,
        ms INTEGER NOT NULL,
        count INTEGER NOT NULL,
        at_ms INTEGER NOT NULL,
        body BLOB NOT NULL,
        prev BLOB NOT NULL,
        sig BLOB NOT NULL,
        PRIMARY KEY (device, seq, sig)
    );";

const COLUMNS: &str = "device, seq, ms, count, at_ms, body, prev, sig";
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
        prev: r.get(6)?,
        sig: r.get(7)?,
    })
}

fn insert(db: &Connection, op: &SignedOp) -> Result<()> {
    insert_as(db, "INSERT INTO ops", op)
}

/// Keeps `op` as one that shows this Device was removed; once, however
/// often it is given.
pub(crate) fn keep_shown(db: &Connection, op: &SignedOp) -> Result<()> {
    insert_as(db, "INSERT OR IGNORE INTO removal_shown", op)
}

/// The ops kept by `keep_shown`.
pub(crate) fn shown(db: &Connection) -> Result<Vec<SignedOp>> {
    Ok(db
        .prepare_cached(&format!("SELECT {COLUMNS} FROM removal_shown"))?
        .query_map([], row)?
        .collect::<rusqlite::Result<_>>()?)
}

fn insert_as(db: &Connection, insert: &str, op: &SignedOp) -> Result<()> {
    db.prepare_cached(&format!(
        "{insert} ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
    ))?
    .execute(params![
        op.device.0.as_slice(),
        to_i64(op.seq, "op number")?,
        to_i64(op.hlc.ms, "clock time")?,
        op.hlc.count,
        to_i64(op.at_ms, "clock time")?,
        op.body,
        op.prev.as_slice(),
        op.sig.as_slice()
    ])?;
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
pub(crate) fn held(db: &Connection, device: DeviceId) -> Result<u64> {
    let n: Option<i64> = db.query_row(
        "SELECT max(seq) FROM ops WHERE device = ?1",
        [device.0.as_slice()],
        |r| r.get(0),
    )?;
    Ok(n.unwrap_or(0) as u64)
}

/// The op of `device` numbered `seq`, if the log holds it.
pub(crate) fn get(db: &Connection, device: DeviceId, seq: u64) -> Result<Option<SignedOp>> {
    Ok(db
        .prepare_cached(&format!(
            "SELECT {COLUMNS} FROM ops WHERE device = ?1 AND seq = ?2"
        ))?
        .query_row(params![device.0.as_slice(), to_i64(seq, "op number")?], row)
        .optional()?)
}

/// Where the first op of `device` numbered above `seq` stands, if the log
/// holds one. A Device's ops are applied in the order it numbered them.
pub(crate) fn first_after(db: &Connection, device: DeviceId, seq: u64) -> Result<Option<Position>> {
    let seq = to_i64(seq, "op number")?;
    Ok(db
        .query_row(
            "SELECT ms, count, device, seq FROM ops WHERE device = ?1 AND seq > ?2
             ORDER BY seq LIMIT 1",
            params![device.0.as_slice(), seq],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?)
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

/// What `asker`, removed by `removals` (each by its Device and number), is
/// told this log holds of the Devices `theirs` names, never more than it
/// says: of its own ops, all; of every other Device's, those held before the
/// first of `removals` was taken in, or, where more, those it `handed` over.
/// Without `removals`, it is just what it says, so it learns nothing. Ops
/// are never deleted, so their rowids say in what order they were taken in.
pub(crate) fn frontier_for_removed(
    db: &Connection,
    asker: DeviceId,
    removals: &[(DeviceId, u64)],
    handed: &Frontier,
    theirs: &Frontier,
) -> Result<Frontier> {
    if removals.is_empty() {
        return Ok(theirs.clone());
    }
    let mut first = i64::MAX;
    for (device, seq) in removals {
        let at: i64 = db.query_row(
            "SELECT rowid FROM ops WHERE device = ?1 AND seq = ?2",
            params![device.0.as_slice(), to_i64(*seq, "op number")?],
            |r| r.get(0),
        )?;
        first = first.min(at);
    }
    let mut stmt = db.prepare_cached(
        "SELECT seq FROM ops WHERE device = ?1 AND rowid < ?2 ORDER BY seq DESC LIMIT 1",
    )?;
    let mut told = BTreeMap::new();
    for (&device, &n) in &theirs.0 {
        let before = if device == asker { i64::MAX } else { first };
        let held: Option<i64> = stmt
            .query_row(params![device.0.as_slice(), before], |r| r.get(0))
            .optional()?;
        let handed = handed.0.get(&device).copied().unwrap_or(0);
        told.insert(device, n.min(handed.max(held.unwrap_or(0) as u64)));
    }
    Ok(Frontier(told))
}

/// How far `ops`, which a removed Device told `told` sent and this log has
/// taken in as far as it could, hand over each Device's ops: each one after
/// the one before, with no gap, up to the first this log refused but may
/// take in later. Ops that go another way than the log's, as those of a
/// Device whose Catalog was rolled back, can never be taken in, so they are
/// done with, as far as that Device signed them.
///
/// It follows from what was sent alone. So it counts only what is signed,
/// and never says that the log holds an op the sender left out.
pub(crate) fn handed_over(
    db: &Connection,
    library: LibraryId,
    told: &Frontier,
    mut ops: Vec<SignedOp>,
) -> Result<Frontier> {
    ops.sort_by_key(|op| (op.device, op.seq));
    let mut handed = told.clone();
    for run in ops.chunk_by(|a, b| a.device == b.device) {
        let device = run[0].device;
        let Some(n) = handed.0.get_mut(&device) else {
            continue;
        };
        let mut other_way = *n > held(db, device)?;
        for op in run {
            if op.seq.checked_sub(1) != Some(*n) {
                continue;
            }
            if !other_way {
                match stored_sig(db, device, op.seq)? {
                    Some(sig) if sig == op.sig => {
                        *n = op.seq;
                        continue;
                    }
                    Some(_) => other_way = true,
                    None => other_way = stored_sig(db, device, *n)?.is_some_and(|s| s != op.prev),
                }
            }
            if !other_way || !op.verified(library) {
                break;
            }
            *n = op.seq;
        }
    }
    Ok(handed)
}

/// What one Catalog sent another, kept by the sender from one batch to
/// the next: what the other held at the last, the Devices with ops it
/// lacked there, those of them it took none of in the batch before, and
/// the Devices left out, with how many of their ops the other held when it
/// took none of those sent.
#[derive(Debug, Default, Clone)]
pub struct LastSent {
    theirs: Frontier,
    devices: BTreeSet<DeviceId>,
    untaken_before: BTreeSet<DeviceId>,
    left_out: BTreeMap<DeviceId, u64>,
}

impl LastSent {
    /// The Devices to leave out of the batch for a Catalog holding
    /// `theirs`: those whose ops it took none of in the last two batches,
    /// and those left out before for which it still holds no more. One
    /// batch alone may simply have been lost on the way.
    pub(crate) fn untaken(&mut self, theirs: &Frontier) -> BTreeSet<DeviceId> {
        let at = |f: &Frontier, d: &DeviceId| f.0.get(d).copied().unwrap_or(0);
        let mut untaken = BTreeSet::new();
        for device in &self.devices {
            if at(theirs, device) != at(&self.theirs, device) {
                continue;
            }
            if self.untaken_before.contains(device) {
                self.left_out.insert(*device, at(theirs, device));
            } else {
                untaken.insert(*device);
            }
        }
        self.untaken_before = untaken;
        (self.left_out).retain(|device, held| at(theirs, device) == *held);
        self.left_out.keys().copied().collect()
    }

    /// Notes `batch`, made for a Catalog holding `theirs`.
    pub(crate) fn sent(&mut self, theirs: &Frontier, batch: &OpBatch) {
        let lacked = |op: &&SignedOp| op.seq > theirs.0.get(&op.device).copied().unwrap_or(0);
        self.devices = batch.0.iter().filter(lacked).map(|op| op.device).collect();
        self.theirs = theirs.clone();
    }
}

/// Every op `theirs` lacks, and the newest op of each Device that both
/// hold, so the receiver can tell if that Device gave the two Catalogs
/// different ops.
pub(crate) fn ops_after(db: &Connection, theirs: &Frontier) -> Result<OpBatch> {
    let mut stmt = db.prepare(&format!(
        "SELECT {COLUMNS} FROM ops WHERE device = ?1 AND seq >= ?2 {ORDER}"
    ))?;
    let mut ops = Vec::new();
    for (device, held) in frontier(db)?.0 {
        let have = theirs.0.get(&device).copied().unwrap_or(0).min(held);
        let have = to_i64(have, "op number")?;
        for op in stmt.query_map(params![device.0.as_slice(), have], row)? {
            ops.push(op?);
        }
    }
    ops.sort_by_key(SignedOp::key);
    Ok(OpBatch(ops))
}

/// `ops_after`, cut so that `to_bytes` takes at most `max_bytes`, yet
/// always holding one op `theirs` lacks, so a sync moves on. The newest op
/// of each Device both hold is always kept, for `merge`'s check. Ops are
/// in clock order, and each Device's in the order it numbered them, so
/// cutting the ones `theirs` lacks after the first that does not fit
/// leaves a run of each Device's ops with no gap: the receiver's Frontier
/// moves up and its next `ops_after` asks for the rest. The ops `theirs`
/// lacks of each Device in `leave_out` are left out.
pub(crate) fn ops_after_within(
    db: &Connection,
    theirs: &Frontier,
    max_bytes: usize,
    leave_out: &BTreeSet<DeviceId>,
) -> Result<OpBatch> {
    // Each Device's ops in the order it numbered them, which is clock order
    // too, read only as far as the batch takes, so a long log is never read
    // whole for one batch.
    let mut starts = Vec::new();
    for (device, held) in frontier(db)?.0 {
        let have = theirs.0.get(&device).copied().unwrap_or(0).min(held);
        starts.push((device, to_i64(have, "op number")?));
    }
    let mut stmts = Vec::new();
    for _ in &starts {
        stmts.push(db.prepare(&format!(
            "SELECT {COLUMNS} FROM ops WHERE device = ?1 AND seq >= ?2 ORDER BY seq"
        ))?);
    }
    let mut runs = Vec::new();
    for (stmt, (device, have)) in stmts.iter_mut().zip(&starts) {
        runs.push(
            stmt.query_map(params![device.0.as_slice(), have], row)?
                .peekable(),
        );
    }
    let held = |op: &SignedOp| op.seq <= theirs.0.get(&op.device).copied().unwrap_or(0);
    let mut size = 8; // the count in front
    let mut kept = Vec::new();
    // The newest op of each Device both hold, first in its run, always goes.
    for run in &mut runs {
        if matches!(run.peek(), Some(Ok(op)) if held(op)) {
            let op = run.next().expect("peeked")?;
            size += op.encoded_len();
            kept.push(op);
        }
    }
    // Past that, a Device left out sends nothing.
    let mut runs: Vec<_> = (runs.into_iter().zip(&starts))
        .filter(|(_, (device, _))| !leave_out.contains(device))
        .map(|(run, _)| run)
        .collect();
    let mut new = 0;
    loop {
        let mut first: Option<(usize, (Hlc, DeviceId, u64))> = None;
        for (i, run) in runs.iter_mut().enumerate() {
            match run.peek() {
                Some(Ok(op)) => {
                    if first.is_none_or(|(_, key)| op.key() < key) {
                        first = Some((i, op.key()));
                    }
                }
                Some(Err(_)) => {
                    run.next().expect("peeked")?;
                }
                None => {}
            }
        }
        let Some((i, _)) = first else { break };
        let op = runs[i].next().expect("peeked")?;
        size += op.encoded_len();
        if size > max_bytes && new > 0 {
            break;
        }
        new += 1;
        kept.push(op);
    }
    kept.sort_by_key(SignedOp::key);
    Ok(OpBatch(kept))
}

/// Hands `f` the ops at or after `from`, or every op, in the order they are
/// applied, one at a time, so a long log is never held in memory whole.
pub(crate) fn each(
    db: &Connection,
    from: Option<Position>,
    mut f: impl FnMut(SignedOp) -> Result<()>,
) -> Result<()> {
    let (ms, count, device, seq) = from.unwrap_or((i64::MIN, 0, [0; 32], i64::MIN));
    let mut stmt = db.prepare(&format!(
        "SELECT {COLUMNS} FROM ops WHERE (ms, count, device, seq) >= (?1, ?2, ?3, ?4) {ORDER}"
    ))?;
    let mut rows = stmt.query(params![ms, count, device, seq])?;
    while let Some(r) = rows.next()? {
        f(row(r)?)?;
    }
    Ok(())
}

/// The ops table's last rowid. It grows with every op added, by any Agent,
/// as ops are never removed.
pub(crate) fn last_added(db: &Connection) -> Result<Option<i64>> {
    Ok(db.query_row("SELECT max(rowid) FROM ops", [], |r| r.get(0))?)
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
/// of each Device, in the order they are applied, the Devices whose ops
/// are held back, and how many ops were dropped as not signed by the
/// Device they name. `now` is this Device's wall clock.
///
/// A forged op is dropped alone, so it can neither block a Device's
/// genuine ops nor get it marked `Reused`: that takes two ops the Device
/// itself signed with one number, or one it signed after an op this
/// Catalog does not hold.
pub(crate) fn fresh(
    db: &Connection,
    library: LibraryId,
    batch: OpBatch,
    now: u64,
) -> Result<(Vec<SignedOp>, Vec<HeldBack>, usize)> {
    let limit = now.saturating_add(MAX_AHEAD_MS);
    let mut ops = batch.0;
    ops.sort_by_key(|op| (op.device, op.seq));
    let mut fresh: Vec<SignedOp> = Vec::new();
    let mut held_back: Vec<HeldBack> = Vec::new();
    let mut forged = 0;
    // Per Device: the number wanted next, and the signature of the op before.
    let mut next: BTreeMap<DeviceId, (u64, [u8; 64])> = BTreeMap::new();
    let mut taken: BTreeMap<(DeviceId, u64), [u8; 64]> = BTreeMap::new();
    for op in ops {
        let device = op.device;
        if held_back.iter().any(|h| h.device == device) {
            continue;
        }
        if !op.verified(library) {
            forged += 1;
            continue;
        }
        let (want, prev) = match next.get(&device) {
            Some(next) => *next,
            None => {
                let held = held(db, device)?;
                let prev = stored_sig(db, device, held)?.unwrap_or([0; 64]);
                (held + 1, prev)
            }
        };
        next.insert(device, (want, prev));
        let reason = if op.seq < want {
            let same = match taken.get(&(device, op.seq)) {
                Some(sig) => Some(*sig),
                None => stored_sig(db, device, op.seq)?,
            };
            match same {
                Some(sig) if sig != op.sig => Some(Reason::Reused),
                _ => continue,
            }
        } else if op.seq > want {
            continue; // the ops between come in a later batch
        } else if op.prev != prev {
            Some(Reason::Reused)
        } else if op.body().is_err() {
            Some(Reason::Unreadable)
        } else if op.hlc.ms > limit || op.at_ms > limit {
            Some(Reason::Ahead)
        } else {
            None
        };
        match reason {
            Some(reason) => {
                fresh.retain(|f| f.device != device || reason != Reason::Reused);
                held_back.push(HeldBack { device, reason });
            }
            None => {
                next.insert(device, (want + 1, op.sig));
                taken.insert((device, op.seq), op.sig);
                fresh.push(op);
            }
        }
    }
    fresh.sort_by_key(SignedOp::key);
    Ok((fresh, held_back, forged))
}

fn stored_sig(db: &Connection, device: DeviceId, seq: u64) -> Result<Option<[u8; 64]>> {
    Ok(db
        .prepare_cached("SELECT sig FROM ops WHERE device = ?1 AND seq = ?2")?
        .query_row(
            params![device.0.as_slice(), to_i64(seq, "op number")?],
            |r| r.get(0),
        )
        .optional()?)
}

/// The approvals and removals in `batch`, if one removes `me`; none
/// otherwise. Signatures are not checked.
pub(crate) fn showing_removal(batch: &OpBatch, me: DeviceId) -> Vec<SignedOp> {
    // By its kind first, as a batch can be long.
    let of_kind = |op: &&SignedOp, kinds: &[u8]| op.body.first().is_some_and(|k| kinds.contains(k));
    let removes_me = (batch.0.iter())
        .filter(|op| of_kind(op, &[14]))
        .any(|op| matches!(op.body(), Ok(Body::Removed { device, .. }) if device == me));
    if !removes_me {
        return Vec::new();
    }
    (batch.0.iter())
        .filter(|op| of_kind(op, &[0, 14]))
        .cloned()
        .collect()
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
    library: LibraryId,
    key: &'k DeviceKey,
    last: Hlc,
    seq: u64,
    prev: [u8; 64],
}

impl<'k> Writer<'k> {
    pub(crate) fn new(
        db: &Connection,
        library: LibraryId,
        key: &'k DeviceKey,
    ) -> Result<Writer<'k>> {
        let seq = held(db, key.device())?;
        Ok(Writer {
            library,
            key,
            last: newest(db)?.map_or(Hlc { ms: 0, count: 0 }, |op| op.hlc),
            seq,
            prev: stored_sig(db, key.device(), seq)?.unwrap_or([0; 64]),
        })
    }

    /// Where `append` with a wall clock reading `now` puts its op.
    pub(crate) fn next(&self, now: u64) -> Result<Position> {
        position(Hlc::after(self.last, now), self.key.device(), self.seq + 1)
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
        self.append_encoded(db, encode(body), at_ms, now)
    }

    /// `append`, of a body already encoded: in tests, one of a kind this
    /// FriDrive cannot read, as a newer one writes.
    pub(crate) fn append_encoded(
        &mut self,
        db: &Connection,
        body: Vec<u8>,
        at_ms: u64,
        now: u64,
    ) -> Result<()> {
        let hlc = Hlc::after(self.last, now);
        let seq = self.seq + 1;
        let device = self.key.device();
        let signing: &SigningKey = &self.key.0;
        let sig = signing
            .sign(&signed_bytes(
                self.library,
                device,
                &self.prev,
                seq,
                hlc,
                at_ms,
                &body,
            ))
            .to_bytes();
        insert(
            db,
            &SignedOp {
                device,
                seq,
                hlc,
                at_ms,
                body,
                prev: self.prev,
                sig,
            },
        )?;
        self.last = hlc;
        self.seq = seq;
        self.prev = sig;
        Ok(())
    }
}

/// Signs again, for `library`, every op of a log made before ops named
/// their Library. Such a log holds only this Device's ops: Devices did not
/// exchange them yet.
pub(crate) fn sign_for(db: &Connection, library: LibraryId, key: &DeviceKey) -> Result<()> {
    let mut stmt = db.prepare(&format!("SELECT {COLUMNS} FROM ops ORDER BY device, seq"))?;
    let ops = stmt
        .query_map([], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut prev = [0; 64];
    for op in ops {
        if op.device != key.device() {
            return Err(Error(format!(
                "the change log holds changes of Device {} made before changes named \
                 their Library",
                op.device
            )));
        }
        let signed = signed_bytes(
            library, op.device, &prev, op.seq, op.hlc, op.at_ms, &op.body,
        );
        let sig = key.0.sign(&signed).to_bytes();
        db.execute(
            "UPDATE ops SET prev = ?1, sig = ?2 WHERE device = ?3 AND seq = ?4",
            params![
                prev.as_slice(),
                sig.as_slice(),
                op.device.0.as_slice(),
                to_i64(op.seq, "op number")?
            ],
        )?;
        prev = sig;
    }
    Ok(())
}

fn encode(body: &Body) -> Vec<u8> {
    let mut w = Vec::new();
    let fact = match body {
        Body::FileKept(file) => {
            w.push(12);
            w.extend_from_slice(&file.0);
            return w;
        }
        Body::Removed { device, upto } => {
            w.push(14);
            w.extend_from_slice(&device.0);
            put_u64(&mut w, *upto);
            return w;
        }
        Body::Moved {
            file,
            path,
            replaces,
        } => {
            w.push(2);
            w.extend_from_slice(&file.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
            if let Some(replaces) = replaces {
                w.extend_from_slice(&replaces.0);
            }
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
            return encode(&Body::Moved {
                file: *file,
                path: path.clone(),
                replaces: None,
            });
        }
        // Logged as `Body::Removed`, which says how many of its ops count;
        // never reached, and none would count.
        Fact::DeviceRemoved { device } => {
            return encode(&Body::Removed {
                device: *device,
                upto: 0,
            });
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
                StoreKind::Proton { device, folder } => {
                    w.push(2);
                    w.extend_from_slice(&device.0);
                    put_bytes(&mut w, folder.as_bytes());
                }
            }
        }
        Fact::StoreMoved { store, path } => {
            w.push(7);
            w.extend_from_slice(&store.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
        }
        Fact::StoreReached {
            store,
            device,
            path,
        } => {
            w.push(13);
            w.extend_from_slice(&store.0);
            w.extend_from_slice(&device.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
        }
        Fact::ProtonReached {
            store,
            device,
            folder,
        } => {
            w.push(20);
            w.extend_from_slice(&store.0);
            w.extend_from_slice(&device.0);
            put_bytes(&mut w, folder.as_bytes());
        }
        Fact::DeviceNamed { device, name } => {
            w.push(23);
            w.extend_from_slice(&device.0);
            put_bytes(&mut w, name.as_bytes());
        }
        Fact::StoreRetired { store } => {
            w.push(21);
            w.extend_from_slice(&store.0);
        }
        Fact::StoreMedia { store, media } => {
            w.push(24);
            w.extend_from_slice(&store.0);
            w.push(media.code());
        }
        Fact::VaultReplaced { store, vault } => {
            w.push(8);
            w.extend_from_slice(&store.0);
            w.extend_from_slice(vault);
        }
        Fact::RuleSet {
            min_copies,
            media,
            offsite,
        } => {
            w.push(9);
            w.extend_from_slice(&min_copies.to_le_bytes());
            // A Rule a FriDrive from before kinds of media can read is
            // written as it wrote it (ADR 0022): nothing more for no
            // offsite Copy, as before offsite was asked for, and 1 for
            // one. Any other is the form 2, which such a FriDrive cannot
            // read and holds back.
            match (media, offsite) {
                (1, 0) => {}
                (1, 1) => w.push(1),
                _ => {
                    w.push(2);
                    w.extend_from_slice(&media.to_le_bytes());
                    w.extend_from_slice(&offsite.to_le_bytes());
                }
            }
        }
        Fact::JobWanted {
            job,
            kind: JobKind::Copy { version, store },
        } => {
            w.push(17);
            w.extend_from_slice(&job.0);
            w.push(0);
            w.extend_from_slice(&version.0);
            w.extend_from_slice(&store.0);
        }
        Fact::JobClaimed { job, until_ms } => {
            w.push(18);
            w.extend_from_slice(&job.0);
            put_u64(&mut w, *until_ms);
        }
        Fact::JobEnded { job } => {
            w.push(19);
            w.extend_from_slice(&job.0);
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
        Fact::CopyGot { version, store } => {
            w.push(22);
            w.extend_from_slice(&version.0);
            w.extend_from_slice(&store.0);
        }
        Fact::CopiesMapped { store, copies } => {
            w.push(25);
            w.extend_from_slice(&store.0);
            put_u64(&mut w, copies.len() as u64);
            for (version, recorded_ms) in copies {
                w.extend_from_slice(&version.0);
                put_u64(&mut w, *recorded_ms);
            }
        }
        Fact::FileAddedBeside { file, path, beside } => {
            w.push(15);
            w.extend_from_slice(&file.0);
            w.extend_from_slice(&beside.0);
            put_bytes(&mut w, path.as_os_str().as_bytes());
        }
        Fact::Answered { file, answer } => {
            w.push(16);
            w.extend_from_slice(&file.0);
            w.push(match answer {
                Answer::SameFile => 0,
                Answer::DifferentFiles => 1,
            });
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
        2 => {
            let (file, path) = (FileId(r.array()?), r.path()?);
            let replaces = match r.0.is_empty() {
                true => None,
                false => Some(FileId(r.array()?)),
            };
            r.end()?;
            return Ok(Body::Moved {
                file,
                path,
                replaces,
            });
        }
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
                2 => StoreKind::Proton {
                    device: DeviceId(r.array()?),
                    folder: String::from_utf8(r.bytes()?)
                        .map_err(|_| Error("a Proton folder in an op is not UTF-8".into()))?,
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
        9 => {
            let min_copies = u32::from_le_bytes(r.array()?);
            let (media, offsite) = match r.0.is_empty() {
                true => (1, 0),
                false => match r.array::<1>()?[0] {
                    0 => (1, 0),
                    1 => (1, 1),
                    2 => (
                        u32::from_le_bytes(r.array()?),
                        u32::from_le_bytes(r.array()?),
                    ),
                    other => return Err(Error(format!("unknown Rule form {other} in an op"))),
                },
            };
            Fact::RuleSet {
                min_copies,
                media,
                offsite,
            }
        }
        17 => {
            let job = JobId(r.array()?);
            let kind = match r.array::<1>()?[0] {
                0 => JobKind::Copy {
                    version: VersionId(r.array()?),
                    store: StoreId(r.array()?),
                },
                other => return Err(Error(format!("unknown Job kind {other} in an op"))),
            };
            Fact::JobWanted { job, kind }
        }
        18 => Fact::JobClaimed {
            job: JobId(r.array()?),
            until_ms: r.u64()?,
        },
        19 => Fact::JobEnded {
            job: JobId(r.array()?),
        },
        10 => Fact::CopyAdded {
            version: VersionId(r.array()?),
            store: StoreId(r.array()?),
        },
        11 => Fact::CopyLost {
            version: VersionId(r.array()?),
            store: StoreId(r.array()?),
        },
        22 => Fact::CopyGot {
            version: VersionId(r.array()?),
            store: StoreId(r.array()?),
        },
        25 => {
            let store = StoreId(r.array()?);
            let n = r.u64()?;
            // Grown as read, so a count no op could hold is cut short, not
            // taken as room to set aside.
            let mut copies = Vec::new();
            for _ in 0..n {
                copies.push((VersionId(r.array()?), r.u64()?));
            }
            Fact::CopiesMapped { store, copies }
        }
        12 => {
            let file = FileId(r.array()?);
            r.end()?;
            return Ok(Body::FileKept(file));
        }
        14 => {
            let (device, upto) = (DeviceId(r.array()?), r.u64()?);
            r.end()?;
            return Ok(Body::Removed { device, upto });
        }
        13 => Fact::StoreReached {
            store: StoreId(r.array()?),
            device: DeviceId(r.array()?),
            path: r.path()?,
        },
        20 => Fact::ProtonReached {
            store: StoreId(r.array()?),
            device: DeviceId(r.array()?),
            folder: String::from_utf8(r.bytes()?)
                .map_err(|_| Error("a Proton folder in an op is not UTF-8".into()))?,
        },
        21 => Fact::StoreRetired {
            store: StoreId(r.array()?),
        },
        24 => Fact::StoreMedia {
            store: StoreId(r.array()?),
            media: Media::from_code(r.array::<1>()?[0])
                .ok_or_else(|| Error("an unknown kind of media in an op".into()))?,
        },
        23 => Fact::DeviceNamed {
            device: DeviceId(r.array()?),
            name: String::from_utf8(r.bytes()?)
                .map_err(|_| Error("a Device's name in an op is not UTF-8".into()))?,
        },
        15 => {
            let (file, beside) = (FileId(r.array()?), FileId(r.array()?));
            Fact::FileAddedBeside {
                file,
                path: r.path()?,
                beside,
            }
        }
        16 => Fact::Answered {
            file: FileId(r.array()?),
            answer: match r.array::<1>()?[0] {
                0 => Answer::SameFile,
                1 => Answer::DifferentFiles,
                other => return Err(Error(format!("unknown answer {other} in an op"))),
            },
        },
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
