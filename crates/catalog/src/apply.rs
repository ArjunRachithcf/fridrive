//! How Facts change the Catalog's tables.
//!
//! `check` holds the refusals for this Device's own writes. `apply` makes
//! the change and never refuses: ops merged from other Devices must apply
//! the same way everywhere, so a clash resolves in clock order instead (a
//! newer File at a path takes it; a newer Rule replaces the older), and an
//! op whose File, Version or Store is not known yet changes nothing.
//!
//! A File that joined another (`Answer::SameFile`) is that File: a change
//! to it is made to the File it joined (`joined`).

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Params, Row, params};

use crate::log::{self, Body};
use crate::{
    Answer, DeviceId, DeviceKey, Error, Fact, FileId, JobId, JobKind, LOCAL_DISK, LibraryId, Media,
    Newest, Outlook, PROTON, Question, Result, Rule, StoreId, StoreKind, VAULT, VersionId, holder,
    holders, in_use_at, joined, place, shown, to_i64,
};

/// Refuses a Fact this Device may not record, as documented on `Fact`.
/// Paths are canonical already.
/// `by` is this Device.
pub(crate) fn check(db: &Connection, fact: &Fact, by: DeviceId) -> Result<()> {
    match fact {
        Fact::DeviceApproved { device } => {
            if exists(db, "SELECT 1 FROM removed WHERE device = ?1", &device.0)? {
                return Err(Error(format!(
                    "Device {device} was removed from the Library for good; \
                     it can join again only as a new Device"
                )));
            }
        }
        Fact::DeviceRemoved { device } => {
            if *device == by {
                return Err(Error(
                    "a Device cannot remove itself; remove it from another Device".into(),
                ));
            }
            // One not approved here yet may be removed: its approval may
            // still be on its way.
            if exists(db, "SELECT 1 FROM removed WHERE device = ?1", &device.0)? {
                return Err(Error(format!("Device {device} was removed already")));
            }
        }
        Fact::DeviceNamed { device, name } => {
            crate::device_name(name).map_err(Error)?;
            if exists(db, "SELECT 1 FROM removed WHERE device = ?1", &device.0)? {
                return Err(Error(format!(
                    "Device {device} was removed from the Library"
                )));
            }
        }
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
                    if let Some(other) = in_use_at(db, path)?.first() {
                        return Err(Error(format!(
                            "path {} is held by File {other}",
                            shown(path)
                        )));
                    }
                }
            }
        }
        Fact::FileAddedBeside { file, path, beside } => {
            if place(db, *file)?.is_some() {
                return Err(Error(format!("File {file} is already recorded")));
            }
            if place(db, *beside)?.flatten().as_deref() != Some(bytes(path)) {
                return Err(Error(format!(
                    "File {beside} is not at {}",
                    shown(bytes(path))
                )));
            }
        }
        Fact::Answered { file, .. } => {
            let answer: Option<Option<i64>> = db
                .query_row(
                    "SELECT answer FROM asked WHERE file = ?1",
                    [file.0.as_slice()],
                    |r| r.get(0),
                )
                .optional()?;
            match answer {
                None => {
                    return Err(Error(format!(
                        "the Review queue holds no question about File {file}"
                    )));
                }
                Some(Some(_)) => {
                    return Err(Error(format!(
                        "the question about File {file} was already answered"
                    )));
                }
                Some(None) => {}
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
            let file = &joined(db, *file)?;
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
                             WHERE kind = ?2 AND device = ?3 AND path IS ?4 AND id != ?1
                               AND retired_ms IS NULL",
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
            not_retired(db, *store)?;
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
            not_retired(db, *store)?;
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
        Fact::ProtonReached {
            store,
            device,
            folder,
        } => {
            if *device != by {
                return Err(Error(
                    "only a Device itself records that it reaches a Store".into(),
                ));
            }
            not_retired(db, *store)?;
            if kind(db, *store)?.as_deref() != Some(PROTON) {
                return Err(Error(format!("no Proton Store {store}")));
            }
            let twin: Option<[u8; 16]> = db
                .query_row(
                    "SELECT id FROM stores
                     WHERE kind = ?2 AND path = ?3 AND device = ?4 AND id != ?1",
                    params![store.0.as_slice(), PROTON, folder.as_bytes(), device.0],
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
        Fact::StoreMedia { store, media } => {
            if kind(db, *store)?.as_deref() != Some(LOCAL_DISK) {
                return Err(Error(format!("no local-disk Store {store}")));
            }
            not_retired(db, *store)?;
            if !matches!(media, Media::DeviceDisk | Media::ExternalDisk) {
                return Err(Error(
                    "a local-disk Store is on a Device disk or an external disk".into(),
                ));
            }
            let reaches: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM stores WHERE id = ?1 AND device = ?2)",
                params![store.0.as_slice(), by.0.as_slice()],
                |r| r.get(0),
            )?;
            if !reaches {
                return Err(Error(
                    "only the Device that reaches a Store records its kind of media".into(),
                ));
            }
        }
        Fact::CopiesMapped { store, .. } => {
            match kind(db, *store)?.as_deref() {
                None => return Err(Error(format!("no Store {store}"))),
                Some(VAULT) => {
                    return Err(Error(
                        "a Device's Vault holds no Catalog Copy of its own".into(),
                    ));
                }
                Some(_) => {}
            }
            let reaches: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM stores WHERE id = ?1 AND device = ?2)",
                params![store.0.as_slice(), by.0.as_slice()],
                |r| r.get(0),
            )?;
            if !reaches {
                return Err(Error(
                    "only the Device that reaches a Store puts its Catalog Copy there".into(),
                ));
            }
        }
        Fact::StoreRetired { store } => match kind(db, *store)?.as_deref() {
            None => return Err(Error(format!("no Store {store}"))),
            Some(VAULT) => {
                return Err(Error(
                    "a Device's Vault is not retired; remove its Device instead".into(),
                ));
            }
            Some(_) => not_retired(db, *store)?,
        },
        Fact::RuleSet {
            min_copies,
            media,
            offsite,
        } => Rule {
            min_copies: *min_copies,
            media: *media,
            offsite: *offsite,
        }
        .check()
        .map_err(Error)?,
        Fact::CopyAdded { version, store }
        | Fact::CopyLost { version, store }
        | Fact::CopyGot { version, store } => {
            if !exists(db, "SELECT 1 FROM versions WHERE id = ?1", &version.0)? {
                return Err(Error(format!("no Version {version}")));
            }
            if kind(db, *store)?.is_none() {
                return Err(Error(format!("no Store {store}")));
            }
        }
        Fact::JobWanted {
            job,
            kind: JobKind::Copy { version, store },
        } => {
            if !exists(db, "SELECT 1 FROM versions WHERE id = ?1", &version.0)? {
                return Err(Error(format!("no Version {version}")));
            }
            if kind(db, *store)?.is_none() {
                return Err(Error(format!("no Store {store}")));
            }
            let same: Option<bool> = db
                .query_row(
                    "SELECT version = ?2 AND store = ?3 FROM jobs WHERE id = ?1",
                    params![job.0.as_slice(), version.0.as_slice(), store.0.as_slice()],
                    |r| r.get(0),
                )
                .optional()?;
            if same == Some(false) {
                return Err(Error(format!("Job {job} was already recorded differently")));
            }
        }
        Fact::JobClaimed { job, .. } | Fact::JobEnded { job } => {
            if !exists(db, "SELECT 1 FROM jobs WHERE id = ?1", &job.0)? {
                return Err(Error(format!("no Job {job}")));
            }
        }
    }
    Ok(())
}

