//! The Catalog's Copies in a Store: written whole, kept current, readable
//! with the Library key alone, and with it every Version's Copy in the
//! Store.

use std::sync::atomic::{AtomicUsize, Ordering};

use fridrive_store::{
    CatalogCopy, Error, Fake, LocalDisk, Pack, PackName, Store, catalog_copies, put_catalog,
};
use fridrive_vault::{Vault, Version, read_packed};

const LIBRARY_KEY: [u8; 32] = [9; 32];
const ID: &str = "4f3c6a1e-store";

fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A Vault holding `contents`, one File each, with every pack closed and
/// put in `store`, as the Mover leaves them.
fn copied(dir: &std::path::Path, store: &dyn Store, contents: &[&[u8]]) -> (Vault, Vec<Version>) {
    let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
    let versions: Vec<Version> = contents
        .iter()
        .map(|c| {
            let key = vault.new_file_key().unwrap();
            vault.write(&key, *c).unwrap()
        })
        .collect();
    vault.close().unwrap();
    for version in &versions {
        for n in vault.packs(version).unwrap() {
            store.put(&vault.pack(n).unwrap()).unwrap();
        }
    }
    (vault, versions)
}

/// `version` read back from the packs in `store`, with nothing but the
/// Library key and the Catalog Copies there.
fn read_back(store: &dyn Store, key: &[u8; 32], version: &Version) -> Vec<u8> {
    let maps: Vec<_> = catalog_copies(store, key)
        .unwrap()
        .into_iter()
        .map(|c| c.map)
        .collect();
    let mut out = Vec::new();
    read_packed(
        key,
        version,
        &maps,
        |name| {
            store
                .get(&PackName::new(name).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())
        },
        &mut out,
    )
    .unwrap();
    out
}

fn catalog_names(store: &dyn Store) -> Vec<String> {
    let mut names: Vec<String> = (store.list().unwrap().into_iter())
        .map(|n| n.as_str().to_owned())
        .filter(|n| n.starts_with("catalog-"))
        .collect();
    names.sort();
    names
}

fn a_new_device_reads_the_catalog_and_every_version_back(store: &dyn Store) {
    let dir = tempfile::tempdir().unwrap();
    let large = noise(20_000_000, 3);
    let (vault, versions) = copied(dir.path(), store, &[b"tax return 2026", &large]);
    let copy = CatalogCopy {
        catalog: b"the Catalog's change log".to_vec(),
        map: vault.map().unwrap(),
    };
    put_catalog(store, &LIBRARY_KEY, &copy).unwrap();
    // The Device and its Vault are gone.
    drop(vault);
    drop(dir);

    assert_eq!(catalog_copies(store, &LIBRARY_KEY).unwrap(), vec![copy]);
    assert_eq!(
        read_back(store, &LIBRARY_KEY, &versions[0]),
        b"tax return 2026"
    );
    assert!(read_back(store, &LIBRARY_KEY, &versions[1]) == large);
}

#[test]
fn a_new_device_reads_the_catalog_and_every_version_back_from_the_fake() {
    a_new_device_reads_the_catalog_and_every_version_back(&Fake::default());
}

#[test]
fn a_new_device_reads_the_catalog_and_every_version_back_from_a_local_disk() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    a_new_device_reads_the_catalog_and_every_version_back(&store);
}

#[test]
fn nothing_in_a_catalog_copy_is_readable_without_the_library_key() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let (vault, _) = copied(vault_dir.path(), &store, &[b"x"]);
    let secret = b"/home/someone/Tax/2026 return.pdf";
    put_catalog(
        &store,
        &LIBRARY_KEY,
        &CatalogCopy {
            catalog: secret.repeat(100),
            map: vault.map().unwrap(),
        },
    )
    .unwrap();

    let names = catalog_names(&store);
    assert_eq!(names.len(), 1);
    let held = std::fs::read(disk.path().join(format!("{}.pack", names[0]))).unwrap();
    assert!(!held.windows(secret.len()).any(|w| w == secret));
    assert!(!held.windows(16).any(|w| w == vault.id()), "nor the map");

    let err = catalog_copies(&store, &[1; 32]).unwrap_err().to_string();
    assert!(err.contains("Library key"), "{err}");
}

