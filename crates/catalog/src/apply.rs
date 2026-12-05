//! How Facts change the Catalog's tables.
//!
//! `check` holds the refusals for this Device's own writes. `apply` makes
//! the change and never refuses: ops merged from other Devices must apply
//! the same way everywhere, so a clash resolves in clock order instead (a
//! newer File at a path takes it; a newer Rule replaces the older), and an
//! op whose File, Version or Store is not known yet changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::log::{self, Body, SignedOp};
use crate::{
    DeviceId, DeviceKey, Error, Fact, FileId, LOCAL_DISK, LibraryId, Result, StoreId, StoreKind,
    VAULT, VersionId, holder, place, shown, to_i64,
};

/// Refuses a Fact this Device may not record, as documented on `Fact`.
/// Paths are canonical already.
/// `by` is this Device.
pub(crate) fn check(db: &Connection, fact: &Fact, by: DeviceId) -> Result<()> {
    match fact {
        Fact::DeviceApproved { .. } => {}
        Fact::FileMoved { file, .. } | Fact::FileTrashed { file } | Fact::FilePutBack { file } => {
            known(db, *file)?
        }
        Fact::FileAdded { file, path } => {
            let path = bytes(path);
            match place(db, *file)? {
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
                    if let Some(other) = holder(db, path)? {
                        return Err(Error(format!(
                            "path {} is held by File {other}",
                            shown(path)
                        )));
                    }
                }
            }
        }
        Fact::VersionAdded {
            file,
            version,
            path,
            content,
            size,
            modified_ms,
        } => {
            known(db, *file)?;
            let same: Option<bool> = db
                .query_row(
                    "SELECT file = ?2 AND path = ?3 AND content = ?4
                         AND size = ?5 AND modified_ms = ?6
                     FROM versions WHERE id = ?1",
                    params![
                        version.0.as_slice(),
                        file.0.as_slice(),
                        bytes(path),
                        content,
                        to_i64(*size, "size")?,
                        to_i64(*modified_ms, "modified time")?
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            if same == Some(false) {
                return Err(Error(format!(
                    "Version {version} was already recorded differently"
                )));
            }
        }
        Fact::StoreAdded { store, kind } => {
            let (name, device, path, vault) = columns(kind);
            let id = store.0.as_slice();
            let same: Option<bool> = db
                .query_row(
                    "SELECT kind = ?2 AND device = ?3 AND path IS ?4 AND vault IS ?5
                     FROM stores WHERE id = ?1",
                    params![id, name, device, path, vault],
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
                    let twin: Option<[u8; 16]> = db
                        .query_row(
                            "SELECT id FROM stores
                             WHERE kind = ?2 AND device = ?3 AND path IS ?4 AND id != ?1",
                            params![id, name, device, path],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(twin) = twin {
                        return Err(Error(format!(
                            "that Store is already recorded, as Store {}",
                            StoreId(twin)
                        )));
                    }
                }
            }
        }
        Fact::StoreMoved { store, path } => {
            if kind(db, *store)?.as_deref() != Some(LOCAL_DISK) {
                return Err(Error(format!("no local-disk Store {store}")));
            }
            let twin: Option<[u8; 16]> = db
                .query_row(
                    "SELECT id FROM stores
                     WHERE kind = ?2 AND path = ?3 AND id != ?1
                       AND device = (SELECT device FROM stores WHERE id = ?1)",
                    params![store.0.as_slice(), LOCAL_DISK, bytes(path)],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(twin) = twin {
                return Err(Error(format!(
                    "that folder is already Store {}",
                    StoreId(twin)
                )));
            }
        }
        Fact::StoreReached {
            store,
            device,
            path,
        } => {
            if *device != by {
                return Err(Error(
                    "only a Device itself records that it reaches a Store".into(),
                ));
            }
            if kind(db, *store)?.as_deref() != Some(LOCAL_DISK) {
                return Err(Error(format!("no local-disk Store {store}")));
            }
            let twin: Option<[u8; 16]> = db
                .query_row(
                    "SELECT id FROM stores
                     WHERE kind = ?2 AND path = ?3 AND device = ?4 AND id != ?1",
                    params![store.0.as_slice(), LOCAL_DISK, bytes(path), device.0],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(twin) = twin {
                return Err(Error(format!(
                    "that folder is already Store {}",
                    StoreId(twin)
                )));
            }
        }
        Fact::VaultReplaced { store, .. } => {
            if kind(db, *store)?.as_deref() != Some(VAULT) {
                return Err(Error(format!("no Vault Store {store}")));
            }
        }
        Fact::TakeoverSettled { old, by } => {
            let claimed: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM successors WHERE old = ?1 AND new = ?2)",
                params![old.0.as_slice(), by.0.as_slice()],
                |r| r.get(0),
            )?;
            if !claimed {
                return Err(Error(format!(
                    "Device {by} does not claim to take over from Device {old}"
                )));
            }
        }
        Fact::RuleSet { min_copies } => {
            if *min_copies == 0 {
                return Err(Error("a Rule needs at least 1 Copy".into()));
            }
        }
        Fact::CopyAdded { version, store } | Fact::CopyLost { version, store } => {
            if !exists(db, "SELECT 1 FROM versions WHERE id = ?1", &version.0)? {
                return Err(Error(format!("no Version {version}")));
            }
            if kind(db, *store)?.is_none() {
                return Err(Error(format!("no Store {store}")));
            }
        }
    }
    Ok(())
}

/// How this Device logs `fact`, which `check` accepted.
pub(crate) fn body(db: &Connection, fact: Fact) -> Result<Body> {
    Ok(match fact {
        Fact::FileMoved { file, path } => Body::Moved {
            replaces: holder(db, bytes(&path))?.filter(|other| *other != file),
            file,
            path,
        },
        fact => Body::Fact(fact),
    })
}

/// Makes the change `body` says, which the Device `by` signed and which
/// happened at `at_ms`. Returns whether anything changed.
pub(crate) fn apply(db: &Connection, body: &Body, at_ms: u64, by: DeviceId) -> Result<bool> {
    let at = to_i64(at_ms, "clock time")?;
    let fact = match body {
        Body::FileKept(file) => {
            let n = db.execute(
                "INSERT OR IGNORE INTO files (id, path, added_at_ms) VALUES (?1, NULL, ?2)",
                params![file.0.as_slice(), at],
            )?;
            return Ok(n > 0);
        }
        Body::Moved {
            file,
            path,
            replaces,
        } => {
            let n = match place(db, *file)? {
                None => 0,
                Some(at) => put(db, *file, at, bytes(path), *replaces)?,
            };
            return Ok(n > 0);
        }
        // A claim, which `merge` took in; whether it holds (one claim on
        // `old`) is read from `successors`, whatever order claims arrive.
        // What a claim, or the user's choice between claims, changes is
        // worked out from the whole log (`replay`), never op by op.
        Body::Succeeds { .. } | Body::Fact(Fact::TakeoverSettled { .. }) => return Ok(true),
        Body::Fact(fact) => fact,
    };
    let changed = match fact {
        Fact::DeviceApproved { device } => db.execute(
            "INSERT OR IGNORE INTO devices (id, approved_at_ms) VALUES (?1, ?2)",
            params![device.0.as_slice(), at],
        )?,
        Fact::FileAdded { file, path } => {
            let path = bytes(path);
            match place(db, *file)? {
                None => {
                    // `check` never lets a File be added at a path another
                    // holds, so a holder here means two Devices each added
                    // a File at this path, unaware of the other. The newer
                    // takes it; the older moves aside, still reachable.
                    if let Some(older) = holder(db, path)? {
                        db.execute(
                            "UPDATE files SET path = ?2 WHERE id = ?1",
                            params![older.0.as_slice(), aside(db, path)?],
                        )?;
                    }
                    db.execute(
                        "INSERT INTO files (id, path, added_at_ms) VALUES (?1, ?2, ?3)",
                        params![file.0.as_slice(), path, at],
                    )?
                }
                Some(at) => put(db, *file, at, path, None)?,
            }
        }
        // Logged as `Body::Moved`, which says what it replaced.
        Fact::FileMoved { file, path } => match place(db, *file)? {
            None => 0,
            Some(at) => put(db, *file, at, bytes(path), None)?,
        },
        Fact::VersionAdded {
            file,
            version,
            path,
            content,
            size,
            modified_ms,
        } => {
            if place(db, *file)?.is_none() {
                return Ok(false);
            }
            db.execute(
                "INSERT INTO versions
                     (id, file, path, content, size, modified_ms, recorded_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (id) DO NOTHING",
                params![
                    version.0.as_slice(),
                    file.0.as_slice(),
                    bytes(path),
                    content,
                    to_i64(*size, "size")?,
                    to_i64(*modified_ms, "modified time")?,
                    at
                ],
            )?
        }
        Fact::FileTrashed { file } => {
            if place(db, *file)?.is_none() {
                return Ok(false);
            }
            db.execute(
                "INSERT OR IGNORE INTO trash (file, trashed_ms) VALUES (?1, ?2)",
                params![file.0.as_slice(), at],
            )?
        }
        Fact::FilePutBack { file } => {
            db.execute("DELETE FROM trash WHERE file = ?1", [file.0.as_slice()])?
        }
        Fact::StoreAdded { store, kind } => {
            let (name, device, path, vault) = columns(kind);
            db.execute(
                "INSERT OR IGNORE INTO stores (id, kind, device, path, vault, added_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![store.0.as_slice(), name, device, path, vault, at],
            )?
        }
        Fact::StoreMoved { store, path } => db.execute(
            "UPDATE stores SET path = ?2 WHERE id = ?1 AND kind = ?3 AND path != ?2",
            params![store.0.as_slice(), bytes(path), LOCAL_DISK],
        )?,
        // Only the Device that reaches it says so, so no other Device can
        // take a Store away from the one it is plugged into.
        Fact::StoreReached {
            store,
            device,
            path,
        } => {
            // The Device that took over from it counts as it.
            if successor(db, *device)? != successor(db, by)? {
                return Ok(false);
            }
            db.execute(
                "UPDATE stores SET device = ?2, path = ?3
                 WHERE id = ?1 AND kind = ?4 AND (device != ?2 OR path != ?3)",
                params![store.0.as_slice(), device.0, bytes(path), LOCAL_DISK],
            )?
        }
        Fact::VaultReplaced { store, vault } => {
            if kind(db, *store)?.as_deref() != Some(VAULT) {
                return Ok(false);
            }
            db.execute(
                "UPDATE stores SET vault = ?2 WHERE id = ?1 AND vault != ?2",
                params![store.0.as_slice(), vault],
            )? + db.execute(
                "UPDATE copies SET held = 0, recorded_ms = ?2 WHERE store = ?1 AND held = 1",
                params![store.0.as_slice(), at],
            )?
        }
        Fact::TakeoverSettled { .. } => 0,
        Fact::RuleSet { min_copies } => db.execute(
            "INSERT INTO rule (one, min_copies) VALUES (1, ?1)
             ON CONFLICT (one) DO UPDATE SET min_copies = excluded.min_copies
             WHERE min_copies != excluded.min_copies",
            [min_copies],
        )?,
        Fact::CopyAdded { version, store } | Fact::CopyLost { version, store } => {
            if !exists(db, "SELECT 1 FROM versions WHERE id = ?1", &version.0)?
                || kind(db, *store)?.is_none()
            {
                return Ok(false);
            }
            let held = matches!(fact, Fact::CopyAdded { .. });
            db.execute(
                "INSERT INTO copies (version, store, recorded_ms, held)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (version, store) DO UPDATE
                 SET held = excluded.held, recorded_ms = excluded.recorded_ms
                 WHERE held != excluded.held",
                params![version.0.as_slice(), store.0.as_slice(), at, held],
            )?
        }
    };
    Ok(changed > 0)
}

/// Applies `ops`, which come after every op applied so far, in order.
pub(crate) fn apply_all(db: &Connection, ops: &[SignedOp]) -> Result<()> {
    for op in ops {
        apply(db, &op.body()?, op.at_ms(), op.device())?;
    }
    Ok(())
}

/// Builds the tables again from the whole log. This is what merging an op
/// older than the newest one applied costs: fine for a Library of some
/// hundred thousand records; past that, undo only the ops newer than the
/// arrival and apply them again.
///
/// What counts is worked out from the whole log first, so it does not
/// depend on the order ops arrived in or what else a Catalog took in
/// before a claim (`Body::Succeeds`) reached it:
///
/// - a Device claimed is retired: none of its ops is applied, since the
///   claimant that counts signed each again;
/// - of the claims on one Device, the one that counts is the one the
///   user chose last (`Fact::TakeoverSettled`, from a Device neither
///   retired nor claiming), else the only one; any other claimant's ops
///   are not applied, nor any claimant's while none counts;
/// - only ops of Devices approved from `me`, this Device, by ops applied
///   are applied; `me`'s always are.
pub(crate) fn replay(db: &Connection, me: DeviceId) -> Result<()> {
    db.execute_batch(
        "DELETE FROM copies; DELETE FROM trash; DELETE FROM versions;
         DELETE FROM files; DELETE FROM stores; DELETE FROM rule; DELETE FROM devices;
         DELETE FROM successors;",
    )?;
    let ops = log::all(db)?;
    let bodies = ops.iter().map(SignedOp::body).collect::<Result<Vec<_>>>()?;
    let mut claims: Vec<(usize, log::Claim)> = Vec::new();
    for (i, (op, body)) in ops.iter().zip(&bodies).enumerate() {
        if let Body::Succeeds {
            old, upto, last, ..
        } = body
        {
            let claim = log::Claim {
                old: *old,
                new: op.device(),
                upto: *upto,
                last: *last,
            };
            claims.push((i, claim));
        }
    }
    let retired: BTreeSet<DeviceId> = claims.iter().map(|(_, c)| c.old).collect();
    let claimants: BTreeSet<DeviceId> = claims.iter().map(|(_, c)| c.new).collect();
    let plain = |d: DeviceId| d == me || !(retired.contains(&d) || claimants.contains(&d));
    // Approved from `me` by Devices that neither are claimed nor claim.
    let first = approved(&ops, &bodies, BTreeSet::from([me]), &plain, &|_| None);
    let mut chosen: BTreeMap<DeviceId, DeviceId> = BTreeMap::new();
    for (op, body) in ops.iter().zip(&bodies) {
        if let Body::Fact(Fact::TakeoverSettled { old, by }) = body
            && first.contains(&op.device())
            && plain(op.device())
            && claims.iter().any(|(_, c)| c.old == *old && c.new == *by)
        {
            chosen.insert(*old, *by);
        }
    }
    let all: Vec<log::Claim> = claims.iter().map(|(_, c)| c.clone()).collect();
    let won = log::winners(&all, &chosen);
    let counts = |d: DeviceId| plain(d) || won.values().any(|w| *w == d);
    let approved = approved(&ops, &bodies, first, &counts, &|old| won.get(&old).copied());
    for (op, body) in ops.iter().zip(&bodies) {
        let by = op.device();
        if by == me || (approved.contains(&by) && !retired.contains(&by) && counts(by)) {
            apply(db, body, op.at_ms(), by)?;
        }
    }
    for (i, claim) in &claims {
        let wins = won.get(&claim.old) == Some(&claim.new) && approved.contains(&claim.old);
        db.execute(
            "INSERT OR IGNORE INTO successors (old, new, upto, last, won)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                claim.old.0.as_slice(),
                claim.new.0.as_slice(),
                to_i64(claim.upto, "op number")?,
                claim.last.as_slice(),
                wins
            ],
        )?;
        if wins {
            db.execute(
                "INSERT OR IGNORE INTO devices (id, approved_at_ms) VALUES (?1, ?2)",
                params![
                    claim.new.0.as_slice(),
                    to_i64(ops[*i].at_ms(), "clock time")?
                ],
            )?;
        }
    }
    Ok(())
}

/// The Devices approved from `start` by the `DeviceApproved` ops of
/// Devices `may` lets approve, and through the claimant `claimed` names
/// for each Device approved (it counts, so it is approved with it).
fn approved(
    ops: &[SignedOp],
    bodies: &[Body],
    start: BTreeSet<DeviceId>,
    may: &dyn Fn(DeviceId) -> bool,
    claimed: &dyn Fn(DeviceId) -> Option<DeviceId>,
) -> BTreeSet<DeviceId> {
    let mut approved = start;
    loop {
        let before = approved.len();
        for (op, body) in ops.iter().zip(bodies) {
            if let Body::Fact(Fact::DeviceApproved { device }) = body
                && approved.contains(&op.device())
                && may(op.device())
            {
                approved.insert(*device);
            }
        }
        let by: Vec<DeviceId> = approved.iter().filter_map(|d| claimed(*d)).collect();
        approved.extend(by);
        if approved.len() == before {
            return approved;
        }
    }
}

/// Whether applying `ops` one by one, after every op applied so far, gives
/// what `replay` would: none is a claim or a choice between claims, nor
/// made by a Device claimed or claiming that does not count.
pub(crate) fn plain(db: &Connection, ops: &[SignedOp]) -> Result<bool> {
    for op in ops {
        if matches!(
            op.body()?,
            Body::Succeeds { .. } | Body::Fact(Fact::TakeoverSettled { .. })
        ) {
            return Ok(false);
        }
        let claimed: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM successors WHERE old = ?1)
                 OR EXISTS (SELECT 1 FROM successors WHERE new = ?1 AND won = 0)",
            [op.device().0.as_slice()],
            |r| r.get(0),
        )?;
        if claimed {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Logs the records of a Catalog made before the change log, so that
/// replaying the log gives them back as they are, times included.
pub(crate) fn log_existing(
    db: &Connection,
    library: LibraryId,
    key: &DeviceKey,
    now: u64,
) -> Result<()> {
    type Op = (Body, i64);
    let path = |b: Vec<u8>| PathBuf::from(OsString::from_vec(b));
    let mut ops: Vec<Op> = Vec::new();
    let mut each = |sql: &str, op: &dyn Fn(&Row) -> rusqlite::Result<Op>| -> Result<()> {
        let mut stmt = db.prepare(sql)?;
        for row in stmt.query_map([], op)? {
            ops.push(row?);
        }
        Ok(())
    };
    each(
        "SELECT id, approved_at_ms FROM devices ORDER BY rowid",
        &|r| {
            let device = DeviceId(r.get(0)?);
            Ok((Body::Fact(Fact::DeviceApproved { device }), r.get(1)?))
        },
    )?;
    each(
        "SELECT id, device, path, vault, added_at_ms FROM stores ORDER BY rowid",
        &|r| {
            let device = DeviceId(r.get(1)?);
            let kind = match r.get::<_, Option<Vec<u8>>>(2)? {
                Some(p) => StoreKind::LocalDisk {
                    device,
                    path: path(p),
                },
                None => StoreKind::Vault {
                    device,
                    vault: r.get(3)?,
                },
            };
            let store = StoreId(r.get(0)?);
            Ok((Body::Fact(Fact::StoreAdded { store, kind }), r.get(4)?))
        },
    )?;
    each(
        "SELECT id, path, added_at_ms FROM files ORDER BY rowid",
        &|r| {
            let file = FileId(r.get(0)?);
            let body = match r.get::<_, Option<Vec<u8>>>(1)? {
                Some(p) => Body::Fact(Fact::FileAdded {
                    file,
                    path: path(p),
                }),
                None => Body::FileKept(file),
            };
            Ok((body, r.get(2)?))
        },
    )?;
    each(
        "SELECT file, id, path, content, size, modified_ms, recorded_ms
         FROM versions ORDER BY seq",
        &|r| {
            let fact = Fact::VersionAdded {
                file: FileId(r.get(0)?),
                version: VersionId(r.get(1)?),
                path: path(r.get(2)?),
                content: r.get(3)?,
                size: r.get::<_, i64>(4)? as u64,
                modified_ms: r.get::<_, i64>(5)? as u64,
            };
            Ok((Body::Fact(fact), r.get(6)?))
        },
    )?;
    each("SELECT file, trashed_ms FROM trash ORDER BY rowid", &|r| {
        let file = FileId(r.get(0)?);
        Ok((Body::Fact(Fact::FileTrashed { file }), r.get(1)?))
    })?;
    each(
        "SELECT version, store, held, recorded_ms FROM copies ORDER BY rowid",
        &|r| {
            let (version, store) = (VersionId(r.get(0)?), StoreId(r.get(1)?));
            let fact = match r.get(2)? {
                true => Fact::CopyAdded { version, store },
                false => Fact::CopyLost { version, store },
            };
            Ok((Body::Fact(fact), r.get(3)?))
        },
    )?;
    each(
        &format!(
            "SELECT min_copies, {} FROM rule",
            to_i64(now, "clock time")?
        ),
        &|r| {
            let fact = Fact::RuleSet {
                min_copies: r.get(0)?,
            };
            Ok((Body::Fact(fact), r.get(1)?))
        },
    )?;
    let mut writer = log::Writer::new(db, library, key)?;
    for (body, at) in ops {
        writer.append(db, &body, at as u64, now)?;
    }
    Ok(())
}

/// Puts a known File at `path`, where `at` is where it is now. The File
/// at `path` is no longer at any path if it is `replaces`, the one the move
/// overwrote where it was made; any other got there concurrently and moves
/// aside, still reachable. Returns how many Files changed.
fn put(
    db: &Connection,
    file: FileId,
    at: Option<Vec<u8>>,
    path: &[u8],
    replaces: Option<FileId>,
) -> Result<usize> {
    if at.as_deref() == Some(path) {
        return Ok(0);
    }
    if let Some(other) = holder(db, path)?.filter(|other| *other != file) {
        let to = match replaces == Some(other) {
            true => None,
            false => Some(aside(db, path)?),
        };
        db.execute(
            "UPDATE files SET path = ?2 WHERE id = ?1",
            params![other.0.as_slice(), to],
        )?;
    }
    Ok(db.execute(
        "UPDATE files SET path = ?2 WHERE id = ?1",
        params![file.0.as_slice(), path],
    )?)
}

/// The first free path beside `path` named after it: `notes (conflict).txt`,
/// then `notes (conflict 2).txt`, and so on.
fn aside(db: &Connection, path: &[u8]) -> Result<Vec<u8>> {
    let slash = path.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
    let (dir, name) = path.split_at(slash);
    // Before the last dot, or before `.tar.gz` and the like; a leading dot,
    // as in `.profile`, starts no extension.
    let dot = match name.iter().rposition(|&b| b == b'.').filter(|&i| i > 0) {
        None => name.len(),
        Some(i) if name[..i].ends_with(b".tar") && i > 4 => i - 4,
        Some(i) => i,
    };
    let (stem, ext) = name.split_at(dot);
    for n in 1u64.. {
        let label = match n {
            1 => " (conflict)".to_string(),
            n => format!(" (conflict {n})"),
        };
        let candidate = [dir, stem, label.as_bytes(), ext].concat();
        if holder(db, &candidate)?.is_none() {
            return Ok(candidate);
        }
    }
    unreachable!("some name is free")
}

/// The Device that took over from `device`, and from it in turn, as far
/// as the Catalog knows (`Body::Succeeds`): the claimant that counts;
/// `device` itself when none does.
pub(crate) fn successor(db: &Connection, device: DeviceId) -> Result<DeviceId> {
    let mut current = device;
    // A loop would mean keys were shared between Devices; it ends anyway.
    for _ in 0..64 {
        let mut stmt =
            db.prepare_cached("SELECT new FROM successors WHERE old = ?1 AND won = 1")?;
        let by = stmt
            .query_map([current.0.as_slice()], |r| r.get(0).map(DeviceId))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        match by[..] {
            [next] if next != device => current = next,
            _ => break,
        }
    }
    Ok(current)
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

type StoreColumns<'a> = (
    &'static str,
    &'a [u8],
    Option<&'a [u8]>,
    Option<&'a [u8; 16]>,
);

fn columns(kind: &StoreKind) -> StoreColumns<'_> {
    match kind {
        StoreKind::Vault { device, vault } => (VAULT, &device.0, None, Some(vault)),
        StoreKind::LocalDisk { device, path } => (LOCAL_DISK, &device.0, Some(bytes(path)), None),
    }
}

fn kind(db: &Connection, store: StoreId) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT kind FROM stores WHERE id = ?1",
            [store.0.as_slice()],
            |r| r.get(0),
        )
        .optional()?)
}

fn exists(db: &Connection, sql: &str, id: &[u8]) -> Result<bool> {
    Ok(db.query_row(sql, [id], |_| Ok(())).optional()?.is_some())
}

fn known(db: &Connection, file: FileId) -> Result<()> {
    match place(db, file)? {
        Some(_) => Ok(()),
        None => Err(Error(format!("no File {file}"))),
    }
}
