//! Stores: places that hold a Library's encrypted packs (ADR 0005).
//!
//! A Store only ever sees packs through `put`, `get`, `delete` and `list`.
//! `put` takes a [`Pack`], which only the Vault makes, so a Store is never
//! handed anything but closed, encrypted packs of at most 16 MB. A pack is
//! kept under its own name, which no other Device's Vault shares, and is
//! never replaced: a closed pack never changes, so a different pack under
//! the same name is refused.
//!
//! [`LocalDisk`] keeps packs in a folder, such as one on an external drive.
//! [`ProtonDrive`] keeps them in a Proton Drive folder, through the Proton
//! Drive CLI. [`Fake`] keeps them in memory, for tests.
//!
//! Besides the Copies of Versions, every Store a Device reaches holds the
//! Catalog's Copies ([`put_catalog`], [`add_to_catalog`], [`catalog_copies`]),
//! so the Recovery phrase and one Store are enough to rebuild the Library.

mod catalog;
mod proton;

pub use catalog::{
    CatalogCopy, Found, Written, add_to_catalog, catalog_copies, catalog_packs_of_others,
    every_catalog_copy, padded, put_catalog, readable_catalog_copies,
};
pub use proton::{ProtonCli, ProtonDrive};

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

pub use fridrive_vault::{PACK_LIMIT, Pack, PackMap};

/// A place that holds encrypted packs.
pub trait Store: Send + Sync {
    /// Keeps `pack` under its name. Once this returns, the pack is all
    /// there; until then, `get` finds nothing under its name. Putting the
    /// same pack again changes nothing; a different pack under a name the
    /// Store already holds is refused.
    fn put(&self, pack: &Pack) -> Result<()>;
    /// Puts each of `packs` as `put` does, and says how each went, in the
    /// same order. A Store reached through a slow call, such as Proton
    /// Drive, sends them in one call, side by side.
    fn put_all(&self, packs: &[Pack]) -> Vec<Result<()>> {
        packs.iter().map(|pack| self.put(pack)).collect()
    }
    /// The bytes kept under `name`, or `None` when the Store has no such
    /// pack. They are what a Store returned, so the Vault checks them
    /// before using them.
    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>>;
    /// Removes the pack under `name`. Removing a pack that is not there
    /// changes nothing.
    fn delete(&self, name: &PackName) -> Result<()>;
    /// Every pack the Store holds, with its length, in no particular
    /// order. The lengths come with the listing on every Store (a file's
    /// size, an object's), so a pack cut short in place is found without
    /// reading it.
    fn list(&self) -> Result<Vec<Listed>>;
}

