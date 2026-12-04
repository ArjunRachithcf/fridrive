//! Watched folders, through a real Agent and its socket: `add`, then what
//! `status` counts as the folder changes.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{Client, ClientError, Health, RpcError, Status, socket_path};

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

    async fn status(&self) -> Status {
        self.client().await.status().await.unwrap()
    }

    /// Waits until the Library holds exactly `files` Files and `versions`
    /// Versions, and fails if it does not get there.
    async fn wait_for(&self, files: u64, versions: u64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = self.status().await;
            if (status.files, status.versions) == (files, versions) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected {files} Files and {versions} Versions, have {} and {}",
                status.files,
                status.versions
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Waits until `status` satisfies `ok`, and fails if it does not.
    async fn wait_until(&self, ok: impl Fn(&Status) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = self.status().await;
            if ok(&status) {
                return;
            }
            assert!(Instant::now() < deadline, "never got there: {status:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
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

async fn started_with_library(home: &Path) -> RunningAgent {
    let agent = start(home).await;
    agent.client().await.init().await.unwrap();
    agent
}

#[tokio::test]
async fn edits_make_versions_and_renames_and_moves_keep_the_file() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("notes.txt"), "first").unwrap();
    let agent = started_with_library(&home).await;

    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(
        (agent.status().await.files, agent.status().await.versions),
        (1, 1),
        "the Files already there are recorded when add returns"
    );

    std::fs::write(folder.join("notes.txt"), "first, then more").unwrap();
    agent.wait_for(1, 2).await;

    // Saved the way many editors do: a temporary file renamed over it.
    std::fs::write(folder.join(".notes.txt.tmp"), "saved atomically").unwrap();
    std::fs::rename(folder.join(".notes.txt.tmp"), folder.join("notes.txt")).unwrap();
    agent.wait_for(1, 3).await;

    std::fs::rename(folder.join("notes.txt"), folder.join("renamed.txt")).unwrap();
    std::fs::create_dir(folder.join("sub")).unwrap();
    std::fs::rename(folder.join("renamed.txt"), folder.join("sub/moved.txt")).unwrap();
    // A whole folder moving moves its Files too.
    std::fs::rename(folder.join("sub"), folder.join("elsewhere")).unwrap();
    // Recorded after the moves, so once it is there the moves are too.
    std::fs::write(folder.join("later.txt"), "later").unwrap();
    agent.wait_for(2, 4).await;

    std::fs::write(folder.join("elsewhere/moved.txt"), "edited after moving").unwrap();
    agent.wait_for(2, 5).await;
}

#[tokio::test]
async fn a_slow_save_through_a_temporary_file_keeps_the_file() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("notes.txt"), "first").unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    // Written for long enough to be recorded on its own, then renamed over.
    std::fs::write(folder.join("notes.txt.new"), "second, written slowly").unwrap();
    agent.wait_for(2, 2).await;
    std::fs::rename(folder.join("notes.txt.new"), folder.join("notes.txt")).unwrap();
    // A new Version of notes.txt, not the temporary File moved onto it.
    agent.wait_for(2, 3).await;
}

#[tokio::test]
async fn a_file_moved_and_edited_at_once_keeps_its_identity() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "first").unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    std::fs::rename(folder.join("a.txt"), folder.join("b.txt")).unwrap();
    std::fs::write(folder.join("b.txt"), "first, then edited").unwrap();
    agent.wait_for(1, 2).await;

    // Its old path is free for a new File.
    std::fs::write(folder.join("a.txt"), "someone new").unwrap();
    agent.wait_for(2, 3).await;
}

