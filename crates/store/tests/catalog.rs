//! The Catalog's Copies in a Store: written whole, kept current by adding
//! only what changed, readable with the Library key alone, and with it
//! every Version's Copy in the Store.

use std::sync::atomic::{AtomicUsize, Ordering};

use fridrive_store::{
    CatalogCopy, Error, Fake, LocalDisk, Pack, PackName, Store, add_to_catalog, catalog_copies,
    every_catalog_copy, put_catalog,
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
        .copies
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
        .map(|l| l.name.as_str().to_owned())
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

    assert_eq!(
        catalog_copies(store, &LIBRARY_KEY).unwrap().copies,
        vec![copy]
    );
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
fn the_newest_catalog_copy_is_read_and_the_one_before_it_kept() {
    let store = Fake::default();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let copy = |catalog: &[u8]| CatalogCopy {
        catalog: catalog.to_vec(),
        map: vault.map().unwrap(),
    };
    put_catalog(&store, &LIBRARY_KEY, &copy(b"first")).unwrap();
    put_catalog(&store, &LIBRARY_KEY, &copy(b"second")).unwrap();
    assert_eq!(
        catalog_copies(&store, &LIBRARY_KEY).unwrap().copies,
        vec![copy(b"second")]
    );
    assert_eq!(catalog_names(&store).len(), 2, "the first is kept");
    put_catalog(&store, &LIBRARY_KEY, &copy(b"third")).unwrap();
    let names = catalog_names(&store);
    assert_eq!(names.len(), 2, "the first is removed");
    assert!(names[0].contains("-00000002-") && names[1].contains("-00000003-"));
}

#[test]
fn every_generation_kept_is_read_with_its_changes() {
    let store = Fake::default();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let copy = |catalog: &[u8]| CatalogCopy {
        catalog: catalog.to_vec(),
        map: vault.map().unwrap(),
    };
    let written = put_catalog(&store, &LIBRARY_KEY, &copy(b"first")).unwrap();
    add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(b" and more")).unwrap();
    put_catalog(&store, &LIBRARY_KEY, &copy(b"second")).unwrap();

    // The newest alone is what recovery reads; the one kept before it
    // may still hold changes the newest lacks.
    assert_eq!(
        every_catalog_copy(&store, &LIBRARY_KEY).unwrap(),
        vec![b"first and more".to_vec(), b"second".to_vec()]
    );
}

/// A Catalog Copy on a local disk, with the file of each of its packs.
fn on_a_disk() -> (tempfile::TempDir, LocalDisk, tempfile::TempDir, Vault) {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    (disk, store, vault_dir, vault)
}

#[test]
fn a_damaged_newest_catalog_copy_is_passed_over_for_the_one_before_it() {
    let (disk, store, _dir, vault) = on_a_disk();
    let copy = |catalog: &[u8]| CatalogCopy {
        catalog: catalog.to_vec(),
        map: vault.map().unwrap(),
    };
    put_catalog(&store, &LIBRARY_KEY, &copy(b"first")).unwrap();
    put_catalog(&store, &LIBRARY_KEY, &copy(b"second")).unwrap();
    let newest = disk
        .path()
        .join(format!("{}.pack", catalog_names(&store)[1]));
    let mut bytes = std::fs::read(&newest).unwrap();
    bytes[100] ^= 1;
    std::fs::write(&newest, bytes).unwrap();
    let found = catalog_copies(&store, &LIBRARY_KEY).unwrap();
    assert_eq!(found.copies, vec![copy(b"first")]);
    assert_eq!(found.passed_over.len(), 1, "{:?}", found.passed_over);
    assert!(found.passed_over[0].starts_with("Catalog Copy 2 "));
    let unread = |why: &[String]| [(hex(&vault.id()), why[0].clone())].into();
    assert_eq!(found.unread, unread(&found.passed_over));

    // The next put keeps the one that opens, not the damaged one, and does
    // not use the damaged one's names again: a Store giving back an old
    // pack under them could splice it in.
    put_catalog(&store, &LIBRARY_KEY, &copy(b"third")).unwrap();
    let names = catalog_names(&store);
    assert_eq!(names.len(), 2);
    assert!(names[0].contains("-00000001-") && names[1].contains("-00000003-"));
    std::fs::write(disk.path().join(format!("{}.pack", names[1])), b"lost").unwrap();
    let found = catalog_copies(&store, &LIBRARY_KEY).unwrap();
    assert_eq!(found.copies, vec![copy(b"first")]);
}

