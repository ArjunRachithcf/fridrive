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
//! <home>/keys/approved      present once a Device that joined learned it was
//!                           approved
//! <home>/founding           present while a Library is being made
//! <home>/takeover           the Proton Stores a recovered Library takes
//!                           over once their code is confirmed (see
//!                           `takeover`)
//! <home>/folders.sqlite     the watched folders (see `folders`)
//! <home>/addresses.json     where other Devices were last heard (see `link`)
//! <home>/told.json          the host name and platform each other Device
//!                           told this one (see `about`)
//! <home>/port               the ports this Device listened on last, IPv4
//!                           then IPv6 (see `link`)
//! <home>/joining            present while a Device that joined takes the
//!                           Catalog from the Device it joined through
//!                           (see `link`)
//! <home>/health.json        when each other Device last synced, and what
//!                           is failing (see `health`)
//! <home>/downloads/         Versions being downloaded, emptied at start
//!                           (see `get`)
//! <home>/vault/             the Vault
//! <home>/replaced/<device>-<ms>/
//!                           the Catalog and keys of a Device that stopped
//!                           (ADR 0010), or that joined but never learned it
//!                           was approved, and was replaced by joining again
//!                           or recovering; kept, never deleted
//! ```
//!
//! The keys sit in files readable only by the user for now; moving them to
//! the system keychain is a later ticket.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fridrive_catalog::{
    Catalog, Db, DeviceId, DeviceKey, DeviceName, Devices, Fact, LibraryId, OpBatch, Origin,
    Placements, Reason, Removed, Stopped, StoreId, StoreKind, Stores, View,
};
use fridrive_store::catalog_copies;
use tokio::sync::watch;

use fridrive_vault::Vault;

use crate::backoff::Retries;
use crate::doubtful::Doubtful;
use crate::folders::Folders;
use crate::health::Health;
use crate::link::Links;
use crate::recover::Place;
use crate::takeover::{self, Pending};
use crate::{catalog_copies, get, mailbox, mover, wake};
use fridrive_protocol::{
    LeftOut, LeftOutKind, Next, Stop, StopKind, StoreEntry, TakenStore, Takeover,
};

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
    /// This Device's key, which signs that a new Device replaces it.
    device_key: [u8; 32],
    /// Tells the Library's tasks to stop, for `close`.
    stop: watch::Sender<bool>,
    /// When each Store left out after failing is tried again.
    retries: Arc<Retries>,
    home: PathBuf,
}

/// How a Library comes to this Device.
enum Founding {
    /// Made here, new.
    New,
    /// Joined through the Device `by`, which approved it; the Catalog's
    /// changes come by syncing with it.
    Joined { by: DeviceId },
    /// Rebuilt from the Recovery phrase and the Catalog Copies in `stores`,
    /// each a Store at its place, whose changes are `ops`.
    Recovered {
        ops: Vec<OpBatch>,
        stores: Vec<(StoreId, Place)>,
        /// The Device that stopped here, if any, removed once recovered.
        replaces: Option<DeviceId>,
    },
}

