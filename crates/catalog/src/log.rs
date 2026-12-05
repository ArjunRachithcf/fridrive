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
    DeviceId, DeviceKey, Error, Fact, FileId, LibraryId, Result, StoreId, StoreKind, VersionId,
    to_i64,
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

/// What an op says: a Fact, or one of two changes only the Catalog makes.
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
    /// The Device signing it takes over from `old`, whose Catalog was
    /// rolled back (`Catalog::succeed`); `proof` is `old`'s signature of
    /// `vouch_bytes`, so only the holder of `old`'s key can name a
    /// successor. It approves the signer wherever `old` is approved, and
    /// `old`'s Stores are reached by the signer from then on.
    Succeeds { old: DeviceId, proof: [u8; 64] },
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

impl SignedOp {
    /// The order every Catalog applies ops in.
    fn key(&self) -> (Hlc, DeviceId, u64) {
        (self.hlc, self.device, self.seq)
    }

    /// The Device that made it.
    pub fn device(&self) -> DeviceId {
        self.device
    }

    pub(crate) fn at_ms(&self) -> u64 {
        self.at_ms
    }

    pub(crate) fn body(&self) -> Result<Body> {
        decode(&self.body)
    }

    /// Whether the Device it names signed it, unchanged, for `library`.
    fn verified(&self, library: LibraryId) -> bool {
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

/// Signs a change of the Device `key`.
#[allow(clippy::too_many_arguments)]
fn sign(
    key: &DeviceKey,
    library: LibraryId,
    prev: [u8; 64],
    seq: u64,
    hlc: Hlc,
    at_ms: u64,
    body: Vec<u8>,
) -> SignedOp {
    let device = key.device();
    let signing: &SigningKey = &key.0;
    let sig = signing
        .sign(&signed_bytes(
            library, device, &prev, seq, hlc, at_ms, &body,
        ))
        .to_bytes();
    SignedOp {
        device,
        seq,
        hlc,
        at_ms,
        body,
        prev,
        sig,
    }
}

/// What a Device whose Catalog was rolled back signs to name the Device
/// `new` that takes over from it in `library`. It starts differently from
/// an op (`fridrive op`) and from TLS's own context, so it can stand in
/// for neither.
fn vouch_bytes(library: LibraryId, old: DeviceId, new: DeviceId) -> Vec<u8> {
    [
        b"fridrive successor 1".as_slice(),
        &library.0,
        &old.0,
        &new.0,
    ]
    .concat()
}

/// Whether `proof` is `old`'s signature naming `new` its successor.
pub(crate) fn vouches(library: LibraryId, old: DeviceId, new: DeviceId, proof: &[u8; 64]) -> bool {
    VerifyingKey::from_bytes(&old.0).is_ok_and(|key| {
        key.verify_strict(
            &vouch_bytes(library, old, new),
            &Signature::from_bytes(proof),
        )
        .is_ok()
    })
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
                prev: r.array()?,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeReport {
    /// How many ops were new here. Duplicates are left out, and so are ops
    /// that follow one not received yet: they come again in a later batch.
    pub added: usize,
    /// Devices whose ops in the batch were not taken in, from the first
    /// one that could not be. The rest of the batch was.
    pub held_back: Vec<HeldBack>,
    /// How many ops were dropped as not signed by the Device they name for
    /// this Library: the Catalog that sent the batch is to blame, not that
    /// Device.
    pub forged: usize,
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
    /// back; once it finds out, it takes a new key (`Catalog::succeed`)
    /// whose changes carry the ones held back.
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
    -- Ops of this Device found elsewhere (another Catalog, a Catalog Copy)
    -- that the log lacks or holds differently: this Catalog was rolled
    -- back. Kept for `succeed`; a Catalog holding any is rolled back.
    CREATE TABLE IF NOT EXISTS returned (
        device BLOB NOT NULL,
        seq INTEGER NOT NULL,
        ms INTEGER NOT NULL,
        count INTEGER NOT NULL,
        at_ms INTEGER NOT NULL,
        body BLOB NOT NULL,
        prev BLOB NOT NULL,
        sig BLOB NOT NULL,
        PRIMARY KEY (device, seq)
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
    insert_into(db, "INSERT INTO ops", op)
}

/// Inserts `op` with `verb`, such as `INSERT INTO ops`.
fn insert_into(db: &Connection, verb: &str, op: &SignedOp) -> Result<()> {
    db.execute(
        &format!("{verb} ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
        params![
            op.device.0.as_slice(),
            to_i64(op.seq, "op number")?,
            to_i64(op.hlc.ms, "clock time")?,
            op.hlc.count,
            to_i64(op.at_ms, "clock time")?,
            op.body,
            op.prev.as_slice(),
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

/// What the log holds of each Device's ops, leaving out `unsure`'s, so
/// another Catalog sends all of them.
pub(crate) fn frontier(db: &Connection, unsure: Option<DeviceId>) -> Result<Frontier> {
    let mut stmt = db.prepare("SELECT device, max(seq) FROM ops GROUP BY device")?;
    let mut held: BTreeMap<DeviceId, u64> = stmt
        .query_map([], |r| {
            Ok((DeviceId(r.get(0)?), r.get::<_, i64>(1)? as u64))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(unsure) = unsure {
        held.remove(&unsure);
    }
    Ok(Frontier(held))
}

/// Every op `theirs` lacks, and the newest op of each Device that both
/// hold, so the receiver can tell if that Device gave the two Catalogs
/// different ops.
pub(crate) fn ops_after(db: &Connection, theirs: &Frontier) -> Result<OpBatch> {
    let mut stmt = db.prepare(&format!(
        "SELECT {COLUMNS} FROM ops WHERE device = ?1 AND seq >= ?2 {ORDER}"
    ))?;
    let mut ops = Vec::new();
    for (device, held) in frontier(db, None)?.0 {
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
/// moves up and its next `ops_after` asks for the rest.
pub(crate) fn ops_after_within(
    db: &Connection,
    theirs: &Frontier,
    max_bytes: usize,
) -> Result<OpBatch> {
    let OpBatch(ops) = ops_after(db, theirs)?;
    let held = |op: &SignedOp| op.seq <= theirs.0.get(&op.device).copied().unwrap_or(0);
    let mut size = 8; // the count in front
    let (mut new, mut full) = (0, false);
    let mut kept = Vec::new();
    for op in ops {
        if held(&op) {
            size += op.encoded_len();
            kept.push(op);
            continue;
        }
        if full {
            continue;
        }
        size += op.encoded_len();
        if size > max_bytes && new > 0 {
            full = true;
            continue;
        }
        new += 1;
        kept.push(op);
    }
    Ok(OpBatch(kept))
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
        let op = sign(
            self.key,
            self.library,
            self.prev,
            seq,
            hlc,
            at_ms,
            encode(body),
        );
        insert(db, &op)?;
        self.last = hlc;
        self.seq = seq;
        self.prev = op.sig;
        Ok(())
    }
}

/// Keeps every op of `me` in `ops` that the log lacks or holds
/// differently, signed by `me` for `library`. Only the Device itself
/// makes its ops, so finding one means its Catalog was rolled back, as
/// when it was restored from a backup while its key survived. Returns
/// whether any was found, now or before.
pub(crate) fn keep_returned(
    db: &Connection,
    library: LibraryId,
    me: DeviceId,
    ops: &[SignedOp],
) -> Result<bool> {
    for op in ops.iter().filter(|op| op.device == me) {
        if stored_sig(db, me, op.seq)? == Some(op.sig) || !op.verified(library) {
            continue;
        }
        insert_into(db, "INSERT OR IGNORE INTO returned", op)?;
    }
    rolled_back(db)
}

/// Whether ops of this Device were found elsewhere that the log lacks or
/// holds differently (`keep_returned`).
pub(crate) fn rolled_back(db: &Connection) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS (SELECT 1 FROM returned)", [], |r| r.get(0))?)
}

/// `device`'s first op, when it says that `device` succeeds another.
pub(crate) fn introduction(db: &Connection, device: DeviceId) -> Result<Option<SignedOp>> {
    let first = db
        .query_row(
            &format!("SELECT {COLUMNS} FROM ops WHERE device = ?1 AND seq = 1"),
            [device.0.as_slice()],
            row,
        )
        .optional()?;
    Ok(first.filter(|op| matches!(op.body(), Ok(Body::Succeeds { .. }))))
}

/// Fills `next`, an empty log, for the Device `new`, which takes over
/// from `old` (this log's own Device, rolled back), so that no number
/// `old` may have used is used again and no change is lost:
///
/// - every other Device's ops, as they are;
/// - `old`'s ops as far as another Catalog is known to hold them too (the
///   `returned` ops say so), then the `returned` ops that follow on from
///   those: what other Catalogs hold of `old`, so they and `next` agree;
/// - `new`'s ops: first `Body::Succeeds`, vouched for by `old`, then every
///   other op of `old` either side holds after that point, signed again
///   by `new` with its clock reading and time kept, so each applies where
///   it did. A Catalog that took in `old`'s ops made after the rollback
///   and one that took in those made before it refuse each other's
///   (`Reason::Reused`), yet both get every change through `new`'s.
pub(crate) fn succeed(
    old_db: &Connection,
    next: &Connection,
    library: LibraryId,
    old: &DeviceKey,
    new: &DeviceKey,
    now: u64,
) -> Result<()> {
    let me = old.device();
    let mut kept: Vec<SignedOp> = Vec::new();
    let mut mine: BTreeMap<u64, SignedOp> = BTreeMap::new();
    for op in all(old_db)? {
        if op.device == me {
            mine.insert(op.seq, op);
        } else {
            kept.push(op);
        }
    }
    let mut returned: BTreeMap<u64, SignedOp> = BTreeMap::new();
    let mut stmt = old_db.prepare(&format!(
        "SELECT {COLUMNS} FROM returned WHERE device = ?1 ORDER BY seq"
    ))?;
    for op in stmt.query_map([me.0.as_slice()], row)? {
        let op = op?;
        returned.insert(op.seq, op);
    }
    // The last of `old`'s ops here that another Catalog holds too: it has
    // the same op, or the op after it, naming this one's signature. Each
    // op names the one before, so every op before it is held there too.
    let shared = (mine.iter().rev())
        .find(|(seq, op)| {
            returned.get(seq).is_some_and(|r| r.sig == op.sig)
                || returned.get(&(*seq + 1)).is_some_and(|r| r.prev == op.sig)
        })
        .map_or(0, |(seq, _)| *seq);
    let mut prev = mine.get(&shared).map_or([0; 64], |op| op.sig);
    kept.extend(mine.range(..=shared).map(|(_, op)| op.clone()));
    let mut want = shared + 1;
    while let Some(op) = returned.get(&want).filter(|op| op.prev == prev) {
        prev = op.sig;
        want += 1;
        kept.push(op.clone());
    }
    let mut again: Vec<&SignedOp> = (mine.range(shared + 1..).map(|(_, op)| op))
        .chain(returned.range(shared + 1..).map(|(_, op)| op))
        .collect();
    again.sort_by_key(|op| (op.hlc, op.seq));
    let mut seen = std::collections::HashSet::new();
    again.retain(|op| seen.insert(op.sig));
    // The first of `new`'s ops and the oldest by clock, so wherever they
    // are sent in clock order its approval comes first.
    let first_hlc = match again.first() {
        Some(op) => op.hlc,
        None => {
            let last = kept.iter().map(|op| op.hlc).max();
            Hlc::after(last.unwrap_or(Hlc { ms: 0, count: 0 }), now)
        }
    };
    let proof = old
        .0
        .sign(&vouch_bytes(library, me, new.device()))
        .to_bytes();
    let succeeds = encode(&Body::Succeeds { old: me, proof });
    let mut ops = vec![sign(new, library, [0; 64], 1, first_hlc, now, succeeds)];
    for op in again {
        let last = ops.last().expect("one at least");
        let (prev, seq) = (last.sig, last.seq + 1);
        ops.push(sign(
            new,
            library,
            prev,
            seq,
            op.hlc,
            op.at_ms,
            op.body.clone(),
        ));
    }
    for op in kept.iter().chain(&ops) {
        insert(next, op)?;
    }
    Ok(())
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
        Body::Succeeds { old, proof } => {
            w.push(14);
            w.extend_from_slice(&old.0);
            w.extend_from_slice(proof);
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
        13 => Fact::StoreReached {
            store: StoreId(r.array()?),
            device: DeviceId(r.array()?),
            path: r.path()?,
        },
        14 => {
            let (old, proof) = (DeviceId(r.array()?), r.array()?);
            r.end()?;
            return Ok(Body::Succeeds { old, proof });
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
