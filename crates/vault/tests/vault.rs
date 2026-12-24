use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use fridrive_vault::{Vault, Version, all_mapped_into, read_packed};

const LIBRARY_KEY: [u8; 32] = [7; 32];
const MIB: usize = 1024 * 1024;

/// Deterministic incompressible bytes, so chunk boundaries are realistic.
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

/// Bytes in every file under `dir`.
fn stored_bytes(dir: &Path) -> u64 {
    files(dir).iter().map(|f| f.metadata().unwrap().len()).sum()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

fn read(vault: &Vault, version: &Version) -> Vec<u8> {
    let mut out = Vec::new();
    vault.read(version, &mut out).unwrap();
    out
}

fn packs(dir: &Path) -> Vec<PathBuf> {
    let mut packs: Vec<_> = files(dir)
        .into_iter()
        .filter(|f| f.extension().is_some_and(|e| e == "pack"))
        .collect();
    packs.sort();
    packs
}

#[test]
fn write_then_read_is_byte_identical() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    for content in [Vec::new(), b"hello, Library".to_vec(), noise(5 * MIB, 1)] {
        let key = vault.new_file_key().unwrap();
        let version = vault.write(&key, content.as_slice()).unwrap();
        assert_eq!(read(&vault, &version), content);
    }
}

#[test]
fn writes_from_a_file_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.bin");
    let content = noise(2 * MIB, 2);
    std::fs::write(&source, &content).unwrap();
    let mut vault = Vault::open(&dir.path().join("vault"), &LIBRARY_KEY).unwrap();

    let key = vault.new_file_key().unwrap();
    let version = vault
        .write(&key, std::fs::File::open(&source).unwrap())
        .unwrap();
    assert_eq!(read(&vault, &version), content);
}

#[test]
fn unchanged_chunks_are_stored_once_across_versions() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    // Large next to the 4 MiB most a chunk holds, so a bound of two chunks
    // proves most of the file was not stored again, wherever the File's
    // seeded chunking happens to cut.
    let first = noise(12 * MIB, 3);
    let v1 = vault.write(&key, first.as_slice()).unwrap();
    let after_first = stored_bytes(dir.path());
    assert!(after_first >= first.len() as u64);

    let again = vault.write(&key, first.as_slice()).unwrap();
    assert_eq!(
        stored_bytes(dir.path()),
        after_first,
        "same content, nothing new"
    );
    assert_eq!(read(&vault, &again), first);

    let mut second = first.clone();
    second[6 * MIB..6 * MIB + 100].copy_from_slice(&[0xAA; 100]);
    let v2 = vault.write(&key, second.as_slice()).unwrap();
    let grew = stored_bytes(dir.path()) - after_first;
    assert!(grew > 0);
    // The edited chunk, and at most one neighbour whose cut moved, each at
    // most 4 MiB plus nonce and tag; the slack is for the index's own pages.
    let bound = 2 * (4 * MIB as u64 + 40) + 64 * 1024;
    assert!(grew <= bound, "a 100-byte edit stored {grew} new bytes");

    assert_eq!(read(&vault, &v1), first);
    assert_eq!(read(&vault, &v2), second);
}

#[test]
fn nothing_in_the_vault_is_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let marker = b"FRIDRIVE-PLAINTEXT-MARKER-0123456789";
    let content: Vec<u8> = marker.iter().copied().cycle().take(MIB).collect();
    let key = vault.new_file_key().unwrap();
    let small = vault.new_file_key().unwrap();
    vault.write(&key, content.as_slice()).unwrap();
    vault.write(&small, &marker[..]).unwrap();
    drop(vault);

    let files = files(dir.path());
    assert!(
        files
            .iter()
            .any(|f| f.extension().is_some_and(|e| e == "pack"))
    );
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !bytes.windows(16).any(|w| w == &marker[..16]),
            "{} holds plaintext",
            file.display()
        );
    }
}

