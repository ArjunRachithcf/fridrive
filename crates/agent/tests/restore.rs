//! Restoring earlier Versions, through a real Agent and its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{Client, ClientError, FileVersions, Health, RpcError, socket_path};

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

/// Starts an Agent with a Library, watching `folder`.
async fn watching(home: &Path, folder: &Path) -> RunningAgent {
    let agent = start(home).await;
    agent.client().await.init().await.unwrap();
    agent.client().await.add(folder).await.unwrap();
    agent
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

    async fn versions(&self, file: &Path) -> FileVersions {
        self.client().await.versions(file).await.unwrap()
    }

    /// Waits until `file`'s Versions satisfy `ok`, and fails if they do not.
    async fn wait_for(&self, file: &Path, ok: impl Fn(&FileVersions) -> bool) -> FileVersions {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(versions) = self.client().await.versions(file).await
                && ok(&versions)
            {
                return versions;
            }
            assert!(Instant::now() < deadline, "never got there for {file:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn wait_until_ok(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = self.client().await.status().await.unwrap();
            if status.health == Health::Ok {
                return;
            }
            assert!(Instant::now() < deadline, "never ok: {status:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn total_versions(&self) -> u64 {
        self.client().await.status().await.unwrap().versions
    }
}

/// A folder to watch and a home for the Agent, side by side.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let folder = root.path().join("watched");
    std::fs::create_dir(&folder).unwrap();
    (root, home, folder)
}

/// Bytes that span several chunks, different for each `seed`.
fn contents(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

#[tokio::test]
async fn restoring_brings_back_the_exact_bytes_and_keeps_the_current_version() {
    let (_root, home, folder) = dirs();
    let file = folder.join("report.bin");
    let first = contents(1, 3 << 20);
    std::fs::write(&file, &first).unwrap();
    let agent = watching(&home, &folder).await;
    let before = agent.versions(&file).await;
    assert_eq!(before.versions.len(), 1);
    let first_ms = before.versions[0].recorded_ms;

    // An edit that keeps some chunks and changes others.
    let mut second = first.clone();
    second[2 << 20..].copy_from_slice(&contents(2, 1 << 20));
    std::fs::write(&file, &second).unwrap();
    let edited = agent.wait_for(&file, |v| v.versions.len() == 2).await;
    let second_ms = edited.versions[1].recorded_ms;
    assert!(second_ms > first_ms);

    let restored = agent
        .client()
        .await
        .restore(&file, second_ms - 1)
        .await
        .unwrap();
    assert_eq!(restored.from_ms, first_ms);
    assert!(!restored.put_back && !restored.already_newest);
    assert!(std::fs::read(&file).unwrap() == first, "not byte-identical");

    // The restored Version is the newest, and the one it replaced is kept.
    let after = agent.versions(&file).await;
    assert_eq!(after.versions.len(), 3);
    assert_eq!(&after.versions[..2], &edited.versions[..]);
    assert_eq!(after.versions[2].size, first.len() as u64);

    // The watcher sees the restored file as already recorded: a file
    // written after it is recorded, and nothing more.
    std::fs::write(folder.join("later.txt"), "settles the restore").unwrap();
    agent
        .wait_for(&folder.join("later.txt"), |v| v.versions.len() == 1)
        .await;
    assert_eq!(agent.total_versions().await, 4);

    // The Version before the restore can be brought back the same way.
    agent
        .client()
        .await
        .restore(&file, after.versions[1].recorded_ms)
        .await
        .unwrap();
    assert!(
        std::fs::read(&file).unwrap() == second,
        "not byte-identical"
    );
    assert_eq!(agent.versions(&file).await.versions.len(), 4);
}

#[tokio::test]
async fn restoring_the_newest_version_changes_nothing() {
    let (_root, home, folder) = dirs();
    let file = folder.join("notes.txt");
    std::fs::write(&file, "only").unwrap();
    let agent = watching(&home, &folder).await;
    let now_ms = agent.versions(&file).await.versions[0].recorded_ms + 60_000;

    let restored = agent.client().await.restore(&file, now_ms).await.unwrap();
    assert!(restored.already_newest && !restored.put_back);
    assert_eq!(agent.versions(&file).await.versions.len(), 1);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "only");
}

#[tokio::test]
async fn restoring_a_file_in_the_trash_puts_it_back_first() {
    let (_root, home, folder) = dirs();
    std::fs::create_dir(folder.join("taxes")).unwrap();
    let file = folder.join("taxes/2025.pdf");
    std::fs::write(&file, "first").unwrap();
    let agent = watching(&home, &folder).await;
    std::fs::write(&file, "second").unwrap();
    let edited = agent.wait_for(&file, |v| v.versions.len() == 2).await;

    // Deleted with the folder it was in.
    std::fs::remove_dir_all(folder.join("taxes")).unwrap();
    let trashed = agent.wait_for(&file, |v| v.trashed_ms.is_some()).await;
    assert_eq!(
        trashed.versions, edited.versions,
        "the Trash keeps Versions"
    );

    let restored = agent
        .client()
        .await
        .restore(&file, edited.versions[0].recorded_ms)
        .await
        .unwrap();
    assert!(restored.put_back && !restored.already_newest);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first");
    let after = agent.versions(&file).await;
    assert_eq!(after.trashed_ms, None);
    assert_eq!(after.versions.len(), 3);

    // And it is watched again.
    std::fs::write(&file, "third").unwrap();
    agent.wait_for(&file, |v| v.versions.len() == 4).await;
}

#[tokio::test]
async fn a_deleted_file_saved_again_is_back_from_the_trash() {
    let (_root, home, folder) = dirs();
    let file = folder.join("notes.txt");
    std::fs::write(&file, "first").unwrap();
    let agent = watching(&home, &folder).await;

    std::fs::remove_file(&file).unwrap();
    agent.wait_for(&file, |v| v.trashed_ms.is_some()).await;
    std::fs::write(&file, "saved again").unwrap();
    agent
        .wait_for(&file, |v| v.trashed_ms.is_none() && v.versions.len() == 2)
        .await;
}

#[tokio::test]
async fn a_moved_file_is_not_trashed() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "moving").unwrap();
    let agent = watching(&home, &folder).await;

    std::fs::rename(folder.join("a.txt"), folder.join("b.txt")).unwrap();
    let moved = agent
        .wait_for(&folder.join("b.txt"), |v| v.versions.len() == 1)
        .await;
    assert_eq!(moved.trashed_ms, None);
}

