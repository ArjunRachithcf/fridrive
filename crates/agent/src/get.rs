//! Files on this Device and Placeholders: `files` lists every File, and
//! `get` writes one out, or an older Version of it, downloading it first
//! when it is a Placeholder.
//!
//! A File is a Placeholder on a Device whose Vault holds no Copy of its
//! newest Version. `get` reads that Version from a local-disk Store this
//! Device reaches that holds a Copy of it, through the maps in the Store's
//! Catalog Copies, or else downloads it from a Device whose Vault holds it,
//! or else, as when no Device can be reached, reads it from a Proton Drive
//! Store this Device's Proton Drive CLI reaches, its own or another
//! Device's (see `mailbox`); it writes it into this Device's Vault and
//! records the Copy there,
//! so it is a Placeholder here no more. The contents are written into the
//! Vault under the File's own key, which makes the same chunks and the same
//! Version on every Device; anything else that arrives is refused.
//!
//! A download goes into `<home>/downloads/`, the Agent's own, and from
//! there into the Vault; it is removed whatever happens, and anything left
//! there when the Agent stopped is removed when it starts. Only contents
//! the Vault gives back, so checked, reach `to`: through a file beside it,
//! renamed into place once whole, and never over anything already at `to`.
//!
//! A cancel (`operations`) stops `get` until the file is renamed into
//! place: nothing is ever at `to` but the whole File. A Version already
//! downloaded into the Vault by then stays there as its Copy, recorded,
//! as for a `get` that failed to write it out.

use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fridrive_catalog::{
    Catalog, DeviceId, Devices, Fact, FileAt, FileId, Get, HeldIn, JobKind, Jobs, Listed, NewestOf,
    Origin, OutOfReachOf, Placement, Placements, ReviewQueue, StoreId, StoreKind, Stores,
    Unreached, VersionById, VersionId, Versions, View,
};
use fridrive_protocol::{FileEntry, Got, Reason, RpcError, Step};
use fridrive_store::{PackName, ProtonDrive, Store, catalog_copies};
use fridrive_vault::Vault;

use crate::folders::GET_SUFFIX;
use crate::link::Links;
use crate::mover::local_disk;
use crate::operations::{Op, Stopped};
use crate::reached::{Reached, marker, proton_cli};

/// What `files` and `get` need from the Library.
#[derive(Clone)]
pub struct Here {
    pub catalog: Arc<Catalog>,
    pub links: Links,
    pub vault: Arc<Mutex<Vault>>,
    pub vault_store: StoreId,
    /// Where downloads wait to be written into the Vault.
    pub downloads: PathBuf,
    /// This Device.
    pub device: DeviceId,
    /// The Library's id, which every Store's marker starts with.
    pub library: String,
    pub library_key: [u8; 32],
}

/// Where a download came from.
enum Source {
    Device(DeviceId),
    Store(PathBuf),
}

pub enum GetError {
    /// Refused, as the client is told: no such File or Version
    /// (`NOT_FOUND`), or a `to` that cannot be written (`INVALID_PARAMS`),
    /// with its reason.
    Refused(RpcError),
    Unreachable(String),
    Failed(String),
    /// Cancelled, with nothing at `to`.
    Stopped,
}

impl From<Stopped> for GetError {
    fn from(_: Stopped) -> GetError {
        GetError::Stopped
    }
}

impl GetError {
    fn not_found(reason: Reason, path: &Path, why: String) -> GetError {
        GetError::Refused(
            RpcError::new(RpcError::NOT_FOUND, why)
                .because(reason)
                .path(path),
        )
    }

    fn invalid(reason: Reason, path: &Path, why: String) -> GetError {
        GetError::Refused(
            RpcError::new(RpcError::INVALID_PARAMS, why)
                .because(reason)
                .path(path),
        )
    }
}

