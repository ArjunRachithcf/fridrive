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
    start_with(home, &[]).await
}

/// `start`, with more of the Agent's environment.
async fn start_with(home: &Path, env: &[(&str, &Path)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .envs(env.iter().copied())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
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
        "project/venv/bin/python",
        "web/.next/cache/x.js",
        "android/.gradle/caches/x.bin",
        "ios/DerivedData/Build/x.o",
        ".cache/thumbs/1.png",
        "project/__pycache__/m.pyc",
        "project/tmp/scratch.txt",
        "project/.main.rs.swp",
        "project/main.rs~",
        "project/.#main.rs",
        "project/~$report.docx",
        "project/download.tmp",
        "project/.DS_Store",
        "project/movie.mkv.part",
        "project/setup.crdownload",
        "project/song.download",
        "project/.~lock.report.odt#",
        "project/main.rs___jb_tmp___",
        "project/main.rs___jb_old___",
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

    /// The files opened so far. Events arrive from the watcher's thread, so
    /// this waits until `expected` shows up (or 5 seconds pass), then a
    /// little longer for any that follow it.
    fn opened(&self, expected: Option<&Path>) -> Vec<PathBuf> {
        use notify::event::{AccessKind, EventKind};
        let mut opened = Vec::new();
        let mut deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = expected.is_none();
        if seen {
            deadline = Instant::now() + Duration::from_millis(500);
        }
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Ok(Ok(event)) = self.events.recv_timeout(left) else {
                continue;
            };
            if matches!(event.kind, EventKind::Access(AccessKind::Open(_))) {
                opened.extend(event.paths);
            }
            if !seen && expected.is_some_and(|e| opened.iter().any(|o| o == e)) {
                seen = true;
                deadline = Instant::now() + Duration::from_millis(500);
            }
        }
        opened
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
    // inotify reports opens; FSEvents does not.
    let opened = opens.opened(cfg!(target_os = "linux").then_some(b.as_path()));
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
async fn an_agent_the_system_gives_no_watcher_starts_and_watches_once_it_gets_one() {
    let (root, home, folder) = dirs();
    std::fs::write(folder.join("notes.txt"), "first").unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    drop(agent);

    // Other programs hold every inotify instance this user may have: the
    // Agent starts all the same and says why nothing is watched.
    let no_watcher = root.path().join("no-watcher");
    std::fs::write(&no_watcher, b"").unwrap();
    let agent = start_with(&home, &[("FRIDRIVE_TEST_NO_WATCHER_FILE", &no_watcher)]).await;
    agent
        .wait_until(|s| {
            s.health == Health::Incomplete
                && s.problems
                    .iter()
                    .any(|p| p.contains("cannot watch folders"))
        })
        .await;
    // Answered by the Source's thread once its first look is done, so
    // only the look once watched can find what is saved next.
    agent.client().await.add(&folder).await.unwrap();
    std::fs::write(folder.join("todo.txt"), "saved unwatched").unwrap();

    // One comes free: every folder is looked at, then watched.
    std::fs::remove_file(&no_watcher).unwrap();
    agent.wait_for(2, 2).await;
    agent.wait_until(|s| s.health == Health::Ok).await;
    std::fs::write(folder.join("notes.txt"), "second").unwrap();
    agent.wait_for(2, 3).await;
}

#[tokio::test]
async fn an_agent_with_no_folders_needs_no_watcher() {
    let (root, home, folder) = dirs();
    let no_watcher = root.path().join("no-watcher");
    std::fs::write(&no_watcher, b"").unwrap();
    let agent = start_with(&home, &[("FRIDRIVE_TEST_NO_WATCHER_FILE", &no_watcher)]).await;
    agent.client().await.init().await.unwrap();
    // Past the first time it would ask for one again.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(agent.status().await.health, Health::Ok);

    // A folder needs one.
    agent.client().await.add(&folder).await.unwrap();
    agent
        .wait_until(|s| {
            s.health == Health::Incomplete
                && s.problems
                    .iter()
                    .any(|p| p.contains("cannot watch folders"))
        })
        .await;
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
async fn a_file_moved_into_a_new_folder_keeps_its_identity_when_its_old_name_is_reused() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "the original").unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_for(1, 1).await;

    // In one burst: the watcher reports the new folder, not the file in it.
    std::fs::create_dir(folder.join("d")).unwrap();
    std::fs::rename(folder.join("a.txt"), folder.join("d/a.txt")).unwrap();
    std::fs::write(folder.join("a.txt"), "someone new").unwrap();
    agent.wait_for(2, 2).await;
}

#[tokio::test]
async fn a_move_and_a_new_file_at_the_old_name_while_stopped_keep_identities() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "the original").unwrap();
    {
        let agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        agent.wait_for(1, 1).await;
    }
    std::fs::rename(folder.join("a.txt"), folder.join("b.txt")).unwrap();
    std::fs::write(folder.join("a.txt"), "someone new").unwrap();

    let agent = start(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_for(2, 2).await;
}

