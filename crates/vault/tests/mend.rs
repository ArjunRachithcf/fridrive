//! A pack damaged in the Vault (#201): found as it is read, given out,
//! checked or forgotten, mended from a whole copy a Store holds, and never
//! taken as holding a chunk a new write stores.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;

use fridrive_vault::{PackMap, Vault, Version};

const LIBRARY_KEY: [u8; 32] = [7; 32];
const MIB: usize = 1024 * 1024;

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

fn read(vault: &Vault, version: &Version) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    vault
        .read(version, &mut out)
        .map(|()| out)
        .map_err(|e| e.to_string())
}

/// An id for `version`, the same for the same contents.
fn id_of(version: &Version) -> [u8; 16] {
    let mut hasher = std::hash::DefaultHasher::new();
    format!("{version:?}").hash(&mut hasher);
    let h = hasher.finish().to_le_bytes();
    [h, h].concat().try_into().unwrap()
}

/// Writes `content` under `key`, recorded and settled as the Catalog would.
fn written(vault: &mut Vault, key: &fridrive_vault::FileKey, content: &[u8]) -> Version {
    let version = vault.write(key, content).unwrap();
    vault.recorded(id_of(&version), &version).unwrap();
    vault.settle(&version);
    version
}

fn pack_path(dir: &Path, n: u32) -> std::path::PathBuf {
    dir.join("packs").join(format!("{n:08}.pack"))
}

fn damage(dir: &Path, n: u32, offset: usize) {
    let path = pack_path(dir, n);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[offset] ^= 0xff;
    std::fs::write(&path, &bytes).unwrap();
}

/// Reads `version` from `store` through `map`, as a Device that never
/// held this Vault would.
fn read_from(store: &HashMap<String, Vec<u8>>, map: &PackMap, version: &Version) -> Vec<u8> {
    let mut out = Vec::new();
    fridrive_vault::read_packed(
        &LIBRARY_KEY,
        version,
        std::slice::from_ref(map),
        |name| Ok(store.get(name).cloned()),
        &mut out,
    )
    .unwrap();
    out
}

/// A small Version and a larger one in one closed pack, given out to a
/// Store: the Versions, the pack's number and the Store's copy of it.
fn given_pack(vault: &mut Vault) -> (Version, Version, u32, Vec<u8>) {
    let key = vault.new_file_key().unwrap();
    let x = written(vault, &key, &noise(150_000, 1));
    let y = written(vault, &key, &noise(3 * MIB, 2));
    vault.close().unwrap();
    let [n] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(vault.packs(&y).unwrap(), vec![n]);
    let whole = vault.pack(n).unwrap().bytes().to_vec();
    (x, y, n, whole)
}

#[test]
fn a_pack_damaged_since_it_was_given_out_is_found_as_it_is_read_and_mended() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x, y, n, whole) = given_pack(&mut vault);
    assert!(vault.damaged().unwrap().is_empty());

    // X's chunks come first in the pack.
    damage(dir.path(), n, 10);
    assert!(read(&vault, &x).is_err());
    let [found] = &vault.damaged().unwrap()[..] else {
        panic!("one pack found damaged")
    };
    assert_eq!(found.pack, n);
    assert_eq!(found.given, vault.given_hash(n).unwrap());
    assert!(found.given.is_some());
    assert_eq!(found.lost, None);

    // Only the bytes first given out mend it.
    let mut other = whole.clone();
    other[20] ^= 0xff;
    assert!(vault.mend(n, &other).is_err());
    assert!(vault.mend(n, &whole[..whole.len() - 1]).is_err());
    assert!(read(&vault, &x).is_err());

    assert_eq!(vault.mend(n, &whole).unwrap(), Vec::<[u8; 16]>::new());
    assert_eq!(read(&vault, &x).unwrap(), noise(150_000, 1));
    assert_eq!(read(&vault, &y).unwrap(), noise(3 * MIB, 2));
    assert_eq!(vault.pack(n).unwrap().bytes(), &whole[..]);
    assert!(vault.damaged().unwrap().is_empty());
    let left: Vec<_> = std::fs::read_dir(dir.path().join("packs"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 1, "nothing left beside the pack: {left:?}");
}