/// A File as `files` lists it: its newest Version's size, and whether this
/// Device's Vault, the Store `vault`, holds that Version; and since when it is
/// in the Trash, if it is, and which of its Versions are out of reach. Worked
/// out for one File only, so a page costs its own Files' reads.
pub fn entry(view: &View, vault: StoreId, listed: Listed) -> fridrive_catalog::Result<FileEntry> {
    let newest = view.read(NewestOf(listed.file))?;
    let placeholder = match &newest {
        Some(newest) => view
            .read(HeldIn {
                store: vault,
                versions: vec![newest.version],
            })?
            .is_empty(),
        None => false,
    };
    let unreached = view.read(OutOfReachOf(listed.file))?;
    Ok(FileEntry {
        unreached: unreached.len() as u64,
        newest_unreached: (newest.as_ref())
            .is_some_and(|newest| unreached.iter().any(|(v, _)| *v == newest.version)),
        id: listed.file.to_string(),
        path: listed.path,
        changed_ms: newest.as_ref().map(|v| v.recorded_ms),
        size: newest.map_or(0, |v| v.size),
        placeholder,
        trashed_ms: view.read(Get(listed.file))?.and_then(|r| r.trashed_ms),
    })
}

/// Which File `get` writes out.
pub enum Which {
    /// The File at `path`, as `files` lists it; `held` is the File this
    /// Device last saw there, if any (see `at`).
    Path { path: PathBuf, held: Option<FileId> },
    /// The File with this id, as the client gave it.
    Id(String),
}

