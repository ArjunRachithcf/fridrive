//! Restoring earlier Versions, through a real Agent and its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{
    Client, ClientError, FileVersions, Health, ListFiles, Next, ProblemKind, Reason, Restore,
    RpcError, socket_path,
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

/// Starts an Agent with a Library, watching `folder`.
async fn watching(home: &Path, folder: &Path) -> RunningAgent {
    let agent = start(home).await;
    agent.client().await.init().await.unwrap();
    agent.client().await.add(folder).await.unwrap();
    agent
}

async fn start(home: &Path) -> RunningAgent {
    start_with(home, &[]).await
}

async fn start_with(home: &Path, env: &[(&str, &Path)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .envs(env.iter().copied())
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
/// Resolved, as the Agent keeps them (on macOS the temporary folder is
/// behind a symbolic link), so paths the Agent reports compare equal.
/// `paths_through_a_symbolic_link_find_the_same_files` covers the rest.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let home = real.join("home");
    let folder = real.join("watched");
    std::fs::create_dir(&folder).unwrap();
    (root, home, folder)
}

#[tokio::test]
async fn paths_through_a_symbolic_link_find_the_same_files() {
    let (root, home, folder) = dirs();
    std::fs::write(folder.join("kept.txt"), "kept").unwrap();
    std::fs::write(folder.join("gone.txt"), "gone").unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&folder, &link).unwrap();
    // Added through the link, too.
    let agent = watching(&home, &link).await;

    let listed = agent.versions(&link.join("kept.txt")).await;
    assert_eq!(listed.path, folder.join("kept.txt"));
    std::fs::remove_file(folder.join("gone.txt")).unwrap();
    let trashed = agent
        .wait_for(&link.join("gone.txt"), |v| v.trashed_ms.is_some())
        .await;
    let restored = agent
        .client()
        .await
        .restore(&link.join("gone.txt"), trashed.versions[0].recorded_ms)
        .await
        .unwrap();
    assert!(restored.put_back);
    assert_eq!(restored.path, folder.join("gone.txt"));
    assert_eq!(
        std::fs::read_to_string(folder.join("gone.txt")).unwrap(),
        "gone"
    );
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
    // What undoes it.
    assert_eq!(restored.replaced.as_ref(), Some(&edited.versions[1].id));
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
    assert_eq!(restored.replaced, None);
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
    agent.wait_for(&file, |v| v.versions.len() == 2).await;

    // Not there to be opened, before anything noticed it.
    std::fs::rename(folder.join("taxes"), folder.with_extension("away")).unwrap();
    let missing = agent.versions(&file).await;
    std::fs::rename(folder.with_extension("away"), folder.join("taxes")).unwrap();
    assert_eq!(missing.on_disk, None);
    let edited = agent.wait_for(&file, |v| v.on_disk.is_some()).await;

    // Deleted with the folder it was in.
    std::fs::remove_dir_all(folder.join("taxes")).unwrap();
    let trashed = agent.wait_for(&file, |v| v.trashed_ms.is_some()).await;
    assert_eq!(
        trashed.versions, edited.versions,
        "the Trash keeps Versions"
    );
    // Found there by a client, and no longer among the others.
    assert_eq!(
        (edited.on_disk.as_ref(), trashed.on_disk),
        (Some(&file), None)
    );
    let mut listed = Vec::new();
    for in_trash in [true, false] {
        let asked = ListFiles {
            trashed: in_trash,
            limit: Some(9),
            ..ListFiles::default()
        };
        listed.push(
            (agent.client().await)
                .files_page(asked)
                .await
                .unwrap()
                .files,
        );
    }
    assert_eq!(listed[0].len(), 1);
    assert_eq!(listed[0][0].id, trashed.id);
    assert_eq!(listed[0][0].trashed_ms, trashed.trashed_ms);
    assert_eq!(
        listed[0][0].changed_ms,
        Some(edited.versions[1].recorded_ms)
    );
    assert!(listed[1].is_empty());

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
    assert_eq!(e.reason(), Reason::NoSuchVersion);
    assert!(
        e.message.contains("has no Version of") && e.message.contains("from before"),
        "{}",
        e.message
    );
    assert!(!e.message.contains("fri "), "{}", e.message);
    assert_eq!(e.next_step(), Some(&Next::Versions { file: file.clone() }));
    // The first Version, by its id and time, so no client reads the time
    // from the words.
    let first = &agent.versions(&file).await.versions[0];
    let data = e.data.as_deref().unwrap();
    assert_eq!(data.version.as_deref(), Some(first.id.as_str()));
    assert_eq!(data.recorded_ms, Some(first_ms));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first");
    assert_eq!(agent.versions(&file).await.versions.len(), 1);

    // With a later Version too, it is still the first that is named.
    std::fs::write(&file, "second").unwrap();
    let edited = agent.wait_for(&file, |v| v.versions.len() == 2).await;
    let refused = agent.client().await.restore(&file, first_ms - 1).await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    let data = e.data.as_deref().unwrap();
    assert_eq!(
        data.version.as_deref(),
        Some(edited.versions[0].id.as_str())
    );
    assert_eq!(data.recorded_ms, Some(first_ms));

    let unknown = agent
        .client()
        .await
        .restore(&folder.join("never.txt"), first_ms)
        .await;
    let Err(ClientError::Rpc(e)) = unknown else {
        panic!("expected a refusal, got {unknown:?}");
    };
    assert_eq!(e.code, RpcError::NOT_FOUND);
    assert_eq!(e.reason(), Reason::NoSuchFile);
    assert!(e.message.contains("no File at"), "{}", e.message);
}