#[test]
fn a_reopened_vault_reads_earlier_versions() {
    let dir = tempfile::tempdir().unwrap();
    let content = noise(3 * MIB, 4);
    let stored = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        let version = vault.write(&key, content.as_slice()).unwrap();
        serde_json::to_string(&version).unwrap()
    };

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let version: Version = serde_json::from_str(&stored).unwrap();
    assert_eq!(read(&vault, &version), content);

    // New writes after reopening leave the earlier ones intact.
    let key = vault.new_file_key().unwrap();
    let other = noise(2 * MIB, 5);
    let later = vault.write(&key, other.as_slice()).unwrap();
    assert_eq!(read(&vault, &later), other);
    assert_eq!(read(&vault, &version), content);
}

#[test]
fn the_same_content_in_two_files_reads_back_from_each() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let content = noise(MIB, 6);
    let a = vault.new_file_key().unwrap();
    let b = vault.new_file_key().unwrap();
    let va = vault.write(&a, content.as_slice()).unwrap();
    let vb = vault.write(&b, content.as_slice()).unwrap();
    assert_eq!(read(&vault, &va), content);
    assert_eq!(read(&vault, &vb), content);
}

#[test]
fn the_wrong_library_key_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let version = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        vault.write(&key, &b"secret"[..]).unwrap()
    };

    let vault = Vault::open(dir.path(), &[8; 32]).unwrap();
    assert!(vault.read(&version, Vec::new()).is_err());
}

#[test]
fn a_large_version_spans_packs_of_at_most_16_mb() {
    let dir = tempfile::tempdir().unwrap();
    let content = noise(17 * MIB, 7);
    let version = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        vault.write(&key, content.as_slice()).unwrap()
    };

    let packs = packs(dir.path());
    assert!(packs.len() >= 2);
    for pack in &packs {
        assert!(pack.metadata().unwrap().len() <= 16_000_000);
    }
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(read(&vault, &version), content);
}

/// Hands out `data`, then panics as if the process died mid-write.
struct DiesAfter(std::io::Cursor<Vec<u8>>);

impl std::io::Read for DiesAfter {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.read(buf)? {
            0 => panic!("the process dies"),
            n => Ok(n),
        }
    }
}

#[test]
fn a_first_write_cut_short_by_a_crash_is_dropped_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        // Over a pack plus the chunker's read-ahead, so chunks reach a pack
        // before the "crash".
        let dies = DiesAfter(std::io::Cursor::new(noise(22 * MIB, 8)));
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = vault.write(&key, dies);
        }));
        assert!(crashed.is_err());
    }
    assert!(!packs(dir.path()).is_empty(), "the crash left a torn pack");

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert!(packs(dir.path()).is_empty());
    let content = noise(MIB, 10);
    let key = vault.new_file_key().unwrap();
    let version = vault.write(&key, content.as_slice()).unwrap();
    assert_eq!(read(&vault, &version), content);
}

#[test]
fn bytes_the_index_does_not_know_are_refused_not_cut() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        vault.write(&key, noise(MIB, 9).as_slice()).unwrap();
    }
    let tail = packs(dir.path()).pop().unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&tail)
        .unwrap()
        .write_all(&[0; 1000])
        .unwrap();
    let grown = tail.metadata().unwrap().len();

    let err = Vault::open(dir.path(), &LIBRARY_KEY).err().unwrap();
    assert!(err.to_string().contains("stale"), "{err}");
    assert_eq!(tail.metadata().unwrap().len(), grown);
}

#[test]
fn a_vault_has_one_writer() {
    let dir = tempfile::tempdir().unwrap();
    let _vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert!(Vault::open(dir.path(), &LIBRARY_KEY).is_err());
}

#[test]
fn an_altered_version_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let version = vault.write(&key, noise(3 * MIB, 11).as_slice()).unwrap();

    let mut json: serde_json::Value = serde_json::to_value(&version).unwrap();
    json["chunks"].as_array_mut().unwrap().pop();
    let truncated: Version = serde_json::from_value(json).unwrap();
    assert!(vault.read(&truncated, Vec::new()).is_err());
}

#[test]
fn a_small_version_after_a_nearly_full_pack_lands_whole_in_a_new_pack() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let big = noise(15_500_000, 12);
    let key = vault.new_file_key().unwrap();
    vault.write(&key, big.as_slice()).unwrap();
    let first = packs(dir.path());
    assert_eq!(first.len(), 1);
    let full = first[0].metadata().unwrap().len();

    let small = noise(MIB, 13);
    let key = vault.new_file_key().unwrap();
    let version = vault.write(&key, small.as_slice()).unwrap();
    let after = packs(dir.path());
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].metadata().unwrap().len(), full);
    assert!(after[1].metadata().unwrap().len() >= MIB as u64);
    assert_eq!(read(&vault, &version), small);
}

