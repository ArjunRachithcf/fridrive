//! Every Store behaves the same through `put`, `get`, `delete` and `list`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fridrive_store::{
    Error, Fake, Listed, LocalDisk, Pack, PackName, ProtonCli, ProtonDrive, Store,
};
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
    created.usable().unwrap();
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

/// Files named as packs in the folder `root`, by name.
fn pack_files(root: &Path, names: std::ops::Range<u32>) -> Vec<PackName> {
    names
        .map(|n| {
            let name = PackName::new(format!("p{n:04}")).unwrap();
            std::fs::write(root.join(format!("{name}.pack")), b"pack").unwrap();
            name
        })
        .collect()
}

#[test]
fn packs_deleted_while_a_disk_is_listed_never_fail_the_listing_nor_hide_the_others() {
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    let kept = pack_files(disk.path(), 0..20);
    for _ in 0..10 {
        let deleted = pack_files(disk.path(), 100..500);
        std::thread::scope(|s| {
            let deleting = s.spawn(|| deleted.iter().for_each(|n| store.delete(n).unwrap()));
            while !deleting.is_finished() {
                let listed = names(&store);
                assert!(kept.iter().all(|n| listed.contains(n)), "{listed:?}");
            }
        });
        assert_eq!(names(&store), kept);
    }
}

#[test]
fn a_disk_that_goes_away_while_it_is_listed_is_never_listed_empty_or_short() {
    let (_mount, root, away) = disk();
    let store = LocalDisk::create(root.clone(), ID).unwrap();
    let kept = pack_files(&root, 0..20);
    std::thread::scope(|s| {
        // Unplugged, its mountpoint left empty, and plugged in, over and
        // over.
        let unplugging = s.spawn(|| {
            for _ in 0..20_000 {
                std::fs::rename(&root, &away).unwrap();
                std::fs::create_dir(&root).unwrap();
                std::fs::remove_dir(&root).unwrap();
                std::fs::rename(&away, &root).unwrap();
            }
        });
        while !unplugging.is_finished() {
            if let Ok(listed) = store.list() {
                let listed = sorted(listed.into_iter().map(|l| l.name).collect());
                assert_eq!(listed, kept);
            }
        }
    });
    assert_eq!(names(&store), kept);
}

#[test]
fn a_disk_that_takes_no_writes_is_not_usable_though_it_is_there() {
    use std::os::unix::fs::PermissionsExt;
    let disk = tempfile::tempdir().unwrap();
    let store = LocalDisk::create(disk.path().to_owned(), ID).unwrap();
    store.usable().unwrap();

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
    for failed in [store.writable(), store.usable()] {
        let err = failed.unwrap_err().to_string();
        assert!(err.contains("takes no writes"), "{err}");
    }

    // Writes work again: it is usable again.
    std::fs::set_permissions(disk.path(), writable).unwrap();
    store.writable().unwrap();
    store.usable().unwrap();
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

/// A fake Proton Drive account, and a CLI that reaches it, standing in for
/// `proton-drive`: no test reaches a real account. Signed in unless
/// `signed_in` is false.
fn proton_account(signed_in: bool) -> (tempfile::TempDir, ProtonCli) {
    let account = tempfile::tempdir().unwrap();
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-proton-drive");
    let cli = account.path().join("proton-drive");
    std::os::unix::fs::symlink(fake, &cli).unwrap();
    if signed_in {
        std::fs::write(account.path().join("signed-in"), b"").unwrap();
    }
    let cli = ProtonCli {
        program: cli,
        transfers: account.path().join("transfers"),
        stop: Default::default(),
    };
    (account, cli)
}

const PROTON_FOLDER: &str = "/my-files/FriDrive";

#[test]
fn a_proton_store_behaves_as_a_store() {
    let (_account, cli) = proton_account(true);
    behaves_as_a_store(&ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap());
}

#[test]
fn a_proton_store_rides_out_a_network_outage() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let offline = account.path().join("offline");
    rides_out_an_outage(&store, &|| std::fs::write(&offline, b"").unwrap(), &|| {
        std::fs::remove_file(&offline).unwrap()
    });
}

