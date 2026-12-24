//! Stores and the Rule, through a real Agent and its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Frontier, LibraryId, LibraryRule, Placements, StoreKind, Stores,
    SystemClock,
};
use fridrive_protocol::{
    AlertKind, Client, ClientError, Media, Need, Next, Reason, RpcError, Rule, SetRule, Status,
    StoreEntry, Unmeetable, socket_path,
};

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

async fn start(home: &Path) -> RunningAgent {
    start_on(home, &[]).await
}

/// An Agent that sees each of `disks` as a disk of its own, apart from
/// its Vault's, as an external drive is.
async fn start_on(home: &Path, disks: &[&Path]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_TEST_DISKS", std::env::join_paths(disks).unwrap())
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

/// A home for the Agent, a folder to watch and a folder for a Store, side
/// by side, with symbolic links resolved.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (real.join("home"), real.join("watched"), real.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    (root, home, watched, disk)
}

async fn started_with_library(home: &Path) -> RunningAgent {
    started_on(home, &[]).await
}

/// `started_with_library`, with `disks` each a disk of its own.
async fn started_on(home: &Path, disks: &[&Path]) -> RunningAgent {
    let agent = start_on(home, disks).await;
    agent.client().await.init().await.unwrap();
    agent
}

/// What each Store is, as `status` lists them.
fn kinds(status: Status) -> Vec<StoreEntry> {
    status.stores.into_iter().map(|s| s.kind).collect()
}

/// The message of an `INVALID_PARAMS` refusal, which must be for `reason`.
fn invalid<T: std::fmt::Debug>(result: Result<T, ClientError>, reason: Reason) -> String {
    match result {
        Err(ClientError::Rpc(e)) if e.code == RpcError::INVALID_PARAMS => {
            assert_eq!(e.reason(), reason, "{}", e.message);
            e.message
        }
        other => panic!("expected INVALID_PARAMS, got {other:?}"),
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, ClientError>) -> RpcError {
    match result {
        Err(ClientError::Rpc(e)) => e,
        other => panic!("expected an error from the Agent, got {other:?}"),
    }
}

fn refused_by<T: std::fmt::Debug>(result: Result<T, ClientError>) -> Reason {
    refused(result).reason()
}

#[tokio::test]
async fn a_local_disk_store_and_a_rule_show_in_status() {
    let (_root, home, _, disk) = dirs();
    let agent = started_on(&home, &[&disk]).await;
    let mut client = agent.client().await;

    let status = client.status().await.unwrap();
    assert_eq!(kinds(status.clone()), vec![StoreEntry::Vault]);
    // A new Library starts with the default Rule (ADR 0022, P1).
    assert_eq!(status.rule, Some(DEFAULT_RULE));

    // The Store added comes back as `status` lists it, with what the Rule
    // still needs, so a client need not read `status` to show it.
    let mut added = client.add_store(&disk, true).await.unwrap().unwrap();
    let status = client.status().await.unwrap();
    // The room on the disk may change in between.
    let space = std::mem::replace(&mut added.store.space, status.stores[1].space);
    assert!(space.is_some());
    assert_eq!(Some(&added.store), status.stores.last());
    assert_eq!(
        added.store.kind,
        StoreEntry::LocalDisk { path: disk.clone() }
    );
    assert_eq!(
        (added.store.media, added.store.offsite),
        (Media::ExternalDisk, false)
    );
    assert!(!added.store.id.is_empty());
    assert_eq!(
        (added.rule, &added.unmeetable),
        (status.rule, &status.unmeetable)
    );
    // Adding it again changes nothing, and says what it is.
    assert!(!added.already_there);
    let again = client.add_store(&disk, true).await.unwrap().unwrap();
    assert_eq!(again.store.id, added.store.id);
    assert!(again.already_there);
    // The Agent fills in what a Rule leaves out: 1 kind of media, none
    // offsite (ADR 0026, point 14).
    client
        .set_rule(SetRule {
            min_copies: 2,
            media: None,
            offsite: None,
            seen: None,
        })
        .await
        .unwrap();

    let status = client.status().await.unwrap();
    assert_eq!(
        kinds(status.clone()),
        vec![StoreEntry::Vault, StoreEntry::LocalDisk { path: disk }]
    );
    assert_eq!(
        status.rule,
        Some(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0
        })
    );

    // Kept across a restart.
    drop(client);
    drop(agent);
    let agent = start(&home).await;
    let status = agent.client().await.status().await.unwrap();
    assert_eq!(status.stores.len(), 2);
    assert_eq!(
        status.rule,
        Some(Rule {
            min_copies: 2,
            media: 1,
            offsite: 0
        })
    );
}

