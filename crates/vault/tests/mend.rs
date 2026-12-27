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
    assert!(!found.unmended);
    assert!(found.lost.is_empty());
    assert!(!vault.reads_as_given(n).unwrap());

    // Only the bytes first given out mend it.
    let mut other = whole.clone();
    other[20] ^= 0xff;
    assert!(vault.mend(n, &other).is_err());
    assert!(vault.mend(n, &whole[..whole.len() - 1]).is_err());
    assert!(read(&vault, &x).is_err());

    vault.mend(n, &whole).unwrap();
    assert!(vault.reads_as_given(n).unwrap());
    assert_eq!(vault.whole_again().unwrap(), Default::default());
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

    vault.lost_for(n, &[[1; 16], [2; 16]]).unwrap();
    vault.unmended(n).unwrap();
    let found = &vault.damaged().unwrap()[0];
    assert!(found.unmended);
    assert_eq!(found.lost, vec![[1; 16], [2; 16]]);
    assert!(
        vault.whole_again().unwrap().lost.is_empty(),
        "still damaged"
    );
}

#[test]
fn copies_recorded_lost_for_a_pack_are_named_once_it_reads_whole_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x, _, n, whole) = given_pack(&mut vault);
    damage(dir.path(), n, 10);
    assert!(read(&vault, &x).is_err());
    vault.lost_for(n, &[id_of(&x)]).unwrap();

    // Put back whole as a crash after `mend`'s rename leaves it: found
    // damaged still, but reading as given.
    std::fs::write(pack_path(dir.path(), n), &whole).unwrap();
    assert_eq!(vault.damaged().unwrap().len(), 1);
    assert!(vault.reads_as_given(n).unwrap());
    vault.whole_now(n).unwrap();
    assert!(vault.damaged().unwrap().is_empty());
    let again = vault.whole_again().unwrap();
    assert_eq!(again.lost, vec![(id_of(&x), n)]);
    vault.found_again(&again.lost).unwrap();
    assert_eq!(vault.whole_again().unwrap(), Default::default());
}

#[test]
fn a_version_is_doubted_only_while_a_damaged_pack_may_newly_cost_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x, y, n, whole) = given_pack(&mut vault);
    vault.doubt(id_of(&y)).unwrap();
    assert!(vault.take_doubted().is_empty(), "no pack is damaged");

    damage(dir.path(), n, 10);
    assert!(read(&vault, &x).is_err());
    vault.lost_for(n, &[id_of(&x)]).unwrap();
    vault.unmended(n).unwrap();
    vault.doubt(id_of(&x)).unwrap();
    assert!(vault.take_doubted().is_empty(), "known lost for it already");

    // As one recorded since: kept once, until taken.
    vault.doubt(id_of(&y)).unwrap();
    vault.doubt(id_of(&y)).unwrap();
    assert_eq!(vault.take_doubted(), vec![id_of(&y)]);
    assert!(vault.take_doubted().is_empty());

    vault.mend(n, &whole).unwrap();
    vault.doubt(id_of(&y)).unwrap();
    assert!(vault.take_doubted().is_empty(), "mended");
}