#[tokio::test]
async fn restoring_a_time_picks_the_last_in_history_timed_by_then_even_when_times_run_backwards() {
    // A clock set back between edits stands in for Devices whose clocks
    // disagree: each later Version is timed earlier than the one before.
    let (_root, home, folder) = dirs();
    let clock = home.with_file_name("clock");
    std::fs::write(&clock, "200000").unwrap();
    let agent = start_with(&home, &[("FRIDRIVE_TEST_CLOCK_FILE", &clock)]).await;
    agent.client().await.init().await.unwrap();
    agent.client().await.add(&folder).await.unwrap();
    let file = folder.join("notes.txt");
    for (n, (skew, text)) in [("200000", "one"), ("100000", "second"), ("0", "third!")]
        .into_iter()
        .enumerate()
    {
        std::fs::write(&clock, skew).unwrap();
        std::fs::write(&file, text).unwrap();
        agent.wait_for(&file, |v| v.versions.len() == n + 1).await;
    }
    let versions = agent.versions(&file).await.versions;
    let (one, second, third) = (&versions[0], &versions[1], &versions[2]);
    assert!(third.recorded_ms < second.recorded_ms && second.recorded_ms < one.recorded_ms);

    // History, not the times, says which is later: at the first's time and
    // at the second's, the third is the last in history timed by then, so
    // only it can be reached by time.
    for at_ms in [one.recorded_ms, second.recorded_ms] {
        let restored = agent.client().await.restore(&file, at_ms).await.unwrap();
        assert!(restored.already_newest && restored.version == third.id);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "third!");
    }

    // Before every time, the refusal names the Version timed earliest, the
    // third, not the first in history.
    let refused = agent
        .client()
        .await
        .restore(&file, third.recorded_ms - 1)
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.reason(), Reason::NoSuchVersion);
    let data = e.data.as_deref().unwrap();
    assert_eq!(data.version.as_deref(), Some(third.id.as_str()));
    assert_eq!(data.recorded_ms, Some(third.recorded_ms));

    // The others are reached by their ids.
    let restored = (agent.client().await)
        .restore_version(&file, &second.id)
        .await
        .unwrap();
    assert_eq!(restored.version, second.id);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "second");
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
    assert_eq!(e.reason(), Reason::WatchedFolderMissing);
    assert_eq!(e.data.as_ref().unwrap().path, Some(folder.clone()));
    assert!(e.message.contains("is missing"), "{}", e.message);
    assert!(!folder.exists(), "the watched folder was recreated");
    // `status` says it as data: the folder missing, to add again. It does once
    // the Agent looked there, which a restore refused does not wait for.
    wait_until_missing(&agent).await;
    let status = agent.client().await.status().await.unwrap();
    let missing = (status.why_incomplete.iter())
        .find(|p| p.kind == ProblemKind::FolderMissing)
        .expect("said as data");
    assert_eq!(missing.path.as_deref(), Some(folder.as_path()));
    assert!(!missing.what.contains("fri "), "{missing:?}");
    assert_eq!(status.problems, std::slice::from_ref(&missing.what));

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
    let a_ms = agent.versions(&folder.join("a.txt")).await.versions[0].recorded_ms;
    let refused = agent
        .client()
        .await
        .restore(&folder.join("a.txt"), a_ms)
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.code, RpcError::BUSY);
    assert_eq!(e.reason(), Reason::WatchedFolderMissing);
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
async fn a_file_seen_on_another_volume_is_neither_trashed_nor_restored_here() {
    // As when its disk, mounted inside the watched folder, is unplugged:
    // the nearest folder still there is on another volume than it was.
    use std::os::unix::ffi::OsStrExt;
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "a").unwrap();
    std::fs::write(folder.join("b.txt"), "b").unwrap();
    let a_ms = {
        let agent = watching(&home, &folder).await;
        agent.versions(&folder.join("a.txt")).await.versions[0].recorded_ms
    };
    index(&home)
        .execute(
            "UPDATE seen SET volume = ?2 WHERE path = ?1",
            rusqlite::params![
                folder.join("a.txt").as_os_str().as_bytes(),
                b"the unplugged disk".as_slice()
            ],
        )
        .unwrap();
    std::fs::remove_file(folder.join("a.txt")).unwrap();
    std::fs::remove_file(folder.join("b.txt")).unwrap();

    let agent = start(&home).await;
    agent
        .wait_for(&folder.join("b.txt"), |v| v.trashed_ms.is_some())
        .await;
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
    assert_eq!(e.reason(), Reason::DiskMissing);
    assert!(e.message.contains("not connected"), "{}", e.message);
    assert!(!folder.join("a.txt").exists());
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