#[tokio::test]
async fn restoring_a_time_before_the_file_existed_fails_clearly() {
    let (_root, home, folder) = dirs();
    let file = folder.join("notes.txt");
    std::fs::write(&file, "first").unwrap();
    let agent = watching(&home, &folder).await;
    let first_ms = agent.versions(&file).await.versions[0].recorded_ms;

    let refused = agent.client().await.restore(&file, first_ms - 1).await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.code, RpcError::NOT_FOUND);
    assert!(
        e.message.contains("has no Version of") && e.message.contains("from before"),
        "{}",
        e.message
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first");
    assert_eq!(agent.versions(&file).await.versions.len(), 1);

    let unknown = agent
        .client()
        .await
        .restore(&folder.join("never.txt"), first_ms)
        .await;
    let Err(ClientError::Rpc(e)) = unknown else {
        panic!("expected a refusal, got {unknown:?}");
    };
    assert_eq!(e.code, RpcError::NOT_FOUND);
    assert!(e.message.contains("no File at"), "{}", e.message);
}

#[tokio::test]
async fn restoring_into_a_missing_watched_folder_is_refused_and_trashes_nothing() {
    let (root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "a").unwrap();
    std::fs::write(folder.join("b.txt"), "b").unwrap();
    let agent = watching(&home, &folder).await;
    let a_ms = agent.versions(&folder.join("a.txt")).await.versions[0].recorded_ms;

    // As if its disk were unplugged.
    let away = root.path().join("unplugged");
    std::fs::rename(&folder, &away).unwrap();
    agent
        .wait_for(&folder.join("a.txt"), |_| !folder.exists())
        .await;
    let refused = agent
        .client()
        .await
        .restore(&folder.join("a.txt"), a_ms)
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.code, RpcError::BUSY);
    assert!(e.message.contains("is missing"), "{}", e.message);
    assert!(!folder.exists(), "the watched folder was recreated");

    std::fs::rename(&away, &folder).unwrap();
    std::fs::write(folder.join("c.txt"), "settles the return").unwrap();
    agent
        .wait_for(&folder.join("c.txt"), |v| v.versions.len() == 1)
        .await;
    for name in ["a.txt", "b.txt"] {
        assert_eq!(agent.versions(&folder.join(name)).await.trashed_ms, None);
    }
}

