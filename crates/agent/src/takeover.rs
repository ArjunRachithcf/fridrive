//! The Proton Stores a recovered Device takes over once a code is
//! confirmed (ADR 0023), kept in `<home>/takeover` until then.
//!
//! Until then the Device reads them, so `fri get` works, but neither
//! reaches them nor writes to them: their records still name the Device
//! that added them, which may be running elsewhere. The code is confirmed
//! by a Device still running, approving this one with it as it approves a
//! join, or, when none runs, by typing it back here with `fri approve`.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use fridrive_catalog::StoreId;
use serde::{Deserialize, Serialize};

/// What waits for the code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// Six digits.
    pub code: String,
    /// Each Store, with the folder in Proton Drive the user named it by.
    pub stores: Vec<(String, String)>,
}

impl Pending {
    /// A new code for `stores`.
    pub fn new(stores: &[(StoreId, String)]) -> Result<Pending, String> {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|e| format!("no randomness available: {e}"))?;
        Ok(Pending {
            code: format!("{:06}", u64::from_le_bytes(bytes) % 1_000_000),
            stores: (stores.iter())
                .map(|(store, folder)| (store.to_string(), folder.clone()))
                .collect(),
        })
    }

    /// The code as shown, `123-456`.
    pub fn shown(&self) -> String {
        format!("{}-{}", &self.code[..3], &self.code[3..])
    }

    /// Whether `typed` is the code, dash or not.
    pub fn matches(&self, typed: &str) -> bool {
        let digits: String = typed.chars().filter(char::is_ascii_digit).collect();
        digits == self.code
    }

    /// Each Store by id, with its folder.
    pub fn stores(&self) -> Vec<(StoreId, String)> {
        (self.stores.iter())
            .filter_map(|(store, folder)| Some((store.parse().ok()?, folder.clone())))
            .collect()
    }
}

pub(crate) const FILE: &str = "takeover";

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The takeover waiting in `home`, if any.
pub fn read(home: &Path) -> Result<Option<Pending>, String> {
    let path = path(home);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("cannot read {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The Stores waiting in `home`; none when it cannot be read.
pub fn waiting(home: &Path) -> Vec<StoreId> {
    match read(home) {
        Ok(pending) => pending
            .map(|p| p.stores().into_iter().map(|(s, _)| s).collect())
            .unwrap_or_default(),
        Err(e) => {
            eprintln!("fridrive-agent: {e}");
            Vec::new()
        }
    }
}

/// Keeps `pending` in `home`, synced to disk.
pub(crate) fn write(home: &Path, pending: &Pending) -> Result<(), String> {
    let path = path(home);
    let json = serde_json::to_vec(pending).expect("serialises");
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut f| {
            f.write_all(&json)?;
            f.sync_all()
        })
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Ends the takeover waiting in `home`.
pub(crate) fn clear(home: &Path) -> Result<(), String> {
    match std::fs::remove_file(path(home)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("cannot remove {}: {e}", path(home).display()))
        }
        _ => Ok(()),
    }
}