/// A pack as `list` finds it in a Store.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Listed {
    pub name: PackName,
    /// Its length in bytes, as the Store holds it now.
    pub len: u64,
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
            Err(Error::Failed(format!("{name:?} is not a pack name")))
        }
    }

    /// The name `pack` is kept under.
    pub fn of(pack: &Pack) -> Result<PackName> {
        PackName::new(pack.name())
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

#[derive(Debug, Clone)]
pub enum Error {
    /// `put` found a different pack under the pack's name. Packs are never
    /// replaced, so this is either another pack with that name or the same
    /// pack damaged in the Store (a power cut on a disk without a journal).
    /// Repair tells them apart (see the Mover): only a pack a Copy was
    /// recorded on, so one this Device put whole, can be damaged; it is
    /// `delete`d and put again, and anything else is left alone.
    Differs(PackName),
    /// The Proton Drive CLI has no session: the user signs in with
    /// `proton-drive auth login`, in the browser.
    SignedOut,
    /// The Store cannot be used now, for a reason a client can tell the
    /// user apart; said in words.
    Unusable(Unusable, String),
    /// The call was told to stop ([`ProtonCli::stop`]) before it was done.
    /// It says nothing of the Store or of what it holds.
    Stopped,
    /// The Store answered, but none of the Catalog Copies it holds reads;
    /// why, said in words.
    NoCatalogCopy(String),
    Failed(String),
}

/// Why a Store cannot be used now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// Its folder is not there or holds no marker, as a disk unplugged.
    NotThere,
    /// Its folder holds another Store's marker.
    AnotherStore,
    /// Its disk takes no writes.
    TakesNoWrites,
    /// Its disk has no room left.
    Full,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Differs(name) => write!(
                f,
                "the Store already holds a different pack {name}; a pack is never replaced"
            ),
            Error::SignedOut => {
                f.write_str("Proton Drive is signed out; sign in with `proton-drive auth login`")
            }
            Error::Stopped => f.write_str("the call to the Store was stopped"),
            Error::Unusable(_, why) | Error::NoCatalogCopy(why) | Error::Failed(why) => {
                f.write_str(why)
            }
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn different(name: &PackName) -> Error {
    Error::Differs(name.clone())
}

/// A Store in a folder on a disk this Device can reach, such as an
/// external drive. Each pack is a file `<name>.pack`, written beside it
/// first and renamed into place once it is on the disk.
///
/// The folder holds a marker file, `fridrive-store`, with the Store's id,
/// written when the Store is created. Every call checks it, so an unplugged
/// disk whose mountpoint is left as an empty folder, another disk mounted
/// there, or another Store's folder is never taken for this Store: the call
/// fails instead of filling the Device's own disk or finding no packs.
pub struct LocalDisk {
    root: PathBuf,
    id: String,
}

const MARKER: &str = "fridrive-store";
const PACK_EXT: &str = ".pack";
const PARTIAL_EXT: &str = ".partial";
/// A partial file this old is left from a put that stopped; it is removed.
const STALE_PARTIAL: Duration = Duration::from_secs(60 * 60);

impl LocalDisk {
    /// Makes `root`, an absolute path to a folder that exists, the Store
    /// `id` by writing its marker there. Doing it again for the same `id`
    /// changes nothing; a folder that is already another Store is refused.
    pub fn create(root: PathBuf, id: &str) -> Result<LocalDisk> {
        if !root.is_absolute() {
            return Err(Error::Failed(format!(
                "{} is not an absolute path",
                root.display()
            )));
        }
        if !root.is_dir() {
            return Err(Error::Failed(format!("{} is not a folder", root.display())));
        }
        let store = LocalDisk {
            root,
            id: id.to_owned(),
        };
        match store.marker()? {
            Some(found) if found == id => return Ok(store),
            Some(_) => return Err(store.another()),
            None => {}
        }
        let write = || -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(store.root.join(MARKER))?;
            file.write_all(id.as_bytes())?;
            file.sync_all()?;
            File::open(&store.root)?.sync_all()
        };
        write().map_err(|e| store.write_refused(e))?;
        Ok(store)
    }

    /// A write the disk refused, as unusable when it says why.
    fn write_refused(&self, e: std::io::Error) -> Error {
        use std::io::ErrorKind;
        let root = self.root.display();
        match e.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Error::Unusable(
                Unusable::TakesNoWrites,
                format!("the Store {root} takes no writes: {e}"),
            ),
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
                Error::Unusable(Unusable::Full, format!("the Store {root} is full: {e}"))
            }
            _ => self.io(e),
        }
    }

    /// The Store `id` in `root`, as `create` made it. Nothing is checked
    /// until a call.
    pub fn open(root: PathBuf, id: &str) -> LocalDisk {
        LocalDisk {
            root,
            id: id.to_owned(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Fails unless the Store is there to be used now: its folder holds
    /// this Store's marker. Reads only the marker.
    pub fn reach(&self) -> Result<()> {
        self.folder().map(|_| ())
    }

    /// Fails unless the Store can take a pack now: its folder holds this
    /// Store's marker, the folder takes writes (the disk is not mounted
    /// read-only, as after a cable fault, and this user may write there),
    /// and the disk is not full: it has a block and a file left, so it
    /// takes at least the smallest pack. Reads only the marker and what the
    /// system knows of the folder and its disk, and writes nothing, so it
    /// is cheap enough to ask often, such as to find an unplugged or full
    /// disk while nothing is written to it, and leaves a disk that sleeps
    /// asleep.
    ///
    /// Only a disk that takes no pack at all is full: one with room for a
    /// small pack but not a large one is usable, so the Copies that fit are
    /// still put there, and a put too large for it fails as any put does.
    /// What the system does not say of a folder is not seen either: a
    /// user's quota or a network share's own limits pass here and are found
    /// when a put fails.
    ///
    /// The tests reach a full disk through no folder they can make without
    /// mounting one, so the full path was checked by hand, in a VM, on a
    /// small filesystem filled up: it is shown full, and fine once a file
    /// is removed.
    pub fn usable(&self) -> Result<()> {
        self.writable()?;
        let disk = rustix::fs::statvfs(&self.root).map_err(|e| self.io(e.into()))?;
        // A disk that counts no blocks or no files, such as some network
        // shares and virtual disks, says nothing of how many are left.
        let out_of_blocks = disk.f_blocks > 0 && disk.f_bavail == 0;
        let out_of_files = disk.f_files > 0 && disk.f_favail == 0;
        if out_of_blocks || out_of_files {
            return Err(Error::Unusable(
                Unusable::Full,
                format!(
                    "the Store {} is full: its disk has no room left",
                    self.root.display()
                ),
            ));
        }
        Ok(())
    }

    /// Fails unless the Store is there and its folder takes writes: the
    /// disk is not mounted read-only and this user may write there. Unlike
    /// `usable`, says nothing of room, which a disk that just refused a
    /// put may not have given back yet (ZFS and btrfs free a removed
    /// file's space a few seconds later).
    pub fn writable(&self) -> Result<()> {
        let folder = self.folder()?;
        rustix::fs::access(folder, rustix::fs::Access::WRITE_OK).map_err(|e| {
            // Gone since its marker was read, as a disk unplugged that
            // moment: not there, as the marker would say a moment later.
            if e == rustix::io::Errno::NOENT {
                return self.not_there();
            }
            Error::Unusable(
                Unusable::TakesNoWrites,
                format!(
                    "the Store {} takes no writes: {}",
                    self.root.display(),
                    std::io::Error::from(e)
                ),
            )
        })
    }

    /// The Store id in the marker of the folder `root`, if it has one.
    pub fn id_in(root: &Path) -> Result<Option<String>> {
        LocalDisk::open(root.to_owned(), "").marker()
    }

    /// The id in the folder's marker, if it has one.
    fn marker(&self) -> Result<Option<String>> {
        match std::fs::read(self.root.join(MARKER)) {
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(self.io(e)),
        }
    }

    /// The Store's folder, once it is known to be this Store's.
    fn folder(&self) -> Result<&Path> {
        match self.marker() {
            Ok(Some(found)) if found == self.id => Ok(&self.root),
            Ok(Some(_)) => Err(self.another()),
            Ok(None) | Err(_) => Err(self.not_there()),
        }
    }

    fn not_there(&self) -> Error {
        Error::Unusable(
            Unusable::NotThere,
            format!(
                "the Store {} is not there; is its disk connected?",
                self.root.display()
            ),
        )
    }

    fn another(&self) -> Error {
        Error::Unusable(
            Unusable::AnotherStore,
            format!(
                "{} holds another Store, of this or another Library",
                self.root.display()
            ),
        )
    }

    fn io(&self, e: std::io::Error) -> Error {
        Error::Failed(format!("the Store {}: {e}", self.root.display()))
    }

    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(self.io(e)),
        };
        let mut bytes = Vec::new();
        file.take(PACK_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| self.io(e))?;
        if bytes.len() as u64 > PACK_LIMIT {
            return Err(Error::Failed(format!(
                "{} is larger than any pack",
                path.display()
            )));
        }
        Ok(Some(bytes))
    }
}