#[test]
fn a_planted_generation_number_holds_no_put_back() {
    let (disk, store, _dir, vault) = on_a_disk();
    let copy = CatalogCopy {
        catalog: b"log".to_vec(),
        map: vault.map().unwrap(),
    };
    let own = hex(&vault.id());
    for g in ["99999999", "18446744073709551615"] {
        let planted = format!("catalog-{own}-{g}-000-001-001.pack");
        std::fs::write(disk.path().join(planted), b"planted").unwrap();
    }
    put_catalog(&store, &LIBRARY_KEY, &copy).unwrap();
    put_catalog(&store, &LIBRARY_KEY, &copy).unwrap();
    assert_eq!(
        catalog_copies(&store, &LIBRARY_KEY).unwrap().copies,
        vec![copy]
    );
}

#[test]
fn a_store_with_no_whole_catalog_copy_says_so() {
    let (disk, store, _dir, vault) = on_a_disk();
    let own = hex(&vault.id());
    let half = format!("catalog-{own}-00000001-000-001-002.pack");
    std::fs::write(disk.path().join(half), b"half").unwrap();
    let err = catalog_copies(&store, &LIBRARY_KEY)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no whole Catalog Copy"), "{err}");
}

fn hex(id: &[u8; 16]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_stray_catalog_pack_hides_no_other_catalog_copy() {
    let (disk, store, _dir, vault) = on_a_disk();
    let copy = CatalogCopy {
        catalog: b"log".to_vec(),
        map: vault.map().unwrap(),
    };
    put_catalog(&store, &LIBRARY_KEY, &copy).unwrap();
    let stray = format!("catalog-{}-00000001-000-001-001.pack", "ab".repeat(16));
    std::fs::write(disk.path().join(stray), b"not a Catalog Copy").unwrap();
    let found = catalog_copies(&store, &LIBRARY_KEY).unwrap();
    assert_eq!(found.copies, vec![copy]);
    let stray_vault = format!("Vault {} has no readable", "ab".repeat(16));
    assert!(
        found
            .passed_over
            .iter()
            .any(|p| p.starts_with(&stray_vault))
    );
}

#[test]
fn a_catalog_copys_size_does_not_show_how_much_a_change_added() {
    let (disk, store, _dir, vault) = on_a_disk();
    let mut sizes = Vec::new();
    for catalog in [vec![1; 100], vec![2; 20_000]] {
        let copy = CatalogCopy {
            catalog,
            map: vault.map().unwrap(),
        };
        put_catalog(&store, &LIBRARY_KEY, &copy).unwrap();
        let newest = catalog_names(&store).pop().unwrap();
        let file = disk.path().join(format!("{newest}.pack"));
        sizes.push(std::fs::metadata(file).unwrap().len());
    }
    assert_eq!(sizes[0], sizes[1]);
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
    fn list(&self) -> fridrive_store::Result<Vec<fridrive_store::Listed>> {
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
    assert!(catalog_copies(&store, &LIBRARY_KEY).unwrap().copies == vec![large.clone()]);

    // The next one stops after its first part.
    store.left.store(1, Ordering::SeqCst);
    let larger = CatalogCopy {
        catalog: noise(17_500_000, 8),
        map: vault.map().unwrap(),
    };
    assert!(put_catalog(&store, &LIBRARY_KEY, &larger).is_err());
    assert_eq!(catalog_names(&store).len(), 3);
    assert!(catalog_copies(&store, &LIBRARY_KEY).unwrap().copies == vec![large]);

    // Once a later one is whole, the one cut short is removed, and the
    // whole one before it kept.
    store.left.store(usize::MAX, Ordering::SeqCst);
    put_catalog(&store, &LIBRARY_KEY, &larger).unwrap();
    assert_eq!(catalog_names(&store).len(), 4);
    assert!(catalog_copies(&store, &LIBRARY_KEY).unwrap().copies == vec![larger]);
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
    assert_eq!(
        catalog_copies(&store, &LIBRARY_KEY).unwrap().copies.len(),
        2
    );
    assert_eq!(read_back(&store, &LIBRARY_KEY, &versions_a[0]), b"from a");
    assert_eq!(read_back(&store, &LIBRARY_KEY, &versions_b[0]), b"from b");
}

/// Writes `content` as a new File in `vault`, closes its pack and puts it
/// in `store`, as the Mover does.
fn saved(vault: &mut Vault, store: &dyn Store, content: &[u8]) -> Version {
    let key = vault.new_file_key().unwrap();
    let version = vault.write(&key, content).unwrap();
    vault.close().unwrap();
    for n in vault.packs(&version).unwrap() {
        store.put(&vault.pack(n).unwrap()).unwrap();
    }
    version
}

/// The bytes each pack named in `names` holds in `store`.
fn held_packs(store: &dyn Store, names: &[String]) -> Vec<Vec<u8>> {
    (names.iter())
        .map(|n| {
            store
                .get(&PackName::new(n.clone()).unwrap())
                .unwrap()
                .unwrap()
        })
        .collect()
}

#[test]
fn changes_are_added_as_packs_of_their_own_and_read_back_after_the_whole_copy() {
    let store = Fake::default();
    let vault_dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let first = saved(&mut vault, &store, b"tax return 2026");
    let map = vault.map().unwrap();
    let whole = CatalogCopy {
        catalog: noise(200_000, 1),
        map: map.clone(),
    };
    let written = put_catalog(&store, &LIBRARY_KEY, &whole).unwrap();
    let before = catalog_names(&store);
    let before_bytes = held_packs(&store, &before);

    let second = saved(&mut vault, &store, b"as filed");
    let changes = CatalogCopy {
        catalog: b" and the change after it".to_vec(),
        map: vault.map().unwrap().after(map.len()),
    };
    let written = add_to_catalog(&store, &LIBRARY_KEY, &written, &changes)
        .unwrap()
        .expect("added");
    let names = catalog_names(&store);
    assert_eq!(names.len(), before.len() + 1, "one pack more: {names:?}");
    assert_eq!(
        held_packs(&store, &before),
        before_bytes,
        "the whole Copy is left as it was"
    );
    let added = &held_packs(&store, &names[before.len()..])[0];
    assert!(added.len() < 70 * 1024, "{} bytes", added.len());

    let nothing_new = CatalogCopy {
        catalog: b" and one more".to_vec(),
        map: vault.map().unwrap().after(vault.map().unwrap().len()),
    };
    add_to_catalog(&store, &LIBRARY_KEY, &written, &nothing_new)
        .unwrap()
        .expect("added");

    let mut catalog = whole.catalog.clone();
    catalog.extend_from_slice(b" and the change after it and one more");
    assert_eq!(
        catalog_copies(&store, &LIBRARY_KEY).unwrap(),
        fridrive_store::Found {
            copies: vec![CatalogCopy {
                catalog,
                map: vault.map().unwrap(),
            }],
            passed_over: vec![],
            left_out: vec![],
            unread: Default::default(),
        }
    );
    // The Device and its Vault are gone.
    drop(vault);
    drop(vault_dir);
    assert_eq!(read_back(&store, &LIBRARY_KEY, &first), b"tax return 2026");
    assert_eq!(read_back(&store, &LIBRARY_KEY, &second), b"as filed");
}

#[test]
fn changes_that_would_outgrow_the_whole_copy_are_put_whole_as_a_new_generation() {
    let store = Fake::default();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let map = vault.map().unwrap();
    let copy = |catalog: &[u8]| CatalogCopy {
        catalog: catalog.to_vec(),
        map: map.clone(),
    };
    // Padded alike, the whole Copy has room for one change as large.
    let written = put_catalog(&store, &LIBRARY_KEY, &copy(b"whole")).unwrap();
    let written = add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(b" one"))
        .unwrap()
        .expect("room for one");
    let names = catalog_names(&store);
    assert_eq!(
        add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(b" two")).unwrap(),
        None
    );
    assert_eq!(catalog_names(&store), names, "nothing was put");

    let written = put_catalog(&store, &LIBRARY_KEY, &copy(b"whole two")).unwrap();
    assert_eq!(
        catalog_copies(&store, &LIBRARY_KEY).unwrap().copies,
        vec![copy(b"whole two")]
    );
    let names = catalog_names(&store);
    assert_eq!(names.len(), 3, "the generation before is kept: {names:?}");
    assert!(names[0].contains("-00000001-000-") && names[1].contains("-00000001-001-"));

    add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(b" three"))
        .unwrap()
        .expect("room for one");
    put_catalog(&store, &LIBRARY_KEY, &copy(b"whole three")).unwrap();
    let names = catalog_names(&store);
    assert_eq!(names.len(), 3, "the first is removed, changes and all");
    assert!(names.iter().all(|n| !n.contains("-00000001-")), "{names:?}");
}

