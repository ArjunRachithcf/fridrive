//! The Stores this Device reaches, whatever their kind, as one Store: a
//! folder on a disk, or a folder in Proton Drive through its CLI.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use fridrive_catalog::{DeviceId, StoreId, StoreKind, StoreRecord};
use fridrive_store::{Listed, LocalDisk, Pack, PackName, ProtonCli, ProtonDrive, Result, Store};

/// How many packs one upload to Proton Drive carries at most. The CLI sends
/// an upload's files side by side, so this is how many go at once: a few,
/// as Proton's fair use asks, and up to 64 MB a run.
const PROTON_UPLOADS: usize = 4;

/// Where in the home packs wait on their way to and from Proton Drive.
const TRANSFERS: &str = "proton-transfers";

/// That folder, and what ends every Proton Drive call of this Agent.
static PROTON: OnceLock<(PathBuf, Arc<AtomicBool>)> = OnceLock::new();

/// Lets the Agent of `home` call Proton Drive, and removes the temporary
/// files an Agent killed during a call left. Called once, with the lock on
/// `home` held, so no Agent that runs uses them: one of another home keeps
/// its own there. Links in the folder are removed, never followed.
pub(crate) fn start_proton(home: &Path) {
    let transfers = home.join(TRANSFERS);
    match std::fs::remove_dir_all(&transfers) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            eprintln!("fridrive-agent: cannot clear {}: {e}", transfers.display());
        }
        _ => {}
    }
    let _ = PROTON.set((transfers, Arc::default()));
}

/// Ends every Proton Drive call, now and from now on, as the Agent stops.
pub(crate) fn stop_proton() {
    if let Some((_, stop)) = PROTON.get() {
        stop.store(true, Ordering::Relaxed);
    }
}

/// The Proton Drive CLI, as this Agent runs it.
pub(crate) fn proton_cli() -> ProtonCli {
    let (transfers, stop) = PROTON.get().expect("started before any Store is used");
    ProtonCli {
        program: fridrive_protocol::proton_cli(),
        transfers: transfers.clone(),
        stop: stop.clone(),
    }
}

pub(crate) enum Reached {
    Disk(LocalDisk),
    Proton(ProtonDrive),
}

impl Reached {
    /// The Store `record` of `library`, when `device` reaches it; never a
    /// Vault, which only its own Device fills.
    pub(crate) fn of(library: &str, record: &StoreRecord, device: DeviceId) -> Option<Reached> {
        let id = marker(library, record.store);
        match &record.kind {
            StoreKind::LocalDisk { device: of, path } if *of == device => {
                Some(Reached::Disk(LocalDisk::open(path.clone(), &id)))
            }
            StoreKind::Proton { device: of, folder } if *of == device => Some(Reached::Proton(
                ProtonDrive::open(proton_cli(), folder, &id),
            )),
            _ => None,
        }
    }

    /// Fails unless the Store is there to be used now (its marker reads).
    pub(crate) fn reach(&self) -> Result<()> {
        match self {
            Reached::Disk(disk) => disk.reach(),
            Reached::Proton(proton) => proton.reach(),
        }
    }

    /// Whether the Store could take a pack now, for a Store that tells
    /// without writing or a call over the network: a disk
    /// (`LocalDisk::usable`). `None` for Proton, which is found failing
    /// when a call to it fails.
    pub(crate) fn usable(&self) -> Option<Result<()>> {
        match self {
            Reached::Disk(disk) => Some(disk.usable()),
            Reached::Proton(_) => None,
        }
    }

    /// How many packs `put_all` is given at most: what Proton Drive sends
    /// side by side; one for a disk, which gains nothing from more.
    pub(crate) fn batch(&self) -> usize {
        match self {
            Reached::Disk(_) => 1,
            Reached::Proton(_) => PROTON_UPLOADS,
        }
    }

    /// Whether a Store that is there takes writes, for a disk
    /// (`LocalDisk::writable`); `None` for Proton.
    pub(crate) fn writable(&self) -> Option<Result<()>> {
        match self {
            Reached::Disk(disk) => Some(disk.writable()),
            Reached::Proton(_) => None,
        }
    }
}

impl Store for Reached {
    fn put(&self, pack: &Pack) -> Result<()> {
        match self {
            Reached::Disk(disk) => disk.put(pack),
            Reached::Proton(proton) => proton.put(pack),
        }
    }

    fn put_all(&self, packs: &[Pack]) -> Vec<Result<()>> {
        match self {
            Reached::Disk(disk) => disk.put_all(packs),
            Reached::Proton(proton) => proton.put_all(packs),
        }
    }

    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>> {
        match self {
            Reached::Disk(disk) => disk.get(name),
            Reached::Proton(proton) => proton.get(name),
        }
    }

    fn delete(&self, name: &PackName) -> Result<()> {
        match self {
            Reached::Disk(disk) => disk.delete(name),
            Reached::Proton(proton) => proton.delete(name),
        }
    }

    fn list(&self) -> Result<Vec<Listed>> {
        match self {
            Reached::Disk(disk) => disk.list(),
            Reached::Proton(proton) => proton.list(),
        }
    }
}

/// What the marker of the Store `store` of `library` holds.
pub(crate) fn marker(library: &str, store: StoreId) -> String {
    format!("{library} {store}")
}
