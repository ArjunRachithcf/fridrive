//! The Vault forgetting Versions it no longer holds (ADR 0017, ADR 0025):
//! space comes back, every Version still held reads whole, and the packs
//! Stores already hold still read through the map.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fridrive_vault::{FileKey, ForgetCrash, Forgot, PackMap, Vault, Version};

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

fn packs(dir: &Path) -> Vec<PathBuf> {
    let mut packs: Vec<_> = std::fs::read_dir(dir.join("packs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    packs.sort();
    packs
}

fn pack_bytes(dir: &Path) -> u64 {
    packs(dir).iter().map(|p| p.metadata().unwrap().len()).sum()
}

fn read(vault: &Vault, version: &Version) -> Vec<u8> {
    let mut out = Vec::new();
    vault.read(version, &mut out).unwrap();
    out
}

/// A Store: every closed pack the Vault gives out now, by name.
fn store_of(vault: &Vault, numbers: impl IntoIterator<Item = u32>) -> HashMap<String, Vec<u8>> {
    (numbers.into_iter())
        .map(|n| {
            let pack = vault.pack(n).unwrap();
            (pack.name().to_owned(), pack.bytes().to_vec())
        })
        .collect()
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

fn is_prefix(first: &PackMap, later: &PackMap) -> bool {
    let mut grown = first.clone();
    grown.extend(later.after(first.len())).unwrap();
    grown == *later
}

/// Writes `content` as a new File's Version and settles it, as once the
/// Catalog recorded it.
fn written(vault: &mut Vault, content: &[u8]) -> Version {
    let key = vault.new_file_key().unwrap();
    let version = vault.write(&key, content).unwrap();
    settled(vault, &version);
    version
}

/// Settles `version`, just written, as once the Catalog recorded it as the
/// Version `id_of(version)`.
fn settled(vault: &mut Vault, version: &Version) {
    settled_as(vault, id_of(version), version);
}

/// Settles `version`, just written, as once the Catalog recorded it as the
/// Version `id`.
fn settled_as(vault: &mut Vault, id: [u8; 16], version: &Version) {
    vault.recorded(id, version).unwrap();
    vault.settle(version);
}

/// An id for `version`, the same for the same contents: as many tests
/// let go of each Version once.
fn id_of(version: &Version) -> [u8; 16] {
    let mut hasher = std::hash::DefaultHasher::new();
    format!("{version:?}").hash(&mut hasher);
    let h = hasher.finish().to_le_bytes();
    [h, h].concat().try_into().unwrap()
}

/// Forgets `let_go`, keeping `keep` and `busy`.
fn forget(
    vault: &mut Vault,
    let_go: &[Version],
    keep: &[Version],
    busy: &[Version],
) -> fridrive_vault::Result<Forgot> {
    let let_go: Vec<_> = let_go.iter().map(|v| (id_of(v), v.clone())).collect();
    forget_as(vault, &let_go, keep, busy)
}

/// Forgets `let_go`, each Version with the id given, keeping `keep` and
/// `busy`.
fn forget_as(
    vault: &mut Vault,
    let_go: &[([u8; 16], Version)],
    keep: &[Version],
    busy: &[Version],
) -> fridrive_vault::Result<Forgot> {
    let mut plan = vault.forgetting(let_go, false)?;
    for version in keep {
        plan.keep(version)?;
    }
    vault.forget(plan, busy)
}

#[test]
fn forgetting_a_version_gives_its_packs_back_and_every_kept_version_reads_whole() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let big = noise(20 * MIB, 1);
    let a = written(&mut vault, &big);
    let b = written(&mut vault, &noise(200_000, 2));
    let c = written(&mut vault, &noise(300_000, 3));
    vault.close().unwrap();
    let every: Vec<u32> = [&a, &b, &c]
        .iter()
        .flat_map(|v| vault.packs(v).unwrap())
        .collect();
    // A Store that took every pack, and the map it was given.
    let store = store_of(&vault, every.clone());
    let given = vault.map().unwrap();
    let before = pack_bytes(dir.path());

    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&a),
        &[b.clone(), c.clone()],
        &[],
    )
    .unwrap();
    assert!(!forgot.waiting);
    assert!(forgot.freed >= big.len() as u64, "freed {}", forgot.freed);
    assert!(before - pack_bytes(dir.path()) >= big.len() as u64);
    assert!(vault.read(&a, Vec::new()).is_err(), "A is forgotten");
    assert_eq!(read(&vault, &b), noise(200_000, 2));
    assert_eq!(read(&vault, &c), noise(300_000, 3));

    // The map only grew: the Store's packs still read through it, A's too.
    let map = vault.map().unwrap();
    assert!(is_prefix(&given, &map));
    assert_eq!(read_from(&store, &map, &a), big);
    assert_eq!(read_from(&store, &map, &b), noise(200_000, 2));
    // What a Store holding A's packs is checked against still answers.
    for n in vault.packs(&b).unwrap() {
        assert!(every.contains(&n), "B's pack was not rewritten");
    }
    for places in vault.places(&a).unwrap() {
        assert!(!places.is_empty());
        for n in places {
            assert!(vault.forgotten(n).unwrap());
            assert!(vault.pack_len(n).is_ok());
            assert!(vault.pack(n).is_err(), "pack {n} is no longer held");
        }
    }

    drop(vault);
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(vault.map().unwrap(), map);
    assert_eq!(read(&vault, &b), noise(200_000, 2));
    assert_eq!(read(&vault, &c), noise(300_000, 3));
}

#[test]
fn a_pack_mostly_unused_is_rewritten_and_the_old_one_still_reads_from_a_store() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let small = noise(150_000, 4);
    let x = written(&mut vault, &small);
    let y = written(&mut vault, &noise(3 * MIB, 5));
    vault.close().unwrap();
    let [old] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(vault.packs(&y).unwrap(), vec![old], "X and Y share a pack");
    let old_store = store_of(&vault, [old]);
    let given = vault.map().unwrap();

    forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    let [new] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert!(new > old, "a new pack, under the next number");
    assert!(pack_bytes(dir.path()) < 400_000);
    assert_eq!(read(&vault, &x), small);
    assert!(vault.pack(old).is_err());
    assert!(vault.forgotten(old).unwrap());
    assert!(!vault.forgotten(new).unwrap());
    // Both places count: a Store holding either has X.
    for places in vault.places(&x).unwrap() {
        assert_eq!(places, vec![old, new]);
    }
    let map = vault.map().unwrap();
    assert!(is_prefix(&given, &map));
    assert_eq!(read_from(&old_store, &map, &x), small);
    let new_store = store_of(&vault, [new]);
    assert_eq!(read_from(&new_store, &map, &x), small);

    // A later write that does not fit the room left joins no rewritten
    // pack, and the next one starts after it.
    let z = written(&mut vault, &noise(100_000, 6));
    let [n] = vault.packs(&z).unwrap()[..] else {
        panic!("one pack")
    };
    assert!(n > new);
    assert_eq!(
        vault.pack(new).unwrap().bytes(),
        new_store.values().next().unwrap()
    );
    drop(vault);
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(read(&vault, &x), small);
    assert_eq!(read(&vault, &z), noise(100_000, 6));
}

