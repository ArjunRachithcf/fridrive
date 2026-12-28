//! The Catalog: every record about a Library, behind the interface chosen in
//! `docs/design/catalog.md`. Callers write with `record` and read with `read`;
//! the SQLite schema stays inside this crate.
//!
//! This cut holds Devices, Files, their Versions, which Files are in the
//! Trash, the Stores, the Library's Rule, the Copies each Store holds and
//! the Review queue's questions about two Files found at one path and the
//! Jobs that put Copies in Stores, with their leases (ADR 0006),
//! tells listeners when it changes, and keeps every change in a signed log
//! that Devices exchange with `ops_after` and `merge` (ADR 0003). Undo and
//! Trash expiry arrive with the tickets that need them.

mod apply;
mod log;
mod reach;
mod rewind;
mod standing;

pub use log::{Frontier, Heads, HeldBack, LastSent, MergeReport, OpBatch, Reason, SignedOp};
pub use reach::{OutOfReach, OutOfReachOf, Unreachable, WithoutCopy};

use standing::Standing;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

/// Where the Catalog keeps its records.
pub enum Db {
    File(PathBuf),
    /// For tests.
    Memory,
}

/// This Device's signing key; the Catalog signs every change with it.
pub struct DeviceKey(SigningKey);

impl DeviceKey {
    pub fn from_bytes(secret: &[u8; 32]) -> DeviceKey {
        DeviceKey(SigningKey::from_bytes(secret))
    }

    pub fn device(&self) -> DeviceId {
        DeviceId(self.0.verifying_key().to_bytes())
    }
}

/// A Library's identity, the same on every Device of it. Every change a
/// Device signs names it, so a change made in one Library is never taken
/// in by another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LibraryId(pub [u8; 16]);

impl std::fmt::Display for LibraryId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// A Device's identity: its public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub [u8; 32]);

impl std::fmt::Display for DeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// A File's identity: random, never derived from its path, so it survives
/// renames and moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(pub [u8; 16]);

impl FileId {
    #[allow(clippy::new_without_default)] // a fresh random id is not a default
    pub fn new() -> FileId {
        FileId(uuid::Uuid::new_v4().into_bytes())
    }
}

impl std::fmt::Display for FileId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

/// Reads the id only in the form `Display` writes it, hyphenated and in
/// lower case, so one id has one spelling; `Err` otherwise.
impl std::str::FromStr for FileId {
    type Err = NotAnId;
    fn from_str(s: &str) -> std::result::Result<FileId, NotAnId> {
        parse_id(s).map(FileId)
    }
}

/// A Version's identity. Recording the same Version again changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VersionId(pub [u8; 16]);

impl VersionId {
    #[allow(clippy::new_without_default)] // a fresh random id is not a default
    pub fn new() -> VersionId {
        VersionId(uuid::Uuid::new_v4().into_bytes())
    }
}

impl std::fmt::Display for VersionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

/// Reads the id only in the form `Display` writes it, hyphenated and in
/// lower case, so one id has one spelling; `Err` otherwise.
impl std::str::FromStr for VersionId {
    type Err = NotAnId;
    fn from_str(s: &str) -> std::result::Result<VersionId, NotAnId> {
        parse_id(s).map(VersionId)
    }
}

/// A string that is no id in the form `Display` writes ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAnId;

impl std::fmt::Display for NotAnId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not an id")
    }
}

impl std::error::Error for NotAnId {}

/// The bytes of a UUID written hyphenated and in lower case, as the ids'
/// `Display` writes it.
fn parse_id(s: &str) -> std::result::Result<[u8; 16], NotAnId> {
    let u = uuid::Uuid::try_parse(s).map_err(|_| NotAnId)?;
    match u.hyphenated().to_string() == s {
        true => Ok(u.into_bytes()),
        false => Err(NotAnId),
    }
}

/// A Store's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StoreId(pub [u8; 16]);

impl StoreId {
    #[allow(clippy::new_without_default)] // a fresh random id is not a default
    pub fn new() -> StoreId {
        StoreId(uuid::Uuid::new_v4().into_bytes())
    }
}

impl std::fmt::Display for StoreId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

/// A Job's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub [u8; 16]);

impl JobId {
    #[allow(clippy::new_without_default)] // a fresh random id is not a default
    pub fn new() -> JobId {
        JobId(uuid::Uuid::new_v4().into_bytes())
    }
}

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

impl std::str::FromStr for StoreId {
    type Err = Error;

    /// Reads a Store id as it is displayed.
    fn from_str(s: &str) -> Result<StoreId> {
        uuid::Uuid::parse_str(s)
            .map(|id| StoreId(id.into_bytes()))
            .map_err(|e| Error(format!("{s:?} is not a Store id: {e}")))
    }
}

/// What a Store is, and which Device reaches it. Only Stores hold Copies:
/// a Source, such as a watched folder, never does (ADR 0001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreKind {
    /// A Device's own Vault, on its disk; `vault` is the Vault's own random
    /// id, so a Vault made again is told from the one that held the Copies.
    Vault { device: DeviceId, vault: [u8; 16] },
    /// A folder on a disk a Device reaches, such as an external drive.
    /// `path` follows the rules on `FileAt`.
    LocalDisk { device: DeviceId, path: PathBuf },
    /// A folder in Proton Drive, such as `/my-files/FriDrive`, which
    /// `device` reaches through the Proton Drive CLI it signed in to.
    /// Offsite.
    Proton { device: DeviceId, folder: String },
}

impl StoreKind {
    /// The Device that reaches it.
    pub fn device(&self) -> DeviceId {
        match self {
            StoreKind::Vault { device, .. }
            | StoreKind::LocalDisk { device, .. }
            | StoreKind::Proton { device, .. } => *device,
        }
    }

    /// Whether its Copies survive the loss of every place the user lives
    /// and works: only a Store in another building, such as Proton Drive.
    pub fn offsite(&self) -> bool {
        matches!(self, StoreKind::Proton { .. })
    }

    /// The kind of media its Store kind gives (ADR 0022). The Device that
    /// reaches a local-disk Store may record another
    /// (`Fact::StoreMedia`): count `StoreRecord::media`.
    pub fn media_by_kind(&self) -> Media {
        match self {
            StoreKind::Vault { .. } => Media::DeviceDisk,
            StoreKind::LocalDisk { .. } => Media::ExternalDisk,
            StoreKind::Proton { .. } => Media::Cloud,
        }
    }
}

/// A kind of media a Store keeps its Copies on: one sort of failure, such
/// as every disk of one sort, takes every Copy on one kind (ADR 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Media {
    /// A Device's own disk, where its Vault is.
    DeviceDisk,
    /// A disk apart from the Device, such as an external drive.
    ExternalDisk,
    /// A cloud provider's storage.
    Cloud,
}

impl Media {
    /// How many kinds of media FriDrive knows: the most a Rule asks for.
    pub const KINDS: u32 = 3;

    /// How an op and the Catalog's tables write it.
    pub(crate) fn code(self) -> u8 {
        match self {
            Media::DeviceDisk => 0,
            Media::ExternalDisk => 1,
            Media::Cloud => 2,
        }
    }

    pub(crate) fn from_code(code: u8) -> Option<Media> {
        match code {
            0 => Some(Media::DeviceDisk),
            1 => Some(Media::ExternalDisk),
            2 => Some(Media::Cloud),
            _ => None,
        }
    }
}

/// Milliseconds since the Unix epoch. Tests pass a manual clock.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
}

/// Who made a write. Only automatic writes become Actions in the Undo window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    User,
    Automatic,
}

/// One thing that became true about the Library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    /// A Device is in the Library. Approving a removed Device is an error:
    /// it was removed for good.
    DeviceApproved { device: DeviceId },
    /// A Device is out of the Library for good, as when its key was copied
    /// from a backup (ADR 0010). Its changes this Device holds still count;
    /// none it made after does, on any Device, whatever its clock says, and
    /// none of those approves or removes anyone, except those another
    /// Device had taken in before it learned of the removal, which `merge`
    /// keeps by removing it again. A Device not approved here yet may be
    /// removed, so an approval of it that arrives later lets it in
    /// nowhere. Removing this Device itself, or one removed already, is an
    /// error. Other Devices take in a removal on its signer's word alone,
    /// as any approved Device may remove any other.
    DeviceRemoved { device: DeviceId },
    /// The person named `device` so. Any Device may name any Device not
    /// removed, itself included, and one not approved here yet; of two
    /// names, the newer by clock is kept. A name `device_name` refuses is
    /// an error. Recorded only when the person names a Device, never on
    /// its own: a kind of op of its own, so a FriDrive from before it
    /// holds it back as unreadable, with every later change of the Device
    /// that recorded it.
    DeviceNamed { device: DeviceId, name: String },
    /// A File appeared at `path` (see `FileAt` for which paths are accepted
    /// and how they are compared). Recording the same `file` at the same
    /// path again changes nothing; the same `file` at a different path, or a
    /// different File at a path another File not in the Trash holds, is an
    /// error.
    FileAdded { file: FileId, path: PathBuf },
    /// A File appeared at `path` on this Device where the Catalog holds
    /// `beside`, a File this Device never held, with other contents
    /// (ADR 0011). Both stay at `path`, and neither takes the other's
    /// Versions; the Review queue asks whether they are one File
    /// (`ReviewQueue`). A `file` the Catalog knows, or a `beside` that is
    /// not at `path`, is an error.
    FileAddedBeside {
        file: FileId,
        path: PathBuf,
        beside: FileId,
    },
    /// The user's answer to the Review queue's question about `file`, found
    /// beside another File (`FileAddedBeside`). The answer every Device
    /// keeps is the earliest by clock (the order changes apply in), even
    /// if it arrives after a later one was applied; any other changes
    /// nothing. Answering a question the Catalog does not hold, or
    /// one already answered, is an error.
    Answered { file: FileId, answer: Answer },
    /// A File was renamed or moved; it keeps its identity. `path` follows
    /// the rules on `FileAt`. A File already at `path` goes to the Trash,
    /// as if deleted, unless it is moved itself after that; one in the
    /// Trash already stays there, with its path.
    /// Moving a File the Catalog does not know is an error.
    FileMoved { file: FileId, path: PathBuf },
    /// A new, unchangeable Version of a File. `content` is the opaque blob the
    /// Vault returns; the Catalog keeps it without reading it. `path` is
    /// where the File was when this Version was made, so history shows what
    /// it was called; it follows the rules on `FileAt`. Recording the same Version again changes nothing;
    /// recording its id with any field different is an error. A File in the
    /// Trash is back with it, as with `FilePutBack`: it was edited where a
    /// Device still held it. By clock, as ever: one edited before it was
    /// deleted stays in the Trash.
    VersionAdded {
        file: FileId,
        version: VersionId,
        path: PathBuf,
        content: Vec<u8>,
        size: u64,
        modified_ms: u64,
    },
    /// A File was deleted: it goes to the Trash. It keeps its path and its
    /// Versions, whatever takes that path later, so it can be put back where
    /// it was. Trashing a File already in the Trash changes nothing; it keeps
    /// the time it was first trashed.
    FileTrashed { file: FileId },
    /// A File in the Trash is back, at the path it kept, or beside it if
    /// another File took that path since. Putting back a File that is not in
    /// the Trash changes nothing.
    FilePutBack { file: FileId },
    /// A new Store. Recording the same Store again changes nothing; its id
    /// with another kind, or a second Store of the same kind for the same
    /// Device (and folder), is an error.
    StoreAdded { store: StoreId, kind: StoreKind },
    /// A local-disk Store is now reached at `path`, as when a drive is
    /// mounted somewhere else; it keeps its Copies. `path` follows the
    /// rules on `FileAt`. Only the Device that reaches it moves it: one
    /// signed by another Device changes nothing, as when a recovered Device
    /// reaches it since. Another Store of the same Device at `path`, or a
    /// Store that is not a local disk, is an error.
    StoreMoved { store: StoreId, path: PathBuf },
    /// A local-disk Store is now reached by `device`, at `path`, as when a
    /// Library is recovered on a new Device; it keeps its Copies. `path`
    /// follows the rules on `FileAt`. Only `device` itself records it: one
    /// signed by another Device changes nothing. Another Store of `device`
    /// at `path`, or a Store that is not a local disk, is an error.
    StoreReached {
        store: StoreId,
        device: DeviceId,
        path: PathBuf,
    },
    /// A Proton Store is now reached by `device`, at `folder` in Proton
    /// Drive, as when a Library is recovered on a new Device from it; it
    /// keeps its Copies. Only `device` itself records it: one signed by
    /// another Device changes nothing. Another Proton Store of `device` at
    /// `folder`, or a Store that is not a Proton one, is an error. A kind
    /// of op of its own, so a FriDrive from before it holds it back as
    /// unreadable instead of applying half of it (ADR 0023).
    ProtonReached {
        store: StoreId,
        device: DeviceId,
        folder: String,
    },
    /// A Store is gone for good, such as a disk lost or broken, and is
    /// retired: it is no Store any more, nothing is put in it, and every
    /// Copy recorded in it is lost, so the Planner makes the Copies the Rule
    /// still needs elsewhere (#140, ADR 0024). A Copy recorded there
    /// afterwards, in any order, changes nothing. The place may be added
    /// again only as a new Store. Any Device may record it. A Vault, a
    /// Store retired already or one the Catalog does not know is an error.
    /// A kind of op of its own, so a FriDrive from before it holds it back
    /// as unreadable instead of applying half of it.
    StoreRetired { store: StoreId },
    /// A Store's kind of media is `media`, not the one its kind gives, as
    /// for a local-disk Store on its Device's own disk, which fails with
    /// that Device (ADR 0022, #193). Only the Device that reaches the Store
    /// records it, and only once it found the Store there, so every Device
    /// counts the Store's media alike; one signed by another Device changes
    /// nothing. A Store that is not a local disk, a kind of media other
    /// than a Device disk or an external disk, or a Store retired, unknown
    /// or reached by another Device is an error. A kind of op of its own,
    /// so a FriDrive from before it holds it back as unreadable instead of
    /// counting the Store as it did.
    StoreMedia { store: StoreId, media: Media },
    /// A Device's Vault was made again, empty, with the id `vault`: the
    /// Copies its Store held are gone. Unknown or other Stores are an error.
    VaultReplaced { store: StoreId, vault: [u8; 16] },
    /// The Library's Rule: every Version should have at least `min_copies`
    /// Copies, on at least `media` kinds of media, `offsite` of them
    /// offsite (ADR 0022). One Rule covers every File until Categories
    /// arrive; setting it again replaces it. A Rule `Rule::check` refuses
    /// is an error.
    RuleSet {
        min_copies: u32,
        media: u32,
        offsite: u32,
    },
    /// A Store holds a Copy of a Version: every pack with its chunks is
    /// there, encrypted. Recording it again changes nothing; an unknown
    /// Version or Store is an error.
    CopyAdded { version: VersionId, store: StoreId },
    /// A Store no longer holds a Copy of a Version, such as when a pack it
    /// needs is gone from the Store. The loss is kept, not forgotten, so a
    /// Copy recorded as held before it does not come back when Devices
    /// sync (ADR 0003); a `CopyAdded` after it does. Recording it again
    /// changes nothing; an unknown Version or Store is an error.
    CopyLost { version: VersionId, store: StoreId },
    /// The person asked for the Copy of a Version in a Vault (`fri get`):
    /// it is theirs, so one kept there as a last resort is kept no more and
    /// never released (ADR 0022). A Copy not kept, or not held, is left as
    /// it is; an unknown Version or Store is an error. A kind of op of its
    /// own, so a FriDrive from before it holds it back as unreadable and
    /// keeps counting the Copy as kept, which loses nothing.
    CopyGot { version: VersionId, store: StoreId },
    /// The Store holds a Catalog Copy, put by the Device that records
    /// this and reaches the Store, with the record of each Copy of
    /// `copies` there and a map of its packs, so the Store is read without
    /// the Device that put it (#197): those Copies count from now on. Each
    /// is named by its Version and when it was recorded held there, and
    /// one recorded again since, as after it was lost and put again, is
    /// left as it is, as is one not held or already counted. A Copy in a
    /// Store that is not a Vault counts toward the Rule, and lets a
    /// Vault's Copy kept as a last resort go, only once this is recorded
    /// after it (`Placement::unmapped` until then). A Vault, a Store the
    /// Catalog does not know or one another Device reaches is an error.
    CopiesMapped {
        store: StoreId,
        copies: Vec<(VersionId, u64)>,
    },
    /// A Job is wanted (ADR 0006). Recording it again changes nothing; its
    /// id with another kind, or an unknown Version or Store, is an error.
    JobWanted { job: JobId, kind: JobKind },
    /// The Device that records it holds the Job until `until_ms`, unless
    /// another claims it after that. Of two claims, the newer by clock
    /// holds it. Claiming an unknown Job is an error; see `Catalog::claim`.
    JobClaimed { job: JobId, until_ms: u64 },
    /// A Job is over: done, or no longer wanted. Recording it again changes
    /// nothing; an unknown Job is an error.
    JobEnded { job: JobId },
}

