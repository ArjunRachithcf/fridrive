//! The Vault forgetting Versions it no longer holds (ADR 0017, ADR 0025):
//! space comes back, every Version still held reads whole, and the packs
//! Stores already hold still read through the map.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fridrive_vault::{ForgetCrash, Forgot, PackMap, Vault, Version};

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
    vault.settle(&version);
    version
}

/// Forgets `let_go`, keeping `keep` and `busy`.
fn forget(
    vault: &mut Vault,
    let_go: &[Version],
    keep: &[Version],
    busy: &[Version],
) -> fridrive_vault::Result<Forgot> {
    let mut plan = vault.forgetting(let_go)?;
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
    vault.settle(&v1);

    // A next Version of the same File shares its chunks; written while the
    // first is released, it keeps them.
    let mut second = first.clone();
    second[..100].copy_from_slice(&[0; 100]);
    let v2 = vault.write(&key, second.as_slice()).unwrap();
    forget(&mut vault, std::slice::from_ref(&v1), &[], &[]).unwrap();
    assert_eq!(read(&vault, &v2), second);
    vault.settle(&v2);
    forget(
        &mut vault,
        std::slice::from_ref(&v1),
        std::slice::from_ref(&v2),
        &[],
    )
    .unwrap();
    assert_eq!(read(&vault, &v2), second);

    // Both let go: the chunks the second write put again stay, as only
    // the Vault's own count can tell they are not needed (ADR 0025).
    forget(&mut vault, &[v1, v2], &[], &[]).unwrap();
    // Written again, the chunks they shared are not stored again.
    let before = pack_bytes(dir.path());
    let again = vault.write(&key, second.as_slice()).unwrap();
    assert!(pack_bytes(dir.path()) - before < second.len() as u64 - MIB as u64 / 4);
    assert_eq!(read(&vault, &again), second);
}

#[test]
fn a_forgotten_version_written_again_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let content = noise(5 * MIB, 13);
    let key = vault.new_file_key().unwrap();
    let v = vault.write(&key, content.as_slice()).unwrap();
    vault.settle(&v);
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
    vault.settle(&v1);
    let mut second = first.clone();
    second[..100].copy_from_slice(&[0; 100]);
    let v2 = vault.write(&key, second.as_slice()).unwrap();
    vault.settle(&v2);
    vault.close().unwrap();

    // As from a Catalog rolled back to before the second Version: it is
    // not named to keep.
    forget(&mut vault, std::slice::from_ref(&v1), &[], &[]).unwrap();
    assert_eq!(read(&vault, &v2), second);
}

#[test]
fn a_version_held_again_without_a_write_keeps_its_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let content = noise(3 * MIB, 41);
    let v = written(&mut vault, &content);
    vault.close().unwrap();
    // Restored as a new Version of the same contents: one write, held
    // twice.
    vault.hold(&v).unwrap();

    let forgot = forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();
    assert_eq!(forgot.freed, 0);
    assert_eq!(read(&vault, &v), content);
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
    // An index from before: no count of the writes.
    let index = rusqlite::Connection::open(dir.path().join("index.sqlite")).unwrap();
    index.execute("DROP TABLE held_twice", []).unwrap();
    drop(index);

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
fn a_version_forgotten_cannot_be_held_again_without_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let v = written(&mut vault, &noise(3 * MIB, 44));
    vault.close().unwrap();
    forget(&mut vault, std::slice::from_ref(&v), &[], &[]).unwrap();

    assert!(vault.hold(&v).is_err());
}