/// Writes the newest Version of the File `which` names, or the one with the
/// id `version`, to `to`. Stops on `op`'s cancel until `to` is there (see
/// the module docs).
pub async fn get(
    here: Here,
    which: Which,
    version: Option<String>,
    to: PathBuf,
    op: &Op,
) -> Result<Got, GetError> {
    let failed = |e: &dyn std::fmt::Display| GetError::Failed(e.to_string());
    let (file, path) = match which {
        Which::Path { path, held } => {
            let file = find(&here.catalog, &path, held)
                .map_err(|e| failed(&e))?
                .ok_or_else(|| {
                    GetError::not_found(
                        Reason::NoSuchFile,
                        &path,
                        format!("FriDrive has no File at {}", path.display()),
                    )
                })?;
            (file, path)
        }
        Which::Id(id) => {
            let no_file = || {
                GetError::Refused(
                    RpcError::new(RpcError::NOT_FOUND, "FriDrive has no File with that id")
                        .because(Reason::NoSuchFile),
                )
            };
            let file = id.parse::<FileId>().map_err(|_| no_file())?;
            let record = (here.catalog.read(Get(file)))
                .map_err(|e| failed(&e))?
                .ok_or_else(no_file)?;
            // Named in words by where it is, or else where its newest
            // Version was made.
            let path = match record.path {
                Some(path) => path,
                None => (here.catalog.read(Versions(file)))
                    .map_err(|e| failed(&e))?
                    .pop()
                    .map(|v| v.path)
                    .unwrap_or_default(),
            };
            (file, path)
        }
    };
    let mut versions = here.catalog.read(Versions(file)).map_err(|e| failed(&e))?;
    let chosen = match &version {
        None => versions.pop(),
        Some(id) => {
            let id = id.parse::<VersionId>().ok();
            versions.into_iter().find(|v| Some(v.version) == id)
        }
    }
    .ok_or_else(|| {
        let which = version.map_or("no Version".into(), |id| format!("no Version {id}"));
        GetError::not_found(
            Reason::NoSuchVersion,
            &path,
            format!("{} has {which}", path.display()),
        )
    })?;
    let stored: fridrive_vault::Version =
        serde_json::from_slice(&chosen.content).map_err(|e| failed(&e))?;
    free(&to)?;
    let placement = here
        .catalog
        .read(Placements)
        .map_err(|e| failed(&e))?
        .into_iter()
        .find(|p| p.version == chosen.version)
        .ok_or_else(|| failed(&"the Catalog has no Placement for this Version"))?;
    op.gate.until(wait_for_test(&to)).await?;
    // Held, whether that counts or not: once this Device was removed it does
    // not, and what stops this is then that it records nothing (`got`), not
    // that no Store holds the Version.
    let held = (here.catalog)
        .read(HeldIn {
            store: here.vault_store,
            versions: vec![chosen.version],
        })
        .map_err(|e| failed(&e))?;
    let (from, store) = if !held.is_empty() {
        (None, None)
    } else {
        let download = here
            .downloads
            .join(hex(&random::<8>().map_err(|e| failed(&e))?));
        op.tell(Step::Downloading, None, None);
        let downloaded =
            download_into_vault(&here, &placement, file, &stored, &download, Some(op)).await;
        let _ = std::fs::remove_file(&download);
        // Its chunks are kept until the Copy is recorded (or not).
        let (source, _written) = downloaded?;
        // The person asked for it: a Job keeping it here as a last resort
        // ends first, so the Copy is theirs and never released.
        let jobs = here.catalog.read(Jobs).map_err(|e| failed(&e))?;
        let mut facts: Vec<Fact> = (jobs.iter())
            .filter(|j| {
                j.kind
                    == JobKind::Copy {
                        version: chosen.version,
                        store: here.vault_store,
                    }
            })
            .map(|j| Fact::JobEnded { job: j.job })
            .collect();
        facts.push(Fact::CopyAdded {
            version: chosen.version,
            store: here.vault_store,
        });
        here.catalog
            .record(Origin::User, facts)
            .await
            .map_err(|e| failed(&e))?;
        match source {
            Source::Device(device) => (Some(device.to_string()), None),
            Source::Store(folder) => (None, Some(folder)),
        }
    };
    // Kept here as a last resort, as when this Vault already held it, or
    // its Job's worker recorded it while this downloaded: the person's now.
    // Checked in the same write, so a release recorded first leaves it
    // released, and not `was_kept`. Recorded before it is written out, so
    // no release of it starts meanwhile; should the writing fail, it only
    // stays.
    let was_kept =
        (here.catalog.got(chosen.version, here.vault_store).await).map_err(|e| failed(&e))?;
    let size = chosen.size;
    // Made only now, so it lives only while the Vault fills it.
    let aside = aside(&to)?;
    let got = async {
        // The Vault is locked for one chunk at a time, never while a slow
        // disk takes it.
        let (vault, aside_now, op_now) = (here.vault.clone(), aside.clone(), op.clone());
        op.tell(Step::Writing, Some(0), Some(size));
        let wrote = blocking(move || {
            let mut out = std::fs::OpenOptions::new().write(true).open(&aside_now)?;
            let mut chunks = lock(&vault).chunks(&stored).map_err(other)?;
            let mut written = 0u64;
            loop {
                if op_now.gate.is_cancelled() {
                    return Err(other("cancelled"));
                }
                let locked = lock(&vault);
                let chunk = chunks
                    .next(&locked)
                    .inspect_err(|_| crate::mover::doubt(&locked, chosen.version))
                    .map_err(other)?;
                drop(locked);
                let Some(chunk) = chunk else { break };
                std::io::Write::write_all(&mut out, &chunk)?;
                written += chunk.len() as u64;
                op_now.tell(Step::Writing, Some(written), Some(size));
            }
            if written != size {
                return Err(other("the Vault holds this Version at another size"));
            }
            out.sync_all()
        })
        .await;
        if op.gate.is_cancelled() {
            return Err(GetError::Stopped);
        }
        wrote.map_err(|e| failed(&e))?;
        // There whole from here on, whatever comes after.
        op.gate.commit()?;
        crate::folders::move_without_replacing(&aside, &to).map_err(|e| {
            // Taken while this ran.
            let reason = match e.kind() {
                std::io::ErrorKind::AlreadyExists => Reason::AlreadyExists,
                _ => Reason::CannotWrite,
            };
            GetError::invalid(reason, &to, format!("cannot write {}: {e}", to.display()))
        })?;
        Ok(Got {
            to: to.clone(),
            size: chosen.size,
            from,
            store,
            was_kept,
        })
    }
    .await;
    if got.is_err() {
        let _ = std::fs::remove_file(&aside);
    }
    got
}

