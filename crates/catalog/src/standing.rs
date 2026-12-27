//! Which Devices' changes count (ADR 0010): worked out from the whole log,
//! never from the order changes arrived in or their clocks, so every
//! Catalog holding the same changes applies the same ones.
//!
//! A change counts when the Device that made it is approved and was not
//! removed before it. A Device is approved by this Catalog's own Device or
//! by an approval that counts. A removal names how many of the removed
//! Device's changes count (`upto`, as many as the Device removing it held);
//! none it made after counts, whatever its clock says.
//!
//! Two cuts follow from a Device's removals. Its changes of authority
//! (approvals, removals, Stores, the Rule: `grants_authority`) count up to
//! the lowest `upto` of any removal of it that counts, so nothing it signs
//! after any removal of it approves, removes or redirects anyone. Its
//! Files, Versions and Copies count up to the highest: every Device that
//! learns of a removal while holding more of the removed Device's changes
//! removes it again naming them (`Catalog::merge`), so no File some Device
//! had taken in before the removal reached it is lost because the remover
//! was behind.
//!
//! A removal counts unless a removal that counts, outside any cycle it is
//! in, cut its Device off before it was made: one removal cuts off another
//! when it removes that one's Device naming fewer changes than that one's
//! number. Removals that cut each other off in a cycle, as when two
//! Devices remove each other unaware, all count: every Device in it is
//! removed. A removed key can therefore cancel no removal of itself, and
//! takes down at most the Devices whose removal of it it removed in turn.
//!
//! This Device's own approvals always count in its own Catalog, so a Device
//! removed still sees the removal made by the Devices it approved.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, params};

use crate::log::{self, Body, Frontier, OpBatch, Position, SignedOp};
use crate::{DeviceId, Fact, LibraryId, Result};

/// The ops a partial index keeps apart: approvals (kind 0) and removals
/// (kind 14), so the standing is read without going through the whole log.
pub(crate) const SCHEMA: &str = "
    CREATE INDEX IF NOT EXISTS ops_grants ON ops (device, seq)
        WHERE substr(body, 1, 1) IN (x'00', x'0e');";

/// An approval or a removal, and the op that made it.
#[derive(Debug, Clone)]
pub(crate) struct Grant {
    by: DeviceId,
    seq: u64,
    what: What,
}

#[derive(Debug, Clone, Copy)]
enum What {
    Approves(DeviceId),
    Removes { device: DeviceId, upto: u64 },
}

