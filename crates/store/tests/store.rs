//! Every Store behaves the same through `put`, `get`, `delete` and `list`.

use std::path::Path;

use fridrive_store::{Error, Fake, Listed, LocalDisk, Pack, PackName, Store};
use fridrive_vault::Vault;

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

/// Asserts `store` is there and takes writes. Its disk is the temporary
/// folder's, which may be too full for a pack wherever the tests run.
fn takes_writes(store: &LocalDisk) {
    if let Err(e) = store.usable() {
        let e = e.to_string();
        assert!(e.contains("is full"), "{e}");
    }
}

/// Writes `content` as a new File's Version and gives out its first pack,
/// closed.
fn pack_of(vault: &mut Vault, content: &[u8]) -> Pack {
    let key = vault.new_file_key().unwrap();
    let version = vault.write(&key, content).unwrap();
    vault.close().unwrap();
    vault.pack(vault.packs(&version).unwrap()[0]).unwrap()
}

/// Two closed packs as the Vault gives them out: a small one and the first
/// pack of a large Version.
fn packs(dir: &Path) -> (Pack, Pack) {
    let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
    let small = pack_of(&mut vault, &b"small".repeat(1000));
    let large = pack_of(&mut vault, &noise(20_000_000, 5));
    (small, large)
}

/// Two different packs under the same name, as two copies of one Vault
/// would make them.
fn twins() -> (Pack, Pack, [tempfile::TempDir; 2]) {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    drop(Vault::open(a.path(), &LIBRARY_KEY).unwrap());
    std::fs::create_dir(b.path().join("packs")).unwrap();
    std::fs::copy(a.path().join("index.sqlite"), b.path().join("index.sqlite")).unwrap();
    let one = pack_of(&mut Vault::open(a.path(), &LIBRARY_KEY).unwrap(), b"one");
    let two = pack_of(&mut Vault::open(b.path(), &LIBRARY_KEY).unwrap(), b"two");
    assert_eq!(one.name(), two.name());
    assert_ne!(one.bytes(), two.bytes());
    (one, two, [a, b])
}

fn sorted(mut names: Vec<PackName>) -> Vec<PackName> {
    names.sort();
    names
}

/// The names of the packs `store` lists, sorted.
fn names(store: &dyn Store) -> Vec<PackName> {
    sorted(store.list().unwrap().into_iter().map(|l| l.name).collect())
}

fn behaves_as_a_store(store: &dyn Store) {
    let vault = tempfile::tempdir().unwrap();
    let (small, large) = packs(vault.path());
    let (small_name, large_name) = (PackName::of(&small).unwrap(), PackName::of(&large).unwrap());

    assert_eq!(names(store), vec![]);
    assert_eq!(store.get(&small_name).unwrap(), None);

    store.put(&small).unwrap();
    store.put(&large).unwrap();
    assert_eq!(
        store.get(&small_name).unwrap().as_deref(),
        Some(small.bytes())
    );
    assert_eq!(
        store.get(&large_name).unwrap().as_deref(),
        Some(large.bytes())
    );
    // Each with its length, so a pack cut short is found without reading.
    let mut listed = store.list().unwrap();
    listed.sort();
    let mut expected = vec![
        Listed {
            name: small_name.clone(),
            len: small.bytes().len() as u64,
        },
        Listed {
            name: large_name.clone(),
            len: large.bytes().len() as u64,
        },
    ];
    expected.sort();
    assert_eq!(listed, expected);

    // The same pack again changes nothing; a different one is refused.
    store.put(&small).unwrap();
    let (one, two, _dirs) = twins();
    store.put(&one).unwrap();
    let one_name = PackName::of(&one).unwrap();
    assert!(matches!(store.put(&two), Err(Error::Differs(name)) if name == one_name));
    assert_eq!(store.get(&one_name).unwrap().as_deref(), Some(one.bytes()));

    store.delete(&small_name).unwrap();
    store.delete(&small_name).unwrap();
    store.delete(&one_name).unwrap();
    assert_eq!(store.get(&small_name).unwrap(), None);
    assert_eq!(names(store), vec![large_name]);
}

#[test]
fn the_fake_store_behaves_as_a_store() {
    behaves_as_a_store(&Fake::default());
}

