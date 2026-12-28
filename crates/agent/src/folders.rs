//! The folder Source: the folders `fri add` asked this Device to watch.
//!
//! One thread owns the Vault and the file system watcher (FSEvents on macOS,
//! inotify on Linux). It waits until a burst of changes goes quiet, then
//! looks at each changed path: a File it has not seen gets an identity and a
//! first Version, a File whose contents changed gets a new Version, and a
//! File that turns up at a new path is a rename or move and keeps its
//! identity.
//!
//! ```text
//! <home>/folders.sqlite   watched folders, and what each File looked like
//!                         on disk when it was last looked at
//! <home>/vault/           the Vault (see the fridrive-vault crate)
//! ```
//!
//! # Identity
//!
//! A path the Catalog gives to a File stays that File's while it is there:
//! whatever is saved there, even a temporary file renamed over it, is its
//! next Version. The File this Device last saw at a path is the one there,
//! wherever the Catalog has it since (as after `Answer::DifferentFiles`
//! renamed it). A File at a path that this Device never held, as one
//! another Device has at the same path, is not taken over (ADR 0011): a
//! file with the same contents as its newest Version joins it, its Copy
//! now in this Vault, and any other is a File of its own beside it, which
//! the Review queue asks about. One this Device added at that path, moved
//! there or saved there last, by the Catalog, was held here though its note
//! was lost to a power cut: what is there is its next Version, unless it is
//! by its inode another File, moved. Otherwise a File follows its inode: a file
//! at a new path (or at one whose File was seen deleted) with the inode of
//! a File whose old path is gone is that File, moved (and, if it was also
//! edited, given a new Version). Within one burst of changes, moved Files
//! claim their new paths before anything else is looked at. After the Agent
//! was stopped, when an inode may have been reused, a move also needs the
//! size and modified time it had.
//!
//! # Reading only what changed
//!
//! A file is read only when its size, modified time or change time (ctime)
//! differ from when it was last looked at, and reading it records a Version
//! only when its contents differ from its last one, and from the one it held
//! here: a mere touch of an older one is no edit. The one it holds gets a Copy
//! in this Vault again if no Device reached one any more (#391): so a file
//! saved again brings it back. A file that changed in
//! the last `QUIET` is still being written; it is read once it stops, so a
//! long download is stored once, not again every few seconds. Watching
//! resumes when the Agent restarts; the first scan reads nothing that is
//! unchanged. When the system gives no watcher, as when every inotify
//! instance the user may have is taken (128 by default), the Agent runs on
//! without one, says so in `fri status` and asks again every `RETRY`; once
//! it has one, it looks at every folder.
//!
//! # What is skipped
//!
//! Caches, files programs write while they work, and symbolic links are not
//! recorded: a folder with a name only tools give (`CACHE_FOLDERS`), or
//! that a tool marked as its own (`cache_folder`), wherever it is below a
//! watched folder; a file named as `excluded_file` says; and any link, which
//! is never followed. A folder watched itself is never skipped. Each is
//! kept in a list, in memory, with why (`Folders::skipped`), as it was when
//! last looked at or changed; a skipped folder is one entry, whatever is in
//! it. FriDrive's own storage and the leftovers of its restores and gets
//! are left out of the list, as are the `.DS_Store` files Finder leaves
//! everywhere, sockets, pipes and devices.
//!
//! In a Python environment, a folder with a `pyvenv.cfg`, only what tools
//! put there is skipped: its own `bin`, `include`, `lib` and `lib64`.
//!
//! Nothing that happens in a skipped folder makes a File count as deleted.
//! A File recorded before its folder was skipped stays in the Library as it
//! is and gets no new Versions, also once its file is deleted there, or the
//! folder, or one above it, is renamed; so does one whose file was moved into
//! a skipped folder, which is looked for there by its inode before it is
//! taken for deleted. Its row in `seen` is marked `unrecorded`, and only a
//! look that finds it where Files are recorded takes the mark away. It then
//! keeps its identity, by its path or, moved, as after a stop of the Agent.
//!
//! Once a folder's mark is gone, it is looked at again: in a folder that is
//! watched, as soon as it settles (below); on Linux, one skipped whole since it
//! was first looked at is not, and waits for the next look at a folder it is in.
//!
//! A mark may come after what it is about, as `cp -r` copies in any order, and
//! go before it, as `rm -r` deletes. So two folders are given time to settle
//! (`Source::settling`), until nothing in them changed for `SETTLED`: in one
//! made while watched, no new File is recorded until then, for `LONGEST_SETTLE`
//! at most, while a File moved into it is still followed at once; and one
//! whose mark went stays skipped until then, for `LONGEST_UNMARKED` at most.
//! The folders of a Python environment wait until all of it settled, as they
//! go one after the other. A folder renamed meanwhile goes on being waited for.
//! Each file is also looked for in a skipped folder just before it is read.
//!
//! # Un-watching
//!
//! A folder no longer watched (`Folders::remove`) is as one never added, but
//! that everything the Library has of it stays: nothing is recorded in the
//! Catalog, and the rows in `seen` stay, so its Files are still at home here
//! and `fri add` of it later reads only what changed. In the very write that
//! takes the folder out of `folders`, each File at or below it that no other
//! watched folder holds is marked `unrecorded`, as in a skipped folder: one
//! deleted while nothing was watched does not go to the Trash once the folder,
//! or one it is in, is added. A file moved from there to a watched folder is
//! that File, moved.
//!
//! A watched folder it is in goes on with its Files. If the folder was missing,
//! or was not looked at since, that one would take those not there for deleted,
//! and hear of no change to the others: they are marked too, and the folder is
//! looked at next, which takes the mark from each File found. If the one it is
//! in is missing itself, nothing there is read or watched until that is back,
//! or accepted with `fri add`, and then looked at whole.
//!
//! # The Trash and restoring
//!
//! A File whose path is gone, and that no look found elsewhere, was deleted:
//! it goes to the Trash. Anything saved at its path again puts it back, but
//! a File moved there is itself, and the one in the Trash stays there. One
//! deleted on another Device stays in the Trash though its file is still
//! here, until it is edited: a new Version puts it back (#372).
//!
//! A disk that is not connected is missing, not deleted, and when unsure,
//! nothing goes to the Trash. Nor does one last seen in a skipped folder (see
//! above). Disks are told apart by their volume id (see
//! `volume_of`), never by device numbers, which change across reboots and
//! with plug order:
//!
//! - A gone File goes to the Trash only if it was seen on a known volume
//!   and the nearest folder still there is on that same volume. An empty
//!   mountpoint, another disk mounted in its place, or a volume without a
//!   known id (FAT and exFAT on Linux) never trashes anything.
//! - A watched folder is missing when it is gone, or when a known volume
//!   id was kept for it and it is now on another volume; `fri add` again
//!   accepts the volume it is on now.
//!
//! `restore` writes an earlier Version back to the File's path. It never
//! loses anything: what is there is recorded first, the restored contents
//! become the newest Version, and nothing saved meanwhile is replaced. It
//! never writes onto another volume than the one the File was seen on, when
//! that volume's id is known. The restored file is the
//! Agent's: it keeps the permissions of the file it replaces, but not its
//! owner, extended attributes or ACLs. A temporary file a restore leaves
//! behind when the Agent stops is removed by the next look at its folder.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{FileType, Metadata};
use std::io::Read;
use std::ops::Bound;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirEntryExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_catalog::{
    Catalog, DeviceId, Fact, FileAt, FileId, Get, HeldIn, Joined, Origin, OutOfReachOf, StoreId,
    VersionId, Versions,
};
use fridrive_protocol::{Next, ProblemKind, Reason, Restored, RpcError, SkippedEntry, SkippedKind};
use fridrive_vault::{FileKey, Vault};
use notify::event::ModifyKind;
use notify::{Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{Connection, OptionalExtension, params};
use tokio::sync::oneshot;

use crate::shown_time;

/// Folders skipped by their name alone: only tools make them.
const CACHE_FOLDERS: &[&str] = &[
    "node_modules",
    "__pycache__",
    ".cache",
    ".next",
    ".gradle",
    "DerivedData",
    ".tmp",
];

/// How a `CACHEDIR.TAG` starts, by which cargo (in `target`) and other tools
/// mark the folder it is in as a cache (<https://bford.info/cachedir/>).
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// The files that mark the folder they are in as a cache, or as a Python
/// environment (`cache_folder`).
const CACHEDIR_TAG: &str = "CACHEDIR.TAG";
const PYVENV_CFG: &str = "pyvenv.cfg";
/// The folders of a Python environment that tools fill.
const PYVENV_FOLDERS: &[&str] = &["bin", "include", "lib", "lib64"];

/// Whether the folder `dir` is skipped: by its name, as the Mac's
/// `Library/Caches`, as one of `PYVENV_FOLDERS` in a Python environment, or as
/// one marked with `CACHE_TAG`.
fn cache_folder(dir: &Path) -> bool {
    let named = |dir: Option<&Path>, name: &str| {
        dir.and_then(Path::file_name)
            .is_some_and(|n| n == OsStr::new(name))
    };
    // Only a file is opened: a pipe would never answer.
    let is_file = |path: PathBuf| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
    let tagged = || {
        let mut start = Vec::new();
        is_file(dir.join(CACHEDIR_TAG))
            && std::fs::File::open(dir.join(CACHEDIR_TAG))
                .and_then(|tag| tag.take(CACHE_TAG.len() as u64).read_to_end(&mut start))
                .is_ok()
            && start == CACHE_TAG
    };
    CACHE_FOLDERS.iter().any(|name| named(Some(dir), name))
        || (named(Some(dir), "Caches") && named(dir.parent(), "Library"))
        || (dir.file_name().is_some_and(in_pyvenv)
            && dir
                .parent()
                .is_some_and(|env| is_file(env.join(PYVENV_CFG))))
        || tagged()
}

/// Whether a folder with this name is one tools fill in a Python environment.
fn in_pyvenv(name: &OsStr) -> bool {
    PYVENV_FOLDERS.iter().any(|folder| name == *folder)
}

/// Files never recorded: editors' temporary, swap and lock files (JetBrains
/// IDEs save through `___jb_tmp___` and `___jb_old___` files), downloads
/// still in progress, and the folder settings Finder leaves everywhere.
fn excluded_file(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    name == ".DS_Store"
        || name.starts_with(".#")
        || (name.starts_with(".~lock.") && name.ends_with('#'))
        || name.starts_with("~$")
        || name.ends_with('~')
        || name.ends_with("___jb_old___")
        || name.ends_with("___jb_tmp___")
        || [
            ".swp",
            ".swo",
            ".swx",
            ".tmp",
            ".part",
            ".crdownload",
            ".download",
        ]
        .iter()
        .any(|end| name.ends_with(end))
}

/// How long changes must stop before they are recorded, so a save made of
/// several writes, or through a temporary file renamed into place, becomes
/// one Version.
const QUIET: Duration = Duration::from_millis(300);
/// Changes that never stop are looked at least this often. A file still
/// being written is read only once it pauses (see `being_written`), or
/// after `LONGEST_WAIT`.
const MOST_DELAY: Duration = Duration::from_secs(3);
/// A file that keeps changing for this long is read anyway; the read is
/// recorded if the file did not change while it was read, and otherwise
/// tried again after twice as long, up to `LONGEST_BACKOFF`, with the file
/// shown in `fri status`.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// The longest wait before trying again a folder that could not be listed,
/// a file that could not be recorded, or a file that never stops changing.
/// Waits start at `RETRY` (`LONGEST_WAIT` for changing files) and double.
const LONGEST_BACKOFF: Duration = Duration::from_secs(60 * 60);
/// How long nothing in a folder must have changed for it to have settled:
/// longer than a copy or a deletion pauses between two files.
const SETTLED: Duration = Duration::from_secs(2);
/// How long new Files in a new folder wait for it to settle at most.
/// `FRIDRIVE_SETTLE_MS` overrides it.
const LONGEST_SETTLE: Duration = LONGEST_WAIT;
/// How long a folder whose mark went is waited for at most, to settle or be
/// gone. Longer than `LONGEST_WAIT`: deleting a large one takes its time, and
/// what is in it was not recorded before either.
const LONGEST_UNMARKED: Duration = Duration::from_secs(10 * 60);
/// How often an added folder that is missing is looked for, and a watcher
/// the system gave none of asked for again.
const RETRY: Duration = Duration::from_secs(2);

/// inotify watches one folder at a time, so on Linux each folder is watched
/// on its own and excluded folders are never watched. FSEvents watches a
/// whole tree in one go.
const FOLDER_BY_FOLDER: bool = cfg!(target_os = "linux");

/// What is wrong at a path. A folder can be both unwatchable and
/// unlistable, so each kind is kept, and cleared, on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Problem {
    Missing,
    Watch,
    List,
    Record,
    KeepsChanging,
}

/// Why nothing at a path is recorded.
enum Excluded {
    /// It is outside every watched folder, FriDrive's own, Finder's folder
    /// settings, or a special file: not told.
    Untold,
    /// It is, or is in, this folder, file or link, which is told.
    Skipped(PathBuf, SkippedKind),
}

/// What is skipped, by its path; see the module docs.
type Skipped = Arc<Mutex<BTreeMap<PathBuf, SkippedKind>>>;

type Problems = Arc<Mutex<BTreeMap<(PathBuf, Problem), String>>>;

/// Every folder added to be watched, each with how many adds of it still wait
/// for the thread: one un-watched before those stays here, as they watch it
/// again.
type Added = Arc<Mutex<BTreeMap<PathBuf, usize>>>;

/// A handle to the folder Source's thread.
#[derive(Clone)]
pub struct Folders {
    tx: Sender<Msg>,
    /// `folders.sqlite`.
    index: Arc<PathBuf>,
    problems: Problems,
    skipped: Skipped,
    added: Added,
    thread: Arc<std::thread::JoinHandle<()>>,
}

enum Msg {
    /// Paths the watcher reported; `renamed` when they were renamed or moved,
    /// `created` when they were made, `deleted` when they were deleted.
    Changed {
        paths: Vec<PathBuf>,
        renamed: bool,
        created: bool,
        deleted: bool,
    },
    /// The watcher lost events; look at every watched folder again.
    Rescan,
    Add(PathBuf, oneshot::Sender<Result<(), String>>),
    Remove(PathBuf, oneshot::Sender<Result<Removed, RpcError>>),
    Restore {
        path: PathBuf,
        pick: Pick,
        only: Only,
        reply: oneshot::Sender<Result<Restored, RestoreError>>,
    },
    /// The Library is closing: stop watching, letting go of the Catalog
    /// and the Vault.
    Stop,
}

