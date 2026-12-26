//! Taking ops back, so an op that arrives older than the newest one applied
//! costs only the ops after it, not the whole log.
//!
//! While an op is applied, triggers write down how to reverse each row it
//! changed: the rewind log, in the order the changes were made, which is
//! the order ops are applied in. Merging an older op runs the reversals of
//! every op after it, newest first, which leaves the tables exactly as
//! applying the ops before it gave them, rowids included; then those ops
//! are applied again with the new one among them.
//!
//! The rewind log is kept for every op, never cut: no op is ever final,
//! since a Device approved later may have made ops stamped by any clock.
//! It is trusted only when it was written when the last op was added
//! (`whole`); otherwise, as for a Catalog made before it, or one an older
//! Agent added ops to, the tables are built again from the whole log,
//! once, writing it afresh.

use rusqlite::{Connection, OptionalExtension, params};

use crate::log::{self, Position, SignedOp};
use crate::standing::{self, Standing};
use crate::{DeviceId, Result};

/// The tables ops change. Every write to them goes through `apply` with an
/// op `during`, or the rewind log no longer reverses them. A table comes
/// after those it refers to: `replay` empties them in reverse.
pub(crate) const TABLES: [&str; 11] = [
    "devices", "named", "removed", "files", "versions", "trash", "stores", "rule", "copies",
    "asked", "jobs",
];

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS rewind (
        n INTEGER PRIMARY KEY,
        ms INTEGER NOT NULL,
        count INTEGER NOT NULL,
        device BLOB NOT NULL,
        seq INTEGER NOT NULL,
        undo TEXT NOT NULL -- SQL that reverses one row's change
    );
    CREATE INDEX IF NOT EXISTS rewind_order ON rewind (ms, count, device, seq);
    -- The ops table's last rowid when the rewind log was last written.
    CREATE TABLE IF NOT EXISTS rewind_upto (
        one INTEGER PRIMARY KEY CHECK (one = 1),
        ops INTEGER NOT NULL
    );
    -- The op whose changes are being written down, if any.
    CREATE TABLE IF NOT EXISTS rewinding (
        one INTEGER PRIMARY KEY CHECK (one = 1),
        ms INTEGER,
        count INTEGER,
        device BLOB,
        seq INTEGER
    );";

/// Sets up this connection's triggers, after the tables have their final
/// columns. They write to the rewind log only while an op is `during`.
pub(crate) fn watch(db: &Connection) -> Result<()> {
    // Written only when not already clear, so opening a Catalog beside
    // another connection to it (a test, a tool reading it) writes nothing.
    let clear: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM rewinding WHERE ms IS NULL AND count IS NULL
             AND device IS NULL AND seq IS NULL)",
        [],
        |r| r.get(0),
    )?;
    if !clear {
        db.execute(
            "INSERT OR REPLACE INTO rewinding (one, ms, count, device, seq)
             VALUES (1, NULL, NULL, NULL, NULL)",
            [],
        )?;
    }
    for table in TABLES {
        // A rowid alias (`versions.seq`) is restored as the rowid.
        let mut stmt = db.prepare(&format!(
            "SELECT name, pk = 1 AND upper(type) = 'INTEGER'
                 AND (SELECT count(*) FROM pragma_table_info('{table}') WHERE pk > 0) = 1
             FROM pragma_table_info('{table}')"
        ))?;
        let columns: Vec<String> = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
            .filter_map(|c| match c {
                Ok((_, true)) => None,
                Ok((name, false)) => Some(Ok(name)),
                Err(e) => Some(Err(e)),
            })
            .collect::<rusqlite::Result<_>>()?;
        let names = columns.join(", ");
        let values = columns
            .iter()
            .map(|c| format!("quote(old.{c})"))
            .collect::<Vec<_>>()
            .join(" || ', ' || ");
        let sets = columns
            .iter()
            .map(|c| format!("'{c} = ' || quote(old.{c})"))
            .collect::<Vec<_>>()
            .join(" || ', ' || ");
        let undo = [
            (
                "INSERT",
                format!("'DELETE FROM {table} WHERE rowid = ' || new.rowid"),
            ),
            (
                "UPDATE",
                format!(
                    "'UPDATE {table} SET rowid = ' || old.rowid || ', ' || {sets}
                     || ' WHERE rowid = ' || new.rowid"
                ),
            ),
            (
                "DELETE",
                format!(
                    "'INSERT INTO {table} (rowid, {names}) VALUES (' || old.rowid || ', '
                     || {values} || ')'"
                ),
            ),
        ];
        for (event, undo) in undo {
            db.execute_batch(&format!(
                "DROP TRIGGER IF EXISTS temp.rewind_{table}_{event};
                 CREATE TEMP TRIGGER rewind_{table}_{event} AFTER {event} ON main.{table}
                 BEGIN
                     INSERT INTO rewind (ms, count, device, seq, undo)
                     SELECT ms, count, device, seq, {undo}
                     FROM rewinding WHERE ms IS NOT NULL;
                 END;"
            ))?;
        }
    }
    Ok(())
}