/// For a test of a Job's worker keeping the Copy while `get` runs: while
/// the file `FRIDRIVE_TEST_GET_WAIT_FILE` names exists, `get` waits once it
/// has read where the Version is. `<to>.waiting` is there as long as it does,
/// and goes when it is let go or stopped (debug builds only).
async fn wait_for_test(to: &Path) {
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os("FRIDRIVE_TEST_GET_WAIT_FILE") {
        struct Waiting(PathBuf);
        impl Drop for Waiting {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = PathBuf::from(file);
        let _waiting = file.exists().then(|| {
            let mut waiting = to.as_os_str().to_owned();
            waiting.push(".waiting");
            let _ = std::fs::write(&waiting, b"");
            Waiting(waiting.into())
        });
        while file.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = to;
}

/// The File at `path` as given, or else as this Device resolves it: a
/// path another Device saved is found as `files` lists it, whatever this
/// Device's own folders look like.
fn find(catalog: &Catalog, path: &Path, held: Option<FileId>) -> Result<Option<FileId>, String> {
    if let Some(file) = at(catalog, path, held)? {
        return Ok(Some(file));
    }
    let resolved = fridrive_protocol::resolve(path)?;
    at(catalog, &resolved, held)
}

/// The File at `path` in the Library, as `files` lists it. Where a File
/// found on one Device waits beside another there (ADR 0011), it is the one
/// of the two this Device holds there, or held last, `held`.
pub fn at(catalog: &Catalog, path: &Path, held: Option<FileId>) -> Result<Option<FileId>, String> {
    let fail = |e: fridrive_catalog::Error| e.to_string();
    let first = catalog.read(FileAt(path.to_owned())).map_err(fail)?;
    let Some(held) = held.filter(|held| first.is_some_and(|first| first != *held)) else {
        return Ok(first);
    };
    let waiting = (catalog.read(ReviewQueue).map_err(fail)?.into_iter()).any(|q| {
        (q.file == held && Some(q.beside) == first) || (Some(q.file) == first && q.beside == held)
    });
    if !waiting {
        return Ok(first);
    }
    let path_of = |file| -> Result<Option<PathBuf>, String> {
        Ok(catalog.read(Get(file)).map_err(fail)?.and_then(|r| r.path))
    };
    let (ours, theirs) = (path_of(held)?, first.map(path_of).transpose()?.flatten());
    Ok(if ours.is_some() && ours == theirs {
        Some(held)
    } else {
        first
    })
}

/// Downloads `version` into `download`, as `get` does, without writing it
/// into the Vault: for the Mover, which writes it into transit packs and
/// puts them into a Store only another Device's Vault could fill (ADR
/// 0021), once `room_for` allows it. Returns what the Vault stores the
/// Version as, which the transit packs must make. Devices the Link finds
/// unreached, as one asleep, are not asked: their syncs keep trying
/// meanwhile, and once one goes through, so can this.
pub(crate) async fn fetch_for_transit(
    here: &Here,
    version: VersionId,
    download: &Path,
) -> Result<fridrive_vault::Version, String> {
    let fail = |e: &dyn std::fmt::Display| e.to_string();
    let recorded = (here
        .catalog
        .read(VersionById(version))
        .map_err(|e| fail(&e))?)
    .ok_or("the Catalog has no such Version")?;
    let stored: fridrive_vault::Version =
        serde_json::from_slice(&recorded.content).map_err(|e| fail(&e))?;
    let placement = (here
        .catalog
        .read(Placements)
        .map_err(|e| fail(&e))?
        .into_iter())
    .find(|p| p.version == version)
    .ok_or("the Catalog has no Placement for this Version")?;
    let unreached = here.links.unreached();
    let current = here.catalog.read(Devices).map_err(|e| fail(&e))?;
    let stores = here.catalog.read(Stores).map_err(|e| fail(&e))?;
    let worth = (stores.iter())
        .filter(|s| placement.stores.contains(&s.store) || placement.unmapped.contains(&s.store))
        .any(|s| match &s.kind {
            StoreKind::Vault { device, .. } => {
                current.contains(device) && !unreached.contains(device)
            }
            StoreKind::LocalDisk { device, .. } => *device == here.device,
            StoreKind::Proton { .. } => true,
        });
    if !worth {
        return Err("no Device holding it can be reached now".into());
    }
    match download_from(here, &placement, placement.file, &stored, download).await {
        Ok(_) => Ok(stored),
        Err(GetError::Refused(e)) => Err(e.message),
        Err(GetError::Unreachable(e) | GetError::Failed(e)) => Err(e),
        Err(GetError::Stopped) => Err("cancelled".into()),
    }
}

/// Downloads `version` into this Device's Vault, as `get` does for a
/// Placeholder, for the Mover, which keeps it there as a last resort
/// (ADR 0022), once `room_for` allows it, and records the Copy. The Vault
/// keeps its chunks while what this returns lives: until the Copy is
/// recorded.
pub(crate) async fn keep_in_vault(here: &Here, version: VersionId) -> Result<Written, String> {
    let fail = |e: &dyn std::fmt::Display| e.to_string();
    let recorded = (here.catalog.read(VersionById(version)))
        .map_err(|e| fail(&e))?
        .ok_or("the Catalog has no such Version")?;
    let stored: fridrive_vault::Version =
        serde_json::from_slice(&recorded.content).map_err(|e| fail(&e))?;
    let placement = (here
        .catalog
        .read(Placements)
        .map_err(|e| fail(&e))?
        .into_iter())
    .find(|p| p.version == version)
    .ok_or("the Catalog has no Placement for this Version")?;
    let download = download_path(here)?;
    let downloaded =
        download_into_vault(here, &placement, placement.file, &stored, &download, None).await;
    let _ = std::fs::remove_file(&download);
    match downloaded {
        Ok((_, written)) => Ok(written),
        Err(GetError::Refused(e)) => Err(e.message),
        Err(GetError::Unreachable(e) | GetError::Failed(e)) => Err(e),
        Err(GetError::Stopped) => Err("cancelled".into()),
    }
}

/// A new name for a download in `<home>/downloads/`.
pub(crate) fn download_path(here: &Here) -> Result<PathBuf, String> {
    Ok(here.downloads.join(hex(&random::<8>()?)))
}

/// The least share of the disk holding the Vault, in percent, that a
/// download for the Mover leaves free. `FRIDRIVE_KEEP_FREE_PERCENT`
/// overrides it.
const KEEP_FREE_PERCENT: u64 = 10;

/// Refuses a download of `size` bytes for the Mover that would leave the
/// disk holding the Vault with less than `KEEP_FREE_PERCENT` free, so it
/// never fills its disk for another Device's Versions. The download and its
/// transit pack each take `size` while it passes through; `waiting` bytes
/// are kept aside already for other Versions being fetched.
pub(crate) fn room_for(here: &Here, size: u64, waiting: u64) -> Result<(), NoRoom> {
    let keep = std::env::var("FRIDRIVE_KEEP_FREE_PERCENT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(KEEP_FREE_PERCENT)
        .min(100);
    let (total, free) = disk_of(&here.downloads).map_err(|e| NoRoom {
        short: 0,
        why: format!("cannot tell how much room the Vault's disk has: {e}"),
    })?;
    let needed = (size.saturating_mul(2))
        .saturating_add(waiting)
        .saturating_add(total / 100 * keep);
    if free < needed {
        return Err(NoRoom {
            short: needed - free,
            why: format!(
                "the Vault's disk would keep less than {keep}% free; it is not filled with \
                 Versions other Devices hold"
            ),
        });
    }
    Ok(())
}

/// Why there is no room for a download.
pub(crate) struct NoRoom {
    /// How many bytes less than there must be are free; 0 when not known.
    pub short: u64,
    pub why: String,
}

/// How many bytes the disk holding `downloads` has, and how many are free.
fn disk_of(downloads: &Path) -> std::io::Result<(u64, u64)> {
    // A disk of this many bytes with nothing on it but the Vault and what is
    // downloaded, for tests.
    if let Some(total) = crate::link::for_tests("FRIDRIVE_TEST_DISK_BYTES") {
        fn used(path: &Path) -> u64 {
            let Ok(entries) = std::fs::read_dir(path) else {
                return std::fs::symlink_metadata(path).map_or(0, |m| m.len());
            };
            entries.flatten().map(|e| used(&e.path())).sum()
        }
        let total = total as u64;
        let used = used(&downloads.with_file_name("vault")) + used(downloads);
        return Ok((total, total.saturating_sub(used)));
    }
    let disk = rustix::fs::statvfs(downloads)?;
    let block = disk.f_frsize.max(1);
    Ok((
        disk.f_blocks.saturating_mul(block),
        disk.f_bavail.saturating_mul(block),
    ))
}

/// Downloads `placement`'s Version, which the Vault stores as `stored`,
/// into `download` from the first Store or approved Device that holds it
/// and can be reached, then into this Device's Vault, checking it makes
/// `stored`. Returns where it came from, and what keeps its chunks in the
/// Vault until the caller has recorded the Copy.
async fn download_into_vault(
    here: &Here,
    placement: &Placement,
    file: FileId,
    stored: &fridrive_vault::Version,
    download: &Path,
    op: Option<&Op>,
) -> Result<(Source, Written), GetError> {
    let failed = |e: &dyn std::fmt::Display| GetError::Failed(e.to_string());
    let source = match op {
        Some(op) => {
            downloaded_unless_cancelled(here, placement, file, stored, download, op).await?
        }
        None => download_from(here, placement, file, stored, download).await?,
    };
    let (vault, download, key) = (
        here.vault.clone(),
        download.to_owned(),
        stored.key().clone(),
    );
    let written = blocking(move || {
        let content = std::fs::File::open(&download)?;
        let written = lock(&vault).write(&key, content).map_err(other)?;
        Ok(Written::new(vault, written))
    })
    .await
    .map_err(|e| failed(&e))?;
    // What the Vault wrote for other contents is recorded nowhere, and
    // stays unreferenced in the Vault, as for a read that turned out stale.
    if written.version.as_ref() != Some(stored) {
        written.discard();
        let from = match &source {
            Source::Device(device) => format!("Device {device}"),
            Source::Store(folder) => format!("The Store {}", folder.display()),
        };
        return Err(GetError::Failed(format!(
            "{from} gave other contents than the Version recorded; nothing was written"
        )));
    }
    // Recorded by the caller as this Version's Copy, or not at all.
    written.recorded(placement.version);
    Ok((source, written))
}

/// A Version just written into the Vault, whose chunks the Vault keeps
/// until this is dropped (`Vault::settle`): drop it once the Catalog has
/// recorded the Version or its Copy, or may have. Say first under which
/// Version id it is recorded (`recorded`), so the Vault can free its
/// chunks once it is let go; one the Catalog will surely never record is
/// `discard`ed.
pub(crate) struct Written {
    vault: Arc<Mutex<Vault>>,
    version: Option<fridrive_vault::Version>,
}

impl Written {
    pub(crate) fn new(vault: Arc<Mutex<Vault>>, version: fridrive_vault::Version) -> Written {
        Written {
            vault,
            version: Some(version),
        }
    }

    /// Says this write is recorded, or about to be, as Version `id` or its
    /// Copy held here (`Vault::recorded`). One that cannot be said keeps
    /// its chunks for good, costing space, never data.
    pub(crate) fn recorded(&self, id: VersionId) {
        let Some(version) = &self.version else {
            return;
        };
        if let Err(e) = lock(&self.vault).recorded(id.0, version) {
            eprintln!("fridrive-agent: Version {id} keeps its chunks in the Vault for good: {e}");
        }
    }

    /// Says nothing records this write as a Version or Copy held here, so
    /// it never keeps its chunks from being forgotten (`Vault::discard`).
    /// One that cannot be said keeps them, costing space, never data.
    pub(crate) fn discard(mut self) {
        let Some(version) = self.version.take() else {
            return;
        };
        let mut vault = lock(&self.vault);
        if let Err(e) = vault.discard(&version) {
            vault.settle(&version);
            eprintln!("fridrive-agent: a read not recorded keeps its chunks in the Vault: {e}");
        }
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        if let Some(version) = &self.version {
            lock(&self.vault).settle(version);
        }
    }
}

/// `download_from`, unless `op` is cancelled first. The download goes on,
/// on a task of its own, until whatever it runs ends (a read from a Store
/// runs on a thread nothing can stop), and only then is `download`, the
/// Agent's own, removed, so no read made after the cancel leaves it there.
async fn downloaded_unless_cancelled(
    here: &Here,
    placement: &Placement,
    file: FileId,
    stored: &fridrive_vault::Version,
    download: &Path,
    op: &Op,
) -> Result<Source, GetError> {
    let (here, placement, stored, path) = (
        here.clone(),
        placement.clone(),
        stored.clone(),
        download.to_owned(),
    );
    let mut downloading =
        tokio::spawn(async move { download_from(&here, &placement, file, &stored, &path).await });
    tokio::select! {
        biased;
        () = op.gate.cancelled() => {
            let download = download.to_owned();
            tokio::spawn(async move {
                let _ = downloading.await;
                let _ = std::fs::remove_file(&download);
            });
            Err(GetError::Stopped)
        }
        done = &mut downloading => done.map_err(|e| GetError::Failed(e.to_string()))?,
    }
}

/// Downloads `placement`'s Version, which the Vault stores as `stored`,
/// into `download` from the first Store or approved Device that holds it
/// and can be reached. Returns where it came from.
async fn download_from(
    here: &Here,
    placement: &Placement,
    file: FileId,
    stored: &fridrive_vault::Version,
    download: &Path,
) -> Result<Source, GetError> {
    let mut why = Vec::new();
    for near in [true, false] {
        let read = read_from_stores(here, placement, stored, download, near, &mut why).await?;
        if let Some(folder) = read {
            return Ok(Source::Store(folder));
        }
        if near && let Some(device) = fetch(here, placement, file, download, &mut why).await? {
            return Ok(Source::Device(device));
        }
    }
    Err(GetError::Unreachable(match why.is_empty() {
        true => "no Device's Vault or Store this Device reaches holds this Version".into(),
        false => format!(
            "no Store or Device holding this Version could give it: {}",
            why.join("; ")
        ),
    }))
}

/// Reads `placement`'s Version, which the Vault stores as `stored`, into
/// `download` from the first Store this Device reaches that holds a Copy
/// of it and can be read; returns its folder. `near` picks the local-disk
/// Stores, else the Proton Drive ones, whose packs come over the internet:
/// this Device's own, and another Device's whose folder's marker this
/// Device's CLI reads. Why each Store tried could not give it is added to
/// `why`.
async fn read_from_stores(
    here: &Here,
    placement: &Placement,
    stored: &fridrive_vault::Version,
    download: &Path,
    near: bool,
    why: &mut Vec<String>,
) -> Result<Option<PathBuf>, GetError> {
    let stores = (here.catalog.read(Stores)).map_err(|e| GetError::Failed(e.to_string()))?;
    // Those whose Device was removed count for nothing, but may still read,
    // as from the Proton Store a Library is recovered from (ADR 0023).
    let unreached = (here.catalog.read(Unreached)).map_err(|e| GetError::Failed(e.to_string()))?;
    // One waiting for its Catalog Copy too: it reads while its map is
    // there (#197).
    let holders = (stores.into_iter())
        .filter(|s| {
            placement.stores.contains(&s.store)
                || placement.unmapped.contains(&s.store)
                || unreached.contains(&(placement.version, s.store))
        })
        .filter_map(|s| match s.kind {
            StoreKind::LocalDisk { device, path } if near && device == here.device => {
                let store = local_disk(&here.library, s.store, path.clone());
                Some((Reached::Disk(store), path, true))
            }
            StoreKind::Proton { device, folder } if !near => {
                let id = marker(&here.library, s.store);
                let store = ProtonDrive::open(proton_cli(), &folder, &id);
                Some((Reached::Proton(store), folder.into(), device == here.device))
            }
            _ => None,
        });
    for (store, folder, own) in holders {
        let (key, stored, download) = (here.library_key, stored.clone(), download.to_owned());
        let read = blocking(move || {
            // Another Device's Store only once its marker shows this
            // Device's CLI reaches that very Store.
            if !own {
                store.reach().map_err(other)?;
            }
            let found = catalog_copies(&store, &key).map_err(other)?;
            let maps: Vec<_> = found.copies.into_iter().map(|c| c.map).collect();
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&download)?;
            let pack = |name: &str| {
                let name = PackName::new(name).map_err(|e| e.to_string())?;
                store.get(&name).map_err(|e| e.to_string())
            };
            fridrive_vault::read_packed(&key, &stored, &maps, pack, &mut out).map_err(other)?;
            out.sync_all()
        })
        .await;
        match read {
            Ok(()) => return Ok(Some(folder)),
            Err(e) => why.push(format!("the Store {}: {e}", folder.display())),
        }
    }
    Ok(None)
}

/// Downloads `placement`'s Version into `download`, from the first approved
/// Device whose Vault holds it and can be reached; returns that Device, if
/// any. Why each Device tried could not give it is added to `why`.
async fn fetch(
    here: &Here,
    placement: &Placement,
    file: FileId,
    download: &Path,
    why: &mut Vec<String>,
) -> Result<Option<DeviceId>, GetError> {
    let failed = |e: &dyn std::fmt::Display| GetError::Failed(e.to_string());
    let stores = here.catalog.read(Stores).map_err(|e| failed(&e))?;
    let approved = here.catalog.read(Devices).map_err(|e| failed(&e))?;
    let size = here
        .catalog
        .read(Versions(file))
        .map_err(|e| failed(&e))?
        .into_iter()
        .find(|v| v.version == placement.version)
        .map(|v| v.size)
        .ok_or_else(|| failed(&"the Catalog has no such Version"))?;
    let holders: Vec<DeviceId> = stores
        .into_iter()
        .filter(|s| placement.stores.contains(&s.store))
        .filter_map(|s| match s.kind {
            StoreKind::Vault { device, .. } => Some(device),
            StoreKind::LocalDisk { .. } | StoreKind::Proton { .. } => None,
        })
        .filter(|device| approved.contains(device))
        .collect();
    for device in holders {
        let out = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(download)
            .await;
        let mut out = out.map_err(|e| GetError::Failed(e.to_string()))?;
        let fetched = here
            .links
            .fetch(device, file, placement.version, size, &mut out)
            .await;
        let synced = out.sync_all().await;
        match (fetched, synced) {
            (Ok(()), Ok(())) => return Ok(Some(device)),
            (Err(e), _) => why.push(format!("Device {device}: {e}")),
            (_, Err(e)) => return Err(GetError::Failed(e.to_string())),
        }
    }
    Ok(None)
}

/// Refuses a `to` that is not an absolute path naming nothing yet in a
/// folder that exists.
fn free(to: &Path) -> Result<(), GetError> {
    let invalid = |reason, why: String| GetError::invalid(reason, to, why);
    if !to.is_absolute() {
        let why = format!("{} is not an absolute path", to.display());
        return Err(invalid(Reason::NotAbsolute, why));
    }
    match std::fs::symlink_metadata(to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            let why = format!("{} already exists", to.display());
            return Err(invalid(Reason::AlreadyExists, why));
        }
        Err(e) => {
            let why = format!("cannot look at {}: {e}", to.display());
            return Err(invalid(Reason::CannotOpen, why));
        }
    }
    let (Some(folder), Some(_)) = (to.parent(), to.file_name()) else {
        return Err(invalid(
            Reason::NamesNoFile,
            format!("{} names no file", to.display()),
        ));
    };
    if !folder.is_dir() {
        let why = format!("{} is not a folder", folder.display());
        return Err(GetError::invalid(Reason::NotAFolder, folder, why));
    }
    Ok(())
}

/// A new, empty file beside `to`, once `free` allows it. Its name ends in
/// `GET_SUFFIX`, so a watched folder never records it and removes one an
/// Agent stopped midway left behind.
fn aside(to: &Path) -> Result<PathBuf, GetError> {
    free(to)?;
    let (Some(folder), Some(name)) = (to.parent(), to.file_name()) else {
        let why = format!("{} names no file", to.display());
        return Err(GetError::invalid(Reason::NamesNoFile, to, why));
    };
    let random = random::<8>().map_err(GetError::Failed)?;
    let mut aside = b".".to_vec();
    aside.extend_from_slice(name.as_bytes());
    aside.extend_from_slice(format!(".{}{GET_SUFFIX}", hex(&random)).as_bytes());
    let aside = folder.join(std::ffi::OsStr::from_bytes(&aside));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&aside)
        .map_err(|e| {
            let why = format!("cannot write in {}: {e}", folder.display());
            GetError::invalid(Reason::CannotWrite, folder, why)
        })?;
    Ok(aside)
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness available: {e}"))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(std::io::Error::other)?
}

fn lock(vault: &Mutex<Vault>) -> std::sync::MutexGuard<'_, Vault> {
    vault.lock().unwrap_or_else(|p| p.into_inner())
}

fn other(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}