#[test]
fn packs_without_their_index_are_refused_not_deleted() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        vault.write(&key, noise(MIB, 14).as_slice()).unwrap();
    }
    let before = packs(dir.path());
    std::fs::remove_file(dir.path().join("index.sqlite")).unwrap();

    let err = Vault::open(dir.path(), &LIBRARY_KEY).err().unwrap();
    assert!(err.to_string().contains("index is missing"), "{err}");
    assert_eq!(packs(dir.path()), before);
}

#[test]
fn a_kept_versions_key_writes_the_files_next_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let first = noise(8 * MIB, 15);
    let v1 = vault.write(&key, first.as_slice()).unwrap();
    let after_first = stored_bytes(dir.path());

    // As a caller keeps it: serialised, then read back later.
    let kept: Version = serde_json::from_slice(&serde_json::to_vec(&v1).unwrap()).unwrap();
    let mut second = first.clone();
    second.extend_from_slice(b"one more line");
    let v2 = vault.write(kept.key(), second.as_slice()).unwrap();
    let grew = stored_bytes(dir.path()) - after_first;
    // An append rewrites at most the last chunk (4 MiB at most).
    assert!(grew < 5 * MIB as u64, "stored {grew} new bytes");
    assert_eq!(read(&vault, &v2), second);
}

#[test]
fn packs_given_out_are_encrypted_at_most_16_mb_and_a_large_version_is_alone() {
    let dir = tempfile::tempdir().unwrap();
    let small = b"a small File's content, which must not be readable in a pack. ".repeat(100);
    let large = noise(20 * MIB, 3);
    let write = |vault: &mut Vault, content: &[u8]| {
        let key = vault.new_file_key().unwrap();
        vault.write(&key, content).unwrap()
    };
    let (before, big) = {
        let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
        (write(&mut vault, &small), write(&mut vault, &large))
    };
    // Reopened, so the large Version's last pack stays closed across restarts.
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let after = write(&mut vault, &small);
    vault.close().unwrap();

    let big_packs = vault.packs(&big).unwrap();
    assert!(big_packs.len() >= 2);
    let mut all = big_packs.clone();
    for version in [&before, &after] {
        let packs = vault.packs(version).unwrap();
        assert!(!packs.is_empty());
        assert!(
            packs.iter().all(|n| !big_packs.contains(n)),
            "a large Version shares a pack"
        );
        all.extend(packs);
    }
    for n in all {
        let pack = vault.pack(n).unwrap();
        let bytes = pack.bytes();
        assert!(!bytes.is_empty() && bytes.len() as u64 <= fridrive_vault::PACK_LIMIT);
        assert!(
            !bytes.windows(40).any(|w| w == &small[..40]),
            "plaintext in a pack"
        );
        assert!(
            !bytes.windows(64).any(|w| w == &large[MIB..MIB + 64]),
            "plaintext in a pack"
        );
    }
}

#[test]
fn the_pack_being_filled_is_given_out_only_once_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let first = vault.write(&key, noise(100_000, 1).as_slice()).unwrap();
    let [n] = vault.packs(&first).unwrap()[..] else {
        panic!("a small Version fits in one pack")
    };
    assert_eq!(vault.filling(), Some(n));
    let err = vault.pack(n).unwrap_err().to_string();
    assert!(err.contains("still being filled"), "{err}");

    vault.close().unwrap();
    assert_eq!(vault.filling(), None);
    let pack = vault.pack(n).unwrap();
    let other = vault.new_file_key().unwrap();
    let second = vault.write(&other, noise(100_000, 2).as_slice()).unwrap();
    assert!(
        !vault.packs(&second).unwrap().contains(&n),
        "joined a closed pack"
    );
    assert_eq!(vault.pack(n).unwrap(), pack, "a closed pack never changes");
    assert_eq!(pack.hash(), *blake3::hash(pack.bytes()).as_bytes());

    // Still closed after a restart.
    drop(vault);
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    vault.close().unwrap();
    let third = vault.write(&other, noise(50_000, 3).as_slice()).unwrap();
    assert!(!vault.packs(&third).unwrap().contains(&n));
    assert_eq!(vault.pack(n).unwrap(), pack);
}