/// Flips the byte at `offset` of pack `n` on this disk.
fn damage(dir: &Path, n: u32, offset: u64) {
    let path = dir.join("packs").join(format!("{n:08}.pack"));
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[offset as usize] ^= 0xff;
    std::fs::write(&path, &bytes).unwrap();
}

#[test]
fn a_pack_damaged_since_it_was_given_out_is_never_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let small = noise(150_000, 4);
    let x = written(&mut vault, &small);
    let y = written(&mut vault, &noise(3 * MIB, 5));
    vault.close().unwrap();
    let [old] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(vault.packs(&y).unwrap(), vec![old], "X and Y share a pack");
    let store = store_of(&vault, [old]);
    let given = vault.given_hash(old).unwrap();
    // X's chunks come first in the pack.
    damage(dir.path(), old, 10);
    assert!(vault.pack(old).is_err(), "damage is never given out");

    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert_eq!(forgot.damaged, vec![old]);
    assert_eq!(forgot.freed, 0);
    // Left as it is: still refused, still checked against its first hash,
    // and the Store's copy still reads X whole.
    assert_eq!(vault.packs(&x).unwrap(), vec![old]);
    assert!(!vault.forgotten(old).unwrap());
    let err = vault.pack(old).unwrap_err().to_string();
    assert!(err.contains("changed since"), "{err}");
    assert_eq!(vault.given_hash(old).unwrap(), given);
    assert_eq!(read_from(&store, &vault.map().unwrap(), &x), small);
    assert_eq!(packs(dir.path()).len(), 1, "no new pack was made");
}

/// Writes a small Version X and a large Y, sharing one pack, closes it and
/// gives it out. Returns them, with the pack's number.
fn sharing_a_given_pack(vault: &mut Vault, seed: u64) -> (Version, Version, u32) {
    let x = written(vault, &noise(150_000, seed));
    let y = written(vault, &noise(3 * MIB, seed + 1));
    vault.close().unwrap();
    let [n] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(vault.packs(&y).unwrap(), vec![n], "X and Y share a pack");
    vault.pack(n).unwrap();
    (x, y, n)
}

/// Forgets Y keeping X, with their pack unreadable as `spoil` leaves it:
/// the pack is left as it is, named damaged, and nothing fails.
fn a_pack_that_cannot_be_read_whole_is_left_as_it_is(spoil: fn(&Path)) {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x, y, old) = sharing_a_given_pack(&mut vault, 4);
    spoil(&dir.path().join("packs").join(format!("{old:08}.pack")));

    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert_eq!(forgot.damaged, vec![old]);
    assert_eq!(forgot.freed, 0);
    assert_eq!(vault.packs(&x).unwrap(), vec![old]);
    assert!(!vault.forgotten(old).unwrap());
}

#[test]
fn a_pack_cut_short_is_never_rewritten() {
    a_pack_that_cannot_be_read_whole_is_left_as_it_is(|path| {
        let len = std::fs::metadata(path).unwrap().len();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(len / 2)
            .unwrap();
    });
}

#[test]
fn a_pack_whose_file_is_gone_is_never_rewritten() {
    a_pack_that_cannot_be_read_whole_is_left_as_it_is(|path| {
        std::fs::remove_file(path).unwrap();
    });
}

#[test]
fn a_damaged_pack_keeps_no_whole_pack_from_being_rewritten_in_the_same_forget() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x1, y1, bad) = sharing_a_given_pack(&mut vault, 10);
    let (x2, y2, good) = sharing_a_given_pack(&mut vault, 20);
    assert_ne!(bad, good);
    damage(dir.path(), bad, 10);

    let forgot = forget(&mut vault, &[y1, y2], &[x1.clone(), x2.clone()], &[]).unwrap();
    assert_eq!(forgot.damaged, vec![bad]);
    assert!(forgot.freed > 2_000_000, "freed {}", forgot.freed);
    assert_eq!(vault.packs(&x1).unwrap(), vec![bad]);
    let [new] = vault.packs(&x2).unwrap()[..] else {
        panic!("one pack")
    };
    assert!(new > good, "the whole pack was rewritten");
    assert!(vault.forgotten(good).unwrap());
    assert_eq!(read(&vault, &x2), noise(150_000, 20));
    assert!(vault.pack(new).is_ok());
}

#[test]
fn a_pack_from_before_the_vault_kept_hashes_is_never_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let (x, y, old) = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        sharing_a_given_pack(&mut vault, 4)
    };
    // As if hashes were first kept after this pack was given out.
    alter_index(
        dir.path(),
        &format!("UPDATE hashed_from SET pack = {};", old + 1),
    );

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert_eq!(forgot.unchecked, vec![old]);
    assert!(forgot.damaged.is_empty());
    assert_eq!(forgot.freed, 0);
    assert_eq!(vault.packs(&x).unwrap(), vec![old]);
    assert_eq!(read(&vault, &x), noise(150_000, 4));
}

#[test]
fn a_pack_not_given_out_yet_is_rewritten_once_its_kept_chunks_decrypt() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(150_000, 4));
    let y = written(&mut vault, &noise(3 * MIB, 5));
    let z = written(&mut vault, &noise(100_000, 6));
    vault.close().unwrap();
    let [old] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(
        vault.packs(&z).unwrap(),
        vec![old],
        "X, Y and Z share a pack"
    );
    assert_eq!(vault.given_hash(old).unwrap(), None, "never given out");

    // Each let go once, as the Mover does, the others named as kept.
    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&y),
        &[x.clone(), z.clone()],
        &[],
    )
    .unwrap();
    assert!(forgot.freed > 2_000_000, "freed {}", forgot.freed);
    assert!(forgot.damaged.is_empty());
    assert!(vault.forgotten(old).unwrap());
    let [new] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(read(&vault, &x), noise(150_000, 4));
    assert_eq!(read(&vault, &z), noise(100_000, 6));
    // Its hash was kept from the bytes copied, all of them checked.
    assert!(vault.given_hash(new).unwrap().is_some());

    assert!(pack_bytes(dir.path()) < 300_000);
    assert_eq!(read(&vault, &x), noise(150_000, 4));
}

#[test]
fn chunks_of_a_version_let_go_earlier_keep_no_pack_not_given_out_from_being_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(150_000, 4));
    let y = written(&mut vault, &noise(3 * MIB, 5));
    let z = written(&mut vault, &noise(100_000, 6));
    vault.close().unwrap();

    // Z let go first: too little of the pack to rewrite it, so its chunks
    // stay, and no Version named later holds them.
    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&z),
        &[x.clone(), y.clone()],
        &[],
    )
    .unwrap();
    assert_eq!(forgot.freed, 0);
    // Then Y: Z's chunks have no File key in hand, but no Version but
    // those let go can need them, so they check nothing a Version needs.
    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert!(forgot.freed > 2_000_000, "freed {}", forgot.freed);
    assert_eq!(read(&vault, &x), noise(150_000, 4));
}

