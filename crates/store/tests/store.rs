//! Every Store behaves the same through `put`, `get`, `delete` and `list`.

use std::path::Path;

use fridrive_store::{Fake, LocalDisk, Pack, PackName, Store};
use fridrive_vault::Vault;

const LIBRARY_KEY: [u8; 32] = [9; 32];

/// Packs as the Vault gives them out: the first one, then the same pack
/// grown by a second Version, and the first pack of a large Version.
fn packs(dir: &Path) -> (Pack, Pack, Pack) {
    let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
    let write = |vault: &mut Vault, content: Vec<u8>| {
        let key = vault.new_file_key().unwrap();
        vault.write(&key, content.as_slice()).unwrap()
    };
    let first = write(&mut vault, b"first".repeat(1000));
    let n = vault.packs(&first).unwrap()[0];
    let small = vault.pack(n).unwrap();
    write(&mut vault, b"second".repeat(1000));
    let grown = vault.pack(n).unwrap();
    assert!(grown.bytes().len() > small.bytes().len());
    let large = write(&mut vault, noise(20_000_000));
    let other = vault.pack(vault.packs(&large).unwrap()[0]).unwrap();
    (small, grown, other)
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 88172645463325252u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn name(s: &str) -> PackName {
    PackName::new(s).unwrap()
}

fn sorted(mut names: Vec<PackName>) -> Vec<PackName> {
    names.sort();
    names
}

fn behaves_as_a_store(store: &dyn Store) {
    let vault = tempfile::tempdir().unwrap();
    let (small, grown, other) = packs(vault.path());

    assert_eq!(store.list().unwrap(), vec![]);
    assert_eq!(store.get(&name("a")).unwrap(), None);

    store.put(&name("a"), &small).unwrap();
    store.put(&name("b"), &other).unwrap();
    assert_eq!(
        store.get(&name("a")).unwrap().as_deref(),
        Some(small.bytes())
    );
    assert_eq!(
        store.get(&name("b")).unwrap().as_deref(),
        Some(other.bytes())
    );
    assert_eq!(sorted(store.list().unwrap()), vec![name("a"), name("b")]);

    // A pack grows in the Vault; putting it again replaces it.
    store.put(&name("a"), &grown).unwrap();
    assert_eq!(
        store.get(&name("a")).unwrap().as_deref(),
        Some(grown.bytes())
    );
    assert_eq!(store.list().unwrap().len(), 2);

    store.delete(&name("a")).unwrap();
    store.delete(&name("a")).unwrap();
    assert_eq!(store.get(&name("a")).unwrap(), None);
    assert_eq!(store.list().unwrap(), vec![name("b")]);
}

#[test]
fn the_fake_store_behaves_as_a_store() {
    behaves_as_a_store(&Fake::default());
}

#[test]
fn a_local_disk_store_behaves_as_a_store() {
    let disk = tempfile::tempdir().unwrap();
    behaves_as_a_store(&LocalDisk::new(disk.path().to_owned()).unwrap());
}

#[test]
fn a_local_disk_store_holds_only_its_pack_files() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::new(disk.path().to_owned()).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _, other) = packs(vault.path());
    store.put(&name("one"), &small).unwrap();
    store.put(&name("two"), &other).unwrap();

    let mut files: Vec<String> = std::fs::read_dir(disk.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["one.pack", "two.pack"]);
    assert_eq!(
        std::fs::read(disk.path().join("one.pack")).unwrap(),
        small.bytes()
    );

    // What a put cut short by a crash leaves is not a pack.
    std::fs::write(disk.path().join("three.partial"), b"half").unwrap();
    std::fs::write(disk.path().join("notes.txt"), b"someone else's").unwrap();
    assert_eq!(
        sorted(store.list().unwrap()),
        vec![name("one"), name("two")]
    );
}

#[test]
fn an_unplugged_local_disk_fails_and_is_never_created() {
    let mount = tempfile::tempdir().unwrap();
    let root = mount.path().join("FriDrive");
    let store = LocalDisk::new(root.clone()).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _, _) = packs(vault.path());

    let err = store.put(&name("a"), &small).unwrap_err().to_string();
    assert!(err.contains("is its disk connected"), "{err}");
    assert!(store.get(&name("a")).is_err());
    assert!(store.list().is_err());
    assert!(store.delete(&name("a")).is_err());
    assert!(!root.exists());
}

#[test]
fn a_file_too_large_for_a_pack_is_refused() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::new(disk.path().to_owned()).unwrap();
    let file = std::fs::File::create(disk.path().join("huge.pack")).unwrap();
    file.set_len(fridrive_store::PACK_LIMIT + 1).unwrap();
    assert!(store.get(&name("huge")).is_err());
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
fn a_local_disk_store_needs_an_absolute_path() {
    assert!(LocalDisk::new("relative/folder".into()).is_err());
}