/// Told apart without the Vault: which Versions lean on a damaged pack, and
/// that anything new was found.
#[test]
fn many_versions_are_checked_in_a_pack_without_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x, y, n, whole) = given_pack(&mut vault);
    let key = vault.new_file_key().unwrap();
    let z = written(&mut vault, &key, &noise(150_000, 9));
    let finds = vault.finds();
    let mut before = finds.count();
    let mut new = || {
        let since = finds.since(before);
        before = finds.count();
        (since.pack, since.versions)
    };
    let none = (false, Vec::new());
    let reads = |vault: &Vault| {
        let mut pack = vault.in_pack(n).unwrap();
        [&x, &y, &z].map(|v| pack.reads_whole(v).unwrap())
    };
    assert_eq!(reads(&vault), [true, true, true]);

    damage(dir.path(), n, 10);
    assert_eq!(reads(&vault), [false, true, true]);
    assert_eq!(new(), none, "nothing is kept of it");
    assert!(read(&vault, &x).is_err());
    assert_eq!(new(), (true, vec![]), "a pack found damaged");
    assert!(read(&vault, &x).is_err());
    assert_eq!(new(), none, "known already");
    vault.doubt(id_of(&y)).unwrap();
    assert_eq!(new(), (false, vec![id_of(&y)]), "a Version doubted");
    vault.lost_for(n, &[id_of(&x)]).unwrap();
    assert_eq!(new(), (false, vec![id_of(&x)]), "one kept lost");
    vault.lost_for(n, &[id_of(&x)]).unwrap();
    vault.doubt(id_of(&x)).unwrap();
    assert_eq!(new(), none, "known already");

    std::fs::remove_file(pack_path(dir.path(), n)).unwrap();
    assert_eq!(reads(&vault), [false, false, true]);
    std::fs::write(pack_path(dir.path(), n), &whole).unwrap();
    assert_eq!(reads(&vault), [true, true, true]);
}

#[test]
fn a_read_that_fails_for_a_passing_reason_finds_nothing_damaged() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let (x, y, n, _) = given_pack(&mut vault);
    let path = pack_path(dir.path(), n);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&path).is_ok() {
        eprintln!("skipped: run as root, which every permission lets through");
        return;
    }
    let checking = vault.checking(&x).unwrap();
    assert!(read(&vault, &x).is_err());
    assert!(vault.pack(n).is_err());
    assert!(vault.reads_whole_in(n, &checking).is_err());
    assert!(vault.check_in_pack(n, &checking).is_err());
    assert!(vault.reads_as_given(n).is_err());
    // Z, let go too, has a pack of its own, which goes without being read.
    let key = vault.new_file_key().unwrap();
    let z = written(&mut vault, &key, &noise(150_000, 9));
    vault.close().unwrap();
    let let_go = [(id_of(&y), y.clone()), (id_of(&z), z.clone())];
    let mut plan = vault.forgetting(&let_go, false).unwrap();
    plan.keep(&x).unwrap();
    let forgot = vault.forget(plan, &[]).unwrap();
    assert_eq!(forgot.unread, vec![n], "left as it is this time");
    assert_eq!(forgot.unread_let_go, vec![id_of(&y)]);
    assert!(forgot.freed >= 150_000, "{forgot:?}");
    assert!(forgot.damaged.is_empty());
    assert!(vault.damaged().unwrap().is_empty());

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(vault.reads_whole_in(n, &checking).unwrap());
    assert_eq!(read(&vault, &x).unwrap(), noise(150_000, 1));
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

    assert!(
        vault.whole_again().unwrap().relist.is_empty(),
        "still damaged"
    );
    vault.mend(n, &whole).unwrap();
    let relist = vault.whole_again().unwrap().relist;
    assert_eq!(relist, vec![id_of(&y)]);
    vault.relisted(&relist).unwrap();
    assert!(vault.whole_again().unwrap().relist.is_empty());
    let forgot = forget(&mut vault);
    assert!(forgot.damaged.is_empty());
    assert!(forgot.freed > MIB as u64, "{forgot:?}");
    assert_eq!(read(&vault, &x).unwrap(), noise(150_000, 1));
    // Listed again and forgotten, it is given no more.
    assert!(vault.mend(n, &whole).is_err());
}

