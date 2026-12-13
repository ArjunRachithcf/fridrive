//! What a Device tells the Devices it reaches about itself over a Link:
//! its host name and platform. Kept by each Device that heard it, in
//! `told.json`, and never written to the Catalog, so it needs no op that
//! a FriDrive from before names would hold back (ADR 0026, point 13).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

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
    /// The Devices asked since this Agent started.
    asked: Mutex<HashSet<DeviceId>>,
}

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
    /// a host name may change meanwhile. Asked again if it failed
    /// (`ask_again`).
    pub fn to_ask(&self, device: DeviceId) -> bool {
        self.asked.lock().expect("never poisoned").insert(device)
    }

    pub fn ask_again(&self, device: DeviceId) {
        self.asked.lock().expect("never poisoned").remove(&device);
    }

    /// Keeps what `device` told, written to disk when it changed.
    pub fn learn(&self, device: DeviceId, about: About) {
        let about = about.checked();
        let mut known = self.known.lock().expect("never poisoned");
        if known.get(&device) == Some(&about) {
            return;
        }
        known.insert(device, about);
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
    }
}
