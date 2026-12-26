//! The Versions out of reach: those with no Copy left that a Device of the
//! Library reaches, so that FriDrive cannot make their Copies again by itself.
//! That a Store is unplugged or its Device asleep puts none out of reach: that
//! only waits. What a step would leave out of reach (`OutOfReachWithout`) and
//! what is out of reach now (`OutOfReach`) are told by the same words
//! (`in_reach`), so that what a person is told before never differs from what
//! they are told after.
//!
//! The Versions out of reach have a table of their own, which follows from
//! those ops change and is kept in step with them by triggers, as `listed` is:
//! to ask for them costs what they are, not what the Library is.

use std::collections::HashSet;

use rusqlite::Connection;

use crate::{FileId, Query, REACHED, Result, StoreId, VersionId, sealed, writing_unchecked};

/// Picks the Copies a Device reaches: those held in a Store of a current
/// Device. One that waits for its Store's Catalog Copy (`CopiesMapped`) is
/// among them only while the Device that put it has that Store, as it alone
/// knows how to read it until then.
fn in_reach() -> String {
    format!(
        "copies.held = 1 AND (copies.mapped = 1 OR copies.recorded_by =
             (SELECT device FROM stores WHERE id = copies.store)) AND {REACHED}"
    )
}

/// Picks the Versions out of reach, with Copies `but` some left out too.
fn out_of_reach(but: &str) -> String {
    format!(
        "SELECT versions.id, versions.file, versions.seq FROM versions WHERE NOT EXISTS
             (SELECT 1 FROM copies WHERE copies.version = versions.id AND {} {but})",
        in_reach()
    )
}

/// Picks the Stores that hold their Copies still, though none counts until
/// another Device adds the Store: those of the Devices removed but their
/// Vaults, which no other can add.
const LEFT_BEHIND: &str = "SELECT id FROM stores
     WHERE kind != 'vault' AND device IN (SELECT device FROM removed)";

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
    let out = out_of_reach("");
    let anew = |versions: &str| {
        format!(
            "DELETE FROM out_of_reach WHERE version IN ({versions});
             INSERT INTO out_of_reach (version, file, seq) {out} AND versions.id IN ({versions});"
        )
    };
    let of_device = |device: &str| {
        anew(&format!(
            "SELECT version FROM copies WHERE store IN
                 (SELECT id FROM stores WHERE device = {device})"
        ))
    };
    let reached = |row: &str| REACHED.replace("copies.", &format!("{row}."));
    let on_copies = format!(
        "UPDATE OF version, store, held, mapped, recorded_by ON copies
         WHEN (old.version != new.version OR old.store != new.store OR old.held != new.held
                 OR old.mapped != new.mapped OR old.recorded_by IS NOT new.recorded_by)
             AND ({} OR {})",
        reached("old"),
        reached("new")
    );
    [
        ("INSERT ON versions", anew("new.id")),
        (
            "UPDATE OF id, file, seq ON versions
             WHEN old.id != new.id OR old.file != new.file OR old.seq != new.seq",
            anew("old.id, new.id"),
        ),
        (
            "DELETE ON versions",
            "DELETE FROM out_of_reach WHERE version = old.id;".into(),
        ),
        // One not held changes nothing.
        ("INSERT ON copies WHEN new.held = 1", anew("new.version")),
        // Nor does one in a Store that is left behind before and after, of
        // which a Device removed can have as many as the Library has Files.
        (&on_copies, anew("old.version, new.version")),
        ("DELETE ON copies WHEN old.held = 1", anew("old.version")),
        (
            "UPDATE OF device ON stores WHEN old.device != new.device",
            anew("SELECT version FROM copies WHERE store = new.id"),
        ),
        ("INSERT ON removed", of_device("new.device")),
        ("DELETE ON removed", of_device("old.device")),
    ]
    .map(|(after, does): (&str, String)| (after.to_owned(), does))
}

/// Makes the table where it is not there yet, in one transaction, so that it
/// is never there without its rows or its triggers.
pub(crate) fn keep(conn: &Connection) -> Result<()> {
    let there = |db: &Connection| -> rusqlite::Result<bool> {
        db.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name = 'out_of_reach')",
            [],
            |r| r.get(0),
        )
    };
    if there(conn)? {
        return Ok(());
    }
    let tx = writing_unchecked(conn)?;
    // Another connection may have just made it.
    if !there(&tx)? {
        make(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

/// Makes the table from the others as they are, with its triggers. Call it in
/// a transaction.
pub(crate) fn make(db: &Connection) -> Result<()> {
    db.execute_batch(TABLE)?;
    let out = out_of_reach("");
    db.execute(
        &format!("INSERT INTO out_of_reach (version, file, seq) {out}"),
        [],
    )?;
    for (n, (after, does)) in triggers().iter().enumerate() {
        db.execute_batch(&format!(
            "CREATE TRIGGER out_of_reach_{n} AFTER {after} BEGIN {does} END;"
        ))?;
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
             WHERE copies.store IN ({LEFT_BEHIND}) AND copies.held = 1"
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
        let mut stmt = db.prepare_cached(
            "SELECT version FROM out_of_reach INDEXED BY out_of_reach_by_file
             WHERE NOT EXISTS (SELECT 1 FROM versions
                     WHERE versions.file = out_of_reach.file AND versions.seq > out_of_reach.seq)
                 AND EXISTS (SELECT 1 FROM listed
                     WHERE listed.file = out_of_reach.file AND listed.trashed = 0)",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            out.newest += 1;
            out.newest_gone += u64::from(!held.contains(&VersionId(row.get(0)?)));
        }
        Ok(out)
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
             WHERE version = ?1 AND store IN ({LEFT_BEHIND}) AND held = 1 ORDER BY rowid"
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

/// The Versions that would be out of reach (`OutOfReach`) without the Copies
/// in these Stores: with none, those that are. It reads the whole Library.
pub struct OutOfReachWithout(pub Vec<StoreId>);

impl Query for OutOfReachWithout {}

impl sealed::Run for OutOfReachWithout {
    type Output = HashSet<VersionId>;
    fn run(&self, db: &Connection) -> Result<HashSet<VersionId>> {
        let without: Vec<String> = (self.0.iter())
            .map(|store| {
                let hex: String = store.0.iter().map(|b| format!("{b:02x}")).collect();
                format!("x'{hex}'")
            })
            .collect();
        let but = format!("AND copies.store NOT IN ({})", without.join(", "));
        let mut stmt = db.prepare(&out_of_reach(&but))?;
        Ok(stmt
            .query_map([], |r| r.get(0).map(VersionId))?
            .collect::<rusqlite::Result<_>>()?)
    }
}
