//! The folder Source: the folders `fri add` asked this Device to watch.
//!
//! One thread owns the Vault and the file system watcher (FSEvents on macOS,
//! inotify on Linux). It waits until a burst of changes goes quiet, then
//! looks at each changed path: a File it has not seen gets an identity and a
//! first Version, a File whose size or modified time differ from its last
//! Version gets a new Version, and a File that turns up at a new path is a
//! rename or move and keeps its identity.
//!
//! ```text
//! <home>/folders.sqlite   watched folders, and where each File was last seen
//! <home>/vault/           the Vault (see the fridrive-vault crate)
//! ```
//!
//! A File's identity follows its inode: a file at a new path with the inode,
//! size and modified time of a File whose old path is gone is that File,
//! moved. Paths come from the Catalog, which stays the record of Files and
//! Versions; `folders.sqlite` only remembers this Device's inodes. Watching
//! resumes when the Agent restarts, and the first scan then reads only the
//! Files whose size or modified time changed while it was stopped.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, UNIX_EPOCH};

use fridrive_catalog::{Catalog, Fact, FileAt, FileId, Origin, VersionId, Versions};
use fridrive_vault::Vault;
use notify::event::{AccessKind, AccessMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{Connection, OptionalExtension, params};
use tokio::sync::oneshot;

/// Folders never looked into, wherever they are below a watched folder:
/// caches, and package and build folders. FriDrive's own storage is
/// skipped too, by its path.
const EXCLUDED: &[&str] = &[
    ".cache",
    "Caches",
    "__pycache__",
    "node_modules",
    "target",
    ".venv",
];

/// How long changes must stop before they are recorded, so a save made of
/// several writes, or through a temporary file renamed into place, becomes
/// one Version.
const QUIET: Duration = Duration::from_millis(300);
/// Changes that never stop are recorded at least this often.
const MOST_DELAY: Duration = Duration::from_secs(3);

/// A handle to the folder Source's thread.
#[derive(Clone)]
pub struct Folders {
    tx: Sender<Msg>,
}

enum Msg {
    Changed(Vec<PathBuf>),
    /// The watcher lost events; look at every watched folder again.
    Rescan,
    Add(PathBuf, oneshot::Sender<Result<(), String>>),
}

impl Folders {
    /// Opens the Vault, then starts watching the folders already added and
    /// scanning them for changes made while the Agent was stopped.
    pub fn start(
        home: &Path,
        catalog: Arc<Catalog>,
        library_key: &[u8; 32],
    ) -> Result<Folders, String> {
        let home = std::fs::canonicalize(home)
            .map_err(|e| format!("cannot resolve {}: {e}", home.display()))?;
        let vault = Vault::open(&home.join("vault"), library_key).map_err(|e| e.to_string())?;
        let index = open_index(&home.join("folders.sqlite"))?;
        let (tx, rx) = mpsc::channel();
        let events = tx.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let msg = match event {
                Ok(event) if event.need_rescan() => Msg::Rescan,
                Ok(event) if is_noise(&event.kind) => return,
                Ok(event) => Msg::Changed(event.paths),
                Err(e) => {
                    eprintln!("fridrive-agent: watching failed: {e}");
                    Msg::Rescan
                }
            };
            let _ = events.send(msg);
        })
        .map_err(|e| format!("cannot watch folders: {e}"))?;
        let source = Source {
            home,
            catalog,
            vault,
            index,
            watcher,
            folders: Vec::new(),
            runtime: tokio::runtime::Handle::current(),
        };
        std::thread::Builder::new()
            .name("folders".into())
            .spawn(move || source.run(rx))
            .map_err(|e| format!("cannot start watching folders: {e}"))?;
        Ok(Folders { tx })
    }

    /// Watches `folder` (absolute, resolved, a directory) and returns once
    /// the Files in it are recorded. Adding a folder again scans it again.
    pub async fn add(&self, folder: PathBuf) -> Result<(), String> {
        let stopped = || "the folder watcher has stopped".to_string();
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Msg::Add(folder, reply))
            .map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }
}

/// Reading a file is not a change; finishing a write is.
fn is_noise(kind: &EventKind) -> bool {
    matches!(kind, EventKind::Access(access) if *access != AccessKind::Close(AccessMode::Write))
}

