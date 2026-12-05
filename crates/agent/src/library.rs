//! The Library on this Device: its keys and its Catalog, kept in the
//! Agent's home folder. This Device's Vault is one of the Library's Stores,
//! so the Versions it holds are Copies; the Mover puts more of them in the
//! Library's other Stores.
//!
//! ```text
//! <home>/library.sqlite     the Catalog; its presence marks a Library
//! <home>/keys/device.key    this Device's signing key, also its iroh key
//!                           (32 bytes, 0600)
//! <home>/keys/library.key   the Library root key (32 bytes, 0600)
//! <home>/keys/phrase-shown  present once the user has seen the Recovery phrase
//! <home>/founding           present while a Library is being made
//! <home>/folders.sqlite     the watched folders (see `folders`)
//! <home>/addresses.json     where other Devices were last heard (see `link`)
//! <home>/health.json        when each other Device last synced, and what
//!                           is failing (see `health`)
//! <home>/downloads/         Versions being downloaded, emptied at start
//!                           (see `get`)
//! <home>/vault/             the Vault
//! <home>/retired/<device>/   a Device key and Catalog this Device used
//!                           before its Catalog was rolled back, kept
//!                           (see "Rolled back" below)
//! <home>/succeeding          present while they are being put there
//! ```
//!
//! The keys sit in files readable only by the user for now; moving them to
//! the system keychain is a later ticket.
//!
//! # Rolled back
//!
//! When `library.sqlite` is restored from a backup while the keys stay,
//! the Catalog lacks changes this Device made, and its next change would
//! reuse a number other Devices hold a different change under, which they
//! refuse (`Reason::Reused`). A Device finds this out when another Device
//! (`link`) or a Catalog Copy in a Store (`catalog_copies`) holds a change
//! of its own that its Catalog lacks; the Agent then starts again
//! (`restart`) and `Library::open` gives the Device a new key and a
//! Catalog for it (`Catalog::succeed`): every change is kept, the other
//! Devices approve the new key on their own, since the old one vouches
//! for it, and the new key reaches every Store the old one did. The old
//! key and Catalog are moved to `retired/`, never deleted.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fridrive_catalog::{
    Catalog, Db, DeviceId, DeviceKey, Fact, LibraryId, OpBatch, Origin, Placements, Reason,
    StoreId, StoreKind, Stores, SystemClock,
};

use fridrive_vault::Vault;

use crate::folders::Folders;
use crate::health::Health;
use crate::link::Links;
use crate::{catalog_copies, mover, wake};

pub struct Library {
    pub catalog: Arc<Catalog>,
    pub folders: Folders,
    /// This Device.
    pub device: DeviceId,
    /// Tells this Library's Stores from another Library's; derived from
    /// the Library root key, so it is the same on every Device.
    pub id: String,
    /// How other Devices reach this one.
    pub links: Links,
    /// How syncing with the other Devices and using the Stores goes.
    pub health: Arc<Health>,
    pub vault: Arc<Mutex<Vault>>,
    /// The Store that is this Device's Vault: a File whose newest Version
    /// has no Copy there is a Placeholder here.
    pub vault_store: StoreId,
    /// Where downloads wait to be written into the Vault.
    pub downloads: PathBuf,
    /// The Library root key, which opens the Copies in every Store.
    pub library_key: [u8; 32],
    home: PathBuf,
}

/// How a Library comes to this Device.
enum Founding {
    /// Made here, new.
    New,
    /// Handed over by the Device `by`, with its Catalog's changes.
    Joined { by: DeviceId, ops: OpBatch },
    /// Rebuilt from the Recovery phrase and the Catalog Copies in `stores`,
    /// each the local-disk Store in its folder, whose changes are `ops`.
    Recovered {
        ops: Vec<OpBatch>,
        stores: Vec<(StoreId, PathBuf)>,
    },
}

