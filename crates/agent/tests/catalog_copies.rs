//! The Catalog kept as Copies in Stores, through a real Agent: once every
//! Device is gone, the Library key and one Store give back every File, its
//! Versions and their contents.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Fact, Files, LibraryId, LibraryRule, OpBatch, Origin, Placements,
    SystemClock, Versions,
};
use fridrive_protocol::{Client, Rule, socket_path};
use fridrive_store::{LocalDisk, PackMap, PackName, Store, catalog_copies};

struct RunningAgent {
    child: Child,
    socket: PathBuf,
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts an Agent that copies and puts the Catalog's Copies without
/// waiting.
async fn start(home: &Path) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .spawn()
            .unwrap(),
        socket: socket_path(home),
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(&agent.socket).await.is_err() {
        assert!(
            Instant::now() < deadline,
            "the Agent never opened its socket"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent
}

/// What a new Device makes of the Store in `disk` with the Library key
/// alone: the Catalog its Copies hold, and the maps to read packs with.
/// `founder` is the Device whose changes it takes in, as recovery will.
async fn from_the_store(disk: &Path, key: &[u8; 32], founder: [u8; 32]) -> (Catalog, Vec<PackMap>) {
    let marker = LocalDisk::id_in(disk).unwrap().unwrap();
    let store = LocalDisk::open(disk.to_owned(), &marker);
    let catalog = Catalog::open(
        Db::Memory,
        library_id(key),
        DeviceKey::from_bytes(&[42; 32]),
        Arc::new(SystemClock),
    )
    .unwrap();
    let founder = DeviceKey::from_bytes(&founder).device();
    catalog
        .record(Origin::User, vec![Fact::DeviceApproved { device: founder }])
        .await
        .unwrap();
    let mut maps = Vec::new();
    // Listed again when it fails: the Agent may delete an old Catalog Copy
    // between its being listed and its length read.
    let deadline = Instant::now() + Duration::from_secs(60);
    let found = loop {
        match catalog_copies(&store, key) {
            Ok(found) => break found,
            Err(e) => assert!(Instant::now() < deadline, "{e}"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    for copy in found.copies {
        let report = catalog
            .merge(OpBatch::from_bytes(&copy.catalog).unwrap())
            .await
            .unwrap();
        assert!(
            report.held_back.is_empty() && report.forged == 0,
            "{report:?}"
        );
        maps.push(copy.map);
    }
    (catalog, maps)
}

/// The contents of every Version of the File at `path`, oldest first, as
/// the Catalog and the packs in `disk` give them.
async fn versions_in_the_store(
    disk: &Path,
    key: &[u8; 32],
    founder: [u8; 32],
    path: &Path,
) -> Vec<Vec<u8>> {
    let (catalog, maps) = from_the_store(disk, key, founder).await;
    let Some(file) = (catalog.read(Files).unwrap().into_iter()).find(|f| f.path == path) else {
        return Vec::new();
    };
    let marker = LocalDisk::id_in(disk).unwrap().unwrap();
    let store = LocalDisk::open(disk.to_owned(), &marker);
    let mut contents = Vec::new();
    for version in catalog.read(Versions(file.file)).unwrap() {
        let version: fridrive_vault::Version = serde_json::from_slice(&version.content).unwrap();
        let mut out = Vec::new();
        let read = fridrive_vault::read_packed(
            key,
            &version,
            &maps,
            |name| {
                store
                    .get(&PackName::new(name).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())
            },
            &mut out,
        );
        if read.is_err() {
            // Its Copy is not in the Store, or not in its Catalog Copy, yet.
            return Vec::new();
        }
        contents.push(out);
    }
    contents
}

async fn until_the_store_holds(
    disk: &Path,
    key: &[u8; 32],
    founder: [u8; 32],
    path: &Path,
    expected: &[&[u8]],
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let held = versions_in_the_store(disk, key, founder, path).await;
        if held == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the Store holds {} Versions",
            held.len()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Waits until the Store's Catalog Copy records `copies` Copies of each of
/// `versions` Versions. The Store can give back a Version before then: its
/// packs are put before the Mover records the Copy, and the next Catalog
/// Copy follows that record.
async fn until_the_store_records_copies(
    disk: &Path,
    key: &[u8; 32],
    founder: [u8; 32],
    versions: usize,
    copies: usize,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (catalog, _) = from_the_store(disk, key, founder).await;
        let placements = catalog.read(Placements).unwrap();
        if placements.len() == versions && placements.iter().all(|p| p.stores.len() == copies) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the Store's Catalog Copy records {placements:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn after_every_device_is_lost_the_key_and_a_store_give_back_every_version() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (real.join("home"), real.join("watched"), real.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    let tax = watched.join("tax-return-2026.pdf");

    let agent = start(&home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(&tax, b"first draft").unwrap();
    client.add(&watched).await.unwrap();
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let founder: [u8; 32] = std::fs::read(home.join("keys/device.key"))
        .unwrap()
        .try_into()
        .unwrap();
    until_the_store_holds(&disk, &key, founder, &tax, &[b"first draft"]).await;

    // The Catalog's Copy follows the Catalog as it changes.
    std::fs::write(&tax, b"as filed").unwrap();
    until_the_store_holds(&disk, &key, founder, &tax, &[b"first draft", b"as filed"]).await;
    until_the_store_records_copies(&disk, &key, founder, 2, 2).await;
    // Only the changes are added, not the whole Catalog put each time: the
    // Rule is changed until its newest value is in a change added after
    // the whole Copy, and not in the whole Copy, so recovery below must
    // read the changes to give it.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut min_copies = 2;
    loop {
        // A Rule set to what it is changes nothing, so it goes 3, 2, 3...
        min_copies = 5 - min_copies;
        client
            .set_rule(Rule {
                min_copies,
                media: 1,
                offsite: 0,
            })
            .await
            .unwrap();
        while rule_in_the_store(&disk, &key, founder, false).await != Some(min_copies) {
            assert!(
                Instant::now() < deadline,
                "the Rule never reached the Store"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if rule_in_the_store(&disk, &key, founder, true).await != Some(min_copies) {
            break;
        }
        assert!(Instant::now() < deadline, "no Catalog Copy was added to");
    }

    // Every Device is lost.
    drop(client);
    drop(agent);
    assert_eq!(
        rule_in_the_store(&disk, &key, founder, false).await,
        Some(min_copies),
        "recovery reads the changes added to the whole Copy"
    );
    assert_ne!(
        rule_in_the_store(&disk, &key, founder, true).await,
        Some(min_copies)
    );
    std::fs::remove_dir_all(&home).unwrap();
    std::fs::remove_dir_all(&watched).unwrap();
    let (catalog, _) = from_the_store(&disk, &key, founder).await;
    let placements = catalog.read(Placements).unwrap();
    assert_eq!(placements.len(), 2);
    assert!(placements.iter().all(|p| p.stores.len() == 2));
    assert_eq!(
        versions_in_the_store(&disk, &key, founder, &tax).await,
        vec![b"first draft".to_vec(), b"as filed".to_vec()]
    );

    // Nothing in the Store is readable without the key.
    for entry in std::fs::read_dir(&disk).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        for plain in [&b"tax-return-2026"[..], b"first draft", b"as filed"] {
            assert!(!bytes.windows(plain.len()).any(|w| w == plain));
        }
    }
    let wrong = from_the_store_with_a_wrong_key(&disk);
    assert!(wrong.contains("Library key"), "{wrong}");
}

/// The Rule the Catalog Copies in `disk` give a new Device. With
/// `whole_only`, from a copy of the Store without the changes added after
/// each whole Copy (packs `catalog-<vault>-<generation>-<step>-...` whose
/// step is not 000).
async fn rule_in_the_store(
    disk: &Path,
    key: &[u8; 32],
    founder: [u8; 32],
    whole_only: bool,
) -> Option<u32> {
    let copied = tempfile::tempdir().unwrap();
    let from = if whole_only {
        for entry in std::fs::read_dir(disk).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let added = name.starts_with("catalog-") && name.split('-').nth(3) != Some("000");
            let kept = name == "fridrive-store" || name.ends_with(".pack");
            // A pack removed meanwhile is left out too.
            if kept && !added {
                let _ = std::fs::copy(disk.join(&name), copied.path().join(&name));
            }
        }
        copied.path()
    } else {
        disk
    };
    let (catalog, _) = from_the_store(from, key, founder).await;
    catalog.read(LibraryRule).unwrap().map(|r| r.min_copies)
}

fn from_the_store_with_a_wrong_key(disk: &Path) -> String {
    let marker = LocalDisk::id_in(disk).unwrap().unwrap();
    let store = LocalDisk::open(disk.to_owned(), &marker);
    catalog_copies(&store, &[1; 32]).unwrap_err().to_string()
}

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

/// The id of the Library whose root key is `key`, as the Agent derives it.
fn library_id(key: &[u8; 32]) -> LibraryId {
    let derived = blake3::derive_key("fridrive 2026 library id", key);
    LibraryId(derived[..16].try_into().unwrap())
}