#[tokio::test]
async fn built_in_exclusions_are_skipped() {
    let root = tempfile::tempdir().unwrap();
    // FriDrive's own storage inside the watched folder.
    let home = root.path().join(".fridrive");
    let folder = root.path();
    for skipped in [
        "node_modules/left-pad/index.js",
        "project/target/debug/app",
        "project/.venv/bin/python",
        ".cache/thumbs/1.png",
        "project/__pycache__/m.pyc",
        "project/tmp/scratch.txt",
        "project/.main.rs.swp",
        "project/main.rs~",
        "project/.#main.rs",
        "project/~$report.docx",
        "project/download.tmp",
        "project/.DS_Store",
    ] {
        let path = folder.join(skipped);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "skipped").unwrap();
    }
    std::fs::write(folder.join("project/main.rs"), "fn main() {}").unwrap();
    // Only folders named like an excluded folder are skipped.
    std::fs::write(folder.join("project/target.txt"), "kept").unwrap();
    std::fs::write(folder.join("target"), "a file, kept").unwrap();
    let agent = started_with_library(&home).await;

    agent.client().await.add(folder).await.unwrap();
    agent.wait_for(3, 3).await;

    std::fs::create_dir_all(folder.join("project/node_modules/new")).unwrap();
    std::fs::write(folder.join("project/node_modules/new/x.js"), "skipped").unwrap();
    std::fs::write(folder.join("project/target/debug/app"), "rebuilt").unwrap();
    std::fs::write(folder.join("project/.lib.rs.swp"), "skipped").unwrap();
    std::fs::write(folder.join("project/lib.rs"), "pub fn f() {}").unwrap();
    agent.wait_for(4, 4).await;
}

/// The inotify watches a process holds, from /proc.
#[cfg(target_os = "linux")]
fn inotify_watches(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/fdinfo"))
        .unwrap()
        .flatten()
        .map(|fd| {
            std::fs::read_to_string(fd.path())
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with("inotify wd:"))
                .count()
        })
        .sum()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn excluded_folders_are_not_watched() {
    let (_root, home, folder) = dirs();
    for i in 0..50 {
        std::fs::create_dir_all(folder.join(format!("app/node_modules/pkg{i}/lib"))).unwrap();
    }
    std::fs::create_dir_all(folder.join("app/src")).unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    // watched, app, app/src
    assert_eq!(inotify_watches(agent.child.id()), 3);

    std::fs::create_dir_all(folder.join("app/src/deep")).unwrap();
    std::fs::write(folder.join("app/src/deep/x.rs"), "x").unwrap();
    agent.wait_for(1, 1).await;
    assert_eq!(inotify_watches(agent.child.id()), 4);

    // A moved folder is watched at its new place, and only there.
    std::fs::rename(folder.join("app/src"), folder.join("app/source")).unwrap();
    std::fs::write(folder.join("app/x.rs"), "after the move").unwrap();
    agent.wait_for(2, 2).await;
    std::fs::write(folder.join("app/source/deep/x.rs"), "x, edited").unwrap();
    agent.wait_for(2, 3).await;
    assert_eq!(inotify_watches(agent.child.id()), 4);
}

/// Records which files are opened under `folder`, where the platform says
/// (inotify does; FSEvents does not).
struct Opens {
    _watcher: notify::RecommendedWatcher,
    events: std::sync::mpsc::Receiver<notify::Result<notify::Event>>,
}

impl Opens {
    fn watch(folder: &Path) -> Opens {
        use notify::Watcher;
        let (tx, events) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(tx).unwrap();
        watcher
            .watch(folder, notify::RecursiveMode::Recursive)
            .unwrap();
        Opens {
            _watcher: watcher,
            events,
        }
    }

    fn opened(&self) -> Vec<PathBuf> {
        use notify::event::{AccessKind, EventKind};
        self.events
            .try_iter()
            .flatten()
            .filter(|e| matches!(e.kind, EventKind::Access(AccessKind::Open(_))))
            .flat_map(|e| e.paths)
            .collect()
    }
}