/// Names each put's partial file apart from any left by an earlier run.
static PUTS: AtomicU64 = AtomicU64::new(0);
/// Held through each put to a LocalDisk.
static PUTTING: Mutex<()> = Mutex::new(());

impl Store for LocalDisk {
    /// A LocalDisk has one writer: the Store belongs to one Device (its
    /// marker holds the Store's id), and one Agent runs per Device. Within
    /// it, puts are taken one at a time, so checking that no pack is there
    /// and then renaming into place never replaces one. A plain rename
    /// works on every disk, including exFAT, FAT and network shares, which
    /// have no hard links and no rename that refuses to replace.
    fn put(&self, pack: &Pack) -> Result<()> {
        let name = PackName::of(pack)?;
        let _one_at_a_time = PUTTING.lock().unwrap_or_else(|p| p.into_inner());
        let folder = self.folder()?;
        let path = folder.join(format!("{name}{PACK_EXT}"));
        if let Some(held) = self.read(&path)? {
            return if held == pack.bytes() {
                Ok(())
            } else {
                Err(different(&name))
            };
        }
        let partial = folder.join(format!(
            "{name}.{}-{}{PARTIAL_EXT}",
            std::process::id(),
            PUTS.fetch_add(1, Ordering::Relaxed)
        ));
        let write = || -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&partial)?;
            file.write_all(pack.bytes())?;
            file.sync_all()?;
            std::fs::rename(&partial, &path)?;
            File::open(folder)?.sync_all()
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&partial);
            self.io(e)
        })
    }

    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>> {
        self.read(&self.folder()?.join(format!("{name}{PACK_EXT}")))
    }

    fn delete(&self, name: &PackName) -> Result<()> {
        let path = self.folder()?.join(format!("{name}{PACK_EXT}"));
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(self.io(e)),
        }
    }

    /// Also removes what puts that stopped long ago left behind. Taken
    /// while no put runs, so no partial file in use is removed, whatever
    /// the disk's clock says.
    ///
    /// The folder is held open throughout, each pack is looked at in it,
    /// and its marker is read in it last. So a file that is gone was
    /// deleted meanwhile, as an old Catalog Copy is, and is left out, while
    /// a disk that went away, or an empty mountpoint opened in its place,
    /// fails the listing instead of making it empty or short: a folder held
    /// open never becomes another one, and FriDrive never deletes a marker.
    /// What a file system leaves out itself, as FAT on Linux may for a part
    /// of the folder it cannot read, is not found out.
    fn list(&self) -> Result<Vec<Listed>> {
        use rustix::fs::{AtFlags, Dir, Mode, OFlags, open, openat, statat};
        let io = |e: rustix::io::Errno| self.io(e.into());
        let _no_put = PUTTING.lock().unwrap_or_else(|p| p.into_inner());
        let root = self.folder()?;
        let flags = OFlags::RDONLY | OFlags::CLOEXEC;
        let folder = open(root, flags | OFlags::DIRECTORY, Mode::empty()).map_err(io)?;
        let mut names = Vec::new();
        for entry in Dir::read_from(&folder).map_err(io)? {
            let entry = entry.map_err(io)?;
            let Ok(file_name) = entry.file_name().to_str() else {
                continue;
            };
            if file_name.ends_with(PARTIAL_EXT) {
                let partial = root.join(file_name);
                let stale = std::fs::symlink_metadata(&partial)
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t + STALE_PARTIAL < SystemTime::now());
                if stale {
                    let _ = std::fs::remove_file(partial);
                }
                continue;
            }
            let name = file_name.strip_suffix(PACK_EXT);
            if let Some(name) = name.and_then(|n| PackName::new(n).ok()) {
                let len = match statat(&folder, file_name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(stat) => u64::try_from(stat.st_size).unwrap_or(0),
                    Err(rustix::io::Errno::NOENT) => continue,
                    Err(e) => return Err(io(e)),
                };
                names.push(Listed { name, len });
            }
        }
        let mut marker = Vec::new();
        openat(&folder, MARKER, flags, Mode::empty())
            .map_err(std::io::Error::from)
            .and_then(|file| File::from(file).read_to_end(&mut marker))
            .map_err(|_| self.not_there())?;
        if marker != self.id.as_bytes() {
            return Err(self.another());
        }
        Ok(names)
    }
}