#[test]
fn a_pack_found_damaged_as_it_is_given_out_stays_found_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let n = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let (_, _, n, _) = given_pack(&mut vault);
        damage(dir.path(), n, 10);
        assert!(vault.pack(n).is_err());
        n
    };
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let found = vault.damaged().unwrap();
    assert_eq!(found.iter().map(|d| d.pack).collect::<Vec<_>>(), [n]);

    vault.unmended(n, 3).unwrap();
    assert_eq!(vault.damaged().unwrap()[0].lost, Some(3));
}

#[test]
fn a_mend_cut_off_by_a_crash_leaves_the_damaged_pack_to_mend_again() {
    let dir = tempfile::tempdir().unwrap();
    let (x, n, whole) = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let (x, _, n, whole) = given_pack(&mut vault);
        damage(dir.path(), n, 10);
        assert!(vault.pack(n).is_err());
        (x, n, whole)
    };
    // Killed while the whole bytes were written beside the pack.
    let mending = dir.path().join("packs").join(format!("{n:08}.mending"));
    std::fs::write(&mending, &whole[..1000]).unwrap();

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert!(!mending.exists());
    assert!(read(&vault, &x).is_err());
    vault.mend(n, &whole).unwrap();
    assert_eq!(read(&vault, &x).unwrap(), noise(150_000, 1));
}

#[test]
fn a_new_write_stores_afresh_a_chunk_held_in_a_damaged_pack() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(150_000, 3);
    let x = written(&mut vault, &key, &content);
    vault.close().unwrap();
    let [n] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    let store: HashMap<String, Vec<u8>> = {
        let pack = vault.pack(n).unwrap();
        HashMap::from([(pack.name().to_owned(), pack.bytes().to_vec())])
    };
    let map = vault.map().unwrap();
    damage(dir.path(), n, 10);
    assert!(read(&vault, &x).is_err());
    let writes = vault.writes();

    // Saved again, as a File edited back, or one with the same start: the
    // chunk is stored again, not taken as held.
    let again = written(&mut vault, &key, &content);
    assert_eq!(read(&vault, &again).unwrap(), content);
    assert_eq!(read(&vault, &x).unwrap(), content);
    assert_ne!(vault.packs(&again).unwrap(), vec![n]);
    assert!(vault.places(&again).unwrap()[0].contains(&n));
    assert_ne!(vault.writes(), writes, "where its chunks are changed");
    // The pack a Store holds still reads through the map, which only grew.
    vault.close().unwrap();
    let later = vault.map().unwrap();
    let mut grown = map.clone();
    grown.extend(later.after(map.len())).unwrap();
    assert_eq!(grown, later);
    assert_eq!(read_from(&store, &later, &x), content);
}

#[test]
fn versions_let_go_that_only_a_damaged_pack_kept_go_once_it_is_mended() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x, y, n, whole) = given_pack(&mut vault);
    damage(dir.path(), n, 10);

    // Y is let go, X kept: the pack is mostly Y's, but damaged.
    let let_go = [(id_of(&y), y.clone())];
    let forget = |vault: &mut Vault| {
        let mut plan = vault.forgetting(&let_go, false).unwrap();
        plan.keep(&x).unwrap();
        vault.forget(plan, &[]).unwrap()
    };
    let forgot = forget(&mut vault);
    assert_eq!(forgot.damaged, vec![n]);
    assert_eq!(forgot.freed, 0);
    assert_eq!(
        vault
            .damaged()
            .unwrap()
            .iter()
            .map(|d| d.pack)
            .collect::<Vec<_>>(),
        [n]
    );

    let relist = vault.mend(n, &whole).unwrap();
    assert_eq!(relist, vec![id_of(&y)]);
    vault.relisted(&relist).unwrap();
    let forgot = forget(&mut vault);
    assert!(forgot.damaged.is_empty());
    assert!(forgot.freed > MIB as u64, "{forgot:?}");
    assert_eq!(read(&vault, &x).unwrap(), noise(150_000, 1));
    // Listed again and forgotten, it is given no more.
    assert!(vault.mend(n, &whole).is_err());
}
