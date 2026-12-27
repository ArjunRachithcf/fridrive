//! The Proton Stores a recovered Device takes over once a code is
//! confirmed (ADR 0023), kept in `<home>/takeover` until then.
//!
//! Until then the Device reads them, so `fri get` works, but neither
//! reaches them nor writes to them: their records still name the Device
//! that added them, which may be running elsewhere. The code is confirmed
//! by a Device still running, approving this one with it as it approves a
//! join, or, when none runs, by typing it back here with `fri approve`.
//! Typed back, it is kept while a Device it counted lost may still
//! approve this one with it (`Pending::typed`).

use std::path::{Path, PathBuf};

use fridrive_catalog::{DeviceId, StoreId};
use serde::{Deserialize, Serialize};

/// What waits for the code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// Six digits.
    pub code: String,
    /// Each Store still waiting, with the folder in Proton Drive the user
    /// named it by.
    pub stores: Vec<(String, String)>,
    /// The Devices that approved this one with the code, so are running:
    /// their Vaults are never counted lost.
    #[serde(default)]
    pub approved: Vec<String>,
    /// The other Devices in the Library when it was recovered, all taken
    /// as lost: each one's Vault is counted lost when the code is typed
    /// back, unless it approved this one or was removed since. A Device
    /// that joins later is never among them.
    #[serde(default)]
    pub lost: Vec<String>,
    /// Whether the code was typed back here: then nothing waits, and
    /// `stores` are those it took over. It is kept while one of `lost`,
    /// counted lost then, has neither approved this one nor been removed,
    /// so that one, if it does run, can still approve this one with the
    /// code (#153).
    #[serde(default)]
    pub typed: bool,
}

impl Pending {
    /// A new code for `stores`, recovered while the Devices `lost` were in
    /// the Library besides this one.
    pub fn new(stores: &[(StoreId, String)], lost: &[DeviceId]) -> Result<Pending, String> {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|e| format!("no randomness available: {e}"))?;
        Ok(Pending {
            code: format!("{:06}", u64::from_le_bytes(bytes) % 1_000_000),
            stores: (stores.iter())
                .map(|(store, folder)| (store.to_string(), folder.clone()))
                .collect(),
            approved: Vec::new(),
            lost: lost.iter().map(DeviceId::to_string).collect(),
            typed: false,
        })
    }

    /// Whether the code, and each Store and Device, is one.
    fn whole(&self) -> bool {
        self.code.len() == 6
            && self.code.bytes().all(|b| b.is_ascii_digit())
            && self.stores().len() == self.stores.len()
            && self.lost().len() == self.lost.len()
            && self.approved().len() == self.approved.len()
    }

    /// The Devices taken as lost at recovery.
    pub fn lost(&self) -> Vec<DeviceId> {
        devices(&self.lost)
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

    /// The Devices that approved this one with the code.
    pub fn approved(&self) -> Vec<DeviceId> {
        devices(&self.approved)
    }

    /// The Devices taken as lost at recovery that are still in the Library,
    /// `current` being its Devices, and have not approved this one with the
    /// code: whether one runs is not known, or, the code typed back, it is the
    /// person's word that none does.
    pub fn unconfirmed(&self, current: &[DeviceId]) -> Vec<DeviceId> {
        let approved = self.approved();
        (self.lost().into_iter())
            .filter(|device| current.contains(device) && !approved.contains(device))
            .collect()
    }

    /// Each Store by id, with its folder.
    pub fn stores(&self) -> Vec<(StoreId, String)> {
        (self.stores.iter())
            .filter_map(|(store, folder)| Some((store.parse().ok()?, folder.clone())))
            .collect()
    }
}

/// Devices kept by their keys in hex.
fn devices(keys: &[String]) -> Vec<DeviceId> {
    (keys.iter())
        .filter_map(|hex| {
            let bytes = data_encoding::HEXLOWER.decode(hex.as_bytes()).ok()?;
            Some(DeviceId(bytes.try_into().ok()?))
        })
        .collect()
}

pub(crate) const FILE: &str = "takeover";

pub(crate) fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The takeover waiting in `home`, if any. One damaged so that its code,
/// a Store or a Device is none is not read in part.
pub fn read(home: &Path) -> Result<Option<Pending>, String> {
    let path = path(home);
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<Pending>(&bytes) {
            Ok(pending) if pending.whole() => Ok(Some(pending)),
            Ok(_) => Err(format!("cannot read {}: it is damaged", path.display())),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The Stores waiting in `home`. `None` when that cannot be told, as when
/// the file cannot be read: then any other Device's Store may be waiting.
pub fn waiting(home: &Path) -> Option<Vec<StoreId>> {
    match read(home) {
        Ok(None) => Some(Vec::new()),
        Ok(Some(pending)) if pending.typed => Some(Vec::new()),
        Ok(Some(pending)) => (pending.stores.iter())
            .map(|(store, _)| store.parse().ok())
            .collect(),
        Err(e) => {
            eprintln!("fridrive-agent: {e}");
            None
        }
    }
}

/// Keeps `pending` in `home`, whole and synced to disk: a power cut
/// leaves the takeover as it was or as written, never lost.
pub(crate) fn write(home: &Path, pending: &Pending) -> Result<(), String> {
    let path = path(home);
    let json = serde_json::to_vec(pending).expect("serialises");
    crate::durable::write(&path, &json).map_err(|e| format!("cannot write {}: {e}", path.display()))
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