#[tokio::test]
async fn restoring_a_path_that_is_now_a_folder_is_refused() {
    let (_root, home, folder) = dirs();
    let file = folder.join("notes");
    std::fs::write(&file, "notes").unwrap();
    let agent = watching(&home, &folder).await;
    let first_ms = agent.versions(&file).await.versions[0].recorded_ms;

    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let refused = agent.client().await.restore(&file, first_ms).await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert!(e.message.contains("no longer a file"), "{}", e.message);
    assert!(file.is_dir());
}

#[tokio::test]
async fn a_watched_folder_now_on_another_device_is_missing_not_deleted() {
    // An unmounted disk leaves an empty mountpoint on the disk below; here
    // a link to an empty folder on another device stands in for it.
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return; // no second device to use (macOS)
    };
    let (root, home, folder) = dirs();
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| std::fs::metadata(p).unwrap().dev();
    if dev(other.path()) == dev(root.path()) {
        return;
    }
    std::fs::write(folder.join("a.txt"), "a").unwrap();
    std::fs::write(folder.join("b.txt"), "b").unwrap();
    let agent = watching(&home, &folder).await;
    let a_ms = agent.versions(&folder.join("a.txt")).await.versions[0].recorded_ms;

    let away = root.path().join("unplugged");
    std::fs::rename(&folder, &away).unwrap();
    std::os::unix::fs::symlink(other.path(), &folder).unwrap();
    // A restore does not write onto the other device.
    let refused = agent
        .client()
        .await
        .restore(&folder.join("a.txt"), a_ms)
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.code, RpcError::BUSY);
    assert!(e.message.contains("is missing"), "{}", e.message);
    assert!(std::fs::read_dir(other.path()).unwrap().next().is_none());

    // Nor does the scan after a restart take its Files for deleted.
    drop(agent);
    let agent = start(&home).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = agent.client().await.status().await.unwrap();
        if status.health == Health::Incomplete && status.problems[0].contains("missing") {
            break;
        }
        assert!(Instant::now() < deadline, "never missing: {status:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for name in ["a.txt", "b.txt"] {
        assert_eq!(agent.versions(&folder.join(name)).await.trashed_ms, None);
    }

    // Back on its own device, it is watched again.
    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(&away, &folder).unwrap();
    agent.wait_until_ok().await;
    std::fs::write(folder.join("c.txt"), "settles the return").unwrap();
    agent
        .wait_for(&folder.join("c.txt"), |v| v.versions.len() == 1)
        .await;
    for name in ["a.txt", "b.txt"] {
        assert_eq!(agent.versions(&folder.join(name)).await.trashed_ms, None);
    }
}

#[tokio::test]
async fn a_temporary_file_left_by_a_restore_is_removed() {
    let (_root, home, folder) = dirs();
    let leftover = folder.join(".notes.txt.fridrive-restore.tmp");
    std::fs::write(&leftover, "half a restore").unwrap();
    let _agent = watching(&home, &folder).await;
    assert!(!leftover.exists());
}

