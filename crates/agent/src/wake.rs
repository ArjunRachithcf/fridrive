//! Notices when this Device wakes from sleep, so it syncs and tries its
//! Stores again at once rather than when their waits run out.
//!
//! The Agent's waits are on the monotonic clock, which stops while the
//! Device sleeps (on Linux and on the Mac), so a wait begun before sleep
//! goes on for its full length after. The wall clock does not stop: every
//! `TICK` the two are compared, and when the wall clock moved more than
//! `JUMP` further than the monotonic one, the Device slept (or its clock was
//! set, which is worth syncing for too). The network it wakes on may be
//! another, so the Links are told the network may have changed.
//!
//! Tests cannot put the Device to sleep or set its clock, so the wall
//! clock read here, and by the Catalog (`Wall`), is moved on by the
//! milliseconds written in the file `FRIDRIVE_TEST_CLOCK_FILE` names,
//! when it is set.

use std::time::{Duration, Instant, SystemTime};

use tokio::sync::watch;

/// How often the clocks are compared.
const TICK: Duration = Duration::from_secs(5);
/// How far the clocks may drift apart in one `TICK` before it counts as a
/// wake; well above what a clock being slewed into time moves.
const JUMP: Duration = Duration::from_secs(10);

/// Starts watching; the returned sender wakes its subscribers at every
/// wake.
pub fn start() -> watch::Sender<()> {
    let woke = watch::Sender::new(());
    let tell = woke.clone();
    tokio::spawn(async move {
        let mut last = (Instant::now(), wall());
        loop {
            tokio::time::sleep(TICK).await;
            let now = (Instant::now(), wall());
            if jumped(now.0 - last.0, last.1, now.1) {
                eprintln!("fridrive-agent: woke up, or the clock was set; syncing again");
                tell.send_replace(());
            }
            last = now;
        }
    });
    woke
}

/// The wall clock, moved on as `FRIDRIVE_TEST_CLOCK_FILE` says.
/// Only in debug builds, which tests use: a release build has no switch
/// that moves its clock.
fn wall() -> SystemTime {
    SystemTime::now() + skew()
}

/// How far `FRIDRIVE_TEST_CLOCK_FILE` moves the clocks on, as time slept.
fn skew() -> Duration {
    #[cfg(debug_assertions)]
    {
        std::env::var_os("FRIDRIVE_TEST_CLOCK_FILE")
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|ms| ms.trim().parse().ok())
            .map_or(Duration::ZERO, Duration::from_millis)
    }
    #[cfg(not(debug_assertions))]
    Duration::ZERO
}

/// This start of the Device, and how long since it by a clock that runs
/// on while the Device sleeps and that no one sets (ADR 0027). A Device
/// whose start cannot be told is taken as never started again.
pub fn boot() -> fridrive_vault::Boot {
    fridrive_vault::Boot {
        id: boot_id().unwrap_or_else(|| "unknown".into()),
        ms: (since_boot() + skew()).as_millis() as u64,
    }
}

fn since_boot() -> Duration {
    // Linux's boot time and the Mac's monotonic clock both run on while
    // asleep.
    #[cfg(target_os = "linux")]
    let clock = libc::CLOCK_BOOTTIME;
    #[cfg(not(target_os = "linux"))]
    let clock = libc::CLOCK_MONOTONIC;
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(clock, &mut ts) } != 0 {
        return Duration::ZERO;
    }
    Duration::new(
        ts.tv_sec.max(0) as u64,
        ts.tv_nsec.clamp(0, 999_999_999) as u32,
    )
}

#[cfg(target_os = "linux")]
fn boot_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().to_owned()).filter(|id| !id.is_empty())
}

#[cfg(not(target_os = "linux"))]
fn boot_id() -> Option<String> {
    let mut buf = [0u8; 128];
    let mut len = buf.len();
    let name = c"kern.bootsessionuuid";
    let got = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if got != 0 {
        return None;
    }
    let id = String::from_utf8_lossy(&buf[..len.min(buf.len())]);
    Some(id.trim_end_matches('\0').trim().to_owned()).filter(|id| !id.is_empty())
}

/// The wall clock the Catalog dates its changes by.
pub struct Wall;

impl fridrive_catalog::Clock for Wall {
    fn now_ms(&self) -> u64 {
        let since = wall().duration_since(SystemTime::UNIX_EPOCH);
        since.map_or(0, |d| d.as_millis() as u64)
    }
}

/// Whether the wall clock, read at `before` and then at `now` while the
/// monotonic one moved `moved`, jumped: by sleep, or by being set.
fn jumped(moved: Duration, before: SystemTime, now: SystemTime) -> bool {
    match now.duration_since(before) {
        Ok(wall) => wall.abs_diff(moved) > JUMP,
        // Set back.
        Err(back) => back.duration() + moved > JUMP,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + s)
    }

    #[test]
    fn a_tick_while_awake_is_no_wake() {
        assert!(!jumped(TICK, at(0), at(5)));
        // A clock slewed a little either way.
        assert!(!jumped(TICK, at(0), at(6)));
        assert!(!jumped(TICK, at(5), at(9)));
    }

    #[test]
    fn a_night_asleep_is_a_wake() {
        assert!(jumped(TICK, at(0), at(8 * 3600)));
        assert!(jumped(TICK, at(0), at(5 + 11)));
    }

    #[test]
    fn a_clock_set_back_or_forward_is_a_wake() {
        assert!(jumped(TICK, at(3600), at(0)));
        assert!(jumped(TICK, at(0), at(3600)));
    }

    #[test]
    fn a_slow_tick_under_load_is_no_wake() {
        // The monotonic clock moved as far as the wall clock: the Agent
        // was only slow to be scheduled.
        assert!(!jumped(Duration::from_secs(40), at(0), at(40)));
    }
}