#[tokio::test]
async fn status_gives_each_stores_media_each_short_part_and_when_the_rule_cannot_be_met() {
    let (root, home, watched, disk) = dirs();
    let agent = started_on(&home, &[&disk]).await;
    let mut client = agent.client().await;
    client.add_store(&disk, false).await.unwrap();

    // Each Store's kind of media, whether it is offsite, and whether it is
    // on this Device's own disk.
    let status = client.status().await.unwrap();
    let parts: Vec<_> = (status.stores.iter())
        .map(|s| (s.media, s.offsite, s.own_disk))
        .collect();
    assert_eq!(
        parts,
        vec![
            (Media::DeviceDisk, false, false),
            (Media::ExternalDisk, false, false)
        ]
    );

    // Two Stores, of two kinds, none offsite: the default Rule's offsite
    // Copy cannot be had.
    let rule = |offsite| Rule {
        min_copies: 2,
        media: 2,
        offsite,
    };
    assert_eq!(status.rule, Some(rule(1)));
    assert_eq!(
        status.unmeetable,
        Some(Unmeetable {
            stores: 2,
            media: vec![Media::DeviceDisk, Media::ExternalDisk],
            offsite: 0,
            // One offsite Store meets it all, which Proton Drive gives;
            // until then they meet 2 Copies on 2 kinds.
            needs: vec![Need::Offsite(1)],
            ways: vec![vec![Next::AddProtonStore]],
            meetable: Some(rule(0)),
        })
    );

    // Each need counted after the ones before it: two offsite Stores give
    // the third kind and two of the four Stores.
    client
        .set_rule(Rule {
            min_copies: 5,
            media: 3,
            offsite: 2,
        })
        .await
        .unwrap();
    let status = client.status().await.unwrap();
    let unmeetable = status.unmeetable.unwrap();
    assert_eq!(unmeetable.needs, vec![Need::Offsite(2), Need::Stores(1)]);
    // Any kind of Store adds a Store.
    assert_eq!(
        unmeetable.ways,
        vec![
            vec![Next::AddProtonStore],
            vec![Next::AddStore, Next::AddProtonStore, Next::Invite]
        ]
    );
    assert_eq!(
        unmeetable.meetable,
        Some(Rule {
            min_copies: 2,
            media: 2,
            offsite: 0
        })
    );
    client.set_rule(rule(1)).await.unwrap();

    // A Rule they can meet, with the disk unplugged: a File held only in
    // the Vault is short of a Copy and of a kind of media, and waits for
    // no other Device.
    std::fs::rename(&disk, root.path().join("away")).unwrap();
    std::fs::create_dir(&disk).unwrap();
    client.set_rule(rule(0)).await.unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    client.add(&watched).await.unwrap();
    let status = client.status().await.unwrap();
    assert_eq!(status.unmeetable, None);
    assert_eq!(status.files_short, 1, "{status:?}");
    let short = &status.short[0];
    assert_eq!((short.copies, short.media, short.offsite), (1, 1, 0));
    assert_eq!(short.waits_for, None);
}