#[test]
fn a_change_that_does_not_open_is_left_out_with_every_one_after_it() {
    let (disk, store, _dir, vault) = on_a_disk();
    let copy = |catalog: &[u8]| CatalogCopy {
        catalog: catalog.to_vec(),
        map: vault.map().unwrap(),
    };
    let mut written = put_catalog(&store, &LIBRARY_KEY, &copy(&[7; 200_000])).unwrap();
    for change in [b"one", b"two", b"six"] {
        written = add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(change))
            .unwrap()
            .expect("added");
    }
    let second = disk
        .path()
        .join(format!("{}.pack", catalog_names(&store)[2]));
    assert!(second.to_str().unwrap().contains("-002-001-001"));
    let mut bytes = std::fs::read(&second).unwrap();
    bytes[100] ^= 1;
    std::fs::write(&second, bytes).unwrap();

    let found = catalog_copies(&store, &LIBRARY_KEY).unwrap();
    let mut catalog = vec![7; 200_000];
    catalog.extend_from_slice(b"one");
    assert_eq!(found.copies, vec![copy(&catalog)]);
    assert_eq!(found.left_out.len(), 1, "{:?}", found.left_out);
    assert!(
        found.left_out[0].contains("without its changes from 2 on"),
        "{:?}",
        found.left_out
    );
    assert_eq!(
        found.unread,
        [(hex(&vault.id()), found.left_out[0].clone())].into()
    );

    // A newer Copy only half put, as by a writer that stopped, is not why.
    let whole = catalog_names(&store)[0].clone();
    let half = whole.replace("-00000001-000-001-", "-00000002-000-001-");
    let half = format!("{}002.pack", half.strip_suffix("001").unwrap());
    std::fs::write(disk.path().join(half), b"half").unwrap();
    let after = catalog_copies(&store, &LIBRARY_KEY).unwrap();
    assert_eq!(after.passed_over.len(), 1, "{:?}", after.passed_over);
    assert_eq!(after.unread, found.unread);

    // Once the Store no longer holds what the next change would follow,
    // it is put whole instead.
    std::fs::remove_file(&second).unwrap();
    assert_eq!(
        add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(b"seven")).unwrap(),
        None
    );
}