/// A File, its Versions and a short File name the same ids, which a
/// client links them by and keeps across a rename (ADR 0026).
#[tokio::test]
async fn files_versions_and_short_files_carry_their_ids_across_a_rename() {
    let (_root, home, folder) = dirs();
    let file = folder.join("tax.pdf");
    std::fs::write(&file, "first").unwrap();
    let agent = watching(&home, &folder).await;
    std::fs::write(&file, "second").unwrap();
    let before = agent.wait_for(&file, |v| v.versions.len() == 2).await;

    let listed = agent.client().await.files().await.unwrap().files;
    assert_eq!(listed.len(), 1);
    let id = listed[0].id.clone();
    assert!(!id.is_empty());
    assert_eq!(before.id, id);
    let version_ids: Vec<&str> = before.versions.iter().map(|v| v.id.as_str()).collect();
    assert!(version_ids.iter().all(|v| !v.is_empty()) && version_ids[0] != version_ids[1]);

    // Only the Vault holds Copies, so a Rule of two Copies leaves it short.
    let mut client = agent.client().await;
    client
        .set_rule(fridrive_protocol::Rule {
            min_copies: 2,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    let status = client.status().await.unwrap();
    assert_eq!(status.short[0].id, id, "{status:?}");

    let renamed = folder.join("tax-2026.pdf");
    std::fs::rename(&file, &renamed).unwrap();
    let after = agent.wait_for(&renamed, |v| v.path == renamed).await;
    assert_eq!(after.id, id);
    let listed = agent.client().await.files().await.unwrap().files;
    assert_eq!(
        (listed[0].id.as_str(), &listed[0].path),
        (id.as_str(), &renamed)
    );
    // The history by the File's id, wherever it is now.
    let by_id = agent.client().await.versions_by_id(&id).await.unwrap();
    assert_eq!(by_id, after);
    let ids_after: Vec<&str> = by_id.versions.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids_after, version_ids);
    // `get` takes the id too.
    let out = tempfile::tempdir().unwrap();
    let to = out.path().join("got");
    let got = agent.client().await.get_by_id(&id, &to).await.unwrap();
    assert_eq!(
        (got.size, std::fs::read(&to).unwrap()),
        (6, b"second".to_vec())
    );

    // Only the form ids are written in names a File; and `versions` needs
    // a path or an id.
    let refused = agent
        .client()
        .await
        .versions_by_id(&id.to_uppercase())
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.reason(), Reason::NoSuchFile);
    let refused = (agent.client().await)
        .call::<FileVersions>("versions", serde_json::json!({}))
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(
        (e.code, e.reason()),
        (RpcError::INVALID_PARAMS, Reason::BadParams)
    );

    let unknown = agent
        .client()
        .await
        .versions_by_id("00000000-0000-0000-0000-000000000000")
        .await;
    let Err(ClientError::Rpc(e)) = unknown else {
        panic!("expected a refusal, got {unknown:?}");
    };
    assert_eq!(
        (e.code, e.reason()),
        (RpcError::NOT_FOUND, Reason::NoSuchFile)
    );
}

