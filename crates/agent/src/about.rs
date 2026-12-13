//! What a Device tells the Devices it reaches about itself over a Link:
//! its host name and platform. Kept by each Device that heard it, in
//! `told.json`, and never written to the Catalog, so it needs no op that
//! a FriDrive from before names would hold back (ADR 0026, point 13).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fridrive_catalog::DeviceId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    /// Its host name, up to the first dot (`studio.local` is `studio`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The platform it runs on, as Rust names it (`macos`, `linux`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

impl About {
    /// This Device's.
    pub fn here() -> About {
        About {
            host: host_name(),
            platform: Some(std::env::consts::OS.to_owned()),
        }
    }

    /// What another Device told, less anything a Device cannot say: a
    /// host name no Device could be named, or a platform that is not
    /// lower-case letters, digits and `_`.
    pub fn checked(self) -> About {
        let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        About {
            host: (self.host).filter(|h| fridrive_catalog::device_name(h).is_ok()),
            platform: (self.platform)
                .filter(|p| !p.is_empty() && p.len() <= 32 && p.chars().all(fits)),
        }
    }
}

/// This computer's host name, up to its first dot, cut to the longest name
/// a Device has; `None` if it has none a Device can be named, or only
/// `localhost`, which names no computer in particular.
fn host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is writable for its whole length, as passed.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    if !ok {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let host = String::from_utf8_lossy(&buf[..end]);
    let first = host.split('.').next().unwrap_or_default();
    let name: String = (first.chars())
        .take(fridrive_catalog::DEVICE_NAME_MAX)
        .collect();
    let name = name.trim().to_owned();
    let usable = fridrive_catalog::device_name(&name).is_ok();
    (usable && !name.eq_ignore_ascii_case("localhost")).then_some(name)
}

/// What each other Device last told this one, kept across restarts so a
/// Device asleep or lost is still shown as it was.
pub struct Told {
    path: PathBuf,
    known: Mutex<HashMap<DeviceId, About>>,
    /// Each Device asked since this Agent started: `None` once it told,
    /// else when it may be asked again.
    asked: Mutex<HashMap<DeviceId, Option<Instant>>>,
}

/// How long a Device that did not tell, such as one running a FriDrive
/// from before `About`, which refuses the Link, is left before it is asked
/// again.
const ASK_AGAIN: Duration = Duration::from_secs(60 * 60);

impl Told {
    /// What `path` keeps; a missing or unreadable file is a clean slate,
    /// as every Device tells it again at its next sync.
    pub fn open(path: PathBuf) -> Told {
        let kept: Vec<(String, About)> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let known = (kept.into_iter())
            .filter_map(|(device, about)| {
                let key = data_encoding::HEXLOWER.decode(device.as_bytes()).ok()?;
                Some((DeviceId(key.try_into().ok()?), about.checked()))
            })
            .collect();
        Told {
            path,
            known: Mutex::new(known),
            asked: Mutex::default(),
        }
    }

    pub fn of(&self, device: DeviceId) -> Option<About> {
        self.known
            .lock()
            .expect("never poisoned")
            .get(&device)
            .cloned()
    }

    /// Whether to ask `device` now: once each time this Agent starts, as
    /// a host name may change meanwhile, and again `ASK_AGAIN` after a try
    /// that got no answer.
    pub fn to_ask(&self, device: DeviceId) -> bool {
        let mut asked = self.asked.lock().expect("never poisoned");
        let now = Instant::now();
        match asked.get(&device) {
            Some(None) => false,
            Some(Some(again)) if *again > now => false,
            _ => {
                asked.insert(device, Some(now + ASK_AGAIN));
                true
            }
        }
    }

    /// Asks `device` again at its next sync, as after it was too busy to
    /// answer, which says nothing of what FriDrive it runs.
    pub fn ask_soon(&self, device: DeviceId) {
        self.asked.lock().expect("never poisoned").remove(&device);
    }

    /// Keeps what `device` told, written to disk when it changed, and
    /// forgets every Device in `removed`, which never comes back.
    /// Returns whether what is kept changed.
    pub fn learn(&self, device: DeviceId, about: About, removed: &[DeviceId]) -> bool {
        self.asked
            .lock()
            .expect("never poisoned")
            .insert(device, None);
        let about = about.checked();
        let mut known = self.known.lock().expect("never poisoned");
        let before = known.len();
        known.retain(|d, _| !removed.contains(d));
        if known.len() == before && known.get(&device) == Some(&about) {
            return false;
        }
        if !removed.contains(&device) {
            known.insert(device, about);
        }
        let all: Vec<(String, &About)> = (known.iter())
            .map(|(device, about)| (device.to_string(), about))
            .collect();
        let json = serde_json::to_vec(&all).expect("serialises");
        let aside = self.path.with_extension("json.new");
        let written =
            std::fs::write(&aside, json).and_then(|()| std::fs::rename(&aside, &self.path));
        if let Err(e) = written {
            eprintln!(
                "fridrive-agent: cannot keep what Devices told in {}: {e}",
                self.path.display()
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about(host: &str, platform: &str) -> About {
        About {
            host: Some(host.into()),
            platform: Some(platform.into()),
        }
    }

    #[test]
    fn what_a_device_told_survives_a_restart_and_a_removed_one_is_forgotten() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("told.json");
        let (a, b) = (DeviceId([1; 32]), DeviceId([2; 32]));
        let told = Told::open(path.clone());
        assert!(told.learn(a, about("studio", "macos"), &[]));
        assert!(told.learn(b, about("desk", "linux"), &[]));
        assert!(!told.learn(b, about("desk", "linux"), &[]));
        let told = Told::open(path.clone());
        assert_eq!(told.of(a), Some(about("studio", "macos")));
        // A removed: forgotten once B tells again.
        assert!(told.learn(b, about("desk", "linux"), &[a]));
        assert_eq!(Told::open(path).of(a), None);
    }

    #[test]
    fn a_corrupt_file_is_a_clean_slate() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("told.json");
        std::fs::write(&path, b"{not json").unwrap();
        let told = Told::open(path);
        assert_eq!(told.of(DeviceId([1; 32])), None);
    }

    #[test]
    fn what_no_device_could_say_is_dropped() {
        let told = About {
            host: Some("look\u{202e}alike".into()),
            platform: Some("Mac OS".into()),
        };
        assert_eq!(told.checked(), About::default());
        let long = About {
            host: Some("n".repeat(65)),
            platform: Some("x".repeat(33)),
        };
        assert_eq!(long.checked(), About::default());
        assert_eq!(about("desk", "linux").checked(), about("desk", "linux"));
    }

    #[test]
    fn a_device_that_told_is_not_asked_again_and_one_that_did_not_waits() {
        let home = tempfile::tempdir().unwrap();
        let told = Told::open(home.path().join("told.json"));
        let (a, b) = (DeviceId([1; 32]), DeviceId([2; 32]));
        assert!(told.to_ask(a) && told.to_ask(b));
        told.learn(a, about("studio", "macos"), &[]);
        // B gave no answer: not asked at every sync, unless it was only
        // too busy.
        assert!(!told.to_ask(a) && !told.to_ask(b));
        told.ask_soon(b);
        assert!(told.to_ask(b));
    }
}