/// What a Job does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobKind {
    /// Put a Copy of `version` in `store`, from a Vault that holds it.
    Copy { version: VersionId, store: StoreId },
}

/// A Job not ended yet, as `Jobs` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    pub job: JobId,
    pub kind: JobKind,
    pub wanted_ms: u64,
    /// The Device that last claimed it, and until when; the claim lapses
    /// then.
    pub claim: Option<(DeviceId, u64)>,
}

impl Job {
    /// When, in milliseconds since the Unix epoch, this Job counts as
    /// stuck: once it has been open `after_ms`, and its Store has made no
    /// progress on the Jobs ahead of it for as long (`progress_ms`, from
    /// `JobProgress`). Every Device reads the same from its Catalog. A
    /// Store working through a backlog, however slow, ends the Jobs ahead
    /// with their Copies as it goes, so the Jobs behind are not stuck; one
    /// unplugged for good, full or refusing ends none, whether or not its
    /// Device still claims the Job to try it, and whatever else it takes:
    /// a Vault keeping the Versions saved on its own Device, or a Store
    /// that takes later, smaller Versions but not this one. A single
    /// Version that takes over a day to put counts as stuck too, and gets
    /// one Copy more elsewhere. A Copy stuck in one Store does not hold up
    /// the next (ADR 0022, P4).
    pub fn stuck_at(&self, progress_ms: Option<u64>, after_ms: u64) -> u64 {
        (self.wanted_ms)
            .max(progress_ms.unwrap_or(0))
            .saturating_add(after_ms)
    }
}

/// A Job this Device holds, from `Catalog::claim`, until `until_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    pub job: Job,
    pub until_ms: u64,
}

/// What the user says about two Files found at one path (ADR 0011).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// They are one File: the File found second joins the one found first.
    /// Their Versions become one history, the one modified last the
    /// newest, and the File found second is that File from then on: a
    /// change any Device records to it is recorded to the File it joined.
    SameFile,
    /// They are two Files: the one found second is renamed
    /// `name (<Device>).ext`, after the first 8 digits of the key of the
    /// Device it was found on.
    DifferentFiles,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    /// How many Facts were submitted, including replays that changed nothing.
    pub facts: usize,
}

/// A question the Catalog can answer through `read`. Sealed: queries are
/// defined here, so the schema never leaves the Catalog.
pub trait Query: sealed::Run {}

/// The Catalog as it stands, unchanged for as long as it is looked at
/// (`Catalog::look`, `Catalog::decide`).
pub struct View<'a>(&'a Connection);

impl View<'_> {
    pub fn read<Q: Query>(&self, q: Q) -> Result<<Q as sealed::Run>::Output> {
        sealed::Run::run(&q, self.0)
    }

    /// `Catalog::holds_heads`, as it stands.
    pub fn holds_heads(&self, heads: &Heads) -> Result<bool> {
        log::holds(self.0, heads)
    }
}

mod sealed {
    pub trait Run {
        type Output;
        fn run(&self, db: &rusqlite::Connection) -> crate::Result<Self::Output>;
    }
}

/// How many Devices, Files and Versions the Library has. Every File counts,
/// including one in the Trash: it still has its Versions. A File that joined another (`Answer::SameFile`) is that File.
pub struct Summary;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryOutput {
    pub devices: u64,
    pub files: u64,
    /// How many of those are in the Trash.
    pub trashed: u64,
    pub versions: u64,
}

impl Query for Summary {}

impl sealed::Run for Summary {
    type Output = SummaryOutput;
    fn run(&self, db: &Connection) -> Result<SummaryOutput> {
        let count = |table: &str| -> rusqlite::Result<u64> {
            let n: i64 =
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            Ok(n as u64)
        };
        Ok(SummaryOutput {
            devices: count("devices WHERE id NOT IN (SELECT device FROM removed)")?,
            files: count("files WHERE id NOT IN (SELECT file FROM asked WHERE answer = 0)")?,
            trashed: count("trash")?,
            versions: count("versions")?,
        })
    }
}

/// Every Device in the Library, approved and not removed, in the order
/// they were approved here.
pub struct Devices;

impl Query for Devices {}