#[test]
fn a_pack_not_given_out_yet_whose_kept_chunk_is_damaged_is_never_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(150_000, 4));
    let y = written(&mut vault, &noise(3 * MIB, 5));
    vault.close().unwrap();
    let [old] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    // X's chunks come first in the pack.
    damage(dir.path(), old, 10);

    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert_eq!(forgot.damaged, vec![old]);
    assert_eq!(forgot.freed, 0);
    assert_eq!(vault.packs(&x).unwrap(), vec![old]);
    assert!(!vault.forgotten(old).unwrap());
    assert_eq!(packs(dir.path()).len(), 1, "no new pack was made");
    assert_eq!(vault.given_hash(old).unwrap(), None);
}

#[test]
fn damage_only_in_chunks_that_go_never_keeps_a_pack_not_given_out_from_being_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(150_000, 4));
    let y = written(&mut vault, &noise(3 * MIB, 5));
    vault.close().unwrap();
    let [old] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    // In Y's chunks, past X's.
    damage(dir.path(), old, 2 * MIB as u64);

    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert!(forgot.damaged.is_empty());
    assert!(forgot.freed > 2_000_000, "freed {}", forgot.freed);
    assert_eq!(read(&vault, &x), noise(150_000, 4));
}

#[test]
fn a_rewritten_pack_damaged_before_it_is_given_out_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(150_000, 4));
    let y = written(&mut vault, &noise(3 * MIB, 5));
    vault.close().unwrap();
    let old = vault.packs(&x).unwrap()[0];
    let hash = vault.pack(old).unwrap().hash();

    forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    let [new] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    assert_ne!(new, old);
    assert_eq!(vault.given_hash(old).unwrap(), Some(hash));
    damage(dir.path(), new, 10);
    let err = vault.pack(new).unwrap_err().to_string();
    assert!(err.contains("changed since"), "{err}");
}

#[test]
fn a_pack_mostly_needed_is_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(100_000, 7));
    let y = written(&mut vault, &noise(3 * MIB, 8));
    vault.close().unwrap();
    let before = vault.packs(&y).unwrap();
    let bytes = pack_bytes(dir.path());

    let forgot = forget(
        &mut vault,
        std::slice::from_ref(&x),
        std::slice::from_ref(&y),
        &[],
    )
    .unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(vault.packs(&y).unwrap(), before);
    assert_eq!(pack_bytes(dir.path()), bytes);
    // Not dropped from the index either: it reads until its pack goes.
    assert_eq!(read(&vault, &x), noise(100_000, 7));
}

#[test]
fn the_pack_being_filled_goes_only_when_nothing_in_it_is_needed() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(100_000, 9));
    let y = written(&mut vault, &noise(2 * MIB, 10));
    let filling = vault.filling().unwrap();

    // Mostly unused, but still being filled: it waits until it closes.
    forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert_eq!(vault.filling(), Some(filling));
    assert_eq!(read(&vault, &x), noise(100_000, 9));

    // Nothing in it needed: it goes, and the next write starts a new pack.
    let map = vault.map().unwrap();
    forget(&mut vault, &[x.clone(), y.clone()], &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
    assert_eq!(vault.filling(), None);
    assert_eq!(vault.map().unwrap(), map, "it was never given out");
    assert!(vault.read(&y, Vec::new()).is_err());
    let z = written(&mut vault, &noise(100_000, 11));
    assert!(vault.packs(&z).unwrap()[0] > filling);
    drop(vault);
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(read(&vault, &z), noise(100_000, 11));
}

#[test]
fn a_version_written_but_not_settled_is_never_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let first = noise(6 * MIB, 12);
    let v1 = vault.write(&key, first.as_slice()).unwrap();
    vault.close().unwrap();

    // Not recorded yet, as between a save and its Catalog write.
    forget(&mut vault, std::slice::from_ref(&v1), &[], &[]).unwrap();
    assert_eq!(read(&vault, &v1), first);
    settled(&mut vault, &v1);

    // A next Version of the same File shares its chunks; written while the
    // first is released, it keeps them.
    let mut second = first.clone();
    second[..100].copy_from_slice(&[0; 100]);
    let v2 = vault.write(&key, second.as_slice()).unwrap();
    forget(&mut vault, std::slice::from_ref(&v1), &[], &[]).unwrap();
    assert_eq!(read(&vault, &v2), second);
    settled(&mut vault, &v2);
    forget(
        &mut vault,
        std::slice::from_ref(&v1),
        std::slice::from_ref(&v2),
        &[],
    )
    .unwrap();
    assert_eq!(read(&vault, &v2), second);

    // Both let go: the chunks they shared go too.
    forget(&mut vault, &[v1, v2], &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
    let again = vault.write(&key, second.as_slice()).unwrap();
    assert_eq!(read(&vault, &again), second);
}

#[test]
fn a_forgotten_version_written_again_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let content = noise(5 * MIB, 13);
    let key = vault.new_file_key().unwrap();
    let v = vault.write(&key, content.as_slice()).unwrap();
    settled(&mut vault, &v);
    vault.close().unwrap();
    let old = vault.packs(&v).unwrap();
    forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());

    // As by `fri get` after a release: stored again, in new packs.
    let again = vault.write(&key, content.as_slice()).unwrap();
    assert_eq!(again, v);
    assert_eq!(read(&vault, &v), content);
    assert!(vault.packs(&v).unwrap().iter().all(|n| !old.contains(n)));
}

#[test]
fn packs_a_busy_version_needs_are_neither_dropped_nor_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(100_000, 14));
    let y = written(&mut vault, &noise(3 * MIB, 15));
    vault.close().unwrap();
    let before = vault.packs(&x).unwrap();

    // A worker is putting X's pack into a Store: it stays as it is.
    forget(
        &mut vault,
        std::slice::from_ref(&y),
        &[],
        std::slice::from_ref(&x),
    )
    .unwrap();
    assert_eq!(vault.packs(&x).unwrap(), before);
    assert!(vault.pack(before[0]).is_ok());
    assert_eq!(read(&vault, &y), noise(3 * MIB, 15));

    // Once put, Y goes.
    forget(
        &mut vault,
        std::slice::from_ref(&y),
        std::slice::from_ref(&x),
        &[],
    )
    .unwrap();
    assert_ne!(vault.packs(&x).unwrap(), before);
    assert_eq!(read(&vault, &x), noise(100_000, 14));
}