/// A Store in memory, for tests. It can be unplugged, as a disk or a
/// service goes away: every call then fails, as a real Store's does, and
/// it holds what it held once plugged in again.
#[derive(Default)]
pub struct Fake {
    packs: Mutex<BTreeMap<PackName, Vec<u8>>>,
    unplugged: AtomicBool,
}

impl Fake {
    /// Every call fails from now until `plug`.
    pub fn unplug(&self) {
        self.unplugged.store(true, Ordering::SeqCst);
    }

    pub fn plug(&self) {
        self.unplugged.store(false, Ordering::SeqCst);
    }

    fn packs(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<PackName, Vec<u8>>>> {
        if self.unplugged.load(Ordering::SeqCst) {
            return Err(Error::Failed("the fake Store is unplugged".into()));
        }
        Ok(self
            .packs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()))
    }
}

impl Store for Fake {
    fn put(&self, pack: &Pack) -> Result<()> {
        let name = PackName::of(pack)?;
        let mut packs = self.packs()?;
        match packs.get(&name) {
            Some(held) if held == pack.bytes() => Ok(()),
            Some(_) => Err(different(&name)),
            None => {
                packs.insert(name, pack.bytes().to_vec());
                Ok(())
            }
        }
    }

    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>> {
        Ok(self.packs()?.get(name).cloned())
    }

    fn delete(&self, name: &PackName) -> Result<()> {
        self.packs()?.remove(name);
        Ok(())
    }

    fn list(&self) -> Result<Vec<Listed>> {
        Ok(self
            .packs()?
            .iter()
            .map(|(name, bytes)| Listed {
                name: name.clone(),
                len: bytes.len() as u64,
            })
            .collect())
    }
}