/// What undoes a restore undoes nothing done since, and a File asked for by
/// its id is never another that took its path.
#[tokio::test]
async fn a_restore_that_no_longer_fits_what_is_there_is_refused() {
    let (_root, home, folder) = dirs();
    let file = folder.join("notes.txt");
    std::fs::write(&file, "first").unwrap();
    let agent = watching(&home, &folder).await;
    std::fs::write(&file, "second").unwrap();
    let edited = agent.wait_for(&file, |v| v.versions.len() == 2).await;
    let mut client = agent.client().await;
    let mut asked = Restore {
        file: file.clone(),
        id: Some(edited.id.clone()),
        version: Some(edited.versions[0].id.clone()),
        ..Restore::default()
    };
    let restored = client.restore_as(asked.clone()).await.unwrap();
    let after = agent.versions(&file).await;
    assert_eq!(restored.newest.as_ref(), Some(&after.versions[2].id));
    assert_eq!(after.on_disk_version, restored.newest);

    asked.version = restored.replaced;
    asked.newest = restored.newest;
    let refusal =
        async |client: &mut Client, asked: &Restore| match client.restore_as(asked.clone()).await {
            Err(ClientError::Rpc(e)) => e.reason(),
            other => panic!("expected a refusal, got {other:?}"),
        };
    // Saved since, then deleted.
    std::fs::write(&file, "third!").unwrap();
    agent.wait_for(&file, |v| v.versions.len() == 4).await;
    let reason = refusal(&mut client, &asked).await;
    assert_eq!(reason, Reason::ChangedSince);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "third!");
    asked.newest = agent.versions(&file).await.on_disk_version;
    std::fs::remove_file(&file).unwrap();
    agent.wait_for(&file, |v| v.trashed_ms.is_some()).await;
    let reason = refusal(&mut client, &asked).await;
    assert_eq!(reason, Reason::ChangedSince);
    assert!(!file.exists());

    // Another File takes its place, and is left alone; then that one is
    // renamed away.
    asked.newest = None;
    let other = folder.join("other.txt");
    std::fs::write(&other, "another").unwrap();
    let other_id = agent.wait_for(&other, |v| !v.versions.is_empty()).await.id;
    std::fs::rename(&other, &file).unwrap();
    agent.wait_for(&file, |v| v.id == other_id).await;
    for id in [edited.id.as_str(), "no id"] {
        asked.id = Some(id.to_owned());
        let reason = refusal(&mut client, &asked).await;
        assert_eq!(reason, Reason::FileNotThere);
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "another");
    std::fs::rename(&file, folder.join("renamed.txt")).unwrap();
    agent
        .wait_for(&folder.join("renamed.txt"), |v| v.id == other_id)
        .await;
    asked.id = Some(other_id);
    let reason = refusal(&mut client, &asked).await;
    assert_eq!(reason, Reason::FileNotThere);
}

