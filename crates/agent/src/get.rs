//! Files on this Device and Placeholders: `files` lists every File, and
//! `get` writes one out, downloading it first when it is a Placeholder.
//!
//! A File is a Placeholder on a Device whose Vault holds no Copy of its
//! newest Version. `get` downloads that Version from a Device whose Vault
//! holds it, writes it into this Device's Vault and records the Copy there,
//! so it is a Placeholder here no more. The contents are written into the
//! Vault under the File's own key, which makes the same chunks and the same
//! Version on every Device; anything else that arrives is refused.
//!
//! A download goes into `<home>/downloads/`, the Agent's own, and from
//! there into the Vault; it is removed whatever happens, and anything left
//! there when the Agent stopped is removed when it starts. Only contents
//! the Vault gives back, so checked, reach `to`: through a file beside it,
//! renamed into place once whole, and never over anything already at `to`.

use std::collections::HashMap;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fridrive_catalog::{
    Catalog, DeviceId, Devices, Fact, FileAt, FileId, Files, Origin, Placement, Placements,
    StoreId, StoreKind, Stores, Versions,
};
use fridrive_protocol::{FileEntry, Got};
use fridrive_vault::Vault;

use crate::folders::GET_SUFFIX;
use crate::link::Links;

/// What `files` and `get` need from the Library.
pub struct Here {
    pub catalog: Arc<Catalog>,
    pub links: Links,
    pub vault: Arc<Mutex<Vault>>,
    pub vault_store: StoreId,
    /// Where downloads wait to be written into the Vault.
    pub downloads: PathBuf,
}

pub enum GetError {
    NotFound(String),
    Invalid(String),
    Unreachable(String),
    Failed(String),
}

/// Every File at a path and out of the Trash, by path.
pub fn files(here: &Here) -> fridrive_catalog::Result<Vec<FileEntry>> {
    // Placements come in the order Versions were recorded, so the last one
    // seen for a File is its newest Version's.
    let newest: HashMap<FileId, Placement> = here
        .catalog
        .read(Placements)?
        .into_iter()
        .map(|p| (p.file, p))
        .collect();
    let mut entries = Vec::new();
    for listed in here.catalog.read(Files)? {
        let size = here
            .catalog
            .read(Versions(listed.file))?
            .last()
            .map_or(0, |v| v.size);
        entries.push(FileEntry {
            path: listed.path,
            size,
            placeholder: newest
                .get(&listed.file)
                .is_some_and(|p| !p.stores.contains(&here.vault_store)),
        });
    }
    Ok(entries)
}

/// Writes the newest Version of the File at `path` to `to`.
pub async fn get(here: Here, path: PathBuf, to: PathBuf) -> Result<Got, GetError> {
    let failed = |e: &dyn std::fmt::Display| GetError::Failed(e.to_string());
    let file = find(&here.catalog, &path)
        .map_err(|e| failed(&e))?
        .ok_or_else(|| GetError::NotFound(format!("FriDrive has no File at {}", path.display())))?;
    let newest = here
        .catalog
        .read(Versions(file))
        .map_err(|e| failed(&e))?
        .pop()
        .ok_or_else(|| GetError::NotFound(format!("{} has no Version", path.display())))?;
    let stored: fridrive_vault::Version =
        serde_json::from_slice(&newest.content).map_err(|e| failed(&e))?;
    free(&to)?;
    let placement = here
        .catalog
        .read(Placements)
        .map_err(|e| failed(&e))?
        .into_iter()
        .find(|p| p.version == newest.version)
        .ok_or_else(|| failed(&"the Catalog has no Placement for this Version"))?;
    let from = if placement.stores.contains(&here.vault_store) {
        None
    } else {
        let download = here
            .downloads
            .join(hex(&random::<8>().map_err(|e| failed(&e))?));
        let downloaded = download_into_vault(&here, &placement, file, &stored, &download).await;
        let _ = std::fs::remove_file(&download);
        let device = downloaded?;
        here.catalog
            .record(
                Origin::User,
                vec![Fact::CopyAdded {
                    version: newest.version,
                    store: here.vault_store,
                }],
            )
            .await
            .map_err(|e| failed(&e))?;
        Some(device.to_string())
    };
    let size = newest.size;
    // Made only now, so it lives only while the Vault fills it.
    let aside = aside(&to)?;
    let got = async {
        // The Vault is locked for one chunk at a time, never while a slow
        // disk takes it.
        let (vault, aside_now) = (here.vault.clone(), aside.clone());
        blocking(move || {
            let mut out = std::fs::OpenOptions::new().write(true).open(&aside_now)?;
            let mut chunks = lock(&vault).chunks(&stored).map_err(other)?;
            let mut written = 0u64;
            loop {
                let chunk = chunks.next(&lock(&vault)).map_err(other)?;
                let Some(chunk) = chunk else { break };
                std::io::Write::write_all(&mut out, &chunk)?;
                written += chunk.len() as u64;
            }
            if written != size {
                return Err(other("the Vault holds this Version at another size"));
            }
            out.sync_all()
        })
        .await
        .map_err(|e| failed(&e))?;
        crate::folders::move_without_replacing(&aside, &to)
            .map_err(|e| GetError::Invalid(format!("cannot write {}: {e}", to.display())))?;
        Ok(Got {
            to: to.clone(),
            size: newest.size,
            from,
        })
    }
    .await;
    if got.is_err() {
        let _ = std::fs::remove_file(&aside);
    }
    got
}