#[test]
fn a_change_cut_short_leaves_the_copy_it_follows_readable() {
    let store = Unplugged {
        store: Fake::default(),
        left: AtomicUsize::new(usize::MAX),
    };
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let copy = |catalog: Vec<u8>| CatalogCopy {
        catalog,
        map: vault.map().unwrap(),
    };
    let written = put_catalog(&store, &LIBRARY_KEY, &copy(noise(40_000_000, 7))).unwrap();
    store.left.store(1, Ordering::SeqCst);
    let changes = copy(noise(17_000_000, 8));
    assert!(add_to_catalog(&store, &LIBRARY_KEY, &written, &changes).is_err());
    let found = catalog_copies(&store, &LIBRARY_KEY).unwrap();
    assert!(found.copies == vec![copy(noise(40_000_000, 7))]);
    assert!(
        found.left_out[0].contains("change 1 has parts missing"),
        "{:?}",
        found.left_out
    );
    assert_eq!(found.passed_over, Vec::<String>::new(), "the Copy was read");
}

/// A Store that gives back every pack changed once `garbling` is set.
struct Garbling {
    store: Fake,
    garbling: std::sync::atomic::AtomicBool,
}

impl Store for Garbling {
    fn put(&self, pack: &Pack) -> fridrive_store::Result<()> {
        self.store.put(pack)
    }
    fn get(&self, name: &PackName) -> fridrive_store::Result<Option<Vec<u8>>> {
        let mut held = self.store.get(name)?;
        if self.garbling.load(Ordering::SeqCst)
            && let Some(bytes) = held.as_mut()
        {
            bytes[100] ^= 1;
        }
        Ok(held)
    }
    fn delete(&self, name: &PackName) -> fridrive_store::Result<()> {
        self.store.delete(name)
    }
    fn list(&self) -> fridrive_store::Result<Vec<fridrive_store::Listed>> {
        self.store.list()
    }
}

#[test]
fn a_change_that_does_not_read_back_once_put_fails_the_addition() {
    let store = Garbling {
        store: Fake::default(),
        garbling: false.into(),
    };
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Vault::open(vault_dir.path(), &LIBRARY_KEY).unwrap();
    let copy = |catalog: &[u8]| CatalogCopy {
        catalog: catalog.to_vec(),
        map: vault.map().unwrap(),
    };
    let written = put_catalog(&store, &LIBRARY_KEY, &copy(b"whole")).unwrap();
    store.garbling.store(true, Ordering::SeqCst);
    let err = add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(b" one")).unwrap_err();
    assert!(err.to_string().contains("do not read back"), "{err}");
}

#[test]
fn a_changes_size_does_not_show_how_much_was_changed() {
    let (disk, store, _dir, vault) = on_a_disk();
    let copy = |catalog: Vec<u8>| CatalogCopy {
        catalog,
        map: vault.map().unwrap(),
    };
    let mut written = put_catalog(&store, &LIBRARY_KEY, &copy(vec![0; 1_000_000])).unwrap();
    let mut sizes = Vec::new();
    for change in [vec![1; 100], vec![2; 20_000]] {
        written = add_to_catalog(&store, &LIBRARY_KEY, &written, &copy(change))
            .unwrap()
            .expect("added");
        let newest = catalog_names(&store).pop().unwrap();
        let file = disk.path().join(format!("{newest}.pack"));
        sizes.push(std::fs::metadata(file).unwrap().len());
    }
    assert_eq!(sizes[0], sizes[1]);
}
