//! Has the Vault forget the Versions this Device let go of in it (ADR
//! 0025) while holding it only briefly.
//!
//! Every other Version the Catalog knows is kept, whatever its File, as
//! Files added beside one another share a key and so chunks (ADR 0011).
//! Reading them all takes long on a large Library, so it is done first,
//! with the Vault free ([`read`]): only the chunks they share with the
//! Versions let go are kept in memory. Then, with the Vault held
//! ([`finish`]), what may have changed meanwhile is read again: whether
//! the Device stopped, the Jobs open, which Versions let go are held here
//! again or lost by another Device's word, and the Versions recorded since,
//! found by their ids alone. A Version written meanwhile is either
//! recorded by then, and so read again, or not settled yet, and so kept by
//! the Vault itself.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use fridrive_catalog::{
    AllVersions, Catalog, DeviceId, HeldIn, JobKind, Jobs, LostByAnother, Removed, StoreId,
    StoreRecord, Stores, VersionById, VersionId, VersionIds,
};
use fridrive_vault::{Forgetting, Forgot, Vault, Version};

/// The Versions read from the Catalog a page at a time.
const PAGE: u32 = 1_000;

/// This Device, as forgetting in its Vault needs it.
pub(crate) struct ThisDevice<'a> {
    pub catalog: &'a Catalog,
    pub vault: &'a Mutex<Vault>,
    pub device: DeviceId,
    /// The Store that is this Device's Vault.
    pub vault_store: StoreId,
    /// Whether a Store other than the Vault is one this Device puts packs
    /// into, so a worker of its may be putting one of the Vault's now.
    pub reaches: &'a dyn Fn(&StoreRecord) -> bool,
}

/// What forgetting did.
#[derive(Debug)]
pub(crate) struct Forgotten {
    pub forgot: Forgot,
    /// The Versions let go that leave the list: forgotten, or held here
    /// again.
    pub done: HashSet<VersionId>,
}

/// What [`read`] found with the Vault free.
pub(crate) struct Read {
    /// Versions let go, held here again.
    again: HashSet<VersionId>,
    /// Versions let go to forget, as far as was read.
    gone: HashSet<VersionId>,
    plan: Forgetting,
    /// The id of every Version read.
    seen: HashSet<VersionId>,
}

/// Forgets the Versions of `let_go` it may: [`read`], then [`finish`].
/// `None` on a Device that stopped (ADR 0010) or was removed.
pub(crate) fn forget(
    here: &ThisDevice,
    let_go: &HashSet<VersionId>,
) -> Result<Option<Forgotten>, String> {
    match read(here, let_go)? {
        Waiting::Stopped => Ok(None),
        Waiting::Nothing(again) => Ok(Some(Forgotten {
            forgot: Forgot::default(),
            done: again,
        })),
        Waiting::Read(read) => finish(here, *read),
    }
}

/// What [`read`] leaves to do.
pub(crate) enum Waiting {
    Stopped,
    /// Nothing to forget now; these are held here again.
    Nothing(HashSet<VersionId>),
    Read(Box<Read>),
}

/// Reads the Catalog with the Vault free, but for a moment to start
/// forgetting.
pub(crate) fn read(here: &ThisDevice, let_go: &HashSet<VersionId>) -> Result<Waiting, String> {
    let catalog = here.catalog;
    if stopped(here)? {
        return Ok(Waiting::Stopped);
    }
    let held = (catalog.read(HeldIn {
        store: here.vault_store,
        versions: let_go.iter().copied().collect(),
    }))
    .map_err(fail)?;
    let (busy, lost) = (busy(here)?, lost_by_another(here)?);
    // Held here again, as when `fri get` brought it back, it is no longer
    // let go. One a worker may be putting, or that another Device's word
    // last says lost, waits on the list: this Device may record it again
    // (`held_again`).
    let again: HashSet<VersionId> = let_go.intersection(&held).copied().collect();
    let gone: HashSet<VersionId> = (let_go.iter().copied())
        .filter(|v| !held.contains(v) && !busy.contains(v) && !lost.contains(v))
        .collect();
    if gone.is_empty() {
        return Ok(Waiting::Nothing(again));
    }
    let mut known = HashMap::new();
    for v in &gone {
        if let Some(recorded) = catalog.read(VersionById(*v)).map_err(fail)? {
            known.insert(*v, parsed(*v, &recorded.content)?);
        }
    }
    // Each by its id: two Versions with the same contents are two, and one
    // let go again after a crash is the same one (ADR 0025).
    let dropped: Vec<([u8; 16], Version)> = (known.iter())
        .map(|(v, version)| (v.0, version.clone()))
        .collect();
    let mut plan = (lock(here.vault).forgetting(&dropped)).map_err(|e| e.to_string())?;
    // Every other Version the Catalog knows is kept, whatever its File: a
    // Version held here, lost by another Device's word, or nowhere at all
    // costs only space.
    let mut seen = HashSet::new();
    let mut after = None;
    loop {
        let page = (catalog.read(AllVersions { after, limit: PAGE })).map_err(fail)?;
        for recorded in &page {
            seen.insert(recorded.version);
            if !gone.contains(&recorded.version) {
                let version = parsed(recorded.version, &recorded.content)?;
                plan.keep(&version).map_err(|e| e.to_string())?;
            }
        }
        match page.last() {
            Some(last) if page.len() == PAGE as usize => after = Some(last.version),
            _ => break,
        }
    }
    Ok(Waiting::Read(Box::new(Read {
        again,
        gone,
        plan,
        seen,
    })))
}