#[test]
fn a_local_disk_store_behaves_as_a_store() {
    let disk = tempfile::tempdir().unwrap();
    behaves_as_a_store(&LocalDisk::create(disk.path().to_owned(), ID).unwrap());
}

/// While a Store is out, every call fails: it is never taken for a Store
/// that holds nothing, which would make its Copies look lost. Once back,
/// it holds what it held and takes more.
fn rides_out_an_outage(store: &dyn Store, unplug: &dyn Fn(), plug: &dyn Fn()) {
    let vault = tempfile::tempdir().unwrap();
    let (small, large) = packs(vault.path());
    let (small_name, large_name) = (PackName::of(&small).unwrap(), PackName::of(&large).unwrap());
    store.put(&small).unwrap();

    unplug();
    assert!(store.list().is_err());
    assert!(store.get(&small_name).is_err());
    assert!(store.put(&large).is_err());
    assert!(store.delete(&small_name).is_err());

    plug();
    assert_eq!(names(store), vec![small_name.clone()]);
    assert_eq!(store.get(&large_name).unwrap(), None);
    store.put(&large).unwrap();
    assert_eq!(names(store), sorted(vec![small_name, large_name]));
}

#[test]
fn the_fake_store_rides_out_an_outage() {
    let store = Fake::default();
    rides_out_an_outage(&store, &|| store.unplug(), &|| store.plug());
}

/// A local-disk Store in a temporary folder, and where its disk goes when
/// it is out.
fn disk() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let mount = tempfile::tempdir().unwrap();
    let (root, away) = (mount.path().join("disk"), mount.path().join("away"));
    std::fs::create_dir(&root).unwrap();
    (mount, root, away)
}

#[test]
fn a_local_disk_store_rides_out_being_unplugged() {
    let (_mount, root, away) = disk();
    let store = LocalDisk::create(root.clone(), ID).unwrap();
    // Its mountpoint is left as an empty folder.
    let unplug = || {
        std::fs::rename(&root, &away).unwrap();
        std::fs::create_dir(&root).unwrap();
    };
    let plug = || {
        std::fs::remove_dir(&root).unwrap();
        std::fs::rename(&away, &root).unwrap();
    };
    rides_out_an_outage(&store, &unplug, &plug);
}

#[test]
fn a_local_disk_store_rides_out_being_unmounted() {
    let (_mount, root, away) = disk();
    let store = LocalDisk::create(root.clone(), ID).unwrap();
    // Its mountpoint is gone too.
    let unmount = || std::fs::rename(&root, &away).unwrap();
    let mount = || std::fs::rename(&away, &root).unwrap();
    rides_out_an_outage(&store, &unmount, &mount);
    assert!(!away.exists());
}

#[test]
fn a_local_disk_store_holds_its_marker_and_pack_files() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, large) = packs(vault.path());
    store.put(&small).unwrap();
    store.put(&large).unwrap();

    let mut files: Vec<String> = std::fs::read_dir(disk.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let mut expected = vec![
        "fridrive-store".to_owned(),
        format!("{}.pack", small.name()),
        format!("{}.pack", large.name()),
    ];
    expected.sort();
    assert_eq!(files, expected);
    let on_disk = std::fs::read(disk.path().join(format!("{}.pack", small.name()))).unwrap();
    assert_eq!(on_disk, small.bytes());

    // What a put cut short leaves is not a pack, nor is anything else.
    std::fs::write(disk.path().join("x.1-2.partial"), b"half").unwrap();
    std::fs::write(disk.path().join("notes.txt"), b"someone else's").unwrap();
    assert_eq!(store.list().unwrap().len(), 2);
}