#[test]
fn a_part_moved_under_another_name_is_refused() {
    let store = Fake::default();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let copy = CatalogCopy {
        catalog: b"newest".to_vec(),
        map: vault.map().unwrap(),
    };
    put_catalog(&store, &LIBRARY_KEY, &copy).unwrap();
    let name = catalog_names(&store).remove(0);
    let held = store.get(&PackName::new(name.clone()).unwrap()).unwrap();
    // Put back as a later generation, as a Store rolling back might.
    let later = name.replace("-00000001-", "-00000002-");
    let moved = Pack::unseal(&LIBRARY_KEY, &later, &held.unwrap());
    assert!(moved.is_err());
}

#[test]
fn a_newer_catalog_copy_replaces_the_older_once_it_is_whole() {
    let store = Fake::default();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let first = CatalogCopy {
        catalog: b"first".to_vec(),
        map: vault.map().unwrap(),
    };
    put_catalog(&store, &LIBRARY_KEY, &first).unwrap();
    let second = CatalogCopy {
        catalog: b"second".to_vec(),
        map: vault.map().unwrap(),
    };
    put_catalog(&store, &LIBRARY_KEY, &second).unwrap();
    assert_eq!(catalog_copies(&store, &LIBRARY_KEY).unwrap(), vec![second]);
    assert_eq!(catalog_names(&store).len(), 1, "the first is removed");
}

/// A Store whose puts start failing after `left` more, as a disk
/// unplugged midway.
struct Unplugged {
    store: Fake,
    left: AtomicUsize,
}

impl Store for Unplugged {
    fn put(&self, pack: &Pack) -> fridrive_store::Result<()> {
        if self.left.fetch_sub(1, Ordering::SeqCst) == 0 {
            self.left.store(0, Ordering::SeqCst);
            return Err(Error::Failed("unplugged".into()));
        }
        self.store.put(pack)
    }
    fn get(&self, name: &PackName) -> fridrive_store::Result<Option<Vec<u8>>> {
        self.store.get(name)
    }
    fn delete(&self, name: &PackName) -> fridrive_store::Result<()> {
        self.store.delete(name)
    }
    fn list(&self) -> fridrive_store::Result<Vec<PackName>> {
        self.store.list()
    }
}

#[test]
fn a_catalog_larger_than_a_pack_is_cut_into_parts_and_one_cut_short_is_passed_over() {
    let store = Unplugged {
        store: Fake::default(),
        left: AtomicUsize::new(usize::MAX),
    };
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let large = CatalogCopy {
        catalog: noise(17_000_000, 7),
        map: vault.map().unwrap(),
    };
    put_catalog(&store, &LIBRARY_KEY, &large).unwrap();
    assert_eq!(catalog_names(&store).len(), 2);
    assert!(catalog_copies(&store, &LIBRARY_KEY).unwrap() == vec![large.clone()]);

    // The next one stops after its first part.
    store.left.store(1, Ordering::SeqCst);
    let larger = CatalogCopy {
        catalog: noise(17_500_000, 8),
        map: vault.map().unwrap(),
    };
    assert!(put_catalog(&store, &LIBRARY_KEY, &larger).is_err());
    assert_eq!(catalog_names(&store).len(), 3);
    assert!(catalog_copies(&store, &LIBRARY_KEY).unwrap() == vec![large]);

    // Once a later one is whole, both before it are removed.
    store.left.store(usize::MAX, Ordering::SeqCst);
    put_catalog(&store, &LIBRARY_KEY, &larger).unwrap();
    assert_eq!(catalog_names(&store).len(), 2);
    assert!(catalog_copies(&store, &LIBRARY_KEY).unwrap() == vec![larger]);
}

#[test]
fn every_vault_keeps_its_own_catalog_copy_in_a_store() {
    let store = Fake::default();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (vault_a, versions_a) = copied(a.path(), &store, &[b"from a"]);
    let (vault_b, versions_b) = copied(b.path(), &store, &[b"from b"]);
    for vault in [&vault_a, &vault_b] {
        let copy = CatalogCopy {
            catalog: b"log".to_vec(),
            map: vault.map().unwrap(),
        };
        put_catalog(&store, &LIBRARY_KEY, &copy).unwrap();
    }
    assert_eq!(catalog_copies(&store, &LIBRARY_KEY).unwrap().len(), 2);
    assert_eq!(read_back(&store, &LIBRARY_KEY, &versions_a[0]), b"from a");
    assert_eq!(read_back(&store, &LIBRARY_KEY, &versions_b[0]), b"from b");
}
