//! Stores and the Rule, through a real Agent and its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, LibraryRule, Placements, StoreKind, Stores, SystemClock,
};
use fridrive_protocol::{Client, ClientError, RpcError, Rule, StoreEntry, socket_path};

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
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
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
    let agent = start(home).await;
    agent.client().await.init().await.unwrap();
    agent
}

fn invalid(result: Result<(), ClientError>) -> String {
    match result {
        Err(ClientError::Rpc(RpcError {
            code: RpcError::INVALID_PARAMS,
            message,
        })) => message,
        other => panic!("expected INVALID_PARAMS, got {other:?}"),
    }
}

#[tokio::test]
async fn a_local_disk_store_and_a_rule_show_in_status() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;

    let status = client.status().await.unwrap();
    assert_eq!(status.stores, vec![StoreEntry::Vault]);
    assert_eq!(status.rule, None);

    client.add_store(&disk).await.unwrap();
    client.add_store(&disk).await.unwrap();
    client.set_rule(Rule { min_copies: 2 }).await.unwrap();

    let status = client.status().await.unwrap();
    assert_eq!(
        status.stores,
        vec![StoreEntry::Vault, StoreEntry::LocalDisk { path: disk }]
    );
    assert_eq!(status.rule, Some(Rule { min_copies: 2 }));

    // Kept across a restart.
    drop(client);
    drop(agent);
    let agent = start(&home).await;
    let status = agent.client().await.status().await.unwrap();
    assert_eq!(status.stores.len(), 2);
    assert_eq!(status.rule, Some(Rule { min_copies: 2 }));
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
    let why = invalid(client.add_store(&inside).await);
    assert!(why.contains("watched folder"), "{why}");
    let why = invalid(client.add_store(&watched).await);
    assert!(why.contains("watched folder"), "{why}");
    let why = invalid(client.add_store(&home.join("vault")).await);
    assert!(why.contains("own storage"), "{why}");

    // Nor is a folder holding a Store watched.
    client.add_store(&disk).await.unwrap();
    let why = invalid(client.add(&disk).await);
    assert!(why.contains("Store"), "{why}");
    let why = invalid(client.add(&disk.join("..")).await);
    assert!(why.contains("Store"), "{why}");
    assert_eq!(client.status().await.unwrap().stores.len(), 2);
}

#[tokio::test]
async fn a_store_folder_must_be_there_and_a_rule_needs_a_copy() {
    let (_root, home, _, disk) = dirs();
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;

    let why = invalid(client.add_store(&disk.join("unplugged")).await);
    assert!(why.contains("unplugged"), "{why}");
    let why = invalid(client.add_store(Path::new("relative")).await);
    assert!(why.contains("absolute"), "{why}");
    let why = invalid(client.set_rule(Rule { min_copies: 0 }).await);
    assert!(why.contains("at least 1"), "{why}");

    let status = client.status().await.unwrap();
    assert_eq!(status.stores, vec![StoreEntry::Vault]);
    assert_eq!(status.rule, None);
}

#[tokio::test]
async fn stores_and_rules_need_a_library() {
    let (_root, home, _, disk) = dirs();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    for result in [
        client.add_store(&disk).await,
        client.set_rule(Rule { min_copies: 2 }).await,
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
    client.add_store(&disk).await.unwrap();
    client.set_rule(Rule { min_copies: 2 }).await.unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    client.add(&watched).await.unwrap();
    assert_eq!(client.status().await.unwrap().versions, 1);
    drop(client);
    drop(agent);

    let catalog = Catalog::open(
        Db::File(home.join("library.sqlite")),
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
    assert_eq!(rule.missing(&placements[0]), 1, "one more Copy is needed");
}