// The Agent's own records are changed below, while it is stopped, to stand
// in for what a test cannot cause: a folder kept by an older Agent, another
// disk at a folder's place, a File whose volume could not be told.

fn index(home: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(home.join("folders.sqlite")).unwrap()
}

fn set_folder_volume(home: &Path, folder: &Path, volume: Option<&[u8]>) {
    use std::os::unix::ffi::OsStrExt;
    let changed = index(home)
        .execute(
            "UPDATE folders SET volume = ?2 WHERE path = ?1",
            rusqlite::params![folder.as_os_str().as_bytes(), volume],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// Waits until `status` shows the first problem containing `missing`.
async fn wait_until_missing(agent: &RunningAgent) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = agent.client().await.status().await.unwrap();
        if status.health == Health::Incomplete && status.problems[0].contains("missing") {
            return;
        }
        assert!(Instant::now() < deadline, "never missing: {status:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_folder_on_another_volume_is_missing_until_added_again() {
    let (_root, home, folder) = dirs();
    let folder = std::fs::canonicalize(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "a").unwrap();
    drop(watching(&home, &folder).await);
    set_folder_volume(&home, &folder, Some(b"another disk"));

    let agent = start(&home).await;
    wait_until_missing(&agent).await;
    std::fs::remove_file(folder.join("a.txt")).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(agent.versions(&folder.join("a.txt")).await.trashed_ms, None);

    // The right disk after all: added again, it is watched.
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_until_ok().await;
    agent
        .wait_for(&folder.join("a.txt"), |v| v.trashed_ms.is_some())
        .await;
}

#[tokio::test]
async fn an_empty_mountpoint_of_a_folder_kept_without_a_volume_trashes_nothing() {
    // A folder kept by an Agent from before volumes were, started while its
    // disk is unmounted: an empty mountpoint, on another volume, in its
    // place.
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return; // no second volume to use (macOS)
    };
    let (root, home, folder) = dirs();
    let folder = std::fs::canonicalize(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "a").unwrap();
    let a_ms = {
        let agent = watching(&home, &folder).await;
        agent.versions(&folder.join("a.txt")).await.versions[0].recorded_ms
    };
    set_folder_volume(&home, &folder, None);
    let away = root.path().join("unmounted");
    std::fs::rename(&folder, &away).unwrap();
    std::os::unix::fs::symlink(other.path(), &folder).unwrap();

    let agent = start(&home).await;
    agent.wait_until_ok().await;
    // Time for the scan on start, which finds a.txt gone.
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(agent.versions(&folder.join("a.txt")).await.trashed_ms, None);
    let refused = agent
        .client()
        .await
        .restore(&folder.join("a.txt"), a_ms)
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.code, RpcError::BUSY);
    assert!(e.message.contains("not connected"), "{}", e.message);
    assert!(!other.path().join("a.txt").exists());
}

#[tokio::test]
async fn a_file_whose_volume_is_unknown_is_never_trashed() {
    use std::os::unix::ffi::OsStrExt;
    let (_root, home, folder) = dirs();
    let folder = std::fs::canonicalize(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "a").unwrap();
    std::fs::write(folder.join("b.txt"), "b").unwrap();
    drop(watching(&home, &folder).await);
    // As for a File seen on FAT, or by an Agent from before volumes were.
    index(&home)
        .execute(
            "UPDATE seen SET volume = NULL WHERE path = ?1",
            [folder.join("a.txt").as_os_str().as_bytes()],
        )
        .unwrap();
    std::fs::remove_file(folder.join("a.txt")).unwrap();
    std::fs::remove_file(folder.join("b.txt")).unwrap();

    let agent = start(&home).await;
    agent
        .wait_for(&folder.join("b.txt"), |v| v.trashed_ms.is_some())
        .await;
    assert_eq!(agent.versions(&folder.join("a.txt")).await.trashed_ms, None);
}