impl Library {
    /// Opens the Library in `home`, if this Device has one, and resumes
    /// watching its folders. When its Catalog was found rolled back, this
    /// Device takes a new key first (see "Rolled back" above).
    pub async fn open(home: &Path) -> Result<Option<Library>, String> {
        finish_succeeding(home)?;
        if !exists(&catalog_path(home))? {
            // Keys a Library being made left when the Agent stopped midway.
            if exists(&home.join(FOUNDING))? {
                forget(home);
            }
            return Ok(None);
        }
        let _ = std::fs::remove_file(home.join(FOUNDING));
        let mut device_key = read_key(&keys_dir(home).join("device.key"))?;
        let library_key = read_key(&keys_dir(home).join("library.key"))?;
        let library = library_id(&library_key);
        let mut catalog = open_catalog(catalog_path(home), library, &device_key)?;
        if catalog.rolled_back().map_err(|e| e.to_string())? {
            let old = DeviceKey::from_bytes(&device_key).device();
            let by = catalog.replaced_by().map_err(|e| e.to_string())?;
            if let Some(by) = by.first() {
                return Err(format!(
                    "this Device's Catalog is a backup restored again: Device {by} already \
                     took over from this Device ({old}) when it was restored before, so this \
                     Device can no longer sync. Nothing was changed. To use this Device \
                     again, stop the Agent, move {} aside, start the Agent, and join the \
                     Library again (`fri invite` on another Device, then `fri join` here)",
                    home.display()
                ));
            }
            (catalog, device_key) = succeed(home, catalog, library, &device_key)?;
            eprintln!(
                "fridrive-agent: this Device's Catalog was rolled back, so it now signs \
                 its changes as Device {} instead of {old}; the other Devices approve it \
                 on their own",
                DeviceKey::from_bytes(&device_key).device()
            );
        }
        let catalog = Arc::new(catalog);
        let device = DeviceKey::from_bytes(&device_key).device();
        let vault = Vault::open(&home.join("vault"), &library_key).map_err(|e| e.to_string())?;
        // What a download cut short by a stop left: never checked, so gone.
        let downloads = home.join("downloads");
        let _ = std::fs::remove_dir_all(&downloads);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&downloads)
            .map_err(|e| format!("cannot create {}: {e}", downloads.display()))?;
        let vault_store = vault_store(&catalog, device, vault.id()).await?;
        let vault = Arc::new(Mutex::new(vault));
        let health = Arc::new(Health::open(home.join("health.json")));
        let woke = wake::start();
        let links = Links::start(
            home,
            &device_key,
            library_key,
            catalog.clone(),
            vault.clone(),
            health.clone(),
            woke.subscribe(),
        )
        .await?;
        let folders = Folders::start(home, catalog.clone(), vault.clone(), vault_store)?;
        let id = library.to_string();
        mover::start(
            home,
            catalog.clone(),
            vault.clone(),
            device,
            id.clone(),
            library_key,
            health.clone(),
            woke.subscribe(),
        );
        catalog_copies::start(
            catalog.clone(),
            vault.clone(),
            device,
            id.clone(),
            library_key,
        );
        Ok(Some(Library {
            catalog,
            folders,
            device,
            id,
            links,
            health,
            vault,
            vault_store,
            downloads,
            library_key,
            home: home.to_owned(),
        }))
    }

    /// Creates a new Library in `home`. Either every part of it is in place
    /// afterwards, or none is: the Catalog is built aside and renamed into
    /// place only once it holds this Device.
    pub async fn create(home: &Path) -> Result<Library, String> {
        let (library, _) =
            Library::found(home, random_key()?, random_key()?, Founding::New).await?;
        Ok(library)
    }

    /// Takes in the Library the Device `by` handed over, as the Device whose
    /// key is `device`, the same way `create` makes one.
    pub async fn join(
        home: &Path,
        library_key: [u8; 32],
        device: [u8; 32],
        by: DeviceId,
        ops: OpBatch,
    ) -> Result<Library, String> {
        let joined = Founding::Joined { by, ops };
        let (library, _) = Library::found(home, library_key, device, joined).await?;
        Ok(library)
    }

    /// Rebuilds the Library whose root key is `library_key` from `ops`, the
    /// changes in the Catalog Copies found in `stores` (each a local-disk
    /// Store of it, by id, and the folder it is in now), the same way
    /// `create` makes one. Returns it, with what was left out in words.
    ///
    /// This Device starts with a new key of its own, so it never signs a
    /// change under a number a lost Device already used. It trusts the
    /// Devices that made the Library (`OpBatch::founders`), as the Device
    /// that made it did, and through their approvals every Device they let
    /// in: every Catalog Copy opens only with the Library key, which only
    /// the Library's own Devices held. Each Store is now reached by this
    /// Device, at its folder here.
    pub async fn recover(
        home: &Path,
        library_key: [u8; 32],
        ops: Vec<OpBatch>,
        stores: Vec<(StoreId, PathBuf)>,
    ) -> Result<(Library, Vec<String>), String> {
        let recovered = Founding::Recovered { ops, stores };
        Library::found(home, library_key, random_key()?, recovered).await
    }

    /// Whether a Library can be made in `home`: never over one whose
    /// Catalog cannot be opened, nor over keys this Agent did not just
    /// leave behind, which belong to a Library whose Catalog is missing.
    pub fn can_found(home: &Path) -> Result<(), String> {
        if exists(&catalog_path(home))? {
            return Err("a Library is on this Device but could not be opened; \
                        restart the Agent"
                .into());
        }
        let keys = keys_dir(home);
        if exists(&keys.join("library.key"))? && !exists(&home.join(FOUNDING))? {
            return Err(format!(
                "{} holds a Library's keys but not its Catalog; nothing was changed",
                keys.display()
            ));
        }
        Ok(())
    }

    /// Makes the Library in `home`; returns it with what was left out of
    /// it, in words.
    async fn found(
        home: &Path,
        library_key: [u8; 32],
        device: [u8; 32],
        founding: Founding,
    ) -> Result<(Library, Vec<String>), String> {
        Library::can_found(home)?;
        let keys = keys_dir(home);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&keys)
            .map_err(|e| format!("cannot create {}: {e}", keys.display()))?;
        let founding_mark = home.join(FOUNDING);
        std::fs::write(&founding_mark, b"")
            .map_err(|e| format!("cannot write {}: {e}", founding_mark.display()))?;
        let aside = home.join("library.sqlite.new");
        let mut warnings = Vec::new();
        let built = async {
            let _ = std::fs::remove_file(keys.join(PHRASE_SHOWN));
            write_key(&keys.join("library.key"), &library_key)?;
            write_key(&keys.join("device.key"), &device)?;
            if let Founding::Joined { .. } | Founding::Recovered { .. } = founding {
                // The Recovery phrase is the one the Library already has.
                let path = keys.join(PHRASE_SHOWN);
                std::fs::write(&path, b"")
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            }
            let _ = std::fs::remove_file(&aside);
            let library = library_id(&library_key);
            let catalog = open_catalog(aside.clone(), library, &device)?;
            let this = DeviceKey::from_bytes(&device).device();
            let approved = match &founding {
                Founding::New => vec![this],
                Founding::Joined { by, .. } => vec![*by],
                Founding::Recovered { ops, .. } => {
                    let mut approved = vec![this];
                    for founder in ops.iter().flat_map(|batch| batch.founders(library)) {
                        if !approved.contains(&founder) {
                            approved.push(founder);
                        }
                    }
                    if approved.len() == 1 {
                        return Err("the Catalog Copies do not show which Device made \
                                    this Library, so none of its changes can be trusted"
                            .into());
                    }
                    approved
                }
            };
            let approvals = approved
                .into_iter()
                .map(|device| Fact::DeviceApproved { device })
                .collect();
            catalog
                .record(Origin::User, approvals)
                .await
                .map_err(|e| e.to_string())?;
            match founding {
                Founding::New => {}
                Founding::Joined { ops, .. } => {
                    let report = catalog.merge(ops).await.map_err(|e| e.to_string())?;
                    // A retired key's changes past its claim never count.
                    let refused = (report.held_back.iter()).any(|h| h.reason != Reason::Retired);
                    if report.forged > 0 || refused {
                        return Err(format!(
                            "the Library handed over does not hold together ({report:?})"
                        ));
                    }
                }
                Founding::Recovered { ops, stores } => {
                    warnings = take_in(&catalog, ops, this, stores).await?;
                }
            }
            drop(catalog); // closes SQLite cleanly before the rename
            std::fs::rename(&aside, catalog_path(home))
                .map_err(|e| format!("cannot finish creating the Library: {e}"))
        }
        .await;
        if let Err(e) = built {
            // Only what this attempt wrote, before its Catalog was in place.
            forget(home);
            return Err(e);
        }
        // From here the Library is made: a failure to open it leaves it for
        // the next start.
        let _ = std::fs::remove_file(&founding_mark);
        let library = Library::open(home)
            .await?
            .ok_or_else(|| "the new Library vanished".to_owned())?;
        Ok((library, warnings))
    }

    /// The Recovery phrase, while the user has not yet confirmed seeing it.
    /// Once confirmed, it is never given out again.
    pub fn unseen_phrase(&self) -> Result<Option<Vec<String>>, String> {
        let keys = keys_dir(&self.home);
        if keys.join(PHRASE_SHOWN).exists() {
            return Ok(None);
        }
        let key = read_key(&keys.join("library.key"))?;
        let phrase = bip39::Mnemonic::from_entropy(&key).map_err(|e| e.to_string())?;
        Ok(Some(phrase.words().map(str::to_owned).collect()))
    }

    /// Records that the user has seen the Recovery phrase.
    pub fn confirm_phrase(&self) -> Result<(), String> {
        let path = keys_dir(&self.home).join(PHRASE_SHOWN);
        std::fs::write(&path, b"").map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

const PHRASE_SHOWN: &str = "phrase-shown";

/// Starts the Agent again, the same program with the same arguments, once
/// its Catalog was found rolled back, so `Library::open` gives this Device
/// a new key before it makes another change. Everything the Agent wrote is
/// already where a stop leaves it; the same process goes on, so whatever
/// started the Agent still sees it running.
pub(crate) fn restart() -> ! {
    use std::os::unix::process::CommandExt;
    eprintln!(
        "fridrive-agent: this Device's Catalog was rolled back (restored from a backup?); \
         starting again to take a new Device key"
    );
    let error = match std::env::current_exe() {
        Ok(agent) => std::process::Command::new(agent)
            .args(std::env::args_os().skip(1))
            .exec(),
        Err(e) => e,
    };
    // A service manager starts it again (`fri service install`).
    eprintln!("fridrive-agent: cannot start again: {error}");
    std::process::exit(1);
}

/// Present while a Device takes a new key after its Catalog was rolled
/// back, from when the new key and Catalog are whole until they are in
/// place; it names the old Device. Its old key and Catalog are moved to
/// `retired/<old Device>/`, never deleted.
const SUCCEEDING: &str = "succeeding";

/// Gives this Device a new key and a Catalog for it that holds every
/// change `catalog`, found rolled back, holds or knows of
/// (`Catalog::succeed`). `device_key` is the old key. Returns the new
/// Catalog and key, in place in `home`.
fn succeed(
    home: &Path,
    catalog: Catalog,
    library: LibraryId,
    device_key: &[u8; 32],
) -> Result<(Catalog, [u8; 32]), String> {
    let old = DeviceKey::from_bytes(device_key).device();
    let (next_key, next_db) = (keys_dir(home).join("device.key.next"), next_catalog(home));
    // Left by an attempt that stopped before `SUCCEEDING` was written:
    // nothing was ever signed with that key outside it.
    remove_db(&next_db);
    let _ = std::fs::remove_file(&next_key);
    let key = random_key()?;
    write_key(&next_key, &key)?;
    let next = catalog
        .succeed(Db::File(next_db), DeviceKey::from_bytes(&key))
        .map_err(|e| e.to_string())?;
    // Both closed cleanly before they are moved.
    drop(next);
    drop(catalog);
    // The new key is on disk before the mark says to put it in place.
    sync_dir(&keys_dir(home)).map_err(|e| format!("cannot sync {}: {e}", home.display()))?;
    // Whole or not there: written aside, then renamed into place.
    let mark = home.join(SUCCEEDING);
    let aside = home.join("succeeding.new");
    std::fs::File::create(&aside)
        .and_then(|mut f| {
            f.write_all(old.to_string().as_bytes())?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&aside, &mark))
        .and_then(|()| sync_dir(home))
        .map_err(|e| format!("cannot write {}: {e}", mark.display()))?;
    finish_succeeding(home)?;
    let catalog = open_catalog(catalog_path(home), library, &key)?;
    Ok((catalog, key))
}

/// Puts the new key and Catalog `succeed` made in place, the old ones in
/// `retired/`, when `SUCCEEDING` says a Device was taking a new key; each
/// step is done once, so a stop anywhere is finished at the next start.
fn finish_succeeding(home: &Path) -> Result<(), String> {
    let mark = home.join(SUCCEEDING);
    let old = match std::fs::read_to_string(&mark) {
        Ok(old) => old,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("cannot read {}: {e}", mark.display())),
    };
    if old.len() != 64 || !old.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{} does not name a Device", mark.display()));
    }
    let retired = home.join("retired").join(&old);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&retired)
        .map_err(|e| format!("cannot create {}: {e}", retired.display()))?;
    let keys = keys_dir(home);
    let steps = [
        (
            keys.join("device.key"),
            keys.join("device.key.next"),
            retired.join("device.key"),
        ),
        (
            catalog_path(home),
            next_catalog(home),
            retired.join("library.sqlite"),
        ),
    ];
    for (current, next, aside) in steps {
        if !exists(&next)? {
            continue;
        }
        if exists(&current)? {
            if exists(&aside)? {
                return Err(format!(
                    "cannot retire {}: {} is already there; nothing was changed",
                    current.display(),
                    aside.display()
                ));
            }
            move_db(&current, &aside)?;
        }
        move_db(&next, &current)?;
    }
    // The moves are on disk before the mark that redoes them goes.
    for dir in [&keys, home, &retired] {
        sync_dir(dir).map_err(|e| format!("cannot sync {}: {e}", dir.display()))?;
    }
    std::fs::remove_file(&mark).map_err(|e| format!("cannot remove {}: {e}", mark.display()))?;
    sync_dir(home).map_err(|e| format!("cannot sync {}: {e}", home.display()))
}