/// `restore` picks a Version by its id, exactly, as a client that listed
/// the Versions holds it; by time stays for one that types a time.
#[tokio::test]
async fn restoring_picks_a_version_by_its_id() {
    let (_root, home, folder) = dirs();
    let file = folder.join("notes.txt");
    std::fs::write(&file, "first").unwrap();
    std::fs::write(folder.join("other.txt"), "other").unwrap();
    let agent = watching(&home, &folder).await;
    std::fs::write(&file, "second").unwrap();
    let edited = agent.wait_for(&file, |v| v.versions.len() == 2).await;
    let first = &edited.versions[0];

    let restored = agent
        .client()
        .await
        .restore_version(&file, &first.id)
        .await
        .unwrap();
    assert_eq!(restored.version, first.id);
    assert_eq!(restored.from_ms, first.recorded_ms);
    assert!(!restored.already_newest && !restored.put_back);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first");
    let after = agent.versions(&file).await;
    assert_eq!(after.versions.len(), 3);
    assert_ne!(after.versions[2].id, first.id, "a restore adds a Version");

    // By time, the reply names the Version brought back too.
    let by_time = agent
        .client()
        .await
        .restore(&file, edited.versions[1].recorded_ms)
        .await
        .unwrap();
    assert_eq!(by_time.version, edited.versions[1].id);

    // A Version of another File, or none, is no Version of this one.
    let other = agent.versions(&folder.join("other.txt")).await;
    for id in [other.versions[0].id.as_str(), "not an id"] {
        let refused = agent.client().await.restore_version(&file, id).await;
        let Err(ClientError::Rpc(e)) = refused else {
            panic!("expected a refusal, got {refused:?}");
        };
        assert_eq!(
            (e.code, e.reason()),
            (RpcError::NOT_FOUND, Reason::NoSuchVersion)
        );
        assert_eq!(e.next_step(), Some(&Next::Versions { file: file.clone() }));
        let data = e.data.as_deref().unwrap();
        assert_eq!((&data.version, data.recorded_ms), (&None, None));
    }
    // Both ways at once, or neither, is no one Version.
    let first_id = first.id.clone();
    for params in [
        serde_json::json!({"file": file, "at_ms": first.recorded_ms, "version": first_id}),
        serde_json::json!({"file": file}),
    ] {
        let refused = (agent.client().await)
            .call::<serde_json::Value>("restore", params)
            .await;
        let Err(ClientError::Rpc(e)) = refused else {
            panic!("expected a refusal, got {refused:?}");
        };
        assert_eq!(
            (e.code, e.reason()),
            (RpcError::INVALID_PARAMS, Reason::BadParams)
        );
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "second");
}

#[tokio::test]
async fn a_file_changed_since_its_folder_became_skipped_is_not_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let (home, folder) = (root.path().join("home"), root.path().join("watched"));
    let built = folder.join("built");
    std::fs::create_dir_all(&built).unwrap();
    // As the Agent names it: `/var` is a link on macOS.
    let built = built.canonicalize().unwrap();
    let file = built.join("a.txt");
    std::fs::write(&file, "recorded").unwrap();
    let agent = watching(&home, &folder).await;
    let tag = "Signature: 8a477f597d28d172789f06886806bc55";
    std::fs::write(built.join("CACHEDIR.TAG"), tag).unwrap();
    std::fs::write(&file, "changed since").unwrap();

    let restored = agent.client().await.restore(&file, u64::MAX).await;
    let Err(ClientError::Rpc(e)) = restored else {
        panic!("{restored:?}");
    };
    assert_eq!(e.reason(), Reason::FolderSkipped);
    assert_eq!(e.code, RpcError::INVALID_PARAMS);
    assert_eq!(e.data.as_ref().unwrap().path, Some(file.clone()));
    assert_eq!(e.next_step(), Some(&Next::Get { file: file.clone() }));
    assert!(e.message.contains("nothing was overwritten"), "{e:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed since");

    // What that step says to do.
    let to = root.path().join("a.txt");
    agent.client().await.get(&file, &to).await.unwrap();
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "recorded");
}

