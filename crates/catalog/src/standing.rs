//! Which Devices' changes count (ADR 0010): worked out from the whole log,
//! never from the order changes arrived in or their clocks, so every
//! Catalog holding the same changes applies the same ones.
//!
//! A change counts when the Device that made it is approved and was not
//! removed before it. A Device is approved by this Catalog's own Device or
//! by an approval that counts. A removal names how many of the removed
//! Device's changes count (`upto`, as many as the Device removing it held);
//! none it made after counts, whatever its clock says, so none of those
//! approves or removes anyone. Of several removals of one Device, the one
//! naming the most counts: every Device that learns of a removal while
//! holding more of the removed Device's changes removes it again naming
//! them (`Catalog::merge`), so no change some Device had taken in before
//! the removal reached it is lost because the remover was behind.
//!
//! Removals can cut each other off, as when two Devices remove each other
//! unaware of the other: one removal cuts off another when it removes that
//! one's Device before that one was made. A removal in a ring of removals
//! each cutting off the next never counts, so when two Devices remove each
//! other unaware, neither removal does; any other removal counts unless a
//! removal that counts cuts it off, or its Device is not approved.
//!
//! This Device's own approvals always count in its own Catalog, so a Device
//! removed still sees the removal made by the Devices it approved.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, params};

use crate::log::{self, Body, Position};
use crate::{DeviceId, Fact, Result};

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
        let what = match log::get(db, by, seq)?.map(|op| op.body()) {
            Some(Ok(Body::Fact(Fact::DeviceApproved { device }))) => What::Approves(device),
            Some(Ok(Body::Removed { device, upto })) => What::Removes { device, upto },
            // An op that cannot be read is never taken in.
            _ => continue,
        };
        grants.push(Grant { by, seq, what });
    }
    Ok(grants)
}

/// Whose changes count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Standing {
    approved: BTreeSet<DeviceId>,
    /// Each removed Device, and how many of its changes count.
    cut: BTreeMap<DeviceId, u64>,
    /// The removals that count, by their Device and number.
    weighed: BTreeSet<(DeviceId, u64)>,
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
            let mut cut: BTreeMap<DeviceId, u64> = BTreeMap::new();
            for grant in &weighed {
                if let What::Removes { device, upto } = grant.what {
                    let upto = cut.get(&device).map_or(upto, |held| upto.max(*held));
                    cut.insert(device, upto);
                }
            }
            let approved = approved(grants, me, &cut);
            // A removal whose Device is no longer approved never counts.
            let before = removals.len();
            removals.retain(|g| approved.contains(&g.by));
            if removals.len() == before {
                return Standing {
                    approved,
                    cut,
                    weighed: weighed.iter().map(|g| (g.by, g.seq)).collect(),
                };
            }
        }
    }

    /// Whether the op numbered `seq` of `device` counts.
    pub(crate) fn counts(&self, device: DeviceId, seq: u64) -> bool {
        self.approved.contains(&device) && self.cut.get(&device).is_none_or(|upto| seq <= *upto)
    }

    /// Whether the op numbered `seq` of `device`, a removal, counts: it
    /// may count as an op yet not as a removal, when a removal it cut off
    /// was itself cut off.
    pub(crate) fn weighs(&self, device: DeviceId, seq: u64) -> bool {
        self.weighed.contains(&(device, seq))
    }

    pub(crate) fn approved(&self, device: DeviceId) -> bool {
        self.approved.contains(&device)
    }

    /// How many of `device`'s changes count, if it was removed.
    pub(crate) fn cut_of(&self, device: DeviceId) -> Option<u64> {
        self.cut.get(&device).copied()
    }

    pub(crate) fn removed(&self, device: DeviceId) -> bool {
        self.cut.contains_key(&device)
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
            if self.approved(device) != other.approved(device) {
                differ.push((device, 0));
                continue;
            }
            let (a, b) = (self.cut.get(&device), other.cut.get(&device));
            if a != b {
                let from = match (a, b) {
                    (Some(a), Some(b)) => *a.min(b),
                    (Some(a), None) | (None, Some(a)) => *a,
                    (None, None) => unreachable!("they differ"),
                };
                differ.push((device, from));
            }
        }
        differ
    }
}

/// Which of `removals` count: none in a ring of removals each cutting off
/// the next, and any other unless a removal that counts cuts it off.
fn weigh(removals: &[&Grant]) -> Vec<bool> {
    let cuts_off = |a: &Grant, b: &Grant| match a.what {
        What::Removes { device, upto } => device == b.by && upto < b.seq,
        What::Approves(_) => false,
    };
    // Each removal's index, and the removals cutting it off.
    let by: Vec<Vec<usize>> = (removals.iter())
        .map(|b| {
            (0..removals.len())
                .filter(|&a| cuts_off(removals[a], b))
                .collect()
        })
        .collect();
    let in_ring = |start: usize| {
        let (mut seen, mut next) = (vec![false; removals.len()], by[start].clone());
        while let Some(i) = next.pop() {
            if i == start {
                return true;
            }
            if !std::mem::replace(&mut seen[i], true) {
                next.extend(&by[i]);
            }
        }
        false
    };
    let ring: Vec<bool> = (0..removals.len()).map(in_ring).collect();
    // Outside rings, what cuts a removal off is never cut off by it, so
    // working back from it ends.
    fn counts(i: usize, by: &[Vec<usize>], ring: &[bool], known: &mut [Option<bool>]) -> bool {
        if let Some(known) = known[i] {
            return known;
        }
        let it = !ring[i] && by[i].iter().all(|&a| !counts(a, by, ring, known));
        known[i] = Some(it);
        it
    }
    let mut known = vec![None; removals.len()];
    (0..removals.len())
        .map(|i| counts(i, &by, &ring, &mut known))
        .collect()
}

/// The Devices approved, from `me` on, by approvals that count while
/// `cut` stands; `me`'s own always count here.
pub(crate) fn approved(
    grants: &[Grant],
    me: DeviceId,
    cut: &BTreeMap<DeviceId, u64>,
) -> BTreeSet<DeviceId> {
    let mut approved = BTreeSet::from([me]);
    loop {
        let mut grew = false;
        for grant in grants {
            let What::Approves(device) = grant.what else {
                continue;
            };
            let within = grant.by == me || cut.get(&grant.by).is_none_or(|upto| grant.seq <= *upto);
            if within && approved.contains(&grant.by) && approved.insert(device) {
                grew = true;
            }
        }
        if !grew {
            return approved;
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