#[test]
fn pack_names_differ_between_vaults_and_last_across_restarts() {
    let name = |dir: &Path| {
        let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
        let key = vault.new_file_key().unwrap();
        let version = vault.write(&key, b"same".as_slice()).unwrap();
        vault.close().unwrap();
        let n = vault.packs(&version).unwrap()[0];
        vault.pack(n).unwrap().name().to_owned()
    };
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let first = name(a.path());
    assert!(first.ends_with("-00000001"), "{first}");
    assert_ne!(first, name(b.path()), "two Vaults, two Devices");

    let vault = Vault::open(a.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(vault.pack(1).unwrap().name(), first);
    // Known without reading the pack.
    assert_eq!(vault.pack_name(1), first);
}

#[test]
fn chunk_by_chunk_reads_the_same_contents_and_refuses_an_altered_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(5 * MIB, 21);
    let version = vault.write(&key, content.as_slice()).unwrap();
    let mut joined = Vec::new();
    let mut n = 0;
    let mut chunks = vault.chunks(&version).unwrap();
    while let Some(chunk) = chunks.next(&vault).unwrap() {
        joined.extend(chunk);
        n += 1;
    }
    assert!(n > 1, "several chunks");
    assert_eq!(joined, content);

    let mut json: serde_json::Value = serde_json::to_value(&version).unwrap();
    json["chunks"].as_array_mut().unwrap().pop();
    let truncated: Version = serde_json::from_value(json).unwrap();
    assert!(vault.chunks(&truncated).is_err());
}

#[test]
fn a_pack_changed_since_it_was_first_given_out_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let version = vault.write(&key, &b"small".repeat(1000)[..]).unwrap();
    vault.close().unwrap();
    let n = vault.packs(&version).unwrap()[0];
    assert_eq!(vault.given_hash(n).unwrap(), None, "not given out yet");

    let pack = vault.pack(n).unwrap();
    assert_eq!(vault.given_hash(n).unwrap(), Some(pack.hash()));

    let path = dir.path().join("packs").join(format!("{n:08}.pack"));
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[10] ^= 0xff;
    std::fs::write(&path, &bytes).unwrap();
    let err = vault.pack(n).unwrap_err().to_string();
    assert!(
        err.contains("changed since it was first given out"),
        "{err}"
    );
    assert_eq!(vault.given_hash(n).unwrap(), Some(pack.hash()));
}

/// Flips the byte at `offset` of `path`.
fn damage(path: &Path, offset: usize) {
    let mut bytes = std::fs::read(path).unwrap();
    bytes[offset] ^= 0xff;
    std::fs::write(path, &bytes).unwrap();
}

#[test]
fn a_version_is_checked_in_each_pack_from_that_packs_own_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let damaged = vault.write(&key, noise(100_000, 80).as_slice()).unwrap();
    let other = vault.new_file_key().unwrap();
    let whole = vault.write(&other, noise(100_000, 81).as_slice()).unwrap();
    vault.close().unwrap();
    let [n] = vault.packs(&damaged).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(vault.packs(&whole).unwrap(), vec![n], "they share a pack");
    assert!(
        !vault
            .check_in_pack(n, &vault.checking(&damaged).unwrap())
            .unwrap()
            .is_empty()
    );
    // The first Version's chunks come first in the pack.
    damage(&dir.path().join("packs").join(format!("{n:08}.pack")), 10);
    let err = vault
        .check_in_pack(n, &vault.checking(&damaged).unwrap())
        .unwrap_err()
        .to_string();
    assert!(err.contains("does not decrypt"), "{err}");
    assert!(
        !vault
            .check_in_pack(n, &vault.checking(&whole).unwrap())
            .unwrap()
            .is_empty()
    );

    // A transit pack holding the same chunks as a whole own pack: only
    // its own bytes tell.
    let content = noise(100_000, 82);
    let own = vault.write(&key, content.as_slice()).unwrap();
    vault.close().unwrap();
    let written = vault.write_transit([(&key, content.as_slice())]).unwrap();
    let [(fetched, transit)] = &written[..] else {
        panic!("one Version written")
    };
    assert_eq!(fetched, &own);
    let [t] = transit[..] else {
        panic!("one transit pack")
    };
    let own_pack = vault.packs(&own).unwrap()[0];
    assert_ne!(own_pack, t);
    assert!(
        vault
            .check_in_pack(t, &vault.checking(fetched).unwrap())
            .is_ok()
    );
    damage(&dir.path().join("transit").join(format!("{t:08}.pack")), 10);
    assert!(
        vault
            .check_in_pack(t, &vault.checking(fetched).unwrap())
            .is_err()
    );
    assert!(
        vault
            .check_in_pack(own_pack, &vault.checking(&own).unwrap())
            .is_ok()
    );
}