/// What the Trash lists, by path and id.
async fn in_trash(agent: &RunningAgent) -> Vec<(PathBuf, String)> {
    let listed = agent.client().await.trash(None).await.unwrap().files;
    listed.into_iter().map(|f| (f.path, f.id)).collect()
}

/// #356: a File in the Trash stays there when another is renamed to its
/// path, and comes back once that path is free.
#[tokio::test]
async fn a_file_in_the_trash_stays_there_when_another_is_renamed_to_its_path() {
    let (_root, home, folder) = dirs();
    let (a, b) = (folder.join("a.txt"), folder.join("b.txt"));
    std::fs::write(&a, "a's contents").unwrap();
    std::fs::write(&b, "b").unwrap();
    let agent = watching(&home, &folder).await;
    let b_id = agent.versions(&b).await.id;
    std::fs::remove_file(&a).unwrap();
    let deleted = agent.wait_for(&a, |v| v.trashed_ms.is_some()).await;
    std::fs::rename(&b, &a).unwrap();
    agent.wait_for(&a, |v| v.id == b_id).await;

    assert_eq!(in_trash(&agent).await, [(a.clone(), deleted.id.clone())]);
    let mut client = agent.client().await;
    // With its Versions, each in the Stores that held it.
    let kept = client.versions_by_id(&deleted.id).await.unwrap();
    assert_eq!(kept, deleted);
    assert_eq!(kept.versions[0].stores.as_ref().unwrap().len(), 1);

    let put_back = Restore {
        file: a.clone(),
        id: Some(deleted.id.clone()),
        version: Some(deleted.versions[0].id.clone()),
        ..Restore::default()
    };
    let Err(ClientError::Rpc(refused)) = client.restore_as(put_back.clone()).await else {
        panic!("restored over another File");
    };
    assert_eq!(refused.reason(), Reason::FileNotThere);
    assert!(refused.message.contains("is taken"), "{}", refused.message);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "b");

    std::fs::rename(&a, &b).unwrap();
    agent.wait_for(&b, |v| v.id == b_id).await;
    let restored = client.restore_as(put_back).await.unwrap();
    assert!(restored.put_back && restored.already_newest);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a's contents");
    assert_eq!(agent.versions(&a).await.id, deleted.id);
    assert_eq!(in_trash(&agent).await, []);
}

/// Two Files deleted from one path are both in the Trash; by its id, either
/// is put back.
#[tokio::test]
async fn each_of_two_files_deleted_from_one_path_can_be_put_back() {
    let (_root, home, folder) = dirs();
    let (a, b) = (folder.join("a.txt"), folder.join("b.txt"));
    std::fs::write(&a, "first there").unwrap();
    std::fs::write(&b, "there after it").unwrap();
    let agent = watching(&home, &folder).await;
    let b_id = agent.versions(&b).await.id;
    std::fs::remove_file(&a).unwrap();
    let first = agent.wait_for(&a, |v| v.trashed_ms.is_some()).await;
    std::fs::rename(&b, &a).unwrap();
    agent.wait_for(&a, |v| v.id == b_id).await;
    std::fs::remove_file(&a).unwrap();
    // The path alone means the one deleted last.
    let last = agent.wait_for(&a, |v| v.trashed_ms.is_some()).await;
    assert_eq!(last.id, b_id);
    assert_eq!(in_trash(&agent).await.len(), 2);

    let put_back = Restore {
        file: a.clone(),
        id: Some(first.id.clone()),
        version: Some(first.versions[0].id.clone()),
        ..Restore::default()
    };
    let restored = (agent.client().await).restore_as(put_back).await.unwrap();
    assert!(restored.put_back);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "first there");
    assert_eq!(agent.versions(&a).await.id, first.id);
    assert_eq!(in_trash(&agent).await, [(a, b_id)]);
}