#[tokio::test]
async fn a_store_never_overlaps_a_watched_folder_or_fridrives_own_storage() {
    let (_root, home, watched, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let photos = watched.join("photos");
    std::fs::create_dir(&photos).unwrap();
    client.add(&photos).await.unwrap();

    let inside = photos.join("backup");
    std::fs::create_dir(&inside).unwrap();
    let why = invalid(
        client.add_store(&inside, true).await,
        Reason::OverlapsWatchedFolder,
    );
    assert!(why.contains("watched folder"), "{why}");
    // Each case names its reason and the place it clashes with.
    let error = refused(client.add_store(&watched, true).await);
    assert_eq!(error.code, RpcError::INVALID_PARAMS);
    assert_eq!(error.reason(), Reason::OverlapsWatchedFolder);
    assert_eq!(error.data.unwrap().path, Some(photos.clone()));
    let reason = refused_by(client.add_store(&home.join("vault"), true).await);
    assert_eq!(reason, Reason::OwnStorage);

    // Nor is a folder holding a Store watched.
    let store = client.add_store(&disk, true).await.unwrap().unwrap().store;
    let why = invalid(client.add(&disk).await, Reason::OverlapsStore);
    assert!(why.contains("Store"), "{why}");
    let refused = refused(client.add(&disk.join("..")).await);
    assert_eq!(refused.reason(), Reason::OverlapsStore);
    let data = refused.data.unwrap();
    assert_eq!(
        (data.store, data.path),
        (Some(store.id), Some(disk.clone()))
    );
    assert_eq!(client.status().await.unwrap().stores.len(), 2);
}

/// A folder this user may not write in is refused as taking no writes,
/// as the Store would be shown failing (`FailingKind::TakesNoWrites`).
#[tokio::test]
async fn a_store_folder_that_takes_no_writes_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o555)).unwrap();
    let refused = client_refusal(&agent, &disk).await;
    std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(refused, Reason::TakesNoWrites);
}

async fn client_refusal(agent: &RunningAgent, disk: &Path) -> Reason {
    refused_by(agent.client().await.add_store(disk, true).await)
}

/// A folder watched comes back with how many Files the Library holds in
/// it once scanned.
#[tokio::test]
async fn a_folder_added_comes_back_with_its_file_count() {
    let (_root, home, watched, _) = dirs();
    std::fs::create_dir(watched.join("sub")).unwrap();
    std::fs::write(watched.join("a"), b"a").unwrap();
    std::fs::write(watched.join("sub/b"), b"b").unwrap();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let added = client.add(&watched).await.unwrap().unwrap();
    assert_eq!((added.folder, added.files), (watched.clone(), 2));
    // Resolved as the Agent watches it.
    let added = client.add(&watched.join("sub/..")).await.unwrap().unwrap();
    assert_eq!((added.folder, added.files), (watched.clone(), 2));
}

/// The tests' folders all sit on one disk, as a folder beside FriDrive's
/// own storage would.
#[tokio::test]
async fn a_store_on_the_vaults_disk_is_added_only_when_asked() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;

    let why = invalid(client.add_store(&disk, false).await, Reason::SameDisk);
    assert!(why.contains("same disk"), "{why}");
    assert_eq!(
        kinds(client.status().await.unwrap()),
        vec![StoreEntry::Vault]
    );
    assert_eq!(
        std::fs::read_dir(&disk).unwrap().count(),
        0,
        "nothing written"
    );

    client.add_store(&disk, true).await.unwrap();
    assert_eq!(client.status().await.unwrap().stores.len(), 2);
    // The marker that tells this Store from an empty mountpoint.
    assert!(disk.join("fridrive-store").is_file());
}

/// A Store on the Vault's disk is lost with it, so it is a Device disk, as
/// the Vault is, and adds no kind of media (#193): the Rule's second kind
/// needs an external disk or Proton Drive.
#[tokio::test]
async fn a_store_on_the_vaults_disk_adds_no_kind_of_media() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let two_kinds = |media| Rule {
        min_copies: 2,
        media,
        offsite: 0,
    };
    client.set_rule(two_kinds(2)).await.unwrap();

    let added = client.add_store(&disk, true).await.unwrap().unwrap();
    assert_eq!(
        (added.store.media, added.store.own_disk),
        (Media::DeviceDisk, true)
    );
    let unmeetable = Unmeetable {
        stores: 2,
        media: vec![Media::DeviceDisk],
        offsite: 0,
        needs: vec![Need::Media {
            more: 1,
            of: vec![Media::ExternalDisk, Media::Cloud],
        }],
        ways: vec![vec![Next::AddStore, Next::AddProtonStore]],
        meetable: Some(two_kinds(1)),
    };
    assert_eq!(added.unmeetable.as_ref(), Some(&unmeetable));
    let status = client.status().await.unwrap();
    assert_eq!(status.unmeetable.as_ref(), Some(&unmeetable));
    let alert = (status.alerts.iter()).find(|a| a.kind == AlertKind::RuleUnmeetable);
    assert_eq!(
        alert.map(|a| a.why.as_str()),
        Some("1 of 2 kinds of media"),
        "{status:?}"
    );
}

