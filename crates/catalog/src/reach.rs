//! The Versions out of reach: those with no Copy left that a Device of the
//! Library reaches, so that FriDrive cannot make their Copies again by itself.
//! That a Store is unplugged or its Device asleep puts none out of reach: that
//! only waits.
//!
//! What a step nothing undoes would leave is told by a stricter condition, on
//! purpose (`Placement::left_without`): it goes by the Copies that count alone.
//! One that waits for its Store's Catalog Copy (`CopiesMapped`) is in reach
//! here while the Device that put it has the Store, as it can read it; but the
//! step may take that Device away, and until it counts it is no reason to give
//! up another. A Copy that counts and is in no Store given up is in reach
//! after the step too, so a step leaves no Version out of reach, and none with
//! no Copy at all, that was not told of before.
//!
//! The Versions out of reach have a table of their own, which follows from
//! those ops change and is kept in step with them by triggers, as `listed` is:
//! to ask for them costs what they are, not what the Library is.

use std::collections::HashSet;

use rusqlite::Connection;

use crate::{FileId, Query, REACHED, Result, StoreId, VersionId, sealed, writing_unchecked};

/// Picks the Versions out of reach. A Copy is in reach when it is held in a
/// Store of a current Device and counts, or that Device put it. A Version of
/// which no Copy was ever told is none of them while the Device that recorded
/// it is there: it records its Copy right after, and a sync can end between.
fn out() -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM copies WHERE copies.version = versions.id
             AND copies.held = 1 AND (copies.mapped = 1 OR copies.recorded_by =
                 (SELECT device FROM stores WHERE id = copies.store)) AND {REACHED})
         AND (versions.recorded_by IS NULL
             OR versions.recorded_by IN (SELECT device FROM removed)
             OR EXISTS (SELECT 1 FROM copies WHERE copies.version = versions.id))"
    )
}

/// Picks the Copies held still in the Stores of the Devices removed, which
/// count again once another Device adds the Store: not those in their Vaults,
/// which no other can add, nor those that wait, which none but the Device
/// removed could read.
const LEFT_BEHIND: &str = "copies.held = 1 AND copies.mapped = 1 AND copies.store IN
     (SELECT id FROM stores WHERE kind != 'vault' AND device IN (SELECT device FROM removed))";

/// Picks, of `out_of_reach`, the newest Versions of their Files.
const NEWEST: &str = "NOT EXISTS (SELECT 1 FROM versions
     WHERE versions.file = out_of_reach.file AND versions.seq > out_of_reach.seq)";

/// How many out of reach are many (`OutOfReach`).
const MANY: usize = 10_000;