/// Every grant in the log.
pub(crate) fn grants(db: &Connection) -> Result<Vec<Grant>> {
    let mut stmt = db.prepare_cached(
        "SELECT device, seq FROM ops INDEXED BY ops_grants
         WHERE substr(body, 1, 1) IN (x'00', x'0e')",
    )?;
    let keys = stmt
        .query_map(params![], |r| {
            Ok((DeviceId(r.get(0)?), r.get::<_, i64>(1)? as u64))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut grants = Vec::new();
    for (by, seq) in keys {
        grants.extend(log::get(db, by, seq)?.as_ref().and_then(grant));
    }
    Ok(grants)
}

/// The grant `op` makes, if it does; one that cannot be read makes none, and
/// is never taken in.
fn grant(op: &SignedOp) -> Option<Grant> {
    let what = match op.body() {
        Ok(Body::Fact(Fact::DeviceApproved { device })) => What::Approves(device),
        Ok(Body::Removed { device, upto }) => What::Removes { device, upto },
        _ => return None,
    };
    let (by, seq) = (op.device(), op.seq());
    Some(Grant { by, seq, what })
}

/// The ops of the log that show `device`, by its own standing, that it was
/// removed: every removal of it that counts there, and the approvals that
/// lead from `device` to the Devices that signed them. None if it was not
/// removed, or no approval leads there.
///
/// A Device that joined approved the one that let it in first, which this
/// log may not hold yet: so it is taken to have, under a number no op has.
pub(crate) fn removal_of(db: &Connection, device: DeviceId) -> Result<OpBatch> {
    let mut grants = grants(db)?;
    let by: Vec<DeviceId> = (grants.iter())
        .filter(|g| matches!(g.what, What::Approves(d) if d == device))
        .map(|g| g.by)
        .collect();
    grants.extend(by.into_iter().map(|by| Grant {
        by: device,
        seq: 0,
        what: What::Approves(by),
    }));
    let there = Standing::of(&grants, device);
    let through = let_in(&grants, device, &there.authority);
    let mut showing = BTreeSet::new();
    for removal in &grants {
        let of_it = matches!(removal.what, What::Removes { device: d, .. } if d == device);
        if !of_it || !there.weighs(removal.by, removal.seq) {
            continue;
        }
        let mut next = Some((removal.by, removal.seq));
        while let Some((by, seq)) = next {
            next = match showing.insert((by, seq)) {
                true => through.get(&by).copied(),
                false => None,
            };
        }
    }
    let mut ops = Vec::new();
    for (by, seq) in showing {
        ops.extend(log::get(db, by, seq)?);
    }
    Ok(OpBatch(ops))
}

/// What `device`, removed, that says it holds `theirs` and `handed` over so
/// much, is told is held here (`Catalog::frontier_for_removed`). Every
/// removal of it is looked at, counting or not, so that the first stays the
/// same whatever comes later.
pub(crate) fn frontier_for_removed(
    db: &Connection,
    device: DeviceId,
    handed: &Frontier,
    theirs: &Frontier,
) -> Result<Frontier> {
    let removals: Vec<(DeviceId, u64)> = (grants(db)?.iter())
        .filter(|g| matches!(g.what, What::Removes { device: d, .. } if d == device))
        .map(|g| (g.by, g.seq))
        .collect();
    log::frontier_for_removed(db, device, &removals, handed, theirs)
}

/// Whether `ops`, which need not follow on from the log, show together with
/// it that `me` was removed. One under a number the log holds says nothing:
/// the log has what that Device signed there, so a key that was removed
/// cannot date a removal of its own back to before that.
fn show_removed(db: &Connection, me: DeviceId, ops: &[SignedOp]) -> Result<bool> {
    let mut more = Vec::new();
    for op in ops {
        if op.seq() > log::held(db, op.device())? {
            more.extend(grant(op));
        }
    }
    if more.is_empty() {
        return Ok(false);
    }
    more.extend(grants(db)?);
    Ok(Standing::of(&more, me).removed(me))
}

/// Whether the ops kept by `take_shown` show that `me` was removed.
pub(crate) fn shown_removed(db: &Connection, me: DeviceId) -> Result<bool> {
    show_removed(db, me, &log::shown(db)?)
}

/// Keeps those of `ops` signed for `library`, if they show that `me` was
/// removed and nothing did yet (`removal_of`).
pub(crate) fn take_shown(
    db: &Connection,
    library: LibraryId,
    me: DeviceId,
    mut ops: Vec<SignedOp>,
) -> Result<()> {
    ops.retain(|op| op.verified(library));
    if ops.is_empty() || shown_removed(db, me)? {
        return Ok(());
    }
    let all = [log::shown(db)?, ops.clone()].concat();
    if show_removed(db, me, &all)? {
        for op in &ops {
            log::keep_shown(db, op)?;
        }
    }
    Ok(())
}

/// Whether `me` made or rebuilt the Library, so approved itself, and `other`
/// would not count it approved even once it holds every one of `grants`.
pub(crate) fn apart(grants: &[Grant], me: DeviceId, other: DeviceId) -> bool {
    let founded =
        (grants.iter()).any(|g| g.by == me && matches!(g.what, What::Approves(d) if d == me));
    founded && !Standing::of(grants, other).approved.contains(&me)
}

/// Whose changes count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Standing {
    approved: BTreeSet<DeviceId>,
    /// Each removed Device, and how many of its Files, Versions and Copies
    /// count: the most any removal of it that counts names.
    cut: BTreeMap<DeviceId, u64>,
    /// Each removed Device, and how many of its changes of authority
    /// count: the fewest any removal of it that counts names.
    authority: BTreeMap<DeviceId, u64>,
    /// The removals that count, by their Device and number.
    weighed: BTreeSet<(DeviceId, u64)>,
    /// Whether `me` joined, approved by another Device, but no approval of
    /// it counts, as when the Device that approved it was cut off before
    /// it did. A Device that made or rebuilt the Library approved itself.
    unapproved: bool,
}

impl Standing {
    /// What `grants` give in the Catalog of the Device `me`.
    pub(crate) fn of(grants: &[Grant], me: DeviceId) -> Standing {
        let first = approved(grants, me, &BTreeMap::new());
        let mut removals: Vec<&Grant> = (grants.iter())
            .filter(|g| matches!(g.what, What::Removes { .. }) && first.contains(&g.by))
            .collect();
        loop {
            let weighed: Vec<&Grant> = (removals.iter().zip(weigh(&removals)))
                .filter_map(|(g, counts)| counts.then_some(*g))
                .collect();
            let (mut cut, mut authority) = (BTreeMap::new(), BTreeMap::new());
            for grant in &weighed {
                if let What::Removes { device, upto } = grant.what {
                    let most: &mut u64 = cut.entry(device).or_insert(upto);
                    *most = (*most).max(upto);
                    let fewest: &mut u64 = authority.entry(device).or_insert(upto);
                    *fewest = (*fewest).min(upto);
                }
            }
            let approved = approved(grants, me, &authority);
            // A removal whose Device is no longer approved never counts.
            let before = removals.len();
            removals.retain(|g| approved.contains(&g.by));
            if removals.len() == before {
                // A Device that made the Library, or rebuilt it, approved
                // itself; one that joined needs another's approval to count.
                let of_me: Vec<&Grant> = (grants.iter())
                    .filter(|g| matches!(g.what, What::Approves(d) if d == me))
                    .collect();
                let unapproved = of_me.iter().any(|g| g.by != me)
                    && !of_me.iter().any(|g| {
                        g.by == me
                            || (approved.contains(&g.by)
                                && authority.get(&g.by).is_none_or(|upto| g.seq <= *upto))
                    });
                return Standing {
                    approved,
                    cut,
                    authority,
                    unapproved,
                    weighed: weighed.iter().map(|g| (g.by, g.seq)).collect(),
                };
            }
        }
    }

    /// Whether the op numbered `seq` of `device`, saying `body`, counts.
    /// A removal counts only as `weighs` says.
    pub(crate) fn counts(&self, device: DeviceId, seq: u64, body: &Body) -> bool {
        if let Body::Removed { .. } = body {
            return self.weighs(device, seq);
        }
        let cut = match grants_authority(body) {
            true => &self.authority,
            false => &self.cut,
        };
        self.approved.contains(&device) && cut.get(&device).is_none_or(|upto| seq <= *upto)
    }

    /// Whether the op numbered `seq` of `device`, a removal, counts.
    pub(crate) fn weighs(&self, device: DeviceId, seq: u64) -> bool {
        self.weighed.contains(&(device, seq))
    }

    /// How many of `device`'s Files, Versions and Copies count, if it was
    /// removed.
    pub(crate) fn cut_of(&self, device: DeviceId) -> Option<u64> {
        self.cut.get(&device).copied()
    }

    pub(crate) fn removed(&self, device: DeviceId) -> bool {
        self.cut.contains_key(&device)
    }

    /// Whether `me` was let in only by approvals that no longer count.
    pub(crate) fn unapproved(&self) -> bool {
        self.unapproved
    }

    /// The Devices some of whose ops count under one of `self` and `other`
    /// and not the other, each with the number after which they may
    /// differ: every op of the Device numbered above it is to be applied
    /// again.
    pub(crate) fn differences(&self, other: &Standing) -> Vec<(DeviceId, u64)> {
        let devices: BTreeSet<DeviceId> = (self.approved.iter())
            .chain(&other.approved)
            .chain(self.cut.keys())
            .chain(other.cut.keys())
            .copied()
            .collect();
        let mut differ = Vec::new();
        for device in devices {
            if self.approved.contains(&device) != other.approved.contains(&device) {
                differ.push((device, 0));
                continue;
            }
            let mut from: Option<u64> = None;
            for (a, b) in [
                (self.cut.get(&device), other.cut.get(&device)),
                (self.authority.get(&device), other.authority.get(&device)),
            ] {
                let since = match (a, b) {
                    (Some(a), Some(b)) if a != b => *a.min(b),
                    (Some(a), None) | (None, Some(a)) => *a,
                    _ => continue,
                };
                from = Some(from.map_or(since, |f| f.min(since)));
            }
            if let Some(from) = from {
                differ.push((device, from));
            }
        }
        differ
    }
}

/// Whether `body` is a change of authority, cut at a removed Device's
/// first removal: anything but a File, a Version or a Copy.
fn grants_authority(body: &Body) -> bool {
    match body {
        Body::Moved { .. } | Body::FileKept(_) => false,
        Body::Removed { .. } => true,
        Body::Fact(fact) => !matches!(
            fact,
            Fact::FileAdded { .. }
                | Fact::FileAddedBeside { .. }
                | Fact::Answered { .. }
                | Fact::FileMoved { .. }
                | Fact::VersionAdded { .. }
                | Fact::FileTrashed { .. }
                | Fact::FilePutBack { .. }
                | Fact::CopyAdded { .. }
                | Fact::CopyLost { .. }
                | Fact::CopyGot { .. }
                | Fact::JobWanted { .. }
                | Fact::JobClaimed { .. }
                | Fact::JobEnded { .. }
        ),
    }
}

/// Which of `removals` count: each unless a removal that counts, outside
/// any cycle of removals cutting each other off that it is in, cuts it off.
fn weigh(removals: &[&Grant]) -> Vec<bool> {
    let cuts_off = |a: &Grant, b: &Grant| match a.what {
        What::Removes { device, upto } => device == b.by && upto < b.seq,
        What::Approves(_) => false,
    };
    let n = removals.len();
    // Each removal's index, and the removals cutting it off.
    let by: Vec<Vec<usize>> = (removals.iter())
        .map(|b| (0..n).filter(|&a| cuts_off(removals[a], b)).collect())
        .collect();
    // reaches[i][j]: a chain of cuts leads from removal j to removal i.
    let mut reaches = vec![vec![false; n]; n];
    for (i, row) in reaches.iter_mut().enumerate() {
        let mut next = by[i].clone();
        while let Some(j) = next.pop() {
            if !std::mem::replace(&mut row[j], true) {
                next.extend(&by[j]);
            }
        }
    }
    let same_cycle = |i: usize, j: usize| reaches[i][j] && reaches[j][i];
    // What cuts a removal off from outside its cycle is never reached back
    // from it, so working back from it ends.
    fn counts(
        i: usize,
        by: &[Vec<usize>],
        same_cycle: &dyn Fn(usize, usize) -> bool,
        known: &mut [Option<bool>],
    ) -> bool {
        if let Some(known) = known[i] {
            return known;
        }
        let it = (by[i].iter())
            .filter(|&&a| !same_cycle(a, i))
            .all(|&a| !counts(a, by, same_cycle, known));
        known[i] = Some(it);
        it
    }
    let mut known = vec![None; n];
    (0..n)
        .map(|i| counts(i, &by, &same_cycle, &mut known))
        .collect()
}

/// The Devices approved, from `me` on, by approvals that count while
/// `cut` (of authority) stands; `me`'s own always count here.
pub(crate) fn approved(
    grants: &[Grant],
    me: DeviceId,
    cut: &BTreeMap<DeviceId, u64>,
) -> BTreeSet<DeviceId> {
    let_in(grants, me, cut).into_keys().chain([me]).collect()
}

/// The Devices `approved` gives but `me`, each with the approval that let it
/// in, by its Device and number: followed back, they lead to `me`.
fn let_in(
    grants: &[Grant],
    me: DeviceId,
    cut: &BTreeMap<DeviceId, u64>,
) -> BTreeMap<DeviceId, (DeviceId, u64)> {
    let mut through = BTreeMap::new();
    loop {
        let before = through.len();
        for grant in grants {
            let What::Approves(device) = grant.what else {
                continue;
            };
            let within = grant.by == me || cut.get(&grant.by).is_none_or(|upto| grant.seq <= *upto);
            let known = |d: DeviceId| d == me || through.contains_key(&d);
            if within && known(grant.by) && !known(device) {
                through.insert(device, (grant.by, grant.seq));
            }
        }
        if through.len() == before {
            return through;
        }
    }
}

/// Where applying again has to start, so the ops whose standing changed
/// from `before` to `after` are taken back with every op after them:
/// the first of them, if any.
pub(crate) fn changed_from(
    db: &Connection,
    before: &Standing,
    after: &Standing,
) -> Result<Option<Position>> {
    let mut from: Option<Position> = None;
    let mut earlier = |first: Position| from = Some(from.map_or(first, |f: Position| f.min(first)));
    for (device, after_seq) in before.differences(after) {
        if let Some(first) = log::first_after(db, device, after_seq)? {
            earlier(first);
        }
    }
    for (device, seq) in before.weighed.symmetric_difference(&after.weighed) {
        if let Some(op) = log::get(db, *device, *seq)? {
            earlier(op.position()?);
        }
    }
    Ok(from)
}