#[test]
fn a_large_version_is_checked_in_each_of_its_packs() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let large = vault.write(&key, noise(20 * MIB, 86).as_slice()).unwrap();
    vault.close().unwrap();
    let packs = vault.packs(&large).unwrap();
    assert!(packs.len() >= 2, "{packs:?}");
    let checking = vault.checking(&large).unwrap();
    let mut ids = Vec::new();
    for &n in &packs {
        ids.extend(vault.check_in_pack(n, &checking).unwrap());
    }
    ids.sort();
    ids.dedup();
    let mut all = vault.chunks_in(packs[0]).unwrap();
    for &n in &packs[1..] {
        all.extend(vault.chunks_in(n).unwrap());
    }
    all.sort();
    all.dedup();
    assert_eq!(ids, all, "every chunk is checked, in its own pack");

    let last = *packs.last().unwrap();
    damage(
        &dir.path().join("packs").join(format!("{last:08}.pack")),
        10,
    );
    assert!(vault.check_in_pack(packs[0], &checking).is_ok());
    assert!(vault.check_in_pack(last, &checking).is_err());
}

#[test]
fn a_version_is_checked_in_a_pack_as_it_is_given_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let damaged = vault.write(&key, noise(100_000, 83).as_slice()).unwrap();
    let other = vault.new_file_key().unwrap();
    let whole = vault.write(&other, noise(100_000, 84).as_slice()).unwrap();
    vault.close().unwrap();
    let n = vault.packs(&damaged).unwrap()[0];
    damage(&dir.path().join("packs").join(format!("{n:08}.pack")), 10);

    // Given out, damage and all, as its first hash is kept from it.
    let pack = vault.pack(n).unwrap();
    let err = vault
        .check_given(n, &pack, &vault.checking(&damaged).unwrap())
        .unwrap_err()
        .to_string();
    assert!(err.contains("does not decrypt"), "{err}");
    vault
        .check_given(n, &pack, &vault.checking(&whole).unwrap())
        .unwrap();
    // The bytes given are what is checked, whatever the file holds now.
    damage(&dir.path().join("packs").join(format!("{n:08}.pack")), 10);
    assert!(
        vault
            .check_given(n, &pack, &vault.checking(&damaged).unwrap())
            .is_err()
    );
    assert!(
        vault
            .check_in_pack(n, &vault.checking(&damaged).unwrap())
            .is_ok()
    );

    // A transit pack too, from its own bytes.
    let content = noise(100_000, 85);
    let written = vault.write_transit([(&key, content.as_slice())]).unwrap();
    let [(fetched, transit)] = &written[..] else {
        panic!("one Version written")
    };
    let t = transit[0];
    damage(&dir.path().join("transit").join(format!("{t:08}.pack")), 10);
    let pack = vault.pack(t).unwrap();
    assert!(
        vault
            .check_given(t, &pack, &vault.checking(fetched).unwrap())
            .is_err()
    );
}

#[test]
fn a_dropped_vault_can_be_opened_again_at_once_while_programs_start() {
    // A program started while a Vault is open shares its lock until it
    // runs, so a dropped Vault must give the lock up by itself.
    let dir = tempfile::tempdir().unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                std::process::Command::new("true").status().unwrap();
            }
        });
        let opened = (0..300).all(|_| Vault::open(dir.path(), &LIBRARY_KEY).is_ok());
        done.store(true, Ordering::Relaxed);
        assert!(opened, "a dropped Vault still held its lock");
    });
}