#[test]
fn a_version_being_read_keeps_its_chunks_until_the_read_ends() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let content = noise(8 * MIB, 16);
    let v = written(&mut vault, &content);
    vault.close().unwrap();

    // Another Device downloads it a chunk at a time.
    let mut chunks = vault.chunks(&v).unwrap();
    let mut got = chunks.next(&vault).unwrap().unwrap();
    let forgot = forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert!(forgot.waiting, "the read holds it back");
    assert_eq!(forgot.freed, 0);
    while let Some(chunk) = chunks.next(&vault).unwrap() {
        got.extend(chunk);
    }
    assert_eq!(got, content);
    drop(chunks);

    let forgot = forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert!(!forgot.waiting);
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn reads_and_writes_beside_forgetting_never_lose_a_held_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    // Held Versions, each in a pack with Versions that are let go.
    let (mut held, mut let_go) = (Vec::new(), Vec::new());
    for i in 0..6 {
        held.push((
            written(&mut vault, &noise(80_000, 100 + i)),
            noise(80_000, 100 + i),
        ));
        let_go.push(written(&mut vault, &noise(2 * MIB, 200 + i)));
        vault.close().unwrap();
    }
    let vault = Arc::new(Mutex::new(vault));
    let keep: Vec<Version> = held.iter().map(|(v, _)| v.clone()).collect();
    std::thread::scope(|s| {
        // Readers, a chunk at a time, letting the Vault go between chunks.
        for (v, content) in &held {
            let vault = vault.clone();
            s.spawn(move || {
                for _ in 0..5 {
                    let mut chunks = vault.lock().unwrap().chunks(v).unwrap();
                    let mut got = Vec::new();
                    loop {
                        let chunk = chunks.next(&vault.lock().unwrap()).unwrap();
                        let Some(chunk) = chunk else { break };
                        got.extend(chunk);
                        std::thread::yield_now();
                    }
                    assert_eq!(&got, content);
                }
            });
        }
        // A writer saving new Versions, settled only once "recorded".
        let writer = {
            let vault = vault.clone();
            s.spawn(move || {
                let mut saved = Vec::new();
                for i in 0..10 {
                    let content = noise(120_000, 300 + i);
                    let mut locked = vault.lock().unwrap();
                    let key = locked.new_file_key().unwrap();
                    let v = locked.write(&key, content.as_slice()).unwrap();
                    drop(locked);
                    std::thread::yield_now();
                    saved.push((v, content));
                }
                saved
            })
        };
        for _ in 0..20 {
            forget(&mut vault.lock().unwrap(), &let_go, &keep, &[]).unwrap();
            std::thread::yield_now();
        }
        for (v, content) in writer.join().unwrap() {
            assert_eq!(read(&vault.lock().unwrap(), &v), content);
        }
    });
    let mut vault = Arc::into_inner(vault).unwrap().into_inner().unwrap();
    forget(&mut vault, &let_go, &keep, &[]).unwrap();
    for (v, content) in &held {
        assert_eq!(&read(&vault, v), content);
    }
}

#[test]
fn a_version_altered_in_what_is_kept_forgets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let v = written(&mut vault, &noise(3 * MIB, 17));
    vault.close().unwrap();
    let mut json: serde_json::Value = serde_json::to_value(&v).unwrap();
    json["chunks"].as_array_mut().unwrap().pop();
    let altered: Version = serde_json::from_value(json).unwrap();
    let bytes = pack_bytes(dir.path());

    assert!(
        forget(
            &mut vault,
            std::slice::from_ref(&v),
            std::slice::from_ref(&altered),
            &[]
        )
        .is_err()
    );
    assert!(forget(&mut vault, &[altered], &[], &[]).is_err());
    assert_eq!(pack_bytes(dir.path()), bytes);
    assert_eq!(read(&vault, &v), noise(3 * MIB, 17));
}

/// What `crashed_forgetting` leaves: the Version kept and its contents,
/// those let go, the map given out, and a Store holding the old pack.
type Crashed = (
    Version,
    Vec<u8>,
    [Version; 2],
    PackMap,
    HashMap<String, Vec<u8>>,
);

/// Forgets with only `x` kept, dying at `at`, then opens the Vault again.
fn crashed_forgetting(dir: &Path, at: ForgetCrash) -> Crashed {
    let small = noise(150_000, 18);
    let (x, y, w, given, store) = {
        let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
        let x = written(&mut vault, &small);
        let y = written(&mut vault, &noise(3 * MIB, 19));
        vault.close().unwrap();
        // Wholly unused, so dropped in the same go.
        let w = written(&mut vault, &noise(17 * MIB, 20));
        let store = store_of(&vault, vault.packs(&y).unwrap());
        let given = vault.map().unwrap();
        vault.crash_while_forgetting(at);
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = forget(
                &mut vault,
                &[y.clone(), w.clone()],
                std::slice::from_ref(&x),
                &[],
            );
        }));
        assert!(crashed.is_err());
        (x, y, w, given, store)
    };
    (x, small, [y, w], given, store)
}

#[test]
fn a_crash_before_the_rewrite_is_recorded_leaves_every_held_version_readable() {
    let dir = tempfile::tempdir().unwrap();
    let (x, small, let_go, given, store) =
        crashed_forgetting(dir.path(), ForgetCrash::BeforeCommit);

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(read(&vault, &x), small);
    assert!(is_prefix(&given, &vault.map().unwrap()));
    // The half-written pack went; forgetting again does the work.
    forget(&mut vault, &let_go, std::slice::from_ref(&x), &[]).unwrap();
    assert!(pack_bytes(dir.path()) < 400_000);
    assert_eq!(read(&vault, &x), small);
    let map = vault.map().unwrap();
    assert!(is_prefix(&given, &map));
    assert_eq!(read_from(&store, &map, &x), small);
    let z = written(&mut vault, &noise(100_000, 21));
    drop(vault);
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(read(&vault, &x), small);
    assert_eq!(read(&vault, &z), noise(100_000, 21));
}

#[test]
fn a_crash_after_the_rewrite_is_recorded_finishes_freeing_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let (x, small, _, given, store) = crashed_forgetting(dir.path(), ForgetCrash::AfterCommit);

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert!(pack_bytes(dir.path()) < 400_000, "the old packs are gone");
    assert_eq!(read(&vault, &x), small);
    let map = vault.map().unwrap();
    assert!(is_prefix(&given, &map));
    assert_eq!(read_from(&store, &map, &x), small);
    let z = written(&mut vault, &noise(100_000, 22));
    assert_eq!(read(&vault, &z), noise(100_000, 22));
}

#[test]
fn only_versions_let_go_are_forgotten_whatever_else_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let a = written(&mut vault, &noise(12 * MIB, 23));
    let b = written(&mut vault, &noise(3 * MIB, 24));
    let c = written(&mut vault, &noise(100_000, 25));
    vault.close().unwrap();
    // Given out, so its hash checks the pack: B and C, not named, give no
    // File key to check it by (#202).
    vault.pack(vault.packs(&a).unwrap()[0]).unwrap();

    // Nothing let go: nothing goes, though nothing is named to keep, as
    // when another Device recorded this Vault's Copies lost.
    let forgot = forget(&mut vault, &[], &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);

    // A let go: B and C stay, though not named either.
    let forgot = forget(&mut vault, std::slice::from_ref(&a), &[], &[]).unwrap();
    assert!(forgot.freed >= 12 * MIB as u64);
    assert!(vault.read(&a, Vec::new()).is_err());
    assert_eq!(read(&vault, &b), noise(3 * MIB, 24));
    assert_eq!(read(&vault, &c), noise(100_000, 25));
}

#[test]
fn writes_after_the_pack_being_filled_went_never_join_an_older_pack() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let x = written(&mut vault, &noise(100_000, 26));
    vault.close().unwrap();
    let [closed] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    let given = vault.pack(closed).unwrap();
    let y = written(&mut vault, &noise(100_000, 27));
    assert!(vault.filling().is_some());

    forget(&mut vault, std::slice::from_ref(&y), &[], &[]).unwrap();
    assert_eq!(vault.filling(), None);
    for (i, round) in [0, 1].iter().enumerate() {
        if *round == 1 {
            drop(vault);
            vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        }
        let z = written(&mut vault, &noise(100_000, 28 + i as u64));
        assert!(!vault.packs(&z).unwrap().contains(&closed));
        assert_eq!(read(&vault, &z), noise(100_000, 28 + i as u64));
        assert_eq!(
            vault.pack(closed).unwrap(),
            given,
            "a closed pack never changes"
        );
        assert_eq!(read(&vault, &x), noise(100_000, 26));
    }
}