fn open_index(path: &Path) -> Result<Connection, String> {
    let index = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    index
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS folders (path BLOB PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS seen (
                 file BLOB PRIMARY KEY,
                 path BLOB UNIQUE,
                 dev  INTEGER,
                 ino  INTEGER,
                 UNIQUE (dev, ino)
             );",
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(index)
}

/// What the file system says about a file, enough to tell whether it
/// changed or moved without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stat {
    dev: u64,
    ino: u64,
    size: u64,
    modified_ms: u64,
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
        }
    }
}

/// A File's newest Version, as the Catalog holds it.
struct Last {
    stored: fridrive_vault::Version,
    size: u64,
    modified_ms: u64,
}

impl Last {
    fn matches(&self, stat: Stat) -> bool {
        (self.size, self.modified_ms) == (stat.size, stat.modified_ms)
    }
}

struct Source {
    /// Resolved, so it compares with the paths the watcher reports.
    home: PathBuf,
    catalog: Arc<Catalog>,
    vault: Vault,
    index: Connection,
    watcher: RecommendedWatcher,
    folders: Vec<PathBuf>,
    runtime: tokio::runtime::Handle,
}

impl Source {
    fn run(mut self, rx: Receiver<Msg>) {
        match self.saved_folders() {
            Ok(folders) => {
                for folder in folders {
                    if let Err(e) = self.watch(&folder) {
                        eprintln!("fridrive-agent: {e}");
                    }
                }
            }
            Err(e) => eprintln!("fridrive-agent: {e}"),
        }
        for folder in self.folders.clone() {
            self.look(&folder);
        }

        let mut changed = BTreeSet::new();
        let mut since = Instant::now();
        loop {
            let msg = if changed.is_empty() {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(QUIET)
            };
            match msg {
                Ok(Msg::Changed(paths)) => {
                    if changed.is_empty() {
                        since = Instant::now();
                    }
                    changed.extend(paths);
                    if since.elapsed() >= MOST_DELAY {
                        self.look_all(&mut changed);
                    }
                }
                Ok(Msg::Rescan) => {
                    if changed.is_empty() {
                        since = Instant::now();
                    }
                    changed.extend(self.folders.iter().cloned());
                }
                Ok(Msg::Add(folder, reply)) => {
                    self.look_all(&mut changed);
                    let _ = reply.send(self.add(folder));
                }
                Err(RecvTimeoutError::Timeout) => self.look_all(&mut changed),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn add(&mut self, folder: PathBuf) -> Result<(), String> {
        if !self.folders.contains(&folder) {
            self.watch(&folder)?;
            self.index
                .execute(
                    "INSERT OR IGNORE INTO folders (path) VALUES (?1)",
                    [folder.as_os_str().as_bytes()],
                )
                .map_err(|e| format!("cannot remember {}: {e}", folder.display()))?;
        }
        self.look(&folder);
        Ok(())
    }

    fn watch(&mut self, folder: &Path) -> Result<(), String> {
        self.watcher
            .watch(folder, RecursiveMode::Recursive)
            .map_err(|e| format!("cannot watch {}: {e}", folder.display()))?;
        self.folders.push(folder.to_owned());
        Ok(())
    }

    fn saved_folders(&self) -> Result<Vec<PathBuf>, String> {
        let mut stmt = self
            .index
            .prepare("SELECT path FROM folders ORDER BY path")
            .map_err(|e| e.to_string())?;
        stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))
            .and_then(|rows| {
                rows.map(|r| r.map(|b| PathBuf::from(OsStr::from_bytes(&b))))
                    .collect()
            })
            .map_err(|e| format!("cannot read the watched folders: {e}"))
    }

    fn look_all(&mut self, changed: &mut BTreeSet<PathBuf>) {
        for path in std::mem::take(changed) {
            if !self.excluded(&path) {
                self.look(&path);
            }
        }
    }

    /// Whether `path` is outside every watched folder, inside FriDrive's
    /// own storage, or below an excluded folder.
    fn excluded(&self, path: &Path) -> bool {
        if path.starts_with(&self.home) {
            return true;
        }
        let Some(root) = self
            .folders
            .iter()
            .filter(|f| path.starts_with(f))
            .max_by_key(|f| f.as_os_str().len())
        else {
            return true;
        };
        path.strip_prefix(root)
            .expect("checked above")
            .components()
            .any(|c| EXCLUDED.contains(&c.as_os_str().to_str().unwrap_or("")))
    }

    /// Records what is now at `path`: every File below it, if it is a folder.
    /// A path that is gone, a symbolic link or a special file records nothing.
    fn look(&mut self, path: &Path) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            self.walk(path);
        } else if meta.is_file()
            && let Err(e) = self.record_file(path, Stat::of(&meta))
        {
            eprintln!("fridrive-agent: cannot record {}: {e}", path.display());
        }
    }

    fn walk(&mut self, dir: &Path) {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("fridrive-agent: cannot list {}: {e}", dir.display());
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !self.excluded(&path) {
                self.look(&path);
            }
        }
    }

    fn record_file(&mut self, path: &Path, stat: Stat) -> Result<(), String> {
        if let Some(file) = self.moved_here(path, stat)? {
            self.record(vec![Fact::FileMoved {
                file,
                path: path.to_owned(),
            }])?;
            return self.remember(file, path, stat);
        }

        let file = self
            .catalog
            .read(FileAt(path.to_owned()))
            .map_err(|e| e.to_string())?;
        let last = match file {
            Some(file) => self.last(file)?,
            None => None,
        };
        if let (Some(file), Some(last)) = (file, &last)
            && last.matches(stat)
        {
            return self.remember(file, path, stat);
        }

        let key = match &last {
            Some(last) => last.stored.key().clone(),
            None => self.vault.new_file_key().map_err(|e| e.to_string())?,
        };
        let content = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let stored = self.vault.write(&key, content).map_err(|e| e.to_string())?;
        let after = std::fs::symlink_metadata(path).map(|m| Stat::of(&m));
        if after.ok() != Some(stat) {
            // Changed while it was read; the watcher reports that change,
            // and the next look records it whole.
            return Ok(());
        }

        let mut facts = Vec::new();
        let file = file.unwrap_or_else(|| {
            let file = FileId::new();
            facts.push(Fact::FileAdded {
                file,
                path: path.to_owned(),
            });
            file
        });
        facts.push(Fact::VersionAdded {
            file,
            version: VersionId::new(),
            path: path.to_owned(),
            content: serde_json::to_vec(&stored).expect("a Version always serialises"),
            size: stat.size,
            modified_ms: stat.modified_ms,
        });
        self.record(facts)?;
        self.remember(file, path, stat)
    }

    /// The File that was last seen elsewhere with this inode, size and
    /// modified time, and is no longer at that other path.
    fn moved_here(&self, path: &Path, stat: Stat) -> Result<Option<FileId>, String> {
        let seen: Option<(Vec<u8>, Option<Vec<u8>>)> = self
            .index
            .query_row(
                "SELECT file, path FROM seen WHERE dev = ?1 AND ino = ?2",
                params![stat.dev as i64, stat.ino as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((file, was)) = seen else {
            return Ok(None);
        };
        let file = FileId(
            file.try_into()
                .map_err(|_| "a bad File id in folders.sqlite")?,
        );
        if let Some(was) = was {
            let was = Path::new(OsStr::from_bytes(&was));
            if was == path {
                return Ok(None);
            }
            let still_there = std::fs::symlink_metadata(was)
                .is_ok_and(|m| (m.dev(), m.ino()) == (stat.dev, stat.ino));
            if still_there {
                return Ok(None);
            }
        }
        Ok(match self.last(file)? {
            Some(last) if last.matches(stat) => Some(file),
            _ => None,
        })
    }

    fn last(&self, file: FileId) -> Result<Option<Last>, String> {
        let versions = self
            .catalog
            .read(Versions(file))
            .map_err(|e| e.to_string())?;
        let Some(version) = versions.last() else {
            return Ok(None);
        };
        let stored = serde_json::from_slice(&version.content)
            .map_err(|e| format!("a Version of File {file} cannot be read: {e}"))?;
        Ok(Some(Last {
            stored,
            size: version.size,
            modified_ms: version.modified_ms,
        }))
    }

    fn record(&self, facts: Vec<Fact>) -> Result<(), String> {
        self.runtime
            .block_on(self.catalog.record(Origin::User, facts))
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Notes that `file` is at `path` with this inode.
    fn remember(&mut self, file: FileId, path: &Path, stat: Stat) -> Result<(), String> {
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
                "INSERT INTO seen (file, path, dev, ino) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (file) DO UPDATE
                 SET path = excluded.path, dev = excluded.dev, ino = excluded.ino",
                params![file, path, dev, ino],
            )
        })
        .and_then(|_| tx.commit())
        .map_err(|e| format!("cannot update folders.sqlite: {e}"))
    }
}