/// Reads `version` from the packs `vault` gives out, through its map, as a
/// Device that never held this Vault would from a Store.
fn read_through_map(vault: &Vault, version: &Version) -> Vec<u8> {
    let map = vault.map().unwrap();
    let mut out = Vec::new();
    fridrive_vault::read_packed(
        &LIBRARY_KEY,
        version,
        &[map],
        |name| {
            let n: u32 = name.rsplit_once('-').unwrap().1.parse().unwrap();
            Ok(Some(
                vault.pack(n).map_err(|e| e.to_string())?.bytes().to_vec(),
            ))
        },
        &mut out,
    )
    .unwrap();
    out
}

/// Whether `first` is where `later` starts.
fn is_prefix(first: &fridrive_vault::PackMap, later: &fridrive_vault::PackMap) -> bool {
    let mut grown = first.clone();
    grown.extend(later.after(first.len())).unwrap();
    grown == *later
}

#[test]
fn a_version_in_transit_packs_is_mapped_and_given_out_but_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let own_key = vault.new_file_key().unwrap();
    let own = vault
        .write(&own_key, noise(100_000, 30).as_slice())
        .unwrap();
    vault.close().unwrap();
    let mapped_before = vault.map().unwrap().len();

    let key = vault.new_file_key().unwrap();
    let content = noise(3 * MIB, 31);
    let written = vault.write_transit([(&key, content.as_slice())]).unwrap();
    let [(fetched, transit)] = &written[..] else {
        panic!("one Version written")
    };
    // In transit packs of its own, under the Vault's next pack numbers.
    assert_eq!(vault.packs(fetched).unwrap(), *transit);
    let own_packs = vault.packs(&own).unwrap();
    assert!(transit.iter().all(|n| !own_packs.contains(n)));
    assert!(transit.iter().all(|&n| n > 1));
    assert_eq!(packs(&dir.path().join("packs")).len(), 1, "one own pack");
    assert_eq!(packs(&dir.path().join("transit")).len(), transit.len());
    // Mapped, so a Device reading the Store finds it.
    assert!(vault.map().unwrap().len() > mapped_before);
    assert_eq!(read_through_map(&vault, fetched), content);
    // Not held for reading.
    assert!(vault.read(fetched, &mut Vec::new()).is_err());
    assert!(vault.chunks(fetched).unwrap().next(&vault).is_err());

    // Written again, as by `get`, it goes into the Vault's own packs.
    let got = vault.write(&key, content.as_slice()).unwrap();
    assert_eq!(&got, fetched);
    assert_eq!(read(&vault, &got), content);
    let again = vault.packs(&got).unwrap();
    assert!(again.iter().all(|n| !transit.contains(n)), "{again:?}");
    assert!(packs(&dir.path().join("packs")).len() > 1);
}

#[test]
fn several_small_versions_in_transit_share_one_pack() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let keys: Vec<_> = (0..3).map(|_| vault.new_file_key().unwrap()).collect();
    let contents: Vec<Vec<u8>> = (0..3).map(|i| noise(50_000, 40 + 2 * i)).collect();
    let written = vault
        .write_transit(keys.iter().zip(contents.iter().map(Vec::as_slice)))
        .unwrap();
    assert_eq!(written.len(), 3);
    assert!(written.iter().all(|(_, packs)| *packs == written[0].1));
    assert_eq!(written[0].1.len(), 1);
    for ((version, _), content) in written.iter().zip(&contents) {
        assert_eq!(read_through_map(&vault, version), *content);
    }
}