#[test]
fn a_later_version_the_catalog_does_not_name_keeps_the_chunks_it_shares() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let first = noise(3 * MIB, 40);
    let v1 = vault.write(&key, first.as_slice()).unwrap();
    settled(&mut vault, &v1);
    let mut second = first.clone();
    second[..100].copy_from_slice(&[0; 100]);
    let v2 = vault.write(&key, second.as_slice()).unwrap();
    settled(&mut vault, &v2);
    vault.close().unwrap();

    // As from a Catalog rolled back to before the second Version: it is
    // not named to keep.
    forget(&mut vault, std::slice::from_ref(&v1), &[], &[]).unwrap();
    assert_eq!(read(&vault, &v2), second);
}

/// A File's first Version and a next one sharing every chunk of it but
/// the first, both settled, the pack closed: the File key, then each
/// Version and its contents.
fn two_versions(vault: &mut Vault, seed: u64) -> (FileKey, [(Version, Vec<u8>); 2]) {
    let key = vault.new_file_key().unwrap();
    let first = noise(3 * MIB, seed);
    let v1 = vault.write(&key, first.as_slice()).unwrap();
    settled(vault, &v1);
    let mut second = first.clone();
    second[..100].copy_from_slice(&[0; 100]);
    let v2 = vault.write(&key, second.as_slice()).unwrap();
    settled(vault, &v2);
    vault.close().unwrap();
    (key, [(v1, first), (v2, second)])
}

/// Runs `sql` on the index of the Vault in `dir`, which must be closed.
fn alter_index(dir: &Path, sql: &str) {
    let index = rusqlite::Connection::open(dir.join("index.sqlite")).unwrap();
    index.execute_batch(sql).unwrap();
}

#[test]
fn a_version_let_go_before_another_sharing_its_chunks_frees_them_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let first = noise(3 * MIB, 45);
    let v1 = vault.write(&key, first.as_slice()).unwrap();
    settled(&mut vault, &v1);
    let mut second = first.clone();
    second[..100].copy_from_slice(&[0; 100]);
    let v2 = vault.write(&key, second.as_slice()).unwrap();
    settled(&mut vault, &v2);
    // Let go with the first, so their pack is rewritten without either.
    let other = written(&mut vault, &noise(6 * MIB, 57));
    vault.close().unwrap();

    forget(&mut vault, &[v1, other], std::slice::from_ref(&v2), &[]).unwrap();
    assert_eq!(read(&vault, &v2), second);

    // The first is forgotten, and named no more: the second, let go,
    // takes the chunks they shared with it.
    forget(&mut vault, std::slice::from_ref(&v2), &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn two_versions_with_the_same_contents_keep_their_chunks_while_one_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 46);
    let v1 = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [1; 16], &v1);
    let v2 = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [2; 16], &v2);
    vault.close().unwrap();
    assert_eq!(v1, v2, "the same contents make the same Version");

    // As from a Catalog rolled back to before the second: only the first
    // is let go, and nothing is named to keep. Let go again, as after a
    // crash before the list was written, it is still one Version.
    for _ in 0..3 {
        let forgot = forget_as(&mut vault, &[([1; 16], v1.clone())], &[], &[]).unwrap();
        assert_eq!(forgot.freed, 0);
        assert_eq!(read(&vault, &v2), content);
    }

    // The second let go too: both are, so the chunks go.
    forget_as(&mut vault, &[([2; 16], v2)], &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn a_crash_while_forgetting_never_counts_a_version_let_go_twice() {
    for at in [ForgetCrash::BeforeCommit, ForgetCrash::AfterCommit] {
        let dir = tempfile::tempdir().unwrap();
        let content = noise(3 * MIB, 47);
        let (v, w) = {
            let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
            let key = vault.new_file_key().unwrap();
            let v = vault.write(&key, content.as_slice()).unwrap();
            settled_as(&mut vault, [1; 16], &v);
            let again = vault.write(&key, content.as_slice()).unwrap();
            settled_as(&mut vault, [2; 16], &again);
            vault.close().unwrap();
            // Wholly unused, so there is a pack to drop.
            let w = vault.write(&key, noise(17 * MIB, 48).as_slice()).unwrap();
            settled_as(&mut vault, [3; 16], &w);
            vault.crash_while_forgetting(at);
            let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let let_go = [([1; 16], v.clone()), ([3; 16], w.clone())];
                let _ = forget_as(&mut vault, &let_go, &[], &[]);
            }));
            assert!(crashed.is_err(), "{at:?}");
            (v, w)
        };

        // Forgotten again after the crash, and again: the first Version
        // is one, and the second, with the same contents, keeps them.
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        for _ in 0..2 {
            let let_go = [([1; 16], v.clone()), ([3; 16], w.clone())];
            forget_as(&mut vault, &let_go, &[], &[]).unwrap();
            assert_eq!(read(&vault, &v), content, "{at:?}");
        }
        forget_as(&mut vault, &[([2; 16], v)], &[], &[]).unwrap();
        assert!(packs(dir.path()).is_empty(), "{at:?}");
    }
}

#[test]
fn a_version_let_go_again_once_its_chunks_went_never_answers_for_another_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 58);
    let v = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [1; 16], &v);
    vault.close().unwrap();
    forget_as(&mut vault, &[([1; 16], v.clone())], &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());

    // Saved again with the same contents, as a new Version.
    let w = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [2; 16], &w);
    vault.close().unwrap();
    // The first still on the list, as when a read held some back or a
    // crash came before the list was written: it answers for nothing.
    for _ in 0..2 {
        let forgot = forget_as(&mut vault, &[([1; 16], v.clone())], &[], &[]).unwrap();
        assert_eq!(forgot.freed, 0);
        assert_eq!(read(&vault, &w), content);
    }
    forget_as(&mut vault, &[([2; 16], w)], &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn a_version_never_counted_answers_for_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 59);
    // Recorded by the Catalog, but a crash came before the Vault counted
    // it, or an older Agent wrote it.
    let v = vault.write(&key, content.as_slice()).unwrap();
    vault.settle(&v);
    vault.close().unwrap();

    let forgot = forget_as(&mut vault, &[([1; 16], v.clone())], &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(read(&vault, &v), content);
}

#[test]
fn only_a_write_left_uncounted_can_be_counted_or_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let v = vault.write(&key, noise(MIB, 60).as_slice()).unwrap();
    vault.recorded([1; 16], &v).unwrap();
    assert!(vault.recorded([2; 16], &v).is_err());
    assert!(vault.discard(&v).is_err());
    vault.settle(&v);

    // Not after the Vault opens again, nor under an id counted with other
    // contents.
    let w = vault.write(&key, noise(MIB, 63).as_slice()).unwrap();
    assert!(vault.recorded([1; 16], &w).is_err());
    let mut vault = {
        drop(vault);
        Vault::open(dir.path(), &LIBRARY_KEY).unwrap()
    };
    assert!(vault.recorded([3; 16], &w).is_err());
    assert!(vault.discard(&w).is_err());
}