impl Library {
    /// Where the Library is kept.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Opens the Library in `home`, if this Device has one, and resumes
    /// watching its folders.
    pub async fn open(home: &Path) -> Result<Option<Library>, String> {
        if !exists(&catalog_path(home))? {
            // Keys a Library being made left when the Agent stopped midway.
            if exists(&home.join(FOUNDING))? {
                forget(home);
            }
            return Ok(None);
        }
        let _ = std::fs::remove_file(home.join(FOUNDING));
        let device_key = read_key(&keys_dir(home).join("device.key"))?;
        let library_key = read_key(&keys_dir(home).join("library.key"))?;
        let library = library_id(&library_key);
        let catalog = Arc::new(open_catalog(catalog_path(home), library, &device_key)?);
        let device = DeviceKey::from_bytes(&device_key).device();
        let mut vault =
            Vault::open(&home.join("vault"), &library_key).map_err(|e| e.to_string())?;
        // A recovery or a rejoin keeps the Vault for a new Device (ADR 0027).
        (vault.opened_for(device.0)).map_err(|e| e.to_string())?;
        // A Catalog restored since it was shown whole: it must be shown
        // whole again, and the old chunk wait starts again (ADR 0027).
        crate::forget::doubt_if_behind(&catalog, &mut vault)?;
        let old_chunk_wait = old_chunk_wait(vault.old_chunk_wait().map_err(|e| e.to_string())?);
        // What a download cut short by a stop left: never checked, so gone.
        let downloads = home.join("downloads");
        let _ = std::fs::remove_dir_all(&downloads);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&downloads)
            .map_err(|e| format!("cannot create {}: {e}", downloads.display()))?;
        // A change of its own in a Store's Catalog Copy that this Catalog
        // lacks shows it was rolled back: found before anything is written.
        take_in_stores(&catalog, device, &library_key).await;
        if catalog.stopped().map_err(|e| e.to_string())?.is_none() {
            vault_store(&catalog, device, vault.id()).await?;
        }
        let vault_store = (catalog.read(Stores).map_err(|e| e.to_string())?)
            .into_iter()
            .find(|s| matches!(s.kind, StoreKind::Vault { device: of, .. } if of == device))
            .map(|s| s.store)
            .unwrap_or_else(StoreId::new);
        let vault = Arc::new(Mutex::new(vault));
        let stop = watch::Sender::new(false);
        let health = Arc::new(Health::open(home.join(HEALTH)));
        health.set_old_chunk_wait(old_chunk_wait);
        let woke = wake::start();
        let links = Links::start(
            home,
            &device_key,
            library_key,
            catalog.clone(),
            vault.clone(),
            health.clone(),
            woke.subscribe(),
            stop.subscribe(),
        )
        .await?;
        let folders = Folders::start(home, catalog.clone(), vault.clone(), vault_store, device)?;
        let id = library.to_string();
        let retries = Arc::new(Retries::new(mover::retry()));
        let copies = Arc::new(catalog_copies::CatalogCopies::new(
            catalog.clone(),
            vault.clone(),
            device,
            library_key,
            health.clone(),
            retries.clone(),
        ));
        mover::start(
            home,
            get::Here {
                catalog: catalog.clone(),
                links: links.clone(),
                vault: vault.clone(),
                vault_store,
                downloads: downloads.clone(),
                device,
                library: id.clone(),
                library_key,
            },
            folders.clone(),
            health.clone(),
            retries.clone(),
            copies.clone(),
            woke.subscribe(),
            stop.subscribe(),
        );
        catalog_copies::start(copies, id.clone(), stop.subscribe());
        mailbox::start(
            home,
            catalog.clone(),
            links.clone(),
            device,
            device_key,
            id.clone(),
            library_key,
            retries.clone(),
            stop.subscribe(),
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
            device_key,
            stop,
            retries,
            home: home.to_owned(),
        }))
    }

    /// Tries every Store left out after failing again now, as once the
    /// Proton Drive CLI was signed in.
    pub fn try_stores_now(&self) {
        self.retries.try_now();
    }

    /// Stops every task of this Library and closes its Catalog and Vault,
    /// so its files can be moved. Fails, leaving it stopping, if a task
    /// does not let go within `CLOSE_WAIT`.
    pub async fn close(&self) -> Result<(), String> {
        self.stop.send_replace(true);
        self.folders.stop();
        self.links.close().await;
        let deadline = tokio::time::Instant::now() + CLOSE_WAIT;
        // Held here twice: by the Library and by its Links.
        while Arc::strong_count(&self.catalog) > 2 || Arc::strong_count(&self.vault) > 1 {
            if tokio::time::Instant::now() > deadline {
                return Err("the Library is still busy; try again".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        Ok(())
    }

    /// Why this Device stopped writing, if it did, and what to do: in
    /// words, and as data.
    pub fn stopped(&self) -> Result<Option<(String, Stop)>, String> {
        let Some(why) = self.catalog.stopped().map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let (kind, why) = match why {
            Stopped::RolledBack => (
                StopKind::RolledBack,
                "this Device's Catalog was rolled back, as when restored from a backup, \
                 so it stopped writing rather than reuse its change numbers",
            ),
            Stopped::Removed => (
                StopKind::Removed,
                "another Device removed this one from the Library",
            ),
            Stopped::NotApproved => (
                StopKind::NotApproved,
                "the Device that let this one into the Library was removed before it \
                 did, so no approval of this Device counts and it stopped writing",
            ),
        };
        let others: Vec<String> = (self.catalog.read(Devices).map_err(|e| e.to_string())?)
            .into_iter()
            .filter(|d| *d != self.device)
            .map(|d| d.to_string())
            .collect();
        let short: Vec<&str> = others.iter().map(|d| &d[..8]).collect();
        Ok(Some(match others.is_empty() {
            false => (
                format!(
                    "{why}. Join the Library again as a new Device, through another \
                     Device ({}); approving it there removes this Device's old key",
                    short.join(", ")
                ),
                Stop {
                    kind,
                    next: Next::Join { through: others },
                },
            ),
            true => (
                format!(
                    "{why}, and no other Device is left to let it join again. Recover \
                     the Library here from its Stores with the Recovery phrase"
                ),
                Stop {
                    kind,
                    next: Next::Recover,
                },
            ),
        }))
    }

    /// Whether this Device joined and never learned whether it was
    /// approved: the Device it joined through never said so
    /// (`confirm_approved`), and its Library holds no approval of it yet.
    /// One approved holds none either until it syncs, so it is told apart
    /// by having heard so.
    pub fn never_approved(&self) -> Result<bool, String> {
        if exists(&keys_dir(&self.home).join(APPROVED))? {
            return Ok(false);
        }
        let devices = self.catalog.read(Devices).map_err(|e| e.to_string())?;
        let removed = self.catalog.read(Removed).map_err(|e| e.to_string())?;
        Ok(!devices.contains(&self.device) && !removed.contains(&self.device))
    }

    /// This Device's key's signature that the Device `new` replaces it in
    /// the Library `library`.
    pub fn replaced_by(&self, new: DeviceId) -> [u8; 64] {
        use ed25519_dalek::Signer;
        let key = ed25519_dalek::SigningKey::from_bytes(&self.device_key);
        key.sign(&replacement(library_id(&self.library_key), new))
            .to_bytes()
    }

    /// Creates a new Library in `home`. Either every part of it is in place
    /// afterwards, or none is: the Catalog is built aside and renamed into
    /// place only once it holds this Device.
    pub async fn create(home: &Path) -> Result<Library, String> {
        let (library, _) =
            Library::found(home, random_key()?, random_key()?, Founding::New).await?;
        Ok(library)
    }

    /// Makes the Library whose root key the Device `by` handed over, as
    /// the Device whose key is `device`, the same way `create` makes one.
    /// It trusts `by` and holds nothing else until it syncs with it. A
    /// Library that stopped must be put aside (`put_aside`) first.
    pub async fn join(
        home: &Path,
        library_key: [u8; 32],
        device: [u8; 32],
        by: DeviceId,
    ) -> Result<Library, String> {
        let joined = Founding::Joined { by };
        let (library, _) = Library::found(home, library_key, device, joined).await?;
        Ok(library)
    }

    /// Rebuilds the Library whose root key is `library_key` from `ops`, the
    /// changes in the Catalog Copies found in `stores` (each a Store of it,
    /// by id, and the place it is in now: a folder on a disk or in Proton
    /// Drive), the same way
    /// `create` makes one. Returns it, with what was left out in words.
    ///
    /// This Device starts with a new key of its own, so it never signs a
    /// change under a number a lost Device already used. It trusts the
    /// Devices that made the Library (`OpBatch::founders`), as the Device
    /// that made it did, and through their approvals every Device they let
    /// in: every Catalog Copy opens only with the Library key, which only
    /// the Library's own Devices held. Each disk Store is now reached by
    /// this Device at its folder here; each Proton Store only once the
    /// code of its takeover is confirmed (`take_over`, ADR 0023).
    ///
    /// `replaces` is the Device that stopped here, put aside (`put_aside`)
    /// first, if any: it is removed from the Library.
    pub async fn recover(
        home: &Path,
        library_key: [u8; 32],
        ops: Vec<OpBatch>,
        stores: Vec<(StoreId, Place)>,
        replaces: Option<DeviceId>,
    ) -> Result<(Library, Notes), String> {
        let recovered = Founding::Recovered {
            ops,
            stores,
            replaces,
        };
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
    ) -> Result<(Library, Notes), String> {
        Library::can_found(home)?;
        let keys = keys_dir(home);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&keys)
            .map_err(|e| format!("cannot create {}: {e}", keys.display()))?;
        let founding_mark = home.join(FOUNDING);
        // Synced, so no power cut leaves keys without it.
        crate::durable::write(&founding_mark, b"")
            .map_err(|e| format!("cannot write {}: {e}", founding_mark.display()))?;
        let aside = home.join("library.sqlite.new");
        let mut notes = Notes::default();
        let built = async {
            let _ = std::fs::remove_file(keys.join(PHRASE_SHOWN));
            let _ = std::fs::remove_file(keys.join(APPROVED));
            takeover::clear(home)?;
            write_key(&keys.join("library.key"), &library_key)?;
            write_key(&keys.join("device.key"), &device)?;
            if let Founding::Joined { .. } | Founding::Recovered { .. } = founding {
                // The Recovery phrase is the one the Library already has.
                let path = keys.join(PHRASE_SHOWN);
                crate::durable::write(&path, b"")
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
                // A new Library starts with the default Rule (ADR 0022, P1);
                // one joined or recovered has the Rule its Catalog brings.
                Founding::New => catalog
                    .record(
                        Origin::User,
                        vec![Fact::RuleSet {
                            min_copies: 2,
                            media: 2,
                            offsite: 1,
                        }],
                    )
                    .await
                    .map(drop)
                    .map_err(|e| e.to_string())?,
                // Before the Catalog is in place, so a Library joined never
                // lacks it until it has taken the Catalog in.
                Founding::Joined { by } => crate::link::mark_joining(home, by)?,
                Founding::Recovered {
                    ops,
                    stores,
                    replaces,
                } => {
                    let (left_out, waiting) = take_in(&catalog, ops, this, stores).await?;
                    notes.left_out = left_out;
                    let current = catalog.read(Devices).map_err(|e| e.to_string())?;
                    if let Some(old) = replaces.filter(|old| current.contains(old)) {
                        let facts = catalog.look(|view| {
                            let mut facts = removal(view, old)?;
                            facts.extend(name_carried(view, old, this)?);
                            Ok::<_, String>(facts)
                        })?;
                        (catalog.record(Origin::User, facts).await).map_err(|e| e.to_string())?;
                    }
                    if !waiting.is_empty() {
                        // Every other Device in the Library now is taken
                        // as lost, until it approves this one or the code
                        // is typed back; none that joins later is.
                        let lost: Vec<DeviceId> = (catalog.read(Devices))
                            .map_err(|e| e.to_string())?
                            .into_iter()
                            .filter(|device| *device != this)
                            .collect();
                        let pending = Pending::new(&waiting, &lost)?;
                        takeover::write(home, &pending)?;
                        notes.takeover = Some(waiting_in(&catalog, this, &pending)?);
                    }
                }
            }
            drop(catalog); // closes SQLite cleanly before the rename
            std::fs::rename(&aside, catalog_path(home))
                .map_err(|e| format!("cannot finish creating the Library: {e}"))?;
            // In place, the Library is made: a folder not synced is said,
            // and never undoes it.
            crate::durable::sync_folder_or_say(&catalog_path(home));
            Ok(())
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
        Ok((library, notes))
    }

    /// The Recovery phrase, while the user has not yet confirmed seeing it.
    /// Once confirmed, it is never given out again.
    /// Wiped when dropped.
    pub fn unseen_phrase(&self) -> Result<Option<zeroize::Zeroizing<Vec<String>>>, String> {
        let keys = keys_dir(&self.home);
        if keys.join(PHRASE_SHOWN).exists() {
            return Ok(None);
        }
        // The key and the Mnemonic are wiped when dropped too.
        let key = zeroize::Zeroizing::new(read_key(&keys.join("library.key"))?);
        let phrase = bip39::Mnemonic::from_entropy(&*key).map_err(|e| e.to_string())?;
        Ok(Some(zeroize::Zeroizing::new(
            phrase.words().map(str::to_owned).collect(),
        )))
    }

    /// Records that the user has seen the Recovery phrase.
    pub fn confirm_phrase(&self) -> Result<(), String> {
        let path = keys_dir(&self.home).join(PHRASE_SHOWN);
        // Synced: once confirmed, the phrase is never given out again.
        crate::durable::write(&path, b"")
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    /// The takeover of a recovered Library still waiting for its code, if
    /// any (ADR 0023). One whose code was typed back waits no more.
    /// One left with no Store waiting and no Device unconfirmed, as once
    /// the last of them was removed or retired, is over, and ends here.
    /// `pending` is what `pending_takeover` read.
    pub fn takeover(&self, pending: Option<Pending>) -> Result<Option<Takeover>, String> {
        let Some(pending) = pending else {
            return Ok(None);
        };
        // A Store retired since is left out of what waits (ADR 0024).
        let waiting = waiting_in(&self.catalog, self.device, &pending)?;
        if waiting.devices.is_empty() && (pending.typed || waiting.stores.is_empty()) {
            takeover::clear(&self.home)?;
            return Ok(None);
        }
        Ok((!pending.typed).then_some(waiting))
    }

    /// The takeover as kept, if any: waiting for its code, or typed back
    /// while a Device it took as lost may still approve this one.
    pub fn pending_takeover(&self) -> Result<Option<Pending>, String> {
        takeover::read(&self.home)
    }

    /// Reads which Copies a step nothing undoes must not count on.
    /// The Library need not be held while it is awaited.
    pub fn doubtful(&self) -> impl Future<Output = Result<Doubtful, String>> + use<> {
        let (catalog, vault) = (self.catalog.clone(), self.vault.clone());
        let links = self.links.clone();
        Doubtful::read_async(catalog, vault, self.device, self.home.clone(), links)
    }

    /// The Stores this Device reaches, besides its Vault. A Device that
    /// approves this one after a recovery gives up those it reaches too,
    /// as it takes in that this one does.
    pub fn reached(&self) -> Result<Vec<StoreId>, String> {
        let stores = self.catalog.read(Stores).map_err(|e| e.to_string())?;
        Ok((stores.into_iter())
            .filter(|s| s.kind.device() == self.device)
            .filter(|s| !matches!(s.kind, StoreKind::Vault { .. }))
            .map(|s| s.store)
            .collect())
    }

    /// Takes over Proton Stores waiting, once their code is confirmed
    /// (ADR 0023). Returns them in words; `None` when no takeover waits or
    /// a code typed is not its code.
    ///
    /// - Typed back here, it is the user's word that no other Device
    ///   runs: every Store waiting is taken over, and the Vaults of the
    ///   other Devices, but those that approved this one, are counted lost.
    /// - Approved by a Device still running, only the Stores that Device
    ///   reaches and was asked for are taken over, and no Vault is counted lost: it says
    ///   nothing of the others. The takeover still waits for the code, for
    ///   the other Stores and for the other Devices' Vaults, which count
    ///   until it is typed back, even once no Store is left.
    /// - Approved by a Device still running after the code was typed back
    ///   (#153), nothing is taken over: the Stores were already. That
    ///   Device takes in this one's changes, and records again the Copies
    ///   its Vault holds that they counted lost (`mover`).
    ///
    /// The takeover is kept, once typed back, while a Device it counted
    /// lost has neither approved this one nor been removed: it may still
    /// run, and approve this one with the same code. Typing it again is
    /// not taken.
    ///
    /// What one confirmation takes over is recorded in one change.
    pub async fn take_over(&self, confirm: Confirm<'_>) -> Result<Option<Takeover>, String> {
        let (mut pending, readable) = match (takeover::read(&self.home), confirm) {
            (Ok(Some(pending)), _) => (pending, true),
            (Ok(None), _) => return Ok(None),
            (Err(_), Confirm::ApprovedBy { asked, .. }) => (asked.clone(), false),
            (Err(why), Confirm::Typed(_)) => return Err(why),
        };
        if let Confirm::Typed(typed) = confirm
            && (pending.typed || !pending.matches(typed))
        {
            return Ok(None);
        }
        let known = self.catalog.read(Stores).map_err(|e| e.to_string())?;
        // Each Store waiting, with the Device that reaches it now; one
        // this Device reaches already, or no longer known, is done.
        let reacher = |store: StoreId| {
            known
                .iter()
                .find(|s| s.store == store)
                .and_then(|s| match s.kind {
                    StoreKind::Proton { device, .. } if device != self.device => Some(device),
                    _ => None,
                })
        };
        let taken: Vec<(StoreId, String)> = (pending.stores().into_iter())
            .filter(|(store, _)| match (reacher(*store), confirm) {
                (None, _) => false,
                (Some(_), Confirm::Typed(_)) => true,
                // Only what `by` was asked for, and so told it gives up:
                // the file may hold more, if it could not be read then.
                (Some(device), Confirm::ApprovedBy { by, asked }) => {
                    device == by && asked.stores().iter().any(|(s, _)| s == store)
                }
            })
            .collect();
        let said = waiting_in(
            &self.catalog,
            self.device,
            &Pending {
                stores: (taken.iter())
                    .map(|(s, f)| (s.to_string(), f.clone()))
                    .collect(),
                ..pending.clone()
            },
        )?;
        let mut facts: Vec<Fact> = (taken.iter().cloned())
            .map(|(store, folder)| Fact::ProtonReached {
                store,
                device: self.device,
                folder,
            })
            .collect();
        match confirm {
            Confirm::Typed(_) => {
                let lost = unconfirmed(&self.catalog, &pending)?;
                facts.extend(lost_vaults(&self.catalog, &lost)?);
                // Kept to ask with, should one of them still run.
                pending.typed = true;
                pending.stores = (taken.iter())
                    .map(|(s, f)| (s.to_string(), f.clone()))
                    .collect();
            }
            Confirm::ApprovedBy { by, .. } => {
                if !pending.approved.contains(&by.to_string()) {
                    pending.approved.push(by.to_string());
                }
            }
        }
        // Once typed back, the Stores are kept as they are, to ask with.
        if let Confirm::ApprovedBy { by, .. } = confirm
            && !pending.typed
        {
            let left: Vec<(String, String)> = (pending.stores.iter())
                .filter(|(store, _)| {
                    let store = store.parse().ok();
                    store.and_then(reacher).is_some_and(|device| device != by)
                })
                .cloned()
                .collect();
            pending.stores = left;
        }
        if !facts.is_empty() {
            (self.catalog.record(Origin::User, facts).await).map_err(|e| e.to_string())?;
        }
        // Never written over while it cannot be read (#225).
        if !readable {
            return Ok(Some(said));
        }
        // Kept after an approval, even with no Store left, until typed
        // back: only then are the other Vaults counted lost. Kept after
        // that while a Device counted lost may yet approve this one. Done
        // once no Store waits and every other Device approved.
        let unconfirmed = unconfirmed(&self.catalog, &pending)?;
        match !unconfirmed.is_empty() || (!pending.typed && !pending.stores.is_empty()) {
            true => takeover::write(&self.home, &pending)?,
            false => takeover::clear(&self.home)?,
        }
        Ok(Some(said))
    }
}

/// How the code of a takeover was confirmed (`Library::take_over`).
#[derive(Clone, Copy)]
pub enum Confirm<'a> {
    /// Typed back on this Device.
    Typed(&'a str),
    /// This Device was approved with it by the Device `by`, still running,
    /// having `asked` with that takeover: only its Stores are taken over,
    /// even if the file cannot be read by now, which is then left as it is.
    /// `by` was told it gives them up, and stops reaching them once it takes
    /// in that this Device does.
    ApprovedBy { by: DeviceId, asked: &'a Pending },
}

/// The Facts counting the Copies in the Vaults of the Devices `lost` lost:
/// those Vaults went with their Devices, so a Version kept only there
/// shows as short.
pub(crate) fn lost_vaults(catalog: &Catalog, lost: &[DeviceId]) -> Result<Vec<Fact>, String> {
    let known = catalog.read(Stores).map_err(|e| e.to_string())?;
    let vaults: Vec<StoreId> = (known.iter())
        .filter(|s| matches!(s.kind, StoreKind::Vault { device, .. } if lost.contains(&device)))
        .map(|s| s.store)
        .collect();
    let mut facts = Vec::new();
    for placement in catalog.read(Placements).map_err(|e| e.to_string())? {
        facts.extend(
            (placement.stores.iter())
                .filter(|store| vaults.contains(store))
                .map(|&store| Fact::CopyLost {
                    version: placement.version,
                    store,
                }),
        );
    }
    Ok(facts)
}

/// Where how the syncs and Stores do is kept, in the home (`health`).
const HEALTH: &str = "health.json";
const PHRASE_SHOWN: &str = "phrase-shown";
/// Marks a Library joined whose Device heard it was approved.
const APPROVED: &str = "approved";

/// Records that the Device whose Library is in `home` joined and heard it
/// was approved. Written and synced to disk before it is put in place, so
/// a power cut never leaves an approved Library looking never approved.
pub fn confirm_approved(home: &Path) -> Result<(), String> {
    let keys = keys_dir(home);
    let path = keys.join(APPROVED);
    crate::durable::write(&path, b"").map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// How long `close` waits for the Library's tasks to let go.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// What the old key of a Device that stopped signs, so a new Device it
/// is replaced by can show it.
pub(crate) fn replacement(library: LibraryId, new: DeviceId) -> Vec<u8> {
    [b"fridrive replace".as_slice(), &library.0, &new.0].concat()
}

/// The name the person gave `old`, given to `new`, which takes its place,
/// unless `new` has one already. Nothing when `old` had none, so no op a
/// FriDrive from before names holds back is written unasked; nor when its
/// name is one this FriDrive would refuse, as merged from another Device,
/// so the removal it goes with is never refused for it.
pub(crate) fn name_carried(
    view: &View,
    old: DeviceId,
    new: DeviceId,
) -> Result<Option<Fact>, String> {
    let name_of = |d| view.read(DeviceName(d)).map_err(|e| e.to_string());
    Ok(match (name_of(old)?, name_of(new)?) {
        (Some(name), None) if fridrive_catalog::device_name(&name).is_ok() => {
            Some(Fact::DeviceNamed { device: new, name })
        }
        _ => None,
    })
}

/// The Facts that remove `device` from the Library: its removal, and the
/// loss of its Vault's Copies, which no Device serves any more.
pub(crate) fn removal(view: &View, device: DeviceId) -> Result<Vec<Fact>, String> {
    let vaults: Vec<StoreId> = (view.read(Stores).map_err(|e| e.to_string())?)
        .into_iter()
        .filter(|s| matches!(s.kind, StoreKind::Vault { device: of, .. } if of == device))
        .map(|s| s.store)
        .collect();
    let mut facts = vec![Fact::DeviceRemoved { device }];
    for placement in view.read(Placements).map_err(|e| e.to_string())? {
        facts.extend(
            (placement.stores.iter())
                .filter(|store| vaults.contains(store))
                .map(|&store| Fact::CopyLost {
                    version: placement.version,
                    store,
                }),
        );
    }
    Ok(facts)
}

/// Takes in the Catalog Copies in the local-disk Stores `device` reaches,
/// so a Catalog rolled back finds out before it writes. A Store that
/// cannot be read is left for the Catalog's Copies keeper to report.
async fn take_in_stores(catalog: &Catalog, device: DeviceId, library_key: &[u8; 32]) {
    let Ok(stores) = catalog.read(Stores) else {
        return;
    };
    let id = library_id(library_key).to_string();
    let key = *library_key;
    let read = tokio::task::spawn_blocking(move || {
        let mut found = Vec::new();
        for store in stores {
            let StoreKind::LocalDisk { device: of, path } = store.kind else {
                continue;
            };
            if of != device {
                continue;
            }
            let disk = crate::mover::local_disk(&id, store.store, path);
            if let Ok(copies) = catalog_copies(&disk, &key) {
                found.extend(copies.copies.into_iter().map(|c| c.catalog));
            }
        }
        found
    })
    .await
    .unwrap_or_default();
    for bytes in read {
        if let Ok(ops) = OpBatch::from_bytes(&bytes)
            && let Err(e) = catalog.merge(ops).await
        {
            eprintln!("fridrive-agent: cannot take in a Store's Catalog Copy: {e}");
        }
    }
}

/// Moves the Catalog and keys of the Library in `home`, whose Device
/// `device` stopped, or joined but never learned it was approved, and is
/// being replaced, to `replaced/`, so a new one can
/// be made; returns where. Nothing is deleted or overwritten. The Library
/// must be closed.
pub fn put_aside(home: &Path, device: DeviceId) -> Result<PathBuf, String> {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let aside = home.join("replaced").join(format!("{device}-{ms}"));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&aside)
        .map_err(|e| format!("cannot create {}: {e}", aside.display()))?;
    for name in AWAY {
        let from = home.join(name);
        if exists(&from)? {
            std::fs::rename(&from, aside.join(name))
                .map_err(|e| format!("cannot move {} aside: {e}", from.display()))?;
        }
    }
    Ok(aside)
}

/// Puts back what `put_aside` moved to `aside`, when the Library replacing
/// it could not be made.
pub fn put_back(home: &Path, aside: &Path) -> Result<(), String> {
    for name in AWAY {
        let from = aside.join(name);
        if exists(&from)? {
            std::fs::rename(&from, home.join(name))
                .map_err(|e| format!("cannot put {} back: {e}", from.display()))?;
        }
    }
    Ok(())
}

/// What `put_aside` moves: the Catalog, with what SQLite may have left
/// beside it, the keys, and how the syncs of the old Device went, as the new
/// one had none (`Health::never_synced`). The Vault and the watched folders
/// stay, for the new Device.
const AWAY: [&str; 7] = [
    HEALTH,
    "library.sqlite",
    "library.sqlite-wal",
    "library.sqlite-shm",
    "keys",
    crate::link::JOINING,
    takeover::FILE,
];

/// Takes the changes of every Catalog Copy, `ops`, into `catalog`, being
/// recovered on the Device `this`, which then reaches each of `stores` at
/// its folder; the other Devices' Vaults, lost with them, hold no Copies
/// from now on. A Proton Store is only read until a code is confirmed
/// (ADR 0023). Returns what was left out, and those Proton Stores, each
/// with the folder it was named by.
async fn take_in(
    catalog: &Catalog,
    ops: Vec<OpBatch>,
    this: DeviceId,
    stores: Vec<(StoreId, Place)>,
) -> Result<(Vec<LeftOut>, Vec<(StoreId, String)>), String> {
    let mut warnings: Vec<LeftOut> = Vec::new();
    let mut warn = |kind, store: StoreId, place: &Place, instead, what: String| {
        if !warnings.iter().any(|w| w.what == what) {
            warnings.push(LeftOut {
                kind,
                place: Some(place.into()),
                store: Some(store.to_string()),
                instead,
                what,
            });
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
    if let Some(held) = report.held_back.first() {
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
        };
        return Err(format!(
            "the changes of Device {} in the Catalog Copies {why}; nothing was changed",
            held.device
        ));
    }
    let known = catalog.read(Stores).map_err(|e| e.to_string())?;
    let mut reached = Vec::new();
    let mut taken_over = Vec::new();
    // Each Store is reached at the first place given that is of its kind:
    // a folder on a disk holding a Proton Store's packs, as one
    // downloaded, is not that Store, though its Catalog Copies were read.
    let mut stores = stores;
    let mut seen = Vec::new();
    stores.retain(|given| {
        let first = !seen.contains(given);
        seen.push(given.clone());
        first
    });
    let mut at: Vec<(StoreId, Place)> = Vec::new();
    for (store, place) in &stores {
        let kind = known.iter().find(|s| s.store == *store).map(|s| &s.kind);
        let fits = matches!(
            (kind, place),
            (Some(StoreKind::LocalDisk { .. }), Place::Disk(_))
                | (Some(StoreKind::Proton { .. }), Place::Proton(_))
        );
        if fits && !at.iter().any(|(s, _)| s == store) {
            at.push((*store, place.clone()));
        }
    }
    for (store, place) in stores {
        let kind = known.iter().find(|s| s.store == store).map(|s| &s.kind);
        match (kind, at.iter().find(|(s, _)| *s == store)) {
            (None, _) => warn(
                LeftOutKind::UnknownStore,
                store,
                &place,
                None,
                format!(
                    "the recovered Catalog does not know the Store in {place}, so its \
                     Copies are not used"
                ),
            ),
            (Some(_), Some((_, reached_at))) if *reached_at != place => warn(
                LeftOutKind::SameStore,
                store,
                &place,
                Some(reached_at.into()),
                format!(
                    "{place} is the same Store as {reached_at}, which this Device reaches \
                     it at; its Catalog Copies were read too"
                ),
            ),
            (Some(kind), None) => {
                let (instead, recorded) = match kind {
                    StoreKind::Vault { .. } => (StoreEntry::Vault, "a Device's Vault".into()),
                    StoreKind::LocalDisk { path, .. } => (
                        StoreEntry::LocalDisk { path: path.clone() },
                        "a folder on a disk".into(),
                    ),
                    StoreKind::Proton { folder, .. } => (
                        StoreEntry::Proton {
                            folder: folder.clone(),
                        },
                        format!("a folder in Proton Drive, {folder}"),
                    ),
                };
                warn(
                    LeftOutKind::OtherKind,
                    store,
                    &place,
                    Some(instead),
                    format!(
                        "{place} holds the Store the recovered Catalog records as {recorded}, \
                         so this Device does not reach it there; its Catalog Copies were read"
                    ),
                )
            }
            (Some(StoreKind::LocalDisk { .. }), Some(_)) => {
                let Place::Disk(path) = place else {
                    unreachable!("only a folder on a disk fits")
                };
                reached.push(Fact::StoreReached {
                    store,
                    device: this,
                    path,
                });
            }
            // The Device that reaches it may still run elsewhere, so it is
            // only read until a code is confirmed (ADR 0023).
            (Some(StoreKind::Proton { .. }), Some(_)) => {
                let Place::Proton(folder) = place else {
                    unreachable!("only a folder in Proton Drive fits")
                };
                taken_over.push((store, folder));
            }
            (Some(StoreKind::Vault { .. }), Some(_)) => unreachable!("a Vault never fits"),
        }
    }
    // The lost Devices' Vaults went with them. While a takeover waits, one
    // may still run, and would take in that its own Vault lost its Copies
    // once it approves this Device: so they are counted lost only when the
    // code is typed back (`Library::take_over`).
    if taken_over.is_empty() {
        let others: Vec<DeviceId> = (known.iter())
            .filter_map(|s| match s.kind {
                StoreKind::Vault { device, .. } if device != this => Some(device),
                _ => None,
            })
            .collect();
        reached.extend(lost_vaults(catalog, &others)?);
    }
    catalog
        .record(Origin::User, reached)
        .await
        .map_err(|e| e.to_string())?;
    Ok((warnings, taken_over))
}

/// What a recovery says besides its counts, each in words.
#[derive(Default)]
pub struct Notes {
    /// What was left out, such as a Catalog Copy a Store holds damaged.
    pub left_out: Vec<LeftOut>,
    /// Proton Stores another Device reached that this Device takes over
    /// once the code is confirmed.
    pub takeover: Option<Takeover>,
}

/// The Stores waiting in `pending`, each in words with the Device that
/// reaches it now; one no longer another Device's Proton Store is left
/// out.
fn waiting_in(catalog: &Catalog, this: DeviceId, pending: &Pending) -> Result<Takeover, String> {
    let known = catalog.read(Stores).map_err(|e| e.to_string())?;
    let waiting: Vec<TakenStore> = (pending.stores().into_iter())
        .filter_map(|(store, folder)| {
            match known.iter().find(|s| s.store == store).map(|s| &s.kind) {
                Some(StoreKind::Proton { device, .. }) if *device != this => Some(TakenStore {
                    store: store.to_string(),
                    place: StoreEntry::Proton { folder },
                    device: Some(device.to_string()),
                }),
                _ => None,
            }
        })
        .collect();
    let stores = (waiting.iter())
        .map(|w| {
            let device = w.device.as_deref().unwrap_or_default();
            format!(
                "{}, which Device {} reached",
                crate::place_named(&w.place),
                &device[..8]
            )
        })
        .collect();
    let devices = (unconfirmed(catalog, pending)?.into_iter())
        .map(|device| device.to_string())
        .collect();
    Ok(Takeover {
        code: pending.shown(),
        stores,
        waiting,
        devices,
    })
}

/// The Devices recovery took as lost (`Pending::lost`) that are still in
/// the Library and have not approved this one with the code of `pending`:
/// their Vaults' Copies still count toward the Rule until the code is
/// typed back. A Device removed since had its Vault counted lost then; one
/// that joined since is not among them.
fn unconfirmed(catalog: &Catalog, pending: &Pending) -> Result<Vec<DeviceId>, String> {
    let current = catalog.read(Devices).map_err(|e| e.to_string())?;
    Ok(pending.unconfirmed(&current))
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
        keys.join(APPROVED),
        home.join(FOUNDING),
        home.join(crate::link::JOINING),
        home.join(takeover::FILE),
    ] {
        // With what `durable::write` may have left beside it.
        let mut beside = file.clone().into_os_string();
        beside.push(".new");
        let _ = std::fs::remove_file(beside);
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
        Arc::new(crate::wake::Wall),
    )
    .map_err(|e| e.to_string())
}

pub fn random_key() -> Result<[u8; 32], String> {
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|e| format!("no randomness available: {e}"))?;
    Ok(key)
}

fn write_key(path: &Path, key: &[u8; 32]) -> Result<(), String> {
    crate::durable::write(path, key).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn read_key(path: &Path) -> Result<[u8; 32], String> {
    let bytes = zeroize::Zeroizing::new(
        std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?,
    );
    bytes[..]
        .try_into()
        .map_err(|_| format!("{} is not a 32-byte key", path.display()))
}

/// The words of the Recovery phrase `confirm_phrase` asks back, so the
/// user shows they wrote it down (ADR 0026, point 11).
pub mod phrase_check {
    use fridrive_protocol::PhraseWord;

    /// How many words are asked back.
    const ASKED: usize = 3;

    /// `ASKED` positions of a phrase of `words` words, counted from 1, at
    /// random and in order.
    pub fn pick(words: usize) -> Result<Vec<u32>, String> {
        let mut picked = Vec::with_capacity(ASKED);
        while picked.len() < ASKED.min(words) {
            let mut bytes = [0u8; 4];
            getrandom::fill(&mut bytes).map_err(|e| format!("no randomness available: {e}"))?;
            // Taking the remainder biases it too little to matter.
            let position = u32::from_le_bytes(bytes) % words as u32 + 1;
            if !picked.contains(&position) {
                picked.push(position);
            }
        }
        picked.sort_unstable();
        Ok(picked)
    }

    /// The positions `asked` whose word in `given` is wrong or missing,
    /// matched whatever its case and the spaces around it.
    pub fn wrong(phrase: &[String], asked: &[u32], given: &[PhraseWord]) -> Vec<u32> {
        asked
            .iter()
            .copied()
            .filter(|&position| {
                let right = (position as usize)
                    .checked_sub(1)
                    .and_then(|i| phrase.get(i));
                !given.iter().any(|g| {
                    g.position == position
                        && right.is_some_and(|right| g.word.trim().eq_ignore_ascii_case(right))
                })
            })
            .collect()
    }
}

/// The old chunk wait as the Vault keeps it (`None` for never), as the
/// protocol says it.
pub fn old_chunk_wait(days: Option<u32>) -> fridrive_protocol::OldChunkWait {
    match days {
        Some(days) => fridrive_protocol::OldChunkWait { days, never: false },
        None => fridrive_protocol::OldChunkWait {
            days: 0,
            never: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name merged from another Device that this FriDrive would refuse,
    /// as one from a newer FriDrive allowing longer names, is not carried:
    /// carrying it would refuse the removal it goes with.
    #[tokio::test]
    async fn a_name_this_fridrive_would_refuse_is_not_carried() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("library.sqlite");
        let catalog = open_catalog(path.clone(), LibraryId([3; 16]), &[1; 32]).unwrap();
        let (this, old, new) = (
            DeviceKey::from_bytes(&[1; 32]).device(),
            DeviceId([2; 32]),
            DeviceId([4; 32]),
        );
        let approved = [this, old, new].map(|device| Fact::DeviceApproved { device });
        (catalog.record(Origin::User, approved.to_vec()).await).unwrap();
        let good = Fact::DeviceNamed {
            device: old,
            name: "Desk computer".into(),
        };
        catalog.record(Origin::User, vec![good]).await.unwrap();
        assert!(
            catalog
                .look(|view| name_carried(view, old, new))
                .unwrap()
                .is_some()
        );

        // As merged: `apply` takes any name.
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "UPDATE named SET name = ?2 WHERE device = ?1",
            rusqlite::params![old.0.as_slice(), "n".repeat(200)],
        )
        .unwrap();
        drop(db);
        assert_eq!(
            catalog.look(|view| name_carried(view, old, new)).unwrap(),
            None
        );
        let mut facts = catalog.look(|view| removal(view, old)).unwrap();
        facts.extend(catalog.look(|view| name_carried(view, old, new)).unwrap());
        catalog.record(Origin::User, facts).await.unwrap();
    }
}