/// Holds the Vault, reads again what may have changed since `read`, and
/// forgets. `None` on a Device that stopped or was removed meanwhile.
pub(crate) fn finish(here: &ThisDevice, read: Read) -> Result<Option<Forgotten>, String> {
    let Read {
        mut again,
        gone,
        mut plan,
        seen,
    } = read;
    let catalog = here.catalog;
    let mut vault = lock(here.vault);
    if stopped(here)? {
        return Ok(None);
    }
    let held = (catalog.read(HeldIn {
        store: here.vault_store,
        versions: gone.iter().chain(&again).copied().collect(),
    }))
    .map_err(fail)?;
    let (busy, lost) = (busy(here)?, lost_by_another(here)?);
    // Held here now: one held when read but let go again since stays on
    // the list.
    again = held.clone();
    let mut still = HashSet::new();
    for v in gone {
        if !held.contains(&v) && !busy.contains(&v) && !lost.contains(&v) {
            still.insert(v);
        } else {
            // Held again, being put, or lost by another's word since: kept,
            // and not let go.
            plan.spare(v.0);
        }
    }
    // Recorded since, by this Device or another.
    for v in (catalog.read(VersionIds).map_err(fail)?).difference(&seen) {
        if let Some(recorded) = catalog.read(VersionById(*v)).map_err(fail)? {
            plan.keep(&parsed(*v, &recorded.content)?)
                .map_err(|e| e.to_string())?;
        }
    }
    let mut busy_versions = Vec::new();
    for v in &busy {
        let recorded = (catalog.read(VersionById(*v)).map_err(fail)?)
            .ok_or("the Catalog has no such Version")?;
        busy_versions.push(parsed(*v, &recorded.content)?);
    }
    let forgot = (vault.forget(plan, &busy_versions)).map_err(|e| e.to_string())?;
    drop(vault);
    // Forgotten, unless a read held some back: they wait for the next try.
    if !forgot.waiting {
        again.extend(still);
    }
    Ok(Some(Forgotten {
        forgot,
        done: again,
    }))
}

fn stopped(here: &ThisDevice) -> Result<bool, String> {
    let removed = here.catalog.read(Removed).map_err(fail)?;
    Ok(here.catalog.stopped().map_err(fail)?.is_some() || removed.contains(&here.device))
}

/// The Versions with a Job open in one of this Device's Stores, whose
/// packs a worker may be putting.
fn busy(here: &ThisDevice) -> Result<HashSet<VersionId>, String> {
    let stores = here.catalog.read(Stores).map_err(fail)?;
    let mine: HashSet<StoreId> = (stores.iter())
        .filter(|s| (here.reaches)(s))
        .map(|s| s.store)
        .chain([here.vault_store])
        .collect();
    Ok((here.catalog.read(Jobs).map_err(fail)?.iter())
        .filter_map(|j| {
            let JobKind::Copy { version, store } = j.kind;
            mine.contains(&store).then_some(version)
        })
        .collect())
}

/// Lost here by another Device's word last, as a recovery's.
fn lost_by_another(here: &ThisDevice) -> Result<HashSet<VersionId>, String> {
    Ok((here.catalog.read(LostByAnother {
        store: here.vault_store,
        device: here.device,
    }))
    .map_err(fail)?
    .into_iter()
    .collect())
}