/// The changes made from now on are the op at `at`'s, or, with `None`,
/// are not written down.
pub(crate) fn during(db: &Connection, at: Option<Position>) -> Result<()> {
    let mut stmt =
        db.prepare_cached("UPDATE rewinding SET ms = ?1, count = ?2, device = ?3, seq = ?4")?;
    match at {
        Some((ms, count, device, seq)) => stmt.execute(params![ms, count, device, seq])?,
        None => stmt.execute(params![
            None::<i64>,
            None::<i64>,
            None::<[u8; 32]>,
            None::<i64>
        ])?,
    };
    Ok(())
}

/// Takes back the ops applied at or after `from` and applies the log from
/// there again, with the ops just added among them, as `standing` says.
/// Returns how many ops it went through.
pub(crate) fn again_from(db: &Connection, from: Position, standing: &Standing) -> Result<usize> {
    back_to(db, from)?;
    apply_from(db, Some(from), standing)
}

/// Takes back every change of the ops applied at or after `from`, newest
/// first.
fn back_to(db: &Connection, from: Position) -> Result<()> {
    during(db, None)?;
    let (ms, count, device, seq) = from;
    let first: Option<i64> = db.query_row(
        // Without the index, SQLite looks for the smallest `n` by walking
        // up from the first change ever written down.
        "SELECT min(n) FROM rewind INDEXED BY rewind_order
         WHERE (ms, count, device, seq) >= (?1, ?2, ?3, ?4)",
        params![ms, count, device, seq],
        |r| r.get(0),
    )?;
    let Some(first) = first else {
        return Ok(());
    };
    // One at a time, so taking back most of a long log fits in memory.
    let mut undo = db.prepare("SELECT undo FROM rewind WHERE n >= ?1 ORDER BY n DESC")?;
    let mut rows = undo.query([first])?;
    while let Some(row) = rows.next()? {
        let sql: String = row.get(0)?;
        db.execute(&sql, [])?;
    }
    let delete = "DELETE FROM rewind WHERE n IN (SELECT n FROM rewind WHERE n >= ?1 LIMIT 10000)";
    while db.execute(delete, [first])? > 0 {}
    Ok(())
}

/// Applies the ops at or after `from`, or every op, in order, as
/// `standing` says, writing down how to take each back. Returns how many
/// it went through.
fn apply_from(db: &Connection, from: Option<Position>, standing: &Standing) -> Result<usize> {
    let mut applied = 0;
    log::each(db, from, |op| {
        applied += 1;
        apply(db, &op, standing)
    })?;
    during(db, None)?;
    Ok(applied)
}

/// Applies `ops`, which come after every op applied so far, in order, as
/// `standing` says, writing down how to take each back.
pub(crate) fn apply_all(db: &Connection, ops: &[SignedOp], standing: &Standing) -> Result<()> {
    for op in ops {
        apply(db, op, standing)?;
    }
    during(db, None)
}

/// Applies `op`, unless it does not count.
fn apply(db: &Connection, op: &SignedOp, standing: &Standing) -> Result<()> {
    let body = op.body()?;
    if !standing.counts(op.device(), op.seq(), &body) {
        return Ok(());
    }
    during(db, Some(op.position()?))?;
    crate::apply::apply(db, &body, op.at_ms(), op.device())?;
    Ok(())
}

/// Builds the tables again from the whole log, in the Catalog of the Device
/// `me`, and the rewind log with them.
pub(crate) fn replay(db: &Connection, me: DeviceId) -> Result<()> {
    during(db, None)?;
    crate::drop_list(db)?;
    crate::reach::unmake(db)?;
    // Every table ops change, those referring to others first.
    for table in TABLES.iter().rev().chain(&["rewind"]) {
        // In parts: SQLite keeps every row a statement changes in memory
        // until it ends (`temp_store`).
        let delete =
            format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} LIMIT 10000)");
        while db.execute(&delete, [])? > 0 {}
    }
    let standing = Standing::of(&standing::grants(db)?, me);
    apply_from(db, None, &standing)?;
    crate::make_list(db)?;
    crate::reach::make(db)?;
    written(db)
}

/// Notes that the rewind log was written after the last op was added.
pub(crate) fn written(db: &Connection) -> Result<()> {
    match log::last_added(db)? {
        Some(ops) => db.execute(
            "INSERT OR REPLACE INTO rewind_upto (one, ops) VALUES (1, ?1)",
            [ops],
        )?,
        None => db.execute("DELETE FROM rewind_upto", [])?,
    };
    Ok(())
}

/// Whether the rewind log was written after the last op was added, so it
/// reverses every op. An Agent that kept no rewind log and added ops,
/// even ones older than the newest, makes it not whole.
pub(crate) fn whole(db: &Connection) -> Result<bool> {
    let noted: Option<i64> = db
        .query_row("SELECT ops FROM rewind_upto", [], |r| r.get(0))
        .optional()?;
    Ok(noted == log::last_added(db)?)
}
