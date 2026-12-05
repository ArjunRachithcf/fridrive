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
//! It is trusted only when it was written up to the newest op in the log
//! (`whole`); otherwise, as for a Catalog made before it, or one an older
//! Agent wrote to, the tables are built again from the whole log, once,
//! writing it afresh.

use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;
use crate::log::{self, Position, SignedOp};

/// The tables ops change. Every write to them goes through `apply` with an
/// op `during`, or the rewind log no longer reverses them.
pub(crate) const TABLES: [&str; 7] = [
    "devices", "files", "versions", "trash", "stores", "rule", "copies",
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
    -- The newest op the rewind log was written up to.
    CREATE TABLE IF NOT EXISTS rewound_to (
        one INTEGER PRIMARY KEY CHECK (one = 1),
        ms INTEGER NOT NULL,
        count INTEGER NOT NULL,
        device BLOB NOT NULL,
        seq INTEGER NOT NULL
    );";

/// Sets up this connection's triggers, after the tables have their final
/// columns. They write to the rewind log only while an op is `during`.
pub(crate) fn watch(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS rewinding (ms, count, device, seq);
         DELETE FROM temp.rewinding;
         INSERT INTO temp.rewinding VALUES (NULL, NULL, NULL, NULL);",
    )?;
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
        db.prepare_cached("UPDATE temp.rewinding SET ms = ?1, count = ?2, device = ?3, seq = ?4")?;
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

/// Takes back every change of the ops applied at or after `from`, newest
/// first.
pub(crate) fn back_to(db: &Connection, from: Position) -> Result<()> {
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
    let undo: Vec<String> = db
        .prepare("SELECT undo FROM rewind WHERE n >= ?1 ORDER BY n DESC")?
        .query_map([first], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for sql in undo {
        db.execute(&sql, [])?;
    }
    db.execute("DELETE FROM rewind WHERE n >= ?1", [first])?;
    Ok(())
}

/// Applies `ops`, which come after every op applied so far, in order,
/// writing down how to take each back.
pub(crate) fn apply_all(db: &Connection, ops: &[SignedOp]) -> Result<()> {
    for op in ops {
        during(db, Some(op.position()?))?;
        crate::apply::apply(db, &op.body()?, op.at_ms(), op.device())?;
    }
    during(db, None)
}

/// Builds the tables again from the whole log, and the rewind log with them.
pub(crate) fn replay(db: &Connection) -> Result<()> {
    during(db, None)?;
    for table in [
        "copies", "trash", "versions", "files", "stores", "rule", "devices", "rewind",
    ] {
        db.execute(&format!("DELETE FROM {table}"), [])?;
    }
    apply_all(db, &log::all(db)?)?;
    written_up_to_newest(db)
}

/// Notes that the rewind log was written up to the newest op in the log.
pub(crate) fn written_up_to_newest(db: &Connection) -> Result<()> {
    match log::newest_position(db)? {
        Some((ms, count, device, seq)) => db.execute(
            "INSERT OR REPLACE INTO rewound_to (one, ms, count, device, seq)
             VALUES (1, ?1, ?2, ?3, ?4)",
            params![ms, count, device, seq],
        )?,
        None => db.execute("DELETE FROM rewound_to", [])?,
    };
    Ok(())
}

/// Whether the rewind log was written up to the newest op in the log, so
/// it reverses every op.
pub(crate) fn whole(db: &Connection) -> Result<bool> {
    let noted: Option<Position> = db
        .query_row("SELECT ms, count, device, seq FROM rewound_to", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    Ok(noted == log::newest_position(db)?)
}
