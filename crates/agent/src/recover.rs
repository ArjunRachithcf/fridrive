//! What `fri recover` reads before anything is written: the Library root
//! key from the Recovery phrase, and the Catalog Copies in the Stores the
//! user names. A wrong phrase, or a folder that is not one of its Library's
//! Stores, fails here, so it changes nothing.
//!
//! Every Catalog Copy in every Store is read, and their changes are all
//! taken in (`Library::recover`): the changes are signed and merging them
//! is a union, so the newest changes any Store holds are kept, and a Store
//! that hides its newest Catalog Copy rolls nothing back while another
//! Store has it. Other Devices are not asked over Links: a recovered
//! Device is a new one, which they have not approved.

use std::path::PathBuf;

use fridrive_catalog::{OpBatch, StoreId};
use fridrive_store::{LocalDisk, catalog_copies};

/// What the Stores hold of the Library.
pub struct Read {
    /// The changes of every Catalog Copy found.
    pub ops: Vec<OpBatch>,
    /// Each Store, by id, and the folder it is in now.
    pub stores: Vec<(StoreId, PathBuf)>,
    /// Catalog Copies passed over, in words.
    pub warnings: Vec<String>,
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

/// Reads the Catalog Copies in `folders`, each a local-disk Store of the
/// Library `library` (its id) whose root key is `library_key`.
pub fn read(library: &str, library_key: &[u8; 32], folders: &[PathBuf]) -> Result<Read, String> {
    if folders.is_empty() {
        return Err("name at least one Store to recover from".into());
    }
    let mut read = Read {
        ops: Vec::new(),
        stores: Vec::new(),
        warnings: Vec::new(),
    };
    for folder in folders {
        let not_ours = || {
            format!(
                "{} is not a Store of the Library this Recovery phrase belongs to: \
                 the phrase is wrong, or the folder is another Library's Store or \
                 none; nothing was changed",
                folder.display()
            )
        };
        let marker = LocalDisk::id_in(folder)
            .map_err(|e| e.to_string())?
            .ok_or_else(not_ours)?;
        let (of, store) = marker.split_once(' ').ok_or_else(not_ours)?;
        if of != library {
            return Err(not_ours());
        }
        let store: StoreId = store.parse().map_err(|_| not_ours())?;
        // A copy of a Store's folder may hold a newer Catalog Copy, so it
        // is read too; the Store is reached at the first folder only.
        let again = read.stores.iter().find(|(s, _)| *s == store);
        if let Some((_, first)) = again {
            read.warnings.push(format!(
                "{} is the same Store as {}, which this Device reaches it at; \
                 its Catalog Copies were read too",
                folder.display(),
                first.display()
            ));
        }
        let again = again.is_some();
        let found = catalog_copies(&LocalDisk::open(folder.clone(), &marker), library_key)
            .map_err(|e| {
                format!(
                    "cannot read the Catalog in the Store {}: {e}; nothing was changed",
                    folder.display()
                )
            })?;
        for copy in found.copies {
            let ops = OpBatch::from_bytes(&copy.catalog).map_err(|e| {
                format!(
                    "a Catalog Copy in the Store {} cannot be read: {e}; nothing was changed",
                    folder.display()
                )
            })?;
            read.ops.push(ops);
        }
        read.warnings.extend(
            (found.passed_over.into_iter().chain(found.left_out))
                .map(|why| format!("{}: {why}", folder.display())),
        );
        if !again {
            read.stores.push((store, folder.clone()));
        }
    }
    if read.ops.is_empty() {
        return Err("the Stores hold no Catalog Copy yet; nothing was changed".into());
    }
    Ok(read)
}