#[test]
fn a_proton_store_holds_its_marker_and_pack_files_in_its_folder() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli.clone(), PROTON_FOLDER, ID).unwrap();
    store.reach().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    store.put(&small).unwrap();
    let folder = account.path().join("drive/my-files/FriDrive");
    let mut files: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        files,
        vec![
            format!("{}.pack", small.name()),
            "fridrive-store".to_owned()
        ]
    );
    assert_eq!(
        std::fs::read(folder.join("fridrive-store")).unwrap(),
        ID.as_bytes()
    );

    // Made again, it is the same Store; another Store's folder is refused.
    ProtonDrive::create(cli.clone(), PROTON_FOLDER, ID).unwrap();
    let err = ProtonDrive::create(cli.clone(), PROTON_FOLDER, "another")
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("another Store"), "{err}");
    let err = ProtonDrive::open(cli, PROTON_FOLDER, "another")
        .reach()
        .unwrap_err()
        .to_string();
    assert!(err.contains("another Store"), "{err}");

    // A pack removed goes to Proton's trash, never deleted for good.
    store.delete(&PackName::of(&small).unwrap()).unwrap();
    assert_eq!(names(&store), vec![]);
    assert_eq!(
        std::fs::read_dir(account.path().join("trash"))
            .unwrap()
            .count(),
        1
    );
}

/// The commands the fake CLI ran, one line each.
fn calls(account: &tempfile::TempDir) -> Vec<String> {
    std::fs::read_to_string(account.path().join("calls"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn several_packs_go_to_proton_in_one_upload() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, large) = packs(vault.path());
    let (one, two, _dirs) = twins();
    store.put(&one).unwrap();
    let before = calls(&account).len();

    let put = store.put_all(&[small.clone(), large.clone(), two]);
    assert!(put[0].is_ok() && put[1].is_ok(), "{put:?}");
    // Only the pack whose name holds another is refused.
    let one_name = PackName::of(&one).unwrap();
    assert!(
        matches!(&put[2], Err(Error::Differs(n)) if *n == one_name),
        "{put:?}"
    );
    let uploads: Vec<String> = calls(&account)[before..]
        .iter()
        .filter(|c| c.starts_with("filesystem upload"))
        .cloned()
        .collect();
    assert_eq!(uploads.len(), 1, "{uploads:?}");
    assert_eq!(uploads[0].matches(".pack").count(), 3, "{uploads:?}");
    for pack in [&small, &large] {
        let name = PackName::of(pack).unwrap();
        assert_eq!(store.get(&name).unwrap().as_deref(), Some(pack.bytes()));
    }

    // All there already: one upload that moves nothing, each checked.
    let again = store.put_all(&[small, large]);
    assert!(again.iter().all(Result::is_ok), "{again:?}");

    // An upload that fails some files, as on an account with no room
    // left, fails each pack it carried, even one that was there.
    std::fs::write(account.path().join("full"), b"").unwrap();
    let four = pack_of(
        &mut Vault::open(vault.path(), &LIBRARY_KEY).unwrap(),
        b"four",
    );
    let failed = store.put_all(&[one.clone(), four]);
    for put in &failed {
        assert!(
            matches!(put, Err(Error::Failed(why)) if why.contains("Insufficient storage")),
            "{failed:?}"
        );
    }
    std::fs::remove_file(account.path().join("full")).unwrap();

    // A failure fails each pack of the upload.
    std::fs::write(account.path().join("offline"), b"").unwrap();
    let three = pack_of(
        &mut Vault::open(vault.path(), &LIBRARY_KEY).unwrap(),
        b"three",
    );
    let failed = store.put_all(&[three]);
    assert!(
        matches!(&failed[0], Err(Error::Failed(why)) if why.contains("offline")),
        "{failed:?}"
    );
}

#[test]
fn a_proton_folder_emptied_or_removed_is_never_taken_for_the_store() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    store.put(&small).unwrap();
    let folder = account.path().join("drive/my-files/FriDrive");

    // Emptied, or made again by someone: it has no marker.
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::create_dir(&folder).unwrap();
    let err = store.list().unwrap_err().to_string();
    assert!(err.contains("not in Proton Drive"), "{err}");
    assert!(store.reach().is_err());

    // Removed: nothing is put, and the folder is never made again.
    std::fs::remove_dir(&folder).unwrap();
    for failed in [
        store.list().err(),
        store.put(&small).err(),
        store.get(&PackName::of(&small).unwrap()).err(),
        store.delete(&PackName::of(&small).unwrap()).err(),
        store.reach().err(),
    ] {
        let err = failed
            .expect("a missing folder is not the Store")
            .to_string();
        assert!(err.contains("not in Proton Drive"), "{err}");
    }
    assert!(!folder.exists());
}