/// A Store recorded before its Device told which disk it is on, as in a
/// Library from before #193, is counted again on its own: the Device finds
/// it on its Vault's disk and records so, and records it off it once it is
/// on a disk of its own.
#[tokio::test]
async fn a_stores_kind_of_media_follows_the_disk_it_is_found_on() {
    let (_root, home, _, disk) = dirs();
    let media = |status: Status| (status.stores.iter()).map(|s| s.media).collect::<Vec<_>>();
    let found = async |agent: &RunningAgent, want: Vec<Media>| {
        let mut client = agent.client().await;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = client.status().await.unwrap();
            if media(status.clone()) == want {
                return status;
            }
            assert!(Instant::now() < deadline, "{status:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let external = vec![Media::DeviceDisk, Media::ExternalDisk];
    let same_disk = vec![Media::DeviceDisk, Media::DeviceDisk];
    {
        let agent = started_on(&home, &[&disk]).await;
        agent.client().await.add_store(&disk, false).await.unwrap();
        found(&agent, external.clone()).await;
    }
    let status = found(&start(&home).await, same_disk).await;
    assert!(status.stores[1].own_disk);
    let status = found(&start_on(&home, &[&disk]).await, external).await;
    assert!(!status.stores[1].own_disk);
}

/// A drive unplugged leaves its mountpoint empty, on the Vault's disk: no
/// marker there, so it is not taken for a Store on the Device's own disk,
/// and nothing is recorded of it, while a Store found there is.
#[tokio::test]
async fn an_empty_mountpoint_on_the_vaults_disk_is_not_taken_for_the_store() {
    let (root, home, _, disk) = dirs();
    let beside = root.path().canonicalize().unwrap().join("beside");
    std::fs::create_dir(&beside).unwrap();
    {
        let agent = started_on(&home, &[&disk, &beside]).await;
        let mut client = agent.client().await;
        client.add_store(&disk, false).await.unwrap();
        client.add_store(&beside, false).await.unwrap();
    }
    let ops = || {
        let catalog = open_catalog(&home);
        catalog.ops_after(&Frontier::default()).unwrap().0.len()
    };
    let before = ops();
    std::fs::rename(&disk, root.path().join("away")).unwrap();
    std::fs::create_dir(&disk).unwrap();

    // On the Vault's disk now: `beside` is found there, the empty
    // mountpoint is not.
    {
        let agent = start(&home).await;
        let mut client = agent.client().await;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = client.status().await.unwrap();
            let media: Vec<_> = (status.stores.iter())
                .map(|s| (s.media, s.own_disk))
                .collect();
            let unplugged = (Media::ExternalDisk, false);
            if media
                == [
                    (Media::DeviceDisk, false),
                    unplugged,
                    (Media::DeviceDisk, true),
                ]
            {
                break;
            }
            assert_eq!(media[1], unplugged, "{status:?}");
            assert!(Instant::now() < deadline, "{status:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    assert_eq!(ops(), before + 1, "only `beside` is recorded");
}

/// An empty mountpoint is not the disk: its room is not said either.
#[tokio::test]
async fn the_room_on_a_disk_is_said_while_it_is_there() {
    let (root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    client.add_store(&disk, true).await.unwrap();
    let there = client.stores().await.unwrap().stores;
    for store in &there {
        let space = store.space.unwrap();
        assert!(space.free <= space.total && space.total > 0, "{space:?}");
    }
    std::fs::rename(&disk, root.path().join("away")).unwrap();
    std::fs::create_dir(&disk).unwrap();
    let status = client.status().await.unwrap();
    assert!(status.stores[0].space.is_some(), "the Vault's");
    assert_eq!(status.stores[1].space, None);
}

#[tokio::test]
async fn a_folder_already_another_store_is_refused() {
    let (_root, home, _, disk) = dirs();
    std::fs::write(disk.join("fridrive-store"), b"another Library's Store").unwrap();
    let agent = started_with_library(&home).await;
    let why = invalid(
        agent.client().await.add_store(&disk, true).await,
        Reason::OtherLibraryStore,
    );
    assert!(why.contains("another Store"), "{why}");
}

#[tokio::test]
async fn a_store_folder_must_be_there_and_a_rule_needs_a_copy() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;

    let why = invalid(
        client.add_store(&disk.join("unplugged"), true).await,
        Reason::CannotOpen,
    );
    assert!(why.contains("unplugged"), "{why}");
    let why = invalid(
        client.add_store(Path::new("relative"), true).await,
        Reason::NotAbsolute,
    );
    assert!(why.contains("absolute"), "{why}");
    let why = invalid(
        client
            .set_rule(Rule {
                min_copies: 0,
                media: 1,
                offsite: 0,
            })
            .await,
        Reason::BadRule,
    );
    assert!(why.contains("at least 1"), "{why}");

    let status = client.status().await.unwrap();
    assert_eq!(kinds(status.clone()), vec![StoreEntry::Vault]);
    assert_eq!(status.rule, Some(DEFAULT_RULE));
}

const DEFAULT_RULE: Rule = Rule {
    min_copies: 2,
    media: 2,
    offsite: 1,
};

#[tokio::test]
async fn stores_and_rules_need_a_library() {
    let (_root, home, _, disk) = dirs();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    for result in [
        client.add_store(&disk, true).await.map(drop),
        client
            .set_rule(Rule {
                min_copies: 2,
                media: 1,
                offsite: 0,
            })
            .await
            .map(drop),
    ] {
        assert!(matches!(
            result,
            Err(ClientError::Rpc(RpcError {
                code: RpcError::NO_LIBRARY,
                ..
            }))
        ));
    }
}

/// A watched File's Versions are Copies in this Device's Vault, and only
/// there: its original in the watched folder does not count (ADR 0001).
#[tokio::test]
async fn a_watched_files_versions_count_once_in_the_vault() {
    let (_root, home, watched, disk) = dirs();
    let agent = started_with_library(&home).await;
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
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    client.add(&watched).await.unwrap();
    assert_eq!(client.status().await.unwrap().versions, 1);
    drop(client);
    drop(agent);

    let catalog = Catalog::open(
        Db::File(home.join("library.sqlite")),
        library_id(&home),
        DeviceKey::from_bytes(&[0; 32]),
        Arc::new(SystemClock),
    )
    .unwrap();
    let stores = catalog.read(Stores).unwrap();
    let vault = stores
        .iter()
        .find(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .unwrap()
        .store;
    let placements = catalog.read(Placements).unwrap();
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].stores, vec![vault]);
    let rule = catalog.read(LibraryRule).unwrap().unwrap();
    assert_eq!(
        rule.missing(&placements[0], &stores),
        1,
        "one more Copy is needed"
    );
}

/// As if the Agent stopped after writing the marker but before recording
/// the Store: adding the folder again takes up that marker.
#[tokio::test]
async fn a_marker_this_library_left_unrecorded_is_taken_up() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let left = format!("{} 0f8fad5b-d9cb-469f-a165-70867728950e", library_id(&home));
    std::fs::write(disk.join("fridrive-store"), &left).unwrap();

    let mut client = agent.client().await;
    client.add_store(&disk, true).await.unwrap();
    assert_eq!(client.status().await.unwrap().stores.len(), 2);
    assert_eq!(
        std::fs::read_to_string(disk.join("fridrive-store")).unwrap(),
        left
    );
}

/// A Library made before the Vault was a Store gets its Versions recorded
/// as Copies there when the Vault Store is first recorded.
#[tokio::test]
async fn versions_from_before_the_vault_was_a_store_are_copies_there() {
    let (_root, home, watched, _) = dirs();
    let agent = started_with_library(&home).await;
    std::fs::write(watched.join("old.txt"), b"kept").unwrap();
    agent.client().await.add(&watched).await.unwrap();
    drop(agent);

    let db = rusqlite::Connection::open(home.join("library.sqlite")).unwrap();
    db.execute_batch("DELETE FROM copies; DELETE FROM stores;")
        .unwrap();
    drop(db);
    let agent = start(&home).await;
    agent.client().await.status().await.unwrap();
    drop(agent);

    let catalog = Catalog::open(
        Db::File(home.join("library.sqlite")),
        library_id(&home),
        DeviceKey::from_bytes(&[0; 32]),
        Arc::new(SystemClock),
    )
    .unwrap();
    let vault = catalog.read(Stores).unwrap()[0].store;
    let placements = catalog.read(Placements).unwrap();
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].stores, vec![vault]);
}