/// The File at `path` as given, or else as this Device resolves it: a
/// path another Device saved is found as `files` lists it, whatever this
/// Device's own folders look like.
fn find(catalog: &Catalog, path: &Path) -> Result<Option<FileId>, String> {
    if let Some(file) = catalog
        .read(FileAt(path.to_owned()))
        .map_err(|e| e.to_string())?
    {
        return Ok(Some(file));
    }
    let resolved = fridrive_protocol::resolve(path)?;
    catalog.read(FileAt(resolved)).map_err(|e| e.to_string())
}

/// Downloads `placement`'s Version, which the Vault stores as `stored`,
/// into `download` from the first approved Device whose Vault holds it and
/// can be reached, then into this Device's Vault, checking it makes
/// `stored`. Returns that Device.
async fn download_into_vault(
    here: &Here,
    placement: &Placement,
    file: FileId,
    stored: &fridrive_vault::Version,
    download: &Path,
) -> Result<DeviceId, GetError> {
    let failed = |e: &dyn std::fmt::Display| GetError::Failed(e.to_string());
    let device = fetch(here, placement, file, download).await?;
    let (vault, download, key) = (
        here.vault.clone(),
        download.to_owned(),
        stored.key().clone(),
    );
    let written = blocking(move || {
        let content = std::fs::File::open(&download)?;
        lock(&vault).write(&key, content).map_err(other)
    })
    .await
    .map_err(|e| failed(&e))?;
    // What the Vault wrote for other contents stays there unreferenced,
    // as for a read that turned out stale, until the Vault learns to drop
    // chunks no Version uses.
    if written != *stored {
        return Err(GetError::Failed(format!(
            "Device {device} sent other contents than the Version recorded; \
             nothing was written"
        )));
    }
    Ok(device)
}

/// Downloads `placement`'s Version into `download`, from the first approved
/// Device whose Vault holds it and can be reached; returns that Device.
async fn fetch(
    here: &Here,
    placement: &Placement,
    file: FileId,
    download: &Path,
) -> Result<DeviceId, GetError> {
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
            StoreKind::LocalDisk { .. } => None,
        })
        .filter(|device| approved.contains(device))
        .collect();
    if holders.is_empty() {
        return Err(GetError::Unreachable(
            "no Device's Vault holds this Version".into(),
        ));
    }
    let mut why = Vec::new();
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
            (Ok(()), Ok(())) => return Ok(device),
            (Err(e), _) => why.push(format!("Device {device}: {e}")),
            (_, Err(e)) => return Err(GetError::Failed(e.to_string())),
        }
    }
    Err(GetError::Unreachable(format!(
        "no Device holding this Version could give it: {}",
        why.join("; ")
    )))
}

/// Refuses a `to` that is not an absolute path naming nothing yet in a
/// folder that exists.
fn free(to: &Path) -> Result<(), GetError> {
    let invalid = |why: String| GetError::Invalid(why);
    if !to.is_absolute() {
        return Err(invalid(format!("{} is not an absolute path", to.display())));
    }
    match std::fs::symlink_metadata(to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(invalid(format!("{} already exists", to.display()))),
        Err(e) => return Err(invalid(format!("cannot look at {}: {e}", to.display()))),
    }
    let (Some(folder), Some(_)) = (to.parent(), to.file_name()) else {
        return Err(invalid(format!("{} names no file", to.display())));
    };
    if !folder.is_dir() {
        return Err(invalid(format!("{} is not a folder", folder.display())));
    }
    Ok(())
}

/// A new, empty file beside `to`, once `free` allows it. Its name ends in
/// `GET_SUFFIX`, so a watched folder never records it and removes one an
/// Agent stopped midway left behind.
fn aside(to: &Path) -> Result<PathBuf, GetError> {
    let invalid = |why: String| GetError::Invalid(why);
    free(to)?;
    let (Some(folder), Some(name)) = (to.parent(), to.file_name()) else {
        return Err(invalid(format!("{} names no file", to.display())));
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
        .map_err(|e| invalid(format!("cannot write in {}: {e}", folder.display())))?;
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