#[test]
fn a_restored_version_keeps_its_chunks_until_it_is_let_go_too() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 41);
    let v = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [1; 16], &v);
    vault.close().unwrap();
    // Restored as a new Version of the same contents: held twice, one
    // write.
    vault.hold([2; 16], &v).unwrap();

    let forgot = forget_as(&mut vault, &[([1; 16], v.clone())], &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(read(&vault, &v), content);

    forget_as(&mut vault, &[([2; 16], v)], &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn a_write_never_recorded_keeps_nothing_once_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(6 * MIB, 49);
    let v = vault.write(&key, content.as_slice()).unwrap();
    settled(&mut vault, &v);
    vault.close().unwrap();
    // Read again unchanged: the File's newest Version already.
    let unchanged = vault.write(&key, content.as_slice()).unwrap();
    vault.discard(&unchanged).unwrap();
    // A torn read, sharing every chunk but the first.
    let mut torn = content.clone();
    torn[..100].copy_from_slice(&[1; 100]);
    let torn = vault.write(&key, torn.as_slice()).unwrap();
    vault.discard(&torn).unwrap();

    let forgot = forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert!(
        forgot.freed >= content.len() as u64,
        "freed {}",
        forgot.freed
    );
}

#[test]
fn a_version_told_from_a_file_stores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 50);
    let v = vault.write(&key, content.as_slice()).unwrap();
    settled(&mut vault, &v);
    vault.close().unwrap();
    let before = pack_bytes(dir.path());

    assert_eq!(vault.version_of(&key, content.as_slice()).unwrap(), v);
    let other = vault.version_of(&key, noise(MIB, 51).as_slice()).unwrap();
    assert_ne!(other, v);
    assert_eq!(pack_bytes(dir.path()), before);
    assert!(vault.read(&other, Vec::new()).is_err(), "nothing stored");

    forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn a_version_forgotten_then_held_again_keeps_its_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 52);
    let v = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [1; 16], &v);
    let again = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [2; 16], &again);
    vault.close().unwrap();
    // The first forgotten, its chunks kept for the second.
    forget_as(&mut vault, &[([1; 16], v.clone())], &[], &[]).unwrap();

    // Recorded held here again, as a Copy another Device recorded lost.
    vault.held_again([1; 16], &v).unwrap();
    forget_as(&mut vault, &[([2; 16], v.clone())], &[], &[]).unwrap();
    assert_eq!(read(&vault, &v), content);

    // Both let go.
    let both = [([1; 16], v.clone()), ([2; 16], v)];
    forget_as(&mut vault, &both, &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn a_version_whose_chunks_another_stored_again_keeps_them_once_held_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 62);
    let v = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [1; 16], &v);
    vault.close().unwrap();
    forget_as(&mut vault, &[([1; 16], v.clone())], &[], &[]).unwrap();
    // The same contents saved as a new Version store the chunks again.
    let w = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [2; 16], &w);
    vault.close().unwrap();

    // The first, whole again, is recorded held here again; the second is
    // let go.
    vault.held_again([1; 16], &v).unwrap();
    let forgot = forget_as(&mut vault, &[([2; 16], w)], &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(read(&vault, &v), content);
}

#[test]
fn a_version_held_again_but_never_forgotten_still_goes_once_let_go() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let v = written(&mut vault, &noise(3 * MIB, 53));
    vault.close().unwrap();
    vault.held_again(id_of(&v), &v).unwrap();

    forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert!(packs(dir.path()).is_empty());
}

#[test]
fn a_version_forgotten_cannot_be_held_again_without_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let v = written(&mut vault, &noise(3 * MIB, 44));
    vault.close().unwrap();
    forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();

    assert!(vault.hold([2; 16], &v).is_err());
    assert!(vault.held_again(id_of(&v), &v).is_err());
}

#[test]
fn chunks_stored_before_the_vault_counted_its_writes_are_never_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let v = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let v = written(&mut vault, &noise(3 * MIB, 42));
        vault.close().unwrap();
        v
    };
    // An index from before #163: no count of the writes.
    alter_index(
        dir.path(),
        "DROP TABLE puts; DROP TABLE let_go; DROP TABLE counted; DROP TABLE pinned;",
    );

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let forgot = forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(read(&vault, &v), noise(3 * MIB, 42));
    // Written once from now on, a Version is forgotten.
    let w = written(&mut vault, &noise(3 * MIB, 43));
    vault.close().unwrap();
    let forgot = forget(&mut vault, std::slice::from_ref(&w), &[], &[]).unwrap();
    assert!(forgot.freed >= 3 * MIB as u64);
}

#[test]
fn every_chunk_a_vault_from_163_held_is_never_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let (a, [(v1, _), (v2, _)]) = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let a = written(&mut vault, &noise(3 * MIB, 54));
        vault.close().unwrap();
        let (_, versions) = two_versions(&mut vault, 55);
        (a, versions)
    };
    // The index as #163 left it: a list of the chunks put twice. One it
    // did not list may yet have been put by a Version since forgotten, and
    // stored again by another.
    alter_index(
        dir.path(),
        "CREATE TABLE held_twice (id BLOB PRIMARY KEY) WITHOUT ROWID;
         INSERT INTO held_twice SELECT id FROM puts GROUP BY id HAVING SUM(n) > 1;
         DROP TABLE puts; DROP TABLE let_go; DROP TABLE counted; DROP TABLE pinned;",
    );

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let forgot = forget(&mut vault, &[a, v1, v2], &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    // Written from now on, a Version is forgotten.
    let w = written(&mut vault, &noise(3 * MIB, 63));
    vault.close().unwrap();
    let forgot = forget(&mut vault, std::slice::from_ref(&w), &[], &[]).unwrap();
    assert!(forgot.freed >= 3 * MIB as u64);
}

#[test]
fn chunks_an_older_agent_put_meanwhile_are_never_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let content = noise(3 * MIB, 56);
    let (key, v, x) = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        let v = vault.write(&key, noise(3 * MIB, 64).as_slice()).unwrap();
        settled_as(&mut vault, [1; 16], &v);
        vault.close().unwrap();
        let x = vault.write(&key, content.as_slice()).unwrap();
        vault.settle(&x);
        vault.close().unwrap();
        (key, v, x)
    };
    // An Agent from #163 ran on the Vault meanwhile: it listed every chunk
    // held when it started, the first Version's, and wrote the second
    // counting nothing.
    alter_index(
        dir.path(),
        "CREATE TABLE held_twice (id BLOB PRIMARY KEY) WITHOUT ROWID;
         INSERT INTO held_twice SELECT id FROM puts
             WHERE tag = (SELECT tag FROM counted WHERE version = x'01010101010101010101010101010101');
         DELETE FROM puts WHERE id NOT IN (SELECT id FROM held_twice);",
    );

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let forgot = forget_as(&mut vault, &[([1; 16], v.clone())], &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    // The second's contents saved again, as a new Version, then let go.
    let y = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [3; 16], &y);
    vault.close().unwrap();
    forget_as(&mut vault, &[([3; 16], y)], &[], &[]).unwrap();
    assert_eq!(read(&vault, &x), content);
    assert_eq!(read(&vault, &v), noise(3 * MIB, 64));
}