#[test]
fn a_signed_out_proton_store_says_to_sign_in() {
    let (account, cli) = proton_account(false);
    let err = ProtonDrive::create(cli.clone(), PROTON_FOLDER, ID)
        .err()
        .unwrap();
    assert!(matches!(err, Error::SignedOut), "{err}");
    assert!(err.to_string().contains("proton-drive auth login"), "{err}");

    // Signed in again, it is made, also where a try signed out midway left
    // the folder made without its marker, so the call can be made again.
    std::fs::create_dir_all(account.path().join("drive/my-files/FriDrive")).unwrap();
    std::fs::write(account.path().join("signed-in"), b"").unwrap();
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    assert_eq!(
        std::fs::read(
            account
                .path()
                .join("drive/my-files/FriDrive/fridrive-store")
        )
        .unwrap(),
        ID.as_bytes()
    );
    std::fs::remove_file(account.path().join("signed-in")).unwrap();
    assert!(matches!(store.list(), Err(Error::SignedOut)));
}

#[test]
fn a_proton_store_needs_a_folder_inside_a_section_whose_parent_is_there() {
    let (_account, cli) = proton_account(true);
    for bad in [
        "",
        "/",
        "/my-files",
        "my-files/FriDrive",
        "/my-files/",
        "/my-files//x",
        "/my-files/../x",
    ] {
        assert!(
            ProtonDrive::create(cli.clone(), bad, ID).is_err(),
            "{bad:?}"
        );
    }
    let err = ProtonDrive::create(cli.clone(), "/my-files/missing/FriDrive", ID)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("missing"), "{err}");
    assert!(ProtonDrive::create(cli, "/my-files/a/../b", ID).is_err());
}

#[test]
fn a_missing_proton_cli_is_said_so() {
    let (_account, mut cli) = proton_account(true);
    cli.program = "/nonexistent/proton-drive".into();
    let store = ProtonDrive::open(cli, PROTON_FOLDER, ID);
    let err = store.list().unwrap_err().to_string();
    assert!(err.contains("is it installed"), "{err}");
}