#[test]
fn an_unplugged_disk_is_never_taken_for_the_store() {
    let mount = tempfile::tempdir().unwrap();
    let root = mount.path().join("FriDrive");
    std::fs::create_dir(&root).unwrap();
    let created = LocalDisk::create(root.clone(), ID).unwrap();
    created.reach().unwrap();
    takes_writes(&created);
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    let name = PackName::of(&small).unwrap();

    // Unplugged: the folder is gone, or its mountpoint is left empty.
    std::fs::remove_dir_all(&root).unwrap();
    let store = LocalDisk::open(root.clone(), ID);
    let err = store.put(&small).unwrap_err().to_string();
    assert!(err.contains("is its disk connected"), "{err}");
    assert!(!root.exists(), "the folder is never created");
    let err = store.reach().unwrap_err().to_string();
    assert!(err.contains("is its disk connected"), "{err}");
    std::fs::create_dir(&root).unwrap();
    for failed in [
        store.reach().err(),
        store.usable().err(),
        store.put(&small).err(),
        store.get(&name).err(),
        store.list().err(),
        store.delete(&name).err(),
    ] {
        let err = failed
            .expect("an empty folder is not the Store")
            .to_string();
        assert!(err.contains("is its disk connected"), "{err}");
    }
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn a_disk_that_takes_no_writes_is_not_usable_though_it_is_there() {
    use std::os::unix::fs::PermissionsExt;
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    takes_writes(&store);

    // As a disk remounted read-only: the marker reads, nothing is written.
    let read_only = std::fs::Permissions::from_mode(0o555);
    std::fs::set_permissions(disk.path(), read_only).unwrap();
    let writable = std::fs::Permissions::from_mode(0o755);
    if std::fs::write(disk.path().join("probe"), b"").is_ok() {
        std::fs::set_permissions(disk.path(), writable).unwrap();
        eprintln!("skipped: this user can write to a read-only folder");
        return;
    }
    store.reach().unwrap();
    let err = store.usable().unwrap_err().to_string();
    assert!(err.contains("takes no writes"), "{err}");

    // Writes work again: it is usable again.
    std::fs::set_permissions(disk.path(), writable).unwrap();
    takes_writes(&store);
}

#[test]
fn another_stores_folder_is_refused() {
    let disk = tempfile::tempdir().unwrap();
    LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let err = LocalDisk::create(disk.path().to_owned(), "another")
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("another Store"), "{err}");
    let err = LocalDisk::open(disk.path().to_owned(), "another")
        .list()
        .unwrap_err()
        .to_string();
    assert!(err.contains("another Store"), "{err}");
}

#[test]
fn a_damaged_pack_is_told_apart_by_its_hash_and_put_again() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    let name = PackName::of(&small).unwrap();
    store.put(&small).unwrap();
    let file = disk.path().join(format!("{name}.pack"));
    let mut damaged = small.bytes().to_vec();
    damaged.truncate(damaged.len() / 2);
    std::fs::write(&file, &damaged).unwrap();

    assert!(matches!(store.put(&small), Err(Error::Differs(_))));
    let held = store.get(&name).unwrap().unwrap();
    assert_ne!(*blake3::hash(&held).as_bytes(), small.hash());
    store.delete(&name).unwrap();
    store.put(&small).unwrap();
    assert_eq!(store.get(&name).unwrap().as_deref(), Some(small.bytes()));
}

#[test]
fn puts_of_one_pack_at_once_leave_it_whole() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (_, large) = packs(vault.path());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| store.put(&large).unwrap());
        }
    });
    let name = PackName::of(&large).unwrap();
    assert_eq!(store.get(&name).unwrap().as_deref(), Some(large.bytes()));
    assert_eq!(names(&store), vec![name]);
}

#[test]
fn a_file_too_large_for_a_pack_is_refused() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let file = std::fs::File::create(disk.path().join("huge.pack")).unwrap();
    file.set_len(fridrive_store::PACK_LIMIT + 1).unwrap();
    assert!(store.get(&PackName::new("huge").unwrap()).is_err());
}

#[test]
fn pack_names_are_safe_file_names() {
    for bad in [
        "",
        ".",
        "..",
        "a/b",
        "a.pack",
        ".hidden",
        "é",
        &"x".repeat(101),
    ] {
        assert!(PackName::new(bad).is_err(), "{bad:?}");
    }
    for good in ["1", "00000001", "device-1_pack-2", &"x".repeat(100)] {
        assert_eq!(PackName::new(good).unwrap().as_str(), good);
    }
}

#[test]
fn a_local_disk_store_needs_an_absolute_path_to_a_folder() {
    assert!(LocalDisk::create("relative/folder".into(), ID).is_err());
    let disk = tempfile::tempdir().unwrap();
    assert!(LocalDisk::create(disk.path().join("missing"), ID).is_err());
}