fn open_catalog(home: &Path) -> Catalog {
    Catalog::open(
        Db::File(home.join("library.sqlite")),
        library_id(home),
        DeviceKey::from_bytes(&[0; 32]),
        Arc::new(SystemClock),
    )
    .unwrap()
}

#[tokio::test]
async fn a_drive_mounted_somewhere_else_is_the_same_store() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let (label, label1) = (disk.join("BACKUP"), disk.join("BACKUP1"));
    std::fs::create_dir(&label).unwrap();
    client.add_store(&label, true).await.unwrap();

    std::fs::rename(&label, &label1).unwrap();
    client.add_store(&label1, true).await.unwrap();
    assert_eq!(
        kinds(client.status().await.unwrap()),
        vec![StoreEntry::Vault, StoreEntry::LocalDisk { path: label1 }]
    );
}

#[tokio::test]
async fn stores_never_overlap_and_two_on_one_disk_need_asking() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let (a, b) = (disk.join("a"), disk.join("b"));
    std::fs::create_dir_all(a.join("inner")).unwrap();
    std::fs::create_dir(&b).unwrap();
    client.add_store(&a, true).await.unwrap();

    for overlapping in [a.join("inner"), disk.clone()] {
        let why = invalid(
            client.add_store(&overlapping, true).await,
            Reason::OverlapsStore,
        );
        assert!(why.contains("overlaps the Store"), "{why}");
    }
    let why = invalid(client.add_store(&b, false).await, Reason::SameDisk);
    assert!(why.contains("another Store"), "{why}");
    client.add_store(&b, true).await.unwrap();
    assert_eq!(client.status().await.unwrap().stores.len(), 3);
}