#[test]
fn a_proton_cli_that_says_a_lot_as_it_fails_is_quoted_only_so_far() {
    use std::os::unix::fs::PermissionsExt;
    let (account, mut cli) = proton_account(true);
    cli.program = account.path().join("wordy");
    let wordy =
        "#!/bin/bash\necho Error: it broke >&2\nhead -c 2000000 /dev/zero | tr '\\0' x\nexit 1\n";
    std::fs::write(&cli.program, wordy).unwrap();
    std::fs::set_permissions(&cli.program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let store = ProtonDrive::open(cli, PROTON_FOLDER, ID);
    let err = store.list().unwrap_err().to_string();
    assert!(err.contains("Error: it broke; xxx"), "{err}");
    assert!(err.len() < 3000, "{} bytes", err.len());
}

/// Waits until the fake CLI ran `n` calls starting with `what`.
fn called(account: &tempfile::TempDir, what: &str, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while calls(account)
        .iter()
        .filter(|c| c.starts_with(what))
        .count()
        < n
    {
        assert!(Instant::now() < deadline, "never called: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_proton_call_told_to_stop_ends_alone_and_tells_nothing_of_the_store() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli.clone(), PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, large) = packs(vault.path());
    store.put(&small).unwrap();
    let name = PackName::of(&small).unwrap();
    let held = |what: &str| std::fs::write(account.path().join(what), b"").unwrap();

    type Call = Box<dyn Fn(&ProtonDrive) -> Option<Error> + Send>;
    let (got, listed_name) = (name.clone(), name.clone());
    let hanging: [(&str, &str, Call); 3] = [
        (
            "hold",
            "filesystem upload",
            Box::new(move |s| s.put(&large).err()),
        ),
        ("hang", "filesystem list", Box::new(|s| s.list().err())),
        (
            "hang-download",
            "filesystem download",
            Box::new(move |s| s.get(&got).err()),
        ),
    ];
    for (file, what, call) in hanging {
        held(file);
        let before = calls(&account)
            .iter()
            .filter(|c| c.starts_with(what))
            .count();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = store.stopped_by(stop.clone());
        let ending = std::thread::spawn(move || call(&stopped));
        // Another call, which nothing stops.
        let other = ProtonDrive::open(cli.clone(), PROTON_FOLDER, ID);
        let going_on = std::thread::spawn(move || match what {
            "filesystem list" => other.list().map(drop),
            _ => other.reach(),
        });
        called(&account, what, before + 1);
        stop.store(true, Ordering::Relaxed);
        let ended = ending.join().unwrap();
        assert!(matches!(ended, Some(Error::Stopped)), "{what}: {ended:?}");
        std::fs::remove_file(account.path().join(file)).unwrap();
        going_on.join().unwrap().unwrap();
    }
    assert_eq!(std::fs::read_dir(&cli.transfers).unwrap().count(), 0);

    // Told so before, no call starts the CLI.
    let before = calls(&account).len();
    cli.stop.store(true, Ordering::Relaxed);
    for ended in [
        store.put(&small).err(),
        store.get(&name).err(),
        store.delete(&listed_name).err(),
        store.list().err(),
        store.reach().err(),
        ProtonDrive::id_in(cli.clone(), PROTON_FOLDER).err(),
        ProtonDrive::create(cli.clone(), PROTON_FOLDER, ID).err(),
    ] {
        assert!(matches!(ended, Some(Error::Stopped)), "{ended:?}");
    }
    assert_eq!(calls(&account).len(), before);
}

#[test]
fn a_proton_call_whose_cli_a_signal_ended_just_before_the_stop_counts_as_stopped() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    for how in ["signal", "exit"] {
        std::fs::write(account.path().join("ended-by"), how).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = store.stopped_by(stop.clone());
        let before = (calls(&account).iter())
            .filter(|c| c.starts_with("filesystem list"))
            .count();
        let ending = std::thread::spawn(move || stopped.list().err());
        called(&account, "filesystem list", before + 1);
        // Told to stop a moment later, unless the call gave up before.
        let since = Instant::now();
        while !ending.is_finished() && since.elapsed() < Duration::from_millis(300) {
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.store(true, Ordering::Relaxed);
        let ended = ending.join().unwrap();
        assert!(matches!(ended, Some(Error::Stopped)), "{how}: {ended:?}");

        // Not told to, it is a failure as any other.
        assert!(matches!(store.list(), Err(Error::Failed(_))), "{how}");
    }
}

#[test]
fn a_proton_upload_reported_in_a_way_not_understood_never_counts_as_put() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    std::fs::write(account.path().join("odd"), b"").unwrap();
    let err = store.put(&small).unwrap_err().to_string();
    assert!(err.contains("does not understand"), "{err}");
}

#[test]
fn a_proton_upload_reported_done_but_not_there_whole_never_counts_as_put() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, large) = packs(vault.path());
    let (one, _, _dirs) = twins();
    let before = calls(&account).len();

    // Cut short: each pack of the upload fails, each checked by a look at
    // its own file, not a listing of the folder, and goes to the trash.
    std::fs::write(account.path().join("short"), b"").unwrap();
    let put = store.put_all(&[small.clone(), large.clone()]);
    for put in &put {
        assert!(
            matches!(put, Err(Error::Failed(why)) if why.contains("trash")),
            "{put:?}"
        );
    }
    let ran = &calls(&account)[before..];
    assert_eq!(
        ran.iter()
            .filter(|c| c.starts_with("filesystem list"))
            .count(),
        0,
        "{ran:?}"
    );
    assert_eq!(
        ran.iter()
            .filter(|c| c.starts_with("filesystem info"))
            .count(),
        2,
        "{ran:?}"
    );
    assert_eq!(names(&store), vec![]);
    let trashed = std::fs::read_dir(account.path().join("trash"))
        .unwrap()
        .count();
    assert_eq!(trashed, 2);

    // Put again once uploads arrive whole, they are there.
    std::fs::remove_file(account.path().join("short")).unwrap();
    let put = store.put_all(&[small.clone(), large.clone()]);
    assert!(put.iter().all(Result::is_ok), "{put:?}");
    for pack in [&small, &large] {
        let name = PackName::of(pack).unwrap();
        assert_eq!(store.get(&name).unwrap().as_deref(), Some(pack.bytes()));
    }

    // Never finished: it fails, with nothing to trash, and is put again.
    std::fs::write(account.path().join("lost"), b"").unwrap();
    let err = store.put(&one).unwrap_err();
    assert!(
        matches!(&err, Error::Failed(why) if why.contains("no file")),
        "{err}"
    );
    std::fs::remove_file(account.path().join("lost")).unwrap();
    store.put(&one).unwrap();
    assert_eq!(store.list().unwrap().len(), 3);
}