#[test]
fn a_pack_found_damaged_before_it_was_first_given_out_is_never_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let x = written(&mut vault, &key, &noise(150_000, 1));
    let y = written(&mut vault, &key, &noise(3 * MIB, 2));
    vault.close().unwrap();
    let [n] = vault.packs(&x).unwrap()[..] else {
        panic!("one pack")
    };
    // Damaged before its first hash is taken: that hash is the damage's.
    damage(dir.path(), n, 10);
    vault.pack(n).unwrap();
    let checking = vault.checking(&x).unwrap();
    assert!(!vault.reads_whole_in(n, &checking).unwrap());
    assert!(vault.reads_as_given(n).unwrap());
    assert_eq!(vault.damaged().unwrap()[0].pack, n);

    let mut plan = vault.forgetting(&[(id_of(&y), y.clone())], false).unwrap();
    plan.keep(&x).unwrap();
    let forgot = vault.forget(plan, &[]).unwrap();
    assert_eq!(forgot.damaged, vec![n]);
    assert_eq!(vault.packs(&x).unwrap(), vec![n]);
    assert_eq!(vault.damaged().unwrap()[0].pack, n);
}

/// What can become of the file of a pack on a failing disk.
#[derive(Clone, Copy, Debug)]
enum Hit {
    Cut,
    Gone,
}

fn hit(dir: &Path, n: u32, how: Hit) {
    let path = pack_path(dir, n);
    match how {
        Hit::Cut => {
            let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_len(file.metadata().unwrap().len() - 1).unwrap();
        }
        Hit::Gone => std::fs::remove_file(path).unwrap(),
    }
}

/// The bytes of pack `n`, or `None` when its file is gone.
fn on_disk(dir: &Path, n: u32) -> Option<Vec<u8>> {
    std::fs::read(pack_path(dir, n)).ok()
}

/// A Vault with one Version in each of packs 1 and 2, the second closed or
/// still being filled.
fn two_packs(dir: &Path, close_second: bool) -> [(Version, Vec<u8>); 2] {
    let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
    [1u64, 2].map(|i| {
        let key = vault.new_file_key().unwrap();
        let content = noise(300_000, 100 + i);
        let version = written(&mut vault, &key, &content);
        if i == 1 || close_second {
            vault.close().unwrap();
        }
        assert_eq!(vault.packs(&version).unwrap(), vec![i as u32]);
        (version, content)
    })
}

#[test]
fn a_newest_pack_cut_short_or_gone_does_not_stop_the_vault_opening() {
    for (damaged, closed) in [(2, true), (2, false), (1, true)] {
        for how in [Hit::Cut, Hit::Gone] {
            let what = format!("pack {damaged} {how:?}, the newest closed: {closed}");
            let dir = tempfile::tempdir().unwrap();
            let versions = two_packs(dir.path(), closed);
            hit(dir.path(), damaged, how);
            let left = on_disk(dir.path(), damaged);

            let vault = Vault::open(dir.path(), &LIBRARY_KEY)
                .unwrap_or_else(|e| panic!("{what}: the Vault does not open: {e}"));
            if damaged == 2 {
                // Found as it opens, before anything reads it.
                assert_eq!(vault.damaged().unwrap().len(), 1, "{what}");
                assert_eq!(vault.filling(), None, "{what}");
            }
            let (spared, content) = &versions[2 - damaged as usize];
            assert_eq!(&read(&vault, spared).unwrap(), content, "{what}");
            read(&vault, &versions[damaged as usize - 1].0).unwrap_err();
            let found = vault.damaged().unwrap();
            assert_eq!(found.len(), 1, "{what}");
            assert_eq!((found[0].pack, found[0].given), (damaged, None), "{what}");
            assert!(found[0].since_ms > 0, "{what}");
            drop(vault);

            // Opened again it is the same pack found damaged, since then.
            let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
            assert_eq!(vault.damaged().unwrap(), found, "{what}");
            // The contents it held, written again, go to a new pack.
            let (hurt, content) = &versions[damaged as usize - 1];
            let again = written(&mut vault, hurt.key(), content);
            vault.close().unwrap();
            assert_eq!(vault.packs(&again).unwrap(), vec![3], "{what}");
            assert_eq!(&read(&vault, &again).unwrap(), content, "{what}");
            assert_eq!(on_disk(dir.path(), damaged), left, "{what}");
        }
    }
}

