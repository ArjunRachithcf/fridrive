//! Watched folders, through a real Agent and its socket: `add`, then what
//! `status` counts as the folder changes.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{
    Client, ClientError, Event, Health, ListFiles, PROBLEMS_LISTED, Problem, ProblemKind,
    ProblemsPage, Reason, RpcError, SkippedKind, SkippedPage, Status, Unwatched, socket_path,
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

/// A folder to watch, as the Agent names it (`/var` is a link on macOS), and
/// a home for the Agent, side by side.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let folder = root.path().join("watched");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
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
        "web/.next/cache/x.js",
        "android/.gradle/caches/x.bin",
        "ios/DerivedData/Build/x.o",
        ".cache/thumbs/1.png",
        "project/__pycache__/m.pyc",
        "project/.tmp/scratch.txt",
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
    std::fs::write(folder.join("project/target/CACHEDIR.TAG"), CACHE_TAG).unwrap();
    std::fs::write(folder.join("project/.venv/pyvenv.cfg"), "home = /usr/bin").unwrap();
    std::fs::write(folder.join("project/main.rs"), "fn main() {}").unwrap();
    // Only folders named like an excluded folder are skipped.
    std::fs::write(folder.join("project/cache.txt"), "kept").unwrap();
    std::fs::write(folder.join(".next"), "a file, kept").unwrap();
    let agent = started_with_library(&home).await;

    // The three, and the `pyvenv.cfg`.
    agent.client().await.add(folder).await.unwrap();
    agent.wait_for(4, 4).await;

    std::fs::create_dir_all(folder.join("project/node_modules/new")).unwrap();
    std::fs::write(folder.join("project/node_modules/new/x.js"), "skipped").unwrap();
    std::fs::write(folder.join("project/target/debug/app"), "rebuilt").unwrap();
    std::fs::write(folder.join("project/.lib.rs.swp"), "skipped").unwrap();
    std::fs::write(folder.join("project/lib.rs"), "pub fn f() {}").unwrap();
    agent.wait_for(5, 5).await;
}

/// What cargo and other tools write into their caches, as `CACHEDIR.TAG`.
const CACHE_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# made by a tool\n";

/// Writes `text` to `path`, making the folders it is in.
fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl RunningAgent {
    /// The paths of the Files at a path, or of those in the Trash.
    async fn paths(&self, trashed: bool) -> Vec<PathBuf> {
        let asked = ListFiles {
            trashed,
            ..ListFiles::default()
        };
        let page = self.client().await.files_page(asked).await.unwrap();
        page.files.into_iter().map(|f| f.path).collect()
    }

    async fn skipped(&self) -> Vec<(PathBuf, SkippedKind)> {
        let entries = self.client().await.skipped(None).await.unwrap();
        entries.into_iter().map(|e| (e.path, e.kind)).collect()
    }
}

#[tokio::test]
async fn folders_only_named_like_a_cache_are_recorded() {
    let (_root, home, folder) = dirs();
    let kept = [
        "Library2/Caches/x",
        "Sales/target/q4.xlsx",
        "notes/tmp/a.txt",
        "proj/.venv/notes.txt",
        "proj/venv/readme.txt",
        // Tagged with something else.
        "tagged/CACHEDIR.TAG",
        "tagged/kept.txt",
    ];
    for path in kept {
        write(folder.join(path), path);
    }
    let agent = started_with_library(&home).await;
    let watched = agent.client().await.add(&folder).await.unwrap().unwrap();
    assert_eq!(agent.paths(false).await, kept.map(|p| folder.join(p)));
    assert_eq!((watched.files, watched.skipped), (7, 0));
    assert_eq!(agent.skipped().await, []);
}