#[tokio::test]
async fn watching_resumes_after_a_restart_without_rereading_unchanged_files() {
    let (_root, home, folder) = dirs();
    for name in ["a.txt", "b.txt", "same.txt"] {
        std::fs::write(folder.join(name), name).unwrap();
    }
    {
        let agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        agent.wait_for(3, 3).await;
    }

    // While the Agent is stopped: b.txt gets new bytes but keeps its size
    // and modified time, as `cp -p` would; a.txt is renamed; c.txt is new;
    // same.txt is left alone.
    let b = folder.join("b.txt");
    let modified = std::fs::metadata(&b).unwrap().modified().unwrap();
    std::fs::write(&b, "B.TXT").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&b)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    std::fs::rename(folder.join("a.txt"), folder.join("a-renamed.txt")).unwrap();
    std::fs::write(folder.join("c.txt"), "c.txt").unwrap();

    let opens = Opens::watch(&folder);
    let agent = start(&home).await;
    // Adding it again waits for the scan that resumed watching.
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_for(4, 5).await;
    let opened = opens.opened();
    for unread in ["same.txt", "a-renamed.txt"] {
        assert!(
            !opened.contains(&folder.join(unread)),
            "{unread} was read again: {opened:?}"
        );
    }
    if cfg!(target_os = "linux") {
        assert!(opened.contains(&b), "inotify reports opens: {opened:?}");
    }

    // And it is still watching.
    std::fs::write(folder.join("c.txt"), "c.txt, edited").unwrap();
    agent.wait_for(4, 6).await;
}

#[tokio::test]
async fn a_file_moved_onto_a_deleted_files_path_keeps_its_identity() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("report.pdf"), "the report").unwrap();
    std::fs::write(folder.join("draft.pdf"), "the draft").unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    std::fs::remove_file(folder.join("report.pdf")).unwrap();
    std::fs::write(folder.join("one.txt"), "settles the deletion").unwrap();
    agent.wait_for(3, 3).await;

    std::fs::rename(folder.join("draft.pdf"), folder.join("report.pdf")).unwrap();
    std::fs::write(folder.join("two.txt"), "settles the move").unwrap();
    // The draft moved; the deleted report gets no Version of the draft.
    agent.wait_for(4, 4).await;
}

#[tokio::test]
async fn a_new_file_at_a_moved_files_old_path_does_not_take_its_place() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "the original").unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    // In one burst, and the new name sorts after the old one.
    std::fs::rename(folder.join("a.txt"), folder.join("z.txt")).unwrap();
    std::fs::write(folder.join("a.txt"), "someone new").unwrap();
    // The original moved without a new Version; a.txt is a new File.
    agent.wait_for(2, 2).await;
}

#[tokio::test]
async fn a_missing_folder_is_reported_and_watched_again_when_it_returns() {
    let (_root, home, folder) = dirs();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    std::fs::remove_dir(&folder).unwrap();
    agent
        .wait_until(|s| s.health == Health::Incomplete && s.problems[0].contains("missing"))
        .await;

    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("back.txt"), "back").unwrap();
    agent.wait_for(1, 1).await;
    agent.wait_until(|s| s.health == Health::Ok).await;
    std::fs::write(folder.join("back.txt"), "back, and watched").unwrap();
    agent.wait_for(1, 2).await;
}

#[tokio::test]
async fn add_needs_a_library_and_a_real_folder() {
    let (_root, home, folder) = dirs();
    let agent = start(&home).await;
    let err = agent.client().await.add(&folder).await.unwrap_err();
    assert!(
        matches!(
            err,
            ClientError::Rpc(RpcError {
                code: RpcError::NO_LIBRARY,
                ..
            })
        ),
        "{err}"
    );

    agent.client().await.init().await.unwrap();
    for refused in [
        folder.join("missing"),
        home.clone(),
        PathBuf::from("relative"),
    ] {
        let err = agent.client().await.add(&refused).await.unwrap_err();
        assert!(
            matches!(
                err,
                ClientError::Rpc(RpcError {
                    code: RpcError::INVALID_PARAMS,
                    ..
                })
            ),
            "{}: {err}",
            refused.display()
        );
    }
}