#[test]
fn a_newest_pack_damaged_after_it_was_given_out_is_mended_once_the_vault_opens() {
    for how in [Hit::Cut, Hit::Gone] {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let (x, _, n, whole) = given_pack(&mut vault);
        drop(vault);
        hit(dir.path(), n, how);

        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        assert_eq!(
            vault.damaged().unwrap()[0].given,
            vault.given_hash(n).unwrap()
        );
        assert!(!vault.reads_as_given(n).unwrap());
        vault.mend(n, &whole).unwrap();
        assert!(vault.damaged().unwrap().is_empty());
        assert_eq!(read(&vault, &x).unwrap(), noise(150_000, 1));
    }
}

#[test]
fn a_newest_pack_cut_short_hides_no_pack_the_index_does_not_know() {
    let dir = tempfile::tempdir().unwrap();
    two_packs(dir.path(), true);
    hit(dir.path(), 2, Hit::Cut);
    let left = on_disk(dir.path(), 2);
    std::fs::write(pack_path(dir.path(), 3), b"unknown").unwrap();

    let err = Vault::open(dir.path(), &LIBRARY_KEY).err().unwrap();
    assert!(err.to_string().contains("missing or stale"), "{err}");
    assert_eq!(on_disk(dir.path(), 2), left);
    assert_eq!(on_disk(dir.path(), 3).unwrap(), b"unknown");
}

/// Reads as its contents, then fails, or dies as a crash would.
struct EndsBadly(std::io::Cursor<Vec<u8>>, bool);

impl std::io::Read for EndsBadly {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.read(buf)? {
            0 if self.1 => panic!("the process dies"),
            0 => Err(std::io::Error::other("the file cannot be read")),
            n => Ok(n),
        }
    }
}

#[test]
fn a_write_cut_off_after_a_damaged_newest_pack_leaves_a_vault_that_opens() {
    for (how, dies, hit_first) in [
        (Hit::Cut, true, true),
        (Hit::Gone, true, false),
        (Hit::Gone, false, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let versions = two_packs(dir.path(), false);
        if hit_first {
            hit(dir.path(), 2, how);
        }
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        // Large enough to start a pack of its own.
        let content = EndsBadly(std::io::Cursor::new(noise(22 * MIB, 110)), dies);
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            vault.write(&key, content).unwrap_err();
        }));
        assert_eq!(ended.is_err(), dies);
        assert_eq!(on_disk(dir.path(), 3).is_some(), dies);
        drop(vault);
        if !hit_first {
            hit(dir.path(), 2, how);
        }
        let left = on_disk(dir.path(), 2);

        let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        assert_eq!(vault.damaged().unwrap().len(), 1);
        assert_eq!(read(&vault, &versions[0].0).unwrap(), versions[0].1);
        assert_eq!(on_disk(dir.path(), 2), left);
        assert_eq!(on_disk(dir.path(), 3), None, "the write left nothing");
    }
}

#[test]
fn a_damaged_pack_that_is_the_newest_again_is_neither_cut_nor_taken_for_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let kept = vault.new_file_key().unwrap();
    let kept = written(&mut vault, &kept, &noise(100_000, 120));
    let key = vault.new_file_key().unwrap();
    let last = written(&mut vault, &key, &noise(100_000, 121));
    drop(vault);
    hit(dir.path(), 1, Hit::Cut);
    let left = on_disk(dir.path(), 1);

    // Its last chunk is stored afresh in pack 2, which is then forgotten.
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let again = vault.write(&key, noise(100_000, 121).as_slice()).unwrap();
    vault.recorded([9; 16], &again).unwrap();
    vault.settle(&again);
    assert_eq!(vault.packs(&again).unwrap(), vec![2]);
    let let_go = [(id_of(&last), last.clone()), ([9; 16], again)];
    let mut plan = vault.forgetting(&let_go, false).unwrap();
    plan.keep(&kept).unwrap();
    vault.forget(plan, &[]).unwrap();
    assert_eq!(on_disk(dir.path(), 2), None);
    drop(vault);

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(read(&vault, &kept).unwrap(), noise(100_000, 120));
    let content = EndsBadly(std::io::Cursor::new(noise(22 * MIB, 122)), false);
    vault.write(&key, content).unwrap_err();
    assert_eq!(on_disk(dir.path(), 1), left);
}

