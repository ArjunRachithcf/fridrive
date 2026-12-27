//! When a Store this Device has not reached for long is retired on its
//! own (ADR 0024): one unseen for `RETIRE_AFTER` (90 days), and never
//! before `fri status` has warned of it for `NOTICE` (30 days) while this
//! Agent ran. A disk unplugged for a holiday, or Proton Drive out for a
//! day or a week, is never near it. The notice is the Agent's running time
//! (`Health::notice`), so a Device off for months, warned before or not,
//! warns for what notice is left once it is back before it retires.
//!
//! Unseen means failing and not found there: a disk that is full or takes
//! no writes is still found, its marker read, and so is a Store listed
//! whole, such as Proton Drive with no room left (`Health::store_seen`);
//! neither is retired on its own. A Store holding the only Copy of a
//! Version, those `doubtful` not counted on, is not retired on its own
//! either; `fri status` says so, and the user may retire it with
//! `fri store remove --lost`.

use std::time::Duration;

use fridrive_catalog::{Placement, StoreId};

/// How long a Store goes unseen before it is retired.
/// `FRIDRIVE_RETIRE_MS` overrides it.
const RETIRE_AFTER: Duration = Duration::from_secs(90 * 24 * 60 * 60);
/// How long `fri status` warns before a Store is retired.
/// `FRIDRIVE_RETIRE_NOTICE_MS` overrides it.
const NOTICE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Retiring {
    after_ms: u64,
    notice_ms: u64,
}

/// What is due for a Store not reached for a while.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Due {
    /// Warn that it is retired at `retire_ms`, unless reached before.
    Warn { retire_ms: u64 },
    /// Retire it now.
    Retire,
}

impl Retiring {
    /// The times the environment sets, or 90 days and 30 days.
    pub(crate) fn from_env() -> Retiring {
        let ms = |var, default| crate::mover::ms_from_env(var, default).as_millis() as u64;
        Retiring {
            after_ms: ms("FRIDRIVE_RETIRE_MS", RETIRE_AFTER),
            notice_ms: ms("FRIDRIVE_RETIRE_NOTICE_MS", NOTICE),
        }
    }

    /// What is due at `now_ms` for a Store unseen since `unseen_since`
    /// (`None` while it is reached), warned of for `noticed_ms` of the
    /// Agent's running time, if it is: nothing until a notice before its
    /// time; then a warning, saying when it is retired if the Agent runs
    /// until then; then, once it is unseen for its time and was warned of
    /// for a notice while the Agent ran, retirement.
    pub(crate) fn due(
        &self,
        unseen_since: Option<u64>,
        noticed_ms: Option<u64>,
        now_ms: u64,
    ) -> Option<Due> {
        let unseen = unseen_since?;
        let warn_from = unseen.saturating_add(self.after_ms.saturating_sub(self.notice_ms));
        if now_ms < warn_from {
            return None;
        }
        let noticed = noticed_ms.unwrap_or(0);
        let retire_ms = (unseen.saturating_add(self.after_ms))
            .max(now_ms.saturating_add(self.notice_ms.saturating_sub(noticed)));
        Some(match now_ms >= retire_ms {
            true => Due::Retire,
            false => Due::Warn { retire_ms },
        })
    }
}

/// How many Versions of `placements` have their only Copy in `store`:
/// retiring it leaves them none that counts. A Copy waiting for its
/// Catalog Copy (`Placement::unmapped`, #197) is one in `store`, but none
/// elsewhere.
pub(crate) fn only_copies(placements: &[Placement], store: StoreId) -> u64 {
    (placements.iter())
        .filter(|p| p.stores.iter().chain(&p.unmapped).any(|&s| s == store))
        .filter(|p| p.stores.iter().all(|&s| s == store))
        .count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60 * 1000;

    fn retiring() -> Retiring {
        Retiring {
            after_ms: RETIRE_AFTER.as_millis() as u64,
            notice_ms: NOTICE.as_millis() as u64,
        }
    }

    #[test]
    fn a_store_away_for_a_holiday_is_left_alone() {
        let r = retiring();
        assert_eq!(r.due(None, None, 1_000 * DAY), None);
        assert_eq!(r.due(Some(0), None, 21 * DAY), None);
        assert_eq!(r.due(Some(0), None, 59 * DAY), None);
    }

    #[test]
    fn a_store_unseen_for_long_is_warned_of_then_retired() {
        let r = retiring();
        assert_eq!(
            r.due(Some(0), None, 60 * DAY),
            Some(Due::Warn {
                retire_ms: 90 * DAY
            })
        );
        // Warned for 29 days of the Agent running: one day left.
        assert_eq!(
            r.due(Some(0), Some(29 * DAY), 89 * DAY),
            Some(Due::Warn {
                retire_ms: 90 * DAY
            })
        );
        assert_eq!(r.due(Some(0), Some(30 * DAY), 90 * DAY), Some(Due::Retire));
    }

    #[test]
    fn a_device_back_after_months_warns_for_a_notice_first() {
        let r = retiring();
        // Off for 120 days with its disk away: warned from now.
        assert_eq!(
            r.due(Some(0), None, 120 * DAY),
            Some(Due::Warn {
                retire_ms: 150 * DAY
            })
        );
        // Warned for a day, then off for months: the notice left is the
        // running time it still lacks, whatever the wall clock says.
        assert_eq!(
            r.due(Some(0), Some(DAY), 200 * DAY),
            Some(Due::Warn {
                retire_ms: 229 * DAY
            })
        );
        assert_eq!(r.due(Some(0), Some(30 * DAY), 200 * DAY), Some(Due::Retire));
    }

    #[test]
    fn a_store_due_to_be_retired_holding_the_only_copy_of_a_version_is_kept() {
        let (gone, other) = (StoreId::new(), StoreId::new());
        let placement = |stores: Vec<StoreId>| Placement {
            file: fridrive_catalog::FileId::new(),
            version: fridrive_catalog::VersionId::new(),
            stores,
            unmapped: vec![],
        };
        assert_eq!(
            retiring().due(Some(0), Some(30 * DAY), 90 * DAY),
            Some(Due::Retire)
        );
        // Held there and elsewhere, or only elsewhere: it may go.
        let placements = vec![placement(vec![gone, other]), placement(vec![other])];
        assert_eq!(only_copies(&placements, gone), 0);
        // Held only there: it stays, as retiring it would leave none.
        let placements = vec![placement(vec![gone]), placement(vec![gone, other])];
        assert_eq!(only_copies(&placements, gone), 1);
        assert_eq!(only_copies(&placements, other), 0);
    }
}