#[tokio::test]
async fn a_vault_made_again_holds_none_of_the_old_copies() {
    let (_root, home, watched, _) = dirs();
    let agent = started_with_library(&home).await;
    std::fs::write(watched.join("a.txt"), b"kept").unwrap();
    agent.client().await.add(&watched).await.unwrap();
    drop(agent);
    assert_eq!(
        open_catalog(&home).read(Placements).unwrap()[0]
            .stores
            .len(),
        1
    );

    std::fs::remove_dir_all(home.join("vault")).unwrap();
    let agent = start(&home).await;
    agent.client().await.status().await.unwrap();
    drop(agent);
    let catalog = open_catalog(&home);
    assert!(catalog.read(Placements).unwrap()[0].stores.is_empty());
    assert_eq!(catalog.read(Stores).unwrap().len(), 1);
}

/// The id of the Library in `home`, as the Agent derives it and writes it
/// into Store markers.
fn library_id(home: &Path) -> LibraryId {
    let key = std::fs::read(home.join("keys/library.key")).unwrap();
    let derived = blake3::derive_key("fridrive 2026 library id", &key);
    LibraryId(derived[..16].try_into().unwrap())
}

/// A need for kinds of media is met by the steps that add each kind the
/// Library lacks, counted after an offsite need, which already adds the
/// cloud (ADR 0026, point 14).
#[tokio::test]
async fn a_media_need_names_the_steps_adding_each_kind_still_lacking() {
    let (_root, home, _, _) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let unmeetable = async |client: &mut Client, rule: Rule| {
        client.set_rule(rule).await.unwrap();
        client.status().await.unwrap().unmeetable.unwrap()
    };

    // The Vault alone, on a Device disk: an external disk or the cloud
    // adds the second kind.
    let two_kinds = Rule {
        min_copies: 2,
        media: 2,
        offsite: 0,
    };
    let have = unmeetable(&mut client, two_kinds).await;
    assert_eq!(
        have.needs,
        vec![Need::Media {
            more: 1,
            of: vec![Media::ExternalDisk, Media::Cloud]
        }]
    );
    assert_eq!(have.ways, vec![vec![Next::AddStore, Next::AddProtonStore]]);

    // The offsite Store gives the cloud, so the third kind can only be an
    // external disk.
    let three_kinds = Rule {
        min_copies: 3,
        media: 3,
        offsite: 1,
    };
    let have = unmeetable(&mut client, three_kinds).await;
    assert_eq!(
        have.needs,
        vec![
            Need::Offsite(1),
            Need::Media {
                more: 1,
                of: vec![Media::ExternalDisk]
            }
        ]
    );
    assert_eq!(
        have.ways,
        vec![vec![Next::AddProtonStore], vec![Next::AddStore]]
    );
    assert_eq!(
        have.meetable,
        Some(Rule {
            min_copies: 1,
            media: 1,
            offsite: 0
        })
    );
}
