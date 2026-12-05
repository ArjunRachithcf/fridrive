//! A Device whose `library.sqlite` is restored from a backup while its keys
//! stay finds out, from another Device or from a Store, and takes a new
//! Device key on its own, through real Agents: no File or Version is lost,
//! nothing has to be approved again, and the old key and Catalog are kept.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_catalog::DeviceKey;
use fridrive_protocol::{Client, StoreEntry, Takeover, socket_path};
use fridrive_store::{LocalDisk, catalog_copies};

struct RunningAgent {
    child: Child,
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn start(home: &Path) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .spawn()
            .unwrap(),
    };
    client(home).await;
    agent
}

/// A client of the Agent for `home`, waiting while it (re)starts.
async fn client(home: &Path) -> Client {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(client) = Client::connect(&socket_path(home)).await {
            return client;
        }
        assert!(
            Instant::now() < deadline,
            "the Agent never opened its socket"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The paths of the Files the Agent for `home` lists, or none while it
/// cannot be asked, as while it starts again.
async fn listed(home: &Path) -> Vec<PathBuf> {
    let Ok(mut client) = Client::connect(&socket_path(home)).await else {
        return Vec::new();
    };
    match client.files().await {
        Ok(list) => list.files.into_iter().map(|f| f.path).collect(),
        Err(_) => Vec::new(),
    }
}

struct Dirs {
    _root: tempfile::TempDir,
    home: PathBuf,
    watched: PathBuf,
    disk: PathBuf,
}

fn dirs() -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (real.join("h"), real.join("watched"), real.join("disk"));
    for dir in [&home, &watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    Dirs {
        _root: root,
        home,
        watched,
        disk,
    }
}

/// The files SQLite keeps a Catalog in.
const DB_FILES: [&str; 3] = ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"];

/// Copies the Catalog in `home`, its Agent stopped, aside.
fn back_up(home: &Path) -> PathBuf {
    let backup = home.with_extension("backup");
    std::fs::create_dir(&backup).unwrap();
    for name in DB_FILES {
        if home.join(name).exists() {
            std::fs::copy(home.join(name), backup.join(name)).unwrap();
        }
    }
    backup
}

/// Puts the Catalog `back_up` copied in place again; the keys stay.
fn restore(home: &Path, backup: &Path) {
    for name in DB_FILES {
        let _ = std::fs::remove_file(home.join(name));
        if backup.join(name).exists() {
            std::fs::copy(backup.join(name), home.join(name)).unwrap();
        }
    }
}

fn device_of(home: &Path) -> String {
    let key: [u8; 32] = std::fs::read(home.join("keys/device.key"))
        .unwrap()
        .try_into()
        .unwrap();
    DeviceKey::from_bytes(&key).device().to_string()
}

/// The old Device's key and Catalog, kept in `retired/`.
fn assert_retired(home: &Path, old: &str) {
    let retired = home.join("retired").join(old);
    let key: [u8; 32] = std::fs::read(retired.join("device.key"))
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(DeviceKey::from_bytes(&key).device().to_string(), old);
    assert!(retired.join("library.sqlite").exists());
    assert!(!home.join("succeeding").exists());
}

#[tokio::test]
async fn a_device_restored_from_a_backup_takes_a_new_key_when_another_device_shows_it() {
    let (a, b) = (dirs(), dirs());
    let _a_agent = start(&a.home).await;
    let mut a_client = client(&a.home).await;
    a_client.init().await.unwrap();
    a_client.confirm_phrase().await.unwrap();
    let b_agent = start(&b.home).await;
    let mut b_client = client(&b.home).await;
    let ticket = a_client.invite().await.unwrap().ticket;
    let code = b_client.join(&ticket).await.unwrap().code;
    a_client.approve(&code).await.unwrap();
    b_client.join_finish().await.unwrap();
    drop(b_agent);
    let backup = back_up(&b.home);
    let old = device_of(&b.home);
    let old_key = std::fs::read(b.home.join("keys/device.key")).unwrap();

    // B saves a File, and A takes it in; then B's Catalog is restored.
    let b_agent = start(&b.home).await;
    let before = b.watched.join("before.txt");
    std::fs::write(&before, b"made before the backup was restored").unwrap();
    client(&b.home).await.add(&b.watched).await.unwrap();
    wait_until("A lists B's File", async || {
        listed(&a.home).await.contains(&before)
    })
    .await;
    drop(b_agent);
    restore(&b.home, &backup);

    // Restored, B may make changes under numbers it already used before A
    // shows it its own changes; then B takes a new key, and A approves it
    // on its own: each ends up with every File.
    let after = b.watched.join("after.txt");
    std::fs::write(&after, b"made after").unwrap();
    let b_agent = start(&b.home).await;
    wait_until("each Device lists every File", async || {
        let (on_a, on_b) = (listed(&a.home).await, listed(&b.home).await);
        [&before, &after]
            .iter()
            .all(|f| on_a.contains(f) && on_b.contains(f))
    })
    .await;
    let new = device_of(&b.home);
    assert_ne!(new, old);
    assert_retired(&b.home, &old);
    wait_until("A syncs with B's new key", async || {
        let status = client(&a.home).await.status().await.unwrap();
        status.devices == 2
            && status.syncs.len() == 1
            && status.syncs[0].device == new
            && status.syncs[0].last_sync_ms.is_some()
    })
    .await;
    let status = client(&a.home).await.status().await.unwrap();
    let vaults: Vec<_> = (status.stores.iter())
        .filter(|s| s.kind == StoreEntry::Vault)
        .filter_map(|s| s.device.clone())
        .collect();
    assert_eq!(
        status.takeovers,
        [Takeover {
            old: old.clone(),
            by: vec![new.clone()],
            chosen: Some(new.clone()),
        }],
        "A tells the user"
    );
    assert_eq!(vaults, [new], "B's Vault is reached by its new key");
    let status = client(&b.home).await.status().await.unwrap();
    assert_eq!(status.devices, 2);
    let own_vaults = (status.stores.iter())
        .filter(|s| s.kind == StoreEntry::Vault && s.device.is_none())
        .count();
    assert_eq!(own_vaults, 1, "B still has its Vault: {status:?}");

    // The same backup restored again, old key and all: A tells B its key
    // was retired, and B stops rather than record what never syncs.
    drop(b_agent);
    restore(&b.home, &backup);
    std::fs::write(b.home.join("keys/device.key"), &old_key).unwrap();
    stops_asking_to_join_again(&b.home).await;
}

#[tokio::test]
async fn a_device_restored_from_a_backup_takes_a_new_key_when_a_store_shows_it() {
    let d = dirs();
    let agent = start(&d.home).await;
    let mut c = client(&d.home).await;
    c.init().await.unwrap();
    c.confirm_phrase().await.unwrap();
    c.add_store(&d.disk, true).await.unwrap();
    drop(agent);
    let backup = back_up(&d.home);
    let old = device_of(&d.home);

    // A File saved once the backup was made, in the Store's Catalog Copy.
    let agent = start(&d.home).await;
    let saved = d.watched.join("saved.txt");
    std::fs::write(&saved, b"in the Store's Catalog Copy only").unwrap();
    client(&d.home).await.add(&d.watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(d.home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let needle = saved.as_os_str().as_encoded_bytes().to_vec();
    wait_until("the Store's Catalog Copy holds the File", async || {
        let marker = LocalDisk::id_in(&d.disk).unwrap().unwrap();
        let store = LocalDisk::open(d.disk.clone(), &marker);
        let Ok(found) = catalog_copies(&store, &key) else {
            return false;
        };
        (found.copies.iter()).any(|c| c.catalog.windows(needle.len()).any(|w| w == needle))
    })
    .await;
    drop(agent);
    restore(&d.home, &backup);

    let _agent = start(&d.home).await;
    wait_until("the Device takes a new key", async || {
        device_of(&d.home) != old
    })
    .await;
    wait_until("the File is listed again", async || {
        listed(&d.home).await.contains(&saved)
    })
    .await;
    assert_retired(&d.home, &old);
    let status = client(&d.home).await.status().await.unwrap();
    assert_eq!(status.devices, 1);
    assert!(
        status.stores.iter().all(|s| s.device.is_none()),
        "every Store is still this Device's: {status:?}"
    );
    assert_eq!(status.takeovers.len(), 1);
}

#[tokio::test]
async fn a_backup_restored_again_with_its_old_key_stops_rather_than_take_over_twice() {
    let d = dirs();
    let agent = start(&d.home).await;
    let mut c = client(&d.home).await;
    c.init().await.unwrap();
    c.confirm_phrase().await.unwrap();
    c.add_store(&d.disk, true).await.unwrap();
    drop(agent);
    let backup = back_up(&d.home);
    let old = device_of(&d.home);
    let old_key = std::fs::read(d.home.join("keys/device.key")).unwrap();
    let key: [u8; 32] = std::fs::read(d.home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();

    // Restored once: the Device takes over under a new key, and the
    // Store's Catalog Copy then holds that claim.
    let agent = start(&d.home).await;
    let saved = d.watched.join("saved.txt");
    std::fs::write(&saved, b"saved").unwrap();
    client(&d.home).await.add(&d.watched).await.unwrap();
    let needle = saved.as_os_str().as_encoded_bytes().to_vec();
    let copy_holds = async |needle: &[u8]| {
        let marker = LocalDisk::id_in(&d.disk).unwrap().unwrap();
        let store = LocalDisk::open(d.disk.clone(), &marker);
        let Ok(found) = catalog_copies(&store, &key) else {
            return false;
        };
        (found.copies.iter()).any(|c| c.catalog.windows(needle.len()).any(|w| w == needle))
    };
    wait_until("the Store's Catalog Copy holds the File", async || {
        copy_holds(&needle).await
    })
    .await;
    drop(agent);
    restore(&d.home, &backup);
    let mut agent = start(&d.home).await;
    wait_until("the Device takes a new key", async || {
        device_of(&d.home) != old
    })
    .await;
    let new = DeviceKey::from_bytes(
        &std::fs::read(d.home.join("keys/device.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    )
    .device();
    wait_until("the Store's Catalog Copy holds the claim", async || {
        copy_holds(&new.0).await
    })
    .await;
    let _ = agent.child.kill();
    let _ = agent.child.wait();

    // Restored again, old key and all.
    drop(agent);
    restore(&d.home, &backup);
    std::fs::write(d.home.join("keys/device.key"), &old_key).unwrap();
    stops_asking_to_join_again(&d.home).await;
    // Nothing was deleted or replaced.
    assert_eq!(
        std::fs::read(d.home.join("keys/device.key")).unwrap(),
        old_key
    );
    assert!(d.home.join("library.sqlite").exists());
    assert_retired(&d.home, &old);
}

/// Starts the Agent for `home` and waits until it stops, failing, having
/// said the Device must join the Library again.
async fn stops_asking_to_join_again(home: &Path) {
    let mut agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = agent.child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the Agent never stopped");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(!status.success());
    let mut said = String::new();
    std::io::Read::read_to_string(agent.child.stderr.as_mut().unwrap(), &mut said).unwrap();
    assert!(said.contains("join the Library again"), "{said}");
}