fn parsed(v: VersionId, content: &[u8]) -> Result<Version, String> {
    serde_json::from_slice(content).map_err(|e| format!("Version {v} cannot be read: {e}"))
}

fn fail(e: fridrive_catalog::Error) -> String {
    e.to_string()
}

fn lock(vault: &Mutex<Vault>) -> MutexGuard<'_, Vault> {
    vault
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use fridrive_catalog::{
        Db, DeviceKey, Fact, FileId, JobId, LibraryId, Origin, Placements, StoreKind, SystemClock,
        Versions,
    };
    use fridrive_vault::FileKey;

    use super::*;

    const LIBRARY_KEY: [u8; 32] = [5; 32];

    /// A Device with an empty Catalog and Vault; a disk Store of its own,
    /// and one of another Device's.
    struct World {
        catalog: Catalog,
        vault: Mutex<Vault>,
        device: DeviceId,
        store: StoreId,
        disk: StoreId,
        others: StoreId,
        reaches: Box<dyn Fn(&StoreRecord) -> bool>,
    }

    impl World {
        async fn new(dir: &Path) -> World {
            World::with(dir, Db::Memory).await
        }

        /// A World whose Catalog is kept in `db`.
        async fn with(dir: &Path, db: Db) -> World {
            let key = DeviceKey::from_bytes(&[7; 32]);
            let device = key.device();
            let catalog = World::catalog(db);
            let vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
            let (store, disk, others) = (StoreId::new(), StoreId::new(), StoreId::new());
            let other = DeviceKey::from_bytes(&[8; 32]).device();
            let disk_of = |device, path: &str| StoreKind::LocalDisk {
                device,
                path: PathBuf::from(path),
            };
            let facts = vec![
                Fact::StoreAdded {
                    store,
                    kind: StoreKind::Vault {
                        device,
                        vault: vault.id(),
                    },
                },
                Fact::StoreAdded {
                    store: disk,
                    kind: disk_of(device, "/media/a"),
                },
                Fact::StoreAdded {
                    store: others,
                    kind: disk_of(other, "/media/b"),
                },
            ];
            catalog.record(Origin::User, facts).await.unwrap();
            World {
                catalog,
                vault: Mutex::new(vault),
                device,
                store,
                disk,
                others,
                reaches: Box::new(move |s: &StoreRecord| s.kind.device() == device),
            }
        }

        fn catalog(db: Db) -> Catalog {
            let key = DeviceKey::from_bytes(&[7; 32]);
            Catalog::open(db, LibraryId([4; 16]), key, Arc::new(SystemClock)).unwrap()
        }

        fn here(&self) -> ThisDevice<'_> {
            ThisDevice {
                catalog: &self.catalog,
                vault: &self.vault,
                device: self.device,
                vault_store: self.store,
                reaches: &*self.reaches,
            }
        }

        async fn record(&self, facts: Vec<Fact>) {
            self.catalog.record(Origin::User, facts).await.unwrap();
        }

        /// A new File at `path`.
        async fn file(&self, path: &str) -> FileId {
            let file = FileId::new();
            (self.record(vec![Fact::FileAdded {
                file,
                path: PathBuf::from(path),
            }]))
            .await;
            file
        }

        /// Saves `content` as a Version of `file` under `key`, held in the
        /// Vault, as a watched folder does: written, recorded, settled.
        async fn save(&self, file: FileId, key: &FileKey, content: &[u8]) -> (VersionId, Version) {
            let written = lock(&self.vault).write(key, content).unwrap();
            let version = VersionId::new();
            (self.record(vec![
                Fact::VersionAdded {
                    file,
                    version,
                    path: PathBuf::from("/saved"),
                    content: serde_json::to_vec(&written).unwrap(),
                    size: content.len() as u64,
                    modified_ms: 1,
                },
                Fact::CopyAdded {
                    version,
                    store: self.store,
                },
            ]))
            .await;
            let mut vault = lock(&self.vault);
            vault.recorded(version.0, &written).unwrap();
            vault.settle(&written);
            drop(vault);
            (version, written)
        }

        /// This Device lets `version` go from its Vault.
        async fn release(&self, version: VersionId) {
            (self.record(vec![Fact::CopyLost {
                version,
                store: self.store,
            }]))
            .await;
        }

        fn reads(&self, version: &Version) -> Option<Vec<u8>> {
            let mut out = Vec::new();
            lock(&self.vault).read(version, &mut out).ok().map(|_| out)
        }
    }

    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        let mut out: Vec<u8> = (0..len.div_ceil(8))
            .flat_map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x.to_le_bytes()
            })
            .collect();
        out.truncate(len);
        out
    }

    /// Forgetting as the Mover did before #160: everything read again with
    /// the Vault held, every Version of every File placed kept.
    fn as_before(
        here: &ThisDevice,
        let_go: &HashSet<VersionId>,
    ) -> Result<Option<Forgotten>, String> {
        let catalog = here.catalog;
        let mut vault = lock(here.vault);
        if stopped(here)? {
            return Ok(None);
        }
        let placements = catalog.read(Placements).map_err(fail)?;
        let held: HashSet<VersionId> = (placements.iter())
            .filter(|p| p.stores.contains(&here.vault_store))
            .map(|p| p.version)
            .collect();
        let (busy, lost) = (busy(here)?, lost_by_another(here)?);
        let again: HashSet<VersionId> = let_go.intersection(&held).copied().collect();
        let gone: HashSet<VersionId> = (let_go.iter().copied())
            .filter(|v| !held.contains(v) && !busy.contains(v) && !lost.contains(v))
            .collect();
        if gone.is_empty() {
            return Ok(Some(Forgotten {
                forgot: Forgot::default(),
                done: again,
            }));
        }
        let files: HashSet<FileId> = placements.iter().map(|p| p.file).collect();
        let (mut dropped, mut keep, mut busy_versions) = (Vec::new(), Vec::new(), Vec::new());
        for file in &files {
            for recorded in catalog.read(Versions(*file)).map_err(fail)? {
                let version = parsed(recorded.version, &recorded.content)?;
                match gone.contains(&recorded.version) {
                    true => dropped.push((recorded.version.0, version)),
                    false => keep.push(version),
                }
            }
        }
        for v in &busy {
            let recorded = catalog.read(VersionById(*v)).map_err(fail)?.unwrap();
            busy_versions.push(parsed(*v, &recorded.content)?);
        }
        let mut plan = vault.forgetting(&dropped).map_err(|e| e.to_string())?;
        for version in &keep {
            plan.keep(version).map_err(|e| e.to_string())?;
        }
        let forgot = vault
            .forget(plan, &busy_versions)
            .map_err(|e| e.to_string())?;
        let mut done = again;
        if !forgot.waiting {
            done.extend(gone);
        }
        Ok(Some(Forgotten { forgot, done }))
    }

    fn packs_on_disk(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        (std::fs::read_dir(dir.join("packs")).unwrap())
            .map(|e| e.unwrap().path())
            .map(|p| {
                (
                    p.display()
                        .to_string()
                        .replace(&dir.display().to_string(), ""),
                    p,
                )
            })
            .map(|(name, p)| (name, std::fs::read(p).unwrap()))
            .collect()
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else if entry.file_name() != "lock" {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_version_saved_while_the_catalog_is_read_keeps_the_chunks_it_shares() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let first = noise(3_000_000, 1);
        let (v1, _) = world.save(file, &key, &first).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;
        let let_go = HashSet::from([v1]);

        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        // Saved, recorded and settled while the Catalog was read: its
        // chunks are all the first Version's, and in its pack only.
        let (_, v2) = world.save(file, &key, &first).await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&v2), Some(first));
        assert_eq!(forgotten.done, HashSet::from([v1]));
    }

    /// Copies the Catalog's files in `dir` to `to`, as a backup does.
    fn back_up(dir: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(dir).unwrap() {
            let name = entry.unwrap().file_name();
            if name.to_string_lossy().starts_with("library.sqlite") {
                std::fs::copy(dir.join(&name), to.join(&name)).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_catalog_rolled_back_behind_a_later_version_never_loses_its_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let catalog = Db::File(home.join("library.sqlite"));
        let mut world = World::with(&dir.path().join("vault"), catalog).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let first = noise(3_000_000, 7);
        let (v1, _) = world.save(file, &key, &first).await;
        lock(&world.vault).close().unwrap();
        // Let go, and still waiting on the list, as on a read in progress.
        world.release(v1).await;
        let backup = dir.path().join("backup");
        back_up(&home, &backup);

        // The File's next Version, whose only Copy is this Vault's: it
        // shares every chunk of the first but one.
        let mut second = first.clone();
        second[..100].copy_from_slice(&[0; 100]);
        let (_, v2) = world.save(file, &key, &second).await;

        // `library.sqlite` restored: the Catalog no longer has the second
        // Version, and nothing has shown this Device it was rolled back.
        world.catalog = World::catalog(Db::File(backup.join("library.sqlite")));
        forget(&world.here(), &HashSet::from([v1]))
            .unwrap()
            .unwrap();

        assert_eq!(world.reads(&v2), Some(second));
    }

    #[tokio::test]
    async fn a_version_held_here_again_while_the_catalog_is_read_is_kept_whole() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, written) = world.save(file, &key, &noise(3_000_000, 2)).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;
        let let_go = HashSet::from([v1]);

        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        // As `fri get` records it held here again.
        (world.record(vec![Fact::CopyAdded {
            version: v1,
            store: world.store,
        }]))
        .await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&written), Some(noise(3_000_000, 2)));
        assert_eq!(forgotten.forgot.freed, 0);
        assert_eq!(forgotten.done, HashSet::from([v1]));
    }

    #[tokio::test]
    async fn a_copy_job_opened_while_the_catalog_is_read_keeps_its_version() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, written) = world.save(file, &key, &noise(3_000_000, 3)).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;

        let Waiting::Read(read) = read(&world.here(), &HashSet::from([v1])).unwrap() else {
            panic!("nothing to forget")
        };
        (world.record(vec![Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version: v1,
                store: world.disk,
            },
        }]))
        .await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&written), Some(noise(3_000_000, 3)));
        assert!(forgotten.done.is_empty());
    }

    #[tokio::test]
    async fn a_version_that_cannot_be_read_forgets_nothing_and_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, _) = world.save(file, &key, &noise(1_000_000, 4)).await;
        // A Version whose content cannot be read keeps everything.
        let broken = VersionId::new();
        (world.record(vec![Fact::VersionAdded {
            file,
            version: broken,
            path: PathBuf::from("/a"),
            content: b"not a Version".to_vec(),
            size: 1,
            modified_ms: 1,
        }]))
        .await;
        world.release(v1).await;
        let e = forget(&world.here(), &HashSet::from([v1])).unwrap_err();
        assert!(e.contains(&broken.to_string()), "{e}");
    }

    /// The new way and the one before #160 leave the same packs and the
    /// same list, from the same Catalog and copies of one Vault.
    #[tokio::test]
    async fn forgetting_keeps_what_reading_everything_with_the_vault_held_kept() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        let world = World::new(&a).await;
        let (mut let_go, mut order) = (HashSet::new(), Vec::new());
        let mut keys: Vec<FileKey> = Vec::new();
        let mut saved = Vec::new();
        for i in 0..6u64 {
            let file = world.file(&format!("/f{i}")).await;
            // Some Files added beside another, under its key (ADR 0011).
            let key = match i % 3 {
                2 => keys[0].clone(),
                _ => lock(&world.vault).new_file_key().unwrap(),
            };
            keys.push(key.clone());
            for j in 0..3u64 {
                // One File's Versions share nothing, so the chunks they
                // stored are each put once, and can go (ADR 0025).
                let base = match i {
                    1 => noise(1_500_000, 50 + j),
                    _ => noise(1_500_000, 10 + i % 3),
                };
                let content = [base, noise(400_000, 100 * i + j)].concat();
                // Its packs hold nothing else, so they go whole, however
                // the File keys cut the chunks.
                if i == 1 && j == 0 {
                    lock(&world.vault).close().unwrap();
                }
                let (v, written) = world.save(file, &key, &content).await;
                // Every Version of one File, so whole packs go.
                if i == 1 || (i + j) % 2 == 0 {
                    let_go.insert(v);
                    order.push(v);
                }
                saved.push(serde_json::to_vec(&written).unwrap());
                if j == 1 || (i == 1 && j == 2) {
                    lock(&world.vault).close().unwrap();
                }
            }
        }
        for v in &let_go {
            world.release(*v).await;
        }
        // More Versions than one page holds, held nowhere: copies of a
        // Version kept, and last of all, on the last page, one of the
        // first Version let go, whose chunks it then keeps.
        let mut facts = Vec::new();
        for n in 0..PAGE as usize + 200 {
            let (file, path) = (FileId::new(), PathBuf::from(format!("/many/{n}")));
            let (version, content) = match n {
                0 => (VersionId([0xff; 16]), saved[14].clone()),
                _ => (VersionId::new(), saved[1].clone()),
            };
            facts.push(Fact::FileAdded {
                file,
                path: path.clone(),
            });
            facts.push(Fact::VersionAdded {
                file,
                version,
                path,
                content,
                size: 1,
                modified_ms: 1,
            });
        }
        world.record(facts).await;
        // One let go is being put into another Store of this Device.
        let busy = order[0];
        (world.record(vec![Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version: busy,
                store: world.disk,
            },
        }]))
        .await;
        // and one held, into another Device's Store, which this Device
        // never puts.
        let other = order[1];
        (world.record(vec![Fact::JobWanted {
            job: JobId::new(),
            kind: JobKind::Copy {
                version: other,
                store: world.others,
            },
        }]))
        .await;

        let vault_a = std::mem::replace(
            &mut *lock(&world.vault),
            Vault::open(&root.path().join("spare"), &LIBRARY_KEY).unwrap(),
        );
        drop(vault_a);
        copy_dir(&a, &b);
        *lock(&world.vault) = Vault::open(&a, &LIBRARY_KEY).unwrap();
        let before = as_before(&world.here(), &let_go).unwrap().unwrap();
        *lock(&world.vault) = Vault::open(&b, &LIBRARY_KEY).unwrap();
        let now = forget(&world.here(), &let_go).unwrap().unwrap();

        assert!(before.forgot.freed > 0);
        assert_eq!(before.forgot, now.forgot);
        assert_eq!(before.done, now.done);
        assert!(!now.done.contains(&busy));
        assert_eq!(packs_on_disk(&a), packs_on_disk(&b));
        // Kept by its copy on the last page.
        let first: Version = serde_json::from_slice(&saved[14]).unwrap();
        assert!(world.reads(&first).is_some());
    }

    #[tokio::test]
    async fn a_version_synced_below_the_page_read_while_the_catalog_is_read_keeps_its_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let first = noise(3_000_000, 5);
        let (v1, _) = world.save(file, &key, &first).await;
        lock(&world.vault).close().unwrap();
        world.release(v1).await;

        let Waiting::Read(read) = read(&world.here(), &HashSet::from([v1])).unwrap() else {
            panic!("nothing to forget")
        };
        // Taken in from another Device meanwhile, under an id before every
        // page already read, and held nowhere here.
        let theirs = lock(&world.vault).write(&key, first.as_slice()).unwrap();
        lock(&world.vault).settle(&theirs);
        (world.record(vec![Fact::VersionAdded {
            file,
            version: VersionId([0; 16]),
            path: PathBuf::from("/a"),
            content: serde_json::to_vec(&theirs).unwrap(),
            size: first.len() as u64,
            modified_ms: 2,
        }]))
        .await;
        finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&theirs), Some(first));
    }

    #[tokio::test]
    async fn a_version_lost_by_another_devices_word_while_the_catalog_is_read_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, written) = world.save(file, &key, &noise(3_000_000, 6)).await;
        lock(&world.vault).close().unwrap();
        // Another Device, as a recovered one taking this one's Stores
        // over, records it lost first, unknown here until the Catalog
        // has been read: then its word is the last that changed it.
        let other_key = DeviceKey::from_bytes(&[8; 32]);
        let them = other_key.device();
        let other = Catalog::open(
            Db::Memory,
            LibraryId([4; 16]),
            other_key,
            Arc::new(SystemClock),
        )
        .unwrap();
        (other.record(
            Origin::User,
            vec![Fact::DeviceApproved {
                device: world.device,
            }],
        ))
        .await
        .unwrap();
        (other.merge(world.catalog.ops_after(&Default::default()).unwrap()))
            .await
            .unwrap();
        (other.record(
            Origin::User,
            vec![Fact::CopyLost {
                version: v1,
                store: world.store,
            }],
        ))
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        world.release(v1).await;
        let Waiting::Read(read) = read(&world.here(), &HashSet::from([v1])).unwrap() else {
            panic!("nothing to forget")
        };
        world
            .record(vec![Fact::DeviceApproved { device: them }])
            .await;
        (world
            .catalog
            .merge(other.ops_after(&Default::default()).unwrap()))
        .await
        .unwrap();
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(world.reads(&written), Some(noise(3_000_000, 6)));
        assert_eq!(forgotten.forgot.freed, 0);
        assert!(forgotten.done.is_empty());
    }

    #[tokio::test]
    async fn a_version_held_when_read_and_let_go_again_before_the_vault_is_held_stays_listed() {
        let dir = tempfile::tempdir().unwrap();
        let world = World::new(dir.path()).await;
        let file = world.file("/a").await;
        let key = lock(&world.vault).new_file_key().unwrap();
        let (v1, _) = world.save(file, &key, &noise(1_000_000, 7)).await;
        let (v2, _) = world.save(file, &key, &noise(1_000_000, 8)).await;
        world.release(v1).await;
        // v2 is on the list but held here again, as after `fri get`.
        let let_go = HashSet::from([v1, v2]);

        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        world.release(v2).await;
        let forgotten = finish(&world.here(), *read).unwrap().unwrap();

        assert_eq!(forgotten.done, HashSet::from([v1]));
    }

    /// How long the Vault is held while forgetting one Version in a large
    /// Catalog, now and as before #160. Run with `cargo test --release -p
    /// fridrive-agent forget::tests::benchmark -- --ignored --nocapture`;
    /// `FRIDRIVE_BENCH_VERSIONS` sets how many Versions the Catalog holds.
    #[tokio::test]
    #[ignore = "a benchmark"]
    async fn benchmark_the_vault_is_held_briefly_in_a_large_catalog() {
        let n: usize = std::env::var("FRIDRIVE_BENCH_VERSIONS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(200_000);
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        let world = World::new(&a).await;
        // Versions in the Vault, whose contents the Catalog's many others
        // repeat, so each one read is as long to read and check.
        let mut contents = Vec::new();
        let mut let_go = HashSet::new();
        for i in 0..40u64 {
            let file = world.file(&format!("/held/{i}")).await;
            let key = lock(&world.vault).new_file_key().unwrap();
            let (v, written) = world.save(file, &key, &noise(600_000, i)).await;
            if i == 0 {
                let_go.insert(v);
            } else {
                contents.push(serde_json::to_vec(&written).unwrap());
            }
            lock(&world.vault).close().unwrap();
        }
        world.release(*let_go.iter().next().unwrap()).await;
        let start = Instant::now();
        for page in 0..n.div_ceil(1_000) {
            let mut facts = Vec::new();
            for i in page * 1_000..(page * 1_000 + 1_000).min(n) {
                let (file, path) = (FileId::new(), PathBuf::from(format!("/many/{i}")));
                facts.push(Fact::FileAdded {
                    file,
                    path: path.clone(),
                });
                facts.push(Fact::VersionAdded {
                    file,
                    version: VersionId::new(),
                    path,
                    content: contents[i % contents.len()].clone(),
                    size: 600_000,
                    modified_ms: 1,
                });
            }
            world.record(facts).await;
        }
        eprintln!("recorded {n} Versions in {:?}", start.elapsed());

        let vault_a = std::mem::replace(
            &mut *lock(&world.vault),
            Vault::open(&root.path().join("spare"), &LIBRARY_KEY).unwrap(),
        );
        drop(vault_a);
        copy_dir(&a, &b);
        *lock(&world.vault) = Vault::open(&a, &LIBRARY_KEY).unwrap();
        let start = Instant::now();
        let before = as_before(&world.here(), &let_go).unwrap().unwrap();
        let held_before = start.elapsed();

        *lock(&world.vault) = Vault::open(&b, &LIBRARY_KEY).unwrap();
        let start = Instant::now();
        let Waiting::Read(read) = read(&world.here(), &let_go).unwrap() else {
            panic!("nothing to forget")
        };
        let reading = start.elapsed();
        let start = Instant::now();
        let now = finish(&world.here(), *read).unwrap().unwrap();
        let held_now = start.elapsed();
        eprintln!(
            "{n} Versions: the Vault was held {held_before:?} before #160; now the Catalog is \
             read in {reading:?} with the Vault free, then the Vault is held {held_now:?}"
        );
        assert_eq!(before.forgot, now.forgot);
        assert!(now.forgot.freed > 0);
        assert!(held_now * 5 < held_before, "the Vault is held too long");
        assert!(
            held_now < Duration::from_secs(1),
            "the Vault is held too long"
        );
    }
}