/// What became of a folder no longer watched (`Folders::remove`).
pub struct Removed {
    /// Whether it was missing.
    pub missing: bool,
    /// The watched folder it is in, whose Files its Files are now, unless they
    /// are skipped there.
    pub within: Option<PathBuf>,
    /// Whether that one is missing.
    pub within_missing: bool,
}

/// Which Version of a File a restore brings back.
#[derive(Debug)]
pub enum Pick {
    /// The newest one recorded at or before this time, in milliseconds
    /// since the Unix epoch.
    At(u64),
    /// The one with this id, as the client gave it.
    Version(String),
}

/// What must still hold for a restore to happen (`Restore::id`,
/// `Restore::newest`), as the client gave it.
#[derive(Debug)]
pub struct Only {
    pub id: Option<String>,
    pub newest: Option<String>,
}

/// Why a restore did not happen.
#[derive(Debug)]
pub enum RestoreError {
    /// Refused, as the client is told: no File at that path, or no
    /// Version of it at that time (`NOT_FOUND`), or the File is being
    /// written, or its watched folder is missing (`BUSY`), with its reason.
    Refused(RpcError),
    Failed(String),
}

/// A restore refused with `code` for `reason`, about the path `path`.
fn refused(code: i64, reason: Reason, path: &Path, why: String) -> RestoreError {
    RestoreError::Refused(RpcError::new(code, why).because(reason).path(path))
}

impl From<String> for RestoreError {
    fn from(why: String) -> Self {
        RestoreError::Failed(why)
    }
}

impl Folders {
    /// Starts watching the folders already added and
    /// scanning them for changes made while the Agent was stopped.
    /// Every Version it records is a Copy in `vault_store`, the Store that
    /// is this Device's Vault.
    pub fn start(
        home: &Path,
        catalog: Arc<Catalog>,
        vault: Arc<Mutex<Vault>>,
        vault_store: StoreId,
        device: DeviceId,
    ) -> Result<Folders, String> {
        let home = std::fs::canonicalize(home)
            .map_err(|e| format!("cannot resolve {}: {e}", home.display()))?;
        let index_path = Arc::new(home.join("folders.sqlite"));
        let index = open_index(&index_path)?;
        let (tx, rx) = mpsc::channel();
        let problems = Arc::new(Mutex::new(BTreeMap::new()));
        let skipped = Skipped::default();
        let added = Added::default();
        let source = Source {
            home,
            catalog,
            vault,
            vault_store,
            device,
            added: added.clone(),
            index,
            events: tx.clone(),
            watcher: None,
            folders: Vec::new(),
            folder_volumes: HashMap::new(),
            watched: BTreeSet::new(),
            problems: problems.clone(),
            skipped: skipped.clone(),
            missing: BTreeSet::new(),
            later: BTreeSet::new(),
            new_keys: HashMap::new(),
            deferred: HashMap::new(),
            retry: BTreeMap::new(),
            renamed: BTreeSet::new(),
            deleted: BTreeSet::new(),
            settling: BTreeMap::new(),
            released: BTreeSet::new(),
            after_a_gap: false,
            look_at_all: false,
            runtime: tokio::runtime::Handle::current(),
        };
        // Before the thread starts, so `added` lists every saved folder by
        // the time the Agent answers its first call.
        let mut source = source;
        for (folder, volume) in source.saved_folders()? {
            if let Some(volume) = volume {
                source.folder_volumes.insert(folder.clone(), volume);
            }
            lock(&source.added).insert(folder.clone(), 0);
            source.folders.push(folder);
        }
        // Only an Agent with folders to watch takes an inotify instance,
        // of which each user has few, or says it has none.
        if !source.folders.is_empty() {
            source.start_watching();
        }
        let thread = std::thread::Builder::new()
            .name("folders".into())
            .spawn(move || source.run(rx))
            .map_err(|e| format!("cannot start watching folders: {e}"))?;
        Ok(Folders {
            tx,
            index: index_path,
            problems,
            skipped,
            added,
            thread: Arc::new(thread),
        })
    }

    /// Watches `folder` (absolute, resolved, a directory). It is in
    /// `added` as soon as this is called; the returned future finishes once
    /// the Files in it are recorded, except files still being written,
    /// which are recorded once they stop. Adding a folder again scans it
    /// again.
    pub fn add(&self, folder: PathBuf) -> impl Future<Output = Result<(), String>> + Send + use<> {
        *lock(&self.added).entry(folder.clone()).or_default() += 1;
        let stopped = || "the folder watcher has stopped".to_string();
        let (reply, answer) = oneshot::channel();
        let sent = self.tx.send(Msg::Add(folder, reply));
        async move {
            sent.map_err(|_| stopped())?;
            answer.await.map_err(|_| stopped())?
        }
    }

    /// Stops watching `folder`, as it was added; refused if it was not. See
    /// the module docs.
    pub async fn remove(&self, folder: PathBuf) -> Result<Removed, RpcError> {
        let stopped = || {
            RpcError::new(RpcError::INTERNAL, "the folder watcher has stopped")
                .because(Reason::WatcherStopped)
        };
        let (reply, answer) = oneshot::channel();
        (self.tx.send(Msg::Remove(folder, reply))).map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }

    /// Brings back the Version of the File at `path` (absolute) that `pick`
    /// names, if what `only` says holds. See the module docs.
    pub async fn restore(
        &self,
        path: PathBuf,
        pick: Pick,
        only: Only,
    ) -> Result<Restored, RestoreError> {
        let stopped = || {
            RestoreError::Refused(
                RpcError::new(RpcError::INTERNAL, "the folder watcher has stopped")
                    .because(Reason::WatcherStopped),
            )
        };
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Msg::Restore {
                path,
                pick,
                only,
                reply,
            })
            .map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }

    /// The File this Device last saw at `path` (absolute, resolved), if
    /// any, wherever the Catalog has it since. Read from `folders.sqlite`
    /// on its own connection, so it never waits for the watcher's thread.
    pub fn held_at(&self, path: &Path) -> Result<Option<FileId>, String> {
        let fail = |e: rusqlite::Error| format!("cannot read folders.sqlite: {e}");
        let index = Connection::open_with_flags(
            self.index.as_path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(fail)?;
        index.busy_timeout(Duration::from_secs(5)).map_err(fail)?;
        seen_at(&index, path)
    }

    /// Where this Device last saw `file`, if anywhere, read as `held_at` is.
    pub fn path_of(&self, file: FileId) -> Result<Option<PathBuf>, String> {
        let fail = |e: rusqlite::Error| format!("cannot read folders.sqlite: {e}");
        let index = Connection::open_with_flags(
            self.index.as_path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(fail)?;
        index.busy_timeout(Duration::from_secs(5)).map_err(fail)?;
        let path: Option<Option<Vec<u8>>> = index
            .query_row(
                "SELECT path FROM seen WHERE file = ?1",
                [file.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(fail)?;
        Ok((path.flatten()).map(|p| PathBuf::from(OsStr::from_bytes(&p))))
    }

    /// The Files at home on this Device: each a folder it watches ever
    /// held, even one moved or gone since, so a File between two paths, as
    /// while it is moved or looked at again, is never left out. Read from
    /// `folders.sqlite` on its own connection, as `held_at` is.
    pub fn at_home(&self) -> Result<HashSet<FileId>, String> {
        let fail = |e: rusqlite::Error| format!("cannot read folders.sqlite: {e}");
        let index = Connection::open_with_flags(
            self.index.as_path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(fail)?;
        index.busy_timeout(Duration::from_secs(5)).map_err(fail)?;
        let mut stmt = (index.prepare("SELECT file FROM seen")).map_err(fail)?;
        let files = (stmt.query_map([], |r| r.get::<_, [u8; 16]>(0)))
            .map_err(fail)?
            .map(|file| file.map(FileId))
            .collect::<rusqlite::Result<_>>();
        files.map_err(fail)
    }

    /// Stops the thread, once it is done with what it is doing.
    pub fn stop(&self) {
        let _ = self.tx.send(Msg::Stop);
    }

    /// Every folder added to be watched, whether it is there or not, by path.
    pub fn added(&self) -> Vec<PathBuf> {
        lock(&self.added).keys().cloned().collect()
    }

    /// Whether `folder`, one of `added`, is missing, as `problems` says.
    pub fn is_missing(&self, folder: &Path) -> bool {
        lock(&self.problems).contains_key(&(folder.to_owned(), Problem::Missing))
    }

    /// How much is skipped (see the module docs), in `folder` or in every
    /// watched folder.
    pub fn skipped_count(&self, folder: Option<&Path>) -> u64 {
        let skipped = lock(&self.skipped);
        match folder {
            None => skipped.len() as u64,
            Some(folder) => (skipped.keys())
                .filter(|path| path.starts_with(folder))
                .count() as u64,
        }
    }

    /// The first `most` skipped after the path `after`, by path, in
    /// `folder` or in every watched folder.
    pub fn skipped(
        &self,
        folder: Option<&Path>,
        after: Option<PathBuf>,
        most: usize,
    ) -> Vec<SkippedEntry> {
        let after = after.map_or(Bound::Unbounded, Bound::Excluded);
        (lock(&self.skipped).range((after, Bound::Unbounded)))
            .filter(|(path, _)| folder.is_none_or(|folder| path.starts_with(folder)))
            .take(most)
            .map(|(path, kind)| SkippedEntry {
                path: path.clone(),
                kind: *kind,
            })
            .collect()
    }

    /// What is not being watched or recorded, and why.
    pub fn problems(&self) -> Vec<fridrive_protocol::Problem> {
        let said = |kind, path: &Path, what: &str| fridrive_protocol::Problem {
            kind,
            path: (!path.as_os_str().is_empty()).then(|| path.to_owned()),
            device: None,
            what: what.to_owned(),
        };
        let mut problems: Vec<_> = (lock(&self.problems).iter())
            .map(|((path, problem), what)| {
                let kind = match problem {
                    Problem::Missing => ProblemKind::FolderMissing,
                    Problem::Watch => ProblemKind::CannotWatch,
                    Problem::List => ProblemKind::CannotList,
                    Problem::Record => ProblemKind::CannotRecord,
                    Problem::KeepsChanging => ProblemKind::KeepsChanging,
                };
                said(kind, path, what)
            })
            .collect();
        if self.thread.is_finished() {
            let stopped = "the folder watcher has stopped";
            problems.insert(0, said(ProblemKind::WatcherStopped, Path::new(""), stopped));
        }
        problems
    }
}

/// A new watcher. Tests cannot take every inotify instance without
/// breaking other programs, so while the file `FRIDRIVE_TEST_NO_WATCHER_FILE`
/// names exists, there is none (debug builds only).
fn new_watcher(
    handler: impl notify::EventHandler,
    config: Config,
) -> notify::Result<RecommendedWatcher> {
    #[cfg(debug_assertions)]
    if std::env::var_os("FRIDRIVE_TEST_NO_WATCHER_FILE").is_some_and(|f| Path::new(&f).exists()) {
        return Err(notify::Error::generic(
            "no watcher for a test, as when every inotify instance is taken",
        ));
    }
    RecommendedWatcher::new(handler, config)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn open_index(path: &Path) -> Result<Connection, String> {
    let index = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    index
        .execute_batch(
            "-- What a look notes is not synced at each commit, as the
             -- Catalog is: in WAL it is never torn, only its last notes
             -- may be lost to a power cut. A File noted before is then
             -- found again by its older note; one whose first note was lost
             -- by the path the Catalog has it at, if this Device was the
             -- last to change it (`held_unnoted`). One moved or deleted
             -- before the next look is not found: at its new path it is a
             -- new File, and the old one stays listed at the old path. A
             -- checkpoint syncs fully, even on macOS (#220). A folder
             -- added is synced before it is answered (`add`).
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA fullfsync = ON;
             PRAGMA checkpoint_fullfsync = ON;
             -- volume: the id of the volume the folder was on when added.
             CREATE TABLE IF NOT EXISTS folders (path BLOB PRIMARY KEY, volume BLOB);
             -- What each File looked like on disk when last looked at.
             -- dev and ino are cleared once its path is seen gone; volume,
             -- the id of the volume it was on (NULL when unknown), is kept.
             CREATE TABLE IF NOT EXISTS seen (
                 file        BLOB PRIMARY KEY,
                 path        BLOB UNIQUE,
                 dev         INTEGER,
                 ino         INTEGER,
                 size        INTEGER NOT NULL,
                 modified_ms INTEGER NOT NULL,
                 changed_ns  INTEGER NOT NULL,
                 volume      BLOB,
                 -- 1 when it was last where nothing is recorded, as in a
                 -- skipped folder, else NULL: that it is gone from its path
                 -- does not say it was deleted, and its dev and ino are kept.
                 unrecorded  INTEGER,
                 -- 1 once it was deleted from here, else NULL. That its dev
                 -- and ino are cleared does not say so: its disk may be out.
                 -- 0 when they were by a FriDrive from before this, which did
                 -- not note why (`Source::seen` tells).
                 deleted     INTEGER,
                 -- The Version it held, by its id, or NULL when a FriDrive
                 -- from before this noted it, or its file was deleted.
                 version     BLOB,
                 UNIQUE (dev, ino)
             );",
        )
        .and_then(|()| add_column(&index, "folders", "volume", "BLOB", ""))
        .and_then(|()| add_column(&index, "seen", "volume", "BLOB", ""))
        .and_then(|()| add_column(&index, "seen", "unrecorded", "INTEGER", ""))
        .and_then(|()| {
            let gone = "UPDATE seen SET deleted = 0 WHERE dev IS NULL;";
            add_column(&index, "seen", "deleted", "INTEGER", gone)
        })
        .and_then(|()| add_column(&index, "seen", "version", "BLOB", ""))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(index)
}

/// Adds a column to a table made before it existed, leaving its rows as they
/// are but for what `then` does in the same transaction. Rows from before it
/// hold NULL.
fn add_column(
    index: &Connection,
    table: &str,
    column: &str,
    kind: &str,
    then: &str,
) -> rusqlite::Result<()> {
    let has: bool = index.query_row(
        &format!("SELECT count(*) > 0 FROM pragma_table_info('{table}') WHERE name = ?1"),
        [column],
        |r| r.get(0),
    )?;
    if !has {
        index.execute_batch(&format!(
            "BEGIN; ALTER TABLE {table} ADD COLUMN {column} {kind}; {then} COMMIT;"
        ))?;
    }
    Ok(())
}

/// The id of the volume (mounted file system) `path` is on, if it has a
/// stable one: on Linux the file system id, which ext4, btrfs, xfs and
/// tmpfs derive from the volume's UUID (unknown when it is zero or made
/// from the device number, as on FAT, exFAT and some network file systems);
/// on macOS the volume UUID.
#[cfg(target_os = "linux")]
fn volume_of(path: &Path) -> Option<Vec<u8>> {
    use std::ffi::CString;
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statfs is plain data; zero is a valid value of it.
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid NUL-terminated path and a buffer of the right type.
    if unsafe { libc::statfs(c.as_ptr(), &mut fs) } != 0 {
        return None;
    }
    // SAFETY: fsid_t is two C ints; its fields are private in libc.
    let [low, high]: [u32; 2] = unsafe { std::mem::transmute(fs.f_fsid) };
    let id = u64::from(low) | (u64::from(high) << 32);
    let dev = std::fs::metadata(path).ok()?.dev();
    if id == 0 || id == dev {
        return None;
    }
    let mut volume = id.to_le_bytes().to_vec();
    volume.extend_from_slice(&(fs.f_type as i64).to_le_bytes());
    Some(volume)
}

#[cfg(target_os = "macos")]
fn volume_of(path: &Path) -> Option<Vec<u8>> {
    use std::ffi::{CStr, CString};
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statfs is plain data; zero is a valid value of it.
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid NUL-terminated path and a buffer of the right type.
    if unsafe { libc::statfs(c.as_ptr(), &mut fs) } != 0 {
        return None;
    }
    // Volume attributes are read at the volume's root.
    // SAFETY: statfs fills f_mntonname with a NUL-terminated path.
    let root = unsafe { CStr::from_ptr(fs.f_mntonname.as_ptr()) };
    let mut wanted = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    #[repr(C, packed(4))]
    struct Answer {
        length: u32,
        uuid: [u8; 16],
    }
    let mut answer = Answer {
        length: 0,
        uuid: [0; 16],
    };
    // SAFETY: valid path, attribute list and buffer, with its true size.
    let done = unsafe {
        libc::getattrlist(
            root.as_ptr(),
            (&raw mut wanted).cast(),
            (&raw mut answer).cast(),
            std::mem::size_of::<Answer>(),
            0,
        )
    };
    let uuid = answer.uuid;
    (done == 0 && uuid != [0; 16]).then(|| uuid.to_vec())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn volume_of(_path: &Path) -> Option<Vec<u8>> {
    None
}

/// The volume id of the file at `path`, or `noted` when the file that looks
/// like `stat` is not there any more: the id asked for is then not its own.
/// That is seen after asking, so a disk changed meanwhile is never mistaken
/// for another, though it may get the same device number.
fn volume_with(path: &Path, stat: Stat, noted: Option<Volume>) -> Option<Volume> {
    let volume = volume_of(path);
    match std::fs::symlink_metadata(path) {
        Ok(meta) if Stat::of(&meta) == stat => volume,
        _ => noted,
    }
}

/// The volume id of the nearest of `path` and the folders above it that
/// is there.
fn volume_of_nearest(path: &Path) -> Option<Vec<u8>> {
    path.ancestors()
        .find(|p| std::fs::metadata(p).is_ok())
        .and_then(volume_of)
}

/// Whether `path` is a temporary file a restore left behind.
fn restore_leftover(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|n| n.starts_with('.') && n.ends_with(RESTORE_SUFFIX))
}

const RESTORE_SUFFIX: &str = ".fridrive-restore.tmp";

/// How `fri get` names the file it fills beside where it writes (see
/// `get`): never recorded, and removed once `GET_STALE` old, so only one
/// an Agent stopped midway left behind goes.
pub(crate) const GET_SUFFIX: &str = ".fridrive-get.tmp";
const GET_STALE: Duration = Duration::from_secs(60 * 60);

/// Whether `path` is named as a file a `get` fills or left behind:
/// `.<name>.<16 hex digits>.fridrive-get.tmp`.
fn get_leftover(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let Some(rest) = name
        .strip_prefix('.')
        .and_then(|n| n.strip_suffix(GET_SUFFIX))
    else {
        return false;
    };
    let Some((name, random)) = rest.rsplit_once('.') else {
        return false;
    };
    !name.is_empty()
        && random.len() == 16
        && random
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A volume id; see `volume_of`.
type Volume = Vec<u8>;

/// What the file system says about a file, enough to tell whether it
/// changed or moved without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stat {
    dev: u64,
    ino: u64,
    size: u64,
    modified_ms: u64,
    /// The ctime, which every write and rename moves on and nothing can set
    /// back, unlike the modified time (`cp -p`, `touch -r`).
    changed_ns: i64,
}

impl Stat {
    fn of(meta: &Metadata) -> Stat {
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        Stat {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            modified_ms,
            changed_ns: meta.ctime().saturating_mul(1_000_000_000) + meta.ctime_nsec(),
        }
    }
}

/// The newest of `versions` with the size and modified time of the file
/// `meta` is of, which it most likely holds.
pub fn looks_like<'a>(
    meta: &Metadata,
    versions: &'a [fridrive_catalog::Version],
) -> Option<&'a fridrive_catalog::Version> {
    let stat = Stat::of(meta);
    (versions.iter().rev()).find(|v| (v.size, v.modified_ms) == (stat.size, stat.modified_ms))
}

/// Whether the file changed within `QUIET` of now, so is likely still being
/// written. The ctime is the kernel's clock, never set from outside.
fn being_written(stat: Stat) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64);
    (0..QUIET.as_nanos() as i64).contains(&(now - stat.changed_ns))
}

/// Between which two every path in `seen` below `folder` is, those that start
/// with `<folder>/`, for the index on `path` to find.
fn below(folder: &Path) -> [Vec<u8>; 2] {
    let folder = folder.as_os_str().as_bytes();
    let folder = folder.strip_suffix(b"/").unwrap_or(folder); // `/` itself
    [[folder, b"/"].concat(), [folder, b"0"].concat()]
}

/// How long until nothing at or below `folder` changed for `SETTLED`, by the
/// first change found that is newer; `None` when there is none.
fn unsettled(folder: &Path) -> Option<Duration> {
    let mut paths = vec![folder.to_owned()];
    while let Some(path) = paths.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let changed = Duration::from_nanos(Stat::of(&meta).changed_ns.max(0) as u64);
        // Asked for each, as they change meanwhile. One in the future, by
        // another clock, says nothing.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        if let Some(age) = now.ok().and_then(|now| now.checked_sub(changed))
            && age < SETTLED
        {
            return Some(SETTLED - age);
        }
        if meta.is_dir() {
            let entries = std::fs::read_dir(&path).into_iter().flatten().flatten();
            paths.extend(entries.map(|entry| entry.path()));
        }
    }
    None
}

/// Whether the file `meta` is of was made after `changed_ns`, when another
/// with its inode was last seen, so it only reuses that inode. Unknown, as on
/// a file system that keeps no such time, is no.
fn made_after(meta: &Metadata, changed_ns: i64) -> bool {
    (meta.created().ok())
        .and_then(|made| made.duration_since(UNIX_EPOCH).ok())
        .is_some_and(|made| changed_ns >= 0 && made.as_nanos() as i64 > changed_ns)
}

/// A regular file found by a look.
struct Found {
    path: PathBuf,
    stat: Stat,
    /// Whether the watcher reported it, or a folder it is in, renamed.
    renamed: bool,
}

/// Whether a look settled a file, or left it to look at again.
enum Settled {
    Yes,
    Later,
}

/// Which names folders hold, read once per folder. A lookup of `foo.txt`
/// on a case-insensitive volume (most Macs) finds `Foo.txt`; the folder's
/// listing tells them apart.
#[derive(Default)]
struct Names(HashMap<PathBuf, HashSet<OsString>>);

impl Names {
    /// Whether `path` exists under exactly this name.
    fn has(&mut self, path: &Path) -> bool {
        if std::fs::symlink_metadata(path).is_err() {
            return false;
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return true;
        };
        self.0
            .entry(parent.to_owned())
            .or_insert_with(|| {
                std::fs::read_dir(parent)
                    .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
                    .unwrap_or_default()
            })
            .contains(name)
    }
}

/// A File as it was last seen, from `folders.sqlite`.
struct Seen {
    file: FileId,
    path: Option<PathBuf>,
    size: u64,
    modified_ms: u64,
    changed_ns: i64,
    /// False once its path was seen gone and no look found it elsewhere.
    present: bool,
    /// The id of the volume it was last seen on, if known.
    volume: Option<Vec<u8>>,
    /// Whether it was last where nothing is recorded.
    unrecorded: bool,
    /// Whether it was deleted from here, and not put back here since.
    deleted: bool,
    /// Whether that is only likely (0 in `folders.sqlite`).
    unsure: bool,
    /// The Version it held, if known.
    version: Option<VersionId>,
}

impl Seen {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Seen> {
        let file: Vec<u8> = r.get(0)?;
        Ok(Seen {
            file: FileId(file.try_into().unwrap_or([0; 16])),
            path: r
                .get::<_, Option<Vec<u8>>>(1)?
                .map(|b| PathBuf::from(OsStr::from_bytes(&b))),
            size: r.get::<_, i64>(2)? as u64,
            modified_ms: r.get::<_, i64>(3)? as u64,
            changed_ns: r.get(4)?,
            present: r.get(5)?,
            volume: r.get(6)?,
            unrecorded: r.get(7)?,
            deleted: r.get::<_, Option<bool>>(8)?.is_some(),
            unsure: r.get::<_, Option<bool>>(8)? == Some(false),
            version: r.get::<_, Option<[u8; 16]>>(9)?.map(VersionId),
        })
    }

    fn same_size_and_time(&self, stat: Stat) -> bool {
        (self.size, self.modified_ms) == (stat.size, stat.modified_ms)
    }
}

const SEEN_COLUMNS: &str = "file, path, size, modified_ms, changed_ns, dev IS NOT NULL, volume, \
     unrecorded IS NOT NULL, deleted, version";

/// A folder given time to settle.
struct Settling {
    /// The folder that must settle: itself, or the Python environment it is
    /// one of the `PYVENV_FOLDERS` of.
    whole: PathBuf,
    /// Its device and inode, by which it is found again once renamed.
    inode: (u64, u64),
    /// When to ask next whether it has settled.
    next: Instant,
    /// When to wait no longer.
    end: Instant,
}

struct Source {
    /// Resolved, so it compares with the paths the watcher reports.
    home: PathBuf,
    catalog: Arc<Catalog>,
    /// Shared with the Mover, which gives its packs to Stores.
    vault: Arc<Mutex<Vault>>,
    /// The Store that is this Device's Vault.
    vault_store: StoreId,
    /// This Device.
    device: DeviceId,
    index: Connection,
    /// Where the watcher sends what it sees.
    events: Sender<Msg>,
    /// None while the system gives no watcher, as when every inotify
    /// instance this user may have is taken; asked for again every `RETRY`.
    watcher: Option<RecommendedWatcher>,
    folders: Vec<PathBuf>,
    /// `folders`, shared with `Folders::added`.
    added: Added,
    /// The volume id kept for each watched folder, where one is known.
    folder_volumes: HashMap<PathBuf, Vec<u8>>,
    /// With `FOLDER_BY_FOLDER`, every folder being watched.
    watched: BTreeSet<PathBuf>,
    problems: Problems,
    /// What the watched folders hold that is not recorded.
    skipped: Skipped,
    /// Added folders that are gone.
    missing: BTreeSet<PathBuf>,
    /// Files still being written, to look at again once they stop.
    later: BTreeSet<PathBuf>,
    /// Keys of new files whose read went stale, for their next try.
    new_keys: HashMap<PathBuf, FileKey>,
    /// Files being written: since when they were put off, and for how long
    /// at most before they are read anyway.
    deferred: HashMap<PathBuf, (Instant, Duration)>,
    /// Paths to look at again after a failure: when, and the wait so far.
    retry: BTreeMap<PathBuf, (Instant, Duration)>,
    /// Paths in the current burst that the watcher reported renamed.
    renamed: BTreeSet<PathBuf>,
    /// Paths in the current burst that the watcher reported deleted.
    deleted: BTreeSet<PathBuf>,
    /// Folders given time to settle (see the module docs).
    settling: BTreeMap<PathBuf, Settling>,
    /// Those waited for long enough, until they are looked at.
    released: BTreeSet<PathBuf>,
    /// Whether the changes being looked at may have happened unwatched:
    /// while the Agent was stopped, or when the watcher lost events.
    after_a_gap: bool,
    /// Whether every watched folder is looked at next, as the one stream that
    /// watches them all was made anew (`unwatch`).
    look_at_all: bool,
    runtime: tokio::runtime::Handle,
}

impl Source {
    /// Asks the system for a watcher, unless there is one. Without one the
    /// Agent still runs, shows why in `fri status` and asks again every
    /// `RETRY`; whether it now has one.
    fn start_watching(&mut self) -> bool {
        if self.watcher.is_some() {
            return true;
        }
        let events = self.events.clone();
        let handler = move |event: notify::Result<Event>| {
            let msg = match event {
                Ok(event) if event.need_rescan() => Msg::Rescan,
                Ok(event) => Msg::Changed {
                    renamed: matches!(event.kind, EventKind::Modify(ModifyKind::Name(_))),
                    created: matches!(event.kind, EventKind::Create(_)),
                    deleted: matches!(event.kind, EventKind::Remove(_)),
                    paths: event.paths,
                },
                Err(e) => {
                    eprintln!("fridrive-agent: watching failed: {e}");
                    Msg::Rescan
                }
            };
            let _ = events.send(msg);
        };
        // Opening a file is not a change, and the Agent's own reads would
        // otherwise report themselves; finishing a write is.
        let config =
            Config::default().with_event_kinds(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE);
        // Under no path: removing or missing a folder never clears it.
        let key = (PathBuf::new(), Problem::Watch);
        match new_watcher(handler, config) {
            Ok(watcher) => {
                self.watcher = Some(watcher);
                lock(&self.problems).remove(&key);
                true
            }
            Err(e) => {
                let why = format!("cannot watch folders, trying again: {e}");
                if lock(&self.problems).insert(key, why.clone()).is_none() {
                    eprintln!("fridrive-agent: {why}");
                }
                false
            }
        }
    }

    fn run(mut self, rx: Receiver<Msg>) {
        self.look_at_folders(self.folders.clone());

        let mut changed = BTreeSet::new();
        let mut since = Instant::now();
        loop {
            if std::mem::take(&mut self.look_at_all) {
                self.look_at_changes(&mut changed);
                self.look_at_folders(self.folders.clone());
            }
            self.look_at_settled();
            if !self.later.is_empty() {
                if changed.is_empty() {
                    since = Instant::now();
                }
                changed.append(&mut self.later);
            }
            let msg = if !changed.is_empty() {
                rx.recv_timeout(QUIET)
            } else if let Some(wait) = self.next_retry() {
                rx.recv_timeout(wait)
            } else {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match msg {
                Ok(Msg::Changed {
                    mut paths,
                    renamed,
                    created,
                    deleted,
                }) => {
                    // What a mark is about is looked at again when it may
                    // have come or gone.
                    let marked: Vec<PathBuf> = (paths.iter())
                        .filter_map(|p| Some((p.file_name()?, p.parent()?)))
                        .flat_map(|(name, dir)| match name {
                            name if name == CACHEDIR_TAG => vec![dir.to_owned()],
                            name if name == PYVENV_CFG => {
                                PYVENV_FOLDERS.iter().map(|f| dir.join(f)).collect()
                            }
                            _ => Vec::new(),
                        })
                        .filter(|dir| {
                            !self.folders.contains(dir) && std::fs::symlink_metadata(dir).is_ok()
                        })
                        .collect();
                    // Excluded paths, such as a build writing into
                    // `target`, never start or prolong a burst.
                    paths.retain(|p| {
                        let there = std::fs::symlink_metadata(p).ok();
                        match self.excluded(p, there.map(|m| m.file_type())) {
                            None => true,
                            Some(excluded) => {
                                self.skip(excluded);
                                false
                            }
                        }
                    });
                    if paths.is_empty() && marked.is_empty() {
                        // Nor do they keep what changed elsewhere waiting.
                        if !changed.is_empty() && since.elapsed() >= MOST_DELAY {
                            self.look_at_changes(&mut changed);
                        }
                        continue;
                    }
                    if changed.is_empty() {
                        since = Instant::now();
                    }
                    if renamed {
                        self.renamed.extend(paths.iter().cloned());
                    }
                    if deleted {
                        self.deleted.extend(paths.iter().cloned());
                    }
                    if renamed {
                        for path in &paths {
                            self.settle_renamed(path);
                        }
                    }
                    if created {
                        let longest =
                            crate::mover::ms_from_env("FRIDRIVE_SETTLE_MS", LONGEST_SETTLE);
                        for path in paths.iter().filter(|p| p.is_dir()) {
                            if !self.released.contains(path) && !self.holds_files(path) {
                                self.settle(path, path, longest);
                            }
                        }
                    }
                    paths.extend(marked);
                    changed.extend(paths);
                    if since.elapsed() >= MOST_DELAY {
                        self.look_at_changes(&mut changed);
                    }
                }
                Ok(Msg::Rescan) => {
                    self.look_at_changes(&mut changed);
                    self.look_at_folders(self.folders.clone());
                }
                Ok(Msg::Add(folder, reply)) => {
                    self.look_at_changes(&mut changed);
                    let added = self.add(folder.clone());
                    if let Some(waiting) = lock(&self.added).get_mut(&folder) {
                        *waiting -= 1;
                    }
                    self.trim_added(&folder);
                    let _ = reply.send(added);
                }
                Ok(Msg::Remove(folder, reply)) => {
                    // What is known to have changed, here and elsewhere, is
                    // looked at first; a file in it still being written is not
                    // waited for.
                    self.look_at_changes(&mut changed);
                    let _ = reply.send(self.remove(&folder));
                }
                Ok(Msg::Restore {
                    path,
                    pick,
                    only,
                    reply,
                }) => {
                    self.look_at_changes(&mut changed);
                    let _ = reply.send(self.restore(path, pick, only));
                }
                Ok(Msg::Stop) => return,
                Err(RecvTimeoutError::Timeout) if changed.is_empty() => {
                    // Watched at last: anything may have changed unwatched.
                    if self.watcher.is_none() && !self.folders.is_empty() && self.start_watching() {
                        self.look_at_folders(self.folders.clone());
                    }
                    if !self.missing.is_empty() {
                        self.look_at_folders(self.missing.iter().cloned().collect());
                    }
                    let now = Instant::now();
                    let mut due: BTreeSet<PathBuf> = self
                        .retry
                        .iter()
                        .filter(|(_, (at, _))| *at <= now)
                        .map(|(p, _)| p.clone())
                        .collect();
                    if !due.is_empty() {
                        // Kept until the look settles or fails them again.
                        for p in &due {
                            if let Some((at, _)) = self.retry.get_mut(p) {
                                *at = now + LONGEST_BACKOFF;
                            }
                        }
                        self.look_at_changes(&mut due);
                    }
                }
                Err(RecvTimeoutError::Timeout) => self.look_at_changes(&mut changed),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn add(&mut self, folder: PathBuf) -> Result<(), String> {
        // Adding a folder again accepts the volume it is on now.
        let volume = volume_of(&folder);
        let remember = |e| format!("cannot remember {}: {e}", folder.display());
        self.synced(|index| {
            index
                .execute(
                    "INSERT INTO folders (path, volume) VALUES (?1, ?2)
                     ON CONFLICT (path) DO UPDATE SET volume = excluded.volume",
                    params![folder.as_os_str().as_bytes(), volume],
                )
                .map(drop)
                .map_err(remember)
        })?;
        match volume {
            Some(volume) => self.folder_volumes.insert(folder.clone(), volume),
            None => self.folder_volumes.remove(&folder),
        };
        if !self.folders.contains(&folder) {
            self.folders.push(folder.clone());
        }
        // Watched at last: anything may have changed unwatched.
        let first = self.watcher.is_none() && self.start_watching();
        match first {
            true => self.look_at_folders(self.folders.clone()),
            false => self.look_at_folders(vec![folder.clone()]),
        }
        // Files written moments ago are recorded too, unless they keep
        // changing; those are recorded once they stop.
        let deadline = Instant::now() + MOST_DELAY;
        loop {
            self.look_at_settled();
            let mut pending: BTreeSet<PathBuf> = self
                .later
                .range(folder.clone()..)
                .take_while(|p| p.starts_with(&folder))
                .cloned()
                .collect();
            let settling = (self.settling.keys()).any(|p| p.starts_with(&folder));
            if (pending.is_empty() && !settling && !self.is_settling(&folder))
                || Instant::now() >= deadline
            {
                break;
            }
            self.later.retain(|p| !pending.contains(p));
            std::thread::sleep(QUIET);
            self.look_at_changes(&mut pending);
        }
        let problems = lock(&self.problems);
        let mut below = problems.iter().filter(|((p, _), _)| p.starts_with(&folder));
        match below.next() {
            None => Ok(()),
            Some((_, first)) => Err(format!(
                "its Files are recorded, except for {} problem(s): {first}",
                1 + below.count()
            )),
        }
    }

    /// `write`, synced before the call it is for is answered, unlike what a
    /// look notes.
    fn synced(&self, write: impl FnOnce(&Connection) -> Result<(), String>) -> Result<(), String> {
        let sync = |how: &str| {
            let pragma = format!("PRAGMA synchronous = {how}");
            (self.index.execute_batch(&pragma))
                .map_err(|e| format!("cannot update folders.sqlite: {e}"))
        };
        let written = sync("FULL").and_then(|()| write(&self.index));
        // Left as it is, every write is synced, which only takes longer.
        if let Err(e) = sync("NORMAL") {
            eprintln!("fridrive-agent: {e}");
        }
        written
    }

    /// Takes `folder` out of `added` once it is not watched, unless an add of
    /// it still waits.
    fn trim_added(&self, folder: &Path) {
        let mut added = lock(&self.added);
        if !self.folders.iter().any(|f| f == folder) && added.get(folder) == Some(&0) {
            added.remove(folder);
        }
    }

    /// See `Folders::remove`.
    fn remove(&mut self, folder: &Path) -> Result<Removed, RpcError> {
        let Some(at) = self.folders.iter().position(|f| f == folder) else {
            let why = format!("{} is not a watched folder", folder.display());
            return Err(RpcError::new(RpcError::NOT_FOUND, why)
                .because(Reason::NoSuchFolder)
                .path(folder));
        };
        let present = self.present(folder);
        let looked_at = present && !self.missing.contains(folder);
        let folder = self.folders.remove(at);
        // What the watched folder it is in, if any, makes of it from now on.
        let above = self.watched_above(&folder).cloned();
        let above_missing = above.as_ref().is_some_and(|above| !self.present(above));
        let excluded = match std::fs::symlink_metadata(&folder) {
            // What is there may be another disk's.
            _ if above_missing => None,
            Ok(meta) => self.excluded(&folder, Some(meta.file_type())),
            // Skipped by its name, once it is back.
            Err(_) => self.excluded_above(&folder).or_else(|| {
                let why = SkippedKind::CacheFolder;
                cache_folder(&folder).then(|| Excluded::Skipped(folder.clone(), why))
            }),
        };
        let goes_on = above.is_some() && !above_missing && excluded.is_none();
        let inner: Vec<PathBuf> = (self.folders.iter())
            .filter(|f| f.starts_with(&folder))
            .cloned()
            .collect();
        let in_inner = |path: &Path| inner.iter().any(|f| path.starts_with(f));

        // In one write, so that no crash leaves a File that is not watched
        // and could be taken for deleted.
        let noted = self.synced(|index| {
            let fail = |e: rusqlite::Error| format!("cannot update folders.sqlite: {e}");
            let tx = index.unchecked_transaction().map_err(fail)?;
            tx.execute(
                "DELETE FROM folders WHERE path = ?1",
                [folder.as_os_str().as_bytes()],
            )
            .map_err(fail)?;
            if !goes_on || !looked_at {
                self.mark_unrecorded_below(&folder, in_inner)?;
                // A file may have taken the place of the folder.
                tx.execute(
                    "UPDATE seen SET unrecorded = 1 WHERE path = ?1",
                    [folder.as_os_str().as_bytes()],
                )
                .map_err(fail)?;
            }
            tx.commit().map_err(fail)
        });
        if let Err(why) = noted {
            self.folders.push(folder);
            return Err(RpcError::new(RpcError::INTERNAL, why).because(Reason::Internal));
        }

        self.folder_volumes.remove(&folder);
        self.missing.remove(&folder);
        self.trim_added(&folder);
        let over = |path: &Path| !goes_on && path.starts_with(&folder) && !in_inner(path);
        let unwatched: Vec<PathBuf> = (self.watched.iter())
            .filter(|dir| match FOLDER_BY_FOLDER {
                true => over(dir),
                false => **dir == folder,
            })
            .cloned()
            .collect();
        for dir in unwatched {
            self.unwatch(&dir);
        }
        lock(&self.problems).retain(|(path, kind), _| {
            // One said of it as a watched folder.
            let its_own = *path == folder
                && (*kind == Problem::Missing || (*kind == Problem::Watch && !FOLDER_BY_FOLDER));
            !its_own && !over(path)
        });
        lock(&self.skipped).retain(|path, _| !over(path));
        self.later.retain(|path| !over(path));
        self.released.retain(|path| !over(path));
        self.settling.retain(|path, _| !over(path));
        self.new_keys.retain(|path, _| !over(path));
        self.deferred.retain(|path, _| !over(path));
        self.retry.retain(|path, _| !over(path));
        let within = match excluded {
            None => above,
            Some(excluded) => {
                self.skip(excluded);
                None
            }
        };
        if goes_on && !looked_at {
            self.later.insert(folder);
        }
        // With nothing to watch, no watcher is needed, nor missed.
        if self.folders.is_empty() {
            self.watcher = None;
            self.watched.clear();
            lock(&self.problems).remove(&(PathBuf::new(), Problem::Watch));
        }
        Ok(Removed {
            missing: !present,
            within_missing: within.is_some() && above_missing,
            within,
        })
    }

    fn saved_folders(&self) -> Result<Vec<(PathBuf, Option<Volume>)>, String> {
        let mut stmt = self
            .index
            .prepare("SELECT path, volume FROM folders ORDER BY path")
            .map_err(|e| e.to_string())?;
        stmt.query_map([], |r| {
            Ok((
                PathBuf::from(OsStr::from_bytes(&r.get::<_, Vec<u8>>(0)?)),
                r.get(1)?,
            ))
        })
        .and_then(|rows| rows.collect())
        .map_err(|e| format!("cannot read the watched folders: {e}"))
    }

    /// Whether a watched folder is there; see the module docs.
    fn present(&self, folder: &Path) -> bool {
        folder.is_dir()
            && self
                .folder_volumes
                .get(folder)
                .is_none_or(|kept| volume_of(folder).as_ref() == Some(kept))
    }

    /// Looks at whole watched folders, which may have changed unwatched.
    fn look_at_folders(&mut self, folders: Vec<PathBuf>) {
        self.after_a_gap = true;
        let mut files = Vec::new();
        let mut present = Vec::new();
        for folder in folders {
            if !self.present(&folder) {
                self.missing(&folder);
                continue;
            }
            self.missing.remove(&folder);
            lock(&self.problems).remove(&(folder.clone(), Problem::Missing));
            if !FOLDER_BY_FOLDER && !self.watched.contains(&folder) {
                self.watch(&folder, RecursiveMode::Recursive);
            }
            self.collect(&folder, false, &mut files);
            present.push(folder);
        }
        self.record_all(files);
        // Files deleted unwatched give up their inodes, which new files may
        // reuse; done last, so Files moved unwatched have claimed theirs.
        if let Err(e) = self.trash_gone_below(&present, |_| false).and_then(|()| {
            (present.iter()).try_for_each(|folder| self.forget_inodes_gone_below(folder))
        }) {
            eprintln!("fridrive-agent: {e}");
        }
        self.after_a_gap = false;
    }

    fn look_at_changes(&mut self, changed: &mut BTreeSet<PathBuf>) {
        let renamed = std::mem::take(&mut self.renamed);
        let deleted = std::mem::take(&mut self.deleted);
        let mut names = Names::default();
        let (here, gone): (Vec<_>, Vec<_>) = std::mem::take(changed)
            .into_iter()
            .partition(|p| names.has(p));
        for path in &gone {
            self.unwatch_below(path);
            self.new_keys.retain(|p, _| !p.starts_with(path));
            self.deferred.retain(|p, _| !p.starts_with(path));
            self.retry.retain(|p, _| !p.starts_with(path));
            for folder in self.folders.clone() {
                if folder.starts_with(path) {
                    self.missing(&folder);
                }
            }
        }
        let mut files = Vec::new();
        for path in &here {
            self.collect(path, renamed.contains(path), &mut files);
            self.released.remove(path);
        }
        self.record_all(files);
        // Done last, so a File moved away has already claimed its inode
        // and is not taken for deleted.
        // A folder deleted says nothing of a file moved out of it before.
        let seen_deleted = |path: &Path| {
            path.ancestors().any(|above| deleted.contains(above))
                && !path.ancestors().any(|above| renamed.contains(above))
        };
        if let Err(e) = (self.trash_gone_below(&gone, seen_deleted))
            .and_then(|()| (gone.iter()).try_for_each(|path| self.forget_inodes_below(path)))
        {
            eprintln!("fridrive-agent: {e}");
        }
    }

    /// Notes that an added folder is gone; it is looked for again every
    /// `RETRY`, since nothing watches the folder it was in.
    fn missing(&mut self, folder: &Path) {
        // Watched again when it is back, on what is then there.
        self.unwatch_below(folder);
        self.missing.insert(folder.to_owned());
        lock(&self.problems).insert(
            (folder.to_owned(), Problem::Missing),
            format!(
                "{0} is missing, or another disk is there; if it is the right one, \
                 add it again",
                folder.display()
            ),
        );
    }

    /// Notes a problem at `path`, and looks at it again later, waiting twice
    /// as long each time it fails again.
    fn failed(&mut self, path: &Path, kind: Problem, why: String) {
        eprintln!("fridrive-agent: {why}");
        lock(&self.problems).insert((path.to_owned(), kind), why);
        let wait = match self.retry.get(path) {
            Some((_, wait)) => (*wait * 2).min(LONGEST_BACKOFF),
            None => RETRY,
        };
        self.retry
            .insert(path.to_owned(), (Instant::now() + wait, wait));
    }

    /// Clears a problem at `path` once it is resolved.
    fn settled(&mut self, path: &Path, kind: Problem) {
        if lock(&self.problems)
            .remove(&(path.to_owned(), kind))
            .is_some()
        {
            self.retry.remove(path);
        }
    }

    /// How long until something must be looked at again.
    fn next_retry(&self) -> Option<Duration> {
        let due = self
            .retry
            .values()
            .map(|(at, _)| at.saturating_duration_since(Instant::now()))
            .min();
        let unwatched = self.watcher.is_none() && !self.folders.is_empty();
        let missing = (!self.missing.is_empty() || unwatched).then_some(RETRY);
        let settled = (self.settling.values())
            .map(|settling| (settling.next).saturating_duration_since(Instant::now()))
            .min();
        due.into_iter().chain(missing).chain(settled).min()
    }

    /// Gives `folder` time, until `whole` settled, for `longest` at most,
    /// unless it, or a folder it is in, already has it.
    fn settle(&mut self, folder: &Path, whole: &Path, longest: Duration) {
        if self.is_settling(folder) {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(folder) else {
            return;
        };
        let now = Instant::now();
        let settling = Settling {
            whole: whole.to_owned(),
            inode: (meta.dev(), meta.ino()),
            next: now + QUIET,
            end: now + longest,
        };
        self.settling.insert(folder.to_owned(), settling);
    }

    /// Goes on waiting for the folder now at `path` if it was given time to
    /// settle where it was before.
    fn settle_renamed(&mut self, path: &Path) {
        if self.settling.is_empty() || self.settling.contains_key(path) {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        let inode = (meta.dev(), meta.ino());
        let was = (self.settling.iter())
            .find(|(_, settling)| settling.inode == inode)
            .map(|(was, _)| was.clone());
        if let Some(mut settling) = was.and_then(|was| self.settling.remove(&was)) {
            settling.whole = path.to_owned();
            self.settling.insert(path.to_owned(), settling);
        }
    }

    /// Whether `path` is, or is in, a folder given time to settle. A folder
    /// watched on its own does not wait for one it is in.
    fn is_settling(&self, path: &Path) -> bool {
        !self.settling.is_empty()
            && (path.ancestors())
                .scan(false, |past_root, above| {
                    let within = !*past_root;
                    *past_root |= self.folders.iter().any(|f| f == above);
                    within.then_some(above)
                })
                .any(|above| self.settling.contains_key(above))
    }

    /// Has the folders that settled, or took too long to, looked at next. One
    /// that was skipped is so no longer, unless it is marked again.
    fn look_at_settled(&mut self) {
        let now = Instant::now();
        let due: Vec<PathBuf> = (self.settling.iter())
            .filter(|(_, settling)| settling.next <= now)
            .map(|(folder, _)| folder.clone())
            .collect();
        for folder in due {
            let settling = self.settling.get_mut(&folder).expect("just listed");
            let asked = Instant::now();
            if let Some(wait) = unsettled(&settling.whole).filter(|_| now < settling.end) {
                // Never more time spent asking than waiting.
                settling.next = Instant::now() + wait.max(asked.elapsed()).max(QUIET);
                continue;
            }
            self.settling.remove(&folder);
            if !cache_folder(&folder) {
                lock(&self.skipped).remove(&folder);
            }
            self.released.insert(folder.clone());
            self.later.insert(folder);
        }
    }

    /// Whether a File recorded below `folder` is still there: `folder` is not
    /// new then, though macOS may report it as created again.
    fn holds_files(&self, folder: &Path) -> bool {
        let there = || -> rusqlite::Result<bool> {
            let mut stmt = (self.index).prepare_cached(
                "SELECT path, dev, ino FROM seen
                 WHERE path > ?1 AND path < ?2 AND dev IS NOT NULL AND unrecorded IS NULL",
            )?;
            let mut rows = stmt.query(below(folder))?;
            while let Some(row) = rows.next()? {
                let path: Vec<u8> = row.get(0)?;
                let inode: (i64, i64) = (row.get(1)?, row.get(2)?);
                if std::fs::symlink_metadata(OsStr::from_bytes(&path))
                    .is_ok_and(|m| (m.dev() as i64, m.ino() as i64) == inode)
                {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        there().unwrap_or_else(|e| {
            eprintln!("fridrive-agent: cannot read folders.sqlite: {e}");
            false
        })
    }

    /// Whether a File was last seen with this inode at another path.
    fn carries_a_known_inode(&self, path: &Path, stat: Stat) -> bool {
        self.index
            .query_row(
                "SELECT path IS NOT ?3 FROM seen WHERE dev = ?1 AND ino = ?2",
                params![
                    stat.dev as i64,
                    stat.ino as i64,
                    path.as_os_str().as_bytes()
                ],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    /// Why nothing at `path`, a `kind` of file (`None`: gone), is recorded,
    /// if so, for where it is or for itself.
    fn excluded(&self, path: &Path, kind: Option<FileType>) -> Option<Excluded> {
        self.excluded_above(path)
            .or_else(|| self.excluded_itself(path, kind))
    }

    /// The watched folder `path` is in, or is: the innermost.
    fn watched_above(&self, path: &Path) -> Option<&PathBuf> {
        (self.folders.iter())
            .filter(|f| path.starts_with(f))
            .max_by_key(|f| f.as_os_str().len())
    }

    /// Whether `path` is outside every watched folder, inside FriDrive's
    /// own storage, or in a folder that is skipped.
    fn excluded_above(&self, path: &Path) -> Option<Excluded> {
        let Some(root) = self
            .watched_above(path)
            .filter(|_| !path.starts_with(&self.home))
        else {
            return Some(Excluded::Untold);
        };
        let mut above: Vec<&Path> = (path.ancestors().skip(1))
            .take_while(|dir| dir.starts_with(root) && dir != root)
            .collect();
        above.reverse();
        (above.into_iter())
            .find(|dir| cache_folder(dir) || self.noted_folder(dir))
            .map(|dir| Excluded::Skipped(dir.to_owned(), SkippedKind::CacheFolder))
    }

    /// `excluded`, for a path whose folder is not.
    fn excluded_itself(&self, path: &Path, kind: Option<FileType>) -> Option<Excluded> {
        if path == self.home {
            return Some(Excluded::Untold);
        }
        if self.folders.iter().any(|f| f == path) {
            return None;
        }
        let skipped = |why| Some(Excluded::Skipped(path.to_owned(), why));
        match kind {
            Some(kind) if kind.is_dir() => match cache_folder(path) || self.noted_folder(path) {
                true => skipped(SkippedKind::CacheFolder),
                false => None,
            },
            Some(kind) if !kind.is_file() && !kind.is_symlink() => Some(Excluded::Untold),
            _ if restore_leftover(path) || get_leftover(path) => Some(Excluded::Untold),
            _ if path.file_name() == Some(OsStr::new(".DS_Store")) => Some(Excluded::Untold),
            _ if path.file_name().is_some_and(excluded_file) => skipped(SkippedKind::TemporaryFile),
            Some(kind) if kind.is_symlink() => skipped(SkippedKind::Link),
            _ => None,
        }
    }

    /// Whether `dir` is noted as a folder that is skipped. It is so until it
    /// is gone or, its mark gone, has settled.
    fn noted_folder(&self, dir: &Path) -> bool {
        lock(&self.skipped).get(dir) == Some(&SkippedKind::CacheFolder)
    }

    /// Notes what is skipped, or forgets it if it is gone. What was noted
    /// or wrong in a folder now skipped itself is no longer told.
    fn skip(&mut self, excluded: Excluded) {
        let Excluded::Skipped(path, why) = excluded else {
            return;
        };
        if std::fs::symlink_metadata(&path).is_err() {
            return self.forget_skipped(&path);
        }
        let first = lock(&self.skipped).insert(path.clone(), why) != Some(why);
        if why != SkippedKind::CacheFolder {
            return;
        }
        if !cache_folder(&path) {
            let whole = match path.parent() {
                Some(env) if path.file_name().is_some_and(in_pyvenv) => env,
                _ => &path,
            };
            self.settle(&path, whole, LONGEST_UNMARKED);
        }
        // A folder in it may be watched on its own.
        let watched =
            |p: &Path| (self.folders.iter()).any(|f| f.starts_with(&path) && p.starts_with(f));
        if let Err(e) = self.mark_unrecorded_below(&path, watched) {
            eprintln!("fridrive-agent: {e}");
        }
        if first {
            lock(&self.problems).retain(|(p, _), _| !p.starts_with(&path) || watched(p));
            self.forget_skipped(&path);
        }
    }

    /// Marks the Files last seen below the skipped folder `folder` as
    /// `unrecorded`, but those in a folder `watched` on its own.
    fn mark_unrecorded_below(
        &self,
        folder: &Path,
        watched: impl Fn(&Path) -> bool,
    ) -> Result<(), String> {
        let fail = |e: rusqlite::Error| format!("cannot update folders.sqlite: {e}");
        let mut stmt = (self.index)
            .prepare_cached(
                "SELECT file, path FROM seen
                 WHERE path > ?1 AND path < ?2 AND unrecorded IS NULL",
            )
            .map_err(fail)?;
        let rows: Vec<([u8; 16], Vec<u8>)> = stmt
            .query_map(below(folder), |r| Ok((r.get(0)?, r.get(1)?)))
            .and_then(|rows| rows.collect())
            .map_err(fail)?;
        (rows.into_iter())
            .filter(|(_, path)| !watched(Path::new(OsStr::from_bytes(path))))
            .try_for_each(|(file, _)| self.mark_unrecorded(FileId(file)))
    }

    /// Marks `file` as last seen where nothing is recorded; `remember` takes
    /// the mark away.
    fn mark_unrecorded(&self, file: FileId) -> Result<(), String> {
        (self.index)
            .prepare_cached("UPDATE seen SET unrecorded = 1 WHERE file = ?1")
            .and_then(|mut stmt| stmt.execute([file.0.as_slice()]))
            .map(drop)
            .map_err(|e| format!("cannot update folders.sqlite: {e}"))
    }

    /// Which of `wanted`, files by their device and inode with the change
    /// time each was last seen with, are in a skipped folder now. Reads
    /// the names in every skipped folder, so only asked when a File's path
    /// is gone and it may have been moved.
    fn in_skipped_folders(&self, wanted: &HashMap<(u64, u64), i64>) -> HashSet<(u64, u64)> {
        let inodes: HashSet<u64> = wanted.keys().map(|(_, ino)| *ino).collect();
        let mut folders: Vec<PathBuf> = (lock(&self.skipped).iter())
            .filter(|(_, why)| **why == SkippedKind::CacheFolder)
            .map(|(folder, _)| folder.clone())
            .collect();
        let mut found = HashSet::new();
        while found.len() < wanted.len()
            && let Some(folder) = folders.pop()
        {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    folders.push(entry.path());
                } else if inodes.contains(&entry.ino())
                    && let Ok(meta) = entry.metadata()
                    && let Some(&changed_ns) = wanted.get(&(meta.dev(), meta.ino()))
                    && !made_after(&meta, changed_ns)
                {
                    found.insert((meta.dev(), meta.ino()));
                }
            }
        }
        found
    }

    /// Forgets each path at or below `path` noted as skipped, unless it is
    /// there and still is.
    fn forget_skipped(&self, path: &Path) {
        let noted: Vec<PathBuf> = (lock(&self.skipped).range(path.to_owned()..))
            .map(|(noted, _)| noted.clone())
            .take_while(|noted| noted.starts_with(path))
            .collect();
        for noted in noted {
            let still = std::fs::symlink_metadata(&noted).is_ok_and(|meta| {
                matches!(
                    self.excluded(&noted, Some(meta.file_type())),
                    Some(Excluded::Skipped(path, _)) if path == noted
                )
            });
            if !still {
                lock(&self.skipped).remove(&noted);
            }
        }
    }

    /// Adds the file at `path`, or every file below it if it is a folder,
    /// to `files`, watches the folders it finds, and notes what is skipped.
    /// A path that is gone, excluded, a symbolic link or a special file adds
    /// nothing.
    fn collect(&mut self, path: &Path, renamed: bool, files: &mut Vec<Found>) {
        self.forget_skipped(path);
        match self.excluded_above(path) {
            None => self.collect_below(path, renamed, files),
            Some(excluded) => self.skip(excluded),
        }
    }

    /// `collect`, for a path whose folder is not excluded.
    fn collect_below(&mut self, path: &Path, renamed: bool, files: &mut Vec<Found>) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        // Restores run on this thread, so none is writing it now.
        if meta.is_file() && restore_leftover(path) {
            let _ = std::fs::remove_file(path);
            return;
        }
        // Never recorded (its name ends in `.tmp`). A `get` may be filling
        // it on another thread: only an old one goes.
        if meta.is_file() && get_leftover(path) {
            let stale = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age > GET_STALE);
            if stale {
                let _ = std::fs::remove_file(path);
            }
            return;
        }
        if let Some(excluded) = self.excluded_itself(path, Some(meta.file_type())) {
            self.skip(excluded);
            return;
        }
        if meta.is_file() {
            files.push(Found {
                path: path.to_owned(),
                stat: Stat::of(&meta),
                renamed,
            });
            return;
        }
        // Not a link nor a special file, unless put where a watched folder
        // was.
        if !meta.is_dir() {
            return;
        }
        if FOLDER_BY_FOLDER && !self.watched.contains(path) {
            self.watch(path, RecursiveMode::NonRecursive);
        }
        match std::fs::read_dir(path) {
            Ok(entries) => {
                self.settled(path, Problem::List);
                for entry in entries.flatten() {
                    self.collect_below(&entry.path(), renamed, files);
                }
            }
            Err(e) => self.failed(
                path,
                Problem::List,
                format!("cannot list {}: {e}", path.display()),
            ),
        }
    }

    /// Records `files`. Files that moved claim their new paths first, so a
    /// new file saved at a moved File's old path cannot take its place,
    /// whatever the names sort as or the order folders list them in.
    fn record_all(&mut self, files: Vec<Found>) {
        let (movers, rest): (Vec<_>, Vec<_>) = files
            .into_iter()
            .partition(|f| self.carries_a_known_inode(&f.path, f.stat));
        for Found {
            path,
            stat,
            renamed,
        } in movers.into_iter().chain(rest)
        {
            match self.record_file(&path, stat, renamed) {
                Ok(Settled::Yes) => {
                    self.settled(&path, Problem::Record);
                    lock(&self.problems).remove(&(path, Problem::KeepsChanging));
                }
                Ok(Settled::Later) => {}
                Err(e) => {
                    let why = format!("cannot record {}: {e}", path.display());
                    self.failed(&path, Problem::Record, why);
                }
            }
        }
    }

    fn watch(&mut self, dir: &Path, mode: RecursiveMode) {
        // Without a watcher, every folder is looked at once there is one.
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        match watcher.watch(dir, mode) {
            Ok(()) => {
                self.watched.insert(dir.to_owned());
                lock(&self.problems).remove(&(dir.to_owned(), Problem::Watch));
            }
            Err(e) => {
                let why = format!("cannot watch {}: {e}", dir.display());
                eprintln!("fridrive-agent: {why}");
                lock(&self.problems).insert((dir.to_owned(), Problem::Watch), why);
            }
        }
    }

    /// Stops watching the one folder `dir`.
    fn unwatch(&mut self, dir: &Path) {
        self.watched.remove(dir);
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        if FOLDER_BY_FOLDER {
            let _ = watcher.unwatch(dir);
            return;
        }
        // FSEvents is asked by the path `dir` resolves to: with a link in its
        // place, that is another folder, which may be watched. What is still
        // told of `dir` then is of no watched folder.
        if std::fs::canonicalize(dir).is_ok_and(|real| real != dir) {
            return;
        }
        // One stream watches every folder, and is made anew without `dir`. The
        // new one starts from the last event the old one gave, which not every
        // volume keeps the later ones of; so every folder left is looked at
        // once, which finds what changed in between.
        self.look_at_all = true;
        // If that fails it is gone, and the next to be watched makes it again.
        if let Err(e) = watcher.unwatch(dir)
            && !matches!(e.kind, notify::ErrorKind::WatchNotFound)
        {
            eprintln!(
                "fridrive-agent: cannot stop watching {}: {e}",
                dir.display()
            );
            for folder in std::mem::take(&mut self.watched) {
                self.watch(&folder, RecursiveMode::Recursive);
            }
        }
    }

    /// Stops watching folders that are gone: the folder at `path` and every
    /// folder below it, but for what is in one watched on its own that is
    /// there, as when only that one was accepted on another disk.
    fn unwatch_below(&mut self, path: &Path) {
        let own: Vec<PathBuf> = (self.folders.iter())
            .filter(|f| f.starts_with(path) && *f != path && self.present(f))
            .cloned()
            .collect();
        let gone = |p: &Path| p.starts_with(path) && !own.iter().any(|f| p.starts_with(f));
        let below: Vec<PathBuf> = (self.watched.range(path.to_owned()..))
            .take_while(|p| p.starts_with(path))
            .filter(|p| gone(p))
            .cloned()
            .collect();
        for dir in below {
            self.unwatch(&dir);
        }
        self.forget_skipped(path);
        lock(&self.problems).retain(|(p, _), _| !gone(p) || self.folders.contains(p));
        self.retry.retain(|p, _| !gone(p));
    }

    fn record_file(&mut self, path: &Path, stat: Stat, renamed: bool) -> Result<Settled, String> {
        let mut facts = Vec::new();
        let held = self.file_at(path)?;
        // Held only on another Device: found here, it joins that File or
        // is a File beside it.
        let elsewhere = match held {
            Some(file) => self.seen(file)?.is_none() && !self.held_unnoted(file)?,
            None => false,
        };
        // A path keeps the File it holds while that File is there; only a
        // free path, or one whose File was seen gone, can be a File's new
        // place. A file renamed over a path never reports that path gone.
        // So does one last seen here `unrecorded`, wherever its file is now:
        // a File whose path another takes goes to the Trash, and nothing in
        // a skipped folder says it was deleted. One in the Trash was, here
        // or on another Device, and gives way.
        // Whether a File held here is still there is unknown without its
        // note, so a File known by its inode takes its path.
        let held_here = match held {
            Some(file) => match self.seen(file)? {
                Some(seen) if seen.present => true,
                Some(seen) => seen.unrecorded && !self.trashed(file)?,
                None => elsewhere && !self.trashed(file)?,
            },
            None => false,
        };
        let moved_file = match held_here {
            true => None,
            false => self.moved_here(path, stat, renamed)?,
        };
        let (file, moved) = match moved_file {
            Some(file) => {
                facts.push(Fact::FileMoved {
                    file,
                    path: path.to_owned(),
                });
                (Some(file), true)
            }
            None => (held, false),
        };
        let elsewhere = elsewhere && !moved;

        let seen = match file {
            Some(file) => self.seen(file)?,
            None => None,
        };
        // Recorded once its folder settled, which is looked at then.
        let known = seen.as_ref().is_some_and(|seen| !seen.unrecorded);
        if !known && self.is_settling(path) {
            return Ok(Settled::Later);
        }
        // Never seen here, or the note of it was lost.
        let unnoted = file.is_some() && seen.is_none();
        // Deleted from here, so in the Trash; saved here again, it is back.
        if let (Some(file), Some(true)) = (file, seen.as_ref().map(|s| s.deleted)) {
            facts.push(Fact::FilePutBack { file });
        }
        // A rename moves the ctime on but leaves the contents be.
        let unchanged = seen.as_ref().is_some_and(|seen| {
            seen.same_size_and_time(stat)
                && (moved
                    || (seen.path.as_deref() == Some(path) && seen.changed_ns == stat.changed_ns))
        });
        let held = seen.as_ref().and_then(|seen| seen.version);
        // As last seen: a file moved by its inode is on the volume it was on.
        let noted = seen.and_then(|seen| seen.volume);
        if unchanged {
            let volume = volume_with(path, stat, noted);
            self.record(facts)?;
            self.deferred.remove(path);
            self.remember(file.expect("seen"), path, stat, volume, held)?;
            return Ok(Settled::Yes);
        }

        let (since, wait) = *self
            .deferred
            .entry(path.to_owned())
            .or_insert_with(|| (Instant::now(), LONGEST_WAIT));
        if being_written(stat) && since.elapsed() < wait {
            // Read once it stops changing, not on every burst while a
            // download or a copy is still writing it. Its move, if any, is
            // recorded now, with a change time that makes the next look
            // read it.
            let volume = volume_with(path, stat, noted);
            self.record(facts)?;
            if let (Some(file), true) = (file, moved) {
                let unread = Stat {
                    changed_ns: -1,
                    ..stat
                };
                self.remember(file, path, unread, volume, held)?;
            }
            self.later.insert(path.to_owned());
            return Ok(Settled::Later);
        }

        // Marked since it was found, as while many files are recorded.
        if let Some(excluded) = self.excluded_above(path) {
            self.skip(excluded);
            self.deferred.remove(path);
            return Ok(Settled::Yes);
        }

        let versions = match file {
            Some(file) => (self.catalog.read(Versions(file))).map_err(|e| e.to_string())?,
            None => Vec::new(),
        };
        let stored_as = |version: &fridrive_catalog::Version| {
            serde_json::from_slice::<fridrive_vault::Version>(&version.content)
                .map_err(|e| format!("Version {} cannot be read: {e}", version.version))
        };
        let last = versions.last().map(stored_as).transpose()?;
        // A new file read while it changed keeps its key for the next try,
        // so the tries share their chunks.
        let key = match (&last, self.new_keys.remove(path)) {
            (Some(last), _) => last.key().clone(),
            (None, Some(key)) => key,
            (None, None) => lock(&self.vault)
                .new_file_key()
                .map_err(|e| e.to_string())?,
        };
        let content = match std::fs::File::open(path) {
            Ok(content) => content,
            // Gone since it was found, such as a temporary file; the watcher
            // reports that, and there is nothing to record.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.record(facts)?;
                self.deferred.remove(path);
                return Ok(Settled::Yes);
            }
            Err(e) => return Err(e.to_string()),
        };
        // The Vault keeps its chunks until this look ends, its Version
        // recorded or not; those of a read that turns out to be stale, or
        // that a crash leaves unrecorded, stay unreferenced.
        let stored = lock(&self.vault)
            .write(&key, content)
            .map_err(|e| e.to_string())?;
        let written = crate::get::Written::new(self.vault.clone(), stored.clone());
        // The volume first, so it is that of this file if it is still there.
        let volume = volume_of(path);
        let after = std::fs::symlink_metadata(path).map(|m| Stat::of(&m));
        if after.ok() != Some(stat) {
            // Changed while it was read, so the read may be torn; the next
            // look records it whole. This read is never recorded, so it
            // keeps nothing from being forgotten (ADR 0025).
            written.discard();
            if file.is_none() {
                self.new_keys.insert(path.to_owned(), key);
            }
            self.record(facts)?;
            if since.elapsed() >= wait {
                // Read anyway and torn again: wait twice as long next time.
                let longer = (wait * 2).min(LONGEST_BACKOFF);
                self.deferred
                    .insert(path.to_owned(), (Instant::now(), longer));
                lock(&self.problems).insert(
                    (path.to_owned(), Problem::KeepsChanging),
                    format!(
                        "{} keeps changing; it is recorded once it stops long enough \
                         to be read whole",
                        path.display()
                    ),
                );
            }
            self.later.insert(path.to_owned());
            return Ok(Settled::Later);
        }
        self.deferred.remove(path);

        let file = match file {
            Some(file) if unnoted && last.as_ref() == Some(&stored) => {
                return self.join(file, path, stat, volume, facts, &written);
            }
            Some(beside) if elsewhere => {
                let file = FileId::new();
                facts.push(Fact::FileAddedBeside {
                    file,
                    path: path.to_owned(),
                    beside,
                });
                file
            }
            Some(file) => file,
            None => {
                let file = FileId::new();
                facts.push(Fact::FileAdded {
                    file,
                    path: path.to_owned(),
                });
                file
            }
        };
        // Only touched since it was last looked at, or written again as it
        // was: no edit, though another Device may have saved a newer Version
        // since, or deleted the File (#372).
        let held = versions.iter().find(|v| Some(v.version) == held);
        let as_held = held.map(stored_as).transpose()?.map(|held| held == stored);
        let version = if last.as_ref() == Some(&stored) {
            // Changed to be as another Device's newest Version: an edit,
            // which adds none.
            if as_held == Some(false) && self.trashed(file)? {
                facts.push(Fact::FilePutBack { file });
            }
            versions.last().map(|v| v.version)
        } else if as_held == Some(true) {
            held.map(|v| v.version)
        } else {
            let version = VersionId::new();
            written.recorded(version);
            facts.push(Fact::VersionAdded {
                file,
                version,
                path: path.to_owned(),
                content: serde_json::to_vec(&stored).expect("a Version always serialises"),
                size: stat.size,
                modified_ms: stat.modified_ms,
            });
            self.record(facts)?;
            self.remember(file, path, stat, volume, Some(version))?;
            return Ok(Settled::Yes);
        };
        let out = (self.catalog.read(OutOfReachOf(file))).map_err(|e| e.to_string())?;
        match version.filter(|version| out.iter().any(|(v, _)| v == version)) {
            // No Device reached a Copy of it any more: this is one.
            Some(version) => {
                written.recorded(version);
                facts.push(Fact::CopyAdded {
                    version,
                    store: self.vault_store,
                });
            }
            // Read again unchanged: a Version recorded by the write that first
            // stored it, so this one keeps nothing.
            None => written.discard(),
        }
        self.record(facts)?;
        self.remember(file, path, stat, volume, version)?;
        Ok(Settled::Yes)
    }

    /// Records that the file at `path`, whose contents are `file`'s newest
    /// Version, is that File, which another Device holds, or this one did
    /// before the note of it was lost: the Vault now holds a Copy of it. No
    /// Version is added.
    fn join(
        &mut self,
        file: FileId,
        path: &Path,
        stat: Stat,
        volume: Option<Volume>,
        mut facts: Vec<Fact>,
        written: &crate::get::Written,
    ) -> Result<Settled, String> {
        let fail = |e: fridrive_catalog::Error| e.to_string();
        let newest = self.catalog.read(Versions(file)).map_err(fail)?;
        let newest = newest.last().ok_or("a File joined has no Version")?;
        written.recorded(newest.version);
        facts.push(Fact::CopyAdded {
            version: newest.version,
            store: self.vault_store,
        });
        if self.trashed(file)? {
            facts.push(Fact::FilePutBack { file });
        }
        self.record(facts)?;
        self.remember(file, path, stat, volume, Some(newest.version))?;
        Ok(Settled::Yes)
    }

    fn trashed(&self, file: FileId) -> Result<bool, String> {
        let record = self.catalog.read(Get(file)).map_err(|e| e.to_string())?;
        Ok(record.is_some_and(|record| record.trashed_ms.is_some()))
    }

    /// Whether the Catalog shows that this Device held `file`, of which
    /// `folders.sqlite` has no note, at its path with its newest Version: a
    /// power cut lost the note (see `open_index`).
    fn held_unnoted(&self, file: FileId) -> Result<bool, String> {
        let record = self.catalog.read(Get(file)).map_err(|e| e.to_string())?;
        Ok(record.is_some_and(|record| record.held_by == Some(self.device)))
    }

    /// The File at `path` on this Device: the one it last saw there, or
    /// else the one the Catalog has there. One deleted there since gives way
    /// to the File the Catalog has at that path now, as when another Device
    /// moved one there.
    fn file_at(&self, path: &Path) -> Result<Option<FileId>, String> {
        let fail = |e: fridrive_catalog::Error| e.to_string();
        let Some(file) = seen_at(&self.index, path)? else {
            return self.catalog.read(FileAt(path.to_owned())).map_err(fail);
        };
        let deleted = self.seen(file)?.is_some_and(|seen| seen.deleted)
            && (self.catalog.read(Get(file)).map_err(fail)?)
                .is_some_and(|r| r.trashed_ms.is_some() && r.path.as_deref() == Some(path));
        match deleted {
            true => crate::get::at(&self.catalog, path, Some(file)),
            false => Ok(Some(file)),
        }
    }

    /// The File last seen elsewhere with this inode, whose old path is gone.
    /// Unless the watcher reported this path renamed, its size and modified
    /// time must match too: the inode may have been freed and reused, by a
    /// file deleted and another created, while the Agent was stopped or in
    /// a folder that is skipped.
    fn moved_here(&self, path: &Path, stat: Stat, renamed: bool) -> Result<Option<FileId>, String> {
        let seen = self
            .index
            .query_row(
                &format!("SELECT {SEEN_COLUMNS} FROM seen WHERE dev = ?1 AND ino = ?2"),
                params![stat.dev as i64, stat.ino as i64],
                Seen::read,
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(seen) = seen else {
            return Ok(None);
        };
        let mut unwatched = self.after_a_gap || seen.unrecorded;
        if let Some(was) = &seen.path {
            if was == path {
                return Ok(None);
            }
            let still_there = Names::default().has(was)
                && std::fs::symlink_metadata(was)
                    .is_ok_and(|m| (m.dev(), m.ino()) == (stat.dev, stat.ino));
            if still_there {
                return Ok(None);
            }
            unwatched |= self.excluded(was, None).is_some();
        }
        if (unwatched || !renamed) && !seen.same_size_and_time(stat) {
            return Ok(None);
        }
        Ok(Some(seen.file))
    }

    fn seen(&self, file: FileId) -> Result<Option<Seen>, String> {
        let seen = self
            .index
            .query_row(
                &format!("SELECT {SEEN_COLUMNS} FROM seen WHERE file = ?1"),
                [file.0.as_slice()],
                Seen::read,
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(mut seen) = seen else {
            return Ok(None);
        };
        // Seen gone by a FriDrive that did not note why. If its file is
        // there as it was, its disk was only out.
        if seen.unsure
            && let Some(Ok(meta)) = seen.path.as_ref().map(std::fs::symlink_metadata)
        {
            seen.deleted = Stat::of(&meta).changed_ns != seen.changed_ns;
        }
        Ok(Some(seen))
    }

    /// Records `facts`, and that each new Version is a Copy in the Vault.
    /// Notes which Files were deleted from here, and which are back: with
    /// that, whatever becomes of the look that found them, so that one gone
    /// before it was read can be deleted again.
    fn record(&self, mut facts: Vec<Fact>) -> Result<(), String> {
        if facts.is_empty() {
            return Ok(());
        }
        let copies: Vec<Fact> = facts
            .iter()
            .filter_map(|fact| match fact {
                Fact::VersionAdded { version, .. } => Some(Fact::CopyAdded {
                    version: *version,
                    store: self.vault_store,
                }),
                _ => None,
            })
            .collect();
        facts.extend(copies);
        let deleted: Vec<(FileId, Option<bool>)> = (facts.iter())
            .filter_map(|fact| match fact {
                Fact::FileTrashed { file } => Some((*file, Some(true))),
                Fact::FilePutBack { file } => Some((*file, None)),
                _ => None,
            })
            .collect();
        self.runtime
            .block_on(self.catalog.record(Origin::User, facts))
            .map_err(|e| e.to_string())?;
        for (file, deleted) in deleted {
            // Deleted or saved anew, it holds no Version until it is read.
            // One put back that was not deleted here holds what it did.
            (self.index)
                .prepare_cached(
                    "UPDATE seen SET deleted = ?2, version = NULL
                     WHERE file = ?1 AND deleted IS NOT ?2",
                )
                .and_then(|mut stmt| stmt.execute(params![file.0.as_slice(), deleted]))
                .map_err(|e| format!("cannot update folders.sqlite: {e}"))?;
        }
        Ok(())
    }

    /// Notes that `file` is recorded at `path`, looks like `stat` and is on
    /// `volume`, asked before it was recorded (`volume_with`): once it is, the
    /// file may be deleted, or its disk be taken out and another put there.
    /// `version` is the one it holds, if known.
    fn remember(
        &mut self,
        file: FileId,
        path: &Path,
        stat: Stat,
        volume: Option<Volume>,
        version: Option<VersionId>,
    ) -> Result<(), String> {
        let (file, path) = (file.0.as_slice(), path.as_os_str().as_bytes());
        let (dev, ino) = (stat.dev as i64, stat.ino as i64);
        let tx = self.index.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE seen SET path = NULL WHERE path = ?2 AND file != ?1",
            params![file, path],
        )
        .and_then(|_| {
            tx.execute(
                "UPDATE seen SET dev = NULL, ino = NULL
                 WHERE dev = ?2 AND ino = ?3 AND file != ?1",
                params![file, dev, ino],
            )
        })
        .and_then(|_| {
            tx.execute(
                "INSERT INTO seen
                     (file, path, dev, ino, size, modified_ms, changed_ns, volume, version)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (file) DO UPDATE
                 SET path = excluded.path, dev = excluded.dev, ino = excluded.ino,
                     size = excluded.size, modified_ms = excluded.modified_ms,
                     changed_ns = excluded.changed_ns, volume = excluded.volume,
                     unrecorded = NULL, deleted = NULL, version = excluded.version",
                params![
                    file,
                    path,
                    dev,
                    ino,
                    stat.size as i64,
                    stat.modified_ms as i64,
                    stat.changed_ns,
                    volume,
                    version.map(|v| v.0)
                ],
            )
        })
        .and_then(|_| tx.commit())
        .map_err(|e| format!("cannot update folders.sqlite: {e}"))
    }

    /// Files last seen at or below `folder` whose path no longer holds
    /// their inode give it up: they were deleted or moved unwatched. Those
    /// `unrecorded` keep it, as they may be found again.
    fn forget_inodes_gone_below(&self, folder: &Path) -> Result<(), String> {
        let exact = folder.as_os_str().as_bytes();
        let mut prefix = exact.to_vec();
        prefix.push(b'/');
        let fail = |e: rusqlite::Error| format!("cannot update folders.sqlite: {e}");
        let mut stmt = self
            .index
            .prepare(
                "SELECT file, path, dev, ino FROM seen
                 WHERE dev IS NOT NULL AND unrecorded IS NULL
                   AND (path = ?1 OR substr(path, 1, ?2) = ?3)",
            )
            .map_err(fail)?;
        let rows: Vec<(Vec<u8>, Vec<u8>, i64, i64)> = stmt
            .query_map(params![exact, prefix.len() as i64, prefix], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .and_then(|rows| rows.collect())
            .map_err(fail)?;
        for (file, path, dev, ino) in rows {
            let there = std::fs::symlink_metadata(OsStr::from_bytes(&path))
                .is_ok_and(|m| (m.dev() as i64, m.ino() as i64) == (dev, ino));
            if !there {
                self.index
                    .execute(
                        "UPDATE seen SET dev = NULL, ino = NULL WHERE file = ?1",
                        [file],
                    )
                    .map_err(fail)?;
            }
        }
        Ok(())
    }

    /// Files whose path at or below `path` is gone, and that no look has
    /// found elsewhere, give up their inode: a new file may reuse it. Those
    /// `unrecorded` keep it, as they may be found again.
    fn forget_inodes_below(&self, path: &Path) -> Result<(), String> {
        let exact = path.as_os_str().as_bytes();
        let mut prefix = exact.to_vec();
        prefix.push(b'/');
        self.index
            .execute(
                "UPDATE seen SET dev = NULL, ino = NULL
                 WHERE unrecorded IS NULL AND (path = ?1 OR substr(path, 1, ?2) = ?3)",
                params![exact, prefix.len() as i64, prefix],
            )
            .map(drop)
            .map_err(|e| format!("cannot update folders.sqlite: {e}"))
    }

    /// Files last seen at or below one of `paths` whose path is now gone go
    /// to the Trash, unless they may be missing rather than deleted (see the
    /// module docs): a watched folder at, above or below that one is missing, the
    /// File's volume is unknown, or the nearest folder still there is on
    /// another volume. A path that cannot be looked at (in a folder without
    /// permission) is not taken for gone. A File deleted from here before is
    /// left as it is: another Device may have put it back since.
    ///
    /// Files `unrecorded` never go to the Trash; unless `deleted` says that
    /// a File's path was seen deleted, those found in a skipped folder are
    /// marked so. All `paths` of a look are given at once, as that reads
    /// every skipped folder.
    fn trash_gone_below(
        &self,
        paths: &[PathBuf],
        deleted: impl Fn(&Path) -> bool,
    ) -> Result<(), String> {
        let fail = |e: rusqlite::Error| format!("cannot read folders.sqlite: {e}");
        let mut stmt = self
            .index
            .prepare(
                "SELECT file, path, volume, dev, ino, changed_ns FROM seen
                 WHERE unrecorded IS NULL AND deleted IS NULL
                   AND (path = ?1 OR substr(path, 1, ?2) = ?3)",
            )
            .map_err(fail)?;
        type Row = (Vec<u8>, Option<Volume>, Option<(i64, i64)>, i64);
        // By File, as one may be below several of `paths`.
        let mut rows: BTreeMap<[u8; 16], Row> = BTreeMap::new();
        for path in paths {
            if (self.folders.iter())
                .any(|f| (f.starts_with(path) || path.starts_with(f)) && !self.present(f))
            {
                continue;
            }
            let exact = path.as_os_str().as_bytes();
            let mut prefix = exact.to_vec();
            prefix.push(b'/');
            let below = stmt
                .query_map(params![exact, prefix.len() as i64, prefix], |r| {
                    let inode = r.get::<_, Option<i64>>(3)?.zip(r.get(4)?);
                    Ok((r.get(0)?, (r.get(1)?, r.get(2)?, inode, r.get(5)?)))
                })
                .map_err(fail)?;
            for row in below {
                let (file, row) = row.map_err(fail)?;
                rows.insert(file, row);
            }
        }
        let mut names = Names::default();
        let gone: Vec<([u8; 16], Row)> = rows
            .into_iter()
            .filter(|(_, (path, volume, ..))| {
                let path = Path::new(OsStr::from_bytes(path));
                let gone = match std::fs::symlink_metadata(path) {
                    // On a case-insensitive volume, another spelling.
                    Ok(_) => !names.has(path),
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                };
                let Some(volume) = volume else {
                    return false; // unsure
                };
                // Asked for each once it is gone, never kept from a file before
                // it: its disk may have been taken out since.
                gone && volume_of_nearest(path).as_ref() == Some(volume)
            })
            .collect();
        let inode = |(dev, ino): (i64, i64)| (dev as u64, ino as u64);
        let wanted: HashMap<(u64, u64), i64> = (gone.iter())
            .filter(|(_, (path, ..))| !deleted(Path::new(OsStr::from_bytes(path))))
            .filter_map(|(_, (.., at, changed_ns))| Some((inode((*at)?), *changed_ns)))
            .collect();
        let moved = self.in_skipped_folders(&wanted);
        let mut facts = Vec::new();
        for (file, (_, _, at, _)) in gone {
            let file = FileId(file);
            match at.is_some_and(|at| moved.contains(&inode(at))) {
                true => self.mark_unrecorded(file)?,
                false => facts.push(Fact::FileTrashed { file }),
            }
        }
        self.record(facts)
    }

    /// See `Folders::restore`.
    fn restore(&mut self, path: PathBuf, pick: Pick, only: Only) -> Result<Restored, RestoreError> {
        // Never into a missing watched folder: it may be a disk that was
        // unplugged, and writing would recreate it on this one.
        let root = self.root_of(&path)?;
        // Whatever is at the path now is recorded first, so it stays in
        // history. If the path is gone, its File goes to the Trash.
        self.look_at_changes(&mut BTreeSet::from([path.clone()]));
        let catalog = |e: fridrive_catalog::Error| RestoreError::Failed(e.to_string());
        let there = self.file_at(&path)?;
        let joined = |file| self.catalog.read(Joined(file)).map_err(catalog);
        let asked = (only.id.as_ref()).map(|id| id.parse::<FileId>().ok());
        let is_there = match (asked, there) {
            (None, _) => true,
            (Some(Some(asked)), Some(there)) => joined(asked)? == joined(there)?,
            _ => false,
        };
        // In the Trash with this very path, which others may have had since.
        let deleted_here = |file| -> Result<bool, RestoreError> {
            let record = self.catalog.read(Get(file)).map_err(catalog)?;
            Ok(record.is_some_and(|r| r.trashed_ms.is_some() && r.path.as_ref() == Some(&path)))
        };
        // Asked for by its id, one goes back where all the others were
        // deleted too.
        let by_id = match (asked.flatten(), there) {
            (Some(asked), Some(there)) if !is_there && deleted_here(asked)? => {
                if !deleted_here(there)? {
                    return Err(refused(
                        RpcError::NOT_FOUND,
                        Reason::FileNotThere,
                        &path,
                        format!(
                            "the path {} is taken by another File, so the one deleted from there \
                             stays in the Trash; move or rename the other, then restore again",
                            path.display()
                        ),
                    ));
                }
                Some(asked)
            }
            _ => None,
        };
        if !is_there && by_id.is_none() {
            return Err(refused(
                RpcError::NOT_FOUND,
                Reason::FileNotThere,
                &path,
                format!(
                    "the File asked for is not at {} now; nothing was restored",
                    path.display()
                ),
            ));
        }
        let file = by_id.or(there).ok_or_else(|| {
            refused(
                RpcError::NOT_FOUND,
                Reason::NoSuchFile,
                &path,
                format!("FriDrive has no File at {}", path.display()),
            )
        })?;
        // `fri versions` and `fri get` name Files as the Library lists
        // them; restore only where that is the File on this disk, so the
        // history the user picked a time from is the one restored.
        let listed = crate::get::at(&self.catalog, &path, Some(file))?;
        if by_id.is_none()
            && let Some(listed) = listed
            && joined(listed)? != joined(file)?
        {
            if deleted_here(file)? {
                return Err(refused(
                    RpcError::NOT_FOUND,
                    Reason::FileNotThere,
                    &path,
                    format!(
                        "the path {} is taken by another File, so the one deleted from there, \
                         which is still on this Device's disk, stays in the Trash; rename it \
                         here, then restore it at its new path",
                        path.display()
                    ),
                ));
            }
            let named = match self
                .catalog
                .read(Get(file))
                .map_err(catalog)?
                .and_then(|r| r.path)
            {
                Some(named) => format!("FriDrive lists it as {}", named.display()),
                None => "FriDrive lists it at no path".into(),
            };
            return Err(refused(
                RpcError::NOT_FOUND,
                Reason::NotTheListedFile,
                &path,
                format!(
                    "{} on this Device is not the File FriDrive lists at that path \
                     ({named}); rename it to that name here to restore it",
                    path.display()
                ),
            ));
        }
        let disk_missing = self
            .seen(file)?
            .and_then(|seen| seen.volume)
            .is_some_and(|volume| volume_of_nearest(&path) != Some(volume));
        if disk_missing {
            return Err(refused(
                RpcError::BUSY,
                Reason::DiskMissing,
                &path,
                format!(
                    "the disk {} was on is not connected; connect it and try again",
                    path.display()
                ),
            ));
        }
        let on_disk = match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => {
                return Err(refused(
                    RpcError::INVALID_PARAMS,
                    Reason::NotAFile,
                    &path,
                    format!(
                        "{} is no longer a file; nothing was restored",
                        path.display()
                    ),
                ));
            }
            Ok(meta) => Some(Stat::of(&meta)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot look at {}: {e}", path.display()).into()),
        };
        if let Some(why) = lock(&self.problems)
            .get(&(path.clone(), Problem::Record))
            .cloned()
        {
            return Err(format!("{why}; nothing was restored").into());
        }
        if let Some(stat) = on_disk {
            let recorded = self.seen(file)?.is_some_and(|seen| {
                seen.present
                    && seen.path.as_deref() == Some(path.as_path())
                    && seen.same_size_and_time(stat)
                    && seen.changed_ns == stat.changed_ns
            });
            if !recorded && let Some(Excluded::Skipped(folder, _)) = self.excluded_above(&path) {
                let why = format!(
                    "{} is skipped, so what is at {} now is not recorded, and nothing was \
                     overwritten; its newest Version can be written to another place",
                    folder.display(),
                    path.display()
                );
                return Err(RestoreError::Refused(
                    RpcError::new(RpcError::INVALID_PARAMS, why)
                        .because(Reason::FolderSkipped)
                        .path(&path)
                        .next(Next::Get { file: path }),
                ));
            }
            if !recorded {
                return Err(refused(
                    RpcError::BUSY,
                    Reason::BeingWritten,
                    &path,
                    format!(
                        "{} is being written; try again once it stops",
                        path.display()
                    ),
                ));
            }
        }
        let trashed = self
            .catalog
            .read(Get(file))
            .map_err(catalog)?
            .is_some_and(|record| record.trashed_ms.is_some());

        let versions = self.catalog.read(Versions(file)).map_err(catalog)?;
        if let Some(asked) = only.newest
            && (trashed || versions.last().map(|v| v.version.to_string()) != Some(asked))
        {
            return Err(refused(
                RpcError::BUSY,
                Reason::ChangedSince,
                &path,
                format!("{} changed since; nothing was restored", path.display()),
            ));
        }
        let chosen = match &pick {
            Pick::At(at_ms) => versions.iter().rev().find(|v| v.recorded_ms <= *at_ms),
            Pick::Version(id) => {
                let id = id.parse::<VersionId>().ok();
                versions.iter().find(|v| Some(v.version) == id)
            }
        };
        let Some(chosen) = chosen else {
            // The earliest recorded, not the first applied: each Device
            // times its Versions by its own clock, so the words hold true.
            let first = versions.iter().min_by_key(|v| v.recorded_ms);
            let why = match &pick {
                Pick::At(_) => format!(
                    "FriDrive has no Version of {} from before {}, when it first recorded it",
                    path.display(),
                    shown_time(first.map_or(0, |v| v.recorded_ms))
                ),
                Pick::Version(id) => format!("FriDrive has no Version {id} of {}", path.display()),
            };
            let error = RpcError::new(RpcError::NOT_FOUND, why)
                .because(Reason::NoSuchVersion)
                .path(&path)
                .next(Next::Versions { file: path });
            return Err(RestoreError::Refused(match (pick, first) {
                (Pick::At(_), Some(first)) => error.version(first.version, first.recorded_ms),
                _ => error,
            }));
        };
        let newest = versions.last().expect("holds the chosen one");
        let already_newest = chosen.content == newest.content;
        let mut restored = Restored {
            path: path.clone(),
            version: chosen.version.to_string(),
            from_ms: chosen.recorded_ms,
            put_back: trashed,
            already_newest,
            replaced: None,
            newest: Some(newest.version.to_string()),
            was_gone: on_disk.is_none(),
        };
        // What is on disk was recorded above. It may still be an older
        // Version than the newest, if that came from another Device.
        if already_newest
            && on_disk.is_some_and(|stat| stat.size == newest.size)
            && self.holds(&path, &newest.content)?
        {
            // Deleted on another Device only, so its file is still here.
            if trashed {
                self.record(vec![Fact::FilePutBack { file }])?;
            }
            return Ok(restored);
        }
        // Held, whether that counts or not, as once this Device was removed.
        let here = (self.catalog)
            .read(HeldIn {
                store: self.vault_store,
                versions: vec![chosen.version],
            })
            .map_err(catalog)?;
        if here.is_empty() {
            let (how, next) = match already_newest {
                true => (
                    "; download it, then restore again",
                    Some(Next::Get { file: path.clone() }),
                ),
                false => (
                    "; get a copy of it from its history in the app, then restore it again",
                    None,
                ),
            };
            let why = format!(
                "the Version of {} from {} is not on this Device{how}",
                path.display(),
                shown_time(chosen.recorded_ms)
            );
            let error = RpcError::new(RpcError::NOT_FOUND, why)
                .because(Reason::NotOnDevice)
                .path(&path)
                .version(chosen.version, chosen.recorded_ms);
            return Err(RestoreError::Refused(match next {
                Some(next) => error.next(next),
                None => error,
            }));
        }

        if on_disk.is_some() {
            restored.replaced = (self.held_in(&path, &versions)?)
                .filter(|held| held.content != chosen.content)
                .map(|held| held.version.to_string());
        }

        let stat = self.write_back(&path, chosen, &root, on_disk)?;
        let noted = self.seen(file)?.and_then(|seen| seen.volume);
        let volume = volume_with(&path, stat, noted);
        let mut facts = Vec::new();
        if trashed {
            facts.push(Fact::FilePutBack { file });
        }
        let mut held = newest.version;
        if !already_newest {
            // The same contents as the chosen Version, so the same chunks:
            // nothing new goes into the Vault, but they are now held for
            // two Versions, which forgetting the chosen one must never
            // drop, whatever a Catalog rolled back says (ADR 0025).
            let stored: fridrive_vault::Version = serde_json::from_slice(&chosen.content)
                .map_err(|e| format!("a Version of {} cannot be read: {e}", path.display()))?;
            let version = VersionId::new();
            lock(&self.vault)
                .hold(version.0, &stored)
                .map_err(|e| RestoreError::from(e.to_string()))?;
            facts.push(Fact::VersionAdded {
                file,
                version,
                path: path.clone(),
                content: chosen.content.clone(),
                size: chosen.size,
                modified_ms: stat.modified_ms,
            });
            restored.newest = Some(version.to_string());
            held = version;
        }
        self.record(facts)?;
        self.remember(file, &path, stat, volume, Some(held))?;
        // Restored where nothing is recorded, it is `unrecorded` again.
        if let Some(excluded) = self.excluded_above(&path) {
            self.skip(excluded);
        }
        Ok(restored)
    }

    /// The one of `versions`, all of one File, that the file at `path` holds,
    /// once what is there was recorded. That is the newest where this Device
    /// saved them all. Else another Device may have saved the newest, not
    /// on this disk, as the File joined one here, asked about
    /// (`Answer::SameFile`) or identical: the file is read to tell, once
    /// under each key they were stored with.
    fn held_in<'a>(
        &self,
        path: &Path,
        versions: &'a [fridrive_catalog::Version],
    ) -> Result<Option<&'a fridrive_catalog::Version>, RestoreError> {
        if versions.iter().all(|v| v.recorded_by == Some(self.device)) {
            return Ok(versions.last());
        }
        let unread = |e| format!("a Version of {} cannot be read: {e}", path.display());
        let stored: Vec<fridrive_vault::Version> = (versions.iter())
            .map(|v| serde_json::from_slice(&v.content).map_err(unread))
            .collect::<Result<_, _>>()?;
        let mut tried: Vec<&FileKey> = Vec::new();
        for key in stored.iter().map(|v| v.key()) {
            if tried.contains(&key) {
                continue;
            }
            tried.push(key);
            let file = std::fs::File::open(path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let read = lock(&self.vault)
                .version_of(key, file)
                .map_err(|e| RestoreError::from(e.to_string()))?;
            if let Some(at) = stored.iter().rposition(|v| *v == read) {
                return Ok(Some(&versions[at]));
            }
        }
        Ok(None)
    }

    /// Whether the file at `path` holds the Version stored as `content`.
    /// Read under that Version's key, so the same contents make the same
    /// Version; nothing is stored, so nothing is kept from being forgotten.
    fn holds(&self, path: &Path, content: &[u8]) -> Result<bool, RestoreError> {
        let version: fridrive_vault::Version = serde_json::from_slice(content)
            .map_err(|e| format!("a Version of {} cannot be read: {e}", path.display()))?;
        let file = std::fs::File::open(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let read = lock(&self.vault)
            .version_of(version.key(), file)
            .map_err(|e| RestoreError::from(e.to_string()))?;
        Ok(read == version)
    }

    /// The watched folder `path` is in, which must be there.
    fn root_of(&self, path: &Path) -> Result<PathBuf, RestoreError> {
        let root = self.watched_above(path).cloned().ok_or_else(|| {
            refused(
                RpcError::NOT_FOUND,
                Reason::NotInWatchedFolder,
                path,
                format!("{} is not in a watched folder", path.display()),
            )
        })?;
        if !self.present(&root) {
            return Err(refused(
                RpcError::BUSY,
                Reason::WatchedFolderMissing,
                &root,
                format!("{} is missing; reconnect it and try again", root.display()),
            ));
        }
        Ok(root)
    }

    /// Writes a Version's contents to `path` through a temporary file moved
    /// into place, keeping the permissions of the file it replaces. Only if
    /// `path` still looks like `expected` (`None`: nothing there) when the
    /// contents are ready, so a save made meanwhile is never replaced
    /// unrecorded; the window left is the instant between that check and
    /// the rename.
    fn write_back(
        &self,
        path: &Path,
        chosen: &fridrive_catalog::Version,
        root: &Path,
        expected: Option<Stat>,
    ) -> Result<Stat, RestoreError> {
        let version: fridrive_vault::Version = serde_json::from_slice(&chosen.content)
            .map_err(|e| format!("a Version of {} cannot be read: {e}", path.display()))?;
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(format!("{} is not a file's path", path.display()).into());
        };
        let changed = || {
            refused(
                RpcError::BUSY,
                Reason::ChangedMeanwhile,
                path,
                format!(
                    "{} changed while it was being restored; nothing was replaced, try again",
                    path.display()
                ),
            )
        };
        // Folders below the watched folder may be recreated, never the
        // watched folder itself.
        self.root_of(root)?;
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        // Its name is excluded from watching, so it is never recorded.
        let mut temp_name = OsString::from(".");
        temp_name.push(name);
        temp_name.push(RESTORE_SUFFIX);
        let temp = dir.join(temp_name);
        let written = (|| {
            let failed = |e: std::io::Error| RestoreError::from(e.to_string());
            let mut out = std::fs::File::create(&temp).map_err(failed)?;
            let vault = lock(&self.vault);
            (vault.read(&version, &mut out))
                .inspect_err(|_| crate::mover::doubt(&vault, chosen.version))
                .map_err(|e| RestoreError::from(e.to_string()))?;
            drop(vault);
            if let Ok(meta) = std::fs::metadata(path) {
                out.set_permissions(meta.permissions()).map_err(failed)?;
            }
            out.sync_all().map_err(failed)?;
            let now = std::fs::symlink_metadata(path).map(|m| Stat::of(&m)).ok();
            if now != expected {
                return Err(changed());
            }
            match expected {
                Some(_) => std::fs::rename(&temp, path).map_err(failed)?,
                // Fails if something appeared at `path` meanwhile.
                None => match move_without_replacing(&temp, path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        return Err(changed());
                    }
                    Err(e) => return Err(failed(e)),
                },
            }
            // Replaced already; some file systems (SMB, FUSE) cannot sync a
            // folder, which is no reason to report the restore failed.
            if let Err(e) = std::fs::File::open(dir).and_then(|d| d.sync_all()) {
                eprintln!("fridrive-agent: cannot sync {}: {e}", dir.display());
            }
            std::fs::symlink_metadata(path)
                .map(|m| Stat::of(&m))
                .map_err(failed)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        written.map_err(|e| match e {
            RestoreError::Failed(why) => {
                RestoreError::Failed(format!("cannot restore {}: {why}", path.display()))
            }
            other => other,
        })
    }
}

/// Moves `from` to `to`, failing with `AlreadyExists` if anything is at `to`:
/// an atomic rename that refuses to replace where the system has one,
/// otherwise a hard link (which also refuses). Where neither exists (FAT,
/// exFAT on macOS) an empty file claims `to` (created only if nothing is
/// there) and `from` is renamed over it, if the claim is still the one
/// made: the contents appear whole, never half-copied.
/// The File this Device last saw at `path`, if any, from `folders.sqlite`.
fn seen_at(index: &Connection, path: &Path) -> Result<Option<FileId>, String> {
    let seen: Option<[u8; 16]> = index
        .query_row(
            "SELECT file FROM seen WHERE path = ?1",
            [path.as_os_str().as_bytes()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("cannot read folders.sqlite: {e}"))?;
    Ok(seen.map(FileId))
}

pub(crate) fn move_without_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    let unsupported = |e: &std::io::Error, also: &[i32]| {
        e.kind() == std::io::ErrorKind::Unsupported
            || e.raw_os_error().is_some_and(|code| {
                [libc::EINVAL, libc::ENOSYS, libc::ENOTSUP, libc::EOPNOTSUPP].contains(&code)
                    || also.contains(&code)
            })
    };
    match rename_exclusive(from, to) {
        Err(e) if unsupported(&e, &[]) => {}
        done => return done,
    }
    // Linux refuses hard links on FAT with EPERM.
    match std::fs::hard_link(from, to) {
        Ok(()) => return std::fs::remove_file(from),
        Err(e) if unsupported(&e, &[libc::EPERM]) => {}
        Err(e) => return Err(e),
    }
    let claim = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(to)?;
    let claimed = claim.metadata()?;
    drop(claim);
    let still = std::fs::symlink_metadata(to)
        .is_ok_and(|m| (m.dev(), m.ino(), m.len()) == (claimed.dev(), claimed.ino(), 0));
    if !still {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

#[cfg(target_os = "linux")]
fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both are valid NUL-terminated paths for the whole call.
    let done = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if done == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both are valid NUL-terminated paths for the whole call.
    let done = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if done == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