#[test]
fn a_map_taken_before_a_transit_pack_closes_is_a_prefix_of_one_taken_after() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let closed = vault.write(&key, noise(60_000, 50).as_slice()).unwrap();
    vault.close().unwrap();
    // An own pack with a lower number is being filled.
    let filling = vault.write(&key, noise(60_000, 52).as_slice()).unwrap();
    let [low] = vault.packs(&filling).unwrap()[..] else {
        panic!("one pack")
    };
    assert_eq!(vault.filling(), Some(low));
    let before = vault.map().unwrap();

    let other = vault.new_file_key().unwrap();
    let written = vault
        .write_transit([(&other, noise(60_000, 54).as_slice())])
        .unwrap();
    let transit = written[0].1[0];
    assert!(transit > low);
    assert_eq!(vault.filling(), Some(low), "the own pack is still filled");
    let after_transit = vault.map().unwrap();
    assert!(after_transit.len() > before.len());
    assert!(is_prefix(&before, &after_transit));

    // The own pack takes more, then a Version too large for its room goes
    // into packs numbered after the transit one: the map still only grows
    // at its end, across a restart too.
    let more = vault.write(&key, noise(60_000, 56).as_slice()).unwrap();
    let big = vault.write(&key, noise(17 * MIB, 58).as_slice()).unwrap();
    assert!(vault.packs(&big).unwrap().iter().all(|&n| n > transit));
    let grown = vault.map().unwrap();
    assert!(is_prefix(&after_transit, &grown));
    drop(vault);
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    vault.close().unwrap();
    let last = vault.map().unwrap();
    assert!(is_prefix(&grown, &last));
    for version in [&closed, &filling, &more, &big] {
        assert_eq!(read(&vault, version), read_through_map(&vault, version));
    }
}

#[test]
fn dropping_a_transit_pack_keeps_its_map_entries_and_frees_its_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let written = vault
        .write_transit([(&key, noise(2 * MIB, 60).as_slice())])
        .unwrap();
    let (fetched, transit) = &written[0];
    let map = vault.map().unwrap();
    let lens: Vec<u64> = (transit.iter())
        .map(|&n| vault.pack_len(n).unwrap())
        .collect();
    let hashes: Vec<_> = (transit.iter())
        .map(|&n| vault.pack(n).unwrap().hash())
        .collect();
    let before = stored_bytes(dir.path());

    for &n in transit {
        vault.drop_transit(n).unwrap();
    }
    assert!(packs(&dir.path().join("transit")).is_empty());
    assert_eq!(before - stored_bytes(dir.path()), lens.iter().sum::<u64>());
    assert_eq!(vault.map().unwrap(), map);
    // What a Store holding them is checked against still answers.
    assert_eq!(vault.packs(fetched).unwrap(), *transit);
    for (i, &n) in transit.iter().enumerate() {
        assert_eq!(vault.pack_len(n).unwrap(), lens[i]);
        assert_eq!(vault.given_hash(n).unwrap(), Some(hashes[i]));
        assert!(vault.pack(n).is_err(), "pack {n} is gone");
    }

    // A transit pack left over when the Vault last closed is gone once it
    // opens again; its map entries stay.
    let more = vault
        .write_transit([(&key, noise(100_000, 62).as_slice())])
        .unwrap();
    let map = vault.map().unwrap();
    drop(vault);
    let vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert!(packs(&dir.path().join("transit")).is_empty());
    assert_eq!(vault.map().unwrap(), map);
    assert_eq!(vault.packs(&more[0].0).unwrap(), more[0].1);
}

#[test]
fn a_vault_from_before_the_map_kept_its_order_gives_the_same_map_and_grows_it_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let mut versions = Vec::new();
    for seed in [70, 72] {
        versions.push(vault.write(&key, noise(60_000, seed).as_slice()).unwrap());
        vault.close().unwrap();
    }
    versions.push(vault.write(&key, noise(60_000, 74).as_slice()).unwrap());
    let old = vault.map().unwrap();
    drop(vault);
    // As the Vault was before it kept the order packs closed in.
    let index = rusqlite::Connection::open(dir.path().join("index.sqlite")).unwrap();
    index.execute_batch("DROP TABLE mapped").unwrap();
    drop(index);

    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    assert_eq!(vault.map().unwrap(), old);
    let other = vault.new_file_key().unwrap();
    let written = vault
        .write_transit([(&other, noise(60_000, 76).as_slice())])
        .unwrap();
    vault.close().unwrap();
    let new = vault.map().unwrap();
    assert!(new.len() > old.len());
    assert!(is_prefix(&old, &new));
    for version in &versions {
        assert_eq!(read(&vault, version), read_through_map(&vault, version));
    }
    assert_eq!(read_through_map(&vault, &written[0].0), noise(60_000, 76));
}

