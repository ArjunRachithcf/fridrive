//! The Planner and Mover meeting the Rule, through a real Agent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Fact, LibraryId, Origin, Placements, SystemClock, VersionId, Versions,
};
use fridrive_protocol::{
    Alert, AlertKind, Client, ClientError, CostOf, Reason, Rule, StoreEntry, socket_path,
};

struct RunningAgent {
    child: Child,
    socket: PathBuf,
}

/// Kills the Agent outright, as a crash or power cut would.
impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts an Agent that closes the pack being filled as soon as a move
/// needs it, so small Versions are copied without waiting, and checks its
/// Stores often.
async fn start(home: &Path) -> RunningAgent {
    start_with(home, &[]).await
}

/// Starts an Agent as `start` does, with `envs` set besides.
async fn start_with(home: &Path, envs: &[(&str, &str)]) -> RunningAgent {
    start_logging(home, envs, Stdio::inherit()).await
}

/// Starts an Agent as `start_with` does, its log going to `log`.
async fn start_logging(home: &Path, envs: &[(&str, &str)], log: Stdio) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CHECK_MS", "100")
            .envs(envs.iter().copied())
            .stderr(log)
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

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

/// A home for the Agent, a folder to watch and a folder for a Store.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (real.join("home"), real.join("watched"), real.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    (root, home, watched, disk)
}

/// Deterministic incompressible bytes.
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

/// How many Copies each Version has, as the Catalog records them.
fn copies(home: &Path) -> Vec<usize> {
    let catalog = Catalog::open(
        Db::File(home.join("library.sqlite")),
        library_id(home),
        DeviceKey::from_bytes(&[0; 32]),
        Arc::new(SystemClock),
    )
    .unwrap();
    let placements = catalog.read(Placements).unwrap();
    placements.iter().map(|p| p.stores.len()).collect()
}