const TABLE: &str = "
    CREATE TABLE out_of_reach (
        version BLOB PRIMARY KEY,
        file BLOB NOT NULL,
        seq INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE INDEX out_of_reach_by_file ON out_of_reach (file, seq, version);";

/// What each trigger is made `AFTER`, and what it does.
fn triggers() -> [(String, String); 9] {
    let out = out();
    let anew = |versions: &str| {
        format!(
            "DELETE FROM out_of_reach WHERE version IN ({versions});
             INSERT INTO out_of_reach (version, file, seq)
                 SELECT id, file, seq FROM versions WHERE id IN ({versions}) AND {out};"
        )
    };
    // A Device can have to do with all there are, by its Stores and as it
    // recorded them: only the rows that go or come are written.
    let all = format!(
        "DELETE FROM out_of_reach WHERE NOT EXISTS
             (SELECT 1 FROM versions WHERE versions.id = out_of_reach.version AND {out});
         INSERT INTO out_of_reach (version, file, seq)
             SELECT id, file, seq FROM versions
             WHERE {out} AND id NOT IN (SELECT version FROM out_of_reach);"
    );
    let reached = |row: &str| REACHED.replace("copies.", &format!("{row}."));
    // A Copy in a Store that is left behind before and after changes nothing,
    // and a Device removed can have as many as the Library has Files.
    let on_copies = format!(
        "UPDATE OF version, store, held, mapped, recorded_by ON copies
         WHEN old.version != new.version OR ((old.store != new.store OR old.held != new.held
                 OR old.mapped != new.mapped OR old.recorded_by IS NOT new.recorded_by)
             AND ({} OR {}))",
        reached("old"),
        reached("new")
    );
    [
        ("INSERT ON versions", anew("new.id")),
        (
            "UPDATE OF id, file, seq, recorded_by ON versions
             WHEN old.id != new.id OR old.file != new.file OR old.seq != new.seq
                 OR old.recorded_by IS NOT new.recorded_by",
            anew("old.id, new.id"),
        ),
        (
            "DELETE ON versions",
            "DELETE FROM out_of_reach WHERE version = old.id;".into(),
        ),
        ("INSERT ON copies", anew("new.version")),
        (&on_copies, anew("old.version, new.version")),
        ("DELETE ON copies", anew("old.version")),
        (
            "UPDATE OF device ON stores WHEN old.device != new.device",
            anew("SELECT version FROM copies WHERE store = new.id"),
        ),
        ("INSERT ON removed", all.clone()),
        ("DELETE ON removed", all),
    ]
    .map(|(after, does): (&str, String)| (after.to_owned(), does))
}

/// Each trigger by its name, as SQLite keeps it.
fn made() -> impl Iterator<Item = (String, String)> {
    (triggers().into_iter().enumerate()).map(|(n, (after, does))| {
        let name = format!("out_of_reach_{n}");
        let sql = format!("CREATE TRIGGER {name} AFTER {after} BEGIN {does} END");
        (name, sql)
    })
}

/// Makes the table where it is not there yet, or anew where another FriDrive
/// made it by other words, in one transaction, so that it is never there
/// without its rows or its triggers.
pub(crate) fn keep(conn: &Connection) -> Result<()> {
    let as_made = |db: &Connection| -> rusqlite::Result<bool> {
        let mut stmt = db.prepare("SELECT 1 FROM sqlite_master WHERE name = ?1 AND sql = ?2")?;
        for (name, sql) in made() {
            if !stmt.exists([name, sql])? {
                return Ok(false);
            }
        }
        Ok(true)
    };
    if as_made(conn)? {
        return Ok(());
    }
    let tx = writing_unchecked(conn)?;
    // Another connection may have just made it.
    if !as_made(&tx)? {
        unmake(&tx)?;
        make(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

/// Makes the table from the others as they are, with its triggers. Call it in
/// a transaction.
pub(crate) fn make(db: &Connection) -> Result<()> {
    db.execute_batch(TABLE)?;
    db.execute(
        &format!(
            "INSERT INTO out_of_reach (version, file, seq)
             SELECT id, file, seq FROM versions WHERE {}",
            out()
        ),
        [],
    )?;
    for (_, sql) in made() {
        db.execute_batch(&sql)?;
    }
    Ok(())
}

/// Takes the table away with its triggers, as `drop_list` does the list.
pub(crate) fn unmake(db: &Connection) -> Result<()> {
    for n in 0..triggers().len() {
        db.execute_batch(&format!("DROP TRIGGER IF EXISTS out_of_reach_{n}"))?;
    }
    db.execute_batch("DROP TABLE IF EXISTS out_of_reach")?;
    Ok(())
}

/// The Versions with no Copy left that a Device reaches.
pub struct OutOfReach;

/// What `OutOfReach` finds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unreachable {
    pub versions: HashSet<VersionId>,
    /// The Files they are of, those in the Trash too.
    pub files: HashSet<FileId>,
    /// How many Files, those in the Trash left out, have their newest Version
    /// among them.
    pub newest: u64,
    /// How many Files in the Trash do.
    pub newest_trashed: u64,
    /// How many of the Versions no Store holds that another Device could add,
    /// so that nothing brings them back; and how many of the Files `newest`
    /// counts have theirs among these.
    pub gone: u64,
    pub newest_gone: u64,
    /// The Stores that hold the others, each once the Device it was of was
    /// removed, with how many of them; a Version can be in several.
    pub stores: Vec<(StoreId, u64)>,
}

impl Query for OutOfReach {}

impl sealed::Run for OutOfReach {
    type Output = Unreachable;
    fn run(&self, db: &Connection) -> Result<Unreachable> {
        let mut out = Unreachable::default();
        let mut stmt = db.prepare_cached("SELECT version, file FROM out_of_reach")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            out.versions.insert(VersionId(row.get(0)?));
            out.files.insert(FileId(row.get(1)?));
        }
        if out.versions.is_empty() {
            return Ok(out);
        }
        // Each looked up costs less than all those Stores hold, until they are
        // many: then what the Stores hold is read in the order it lies in.
        let from = match out.versions.len() < MANY {
            true => "out_of_reach CROSS JOIN copies ON copies.version = out_of_reach.version",
            false => "copies INDEXED BY copies_by_store",
        };
        let mut stmt = db.prepare_cached(&format!(
            "SELECT copies.version, copies.store FROM {from}
             WHERE {LEFT_BEHIND}"
        ))?;
        let mut held = HashSet::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let version = VersionId(row.get(0)?);
            if !out.versions.contains(&version) {
                continue;
            }
            held.insert(version);
            let store = StoreId(row.get(1)?);
            match out.stores.iter_mut().find(|(s, _)| *s == store) {
                Some((_, count)) => *count += 1,
                None => out.stores.push((store, 1)),
            }
        }
        out.stores.sort_by_key(|(store, _)| store.0);
        out.gone = (out.versions.len() - held.len()) as u64;
        let mut stmt = db.prepare_cached(&format!(
            "SELECT version, (SELECT trashed FROM listed WHERE listed.file = out_of_reach.file)
                 AS trashed
             FROM out_of_reach INDEXED BY out_of_reach_by_file
             WHERE {NEWEST} AND trashed IS NOT NULL"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if row.get(1)? {
                out.newest_trashed += 1;
                continue;
            }
            out.newest += 1;
            out.newest_gone += u64::from(!held.contains(&VersionId(row.get(0)?)));
        }
        Ok(out)
    }
}

/// Whether a File, those in the Trash left out, has no Copy left of its newest
/// Version that a Device reaches (`Unreachable::newest`): it stops at the
/// first, for who asks after every change.
pub struct WithoutCopy;

impl Query for WithoutCopy {}

impl sealed::Run for WithoutCopy {
    type Output = bool;
    fn run(&self, db: &Connection) -> Result<bool> {
        let mut stmt = db.prepare_cached(&format!(
            "SELECT 1 FROM out_of_reach INDEXED BY out_of_reach_by_file
             WHERE {NEWEST}
                 AND (SELECT trashed FROM listed WHERE listed.file = out_of_reach.file) = 0"
        ))?;
        Ok(stmt.exists([])?)
    }
}

/// The Versions of a File that are out of reach (`OutOfReach`), each with the
/// Stores that hold it once another Device adds them.
pub struct OutOfReachOf(pub FileId);

impl Query for OutOfReachOf {}

impl sealed::Run for OutOfReachOf {
    type Output = Vec<(VersionId, Vec<StoreId>)>;
    fn run(&self, db: &Connection) -> Result<Self::Output> {
        let file = crate::joined(db, self.0)?;
        let mut stores = db.prepare_cached(&format!(
            "SELECT store FROM copies
             WHERE version = ?1 AND {LEFT_BEHIND} ORDER BY rowid"
        ))?;
        let versions = db
            .prepare_cached("SELECT version FROM out_of_reach WHERE file = ?1")?
            .query_map([file.0.as_slice()], |r| r.get(0).map(VersionId))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        (versions.into_iter())
            .map(|version| {
                let held = stores
                    .query_map([version.0.as_slice()], |r| r.get(0).map(StoreId))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok((version, held))
            })
            .collect()
    }
}