#[test]
fn chunks_an_agent_from_before_163_stored_meanwhile_are_never_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let content = noise(3 * MIB, 66);
    let (key, x) = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        let v = vault.write(&key, noise(3 * MIB, 68).as_slice()).unwrap();
        settled_as(&mut vault, [1; 16], &v);
        vault.close().unwrap();
        let x = vault.write(&key, content.as_slice()).unwrap();
        vault.settle(&x);
        vault.close().unwrap();
        (key, x)
    };
    // An Agent from before #163 ran on the Vault meanwhile: it makes no
    // list, and wrote the second counting nothing.
    alter_index(
        dir.path(),
        "DELETE FROM puts
             WHERE tag != (SELECT tag FROM counted WHERE version = x'01010101010101010101010101010101');",
    );

    // The second's contents saved again, as a new Version, then let go.
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let y = vault.write(&key, content.as_slice()).unwrap();
    settled_as(&mut vault, [3; 16], &y);
    vault.close().unwrap();
    let forgot = forget_as(&mut vault, &[([3; 16], y)], &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(read(&vault, &x), content);
}

/// A Vault in `dir` from before it counted its writes, holding two
/// Versions of one File sharing every chunk but the first, opened again:
/// every chunk it holds is pinned.
fn pinned_versions(dir: &Path, seed: u64) -> (Vault, [(Version, Vec<u8>); 2]) {
    let versions = {
        let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
        two_versions(&mut vault, seed).1
    };
    alter_index(
        dir,
        "DROP TABLE puts; DROP TABLE let_go; DROP TABLE counted; DROP TABLE pinned;",
    );
    (Vault::open(dir, &LIBRARY_KEY).unwrap(), versions)
}

/// Forgets `let_go`, keeping `keep`, as the Catalog shown whole says.
fn forget_shown_whole(vault: &mut Vault, let_go: &[Version], keep: &[Version]) -> Forgot {
    let let_go: Vec<_> = let_go.iter().map(|v| (id_of(v), v.clone())).collect();
    let mut plan = vault.forgetting(&let_go, true).unwrap();
    for version in keep {
        plan.keep(version).unwrap();
    }
    vault.forget(plan, &[]).unwrap()
}

#[test]
fn pinned_chunks_of_a_version_let_go_go_once_the_catalog_is_shown_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, [(v1, first), (v2, _)]) = pinned_versions(dir.path(), 71);

    // Forgotten while nothing showed the Catalog whole: the pins keep all,
    // and the Version is named to let go again once it is.
    let forgot = forget(&mut vault, std::slice::from_ref(&v2), &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(vault.pin_held().unwrap(), vec![id_of(&v2)]);
    vault.relisted(&[id_of(&v2)]).unwrap();
    assert!(vault.pin_held().unwrap().is_empty());
    // Shown whole, but the word asked for is not given: still nothing.
    vault.shown_whole(b"heads", 1).unwrap();
    let forgot = forget(&mut vault, std::slice::from_ref(&v2), &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);

    // On the Catalog's word, which still keeps the first Version.
    forget_shown_whole(
        &mut vault,
        std::slice::from_ref(&v2),
        std::slice::from_ref(&v1),
    );
    assert_eq!(read(&vault, &v1), first);
    // The first let go too: its space comes back.
    let forgot = forget_shown_whole(&mut vault, std::slice::from_ref(&v1), &[]);
    assert!(forgot.freed >= 3 * MIB as u64, "freed {}", forgot.freed);
    assert_eq!(
        vault.whole_at().unwrap().map(|w| (w.heads, w.counts)),
        Some((b"heads".to_vec(), true))
    );
}

#[test]
fn a_pinned_chunk_a_version_written_since_put_stays_while_that_version_is_not_let_go() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, [(v1, first), (v2, _)]) = pinned_versions(dir.path(), 72);
    // The first's contents written again since, as a new Version: it puts
    // every chunk, which the Catalog, rolled back since, may not name.
    let key = v1.key().clone();
    let again = vault.write(&key, first.as_slice()).unwrap();
    settled_as(&mut vault, [9; 16], &again);
    vault.close().unwrap();
    vault.shown_whole(b"heads", 1).unwrap();

    forget_shown_whole(&mut vault, &[v1.clone(), v2], &[]);
    assert_eq!(read(&vault, &again), first);
    // The packs still hold the first's chunks. What the second held alone
    // may go: the random File key may cut no chunk in the contents, so the
    // second shares none with the first (#207).
    assert!(pack_bytes(dir.path()) >= first.len() as u64);
    // Let go too, its put is answered, but the Catalog keeps the first.
    let mut plan = vault.forgetting(&[([9; 16], again)], true).unwrap();
    plan.keep(&v1).unwrap();
    assert_eq!(vault.forget(plan, &[]).unwrap().freed, 0);
    // Then the first, kept no more: its space comes back.
    let forgot = forget_shown_whole(&mut vault, std::slice::from_ref(&v1), &[]);
    assert!(forgot.freed >= 3 * MIB as u64, "freed {}", forgot.freed);
}

#[test]
fn pinned_chunks_stay_once_another_agent_stored_chunks_after_the_catalog_was_shown_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, [(v1, _), (v2, _)]) = pinned_versions(dir.path(), 73);
    vault.shown_whole(b"heads", 1).unwrap();
    let key = v1.key().clone();
    let x = vault.write(&key, noise(3 * MIB, 74).as_slice()).unwrap();
    vault.settle(&x);
    vault.close().unwrap();
    drop(vault);
    // An Agent from before #163 wrote the last Version, counting nothing.
    alter_index(dir.path(), "DELETE FROM puts;");

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(
        vault.whole_at().unwrap().map(|w| (w.heads, w.counts)),
        Some((b"heads".to_vec(), false))
    );
    let forgot = forget_shown_whole(&mut vault, &[v1, v2], &[]);
    assert_eq!(forgot.freed, 0);
    assert_eq!(read(&vault, &x), noise(3 * MIB, 74));
}

#[test]
fn a_write_discarded_here_leaves_the_catalogs_word_counting() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, [(v1, first), (v2, _)]) = pinned_versions(dir.path(), 75);
    vault.shown_whole(b"heads", 1).unwrap();
    let torn = vault
        .write(v1.key(), noise(2 * MIB, 76).as_slice())
        .unwrap();
    vault.discard(&torn).unwrap();
    vault.close().unwrap();
    drop(vault);

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(
        vault.whole_at().unwrap().map(|w| (w.heads, w.counts)),
        Some((b"heads".to_vec(), true))
    );
    forget_shown_whole(
        &mut vault,
        std::slice::from_ref(&v2),
        std::slice::from_ref(&v1),
    );
    assert_eq!(read(&vault, &v1), first);
}