impl sealed::Run for Devices {
    type Output = Vec<DeviceId>;
    fn run(&self, db: &Connection) -> Result<Vec<DeviceId>> {
        let mut stmt = db.prepare(
            "SELECT id FROM devices WHERE id NOT IN (SELECT device FROM removed)
             ORDER BY rowid",
        )?;
        Ok(stmt
            .query_map([], |r| r.get(0).map(DeviceId))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// Every Device in the Library, as `Devices` lists them, with the name
/// the person gave it (`Fact::DeviceNamed`), if any.
pub struct DeviceDetails;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDetail {
    pub device: DeviceId,
    pub name: Option<String>,
}

impl Query for DeviceDetails {}

impl sealed::Run for DeviceDetails {
    type Output = Vec<DeviceDetail>;
    fn run(&self, db: &Connection) -> Result<Vec<DeviceDetail>> {
        let mut stmt = db.prepare(
            "SELECT devices.id, named.name
             FROM devices LEFT JOIN named ON named.device = devices.id
             WHERE devices.id NOT IN (SELECT device FROM removed)
             ORDER BY devices.rowid",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(DeviceDetail {
                    device: DeviceId(r.get(0)?),
                    name: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// The name the person gave a Device (`Fact::DeviceNamed`), if any, removed
/// or not.
pub struct DeviceName(pub DeviceId);

impl Query for DeviceName {}

impl sealed::Run for DeviceName {
    type Output = Option<String>;
    fn run(&self, db: &Connection) -> Result<Option<String>> {
        Ok(db
            .query_row(
                "SELECT name FROM named WHERE device = ?1",
                [self.0.0.as_slice()],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }
}

/// The most characters a Device's name has (`Fact::DeviceNamed`).
pub const DEVICE_NAME_MAX: usize = 64;

/// Refuses a name a Device cannot have, saying why: empty, with spaces
/// around it, longer than `DEVICE_NAME_MAX` characters, or holding a
/// control character such as a line break, or an invisible one that
/// changes how the text around it shows, such as a zero-width space or a
/// right-to-left override, so no name can pass for another.
pub fn device_name(name: &str) -> std::result::Result<(), String> {
    if name.trim().is_empty() {
        Err("a Device's name cannot be empty".into())
    } else if name.trim() != name {
        Err("a Device's name cannot start or end with spaces".into())
    } else if name.chars().count() > DEVICE_NAME_MAX {
        Err(format!(
            "a Device's name has at most {DEVICE_NAME_MAX} characters"
        ))
    } else if name.chars().any(char::is_control) {
        Err("a Device's name cannot hold a line break or other control character".into())
    } else if name.chars().any(invisible) {
        Err("a Device's name cannot hold an invisible character".into())
    } else {
        Ok(())
    }
}

/// Whether `c` is an invisible formatting character that can reorder or
/// hide the text around it: the direction embeddings, overrides and
/// isolates, the zero-width space, word joiner and other invisible
/// operators, the byte-order mark, the soft hyphen and interlinear
/// annotations. Allowed, as real names need them: the zero-width joiner
/// and non-joiner (emoji sequences such as "👩‍💻", Persian, Indic
/// conjuncts), the direction marks (a Hebrew or Arabic name beside
/// digits), and tag characters (subdivision flags such as Scotland's),
/// which show nothing apart from such a flag.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{180e}' | '\u{200b}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}')
}

/// When this Catalog last heard of each Device in the Library, by any path:
/// the clock time of its newest change held here, or when it was approved,
/// if later or it made none. The clock is the one changes are ordered by,
/// which every change merged pulls forward, so a Device whose own clock runs
/// behind is not taken as long gone. Changes held back (from a newer
/// FriDrive, say) do not count, so such a Device may be heard of later
/// than it was.
pub struct LastHeard;

impl Query for LastHeard {}

impl sealed::Run for LastHeard {
    type Output = BTreeMap<DeviceId, u64>;
    fn run(&self, db: &Connection) -> Result<BTreeMap<DeviceId, u64>> {
        let mut stmt = db.prepare(
            "SELECT id, max(approved_at_ms, coalesce(
                 (SELECT ms FROM ops WHERE ops.device = devices.id
                  ORDER BY seq DESC LIMIT 1), 0))
             FROM devices WHERE id NOT IN (SELECT device FROM removed)",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok((DeviceId(r.get(0)?), r.get::<_, i64>(1)?.max(0) as u64))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// Every Device removed from the Library, in the order they were removed
/// here.
pub struct Removed;

impl Query for Removed {}

impl sealed::Run for Removed {
    type Output = Vec<DeviceId>;
    fn run(&self, db: &Connection) -> Result<Vec<DeviceId>> {
        let mut stmt = db.prepare("SELECT device FROM removed ORDER BY rowid")?;
        Ok(stmt
            .query_map([], |r| r.get(0).map(DeviceId))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// The Devices a removal signed by this Device removes, whatever else
/// removed them too (ADR 0027).
pub struct RemovedBy(pub DeviceId);

impl Query for RemovedBy {}

impl sealed::Run for RemovedBy {
    type Output = Vec<DeviceId>;
    fn run(&self, db: &Connection) -> Result<Vec<DeviceId>> {
        log::removed_by(db, self.0)
    }
}

/// Why this Device no longer writes to its Catalog (ADR 0010). Until it
/// joins the Library again as a new Device, its Catalog still takes in
/// other Devices' changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// Its Catalog was rolled back, as when restored from a backup while
    /// its key survived: another Device or a Store showed it a change of
    /// its own it did not hold, so its next change could reuse a number.
    RolledBack,
    /// Another Device removed it from the Library.
    Removed,
    /// No approval that let it into the Library counts any more: the Device
    /// that approved it was removed before approving it.
    NotApproved,
}

/// The File now at this path, if any. A File in the Trash keeps its path,
/// so it is found here too, if no other has that path since, and of several
/// the last to go there; `Get` tells whether it is in the Trash.
///
/// Every path given to the Catalog must be absolute and must not contain
/// `..`; any other path is refused. Callers pass the spelling the file
/// system reports (as the watcher sees it). The Catalog only normalises it,
/// both when storing and when looking up: `.` segments and trailing slashes
/// are dropped, and on macOS the name is put in Unicode NFC, since APFS
/// treats NFC and NFD spellings as one name. Case is never folded: APFS
/// volumes can be case-sensitive.
///
/// Two Files can be at one path while the Review queue asks about them
/// (`FileAddedBeside`); this gives the one that was there first.
pub struct FileAt(pub PathBuf);

impl Query for FileAt {}

impl sealed::Run for FileAt {
    type Output = Option<FileId>;
    fn run(&self, db: &Connection) -> Result<Option<FileId>> {
        holder(db, &canonical(&self.0)?)
    }
}

/// A File's Versions, oldest first, in the order of the changes that
/// recorded them; a clock that goes backwards does not reorder history.
/// Those of a File that joined another (`Answer::SameFile`) are that
/// File's.
pub struct Versions(pub FileId);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub version: VersionId,
    /// Where the File was when this Version was made, in canonical form.
    pub path: PathBuf,
    pub content: Vec<u8>,
    pub size: u64,
    pub modified_ms: u64,
    /// When the Catalog recorded it, by its clock.
    pub recorded_ms: u64,
    /// The Device that recorded it: where it was saved.
    pub recorded_by: Option<DeviceId>,
}

impl Version {
    /// The columns `read` reads.
    const COLUMNS: &str = "id, path, content, size, modified_ms, recorded_ms, recorded_by";

    fn read(r: &rusqlite::Row) -> rusqlite::Result<Version> {
        Ok(Version {
            version: VersionId(r.get(0)?),
            path: PathBuf::from(OsString::from_vec(r.get(1)?)),
            content: r.get(2)?,
            size: r.get::<_, i64>(3)? as u64,
            modified_ms: r.get::<_, i64>(4)? as u64,
            recorded_ms: r.get::<_, i64>(5)? as u64,
            recorded_by: r.get::<_, Option<[u8; 32]>>(6)?.map(DeviceId),
        })
    }
}

impl Query for Versions {}

impl sealed::Run for Versions {
    type Output = Vec<Version>;
    fn run(&self, db: &Connection) -> Result<Vec<Version>> {
        let mut stmt = db.prepare(&format!(
            "SELECT {} FROM versions WHERE file = ?1 ORDER BY seq",
            Version::COLUMNS
        ))?;
        let file = joined(db, self.0)?;
        Ok(stmt
            .query_map([file.0.as_slice()], Version::read)?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// The Version with an id, if the Catalog holds it.
pub struct VersionById(pub VersionId);

impl Query for VersionById {}

impl sealed::Run for VersionById {
    type Output = Option<Version>;
    fn run(&self, db: &Connection) -> Result<Option<Version>> {
        Ok(db
            .query_row(
                &format!("SELECT {} FROM versions WHERE id = ?1", Version::COLUMNS),
                [self.0.0.as_slice()],
                Version::read,
            )
            .optional()?)
    }
}

/// Every Version the Catalog holds, of every File, a page at a time: at
/// most `limit` of them, ordered by id, after `after`. A page shorter than
/// `limit` is the last. The Catalog is held only for one page, so reading
/// them all does not hold back other reads and writes.
pub struct AllVersions {
    pub after: Option<VersionId>,
    pub limit: u32,
}

impl Query for AllVersions {}

impl sealed::Run for AllVersions {
    type Output = Vec<Version>;
    fn run(&self, db: &Connection) -> Result<Vec<Version>> {
        let mut stmt = db.prepare_cached(&format!(
            "SELECT {} FROM versions WHERE id > ?1 ORDER BY id LIMIT ?2",
            Version::COLUMNS
        ))?;
        let after = self.after.map_or(Vec::new(), |v| v.0.to_vec());
        Ok(stmt
            .query_map(params![after, self.limit], Version::read)?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// The id of every Version the Catalog holds: far quicker to read than
/// the Versions themselves.
pub struct VersionIds;

impl Query for VersionIds {}

impl sealed::Run for VersionIds {
    type Output = HashSet<VersionId>;
    fn run(&self, db: &Connection) -> Result<HashSet<VersionId>> {
        let mut stmt = db.prepare_cached("SELECT id FROM versions")?;
        Ok(stmt
            .query_map([], |r| Ok(VersionId(r.get(0)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// Which of `versions` `store` holds a Copy of, a Copy lost left out:
/// what it holds, whether that counts or not (`Unreached`).
pub struct HeldIn {
    pub store: StoreId,
    pub versions: Vec<VersionId>,
}

impl Query for HeldIn {}

impl sealed::Run for HeldIn {
    type Output = HashSet<VersionId>;
    fn run(&self, db: &Connection) -> Result<HashSet<VersionId>> {
        let mut stmt = db.prepare_cached(
            "SELECT 1 FROM copies WHERE version = ?1 AND store = ?2 AND held = 1",
        )?;
        let mut held = HashSet::new();
        for v in &self.versions {
            if stmt.exists(params![v.0.as_slice(), self.store.0.as_slice()])? {
                held.insert(*v);
            }
        }
        Ok(held)
    }
}

/// Which of `versions` have a Copy recorded lost in `store`, and when, by the
/// clock changes are ordered by, in ms since the Unix epoch.
pub struct LostIn {
    pub store: StoreId,
    pub versions: Vec<VersionId>,
}

impl Query for LostIn {}

impl sealed::Run for LostIn {
    type Output = HashMap<VersionId, u64>;
    fn run(&self, db: &Connection) -> Result<HashMap<VersionId, u64>> {
        let mut stmt = db.prepare_cached(
            "SELECT recorded_ms FROM copies WHERE version = ?1 AND store = ?2 AND held = 0",
        )?;
        let mut lost = HashMap::new();
        for v in &self.versions {
            let at: Option<i64> = stmt
                .query_row(params![v.0.as_slice(), self.store.0.as_slice()], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(at) = at {
                lost.insert(*v, at.max(0) as u64);
            }
        }
        Ok(lost)
    }
}

/// The content of each Version with a Copy that counts in `store`, by
/// Version, `limit` at a time and none before `after`: read in parts, the
/// Catalog is let go between them.
pub struct ContentsIn {
    pub store: StoreId,
    pub after: Option<VersionId>,
    pub limit: u32,
}

impl Query for ContentsIn {}

impl sealed::Run for ContentsIn {
    type Output = Vec<(VersionId, Vec<u8>)>;
    fn run(&self, db: &Connection) -> Result<Vec<(VersionId, Vec<u8>)>> {
        let mut stmt = db.prepare_cached(&format!(
            "SELECT versions.id, versions.content FROM versions
             CROSS JOIN copies ON copies.version = versions.id AND copies.store = ?1
             WHERE versions.id > ?2 AND copies.held = 1 AND copies.mapped = 1 AND {REACHED}
             ORDER BY versions.id LIMIT ?3"
        ))?;
        let after = self.after.map_or(Vec::new(), |v| v.0.to_vec());
        let rows = stmt.query_map(params![self.store.0.as_slice(), after, self.limit], |r| {
            Ok((VersionId(r.get(0)?), r.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The Stores holding a Copy that counts of each Version of a File (see
/// `Placement::stores`), a retired Store left out; a Version no Store
/// holds is left out too. Of one File only, where `Placements` reads the
/// whole Library.
pub struct HoldersOf(pub FileId);

impl Query for HoldersOf {}

impl sealed::Run for HoldersOf {
    type Output = HashMap<VersionId, Vec<StoreId>>;
    fn run(&self, db: &Connection) -> Result<HashMap<VersionId, Vec<StoreId>>> {
        let mut stmt = db.prepare_cached(&format!(
            "SELECT copies.version, copies.store FROM versions
             JOIN copies ON copies.version = versions.id
             JOIN stores ON stores.id = copies.store
             WHERE versions.file = ?1 AND copies.held = 1 AND copies.mapped = 1
               AND stores.retired_ms IS NULL AND {REACHED}
             ORDER BY copies.rowid"
        ))?;
        let file = joined(db, self.0)?;
        let mut holders: HashMap<_, Vec<_>> = HashMap::new();
        for row in stmt.query_map([file.0.as_slice()], |r| {
            Ok((VersionId(r.get(0)?), StoreId(r.get(1)?)))
        })? {
            let (version, store) = row?;
            holders.entry(version).or_default().push(store);
        }
        Ok(holders)
    }
}

/// The File a File is: the one it joined, if it did (`Answer::SameFile`),
/// or else itself.
pub struct Joined(pub FileId);

impl Query for Joined {}

impl sealed::Run for Joined {
    type Output = FileId;
    fn run(&self, db: &Connection) -> Result<FileId> {
        joined(db, self.0)
    }
}

/// What the Catalog knows about one File, if it knows it. For a File that
/// joined another (`Answer::SameFile`), what it knows about that File.
pub struct Get(pub FileId);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// Where it is, or was when it went to the Trash, in canonical form;
    /// `None` only for one with no Version from a Catalog older than the
    /// change log.
    pub path: Option<PathBuf>,
    /// When it went to the Trash, by the Catalog's clock, if it is there.
    pub trashed_ms: Option<u64>,
    /// The Device sure to have held it at `path` with its newest Version:
    /// the one that added it there or recorded that Version there, and
    /// that made any move since. `None` when that is no one Device.
    pub held_by: Option<DeviceId>,
}

impl Query for Get {}

impl sealed::Run for Get {
    type Output = Option<FileRecord>;
    fn run(&self, db: &Connection) -> Result<Option<FileRecord>> {
        Ok(db
            .query_row(
                "SELECT files.path, trash.trashed_ms, files.held_by FROM files
                 LEFT JOIN trash ON trash.file = files.id
                 WHERE files.id = ?1",
                [joined(db, self.0)?.0.as_slice()],
                |r| {
                    Ok(FileRecord {
                        path: r
                            .get::<_, Option<Vec<u8>>>(0)?
                            .map(|b| PathBuf::from(OsString::from_vec(b))),
                        trashed_ms: r.get::<_, Option<i64>>(1)?.map(|ms| ms as u64),
                        held_by: r.get::<_, Option<[u8; 32]>>(2)?.map(DeviceId),
                    })
                },
            )
            .optional()?)
    }
}

/// Every File at a path and not in the Trash, by path (as bytes).
pub struct Files;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub file: FileId,
    /// In canonical form.
    pub path: PathBuf,
}

impl Query for Files {}

impl sealed::Run for Files {
    type Output = Vec<Listed>;
    fn run(&self, db: &Connection) -> Result<Vec<Listed>> {
        let mut stmt = db.prepare(
            "SELECT files.id, files.path FROM files
             WHERE files.path IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM trash WHERE trash.file = files.id)
             ORDER BY files.path, files.id",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Listed {
                    file: FileId(r.get(0)?),
                    path: PathBuf::from(OsString::from_vec(r.get(1)?)),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// Part of `Files`: those just past `after`, keeping only those whose path
/// holds `query` whatever its case, at most `most`. They are in the same
/// order, by path as bytes then id (two Files share a path while the Review
/// queue asks about them); or `newest` first, by when each one's newest
/// Version was recorded, one without any last, and those of one moment by
/// path. With `trashed`, the Files in the Trash instead, each at the path it
/// kept, the `newest` being the one deleted last. With `unreached`, only those
/// of them with a Version out of reach (`OutOfReach`).
///
/// It looks at `within` Files at most, so that a query that fits few never
/// keeps the Catalog from others for long: `FilesPart::next` is where to go
/// on. Otherwise a part costs what it holds, not the whole Library.
pub struct FilesFrom {
    pub after: Option<Place>,
    pub query: Option<String>,
    pub trashed: bool,
    pub newest: bool,
    pub unreached: bool,
    pub most: usize,
    pub within: usize,
}

/// Where a File stands in the order `FilesFrom` lists them in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// When it changed or was deleted; it counts only for `newest`.
    pub at_ms: u64,
    pub path: PathBuf,
    pub file: FileId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesPart {
    pub files: Vec<Listed>,
    /// The last File looked at, unless there are no more.
    pub next: Option<Place>,
}

impl Query for FilesFrom {}

impl sealed::Run for FilesFrom {
    type Output = FilesPart;
    fn run(&self, db: &Connection) -> Result<FilesPart> {
        // Lower case beyond ASCII, which SQLite's `lower` is not.
        let query = (self.query.as_deref())
            .filter(|q| !q.is_empty())
            .map(str::to_lowercase);
        let mut part = FilesPart {
            files: Vec::new(),
            next: None,
        };
        let mut looked = 0;
        let mut out = db.prepare_cached(
            "SELECT 1 FROM out_of_reach INDEXED BY out_of_reach_by_file WHERE file = ?1",
        )?;
        // Whether there is room for more.
        let mut walk = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Result<bool> {
            let mut stmt = db.prepare_cached(sql)?;
            let mut rows = stmt.query(params)?;
            loop {
                if part.files.len() >= self.most || looked >= self.within {
                    return Ok(false);
                }
                let Some(row) = rows.next()? else {
                    return Ok(true);
                };
                looked += 1;
                let (file, at_ms) = (FileId(row.get(0)?), row.get::<_, i64>(1)? as u64);
                let path = PathBuf::from(OsString::from_vec(row.get(2)?));
                if (query.as_deref())
                    .is_none_or(|q| path.to_string_lossy().to_lowercase().contains(q))
                    && (!self.unreached || out.exists([file.0.as_slice()])?)
                {
                    part.files.push(Listed {
                        file,
                        path: path.clone(),
                    });
                }
                part.next = Some(Place { at_ms, path, file });
            }
        };
        // Each statement walks an index in order, from the very place.
        let whole = match (&self.after, self.newest) {
            (None, false) => walk(BY_PATH, &[&self.trashed])?,
            (Some(at), false) => {
                let path = at.path.as_os_str().as_bytes();
                walk(BY_PATH_AFTER, &[&self.trashed, &path, &at.file.0])?
            }
            (None, true) => walk(NEWEST_BEFORE, &[&self.trashed, &i64::MAX])?,
            (Some(at), true) => {
                let path = at.path.as_os_str().as_bytes();
                let ms = i64::try_from(at.at_ms).unwrap_or(i64::MAX);
                walk(
                    NEWEST_OF_ONE_MOMENT,
                    &[&self.trashed, &ms, &path, &at.file.0],
                )? && walk(NEWEST_BEFORE, &[&self.trashed, &ms])?
            }
        };
        if whole {
            part.next = None;
        }
        Ok(part)
    }
}

const BY_PATH: &str = "SELECT files.id, 0, files.path FROM files
     WHERE files.path IS NOT NULL
       AND ?1 = EXISTS (SELECT 1 FROM trash WHERE trash.file = files.id)
     ORDER BY files.path, files.id";
const BY_PATH_AFTER: &str = "SELECT files.id, 0, files.path FROM files
     WHERE (files.path, files.id) > (?2, ?3)
       AND ?1 = EXISTS (SELECT 1 FROM trash WHERE trash.file = files.id)
     ORDER BY files.path, files.id";
const NEWEST_OF_ONE_MOMENT: &str = "SELECT file, at_ms, path FROM listed
     WHERE trashed = ?1 AND at_ms = ?2 AND (path, file) > (?3, ?4)
     ORDER BY path, file";
const NEWEST_BEFORE: &str = "SELECT file, at_ms, path FROM listed
     WHERE trashed = ?1 AND at_ms < ?2 ORDER BY at_ms DESC, path, file";

/// The Files of `FilesFrom` with `newest`, those in the Trash apart: when each
/// changed, or was deleted, and its path. It follows from the tables ops
/// change, which it is kept in step with by triggers, so that the first page
/// of a large Library costs no more than that of a small one.
const LISTED: &str = "
    CREATE TABLE listed (
        file BLOB PRIMARY KEY,
        trashed INTEGER NOT NULL,
        at_ms INTEGER NOT NULL,
        path BLOB NOT NULL
    ) WITHOUT ROWID;
    CREATE INDEX listed_newest ON listed (trashed, at_ms DESC, path, file);";

/// What `listed` holds of `files`.
const LISTING: &str = "INSERT INTO listed (file, trashed, at_ms, path)
    SELECT files.id, trash.file IS NOT NULL,
        coalesce(trash.trashed_ms,
            (SELECT recorded_ms FROM versions WHERE versions.file = files.id
             ORDER BY seq DESC LIMIT 1),
            0),
        files.path
    FROM files LEFT JOIN trash ON trash.file = files.id
    WHERE files.path IS NOT NULL";

/// The triggers that keep `listed` in step: what each is made `AFTER`, and
/// what it does. Those for what every scan and save does change only what
/// that changes in the File's row; the others write the row anew.
fn listing_triggers() -> [(&'static str, String); 9] {
    let anew = |file: &str| {
        format!("DELETE FROM listed WHERE file = {file}; {LISTING} AND files.id = {file};")
    };
    // Out of the Trash, at its newest Version there is now.
    let at_newest = "at_ms = coalesce(
        (SELECT recorded_ms FROM versions WHERE file = old.file ORDER BY seq DESC LIMIT 1), 0)";
    [
        (
            "INSERT ON files WHEN new.path IS NOT NULL",
            format!("{LISTING} AND files.id = new.id;"),
        ),
        (
            "UPDATE OF id, path ON files WHEN old.id != new.id OR old.path IS NOT new.path",
            anew("old.id") + &anew("new.id"),
        ),
        (
            "DELETE ON files",
            "DELETE FROM listed WHERE file = old.id;".into(),
        ),
        (
            // One taken back into history need not be the newest.
            "INSERT ON versions",
            "UPDATE listed SET at_ms = new.recorded_ms
             WHERE file = new.file AND trashed = 0 AND NOT EXISTS
                 (SELECT 1 FROM versions WHERE file = new.file AND seq > new.seq);"
                .into(),
        ),
        (
            "UPDATE OF seq, file, recorded_ms ON versions",
            anew("old.file") + &anew("new.file"),
        ),
        (
            "DELETE ON versions",
            format!("UPDATE listed SET {at_newest} WHERE file = old.file AND trashed = 0;"),
        ),
        (
            "INSERT ON trash",
            "UPDATE listed SET trashed = 1, at_ms = new.trashed_ms WHERE file = new.file;".into(),
        ),
        (
            "UPDATE OF file, trashed_ms ON trash",
            anew("old.file") + &anew("new.file"),
        ),
        (
            "DELETE ON trash",
            format!("UPDATE listed SET trashed = 0, {at_newest} WHERE file = old.file;"),
        ),
    ]
}

/// Makes `listed` where it is not there yet, in one transaction, so that it is
/// never there without its rows or its triggers.
fn list(conn: &Connection) -> Result<()> {
    let there = |db: &Connection| -> rusqlite::Result<bool> {
        db.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'listed')",
            [],
            |r| r.get(0),
        )
    };
    if there(conn)? {
        return Ok(());
    }
    let tx = writing_unchecked(conn)?;
    // Another connection may have just made it.
    if !there(&tx)? {
        make_list(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

/// Makes `listed` from the tables as they are, with its triggers. Call it in
/// a transaction.
pub(crate) fn make_list(db: &Connection) -> Result<()> {
    db.execute_batch(LISTED)?;
    db.execute(LISTING, [])?;
    for (n, (after, does)) in listing_triggers().iter().enumerate() {
        db.execute_batch(&format!(
            "CREATE TRIGGER listed_{n} AFTER {after} BEGIN {does} END;"
        ))?;
    }
    Ok(())
}

/// Takes `listed` away with its triggers, in the transaction that makes it
/// again: it costs less to make once than to keep in step while every table
/// is built again.
pub(crate) fn drop_list(db: &Connection) -> Result<()> {
    for n in 0..listing_triggers().len() {
        db.execute_batch(&format!("DROP TRIGGER IF EXISTS listed_{n}"))?;
    }
    db.execute_batch("DROP TABLE IF EXISTS listed")?;
    Ok(())
}

/// Those of these Files that are at a path or in the Trash, in this order.
pub struct FilesById(pub Vec<FileId>);

impl Query for FilesById {}

impl sealed::Run for FilesById {
    type Output = Vec<Listed>;
    fn run(&self, db: &Connection) -> Result<Vec<Listed>> {
        let mut stmt =
            db.prepare_cached("SELECT path FROM files WHERE id = ?1 AND path IS NOT NULL")?;
        let mut listed = Vec::new();
        for &file in &self.0 {
            let path = stmt
                .query_row([file.0.as_slice()], |r| r.get(0))
                .optional()?;
            listed.extend(path.map(|path| Listed {
                file,
                path: PathBuf::from(OsString::from_vec(path)),
            }));
        }
        Ok(listed)
    }
}

/// The newest Version of a File, the last of `Versions`.
pub struct NewestOf(pub FileId);

impl Query for NewestOf {}

impl sealed::Run for NewestOf {
    type Output = Option<Version>;
    fn run(&self, db: &Connection) -> Result<Option<Version>> {
        let mut stmt = db.prepare_cached(&format!(
            "SELECT {} FROM versions WHERE file = ?1 ORDER BY seq DESC LIMIT 1",
            Version::COLUMNS
        ))?;
        Ok(stmt
            .query_row([self.0.0.as_slice()], Version::read)
            .optional()?)
    }
}

/// What was recorded in the Library since the first of `starts`, and in each
/// span from one of them to the next, the last still going on. They are in
/// rising order, as the starts of days are, and at most `Activity::MOST`.
pub struct Activity {
    pub starts: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityOutput {
    pub all: Done,
    /// One for each of `starts`.
    pub spans: Vec<Done>,
}

/// What was recorded in one span of time, by the clocks of the Devices that
/// recorded it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    pub from_ms: u64,
    pub versions: u64,
    /// How many Files those Versions are of.
    pub files: u64,
    /// How many Files were new.
    pub added: u64,
    /// How many Files were deleted, and are in the Trash still.
    pub trashed: u64,
    /// Where the File is that all of it is about; else the deepest folder
    /// that held every File the Versions are of, or with none, every File
    /// deleted.
    pub path: Option<PathBuf>,
    /// The Device that recorded every one of the Versions, if one did.
    pub device: Option<DeviceId>,
}

impl Query for Activity {}

impl sealed::Run for Activity {
    type Output = ActivityOutput;
    /// What it costs follows how much was recorded since the first start,
    /// not how large the Library is: every write waits for it.
    fn run(&self, db: &Connection) -> Result<ActivityOutput> {
        let Some(&first) = self.starts.first() else {
            return Ok(ActivityOutput {
                all: Done::default(),
                spans: vec![],
            });
        };
        if self.starts.len() > Activity::MOST {
            return Err(Error(format!("at most {} spans at once", Activity::MOST)));
        }
        let ms = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX);
        let from = ms(first);
        let all = self.starts.len();
        // The one the time `at` is in, as all are in rising order.
        let span = |at: i64| self.starts.partition_point(|&start| ms(start) <= at) - 1;
        // Each span, and all of them together last.
        let mut done: Vec<Done> = (self.starts.iter().chain([&first]))
            .map(|&from_ms| Done {
                from_ms,
                ..Done::default()
            })
            .collect();
        let mut devices: Vec<Option<Option<[u8; 32]>>> = vec![None; all + 1];
        // Which of `done` the path of a File counts for, a bit for each.
        let mut told: HashMap<[u8; 16], u64> = HashMap::new();

        let mut stmt = db.prepare_cached(
            "SELECT recorded_ms, file, recorded_by FROM versions WHERE recorded_ms >= ?1",
        )?;
        let mut rows = stmt.query([from])?;
        while let Some(row) = rows.next()? {
            let device: Option<[u8; 32]> = row.get(2)?;
            let told = told.entry(row.get(1)?).or_default();
            for n in [span(row.get(0)?), all] {
                done[n].versions += 1;
                done[n].files += u64::from(*told & 1 << n == 0);
                *told |= 1 << n;
                match &mut devices[n] {
                    Some(one) if *one != device => *one = None,
                    Some(_) => {}
                    none => *none = Some(device),
                }
            }
        }
        for (done, device) in done.iter_mut().zip(devices) {
            done.device = device.flatten().map(DeviceId);
        }

        let mut stmt = db.prepare_cached(
            "SELECT added_at_ms FROM files WHERE added_at_ms >= ?1 AND path IS NOT NULL",
        )?;
        let mut rows = stmt.query([from])?;
        while let Some(row) = rows.next()? {
            done[span(row.get(0)?)].added += 1;
            done[all].added += 1;
        }

        let mut stmt = db.prepare_cached(
            "SELECT trashed_ms, file FROM trash WHERE trashed_ms >= ?1 AND replaced = 0",
        )?;
        let mut rows = stmt.query([from])?;
        while let Some(row) = rows.next()? {
            for n in [span(row.get(0)?), all] {
                done[n].trashed += 1;
                if done[n].versions == 0 {
                    *told.entry(row.get(1)?).or_default() |= 1 << n;
                }
            }
        }

        for (done, ends) in done.iter_mut().zip(ends_of(db, told, all + 1)?) {
            done.path = ends.and_then(|(first, last)| {
                let path = |bytes| PathBuf::from(OsString::from_vec(bytes));
                held_by_both(path(first), &path(last))
            });
        }
        let all = done.pop().unwrap_or_default();
        Ok(ActivityOutput { all, spans: done })
    }
}

impl Activity {
    /// The most `starts` there can be.
    pub const MOST: usize = 63;
}

/// The first and the last path in order.
type Ends = Option<(Vec<u8>, Vec<u8>)>;

/// The first and the last path, in order, of the Files in `told` with each
/// of `count` bits: what both start with, every path between them does.
fn ends_of(db: &Connection, mut told: HashMap<[u8; 16], u64>, count: usize) -> Result<Vec<Ends>> {
    let mut ends: Vec<Ends> = vec![None; count];
    let mut take = |path: Vec<u8>, bits: u64| {
        for (n, ends) in ends.iter_mut().enumerate() {
            if bits & 1 << n == 0 {
                continue;
            }
            match ends {
                None => *ends = Some((path.clone(), path.clone())),
                Some((first, _)) if path < *first => first.clone_from(&path),
                Some((_, last)) if path > *last => last.clone_from(&path),
                Some(_) => {}
            }
        }
    };
    // Reading every path in order is many times faster for each than
    // looking one up, so it is that once many are to be looked up.
    let files: i64 = db.query_row("SELECT ifnull(max(rowid), 0) FROM files", [], |r| r.get(0))?;
    if told.len() as i64 > files / 8 {
        let mut stmt =
            db.prepare_cached("SELECT id, path FROM files WHERE path IS NOT NULL ORDER BY path")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(bits) = told.remove(&row.get::<_, [u8; 16]>(0)?) {
                take(row.get(1)?, bits);
            }
        }
    }
    // One that joined another File has no path but its Versions'.
    let mut stmt = db.prepare_cached(
        "SELECT ifnull(path, (SELECT path FROM versions WHERE file = files.id
                              ORDER BY seq DESC LIMIT 1))
         FROM files WHERE id = ?1",
    )?;
    for (file, bits) in told {
        if let Some(path) = stmt.query_row([file], |r| r.get(0)).optional()?.flatten() {
            take(path, bits);
        }
    }
    Ok(ends)
}

/// `first`, if `last` is the same, else the deepest folder that holds both.
fn held_by_both(first: PathBuf, last: &Path) -> Option<PathBuf> {
    if first == last {
        return Some(first);
    }
    (first.ancestors().skip(1))
        .find(|folder| last.starts_with(folder))
        .map(Path::to_owned)
}

/// The Review queue: every question waiting for the user, oldest first.
/// For now each asks whether two Files found at one path are one File
/// (`FileAddedBeside`, ADR 0011), but for one another File replaced since.
pub struct ReviewQueue;

/// Two Files found at one path; `Fact::Answered` answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The File found second, which the question is about.
    pub file: FileId,
    /// The File that was there first.
    pub beside: FileId,
    /// Where `file` is, in canonical form.
    pub path: PathBuf,
    /// The Device that found `file`.
    pub device: DeviceId,
    /// When it was found, by that Device's clock.
    pub asked_ms: u64,
}

impl Query for ReviewQueue {}

impl sealed::Run for ReviewQueue {
    type Output = Vec<Question>;
    fn run(&self, db: &Connection) -> Result<Vec<Question>> {
        let mut stmt = db.prepare(
            "SELECT asked.file, asked.beside, files.path, asked.device, asked.asked_ms
             FROM asked JOIN files ON files.id = asked.file
             WHERE asked.answer IS NULL AND files.path IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM trash
                               WHERE trash.file = asked.file AND trash.replaced != 0)
             ORDER BY asked.rowid",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Question {
                    file: FileId(r.get(0)?),
                    beside: FileId(r.get(1)?),
                    path: PathBuf::from(OsString::from_vec(r.get(2)?)),
                    device: DeviceId(r.get(3)?),
                    asked_ms: r.get::<_, i64>(4)? as u64,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// What each answer to a question would make of its two Files, as the
/// Catalog holds them now.
pub struct OutlookOf<'a>(pub &'a Question);

/// See `OutlookOf`. An answer is given to exactly this, or not at all
/// (`Catalog::answer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outlook {
    /// The newest Version of the File found second, and of the one there
    /// first.
    pub found: Option<Newest>,
    pub there_first: Option<Newest>,
    /// The newest Version of the one File they would be.
    pub on_top: Option<VersionId>,
    /// Where the File found second is.
    pub path: Option<PathBuf>,
    /// Where the File there first is; `None` once another took its path, so
    /// that it is in the Trash.
    pub there_first_path: Option<PathBuf>,
    /// Where the File found second would be, were they two; `None` if it
    /// stays where it is.
    pub apart: Option<PathBuf>,
    pub found_trashed: bool,
    pub there_first_trashed: bool,
}

/// A File's newest Version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Newest {
    pub version: VersionId,
    pub size: u64,
    pub modified_ms: u64,
}

impl Query for OutlookOf<'_> {}

impl sealed::Run for OutlookOf<'_> {
    type Output = Outlook;
    fn run(&self, db: &Connection) -> Result<Outlook> {
        apply::outlook(db, self.0)
    }
}

/// Every Store, in the order they were added; a retired one is left out.
pub struct Stores;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRecord {
    pub store: StoreId,
    /// A `LocalDisk` path is in canonical form.
    pub kind: StoreKind,
    /// Its kind of media: the one its kind gives, unless the Device that
    /// reaches it recorded another (`Fact::StoreMedia`). Every count of
    /// kinds of media reads this.
    pub media: Media,
}

impl StoreRecord {
    /// A Store whose kind of media is the one its kind gives.
    pub fn new(store: StoreId, kind: StoreKind) -> StoreRecord {
        let media = kind.media_by_kind();
        StoreRecord { store, kind, media }
    }
}

impl Query for Stores {}

impl sealed::Run for Stores {
    type Output = Vec<StoreRecord>;
    fn run(&self, db: &Connection) -> Result<Vec<StoreRecord>> {
        let mut stmt = db.prepare(
            "SELECT id, kind, device, path, vault, media FROM stores
                 WHERE retired_ms IS NULL ORDER BY rowid",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    StoreId(r.get(0)?),
                    r.get::<_, String>(1)?,
                    DeviceId(r.get(2)?),
                    r.get::<_, Option<Vec<u8>>>(3)?,
                    r.get::<_, Option<[u8; 16]>>(4)?,
                    r.get::<_, Option<u8>>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(store, kind, device, path, vault, media)| {
                let kind = match (kind.as_str(), path, vault) {
                    (VAULT, None, Some(vault)) => StoreKind::Vault { device, vault },
                    (LOCAL_DISK, Some(path), None) => StoreKind::LocalDisk {
                        device,
                        path: PathBuf::from(OsString::from_vec(path)),
                    },
                    (PROTON, Some(folder), None) => StoreKind::Proton {
                        device,
                        folder: String::from_utf8_lossy(&folder).into_owned(),
                    },
                    _ => return Err(Error(format!("Store {store} has an unknown kind"))),
                };
                let by_kind = kind.media_by_kind();
                Ok(StoreRecord {
                    store,
                    kind,
                    media: media.and_then(Media::from_code).unwrap_or(by_kind),
                })
            })
            .collect()
    }
}

/// Every Store retired (`Fact::StoreRetired`), in the order they were
/// added.
pub struct RetiredStores;

impl Query for RetiredStores {}

impl sealed::Run for RetiredStores {
    type Output = Vec<StoreId>;
    fn run(&self, db: &Connection) -> Result<Vec<StoreId>> {
        let mut stmt =
            db.prepare("SELECT id FROM stores WHERE retired_ms IS NOT NULL ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| r.get(0).map(StoreId))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

const VAULT: &str = "vault";
const LOCAL_DISK: &str = "local_disk";
const PROTON: &str = "proton";

/// The Library's Rule, if one is set.
pub struct LibraryRule;

/// What every File in the Library should have: at least `min_copies`
/// Copies, on at least `media` kinds of media, `offsite` of them offsite
/// (ADR 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub min_copies: u32,
    /// How many kinds of media (`StoreKind::media`) the Copies are on.
    pub media: u32,
    /// How many of the Copies are in offsite Stores (`StoreKind::offsite`).
    pub offsite: u32,
}

/// How far a Version is from a Rule, part by part; 0 where it is met.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Short {
    pub copies: u32,
    pub media: u32,
    pub offsite: u32,
}

impl Rule {
    /// Refuses a Rule that can never mean anything, saying why: fewer than
    /// 1 Copy, kinds of media below 1, above `min_copies` or above the
    /// kinds FriDrive knows, or more offsite Copies than `min_copies`.
    pub fn check(&self) -> std::result::Result<(), String> {
        let n = self.min_copies;
        let why = if n == 0 {
            "a Rule needs at least 1 Copy".to_owned()
        } else if self.media == 0 {
            "a Rule needs at least 1 kind of media".to_owned()
        } else if self.media > Media::KINDS {
            format!(
                "a Rule can ask for at most {} kinds of media, the kinds FriDrive knows, not {}",
                Media::KINDS,
                self.media
            )
        } else if self.media > n {
            format!(
                "{} kinds of media need at least {} Copies, one on each, not {n}",
                self.media, self.media
            )
        } else if self.offsite > n {
            format!(
                "{} offsite Copies need at least {} Copies, not {n}",
                self.offsite, self.offsite
            )
        } else {
            return Ok(());
        };
        Err(why)
    }

    /// Whether a Device running a FriDrive from before kinds of media and
    /// offsite counts can read this Rule: only with `media` 1 and `offsite`
    /// 0 or 1. Such a Device holds back the op of any other Rule, and every
    /// later op of the Device that made it, until it is updated.
    pub fn older_fridrive_reads(&self) -> bool {
        self.media == 1 && self.offsite <= 1
    }

    /// How far `placement`'s Version is from this Rule, `stores` being every
    /// Store: Copies held, the distinct kinds of media of the Stores
    /// holding them, and how many of those Stores are offsite, each Store
    /// once. Only Copies in a Store count (ADR 0001); a File's original in
    /// a Source never does.
    pub fn short(&self, placement: &Placement, stores: &[StoreRecord]) -> Short {
        let held = u32::try_from(placement.stores.len()).unwrap_or(u32::MAX);
        let holding: Vec<&StoreRecord> = (stores.iter())
            .filter(|s| placement.stores.contains(&s.store))
            .collect();
        let mut media: Vec<Media> = holding.iter().map(|s| s.media).collect();
        media.sort();
        media.dedup();
        let offsite = holding.iter().filter(|s| s.kind.offsite()).count();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Short {
            copies: self.min_copies.saturating_sub(held),
            media: self.media.saturating_sub(count(media.len())),
            offsite: self.offsite.saturating_sub(count(offsite)),
        }
    }

    /// How many more Copies `placement`'s Version needs to meet this Rule,
    /// `stores` being every Store: at least as many as it lacks of
    /// `min_copies`, of offsite Copies and of kinds of media, since each new
    /// kind or offsite Copy needs a Copy of its own.
    pub fn missing(&self, placement: &Placement, stores: &[StoreRecord]) -> u32 {
        let short = self.short(placement, stores);
        short.copies.max(short.media).max(short.offsite)
    }

    /// Whether a Copy of `placement`'s Version in `store` would lessen a
    /// part of this Rule it is short of: any Store while Copies are short,
    /// an offsite one while offsite Copies are, one of a kind of media not
    /// held yet while kinds are. A Store already holding it never does.
    /// The Planner picks only such Stores, and a Copy Job to any other is
    /// no longer needed.
    pub fn helps(&self, placement: &Placement, stores: &[StoreRecord], store: StoreId) -> bool {
        let Some(to) = stores.iter().find(|s| s.store == store) else {
            return false;
        };
        if placement.stores.contains(&store) {
            return false;
        }
        let short = self.short(placement, stores);
        let new_media =
            !(stores.iter()).any(|s| placement.stores.contains(&s.store) && s.media == to.media);
        short.copies > 0
            || (short.offsite > 0 && to.kind.offsite())
            || (short.media > 0 && new_media)
    }

    /// Whether `placement`'s Version lacks an offsite Copy this Rule asks
    /// for.
    pub fn lacks_offsite(&self, placement: &Placement, stores: &[StoreRecord]) -> bool {
        self.short(placement, stores).offsite > 0
    }
}

impl Query for LibraryRule {}

impl sealed::Run for LibraryRule {
    type Output = Option<Rule>;
    fn run(&self, db: &Connection) -> Result<Option<Rule>> {
        Ok(db
            .query_row("SELECT min_copies, media, offsite FROM rule", [], |r| {
                Ok(Rule {
                    min_copies: r.get(0)?,
                    media: r.get(1)?,
                    offsite: r.get(2)?,
                })
            })
            .optional()?)
    }
}

/// Where every Version's Copies are: each Version of every File, including
/// Files in the Trash, in the order they were recorded. A Copy in a Store
/// whose Device was removed is left out (`Unreached`).
pub struct Placements;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub file: FileId,
    pub version: VersionId,
    /// The Stores holding a Copy that counts, in the order each Store's
    /// Copy was first recorded; a Copy lost is left out.
    pub stores: Vec<StoreId>,
    /// The Stores holding a Copy that does not count yet, as its Store
    /// may not hold the Catalog Copy that reads it without the Device
    /// that put it (`Fact::CopiesMapped`, #197). It can be read there all
    /// the same while that Device is there, and the Planner plans it as
    /// held, so it is not put again elsewhere meanwhile.
    pub unmapped: Vec<StoreId>,
}

impl Placement {
    /// Whether a Copy that counts is left once those in the Stores `given_up`
    /// are not: what a step nothing undoes is judged by (see `reach`).
    pub fn left_without(&self, given_up: &[StoreId]) -> bool {
        self.stores.iter().any(|store| !given_up.contains(store))
    }
}

impl Query for Placements {}

impl sealed::Run for Placements {
    type Output = Vec<Placement>;
    fn run(&self, db: &Connection) -> Result<Vec<Placement>> {
        let mut stmt = db.prepare(&format!(
            "SELECT versions.file, versions.id, copies.store, copies.mapped FROM versions
             LEFT JOIN copies ON copies.version = versions.id AND copies.held = 1 AND {REACHED}
             ORDER BY versions.seq, copies.rowid"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                FileId(r.get(0)?),
                VersionId(r.get(1)?),
                r.get::<_, Option<[u8; 16]>>(2)?.map(StoreId),
                r.get::<_, Option<bool>>(3)?.unwrap_or(true),
            ))
        })?;
        let mut placements: Vec<Placement> = Vec::new();
        for row in rows {
            let (file, version, store, mapped) = row?;
            if placements.last().is_none_or(|p| p.version != version) {
                placements.push(Placement {
                    file,
                    version,
                    stores: Vec::new(),
                    unmapped: Vec::new(),
                });
            }
            let last = placements.last_mut().expect("pushed above");
            match mapped {
                true => last.stores.extend(store),
                false => last.unmapped.extend(store),
            }
        }
        Ok(placements)
    }
}

/// Every Copy that waits for its Store's Catalog Copy
/// (`Placement::unmapped`), in the order recorded.
pub struct Waiting;

/// A Copy that waits for its Store's Catalog Copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingCopy {
    pub version: VersionId,
    pub store: StoreId,
    /// When it was recorded held there: what `Fact::CopiesMapped` names it
    /// by, and since when it waits.
    pub recorded_ms: u64,
    /// The Device that recorded it.
    pub recorded_by: Option<DeviceId>,
}

impl Query for Waiting {}

impl sealed::Run for Waiting {
    type Output = Vec<WaitingCopy>;
    fn run(&self, db: &Connection) -> Result<Vec<WaitingCopy>> {
        let mut stmt = db.prepare(&format!(
            "SELECT version, store, recorded_ms, recorded_by FROM copies
             WHERE mapped = 0 AND held = 1 AND {REACHED} ORDER BY rowid"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(WaitingCopy {
                version: VersionId(r.get(0)?),
                store: StoreId(r.get(1)?),
                recorded_ms: r.get::<_, i64>(2)? as u64,
                recorded_by: r.get::<_, Option<[u8; 32]>>(3)?.map(DeviceId),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Picks the Copies in no Store of a removed Device: one there does not
/// count until a current Device reaches the Store (ADR 0010), which a Vault
/// never sees. Read from the tables as they are, so every Device with the
/// same changes counts the same Copies, whatever order they came in.
const REACHED: &str = "copies.store NOT IN
     (SELECT id FROM stores WHERE device IN (SELECT device FROM removed))";

/// Every Copy held in a Store whose Device was removed, by Version and
/// Store, in the order recorded: it counts nowhere until a current Device
/// reaches the Store (`Fact::StoreReached`, `Fact::ProtonReached`).
pub struct Unreached;

impl Query for Unreached {}

impl sealed::Run for Unreached {
    type Output = Vec<(VersionId, StoreId)>;
    fn run(&self, db: &Connection) -> Result<Vec<(VersionId, StoreId)>> {
        let mut stmt = db.prepare(&format!(
            "SELECT version, store FROM copies WHERE held = 1 AND NOT ({REACHED})
             ORDER BY rowid"
        ))?;
        let rows = stmt.query_map([], |r| Ok((VersionId(r.get(0)?), StoreId(r.get(1)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Every Job not ended yet, in the order they were wanted; one of a
/// retired Store is no longer wanted.
pub struct Jobs;

impl Query for Jobs {}

impl sealed::Run for Jobs {
    type Output = Vec<Job>;
    fn run(&self, db: &Connection) -> Result<Vec<Job>> {
        let mut stmt = db.prepare(
            "SELECT id, version, store, wanted_ms, holder, until_ms FROM jobs
             WHERE ended = 0
               AND store NOT IN (SELECT id FROM stores WHERE retired_ms IS NOT NULL)
             ORDER BY rowid",
        )?;
        let rows = stmt.query_map([], job_of)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// A Store's open Jobs, of a Store not retired, in the order wanted, as
/// `Catalog::claim` reads them: through `jobs_open`, so only as far as the
/// one it takes.
const CLAIMABLE: &str = "SELECT id, version, store, wanted_ms, holder, until_ms FROM jobs
     WHERE store = ?1 AND ended = 0
       AND store NOT IN (SELECT id FROM stores WHERE retired_ms IS NOT NULL)
     ORDER BY rowid";

/// The Job a row of `jobs` read as `Jobs` reads it.
fn job_of(r: &rusqlite::Row) -> rusqlite::Result<Job> {
    let claim = match (
        r.get::<_, Option<[u8; 32]>>(4)?,
        r.get::<_, Option<i64>>(5)?,
    ) {
        (Some(holder), Some(until)) => Some((DeviceId(holder), until as u64)),
        _ => None,
    };
    Ok(Job {
        job: JobId(r.get(0)?),
        kind: JobKind::Copy {
            version: VersionId(r.get(1)?),
            store: StoreId(r.get(2)?),
        },
        wanted_ms: r.get::<_, i64>(3)? as u64,
        claim,
    })
}

/// Every Copy a Vault holds as a last resort (ADR 0022), by Version and
/// Vault, in the order recorded: one recorded while a Copy Job into that
/// Vault was open, as the Job that keeps it records it. A Copy recorded
/// otherwise, as by `fri get` or a watched folder, is not one, even after
/// a Job into that Vault ended unneeded; it is released once the Rule is
/// met without it. The Vault of a removed Device is left out.
pub struct KeptInVaults;

impl Query for KeptInVaults {}

impl sealed::Run for KeptInVaults {
    type Output = Vec<(VersionId, StoreId)>;
    fn run(&self, db: &Connection) -> Result<Vec<(VersionId, StoreId)>> {
        let mut stmt = db.prepare(&format!(
            "SELECT copies.version, copies.store FROM copies
             JOIN stores ON stores.id = copies.store AND stores.kind = ?1
             WHERE copies.held = 1 AND copies.kept = 1 AND {REACHED} ORDER BY copies.rowid"
        ))?;
        let rows = stmt.query_map([VAULT], |r| Ok((VersionId(r.get(0)?), StoreId(r.get(1)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The Versions whose Copy in `store` is lost by the word of a Device other
/// than `device`, the last to say: for a Vault and its own Device, a loss
/// it did not record, as a recovered Device that took it as lost does
/// (ADR 0023). Only the Vault's own Device can tell what its Vault holds, so
/// what it recorded lost itself, as it let it go, is none of them, even if
/// another took it as lost before (#406).
pub struct LostByAnother {
    pub store: StoreId,
    pub device: DeviceId,
}

impl Query for LostByAnother {}

impl sealed::Run for LostByAnother {
    type Output = Vec<VersionId>;
    fn run(&self, db: &Connection) -> Result<Vec<VersionId>> {
        let mut stmt = db.prepare(
            "SELECT version FROM copies
             WHERE store = ?1 AND held = 0 AND recorded_by IS NOT NULL AND recorded_by != ?2
             ORDER BY rowid",
        )?;
        let rows = stmt.query_map(
            params![self.store.0.as_slice(), self.device.0.as_slice()],
            |r| Ok(VersionId(r.get(0)?)),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The Versions whose Copy in `store` is held, or else lost, by the word of
/// `device`, the last to say. A Copy that waits is held.
pub struct RecordedBy {
    pub store: StoreId,
    pub device: DeviceId,
    pub held: bool,
}

impl Query for RecordedBy {}

impl sealed::Run for RecordedBy {
    type Output = HashSet<VersionId>;
    fn run(&self, db: &Connection) -> Result<HashSet<VersionId>> {
        let mut stmt = db.prepare_cached(
            "SELECT version FROM copies WHERE store = ?1 AND held = ?2 AND recorded_by = ?3",
        )?;
        let of = params![self.store.0.as_slice(), self.held, self.device.0.as_slice()];
        let rows = stmt.query_map(of, |r| Ok(VersionId(r.get(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// When each Store last had a Copy put in it, by any Device: the newest
/// time a Copy it still holds was recorded, in milliseconds since the Unix
/// epoch. A Store holding no Copy is left out, and one whose Device was
/// removed, whose Copies do not count (`Unreached`).
pub struct LastCopies;

impl Query for LastCopies {}

impl sealed::Run for LastCopies {
    type Output = HashMap<StoreId, u64>;
    fn run(&self, db: &Connection) -> Result<HashMap<StoreId, u64>> {
        let mut stmt = db.prepare(&format!(
            "SELECT store, max(recorded_ms) FROM copies WHERE held = 1 AND {REACHED}
             GROUP BY store"
        ))?;
        let rows = stmt.query_map([], |r| Ok((StoreId(r.get(0)?), r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// For each open Job, when its Store last made progress on the Jobs ahead
/// of it, in milliseconds since the Unix epoch: the newest Copy held there
/// whose own Job, wanted no later than this one, has ended (`Job::stuck_at`).
/// A Copy recorded with no Job, as each Version saved into its own
/// Device's Vault, a Copy recorded lost, and a Job wanted after this one
/// are no progress on it. Jobs with none are left out.
pub struct JobProgress;

impl Query for JobProgress {}

impl sealed::Run for JobProgress {
    type Output = HashMap<JobId, u64>;
    fn run(&self, db: &Connection) -> Result<HashMap<JobId, u64>> {
        // Each Store's ended Jobs with a Copy held, in the order wanted, with
        // the newest such Copy so far; then a binary search per open Job.
        // Joining every open Job with every ended one took 46 s at 10,000 of
        // each, in release (#131).
        let mut ahead: HashMap<StoreId, Vec<(u64, u64)>> = HashMap::new();
        let mut stmt = db.prepare(
            "SELECT k.store, k.wanted_ms, c.recorded_ms FROM jobs k
             JOIN copies c ON c.version = k.version AND c.store = k.store AND c.held = 1
             WHERE k.ended = 1 ORDER BY k.store, k.wanted_ms",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (wanted, recorded) = (r.get::<_, i64>(1)? as u64, r.get::<_, i64>(2)? as u64);
            let store = ahead.entry(StoreId(r.get(0)?)).or_default();
            let newest = store.last().map_or(recorded, |&(_, n)| n.max(recorded));
            store.push((wanted, newest));
        }
        let mut stmt = db.prepare("SELECT id, store, wanted_ms FROM jobs WHERE ended = 0")?;
        let mut rows = stmt.query([])?;
        let mut progress = HashMap::new();
        while let Some(r) = rows.next()? {
            let Some(store) = ahead.get(&StoreId(r.get(1)?)) else {
                continue;
            };
            let wanted = r.get::<_, i64>(2)? as u64;
            let before = store.partition_point(|&(w, _)| w <= wanted);
            if let Some(&(_, newest)) = before.checked_sub(1).and_then(|i| store.get(i)) {
                progress.insert(JobId(r.get(0)?), newest);
            }
        }
        Ok(progress)
    }
}

/// The canonical form of a path, as documented on `FileAt`. v1 runs on Mac
/// and Linux, where a path is bytes.
fn canonical(path: &Path) -> Result<Vec<u8>> {
    if path.as_os_str().is_empty() {
        return Err(Error("path is empty".into()));
    }
    if !path.is_absolute() {
        return Err(Error(format!("path {} is not absolute", path.display())));
    }
    let mut rebuilt = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(Error(format!("path {} contains ..", path.display())));
            }
            other => rebuilt.push(other),
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(s) = rebuilt.to_str() {
        use unicode_normalization::UnicodeNormalization;
        return Ok(s.nfc().collect::<String>().into_bytes());
    }
    Ok(rebuilt.into_os_string().into_vec())
}

/// `fact` with its paths in canonical form, as it is logged.
fn canonical_fact(fact: &Fact) -> Result<Fact> {
    let mut fact = fact.clone();
    match &mut fact {
        Fact::FileAdded { path, .. }
        | Fact::FileMoved { path, .. }
        | Fact::FileAddedBeside { path, .. }
        | Fact::VersionAdded { path, .. }
        | Fact::StoreMoved { path, .. }
        | Fact::StoreReached { path, .. }
        | Fact::StoreAdded {
            kind: StoreKind::LocalDisk { path, .. },
            ..
        } => *path = PathBuf::from(OsString::from_vec(canonical(path)?)),
        _ => {}
    }
    Ok(fact)
}

fn shown(path: &[u8]) -> String {
    Path::new(OsStr::from_bytes(path)).display().to_string()
}

/// The File at a canonical path, if any: of two there (`FileAddedBeside`),
/// the first; with only Files in the Trash there, the last to go there.
fn holder(db: &Connection, path: &[u8]) -> Result<Option<FileId>> {
    Ok(db
        .prepare_cached(
            "SELECT id FROM files LEFT JOIN trash ON trash.file = files.id
             WHERE path = ?1
             ORDER BY trashed_ms IS NOT NULL, trashed_ms DESC, trash.rowid DESC, files.rowid
             LIMIT 1",
        )?
        .query_row([path], |r| r.get(0).map(FileId))
        .optional()?)
}

/// Every File at a canonical path, in the Trash or not, the first first.
fn holders(db: &Connection, path: &[u8]) -> Result<Vec<FileId>> {
    Ok(db
        .prepare_cached("SELECT id FROM files WHERE path = ?1 ORDER BY rowid")?
        .query_map([path], |r| r.get(0).map(FileId))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Every File at a canonical path but those in the Trash, which keep no
/// other from it, the first first.
fn in_use_at(db: &Connection, path: &[u8]) -> Result<Vec<FileId>> {
    Ok(db
        .prepare_cached(
            "SELECT id FROM files WHERE path = ?1
               AND NOT EXISTS (SELECT 1 FROM trash WHERE trash.file = files.id)
             ORDER BY rowid",
        )?
        .query_map([path], |r| r.get(0).map(FileId))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The File `file` is: the one it joined, if it did (`Answer::SameFile`).
fn joined(db: &Connection, mut file: FileId) -> Result<FileId> {
    let mut stmt = db.prepare_cached("SELECT beside FROM asked WHERE file = ?1 AND answer = 0")?;
    // A File joins only one known before it (`FileAddedBeside`), so this
    // ends; the set stops it on a cycle all the same, as a merged op is
    // never checked.
    let mut seen = std::collections::HashSet::from([file]);
    while let Some(into) = stmt
        .query_row([file.0.as_slice()], |r| r.get(0).map(FileId))
        .optional()?
    {
        if !seen.insert(into) {
            break;
        }
        file = into;
    }
    Ok(file)
}

/// Where a File is: `None` when the Catalog does not know it, `Some(None)`
/// when it is no longer at any path.
fn place(db: &Connection, file: FileId) -> Result<Option<Option<Vec<u8>>>> {
    Ok(db
        .query_row(
            "SELECT path FROM files WHERE id = ?1",
            [file.0.as_slice()],
            |r| r.get(0),
        )
        .optional()?)
}

/// Why the Device `me` stopped writing, if it did, `standing` being what
/// its log gives.
fn stopped(db: &Connection, standing: &Standing, me: DeviceId) -> Result<Option<Stopped>> {
    if standing.removed(me) || standing::shown_removed(db, me)? {
        return Ok(Some(Stopped::Removed));
    }
    if standing.unapproved() {
        return Ok(Some(Stopped::NotApproved));
    }
    let why: Option<String> = db
        .query_row("SELECT why FROM stopped", [], |r| r.get(0))
        .optional()?;
    Ok(why.map(|_| Stopped::RolledBack))
}

/// Whether the Device `me` holds the Job `job`, which has not ended.
fn holds(db: &Connection, me: DeviceId, job: JobId) -> Result<bool> {
    let held = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM jobs
         WHERE id = ?1 AND ended = 0 AND holder = ?2 AND until_ms IS NOT NULL
           AND store NOT IN (SELECT id FROM stores WHERE retired_ms IS NOT NULL))",
        rusqlite::params![job.0, me.0],
        |r| r.get(0),
    )?;
    Ok(held)
}

/// A write `Catalog::write` makes.
enum Write {
    Fact(Fact),
    /// `Fact::CopyLost` (`lost`) or `Fact::CopyGot`, only while the Copy
    /// of `version` in `store` is still kept (`Catalog::release`,
    /// `Catalog::got`).
    IfKept {
        version: VersionId,
        store: StoreId,
        lost: bool,
    },
    /// `Fact::Answered`, only while the answer still does what `seen` says
    /// (`Catalog::answer`).
    IfSeen {
        question: Question,
        seen: Outlook,
        answer: Answer,
    },
    /// Nothing itself: the writes after it are made only while this Device
    /// holds the Job (`Catalog::finish_held`). It is always the first.
    IfHeld(JobId),
    /// Removes a removed Device again, naming `upto` of its changes.
    Raise {
        device: DeviceId,
        upto: u64,
    },
}

fn to_i64(n: u64, what: &str) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error(format!("{what} {n} is out of range")))
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "catalog: {}", self.0)
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Wakes its listener after the Catalog changes, through `changes`. Writes
/// made while the listener is busy wake it once, so it never falls behind:
/// it re-reads what it needs each time it wakes.
#[derive(Debug)]
pub struct Changes(tokio::sync::watch::Receiver<()>);

impl Changes {
    /// Waits for a write recorded since this was made or last woke.
    /// Returns `false` once the Catalog is gone.
    pub async fn next(&mut self) -> bool {
        self.0.changed().await.is_ok()
    }

    /// Whether nothing was recorded since this was made or last woke.
    pub fn none(&self) -> bool {
        matches!(self.0.has_changed(), Ok(false))
    }
}

pub struct Catalog {
    db: Mutex<Connection>,
    /// Held from reading the Jobs to recording a claim, so two claims here
    /// never take one Job.
    claiming: tokio::sync::Mutex<()>,
    /// What each removed Device handed over since this was opened
    /// (`merge_from_removed`).
    handed: Mutex<BTreeMap<DeviceId, Frontier>>,
    changed: tokio::sync::watch::Sender<()>,
    clock: Arc<dyn Clock>,
    library: LibraryId,
    key: DeviceKey,
}

/// Begins a transaction that writes. It takes the write lock at once
/// (`BEGIN IMMEDIATE`), so another connection writing makes it wait, up to
/// the busy timeout: a transaction begun as a reader that then writes is
/// refused as locked at once, without waiting, when another connection
/// wrote since it began reading.
fn writing(db: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    db.transaction_with_behavior(TransactionBehavior::Immediate)
}

/// [`writing`], for a connection not held mutably.
fn writing_unchecked(db: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(db, TransactionBehavior::Immediate)
}

impl Catalog {
    /// Opens the Catalog of `library`. A Catalog keeps the Library it was
    /// opened for; opening it for another is an error.
    pub fn open(
        db: Db,
        library: LibraryId,
        key: DeviceKey,
        clock: Arc<dyn Clock>,
    ) -> Result<Catalog> {
        let conn = match db {
            Db::File(path) => Connection::open(path)?,
            Db::Memory => Connection::open_in_memory()?,
        };
        // A write waits for another connection to the file (a check, the
        // `fri` tools, a test) instead of failing at once as locked.
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        // Room for every statement `apply` runs: the triggers of its tables
        // are prepared with each, which costs more than running it.
        conn.set_prepared_statement_cache_capacity(128);
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             -- A commit acknowledged is on disk, even after a power cut:
             -- on macOS only a full fsync flushes the disk's cache (#220).
             PRAGMA synchronous = FULL;
             PRAGMA fullfsync = ON;
             PRAGMA checkpoint_fullfsync = ON;
             PRAGMA foreign_keys = ON;
             -- The rewind log's triggers give every write a statement
             -- journal; in a temp file it halves the speed of a merge. No
             -- statement changes more than 10,000 rows, so it stays small,
             -- but for what a Device removed or a Store taken over leaves out
             -- of reach or brings back (`reach`): some 100 bytes a Version.
             PRAGMA temp_store = MEMORY;
             CREATE TABLE IF NOT EXISTS devices (
                 id BLOB PRIMARY KEY,
                 approved_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS files (
                 id BLOB PRIMARY KEY,
                 -- NULL once it joined another File. Two Files not in the
                 -- Trash share a path only while the Review queue asks
                 -- about them.
                 path BLOB,
                 added_at_ms INTEGER NOT NULL,
                 held_by BLOB            -- see `FileRecord::held_by`
             );
             CREATE TABLE IF NOT EXISTS versions (
                 seq INTEGER PRIMARY KEY,
                 id BLOB NOT NULL UNIQUE,
                 file BLOB NOT NULL REFERENCES files (id),
                 path BLOB NOT NULL,
                 content BLOB NOT NULL,
                 size INTEGER NOT NULL,
                 modified_ms INTEGER NOT NULL,
                 recorded_ms INTEGER NOT NULL,
                 recorded_by BLOB        -- the Device that recorded it
             );
             CREATE TABLE IF NOT EXISTS trash (
                 file BLOB PRIMARY KEY REFERENCES files (id),
                 trashed_ms INTEGER NOT NULL,
                 -- 0 deleted; else another File was moved over it, and it
                 -- is back once moved itself (`apply::REPLACED`).
                 replaced INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS stores (
                 id BLOB PRIMARY KEY,
                 kind TEXT NOT NULL,     -- 'vault', 'local_disk' or 'proton'
                 device BLOB NOT NULL,   -- the Device that reaches it
                 path BLOB,              -- a local disk's or Proton folder
                 vault BLOB,             -- a Vault's own id
                 added_at_ms INTEGER NOT NULL,
                 retired_ms INTEGER,     -- when it was retired, if it was
                 media INTEGER           -- `Media::code` its Device recorded
             );
             CREATE TABLE IF NOT EXISTS rule (
                 one INTEGER PRIMARY KEY CHECK (one = 1),
                 min_copies INTEGER NOT NULL,
                 offsite INTEGER NOT NULL DEFAULT 0, -- how many Copies offsite
                 media INTEGER NOT NULL DEFAULT 1    -- on how many kinds of media
             );
             -- Every Job wanted; only Copy Jobs so far.
             CREATE TABLE IF NOT EXISTS jobs (
                 id BLOB PRIMARY KEY,
                 version BLOB NOT NULL,
                 store BLOB NOT NULL,
                 wanted_ms INTEGER NOT NULL,
                 holder BLOB,            -- the Device that claimed it last
                 until_ms INTEGER,       -- when that claim lapses
                 ended INTEGER NOT NULL DEFAULT 0
             );
             -- A lost Copy keeps its row, with held = 0.
             CREATE TABLE IF NOT EXISTS copies (
                 version BLOB NOT NULL REFERENCES versions (id),
                 store BLOB NOT NULL REFERENCES stores (id),
                 recorded_ms INTEGER NOT NULL, -- when `held` last changed
                 held INTEGER NOT NULL DEFAULT 1,
                 -- 1 when recorded held while a Copy Job into its Store
                 -- was open: a Copy a Vault keeps as a last resort.
                 kept INTEGER NOT NULL DEFAULT 0,
                 -- The Device whose change set `held` last.
                 recorded_by BLOB,
                 -- 0 while a Copy in a Store that is not a Vault waits
                 -- for its Catalog Copy there (`CopiesMapped`, #197).
                 mapped INTEGER NOT NULL DEFAULT 1,
                 PRIMARY KEY (version, store)
             );
             CREATE TABLE IF NOT EXISTS library (
                 one INTEGER PRIMARY KEY CHECK (one = 1),
                 id BLOB NOT NULL
             );
             -- The name the person gave a Device (`DeviceNamed`),
             -- approved or not.
             CREATE TABLE IF NOT EXISTS named (
                 device BLOB PRIMARY KEY,
                 name TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS removed (
                 device BLOB PRIMARY KEY,
                 removed_at_ms INTEGER NOT NULL
             );
             -- A File found at a path beside one its Device never held,
             -- and the answer to whether they are one (ADR 0011).
             CREATE TABLE IF NOT EXISTS asked (
                 file BLOB PRIMARY KEY REFERENCES files (id),
                 beside BLOB NOT NULL REFERENCES files (id),
                 device BLOB NOT NULL,  -- the Device that found it
                 asked_ms INTEGER NOT NULL,
                 answer INTEGER         -- NULL waiting, 0 same, 1 different
             );
             -- Why this Device stopped writing, if it did; not an op.
             CREATE TABLE IF NOT EXISTS stopped (
                 one INTEGER PRIMARY KEY CHECK (one = 1),
                 why TEXT NOT NULL
             );",
        )?;
        // A Catalog made before two Files could share a path. SQLite's
        // way to change a constraint: a new table, the rows copied with
        // their rowids, renamed in place.
        let unique_paths: bool = conn.query_row(
            "SELECT count(*) FROM sqlite_master
             WHERE type = 'table' AND name = 'files' AND sql LIKE '%path BLOB UNIQUE%'",
            [],
            |r| r.get(0),
        )?;
        if unique_paths {
            let rebuilt = conn.execute_batch(
                "PRAGMA foreign_keys = OFF;
                 BEGIN IMMEDIATE;
                 CREATE TABLE files_shared (
                     id BLOB PRIMARY KEY,
                     path BLOB,
                     added_at_ms INTEGER NOT NULL
                 );
                 INSERT INTO files_shared (rowid, id, path, added_at_ms)
                     SELECT rowid, id, path, added_at_ms FROM files;
                 DROP TABLE files;
                 ALTER TABLE files_shared RENAME TO files;
                 COMMIT;
                 PRAGMA foreign_keys = ON;",
            );
            if let Err(e) = rebuilt {
                // Left as it was; best effort, as the error is returned.
                let _ = conn.execute_batch("ROLLBACK; PRAGMA foreign_keys = ON;");
                return Err(e.into());
            }
        }
        // By path, and in order of path and id for `FilesFrom`; it takes
        // the place of an index on path alone, which an older build made
        // (and makes again, harmlessly, if it opens this Catalog).
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS files_by_path_and_id ON files (path, id);
             DROP INDEX IF EXISTS files_by_path;",
        )?;
        conn.execute_batch(log::SCHEMA)?;
        conn.execute_batch(standing::SCHEMA)?;
        conn.execute_batch(rewind::SCHEMA)?;
        let kept: Option<[u8; 16]> = conn
            .query_row("SELECT id FROM library", [], |r| r.get(0))
            .optional()?;
        match kept {
            Some(kept) if kept != library.0 => {
                return Err(Error(format!(
                    "this Catalog belongs to Library {}, not {library}",
                    LibraryId(kept)
                )));
            }
            Some(_) => {}
            None => {
                let tx = writing_unchecked(&conn)?;
                // Asked again under the write lock: another connection
                // may have just named it.
                let kept: Option<[u8; 16]> = tx
                    .query_row("SELECT id FROM library", [], |r| r.get(0))
                    .optional()?;
                if kept.is_none() {
                    // A Catalog made before changes named their Library.
                    log::sign_for(&tx, library, &key)?;
                    tx.execute(
                        "INSERT INTO library (one, id) VALUES (1, ?1)",
                        [library.0.as_slice()],
                    )?;
                }
                tx.commit()?;
            }
        }
        // A Catalog made before Copies could be lost.
        let has_held: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('copies') WHERE name = 'held'",
            [],
            |r| r.get(0),
        )?;
        if !has_held {
            conn.execute(
                "ALTER TABLE copies ADD COLUMN held INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        // A Catalog made before a Rule could ask for an offsite Copy.
        let has_offsite: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('rule') WHERE name = 'offsite'",
            [],
            |r| r.get(0),
        )?;
        if !has_offsite {
            conn.execute(
                "ALTER TABLE rule ADD COLUMN offsite INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        // A Catalog made before a Rule could ask for kinds of media.
        let has_media: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('rule') WHERE name = 'media'",
            [],
            |r| r.get(0),
        )?;
        if !has_media {
            conn.execute(
                "ALTER TABLE rule ADD COLUMN media INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        // A Catalog made before a Store could be retired.
        let has_retired: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('stores') WHERE name = 'retired_ms'",
            [],
            |r| r.get(0),
        )?;
        if !has_retired {
            conn.execute("ALTER TABLE stores ADD COLUMN retired_ms INTEGER", [])?;
        }
        // A Catalog made before a Store's Device could record its kind of
        // media: no op set it yet, so no rebuild is needed.
        let has_store_media: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('stores') WHERE name = 'media'",
            [],
            |r| r.get(0),
        )?;
        if !has_store_media {
            conn.execute("ALTER TABLE stores ADD COLUMN media INTEGER", [])?;
        }
        // A Catalog made before a Vault's kept Copies were told apart: the
        // tables are built again from the log below, which marks them.
        let has_kept: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('copies') WHERE name = 'kept'",
            [],
            |r| r.get(0),
        )?;
        // One transaction, so the column is never added without the
        // rebuild being asked for.
        if !has_kept {
            let tx = writing_unchecked(&conn)?;
            tx.execute_batch(
                "ALTER TABLE copies ADD COLUMN kept INTEGER NOT NULL DEFAULT 0;
                 DELETE FROM rewind_upto;",
            )?;
            tx.commit()?;
        }
        // A Catalog made before it was kept which Device last changed a
        // Copy: the tables are built again from the log, as above.
        let has_recorded_by: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('copies') WHERE name = 'recorded_by'",
            [],
            |r| r.get(0),
        )?;
        if !has_recorded_by {
            let tx = writing_unchecked(&conn)?;
            tx.execute_batch(
                "ALTER TABLE copies ADD COLUMN recorded_by BLOB;
                 DELETE FROM rewind_upto;",
            )?;
            tx.commit()?;
        }
        // A Catalog made before a Copy waited for its Catalog Copy
        // (#197): the tables are built again from the log, as above, so
        // every Device counts the same Copies.
        let has_mapped: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('copies') WHERE name = 'mapped'",
            [],
            |r| r.get(0),
        )?;
        if !has_mapped {
            let tx = writing_unchecked(&conn)?;
            tx.execute_batch(
                "ALTER TABLE copies ADD COLUMN mapped INTEGER NOT NULL DEFAULT 1;
                 DELETE FROM rewind_upto;",
            )?;
            tx.commit()?;
        }
        // A Catalog made before it was kept which Device held a File at its
        // path (#226): the tables are built again from the log, as above.
        let has_held_by: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('files') WHERE name = 'held_by'",
            [],
            |r| r.get(0),
        )?;
        if !has_held_by {
            let tx = writing_unchecked(&conn)?;
            tx.execute_batch(
                "ALTER TABLE files ADD COLUMN held_by BLOB;
                 DELETE FROM rewind_upto;",
            )?;
            tx.commit()?;
        }
        // A Catalog made before it was kept which Device recorded a Version
        // (#267): the tables are built again from the log, as above.
        let has_version_by: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('versions') WHERE name = 'recorded_by'",
            [],
            |r| r.get(0),
        )?;
        if !has_version_by {
            let tx = writing_unchecked(&conn)?;
            tx.execute_batch(
                "ALTER TABLE versions ADD COLUMN recorded_by BLOB;
                 DELETE FROM rewind_upto;",
            )?;
            tx.commit()?;
        }
        // A Catalog made when a File another was moved over had no path,
        // so that no list had it, though it was in the Trash (#356): the
        // tables are built again from the log, as above.
        let has_replaced: bool = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('trash') WHERE name = 'replaced'",
            [],
            |r| r.get(0),
        )?;
        if !has_replaced {
            let tx = writing_unchecked(&conn)?;
            tx.execute_batch(
                "ALTER TABLE trash ADD COLUMN replaced INTEGER NOT NULL DEFAULT 0;
                 DELETE FROM rewind_upto;",
            )?;
            tx.commit()?;
        }
        // A Catalog made when a File edited after it was deleted stayed in
        // the Trash (#372): the tables are built again from the log, as
        // above. They look the same, so a number says it was done.
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 1 {
            let tx = writing_unchecked(&conn)?;
            tx.execute_batch("PRAGMA user_version = 1; DELETE FROM rewind_upto;")?;
            tx.commit()?;
        }
        // For `Waiting`, which every planning round reads.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS copies_waiting ON copies (store) WHERE mapped = 0",
            [],
        )?;
        // For `KeptInVaults`, which every planning round reads.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS copies_kept ON copies (store) WHERE kept = 1",
            [],
        )?;
        // For `JobProgress`, which the Mover reads every round.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS jobs_by_store ON jobs (store, ended, wanted_ms)",
            [],
        )?;
        // For `claim`, which reads a Store's open Jobs in the order wanted.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS jobs_open ON jobs (store) WHERE ended = 0",
            [],
        )?;
        // For `LastCopies`, which `fri status` reads.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS copies_by_store ON copies (store, held, recorded_ms)",
            [],
        )?;
        // For `Versions`, which `fri files` reads once per File.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS versions_by_file ON versions (file, seq)",
            [],
        )?;
        // For `Activity`, which reads the Versions of a few days.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS versions_by_time
             ON versions (recorded_ms, file, recorded_by)",
            [],
        )?;
        // And the Files added and deleted in them.
        conn.execute(
            "CREATE INDEX IF NOT EXISTS files_by_time ON files (added_at_ms)
             WHERE path IS NOT NULL",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS trash_by_time ON trash (trashed_ms, file)
             WHERE replaced = 0",
            [],
        )?;
        // For `FilesFrom`, the newest first; once every column is there.
        list(&conn)?;
        reach::keep(&conn)?;
        // A Catalog made before the change log: log what it holds.
        let has_records: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM devices) OR EXISTS (SELECT 1 FROM files)
                 OR EXISTS (SELECT 1 FROM stores) OR EXISTS (SELECT 1 FROM rule)",
            [],
            |r| r.get(0),
        )?;
        if has_records && log::empty(&conn)? {
            let tx = writing_unchecked(&conn)?;
            // Asked again under the write lock: another connection may
            // have just logged it.
            if log::empty(&tx)? {
                apply::log_existing(&tx, library, &key, clock.now_ms())?;
            }
            tx.commit()?;
        }
        rewind::watch(&conn)?;
        // A Catalog made before the rewind log, or written by an Agent
        // that did not keep it.
        //
        // `whole` reads twice, so outside a transaction another connection
        // adding an op between its reads makes a whole log look not whole.
        // It is asked again under the write lock, where nothing else
        // writes, before the tables are built again: built again by a
        // connection opened with another key (a test, a tool), they would
        // lose what that key's Device does not count.
        if !rewind::whole(&conn)? {
            let tx = writing_unchecked(&conn)?;
            if !rewind::whole(&tx)? {
                rewind::replay(&tx, key.device())?;
            }
            tx.commit()?;
        }
        Ok(Catalog {
            db: Mutex::new(conn),
            claiming: tokio::sync::Mutex::new(()),
            handed: Mutex::default(),
            changed: tokio::sync::watch::Sender::new(()),
            clock,
            library,
            key,
        })
    }

    /// Every write goes through here, as one transaction: if any Fact is
    /// refused, none of them are recorded. Each Fact that changes something
    /// becomes an op in the change log, signed by this Device; a replay that
    /// changes nothing leaves no op.
    ///
    /// The refusals (a path another File holds, a replay that differs from
    /// what was recorded) are invariants on this Device's own writes.
    /// Changes merged from other Devices follow ADR 0003 instead: the newest
    /// change wins per field.
    ///
    /// A Device that stopped writing (`stopped`) records nothing.
    pub async fn record(&self, _by: Origin, facts: Vec<Fact>) -> Result<Receipt> {
        let n = facts.len();
        self.write(facts.into_iter().map(Write::Fact).collect())?;
        Ok(Receipt { facts: n })
    }

    /// Records each Version `still` gives gone from the Vault `store`, as
    /// `Fact::CopyLost`, only while its Copy there is still kept as a last
    /// resort (`KeptInVaults`). Both are checked in the same write, `still`
    /// reading the Catalog as it finds it: a Copy the person got since
    /// (`Fact::CopyGot`) stays, and so does one needed again, as once a Device
    /// or a Store was removed, whatever the plan to release it was made from
    /// (ADR 0022, #390).
    pub async fn release(
        &self,
        store: StoreId,
        still: impl FnOnce(&View) -> Result<Vec<VersionId>>,
    ) -> Result<()> {
        let made = self.write_from(|view| {
            let writes = (still(view)?.into_iter())
                .map(|version| Write::IfKept {
                    version,
                    store,
                    lost: true,
                })
                .collect();
            Ok((writes, ()))
        })?;
        made.map(drop)
    }

    /// Records that the person got the Copy of `version` in the Vault
    /// `store` (`Fact::CopyGot`), only while it is still kept, checked in
    /// the same write. Returns whether it was: a Copy released first is
    /// not got back, nor one that never was kept.
    pub async fn got(&self, version: VersionId, store: StoreId) -> Result<bool> {
        let write = Write::IfKept {
            version,
            store,
            lost: false,
        };
        Ok(self.write(vec![write])? > 0)
    }

    /// Records the Facts `work` decides on, as `record` does, from what it
    /// reads of the Catalog in the same write, so nothing changes in between;
    /// returns what else `work` gives. Nothing is recorded when it fails.
    pub async fn decide<T, E>(
        &self,
        _by: Origin,
        work: impl FnOnce(&View) -> std::result::Result<(Vec<Fact>, T), E>,
    ) -> Result<std::result::Result<T, E>> {
        let made = self.write_from(|view| {
            let (facts, given) = work(view)?;
            Ok((facts.into_iter().map(Write::Fact).collect(), given))
        })?;
        Ok(made.map(|(given, _)| given))
    }

    /// Answers `question` (`Fact::Answered`), only while the Catalog holds
    /// of its Files what `seen` says and the question waits, checked in the
    /// same write. Returns whether it did.
    pub async fn answer(&self, question: Question, seen: Outlook, answer: Answer) -> Result<bool> {
        let write = Write::IfSeen {
            question,
            seen,
            answer,
        };
        Ok(self.write(vec![write])? > 0)
    }

    /// Records `writes` as `record` documents. Returns how many of its
    /// `Write::IfKept`, `Write::IfSeen` and `Write::IfHeld` found it so.
    fn write(&self, writes: Vec<Write>) -> Result<usize> {
        let made = self.write_from(|_| Ok::<_, std::convert::Infallible>((writes, ())))?;
        let Ok(((), kept)) = made;
        Ok(kept)
    }

    /// `write`, of the writes `work` gives, made from the Catalog as they
    /// find it.
    fn write_from<T, E>(
        &self,
        work: impl FnOnce(&View) -> std::result::Result<(Vec<Write>, T), E>,
    ) -> Result<std::result::Result<(T, usize), E>> {
        let me = self.key.device();
        let mut db = self.lock();
        let tx = writing(&mut db)?;
        let before = Standing::of(&standing::grants(&tx)?, me);
        if let Some(why) = stopped(&tx, &before, me)? {
            return Err(Error(match why {
                Stopped::RolledBack => "this Device's Catalog was rolled back, so it \
                                        stopped writing; join the Library again"
                    .into(),
                Stopped::Removed => "this Device was removed from the Library, so it \
                                     stopped writing; join the Library again"
                    .into(),
                Stopped::NotApproved => "no approval of this Device counts any more, so \
                                         it stopped writing; join the Library again"
                    .into(),
            }));
        }
        let (writes, given) = match work(&View(&tx)) {
            Ok(made) => made,
            Err(e) => return Ok(Err(e)),
        };
        let (kept, changed) = self.write_in(&tx, writes, &before)?;
        tx.commit()?;
        drop(db);
        if changed {
            self.changed.send_replace(());
        }
        Ok(Ok((given, kept)))
    }

    /// Records `writes` as changes of this Device's in `tx`, uncommitted,
    /// `before` being what counted when `tx` started. Returns how many
    /// `IfKept`, `IfSeen` and `IfHeld` found it so, and whether anything
    /// changed.
    fn write_in(
        &self,
        tx: &Transaction,
        writes: Vec<Write>,
        before: &Standing,
    ) -> Result<(usize, bool)> {
        let me = self.key.device();
        let now = self.clock.now_ms();
        to_i64(now, "clock time")?;
        let mut log = log::Writer::new(tx, self.library, &self.key)?;
        let mut changed = false;
        // Where the first removal recorded here is: whether it counts is
        // known only once it is in the log.
        let mut removal = None;
        let body_of = |fact: Fact| -> Result<log::Body> {
            let fact = canonical_fact(&fact)?;
            apply::check(tx, &fact, me)?;
            apply::body(tx, fact, me)
        };
        let mut kept = 0;
        for write in writes {
            let body = match write {
                Write::Fact(fact) => body_of(fact)?,
                Write::IfKept {
                    version,
                    store,
                    lost,
                } => {
                    if !(apply::kept(tx, version, store)?) {
                        continue;
                    }
                    kept += 1;
                    match lost {
                        true => body_of(Fact::CopyLost { version, store })?,
                        false => body_of(Fact::CopyGot { version, store })?,
                    }
                }
                Write::IfSeen {
                    question,
                    seen,
                    answer,
                } => {
                    if !apply::asked(tx, question.file)? || apply::outlook(tx, &question)? != seen {
                        continue;
                    }
                    kept += 1;
                    body_of(Fact::Answered {
                        file: question.file,
                        answer,
                    })?
                }
                // The only one that ends the writes.
                Write::IfHeld(job) => {
                    if !holds(tx, me, job)? {
                        return Ok((0, false));
                    }
                    kept += 1;
                    continue;
                }
                Write::Raise { device, upto } => log::Body::Removed { device, upto },
            };
            // Removing a Device again counts when it names more of its
            // changes, though the tables already show it removed.
            let raises = match body {
                log::Body::Removed { device, upto } => {
                    before.cut_of(device).is_some_and(|cut| upto > cut)
                }
                _ => false,
            };
            let at = log.next(now)?;
            rewind::during(tx, Some(at))?;
            if apply::apply(tx, &body, now, me)? || raises {
                log.append(tx, &body, now, now)?;
                changed = true;
                if let log::Body::Removed { .. } = body {
                    removal = removal.or(Some(at));
                }
            }
        }
        rewind::during(tx, None)?;
        if changed {
            // A removal can be cut off by one already held, and an approval
            // can make ops already held count, as when a Device approved
            // only by a removed one is approved again.
            let after = Standing::of(&standing::grants(tx)?, me);
            let from = standing::changed_from(tx, before, &after)?;
            if let Some(from) = from.into_iter().chain(removal).min() {
                rewind::again_from(tx, from, &after)?;
            }
            rewind::written(tx)?;
        }
        Ok((kept, changed))
    }

    /// Why this Device stopped writing, if it did: once stopped, it stays
    /// so. It stops when a change merged shows its Catalog was rolled back,
    /// or a signed removal of it is merged; never on another Device's word
    /// alone.
    pub fn stopped(&self) -> Result<Option<Stopped>> {
        let db = self.lock();
        let standing = Standing::of(&standing::grants(&db)?, self.key.device());
        stopped(&db, &standing, self.key.device())
    }

    /// Whether this Device made or recovered the Library and `other` does
    /// not count it approved, nor will by syncing with any Device: going by every
    /// approval held here, none leads from `other` to this one. One by a
    /// Device that joined through this one does not, unless `other` counts
    /// that one approved.
    pub fn apart_from(&self, other: DeviceId) -> Result<bool> {
        let grants = standing::grants(&self.lock())?;
        Ok(standing::apart(&grants, self.key.device(), other))
    }

    /// What this Catalog holds of each Device's changes, for another
    /// Catalog's `ops_after`.
    pub fn frontier(&self) -> Result<Frontier> {
        log::frontier(&self.lock())
    }

    /// The newest change this Catalog holds of each Device, or only of
    /// `device`, by number and signature (ADR 0027).
    pub fn heads(&self, device: Option<DeviceId>) -> Result<Heads> {
        log::heads(&self.lock(), device)
    }

    /// Whether this Catalog holds every change `heads` names, the very
    /// same, and so every change before them.
    pub fn holds_heads(&self, heads: &Heads) -> Result<bool> {
        log::holds(&self.lock(), heads)
    }

    /// Every change this Catalog holds that `theirs` lacks.
    pub fn ops_after(&self, theirs: &Frontier) -> Result<OpBatch> {
        log::ops_after(&self.lock(), theirs)
    }

    /// The first of the changes `ops_after` gives, as many as fit in
    /// `max_bytes` as bytes (at least one): a receiver that merges them
    /// asks for the rest with its next Frontier.
    pub fn ops_after_within(&self, theirs: &Frontier, max_bytes: usize) -> Result<OpBatch> {
        log::ops_after_within(&self.lock(), theirs, max_bytes, &BTreeSet::new())
    }

    /// `ops_after_within` for the next of a run of batches sent to one
    /// Catalog, `last` noting what went in those before. The changes of a
    /// Device the other took none of in two batches running, so not just
    /// one lost on the way, are left out while it holds no more of them:
    /// it may hold them back for good, and in clock order they
    /// could then fill every batch, keeping later changes from ever being
    /// sent (#108). A new `LastSent` sends them again, in case the other
    /// takes them in by then. Left out, they are only delayed, so changes
    /// still arrive in clock order otherwise, and none sooner.
    pub fn next_batch(
        &self,
        theirs: &Frontier,
        max_bytes: usize,
        last: &mut LastSent,
    ) -> Result<OpBatch> {
        let leave_out = last.untaken(theirs);
        let batch = log::ops_after_within(&self.lock(), theirs, max_bytes, &leave_out)?;
        last.sent(theirs, &batch);
        Ok(batch)
    }

    /// The changes that show `device`, which this Catalog lists as removed,
    /// that it was: the signed removals of it, and the approvals that let
    /// the Devices that signed them in, as `device` counts them; nothing
    /// else this Catalog holds. `merge` there takes them, whatever changes
    /// it lacks before them. Empty if it was not removed, or could not tell.
    pub fn removal_of(&self, device: DeviceId) -> Result<OpBatch> {
        standing::removal_of(&self.lock(), device)
    }

    /// What `device`, which this Catalog lists as removed, is told this
    /// Catalog holds, in place of `frontier`, once it says it holds
    /// `theirs`: all of its own changes, and of every other Device's those
    /// held when the removal was taken in, or, where more, those it handed
    /// over itself (`merge_from_removed`); never more than it says. So it
    /// can still hand over what this Catalog lacks, which also shows a
    /// Catalog rolled back the changes it lost, and never learns that
    /// another changed anything since its removal, however often it asks and
    /// whatever it says it holds.
    pub fn frontier_for_removed(&self, device: DeviceId, theirs: &Frontier) -> Result<Frontier> {
        let handed = {
            let handed = self.handed.lock().unwrap_or_else(|p| p.into_inner());
            handed.get(&device).cloned().unwrap_or_default()
        };
        let db = self.lock();
        let removals = standing::removals_of(&db, device)?;
        log::frontier_for_removed(&db, device, &removals, &handed, theirs)
    }

    /// `merge` for changes that `device`, listed as removed, sent once it
    /// was told `frontier_for_removed`: what it handed over is noted, so it
    /// is told so next and goes on from there. Kept until this Catalog is
    /// closed; then it hands them over again, from the first. Only Devices
    /// this Catalog holds changes of are noted, whatever a batch names, and
    /// nothing of a Device no removal names: it was told what it said, which
    /// shows nothing handed over.
    pub async fn merge_from_removed(
        &self,
        device: DeviceId,
        batch: OpBatch,
    ) -> Result<MergeReport> {
        let mut sent = batch.clone();
        let report = self.merge(batch).await?;
        if standing::removals_of(&self.lock(), device)?.is_empty() {
            return Ok(report);
        }
        let held = self.frontier()?;
        sent.0.retain(|op| held.names(op.device()));
        let told = self.frontier_for_removed(device, &Frontier::default().with(&sent))?;
        let now = log::handed_over(&self.lock(), self.library, &told, sent.0)?;
        let mut handed = self.handed.lock().unwrap_or_else(|p| p.into_inner());
        let before = handed.entry(device).or_default();
        *before = before.joined(&now);
        Ok(report)
    }

    /// Takes in changes from another Catalog. Catalogs that hold the same
    /// changes hold the same records, whatever order and however many
    /// times the changes arrived.
    ///
    /// A change not signed by the Device it names, or made in another
    /// Library, is dropped and counted.
    /// A Device's changes are held back, from the first that cannot be
    /// taken in, when it gave this Catalog and another different changes
    /// with the same number, it is not approved here (nor by an approval
    /// taken in with it), or a change is stamped more than an hour ahead of
    /// this Device's clock; the report says which. The other Devices'
    /// changes are taken in. This Device is always approved here. The
    /// changes a removed Device made after its removal are taken in, as any
    /// Catalog may have taken them in before the removal reached it, but
    /// never count.
    ///
    /// A change of this Device's own that it does not hold means its
    /// Catalog was rolled back: it stops writing (`stopped`). So does one
    /// shown a removal of it that counts (`removal_of`), even where changes
    /// before that removal are missing here: the removal is then kept apart
    /// from the log and changes nothing else.
    ///
    /// A removal that reaches this Catalog naming fewer of the removed
    /// Device's changes than it already held is made again by this Device,
    /// naming those it held (see `standing`), unless it stopped.
    pub async fn merge(&self, batch: OpBatch) -> Result<MergeReport> {
        let me = self.key.device();
        let mut db = self.lock();
        let tx = writing(&mut db)?;
        let logged = standing::grants(&tx)?;
        let before = Standing::of(&logged, me);
        let was_stopped = stopped(&tx, &before, me)?.is_some();
        let showing = log::showing_removal(&batch, me);
        let (mut fresh, mut held_back, forged) =
            log::fresh(&tx, self.library, batch, self.clock.now_ms())?;
        // Only the changes of Devices approved here, or by an approval
        // taken in with them, are taken in, removed or not: whether they
        // count is worked out from the whole log (`standing`), so the log
        // grows the same whatever order changes arrive in.
        let mut approved = standing::approved(&logged, me, &BTreeMap::new());
        let mut waiting: Vec<&SignedOp> = fresh.iter().collect();
        loop {
            let before = waiting.len();
            waiting.retain(|op| {
                if !approved.contains(&op.device()) {
                    return true;
                }
                if let Ok(log::Body::Fact(Fact::DeviceApproved { device })) = op.body() {
                    approved.insert(device);
                }
                false
            });
            if waiting.len() == before {
                break;
            }
        }
        let refused: BTreeSet<DeviceId> = waiting.iter().map(|op| op.device()).collect();
        fresh.retain(|op| !refused.contains(&op.device()));
        held_back.extend(refused.into_iter().map(|device| HeldBack {
            device,
            reason: Reason::NotApproved,
        }));
        let rolled_back = fresh.iter().any(|op| op.device() == me)
            || (held_back.iter()).any(|h| h.device == me && h.reason == Reason::Reused);
        if rolled_back {
            tx.execute(
                "INSERT OR IGNORE INTO stopped (one, why) VALUES (1, 'rolled back')",
                [],
            )?;
        }
        let removed: BTreeSet<DeviceId> = (fresh.iter())
            .filter_map(|op| match op.body() {
                Ok(log::Body::Removed { device, .. }) => Some(device),
                _ => None,
            })
            .collect();
        // How many changes of each Device removed this Catalog held before.
        let mut held_before = BTreeMap::new();
        for device in removed {
            held_before.insert(device, log::held(&tx, device)?);
        }
        let in_order = log::keep(&tx, &fresh)?;
        let after = Standing::of(&standing::grants(&tx)?, me);
        // The changes of a Device removed that this Catalog held before it
        // learned of the removal, made before it as far as this Catalog
        // knows, and still to count.
        let mut raises = Vec::new();
        for (&device, &held) in &held_before {
            let Some(cut) = after.cut_of(device) else {
                continue;
            };
            let learned = before.cut_of(device).is_none_or(|was| cut < was);
            if device != me && learned && held > cut {
                raises.push((device, held));
            }
        }
        // An op older than one applied, or a change to whose ops count,
        // takes back the ops from there and applies them again, in order,
        // with the fresh ones among them.
        let from = match (in_order, standing::changed_from(&tx, &before, &after)?) {
            (true, None) => None,
            (false, None) => Some(fresh[0].position()?),
            (_, Some(from)) => match fresh.first() {
                Some(first) => Some(from.min(first.position()?)),
                None => Some(from),
            },
        };
        let mut rewound = 0;
        match from {
            None => rewind::apply_all(&tx, &fresh, &after)?,
            Some(from) => {
                let applied = rewind::again_from(&tx, from, &after)?;
                rewound = applied.saturating_sub(fresh.len());
            }
        }
        if !fresh.is_empty() {
            rewind::written(&tx)?;
        }
        if !after.removed(me) {
            standing::take_shown(&tx, self.library, me, showing)?;
        }
        let now_stopped = stopped(&tx, &after, me)?.is_some();
        // Raised in the same transaction: written apart, a crash between
        // the two would leave the removed Device's changes this Catalog
        // held not counting for good, as nothing finds them again (#171).
        let mut raised = false;
        if !raises.is_empty() && !now_stopped {
            let raises = (raises.into_iter())
                .map(|(device, upto)| Write::Raise { device, upto })
                .collect();
            raised = self.write_in(&tx, raises, &after)?.1;
        }
        tx.commit()?;
        drop(db);
        if !fresh.is_empty() || now_stopped != was_stopped || raised {
            self.changed.send_replace(());
        }
        Ok(MergeReport {
            taken_from: fresh.iter().map(|op| op.device()).collect(),
            added: fresh.len(),
            rewound,
            held_back,
            forged,
        })
    }

    /// Claims the first Job into `store`, in the order they were wanted,
    /// that `pick` takes and no other Device holds now, for `lease`: until
    /// then no other Device claims it, and after that any may. A Job this
    /// Device held already is claimed again, as when the Agent restarted
    /// midway. Two Devices that claim one Job at once, before their claims
    /// reach each other, both do it; the claim newer by clock holds it, and
    /// the other learns so at `renew`. Every Job is safe to do twice (ADR
    /// 0006). The Store's open Jobs are read only as far as the one
    /// claimed, so ended Jobs and other Stores' Jobs cost a claim nothing;
    /// each Job of the Store that `pick` refuses or another Device holds is
    /// still read. `pick` runs while the Catalog is held, so it must not
    /// call the Catalog.
    pub async fn claim(
        &self,
        store: StoreId,
        pick: impl Fn(&Job) -> bool,
        lease: Duration,
    ) -> Result<Option<Lease>> {
        let _one = self.claiming.lock().await;
        let me = self.key.device();
        let now = self.clock.now_ms();
        let free = |job: &Job| match job.claim {
            Some((holder, until)) => holder == me || until <= now,
            None => true,
        };
        let found = {
            let db = self.lock();
            let mut stmt = db.prepare(CLAIMABLE)?;
            let mut rows = stmt.query_map([store.0], job_of)?;
            rows.find(|j| j.as_ref().map_or(true, |j| free(j) && pick(j)))
                .transpose()?
        };
        let Some(mut job) = found else {
            return Ok(None);
        };
        // Held here for more than half the lease still, as when taken up
        // again after a failure: claimed again without a change to sync.
        let lease_ms = lease.as_millis() as u64;
        if let Some((holder, until_ms)) = job.claim
            && holder == me
            && until_ms >= now.saturating_add(lease_ms / 2)
        {
            return Ok(Some(Lease { job, until_ms }));
        }
        let until_ms = now.saturating_add(lease_ms);
        self.write(vec![Write::Fact(Fact::JobClaimed {
            job: job.job,
            until_ms,
        })])?;
        job.claim = Some((me, until_ms));
        Ok(Some(Lease { job, until_ms }))
    }

    /// Holds `held`'s Job for `lease` longer from now. Returns `false`,
    /// changing nothing, when this Device no longer holds it: the Job
    /// ended, or another Device claimed it since.
    pub async fn renew(&self, held: &mut Lease, lease: Duration) -> Result<bool> {
        let _one = self.claiming.lock().await;
        if !self.holds(held.job.job)? {
            return Ok(false);
        }
        let until_ms = self.clock.now_ms().saturating_add(lease.as_millis() as u64);
        self.write(vec![Write::Fact(Fact::JobClaimed {
            job: held.job.job,
            until_ms,
        })])?;
        held.until_ms = until_ms;
        held.job.claim = Some((self.key.device(), until_ms));
        Ok(true)
    }

    /// Records `results` and ends `lease`'s Job, as one write. The results
    /// are recorded even when another Device claimed the Job since, as
    /// every Job is safe to do twice; returns whether this Device still
    /// held it.
    pub async fn finish(&self, lease: Lease, results: Vec<Fact>) -> Result<bool> {
        let _one = self.claiming.lock().await;
        let held = self.holds(lease.job.job)?;
        let mut writes: Vec<Write> = results.into_iter().map(Write::Fact).collect();
        writes.push(Write::Fact(Fact::JobEnded { job: lease.job.job }));
        self.write(writes)?;
        Ok(held)
    }

    /// Records `results` and ends `lease`'s Job as `finish` does, but only
    /// while this Device still holds the Job, checked in the same write;
    /// whether it did. For a Copy wanted only as long as its Job is, as one
    /// a Vault keeps as a last resort (`KeptInVaults`).
    pub async fn finish_held(&self, lease: Lease, results: Vec<Fact>) -> Result<bool> {
        let _one = self.claiming.lock().await;
        let job = lease.job.job;
        let writes = std::iter::once(Write::IfHeld(job))
            .chain(results.into_iter().map(Write::Fact))
            .chain([Write::Fact(Fact::JobEnded { job })])
            .collect();
        Ok(self.write(writes)? > 0)
    }

    /// Whether this Device holds the Job `job`, which has not ended.
    fn holds(&self, job: JobId) -> Result<bool> {
        holds(&self.lock(), self.key.device(), job)
    }

    /// Every write from now on, as a coalesced stream.
    pub fn changes(&self) -> Changes {
        Changes(self.changed.subscribe())
    }

    pub fn read<Q: Query>(&self, q: Q) -> Result<<Q as sealed::Run>::Output> {
        self.look(|view| view.read(q))
    }

    /// What `at` makes of the Catalog, which changes under none of its reads.
    /// The Catalog is held meanwhile, as in `decide`: `at` takes no other
    /// lock but one held for a moment by who waits for nothing, and waits for
    /// nothing but the read of a small file, as whoever holds a lock may be
    /// waiting for the Catalog.
    pub fn look<T>(&self, at: impl FnOnce(&View) -> T) -> T {
        at(&View(&self.lock()))
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    //! Changes `record` would refuse, signed by an approved Device as a
    //! crafted Agent could: merged changes are never checked, so applying
    //! them must still end.

    use super::*;

    struct Fixed;

    impl Clock for Fixed {
        fn now_ms(&self) -> u64 {
            1_000
        }
    }

    const LIBRARY: LibraryId = LibraryId([3; 16]);

    fn open(n: u8) -> Catalog {
        let key = DeviceKey::from_bytes(&[n; 32]);
        Catalog::open(Db::Memory, LIBRARY, key, Arc::new(Fixed)).unwrap()
    }

    /// A claim reads a Store's open Jobs through `jobs_open`, in its
    /// order, so it stops at the one it takes: no scan of every Job, and
    /// no sort of them first.
    #[test]
    fn a_claim_reads_only_its_stores_open_jobs_in_order() {
        let catalog = open(1);
        let db = catalog.lock();
        let mut stmt = db
            .prepare(&format!("EXPLAIN QUERY PLAN {CLAIMABLE}"))
            .unwrap();
        let plan: Vec<String> = stmt
            .query_map([[0u8; 16]], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let plan = plan.join("\n");
        assert!(plan.contains("USING INDEX jobs_open"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }

    /// Logs `facts` in `catalog` as its own, unchecked and unapplied.
    fn craft(catalog: &Catalog, facts: Vec<Fact>) {
        let db = catalog.lock();
        let mut log = log::Writer::new(&db, catalog.library, &catalog.key).unwrap();
        for fact in facts {
            log.append(&db, &log::Body::Fact(fact), 1_000, 1_000)
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_file_asked_about_beside_itself_never_hangs_a_catalog() {
        let (a, b) = (open(1), open(2));
        let approve = |c: &Catalog| Fact::DeviceApproved {
            device: c.key.device(),
        };
        a.record(Origin::User, vec![approve(&a), approve(&b)])
            .await
            .unwrap();
        b.record(Origin::User, vec![approve(&a)]).await.unwrap();
        let x = FileId::new();
        craft(
            &b,
            vec![
                Fact::FileAddedBeside {
                    file: x,
                    path: "/home/u/notes.txt".into(),
                    beside: x,
                },
                Fact::Answered {
                    file: x,
                    answer: Answer::SameFile,
                },
                Fact::VersionAdded {
                    file: x,
                    version: VersionId::new(),
                    path: "/home/u/notes.txt".into(),
                    content: b"x".to_vec(),
                    size: 1,
                    modified_ms: 1,
                },
            ],
        );
        let batch = b.ops_after(&a.frontier().unwrap()).unwrap();
        a.merge(batch).await.unwrap();
        assert_eq!(a.read(ReviewQueue).unwrap(), vec![]);
        assert_eq!(a.read(Versions(x)).unwrap().len(), 1);
        assert!(a.read(Get(x)).unwrap().unwrap().path.is_some());
    }

    /// A Store's kind of media a local disk cannot be on, or said by a
    /// Device that does not reach the Store, changes nothing.
    #[tokio::test]
    async fn a_stores_media_no_local_disk_can_have_or_another_device_said_changes_nothing() {
        let (a, b) = (open(1), open(2));
        let approve = |c: &Catalog| Fact::DeviceApproved {
            device: c.key.device(),
        };
        a.record(Origin::User, vec![approve(&a), approve(&b)])
            .await
            .unwrap();
        b.record(Origin::User, vec![approve(&a)]).await.unwrap();
        let disk = StoreId::new();
        let added = Fact::StoreAdded {
            store: disk,
            kind: StoreKind::LocalDisk {
                device: b.key.device(),
                path: "/media/backup".into(),
            },
        };
        b.record(Origin::User, vec![added]).await.unwrap();
        let says = |media| Fact::StoreMedia { store: disk, media };
        craft(&b, vec![says(Media::Cloud)]);
        craft(&a, vec![says(Media::DeviceDisk)]);
        a.merge(b.ops_after(&a.frontier().unwrap()).unwrap())
            .await
            .unwrap();
        b.merge(a.ops_after(&b.frontier().unwrap()).unwrap())
            .await
            .unwrap();
        for c in [&a, &b] {
            let media: Vec<Media> = c.read(Stores).unwrap().iter().map(|s| s.media).collect();
            assert_eq!(media, [Media::ExternalDisk]);
        }
    }

    /// A change of a kind this FriDrive cannot read, as a newer one writes
    /// (such as `ProtonReached` to a FriDrive from before it, ADR 0023), is
    /// held back with every later change of its Device; the ones before it
    /// are taken in.
    #[tokio::test]
    async fn a_change_of_an_unknown_kind_is_held_back_with_those_after_it() {
        let (a, b) = (open(1), open(2));
        let approve = |c: &Catalog| Fact::DeviceApproved {
            device: c.key.device(),
        };
        a.record(Origin::User, vec![approve(&a), approve(&b)])
            .await
            .unwrap();
        b.record(Origin::User, vec![approve(&a)]).await.unwrap();
        let (before, after) = (FileId::new(), FileId::new());
        {
            let db = b.lock();
            let mut log = log::Writer::new(&db, b.library, &b.key).unwrap();
            let added = |file, path: &str| {
                log::Body::Fact(Fact::FileAdded {
                    file,
                    path: path.into(),
                })
            };
            log.append(&db, &added(before, "/home/u/before.txt"), 1_000, 1_000)
                .unwrap();
            log.append_encoded(&db, vec![255, 1, 2, 3], 1_000, 1_000)
                .unwrap();
            log.append(&db, &added(after, "/home/u/after.txt"), 1_000, 1_000)
                .unwrap();
        }
        let batch = b.ops_after(&a.frontier().unwrap()).unwrap();
        let report = a.merge(batch).await.unwrap();
        assert_eq!(
            report.held_back,
            vec![HeldBack {
                device: b.key.device(),
                reason: Reason::Unreadable,
            }]
        );
        assert!(a.read(Get(before)).unwrap().is_some());
        assert!(a.read(Get(after)).unwrap().is_none());
    }
}
