//! What `fri recover` reads before anything is written: the Library root
//! key from the Recovery phrase, and the Catalog Copies in the Stores the
//! user names, folders on a disk or in Proton Drive. A wrong phrase, or a
//! place that is not one of its Library's Stores, fails here, so it changes
//! nothing.
//!
//! Every Catalog Copy in every Store is read, and their changes are all
//! taken in (`Library::recover`): the changes are signed and merging them
//! is a union, so the newest changes any Store holds are kept, and a Store
//! that hides its newest Catalog Copy rolls nothing back while another
//! Store has it. Other Devices are not asked over Links: a recovered
//! Device is a new one, which they have not approved.

use std::path::PathBuf;

use fridrive_catalog::{OpBatch, StoreId};
use fridrive_protocol::{LeftOut, LeftOutKind, StoreEntry};
use fridrive_store::{LocalDisk, ProtonDrive, Store, catalog_copies};

use crate::reached::proton_cli;

/// A place the user names a Store by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A folder on a disk, such as one on an external drive.
    Disk(PathBuf),
    /// A folder in Proton Drive, such as `/my-files/FriDrive`, through the
    /// Proton Drive CLI this Device signed in to.
    Proton(String),
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Place::Disk(folder) => write!(f, "{}", folder.display()),
            Place::Proton(folder) => write!(f, "{folder} in Proton Drive"),
        }
    }
}

impl From<&Place> for StoreEntry {
    fn from(place: &Place) -> StoreEntry {
        match place {
            Place::Disk(path) => StoreEntry::LocalDisk { path: path.clone() },
            Place::Proton(folder) => StoreEntry::Proton {
                folder: folder.clone(),
            },
        }
    }
}

/// What the Stores hold of the Library.
pub struct Read {
    /// The changes of every Catalog Copy found.
    pub ops: Vec<OpBatch>,
    /// Each place read, with the Store it holds: one Store may be at
    /// several, as a folder and a copy of it.
    pub stores: Vec<(StoreId, Place)>,
    /// Catalog Copies passed over, or read without some of their changes.
    pub warnings: Vec<LeftOut>,
}

/// Why `read` failed, changing nothing.
pub enum Refused {
    /// The Proton Drive CLI has no session.
    SignedOut(String),
    Failed(String),
    /// `keep_going` said to stop.
    Stopped,
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused::Failed(why)
    }
}

/// The Library root key whose Recovery phrase is `words`.
pub fn key_of(words: &[String]) -> Result<[u8; 32], String> {
    let joined = zeroize::Zeroizing::new(words.join(" "));
    let phrase = bip39::Mnemonic::parse_in(bip39::Language::English, joined.as_str())
        .map_err(|e| format!("that is not a Recovery phrase ({e}); nothing was changed"))?;
    phrase.to_entropy().try_into().map_err(|_| {
        "that is not a FriDrive Recovery phrase, which has 24 words; nothing was changed".into()
    })
}

/// Reads the Catalog Copies in `places`, each a Store of the Library
/// `library` (its id) whose root key is `library_key`. Before each place,
/// and once all are read, tells `keep_going` how many are read; it stops
/// at the first `false`.
pub fn read(
    library: &str,
    library_key: &[u8; 32],
    places: &[Place],
    keep_going: &dyn Fn(u64) -> bool,
) -> Result<Read, Refused> {
    if places.is_empty() {
        return Err(Refused::Failed(
            "name at least one Store to recover from".into(),
        ));
    }
    let mut read = Read {
        ops: Vec::new(),
        stores: Vec::new(),
        warnings: Vec::new(),
    };
    for (done, place) in places.iter().enumerate() {
        if !keep_going(done as u64) {
            return Err(Refused::Stopped);
        }
        let not_ours = || {
            format!(
                "{place} is not a Store of the Library this Recovery phrase belongs to: \
                 the phrase is wrong, or the folder is another Library's Store or \
                 none; nothing was changed"
            )
        };
        // Said of `place`; a signed-out CLI apart, so it can be signed in.
        let failed = |e: fridrive_store::Error, what: &str| match e {
            fridrive_store::Error::SignedOut => {
                Refused::SignedOut(format!("{e}, then recover again; nothing was changed"))
            }
            e => Refused::Failed(format!(
                "cannot read {what}{place}: {e}; nothing was changed"
            )),
        };
        let marker = match place {
            Place::Disk(folder) => LocalDisk::id_in(folder),
            Place::Proton(folder) => ProtonDrive::id_in(proton_cli(), folder),
        }
        .map_err(|e| failed(e, ""))?
        .ok_or_else(not_ours)?;
        let (of, store) = marker.split_once(' ').ok_or_else(not_ours)?;
        if of != library {
            return Err(not_ours().into());
        }
        let store: StoreId = store.parse().map_err(|_| not_ours())?;
        // A copy of a Store's folder may hold a newer Catalog Copy, so it
        // is read too; `Library::recover` picks the place to reach it at.
        let opened: Box<dyn Store> = match place {
            Place::Disk(folder) => Box::new(LocalDisk::open(folder.clone(), &marker)),
            Place::Proton(folder) => Box::new(ProtonDrive::open(proton_cli(), folder, &marker)),
        };
        let found = catalog_copies(opened.as_ref(), library_key)
            .map_err(|e| failed(e, "the Catalog in the Store "))?;
        for copy in found.copies {
            let ops = OpBatch::from_bytes(&copy.catalog).map_err(|e| {
                format!(
                    "a Catalog Copy in the Store {place} cannot be read: {e}; nothing was changed"
                )
            })?;
            read.ops.push(ops);
        }
        let passed_over = (found.passed_over.into_iter())
            .map(|why| (LeftOutKind::CatalogCopyPassedOver, why))
            .chain((found.left_out.into_iter()).map(|why| (LeftOutKind::ChangesLeftOut, why)));
        read.warnings.extend(passed_over.map(|(kind, why)| LeftOut {
            kind,
            place: Some(place.into()),
            store: Some(store.to_string()),
            instead: None,
            what: format!("{place}: {why}"),
        }));
        read.stores.push((store, place.clone()));
    }
    if !keep_going(places.len() as u64) {
        return Err(Refused::Stopped);
    }
    if read.ops.is_empty() {
        return Err(Refused::Failed(
            "the Stores hold no Catalog Copy yet; nothing was changed".into(),
        ));
    }
    Ok(read)
}