/// Makes the renames in `dir` durable.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

fn next_catalog(home: &Path) -> PathBuf {
    home.join("library.sqlite.next")
}

/// What SQLite may keep beside a database file, the file itself last.
const BESIDE: [&str; 3] = ["-wal", "-shm", ""];

/// Moves a file, and a database's files beside it if any, to `to`. The
/// file itself goes last, so after a stop midway it is still where it
/// was, and moving it again takes what is left; no log of one database is
/// ever left beside another.
fn move_db(from: &Path, to: &Path) -> Result<(), String> {
    for suffix in BESIDE {
        let (from, to) = (with_suffix(from, suffix), with_suffix(to, suffix));
        if suffix.is_empty() || exists(&from)? {
            std::fs::rename(&from, &to)
                .map_err(|e| format!("cannot move {} to {}: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

fn remove_db(path: &Path) {
    for suffix in BESIDE {
        let _ = std::fs::remove_file(with_suffix(path, suffix));
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Takes the changes of every Catalog Copy, `ops`, into `catalog`, being
/// recovered on the Device `this`, which then reaches each of `stores` at
/// its folder; the other Devices' Vaults, lost with them, hold no Copies
/// from now on. Returns what was left out, in words.
async fn take_in(
    catalog: &Catalog,
    ops: Vec<OpBatch>,
    this: DeviceId,
    stores: Vec<(StoreId, PathBuf)>,
) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    let mut warn = |why: String| {
        if !warnings.contains(&why) {
            warnings.push(why);
        }
    };
    // As one batch, so a Device approved in one Copy has its changes in
    // another taken in; a change held in several is taken once.
    let all = OpBatch(ops.into_iter().flat_map(|batch| batch.0).collect());
    let report = catalog.merge(all).await.map_err(|e| e.to_string())?;
    // A change left out takes every change after it, and every Device it
    // approved, with it, and nothing brings it back later: no Device sends
    // it and the Stores are read only now. So recovery fails whole, and
    // can be run again once the cause is fixed.
    if report.forged > 0 {
        return Err(format!(
            "{} changes in the Catalog Copies are not signed by the Device they name; \
             nothing was changed",
            report.forged
        ));
    }
    // A retired key's changes past its claim never count, so leaving them
    // out loses nothing.
    let held = (report.held_back.iter()).find(|h| h.reason != Reason::Retired);
    if let Some(held) = held {
        let why = match held.reason {
            Reason::Ahead => {
                "are dated more than an hour ahead of this Device's clock; \
                              set the clock right and recover again"
            }
            Reason::Reused => {
                "number two different changes the same; recover from one Store at a \
                 time to find the one whose Catalog Copy disagrees"
            }
            Reason::Unreadable => "cannot be read by this version of FriDrive",
            Reason::NotApproved => "were made by a Device no founder approved",
            Reason::Retired => {
                "were made after another Device took over from it, with its retired key"
            }
            Reason::Contested => {
                "were made by one of two Devices that each claim to take over from the \
                 same Device"
            }
        };
        return Err(format!(
            "the changes of Device {} in the Catalog Copies {why}; nothing was changed",
            held.device
        ));
    }
    let known = catalog.read(Stores).map_err(|e| e.to_string())?;
    let mut reached = Vec::new();
    for (store, path) in stores {
        let local = known
            .iter()
            .any(|s| s.store == store && matches!(s.kind, StoreKind::LocalDisk { .. }));
        if local {
            reached.push(Fact::StoreReached {
                store,
                device: this,
                path,
            });
        } else {
            warn(format!(
                "the recovered Catalog does not know the Store in {}, so its Copies \
                 are not used",
                path.display()
            ));
        }
    }
    // The lost Devices' Vaults went with them, so their Copies no longer
    // count toward the Rule: a Version kept only there shows as short.
    let vaults: Vec<StoreId> = (known.iter())
        .filter(|s| matches!(s.kind, StoreKind::Vault { device, .. } if device != this))
        .map(|s| s.store)
        .collect();
    for placement in catalog.read(Placements).map_err(|e| e.to_string())? {
        reached.extend(
            (placement.stores.iter())
                .filter(|store| vaults.contains(store))
                .map(|&store| Fact::CopyLost {
                    version: placement.version,
                    store,
                }),
        );
    }
    catalog
        .record(Origin::User, reached)
        .await
        .map_err(|e| e.to_string())?;
    Ok(warnings)
}

/// The Store that is `device`'s Vault, whose id is `vault`.
///
/// When the Vault was made again (its folder lost), the Store's Copies are
/// gone with the old one. When no Vault is a Store yet, every Version
/// already recorded was written into this one (a Library made before the
/// Vault was a Store), so each is recorded as a Copy there. A Device that
/// joined or recovered a Library finds other Devices' Vaults recorded, and
/// its own new Vault holds none of their Versions.
///
/// In a Library of several Devices made before then, only the first to
/// start since is credited so; another Device's Vault is a Store holding
/// none, and its Versions are fetched from that Device or a Store.
async fn vault_store(
    catalog: &Catalog,
    device: DeviceId,
    vault: [u8; 16],
) -> Result<StoreId, String> {
    let stores = catalog.read(Stores).map_err(|e| e.to_string())?;
    let known = stores.iter().find_map(|s| match s.kind {
        StoreKind::Vault { device: of, vault } if of == device => Some((s.store, vault)),
        _ => None,
    });
    if let Some((store, held)) = known {
        if held != vault {
            catalog
                .record(Origin::User, vec![Fact::VaultReplaced { store, vault }])
                .await
                .map_err(|e| e.to_string())?;
        }
        return Ok(store);
    }
    let before_vaults = !stores
        .iter()
        .any(|s| matches!(s.kind, StoreKind::Vault { .. }));
    let kind = StoreKind::Vault { device, vault };
    let store = StoreId::new();
    let mut facts = vec![Fact::StoreAdded { store, kind }];
    if before_vaults {
        let versions = catalog.read(Placements).map_err(|e| e.to_string())?;
        facts.extend(versions.into_iter().map(|p| Fact::CopyAdded {
            version: p.version,
            store,
        }));
    }
    catalog
        .record(Origin::User, facts)
        .await
        .map_err(|e| e.to_string())?;
    Ok(store)
}

/// Present while a Library is being made, from before its first key is
/// written until its Catalog is in place: keys without a Catalog are
/// removed only while it is.
const FOUNDING: &str = "founding";

/// Removes what making a Library left behind, when its Catalog never got
/// in place: its keys and the Catalog being built. Called only while
/// `FOUNDING` is present.
fn forget(home: &Path) {
    let keys = keys_dir(home);
    for file in [
        home.join("library.sqlite.new"),
        keys.join("library.key"),
        keys.join("device.key"),
        keys.join(PHRASE_SHOWN),
        home.join(FOUNDING),
    ] {
        let _ = std::fs::remove_file(file);
    }
}

/// Whether `path` exists; an error finding out is an error, never "no".
fn exists(path: &Path) -> Result<bool, String> {
    path.try_exists()
        .map_err(|e| format!("cannot tell whether {} exists: {e}", path.display()))
}

fn catalog_path(home: &Path) -> PathBuf {
    home.join("library.sqlite")
}

fn keys_dir(home: &Path) -> PathBuf {
    home.join("keys")
}

/// The Library's id, derived from its root key.
pub(crate) fn library_id(library_key: &[u8; 32]) -> LibraryId {
    let derived = blake3::derive_key("fridrive 2026 library id", library_key);
    LibraryId(derived[..16].try_into().expect("16 bytes"))
}

fn open_catalog(path: PathBuf, library: LibraryId, device: &[u8; 32]) -> Result<Catalog, String> {
    Catalog::open(
        Db::File(path),
        library,
        DeviceKey::from_bytes(device),
        Arc::new(SystemClock),
    )
    .map_err(|e| e.to_string())
}

pub fn random_key() -> Result<[u8; 32], String> {
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|e| format!("no randomness available: {e}"))?;
    Ok(key)
}

fn write_key(path: &Path, key: &[u8; 32]) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| {
            f.write_all(key)?;
            f.sync_all()
        })
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn read_key(path: &Path) -> Result<[u8; 32], String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    bytes
        .try_into()
        .map_err(|_| format!("{} is not a 32-byte key", path.display()))
}