#[test]
fn a_vault_from_before_the_map_kept_its_order_maps_every_pack_when_its_newest_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    two_packs(dir.path(), true);
    let old = Vault::open(dir.path(), &LIBRARY_KEY)
        .unwrap()
        .map()
        .unwrap();
    let index = rusqlite::Connection::open(dir.path().join("index.sqlite")).unwrap();
    index
        .execute_batch("DROP TABLE mapped; DELETE FROM closed")
        .unwrap();
    drop(index);
    hit(dir.path(), 2, Hit::Cut);

    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(vault.map().unwrap(), old);
}

#[test]
fn a_pack_gone_or_shorter_than_its_chunks_is_never_said_whole() {
    for how in [Hit::Cut, Hit::Gone] {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        written(&mut vault, &key, &noise(100_000, 130));
        // Never recorded, as when the Agent dies just after the write.
        vault.write(&key, noise(100_000, 133).as_slice()).unwrap();
        drop(vault);
        hit(dir.path(), 1, how);

        // No Version the caller knows needs the bytes missing.
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let found = vault.damaged().unwrap();
        assert!(!vault.whole_now(1).unwrap());
        assert_eq!(vault.damaged().unwrap(), found);
        // So the same contents, saved again, never lean on them.
        let again = written(&mut vault, &key, &noise(100_000, 133));
        assert_eq!(vault.packs(&again).unwrap(), vec![2]);
        assert_eq!(read(&vault, &again).unwrap(), noise(100_000, 133));
        // Cut short, it now holds every chunk still read from it.
        let whole = matches!(how, Hit::Cut);
        assert_eq!(vault.whole_now(1).unwrap(), whole);
        assert_eq!(vault.damaged().unwrap().is_empty(), whole);
    }
}

#[test]
fn a_write_the_agent_before_left_unfinished_on_a_damaged_newest_pack_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let kept = vault.new_file_key().unwrap();
    let kept = written(&mut vault, &kept, &noise(100_000, 140));
    let key = vault.new_file_key().unwrap();
    let last = written(&mut vault, &key, &noise(100_000, 141));
    vault.close().unwrap();
    // Its last chunk, damaged, is stored afresh in pack 2, then forgotten.
    let whole = on_disk(dir.path(), 1).unwrap();
    damage(dir.path(), 1, whole.len() - 10);
    read(&vault, &last).unwrap_err();
    let again = vault.write(&key, noise(100_000, 141).as_slice()).unwrap();
    vault.recorded([9; 16], &again).unwrap();
    vault.settle(&again);
    let let_go = [(id_of(&last), last), ([9; 16], again)];
    let mut plan = vault.forgetting(&let_go, false).unwrap();
    plan.keep(&kept).unwrap();
    vault.forget(plan, &[]).unwrap();
    drop(vault);
    let left = on_disk(dir.path(), 1);

    // That Agent took the pack to end at the last chunk read from it.
    let index = rusqlite::Connection::open(dir.path().join("index.sqlite")).unwrap();
    let pend = |end: &str| {
        let sql = format!(
            "INSERT OR REPLACE INTO pending (one, tail_pack, tail_end)
                 SELECT 1, 1, {end} FROM chunks WHERE pack = 1"
        );
        index.execute(&sql, []).unwrap();
    };
    std::fs::write(pack_path(dir.path(), 2), b"unfinished").unwrap();
    pend("MAX(offset + len) - 1");
    assert!(Vault::open(dir.path(), &LIBRARY_KEY).is_err());
    pend("MAX(offset + len)");
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(read(&vault, &kept).unwrap(), noise(100_000, 140));
    assert_eq!(on_disk(dir.path(), 1), left, "never cut");
    assert_eq!(on_disk(dir.path(), 2), None);
}
