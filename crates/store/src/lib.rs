//! Stores: places that hold a Library's encrypted packs (ADR 0005).
//!
//! A Store only ever sees packs through `put`, `get`, `delete` and `list`.
//! `put` takes a [`Pack`], which only the Vault makes, so a Store is never
//! handed anything but encrypted packs of at most 16 MB. A pack in the Vault
//! grows until it is full, so the same name may be put again with more
//! bytes; what was there is replaced.
//!
//! [`LocalDisk`] keeps packs in a folder, such as one on an external drive.
//! [`Fake`] keeps them in memory, for tests.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub use fridrive_vault::{PACK_LIMIT, Pack};

/// A place that holds encrypted packs.
pub trait Store: Send + Sync {
    /// Keeps `pack` under `name`, replacing any pack already there. Once
    /// this returns, the pack is all there; until then, `get` returns what
    /// was there before.
    fn put(&self, name: &PackName, pack: &Pack) -> Result<()>;
    /// The bytes kept under `name`, or `None` when the Store has no such
    /// pack. They are what a Store returned, so the Vault checks them
    /// before using them.
    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>>;
    /// Removes the pack under `name`. Removing a pack that is not there
    /// changes nothing.
    fn delete(&self, name: &PackName) -> Result<()>;
    /// The names of every pack the Store holds, in no particular order.
    fn list(&self) -> Result<Vec<PackName>>;
}

/// The name a pack is kept under: 1 to 100 ASCII letters, digits, `-` and
/// `_`, so it is a safe file name on every Store.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackName(String);

impl PackName {
    pub fn new(name: impl Into<String>) -> Result<PackName> {
        let name = name.into();
        let ok = (1..=100).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if ok {
            Ok(PackName(name))
        } else {
            Err(Error(format!("{name:?} is not a pack name")))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PackName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// A Store in a folder on a disk this Device can reach, such as an
/// external drive. Each pack is a file `<name>.pack`, written beside as
/// `<name>.partial` and renamed into place once it is on the disk.
///
/// The folder is never created: when it is not there, the disk is taken to
/// be unplugged, and every call fails, rather than filling the empty
/// mountpoint on the Device's own disk.
pub struct LocalDisk {
    root: PathBuf,
}

const PACK_EXT: &str = ".pack";
const PARTIAL_EXT: &str = ".partial";

impl LocalDisk {
    /// A Store in `root`, an absolute path to a folder.
    pub fn new(root: PathBuf) -> Result<LocalDisk> {
        if !root.is_absolute() {
            return Err(Error(format!("{} is not an absolute path", root.display())));
        }
        Ok(LocalDisk { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The Store's folder, once it is known to be there.
    fn folder(&self) -> Result<&Path> {
        if self.root.is_dir() {
            Ok(&self.root)
        } else {
            Err(Error(format!(
                "the Store {} is not there; is its disk connected?",
                self.root.display()
            )))
        }
    }

    fn io(&self, e: std::io::Error) -> Error {
        Error(format!("the Store {}: {e}", self.root.display()))
    }
}

impl Store for LocalDisk {
    fn put(&self, name: &PackName, pack: &Pack) -> Result<()> {
        let folder = self.folder()?;
        let partial = folder.join(format!("{name}{PARTIAL_EXT}"));
        let write = || -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&partial)?;
            file.write_all(pack.bytes())?;
            file.sync_all()?;
            std::fs::rename(&partial, folder.join(format!("{name}{PACK_EXT}")))?;
            File::open(folder)?.sync_all()
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&partial);
            self.io(e)
        })
    }

    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>> {
        let path = self.folder()?.join(format!("{name}{PACK_EXT}"));
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(self.io(e)),
        };
        let mut bytes = Vec::new();
        file.take(PACK_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| self.io(e))?;
        if bytes.len() as u64 > PACK_LIMIT {
            return Err(Error(format!("{} is larger than any pack", path.display())));
        }
        Ok(Some(bytes))
    }

    fn delete(&self, name: &PackName) -> Result<()> {
        let path = self.folder()?.join(format!("{name}{PACK_EXT}"));
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(self.io(e)),
        }
    }

    fn list(&self) -> Result<Vec<PackName>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(self.folder()?).map_err(|e| self.io(e))? {
            let entry = entry.map_err(|e| self.io(e))?;
            let name = entry.file_name();
            let name = name.to_str().and_then(|n| n.strip_suffix(PACK_EXT));
            if let Some(name) = name.and_then(|n| PackName::new(n).ok()) {
                names.push(name);
            }
        }
        Ok(names)
    }
}

/// A Store in memory, for tests.
#[derive(Default)]
pub struct Fake {
    packs: Mutex<BTreeMap<PackName, Vec<u8>>>,
}

impl Fake {
    fn packs(&self) -> std::sync::MutexGuard<'_, BTreeMap<PackName, Vec<u8>>> {
        self.packs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Store for Fake {
    fn put(&self, name: &PackName, pack: &Pack) -> Result<()> {
        self.packs().insert(name.clone(), pack.bytes().to_vec());
        Ok(())
    }

    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>> {
        Ok(self.packs().get(name).cloned())
    }

    fn delete(&self, name: &PackName) -> Result<()> {
        self.packs().remove(name);
        Ok(())
    }

    fn list(&self) -> Result<Vec<PackName>> {
        Ok(self.packs().keys().cloned().collect())
    }
}