#[tokio::test]
async fn what_is_skipped_is_listed_with_why() {
    let (root, home, folder) = dirs();
    write(folder.join("Library/Caches/app/x.db"), "x");
    write(folder.join("app/node_modules/pkg/index.js"), "x");
    write(folder.join("built/CACHEDIR.TAG"), CACHE_TAG);
    write(
        folder.join("built/debug/app~"),
        "in a skipped folder, not told apart",
    );
    write(
        folder.join("env/pyvenv.cfg"),
        "recorded, as what else is in it",
    );
    write(folder.join("env/bin/activate"), "x");
    write(folder.join("draft.docx~"), "x");
    write(folder.join("draft.docx"), "kept");
    write(root.path().join("outside/a.txt"), "never followed");
    std::os::unix::fs::symlink(root.path().join("outside"), folder.join("link")).unwrap();
    // Neither FriDrive's own leftovers, nor Finder's folder settings, nor
    // special files are told.
    write(folder.join(".DS_Store"), "x");
    write(folder.join(".x.0123456789abcdef.fridrive-get.tmp"), "x");
    let _socket = std::os::unix::net::UnixListener::bind(folder.join("socket")).unwrap();
    let other = folder.with_file_name("other");
    write(other.join("a.tmp"), "x");

    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let watched = client.add(&folder).await.unwrap().unwrap();
    assert_eq!((watched.files, watched.skipped), (2, 6));
    let watched = client.add(&other).await.unwrap().unwrap();
    assert_eq!((watched.files, watched.skipped), (0, 1));

    let all = [
        ("Library/Caches", SkippedKind::CacheFolder),
        ("app/node_modules", SkippedKind::CacheFolder),
        ("built", SkippedKind::CacheFolder),
        ("draft.docx~", SkippedKind::TemporaryFile),
        ("env/bin", SkippedKind::CacheFolder),
        ("link", SkippedKind::Link),
    ]
    .map(|(path, kind)| (folder.join(path), kind));
    // A page at a time, below one watched folder.
    let mut asked = SkippedPage {
        folder: Some(folder.clone()),
        after: None,
        limit: Some(4),
    };
    let first = client.skipped_page(asked.clone()).await.unwrap();
    assert_eq!(first.entries.len(), 4);
    asked.after = first.next;
    let second = client.skipped_page(asked).await.unwrap();
    assert_eq!(second.next, None);
    let listed: Vec<_> = (first.entries.into_iter().chain(second.entries))
        .map(|e| (e.path, e.kind))
        .collect();
    assert_eq!(listed, all);

    // Of every watched folder, and in `status`, where all is well.
    let mut every = all.to_vec();
    every.insert(0, (other.join("a.tmp"), SkippedKind::TemporaryFile));
    assert_eq!(agent.skipped().await, every);
    let status = agent.status().await;
    assert_eq!((status.skipped, status.health), (7, Health::Ok));

    match client.skipped(Some(&folder.join("app"))).await {
        Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::NotInWatchedFolder),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_skipped_list_follows_the_folder() {
    let (_root, home, folder) = dirs();
    write(folder.join("draft.docx~"), "x");
    write(folder.join("sub/a.swp"), "x");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(agent.status().await.skipped, 2);

    std::fs::remove_file(folder.join("draft.docx~")).unwrap();
    agent.wait_until(|s| s.skipped == 1).await;
    std::fs::remove_dir_all(folder.join("sub")).unwrap();
    agent.wait_until(|s| s.skipped == 0).await;
    write(folder.join("b.tmp"), "x");
    agent.wait_until(|s| s.skipped == 1).await;
    // A file recorded takes the skipped one's contents, under its name.
    std::fs::rename(folder.join("b.tmp"), folder.join("b.txt")).unwrap();
    agent.wait_until(|s| (s.skipped, s.files) == (0, 1)).await;

    // Watched on its own, a folder skipped in another is skipped no more.
    write(folder.join("env/CACHEDIR.TAG"), CACHE_TAG);
    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(agent.status().await.skipped, 1);
    let env = folder.join("env");
    agent.client().await.add(&env).await.unwrap();
    assert_eq!(agent.status().await.skipped, 0);
    assert!(agent.paths(false).await.contains(&env.join("CACHEDIR.TAG")));
}

/// The ids of the Files at a path, by that path.
async fn ids(agent: &RunningAgent) -> std::collections::BTreeMap<PathBuf, String> {
    let list = agent.client().await.files().await.unwrap();
    list.files.into_iter().map(|f| (f.path, f.id)).collect()
}

/// Waits until exactly `paths`, below `folder`, are listed with nothing in
/// the Trash and nothing asked, and fails if they are not.
async fn wait_for_paths(agent: &RunningAgent, folder: &Path, paths: &[&str]) {
    let wanted: Vec<PathBuf> = paths.iter().map(|p| folder.join(p)).collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (listed, trashed) = (agent.paths(false).await, agent.paths(true).await);
        if listed == wanted && trashed.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "listed {listed:?}, trashed {trashed:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(agent.status().await.questions, 0);
}

#[tokio::test]
async fn files_recorded_before_their_folder_was_skipped_stay_in_the_library() {
    let (_root, home, folder) = dirs();
    let names = [
        "built/a.txt",
        "built/deleted.txt",
        "built/moved.txt",
        "env/bin/b.txt",
    ];
    for name in names {
        write(folder.join(name), name);
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_for(4, 4).await;
    drop(agent);
    // As an Agent from before it noted where Files were skipped left it.
    rusqlite::Connection::open(home.join("folders.sqlite"))
        .unwrap()
        .execute_batch("ALTER TABLE seen DROP COLUMN unrecorded")
        .unwrap();

    // Skipped from the next start on, as after an update.
    write(folder.join("built/CACHEDIR.TAG"), CACHE_TAG);
    write(folder.join("env/pyvenv.cfg"), "home = /usr/bin");
    std::fs::write(folder.join("built/a.txt"), "a, edited").unwrap();
    let mut all = names.to_vec();
    all.push("env/pyvenv.cfg");
    for _ in 0..2 {
        let agent = start(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        wait_for_paths(&agent, &folder, &all).await;
        let status = agent.status().await;
        assert_eq!((status.versions, status.skipped), (5, 2));
    }

    // One moved out is still that File; one deleted stays, while the Agent
    // runs and after.
    let agent = start(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let before = ids(&agent).await;
    std::fs::rename(folder.join("built/moved.txt"), folder.join("moved.txt")).unwrap();
    std::fs::remove_file(folder.join("built/deleted.txt")).unwrap();
    let left = [
        "built/a.txt",
        "built/deleted.txt",
        "env/bin/b.txt",
        "env/pyvenv.cfg",
        "moved.txt",
    ];
    wait_for_paths(&agent, &folder, &left).await;
    assert_eq!(
        ids(&agent).await[&folder.join("moved.txt")],
        before[&folder.join("built/moved.txt")]
    );
    agent.client().await.add(&folder).await.unwrap();
    wait_for_paths(&agent, &folder, &left).await;
    drop(agent);
    // The whole folder gone while the Agent is stopped is no other.
    std::fs::remove_dir_all(folder.join("built")).unwrap();
    std::fs::remove_dir_all(folder.join("env/bin")).unwrap();
    let agent = start(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    wait_for_paths(&agent, &folder, &left).await;
    assert_eq!(agent.status().await.versions, 5);

    // Saved again where it was, it is that File's next Version.
    let before = ids(&agent).await;
    write(folder.join("built/deleted.txt"), "written again");
    agent.wait_for(5, 6).await;
    assert_eq!(ids(&agent).await, before);
    // Recorded again, so deleting it now is deleting it.
    std::fs::remove_file(folder.join("built/deleted.txt")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while agent.paths(true).await != [folder.join("built/deleted.txt")] {
        assert!(Instant::now() < deadline, "never in the Trash");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_folder_marked_while_watched_is_skipped_and_said_at_once() {
    let (_root, home, folder) = dirs();
    write(folder.join("built/a.txt"), "a");
    write(folder.join("built/b.txt"), "b");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    write(folder.join("built/CACHEDIR.TAG"), CACHE_TAG);
    agent.wait_until(|s| s.skipped == 1).await;
    // Changed unseen, then moved out: too little is known to say it is
    // that File, so it is a new one.
    std::fs::write(folder.join("built/a.txt"), "another text").unwrap();
    std::fs::rename(folder.join("built/a.txt"), folder.join("out.txt")).unwrap();
    let left = ["built/a.txt", "built/b.txt", "out.txt"];
    wait_for_paths(&agent, &folder, &left).await;
    agent.client().await.add(&folder).await.unwrap();
    wait_for_paths(&agent, &folder, &left).await;
}

/// A skipped folder, or one above it, renamed with the Agent running and
/// stopped: its Files stay, and are found again once it is not skipped.
#[tokio::test]
async fn a_skipped_folder_renamed_keeps_its_files() {
    for stopped in [false, true] {
        let (_root, home, folder) = dirs();
        for name in ["proj/built/a.txt", "proj/built/gone.txt", "proj/c.txt"] {
            write(folder.join(name), name);
        }
        let mut agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        let before = ids(&agent).await;
        // Marked only while stopped too: that it is skipped is then first
        // seen at its new place.
        if stopped {
            drop(agent.child.kill().and_then(|()| agent.child.wait()));
        }
        write(folder.join("proj/built/CACHEDIR.TAG"), CACHE_TAG);
        if stopped {
            std::fs::rename(folder.join("proj/built"), folder.join("proj/out")).unwrap();
            std::fs::rename(folder.join("proj"), folder.join("work")).unwrap();
            agent = start(&home).await;
        } else {
            agent.wait_until(|s| s.skipped == 1).await;
            std::fs::rename(folder.join("proj/built"), folder.join("proj/out")).unwrap();
            // Its new place is seen before what is above it moves too.
            let deadline = Instant::now() + Duration::from_secs(10);
            while agent.skipped().await[..] != [(folder.join("proj/out"), SkippedKind::CacheFolder)]
            {
                assert!(Instant::now() < deadline, "never seen at its new place");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            std::fs::rename(folder.join("proj"), folder.join("work")).unwrap();
        }
        let kept = ["proj/built/a.txt", "proj/built/gone.txt", "work/c.txt"];
        wait_for_paths(&agent, &folder, &kept).await;
        agent.client().await.add(&folder).await.unwrap();
        wait_for_paths(&agent, &folder, &kept).await;

        // No longer skipped: what is there is found, with its history.
        std::fs::remove_file(folder.join("work/out/gone.txt")).unwrap();
        std::fs::remove_file(folder.join("work/out/CACHEDIR.TAG")).unwrap();
        agent.client().await.add(&folder).await.unwrap();
        let kept = ["proj/built/gone.txt", "work/c.txt", "work/out/a.txt"];
        wait_for_paths(&agent, &folder, &kept).await;
        let after = ids(&agent).await;
        for (was, is) in [
            ("proj/built/a.txt", "work/out/a.txt"),
            ("proj/built/gone.txt", "proj/built/gone.txt"),
            ("proj/c.txt", "work/c.txt"),
        ] {
            assert_eq!(after[&folder.join(is)], before[&folder.join(was)], "{was}");
        }
        assert_eq!(agent.status().await.versions, 3);
    }
}

/// Files moved into a folder that is skipped, one of them in a folder, are
/// still on disk, so they stay; others deleted meanwhile do not.
#[tokio::test]
async fn a_file_moved_into_a_skipped_folder_stays_in_the_library() {
    for stopped in [false, true] {
        let (_root, home, folder) = dirs();
        for name in ["a.txt", "deleted.txt", "other.txt", "sub/b.txt"] {
            write(folder.join(name), name);
        }
        write(folder.join("node_modules/pkg/index.js"), "x");
        let mut agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        let before = ids(&agent).await;
        if stopped {
            drop(agent.child.kill().and_then(|()| agent.child.wait()));
        }
        let away = folder.join("node_modules/pkg");
        std::fs::rename(folder.join("a.txt"), away.join("renamed.txt")).unwrap();
        std::fs::rename(folder.join("sub"), away.join("sub")).unwrap();
        std::fs::remove_file(folder.join("deleted.txt")).unwrap();
        if stopped {
            agent = start(&home).await;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while agent.paths(true).await != [folder.join("deleted.txt")] {
            assert!(Instant::now() < deadline, "never in the Trash");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        agent.client().await.add(&folder).await.unwrap();
        assert_eq!(agent.paths(true).await, [folder.join("deleted.txt")]);
        let kept = ["a.txt", "other.txt", "sub/b.txt"];
        assert_eq!(agent.paths(false).await, kept.map(|p| folder.join(p)));

        // Moved back out, each is the File it was; and another file moved
        // to where one is listed is its next Version, as it would be were
        // the first still there.
        std::fs::rename(away.join("sub/b.txt"), folder.join("b.txt")).unwrap();
        std::fs::rename(folder.join("other.txt"), folder.join("a.txt")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let now = ids(&agent).await;
            if now.get(&folder.join("b.txt")) == before.get(&folder.join("sub/b.txt"))
                && now.get(&folder.join("a.txt")) == before.get(&folder.join("a.txt"))
                && agent.paths(true).await == ["deleted.txt", "other.txt"].map(|p| folder.join(p))
            {
                break;
            }
            assert!(Instant::now() < deadline, "{now:?}, before {before:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let a = agent.client().await.versions(&folder.join("a.txt")).await;
        assert_eq!(a.unwrap().versions.len(), 2);
        let status = agent.status().await;
        assert_eq!((status.versions, status.questions), (5, 0));
    }
}

/// While their folder is skipped, one File's file takes the path of
/// another: both Files are still in the Library afterwards.
#[tokio::test]
async fn a_file_renamed_over_another_in_a_skipped_folder_leaves_both_files() {
    let (_root, home, folder) = dirs();
    let built = folder.join("built");
    write(built.join("draft.txt"), "draft");
    write(built.join("report.txt"), "report");
    write(folder.join("later.txt"), "later");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let before = ids(&agent).await;

    write(built.join("CACHEDIR.TAG"), CACHE_TAG);
    agent.wait_until(|s| s.skipped == 1).await;
    std::fs::rename(built.join("draft.txt"), built.join("report.txt")).unwrap();
    std::fs::remove_file(built.join("CACHEDIR.TAG")).unwrap();
    agent.wait_until(|s| s.skipped == 0).await;
    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(ids(&agent).await, before);
    let report = built.join("report.txt");
    let report = agent.client().await.versions(&report).await.unwrap();
    assert_eq!(report.versions.len(), 2);

    // The path left keeps its File too, whatever is moved there next.
    std::fs::rename(folder.join("later.txt"), built.join("draft.txt")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while agent.paths(true).await != [folder.join("later.txt")] {
        assert!(Instant::now() < deadline, "never in the Trash");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let after = ids(&agent).await;
    for name in ["draft.txt", "report.txt"] {
        assert_eq!(after[&built.join(name)], before[&built.join(name)]);
    }
}

/// A File in the Trash before its folder was skipped is one deleted, as in
/// any folder: another renamed to its path is still itself.
#[tokio::test]
async fn a_file_trashed_before_its_folder_was_skipped_gives_way_to_one_renamed_there() {
    let (_root, home, folder) = dirs();
    let built = folder.join("built");
    write(built.join("report.txt"), "report");
    write(built.join("kept.txt"), "kept");
    write(folder.join("draft.txt"), "draft");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let before = ids(&agent).await;
    std::fs::remove_file(built.join("report.txt")).unwrap();
    wait_for_trash(&agent, &folder, &["built/report.txt"]).await;

    write(built.join("CACHEDIR.TAG"), CACHE_TAG);
    agent.wait_until(|s| s.skipped == 1).await;
    std::fs::remove_file(built.join("CACHEDIR.TAG")).unwrap();
    agent.wait_until(|s| s.skipped == 0).await;
    std::fs::rename(folder.join("draft.txt"), built.join("report.txt")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while agent.paths(false).await != ["kept.txt", "report.txt"].map(|n| built.join(n)) {
        assert!(Instant::now() < deadline, "{:?}", agent.paths(false).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    wait_for_trash(&agent, &folder, &["built/report.txt"]).await;
    assert_eq!(
        ids(&agent).await[&built.join("report.txt")],
        before[&folder.join("draft.txt")]
    );
    assert_eq!(agent.status().await.versions, 3);
}

/// The folder a File was moved out of is deleted at once after: that says
/// nothing of the File.
#[tokio::test]
async fn a_file_moved_into_a_skipped_folder_stays_though_its_folder_is_deleted() {
    let (_root, home, folder) = dirs();
    for name in ["d/x.txt", "d/y.txt", "node_modules/index.js"] {
        write(folder.join(name), name);
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    std::fs::rename(folder.join("d/x.txt"), folder.join("node_modules/x.txt")).unwrap();
    std::fs::remove_dir_all(folder.join("d")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !agent.paths(true).await.contains(&folder.join("d/y.txt")) {
        assert!(Instant::now() < deadline, "never in the Trash");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(agent.paths(true).await, [folder.join("d/y.txt")]);
    assert_eq!(agent.paths(false).await, [folder.join("d/x.txt")]);
}

/// Only what a tool puts in a Python environment is skipped, whatever its
/// `pyvenv.cfg` holds, also in the watched folder itself.
#[tokio::test]
async fn a_python_environment_is_skipped_only_where_its_tools_write() {
    let (_root, home, folder) = dirs();
    let listed = [
        "app.py",
        "lib/deep/bin/kept.txt",
        "pyvenv.cfg",
        "src/lib/kept.txt",
    ];
    write(folder.join("app.py"), "x");
    write(folder.join("src/lib/kept.txt"), "x");
    write(folder.join("lib/deep/bin/kept.txt"), "x");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(agent.status().await.skipped, 0);

    write(folder.join("pyvenv.cfg"), "");
    let skipped = |names: &[&str]| -> Vec<(PathBuf, SkippedKind)> {
        (names.iter())
            .map(|n| (folder.join(n), SkippedKind::CacheFolder))
            .collect()
    };
    agent.wait_until(|s| s.skipped == 1).await;
    assert_eq!(agent.skipped().await, skipped(&["lib"]));
    for name in ["bin", "include", "lib64"] {
        write(folder.join(name).join("x"), "x");
    }
    agent.wait_until(|s| s.skipped == 4).await;
    assert_eq!(
        agent.skipped().await,
        skipped(&["bin", "include", "lib", "lib64"])
    );
    wait_for_paths(&agent, &folder, &listed).await;

    // The four are looked at again once it goes.
    std::fs::remove_file(folder.join("pyvenv.cfg")).unwrap();
    agent.wait_until(|s| (s.skipped, s.files) == (0, 7)).await;
    assert!(agent.paths(false).await.contains(&folder.join("lib64/x")));
}

/// Both marks, coming and going while their folder is watched.
#[tokio::test]
async fn a_folder_no_longer_marked_is_recorded_again_at_once() {
    for (mark, text, place) in [
        ("built/CACHEDIR.TAG", CACHE_TAG, "built"),
        ("env/pyvenv.cfg", "home = /usr/bin", "env/lib"),
    ] {
        let (_root, home, folder) = dirs();
        let place = folder.join(place);
        let mark = folder.join(mark);
        for name in ["edited.txt", "deleted.txt", "same.txt"] {
            write(place.join(name), name);
        }
        let agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        let before = ids(&agent).await;

        write(mark.clone(), text);
        agent.wait_until(|s| s.skipped == 1).await;
        assert_eq!(
            agent.skipped().await,
            [(place.clone(), SkippedKind::CacheFolder)]
        );
        std::fs::write(place.join("edited.txt"), "edited while skipped").unwrap();
        std::fs::remove_file(place.join("deleted.txt")).unwrap();
        write(place.join("new/new.txt"), "new");
        std::fs::remove_file(&mark).unwrap();
        // The one deleted meanwhile stays, as when it went is not known. The
        // files of a look are recorded one after the other, so the edit may
        // come after the new File.
        let deadline = Instant::now() + Duration::from_secs(10);
        let kept = ["deleted.txt", "edited.txt", "new/new.txt", "same.txt"];
        loop {
            let paths = agent.paths(false).await;
            let edited = (agent.client().await)
                .versions(&place.join("edited.txt"))
                .await
                .unwrap()
                .versions;
            if paths == kept.map(|p| place.join(p)) && edited.len() == 2 {
                break;
            }
            assert!(Instant::now() < deadline, "{paths:?}, {edited:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(agent.status().await.skipped, 0);
        assert!(!agent.paths(true).await.contains(&place.join("deleted.txt")));
        let after = ids(&agent).await;
        for (path, id) in &before {
            assert_eq!(&after[path], id);
        }

        // And it is watched, new folders too.
        let versions = agent.status().await.versions;
        write(place.join("new/new.txt"), "edited");
        agent.wait_until(|s| s.versions == versions + 1).await;
        // Found again, one deleted now is deleted.
        std::fs::remove_file(place.join("same.txt")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !agent.paths(true).await.contains(&place.join("same.txt")) {
            assert!(Instant::now() < deadline, "never in the Trash");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// A File renamed and edited at once keeps its history, also when a folder
/// elsewhere stops being skipped in the same moment.
#[tokio::test]
async fn a_folder_no_longer_marked_changes_nothing_for_files_elsewhere() {
    let (_root, home, folder) = dirs();
    write(folder.join("built/CACHEDIR.TAG"), CACHE_TAG);
    write(folder.join("built/kept.txt"), "kept");
    write(folder.join("env/pyvenv.cfg"), "home = /usr/bin");
    write(folder.join("env/lib/kept.txt"), "kept");
    write(folder.join("draft.txt"), "draft");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let before = ids(&agent).await;
    assert_eq!(agent.status().await.skipped, 2);

    std::fs::remove_file(folder.join("env/pyvenv.cfg")).unwrap();
    std::fs::rename(folder.join("draft.txt"), folder.join("report.txt")).unwrap();
    std::fs::write(folder.join("report.txt"), "draft, edited").unwrap();
    agent.wait_until(|s| s.skipped == 1).await;
    agent.client().await.add(&folder).await.unwrap();
    let after = ids(&agent).await;
    assert_eq!(
        after[&folder.join("report.txt")],
        before[&folder.join("draft.txt")]
    );
}

/// Waits until exactly `paths`, below `folder`, are in the Trash.
async fn wait_for_trash(agent: &RunningAgent, folder: &Path, paths: &[&str]) {
    let wanted: Vec<PathBuf> = paths.iter().map(|p| folder.join(p)).collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let trashed = agent.paths(true).await;
        if trashed == wanted {
            break;
        }
        assert!(Instant::now() < deadline, "in the Trash: {trashed:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A folder copied slowly, with what marks it as skipped copied last, as
/// `cp -r` may: nothing of what is skipped then is recorded first.
#[tokio::test]
async fn a_folder_copied_before_its_mark_is_not_recorded() {
    let (_root, home, folder) = dirs();
    write(folder.join("moved.txt"), "moved");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let before = ids(&agent).await;

    std::fs::create_dir(folder.join("proj")).unwrap();
    // A File moved into the new folder meanwhile stays that File.
    std::fs::rename(folder.join("moved.txt"), folder.join("proj/moved.txt")).unwrap();
    for n in 0..60 {
        write(folder.join(format!("proj/lib/{n}.py")), "x");
        write(folder.join(format!("proj/built/{n}.o")), "x");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    write(folder.join("proj/built/CACHEDIR.TAG"), CACHE_TAG);
    write(folder.join("proj/pyvenv.cfg"), "home = /usr/bin");
    write(folder.join("proj/app.py"), "x");

    agent.wait_until(|s| s.skipped == 2).await;
    let kept = ["proj/app.py", "proj/moved.txt", "proj/pyvenv.cfg"];
    wait_for_paths(&agent, &folder, &kept).await;
    agent.client().await.add(&folder).await.unwrap();
    wait_for_paths(&agent, &folder, &kept).await;
    assert_eq!(agent.status().await.versions, 3);
    assert_eq!(
        ids(&agent).await[&folder.join("proj/moved.txt")],
        before[&folder.join("moved.txt")]
    );
}

/// A mark that comes while the files beside it are being recorded, as in a
/// large folder added while it is copied, stops that at once.
#[tokio::test]
async fn a_mark_that_comes_while_its_folder_is_recorded_stops_that() {
    const FILES: u64 = 2000;
    let (_root, home, folder) = dirs();
    for n in 0..FILES {
        write(folder.join(format!("built/{n}.o")), &n.to_string());
    }
    // Else they are put off as still being written.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    let added = folder.clone();
    let adding = tokio::spawn(async move { client.add(&added).await });
    agent.wait_until(|s| s.versions > 0).await;
    write(folder.join("built/CACHEDIR.TAG"), CACHE_TAG);
    adding.await.unwrap().unwrap();
    let status = agent.status().await;
    assert_eq!(status.skipped, 1);
    assert!(status.versions < FILES, "all were recorded");
}

/// A skipped folder deleted slowly, its mark first, as `rm -r` may: what is
/// left in it is neither recorded nor taken for deleted.
#[tokio::test]
async fn a_skipped_folder_deleted_from_its_mark_on_is_not_recorded() {
    for (mark, text, place) in [
        ("env/CACHEDIR.TAG", CACHE_TAG, "env"),
        ("env/pyvenv.cfg", "home = /usr/bin", "env/lib"),
    ] {
        let (_root, home, folder) = dirs();
        let (mark, dir) = (folder.join(mark), folder.join(place));
        write(dir.join("a.txt"), "a");
        write(dir.join("b.txt"), "b");
        let agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        write(mark.clone(), text);
        agent.wait_until(|s| s.skipped == 1).await;
        for n in 0..80 {
            write(dir.join(format!("{n}.o")), "x");
        }

        std::fs::remove_file(&mark).unwrap();
        for n in 0..80 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            std::fs::remove_file(dir.join(format!("{n}.o"))).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
        agent.wait_until(|s| s.skipped == 0).await;
        agent.client().await.add(&folder).await.unwrap();
        let listed = agent.paths(false).await;
        assert_eq!(listed, ["a.txt", "b.txt"].map(|p| dir.join(p)));
        let trashed = agent.paths(true).await;
        assert!(trashed.iter().all(|p| *p == mark), "{trashed:?}");
    }
}

/// A Python environment deleted with its mark first and one of its folders
/// last, which sits untouched while another is deleted slowly.
#[tokio::test]
async fn the_folders_of_a_python_environment_are_waited_for_as_one() {
    let (_root, home, folder) = dirs();
    let env = folder.join("env");
    for n in 0..80 {
        write(env.join(format!("lib/{n}.py")), "x");
    }
    write(env.join("bin/activate"), "x");
    write(env.join("include/x.h"), "x");
    write(env.join("pyvenv.cfg"), "home = /usr/bin");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(agent.status().await.skipped, 3);

    std::fs::remove_file(env.join("pyvenv.cfg")).unwrap();
    for n in 0..80 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        std::fs::remove_file(env.join(format!("lib/{n}.py"))).unwrap();
    }
    std::fs::remove_dir_all(&env).unwrap();
    wait_for_trash(&agent, &folder, &["env/pyvenv.cfg"]).await;
    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(agent.paths(true).await, [env.join("pyvenv.cfg")]);
    assert_eq!(agent.status().await.versions, 1);
}

/// A folder renamed while it is copied, as `proj.part` once a program is
/// nearly done, is still waited for.
#[tokio::test]
async fn a_folder_renamed_while_it_is_copied_is_still_waited_for() {
    let (_root, home, folder) = dirs();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let mut to = folder.join("proj.part");
    for n in 0..60 {
        write(to.join(format!("lib/{n}.py")), "x");
        tokio::time::sleep(Duration::from_millis(50)).await;
        if n == 20 {
            std::fs::rename(&to, folder.join("proj")).unwrap();
            to = folder.join("proj");
        }
    }
    write(to.join("pyvenv.cfg"), "home = /usr/bin");
    agent.wait_until(|s| s.skipped == 1).await;
    wait_for_paths(&agent, &folder, &["proj/pyvenv.cfg"]).await;
}

/// The bytes of all files below `dir`.
fn size_below(dir: &Path) -> u64 {
    (std::fs::read_dir(dir).into_iter().flatten().flatten())
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => size_below(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Writes `path` and holds the Agent between reading it and noting it, until
/// what is returned is rolled back: it waits for another that writes the
/// Catalog.
async fn held_while_recording(home: &Path, path: &Path) -> rusqlite::Connection {
    let there = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
    let catalog =
        rusqlite::Connection::open_with_flags(home.join("library.sqlite"), there).unwrap();
    catalog.execute_batch("BEGIN IMMEDIATE").unwrap();
    let before = size_below(&home.join("vault"));
    std::fs::write(path, "a").unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while size_below(&home.join("vault")) == before {
        assert!(Instant::now() < deadline, "never read");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Stored in steps, each synced, which a slow disk takes its time for.
    let (mut size, mut since) = (0, Instant::now());
    while since.elapsed() < Duration::from_secs(1) {
        let now = size_below(&home.join("vault"));
        if now != size {
            (size, since) = (now, Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    catalog
}

/// A disk taken out at the very moment a file on it is recorded, and another
/// put in its place, which gets its device number: the file is on the first
/// one, so it is missing, not deleted.
#[cfg(target_os = "linux")]
#[test]
fn a_disk_swapped_while_its_file_is_recorded_is_not_taken_for_the_other() {
    // Disks can be mounted only in a namespace of its own.
    let mut inside = Command::new("unshare");
    inside.args(["--user", "--map-root-user", "--mount"]);
    if !inside
        .arg("true")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        assert!(std::env::var_os("CI").is_none(), "no namespace on CI");
        eprintln!("not tested: this system gives no namespace to mount in");
        return;
    }
    let out = Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "in_a_namespace_a_disk_is_swapped", "--ignored"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "run by the test above, in a namespace"]
async fn in_a_namespace_a_disk_is_swapped() {
    // The lowest free device number is given, which another mount on this
    // machine may take first, for long: then all of it is done again.
    for _ in 0..10 {
        if a_disk_is_swapped().await {
            return;
        }
    }
    panic!("the second disk never got the first one's device number");
}

/// False, with nothing tested, when the second disk got another device number.
#[cfg(target_os = "linux")]
async fn a_disk_is_swapped() -> bool {
    use std::os::unix::fs::MetadataExt;
    let run = |program: &str, args: &[&str]| {
        let status = Command::new(program).args(args).status().unwrap();
        assert!(status.success(), "{program} {args:?}");
    };
    let (_root, home, folder) = dirs();
    let disk = folder.join("disk");
    let at = disk.to_str().unwrap();
    std::fs::create_dir(&disk).unwrap();
    run("mount", &["-t", "tmpfs", "first", at]);
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    let held = held_while_recording(&home, &disk.join("a.txt")).await;
    let first = std::fs::metadata(&disk).unwrap().dev();
    for _ in 0..20 {
        run("umount", &[at]);
        run("mount", &["-t", "tmpfs", "second", at]);
        if std::fs::metadata(&disk).unwrap().dev() == first {
            break;
        }
    }
    if std::fs::metadata(&disk).unwrap().dev() != first {
        run("umount", &[at]);
        return false;
    }
    held.execute_batch("ROLLBACK").unwrap();

    agent.wait_for(1, 1).await;
    agent.client().await.add(&folder).await.unwrap();
    wait_for_paths(&agent, &folder, &["disk/a.txt"]).await;
    true
}

/// A file deleted at the very moment it is recorded, read already but not
/// yet noted, goes to the Trash as any other.
#[tokio::test]
async fn a_file_deleted_while_it_is_recorded_goes_to_the_trash() {
    let (_root, home, folder) = dirs();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    let held = held_while_recording(&home, &folder.join("a.txt")).await;
    std::fs::remove_file(folder.join("a.txt")).unwrap();
    held.execute_batch("ROLLBACK").unwrap();

    wait_for_trash(&agent, &folder, &["a.txt"]).await;
    assert_eq!(agent.paths(false).await, Vec::<PathBuf>::new());
}

/// Changes `folder` itself and a file in it every 50 ms, until dropped.
struct Busy(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Busy {
    fn in_folder(folder: &Path) -> Busy {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (stopped, folder) = (stop.clone(), folder.to_owned());
        std::thread::spawn(move || {
            for n in 0.. {
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let _ = std::fs::write(folder.join("log.txt"), n.to_string());
                chmod(&folder, if n % 2 == 0 { 0o700 } else { 0o755 });
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        Busy(stop)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A new folder that never settles is recorded all the same, after a time.
#[tokio::test]
async fn a_new_folder_that_never_settles_is_recorded_all_the_same() {
    let (_root, home, folder) = dirs();
    let agent = start_with(&home, &[("FRIDRIVE_SETTLE_MS", Path::new("4000"))]).await;
    agent.client().await.init().await.unwrap();
    agent.client().await.add(&folder).await.unwrap();

    let new = folder.join("new");
    write(new.join("a.txt"), "a");
    let _busy = Busy::in_folder(&new);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(agent.paths(false).await, Vec::<PathBuf>::new());
    let deadline = Instant::now() + Duration::from_secs(15);
    while !agent.paths(false).await.contains(&new.join("a.txt")) {
        assert!(Instant::now() < deadline, "never recorded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Only a new folder is waited for: macOS may report one as created again
/// with a later change of it.
#[tokio::test]
async fn a_folder_that_holds_files_already_is_not_waited_for() {
    let (_root, home, folder) = dirs();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let dir = folder.join("dir");
    write(dir.join("a.txt"), "a");
    agent.wait_for(1, 1).await;

    let _busy = Busy::in_folder(&dir);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let new = dir.join("new.txt");
    write(new.clone(), "new");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !agent.paths(false).await.contains(&new) {
        assert!(Instant::now() < deadline, "waited for");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A folder watched on its own does not wait for the one it is in.
#[tokio::test]
async fn a_watched_folder_in_one_that_settles_is_recorded_at_once() {
    let (_root, home, folder) = dirs();
    let inner = folder.join("built/inner");
    write(folder.join("built/CACHEDIR.TAG"), CACHE_TAG);
    write(inner.join("a.txt"), "a");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.client().await.add(&inner).await.unwrap();
    agent.wait_for(1, 1).await;

    let _busy = Busy::in_folder(&folder.join("built"));
    std::fs::remove_file(folder.join("built/CACHEDIR.TAG")).unwrap();
    // Has it noticed on Linux too, where the folder is not watched.
    write(folder.join("touch.txt"), "x");
    agent.client().await.add(&folder).await.unwrap();
    write(inner.join("b.txt"), "b");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !agent.paths(false).await.contains(&inner.join("b.txt")) {
        assert!(Instant::now() < deadline, "waited for");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A program that never stops writing in a skipped folder, as a build, keeps
/// nothing else from being recorded.
#[tokio::test]
async fn a_busy_skipped_folder_holds_nothing_else_up() {
    let (_root, home, folder) = dirs();
    let built = folder.join("built");
    write(built.join("a.txt"), "a");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    write(built.join("CACHEDIR.TAG"), CACHE_TAG);
    agent.wait_until(|s| s.skipped == 1).await;

    let _busy = Busy::in_folder(&built);
    tokio::time::sleep(Duration::from_millis(500)).await;
    write(folder.join("notes.txt"), "notes");
    agent.wait_for(2, 2).await;
}

/// A file in a skipped folder is a File moved there only if it is the same
/// file, not one that got its inode after it was deleted.
#[tokio::test]
async fn a_new_file_in_a_skipped_folder_is_not_taken_for_one_moved_there() {
    let (_root, home, folder) = dirs();
    write(folder.join("a.txt"), "a");
    write(folder.join("node_modules/old.js"), "x");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    drop(agent);

    std::fs::remove_file(folder.join("a.txt")).unwrap();
    // The clock a file system stamps with moves in steps.
    std::thread::sleep(Duration::from_millis(20));
    let new = folder.join("node_modules/new.js");
    write(new.clone(), "x");
    let meta = std::fs::metadata(&new).unwrap();
    if meta.created().is_err() {
        return; // Not told when a file was made, so not told apart.
    }
    // As ext4 may give it.
    use std::os::unix::fs::MetadataExt;
    rusqlite::Connection::open(home.join("folders.sqlite"))
        .unwrap()
        .execute("UPDATE seen SET ino = ?1", [meta.ino() as i64])
        .unwrap();
    let agent = start(&home).await;
    wait_for_trash(&agent, &folder, &["a.txt"]).await;
}

/// A file seen deleted was deleted, though a hard link to it is in a
/// skipped folder.
#[tokio::test]
async fn a_file_seen_deleted_is_not_looked_for() {
    let (_root, home, folder) = dirs();
    write(folder.join("a.txt"), "a");
    write(folder.join("node_modules/index.js"), "x");
    std::fs::hard_link(folder.join("a.txt"), folder.join("node_modules/a.txt")).unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    std::fs::remove_file(folder.join("a.txt")).unwrap();
    wait_for_trash(&agent, &folder, &["a.txt"]).await;
}

/// What happened to a file while it was in a skipped folder is not known,
/// so one of its inode with other contents is a File of its own.
#[tokio::test]
async fn a_file_edited_in_a_skipped_folder_and_moved_out_is_a_new_file() {
    let (_root, home, folder) = dirs();
    write(folder.join("a.txt"), "a");
    write(folder.join("node_modules/index.js"), "x");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    let away = folder.join("node_modules/a.txt");
    std::fs::rename(folder.join("a.txt"), &away).unwrap();
    // Looked at, so noted as last seen where nothing is recorded.
    write(folder.join("b.txt"), "b");
    wait_for_paths(&agent, &folder, &["a.txt", "b.txt"]).await;

    std::fs::write(&away, "edited there").unwrap();
    std::fs::rename(&away, folder.join("c.txt")).unwrap();
    wait_for_paths(&agent, &folder, &["a.txt", "b.txt", "c.txt"]).await;
}

/// A File put back in a skipped folder is again one whose deletion there
/// says nothing.
#[tokio::test]
async fn a_file_restored_into_a_skipped_folder_stays_once_that_is_deleted() {
    let (_root, home, folder) = dirs();
    let file = folder.join("built/a.txt");
    write(file.clone(), "a");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    drop(agent);
    // Skipped before it is looked at, so on Linux it is never watched.
    write(folder.join("built/CACHEDIR.TAG"), CACHE_TAG);
    std::fs::remove_file(&file).unwrap();
    let agent = start(&home).await;
    agent.wait_until(|s| s.skipped == 1).await;
    agent.client().await.restore(&file, u64::MAX).await.unwrap();
    std::fs::remove_dir_all(folder.join("built")).unwrap();
    agent.wait_until(|s| s.skipped == 0).await;
    write(folder.join("b.txt"), "b");
    wait_for_paths(&agent, &folder, &["b.txt", "built/a.txt"]).await;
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

/// Makes files `names` in `folder` that this user cannot read; false for root
/// alone, which reads everything.
fn unreadable(folder: &Path, names: impl Iterator<Item = String>) -> bool {
    let mut last = None;
    for name in names {
        let file = folder.join(name);
        std::fs::write(&file, "private").unwrap();
        chmod(&file, 0o000);
        last = Some(file);
    }
    let kept_out = std::fs::read(last.unwrap()).is_err();
    // SAFETY: it only says who runs this.
    let root = unsafe { libc::geteuid() } == 0;
    assert!(kept_out || root, "the files made can be read");
    kept_out
}

fn paths(problems: &[Problem]) -> Vec<PathBuf> {
    problems.iter().map(|p| p.path.clone().unwrap()).collect()
}

/// `status` and its event list the first of 6,000 problems and count them all,
/// so the reply fits in one line; `problems` lists every one.
#[tokio::test]
async fn status_answers_with_thousands_of_problems_and_counts_them() {
    const FILES: usize = 6000;
    let (_root, home, folder) = dirs();
    if !unreadable(&folder, (0..FILES).map(|n| format!("{n:04}.txt"))) {
        return;
    }
    let agent = started_with_library(&home).await;
    let mut events = agent.client().await;
    events.subscribe().await.unwrap();
    let err = agent.client().await.add(&folder).await.unwrap_err();
    assert!(err.to_string().contains("problem(s)"), "{err}");

    let status = agent.status().await;
    assert_eq!(status.health, Health::Incomplete);
    assert_eq!(status.problems_total, FILES as u64);
    assert_eq!(status.why_incomplete.len(), PROBLEMS_LISTED);
    let said: Vec<_> = (status.why_incomplete.iter())
        .map(|p| p.what.clone())
        .collect();
    assert_eq!(status.problems, said);

    let all = agent.client().await.problems().await.unwrap();
    let expected: Vec<_> = (0..FILES)
        .map(|n| folder.join(format!("{n:04}.txt")))
        .collect();
    assert_eq!(paths(&all), expected);
    assert_eq!(all[..PROBLEMS_LISTED], status.why_incomplete);

    let told = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Event::HealthChanged {
                why_incomplete,
                problems_total,
                ..
            } = events.next_event().await.unwrap()
            {
                assert!(why_incomplete.len() <= PROBLEMS_LISTED);
                if problems_total == FILES as u64 {
                    return why_incomplete;
                }
            }
        }
    });
    assert_eq!(told.await.expect("never told"), status.why_incomplete);
}

#[tokio::test]
async fn a_page_of_problems_goes_on_where_the_last_ended_though_that_one_is_gone() {
    let (_root, home, folder) = dirs();
    let names = ["a", "b", "c", "d", "e"];
    if !unreadable(&folder, names.iter().map(|n| n.to_string())) {
        return;
    }
    let agent = started_with_library(&home).await;
    let mut client = agent.client().await;
    client.add(&folder).await.unwrap_err();
    let page = |after, limit| ProblemsPage { after, limit };
    let at = |names: &[&str]| names.iter().map(|n| folder.join(n)).collect::<Vec<_>>();

    let first = client.problems_page(page(None, Some(2))).await.unwrap();
    assert_eq!(paths(&first.problems), at(&["a", "b"]));
    chmod(&folder.join("b"), 0o644);
    agent.wait_until(|s| s.problems_total == 4).await;
    let next = client.problems_page(page(first.next, Some(2)));
    let next = next.await.unwrap();
    assert_eq!(paths(&next.problems), at(&["c", "d"]));
    let last = client.problems_page(page(next.next, Some(2)));
    let last = last.await.unwrap();
    assert_eq!(paths(&last.problems), at(&["e"]));
    assert_eq!(last.next, None);

    for (asked, reason) in [
        (page(Some("no".into()), None), Reason::BadCursor),
        (page(Some("00".into()), None), Reason::BadCursor),
        (page(None, Some(0)), Reason::BadParams),
    ] {
        match client.problems_page(asked).await.unwrap_err() {
            ClientError::Rpc(e) => assert_eq!(e.reason(), reason, "{e:?}"),
            e => panic!("{e}"),
        }
    }
}

/// What the folders cannot do, of which there can be thousands, comes after
/// the rest.
#[tokio::test]
async fn a_takeover_that_cannot_be_read_is_listed_before_the_folders_problems() {
    let (_root, home, folder) = dirs();
    if !unreadable(&folder, ["a".to_owned()].into_iter()) {
        return;
    }
    drop(started_with_library(&home).await);
    std::fs::write(home.join("takeover"), "{ not JSON").unwrap();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    client.add(&folder).await.unwrap_err();

    let status = agent.status().await;
    let kinds: Vec<_> = status.why_incomplete.iter().map(|p| p.kind).collect();
    let expected = [ProblemKind::TakeoverUnreadable, ProblemKind::CannotRecord];
    assert_eq!(kinds, expected);
    let first = ProblemsPage {
        after: None,
        limit: Some(1),
    };
    let first = client.problems_page(first).await.unwrap();
    assert_eq!(first.problems, status.why_incomplete[..1]);
    let next = ProblemsPage {
        after: first.next,
        limit: Some(1),
    };
    let next = client.problems_page(next).await.unwrap();
    assert_eq!(next.problems, status.why_incomplete[1..]);
    assert_eq!(next.next, None);
}

/// A path can be 4 KiB, each byte of it 6 in JSON, and a problem holds it
/// three times: fewer are listed then.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn status_answers_with_problems_at_the_longest_paths() {
    const FILES: usize = 60;
    let (_root, home, folder) = dirs();
    let mut deep = folder.clone();
    while deep.as_os_str().len() < 3700 {
        deep.push("\u{1}".repeat(250));
    }
    std::fs::create_dir_all(&deep).unwrap();
    if !unreadable(&deep, (0..FILES).map(|n| format!("{n:02}"))) {
        return;
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap_err();

    let status = agent.status().await;
    assert_eq!(status.problems_total, FILES as u64);
    assert!((1..PROBLEMS_LISTED).contains(&status.why_incomplete.len()));
    let bytes = serde_json::to_vec(&status).unwrap().len();
    assert!(
        bytes < fridrive_protocol::MAX_LINE / 2,
        "{bytes} bytes leave too little room"
    );
    let all = agent.client().await.problems().await.unwrap();
    assert_eq!(all.len(), FILES);
}

#[tokio::test]
async fn nothing_is_wrong_any_more_in_a_folder_that_is_skipped_now() {
    let (_root, home, folder) = dirs();
    let built = folder.join("built");
    let private = built.join("private.txt");
    write(private.clone(), "private");
    chmod(&private, 0o000);
    if std::fs::read(&private).is_ok() {
        return; // Running as root, which reads everything.
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap_err();
    assert_eq!(agent.status().await.health, Health::Incomplete);

    write(built.join("CACHEDIR.TAG"), CACHE_TAG);
    agent
        .wait_until(|s| (s.skipped, s.health) == (1, Health::Ok))
        .await;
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

/// Un-watches `folder`, as `fri unwatch` does.
async fn unwatch(agent: &RunningAgent, folder: &Path) -> Unwatched {
    agent.client().await.remove_folder(folder).await.unwrap()
}

/// The folder `folders` lists, with how many Files and items skipped, and
/// whether it is missing.
async fn watched(agent: &RunningAgent) -> Vec<(PathBuf, u64, u64, bool)> {
    let list = agent.client().await.folders().await.unwrap();
    (list.folders.into_iter())
        .map(|w| (w.folder, w.files, w.skipped, w.missing))
        .collect()
}

/// Saves a new file in `folder`, which is watched, and waits until it is
/// recorded and the look that found it is over: the files of one look are
/// recorded one after the other. On Linux all that happened before is looked at
/// by then. The Mac tells of two folders in no fixed order, so a test waits for
/// each change it needs, and only one that must see nothing leans on this.
async fn settle(agent: &RunningAgent, folder: &Path, name: &str) {
    let path = folder.join(name);
    std::fs::write(&path, name).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !agent.paths(false).await.contains(&path) {
        assert!(Instant::now() < deadline, "{name} is never recorded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Answered by the thread that looks, once it is done, changing nothing.
    let never = agent
        .client()
        .await
        .remove_folder(&folder.join("never"))
        .await;
    assert_eq!(refused(never), Reason::NoSuchFolder);
}

/// How many Versions the File at `path` has.
async fn versions(agent: &RunningAgent, path: &Path) -> usize {
    (agent.client().await.versions(path).await.unwrap().versions).len()
}

/// Waits until an edit gave the File at `path` its Version number `count`.
async fn wait_for_edit(agent: &RunningAgent, path: &Path, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let now = versions(agent, path).await;
        if now == count {
            return;
        }
        assert!(
            now < count && Instant::now() < deadline,
            "the edit of {} is never recorded: it has {now} Versions, not {count}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, ClientError>) -> Reason {
    match result {
        Err(ClientError::Rpc(e)) => e.reason(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_folder_no_longer_watched_keeps_its_files_and_records_nothing_more() {
    let (root, home, first) = dirs();
    let second = first.with_file_name("second");
    let (edited, same) = (first.join("sub/edited.txt"), first.join("same.txt"));
    write(edited.clone(), "one");
    write(same.clone(), "the same");
    write(first.join("draft~"), "skipped");
    write(second.join("b.txt"), "b");
    let agent = started_with_library(&home).await;
    assert_eq!(watched(&agent).await, []);
    agent.client().await.add(&first).await.unwrap();
    agent.client().await.add(&second).await.unwrap();
    assert_eq!(
        watched(&agent).await,
        [(second.clone(), 1, 0, false), (first.clone(), 2, 1, false)]
    );
    let before = ids(&agent).await;

    let gone = Unwatched {
        folder: first.clone(),
        files: 2,
        missing: false,
        within: None,
        within_missing: false,
        inner: Vec::new(),
    };
    assert_eq!(unwatch(&agent, &first).await, gone);
    let left = [(second.clone(), 1, 0, false)];
    assert_eq!(watched(&agent).await, left);
    assert_eq!(agent.skipped().await, []);
    #[cfg(target_os = "linux")]
    assert_eq!(inotify_watches(agent.child.id()), 1);

    // Its Files stay, with their Version and its Copy in the Vault.
    let mut client = agent.client().await;
    let file = client.versions(&edited).await.unwrap();
    assert_eq!((file.versions.len(), file.trashed_ms), (1, None));
    assert_eq!(
        file.versions[0].stores.as_ref().map(Vec::len),
        Some(1),
        "a Copy in the Vault"
    );
    assert_eq!(file.on_disk, None, "no watched folder holds it");
    let got = root.path().join("got.txt");
    client.get(&edited, &got).await.unwrap();
    assert_eq!(std::fs::read(&got).unwrap(), b"one");
    assert_eq!(
        refused(client.restore(&edited, u64::MAX).await),
        Reason::NotInWatchedFolder
    );

    // Nothing in it is recorded any more, at once and after a restart.
    std::fs::write(&edited, "two, unseen").unwrap();
    write(first.join("new/unseen.txt"), "unseen");
    settle(&agent, &second, "c.txt").await;
    assert_eq!(versions(&agent, &edited).await, 1);
    let status = agent.status().await;
    assert_eq!(
        (status.files, status.versions, status.trashed, status.health),
        (4, 4, 0, Health::Ok)
    );
    drop(agent);
    let agent = start(&home).await;
    std::fs::write(&edited, "three, unseen").unwrap();
    settle(&agent, &second, "d.txt").await;
    assert_eq!(watched(&agent).await, [(second.clone(), 3, 0, false)]);
    let status = agent.status().await;
    assert_eq!((status.files, status.versions, status.trashed), (5, 5, 0));

    // Added again it goes on where it was, and only what changed is read.
    let opens = Opens::watch(&first);
    agent.client().await.add(&first).await.unwrap();
    let opened = opens.opened(cfg!(target_os = "linux").then_some(edited.as_path()));
    assert!(!opened.contains(&same), "read again: {opened:?}");
    if cfg!(target_os = "linux") {
        assert!(
            opened.contains(&edited),
            "inotify reports opens: {opened:?}"
        );
    }
    assert_eq!(
        (
            versions(&agent, &same).await,
            versions(&agent, &edited).await
        ),
        (1, 2)
    );
    let after = ids(&agent).await;
    for path in [&same, &edited] {
        assert_eq!(after[path], before[path]);
    }
    agent.wait_for(6, 7).await;
    std::fs::write(&same, "watched again").unwrap();
    agent.wait_for(6, 8).await;

    // A Store may be where it was, once it is not watched.
    let store = first.join("store");
    std::fs::create_dir(&store).unwrap();
    assert_eq!(
        refused(agent.client().await.add_store(&store, true).await),
        Reason::OverlapsWatchedFolder
    );
    unwatch(&agent, &first).await;
    (agent.client().await.add_store(&store, true).await).unwrap();
}

/// What is deleted in a folder while it is not watched stays in the Library,
/// also once the folder, or the one it is in, is watched again.
#[tokio::test]
async fn nothing_deleted_in_a_folder_no_longer_watched_goes_to_the_trash() {
    for stopped in [false, true] {
        let (_root, home, folder) = dirs();
        let above = folder.with_file_name("above");
        let folder = {
            std::fs::create_dir(&above).unwrap();
            std::fs::rename(&folder, above.join("folder")).unwrap();
            above.join("folder")
        };
        let names = ["folder/a.txt", "folder/b.txt", "folder/sub/c.txt"];
        for name in names {
            write(above.join(name), name);
        }
        let mut agent = started_with_library(&home).await;
        agent.client().await.add(&folder).await.unwrap();
        let before = ids(&agent).await;
        unwatch(&agent, &folder).await;
        if stopped {
            // Killed the moment it said so.
            (agent.child.kill().and_then(|()| agent.child.wait())).unwrap();
        }
        std::fs::remove_file(folder.join("b.txt")).unwrap();
        std::fs::remove_dir_all(folder.join("sub")).unwrap();
        if stopped {
            agent = start(&home).await;
        }

        agent.client().await.add(&folder).await.unwrap();
        wait_for_paths(&agent, &above, &names).await;
        assert_eq!(agent.status().await.versions, 3);

        // All of it gone, and then what it was in watched.
        unwatch(&agent, &folder).await;
        std::fs::remove_dir_all(&folder).unwrap();
        if stopped {
            drop(agent);
            agent = start(&home).await;
        }
        agent.client().await.add(&above).await.unwrap();
        wait_for_paths(&agent, &above, &names).await;

        // Saved again where it was, one is that File, and recorded again:
        // deleting it now is deleting it.
        write(folder.join("b.txt"), "written again");
        agent.wait_for(3, 4).await;
        assert_eq!(ids(&agent).await, before);
        std::fs::remove_file(folder.join("b.txt")).unwrap();
        wait_for_trash(&agent, &above, &["folder/b.txt"]).await;
    }
}

#[tokio::test]
async fn of_two_folders_one_in_the_other_the_one_left_goes_on() {
    let (_root, home, outer) = dirs();
    let inner = outer.join("inner");
    write(outer.join("a.txt"), "a");
    write(inner.join("sub/b.txt"), "b");
    write(inner.join("gone.txt"), "recorded before, and never again");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&outer).await.unwrap();
    agent.client().await.add(&inner).await.unwrap();
    assert_eq!(
        watched(&agent).await,
        [(outer.clone(), 3, 0, false), (inner.clone(), 2, 0, false)]
    );

    // The inner one's Files are the outer one's.
    let said = unwatch(&agent, &inner).await;
    assert_eq!((said.files, said.within), (2, Some(outer.clone())));
    std::fs::write(inner.join("sub/b.txt"), "b, edited").unwrap();
    wait_for_edit(&agent, &inner.join("sub/b.txt"), 2).await;
    std::fs::remove_file(inner.join("gone.txt")).unwrap();
    wait_for_trash(&agent, &outer, &["inner/gone.txt"]).await;

    // Without the outer one, only the inner one's are recorded, also that one
    // of them was deleted that nothing else changed since.
    settle(&agent, &inner, "gone too.txt").await;
    agent.client().await.add(&inner).await.unwrap();
    let said = unwatch(&agent, &outer).await;
    assert_eq!(
        (said.files, said.within, said.inner),
        (1, None, vec![inner.clone()])
    );
    std::fs::remove_file(inner.join("gone too.txt")).unwrap();
    let trash = ["inner/gone too.txt", "inner/gone.txt"];
    wait_for_trash(&agent, &outer, &trash).await;
    #[cfg(target_os = "linux")]
    assert_eq!(inotify_watches(agent.child.id()), 2, "inner, inner/sub");
    std::fs::remove_file(outer.join("a.txt")).unwrap();
    std::fs::write(outer.join("unseen.txt"), "unseen").unwrap();
    std::fs::write(inner.join("sub/b.txt"), "b, edited again").unwrap();
    wait_for_edit(&agent, &inner.join("sub/b.txt"), 3).await;
    settle(&agent, &inner, "c.txt").await;
    let kept = [
        outer.join("a.txt"),
        inner.join("c.txt"),
        inner.join("sub/b.txt"),
    ];
    assert_eq!(agent.paths(false).await, kept);

    // Nor does what is left go to the Trash with the outer one back.
    agent.client().await.add(&outer).await.unwrap();
    wait_for_trash(&agent, &outer, &trash).await;
    assert!(agent.paths(false).await.contains(&outer.join("a.txt")));
}

/// A folder watched on its own in one that is skipped is skipped with it once
/// it no longer is.
#[tokio::test]
async fn a_folder_no_longer_watched_in_a_skipped_one_is_skipped_again() {
    let (_root, home, folder) = dirs();
    let built = folder.join("built");
    let inner = built.join("inner");
    write(built.join("CACHEDIR.TAG"), CACHE_TAG);
    write(inner.join("a.txt"), "a");
    write(inner.join("b.txt"), "b");
    write(inner.join("c~"), "skipped");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.client().await.add(&inner).await.unwrap();
    agent.wait_for(2, 2).await;

    let said = unwatch(&agent, &inner).await;
    assert_eq!((said.files, said.within), (2, None));
    let skipped = [(built.clone(), SkippedKind::CacheFolder)];
    assert_eq!(agent.skipped().await, skipped);
    std::fs::remove_file(inner.join("b.txt")).unwrap();
    std::fs::write(inner.join("a.txt"), "a, unseen").unwrap();
    settle(&agent, &folder, "later.txt").await;
    let kept = ["built/inner/a.txt", "built/inner/b.txt", "later.txt"];
    agent.client().await.add(&folder).await.unwrap();
    wait_for_paths(&agent, &folder, &kept).await;
    assert_eq!(agent.status().await.versions, 3);

    // As is the skipped folder itself, watched on its own for a while.
    agent.client().await.add(&built).await.unwrap();
    assert_eq!(
        agent.skipped().await,
        [(inner.join("c~"), SkippedKind::TemporaryFile)]
    );
    assert_eq!(unwatch(&agent, &built).await.within, None);
    assert_eq!(agent.skipped().await, skipped);

    // One skipped by its name is so though it is gone just now.
    let modules = folder.join("node_modules");
    write(modules.join("a.js"), "a");
    agent.client().await.add(&modules).await.unwrap();
    std::fs::remove_dir_all(&modules).unwrap();
    let said = unwatch(&agent, &modules).await;
    assert_eq!((said.missing, said.within), (true, None));
}

/// A folder that is gone can be un-watched, and is then no problem any more.
/// Its Files stay, though a watched folder it was in is still there.
#[tokio::test]
async fn a_missing_folder_is_un_watched_by_its_path_and_keeps_its_files() {
    let (root, home, outer) = dirs();
    let inner = outer.join("inner");
    let away = root.path().canonicalize().unwrap().join("away");
    let names = ["inner/a.txt", "inner/b.txt", "outer.txt"];
    for name in names {
        write(outer.join(name), name);
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&outer).await.unwrap();
    agent.client().await.add(&inner).await.unwrap();
    let before = ids(&agent).await;

    std::fs::rename(&inner, &away).unwrap();
    agent.wait_until(|s| s.health == Health::Incomplete).await;
    assert_eq!(
        watched(&agent).await,
        [(outer.clone(), 3, 0, false), (inner.clone(), 2, 0, true)]
    );
    let said = unwatch(&agent, &inner).await;
    assert_eq!(
        (said.files, said.missing, said.within),
        (2, true, Some(outer.clone()))
    );
    assert_eq!(watched(&agent).await, [(outer.clone(), 3, 0, false)]);
    assert_eq!(agent.status().await.health, Health::Ok);

    // Whatever looks at the outer one next.
    agent.client().await.add(&outer).await.unwrap();
    wait_for_paths(&agent, &outer, &names).await;
    drop(agent);
    let agent = start(&home).await;
    agent.client().await.add(&outer).await.unwrap();
    wait_for_paths(&agent, &outer, &names).await;

    // Back in its place, it is the outer one's, as it was.
    std::fs::rename(&away, &inner).unwrap();
    settle(&agent, &inner, "c.txt").await;
    assert_eq!(agent.status().await.versions, 4);
    // Looked at, so that its deletion says something again.
    std::fs::write(inner.join("b.txt"), "b, edited").unwrap();
    wait_for_edit(&agent, &inner.join("b.txt"), 2).await;
    std::fs::remove_file(inner.join("b.txt")).unwrap();
    wait_for_trash(&agent, &outer, &["inner/b.txt"]).await;
    let after = ids(&agent).await;
    assert_eq!(after[&inner.join("a.txt")], before[&inner.join("a.txt")]);

    // The last one, gone too: nothing is wrong, and nothing is lost.
    let left = agent.paths(false).await;
    std::fs::rename(&outer, &away).unwrap();
    agent.wait_until(|s| s.health == Health::Incomplete).await;
    unwatch(&agent, &outer).await;
    let status = agent.status().await;
    assert_eq!((status.health, status.trashed), (Health::Ok, 1));
    assert_eq!(agent.paths(false).await, left);
}

/// Makes the watched `folder` missing from the next start of the Agent on: as
/// if it had been on another disk when it was added.
fn on_another_disk(home: &Path, folder: &Path) {
    let index = rusqlite::Connection::open(home.join("folders.sqlite")).unwrap();
    let there = "UPDATE folders SET volume = x'00' WHERE path = ?1";
    let changed = index.execute(there, [folder.as_os_str().as_encoded_bytes()]);
    assert_eq!(changed.unwrap(), 1);
}

/// With another disk in the place of the outer folder too, nothing on it is
/// read, un-watched or not, until `add` accepts it.
#[tokio::test]
async fn a_folder_un_watched_in_a_missing_one_has_nothing_read_there() {
    let (_root, home, outer) = dirs();
    let inner = outer.join("inner");
    let other = outer.with_file_name("other");
    std::fs::create_dir(&other).unwrap();
    for name in ["inner/a.txt", "inner/gone.txt"] {
        write(outer.join(name), name);
    }
    let agent = started_with_library(&home).await;
    for folder in [&outer, &inner, &other] {
        agent.client().await.add(folder).await.unwrap();
    }
    drop(agent);
    on_another_disk(&home, &outer);
    on_another_disk(&home, &inner);
    std::fs::write(inner.join("a.txt"), "of another disk").unwrap();
    std::fs::write(inner.join("foreign.txt"), "of another disk").unwrap();
    std::fs::remove_file(inner.join("gone.txt")).unwrap();
    let agent = start(&home).await;
    agent.wait_until(|s| s.problems_total == 2).await;

    let said = unwatch(&agent, &inner).await;
    assert_eq!((said.files, said.within), (2, Some(outer.clone())));
    assert!(said.missing && said.within_missing);
    std::fs::write(inner.join("a.txt"), "of another disk, edited").unwrap();
    settle(&agent, &other, "b.txt").await;
    let status = agent.status().await;
    assert_eq!((status.files, status.versions, status.trashed), (3, 3, 0));

    agent.client().await.add(&outer).await.unwrap();
    agent.wait_for(4, 5).await;
    assert_eq!(agent.status().await.trashed, 0);
}

/// Un-watched right after it went, before the watcher told of it: a folder's
/// Files do not go to the Trash with the outer one's next look.
#[tokio::test]
async fn a_folder_that_just_went_keeps_its_files_once_un_watched() {
    let (root, home, outer) = dirs();
    let inner = outer.join("inner");
    write(inner.join("a.txt"), "a");
    // With no watcher, nothing ever tells of it.
    let no_watcher = root.path().join("no-watcher");
    std::fs::write(&no_watcher, b"").unwrap();
    let agent = start_with(&home, &[("FRIDRIVE_TEST_NO_WATCHER_FILE", &no_watcher)]).await;
    agent.client().await.init().await.unwrap();
    agent.client().await.add(&outer).await.unwrap();
    agent.client().await.add(&inner).await.unwrap();
    std::fs::rename(&inner, root.path().join("away")).unwrap();
    let said = unwatch(&agent, &inner).await;
    assert_eq!((said.missing, said.within), (true, Some(outer.clone())));
    agent.client().await.add(&outer).await.unwrap();
    wait_for_paths(&agent, &outer, &["inner/a.txt"]).await;
}

/// With another disk in its place, a folder is missing, and nothing tells of
/// what changes there. Un-watched, it is the outer one's, as it is now.
#[tokio::test]
async fn a_folder_another_disk_took_the_place_of_is_looked_at_once_un_watched() {
    let (_root, home, outer) = dirs();
    let inner = outer.join("inner");
    for name in ["inner/sub/a.txt", "inner/b.txt", "inner/gone.txt"] {
        write(outer.join(name), name);
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&outer).await.unwrap();
    agent.client().await.add(&inner).await.unwrap();
    drop(agent);
    on_another_disk(&home, &inner);
    let agent = start(&home).await;
    agent.wait_until(|s| s.health == Health::Incomplete).await;
    std::fs::remove_file(inner.join("gone.txt")).unwrap();
    std::fs::write(inner.join("sub/a.txt"), "edited while missing").unwrap();

    let said = unwatch(&agent, &inner).await;
    assert_eq!((said.missing, said.within), (true, Some(outer.clone())));
    assert!(!said.within_missing);
    wait_for_edit(&agent, &inner.join("sub/a.txt"), 2).await;
    // Watched from then on, and no longer marked: a deletion is one.
    settle(&agent, &inner.join("sub"), "new.txt").await;
    std::fs::remove_file(inner.join("b.txt")).unwrap();
    wait_for_trash(&agent, &outer, &["inner/b.txt"]).await;
    agent.client().await.add(&outer).await.unwrap();
    wait_for_trash(&agent, &outer, &["inner/b.txt"]).await;
}

/// A missing folder that is back but was not looked at yet: what was deleted
/// from it meanwhile was not deleted while it was watched.
#[tokio::test]
async fn a_folder_back_but_not_looked_at_keeps_its_files_once_un_watched() {
    let (root, home, outer) = dirs();
    let inner = outer.join("inner");
    let away = root.path().canonicalize().unwrap().join("away");
    write(inner.join("a.txt"), "a");
    write(inner.join("gone.txt"), "gone");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&outer).await.unwrap();
    agent.client().await.add(&inner).await.unwrap();
    std::fs::rename(&inner, &away).unwrap();
    agent.wait_until(|s| s.health == Health::Incomplete).await;
    std::fs::remove_file(away.join("gone.txt")).unwrap();
    // Missing folders are looked for every 2 seconds from here on.
    settle(&agent, &outer, "b.txt").await;
    std::fs::rename(&away, &inner).unwrap();
    unwatch(&agent, &inner).await;

    agent.client().await.add(&outer).await.unwrap();
    let kept = ["b.txt", "inner/a.txt", "inner/gone.txt"];
    wait_for_paths(&agent, &outer, &kept).await;
    std::fs::remove_file(inner.join("a.txt")).unwrap();
    wait_for_trash(&agent, &outer, &["inner/a.txt"]).await;
}

/// A file that took the place of the folder is a File at its very path, and
/// stays as those below it do.
#[tokio::test]
async fn a_file_in_place_of_a_folder_no_longer_watched_stays_once_deleted() {
    let (_root, home, other) = dirs();
    let above = other.with_file_name("above");
    let folder = above.join("folder");
    write(folder.join("a.txt"), "a");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&other).await.unwrap();
    agent.client().await.add(&folder).await.unwrap();
    // Both in one burst, or the folder is only missing: then done again.
    for round in 0.. {
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::write(&folder, "a file now").unwrap();
        settle(&agent, &other, &format!("{round}.txt")).await;
        if agent.paths(false).await.contains(&folder) {
            break;
        }
        assert!(round < 20, "the file is never recorded");
        std::fs::remove_file(&folder).unwrap();
        write(folder.join("a.txt"), "a");
        agent.client().await.add(&folder).await.unwrap();
    }
    let kept = agent.paths(false).await;
    unwatch(&agent, &folder).await;
    std::fs::remove_file(&folder).unwrap();
    agent.client().await.add(&above).await.unwrap();
    assert_eq!(agent.paths(true).await, <[PathBuf; 0]>::default());
    assert_eq!(agent.paths(false).await, kept);
}

/// What was saved in another folder just before is not forgotten with the one
/// un-watched.
#[tokio::test]
async fn a_save_elsewhere_just_before_an_un_watching_is_recorded() {
    let (_root, home, folder) = dirs();
    let other = folder.with_file_name("other");
    std::fs::create_dir(&other).unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&other).await.unwrap();
    for round in 1..=5 {
        agent.client().await.add(&folder).await.unwrap();
        std::fs::write(other.join(format!("{round}.txt")), "saved").unwrap();
        // Time for the watcher to tell of it, not for it to be looked at.
        agent.status().await;
        unwatch(&agent, &folder).await;
        agent.wait_for(round, round).await;
    }
}

/// With a link to another watched folder in its place, the folder un-watched
/// is the one listed by that path, not the one the link leads to.
#[tokio::test]
async fn a_folder_a_link_took_the_place_of_is_the_one_un_watched() {
    let (_root, home, first) = dirs();
    let second = first.with_file_name("second");
    write(first.join("a.txt"), "a");
    std::fs::create_dir(&second).unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&first).await.unwrap();
    agent.client().await.add(&second).await.unwrap();

    std::fs::rename(&first, second.join("moved")).unwrap();
    std::os::unix::fs::symlink(&second, &first).unwrap();
    assert_eq!(unwatch(&agent, &first).await.folder, first);
    assert_eq!(watched(&agent).await.len(), 1);
    settle(&agent, &second, "b.txt").await;
    assert_eq!(agent.paths(true).await, <[PathBuf; 0]>::default());

    // One that is not listed is followed, as `fri add` follows it.
    assert_eq!(unwatch(&agent, &first).await.folder, second);
    assert_eq!(watched(&agent).await, []);
}

/// A file moved from a folder no longer watched to a watched one is that
/// File; edited meanwhile it is a new one, and the other stays.
#[tokio::test]
async fn a_file_moved_out_of_a_folder_no_longer_watched_keeps_its_identity() {
    let (_root, home, first) = dirs();
    let second = first.with_file_name("second");
    std::fs::create_dir(&second).unwrap();
    for name in ["a.txt", "b.txt"] {
        write(first.join(name), name);
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&first).await.unwrap();
    agent.client().await.add(&second).await.unwrap();
    let before = ids(&agent).await;
    unwatch(&agent, &first).await;

    std::fs::rename(first.join("a.txt"), second.join("a.txt")).unwrap();
    std::fs::write(first.join("b.txt"), "b, edited unseen").unwrap();
    std::fs::rename(first.join("b.txt"), second.join("b.txt")).unwrap();
    let root = first.parent().unwrap();
    let there = ["second/a.txt", "second/b.txt", "watched/b.txt"];
    wait_for_paths(&agent, root, &there).await;
    let after = ids(&agent).await;
    assert_eq!(after[&second.join("a.txt")], before[&first.join("a.txt")]);
    assert_eq!(after[&first.join("b.txt")], before[&first.join("b.txt")]);
    assert_ne!(after[&second.join("b.txt")], before[&first.join("b.txt")]);
    // Nor does the folder, back again, take that for a deletion.
    agent.client().await.add(&first).await.unwrap();
    assert_eq!(ids(&agent).await, after);
    assert_eq!(agent.status().await.trashed, 0);
}

#[tokio::test]
async fn only_a_folder_that_was_added_is_un_watched() {
    let (root, home, folder) = dirs();
    std::fs::create_dir(folder.join("sub")).unwrap();
    let agent = start(&home).await;
    let mut client = agent.client().await;
    assert_eq!(refused(client.folders().await), Reason::NoLibrary);
    assert_eq!(
        refused(client.remove_folder(&folder).await),
        Reason::NoLibrary
    );
    client.init().await.unwrap();
    client.add(&folder).await.unwrap();

    let never = root.path().canonicalize().unwrap().join("never/there");
    for other in [&folder.join("sub"), &never] {
        match client.remove_folder(other).await {
            Err(ClientError::Rpc(e)) => {
                assert_eq!(
                    (e.code, e.reason()),
                    (RpcError::NOT_FOUND, Reason::NoSuchFolder)
                );
                assert_eq!(e.data.unwrap().path.as_ref(), Some(other));
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(
        refused(client.remove_folder(Path::new("watched")).await),
        Reason::NotAbsolute
    );
    client.remove_folder(&folder).await.unwrap();
    assert_eq!(
        refused(client.remove_folder(&folder).await),
        Reason::NoSuchFolder
    );
}

/// An un-watching that cannot be written down has not happened: the folder
/// is still watched, then and after a restart.
#[tokio::test]
async fn a_folder_whose_un_watching_cannot_be_noted_is_still_watched() {
    let (_root, home, folder) = dirs();
    write(folder.join("a.txt"), "a");
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();

    let index = rusqlite::Connection::open(home.join("folders.sqlite")).unwrap();
    index.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(
        refused(agent.client().await.remove_folder(&folder).await),
        Reason::Internal
    );
    index.execute_batch("ROLLBACK").unwrap();
    assert_eq!(watched(&agent).await, [(folder.clone(), 1, 0, false)]);
    settle(&agent, &folder, "b.txt").await;
    drop(agent);
    let agent = start(&home).await;
    std::fs::remove_file(folder.join("a.txt")).unwrap();
    wait_for_trash(&agent, &folder, &["a.txt"]).await;
}

/// Killed at any moment while it un-watches a folder, the Agent has done all of
/// it or nothing: a file deleted then goes to the Trash only if the folder is
/// still watched.
#[tokio::test]
async fn a_folder_un_watched_by_an_agent_that_is_killed_is_so_whole_or_not_at_all() {
    let (_root, home, folder) = dirs();
    let mut agent = started_with_library(&home).await;
    let mut trashed = Vec::new();
    for round in 0..12 {
        agent.client().await.add(&folder).await.unwrap();
        let name = format!("{round:02}.txt");
        settle(&agent, &folder, &name).await;
        let mut client = agent.client().await;
        let killed_after = Duration::from_micros(400 * round);
        let answer = tokio::time::timeout(killed_after, client.remove_folder(&folder)).await;
        drop(agent);
        std::fs::remove_file(folder.join(&name)).unwrap();
        agent = start(&home).await;
        let still = !watched(&agent).await.is_empty();
        if let Ok(answer) = answer {
            answer.unwrap();
            assert!(!still, "un-watched, and watched again");
        }
        if still {
            trashed.push(folder.join(&name));
        }
        agent.client().await.add(&folder).await.unwrap();
        assert_eq!(agent.paths(true).await, trashed, "round {round}");
    }
}

/// Added and un-watched at once, a folder is one of the two, and all that is
/// said of it agrees.
#[tokio::test]
async fn a_folder_added_while_it_is_un_watched_is_listed_as_it_is() {
    let (_root, home, folder) = dirs();
    let other = folder.with_file_name("other");
    let store = folder.join("store");
    for dir in [&other, &store] {
        std::fs::create_dir(dir).unwrap();
    }
    let agent = started_with_library(&home).await;
    agent.client().await.add(&other).await.unwrap();
    agent.client().await.add(&folder).await.unwrap();
    let (mut one, mut two) = (agent.client().await, agent.client().await);
    for round in 0..8 {
        // Either may be first; the un-watching may find nothing to do.
        let (removed, added) = tokio::join!(one.remove_folder(&folder), two.add(&folder));
        added.unwrap();
        if let Err(e) = removed {
            assert_eq!(refused::<()>(Err(e)), Reason::NoSuchFolder);
        }
        let listed = watched(&agent).await.iter().any(|w| w.0 == folder);
        let name = format!("{round}.txt");
        std::fs::write(folder.join(&name), &name).unwrap();
        settle(&agent, &other, &name).await;
        if listed {
            settle(&agent, &folder, &name).await;
        }
        assert_eq!(
            agent.paths(false).await.contains(&folder.join(&name)),
            listed
        );
    }
    agent.client().await.add(&folder).await.unwrap();
    assert_eq!(
        refused(agent.client().await.add_store(&store, true).await),
        Reason::OverlapsWatchedFolder
    );
}

/// With no folder left to watch, that there is no watcher is no problem; one
/// added after that is watched.
#[tokio::test]
async fn with_no_folder_left_no_watcher_is_missed() {
    let (root, home, folder) = dirs();
    let no_watcher = root.path().join("no-watcher");
    std::fs::write(&no_watcher, b"").unwrap();
    let agent = start_with(&home, &[("FRIDRIVE_TEST_NO_WATCHER_FILE", &no_watcher)]).await;
    agent.client().await.init().await.unwrap();
    agent.client().await.add(&folder).await.unwrap();
    agent.wait_until(|s| s.health == Health::Incomplete).await;
    unwatch(&agent, &folder).await;
    assert_eq!(agent.status().await.health, Health::Ok);

    std::fs::remove_file(&no_watcher).unwrap();
    for name in ["a.txt", "b.txt"] {
        agent.client().await.add(&folder).await.unwrap();
        settle(&agent, &folder, name).await;
        assert_eq!(agent.status().await.health, Health::Ok);
        unwatch(&agent, &folder).await;
        #[cfg(target_os = "linux")]
        assert_eq!(inotify_watches(agent.child.id()), 0);
    }
}

/// Another disk in the place of a watched folder and one in it, of which only
/// the inner one was accepted: that one is watched, and what is wrong in it
/// said, though the outer one goes on being missing and looked for.
#[tokio::test]
async fn a_folder_accepted_in_a_missing_one_is_watched() {
    let (_root, home, outer) = dirs();
    let inner = outer.join("inner");
    let other = outer.with_file_name("other");
    let locked = inner.join("locked");
    for dir in [&other, &locked] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let agent = started_with_library(&home).await;
    for dir in [&outer, &inner, &other] {
        agent.client().await.add(dir).await.unwrap();
    }
    drop(agent);
    on_another_disk(&home, &outer);
    on_another_disk(&home, &inner);
    chmod(&locked, 0o000);
    let agent = start(&home).await;
    let missing = async || {
        let list = watched(&agent).await.into_iter();
        list.filter(|w| w.3).map(|w| w.0).collect::<Vec<_>>()
    };
    // Said once the first look found them so.
    let deadline = Instant::now() + Duration::from_secs(30);
    while missing().await != [outer.clone(), inner.clone()] {
        assert!(Instant::now() < deadline, "never missing");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let kept_out = agent.client().await.add(&inner).await.is_err();
    // SAFETY: it only says who runs this.
    assert!(kept_out || unsafe { libc::geteuid() } == 0);

    // Another that is found again only by the look for those missing.
    std::fs::remove_dir(&other).unwrap();
    agent
        .wait_until(|s| s.problems.iter().any(|p| p.contains("/other is missing")))
        .await;
    std::fs::create_dir(&other).unwrap();
    agent
        .wait_until(|s| !s.problems.iter().any(|p| p.contains("/other is missing")))
        .await;
    settle(&agent, &other, "a.txt").await;
    settle(&agent, &inner, "a.txt").await;
    assert_eq!(missing().await, std::slice::from_ref(&outer));
    if kept_out {
        let problems = agent.status().await.problems.join("\n");
        assert!(problems.contains("cannot list"), "{problems}");
    }
    chmod(&locked, 0o755);
}

/// One stream watches every folder on the Mac, and is made anew without the one
/// un-watched: what it may not tell of is found by a look at the others. Here
/// that is an edit through another name of the file, outside.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_folders_left_are_looked_at_once_one_is_no_longer_watched() {
    let (_root, home, folder) = dirs();
    let other = folder.with_file_name("other");
    let outside = folder.with_file_name("outside.txt");
    std::fs::create_dir(&other).unwrap();
    write(folder.join("a.txt"), "a");
    std::fs::hard_link(folder.join("a.txt"), &outside).unwrap();
    let agent = started_with_library(&home).await;
    agent.client().await.add(&folder).await.unwrap();
    agent.client().await.add(&other).await.unwrap();
    std::fs::write(&outside, "a, edited outside").unwrap();
    unwatch(&agent, &other).await;
    wait_for_edit(&agent, &folder.join("a.txt"), 2).await;
}