#[test]
fn the_length_of_the_pack_being_filled_is_refused_until_it_closes() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    vault.write(&key, noise(100_000, 70).as_slice()).unwrap();
    let n = vault
        .filling()
        .expect("a small Version leaves its pack open");

    // It still grows, so no length is given that a Store's could be held to.
    assert!(vault.pack_len(n).is_err());
    vault.write(&key, noise(100_000, 71).as_slice()).unwrap();
    assert_eq!(vault.filling(), Some(n));
    assert!(vault.pack_len(n).is_err());

    vault.close().unwrap();
    let len = vault.pack_len(n).unwrap();
    assert_eq!(len, vault.pack(n).unwrap().bytes().len() as u64);
}

#[test]
fn gained_counts_the_writes_that_store_a_chunk_the_vault_had_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(100_000, 74);
    let start = vault.gained();

    let version = vault.write(&key, content.as_slice()).unwrap();
    let after_first = vault.gained();
    assert!(after_first > start);
    assert!(
        vault
            .places(&version)
            .unwrap()
            .iter()
            .all(|p| !p.is_empty())
    );

    // The same content again stores nothing new.
    vault.write(&key, content.as_slice()).unwrap();
    assert_eq!(vault.gained(), after_first);
}

#[test]
fn places_gives_every_pack_a_chunk_is_in_and_writes_count_only_those_adding_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let key = vault.new_file_key().unwrap();
    let content = noise(100_000, 72);
    let (fetched, transit) = vault
        .write_transit([(&key, content.as_slice())])
        .unwrap()
        .remove(0);
    let after_transit = vault.writes();

    // An unrelated save adds no pack to any chunk written before.
    let other = vault.new_file_key().unwrap();
    vault.write(&other, noise(50_000, 73).as_slice()).unwrap();
    assert_eq!(vault.writes(), after_transit);
    assert!(
        vault
            .places(&fetched)
            .unwrap()
            .iter()
            .all(|p| *p == transit)
    );

    // Writing the fetched Version into the Vault's own packs, as `fri get`
    // does, gives each chunk a second pack, and counts.
    let got = vault.write(&key, content.as_slice()).unwrap();
    assert_eq!(got, fetched);
    assert!(vault.writes() > after_transit);
    let own = vault.filling().unwrap();
    for packs in vault.places(&fetched).unwrap() {
        assert_eq!(packs, vec![transit[0], own].into_iter().collect::<Vec<_>>());
    }
}

#[test]
fn a_pack_cut_short_still_holds_the_versions_whose_chunks_end_before_the_cut() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::open(dir.path(), &LIBRARY_KEY).unwrap();
    let mut write = |seed| {
        let key = vault.new_file_key().unwrap();
        vault.write(&key, noise(1000, seed).as_slice()).unwrap()
    };
    let (first, last) = (write(1), write(2));
    vault.close().unwrap();
    assert_eq!(vault.packs(&first).unwrap(), vault.packs(&last).unwrap());
    let pack = vault.pack(vault.packs(&last).unwrap()[0]).unwrap();
    let maps = [vault.map().unwrap()];
    let whole = pack.bytes().len();
    // The bytes of the pack a Store holds, if it lists it, and which of the
    // two Versions it holds whole.
    for (held, expected) in [
        (Some(whole), [true, true]),
        (Some(whole - 1), [true, false]),
        (Some(0), [false, false]),
        (None, [false, false]),
    ] {
        let listed = |name: &str| held.filter(|_| name == pack.name()).map(|len| len as u64);
        let told = all_mapped_into(&[&first, &last], &maps, listed);
        assert_eq!(told, expected, "{held:?} of {whole} bytes");
        // Just those can be read from it.
        let read = [&first, &last].map(|version| {
            let bytes = |_: &str| Ok(held.map(|len| pack.bytes()[..len].to_vec()));
            read_packed(&LIBRARY_KEY, version, &maps, bytes, std::io::sink()).is_ok()
        });
        assert_eq!(read, expected, "{held:?} of {whole} bytes");
    }
}