/// Waits until every one of `versions` Versions has `n` Copies.
async fn every_version_has(home: &Path, versions: usize, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let now = copies(home);
        if now.len() == versions && now.iter().all(|&c| c == n) {
            return;
        }
        assert!(Instant::now() < deadline, "Copies are still {now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The files in `dir` ending in `ext`, by name, leaving out the Catalog's
/// Copies.
fn files(dir: &Path, ext: &str) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_str().unwrap().ends_with(ext))
        .filter(|p| {
            !p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("catalog-")
        })
        // The Agent may remove or replace a file between listing and
        // reading it: one gone is left out, as if listed a moment later.
        .filter_map(|p| {
            let name = p.file_name().unwrap().to_str().unwrap().to_owned();
            match std::fs::read(&p) {
                Ok(bytes) => Some((name, bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => panic!("cannot read {}: {e}", p.display()),
            }
        })
        .collect()
}

/// Every pack in the Store is whole: byte for byte the Vault's pack of
/// that number. With `all`, the Store holds every pack the Vault has.
fn store_packs_are_whole(home: &Path, disk: &Path, all: bool) {
    let vault: BTreeMap<String, Vec<u8>> = files(&home.join("vault/packs"), ".pack")
        .into_iter()
        .map(|(name, bytes)| (name.trim_end_matches(".pack").to_owned(), bytes))
        .collect();
    let store: BTreeMap<String, Vec<u8>> = files(disk, ".pack")
        .into_iter()
        .map(|(name, bytes)| {
            let (_vault_id, n) = name.trim_end_matches(".pack").split_once('-').unwrap();
            (n.to_owned(), bytes)
        })
        .collect();
    if all {
        assert_eq!(
            store.keys().collect::<Vec<_>>(),
            vault.keys().collect::<Vec<_>>()
        );
    }
    for (n, bytes) in &store {
        assert!(bytes == &vault[n], "pack {n} in the Store is not whole");
    }
}

#[tokio::test]
async fn with_two_stores_and_a_rule_of_two_every_version_ends_up_with_two_copies() {
    let (_root, home, watched, disk) = dirs();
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

    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    std::fs::write(watched.join("photo.jpg"), noise(20_000_000, 1)).unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 2, 2).await;

    // A Version made later is copied too.
    std::fs::write(watched.join("tax.pdf"), b"second").unwrap();
    every_version_has(&home, 3, 2).await;
    store_packs_are_whole(&home, &disk, true);
}

#[tokio::test]
async fn killing_the_agent_mid_copy_loses_nothing_and_the_next_run_finishes() {
    let (_root, home, watched, disk) = dirs();
    for (i, name) in ["a.mov", "b.mov"].iter().enumerate() {
        std::fs::write(watched.join(name), noise(20_000_000, i as u64 + 1)).unwrap();
    }
    let agent = start(&home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add(&watched).await.unwrap();
    client.add_store(&disk, true).await.unwrap();

    // The Rule starts the copying; the Agent is killed once it is under way.
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while files(&disk, ".pack").is_empty() && files(&disk, ".partial").is_empty() {
        assert!(Instant::now() < deadline, "copying never started");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    drop(client);
    drop(agent);
    // A pack cut off mid-write is never there under its own name. On most
    // disks the kill lands before any Copy is recorded; on a very fast one
    // copying may get further, and the rest of the test still holds.
    store_packs_are_whole(&home, &disk, false);

    let _agent = start(&home).await;
    every_version_has(&home, 2, 2).await;
    store_packs_are_whole(&home, &disk, true);
}

#[tokio::test]
async fn a_disk_that_is_not_connected_is_passed_over_for_one_that_is() {
    let (_root, home, watched, unplugged) = dirs();
    let plugged = unplugged.with_file_name("plugged");
    std::fs::create_dir(&plugged).unwrap();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&unplugged, true).await.unwrap();
    client.add_store(&plugged, true).await.unwrap();
    // Its mountpoint is left as an empty folder.
    std::fs::remove_dir_all(&unplugged).unwrap();
    std::fs::create_dir(&unplugged).unwrap();

    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    client.add(&watched).await.unwrap();

    every_version_has(&home, 1, 2).await;
    assert_eq!(files(&plugged, ".pack").len(), 1);
    assert!(files(&unplugged, ".pack").is_empty());
}

#[tokio::test]
async fn a_store_holding_a_different_pack_is_passed_over_for_that_version() {
    let (_root, home, watched, a) = dirs();
    let b = a.with_file_name("b");
    std::fs::create_dir(&b).unwrap();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add_store(&a, true).await.unwrap();
    client.add_store(&b, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 1, 2).await;
    let packs: Vec<String> = files(&a, ".pack").into_keys().collect();
    assert_eq!(packs.len(), 1, "one pack in the first Store");

    // The next pack's name already holds something else in the first Store.
    let next = packs[0].replace("-00000001.pack", "-00000002.pack");
    std::fs::write(a.join(&next), b"not that pack").unwrap();
    std::fs::write(watched.join("photo.jpg"), b"second").unwrap();

    every_version_has(&home, 2, 2).await;
    assert!(files(&b, ".pack").contains_key(&next));
    // Many checks later, the foreign file is still left alone.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(std::fs::read(a.join(&next)).unwrap(), b"not that pack");
    assert_eq!(copies(&home), vec![2, 2]);
}

/// Damages one pack in place in the Store with `damage`, and waits for the
/// Agent to find it and put it back whole, without being told.
async fn a_damaged_pack_is_put_back(damage: fn(&mut Vec<u8>)) {
    let (_root, home, watched, disk) = dirs();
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
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    std::fs::write(watched.join("photo.jpg"), noise(20_000_000, 1)).unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 2, 2).await;
    let before = files(&disk, ".pack");
    assert!(before.len() >= 2, "{:?}", before.keys());

    // The last pack by name, so the checks reach it after the others.
    let (name, bytes) = before.iter().next_back().unwrap();
    let mut bytes = bytes.clone();
    damage(&mut bytes);
    std::fs::write(disk.join(name), &bytes).unwrap();

    let deadline = Instant::now() + Duration::from_secs(60);
    while files(&disk, ".pack") != before {
        assert!(Instant::now() < deadline, "{name} was never put back");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    every_version_has(&home, 2, 2).await;
    store_packs_are_whole(&home, &disk, true);
}

/// Waits for the Alert that the Vault is damaged where no Store held it
/// whole, and returns it.
async fn vault_damaged_alert(client: &mut Client) -> Alert {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = client.status().await.unwrap();
        if let Some(alert) = (status.alerts.iter()).find(|a| a.kind == AlertKind::VaultDamaged) {
            return alert.clone();
        }
        assert!(
            Instant::now() < deadline,
            "no Alert of the damaged Vault: {:?}",
            status.alerts
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The Agent's settings for the tests of a damaged Vault: the disks are
/// asked about often, and what waits is tried again soon.
const MENDING: [(&str, &str); 2] = [("FRIDRIVE_REACH_MS", "100"), ("FRIDRIVE_RETRY_MS", "300")];

/// Saves three small Files into one pack before there is a Store, then
/// adds `disk` as a Store with a Rule of two, so the pack is given out to
/// it. Returns the contents, by name and in the order the pack holds them,
/// the Vault's pack and its bytes.
async fn three_versions_in_a_given_pack(
    client: &mut Client,
    home: &Path,
    watched: &Path,
    disk: &Path,
) -> (Vec<(PathBuf, Vec<u8>)>, PathBuf, Vec<u8>) {
    client.init().await.unwrap();
    let contents: Vec<(PathBuf, Vec<u8>)> = (1..=3)
        .map(|i| (watched.join(format!("{i}.pdf")), noise(100_000, i)))
        .collect();
    client.add(watched).await.unwrap();
    // One after another, so the pack holds them in this order: a folder
    // may list its files in any.
    for (i, (path, content)) in contents.iter().enumerate() {
        std::fs::write(path, content).unwrap();
        every_version_has(home, i + 1, 1).await;
    }
    client.add_store(disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    every_version_has(home, 3, 2).await;
    let [(name, whole)] = &files(disk, ".pack").into_iter().collect::<Vec<_>>()[..] else {
        panic!("one pack in the Store")
    };
    let (_vault_id, n) = name.split_once('-').unwrap();
    let in_vault = home.join("vault/packs").join(n);
    assert_eq!(&std::fs::read(&in_vault).unwrap(), whole);
    (contents, in_vault, whole.clone())
}

/// Damages `pack` under every one of the three Versions, as a bad sector
/// would.
fn damage_under_every_version(pack: &Path, whole: &[u8]) {
    let mut damaged = whole.to_vec();
    for at in [10, 150_000, 250_000] {
        damaged[at] ^= 0xff;
    }
    std::fs::write(pack, &damaged).unwrap();
}

/// Each of `contents` reads back whole with `get`.
async fn every_version_reads_whole(
    client: &mut Client,
    contents: &[(PathBuf, Vec<u8>)],
    out: &Path,
) {
    std::fs::create_dir_all(out).unwrap();
    for (i, (path, content)) in contents.iter().enumerate() {
        let to = out.join(format!("{i}"));
        client.get(path, &to).await.unwrap();
        assert_eq!(&std::fs::read(&to).unwrap(), content);
    }
}

/// Waits until the Copies of the Versions, sorted, are `want`.
async fn copies_are(home: &Path, want: &[usize]) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut now = copies(home);
        now.sort();
        if now == want {
            return;
        }
        assert!(Instant::now() < deadline, "Copies are still {now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn no_vault_alert(status: &fridrive_protocol::Status) {
    assert!(
        !(status.alerts.iter()).any(|a| a.kind == AlertKind::VaultDamaged),
        "{:?}",
        status.alerts
    );
}

#[tokio::test]
async fn a_pack_damaged_in_the_vault_is_mended_from_a_store_and_its_versions_read_whole() {
    let (_root, home, watched, disk) = dirs();
    let agent = start_with(&home, &MENDING).await;
    let mut client = agent.client().await;
    let (contents, in_vault, whole) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    damage_under_every_version(&in_vault, &whole);

    // Read, it is found damaged, and mended from the Store's copy.
    let out = home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    assert!(
        client
            .get(&contents[0].0, &out.join("first"))
            .await
            .is_err()
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::fs::read(&in_vault).unwrap() != whole {
        assert!(
            Instant::now() < deadline,
            "the Vault's pack was never mended"
        );
        // Mended first: the failed read costs no Copy meanwhile.
        assert_eq!(copies(&home), vec![2, 2, 2]);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    every_version_reads_whole(&mut client, &contents, &out).await;
    copies_are(&home, &[2, 2, 2]).await;
    no_vault_alert(&client.status().await.unwrap());
    store_packs_are_whole(&home, &disk, true);
}

/// Unplugs `disk`, leaving its mountpoint as an empty folder; returns
/// where its files wait to be plugged back.
fn unplug(disk: &Path) -> PathBuf {
    let away = disk.with_file_name("away");
    std::fs::rename(disk, &away).unwrap();
    std::fs::create_dir(disk).unwrap();
    away
}

#[tokio::test]
async fn a_vault_pack_damaged_while_its_store_is_unplugged_costs_its_copies_until_it_is_back() {
    let (_root, home, watched, disk) = dirs();
    let agent = start_with(&home, &MENDING).await;
    let mut client = agent.client().await;
    let (contents, in_vault, whole) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    let mut events = agent.client().await;
    events.subscribe().await.unwrap();
    let away = unplug(&disk);
    damage_under_every_version(&in_vault, &whole);
    let out = home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    assert!(
        client
            .get(&contents[0].0, &out.join("first"))
            .await
            .is_err()
    );

    // Not mended while the Store cannot answer, but the Copies here no
    // longer count meanwhile, and that is an Alert, told as an event.
    let raised = loop {
        match tokio::time::timeout(Duration::from_secs(60), events.next_event())
            .await
            .expect("the event never came")
            .unwrap()
        {
            fridrive_protocol::Event::AlertRaised { alert }
                if alert.kind == AlertKind::VaultDamaged =>
            {
                break alert;
            }
            _ => {}
        }
    };
    assert_eq!(raised.data.lost, Some(3));
    assert_eq!(raised.data.packs, Some(1));
    assert_eq!(raised.data.unmended, Some(false));
    copies_are(&home, &[1, 1, 1]).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_ne!(std::fs::read(&in_vault).unwrap(), whole);
    assert_eq!(
        vault_damaged_alert(&mut client).await.data.unmended,
        Some(false)
    );

    // Plugged back, the pack is mended from it, the Copies are recorded
    // again, and the Alert is over.
    std::fs::remove_dir(&disk).unwrap();
    std::fs::rename(&away, &disk).unwrap();
    copies_are(&home, &[2, 2, 2]).await;
    assert_eq!(std::fs::read(&in_vault).unwrap(), whole);
    loop {
        match tokio::time::timeout(Duration::from_secs(60), events.next_event())
            .await
            .expect("the event never came")
            .unwrap()
        {
            fridrive_protocol::Event::AlertCleared { id } if id == raised.id => break,
            _ => {}
        }
    }
    no_vault_alert(&client.status().await.unwrap());
    every_version_reads_whole(&mut client, &contents, &out).await;
}

/// What a damaged Vault alone held is out of reach, not waiting. The file on
/// disk saved again brings its Version back, and an edit leaves the older one
/// out of reach.
#[tokio::test]
async fn what_only_a_damaged_vault_held_is_back_once_its_file_is_saved_again() {
    let (_root, home, watched, disk) = dirs();
    let agent = start_with(&home, &MENDING).await;
    let mut client = agent.client().await;
    let (contents, in_vault, whole) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    client
        .remove_store(disk.to_str().unwrap(), false)
        .await
        .unwrap();
    damage_under_every_version(&in_vault, &whole);
    let out = home.with_file_name("out");
    assert!(client.get(&contents[0].0, &out).await.is_err());
    let counts = async |client: &mut Client, want: (u64, u64, u64)| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let status = client.status().await.unwrap();
            let now =
                (status.unreached.as_ref()).map_or((0, 0, 0), |u| (u.versions, u.gone, u.newest));
            if now == want {
                return status.files_short;
            }
            assert!(Instant::now() < deadline, "still {now:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    counts(&mut client, (3, 3, 3)).await;

    std::fs::write(&contents[0].0, &contents[0].1).unwrap();
    std::fs::write(&contents[1].0, &contents[1].1).unwrap();
    counts(&mut client, (1, 1, 1)).await;
    assert_eq!(client.status().await.unwrap().versions, 3);
    std::fs::write(&contents[2].0, b"edited since").unwrap();
    counts(&mut client, (1, 1, 0)).await;
    every_version_reads_whole(&mut client, &contents[..2], &out).await;
}

#[tokio::test]
async fn a_vault_pack_found_damaged_that_reads_whole_after_a_restart_gets_its_copies_back() {
    let (_root, home, watched, disk) = dirs();
    let (contents, in_vault, whole) = {
        let agent = start_with(&home, &MENDING).await;
        let mut client = agent.client().await;
        let found = three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
        let (contents, in_vault, whole) = &found;
        unplug(&disk);
        damage_under_every_version(in_vault, whole);
        let out = home.with_file_name("out");
        assert!(client.get(&contents[0].0, &out).await.is_err());
        copies_are(&home, &[1, 1, 1]).await;
        vault_damaged_alert(&mut client).await;
        found
    };
    // Whole again while the Agent was stopped, as when it was killed
    // between writing the mended pack and keeping that it was.
    std::fs::write(&in_vault, &whole).unwrap();

    let agent = start_with(&home, &MENDING).await;
    let mut client = agent.client().await;
    copies_are(&home, &[2, 2, 2]).await;
    no_vault_alert(&client.status().await.unwrap());
    every_version_reads_whole(&mut client, &contents, &home.with_file_name("out2")).await;
}

#[tokio::test]
async fn a_vault_pack_unreadable_for_a_passing_reason_costs_no_copy() {
    use std::os::unix::fs::PermissionsExt;
    let (_root, home, watched, disk) = dirs();
    let agent = start_with(&home, &MENDING).await;
    let mut client = agent.client().await;
    let (contents, in_vault, _) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    std::fs::set_permissions(&in_vault, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&in_vault).is_ok() {
        eprintln!("skipped: run as root, which every permission lets through");
        return;
    }
    let out = home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    assert!(
        client
            .get(&contents[0].0, &out.join("first"))
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(copies(&home), vec![2, 2, 2]);
    no_vault_alert(&client.status().await.unwrap());

    std::fs::set_permissions(&in_vault, std::fs::Permissions::from_mode(0o644)).unwrap();
    every_version_reads_whole(&mut client, &contents, &out).await;
    assert_eq!(copies(&home), vec![2, 2, 2]);
}

#[tokio::test]
async fn a_damaged_pack_is_kept_when_this_devices_own_is_damaged_too() {
    let (_root, home, watched, disk) = dirs();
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
    std::fs::write(watched.join("photo.jpg"), noise(20_000_000, 1)).unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 1, 2).await;

    // The Store's pack is cut short, and the Vault's own is changed.
    let (name, bytes) = files(&disk, ".pack").into_iter().next_back().unwrap();
    let (_vault_id, n) = name.split_once('-').unwrap();
    let in_vault = home.join("vault/packs").join(n);
    let mut damaged = std::fs::read(&in_vault).unwrap();
    damaged[10] ^= 0xff;
    std::fs::write(&in_vault, &damaged).unwrap();
    let cut = &bytes[..bytes.len() / 2];
    std::fs::write(disk.join(&name), cut).unwrap();

    // No Store holds the Vault's pack whole to mend it from: the Copy in
    // the Vault, which no longer reads whole, is recorded lost, and that
    // is an Alert. Many checks later, the Store's pack is still there as
    // it was: it holds the only whole copy of the chunks before the cut.
    let alert = vault_damaged_alert(&mut client).await;
    assert_eq!(alert.data.lost, Some(1));
    assert_eq!(alert.data.unmended, Some(true));
    let status = client.status().await.unwrap();
    let vault = (status.stores.iter())
        .find(|s| matches!(s.kind, fridrive_protocol::StoreEntry::Vault))
        .unwrap();
    assert_eq!(alert.store.as_ref(), Some(&vault.id));
    assert_eq!(copies(&home), vec![1]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(std::fs::read(disk.join(&name)).unwrap(), cut);
    assert_eq!(copies(&home), vec![1]);
    assert_eq!(vault_damaged_alert(&mut client).await, alert);
}

/// Saves three small Files into one pack with no Store, flips the byte at
/// `offset` of that pack in the Vault while the Agent is stopped, as a
/// power cut on a disk without a journal would, then adds a Store and a
/// Rule of two. The two Versions the damage missed are copied; the one it
/// hit never gets a Copy there, however often its Job is tried again, and
/// after a restart. Nothing holds it whole, as the damage came before the
/// pack was first given out, so its Copy in the Vault is recorded lost
/// and that is an Alert (#201).
async fn a_version_damaged_in_the_vault_before_its_pack_is_first_put_gets_no_copy(offset: usize) {
    let (_root, home, watched, disk) = dirs();
    {
        let agent = start(&home).await;
        let mut client = agent.client().await;
        client.init().await.unwrap();
        for (i, name) in ["a.pdf", "b.pdf", "c.pdf"].iter().enumerate() {
            std::fs::write(watched.join(name), noise(100_000, i as u64 + 1)).unwrap();
        }
        client.add(&watched).await.unwrap();
        every_version_has(&home, 3, 1).await;
    }
    let [in_vault] = &files(&home.join("vault/packs"), ".pack")
        .into_keys()
        .collect::<Vec<_>>()[..]
    else {
        panic!("one pack in the Vault")
    };
    let in_vault = home.join("vault/packs").join(in_vault);
    let mut damaged = std::fs::read(&in_vault).unwrap();
    damaged[offset] ^= 0xff;
    std::fs::write(&in_vault, &damaged).unwrap();

    // Jobs passed over are tried again every 300 ms.
    let agent = start_with(&home, &[("FRIDRIVE_RETRY_MS", "300")]).await;
    let mut client = agent.client().await;
    client.add_store(&disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut now = copies(&home);
        now.sort();
        if now == [0, 2, 2] {
            break;
        }
        assert!(Instant::now() < deadline, "Copies are still {now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(vault_damaged_alert(&mut client).await.data.lost, Some(1));
    // Many tries later, the damaged Version still has no Copy there, nor
    // once the Agent has started again, with nothing kept from before but
    // the Alert.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut now = copies(&home);
    now.sort();
    assert_eq!(now, [0, 2, 2]);
    drop(client);
    drop(agent);
    let agent = start_with(&home, &[("FRIDRIVE_RETRY_MS", "300")]).await;
    let mut client = agent.client().await;
    assert_eq!(vault_damaged_alert(&mut client).await.data.lost, Some(1));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut now = copies(&home);
    now.sort();
    assert_eq!(now, [0, 2, 2]);
}

#[tokio::test]
async fn the_first_version_damaged_in_a_pack_before_its_first_put_gets_no_copy() {
    a_version_damaged_in_the_vault_before_its_pack_is_first_put_gets_no_copy(10).await;
}

#[tokio::test]
async fn the_second_version_damaged_in_a_pack_before_its_first_put_gets_no_copy() {
    a_version_damaged_in_the_vault_before_its_pack_is_first_put_gets_no_copy(150_000).await;
}

#[tokio::test]
async fn the_third_version_damaged_in_a_pack_before_its_first_put_gets_no_copy() {
    a_version_damaged_in_the_vault_before_its_pack_is_first_put_gets_no_copy(250_000).await;
}

#[tokio::test]
async fn a_pack_cut_short_in_a_store_is_noticed_and_put_back() {
    a_damaged_pack_is_put_back(|bytes| bytes.truncate(bytes.len() / 2)).await;
}

#[tokio::test]
async fn a_pack_changed_in_place_in_a_store_is_found_by_its_hash_and_put_back() {
    a_damaged_pack_is_put_back(|bytes| {
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
    })
    .await;
}

#[tokio::test]
async fn a_pack_deleted_from_a_store_is_noticed_and_put_back() {
    let (_root, home, watched, disk) = dirs();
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
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    std::fs::write(watched.join("photo.jpg"), noise(20_000_000, 1)).unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 2, 2).await;
    let before = files(&disk, ".pack");
    assert!(before.len() >= 2, "{:?}", before.keys());

    // Someone deletes one pack from the Store; nobody tells the Agent.
    let gone = before.keys().next().unwrap().clone();
    std::fs::remove_file(disk.join(&gone)).unwrap();

    let deadline = Instant::now() + Duration::from_secs(60);
    while files(&disk, ".pack") != before {
        assert!(Instant::now() < deadline, "{gone} was never put back");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    every_version_has(&home, 2, 2).await;
    store_packs_are_whole(&home, &disk, true);
}

#[tokio::test]
async fn a_disk_that_is_not_connected_has_lost_nothing() {
    let (_root, home, watched, disk) = dirs();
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
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 1, 2).await;

    // Unplugged: its mountpoint is left as an empty folder.
    let unplugged = disk.with_file_name("unplugged");
    std::fs::rename(&disk, &unplugged).unwrap();
    std::fs::create_dir(&disk).unwrap();
    // Many checks later, its Copy still counts.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(copies(&home), vec![2]);

    // Plugged in again, it holds the same packs.
    std::fs::remove_dir(&disk).unwrap();
    std::fs::rename(&unplugged, &disk).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(copies(&home), vec![2]);
    store_packs_are_whole(&home, &disk, true);
}

/// The id of the Library in `home`, as the Agent derives it.
fn library_id(home: &Path) -> LibraryId {
    let key = std::fs::read(home.join("keys/library.key")).unwrap();
    let derived = blake3::derive_key("fridrive 2026 library id", &key);
    LibraryId(derived[..16].try_into().unwrap())
}

/// The packs of the Vault, by number, oldest first.
fn vault_packs(home: &Path) -> Vec<PathBuf> {
    let mut packs: Vec<PathBuf> = files(&home.join("vault/packs"), ".pack")
        .into_keys()
        .map(|name| home.join("vault/packs").join(name))
        .collect();
    packs.sort();
    packs
}

#[tokio::test]
async fn a_pack_never_given_out_gone_for_a_while_gets_its_copies_back_once_it_is_there() {
    let (_root, home, watched, _disk) = dirs();
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_MEND_RECHECK_MS", "500"));
    let agent = start_with(&home, &envs).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    // Larger than a pack: packs of its own, closed, and no Store to give
    // them to.
    let file = watched.join("film.mov");
    let content = noise(20_000_000, 7);
    std::fs::write(&file, &content).unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 1, 1).await;
    let packs = vault_packs(&home);
    assert_eq!(packs.len(), 2, "{packs:?}");

    // Its folder is away a moment, as a home not mounted yet: read then,
    // the pack is gone, and nothing else holds it.
    let away = packs[0].with_extension("away");
    std::fs::rename(&packs[0], &away).unwrap();
    let out = home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    assert!(client.get(&file, &out.join("first")).await.is_err());
    copies_are(&home, &[0]).await;
    let alert = vault_damaged_alert(&mut client).await;
    assert_eq!(alert.data.unmended, Some(true));

    // Back, it is read again, found whole, and its Copy recorded again.
    std::fs::rename(&away, &packs[0]).unwrap();
    copies_are(&home, &[1]).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = client.status().await.unwrap();
        if !(status.alerts.iter()).any(|a| a.kind == AlertKind::VaultDamaged) {
            break;
        }
        assert!(Instant::now() < deadline, "{:?}", status.alerts);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    client.get(&file, &out.join("second")).await.unwrap();
    assert_eq!(std::fs::read(out.join("second")).unwrap(), content);
}

#[tokio::test]
async fn a_version_damaged_in_two_packs_mended_one_after_the_other_gets_its_copy_back() {
    let (_root, home, watched, disk) = dirs();
    let agent = start_with(&home, &MENDING).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    let file = watched.join("film.mov");
    let content = noise(20_000_000, 8);
    std::fs::write(&file, &content).unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 1, 1).await;
    client.add_store(&disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    every_version_has(&home, 1, 2).await;
    let packs = vault_packs(&home);
    assert_eq!(packs.len(), 2, "{packs:?}");
    let wholes: Vec<Vec<u8>> = packs.iter().map(|p| std::fs::read(p).unwrap()).collect();

    // Both damaged while the Store is away: a read finds the first, and
    // the Copy here is recorded lost for it.
    let away = unplug(&disk);
    for (pack, whole) in packs.iter().zip(&wholes) {
        let mut damaged = whole.clone();
        damaged[10] ^= 0xff;
        std::fs::write(pack, &damaged).unwrap();
    }
    let out = home.with_file_name("out");
    std::fs::create_dir(&out).unwrap();
    assert!(client.get(&file, &out.join("first")).await.is_err());
    copies_are(&home, &[1]).await;
    vault_damaged_alert(&mut client).await;

    // Back: the first is mended, the second is found as the Copy is read
    // to be recorded again, and mended after it; only then is the Copy
    // recorded again.
    std::fs::remove_dir(&disk).unwrap();
    std::fs::rename(&away, &disk).unwrap();
    copies_are(&home, &[2]).await;
    for (pack, whole) in packs.iter().zip(&wholes) {
        assert_eq!(&std::fs::read(pack).unwrap(), whole);
    }
    no_vault_alert(&client.status().await.unwrap());
    client.get(&file, &out.join("second")).await.unwrap();
    assert_eq!(std::fs::read(out.join("second")).unwrap(), content);
}

/// The Agent's hook that keeps losses unrecorded is in debug builds only.
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_loss_the_vault_kept_but_the_catalog_never_heard_of_is_recorded_at_the_next_try() {
    let (_root, home, watched, disk) = dirs();
    let contents = {
        let mut envs = MENDING.to_vec();
        envs.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", home.to_str().unwrap()));
        let agent = start_with(&home, &envs).await;
        let mut client = agent.client().await;
        let (contents, in_vault, whole) =
            three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
        unplug(&disk);
        damage_under_every_version(&in_vault, &whole);
        let out = home.with_file_name("out");
        assert!(client.get(&contents[0].0, &out).await.is_err());
        // Kept in the Vault, so shown, but never recorded, as if the
        // Agent died between the two.
        assert_eq!(vault_damaged_alert(&mut client).await.data.lost, Some(3));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(copies(&home), vec![2, 2, 2]);
        contents
    };
    assert_eq!(contents.len(), 3);

    // The next try records it, though the Vault knew of it already.
    let agent = start_with(&home, &MENDING).await;
    copies_are(&home, &[1, 1, 1]).await;
    assert_eq!(
        vault_damaged_alert(&mut agent.client().await)
            .await
            .data
            .lost,
        Some(3)
    );
}

/// Three Versions in one pack, damaged under the first in the Vault and
/// under the first two in the Store, both while the Agent was stopped, so
/// no Store can mend it: started with `envs`, the Agent leaves it unmended,
/// with the first's Copy here lost. Returns the Agent, the contents, by
/// name, the Vault's pack and its whole bytes.
async fn an_unmended_pack(
    home: &Path,
    watched: &Path,
    disk: &Path,
    envs: &[(&str, &str)],
) -> (RunningAgent, Vec<(PathBuf, Vec<u8>)>, PathBuf, Vec<u8>) {
    let (contents, in_vault, whole) = {
        let agent = start_with(home, &MENDING).await;
        let mut client = agent.client().await;
        three_versions_in_a_given_pack(&mut client, home, watched, disk).await
    };
    let (name, _) = files(disk, ".pack").into_iter().next().unwrap();
    std::fs::write(disk.join(name), flipped(&whole, &[10, 150_000])).unwrap();
    std::fs::write(&in_vault, flipped(&whole, &[10])).unwrap();
    let agent = start_with(home, envs).await;
    let mut client = agent.client().await;
    let out = home.with_file_name("first");
    assert!(client.get(&contents[0].0, &out).await.is_err());
    copies_are(home, &[1, 2, 2]).await;
    vault_alert_is(&mut client, 1).await;
    (agent, contents, in_vault, whole)
}

/// `bytes` with the byte at each of `offsets` changed.
fn flipped(bytes: &[u8], offsets: &[usize]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    for &at in offsets {
        bytes[at] ^= 0xff;
    }
    bytes
}

/// Puts `bytes` in place of `pack` at once. The Agent looks at a damaged pack
/// again on its own; half written, it would cost Versions the damage does not
/// reach.
fn put_in_place(pack: &Path, bytes: &[u8]) {
    let aside = pack.parent().unwrap().with_file_name("damaged");
    std::fs::write(&aside, bytes).unwrap();
    std::fs::rename(&aside, pack).unwrap();
}

/// Waits until the Alert says an unmended pack costs `lost` Copies.
async fn vault_alert_is(client: &mut Client, lost: u64) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let data = vault_damaged_alert(client).await.data;
        if data.lost == Some(lost) && data.unmended == Some(true) {
            return;
        }
        assert!(Instant::now() < deadline, "the Alert still says {data:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The pack is read again on its own only an hour later here, so only the
/// failed read can tell (#210).
#[tokio::test]
async fn a_copy_found_by_a_read_not_to_read_whole_from_an_unmended_pack_is_lost_at_once() {
    let (_root, home, watched, disk) = dirs();
    let (agent, contents, in_vault, whole) =
        an_unmended_pack(&home, &watched, &disk, &MENDING).await;
    let mut client = agent.client().await;
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(copies(&home).iter().sum::<usize>(), 5, "nothing used it");

    let out = home.with_file_name("out");
    assert!(client.get(&contents[1].0, &out).await.is_err());
    copies_are(&home, &[1, 1, 2]).await;
    vault_alert_is(&mut client, 2).await;
    client.get(&contents[2].0, &out).await.unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), contents[2].1);
}

/// The pack is read again on its own only an hour later here, so only the
/// wait after a failed write can tell (#215).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_loss_for_an_unmended_pack_that_cannot_be_recorded_is_recorded_soon_after() {
    let (_root, home, watched, disk) = dirs();
    let failing = home.with_file_name("failing");
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", failing.to_str().unwrap()));
    let (agent, contents, in_vault, whole) = an_unmended_pack(&home, &watched, &disk, &envs).await;
    let mut client = agent.client().await;
    std::fs::write(&failing, b"").unwrap();
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();
    let out = home.with_file_name("out");
    assert!(client.get(&contents[1].0, &out).await.is_err());
    // Kept in the Vault, and tried again and again, but not recorded.
    vault_alert_is(&mut client, 2).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    copies_are(&home, &[1, 2, 2]).await;

    std::fs::remove_file(&failing).unwrap();
    copies_are(&home, &[1, 1, 2]).await;
}

/// Refused as the Store at `disk` holds the only Copy of `lost` Versions, and
/// said so before.
async fn only_copies_in(client: &mut Client, disk: &Path, lost: u64) {
    let named = disk.to_str().unwrap();
    let cost = client.cost(&CostOf::Store(named.into())).await.unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (3, lost));
    match client.remove_store(named, false).await {
        Err(ClientError::Rpc(e)) => {
            assert_eq!(e.reason(), Reason::OnlyCopies);
            assert_eq!(e.data.unwrap().versions, Some(lost));
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// A Copy in this Vault known not to read whole, and not recorded lost yet, is
/// no reason to give up the Store that holds the whole one (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_store_is_not_retired_for_a_damaged_copy_not_recorded_lost_yet() {
    let (_root, home, watched, disk) = dirs();
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", home.to_str().unwrap()));
    let agent = start_with(&home, &envs).await;
    let mut client = agent.client().await;
    let (contents, in_vault, whole) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    // The Copies in the Vault read whole: the disk may go.
    let of = CostOf::Store(disk.to_str().unwrap().into());
    assert_eq!(client.cost(&of).await.unwrap().versions_lost, 0);
    // Away, so nothing mends the pack.
    unplug(&disk);
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();
    let out = home.with_file_name("out");
    assert!(client.get(&contents[0].0, &out).await.is_err());
    assert_eq!(vault_damaged_alert(&mut client).await.data.lost, Some(2));
    assert_eq!(copies(&home), vec![2, 2, 2]);
    only_copies_in(&mut client, &disk, 2).await;
    assert_eq!(copies(&home), vec![2, 2, 2]);
}

/// Nor is one in a pack found damaged that nothing read since it was damaged
/// further, which would count for up to an hour more (#390).
#[tokio::test]
async fn a_store_is_not_retired_for_a_copy_in_a_damaged_pack_nothing_read_since() {
    let (_root, home, watched, disk) = dirs();
    let (agent, _, in_vault, whole) = an_unmended_pack(&home, &watched, &disk, &MENDING).await;
    let mut client = agent.client().await;
    only_copies_in(&mut client, &disk, 1).await;
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();
    only_copies_in(&mut client, &disk, 2).await;
}

/// Nor is a Store away for long retired on its own for one: the Alert says
/// what it holds alone (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_store_away_for_long_is_not_retired_on_its_own_for_a_damaged_copy() {
    let (_root, home, watched, disk) = dirs();
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", home.to_str().unwrap()));
    envs.push(("FRIDRIVE_RETIRE_MS", "3000"));
    envs.push(("FRIDRIVE_RETIRE_NOTICE_MS", "2000"));
    let agent = start_with(&home, &envs).await;
    let mut client = agent.client().await;
    let (contents, in_vault, whole) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    unplug(&disk);
    damage_under_every_version(&in_vault, &whole);
    let out = home.with_file_name("out");
    assert!(client.get(&contents[0].0, &out).await.is_err());
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = client.status().await.unwrap();
        let there = |s: &fridrive_protocol::StoreStatus| matches!(&s.kind, StoreEntry::LocalDisk { path } if *path == disk);
        assert!(status.stores.iter().any(there), "retired: {status:#?}");
        let kept = (status.alerts.iter()).find(|a| a.kind == AlertKind::StoreUnreached);
        if let Some(alert) = kept {
            assert_eq!(alert.data.only_copies, Some(3));
            break;
        }
        assert!(Instant::now() < deadline, "no Alert: {:?}", status.alerts);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(copies(&home), vec![2, 2, 2]);

    // The Vault's pack reads whole after all: nothing keeps the Store any more,
    // though not a change was recorded.
    std::fs::write(&in_vault, &whole).unwrap();
    copies_are(&home, &[1, 1, 1]).await;
}

/// Damage found once the Copies left were looked at, and before the Store is
/// retired, is seen all the same (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_store_is_not_retired_for_a_copy_found_damaged_just_before() {
    let (_root, home, watched, disk) = dirs();
    let held = home.with_file_name("held");
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", home.to_str().unwrap()));
    envs.push(("FRIDRIVE_TEST_JUDGE_WAIT_FILE", held.to_str().unwrap()));
    let agent = start_with(&home, &envs).await;
    let mut client = agent.client().await;
    let (contents, in_vault, whole) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    unplug(&disk);
    std::fs::write(&held, b"").unwrap();
    let mut other = agent.client().await;
    let named = disk.to_str().unwrap().to_owned();
    let retiring = tokio::spawn(async move { other.remove_store(&named, false).await });
    let waiting = home.with_file_name("held.waiting");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !waiting.exists() {
        assert!(Instant::now() < deadline, "never looked at the Copies left");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    damage_under_every_version(&in_vault, &whole);
    let out = home.with_file_name("out");
    assert!(client.get(&contents[0].0, &out).await.is_err());
    std::fs::remove_file(&held).unwrap();
    match retiring.await.unwrap() {
        Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::OnlyCopies),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(copies(&home), vec![2, 2, 2]);
}

/// Saves `n` Files, each in a pack of its own that is given out to `disk` too,
/// under a Rule of two. Returns each File with its pack in the Vault.
async fn each_in_a_pack(
    client: &mut Client,
    home: &Path,
    watched: &Path,
    disk: &Path,
    n: usize,
) -> Vec<(PathBuf, PathBuf)> {
    client.init().await.unwrap();
    client.add_store(disk, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    client.add(watched).await.unwrap();
    let mut known = BTreeMap::new();
    let mut saved = Vec::new();
    for i in 1..=n {
        let file = watched.join(format!("{i}.pdf"));
        std::fs::write(&file, noise(10_000, i as u64)).unwrap();
        every_version_has(home, i, 2).await;
        let packs = files(&home.join("vault/packs"), ".pack");
        let new: Vec<&String> = packs.keys().filter(|p| !known.contains_key(*p)).collect();
        assert_eq!(new.len(), 1, "a pack of its own");
        saved.push((file, home.join("vault/packs").join(new[0])));
        known = packs;
    }
    saved
}

/// Waits until something stops at `held`, a file a test hook of the Agent
/// waits for, has `file`'s `pack` found damaged, and lets it go on once.
async fn found_damaged_at(held: &Path, client: &mut Client, (file, pack): &(PathBuf, PathBuf)) {
    let waiting = held.with_file_name("held.waiting");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !waiting.exists() {
        assert!(Instant::now() < deadline, "nothing waits");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::remove_file(&waiting).unwrap();
    let whole = std::fs::read(pack).unwrap();
    std::fs::write(pack, flipped(&whole, &[1000])).unwrap();
    let out = held.with_file_name("out");
    assert!(client.get(file, &out).await.is_err());
    std::fs::write(held, b"once").unwrap();
}

/// While pack after pack is found damaged, what a step costs is told all the
/// same after a few tries, counting on no Copy in the Vault (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_cost_is_told_though_packs_go_on_being_found_damaged() {
    let (_root, home, watched, disk) = dirs();
    let held = home.with_file_name("held");
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_PACK_WAIT_MS", "0"));
    envs.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", home.to_str().unwrap()));
    envs.push(("FRIDRIVE_TEST_JUDGE_WAIT_FILE", held.to_str().unwrap()));
    let agent = start_with(&home, &envs).await;
    let mut client = agent.client().await;
    let saved = each_in_a_pack(&mut client, &home, &watched, &disk, 4).await;
    unplug(&disk);
    std::fs::write(&held, b"").unwrap();
    let mut other = agent.client().await;
    let of = CostOf::Store(disk.to_str().unwrap().to_owned());
    let asked = of.clone();
    let asking = tokio::spawn(async move { other.cost(&asked).await });
    for saved in &saved[..3] {
        found_damaged_at(&held, &mut client, saved).await;
    }
    let cost = tokio::time::timeout(Duration::from_secs(60), asking).await;
    let cost = cost.expect("told after three tries").unwrap().unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (4, 4));
    // With nothing more found, only what is damaged is left out.
    std::fs::remove_file(&held).unwrap();
    let cost = client.cost(&of).await.unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (4, 3));
}

/// A Version found damaged meanwhile in a pack known to be is left out, and
/// nothing is read again for it, nor for one known to be (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_cost_leaves_out_a_version_found_damaged_meanwhile_at_the_first_try() {
    let (_root, home, watched, disk) = dirs();
    let held = home.with_file_name("held");
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_TEST_LOSS_UNRECORDED", home.to_str().unwrap()));
    envs.push(("FRIDRIVE_TEST_JUDGE_WAIT_FILE", held.to_str().unwrap()));
    let agent = start_with(&home, &envs).await;
    let mut client = agent.client().await;
    let (contents, in_vault, whole) =
        three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
    unplug(&disk);
    let out = home.with_file_name("out");
    std::fs::write(&in_vault, flipped(&whole, &[10])).unwrap();
    assert!(client.get(&contents[0].0, &out).await.is_err());
    std::fs::write(&held, b"").unwrap();
    let mut other = agent.client().await;
    let of = CostOf::Store(disk.to_str().unwrap().to_owned());
    let asking = tokio::spawn(async move { other.cost(&of).await });
    let waiting = home.with_file_name("held.waiting");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !waiting.exists() {
        assert!(Instant::now() < deadline, "never looked at the Copies left");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    put_in_place(&in_vault, &flipped(&whole, &[10, 150_000]));
    for (file, _) in &contents[..2] {
        assert!(client.get(file, &out).await.is_err());
    }
    std::fs::write(&held, b"once").unwrap();
    let cost = tokio::time::timeout(Duration::from_secs(30), asking).await;
    let cost = cost.expect("told at the first try").unwrap().unwrap();
    assert_eq!((cost.copies, cost.versions_lost), (3, 2));
}

/// What a pack found damaged costs is recorded before a Store due to be retired
/// on its own is judged again, as one thread does both (#390).
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build of the Agent")]
#[tokio::test]
async fn a_loss_is_recorded_before_a_store_is_judged_again() {
    let (_root, home, watched, disk) = dirs();
    let held = home.with_file_name("held");
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_PACK_WAIT_MS", "0"));
    envs.push(("FRIDRIVE_RETIRE_MS", "3000"));
    envs.push(("FRIDRIVE_RETIRE_NOTICE_MS", "2000"));
    envs.push((
        "FRIDRIVE_TEST_ONLY_COPIES_WAIT_FILE",
        held.to_str().unwrap(),
    ));
    let agent = start_with(&home, &envs).await;
    let mut client = agent.client().await;
    let saved = each_in_a_pack(&mut client, &home, &watched, &disk, 2).await;
    std::fs::write(&held, b"").unwrap();
    unplug(&disk);
    found_damaged_at(&held, &mut client, &saved[0]).await;
    copies_are(&home, &[1, 2]).await;
    std::fs::remove_file(&held).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let alerts = client.status().await.unwrap().alerts;
        let kept = (alerts.iter()).find(|a| a.kind == AlertKind::StoreUnreached);
        if let Some(alert) = kept {
            assert_eq!(alert.data.only_copies, Some(1));
            break;
        }
        assert!(Instant::now() < deadline, "no Alert: {alerts:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    copies_are(&home, &[1, 2]).await;
}

/// Lets two of the three Versions of a pack that cannot be read go, and a
/// fourth in a pack of its own, as a release does, with the Agent stopped:
/// only the two stay listed, the pack is said once however often it is
/// tried, and their space comes back once it reads (#215).
#[tokio::test]
async fn a_pack_that_stays_unreadable_keeps_only_its_own_versions_let_go_and_is_said_once() {
    use std::os::unix::fs::PermissionsExt;
    let (_root, home, watched, disk) = dirs();
    let (contents, in_vault) = {
        let agent = start(&home).await;
        let mut client = agent.client().await;
        let (contents, in_vault, _) =
            three_versions_in_a_given_pack(&mut client, &home, &watched, &disk).await;
        std::fs::write(watched.join("4.pdf"), noise(100_000, 4)).unwrap();
        every_version_has(&home, 4, 2).await;
        (contents, in_vault)
    };
    let mode =
        |mode| std::fs::set_permissions(&in_vault, std::fs::Permissions::from_mode(mode)).unwrap();
    let [first, fourth] = &vault_packs(&home)[..] else {
        panic!("two packs in the Vault")
    };
    assert_eq!(first, &in_vault);
    mode(0o000);
    if std::fs::File::open(&in_vault).is_ok() {
        eprintln!("skipped: run as root, which every permission lets through");
        return;
    }
    let let_go = let_go_but(&home, "3.pdf").await;
    assert_eq!(let_go.len(), 3);

    let log = home.with_file_name("log");
    let agent = start_logging(
        &home,
        &[("FRIDRIVE_RETRY_MS", "100")],
        std::fs::File::create(&log).unwrap().into(),
    )
    .await;
    listed_are(&home, 2).await;
    assert!(in_vault.exists() && !fourth.exists(), "the fourth's went");
    // Tried again after 0.1, 0.3, 0.7 and 1.5 s.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let said = std::fs::read_to_string(&log).unwrap();
    assert_eq!(said.matches("cannot be read now").count(), 1, "{said}");
    listed_are(&home, 2).await;

    mode(0o644);
    listed_are(&home, 0).await;
    assert!(!in_vault.exists(), "rewritten");
    let out = home.with_file_name("out");
    let mut client = agent.client().await;
    client.get(&contents[2].0, &out).await.unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), contents[2].1);
}

/// Has the Device of `home`, its Agent stopped, let go in its Vault of
/// every Version but that of the File named `kept`, under a Rule their other
/// Copies meet: listed in `let-go.json`, then recorded gone, as a release does.
async fn let_go_but(home: &Path, kept: &str) -> Vec<VersionId> {
    let key = std::fs::read(home.join("keys/device.key")).unwrap();
    let catalog = Catalog::open(
        Db::File(home.join("library.sqlite")),
        library_id(home),
        DeviceKey::from_bytes(&key.try_into().unwrap()),
        Arc::new(SystemClock),
    )
    .unwrap();
    let stores = catalog.read(fridrive_catalog::Stores).unwrap();
    let vault = (stores.iter())
        .find(|s| matches!(s.kind, fridrive_catalog::StoreKind::Vault { .. }))
        .unwrap()
        .store;
    let placements = catalog.read(Placements).unwrap();
    let let_go: Vec<VersionId> = (placements.iter())
        .filter(|p| {
            !catalog.read(Versions(p.file)).unwrap()[0]
                .path
                .ends_with(kept)
        })
        .map(|p| p.version)
        .collect();
    let ids: Vec<[u8; 16]> = let_go.iter().map(|v| v.0).collect();
    std::fs::write(home.join("let-go.json"), serde_json::to_vec(&ids).unwrap()).unwrap();
    let one = Fact::RuleSet {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    let gone = (let_go.iter().map(|&version| Fact::CopyLost {
        version,
        store: vault,
    }))
    .chain([one])
    .collect();
    catalog.record(Origin::Automatic, gone).await.unwrap();
    let_go
}

/// Waits until `n` Versions are listed as let go.
async fn listed_are(home: &Path, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let json = std::fs::read(home.join("let-go.json")).unwrap();
        let listed: Vec<[u8; 16]> = serde_json::from_slice(&json).unwrap();
        if listed.len() == n {
            return;
        }
        assert!(Instant::now() < deadline, "still {} listed", listed.len());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_copy_a_put_finds_not_to_read_whole_from_an_unmended_pack_is_lost_at_once() {
    let (_root, home, watched, disk) = dirs();
    let (agent, _, in_vault, whole) = an_unmended_pack(&home, &watched, &disk, &MENDING).await;
    let mut client = agent.client().await;
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();

    // Another Store is to get the Versions, and the pack is refused. The
    // third Version still reads whole from it, so its Copy here counts.
    let other = disk.with_file_name("other");
    std::fs::create_dir(&other).unwrap();
    client.add_store(&other, true).await.unwrap();
    client
        .set_rule(Rule {
            min_copies: 3,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    vault_alert_is(&mut client, 2).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(vault_damaged_alert(&mut client).await.data.lost, Some(2));
}

/// What closed most of #210 before: an unmended pack read again on time
/// records every loss since, whether or not anything used the Version.
#[tokio::test]
async fn an_unmended_pack_read_again_on_time_costs_the_copies_nothing_used() {
    let (_root, home, watched, disk) = dirs();
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_MEND_RECHECK_MS", "500"));
    let (agent, _, in_vault, whole) = an_unmended_pack(&home, &watched, &disk, &envs).await;
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();
    copies_are(&home, &[1, 1, 2]).await;
    vault_alert_is(&mut agent.client().await, 2).await;
}

#[tokio::test]
async fn an_unmended_pack_unreadable_for_a_passing_reason_costs_no_more_copies() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    let (_root, home, watched, disk) = dirs();
    let (agent, contents, in_vault, whole) =
        an_unmended_pack(&home, &watched, &disk, &MENDING).await;
    let mut client = agent.client().await;
    mode(&in_vault, 0o000);
    if std::fs::File::open(&in_vault).is_ok() {
        eprintln!("skipped: run as root, which every permission lets through");
        return;
    }
    let out = home.with_file_name("out");
    for (path, _) in &contents[1..] {
        assert!(client.get(path, &out).await.is_err());
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    copies_are(&home, &[1, 2, 2]).await;
    assert_eq!(vault_damaged_alert(&mut client).await.data.lost, Some(1));

    // Readable again, and one of the two damaged: only that one is lost,
    // told by the look still waiting, with no other read of it.
    put_in_place(&in_vault, &flipped(&whole, &[10, 150_000]));
    copies_are(&home, &[1, 1, 2]).await;
    client.get(&contents[2].0, &out).await.unwrap();
}

/// The first two Versions are damaged in an unmended pack; the first reads
/// whole again, as after a read that failed for a moment, while the second
/// keeps the pack damaged: the first's Copy is recorded again all the same.
#[tokio::test]
async fn a_copy_lost_for_a_pack_still_damaged_is_recorded_again_once_it_reads_whole() {
    let (_root, home, watched, disk) = dirs();
    let mut envs = MENDING.to_vec();
    envs.push(("FRIDRIVE_MEND_RECHECK_MS", "500"));
    let (agent, contents, in_vault, whole) = an_unmended_pack(&home, &watched, &disk, &envs).await;
    let mut client = agent.client().await;
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();
    copies_are(&home, &[1, 1, 2]).await;
    vault_alert_is(&mut client, 2).await;

    std::fs::write(&in_vault, flipped(&whole, &[150_000])).unwrap();
    copies_are(&home, &[1, 2, 2]).await;
    vault_alert_is(&mut client, 1).await;
    let out = home.with_file_name("out");
    client.get(&contents[0].0, &out).await.unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), contents[0].1);
}

#[tokio::test]
async fn a_copy_a_restore_finds_not_to_read_whole_from_an_unmended_pack_is_lost_at_once() {
    let (_root, home, watched, disk) = dirs();
    let (agent, contents, in_vault, whole) =
        an_unmended_pack(&home, &watched, &disk, &MENDING).await;
    let mut client = agent.client().await;
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();
    std::fs::remove_file(&contents[1].0).unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(client.restore(&contents[1].0, now_ms).await.is_err());
    copies_are(&home, &[1, 1, 2]).await;
    vault_alert_is(&mut client, 2).await;
}

#[tokio::test]
async fn a_copy_another_device_cannot_download_from_an_unmended_pack_is_lost_at_once() {
    let (_root, home, watched, disk) = dirs();
    let (agent, contents, in_vault, whole) =
        an_unmended_pack(&home, &watched, &disk, &MENDING).await;
    let mut client = agent.client().await;
    client.confirm_phrase().await.unwrap();
    let other = start(&home.with_file_name("other-home")).await;
    let mut theirs = other.client().await;
    let ticket = client.invite().await.unwrap().ticket;
    let code = theirs.join(&ticket).await.unwrap().code;
    client.approve(&code, None).await.unwrap();
    theirs.join_finish().await.unwrap();
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();

    // Tried until the other Device knows of the File and asks for it.
    let out = home.with_file_name("out");
    let deadline = Instant::now() + Duration::from_secs(60);
    while vault_damaged_alert(&mut client).await.data.lost != Some(2) {
        assert!(Instant::now() < deadline, "the loss was never found");
        assert!(theirs.get(&contents[1].0, &out).await.is_err());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Content that cannot be read says nothing of a damaged pack (ADR 0029).
#[tokio::test]
async fn a_damaged_pack_costs_no_copy_of_a_version_whose_content_cannot_be_read() {
    let (_root, home, watched, disk) = dirs();
    let (agent, _, in_vault, whole) = an_unmended_pack(&home, &watched, &disk, &MENDING).await;
    drop(agent);
    // No interface makes such content, so it is written into the test's own
    // Catalog, with its Agent stopped.
    let db = rusqlite::Connection::open(home.join("library.sqlite")).unwrap();
    db.execute(
        "UPDATE versions SET content = ?1 WHERE seq = (SELECT MAX(seq) FROM versions)",
        [b"of a later FriDrive".to_vec()],
    )
    .unwrap();
    drop(db);
    std::fs::write(&in_vault, flipped(&whole, &[10, 150_000])).unwrap();

    // The pack is read again as the Agent starts: the second Version is
    // lost by its damage, the third is passed over.
    let agent = start_with(&home, &MENDING).await;
    copies_are(&home, &[1, 1, 2]).await;
    vault_alert_is(&mut agent.client().await, 2).await;
}

/// A save cut off before the Catalog recorded it left chunks in the newest
/// pack, which is then cut short: no Version needs them, but the same save
/// made again must not lean on them.
#[tokio::test]
async fn a_save_made_again_never_leans_on_what_a_cut_pack_lost() {
    let (_root, home, watched, _disk) = dirs();
    let file = watched.join("tax.pdf");
    let (first, second) = (noise(100_000, 1), noise(100_000, 2));
    std::fs::write(&file, &first).unwrap();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add(&watched).await.unwrap();
    every_version_has(&home, 1, 1).await;
    drop(client);
    drop(agent);

    let vault_dir = home.join("vault");
    {
        let catalog = Catalog::open(
            Db::File(home.join("library.sqlite")),
            library_id(&home),
            DeviceKey::from_bytes(&[0; 32]),
            Arc::new(SystemClock),
        )
        .unwrap();
        let placed = catalog.read(Placements).unwrap()[0].clone();
        let versions = catalog.read(Versions(placed.file)).unwrap();
        let version: fridrive_vault::Version =
            serde_json::from_slice(&versions[0].content).unwrap();
        let key = std::fs::read(home.join("keys/library.key")).unwrap();
        let mut vault = fridrive_vault::Vault::open(&vault_dir, &key.try_into().unwrap()).unwrap();
        vault.write(version.key(), second.as_slice()).unwrap();
    }
    let pack = vault_dir.join("packs/00000001.pack");
    let bytes = std::fs::read(&pack).unwrap();
    std::fs::write(&pack, &bytes[..bytes.len() - 1]).unwrap();

    let log = home.with_file_name("log");
    let agent = start_logging(
        &home,
        &[
            ("FRIDRIVE_REACH_MS", "100"),
            ("FRIDRIVE_RETRY_MS", "100"),
            ("FRIDRIVE_MEND_RECHECK_MS", "100"),
        ],
        std::fs::File::create(&log).unwrap().into(),
    )
    .await;
    let mut client = agent.client().await;
    let said = || {
        let log = std::fs::read_to_string(&log).unwrap();
        log.lines().filter(|l| l.contains("pack 1 ")).count()
    };
    // Looked at, and then read again many times over.
    let deadline = Instant::now() + Duration::from_secs(60);
    while said() == 0 {
        assert!(Instant::now() < deadline, "the pack was never looked at");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(said(), 1, "{}", std::fs::read_to_string(&log).unwrap());
    // It cost no Copy, so there is nothing to tell the person.
    no_vault_alert(&client.status().await.unwrap());

    std::fs::write(&file, &second).unwrap();
    every_version_has(&home, 2, 1).await;
    let out = home.with_file_name("out");
    client.get(&file, &out).await.unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), second);
    no_vault_alert(&client.status().await.unwrap());
}