/// How the Device `by` logs `fact`, which `check` accepted.
pub(crate) fn body(db: &Connection, fact: Fact, by: DeviceId) -> Result<Body> {
    Ok(match fact {
        Fact::FileMoved { file, path } => {
            // A File this Device found beside another at the path is the
            // one on its disk, which the move replaced: while the question
            // waits, and after `Answer::DifferentFiles` renamed it in the
            // Library but not on its disk. The File there first, which
            // this Device never held, is not replaced, and moves aside.
            let found: Option<FileId> = db
                .query_row(
                    "SELECT asked.file FROM asked
                     JOIN files AS found ON found.id = asked.file
                     JOIN files AS first ON first.id = asked.beside
                     WHERE asked.device = ?2
                       AND ((asked.answer IS NULL AND found.path = ?1)
                            OR (asked.answer = 1 AND first.path = ?1
                                AND first.id NOT IN (SELECT file FROM trash)))
                     ORDER BY asked.rowid DESC LIMIT 1",
                    params![bytes(&path), by.0.as_slice()],
                    |r| r.get(0).map(FileId),
                )
                .optional()?;
            let mut replaces = found;
            for other in in_use_at(db, bytes(&path))? {
                // One another Device found beside a File is on its disk only.
                if replaces.is_none() && !asked(db, other)? {
                    replaces = Some(other);
                }
            }
            Body::Moved {
                replaces: replaces.filter(|other| *other != file),
                file,
                path,
            }
        }
        Fact::DeviceRemoved { device } => Body::Removed {
            device,
            upto: log::held(db, device)?,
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
            let n = execute(
                db,
                "INSERT OR IGNORE INTO files (id, path, added_at_ms) VALUES (?1, NULL, ?2)",
                params![file.0.as_slice(), at],
            )?;
            if n > 0 {
                into_trash(db, *file, at, KEPT)?;
            }
            return Ok(n > 0);
        }
        Body::Moved {
            file,
            path,
            replaces,
        } => {
            let file = joined(db, *file)?;
            let n = match place(db, file)? {
                None => 0,
                Some(from) => put(db, file, from, bytes(path), *replaces, at, by)?,
            };
            return Ok(n > 0);
        }
        Body::Removed { device, .. } => {
            let n = execute(
                db,
                "INSERT OR IGNORE INTO removed (device, removed_at_ms) VALUES (?1, ?2)",
                params![device.0.as_slice(), at],
            )?;
            return Ok(n > 0);
        }
        Body::Fact(fact) => fact,
    };
    let changed = match fact {
        Fact::DeviceApproved { device } => execute(
            db,
            "INSERT OR IGNORE INTO devices (id, approved_at_ms) VALUES (?1, ?2)",
            params![device.0.as_slice(), at],
        )?,
        // Logged as `Body::Removed`.
        Fact::DeviceRemoved { device } => execute(
            db,
            "INSERT OR IGNORE INTO removed (device, removed_at_ms) VALUES (?1, ?2)",
            params![device.0.as_slice(), at],
        )?,
        Fact::DeviceNamed { device, name } => execute(
            db,
            "INSERT INTO named (device, name) VALUES (?1, ?2)
             ON CONFLICT (device) DO UPDATE SET name = excluded.name
             WHERE name != excluded.name",
            params![device.0.as_slice(), name],
        )?,
        Fact::FileAdded { file, path } => {
            let path = bytes(path);
            match place(db, *file)? {
                None => {
                    // `check` never lets a File be added at a path another
                    // holds, so a holder here means two Devices each added
                    // a File at this path, unaware of the other. The newer
                    // takes it; the older moves aside, still reachable, and
                    // so does a File waiting beside it (`FileAddedBeside`):
                    // two Files not in the Trash share a path only while a
                    // question waits.
                    for older in in_use_at(db, path)? {
                        aside(db, older, path)?;
                    }
                    execute(
                        db,
                        "INSERT INTO files (id, path, added_at_ms, held_by) VALUES (?1, ?2, ?3, ?4)",
                        params![file.0.as_slice(), path, at, by.0.as_slice()],
                    )?
                }
                Some(from) => put(db, *file, from, path, None, at, by)?,
            }
        }
        Fact::FileAddedBeside { file, path, beside } => {
            if place(db, *file)?.is_some() {
                return Ok(false);
            }
            let path = bytes(path);
            // Beside the File it is, should it have joined another.
            let beside = &joined(db, *beside)?;
            let ask = asks(db, *file, path, *beside)?;
            if !ask {
                // `beside` left the path, or shares it with a File added
                // unaware of it: this one is a File added unaware too, as
                // in `FileAdded`. The newer takes the path; the others move
                // aside, so no two Files share a path unasked.
                for older in in_use_at(db, path)? {
                    aside(db, older, path)?;
                }
            }
            execute(
                db,
                "INSERT INTO files (id, path, added_at_ms, held_by) VALUES (?1, ?2, ?3, ?4)",
                params![file.0.as_slice(), path, at, by.0.as_slice()],
            )?;
            if ask {
                execute(
                    db,
                    "INSERT INTO asked (file, beside, device, asked_ms) VALUES (?1, ?2, ?3, ?4)",
                    params![file.0.as_slice(), beside.0.as_slice(), by.0.as_slice(), at],
                )?;
            }
            1
        }
        Fact::Answered { file, answer } => {
            let waiting: Option<([u8; 16], [u8; 32])> = one(
                db,
                "SELECT beside, device FROM asked WHERE file = ?1 AND answer IS NULL",
                [file.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
            let Some((beside, device)) = waiting else {
                return Ok(false);
            };
            let code = match answer {
                Answer::SameFile => 0,
                Answer::DifferentFiles => 1,
            };
            execute(
                db,
                "UPDATE asked SET answer = ?2 WHERE file = ?1",
                params![file.0.as_slice(), code],
            )?;
            match answer {
                Answer::SameFile => join(db, *file, joined(db, FileId(beside))?)?,
                // Renamed only while it still shares its path with the
                // File there first, which may have moved since.
                Answer::DifferentFiles => {
                    if let Some(to) = apart(db, *file, FileId(beside), DeviceId(device))? {
                        execute(
                            db,
                            "UPDATE files SET path = ?2, held_by = NULL WHERE id = ?1",
                            params![file.0.as_slice(), to],
                        )?;
                    }
                }
            }
            1
        }
        // Logged as `Body::Moved`, which says what it replaced.
        Fact::FileMoved { file, path } => {
            let file = joined(db, *file)?;
            match place(db, file)? {
                None => 0,
                Some(from) => put(db, file, from, bytes(path), None, at, by)?,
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
            let file = &joined(db, *file)?;
            if place(db, *file)?.is_none() {
                return Ok(false);
            }
            let added = execute(
                db,
                "INSERT INTO versions
                     (id, file, path, content, size, modified_ms, recorded_ms, recorded_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (id) DO NOTHING",
                params![
                    version.0.as_slice(),
                    file.0.as_slice(),
                    bytes(path),
                    content,
                    to_i64(*size, "size")?,
                    to_i64(*modified_ms, "modified time")?,
                    at,
                    by.0.as_slice()
                ],
            )?;
            if added > 0 {
                // Saved where it still is after it was deleted, it is a File
                // in use (#372). One `KEPT` is not: its Versions are logged
                // after it, whatever became of it.
                if exists(
                    db,
                    "SELECT 1 FROM trash WHERE file = ?1 AND replaced != 2",
                    &file.0,
                )? {
                    put_back(db, *file)?;
                }
                // Its newest Version is at its path on this Device, or not
                // if `Answer::DifferentFiles` renamed it in the Library only.
                execute(
                    db,
                    "UPDATE files SET held_by = CASE WHEN path = ?2 THEN ?3 END
                     WHERE id = ?1 AND held_by IS NOT CASE WHEN path = ?2 THEN ?3 END",
                    params![file.0.as_slice(), bytes(path), by.0.as_slice()],
                )?;
                // Of a File a Catalog from before the log had at no path,
                // the newest Version tells where it was, and until when at
                // least.
                let kept = execute(
                    db,
                    "UPDATE trash SET trashed_ms = ?2 WHERE file = ?1 AND replaced = ?3",
                    params![file.0.as_slice(), at, KEPT],
                )?;
                if kept > 0 {
                    execute(
                        db,
                        "UPDATE files SET path = ?2, held_by = NULL WHERE id = ?1",
                        params![file.0.as_slice(), bytes(path)],
                    )?;
                }
            }
            added
        }
        Fact::FileTrashed { file } => {
            let file = joined(db, *file)?;
            if place(db, file)?.is_none() {
                return Ok(false);
            }
            into_trash(db, file, at, DELETED)?
        }
        Fact::FilePutBack { file } => {
            let file = joined(db, *file)?;
            put_back(db, file)?
        }
        Fact::StoreAdded { store, kind } => {
            let (name, device, path, vault) = columns(kind);
            execute(
                db,
                "INSERT OR IGNORE INTO stores (id, kind, device, path, vault, added_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![store.0.as_slice(), name, device, path, vault, at],
            )?
        }
        // Only the Device that reaches it knows where it is: a move by one
        // that a recovered Device took the disk from since says nothing of
        // it there (ADR 0023).
        Fact::StoreMoved { store, path } => execute(
            db,
            "UPDATE stores SET path = ?2
             WHERE id = ?1 AND kind = ?3 AND path != ?2 AND device = ?4",
            params![store.0.as_slice(), bytes(path), LOCAL_DISK, by.0],
        )?,
        // Only the Device that reaches it says so, so no other Device can
        // take a Store away from the one it is plugged into.
        Fact::StoreReached { device, .. } if *device != by => 0,
        Fact::StoreReached {
            store,
            device,
            path,
        } => execute(
            db,
            "UPDATE stores SET device = ?2, path = ?3
             WHERE id = ?1 AND kind = ?4 AND (device != ?2 OR path != ?3)",
            params![store.0.as_slice(), device.0, bytes(path), LOCAL_DISK],
        )?,
        Fact::ProtonReached { device, .. } if *device != by => 0,
        Fact::ProtonReached {
            store,
            device,
            folder,
        } => execute(
            db,
            "UPDATE stores SET device = ?2, path = ?3
             WHERE id = ?1 AND kind = ?4 AND (device != ?2 OR path != ?3)",
            params![store.0.as_slice(), device.0, folder.as_bytes(), PROTON],
        )?,
        // Only the Device that reaches it says so, as for `StoreReached`,
        // and only of the kinds a local disk can be on.
        Fact::StoreMedia { media, .. }
            if !matches!(media, Media::DeviceDisk | Media::ExternalDisk) =>
        {
            0
        }
        Fact::StoreMedia { store, media } => execute(
            db,
            "UPDATE stores SET media = ?2
             WHERE id = ?1 AND kind = ?3 AND device = ?4 AND media IS NOT ?2",
            params![
                store.0.as_slice(),
                media.code(),
                LOCAL_DISK,
                by.0.as_slice()
            ],
        )?,
        Fact::VaultReplaced { store, vault } => {
            if kind(db, *store)?.as_deref() != Some(VAULT) {
                return Ok(false);
            }
            let mut changed = execute(
                db,
                "UPDATE stores SET vault = ?2 WHERE id = ?1 AND vault != ?2",
                params![store.0.as_slice(), vault],
            )?;
            // A row at a time: with the rewind log's triggers, SQLite
            // keeps every row a statement changes in memory until it ends.
            let held: Vec<i64> = db
                .prepare("SELECT rowid FROM copies WHERE store = ?1 AND held = 1")?
                .query_map([store.0.as_slice()], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for rowid in held {
                changed += db
                    .prepare_cached(
                        "UPDATE copies SET held = 0, recorded_ms = ?2, recorded_by = ?3
                         WHERE rowid = ?1",
                    )?
                    .execute(params![rowid, at, by.0.as_slice()])?;
            }
            changed
        }
        Fact::StoreRetired { store } => {
            let mut changed = execute(
                db,
                "UPDATE stores SET retired_ms = ?2 WHERE id = ?1 AND retired_ms IS NULL",
                params![store.0.as_slice(), at],
            )?;
            // A row at a time, as for a Vault made again.
            let held: Vec<i64> = db
                .prepare("SELECT rowid FROM copies WHERE store = ?1 AND held = 1")?
                .query_map([store.0.as_slice()], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for rowid in held {
                changed += db
                    .prepare_cached(
                        "UPDATE copies SET held = 0, recorded_ms = ?2, recorded_by = ?3
                         WHERE rowid = ?1",
                    )?
                    .execute(params![rowid, at, by.0.as_slice()])?;
            }
            changed
        }
        Fact::RuleSet {
            min_copies,
            media,
            offsite,
        } => execute(
            db,
            "INSERT INTO rule (one, min_copies, media, offsite) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (one) DO UPDATE
             SET min_copies = excluded.min_copies, media = excluded.media,
                 offsite = excluded.offsite
             WHERE min_copies != excluded.min_copies OR media != excluded.media
                 OR offsite != excluded.offsite",
            params![min_copies, media, offsite],
        )?,
        Fact::JobWanted {
            job,
            kind: JobKind::Copy { version, store },
        } => {
            if !exists(db, "SELECT 1 FROM versions WHERE id = ?1", &version.0)?
                || kind(db, *store)?.is_none()
            {
                return Ok(false);
            }
            execute(
                db,
                "INSERT OR IGNORE INTO jobs (id, version, store, wanted_ms)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    job.0.as_slice(),
                    version.0.as_slice(),
                    store.0.as_slice(),
                    at
                ],
            )?
        }
        Fact::JobClaimed { job, until_ms } => claimed(db, *job, by, *until_ms)?,
        Fact::JobEnded { job } => execute(
            db,
            "UPDATE jobs SET ended = 1 WHERE id = ?1 AND ended = 0",
            [job.0.as_slice()],
        )?,
        Fact::CopyAdded { version, store } | Fact::CopyLost { version, store } => {
            if !exists(db, "SELECT 1 FROM versions WHERE id = ?1", &version.0)?
                || kind(db, *store)?.is_none()
            {
                return Ok(false);
            }
            let held = matches!(fact, Fact::CopyAdded { .. });
            // A retired Store holds no Copy, whatever arrives after.
            if held && retired(db, *store)? {
                return Ok(false);
            }
            // Kept when recorded by the Device holding an open Copy Job into
            // the Store, as the Job keeping it in a Vault records it
            // (`KeptInVaults`); `fri get` holds no Job. A Copy in a Store
            // that is not a Vault waits for its Catalog Copy there
            // (`CopiesMapped`, #197). Of a Copy in a Vault lost already, the
            // word of the Vault's own Device stands, whichever came first by
            // the clock: only it knows it let the Copy go (`LostByAnother`,
            // #406).
            execute(
                db,
                "INSERT INTO copies (version, store, recorded_ms, held, kept, recorded_by, mapped)
                 VALUES (?1, ?2, ?3, ?4, ?4 AND EXISTS (SELECT 1 FROM jobs
                     WHERE version = ?1 AND store = ?2 AND ended = 0 AND holder = ?5), ?5,
                     (SELECT kind = ?6 FROM stores WHERE id = ?2))
                 ON CONFLICT (version, store) DO UPDATE
                 SET held = excluded.held, recorded_ms = excluded.recorded_ms,
                     kept = excluded.kept, recorded_by = excluded.recorded_by,
                     mapped = excluded.mapped
                 WHERE held != excluded.held
                     OR (held = 0 AND recorded_by IS NOT excluded.recorded_by
                         AND excluded.recorded_by = (SELECT device FROM stores
                             WHERE id = ?2 AND kind = ?6))",
                params![
                    version.0.as_slice(),
                    store.0.as_slice(),
                    at,
                    held,
                    by.0.as_slice(),
                    VAULT
                ],
            )?
        }
        // Only by the Device that reaches the Store, and only each Copy as
        // it was recorded when that Device read it, one at a time.
        Fact::CopiesMapped { store, copies } => {
            let mut changed = 0;
            for (version, recorded_ms) in copies {
                changed += execute(
                    db,
                    "UPDATE copies SET mapped = 1
                     WHERE version = ?1 AND store = ?2 AND held = 1 AND mapped = 0
                       AND recorded_ms = ?3
                       AND EXISTS (SELECT 1 FROM stores WHERE id = ?2 AND device = ?4)",
                    params![
                        version.0.as_slice(),
                        store.0.as_slice(),
                        to_i64(*recorded_ms, "clock time")?,
                        by.0.as_slice()
                    ],
                )?;
            }
            changed
        }
        // The person's: kept as a last resort no more (`KeptInVaults`).
        Fact::CopyGot { version, store } => execute(
            db,
            "UPDATE copies SET kept = 0
             WHERE version = ?1 AND store = ?2 AND held = 1 AND kept = 1",
            params![version.0.as_slice(), store.0.as_slice()],
        )?,
    };
    Ok(changed > 0)
}

/// Logs the records of a Catalog made before the change log, so that
/// applying the log gives them back as they are, times included.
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
                media: 1,
                offsite: 0,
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

/// Why a File is in the Trash (`trash.replaced`). It was deleted:
const DELETED: i64 = 0;
/// another File was moved over it, so if it is moved after that, it was not
/// deleted, and is back;
const REPLACED: i64 = 1;
/// or the same, in a Catalog from before the log, which kept neither its
/// path nor when (`Body::FileKept`): its newest Version tells them.
const KEPT: i64 = 2;

/// Puts `file` in the Trash. One in it as deleted stays as it is; one there
/// for another reason is deleted from now on.
fn into_trash(db: &Connection, file: FileId, at: i64, why: i64) -> Result<usize> {
    Ok(execute(
        db,
        "INSERT INTO trash (file, trashed_ms, replaced) VALUES (?1, ?2, ?3)
         ON CONFLICT (file) DO UPDATE
         SET trashed_ms = excluded.trashed_ms, replaced = excluded.replaced
         WHERE replaced != 0 AND excluded.replaced = 0",
        params![file.0.as_slice(), at, why],
    )?)
}

/// Takes `file` out of the Trash. If another File took its path since, that
/// one keeps it, and this one is listed beside it.
fn put_back(db: &Connection, file: FileId) -> Result<usize> {
    if let Some(path) = path_taken(db, file)? {
        aside(db, file, &path)?;
    }
    Ok(execute(
        db,
        "DELETE FROM trash WHERE file = ?1",
        [file.0.as_slice()],
    )?)
}

/// Moves `file` off `path`, which another File takes: to a name beside it.
fn aside(db: &Connection, file: FileId, path: &[u8]) -> Result<()> {
    execute(
        db,
        "UPDATE files SET path = ?2, held_by = NULL WHERE id = ?1",
        params![file.0.as_slice(), free_name(db, path, "conflict")?],
    )?;
    Ok(())
}

/// The path of `file` if it is in the Trash and another File, not in the
/// Trash, has that path since. Not one that shares it while the Review queue
/// asks about the two (`FileAddedBeside`).
fn path_taken(db: &Connection, file: FileId) -> Result<Option<Vec<u8>>> {
    if !exists(db, "SELECT 1 FROM trash WHERE file = ?1", &file.0)? {
        return Ok(None);
    }
    let Some(path) = place(db, file)?.flatten() else {
        return Ok(None);
    };
    // The File there first that a File waits beside, or else itself.
    let first = |file: FileId| -> Result<FileId> {
        let beside = db
            .prepare_cached("SELECT beside FROM asked WHERE file = ?1 AND answer IS NULL")?
            .query_row([file.0.as_slice()], |r| r.get(0).map(FileId))
            .optional()?;
        beside.map_or(Ok(file), |beside| joined(db, beside))
    };
    for other in in_use_at(db, &path)? {
        if other != file && first(other)? != first(file)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// Puts a known File at `path`, where `from` is where it is now. Files in
/// the Trash stay there, with the path they have. Of the others at `path`,
/// `replaces`, the one the move overwrote where it was made, goes to the
/// Trash; any other, one that got there concurrently or one waiting beside
/// it (`FileAddedBeside`), moves aside, still reachable. A File that was
/// itself only replaced is back from the Trash. Returns how many Files
/// changed.
fn put(
    db: &Connection,
    file: FileId,
    from: Option<Vec<u8>>,
    path: &[u8],
    replaces: Option<FileId>,
    at: i64,
    by: DeviceId,
) -> Result<usize> {
    let back = execute(
        db,
        "DELETE FROM trash WHERE file = ?1 AND replaced != 0",
        [file.0.as_slice()],
    )?;
    if back == 0 && from.as_deref() == Some(path) {
        return Ok(0);
    }
    for other in in_use_at(db, path)? {
        if other == file {
            continue;
        }
        if replaces == Some(other) {
            into_trash(db, other, at, REPLACED)?;
            execute(
                db,
                "UPDATE files SET held_by = NULL WHERE id = ?1",
                [other.0.as_slice()],
            )?;
        } else {
            aside(db, other, path)?;
        }
    }
    Ok(execute(
        db,
        "UPDATE files SET path = ?2, held_by = CASE WHEN held_by = ?3 THEN held_by END
         WHERE id = ?1",
        params![file.0.as_slice(), path, by.0.as_slice()],
    )?)
}

/// Whether `file`, found at `path` beside `beside`, is asked about: only
/// beside another File, known before it, that is at `path` with no File
/// there but those waiting beside it and those in the Trash. Never beside
/// itself, so `joined` never meets a File joined to itself.
fn asks(db: &Connection, file: FileId, path: &[u8], beside: FileId) -> Result<bool> {
    if file == beside {
        return Ok(false);
    }
    if !holders(db, path)?.contains(&beside) {
        return Ok(false);
    }
    for other in in_use_at(db, path)? {
        if other == beside {
            continue;
        }
        let waiting = db
            .prepare_cached(
                "SELECT 1 FROM asked WHERE file = ?1 AND beside = ?2 AND answer IS NULL",
            )?
            .query_row(params![other.0.as_slice(), beside.0.as_slice()], |_| Ok(()))
            .optional()?
            .is_some();
        if !waiting {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A File's newest Version, and its place among all Versions.
#[derive(Clone, Copy)]
struct Top {
    seq: i64,
    newest: Newest,
}

fn newest(db: &Connection, file: FileId) -> Result<Option<Top>> {
    Ok(one(
        db,
        "SELECT seq, id, size, modified_ms FROM versions WHERE file = ?1
             ORDER BY seq DESC LIMIT 1",
        [file.0.as_slice()],
        |r| {
            Ok(Top {
                seq: r.get(0)?,
                newest: Newest {
                    version: VersionId(r.get(1)?),
                    size: r.get::<_, i64>(2)? as u64,
                    modified_ms: r.get::<_, i64>(3)? as u64,
                },
            })
        },
    )
    .optional()?)
}

/// Which of two Files' newest Versions is the newest of the one File they
/// become: the one modified last, or on a tie the one recorded last.
fn on_top(a: Top, b: Top) -> Top {
    std::cmp::max_by_key(a, b, |top| (top.newest.modified_ms, top.seq))
}

/// The name `file`, found by `device` beside the File `beside`, gets once
/// they are two (`Answer::DifferentFiles`); `None` if it keeps its own.
fn apart(
    db: &Connection,
    file: FileId,
    beside: FileId,
    device: DeviceId,
) -> Result<Option<Vec<u8>>> {
    let first = joined(db, beside)?;
    match place(db, file)?.flatten() {
        Some(at) if holders(db, &at)?.contains(&first) => {
            free_name(db, &at, &device.to_string()[..8]).map(Some)
        }
        _ => Ok(None),
    }
}

/// Whether the question about `file` waits for its answer.
pub(crate) fn asked(db: &Connection, file: FileId) -> Result<bool> {
    exists(
        db,
        "SELECT 1 FROM asked WHERE file = ?1 AND answer IS NULL",
        &file.0,
    )
}

/// See `Outlook`.
pub(crate) fn outlook(db: &Connection, of: &Question) -> Result<Outlook> {
    let path = |bytes| PathBuf::from(OsString::from_vec(bytes));
    let beside = joined(db, of.beside)?;
    let trashed = |f: FileId| exists(db, "SELECT 1 FROM trash WHERE file = ?1", &f.0);
    let (found, first) = (newest(db, of.file)?, newest(db, beside)?);
    let top = match (found, first) {
        (Some(a), Some(b)) => Some(on_top(a, b)),
        (a, b) => a.or(b),
    };
    Ok(Outlook {
        found: found.map(|top| top.newest),
        there_first: first.map(|top| top.newest),
        on_top: top.map(|top| top.newest.version),
        path: place(db, of.file)?.flatten().map(path),
        there_first_path: match path_taken(db, beside)? {
            Some(_) => None,
            None => place(db, beside)?.flatten().map(path),
        },
        apart: apart(db, of.file, beside, of.device)?.map(path),
        found_trashed: trashed(of.file)?,
        there_first_trashed: trashed(beside)?,
    })
}

/// Joins `file` to `into` (`Answer::SameFile`): its Versions become
/// `into`'s, the one modified last the newest, and it is at no path; if
/// another File took `into`'s path, `into` takes `file`'s. `into` is in the
/// Trash only if both were.
fn join(db: &Connection, file: FileId, into: FileId) -> Result<()> {
    if file == into {
        return Ok(());
    }
    let (theirs, ours) = (newest(db, into)?, newest(db, file)?);
    execute(
        db,
        "UPDATE versions SET file = ?2 WHERE file = ?1",
        params![file.0.as_slice(), into.0.as_slice()],
    )?;
    if let (Some(a), Some(b)) = (theirs, ours) {
        let top = on_top(a, b).seq;
        if top < a.seq.max(b.seq) {
            execute(
                db,
                "UPDATE versions SET seq = (SELECT max(seq) + 1 FROM versions) WHERE seq = ?1",
                [top],
            )?;
        }
    }
    let taken = path_taken(db, into)?.is_some();
    let trashed = |f: FileId| exists(db, "SELECT 1 FROM trash WHERE file = ?1", &f.0);
    if !trashed(file)? {
        execute(db, "DELETE FROM trash WHERE file = ?1", [into.0.as_slice()])?;
    }
    execute(db, "DELETE FROM trash WHERE file = ?1", [file.0.as_slice()])?;
    // A File whose path another took meanwhile takes this one's, so the one
    // File is still at a path. Either Device may hold the newest Version.
    execute(
        db,
        "UPDATE files SET held_by = NULL,
             path = CASE WHEN ?3 THEN (SELECT path FROM files WHERE id = ?2) ELSE path END
         WHERE id = ?1",
        params![into.0.as_slice(), file.0.as_slice(), taken],
    )?;
    execute(
        db,
        "UPDATE files SET path = NULL, held_by = NULL WHERE id = ?1",
        [file.0.as_slice()],
    )?;
    Ok(())
}

/// The first free path beside `path` named after it with `label`, such as
/// `notes (conflict).txt`, then `notes (conflict 2).txt`, and so on.
fn free_name(db: &Connection, path: &[u8], label: &str) -> Result<Vec<u8>> {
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
            1 => format!(" ({label})"),
            n => format!(" ({label} {n})"),
        };
        let candidate = [dir, stem, label.as_bytes(), ext].concat();
        if holder(db, &candidate)?.is_none() {
            return Ok(candidate);
        }
    }
    unreachable!("some name is free")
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
        StoreKind::Proton { device, folder } => (PROTON, &device.0, Some(folder.as_bytes()), None),
    }
}

/// Records that `by` holds `job` until `until_ms`, unless it ended.
fn claimed(db: &Connection, job: JobId, by: DeviceId, until_ms: u64) -> Result<usize> {
    Ok(execute(
        db,
        "UPDATE jobs SET holder = ?2, until_ms = ?3
         WHERE id = ?1 AND ended = 0 AND (holder IS NOT ?2 OR until_ms IS NOT ?3)",
        params![
            job.0.as_slice(),
            by.0.as_slice(),
            to_i64(until_ms, "lease time")?
        ],
    )?)
}

fn kind(db: &Connection, store: StoreId) -> Result<Option<String>> {
    Ok(one(
        db,
        "SELECT kind FROM stores WHERE id = ?1",
        [store.0.as_slice()],
        |r| r.get(0),
    )
    .optional()?)
}

/// Whether `store` holds a Copy of `version` kept as a last resort
/// (`KeptInVaults`).
pub(crate) fn kept(db: &Connection, version: VersionId, store: StoreId) -> Result<bool> {
    Ok(one(
        db,
        "SELECT EXISTS (SELECT 1 FROM copies
             WHERE version = ?1 AND store = ?2 AND held = 1 AND kept = 1)",
        params![version.0.as_slice(), store.0.as_slice()],
        |r| r.get(0),
    )?)
}

/// Whether `store` was retired (`Fact::StoreRetired`).
fn retired(db: &Connection, store: StoreId) -> Result<bool> {
    exists(
        db,
        "SELECT 1 FROM stores WHERE id = ?1 AND retired_ms IS NOT NULL",
        &store.0,
    )
}

/// Refuses a change to `store` once it is retired.
fn not_retired(db: &Connection, store: StoreId) -> Result<()> {
    match retired(db, store)? {
        true => Err(Error(format!("Store {store} was retired"))),
        false => Ok(()),
    }
}

/// Runs `sql`, prepared once: with the triggers of the tables ops change, that
/// is most of what a small change costs.
fn execute(db: &Connection, sql: &str, params: impl Params) -> rusqlite::Result<usize> {
    db.prepare_cached(sql)?.execute(params)
}

/// The first row of `sql`, prepared once.
fn one<T>(
    db: &Connection,
    sql: &str,
    params: impl Params,
    read: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    db.prepare_cached(sql)?.query_row(params, read)
}

fn exists(db: &Connection, sql: &str, id: &[u8]) -> Result<bool> {
    Ok(one(db, sql, [id], |_| Ok(())).optional()?.is_some())
}

fn known(db: &Connection, file: FileId) -> Result<()> {
    match place(db, file)? {
        Some(_) => Ok(()),
        None => Err(Error(format!("no File {file}"))),
    }
}