#[test]
fn leftovers_go_only_while_the_catalogs_word_counts_and_never_a_chunk_named() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, [(v1, first), (v2, second)]) = pinned_versions(dir.path(), 77);
    // A torn read discarded here, in a pack of its own: pinned when the
    // Vault opens again, and named by no Version.
    let torn = vault
        .write(v1.key(), noise(2 * MIB, 78).as_slice())
        .unwrap();
    vault.discard(&torn).unwrap();
    vault.close().unwrap();
    drop(vault);
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let named = |vault: &Vault| {
        let mut naming = vault.leftovers().unwrap();
        naming.name(&v1);
        naming.name(&v2);
        naming
    };
    let mut naming = vault.leftovers().unwrap();
    naming.name(&v1);
    assert!(
        naming.unnamed() > 0,
        "the second's own chunk and the torn read's"
    );

    // Never shown whole, then doubted: nothing goes.
    let left = |vault: &mut Vault, busy: &[Version]| {
        let naming = named(vault);
        vault.forget_leftovers(naming, busy).unwrap().freed
    };
    assert_eq!(left(&mut vault, &[]), 0);
    vault.shown_whole(b"heads", 1).unwrap();
    vault.doubt_whole().unwrap();
    assert_eq!(left(&mut vault, &[]), 0);
    // Shown whole again: only the torn read goes, not while a worker may
    // put it, and every Version named reads the same.
    vault.shown_whole(b"heads", 2).unwrap();
    assert_eq!(vault.whole_at().unwrap().map(|w| w.since_ms), Some(2));
    assert_eq!(left(&mut vault, std::slice::from_ref(&torn)), 0);
    let freed = left(&mut vault, &[]);
    assert!(freed >= 2 * MIB as u64, "freed {freed}");
    assert_eq!(read(&vault, &v1), first);
    assert_eq!(read(&vault, &v2), second);
}

/// A pinned Vault, then a Version K and a torn read discarded after it,
/// sharing one pack never given out, the Vault opened again and the
/// Catalog shown whole: K, its pack and the Versions to name.
fn leftovers_beside_a_version(dir: &Path, seed: u64) -> (Vault, Version, u32, Vec<Version>) {
    let (mut vault, [(v1, _), (v2, _)]) = pinned_versions(dir, seed);
    let k = written(&mut vault, &noise(150_000, seed + 1));
    let key = vault.new_file_key().unwrap();
    let torn = vault
        .write(&key, noise(3 * MIB, seed + 2).as_slice())
        .unwrap();
    vault.discard(&torn).unwrap();
    vault.close().unwrap();
    let [n] = vault.packs(&k).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(vault.packs(&torn).unwrap(), vec![n], "they share a pack");
    drop(vault);
    let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
    vault.shown_whole(b"heads", 1).unwrap();
    assert_eq!(vault.given_hash(n).unwrap(), None, "never given out");
    (vault, k.clone(), n, vec![v1, v2, k])
}

#[test]
fn leftovers_in_a_pack_not_given_out_yet_go_once_the_chunks_kept_decrypt() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, k, n, named) = leftovers_beside_a_version(dir.path(), 90);
    let mut naming = vault.leftovers().unwrap();
    for version in &named {
        naming.name(version);
    }
    let forgot = vault.forget_leftovers(naming, &[]).unwrap();
    assert!(forgot.freed >= 2 * MIB as u64, "freed {}", forgot.freed);
    assert!(vault.forgotten(n).unwrap());
    assert_eq!(read(&vault, &k), noise(150_000, 91));
}

#[test]
fn leftovers_in_a_pack_not_given_out_yet_stay_while_a_chunk_kept_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, k, n, named) = leftovers_beside_a_version(dir.path(), 92);
    // K's chunks come first in the pack.
    damage(dir.path(), n, 10);
    let mut naming = vault.leftovers().unwrap();
    for version in &named {
        naming.name(version);
    }
    let forgot = vault.forget_leftovers(naming, &[]).unwrap();
    assert_eq!(forgot.damaged, vec![n]);
    assert_eq!(forgot.freed, 0);
    assert_eq!(vault.packs(&k).unwrap(), vec![n]);
}

#[test]
fn the_old_chunk_wait_is_30_days_until_set_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        assert_eq!(vault.old_chunk_wait().unwrap(), Some(30));
        vault.set_old_chunk_wait(None).unwrap();
        assert_eq!(vault.old_chunk_wait().unwrap(), None);
    }
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(vault.old_chunk_wait().unwrap(), None);
    vault.set_old_chunk_wait(Some(7)).unwrap();
    assert_eq!(vault.old_chunk_wait().unwrap(), Some(7));
}

#[test]
fn the_devices_and_stores_seen_are_kept_for_good() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        vault.saw(&[[1; 32], [2; 32]], &[[3; 16]]).unwrap();
        vault.saw(&[[1; 32]], &[]).unwrap();
    }
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (mut devices, stores) = vault.seen().unwrap();
    devices.sort();
    assert_eq!((devices, stores), (vec![[1; 32], [2; 32]], vec![[3; 16]]));
}

#[test]
fn every_device_the_vault_was_opened_for_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        vault.opened_for([1; 32]).unwrap();
        vault.opened_for([1; 32]).unwrap();
    }
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    vault.opened_for([2; 32]).unwrap();
    let mut owners = vault.opened_by().unwrap();
    owners.sort();
    assert_eq!(owners, vec![[1; 32], [2; 32]]);
}

#[test]
fn a_shown_whole_record_with_no_time_counts_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let counts = |dir: &Path| {
        let vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
        vault.whole_at().unwrap().unwrap().counts
    };
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        vault.shown_whole(b"heads", 5).unwrap();
    }
    assert!(counts(dir.path()));
    // From before the Vault kept times.
    alter_index(
        dir.path(),
        "ALTER TABLE shown_whole DROP COLUMN seen_ms;
         ALTER TABLE shown_whole DROP COLUMN waited_ms;
         ALTER TABLE shown_whole DROP COLUMN since_ms;",
    );
    assert!(!counts(dir.path()));
    // Counting with no time, as a crash in an earlier migration left it.
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        vault.shown_whole(b"heads", 5).unwrap();
    }
    alter_index(dir.path(), "UPDATE shown_whole SET since_ms = 0;");
    assert!(!counts(dir.path()));
}

#[test]
fn the_wait_counts_at_most_so_much_at_a_time_and_nothing_while_the_clock_goes_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let boot = fridrive_vault::Boot {
        id: "boot".into(),
        ms: 7,
    };
    assert_eq!(vault.count_wait(1_000, 100, &boot).unwrap(), None);
    vault.shown_whole(b"heads", 1_000).unwrap();
    let waited = |vault: &mut Vault, now| {
        let at = vault.count_wait(now, 100, &boot).unwrap().unwrap();
        assert_eq!(at.boot, boot);
        at.waited_ms
    };
    // A clock set forward counts only so much.
    assert_eq!(waited(&mut vault, 1_000_000), 100);
    assert_eq!(waited(&mut vault, 1_000_050), 150);
    // Set back: nothing, and counted from there.
    assert_eq!(waited(&mut vault, 900), 150);
    assert_eq!(waited(&mut vault, 960), 210);
    // Doubted, it counts no more.
    vault.doubt_whole().unwrap();
    assert_eq!(waited(&mut vault, 1_000), 210);
}