#[tokio::test]
async fn an_inode_freed_while_stopped_is_not_taken_for_a_move_later() {
    let (root, home, folder) = dirs();
    std::fs::write(folder.join("gone.txt"), "deleted while stopped").unwrap();
    {
        let agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        agent.wait_for(1, 1).await;
    }
    // Deleted while stopped. A file system may give its inode to the next
    // new file; here a link outside the folder keeps that inode, so a "new"
    // file with it is certain to turn up.
    let elsewhere = root.path().join("elsewhere.txt");
    std::fs::hard_link(folder.join("gone.txt"), &elsewhere).unwrap();
    std::fs::remove_file(folder.join("gone.txt")).unwrap();

    let agent = start(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    std::fs::rename(&elsewhere, folder.join("new.txt")).unwrap();
    // A new File, not the deleted one moved.
    agent.wait_for(2, 2).await;
}

#[tokio::test]
async fn a_file_still_being_written_is_recorded_once_it_stops() {
    use std::io::Write;
    let (_root, home, folder) = dirs();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    let iso = folder.join("download.iso");
    let opens = Opens::watch(&folder);
    // Longer than the 3 seconds after which a burst is recorded anyway.
    let mut download = std::fs::File::create(&iso).unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    // A file left alone for the Agent's 300 ms of quiet counts as written,
    // so a busy machine that holds this loop up that long rightly gets it
    // read again (#135); only a download that never paused is read once.
    let mut longest_pause = Duration::ZERO;
    let mut last_write = Instant::now();
    while Instant::now() < until {
        download.write_all(&[7; 64 * 1024]).unwrap();
        longest_pause = longest_pause.max(last_write.elapsed());
        last_write = Instant::now();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(download);
    agent.wait_for(1, 1).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    agent.wait_for(1, 1).await;

    // inotify reports opens: this test's own, and one read by the Agent.
    if longest_pause >= Duration::from_millis(250) {
        eprintln!("skipped counting reads: a write was held up {longest_pause:?}");
    } else if cfg!(target_os = "linux") {
        let reads = opens.opened(None).iter().filter(|p| **p == iso).count();
        assert_eq!(reads, 2, "the Agent read it more than once while it grew");
    }
}

#[tokio::test]
async fn an_inode_reused_within_one_burst_is_not_taken_for_a_move() {
    let (root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "a's contents").unwrap();
    // Keeps a.txt's inode alive once a.txt is deleted, so the "new" file
    // below is certain to get it, as ext4 often does by itself.
    let elsewhere = root.path().join("elsewhere.txt");
    std::fs::hard_link(folder.join("a.txt"), &elsewhere).unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_for(1, 1).await;

    // In one burst, with no rename: a.txt is deleted and b.txt created.
    std::fs::remove_file(folder.join("a.txt")).unwrap();
    std::fs::hard_link(&elsewhere, folder.join("b.txt")).unwrap();
    std::fs::write(folder.join("b.txt"), "b's own contents").unwrap();
    // A new File, not a.txt moved and edited.
    agent.wait_for(2, 2).await;
}

/// Most Macs have case-insensitive volumes, where `foo.txt` still finds the
/// file after it is renamed `Foo.txt`.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_case_only_rename_keeps_the_file() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("foo.txt"), "first").unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_for(1, 1).await;

    std::fs::rename(folder.join("foo.txt"), folder.join("Foo.txt")).unwrap();
    std::fs::write(folder.join("later.txt"), "settles the rename").unwrap();
    agent.wait_for(2, 2).await;
    std::fs::write(folder.join("Foo.txt"), "first, then edited").unwrap();
    agent.wait_for(2, 3).await;
}

/// Sets `path`'s permission bits.
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn what_cannot_be_read_is_reported_and_recorded_once_it_can() {
    let (root, home, folder) = dirs();
    let locked = folder.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("inside.txt"), "inside").unwrap();
    std::fs::write(folder.join("private.txt"), "private").unwrap();
    // The same file under another name, outside the watched folder: a
    // change made through it raises no event in the folder.
    let outside = root.path().join("private-outside.txt");
    std::fs::hard_link(folder.join("private.txt"), &outside).unwrap();
    chmod(&locked, 0o000);
    chmod(&folder.join("private.txt"), 0o000);
    if std::fs::read_dir(&locked).is_ok() {
        // Running as root, which reads everything.
        chmod(&locked, 0o755);
        return;
    }
    let agent = started_with_library(&home).await;

    let err = agent.client().await.add(&folder).await.unwrap_err();
    assert!(err.to_string().contains("problem(s)"), "{err}");
    let status = agent.status().await;
    assert_eq!(status.health, Health::Incomplete);
    let problems = status.problems.join("\n");
    assert!(problems.contains("cannot list"), "{problems}");
    assert!(problems.contains("cannot record"), "{problems}");
    assert_eq!((status.files, status.versions), (0, 0));

    // The folder is looked at again because of the change; the file only
    // because failures are tried again.
    chmod(&locked, 0o755);
    agent.wait_for(1, 1).await;
    chmod(&outside, 0o644);
    agent.wait_for(2, 2).await;
    agent.wait_until(|s| s.health == Health::Ok).await;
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

/// Forgets every Version recorded in the Catalog in `home`, as if this
/// Device let them all go, with the Agent there stopped: how many bytes
/// the Vault gives back, and how many the Versions hold.
fn forget_every_version(home: &Path) -> (u64, u64) {
    use fridrive_catalog::{Catalog, Db, DeviceKey, LibraryId, Placements, SystemClock};
    let key: [u8; 32] = std::fs::read(home.join("keys/library.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let derived = blake3::derive_key("fridrive 2026 library id", &key);
    let catalog = Catalog::open(
        Db::File(home.join("library.sqlite")),
        LibraryId(derived[..16].try_into().unwrap()),
        DeviceKey::from_bytes(&[0; 32]),
        std::sync::Arc::new(SystemClock),
    )
    .unwrap();
    let mut vault = fridrive_vault::Vault::open(&home.join("vault"), &key).unwrap();
    let mut let_go = Vec::new();
    let mut held = 0;
    for p in catalog.read(Placements).unwrap() {
        let recorded = (catalog.read(fridrive_catalog::VersionById(p.version)))
            .unwrap()
            .unwrap();
        held += recorded.size;
        let version: fridrive_vault::Version = serde_json::from_slice(&recorded.content).unwrap();
        let_go.push((p.version.0, version));
    }
    vault.close().unwrap();
    let plan = vault.forgetting(&let_go, false).unwrap();
    (vault.forget(plan, &[]).unwrap().freed, held)
}

#[tokio::test]
async fn reads_torn_or_unchanged_leave_nothing_in_the_vault_once_their_version_is_let_go() {
    use std::io::Write;
    let (_root, home, folder) = dirs();
    {
        let agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        // Written for longer than the 3 seconds after which a burst is
        // read anyway, so reads of it are found torn.
        let path = folder.join("download.iso");
        let mut download = std::fs::File::create(&path).unwrap();
        let until = Instant::now() + Duration::from_secs(4);
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        while Instant::now() < until {
            let block: Vec<u8> = (0..256 * 1024)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                })
                .collect();
            download.write_all(&block).unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        drop(download);
        agent.wait_for(1, 1).await;
        // Touched, its contents unchanged: read again, recording nothing.
        let modified = std::time::SystemTime::now() + Duration::from_secs(5);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(modified).unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        agent.wait_for(1, 1).await;
    }

    // Let go, the Version gives back its space: no read of it kept its
    // chunks, nor did the Version itself.
    let (freed, held) = forget_every_version(&home);
    assert!(freed >= held, "freed {freed} of {held}");
}