#[test]
fn a_fresh_proton_upload_that_cannot_be_told_apart_fails_and_is_never_trashed() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    // No finished upload shown, as from a CLI that reports otherwise.
    std::fs::write(account.path().join("draft"), b"").unwrap();
    let err = store.put(&small).unwrap_err();
    assert!(
        matches!(&err, Error::Failed(why) if why.contains("no finished upload")),
        "{err}"
    );
    assert_eq!(
        std::fs::read_dir(account.path().join("trash"))
            .unwrap()
            .count(),
        0
    );
    // Put again, the upload skips the file and meets it as before.
    let name = PackName::of(&small).unwrap();
    assert!(matches!(store.put(&small), Err(Error::Differs(n)) if n == name));
    std::fs::remove_file(account.path().join("draft")).unwrap();
    store.put(&small).unwrap();
}

#[test]
fn a_proton_file_with_no_finished_upload_is_never_taken_for_the_pack() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    store.put(&small).unwrap();
    // As a file whose upload has not finished: no active revision.
    std::fs::write(account.path().join("draft"), b"").unwrap();
    let name = PackName::of(&small).unwrap();
    assert!(matches!(store.put(&small), Err(Error::Differs(n)) if n == name));
    std::fs::remove_file(account.path().join("draft")).unwrap();
    store.put(&small).unwrap();
}

#[test]
fn a_proton_pack_without_a_finished_upload_is_listed_as_not_held() {
    let (account, cli) = proton_account(true);
    let store = ProtonDrive::create(cli, PROTON_FOLDER, ID).unwrap();
    let vault = tempfile::tempdir().unwrap();
    let (small, _) = packs(vault.path());
    store.put(&small).unwrap();
    std::fs::write(account.path().join("draft"), b"").unwrap();
    assert!(store.list().unwrap().is_empty());
    std::fs::remove_file(account.path().join("draft")).unwrap();
    assert_eq!(store.list().unwrap().len(), 1);
}
