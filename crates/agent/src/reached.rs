//! The Stores this Device reaches, whatever their kind, as one Store: a
//! folder on a disk, or a folder in Proton Drive through its CLI.

use fridrive_catalog::{DeviceId, StoreId, StoreKind, StoreRecord};
use fridrive_protocol::proton_cli;
use fridrive_store::{Listed, LocalDisk, Pack, PackName, ProtonDrive, Result, Store};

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
