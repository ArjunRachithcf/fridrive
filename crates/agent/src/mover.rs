//! The Mover: carries out the Planner's moves, putting a Version's packs
//! from this Device's Vault into a Store and recording each finished Copy
//! in the Catalog.
//!
//! # Jobs, one worker per Store
//!
//! Every move is a Copy Job in the Catalog (ADR 0006), so what waits to be
//! put, and where, is a record that syncs and survives a restart, and
//! `fri status` shows it. The planning side reruns the Planner after every
//! change to the Catalog, and after a wait when a move could not be done
//! yet; each move that has no Job yet becomes one, and each Job of this
//! Device's Stores whose Version no longer needs it (it met the Rule, its
//! Store holds it already, or this Vault lost it and the Planner no longer
//! has it downloaded) ends, as does every Job
//! of a Store whose Device was removed from the Library.
//!
//! Each Store this Device reaches has a worker of its own, which checks
//! that Store (below) and claims its Jobs in the order they were wanted,
//! with a lease of `LEASE`, renewed between puts. So a slow Store, such as
//! Proton Drive, holds up neither the other Stores nor the planning side,
//! and the disks are asked whether they are usable every `REACH` whatever
//! Proton does. A Job is safe to repeat: putting a pack the Store already
//! holds changes nothing, and a Copy is recorded, ending its Job in the
//! same write, only once every pack it needs is in the Store. When the
//! Agent is killed midway, the Job stays claimed by this Device, which
//! takes it up again at once when it starts; the packs already there are
//! not sent again.
//!
//! # Uploads in batches
//!
//! A worker takes on several Jobs at once, up to `JOBS_AT_ONCE`, as long as
//! the packs they need that it has not put yet would not fill one put
//! (`Reached::batch`), and puts those packs a batch at a time
//! (`Store::put_all`): a few packs in one upload to Proton Drive, whose CLI
//! sends them side by side, and one pack at a time to a disk. So a Proton
//! Store gets few large uploads, at most a few packs (up to 16 MB each)
//! at once and one upload at a time, as its fair use asks, rather than one
//! CLI run per pack; Versions that share a pack, as small Files saved
//! together do, need it put once, and the Store is listed once for all of
//! them. A pack only some of the Jobs cannot have put sends only those
//! Jobs elsewhere; the others' Copies are recorded.
//!
//! A Copy recorded in a Store counts only once the Store holds a Catalog
//! Copy with its record and the Vault's map of its packs, so the Store can
//! be read without this Device (#197, see `catalog_copies`). A worker puts
//! one once its Jobs are done, and after every `PUTS_PER_CATALOG_COPY`
//! puts while more wait, so a long upload adds one now and then.
//!
//! # A Store that fails
//!
//! A Store that fails, such as a disk that is not connected or Proton Drive
//! with no network or signed out, is left out of the plan for a while, so
//! its Versions get Jobs in the next Store at once; when only another
//! Device's Store comes next, its Jobs wait where every Device sees them,
//! and once one has waited a day with no Job ahead of it ended there for
//! as long, the Store is stuck and the next one takes the Copy
//! (`Snapshot::stuck`). It is left out for `RETRY` after it
//! fails, then twice as long after each try that fails again, up to an
//! hour (see `backoff`). It is shown failing in `fri status` (see
//! `health`), with when it is tried next, until a put or a check reaches it
//! again; it is said in the log once when it fails and once when it is
//! back. Any put that failed, whatever the reason, is kept with the
//! failure, across restarts too, and cleared only by a put the Store
//! answers, by a check once no Copy its worker would take up waits to be
//! put there, or by a disk found usable again: a Store that lists but
//! takes no uploads, as a Proton account with no room left, stays failing,
//! and since when is kept. Nor does a Catalog Copy that gets through to a
//! Store whose put failed cut short its wait: a few MB left take a small
//! Catalog Copy, but not the next upload of packs. A Store failing for
//! over a day is an Alert, in `fri status` and, once, in the log. Its Jobs
//! wait, and its Copies keep counting meanwhile; what it missed is put in once it is back, without anyone
//! asking, unless the Rule was met elsewhere first. When the Device wakes
//! from sleep (see `wake`), every Store is tried again, and every disk
//! checked, at once. One not reached for long is warned of, then retired
//! (see `retire`): its Copies count no more, and are made again elsewhere.
//!
//! A disk unplugged, full, or refusing writes (mounted read-only after a
//! cable fault) while nothing is written to it is found without waiting
//! for the next put or check: every `REACH` the planning side asks each
//! disk whether it could take a pack (`LocalDisk::usable`), which reads its
//! marker and what the system knows of its disk, and writes nothing. It is
//! asked too before the workers first start, after the Device wakes, and
//! when a put to a disk that is there fails. A Store found unusable is
//! left out until it is usable, and shown failing as if a put had failed,
//! saying the same whatever found it; only that question clears it, so a
//! check that still reads a disk that takes no writes, as after a restart,
//! never shows it fine for a while. Once it is usable again it is checked
//! at once, which clears it. The reads are made between rounds, and only
//! one that changed something starts a round, so a quiet Library is not
//! planned again for them. Proton Drive cannot be asked without a call
//! over the network, so it is found failing only when a put or a check
//! fails.
//!
//! A Store that holds a different pack under a name a Version needs is left
//! out for that Version alone, for `RETRY`, so it goes to the next Store.
//!
//! # Checking the Stores
//!
//! Every `CHECK`, and when the Agent starts, each disk's worker lists it,
//! which tells whether it can be used, and records every Copy there that
//! lacks one of its packs as lost. The Version is then short, so the
//! Planner sends it back to a Store, which puts the missing packs again. A
//! Store it cannot reach is not checked: an unplugged disk has lost
//! nothing. Each Version's pack names are found in the Vault once and
//! kept, so a check costs one listing per Store and no Vault lookups for
//! Versions already checked. A Version with a chunk this Vault places
//! nowhere, as every one on a Device recovered since, is checked against the
//! maps instead: this Vault's own, then with it those in the Store's Catalog
//! Copies. These are read only while a Copy there needs them, and kept until
//! the Store lists other packs of other Vaults' Catalog Copies. The Store
//! then holds each chunk that ends within the length it lists for a pack a
//! map places it in, so a pack cut short costs only the Copies of Versions
//! with a chunk cut off, and never one that can still be read. While one of
//! the Catalog Copies cannot be read whole, or none can, a Copy that no other
//! map reads cannot be told from one that lost its packs: it is not recorded
//! lost, but waits again, so it counts on no Device until a map there reads
//! it, and `fri status` says so (`Worker::leave_unsure`, #360). It is lost all
//! the same when this Device put it in packs of this Vault that the Store held
//! at the last check, or was given since (`Shared::put_packs`), and that are
//! gone, or when the Store holds no pack that a map could still tell of. One
//! this Device recorded lost that another Vault's map reads after all is
//! recorded there again; it is looked for once each time what other Vaults
//! have there changes. A Store that lists but fails to give one, as on
//! a read error, is not left out, as it may take puts all the same: it is
//! shown failing until a check goes through, and the check is tried again
//! after waits of its own that double (`Worker::unread`).
//!
//! Proton Drive is checked every `PROTON_CHECK` (a day) instead, the first
//! time a day after this Device first reached it, so a Proton Store costs
//! few CLI runs and downloads (fair use); it loses packs only when someone
//! removes them, unlike a disk that can be cut off midway. When it was last
//! checked is kept in `checked-stores.json` in wall-clock time, so a
//! restart does not put the next check off, nor does sleep, which an
//! `Instant` does not count.
//!
//! A worker remembers the packs it put, so a pack several Versions share
//! is put once. Before a Copy counts on packs an earlier Job put, the Store
//! is listed, and any gone from it since are put again.
//!
//! A Version another Vault put in the Store, as one a Library recovered
//! on this Device holds there, counts as held when the packs that Vault's
//! map in the Store's Catalog Copies (see `catalog_copies`) places its
//! chunks in are all there, whatever this Vault holds of it.
//!
//! # Damaged packs
//!
//! A pack can also be damaged in place, such as one cut short by a power
//! cut on a disk without a journal. Each check looks at the packs this
//! Vault put in the Store that a Copy there needs:
//!
//! - their lengths, which the listing gives, against the Vault's, so a
//!   pack cut short or grown is found at the next check;
//! - and the bytes of one of them, in turn, hashed against the hash the
//!   Vault kept when it first gave that pack out (see
//!   [`fridrive_vault::Vault::given_hash`]), so damage that keeps the
//!   length is found within one check per such pack. The turn is kept in
//!   `checked-packs.json` beside the Library, so a restart does not start
//!   it over. Each check reads at most one pack from each Store, so a
//!   Store that is slow or costly to read (Proton) is never read whole.
//!
//! A pack can be damaged on this disk too, before it is first given out,
//! as it waits to be closed or put, and its first hash is then taken from
//! the damaged bytes. So each Version is checked in every pack it needs
//! before its Copy is recorded (#202): decrypted from the very bytes put
//! (`given_whole`), or, for a pack an earlier Job put, from the pack's own
//! file (`decrypts`), as a pack changes only by damage. A Version held
//! damaged gets no Copy there, its Job is passed over for a while, and the
//! log says so once a run; the other Versions in an own pack are copied.
//! A transit pack holding one, or a chunk no Version checked covers, as
//! of a Version whose lease was lost, is not put at all: it is dropped,
//! and every Version in it downloaded again into a new one, so a transit
//! pack in a Store holds every Version put with it whole. A Copy found there from
//! before (`put_before`) is so checked too: through its own packs, read
//! here, and its transit packs, put only whole.
//!
//! A damaged pack is deleted, so its Copies are recorded as lost as if it
//! had gone, and the Planner has it put again from the Vault. Only a pack
//! a recorded Copy needs is ever deleted: a Copy is recorded only once a
//! put found or left the very same bytes there, so anything else under
//! that name came after and is damage. A file under the name of a pack no
//! Copy in that Store needs, such as one that was there before the put
//! and made it meet `Differs`, is never touched.
//!
//! Nor is a Store's pack deleted unless the Vault's own is whole: it must
//! still have the hash it was first given out with, or, for a pack first
//! given out before the Vault kept hashes, every Version with a chunk in
//! it must read back from the Vault. Otherwise the Store's pack, damaged
//! or not, may be the only one left of some chunks, and it is kept.
//!
//! A transit pack (ADR 0021), or one the Vault forgot (ADR 0025), is
//! checked like any pack this Vault put, by the length and hash its index
//! keeps, but this Device holds no whole copy of it to put back: one found
//! damaged is never deleted. Its Copies are recorded lost, so the Planner
//! has their Versions fetched again into new transit packs, or put again
//! from the packs this Vault holds them in now, and its name is kept in
//! `damaged-packs.json` beside the Library, so it is never again taken as
//! holding anything.
//!
//! A pack of this Vault found damaged on this disk, by a read, a put, a
//! check or a forget, is mended (`mend`, ADR 0029): every Store this
//! Device reaches is asked for it, disks first, and a copy with the hash
//! it was first given out with is written back in place, so its Versions
//! read whole again. Proton Drive is asked off the planning side, by a
//! download of its own (`Get`), one at a time from each Store; the round
//! after its answer goes on with the pack. Until the pack is mended, the
//! Copies in this Vault of the Versions that no longer read whole from it
//! are recorded lost, so the Planner copies them again from elsewhere, and
//! `fri status` shows an Alert;
//! once it reads whole again they are recorded again, and the Versions
//! let go that only it kept are let go again. When every Store answered
//! and none holds it whole, as when its damage came before it was first
//! given out (#202), it is left unmended: the disks are asked again every
//! hour, and each Proton Store is listed once a day, off the planning side,
//! and asked for the pack only when it lists it at its length (`Asks`,
//! #214). Only damage marks a
//! pack, never a read that failed for a passing reason, and a pack is read
//! again before anything is done with it. A Version a use of fails later,
//! from a pack looked at already, is read again at the next look at the
//! disks, and its Copy recorded lost then (`lose_doubted`, #210).
//!
//! # The pack being filled
//!
//! A small Version shares the Vault's pack being filled with the Versions
//! saved after it, and only a closed pack is given to a Store (ADR 0005).
//! A move that needs that pack gets its Job once the pack is closed: the
//! Mover closes it at the next multiple of `PACK_WAIT` since the Unix epoch
//! after a move first needs it, on a schedule no save moves, so when a
//! pack closes says nothing about when a File in it was saved.
//!
//! # Versions only another Device holds
//!
//! A Job the Planner marks `fetch`, a Copy of a Version only other
//! Devices' Vaults hold, for a part of the Rule only this Device's Store
//! can give (ADR 0022), is one Job from the download to the Copy
//! (ADR 0021). The Store's worker takes on a batch of such Jobs, up to
//! `JOBS_AT_ONCE`, downloads their Versions over the Link (see `get`),
//! writes them together into transit packs, so small Versions travel in few
//! packs, puts those, and records each Copy in the Store, ending its Job,
//! as for any other. No Copy is recorded in this Vault, which never holds
//! the Version for reading: the File stays a Placeholder here. A transit
//! pack's file is deleted once no open Job of this worker needs it; one
//! whose Job is still open, as after its Store failed, is put again from
//! it. Leftover transit files are deleted when the Agent starts (the Vault
//! does so as it opens); a Job still claimed then is taken up again, and
//! before downloading, the worker lists the Store: when it holds the
//! transit packs this Vault last wrote the Version into, as when the Agent
//! stopped between the put and the Copy recorded, the Copy is recorded
//! without fetching or putting again. A download is not tried while every
//! Device holding the Version is unreached by the Link, as one asleep; and
//! once one fails, as from a
//! Device still joining through another, which says to try again, none is
//! tried for `RETRY`, while the worker goes on with the rest.
//!
//! # A Copy kept in this Vault as a last resort
//!
//! A `fetch` Job into this Device's own Vault is a Copy no Store can take
//! (ADR 0022). It has no worker of its own Store; `keep` claims such Jobs
//! one at a time, downloads each Version into the Vault as `fri get`
//! does, and records the Copy there, ending its Job: the Version is kept
//! and counted, and the File is no longer a Placeholder here.
//!
//! Such a Copy is released once the Rule is met without it (`released`),
//! as a Remove download (ADR 0017): the planning side records it gone from
//! this Vault, and the File is a Placeholder here again. Only a Copy its
//! Job recorded is released, only while the Rule is still met without it
//! as that is written, never one `fri get` brought, nor one of a
//! File at home here, which a folder this Device watches held. The Vault
//! holds it whole still until the other Devices have heard of that, and it is
//! recorded again should the Rule need it after all (`let_go`, #406). A Version
//! that finds no room to pass through this Vault into a Store has the planning
//! side give up what is held so, as far as it needs (`Mover::room`), and is
//! tried again after `RETRY`.
//!
//! # Giving the Vault's space back
//!
//! The Vault forgets only the Versions this Device itself let go of in it,
//! as by a release (later a Remove download), kept in `let-go.json` from
//! before the Copy is recorded gone until the Vault has forgotten them
//! (`forget`, ADR 0025). A Copy here another Device records lost, as a
//! recovery taking over does, is never forgotten: this Device still holds
//! it. A Version let go is forgotten once `let_go` holds it no more, the
//! Catalog no longer records it here and no Job of this Device's Stores
//! may be putting it; every other Version the Catalog knows is kept, read
//! with the Vault free (`crate::forget`), and the Vault itself keeps what a
//! write not recorded yet stored, and what is being read, as by another
//! Device downloading over the Link; when a read held something back, it forgets again after
//! `RETRY`, and when a pack could not be read, after `RETRY` too, then twice
//! as long each time, up to an hour. A pack it forgot stays where Stores
//! hold it, and still counts there through the map; one such found damaged
//! is kept, as a transit pack is, and its Versions are put again from this
//! Vault.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fridrive_catalog::{
    Catalog, Changes, DeviceId, Devices, Fact, FileId, HeldIn, Job, JobId, JobKind, JobProgress,
    Jobs, KeptInVaults, LastHeard, Lease, LibraryRule, LostByAnother, Origin, Placement,
    Placements, RecordedBy, Removed, StoreId, StoreKind, StoreRecord, Stores, VersionById,
    VersionId, Versions, View, Waiting,
};
use fridrive_planner::{Move, Snapshot, counted, needed_again, plan, released};
use fridrive_protocol::{Pinned, PinnedWhy};
use fridrive_store::{
    Listed, LocalDisk, PackMap, PackName, ProtonDrive, Store, catalog_packs_of_others,
    every_catalog_copy, readable_catalog_copies,
};
use fridrive_vault::Vault;
use tokio::sync::{Notify, oneshot, watch};

use crate::backoff::Retries;
use crate::catalog_copies::CatalogCopies;
use crate::doubtful::{Doubtful, HeardOf, each_held, lost_stores};
use crate::folders::Folders;
use crate::forget::{self, ThisDevice};
use crate::get::{Here, download_path, fetch_for_transit, keep_in_vault, room_for};
use crate::health::Health;
use crate::let_go::{self, Holding, Room};
use crate::reached::{Reached, marker};
use crate::retire::{Due, Retiring, only_copies};
use crate::shown_time;

/// The schedule the pack being filled is closed on.
/// `FRIDRIVE_PACK_WAIT_MS` overrides it; 0 closes it as soon as needed.
const PACK_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long a Store that failed is first left out (see `backoff`), and how
/// long until moves that failed for another reason are tried again.
/// `FRIDRIVE_RETRY_MS` overrides it.
const RETRY: Duration = Duration::from_secs(60);
/// The most Jobs a worker takes on at once.
const JOBS_AT_ONCE: usize = 32;
/// How many puts of packs a worker makes before it puts a Catalog Copy in
/// its Store, so their Copies count (#197), when it has more Jobs to do;
/// it puts one too once its Jobs are done. A put is at most a few packs
/// (`Reached::batch`), so on Proton Drive one Catalog Copy, at least
/// 64 KB, goes with up to about a GB of packs.
const PUTS_PER_CATALOG_COPY: usize = 16;
/// How long a Copy waits for its Store's Catalog Copy before it is planned
/// as not held (#197), as long as a Job waits before it is stuck: every
/// Device decides it alike, from when the Copy was recorded.
/// `FRIDRIVE_COPY_WAIT_MS` overrides it.
const COPY_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a Version waits for the room that what passes through this Vault
/// takes, before what is held of Versions let go makes it (#406): as long as a
/// Copy waits before it is stuck. Each put and download ends far sooner, but
/// others may begin all the while. `FRIDRIVE_ROOM_WAIT_MS` overrides it.
const ROOM_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
/// How often each disk is checked for lost Copies.
/// `FRIDRIVE_CHECK_MS` overrides it.
const CHECK: Duration = Duration::from_secs(10 * 60);
/// How long one planning round reads this Vault's Copies another Device
/// counted lost before recording what it found (`Shared::held_again`).
const HELD_AGAIN_FOR: Duration = Duration::from_secs(1);
/// How often each Proton Drive Store is checked for lost Copies.
/// `FRIDRIVE_PROTON_CHECK_MS` overrides it.
const PROTON_CHECK: Duration = Duration::from_secs(24 * 60 * 60);
/// How often each disk is asked whether it could take a pack, to find one
/// unplugged, full or refusing writes while nothing is written to it: well
/// within a minute.
/// `FRIDRIVE_REACH_MS` overrides it.
const REACH: Duration = Duration::from_secs(30);
/// The most running time one look at the Stores to be retired counts
/// toward their notice (see `retire`): well above `REACH`, so a busy
/// Agent loses none, and well below the notice.
const NOTICE_STEP: Duration = Duration::from_secs(10 * 60);
/// How long a worker holds a Job before another Device may claim it.
const LEASE: Duration = Duration::from_secs(40 * 60);
/// How long this Device holds a Job to keep a Copy in its own Vault. No
/// other Device does such a Job, and a claim has no bearing on whether it
/// counts as stuck (`Job::stuck_at`), so the lease only keeps the claims
/// few: long, so a Job whose Version every holder of sleeps is claimed
/// again about four times a day (`Catalog::claim` renews a lease only once
/// half of it is gone), not at every try, and each claim is a change every
/// Device syncs.
const KEEP_LEASE: Duration = Duration::from_secs(12 * 60 * 60);
/// A lease with less than this left is renewed before the next pack is
/// put: longer than one pack's upload may take (`ProtonDrive`'s 30
/// minutes), so the lease holds through any one put.
const RENEW_BELOW: Duration = Duration::from_secs(31 * 60);
/// How soon a write or read of the Catalog that failed, as when it was busy
/// a long while, is tried again: soon, as nothing is wrong with the Store.
/// Each time it fails again, as on a full disk, the wait doubles, up to
/// `RETRY` (see [`catalog_backoff`]).
const CATALOG_RETRY: Duration = Duration::from_secs(1);
/// The longest wait between tries to mend a damaged pack of the Vault
/// while a Store cannot answer, or to forget from one that cannot be read.
const MEND_AT_MOST: Duration = Duration::from_secs(60 * 60);
/// How long until a Proton Store is listed again for the packs left
/// unmended, and until one it gave damaged is first downloaded again
/// (`Asks`). `FRIDRIVE_ASK_AGAIN_MS` overrides it.
const ASK_AGAIN: Duration = Duration::from_secs(24 * 60 * 60);
/// Where the pack each Store's checks read last is kept, in the home.
const TURNS: &str = "checked-packs.json";
/// Where when each Proton Store was last checked is kept, in the home, in
/// milliseconds since the Unix epoch: wall-clock time, which runs on while
/// the Device sleeps and across restarts, unlike an `Instant`.
const CHECKED: &str = "checked-stores.json";
/// Where the transit packs each Store holds damaged are kept, in the home:
/// kept there, as this Device has no whole copy to put back, and never
/// again taken as holding a Version.
const DAMAGED: &str = "damaged-packs.json";
/// Where the packs of this Vault that each Store held are kept, in the home
/// (`Shared::put_packs`). Lost, a Copy whose pack went meanwhile may be taken
/// for one that cannot be checked, until the next check.
const PUT_PACKS: &str = "put-packs.json";
/// Where when each Proton Store is next asked about the Vault's damaged
/// packs is kept, in the home (`Asks`), in milliseconds since the Unix
/// epoch. Lost, each waits its day again.
const ASKS: &str = "asked-again.json";
/// Where when this Device first saw each Copy wait for its Store's
/// Catalog Copy is kept, in the home (#197): lost, a Copy waits its day
/// again from the next start.
const WAITING_SEEN: &str = "waiting-copies.json";
/// Where the Versions this Device let go of in its Vault, and the Vault
/// has not forgotten yet, are kept, in the home (ADR 0025). Lost, it costs
/// space, never data.
const LET_GO: &str = "let-go.json";

/// The longest wait between tries to show the Catalog whole (ADR 0027).
const SHOW_AT_MOST: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest wait between tries while the old chunk wait goes by, each
/// counting the clock's time since the last as waited (ADR 0027).
const WAIT_WAKE: Duration = Duration::from_secs(60 * 60);

/// Why the Vault keeps the space of `versions` Versions let go and
/// `chunks` chunks no Version names, as `status` says it: `shown` as
/// data, when known, and `what` in English.
fn pinned(
    versions: usize,
    chunks: Option<usize>,
    shown: Option<&forget::Shown>,
    what: String,
) -> Pinned {
    use forget::{NotWhole, Shown};
    let (why, device, store, free_at_ms) = match shown {
        Some(Shown::Waiting(Some(at))) => (PinnedWhy::WaitingForTime, None, None, Some(*at)),
        Some(Shown::Waiting(None)) => (PinnedWhy::WaitIsNever, None, None, None),
        Some(Shown::Not(not, _)) => match not {
            NotWhole::Stopped => (PinnedWhy::Stopped, None, None, None),
            NotWhole::Behind => (PinnedWhy::Behind, None, None, None),
            NotWhole::NotShown(d) => (PinnedWhy::DeviceNotShown, Some(*d), None, None),
            NotWhole::Unknown(d) => (PinnedWhy::DeviceUnknown, Some(*d), None, None),
            NotWhole::Removed(d) => (PinnedWhy::DeviceRemoved, Some(*d), None, None),
            NotWhole::UnknownStore(s) => (PinnedWhy::StoreUnknown, None, Some(*s), None),
            NotWhole::HeardTooMany => (PinnedWhy::HeardTooMany, None, None, None),
            NotWhole::ClockSetBack => (PinnedWhy::ClockSetBack, None, None, None),
        },
        Some(Shown::Whole) | None => (PinnedWhy::Other, None, None, None),
    };
    Pinned {
        versions: versions as u64,
        why,
        device: device.map(|d| d.to_string()),
        store: store.map(|s| s.to_string()),
        chunks: chunks.map(|n| n as u64),
        free_at_ms,
        what,
    }
}

/// The Catalog Copies in the Stores this Device reaches, as the Mover
/// reaches them.
struct StoreCopies<'a>(&'a Shared);

impl StoreCopies<'_> {
    fn reached(&self, store: &StoreRecord) -> Result<Reached, String> {
        (Reached::of(&self.0.library, store, self.0.device))
            .ok_or_else(|| "a Store this Device does not reach".to_owned())
    }
}

impl forget::CatalogCopies for StoreCopies<'_> {
    fn reach(&self, store: &StoreRecord) -> Result<(), String> {
        self.reached(store)?.reach().map_err(|e| e.to_string())
    }

    fn read(&self, store: &StoreRecord) -> Result<Vec<Vec<u8>>, String> {
        let reached = self.reached(store)?;
        let key = &self.0.library_key;
        let mut read = every_catalog_copy(&reached, key).map_err(|e| e.to_string())?;
        read.extend(crate::mailbox::every_letter(&reached, key).map_err(|e| e.to_string())?);
        Ok(read)
    }
}

/// How long a Store that failed is first left out, as the environment sets
/// it.
pub(crate) fn retry() -> Duration {
    ms_from_env("FRIDRIVE_RETRY_MS", RETRY)
}

/// A duration in milliseconds from the environment variable `var`, or
/// `default`.
pub(crate) fn ms_from_env(var: &str, default: Duration) -> Duration {
    std::env::var(var)
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(default, Duration::from_millis)
}

/// Plans and carries out moves until the Agent stops, telling `health`
/// how each Store does, leaving out a Store that failed as `retries` says,
/// and trying every Store again when `woke` says the Device woke from
/// sleep. Keeps which pack each Store's checks read last
/// in `home`. `folders` says which Files are at home here, whose Copies in
/// this Vault are never released; `copies` puts the Catalog Copies that
/// let the Copies put count.
#[allow(clippy::too_many_arguments)]
pub fn start(
    home: &Path,
    here: Here,
    folders: Folders,
    health: Arc<Health>,
    retries: Arc<Retries>,
    copies: Arc<CatalogCopies>,
    mut woke: watch::Receiver<()>,
    mut stop: watch::Receiver<bool>,
) {
    let pack_wait = ms_from_env("FRIDRIVE_PACK_WAIT_MS", PACK_WAIT);
    let retry = self::retry();
    let reach_every = ms_from_env("FRIDRIVE_REACH_MS", REACH);
    let turns_path = home.join(TURNS);
    let catalog = here.catalog.clone();
    let shared = Arc::new(Shared {
        catalog: catalog.clone(),
        vault: here.vault.clone(),
        device: here.device,
        library: here.library.clone(),
        library_key: here.library_key,
        here,
        folders,
        health,
        retry,
        check_every: ms_from_env("FRIDRIVE_CHECK_MS", CHECK),
        proton_check_every: ms_from_env("FRIDRIVE_PROTON_CHECK_MS", PROTON_CHECK),
        retries,
        copies,
        copy_wait: ms_from_env("FRIDRIVE_COPY_WAIT_MS", COPY_WAIT),
        waiting_seen: Mutex::new(read_json(&home.join(WAITING_SEEN))),
        waiting_seen_path: home.join(WAITING_SEEN),
        state: Mutex::new(State::default()),
        turns: Mutex::new(read_turns(&turns_path)),
        turns_path,
        checks: Mutex::new(read_checks(&home.join(CHECKED))),
        checks_path: home.join(CHECKED),
        damaged: Mutex::new(read_json(&home.join(DAMAGED))),
        damaged_path: home.join(DAMAGED),
        put_packs: Mutex::new(read_json(&home.join(PUT_PACKS))),
        put_packs_path: home.join(PUT_PACKS),
        let_go: Mutex::new(read_json(&home.join(LET_GO))),
        let_go_path: home.join(LET_GO),
        home: home.to_owned(),
        replan: Notify::new(),
        reserved: Mutex::new(0),
        passing: Mutex::new(HashSet::new()),
        room_wanted: Mutex::new(None),
        room_wait: ms_from_env("FRIDRIVE_ROOM_WAIT_MS", ROOM_WAIT),
        workers: Mutex::new(HashMap::new()),
        stop: stop.clone(),
        not_whole: Mutex::new(HashSet::new()),
    });
    let fresh = {
        let shared = shared.clone();
        move || Mover {
            shared: shared.clone(),
            pack_wait,
            reach_every,
            retiring: Retiring::from_env(),
            noticed_at: None,
            only_copy: HashMap::new(),
            reached_at: None,
            waiting: None,
            failed: Vec::new(),
            takeover: Ok(None),
            silent: BTreeSet::new(),
            catalog_waited: None,
            forget_at: None,
            forget_wait: None,
            forget_tried: HashSet::new(),
            forget_said: fridrive_vault::Forgot::default(),
            forget_failed: None,
            holding: Holding::new(let_go::hold()),
            held: HashSet::new(),
            hold_until: None,
            show_at: None,
            show_failed: None,
            show_wait: None,
            noted: None,
            leftovers: None,
            wait_was: None,
            mend_at: None,
            mend_wait: None,
            mend_tried: HashSet::new(),
            mend_again: HashSet::new(),
            trying: Try::default(),
            asks: Asks::read(&shared.home),
            lists: HashMap::new(),
            disk_back: false,
            recheck_at: None,
            recheck_every: ms_from_env("FRIDRIVE_MEND_RECHECK_MS", MEND_AT_MOST),
        }
    };
    let mut mover = fresh();
    tokio::spawn(async move {
        // Taken before the first read, so no change is missed.
        let mut changes = catalog.changes();
        let mut tried_again = shared.retries.tried_again();
        loop {
            if *stop.borrow() {
                return;
            }
            // A Device that stopped writing records no Copy, so it puts none.
            if catalog.stopped().ok().flatten().is_some() {
                tokio::select! {
                    _ = changes.next() => continue,
                    _ = stop.changed() => return,
                }
            }
            let ran = tokio::task::spawn_blocking(move || {
                let again = mover.round();
                (mover, again)
            })
            .await;
            let again = match ran {
                Ok((back, again)) => {
                    mover = back;
                    again
                }
                // A bug, not the Store: start over after a wait. Catalog
                // writes are not waited for, so a bug that repeats does not
                // run at the rate of writes.
                Err(e) => {
                    eprintln!("fridrive-agent: the Mover failed, restarting it: {e}");
                    mover = fresh();
                    tokio::time::sleep(retry).await;
                    continue;
                }
            };
            let again = again.map(|after| tokio::time::Instant::now() + after);
            // Waits for the next round. The disks are asked whether they
            // are usable meanwhile, and a round follows only when an answer
            // changed something, so a quiet Library is not planned again
            // for them.
            loop {
                let wait = async {
                    match again {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                };
                let woken = async {
                    if woke.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                };
                let reach = tokio::time::sleep(due(mover.reached_at, mover.reach_every));
                // The task holds the Catalog, so it lasts as long as the Agent.
                tokio::select! {
                    _ = changes.next() => break,
                    _ = stop.changed() => return,
                    () = wait => break,
                    // A Store left out works again, as for a Catalog Copy:
                    // planned for, and its worker woken, now.
                    _ = tried_again.changed() => break,
                    // A worker found its Store failing, or refusing a
                    // Version: planned again without it.
                    () = shared.replan.notified() => break,
                    () = woken => {
                        // Asked, checked and tried again now: a disk may
                        // have been plugged in, or a network come back,
                        // while asleep.
                        shared.retries.try_now();
                        lock(&shared.state).check_disks += 1;
                        mover.reached_at = None;
                        // The old chunk wait counts the time slept, up to
                        // a step (ADR 0027).
                        mover.show_at = None;
                        break;
                    }
                    () = reach => {
                        let ran = tokio::task::spawn_blocking(move || {
                            let changed = mover.reach();
                            (mover, changed)
                        })
                        .await;
                        match ran {
                            Ok((back, changed)) => {
                                mover = back;
                                if changed {
                                    break;
                                }
                            }
                            Err(e) => {
                                eprintln!("fridrive-agent: the Mover failed, restarting it: {e}");
                                mover = fresh();
                                tokio::time::sleep(retry).await;
                                break;
                            }
                        }
                    }
                }
            }
        }
    });
}

/// What the Planner reads, as this Device sees it. A Copy in this Vault of
/// a File in `at_home`, at home here, is no last resort (ADR 0017); when
/// which are is not known, none in this Vault is. A Copy that has waited
/// `copy_wait` or more for its Store's Catalog Copy is planned as not held
/// (#197): its Store may never take one, and the Device that put it may be
/// gone, so another Copy is put, by its Store's Device again or elsewhere.
/// So is one in a Store this Device leaves out for refusing its Catalog
/// Copies. It has waited since it was recorded, or since this Device first
/// saw it wait (`seen`, kept at `seen_path` across restarts), whichever is
/// later: a Catalog built again by the update makes Copies recorded long
/// before wait, and they wait their day from then, while the Keeper's
/// first round lets them count. Also returns how long until the next
/// waiting Copy has waited that long.
#[allow(clippy::too_many_arguments)]
fn snapshot(
    catalog: &Catalog,
    health: &Health,
    device: DeviceId,
    home: &Path,
    (unreachable, refused): (Vec<StoreId>, HashSet<(VersionId, StoreId)>),
    stuck: HashSet<(VersionId, StoreId)>,
    (heard, heard_of): (&BTreeMap<DeviceId, u64>, &HeardOf),
    at_home: Option<&HashSet<FileId>>,
    (copy_wait, seen, seen_path): (Duration, &Mutex<WaitingSeen>, &Path),
) -> fridrive_catalog::Result<(Snapshot, Option<Duration>)> {
    // Several reads, not one: a write between them makes the plan stale, and
    // that write wakes the Planner again. A move to a Store that is gone
    // fails, and a Copy recorded twice changes nothing.
    let stores = catalog.read(Stores)?;
    let mut passed_over: Vec<DeviceId> = (stores.iter())
        .map(|s| s.kind.device())
        .filter(|&d| d != device && health.passed_over(d, heard.get(&d).copied()))
        .collect();
    passed_over.sort();
    passed_over.dedup();
    let mut placements = catalog.read(Placements)?;
    let now = now_ms();
    let wait = copy_wait.as_millis() as u64;
    let mut too_long = HashSet::new();
    let mut waits: Option<Duration> = None;
    let waiting = catalog.read(Waiting)?;
    let mut seen = lock(seen);
    let key =
        |w: &fridrive_catalog::WaitingCopy| format!("{} {} {}", w.version, w.store, w.recorded_ms);
    let current: HashSet<String> = waiting.iter().map(key).collect();
    let before = seen.len();
    seen.retain(|copy, _| current.contains(copy));
    let mut changed = seen.len() != before;
    for w in waiting {
        let first = *seen.entry(key(&w)).or_insert_with(|| {
            changed = true;
            now
        });
        // In a Store this Device leaves out for refusing Catalog Copies,
        // it may never count: put again elsewhere now.
        if health.catalog_refusing(w.store) {
            too_long.insert((w.version, w.store));
            continue;
        }
        match (w.recorded_ms.max(first) + wait)
            .checked_sub(now)
            .filter(|&left| left > 0)
        {
            None => {
                too_long.insert((w.version, w.store));
            }
            Some(left) => {
                let left = Duration::from_millis(left);
                waits = Some(waits.map_or(left, |w| w.min(left)));
            }
        }
    }
    // Kept across restarts, so a Device off every night still sees a Copy
    // wait its whole day.
    if changed {
        write_json(seen_path, &*seen);
    }
    drop(seen);
    if !too_long.is_empty() {
        for p in &mut placements {
            let version = p.version;
            p.unmapped.retain(|&s| !too_long.contains(&(version, s)));
        }
    }
    let mine = (stores.iter())
        .find(|s| matches!(s.kind, StoreKind::Vault { device: of, .. } if of == device))
        .map(|s| s.store);
    let own: HashSet<VersionId> = (placements.iter())
        .filter(|p| at_home.is_none_or(|files| files.contains(&p.file)))
        .map(|p| p.version)
        .collect();
    let doubted = lost_stores(home, device, &stores, &catalog.read(Devices)?);
    let kept = (catalog.read(KeptInVaults)?.into_iter())
        .filter(|(version, store)| Some(*store) != mine || !own.contains(version))
        .collect();
    let silent = heard_of.silent_vaults(device, heard, &stores);
    let snapshot = Snapshot {
        device,
        rule: catalog.read(LibraryRule)?,
        stores,
        placements,
        unreachable,
        refused,
        removed: catalog.read(Removed)?,
        passed_over,
        stuck,
        kept,
        doubted,
        silent,
    };
    Ok((snapshot, waits))
}

/// When this Device first saw each Copy wait for its Catalog Copy, by
/// Version, Store and when it was recorded, in milliseconds since the Unix
/// epoch (`snapshot`).
type WaitingSeen = HashMap<String, u64>;

/// Packs of one Vault that a Store held, by number.
#[derive(Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct PutPacks {
    /// The Vault's id in hex: one made again numbers its packs anew.
    vault: String,
    packs: BTreeSet<u32>,
}

/// What the planning side and the workers share.
struct Shared {
    catalog: Arc<Catalog>,
    vault: Arc<Mutex<Vault>>,
    /// This Device; only the Stores it reaches are filled and checked.
    device: DeviceId,
    /// The Library's id, which every Store's marker starts with.
    library: String,
    /// Opens the Catalog Copies in the Stores.
    library_key: [u8; 32],
    /// What downloading a Version into the Vault needs.
    here: Here,
    /// Which Files are at home here.
    folders: Folders,
    /// Where `fri status` learns how each Store does.
    health: Arc<Health>,
    /// How long each Store that failed is left out.
    retries: Arc<Retries>,
    /// Puts the Catalog Copy that lets the Copies put count.
    copies: Arc<CatalogCopies>,
    /// How long a Copy waits for its Store's Catalog Copy before it is
    /// planned as not held (`snapshot`).
    copy_wait: Duration,
    /// When this Agent first saw each Copy wait, by Version, Store and
    /// when it was recorded (`snapshot`).
    waiting_seen: Mutex<WaitingSeen>,
    waiting_seen_path: PathBuf,
    retry: Duration,
    check_every: Duration,
    proton_check_every: Duration,
    state: Mutex<State>,
    /// The name of the pack each Store's checks read last, by Store.
    turns: Mutex<HashMap<String, String>>,
    turns_path: PathBuf,
    /// When each Proton Store was last checked, by Store, in milliseconds
    /// since the Unix epoch.
    checks: Mutex<HashMap<String, u64>>,
    checks_path: PathBuf,
    /// The names of the transit packs each Store holds damaged, by Store.
    damaged: Mutex<HashMap<String, HashSet<String>>>,
    damaged_path: PathBuf,
    /// The packs of this Vault that each Store held at its last check, or was
    /// given since, by Store: one gone from there was there, so what it held
    /// is known.
    put_packs: Mutex<HashMap<String, PutPacks>>,
    put_packs_path: PathBuf,
    /// The Versions this Device let go of in its Vault that the Vault has
    /// not forgotten yet, by id.
    let_go: Mutex<HashSet<[u8; 16]>>,
    let_go_path: PathBuf,
    /// Where a recovered Library keeps its takeover while it waits for its
    /// code (`takeover`).
    home: PathBuf,
    /// Wakes the planning side when a worker found its Store failing, or
    /// refusing a Version.
    replan: Notify,
    /// Bytes of the Vault's disk kept aside for Versions being fetched
    /// into transit packs, by every worker.
    reserved: Mutex<u64>,
    /// The Stores whose workers have Versions on the Vault's disk, or room for
    /// them, that they are about to put, and then give the room back
    /// (`Passing`). One whose last put failed is not among them. Only locked
    /// with `reserved` held, or alone.
    passing: Mutex<HashSet<StoreId>>,
    /// The Version a worker last had no room to pass through into its Store,
    /// which what is held of Versions let go may make (`Mover::room`). Only
    /// locked with `reserved` held, so one that found room since asks for none.
    room_wanted: Mutex<Option<RoomWanted>>,
    /// `ROOM_WAIT`, or what `FRIDRIVE_ROOM_WAIT_MS` says.
    room_wait: Duration,
    /// Each worker, by its Store, and how to wake it.
    workers: Mutex<HashMap<StoreId, watch::Sender<()>>>,
    stop: watch::Receiver<bool>,
    /// The Versions another Device recorded lost from this Vault that it
    /// does not hold whole (`held_again`): read once, not every round.
    not_whole: Mutex<HashSet<VersionId>>,
}

#[derive(Default)]
struct State {
    /// Stores found unusable when asked every `REACH`, until they are
    /// usable again: only that clears their failure.
    unusable: HashSet<StoreId>,
    /// Stores that hold a different pack under a name a Version needs, and
    /// when that was found.
    refused: HashMap<(VersionId, StoreId), Instant>,
    /// Disks to check now, as one usable again.
    check_now: HashSet<StoreId>,
    /// Counts the times every disk was to be checked now, as after sleep.
    check_disks: u64,
    /// The Stores whose failure was said in the log as an Alert.
    alerted: HashSet<StoreId>,
}

impl Shared {
    /// Whether room on the Vault's disk comes back by itself, `reserved` of it
    /// kept aside: a Version is being downloaded, or about to be put and then
    /// dropped here.
    fn comes_back(&self, reserved: u64) -> bool {
        reserved > 0 || !lock(&self.passing).is_empty()
    }

    /// Records again each Copy this Vault holds whole that another Device
    /// recorded lost: only this Device can tell what its Vault holds. A
    /// recovered Device whose code was typed back while this one still
    /// ran takes this Vault as lost (ADR 0023, #153); this Device takes
    /// that in once any Device approves it, and answers so. Recorded after
    /// the loss it answers, by the clock changes are ordered by, so it
    /// wins on every Device.
    ///
    /// Whole means every chunk is read from its pack, decrypted and checked
    /// against its id, as a download would be; one that is not is left
    /// lost, and not read again until the Agent restarts. A Copy recorded
    /// again ends, in the same change, any Copy Job into this Vault for
    /// its Version, so it is never one kept as a last resort, and is not
    /// released.
    ///
    /// Reading is cut off after `HELD_AGAIN_FOR` and what was found
    /// recorded then, so a large Vault never holds up the round's planning
    /// for long, and a restart or failure loses at most that much. Returns
    /// when to go on, if Versions are left: at once, on the next round.
    fn held_again(&self) -> Option<Duration> {
        if self.catalog.stopped().ok().flatten().is_some() {
            return None;
        }
        let vault_store = self.here.vault_store;
        let lost = self.catalog.read(LostByAnother {
            store: vault_store,
            device: self.device,
        });
        match lost {
            Ok(lost) => self.record_held(lost, false),
            Err(e) => {
                eprintln!("fridrive-agent: cannot read this Vault's Copies: {e}");
                None
            }
        }
    }

    /// Records again the Copy of each of `versions` this Vault holds whole, as
    /// `held_again` tells; with `let_go`, of Versions this Device let go of
    /// itself, whose Copies are a last resort still, so released once not
    /// needed. Returns when to go on, if Versions are left.
    fn record_held(&self, versions: Vec<VersionId>, let_go: bool) -> Option<Duration> {
        let vault_store = self.here.vault_store;
        let versions: Vec<VersionId> = {
            let not_whole = lock(&self.not_whole);
            (versions.into_iter())
                .filter(|v| !not_whole.contains(v))
                .collect()
        };
        if versions.is_empty() {
            return None;
        }
        let jobs = match self.catalog.read(Jobs) {
            Ok(jobs) => jobs,
            Err(e) => {
                eprintln!("fridrive-agent: cannot read the Jobs: {e}");
                return Some(self.retry);
            }
        };
        let mut facts = Vec::new();
        let started = Instant::now();
        let mut more = None;
        // So few in a round, for tests.
        let most = crate::link::for_tests("FRIDRIVE_TEST_HELD_AGAIN").unwrap_or(usize::MAX);
        for (n, version) in versions.into_iter().enumerate() {
            if started.elapsed() >= HELD_AGAIN_FOR || n == most {
                more = Some(Duration::ZERO);
                break;
            }
            let Some(whole) = self.whole(version) else {
                lock(&self.not_whole).insert(version);
                continue;
            };
            // One forgotten here, its chunks kept for others, needs them
            // again: the Vault counts it held before it is (ADR 0025).
            if let Err(e) = lock(&self.vault).held_again(version.0, &whole) {
                eprintln!("fridrive-agent: cannot record Version {version} held again: {e}");
                continue;
            }
            if let_go {
                facts.extend(let_go::held_again(version, vault_store, &jobs, now_ms()));
                continue;
            }
            facts.extend(
                (jobs.iter())
                    .filter(|j| {
                        j.kind
                            == JobKind::Copy {
                                version,
                                store: vault_store,
                            }
                    })
                    .map(|j| Fact::JobEnded { job: j.job }),
            );
            facts.push(Fact::CopyAdded {
                version,
                store: vault_store,
            });
        }
        if facts.is_empty() {
            return more;
        }
        match let_go {
            true => eprintln!(
                "fridrive-agent: the Rule needs Copies this Vault let go of and holds whole \
                 still, as those it counted on went meanwhile; recording them again"
            ),
            false => eprintln!(
                "fridrive-agent: another Device recorded Copies in this Vault lost, which it \
                 holds whole; recording them again"
            ),
        }
        let recorded = tokio::runtime::Handle::current()
            .block_on(self.catalog.record(Origin::Automatic, facts));
        match recorded {
            Ok(_) => more,
            Err(e) => {
                eprintln!("fridrive-agent: cannot record this Vault's Copies again: {e}");
                Some(self.retry)
            }
        }
    }

    /// Counts in `snapshot` the Copies here of `back`, Versions let go that are
    /// needed again, as they are once `record_held` has read them all: but
    /// those it found not whole.
    fn count_held(&self, snapshot: &mut Snapshot, mut back: Vec<VersionId>) {
        let vault = self.here.vault_store;
        let not_whole = lock(&self.not_whole);
        back.retain(|version| !not_whole.contains(version));
        let back: HashSet<VersionId> = back.into_iter().collect();
        for placement in &mut snapshot.placements {
            if back.contains(&placement.version) {
                placement.stores.push(vault);
                snapshot.kept.insert((placement.version, vault));
            }
        }
    }

    /// Of how many Versions `store` holds the only Copy to count on
    /// (`Doubtful`); with `retire`, `store` is retired if of none, in the
    /// write that tells it. `None`, with nothing done, when another pack was
    /// found damaged meanwhile: told once more at the next look, as what packs
    /// cost is recorded on this same thread.
    fn only_copies(&self, store: StoreId, retire: bool) -> Result<Option<u64>, String> {
        let doubtful = Doubtful::read(
            &self.catalog,
            &self.vault,
            self.device,
            &self.home,
            &self.here.links,
        )?;
        let runtime = tokio::runtime::Handle::current();
        runtime.block_on(crate::wait_for_test("FRIDRIVE_TEST_ONLY_COPIES_WAIT_FILE"));
        let tell = |view: &View| {
            let Some(uncounted) = doubtful.uncounted(view, false)? else {
                return Ok((Vec::new(), None));
            };
            let mut placements = view.read(Placements).map_err(|e| e.to_string())?;
            (placements.iter_mut()).for_each(|p| uncounted.leave_out(p));
            let only = only_copies(&placements, store);
            let facts = match retire && only == 0 {
                true => vec![Fact::StoreRetired { store }],
                false => Vec::new(),
            };
            Ok::<_, String>((facts, Some(only)))
        };
        match retire {
            true => (runtime.block_on(self.catalog.decide(Origin::Automatic, tell)))
                .map_err(|e| e.to_string())?,
            false => self.catalog.look(tell).map(|(_, only)| only),
        }
    }

    /// `version`, when this Vault holds every chunk of it, each read,
    /// decrypted and checked against its id, the chunk list against the
    /// Version's tag. The Vault is let go between chunks, so saves go on.
    fn whole(&self, version: VersionId) -> Option<fridrive_vault::Version> {
        let recorded = self.catalog.read(VersionById(version)).ok()??;
        let version: fridrive_vault::Version = serde_json::from_slice(&recorded.content).ok()?;
        let mut chunks = lock(&self.vault).chunks(&version).ok()?;
        loop {
            match chunks.next(&lock(&self.vault)) {
                Ok(Some(_)) => {}
                Ok(None) => return Some(version),
                Err(_) => return None,
            }
        }
    }

    /// The Stores left out of the plan for now, and those left out for
    /// one Version. A Store found unusable stays out until it is usable,
    /// however long that takes and whatever wakes the Mover, and so does
    /// one that refused the last two Catalog Copies, whose Copies would not
    /// count (#197), until it takes one: the Catalog Copies' own tries, which
    /// wait longer each time it refuses again, tell.
    fn left_out(&self) -> (Vec<StoreId>, HashSet<(VersionId, StoreId)>) {
        let retry = self.retry;
        // Read before the state is held, as `wake_workers` holds the
        // workers and then the state.
        let workers: Vec<StoreId> = lock(&self.workers).keys().copied().collect();
        let refusing: Vec<StoreId> = (workers.into_iter())
            .filter(|&s| self.health.catalog_refusing(s))
            .collect();
        let mut state = lock(&self.state);
        state.refused.retain(|_, at| at.elapsed() < retry);
        (
            (self.retries.out().into_iter())
                .chain(refusing)
                .chain(state.unusable.iter().copied())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect(),
            state.refused.keys().copied().collect(),
        )
    }

    /// How long until `store` is used again, if it is left out now.
    fn out_for(&self, store: StoreId) -> Option<Duration> {
        let state = lock(&self.state);
        if state.unusable.contains(&store) {
            return Some(self.retry);
        }
        drop(state);
        self.retries.left(store)
    }

    /// The Versions `store` is left out for.
    fn refused_in(&self, store: StoreId) -> HashSet<VersionId> {
        let retry = self.retry;
        let state = lock(&self.state);
        (state.refused.iter())
            .filter(|((_, s), at)| *s == store && at.elapsed() < retry)
            .map(|((version, _), _)| *version)
            .collect()
    }

    /// When the first Store left out is planned for again.
    fn back_in_reach(&self) -> Option<Duration> {
        let state = lock(&self.state);
        let refused = (state.refused.values().map(Instant::elapsed).max())
            .map(|since| self.retry.saturating_sub(since));
        [self.retries.soonest(), refused]
            .into_iter()
            .flatten()
            .min()
    }

    /// `store` was used: it is planned for again, and `fri status` and the
    /// log say so if it had failed. A Store found unusable every `REACH`
    /// stays as it is until found usable: a check reads a disk that takes
    /// no writes as well as any other.
    fn reached(&self, store: StoreId) {
        let mut state = lock(&self.state);
        if state.unusable.contains(&store) {
            return;
        }
        state.alerted.remove(&store);
        drop(state);
        self.retries.worked(store);
        if self.health.store_reached(store) {
            eprintln!("fridrive-agent: Store {store} can be used again");
        }
    }

    /// `store` was listed whole by a check: used, unless a put to it
    /// failed last and Copies still wait to be put there, which only a put
    /// the Store answers clears. So a Store that lists but takes no uploads
    /// stays failing, and becomes an Alert. Only the Jobs its worker would
    /// take up count: not those `passed_over`, nor those of a Version the
    /// Store holds a different pack for, which no put would clear.
    fn listed(&self, store: StoreId, passed_over: &HashMap<JobId, Instant>) {
        // Listed, it is there, even while it takes no uploads.
        self.health.store_seen(store);
        if self.health.put_failing(store) {
            let refused = self.refused_in(store);
            let waiting = (self.catalog.read(Jobs)).map_or(true, |jobs| {
                jobs.iter().any(|j| {
                    matches!(j.kind, JobKind::Copy { store: s, version }
                        if s == store && !refused.contains(&version))
                        && !passed_over.contains_key(&j.job)
                })
            });
            if waiting {
                return;
            }
        }
        self.reached(store);
    }

    /// `store` failed: it is left out for a while, and `fri status` and,
    /// once, the log say why. A disk that is there but takes no writes is
    /// found unusable at once, and said so as the disks are asked every
    /// `REACH` would say it, so what `fri status` says of it does not
    /// change when they are next asked. Whether it is full is left to that
    /// question: a disk that just refused a large pack may not have given
    /// back its room yet, and would be shown full for a moment. A call
    /// ended as the Agent stops says nothing of the Store.
    fn store_failed(&self, id: StoreId, store: &Reached, why: &fridrive_store::Error) {
        if matches!(why, fridrive_store::Error::Stopped) {
            return;
        }
        let unusable = Some(store)
            .filter(|s| matches!(s, Reached::Disk(_)) && s.reach().is_ok())
            .and_then(|s| s.writable())
            .and_then(Result::err);
        match unusable {
            Some(e) => {
                lock(&self.state).unusable.insert(id);
                self.fails(id, &e);
            }
            None => self.fails(id, why),
        }
    }

    /// `store` is shown failing for `why`, and left out for a while: longer
    /// each time it fails again once tried. A disk found unusable is tried
    /// again when it is usable, not at a set time.
    fn fails(&self, store: StoreId, why: &fridrive_store::Error) {
        let wait = self.retries.failed(store);
        let unusable = lock(&self.state).unusable.contains(&store);
        if self.health.store_failed(store, why) {
            eprintln!("fridrive-agent: cannot use Store {store}, trying others: {why}");
        }
        let retry_ms = (!unusable).then(|| now_ms() + wait.as_millis() as u64);
        self.health.store_retries(store, retry_ms);
        if let Some(failing) = self.health.stores().alert(store)
            && lock(&self.state).alerted.insert(store)
        {
            eprintln!(
                "fridrive-agent: alert: Store {store} has failed since {}: {}",
                shown_time(failing.since_ms),
                failing.why
            );
        }
    }

    /// The Store `id`, as the Catalog last recorded it, if this Device
    /// reaches it.
    fn store(&self, id: StoreId) -> Result<Option<(StoreRecord, Reached)>, String> {
        let stores = self.catalog.read(Stores).map_err(|e| e.to_string())?;
        Ok(stores
            .into_iter()
            .find(|s| s.store == id)
            .and_then(|record| {
                let store = Reached::of(&self.library, &record, self.device)?;
                Some((record, store))
            }))
    }

    /// Makes sure each Store this Device reaches among `stores` has a
    /// worker, and wakes each.
    fn wake_workers(self: &Arc<Self>, stores: &[StoreRecord]) {
        let mut workers = lock(&self.workers);
        workers.retain(|_, wake| !wake.is_closed());
        for record in stores {
            if let Some(wake) = workers.get(&record.store) {
                wake.send_replace(());
                continue;
            }
            if record.store == self.here.vault_store {
                let (wake, woken) = watch::channel(());
                let keeping = keep(self.clone(), woken, self.stop.clone());
                tokio::runtime::Handle::current().spawn(keeping);
                workers.insert(record.store, wake);
                continue;
            }
            let Some(store) = Reached::of(&self.library, record, self.device) else {
                continue;
            };
            let proton = matches!(store, Reached::Proton(_));
            if proton {
                // A Store new here is due a check's time from now.
                let mut checks = lock(&self.checks);
                let key = record.store.to_string();
                if let std::collections::hash_map::Entry::Vacant(new) = checks.entry(key) {
                    new.insert(now_ms());
                    write_json(&self.checks_path, &*checks);
                }
            }
            let (wake, woken) = watch::channel(());
            let worker = Worker {
                shared: self.clone(),
                store: record.store,
                put: HashMap::new(),
                said: None,
                skipped: HashMap::new(),
                check_every: match proton {
                    true => self.proton_check_every,
                    false => self.check_every,
                },
                checked: None,
                catalog_waited: None,
                disks_checked: lock(&self.state).check_disks,
                names_of: HashMap::new(),
                names_at: 0,
                unplaced: HashSet::new(),
                unplaced_at: 0,
                maps: None,
                looked: None,
                unsure: HashSet::new(),
                unsure_wait: None,
                unread_wait: None,
                lens: HashMap::new(),
                fetch_after: None,
                short_since: None,
                transit: HashMap::new(),
                refused: HashSet::new(),
                transit_packs: HashSet::new(),
                puts_uncounted: 0,
            };
            tokio::runtime::Handle::current().spawn(work(worker, woken, self.stop.clone()));
            workers.insert(record.store, wake);
        }
    }

    /// Keeps where each Store's turn is, for the Stores there still are,
    /// replacing what was kept whole.
    fn keep_turns(&self, stores: &[StoreRecord]) {
        let ids: HashSet<String> = stores.iter().map(|s| s.store.to_string()).collect();
        let mut turns = lock(&self.turns);
        turns.retain(|id, _| ids.contains(id));
        write_json(&self.turns_path, &*turns);
        drop(turns);
        let mut checks = lock(&self.checks);
        if checks.keys().any(|id| !ids.contains(id)) {
            checks.retain(|id, _| ids.contains(id));
            write_json(&self.checks_path, &*checks);
        }
        drop(checks);
        let mut damaged = lock(&self.damaged);
        if damaged.keys().any(|id| !ids.contains(id)) {
            damaged.retain(|id, _| ids.contains(id));
            write_json(&self.damaged_path, &*damaged);
        }
        drop(damaged);
        let mut put_packs = lock(&self.put_packs);
        if put_packs.keys().any(|id| !ids.contains(id)) {
            put_packs.retain(|id, _| ids.contains(id));
            write_json(&self.put_packs_path, &*put_packs);
        }
    }

    /// The packs of the Vault `vault` that `store` held (`put_packs`).
    fn put_packs(&self, store: StoreId, vault: &str) -> BTreeSet<u32> {
        (lock(&self.put_packs).get(&store.to_string()))
            .filter(|put| put.vault == vault)
            .map_or_else(BTreeSet::new, |put| put.packs.clone())
    }

    /// Keeps that those are `packs`.
    fn keep_put_packs(&self, store: StoreId, vault: String, packs: BTreeSet<u32>) {
        let now = PutPacks { vault, packs };
        let mut put_packs = lock(&self.put_packs);
        if put_packs.get(&store.to_string()) != Some(&now) {
            put_packs.insert(store.to_string(), now);
            write_json(&self.put_packs_path, &*put_packs);
        }
    }

    /// Keeps that this Device let go of `versions` in its Vault, before it
    /// records them gone from it.
    fn let_go(&self, versions: &[VersionId]) -> bool {
        let mut let_go = lock(&self.let_go);
        let_go.extend(versions.iter().map(|v| v.0));
        self.keep_let_go(&let_go)
    }

    /// Writes the list of Versions let go, synced: one not written is
    /// still forgotten while the Agent runs, but not after a restart, so
    /// its space would be lost; that is said. Returns whether it was
    /// written.
    fn keep_let_go(&self, let_go: &HashSet<[u8; 16]>) -> bool {
        let path = &self.let_go_path;
        let written = serde_json::to_vec(let_go)
            .map_err(std::io::Error::other)
            .and_then(|json| crate::durable::write(path, &json));
        if let Err(e) = written {
            eprintln!(
                "fridrive-agent: cannot keep {}: {e}; the space of Versions let go may not \
                 come back after a restart",
                path.display()
            );
            return false;
        }
        true
    }

    /// The Vault forgot `versions`, or they are held here again.
    fn forgotten(&self, versions: &HashSet<[u8; 16]>) {
        let mut let_go = lock(&self.let_go);
        if versions.is_empty() {
            return;
        }
        let_go.retain(|v| !versions.contains(v));
        self.keep_let_go(&let_go);
    }

    /// The names of the transit packs `store` holds damaged.
    fn damaged_in(&self, store: StoreId) -> HashSet<String> {
        (lock(&self.damaged).get(&store.to_string()).cloned()).unwrap_or_default()
    }

    /// Keeps that `store` holds transit pack `name` damaged.
    fn transit_damaged(&self, store: StoreId, name: &str) {
        let mut damaged = lock(&self.damaged);
        damaged
            .entry(store.to_string())
            .or_default()
            .insert(name.to_owned());
        write_json(&self.damaged_path, &*damaged);
    }

    /// Records that the Proton Store `store` was checked now.
    fn proton_checked(&self, store: StoreId) {
        let mut checks = lock(&self.checks);
        checks.insert(store.to_string(), now_ms());
        write_json(&self.checks_path, &*checks);
    }

    /// How long until the Proton Store `store` is due to be checked again,
    /// `every` after its last check, whatever ran or slept between.
    /// A time ahead of the clock, kept while the clock ran fast, is taken
    /// as now and kept so, so a clock set back puts the check off by at
    /// most one interval.
    fn proton_due(&self, store: StoreId, every: Duration) -> Duration {
        let now = now_ms();
        let mut checks = lock(&self.checks);
        let last = checks.get(&store.to_string()).copied().unwrap_or(0);
        if last > now {
            checks.insert(store.to_string(), now);
            write_json(&self.checks_path, &*checks);
        }
        let since = Duration::from_millis(now.saturating_sub(last.min(now)));
        every.saturating_sub(since)
    }
}

/// The planning side: plans, turns moves into Jobs, and asks the disks
/// whether they are usable.
struct Mover {
    shared: Arc<Shared>,
    pack_wait: Duration,
    reach_every: Duration,
    /// When a Store not reached for long is retired (see `retire`).
    retiring: Retiring,
    /// When Stores to be retired were last looked at, for the running
    /// time their warning counts.
    noticed_at: Option<Instant>,
    /// Stores due to be retired that are kept, as they hold the only Copy
    /// of a Version, each with what that was told from: said once, and told
    /// again only once that changed.
    only_copy: HashMap<StoreId, ToldFrom>,
    /// When the disks were last asked whether they are usable; `None`
    /// until the first time.
    reached_at: Option<Instant>,
    /// The pack being filled that a move is waiting for, and when it
    /// closes. Kept until that pack closes, so no round puts its close off.
    /// An `Instant`, so a wall clock set back does not hold it open.
    waiting: Option<(u32, Instant)>,
    /// What else went wrong in the last round, so each problem is logged once.
    failed: Vec<String>,
    /// The takeover (ADR 0023) as the last round found it.
    takeover: Result<Option<crate::takeover::Pending>, String>,
    /// The Devices whose kept Copies no release counted on in the last round
    /// (`HeardOf::silent`).
    silent: BTreeSet<DeviceId>,
    /// How long the last round waited after the Catalog failed, while it
    /// keeps failing.
    catalog_waited: Option<Duration>,
    /// When the Vault forgets again, as a read held some chunks back, a
    /// pack could not be read, or it failed.
    forget_at: Option<Instant>,
    /// How long the last wait was, while a pack cannot be read; the
    /// list of Versions let go at the last try, so one let go since does not
    /// wait for that; and what the last try found, so each pack is said once.
    forget_wait: Option<Duration>,
    forget_tried: HashSet<[u8; 16]>,
    forget_said: fridrive_vault::Forgot,
    /// The last reason the Vault could not forget, said once.
    forget_failed: Option<String>,
    /// Which Versions let go the Vault holds whole still (#406); those listed
    /// at the last look; and when to look again whether a Device waited for
    /// was heard of, and how long that wait is.
    holding: Holding,
    held: HashSet<VersionId>,
    hold_until: Option<(Instant, Duration)>,
    /// When to try showing the Catalog whole again, so pinned chunks may
    /// go (ADR 0027), after a try that could not; and why the last failed,
    /// said once.
    show_at: Option<Instant>,
    show_failed: Option<String>,
    /// How long the last wait was, after a try that read Catalog Copies.
    show_wait: Option<Duration>,
    /// The Devices and Stores the Catalog named when the Vault last kept
    /// them (`forget::note_seen`).
    noted: Option<(Vec<DeviceId>, Vec<StoreId>)>,
    /// How many pinned chunks no Version names wait on the old chunk wait:
    /// counted once a run, and none once they went.
    leftovers: Option<usize>,
    /// The old chunk wait as the last try found it: a new one is tried at
    /// once.
    wait_was: Option<Option<u32>>,
    /// When to try again to mend the Vault's damaged packs, after a try
    /// that could not tell whether a Store holds one whole (`mend`), and
    /// how long the last wait was.
    mend_at: Option<Instant>,
    mend_wait: Option<Duration>,
    /// The damaged packs the last try looked at: one not among them is
    /// looked at at once, whatever the wait.
    mend_tried: HashSet<u32>,
    /// The packs whose last try failed, as when a loss could not be
    /// recorded: one left unmended too is tried again after the wait, not
    /// only when it is read again.
    mend_again: HashSet<u32>,
    /// The try to mend under way, while a Proton Store is being asked.
    trying: Try,
    /// When each Proton Store is next asked about them.
    asks: Asks,
    /// The Proton Stores being listed for the packs left unmended.
    lists: HashMap<StoreId, Answer<Vec<Listed>>>,
    /// Whether a disk found unusable became usable since the packs waiting
    /// to be mended were last looked at: it may hold them whole.
    disk_back: bool,
    /// When the packs left unmended are read again, and how often.
    recheck_at: Option<Instant>,
    recheck_every: Duration,
}

/// What reading the Versions of a damaged pack told (`Mover::not_whole_in`).
struct Told {
    /// Those that do not read whole from it.
    lost: Vec<VersionId>,
    /// Those kept lost for it that do.
    again: Vec<VersionId>,
}

/// What a try to mend a damaged pack of the Vault did.
enum Mend {
    /// Mended, found whole after all, or what it costs recorded.
    Done,
    /// Left unmended and read again, with nothing new.
    Unchanged,
    /// A Proton Store is asked, or will be: looked at again once it answers.
    Asked,
    /// A Store, a read or a write could not be made: tried again later.
    Wait,
}

/// The Stores one look at the damaged packs asks, disks first, how many
/// this Device reaches, and the whole copies Proton Stores answered with
/// since the last look, by pack.
struct Asking {
    reached: Vec<(StoreId, Reached)>,
    all: usize,
    whole: Whole,
}

/// Whole copies of damaged packs, by pack, each with the Store it is from.
type Whole = HashMap<u32, (StoreId, Vec<u8>)>;

/// One try to mend the Vault's damaged packs. It lasts until no Proton
/// Store is being asked, over as many rounds as that takes; only then does
/// the wait before the next begin.
#[derive(Default)]
struct Try {
    /// What each Proton Store is being asked for: one pack at a time.
    gets: HashMap<StoreId, Get>,
    /// The packs waiting for a Proton Store asked for another.
    queue: BTreeMap<u32, StoreId>,
    /// The Stores that failed to answer: not asked again in this try.
    failed: HashSet<StoreId>,
    /// The Proton Stores that answered without a whole copy, by pack.
    without: HashSet<(StoreId, u32)>,
    /// The packs left unmended that a Proton Store lists again: asked of it
    /// though they are.
    again: HashSet<(StoreId, u32)>,
    /// Whether more was looked at than the packs of `again`, so the wait of
    /// the others begins anew once the try is over.
    full: bool,
    /// Whether anything must be tried again after a wait.
    waits: bool,
}

/// When each Proton Store this Device reaches is next listed for the packs
/// left unmended (#214), and when a pack it gave damaged may be downloaded
/// from it again; kept in the home, in wall-clock time, so neither a
/// restart nor sleep starts a wait again.
struct Asks {
    path: PathBuf,
    every_ms: u64,
    kept: KeptAsks,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct KeptAsks {
    /// When each Store is next listed.
    list_at: HashMap<String, u64>,
    /// How long the last wait was, of each Store that failed since it last
    /// answered.
    failing: HashMap<String, u64>,
    /// The packs each Store gave damaged, by Store and then pack.
    damaged: HashMap<String, HashMap<u32, GivenDamaged>>,
}

/// A damaged copy of a pack in a Proton Store: until when it is not
/// downloaded again, and how long that wait is, twice as long each time.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct GivenDamaged {
    until: u64,
    wait: u64,
}

impl Asks {
    fn read(home: &Path) -> Asks {
        let path = home.join(ASKS);
        Asks {
            kept: read_json(&path),
            path,
            every_ms: ms_from_env("FRIDRIVE_ASK_AGAIN_MS", ASK_AGAIN).as_millis() as u64,
        }
    }

    fn write(&self) {
        write_json(&self.path, &self.kept);
    }

    /// Forgets what no longer matters: the copies of packs not in `damaged`
    /// any more, and the Stores not in `protons`. While any pack is
    /// `unmended`, a Store not known yet is listed a whole wait from now, or
    /// once a copy it gave may be downloaded again, if that is sooner. A
    /// time further ahead than its wait, kept while the clock ran fast, is
    /// taken as a whole wait from now.
    fn keep(&mut self, damaged: &[fridrive_vault::Damaged], protons: &[StoreId], unmended: bool) {
        let now = now_ms();
        let before = serde_json::to_value(&self.kept).ok();
        let ids: HashSet<String> = protons.iter().map(|id| id.to_string()).collect();
        let KeptAsks {
            list_at,
            failing,
            damaged: given,
        } = &mut self.kept;
        list_at.retain(|id, _| unmended && ids.contains(id));
        failing.retain(|id, _| list_at.contains_key(id));
        given.retain(|id, packs| {
            packs.retain(|n, _| damaged.iter().any(|d| d.pack == *n));
            for g in packs.values_mut() {
                g.until = g.until.min(now.saturating_add(g.wait));
            }
            ids.contains(id) && !packs.is_empty()
        });
        if unmended {
            for id in &ids {
                let again = (given.get(id).into_iter().flat_map(HashMap::values))
                    .map(|g| g.until)
                    .filter(|&until| until > now);
                let first = again.fold(now + self.every_ms, u64::min);
                let at = list_at.entry(id.clone()).or_insert(first);
                *at = first.min(*at);
            }
        }
        if serde_json::to_value(&self.kept).ok() != before {
            self.write();
        }
    }

    /// Whether Store `id` gave pack `n` damaged, too short a time ago to
    /// download it again.
    fn gave_damaged(&self, id: StoreId, n: u32) -> bool {
        (self.kept.damaged.get(&id.to_string()))
            .and_then(|packs| packs.get(&n))
            .is_some_and(|g| g.until > now_ms())
    }

    /// Store `id` gave pack `n` damaged: it is not downloaded from it again
    /// for a day, or, when it came `short` or long, as a download cut off
    /// does, for an hour; then twice as long each time.
    fn given_damaged(&mut self, id: StoreId, n: u32, short: bool) {
        let first = if short { self.hour_ms() } else { self.every_ms };
        let packs = self.kept.damaged.entry(id.to_string()).or_default();
        let wait = (packs.get(&n)).map_or(first, |g| g.wait.saturating_mul(2).max(first));
        let until = now_ms().saturating_add(wait);
        packs.insert(n, GivenDamaged { until, wait });
        self.write();
    }

    /// Store `id` is next listed `wait` from now.
    fn list_in(&mut self, id: StoreId, wait_ms: u64) {
        (self.kept.list_at).insert(id.to_string(), now_ms().saturating_add(wait_ms));
        self.write();
    }

    fn hour_ms(&self) -> u64 {
        self.every_ms.min(MEND_AT_MOST.as_millis() as u64)
    }

    /// Store `id`, asked again now, failed to answer, or what it answered
    /// could not be used: it is listed again in an hour, then twice as long
    /// after each time it fails again, up to a day.
    fn failed(&mut self, id: StoreId) {
        let wait = (self.kept.failing.get(&id.to_string()))
            .map_or(self.hour_ms(), |w| w.saturating_mul(2))
            .min(self.every_ms);
        self.kept.failing.insert(id.to_string(), wait);
        self.list_in(id, wait);
    }

    /// Store `id` answered: the next time it fails, it waits an hour again.
    fn answered(&mut self, id: StoreId) {
        if self.kept.failing.remove(&id.to_string()).is_some() {
            self.write();
        }
    }

    /// The Stores due to be listed for the packs of `damaged` left unmended
    /// that a copy of could be told whole, but for those not to be
    /// downloaded from it yet.
    fn due(&self, damaged: &[fridrive_vault::Damaged]) -> Vec<StoreId> {
        let now = now_ms();
        (self.kept.list_at.iter())
            .filter(|(_, at)| **at <= now)
            .filter_map(|(id, _)| id.parse().ok())
            .filter(|&id| {
                (damaged.iter())
                    .any(|d| d.unmended && d.given.is_some() && !self.gave_damaged(id, d.pack))
            })
            .collect()
    }
}

impl Try {
    /// Takes the answers that came: returns the packs to look at again,
    /// and the whole copies among them. A download for a pack no longer in
    /// `damaged`, as one mended from a disk, found whole or forgotten
    /// meanwhile, is ended.
    fn answers(
        &mut self,
        damaged: &[fridrive_vault::Damaged],
        asks: &mut Asks,
    ) -> (VecDeque<u32>, Whole) {
        let (mut look, mut whole) = (VecDeque::new(), Whole::new());
        let (failed, without, again) = (&mut self.failed, &mut self.without, &mut self.again);
        self.gets.retain(|&id, get| {
            let n = get.pack;
            if damaged.iter().any(|d| d.pack == n) {
                match get.answer.try_recv() {
                    // Closed as the Agent stops, which is no answer either.
                    Err(_) => return true,
                    Ok(Ok(Found::Whole(bytes))) => {
                        whole.insert(n, (id, bytes));
                    }
                    Ok(Ok(found)) => {
                        without.insert((id, n));
                        asks.answered(id);
                        match found {
                            Found::Damaged => asks.given_damaged(id, n, false),
                            Found::Short => asks.given_damaged(id, n, true),
                            Found::Whole(_) | Found::Nothing => {}
                        }
                    }
                    Ok(Err(e)) => {
                        say_not_answered(id, n, &e);
                        failed.insert(id);
                        if again.contains(&(id, n)) {
                            asks.failed(id);
                            again.retain(|(store, _)| *store != id);
                        }
                    }
                }
            }
            look.push_back(n);
            false
        });
        (look, whole)
    }

    /// Has Proton Store `id` asked for pack `n`, unless the pack is being
    /// asked for already; after the pack the Store is asked for now, if any.
    fn ask(
        &mut self,
        shared: &Arc<Shared>,
        (id, proton): (StoreId, &ProtonDrive),
        n: u32,
        wanted: &Wanted,
    ) {
        if self.gets.values().any(|get| get.pack == n) {
            return;
        }
        if self.gets.contains_key(&id) {
            self.queue.insert(n, id);
            return;
        }
        let wanted = wanted.clone();
        let answer = ask_off_thread(shared.clone(), proton, move |store| {
            whole_copy(&store, &wanted)
        });
        self.gets.insert(id, Get { pack: n, answer });
    }

    /// Takes the first pack whose Store, returned with it, is asked for no
    /// other now.
    fn next_free(&mut self) -> Option<(u32, StoreId)> {
        let (&n, &id) = (self.queue.iter()).find(|(_, id)| !self.gets.contains_key(id))?;
        self.queue.remove(&n);
        Some((n, id))
    }
}

/// A damaged pack as a whole copy of it in a Store is.
#[derive(Clone)]
struct Wanted {
    name: PackName,
    len: u64,
    /// The hash it was first given out with.
    given: [u8; 32],
}

/// A download of damaged pack `pack` from a Proton Store.
struct Get {
    pack: u32,
    answer: Answer<Found>,
}

/// What a Proton Store asked off the planning side answers, or why it could
/// not. Dropped, as when the Agent stops, the call is ended, and leaves no
/// temporary file.
type Answer<T> = oneshot::Receiver<Result<T, String>>;

/// Makes `call` to `proton`, which may take up to its transfer timeout, off
/// the planning side, which is woken once the answer is there.
fn ask_off_thread<T: Send + 'static>(
    shared: Arc<Shared>,
    proton: &ProtonDrive,
    call: impl FnOnce(ProtonDrive) -> Result<T, String> + Send + 'static,
) -> Answer<T> {
    /// Ends the call however its task ends: once the answer is wanted no
    /// more, or as the runtime shuts down.
    struct StopOnDrop(Arc<AtomicBool>);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    let store = proton.stopped_by(stop.clone());
    let (mut tell, answer) = oneshot::channel();
    tokio::runtime::Handle::current().spawn(async move {
        let _stop = StopOnDrop(stop);
        let got = tokio::task::spawn_blocking(move || call(store));
        tokio::select! {
            got = got => {
                let _ = tell.send(got.unwrap_or_else(|e| Err(e.to_string())));
                shared.replan.notify_one();
            }
            () = tell.closed() => {}
        }
    });
    answer
}

/// What a Store holds under a pack's name.
enum Found {
    /// The pack as it was first given out.
    Whole(Vec<u8>),
    /// Other bytes, as many.
    Damaged,
    /// Fewer bytes, or more, as from a download cut off.
    Short,
    Nothing,
}

/// What `store` holds of the pack `wanted`.
fn whole_copy(store: &impl Store, wanted: &Wanted) -> Result<Found, String> {
    Ok(match store.get(&wanted.name).map_err(|e| e.to_string())? {
        Some(bytes) if bytes.len() as u64 != wanted.len => Found::Short,
        Some(bytes) if *blake3::hash(&bytes).as_bytes() == wanted.given => Found::Whole(bytes),
        Some(_) => Found::Damaged,
        None => Found::Nothing,
    })
}

fn say_not_answered(store: StoreId, n: u32, why: &str) {
    eprintln!("fridrive-agent: cannot ask Store {store} for pack {n}, damaged in the Vault: {why}");
}

/// When the Vault's damaged packs are looked at (`mend_schedule`).
#[derive(Debug, PartialEq, Eq)]
enum Schedule {
    /// Nothing waits: no wait is kept.
    Idle,
    /// Now.
    Now,
    /// After this long.
    Later(Duration),
}

/// What waits on the Vault's damaged packs (`Mover::mend_pending`).
struct Pending {
    damaged: Vec<fridrive_vault::Damaged>,
    pending: bool,
    new: bool,
    recheck: Option<Instant>,
}

/// When to look at the Vault's damaged packs: `pending` says whether
/// anything but a pack left unmended waits, `new` whether a pack is among it
/// the last try did not look at, `mend_at` until when the last try put the
/// next off, and `recheck` when the packs left unmended are read again, if
/// there are any. Now once either is due; otherwise after the sooner of
/// the two still to come, never at once, so no wait gone by makes every
/// round look again.
fn mend_schedule(
    mend_at: Option<Instant>,
    recheck: Option<Instant>,
    now: Instant,
    pending: bool,
    new: bool,
) -> Schedule {
    let backoff_due = pending && (new || mend_at.is_none_or(|at| at <= now));
    if backoff_due || recheck.is_some_and(|at| at <= now) {
        return Schedule::Now;
    }
    let waits = [mend_at.filter(|_| pending), recheck];
    match waits.into_iter().flatten().min() {
        Some(at) => Schedule::Later(at - now),
        None => Schedule::Idle,
    }
}

impl Mover {
    /// How long to wait after the Catalog failed this round.
    fn catalog_backoff(&mut self) -> Duration {
        let wait = catalog_backoff(self.catalog_waited, self.shared.retry);
        self.catalog_waited = Some(wait);
        wait
    }

    /// Plans, records the Jobs the plan needs and wakes the workers.
    /// Returns when to plan again, if before the next change.
    fn round(&mut self) -> Option<Duration> {
        // Asked before the workers start, so a Store `fri status` still
        // shows failing from before a restart is not shown fine by the
        // check that reads it.
        if self.reached_at.is_none() {
            self.reach();
        }
        self.takeover = crate::takeover::read(&self.shared.home);
        let held_again = self.shared.held_again();
        let left_out = self.shared.left_out();
        // The Jobs are read before the snapshot: a Job a worker finished
        // between the two reads then shows as a Copy, never as a move that
        // has no Job.
        // Not known, no Copy in this Vault is released this round.
        let at_home = (self.shared.folders.at_home())
            .inspect_err(|e| eprintln!("fridrive-agent: cannot tell which Files are at home: {e}"))
            .ok();
        let heard_of = match self.shared.here.links.heard_of() {
            Ok(heard_of) => heard_of,
            Err(e) => {
                eprintln!("fridrive-agent: cannot plan: {e}");
                return Some(self.catalog_backoff());
            }
        };
        let read = (self.shared.catalog.read(Jobs)).and_then(|jobs| {
            let heard = self.shared.catalog.read(LastHeard)?;
            // Nothing recorded of its Store's Copies for a day while it
            // waits there: a disk unplugged for good or full, a Proton
            // account with no room, or a Device gone for weeks, not a
            // Store working through a backlog.
            let progress = self.shared.catalog.read(JobProgress)?;
            let (stuck, sticking) = self.shared.health.stuck(&jobs, &progress);
            let (snapshot, waits) = snapshot(
                &self.shared.catalog,
                &self.shared.health,
                self.shared.device,
                &self.shared.home,
                left_out,
                stuck.into_iter().collect(),
                (&heard, &heard_of),
                at_home.as_ref(),
                (
                    self.shared.copy_wait,
                    &self.shared.waiting_seen,
                    &self.shared.waiting_seen_path,
                ),
            )?;
            // So may a Copy wait too long for its Catalog Copy.
            let sticking = [sticking, waits].into_iter().flatten().min();
            Ok((jobs, snapshot, heard, sticking))
        });
        let again = match read {
            Ok((jobs, mut snapshot, heard, sticking)) => {
                self.silent = heard_of.silent(self.shared.device, &heard);
                // Needed again, a Copy let go of here is recorded first, as
                // many as are read in a while, and all planned as if every
                // one was: reading back many holds up no other plan.
                let listed = lock(&self.shared.let_go).clone();
                let back = needed_again(&snapshot, &listed.into_iter().map(VersionId).collect());
                let more = self.shared.record_held(back.clone(), true);
                self.shared.count_held(&mut snapshot, back);
                // While a recovered Library's takeover waits for its code,
                // the Rule still counts Copies in Vaults that may be gone
                // and in Stores no running Device may reach: no Copy in
                // this Vault is released on the strength of them (ADR
                // 0023). Not known, none is either. Typed back, it waits
                // no more, but counts on none in the lost Devices' Stores
                // (`Snapshot::doubted`).
                let releasing = match crate::takeover::read(&self.shared.home) {
                    Ok(pending) if pending.as_ref().is_none_or(|p| p.typed) => released(&snapshot),
                    _ => Vec::new(),
                };
                let again = self.want(&snapshot, &jobs, &plan(&snapshot), &releasing);
                self.shared.wake_workers(&snapshot.stores);
                // A Device not passed over yet may be by then, with nothing
                // else changing: the plan is made again at that time.
                let passing = (snapshot.stores.iter())
                    .map(|s| s.kind.device())
                    .filter(|d| *d != self.shared.device && !snapshot.passed_over.contains(d))
                    .filter_map(|d| (self.shared.health).passed_over_in(d, heard.get(&d).copied()))
                    .min();
                // So may a Job become stuck (`sticking`). Mended first, so
                // the Versions it lets go again are forgotten now.
                let mend = self.mend(&snapshot.stores);
                let forget = self.forget();
                [again, more, passing, sticking, forget, mend]
                    .into_iter()
                    .flatten()
                    .min()
            }
            Err(e) => {
                eprintln!("fridrive-agent: cannot plan: {e}");
                Some(self.catalog_backoff())
            }
        };
        [again, self.shared.back_in_reach(), held_again]
            .into_iter()
            .flatten()
            .min()
    }

    /// Records a Job for each of `moves` that has none, once the packs it
    /// needs are closed, ends each Job of this Device's Stores that no
    /// Version needs any more, and each of a Store whose Device was
    /// removed, and records the Copies of `released` gone from this Vault.
    /// Returns when to look again, if before the next change: when the
    /// pack a move waits for closes.
    fn want(
        &mut self,
        snapshot: &Snapshot,
        jobs: &[Job],
        moves: &[Move],
        released: &[VersionId],
    ) -> Option<Duration> {
        let mut again: Option<Duration> = None;
        let mut failed = Vec::new();
        let removed = match self.shared.catalog.read(Removed) {
            Ok(removed) => removed,
            Err(e) => {
                eprintln!("fridrive-agent: cannot read the Jobs: {e}");
                return Some(self.shared.retry);
            }
        };
        let mine: HashSet<StoreId> = (snapshot.stores.iter())
            .filter(|s| Reached::of(&self.shared.library, s, self.shared.device).is_some())
            .map(|s| s.store)
            .chain([self.shared.here.vault_store])
            .collect();
        let gone: HashSet<StoreId> = (snapshot.stores.iter())
            .filter(|s| removed.contains(&s.kind.device()))
            .map(|s| s.store)
            .collect();
        let mut facts = Vec::new();
        let mut open: HashMap<(VersionId, StoreId), JobId> = HashMap::new();
        for job in jobs {
            let JobKind::Copy { version, store } = job.kind;
            if gone.contains(&store) {
                facts.push(Fact::JobEnded { job: job.job });
            } else if mine.contains(&store) {
                open.insert((version, store), job.job);
            }
        }
        for m in moves {
            if open.contains_key(&(m.version, m.to)) {
                continue;
            }
            // A Version still to be downloaded has no pack in this Vault.
            let closed = match m.fetch {
                true => Ok(None),
                false => self.closed(m),
            };
            match closed {
                Ok(None) => facts.push(Fact::JobWanted {
                    job: JobId::new(),
                    kind: JobKind::Copy {
                        version: m.version,
                        store: m.to,
                    },
                }),
                Ok(Some(wait)) => again = Some(again.map_or(wait, |a| a.min(wait))),
                Err(e) => {
                    let why = format!("cannot copy a Version to Store {}: {e}", m.to);
                    if !failed.contains(&why) {
                        failed.push(why);
                    }
                    again = Some(self.shared.retry);
                }
            }
        }
        let vault = (snapshot.stores.iter()).find(
            |s| matches!(s.kind, StoreKind::Vault { device, .. } if device == self.shared.device),
        );
        let fetching: HashSet<(VersionId, StoreId)> = (moves.iter())
            .filter(|m| m.fetch)
            .map(|m| (m.version, m.to))
            .collect();
        let placements: HashMap<VersionId, &Placement> = (snapshot.placements.iter())
            .map(|p| (p.version, p))
            .collect();
        for (&(version, store), &job) in &open {
            let needed = match (snapshot.rule, vault, placements.get(&version)) {
                (Some(rule), Some(vault), Some(p)) => {
                    // A Version this Vault does not hold is downloaded
                    // first, for as long as the Planner says so. A Job is
                    // needed while its Store lessens a short part of the
                    // Copies the Planner counts, the test it picks Stores
                    // by.
                    (p.stores.contains(&vault.store) || fetching.contains(&(version, store)))
                        && rule.helps(&counted(snapshot, p), &snapshot.stores, store)
                }
                _ => false,
            };
            if !needed {
                facts.push(Fact::JobEnded { job });
            }
        }
        // Kept as let go by this Device before it is released, so the Vault
        // forgets it even after a crash between the two (ADR 0025). One
        // `fri get` keeps after all stays held here, and leaves the list.
        if !released.is_empty() {
            self.shared.let_go(released);
        }
        if !facts.is_empty() || !released.is_empty() {
            let catalog = &self.shared.catalog;
            let recorded = tokio::runtime::Handle::current().block_on(async {
                if !facts.is_empty() {
                    catalog.record(Origin::Automatic, facts).await?;
                }
                // Kept as a last resort and no longer needed: gone from
                // this Vault, as a Remove download (ADR 0017), unless `fri
                // get` made the Copy the person's since the snapshot, or a
                // removal left the Rule in need of it.
                if released.is_empty() {
                    return Ok(());
                }
                crate::wait_for_test("FRIDRIVE_TEST_RELEASE_WAIT_FILE").await;
                let shared = &self.shared;
                let heard_of = (shared.here.links.heard_of())
                    .inspect_err(|e| eprintln!("fridrive-agent: cannot release a Copy: {e}"));
                let Ok(heard_of) = heard_of else {
                    return Ok(());
                };
                let still = |view: &View| {
                    let now = let_go::as_recorded(view, shared.device, &shared.home, &heard_of)?;
                    Ok(still_released(&now, released))
                };
                (catalog.release(self.shared.here.vault_store, still)).await
            });
            match recorded {
                Ok(()) => self.catalog_waited = None,
                Err(e) => {
                    failed.push(format!(
                        "cannot record the Copy Jobs or the Copies released: {e}"
                    ));
                    again = Some(self.catalog_backoff());
                }
            }
        }
        for why in failed.iter().filter(|why| !self.failed.contains(why)) {
            eprintln!("fridrive-agent: {why}");
        }
        self.failed = failed;
        again
    }

    /// Has the Vault give back the space of the Versions this Device
    /// itself let go of here (ADR 0025): those it released (`want`), kept
    /// in `let-go.json` so a restart still knows them. Never a Version
    /// whose Copy here another Device recorded lost, as a recovery taking
    /// over does: this Device still holds that Version, and may record its
    /// Copy again. A Version let go is forgotten only while the Catalog no
    /// longer records it here and no Job of this Device's Stores may be
    /// putting it; every other Version the Catalog knows is kept, whatever
    /// its File, as Files added beside one another share a key and so
    /// chunks (ADR 0011), and the Vault itself keeps what a write not recorded
    /// yet stored and what is being read, as by another Device
    /// downloading it. Nothing is forgotten on a Device that stopped or
    /// was removed. Returns when to look again, if before the next change.
    ///
    /// The Vault's pinned chunks of Versions let go, which only their pin
    /// kept, are forgotten too, on the Catalog's word, once it is shown
    /// whole (ADR 0027).
    fn forget(&mut self) -> Option<Duration> {
        let shared = self.shared.clone();
        let let_go = lock(&shared.let_go).clone();
        let reaches = |s: &StoreRecord| Reached::of(&shared.library, s, shared.device).is_some();
        let here = ThisDevice {
            catalog: &shared.catalog,
            vault: &shared.vault,
            device: shared.device,
            vault_store: shared.here.vault_store,
            reaches: &reaches,
            now: &|| fridrive_catalog::Clock::now_ms(&crate::wake::Wall),
            peers: &shared.here.links,
            boot: &crate::wake::boot,
        };
        // So a Catalog restored from a backup cannot forget one: written
        // only when what the Catalog names changed.
        match forget::named(&here) {
            Ok(named) if self.noted.as_ref() != Some(&named) => match forget::note_seen(&here) {
                Ok(()) => self.noted = Some(named),
                Err(e) => eprintln!("fridrive-agent: cannot keep the Devices and Stores seen: {e}"),
            },
            Ok(_) => {}
            Err(e) => eprintln!("fridrive-agent: cannot keep the Devices and Stores seen: {e}"),
        }
        let showing = self.show_whole(&here);
        let mut let_go = let_go;
        // Let go again once the Catalog is whole, to go on its word.
        // Kept in the Vault until kept in the list.
        if let Ok(again) = forget::to_let_go_again(&here)
            && !again.is_empty()
            && shared.let_go(&again)
        {
            let ids: Vec<[u8; 16]> = again.iter().map(|v| v.0).collect();
            if let Err(e) = lock(&shared.vault).relisted(&ids) {
                eprintln!("fridrive-agent: cannot keep what the Vault let go again: {e}");
            }
            let_go = lock(&shared.let_go).clone();
        }
        // Held whole while another Device may count on one yet (#406).
        let listed: HashSet<VersionId> = let_go.iter().map(|id| VersionId(*id)).collect();
        let room = self.room();
        let over = (shared.here.links.heard_of())
            .and_then(|of| self.holding.over(&here, &shared.home, &of, &listed, room));
        let holding = match over {
            Ok(over) => {
                let_go.retain(|id| over.done.contains(&VersionId(*id)));
                let new = !listed.is_subset(&self.held);
                self.held = listed;
                self.hold_until = match self.hold_until.filter(|_| over.waiting && !new) {
                    None if !over.waiting => None,
                    None => Some((Instant::now() + shared.retry, shared.retry)),
                    Some((at, last)) if at <= Instant::now() => {
                        let wait = backoff(Some(last), shared.retry);
                        Some((Instant::now() + wait, wait))
                    }
                    still => still,
                };
                self.hold_until.map(|(at, _)| at)
            }
            Err(e) => {
                eprintln!("fridrive-agent: cannot tell which Versions let go may go: {e}");
                let_go.clear();
                Some(Instant::now() + shared.retry)
            }
        };
        let new =
            self.forget_wait.is_some() && let_go.iter().any(|v| !self.forget_tried.contains(v));
        let due = new || self.forget_at.is_none_or(|at| at <= Instant::now());
        if let_go.is_empty() || !due {
            return [self.forget_at, showing, holding]
                .into_iter()
                .flatten()
                .min()
                .map(|at| at.saturating_duration_since(Instant::now()));
        }
        let ids: HashSet<VersionId> = let_go.iter().map(|id| VersionId(*id)).collect();
        self.forget_tried = let_go;
        match forget::forget(&here, &ids) {
            Ok(None) => {}
            Ok(Some(forgotten)) => {
                self.forget_failed = None;
                let unread = (forgotten.forgot.unread_let_go.iter()).map(|id| VersionId(*id));
                self.holding.tried(&ids, unread);
                shared.forgotten(&forgotten.done.iter().map(|v| v.0).collect());
                let unread = !forgotten.forgot.unread.is_empty();
                let wait = match forgotten.forgot.waiting {
                    true => Some(shared.retry),
                    false => unread.then(|| backoff(self.forget_wait, shared.retry)),
                };
                self.forget_wait = wait.filter(|_| unread);
                self.forget_at = wait.map(|wait| Instant::now() + wait);
                if forgotten.forgot.freed > 0 {
                    eprintln!(
                        "fridrive-agent: the Vault gave back {} bytes of Versions this Device \
                         no longer holds",
                        forgotten.forgot.freed
                    );
                }
                say_damaged(&forgotten.forgot, &self.forget_said);
                self.forget_said = forgotten.forgot;
            }
            Err(e) => {
                // Said once: the same failure, as a Version that cannot be
                // read, comes back at every try.
                if self.forget_failed.as_ref() != Some(&e) {
                    eprintln!("fridrive-agent: cannot give back the Vault's space: {e}");
                }
                self.forget_failed = Some(e);
                self.forget_at = Some(Instant::now() + shared.retry);
            }
        }
        [self.forget_at, showing, holding]
            .into_iter()
            .flatten()
            .min()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// Tries to show the Catalog whole while pinned chunks of Versions let
    /// go, or pinned chunks no Version names, wait on it
    /// (`forget::show_whole`), and tells `fri status` why they wait. Once
    /// it is, and the old chunk wait has gone by, the chunks no Version
    /// names go (`forget::forget_leftovers`); the Versions let go are let
    /// go again by the caller. A try that stopped at a cheap check, or
    /// held off by a Device heard of, is made again after `retry`; one
    /// that read every Catalog Copy, or failed reading one, after `retry`,
    /// then twice as long after each, up to a day. While the wait goes by,
    /// every `WAIT_WAKE`, so each try counts at most that much of the
    /// clock's time as waited, or when it is over if sooner; never while
    /// it is set to never, until it is set again. Returns when to try
    /// again, if it is to be.
    fn show_whole(&mut self, here: &ThisDevice) -> Option<Instant> {
        let shared = self.shared.clone();
        let versions = forget::waiting_on_whole(here).unwrap_or(0);
        // Counted once a run: it reads every Version.
        if self.leftovers.is_none() {
            match forget::leftovers(here) {
                Ok(n) => self.leftovers = Some(n),
                Err(e) => {
                    eprintln!("fridrive-agent: cannot count the chunks no Version names: {e}")
                }
            }
        }
        let leftovers = self.leftovers.unwrap_or(0);
        if versions == 0 && leftovers == 0 {
            shared.health.set_pinned(None);
            self.show_at = None;
            return None;
        }
        let wait = lock(&shared.vault).old_chunk_wait().unwrap_or(None);
        if self.wait_was.replace(wait) != Some(wait) {
            self.show_at = None;
        }
        if self.show_at.is_some_and(|at| at > Instant::now()) {
            return self.show_at;
        }
        let copies = StoreCopies(&shared);
        let shown = tokio::runtime::Handle::current().block_on(forget::show_whole(here, &copies));
        let said = match &shown {
            Ok(forget::Shown::Whole) => {
                self.show_failed = None;
                self.show_wait = None;
                self.show_at = None;
                shared.health.set_pinned(None);
                if leftovers > 0 {
                    self.forget_leftovers(here);
                }
                return None;
            }
            Ok(forget::Shown::Waiting(Some(at))) => format!(
                "the Catalog was shown whole; they go {}, once the old chunk wait has gone by",
                shown_time(*at)
            ),
            Ok(forget::Shown::Waiting(None)) => {
                "the Catalog was shown whole, but the old chunk wait is set to never".to_owned()
            }
            Ok(forget::Shown::Not(not, _)) => {
                format!("the Catalog is not shown whole yet: {not}")
            }
            Err(e) => format!("the Catalog is not shown whole yet: a Store could not be read: {e}"),
        };
        // Said once, while it stays the same.
        if self.show_failed.as_ref() != Some(&said) {
            eprintln!(
                "fridrive-agent: the Vault keeps the space of {versions} Versions let go and \
                 {leftovers} chunks no Version names, as {said}"
            );
        }
        shared.health.set_pinned(Some(pinned(
            versions,
            self.leftovers,
            shown.as_ref().ok(),
            said.clone(),
        )));
        self.show_failed = Some(said);
        let read = match &shown {
            Ok(forget::Shown::Waiting(None)) => {
                self.show_wait = None;
                self.show_at = None;
                return None;
            }
            Ok(forget::Shown::Waiting(Some(at))) => {
                let left = Duration::from_millis(at.saturating_sub((here.now)()));
                self.show_wait = None;
                let wake = left.min(WAIT_WAKE).max(shared.retry.min(WAIT_WAKE));
                self.show_at = Some(Instant::now() + wake);
                return self.show_at;
            }
            Ok(forget::Shown::Not(_, read)) => *read,
            Ok(forget::Shown::Whole) => false,
            Err(_) => true,
        };
        let wait = match read {
            true => (self.show_wait).map_or(shared.retry, |w| (w * 2).min(SHOW_AT_MOST)),
            false => shared.retry,
        };
        self.show_wait = read.then_some(wait);
        self.show_at = Some(Instant::now() + wait);
        self.show_at
    }

    /// Gives back the space of the pinned chunks no Version names, once
    /// they go (ADR 0027); counted none after, for this run.
    fn forget_leftovers(&mut self, here: &ThisDevice) {
        match forget::forget_leftovers(here) {
            Ok(Some(forgot)) => {
                self.leftovers = Some(0);
                eprintln!(
                    "fridrive-agent: the Vault gave back {} bytes of chunks no Version names, \
                     as crashes and torn reads leave",
                    forgot.freed
                );
                say_damaged(&forgot, &fridrive_vault::Forgot::default());
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("fridrive-agent: cannot give back the chunks no Version names: {e}")
            }
        }
    }

    /// Closes the Vault's pack being filled when `m`'s Version needs it and
    /// its time has come. Returns how much longer it stays open, if it does.
    fn closed(&mut self, m: &Move) -> Result<Option<Duration>, String> {
        let versions = (self.shared.catalog.read(Versions(m.file))).map_err(|e| e.to_string())?;
        let version = vault_version(&versions, m.version)?;
        let mut vault = lock(&self.shared.vault);
        let packs = vault.packs(&version).map_err(|e| e.to_string())?;
        if let Some(filling) = vault.filling().filter(|n| packs.contains(n)) {
            let closes = match self.waiting {
                Some((n, closes)) if n == filling => closes,
                _ => self.waiting.insert((filling, next_close(self.pack_wait))).1,
            };
            let left = closes.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                return Ok(Some(left));
            }
            vault.close().map_err(|e| e.to_string())?;
            self.waiting = None;
        }
        Ok(None)
    }

    /// Asks each disk this Device reaches whether it could take a pack:
    /// one that could not is failing; one that can again after that is due
    /// to be checked now. Returns whether the Mover has to plan again: a
    /// Store is newly left out, or due to be checked, or the takeover changed.
    fn reach(&mut self) -> bool {
        self.reached_at = Some(Instant::now());
        let stores = match self.shared.catalog.read(Stores) {
            Ok(stores) => stores,
            Err(e) => {
                eprintln!("fridrive-agent: cannot reach the Stores: {e}");
                return false;
            }
        };
        lock(&self.shared.state)
            .unusable
            .retain(|id| stores.iter().any(|s| s.store == *id));
        let mut changed = false;
        for record in &stores {
            let Some(store) = Reached::of(&self.shared.library, record, self.shared.device) else {
                continue;
            };
            let Some(usable) = store.usable() else {
                continue;
            };
            match usable {
                Ok(()) => {
                    // There, so no warning that it is to be retired stands,
                    // even before a worker uses it.
                    self.shared.health.store_seen(record.store);
                    let mut state = lock(&self.shared.state);
                    if state.unusable.remove(&record.store) {
                        state.check_now.insert(record.store);
                        drop(state);
                        // Back, not a Store that lists but takes no puts:
                        // tried at once, whatever it waited for before.
                        self.shared.health.put_forgotten(record.store);
                        self.shared.retries.worked(record.store);
                        self.trying.failed.remove(&record.store);
                        self.disk_back = true;
                        changed = true;
                    }
                }
                Err(e) => {
                    let mut state = lock(&self.shared.state);
                    state.unusable.insert(record.store);
                    changed |= self.shared.retries.left(record.store).is_none();
                    drop(state);
                    self.shared.fails(record.store, &e);
                    // Full or taking no writes, it is there all the same.
                    if store.reach().is_ok() {
                        self.shared.health.store_seen(record.store);
                    }
                }
            }
        }
        let ids: Vec<StoreId> = stores.iter().map(|s| s.store).collect();
        self.shared.health.keep_stores(&ids);
        // A pack found damaged by a read, as `fri get` or another Device's
        // download makes, is mended without waiting for a change. Nor is a
        // takeover that ended, or that a Device approved, a change of the
        // Catalog, and it may let Copies go (#406).
        changed
            | self.record_media(&stores)
            | self.retire_unseen(&stores)
            | self.lose_doubted()
            | self.mend_due()
            | (self.takeover != crate::takeover::read(&self.shared.home))
            | self.heard_of_others()
    }

    /// Whether a Device whose kept Copies no release counts on was heard of
    /// again since the last plan, or one was not for long (`HeardOf`), which
    /// need not come with a change of the Catalog.
    fn heard_of_others(&self) -> bool {
        let shared = &self.shared;
        let (Ok(heard_of), Ok(heard)) =
            (shared.here.links.heard_of(), shared.catalog.read(LastHeard))
        else {
            return false;
        };
        self.silent != heard_of.silent(shared.device, &heard)
    }

    /// The room a worker's Version lacks to pass through this Vault now, if
    /// one asked for it since the last look: asked once each time it fails.
    /// None while other Versions pass through, whose room comes back.
    fn room(&self) -> Option<Room> {
        let shared = &self.shared;
        let reserved = lock(&shared.reserved);
        let RoomWanted {
            version,
            store,
            size,
            waited,
        } = lock(&shared.room_wanted).take()?;
        if !waited && shared.comes_back(*reserved) {
            return None;
        }
        let short = room_for(&shared.here, size, *reserved).err()?;
        Some(Room {
            version,
            store,
            short: short.short,
        })
        .filter(|room| room.short > 0)
    }

    /// The Vault's damaged packs; whether anything but a pack left
    /// unmended, whose last try did not fail, waits; whether a pack is among
    /// it that the last try did not look at; and when the packs left
    /// unmended are read again, if there are any (now, if never yet this
    /// run).
    fn mend_pending(&self, now: Instant) -> Option<Pending> {
        let vault = lock(&self.shared.vault);
        let damaged = vault.damaged().ok()?;
        let again = vault.whole_again().ok()?;
        drop(vault);
        let waiting =
            || (damaged.iter()).filter(|d| !d.unmended || self.mend_again.contains(&d.pack));
        let pending =
            waiting().next().is_some() || !again.relist.is_empty() || !again.lost.is_empty();
        let new = waiting().any(|d| !self.mend_tried.contains(&d.pack));
        let recheck = (damaged.iter().any(|d| d.unmended)).then(|| self.recheck_at.unwrap_or(now));
        Some(Pending {
            damaged,
            pending,
            new,
            recheck,
        })
    }

    /// Whether the Vault's damaged packs are to be looked at now.
    fn mend_due(&self) -> bool {
        let now = Instant::now();
        (self.mend_pending(now)).is_some_and(|p| {
            self.mend_when(&p, now) == Schedule::Now || {
                let (left_out, _) = self.shared.left_out();
                (self.asks.due(&p.damaged).iter()).any(|id| !left_out.contains(id))
            }
        })
    }

    /// Lists each Proton Store due for it, off this thread, for the packs of
    /// `damaged` left unmended (#214): one listing tells of them all. Takes
    /// the listings that came, and returns the packs to ask for again: those
    /// a Store lists at the length the Vault gave them out with, but for one
    /// it gave damaged a short time ago (`Asks`).
    fn ask_again(
        &mut self,
        damaged: &[fridrive_vault::Damaged],
        stores: &[StoreRecord],
    ) -> Vec<u32> {
        let shared = self.shared.clone();
        let unmended: Vec<u32> = (damaged.iter())
            .filter(|d| d.unmended && d.given.is_some())
            .map(|d| d.pack)
            .collect();
        if damaged.is_empty() && self.asks.kept.damaged.is_empty() {
            self.lists.clear();
            if !self.asks.kept.list_at.is_empty() {
                self.asks.keep(damaged, &[], false);
            }
            return Vec::new();
        }
        let protons: HashMap<StoreId, ProtonDrive> = (stores.iter())
            .filter_map(|s| match Reached::of(&shared.library, s, shared.device)? {
                Reached::Proton(proton) => Some((s.store, proton)),
                Reached::Disk(_) => None,
            })
            .collect();
        let ids: Vec<StoreId> = protons.keys().copied().collect();
        self.asks.keep(damaged, &ids, !unmended.is_empty());
        let mut look = Vec::new();
        let (asks, again) = (&mut self.asks, &mut self.trying.again);
        self.lists.retain(|&id, answer| {
            if unmended.is_empty() || !protons.contains_key(&id) {
                return false;
            }
            match answer.try_recv() {
                // Closed as the Agent stops, which is no answer either.
                Err(_) => return true,
                Ok(Ok(listed)) => {
                    let vault = lock(&shared.vault);
                    let before = look.len();
                    for &n in &unmended {
                        let name = vault.pack_name(n);
                        let there = listed.iter().any(|l| {
                            l.name.as_str() == name
                                && vault.pack_len(n).is_ok_and(|len| len == l.len)
                        });
                        if there && !asks.gave_damaged(id, n) {
                            again.insert((id, n));
                            look.push(n);
                        }
                    }
                    if look.len() == before {
                        asks.answered(id);
                    }
                }
                Ok(Err(e)) => {
                    eprintln!(
                        "fridrive-agent: cannot list Store {id} for packs damaged in the Vault: \
                         {e}"
                    );
                    asks.failed(id);
                }
            }
            false
        });
        let (left_out, _) = shared.left_out();
        for id in self.asks.due(damaged) {
            if left_out.contains(&id) || self.lists.contains_key(&id) {
                continue;
            }
            let Some(proton) = protons.get(&id) else {
                continue;
            };
            // Kept before it is asked, so an Agent started often does not
            // ask at each start.
            self.asks.list_in(id, self.asks.every_ms);
            let answer = ask_off_thread(shared.clone(), proton, |store| {
                store.list().map_err(|e| e.to_string())
            });
            self.lists.insert(id, answer);
        }
        look
    }

    /// When to look at the Vault's damaged packs, given what waits on them.
    /// While a Proton Store is being asked, the try goes on once it
    /// answers, and only a pack newly found damaged, a disk usable again, or
    /// packs left unmended due to be read again, start a look before; the
    /// first two whatever the wait. A try only for packs left unmended
    /// (`ask_again`) holds up no other.
    fn mend_when(&self, p: &Pending, now: Instant) -> Schedule {
        let going_on = self.trying.full && !self.trying.gets.is_empty();
        let new = p.new || self.disk_back;
        let pending = p.pending && (new || !going_on);
        mend_schedule(self.mend_at, p.recheck, now, pending, new)
    }

    /// Mends each pack of the Vault found damaged (#201, ADR 0029) from a
    /// Store holding it whole: one with the hash the pack was first given
    /// out with (`Vault::given_hash`), which every Store it was put in was
    /// given, so the Versions in it read whole again and it is given out
    /// again. Disks are asked first; Stores left out for failing are not
    /// asked, nor a Store again in the same try once it failed to answer.
    /// A Proton Store is asked off this thread (`Get`), one pack at a time;
    /// the try lasts until each has answered, and each answer has its pack
    /// looked at again from the start, so what changed meanwhile is seen.
    ///
    /// Each pack is read again first: one that reads whole after all, as
    /// after a read that failed for a moment or a crash between
    /// `Vault::mend`'s rename and its record, is found damaged no more.
    /// Until a pack is mended, the Copies here of the Versions that do not
    /// read whole from it are recorded lost, so they count no more and the
    /// Planner copies them again from their other Copies, and `fri status`
    /// shows an Alert. Once every Store answered and none holds it whole,
    /// or at once for a pack never given out, or one whose own bytes still
    /// have its first hash, as its damage came before that (#202), it is
    /// left unmended: then it is only read again, and asked of the disks
    /// again, at the first try of each run and every `recheck_every`, so
    /// damage a passing failure seemed to show is undone, and Proton Drive
    /// is asked again once it lists it (`ask_again`). A try that must wait is made again after `RETRY`,
    /// then twice as long each time, up to an hour; a pack newly found
    /// damaged is looked at at once.
    ///
    /// Once a pack is whole again, the Versions let go that only it kept
    /// are let go again, and the Copies recorded lost for it of the
    /// Versions that read whole are recorded again. Returns when to look
    /// again, if before the next change.
    fn mend(&mut self, stores: &[StoreRecord]) -> Option<Duration> {
        let shared = self.shared.clone();
        let now = Instant::now();
        let Some(waiting) = self.mend_pending(now) else {
            eprintln!("fridrive-agent: cannot read the Vault's damaged packs");
            return Some(self.mend_later());
        };
        let when = self.mend_when(&waiting, now);
        self.disk_back = false;
        let Pending {
            damaged,
            pending,
            recheck,
            ..
        } = waiting;
        self.say_damaged_vault(&damaged);
        if !pending {
            self.mend_at = None;
            self.mend_wait = None;
        }
        self.mend_tried
            .retain(|n| damaged.iter().any(|d| d.pack == *n));
        let (mut look, whole) = self.trying.answers(&damaged, &mut self.asks);
        for n in self.ask_again(&damaged, stores) {
            // Once, though two Stores list it.
            if !look.contains(&n) {
                look.push_back(n);
            }
        }
        match when {
            Schedule::Now => {
                let recheck_due = recheck.is_some_and(|at| at <= now);
                if recheck_due {
                    self.recheck_at = Some(now + self.recheck_every);
                }
                look = (damaged.iter())
                    .filter(|d| {
                        !d.unmended
                            || recheck_due
                            || self.mend_again.contains(&d.pack)
                            || look.contains(&d.pack)
                    })
                    .map(|d| d.pack)
                    .collect();
                self.mend_at = None;
                self.trying.full = true;
            }
            // Only the packs a Proton Store answered about.
            _ if !look.is_empty() => {}
            Schedule::Idle => return None,
            Schedule::Later(wait) => return Some(wait),
        }
        self.mend_tried.extend(&look);
        let (left_out, _) = shared.left_out();
        let mut reached: Vec<(StoreId, Reached)> = (stores.iter())
            .filter(|s| !left_out.contains(&s.store))
            .filter_map(|s| Some((s.store, Reached::of(&shared.library, s, shared.device)?)))
            .collect();
        // A disk answers in a moment; Proton Drive may take long.
        reached.sort_by_key(|(_, store)| matches!(store, Reached::Proton(_)));
        // One left out since it listed a pack cannot be asked for it now.
        let gone: HashSet<StoreId> = (self.trying.again.iter().map(|(id, _)| *id))
            .filter(|id| !reached.iter().any(|(store, _)| store == id))
            .collect();
        self.trying.again.retain(|(id, _)| !gone.contains(id));
        gone.into_iter().for_each(|id| self.asks.failed(id));
        let all = (stores.iter())
            .filter(|s| Reached::of(&shared.library, s, shared.device).is_some())
            .count();
        let mut asking = Asking {
            reached,
            all,
            whole,
        };
        let mut held = None;
        let mut back = Vec::new();
        let (mut progress, mut waits) = (false, false);
        // Then the packs waiting for a Proton Store asked for nothing now.
        while let Some((n, queued)) = (look.pop_front().map(|n| (n, None)))
            .or_else(|| self.trying.next_free().map(|(n, id)| (n, Some(id))))
        {
            self.trying.queue.remove(&n);
            let Some(d) = damaged.iter().find(|d| d.pack == n) else {
                continue;
            };
            // Looked at in this try already: only its download is left to
            // start.
            if queued.is_some_and(|id| self.ask_queued(d, id, &asking)) {
                continue;
            }
            let looked = self.mend_one(d, &mut asking, &mut held, &mut back);
            if matches!(looked, Ok(Mend::Wait) | Err(_)) {
                self.not_asked(n);
            }
            match looked {
                Ok(done @ (Mend::Done | Mend::Unchanged)) => {
                    self.mend_again.remove(&n);
                    progress |= matches!(done, Mend::Done);
                }
                Ok(Mend::Asked) => {}
                Ok(Mend::Wait) => waits = true,
                Err(e) => {
                    eprintln!("fridrive-agent: cannot mend pack {n} in the Vault: {e}");
                    self.mend_again.insert(n);
                    waits = true;
                }
            }
        }
        // The Alert ends before the Copies count again, never after.
        let damaged = lock(&shared.vault).damaged();
        if let Ok(damaged) = damaged {
            self.say_damaged_vault(&damaged);
        }
        // Last, so what waited on a pack mended just now is done though the
        // try goes on.
        for (recorded, wait) in [self.whole_again(), self.record_again(&back)] {
            progress |= recorded;
            waits |= wait;
        }
        self.trying.waits |= waits;
        let later = match self.trying.gets.is_empty() {
            false => None,
            true => {
                let tried = std::mem::take(&mut self.trying);
                match tried.full {
                    // The wait of the others goes on as it was.
                    false if self.mend_at.is_some() || !tried.waits => {
                        (self.mend_at).map(|at| at.saturating_duration_since(Instant::now()))
                    }
                    _ if tried.waits => Some(self.mend_later()),
                    _ => {
                        self.mend_wait = None;
                        None
                    }
                }
            }
        };
        // What was mended, or recorded lost, shows at once.
        [
            progress.then_some(Duration::ZERO),
            later,
            self.recheck_wait(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Records lost the Copy here of each Version a use of failed
    /// (`Vault::doubt`) that does not read whole from a pack found damaged
    /// before (#210), as one recorded after the last try to mend that pack,
    /// or damaged since: else it would count until the next try, up to an
    /// hour. Judged by reading it again, so a use that failed for a passing
    /// reason costs nothing; one that cannot be told now is read again at
    /// the next look. Returns whether any was recorded.
    fn lose_doubted(&mut self) -> bool {
        let doubted = lock(&self.shared.vault).take_doubted();
        if doubted.is_empty() {
            return false;
        }
        let (recorded, told) = self.judge_doubted(&doubted).unwrap_or_else(|e| {
            eprintln!("fridrive-agent: cannot tell which Versions the Vault holds whole: {e}");
            (false, false)
        });
        if !told {
            let vault = lock(&self.shared.vault);
            doubted.iter().for_each(|id| doubt(&vault, VersionId(*id)));
        }
        recorded
    }

    /// `lose_doubted` for `doubted`: whether any Copy was recorded lost, and
    /// whether each was told. None is while a pack newly found damaged waits
    /// for `mend`, so a Copy a Store mends at once is not recorded lost.
    /// When a loss cannot be recorded, `mend` tries its pack again at once:
    /// kept with the pack in the Vault, it is doubted no more.
    fn judge_doubted(&mut self, doubted: &[[u8; 16]]) -> Result<(bool, bool), String> {
        let shared = self.shared.clone();
        let damaged = (lock(&shared.vault).damaged()).map_err(|e| e.to_string())?;
        if (damaged.iter()).any(|d| !d.unmended && !self.mend_tried.contains(&d.pack)) {
            return Ok((false, false));
        }
        let mut told = true;
        let mut lost: Vec<(u32, VersionId)> = Vec::new();
        let mut suspects = Vec::new();
        for &id in doubted {
            let version = VersionId(id);
            let recorded = (shared.catalog.read(VersionById(version)))
                .map_err(|e| e.to_string())?
                .and_then(|r| serde_json::from_slice::<fridrive_vault::Version>(&r.content).ok());
            let Some(content) = recorded else { continue };
            for d in damaged.iter().filter(|d| !d.lost.contains(&id)) {
                // The Vault is let go between packs, so saves go on.
                let vault = lock(&shared.vault);
                let Ok(checking) = vault.checking(&content) else {
                    break;
                };
                match vault.reads_whole_in(d.pack, &checking) {
                    Ok(true) => {}
                    Ok(false) => lost.push((d.pack, version)),
                    Err(_) => told = false,
                }
            }
            suspects.push((version, content));
        }
        if lost.is_empty() {
            return Ok((false, told));
        }
        let counted = shared.catalog.read(HeldIn {
            store: shared.here.vault_store,
            versions: lost.iter().map(|(_, v)| *v).collect(),
        });
        let counted = counted.map_err(|e| e.to_string())?;
        suspects.retain(|(v, _)| counted.contains(v));
        let mut recorded = false;
        for (n, version) in lost {
            if counted.contains(&version) {
                recorded |= (self.record_lost(n, &[version], &mut suspects)).inspect_err(|_| {
                    self.mend_again.insert(n);
                    self.mend_tried.remove(&n);
                })?;
            }
        }
        Ok((recorded, told))
    }

    /// How long until the packs left unmended are read again, if any are.
    /// A pack left unmended in this try is read again after a full wait.
    fn recheck_wait(&mut self) -> Option<Duration> {
        let unmended = (lock(&self.shared.vault).damaged())
            .is_ok_and(|damaged| damaged.iter().any(|d| d.unmended));
        if !unmended {
            return None;
        }
        let every = self.recheck_every;
        let at = *self
            .recheck_at
            .get_or_insert_with(|| Instant::now() + every);
        Some(at.saturating_duration_since(Instant::now()))
    }

    /// Puts the next try to mend off: `RETRY`, then twice as long after
    /// each try that must wait again, up to an hour.
    fn mend_later(&mut self) -> Duration {
        let wait = backoff(self.mend_wait, self.shared.retry);
        self.mend_wait = Some(wait);
        self.mend_at = Some(Instant::now() + wait);
        wait
    }

    /// Tells `Health` of the Vault's damaged packs that cost Copies here,
    /// for the Alert.
    fn say_damaged_vault(&self, damaged: &[fridrive_vault::Damaged]) {
        let costly: Vec<&fridrive_vault::Damaged> =
            damaged.iter().filter(|d| !d.lost.is_empty()).collect();
        let lost: HashSet<[u8; 16]> = costly.iter().flat_map(|d| d.lost.iter().copied()).collect();
        self.shared
            .health
            .set_vault_damaged((!costly.is_empty()).then(|| crate::health::VaultDamaged {
                since_ms: costly.iter().map(|d| d.since_ms).min().unwrap_or(0),
                packs: costly.len() as u64,
                lost: lost.len() as u64,
                unmended: costly.iter().all(|d| d.unmended),
            }));
    }

    /// Does what waited on packs whole again (`Vault::whole_again`): lets
    /// go again the Versions let go that only they kept, and records again
    /// the Copies recorded lost for them of the Versions that read whole
    /// here now, as `held_again` does. A Version that does not read whole
    /// yet, as another of its packs is damaged too, is kept with that pack
    /// instead; one whose pack cannot be told now stays as it is. Returns
    /// whether anything was done, and whether anything must wait.
    fn whole_again(&mut self) -> (bool, bool) {
        let shared = self.shared.clone();
        let again = match lock(&shared.vault).whole_again() {
            Ok(again) => again,
            Err(e) => {
                eprintln!("fridrive-agent: cannot read what waited on the Vault's packs: {e}");
                return (false, true);
            }
        };
        let (mut progress, mut waits) = (false, false);
        if !again.relist.is_empty() {
            let ids: Vec<VersionId> = again.relist.iter().copied().map(VersionId).collect();
            // Kept in the Vault until kept in the list.
            let relisted = shared.let_go(&ids)
                && (lock(&shared.vault).relisted(&again.relist))
                    .inspect_err(|e| {
                        eprintln!("fridrive-agent: cannot keep what the Vault let go again: {e}")
                    })
                    .is_ok();
            match relisted {
                true => {
                    progress = true;
                    self.forget_at = None;
                }
                false => waits = true,
            }
        }
        let (recorded, wait) = self.record_again(&again.lost);
        (progress | recorded, waits | wait)
    }

    /// Records again the Copies of `lost`, each kept with a pack it now
    /// reads whole from, or that is no longer found damaged, as
    /// `whole_again` says. Returns as it does.
    fn record_again(&self, lost: &[([u8; 16], u32)]) -> (bool, bool) {
        if lost.is_empty() {
            return (false, false);
        }
        let shared = self.shared.clone();
        let (mut progress, mut waits) = (false, false);
        let vault_store = shared.here.vault_store;
        let jobs = match shared.catalog.read(Jobs) {
            Ok(jobs) => jobs,
            Err(e) => {
                eprintln!("fridrive-agent: cannot read the Jobs: {e}");
                return (progress, true);
            }
        };
        let mut facts = Vec::new();
        let mut done = Vec::new();
        let mut back = 0;
        for &(id, pack) in lost {
            let version = VersionId(id);
            let recorded = match shared.catalog.read(VersionById(version)) {
                Ok(Some(recorded)) => recorded,
                // The Catalog no longer has it: nothing to record again.
                Ok(None) => {
                    done.push((id, pack));
                    continue;
                }
                Err(e) => {
                    eprintln!("fridrive-agent: cannot read Version {version}: {e}");
                    waits = true;
                    continue;
                }
            };
            let Some(whole) = shared.whole(version) else {
                // Read just now, a pack of it found damaged is kept found
                // damaged: the loss is kept with that pack instead.
                match self.lost_elsewhere(id, pack, &recorded.content) {
                    Ok(true) => done.push((id, pack)),
                    Ok(false) => waits = true,
                    Err(e) => {
                        eprintln!(
                            "fridrive-agent: cannot tell where Version {version} is damaged: {e}"
                        );
                        waits = true;
                    }
                }
                continue;
            };
            if let Err(e) = lock(&shared.vault).held_again(id, &whole) {
                eprintln!("fridrive-agent: cannot record Version {version} held again: {e}");
                waits = true;
                continue;
            }
            facts.extend(
                (jobs.iter())
                    .filter(|j| {
                        j.kind
                            == JobKind::Copy {
                                version,
                                store: vault_store,
                            }
                    })
                    .map(|j| Fact::JobEnded { job: j.job }),
            );
            facts.push(Fact::CopyAdded {
                version,
                store: vault_store,
            });
            done.push((id, pack));
            back += 1;
        }
        if !facts.is_empty() {
            let recorded = tokio::runtime::Handle::current()
                .block_on(shared.catalog.record(Origin::Automatic, facts));
            if let Err(e) = recorded {
                eprintln!("fridrive-agent: cannot record this Vault's Copies again: {e}");
                return (progress, true);
            }
            eprintln!(
                "fridrive-agent: the Copies here of {back} Versions recorded lost from a damaged \
                 pack in the Vault read whole again, and are recorded again"
            );
        }
        if !done.is_empty() {
            match lock(&shared.vault).found_again(&done) {
                Ok(()) => progress = true,
                Err(e) => {
                    eprintln!("fridrive-agent: cannot keep what the Vault recorded again: {e}");
                    waits = true;
                }
            }
        }
        (progress, waits)
    }

    /// Keeps Version `id`, recorded lost for pack `was`, whole again, with
    /// every other pack found damaged it does not read whole from instead.
    /// Whether one was found.
    fn lost_elsewhere(&self, id: [u8; 16], was: u32, content: &[u8]) -> Result<bool, String> {
        let version: fridrive_vault::Version =
            serde_json::from_slice(content).map_err(|e| e.to_string())?;
        let mut vault = lock(&self.shared.vault);
        let checking = vault.checking(&version).map_err(|e| e.to_string())?;
        let mut found = false;
        for d in vault.damaged().map_err(|e| e.to_string())? {
            if d.pack != was
                && !vault
                    .reads_whole_in(d.pack, &checking)
                    .map_err(|e| e.to_string())?
            {
                vault.lost_for(d.pack, &[id]).map_err(|e| e.to_string())?;
                found = true;
            }
        }
        Ok(found)
    }

    /// Pack `n` could not be mended now: each Proton Store that listed it
    /// again, and is neither being asked for it nor answered without it, is
    /// listed again sooner than in a day (`Asks::failed`).
    fn not_asked(&mut self, n: u32) {
        let t = &mut self.trying;
        if t.queue.contains_key(&n) || t.gets.values().any(|get| get.pack == n) {
            return;
        }
        let (asks, without) = (&mut self.asks, &t.without);
        t.again.retain(|&(id, pack)| {
            if pack == n && !without.contains(&(id, n)) {
                asks.failed(id);
            }
            pack != n
        });
    }

    /// Damaged pack `d`, first given out with the hash `given`, as Stores
    /// are asked for it.
    fn wanted(&self, d: &fridrive_vault::Damaged, given: [u8; 32]) -> Result<Wanted, String> {
        let vault = lock(&self.shared.vault);
        Ok(Wanted {
            name: PackName::new(vault.pack_name(d.pack).as_str()).map_err(|e| e.to_string())?,
            len: vault.pack_len(d.pack).map_err(|e| e.to_string())?,
            given,
        })
    }

    /// Asks Proton Store `id` for `d`, which waited for it. Whether it did:
    /// not when the Store can be asked no more, so `d` is to be looked at
    /// again.
    fn ask_queued(&mut self, d: &fridrive_vault::Damaged, id: StoreId, asking: &Asking) -> bool {
        let store = asking.reached.iter().find(|(store, _)| *store == id);
        let (Some((_, Reached::Proton(proton))), Some(given)) = (store, d.given) else {
            return false;
        };
        if self.trying.failed.contains(&id) {
            return false;
        }
        let Ok(wanted) = self.wanted(d, given) else {
            return false;
        };
        let shared = self.shared.clone();
        self.trying.ask(&shared, (id, proton), d.pack, &wanted);
        true
    }

    /// Mends damaged pack `d` from the first Store of `asking` holding it
    /// whole, or finds it reads whole after all; otherwise records lost the
    /// Copies here of the Versions that do not read whole from it, and,
    /// once nothing can hold it whole, or every Store answered without it,
    /// keeps that it is not mended. A pack left unmended is read again,
    /// and asked of the disks again. `Asked` while a Proton Store is asked:
    /// what it costs is recorded lost meanwhile. `Wait` when it must be
    /// tried again: a Store, a read or the write of the mended pack could
    /// not be made. Adds to `back` each Version kept lost for a pack still
    /// damaged that reads whole from it again, as after a read that failed
    /// for a moment, or once its chunks there were stored afresh: its Copy
    /// is recorded again.
    fn mend_one(
        &mut self,
        d: &fridrive_vault::Damaged,
        asking: &mut Asking,
        held: &mut Option<Vec<(VersionId, fridrive_vault::Version)>>,
        back: &mut Vec<([u8; 16], u32)>,
    ) -> Result<Mend, String> {
        let shared = self.shared.clone();
        let n = d.pack;
        let own_given = match d.given {
            Some(_) => match lock(&shared.vault).reads_as_given(n) {
                Ok(own) => Some(own),
                Err(e) => {
                    eprintln!(
                        "fridrive-agent: cannot read pack {n} in the Vault; trying again: {e}"
                    );
                    return Ok(Mend::Wait);
                }
            },
            None => None,
        };
        // Never given out, or damaged before it first was (#202): no copy
        // anywhere can be told whole, or every Store holds the same bytes.
        // Read again, it may read whole after all.
        if own_given != Some(false) {
            let Some(Told { lost, again }) = self.not_whole_in(n, &d.lost, held)? else {
                return Ok(Mend::Wait);
            };
            if lost.is_empty()
                && lock(&shared.vault)
                    .whole_now(n)
                    .map_err(|e| e.to_string())?
            {
                eprintln!(
                    "fridrive-agent: pack {n} in the Vault, found damaged, reads whole after all"
                );
                return Ok(Mend::Done);
            }
            back.extend(again.iter().map(|v| (v.0, n)));
            let recorded = self.record_lost(n, &lost, held.as_mut().expect("read above"))?;
            if d.unmended {
                return Ok(if recorded {
                    Mend::Done
                } else {
                    Mend::Unchanged
                });
            }
            (lock(&shared.vault).unmended(n)).map_err(|e| e.to_string())?;
            if lost.is_empty() {
                eprintln!(
                    "fridrive-agent: pack {n} in the Vault is cut short or gone, but every \
                     Version kept here reads whole without what it lacks; it stays found \
                     damaged, so nothing saved from now on needs that"
                );
                return Ok(Mend::Done);
            }
            eprintln!(
                "fridrive-agent: pack {n} in the Vault was damaged before it was first given out, \
                 or never was, so nothing holds it whole; the Copies here of the {} Versions that \
                 no longer read whole from it are recorded lost, so they are copied again from \
                 their other Copies",
                lost.len()
            );
            return Ok(Mend::Done);
        }
        let wanted = self.wanted(d, d.given.expect("given out"))?;
        let mut answered = asking.reached.len() == asking.all;
        let mut asked = false;
        let mut whole = asking.whole.remove(&n);
        for (id, store) in &asking.reached {
            if whole.is_some() || asked {
                break;
            }
            if self.trying.failed.contains(id) {
                answered = false;
                continue;
            }
            match store {
                Reached::Disk(disk) => match whole_copy(disk, &wanted) {
                    Ok(Found::Whole(bytes)) => whole = Some((*id, bytes)),
                    Ok(Found::Damaged | Found::Short | Found::Nothing) => {}
                    Err(e) => {
                        say_not_answered(*id, n, &e);
                        self.trying.failed.insert(*id);
                        answered = false;
                    }
                },
                // Left unmended once every Store answered without it, it is
                // asked of the disks again when read again, as one may have
                // answered while its folder was not there; of Proton Drive
                // only when it lists the pack again (`ask_again`).
                Reached::Proton(_) if d.unmended && !self.trying.again.contains(&(*id, n)) => {}
                Reached::Proton(_) if self.trying.without.contains(&(*id, n)) => {}
                // Asked not long ago, it gave a damaged copy.
                Reached::Proton(_) if self.asks.gave_damaged(*id, n) => {}
                Reached::Proton(proton) => {
                    self.trying.ask(&shared, (*id, proton), n, &wanted);
                    asked = true;
                }
            }
        }
        if let Some((id, bytes)) = whole {
            match lock(&shared.vault).mend(n, &bytes) {
                Ok(()) => {
                    eprintln!(
                        "fridrive-agent: pack {n} in the Vault was damaged; it is mended from \
                         Store {id}"
                    );
                    self.asks.answered(id);
                    return Ok(Mend::Done);
                }
                Err(e) => {
                    // Not mended, as on a full disk: what it costs is
                    // recorded meanwhile, and it is tried again.
                    eprintln!("fridrive-agent: cannot write pack {n} back into the Vault: {e}");
                    answered = false;
                }
            }
        }
        // Not mended now: what it costs is recorded at once, and recorded
        // again once it is mended.
        let Some(Told { lost, again }) = self.not_whole_in(n, &d.lost, held)? else {
            return Ok(Mend::Wait);
        };
        back.extend(again.iter().map(|v| (v.0, n)));
        let new = lost.iter().filter(|v| !d.lost.contains(&v.0)).count();
        let recorded = self.record_lost(n, &lost, held.as_mut().expect("read above"))?;
        if new > 0 {
            eprintln!(
                "fridrive-agent: pack {n} in the Vault is damaged and not mended yet; the Copies \
                 here of the {new} Versions that no longer read whole from it are recorded lost \
                 until it is"
            );
        }
        if asked {
            return Ok(Mend::Asked);
        }
        if !answered {
            return Ok(Mend::Wait);
        }
        if d.unmended {
            return Ok(if recorded {
                Mend::Done
            } else {
                Mend::Unchanged
            });
        }
        (lock(&shared.vault).unmended(n)).map_err(|e| e.to_string())?;
        eprintln!("fridrive-agent: pack {n} in the Vault is damaged and no Store holds it whole");
        Ok(Mend::Done)
    }

    /// Of the Versions whose Copies this Vault holds, as the Catalog
    /// records them, read once a try into `held`, and of `also`, those that
    /// do not read whole from damaged pack `n`: a chunk of theirs there
    /// does not decrypt; and those of `also` that do. One whose content in
    /// the Catalog cannot be read is in neither: nothing tells whether it
    /// needs the pack (ADR 0029). `None` when a read failed for a passing
    /// reason, so nothing can be told now.
    fn not_whole_in(
        &self,
        n: u32,
        also: &[[u8; 16]],
        held: &mut Option<Vec<(VersionId, fridrive_vault::Version)>>,
    ) -> Result<Option<Told>, String> {
        let shared = &self.shared;
        if held.is_none() {
            *held = Some(held_in_vault(&shared.catalog, shared.here.vault_store)?);
        }
        let held = held.as_ref().expect("read above");
        let mut extra: Vec<(VersionId, fridrive_vault::Version)> = Vec::new();
        for id in also {
            let version = VersionId(*id);
            if held.iter().any(|(v, _)| *v == version) {
                continue;
            }
            let recorded = shared
                .catalog
                .read(VersionById(version))
                .map_err(|e| e.to_string())?;
            if let Some(content) = recorded.and_then(|r| serde_json::from_slice(&r.content).ok()) {
                extra.push((version, content));
            }
        }
        let (mut lost, mut again) = (Vec::new(), Vec::new());
        for (version, content) in held.iter().chain(&extra) {
            // The Vault is let go between Versions, so saves go on.
            let vault = lock(&shared.vault);
            let Ok(checking) = vault.checking(content) else {
                continue;
            };
            match vault.reads_whole_in(n, &checking) {
                Ok(true) if also.contains(&version.0) => again.push(*version),
                Ok(true) => {}
                Ok(false) => lost.push(*version),
                Err(e) => {
                    eprintln!(
                        "fridrive-agent: cannot read pack {n} in the Vault to tell what it holds \
                         whole; trying again: {e}"
                    );
                    return Ok(None);
                }
            }
        }
        Ok(Some(Told { lost, again }))
    }

    /// Keeps `lost` in the Vault with damaged pack `n`, so they are
    /// recorded again once it reads whole, then records lost the Copies of
    /// those the Catalog still records in this Vault, as `held` says, and
    /// takes them out of it. Each one, every time: a record that failed, or
    /// a crash after the Vault kept them, is so made at the next try.
    /// Returns whether any was recorded.
    fn record_lost(
        &self,
        n: u32,
        lost: &[VersionId],
        held: &mut Vec<(VersionId, fridrive_vault::Version)>,
    ) -> Result<bool, String> {
        let shared = &self.shared;
        let ids: Vec<[u8; 16]> = lost.iter().map(|v| v.0).collect();
        (lock(&shared.vault).lost_for(n, &ids)).map_err(|e| e.to_string())?;
        let counted: Vec<VersionId> = (lost.iter())
            .filter(|v| held.iter().any(|(h, _)| h == *v))
            .copied()
            .collect();
        if counted.is_empty() {
            return Ok(false);
        }
        // A failed write here, for tests (debug builds only), while the
        // file named exists: the Vault keeps them, the Catalog does not
        // hear of them.
        #[cfg(debug_assertions)]
        if std::env::var_os("FRIDRIVE_TEST_LOSS_UNRECORDED").is_some_and(|f| Path::new(&f).exists())
        {
            return Err("the loss is not recorded, as FRIDRIVE_TEST_LOSS_UNRECORDED asks".into());
        }
        let facts = (counted.iter())
            .map(|&version| Fact::CopyLost {
                version,
                store: shared.here.vault_store,
            })
            .collect();
        tokio::runtime::Handle::current()
            .block_on(shared.catalog.record(Origin::Automatic, facts))
            .map_err(|e| e.to_string())?;
        held.retain(|(h, _)| !counted.contains(h));
        Ok(true)
    }

    /// Records the kind of media of each local-disk Store this Device
    /// reaches where the Catalog counts it otherwise, as one on the
    /// Vault's own disk in a Library from before it was told apart (ADR
    /// 0022, #193). Returns whether one was recorded.
    fn record_media(&self, stores: &[StoreRecord]) -> bool {
        let shared = &self.shared;
        let vault_disk = crate::vault_disk(&shared.home);
        let media = crate::media_changes(
            &shared.library,
            shared.device,
            stores,
            vault_disk.as_deref(),
        );
        if media.is_empty() {
            return false;
        }
        let recorded = tokio::runtime::Handle::current()
            .block_on((shared.catalog).record(Origin::Automatic, media));
        if let Err(e) = &recorded {
            eprintln!("fridrive-agent: cannot record the Stores' kinds of media: {e}");
        }
        recorded.is_ok()
    }

    /// Warns of, then retires, each Store this Device reaches that it has
    /// not for long, as `retire` says, unless it holds the only Copy of a
    /// Version. Returns whether one was retired.
    fn retire_unseen(&mut self, stores: &[StoreRecord]) -> bool {
        let shared = self.shared.clone();
        let health = &shared.health;
        // The running time since the last look, which a warning counts:
        // an `Instant`, which stops while the Device sleeps, and never
        // more than `NOTICE_STEP`, so time the Agent was not running
        // never counts as notice given.
        let ran = (self.noticed_at.replace(Instant::now()))
            .map_or(Duration::ZERO, |at| at.elapsed().min(NOTICE_STEP));
        let mut retired = false;
        for record in stores {
            let Some(store) = Reached::of(&shared.library, record, shared.device) else {
                continue;
            };
            let id = record.store;
            let unseen = health.stores().unseen_since(id);
            if self.retiring.due(unseen, None, now_ms()).is_none() {
                self.only_copy.remove(&id);
                continue;
            }
            let Some((noticed, news)) = health.notice(id, ran) else {
                continue;
            };
            let since = shown_time(unseen.unwrap_or_else(now_ms));
            match self.retiring.due(unseen, Some(noticed), now_ms()) {
                None => continue,
                Some(Due::Warn { retire_ms }) => {
                    if news {
                        eprintln!(
                            "fridrive-agent: alert: Store {id} has not been reached since \
                             {since}; it is retired on {} unless it is reached before",
                            shown_time(retire_ms)
                        );
                    }
                    continue;
                }
                Some(Due::Retire) => {}
            }
            let from = match ToldFrom::now(&shared) {
                Ok(from) => from,
                Err(e) => {
                    eprintln!("fridrive-agent: cannot read the Vault's damaged packs: {e}");
                    continue;
                }
            };
            if (self.only_copy.get(&id)).is_some_and(|before| before.is_still(&from)) {
                continue;
            }
            match shared.only_copies(id, false) {
                Ok(Some(0)) => {}
                Ok(None) => continue,
                Ok(Some(only)) => {
                    health.holds_only(id, only);
                    if self.only_copy.insert(id, from).is_none() {
                        eprintln!(
                            "fridrive-agent: alert: Store {id} is not retired on its own, as \
                             it holds the only Copy of {only} Versions"
                        );
                    }
                    continue;
                }
                Err(e) => {
                    eprintln!("fridrive-agent: cannot tell which Copies are there: {e}");
                    continue;
                }
            }
            health.holds_only(id, 0);
            self.only_copy.remove(&id);
            // Looked at once more, as a disk plugged in while the Agent
            // was stopped is not known to be back until it is. After the
            // only-Copy check, so a Store kept for that is not asked again
            // at every look, which for Proton is a call over the network.
            match store.reach() {
                Ok(()) => {
                    health.store_seen(id);
                    continue;
                }
                // The Agent stops: no answer, so the next one asks.
                Err(fridrive_store::Error::Stopped) => continue,
                Err(_) => {}
            }
            // Told again as it is written: reaching for it can take long, and
            // meanwhile another Device or Store may have been removed, or a
            // Copy here found damaged.
            match shared.only_copies(id, true) {
                // Said at the next look.
                Ok(None | Some(1..)) => {}
                Ok(Some(0)) => {
                    eprintln!(
                        "fridrive-agent: retired Store {id}, not reached since {since}; its \
                         Copies are made again elsewhere"
                    );
                    retired = true;
                }
                Err(e) => eprintln!("fridrive-agent: cannot retire Store {id}: {e}"),
            }
        }
        retired
    }
}

/// What it was told from that a Store holds the only Copy of a Version, so it
/// is told again only once that changed.
struct ToldFrom {
    catalog: Changes,
    damaged: Vec<fridrive_vault::Damaged>,
    takeover: Result<Option<crate::takeover::Pending>, String>,
    /// The Devices not heard of for long (`HeardOf::silent`).
    silent: BTreeSet<DeviceId>,
}

impl ToldFrom {
    /// As it is now, before it is read for the telling.
    fn now(shared: &Shared) -> Result<ToldFrom, String> {
        Ok(ToldFrom {
            catalog: shared.catalog.changes(),
            damaged: (lock(&shared.vault).damaged()).map_err(|e| e.to_string())?,
            takeover: crate::takeover::read(&shared.home),
            silent: (shared.here.links.heard_of()?).silent(
                shared.device,
                &(shared.catalog.read(LastHeard)).map_err(|e| e.to_string())?,
            ),
        })
    }

    /// Whether nothing changed until `now`. Damage nothing has found is not
    /// known, and more found since would only keep the Store the more.
    fn is_still(&self, now: &ToldFrom) -> bool {
        self.catalog.none()
            && self.damaged == now.damaged
            && self.takeover == now.takeover
            && self.silent == now.silent
    }
}

/// Every Version whose Copy counts in the Vault `store`, as the Catalog
/// records it.
fn held_in_vault(
    catalog: &Catalog,
    store: StoreId,
) -> Result<Vec<(VersionId, fridrive_vault::Version)>, String> {
    let mut held = Vec::new();
    each_held(catalog, store, |version, content| {
        held.push((version, content))
    })?;
    Ok(held)
}

/// Those of `planned`, the Versions this Device planned to release, that it
/// still may as the Library is `now`: what was changed since the plan, as by a
/// Device or a Store removed, may need the Copy again (#390).
fn still_released(now: &Snapshot, planned: &[VersionId]) -> Vec<VersionId> {
    let planned: HashSet<&VersionId> = planned.iter().collect();
    let mut still = released(now);
    still.retain(|version| planned.contains(version));
    still
}

/// What a worker does next.
enum Next {
    /// Claim the next Job now.
    Again,
    /// Wait to be woken, or this long.
    After(Duration),
    /// This Device no longer reaches the Store.
    Gone,
}

/// Keeps in this Vault, one at a time, the Versions the Planner gives it
/// as a last resort (ADR 0022): claims each Copy Job of this Vault,
/// downloads its Version into the Vault as `get` does, and records the
/// Copy there, ending the Job, so the File is a Placeholder here no more.
/// A Job whose download fails, as while every Device holding it sleeps,
/// is left claimed; one the Vault's disk has no room for is not claimed.
/// Either is passed over for `RETRY` while the Jobs after it are tried, so
/// one Version that cannot be kept now holds up none of the others. No
/// room shows the Vault failing in `fri status`, an Alert after a day,
/// when the Job, with none ahead of it kept for a day, counts as stuck and the
/// next Vault keeps a Copy too (see `Snapshot::stuck`). Runs until the
/// Agent stops; `woken` says there may be Jobs.
async fn keep(
    shared: Arc<Shared>,
    mut woken: watch::Receiver<()>,
    mut stop: watch::Receiver<bool>,
) {
    let mut said: Option<String> = None;
    let mut keeping = Keeping::default();
    loop {
        if *stop.borrow() {
            return;
        }
        woken.borrow_and_update();
        let wait = match keep_one(&shared, &mut keeping).await {
            Ok(Kept::Done) => {
                said = None;
                continue;
            }
            // The next Job is tried at once.
            Ok(Kept::Failed(job, why)) => {
                if keeping.said.get(&job) != Some(&why) {
                    eprintln!("fridrive-agent: cannot keep a Version in the Vault: {why}");
                    keeping.said.insert(job, why);
                }
                continue;
            }
            Ok(Kept::Nothing) => (keeping.skipped.values().min())
                .map(|&until| until.saturating_duration_since(Instant::now())),
            Err(why) => {
                if said.as_ref() != Some(&why) {
                    eprintln!("fridrive-agent: cannot keep a Version in the Vault: {why}");
                    said = Some(why);
                }
                Some(shared.retry)
            }
        };
        let wait = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = woken.changed() => if changed.is_err() { return },
            _ = stop.changed() => return,
            () = wait => {}
        }
    }
}

/// What `keep` knows of this Vault's Jobs between tries.
#[derive(Default)]
struct Keeping {
    /// The Jobs that failed, each passed over until the time given.
    skipped: HashMap<JobId, Instant>,
    /// The Jobs the Vault's disk last had no room for: the Vault shows
    /// failing while there is any.
    no_room: HashSet<JobId>,
    /// Why each Job last failed, as the log said.
    said: HashMap<JobId, String>,
}

/// What came of a try to keep a Version in this Vault.
enum Kept {
    /// A Job was carried out.
    Done,
    /// No Job is to be tried now.
    Nothing,
    /// The Job failed, for the reason given; it is passed over for `RETRY`.
    Failed(JobId, String),
}

/// Carries out the next Copy Job of this Vault not passed over, if there
/// is one. Its room is found before the Job is claimed. A Job that waited
/// a day with no Job ahead of it kept in this Vault for as long, whatever held it up,
/// counts as stuck on every Device (`Job::stuck_at`, `Snapshot::stuck`);
/// one keeping a backlog records a Copy at each Version and never is. The
/// Vault is failing no more once each Job it had no room for has room or
/// ended, as once another Vault kept the Copy.
async fn keep_one(shared: &Shared, keeping: &mut Keeping) -> Result<Kept, String> {
    let vault = shared.here.vault_store;
    let jobs = shared.catalog.read(Jobs).map_err(|e| e.to_string())?;
    let mine: Vec<&Job> = (jobs.iter())
        .filter(|j| matches!(j.kind, JobKind::Copy { store, .. } if store == vault))
        .collect();
    let open = |job: &JobId| mine.iter().any(|j| j.job == *job);
    let now = Instant::now();
    keeping
        .skipped
        .retain(|job, until| open(job) && *until > now);
    keeping.said.retain(|job, _| open(job));
    let short = !keeping.no_room.is_empty();
    keeping.no_room.retain(|job| open(job));
    if mine.is_empty() || (short && keeping.no_room.is_empty()) {
        room_again(shared);
    }
    let next = (mine.iter()).find(|j| !keeping.skipped.contains_key(&j.job));
    let Some(&&Job {
        job,
        kind: JobKind::Copy { version, .. },
        ..
    }) = next
    else {
        return Ok(Kept::Nothing);
    };
    let failed = |keeping: &mut Keeping, why: String| {
        keeping.skipped.insert(job, Instant::now() + shared.retry);
        Ok(Kept::Failed(job, why))
    };
    let held = (shared
        .catalog
        .read(Placements)
        .map_err(|e| e.to_string())?
        .iter())
    .any(|p| p.version == version && p.stores.contains(&vault));
    // Kept aside while it downloads, as for a transit fetch, so the two
    // never count on the same room.
    let mut kept = None;
    let mut size = 0;
    if !held {
        size = match shared.catalog.read(VersionById(version)) {
            Ok(Some(recorded)) => recorded.size,
            Ok(None) => return failed(keeping, "the Catalog has no such Version".into()),
            Err(e) => return failed(keeping, e.to_string()),
        };
        let mut reserved = lock(&shared.reserved);
        if let Err(short) = room_for(&shared.here, size, *reserved) {
            drop(reserved);
            no_room(shared, keeping, job, &short.why);
            return failed(keeping, short.why);
        }
        let twice = size.saturating_mul(2);
        *reserved += twice;
        drop(reserved);
        kept = Some(Reserved(shared, twice));
        // Room for this one: failing no more, unless another has none.
        if keeping.no_room.remove(&job) && keeping.no_room.is_empty() {
            room_again(shared);
        }
    }
    let done = async {
        let claimed = shared
            .catalog
            .claim(vault, |j| j.job == job, KEEP_LEASE)
            .await;
        // Ended since it was read: woken again by the next round.
        let Some(lease) = claimed.map_err(|e| e.to_string())? else {
            return Ok(false);
        };
        let mut facts = Vec::new();
        // Its chunks stay in the Vault until its Copy is recorded.
        let mut written = None;
        if !held {
            written = Some(keep_in_vault(&shared.here, version).await?);
            facts.push(Fact::CopyAdded {
                version,
                store: vault,
            });
        }
        let finished = shared.catalog.finish_held(lease, facts).await;
        if !finished.map_err(|e| e.to_string())? && !held {
            // Ended while it downloaded, as when a Store gave the Copy
            // after all: recorded now it would be no last resort, so never
            // released. The Vault gives its space back.
            shared.let_go(&[version]);
            drop(written);
            shared.replan.notify_one();
        }
        Ok(true)
    }
    .await;
    drop(kept);
    let waiting = *lock(&shared.reserved);
    match done {
        Ok(true) => {
            if keeping.no_room.is_empty() {
                room_again(shared);
            }
            Ok(Kept::Done)
        }
        // Not claimed: passed over a while, should it still be listed.
        Ok(false) => {
            keeping.skipped.insert(job, Instant::now() + shared.retry);
            Ok(Kept::Done)
        }
        Err(why) => {
            // A download that failed for want of room, as when the disk
            // filled meanwhile, shows the Vault failing.
            if !held && let Err(room) = room_for(&shared.here, size, waiting) {
                no_room(shared, keeping, job, &room.why);
            }
            failed(keeping, why)
        }
    }
}

/// The Vault's disk has no room for Job `job`, for `why`: shown failing in
/// `fri status`, an Alert after a day; by then the next Vault keeps a Copy
/// too (ADR 0022, P4).
fn no_room(shared: &Shared, keeping: &mut Keeping, job: JobId, why: &str) {
    let vault = shared.here.vault_store;
    keeping.no_room.insert(job);
    let full = fridrive_store::Error::Unusable(fridrive_store::Unusable::Full, why.to_owned());
    shared.health.store_failed(vault, &full);
    if let Some(failing) = shared.health.stores().alert(vault)
        && lock(&shared.state).alerted.insert(vault)
    {
        eprintln!(
            "fridrive-agent: alert: the Vault has had no room since {}: {}",
            shown_time(failing.since_ms),
            failing.why
        );
    }
}

/// This Vault has room again, or nothing to keep: no longer shown failing.
fn room_again(shared: &Shared) {
    let vault = shared.here.vault_store;
    lock(&shared.state).alerted.remove(&vault);
    shared.health.store_reached(vault);
}

/// Why a Version could not be fetched.
enum Fetched {
    /// What came is not the Version recorded.
    Differs(String),
    Failed(String),
}

/// Why Jobs were not done.
enum Failed {
    /// The Store failed; it is left out for a while.
    Store(fridrive_store::Error),
    /// Another Device claimed the Jobs, or they ended.
    Lost,
    /// The Catalog could not be read or written; tried again soon.
    Catalog(String),
    Other(String),
}

/// The maps in a Store's Catalog Copies but this Vault's own, and why those of
/// some Vaults may lack packs, by Vault (`Worker::maps_in`).
type MapsIn = (Vec<PackMap>, BTreeMap<String, String>);

/// What a check of a Store found.
#[derive(Default)]
struct Checked {
    /// Whether the whole Store was checked.
    whole: bool,
    /// The Copies there that lack a pack.
    lost: HashSet<VersionId>,
    /// Those this Device recorded lost that are there after all.
    again: Vec<VersionId>,
    /// Those it cannot tell from ones that lack a pack: no map that reads
    /// places them, and another Vault's Catalog Copy that may does not read.
    unsure: HashSet<VersionId>,
    /// Those of `unsure` that count.
    counted: Vec<VersionId>,
    /// This Vault, and its packs there.
    put_packs: (String, BTreeSet<u32>),
    /// Which Catalog Copy does not read, and why, while any is `unsure`.
    why: String,
    /// Whether a Copy that waits is read by a map there.
    reads_waiting: bool,
}

/// Checks one Store and carries out its Copy Jobs, one at a time.
struct Worker {
    shared: Arc<Shared>,
    store: StoreId,
    /// The packs this worker put in its Store, and their names, so a pack
    /// several Versions share is put once. Forgotten when the Store fails
    /// or a check finds packs gone from it.
    put: HashMap<u32, PackName>,
    /// The last problem logged, so each is logged once.
    said: Option<String>,
    /// Jobs that failed for another reason than the Store, and when, so
    /// the others go first until `RETRY` has passed.
    skipped: HashMap<JobId, Instant>,
    check_every: Duration,
    /// When the Store was last checked; `None` until the first check.
    checked: Option<Instant>,
    /// How long this worker last waited after the Catalog failed, while it
    /// keeps failing.
    catalog_waited: Option<Duration>,
    /// `State::check_disks` when this worker last went by it.
    disks_checked: u64,
    /// The numbers and names of every pack holding a chunk of each
    /// Version, as the Vault found them for a check. A chunk stays in the
    /// packs it was written to, but a later write may put it in more, so
    /// they are found again after the Vault took a write.
    names_of: HashMap<VersionId, Vec<(u32, String)>>,
    /// The Vault's count of writes when `names_of` was last found right:
    /// a write may put a Version's chunks in more packs, as `fri get` of a
    /// Version fetched before through transit packs.
    names_at: u64,
    /// The Versions in `names_of` with a chunk the Vault held in no pack:
    /// found again once the Vault's count of writes storing a new chunk
    /// (`Vault::gained`) moves past `unplaced_at`, as a plain write, such as
    /// `fri get` of the Version, may have given it one without counting in
    /// `names_at`.
    unplaced: HashSet<VersionId>,
    unplaced_at: u64,
    /// The maps in the Store's Catalog Copies as a check last read them
    /// (`maps_in`), with the names of the packs of other Vaults' Catalog
    /// Copies the Store listed then: read again once it lists others, and at
    /// each check that what does not read leaves in doubt.
    maps: Option<(BTreeSet<String>, MapsIn)>,
    /// The Copies recorded lost that were looked for among the packs and
    /// Catalog Copies of other Vaults the Store listed then, with those: not
    /// looked for again while it lists the same.
    looked: Option<(BTreeMap<String, u64>, HashSet<VersionId>)>,
    /// The Copies the last check there could not tell (`Checked::unsure`), and
    /// how long until the next one while there are any.
    unsure: HashSet<VersionId>,
    unsure_wait: Option<Duration>,
    /// How long the check last waited after the Store failed to give a
    /// Catalog Copy, until one goes through (`unread`).
    unread_wait: Option<Duration>,
    /// The lengths of the Vault's closed packs, by number; a closed pack
    /// never changes.
    lens: HashMap<u32, u64>,
    /// Until when no Version is downloaded into the Vault, after a download
    /// failed: the Device holding it may be asleep, or still joining.
    fetch_after: Option<Instant>,
    /// The Version that last found no room to pass through, and since when.
    short_since: Option<(VersionId, Instant)>,
    /// The transit packs each fetch Job of this worker's has, until it ends.
    transit: HashMap<JobId, Vec<u32>>,
    /// The Versions found damaged in this Vault and said so, so each is
    /// said once a run.
    refused: HashSet<VersionId>,
    /// Every transit pack this worker made whose file is still there.
    transit_packs: HashSet<u32>,
    /// The puts of packs whose Copies were recorded since the Store last
    /// took a Catalog Copy from this worker: they count once it does.
    puts_uncounted: usize,
}

/// A Version a worker had no room for on the Vault's disk.
#[derive(Clone, Copy)]
struct RoomWanted {
    version: VersionId,
    store: StoreId,
    size: u64,
    /// Whether it waited for `ROOM_WAIT` for others passing through.
    waited: bool,
}

/// While a Store's worker fetches and puts one batch: once dropped, the Store
/// is no longer in `Shared::passing`, however that ended.
struct Passing<'a>(&'a Shared, StoreId);

impl Drop for Passing<'_> {
    fn drop(&mut self) {
        lock(&self.0.passing).remove(&self.1);
    }
}

/// Bytes kept aside in `Shared::reserved` for one Version being downloaded:
/// once dropped they no longer are, however the download ended.
struct Reserved<'a>(&'a Shared, u64);

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        let mut reserved = lock(&self.0.reserved);
        *reserved = reserved.saturating_sub(self.1);
    }
}

/// Runs `worker` until the Agent stops or this Device no longer reaches
/// its Store; `woken` says there may be Jobs.
async fn work(mut worker: Worker, mut woken: watch::Receiver<()>, mut stop: watch::Receiver<bool>) {
    loop {
        if *stop.borrow() {
            return;
        }
        woken.borrow_and_update();
        let ran = tokio::task::spawn_blocking(move || {
            let next = worker.step();
            (worker, next)
        })
        .await;
        let wait = match ran {
            Ok((back, next)) => {
                worker = back;
                match next {
                    Next::Again => continue,
                    Next::After(after) => after,
                    Next::Gone => return,
                }
            }
            // A bug, not the Store: the planning side starts another.
            Err(e) => {
                eprintln!("fridrive-agent: a Store's worker failed: {e}");
                return;
            }
        };
        tokio::select! {
            _ = woken.changed() => {}
            _ = stop.changed() => return,
            () = tokio::time::sleep(wait) => {}
        }
    }
}

impl Worker {
    /// Checks the Store when due, then claims its next Job and carries it
    /// out.
    fn step(&mut self) -> Next {
        let shared = self.shared.clone();
        let (record, store) = match shared.store(self.store) {
            Ok(Some(found)) => found,
            Ok(None) => return Next::Gone,
            Err(e) => {
                self.say(format!("cannot read Store {}: {e}", self.store));
                return Next::After(shared.retry);
            }
        };
        if self.check_due(&store).is_zero() {
            self.check(&record, &store);
        }
        let check_due = self.check_due(&store);
        if let Some(wait) = shared.out_for(self.store) {
            return Next::After(wait.min(check_due));
        }
        if !self.transit_packs.is_empty() {
            self.free_transit();
        }
        let refused = shared.refused_in(self.store);
        self.skipped.retain(|_, at| at.elapsed() < shared.retry);
        // Versions this Vault does not hold, fetched for any Store that
        // can give a part of the Rule their holders cannot (ADR 0022).
        let absent = match self.absent() {
            Ok(absent) => absent,
            Err(e) => {
                self.say(format!(
                    "cannot read the Copies of Store {}: {e}",
                    self.store
                ));
                return Next::After(self.catalog_wait());
            }
        };
        let fetch_now = self.fetch_after.is_none_or(|at| at <= Instant::now());
        let here = self.store;
        let pick = |job: &fridrive_catalog::Job, taken: &HashSet<JobId>, fetch: bool| {
            matches!(job.kind, JobKind::Copy { version, store }
                if store == here && !refused.contains(&version)
                    && (fetch || !absent.contains(&version)))
                && !taken.contains(&job.job)
        };
        let skipped: HashSet<JobId> = self.skipped.keys().copied().collect();
        let claimed = tokio::runtime::Handle::current().block_on(shared.catalog.claim(
            here,
            |job| pick(job, &skipped, fetch_now),
            LEASE,
        ));
        let lease = match claimed {
            Ok(Some(lease)) => lease,
            Ok(None) if self.skipped.is_empty() && fetch_now => {
                self.catalog_waited = None;
                self.count_puts(&store);
                return Next::After(check_due);
            }
            // Looked at again once what was passed over may be tried.
            Ok(None) => {
                self.count_puts(&store);
                return Next::After(shared.retry.min(check_due));
            }
            Err(e) => {
                self.say(format!("cannot claim a Job for Store {}: {e}", self.store));
                return Next::After(self.catalog_wait());
            }
        };
        let JobKind::Copy { version, .. } = lease.job.kind;
        if absent.contains(&version) {
            let more = |job: &fridrive_catalog::Job, taken: &HashSet<JobId>| {
                pick(job, taken, true)
                    && matches!(job.kind, JobKind::Copy { version, .. } if absent.contains(&version))
            };
            return self.fetch(&store, lease, &more);
        }
        // More Jobs are taken on while the packs they need, not put yet,
        // would not fill one put.
        let mut group: Vec<(Lease, Vec<u32>)> = Vec::new();
        let mut next = Some(lease);
        while let Some(lease) = next.take() {
            match self.packs_of(&lease) {
                Ok(packs) => group.push((lease, packs)),
                // Still claimed by this Device: taken up again.
                Err(Failed::Catalog(e)) if group.is_empty() => {
                    self.say(format!(
                        "cannot copy a Version to Store {}: {e}",
                        self.store
                    ));
                    return Next::After(self.catalog_wait());
                }
                Err(Failed::Catalog(_)) => break,
                Err(Failed::Other(e)) => self.skip(&lease, &e),
                // Not returned by `packs_of`.
                Err(Failed::Store(_) | Failed::Lost) => {}
            }
            if group.len() >= JOBS_AT_ONCE || self.unput(&group) >= store.batch() {
                break;
            }
            let taken: HashSet<JobId> = (group.iter().map(|(l, _)| l.job.job))
                .chain(self.skipped.keys().copied())
                .collect();
            let claimed = tokio::runtime::Handle::current().block_on(shared.catalog.claim(
                here,
                |job| pick(job, &taken, false),
                LEASE,
            ));
            next = claimed.ok().flatten();
        }
        if group.is_empty() {
            return Next::Again;
        }
        match self.carry_out(&store, group) {
            Ok(true) => {
                shared.reached(self.store);
                self.said = None;
                self.catalog_waited = None;
                self.put_counted(&store);
                Next::Again
            }
            // Nothing was put: nothing shows the Store works.
            Ok(false) => Next::Again,
            Err(Failed::Lost) => Next::Again,
            Err(Failed::Store(e)) => self.put_failed(&store, &e),
            Err(Failed::Catalog(e)) => {
                // The Jobs stay claimed by this Device and are taken up
                // again, not passed over.
                self.say(format!(
                    "cannot copy a Version to Store {}: {e}",
                    self.store
                ));
                Next::After(self.catalog_wait())
            }
            Err(Failed::Other(e)) => {
                self.say(format!(
                    "cannot copy a Version to Store {}: {e}",
                    self.store
                ));
                Next::Again
            }
        }
    }

    /// A put to the Store failed for `why`, or was ended as the Agent
    /// stops, which leaves its Jobs claimed by this Device: the next Agent
    /// takes them up again.
    fn put_failed(&mut self, store: &Reached, why: &fridrive_store::Error) -> Next {
        let shared = &self.shared;
        self.put.clear();
        if !matches!(why, fridrive_store::Error::Stopped) {
            shared.store_failed(self.store, store, why);
            // Whatever the put failed for: only a put the Store answers,
            // or a check finding nothing for one, clears it.
            shared.health.store_put_failed(self.store);
            shared.replan.notify_one();
        }
        Next::After(shared.out_for(self.store).unwrap_or(shared.retry))
    }

    /// The Versions whose Copies this Vault holds none of.
    fn absent(&self) -> fridrive_catalog::Result<HashSet<VersionId>> {
        let vault = self.shared.here.vault_store;
        Ok((self.shared.catalog.read(Placements)?.into_iter())
            .filter(|p| !p.stores.contains(&vault))
            .map(|p| p.version)
            .collect())
    }

    /// Carries out `lease`'s Job, whose Version this Vault does not hold,
    /// and more such Jobs of this Store that `more` picks, up to
    /// `JOBS_AT_ONCE`: downloads their Versions from the Devices holding
    /// them (see `get`), writes them together into transit packs (ADR 0021),
    /// puts those into `store` and records each Copy there, ending its Job,
    /// as `carry_out` does for any Copy. A Job whose transit packs are kept
    /// from before is not downloaded again. When a download fails, as from
    /// a Device asleep or still joining, no Version is downloaded for
    /// `RETRY`; meanwhile the Jobs of Versions the Vault holds go on.
    fn fetch(
        &mut self,
        store: &Reached,
        lease: Lease,
        more: &dyn Fn(&fridrive_catalog::Job, &HashSet<JobId>) -> bool,
    ) -> Next {
        let shared = self.shared.clone();
        let _passing = Passing(&shared, self.store);
        let handle = tokio::runtime::Handle::current();
        let mut leases = vec![lease];
        while leases.len() < JOBS_AT_ONCE {
            let taken: HashSet<JobId> = (leases.iter().map(|l| l.job.job))
                .chain(self.skipped.keys().copied())
                .collect();
            match handle.block_on(
                shared
                    .catalog
                    .claim(self.store, |job| more(job, &taken), LEASE),
            ) {
                Ok(Some(lease)) => leases.push(lease),
                _ => break,
            }
        }
        // Kept from before, their packs are put with this batch.
        if (leases.iter()).any(|l| self.transit.contains_key(&l.job.job)) {
            lock(&shared.passing).insert(self.store);
        }
        let mut group: Vec<(Lease, Vec<u32>)> = Vec::new();
        let mut fetched: Vec<(Lease, Vec<u32>)> = Vec::new();
        let mut todo: Vec<(Lease, Vec<u32>)> =
            leases.into_iter().rev().map(|l| (l, vec![])).collect();
        // Written one Version at a time, the Vault held only for a new
        // pack's number, so saves and other Stores' puts go on meanwhile.
        let mut transit = lock(&shared.vault).transit();
        // The Store's packs, listed once some Version may be there already.
        let mut listed: Option<HashMap<String, u64>> = None;
        loop {
            // Renewed between downloads, so a slow batch keeps its Jobs.
            for list in [&mut todo, &mut group, &mut fetched] {
                match self.renew(list) {
                    Ok(()) | Err(Failed::Lost) => {}
                    Err(Failed::Catalog(e) | Failed::Other(e)) => {
                        self.say(format!(
                            "cannot copy a Version to Store {}: {e}",
                            self.store
                        ));
                        return Next::After(self.catalog_wait());
                    }
                    Err(Failed::Store(e)) => {
                        self.say(format!(
                            "cannot copy a Version to Store {}: {e}",
                            self.store
                        ));
                        return Next::After(self.catalog_wait());
                    }
                }
            }
            let Some((lease, _)) = todo.pop() else {
                break;
            };
            if let Some(packs) = self.transit.get(&lease.job.job) {
                group.push((lease, packs.clone()));
                continue;
            }
            let JobKind::Copy { version, .. } = lease.job.kind;
            if self.put_before(store, version, &mut listed) {
                // Its Copy needs no pack put now.
                group.push((lease, vec![]));
                continue;
            }
            // Left claimed by this Device: taken up again after `RETRY`.
            if self.fetch_after.is_some_and(|at| at > Instant::now()) {
                continue;
            }
            match self.fetch_one(version, &mut transit) {
                Ok(packs) => {
                    // In new transit packs now, not those found before.
                    self.names_of.remove(&version);
                    fetched.push((lease, packs));
                }
                Err(Fetched::Differs(e)) => self.skip(&lease, &e),
                Err(Fetched::Failed(e)) => {
                    self.say(format!(
                        "cannot download Version {version} for Store {}, trying again later: {e}",
                        self.store
                    ));
                    self.fetch_after = Some(Instant::now() + shared.retry);
                }
            }
        }
        // A Version with no chunks, as an empty File's, needs no pack: its
        // Copy is recorded all the same.
        let made = transit.made().to_vec();
        let committed = made.is_empty()
            || match lock(&shared.vault).commit_transit(transit) {
                Ok(()) => true,
                Err(e) => {
                    self.say(format!(
                        "cannot write Versions for Store {} into transit packs: {e}",
                        self.store
                    ));
                    false
                }
            };
        if committed {
            self.transit_packs.extend(made);
            for (lease, packs) in fetched {
                self.transit.insert(lease.job.job, packs.clone());
                group.push((lease, packs));
            }
        }
        if group.is_empty() {
            self.free_transit();
            return Next::Again;
        }
        let done = self.carry_out(store, group);
        self.free_transit();
        match done {
            Ok(true) => {
                shared.reached(self.store);
                self.said = None;
                self.catalog_waited = None;
                self.put_counted(store);
                Next::Again
            }
            Ok(false) | Err(Failed::Lost) => Next::Again,
            Err(Failed::Store(e)) => self.put_failed(store, &e),
            Err(Failed::Catalog(e)) => {
                self.say(format!(
                    "cannot copy a Version to Store {}: {e}",
                    self.store
                ));
                Next::After(self.catalog_wait())
            }
            Err(Failed::Other(e)) => {
                self.say(format!(
                    "cannot copy a Version to Store {}: {e}",
                    self.store
                ));
                Next::Again
            }
        }
    }

    /// Whether `store` holds, for every chunk of `version`, a pack this
    /// Vault's map places it in, at the length this Vault gave it and not
    /// found damaged, as when the Agent stopped after putting transit packs
    /// but before recording the Copy (ADR 0021): the Copy is then recorded
    /// without fetching or putting again. The Store is listed into `listed`
    /// once, and only for a Version this Vault wrote into packs before.
    fn put_before(
        &mut self,
        store: &Reached,
        version: VersionId,
        listed: &mut Option<HashMap<String, u64>>,
    ) -> bool {
        let recorded = self.shared.catalog.read(VersionById(version));
        let Some(stored) = (recorded.ok().flatten())
            .and_then(|r| serde_json::from_slice::<fridrive_vault::Version>(&r.content).ok())
        else {
            return false;
        };
        let places = match lock(&self.shared.vault).places(&stored) {
            Ok(places) if !places.is_empty() && places.iter().all(|p| !p.is_empty()) => places,
            _ => return false,
        };
        if listed.is_none() {
            let Ok(held) = store.list() else {
                return false;
            };
            let damaged = self.shared.damaged_in(self.store);
            *listed = Some(
                (held.into_iter())
                    .map(|l| (l.name.as_str().to_owned(), l.len))
                    .filter(|(name, _)| !damaged.contains(name))
                    .collect(),
            );
        }
        let mut whole: HashMap<u32, bool> = HashMap::new();
        let mut relied: Vec<u32> = Vec::new();
        for packs in places {
            let mut found = false;
            for n in packs {
                let ok = match whole.get(&n) {
                    Some(&ok) => ok,
                    None => {
                        let name = lock(&self.shared.vault).pack_name(n);
                        // Only a pack the Store lists, so closed, is asked
                        // its length.
                        let held = listed.as_ref().expect("listed above").get(&name).copied();
                        let ok = held.is_some() && held == self.pack_len(n);
                        whole.insert(n, ok);
                        ok
                    }
                };
                if ok {
                    found = true;
                    if !relied.contains(&n) {
                        relied.push(n);
                    }
                    break;
                }
            }
            if !found {
                return false;
            }
        }
        // An own pack is checked as any Copy put from it is (#202); a
        // transit pack went out only once every Version put with it
        // decrypted from the very bytes put. One damaged here sends the
        // Version to be downloaded again.
        let Ok(checking) = lock(&self.shared.vault).checking(&stored) else {
            return false;
        };
        relied.iter().all(|&n| {
            // The Vault is let go between packs, so saves go on.
            let vault = lock(&self.shared.vault);
            vault.is_transit(n).unwrap_or(false) || vault.check_in_pack(n, &checking).is_ok()
        })
    }

    /// Downloads `version` and writes it into `transit`, with room for it
    /// kept aside on the Vault's disk meanwhile (see `get::room_for`), so
    /// workers fetching at once never take more than there is between
    /// them. Returns the transit packs holding it.
    fn fetch_one(
        &mut self,
        version: VersionId,
        transit: &mut fridrive_vault::Transit,
    ) -> Result<Vec<u32>, Fetched> {
        let shared = self.shared.clone();
        let failed = |e: &dyn std::fmt::Display| Fetched::Failed(e.to_string());
        let size = (shared.catalog.read(VersionById(version)))
            .map_err(|e| failed(&e))?
            .ok_or_else(|| failed(&"the Catalog has no such Version"))?
            .size;
        let _reserved = {
            let mut reserved = lock(&shared.reserved);
            let found = room_for(&shared.here, size, *reserved);
            let mut wanted = lock(&shared.room_wanted);
            if let Err(short) = found {
                let since = (self.short_since.filter(|(of, _)| *of == version))
                    .map_or_else(Instant::now, |(_, since)| since);
                self.short_since = Some((version, since));
                let waited = since.elapsed() >= shared.room_wait;
                // The room that others passing through take, this batch's too,
                // comes back by itself. With none, what is held of Versions let
                // go may make it by the next try (`Mover::room`, #406).
                if waited || !shared.comes_back(*reserved) {
                    *wanted = Some(RoomWanted {
                        version,
                        store: self.store,
                        size,
                        waited,
                    });
                    drop((wanted, reserved));
                    if !lock(&shared.let_go).is_empty() {
                        shared.replan.notify_one();
                    }
                }
                return Err(Fetched::Failed(short.why));
            }
            self.short_since = self.short_since.filter(|(of, _)| *of != version);
            *wanted = wanted.filter(|w| (w.version, w.store) != (version, self.store));
            lock(&shared.passing).insert(self.store);
            let kept = size.saturating_mul(2);
            *reserved += kept;
            // Until it is on disk, if at all, where the next room check sees it.
            Reserved(&shared, kept)
        };
        let download = download_path(&shared.here).map_err(|e| failed(&e));
        download.and_then(|download| {
            let handle = tokio::runtime::Handle::current();
            let fetched = handle.block_on(fetch_for_transit(&shared.here, version, &download));
            let written = fetched.map_err(|e| failed(&e)).and_then(|stored| {
                let content = std::fs::File::open(&download).map_err(|e| failed(&e))?;
                let vault = &shared.vault;
                let (written, packs) = transit
                    .write(stored.key(), content, || lock(vault).new_pack_number())
                    .map_err(|e| failed(&e))?;
                if written != stored {
                    return Err(Fetched::Differs(format!(
                        "Version {version} came with other contents than recorded"
                    )));
                }
                Ok(packs)
            });
            let _ = std::fs::remove_file(&download);
            written
        })
    }

    /// Deletes the file of every transit pack this worker made that no
    /// open Job needs any more: its Copies are recorded, or its Jobs ended
    /// for another reason.
    fn free_transit(&mut self) {
        let Ok(jobs) = self.shared.catalog.read(Jobs) else {
            return;
        };
        let open: HashSet<JobId> = jobs.iter().map(|j| j.job).collect();
        self.transit.retain(|job, _| open.contains(job));
        let needed: HashSet<u32> = self.transit.values().flatten().copied().collect();
        let vault = lock(&self.shared.vault);
        self.transit_packs.retain(|n| {
            needed.contains(n) || {
                let dropped = vault.drop_transit(*n);
                if let Err(e) = &dropped {
                    eprintln!("fridrive-agent: cannot delete transit pack {n}: {e}");
                }
                dropped.is_err()
            }
        });
    }

    /// Passes over `lease`'s Job until `RETRY` has passed, as it failed for
    /// another reason than the Store.
    fn skip(&mut self, lease: &Lease, why: &str) {
        self.say(format!(
            "cannot copy a Version to Store {}: {why}",
            self.store
        ));
        self.skipped.insert(lease.job.job, Instant::now());
    }

    /// How many packs the Jobs of `group` need that this worker has not put.
    fn unput(&self, group: &[(Lease, Vec<u32>)]) -> usize {
        (group.iter().flat_map(|(_, packs)| packs))
            .filter(|n| !self.put.contains_key(n))
            .collect::<HashSet<_>>()
            .len()
    }

    /// Counts a put whose Copies were recorded: every
    /// `PUTS_PER_CATALOG_COPY` of them, the Store is given a Catalog Copy
    /// so they count.
    fn put_counted(&mut self, store: &Reached) {
        self.puts_uncounted += 1;
        if self.puts_uncounted >= PUTS_PER_CATALOG_COPY {
            self.count_puts(store);
        }
    }

    /// Gives the Store a Catalog Copy holding the Copies this worker
    /// recorded there, so they count (#197), if any wait for one. One that
    /// fails is tried again at the next put, or by the Keeper's round.
    fn count_puts(&mut self, store: &Reached) {
        if self.puts_uncounted == 0 {
            return;
        }
        let copies = self.shared.copies.clone();
        let given = (copies.now())
            .map_err(crate::catalog_copies::Failed::Catalog)
            .and_then(|now| copies.give(self.store, store, &now, &mut None, true));
        if given.is_ok() {
            self.puts_uncounted = 0;
            // One no check could tell counts, as put again: `fri status` says
            // so after a check, which is made now.
            let counts =
                |p: &Placement| self.unsure.contains(&p.version) && p.stores.contains(&self.store);
            if !self.unsure.is_empty()
                && (self.shared.catalog.read(Placements)).is_ok_and(|all| all.iter().any(counts))
            {
                self.unsure_wait = Some(Duration::ZERO);
            }
        }
    }

    /// Logs `why`, unless it was the last thing logged.
    fn say(&mut self, why: String) {
        if self.said.as_ref() != Some(&why) {
            eprintln!("fridrive-agent: {why}");
            self.said = Some(why);
        }
    }

    /// How long until the Store is due to be checked; zero when it is. A
    /// disk is due at once when it is usable again, or the Device woke. After
    /// a check that could not read a Catalog Copy it is due once a wait of
    /// its own has passed (`unread`), as after one that could not tell every
    /// Copy (`leave_unsure`).
    fn check_due(&mut self, store: &Reached) -> Duration {
        if matches!(store, Reached::Proton(_)) {
            let left = self.shared.proton_due(self.store, self.check_every);
            // A check that could not list the Store is tried again after
            // `RETRY`, not at every step.
            return if left.is_zero() {
                due(self.checked, self.unread_wait.unwrap_or(self.shared.retry))
            } else {
                (self.unsure_wait).map_or(left, |wait| due(self.checked, wait).min(left))
            };
        }
        {
            let mut state = lock(&self.shared.state);
            let now = state.check_now.remove(&self.store)
                || std::mem::replace(&mut self.disks_checked, state.check_disks)
                    != state.check_disks;
            if now {
                self.checked = None;
            }
        }
        let wait = self.unread_wait.or(self.unsure_wait);
        due(self.checked, wait.unwrap_or(self.check_every))
    }

    /// The Vault's packs that `lease`'s Version needs, all closed.
    fn packs_of(&self, lease: &Lease) -> Result<Vec<u32>, Failed> {
        let other = |e: &dyn std::fmt::Display| Failed::Other(e.to_string());
        let JobKind::Copy { version, .. } = lease.job.kind;
        let recorded = (self.shared.catalog.read(VersionById(version)))
            .map_err(|e| Failed::Catalog(e.to_string()))?
            .ok_or_else(|| other(&"the Catalog has no such Version"))?;
        let stored: fridrive_vault::Version =
            serde_json::from_slice(&recorded.content).map_err(|e| other(&e))?;
        let mut vault = lock(&self.shared.vault);
        let packs = vault.packs(&stored).map_err(|e| other(&e))?;
        // Closed before its Job was wanted; a Vault taken back to an older
        // state, as from a backup, may have it open again.
        if vault.filling().is_some_and(|n| packs.contains(&n)) {
            vault.close().map_err(|e| other(&e))?;
        }
        Ok(packs)
    }

    /// Puts every pack the Versions of `group`'s Jobs need into `store`, a
    /// batch at a time, renewing the leases as it goes, then records each
    /// Copy and ends its Job. A Job whose pack cannot be put for another
    /// reason than the Store is left out of the rest: one whose pack the
    /// Store holds different goes to another Store, one whose pack the
    /// Vault cannot give waits for `RETRY`. Returns whether the Store
    /// answered a put, even with a different pack: it takes puts.
    fn carry_out(
        &mut self,
        store: &Reached,
        mut group: Vec<(Lease, Vec<u32>)>,
    ) -> Result<bool, Failed> {
        let catalog = self.shared.catalog.clone();
        // Each Version, read once, to check it in the packs it needs.
        let mut versions: HashMap<JobId, fridrive_vault::Checking> = HashMap::new();
        let mut known = Vec::new();
        for (lease, packs) in group {
            if packs.is_empty() {
                known.push((lease, packs));
                continue;
            }
            let JobKind::Copy { version, .. } = lease.job.kind;
            let recorded =
                (catalog.read(VersionById(version))).map_err(|e| Failed::Catalog(e.to_string()))?;
            let checking = recorded.map(|r| {
                let stored: fridrive_vault::Version =
                    serde_json::from_slice(&r.content).map_err(|e| e.to_string())?;
                lock(&self.shared.vault)
                    .checking(&stored)
                    .map_err(|e| e.to_string())
            });
            match checking {
                Some(Ok(checking)) => {
                    versions.insert(lease.job.job, checking);
                    known.push((lease, packs));
                }
                Some(Err(e)) => self.skip(&lease, &e),
                None => self.skip(&lease, "the Catalog has no such Version"),
            }
        }
        group = known;
        if group.is_empty() {
            return Ok(false);
        }
        // The packs each Job's Version was checked in as they were put.
        let mut checked: HashSet<(JobId, u32)> = HashSet::new();
        let mut todo: Vec<u32> = Vec::new();
        // Packs an earlier put sent: the Store may have lost them since, so
        // it is listed before a Copy counts on them.
        let mut carried: Vec<(u32, PackName)> = Vec::new();
        let mut seen = HashSet::new();
        let mut answered = false;
        for &n in group.iter().flat_map(|(_, packs)| packs) {
            if !seen.insert(n) {
                continue;
            }
            match self.put.get(&n) {
                Some(name) => carried.push((n, name.clone())),
                None => todo.push(n),
            }
        }
        loop {
            while !todo.is_empty() {
                let batch: Vec<u32> = todo.drain(..store.batch().min(todo.len())).collect();
                self.renew(&mut group)?;
                answered |= self.put_batch(store, &mut group, &batch, &versions, &mut checked)?;
                if group.is_empty() {
                    return Ok(answered);
                }
            }
            if carried.is_empty() {
                break;
            }
            let held: HashSet<PackName> = (store.list())
                .map_err(Failed::Store)?
                .into_iter()
                .map(|l| l.name)
                .collect();
            for (n, name) in carried.drain(..) {
                if !held.contains(&name) {
                    self.put.remove(&n);
                    todo.push(n);
                }
            }
        }
        let handle = tokio::runtime::Handle::current();
        for (lease, packs) in group {
            let JobKind::Copy { version, store } = lease.job.kind;
            // Only a Version that reads whole from the packs given out
            // counts there (#202): those put by an earlier Job are checked
            // now.
            let earlier: Vec<u32> = (packs.iter().copied())
                .filter(|&n| !checked.contains(&(lease.job.job, n)))
                .collect();
            if let Some(checking) = versions.get(&lease.job.job)
                && let Err((n, e)) = self.decrypts(checking, &earlier)
            {
                let transit = lock(&self.shared.vault).is_transit(n).unwrap_or(false);
                self.refuse(&lease, n, transit, &e);
                continue;
            }
            // Recorded even when another Device took the Job meanwhile:
            // the Copy is there all the same.
            handle
                .block_on(catalog.finish(lease, vec![Fact::CopyAdded { version, store }]))
                .map_err(|e| Failed::Catalog(e.to_string()))?;
        }
        Ok(true)
    }

    /// Whether every chunk of `stored` in each of the Vault's packs
    /// `packs` decrypts from that pack's own file, read after an earlier
    /// put of it: a pack changes only by damage, so one that decrypts now
    /// did when it was given out. Fails with the first pack that does not.
    fn decrypts(
        &self,
        checking: &fridrive_vault::Checking,
        packs: &[u32],
    ) -> Result<(), (u32, String)> {
        for &n in packs {
            // The Vault is let go between packs, so saves go on.
            let checked = lock(&self.shared.vault).check_in_pack(n, checking);
            checked.map_err(|e| (n, e.to_string()))?;
        }
        Ok(())
    }

    /// Passes over `lease`'s Job until `RETRY` has passed, as its Version
    /// does not read whole from pack `n` in this Vault, damaged on this
    /// disk: it gets no Copy from it. A `transit` pack is dropped, and the
    /// Version downloaded again into a new one. Said once a run for each
    /// Version, however often it is tried again.
    fn refuse(&mut self, lease: &Lease, n: u32, transit: bool, why: &str) {
        let JobKind::Copy { version, .. } = lease.job.kind;
        self.skipped.insert(lease.job.job, Instant::now());
        match transit {
            true => {
                self.transit.remove(&lease.job.job);
            }
            false => doubt(&lock(&self.shared.vault), version),
        }
        if self.refused.insert(version) {
            let then = match transit {
                true => "it is downloaded again into a new one",
                false => "it gets no Copy there from this Device",
            };
            eprintln!(
                "fridrive-agent: Version {version} does not read whole from pack {n} in this \
                 Vault, damaged on this disk, so it is not copied to Store {}; {then}: {why}",
                self.store
            );
        }
    }

    /// Checks pack `n`, as `pack` gave it out, for each Job of `group`
    /// needing it, before it is put (#202). The Jobs whose Version does not
    /// read whole from it are left out of `group`; for a transit pack,
    /// every Job needing it is, as their Versions are downloaded again,
    /// and so when a chunk in it is of no Version checked, as one whose
    /// lease was lost after it was written there: a transit pack goes out
    /// only with every chunk in it checked. Returns whether a Job left
    /// still needs it put.
    fn given_whole(
        &mut self,
        group: &mut Vec<(Lease, Vec<u32>)>,
        n: u32,
        pack: &fridrive_vault::Pack,
        versions: &HashMap<JobId, fridrive_vault::Checking>,
        checked: &mut HashSet<(JobId, u32)>,
    ) -> bool {
        let mut failed: HashMap<JobId, String> = HashMap::new();
        let mut covered: HashSet<[u8; 32]> = HashSet::new();
        for (lease, _) in group.iter().filter(|(_, packs)| packs.contains(&n)) {
            let job = lease.job.job;
            let Some(checking) = versions.get(&job) else {
                continue;
            };
            // The Vault is let go between Versions, so saves go on.
            match lock(&self.shared.vault).check_given(n, pack, checking) {
                Ok(ids) => {
                    covered.extend(ids);
                    checked.insert((job, n));
                }
                Err(e) => {
                    failed.insert(job, e.to_string());
                }
            }
        }
        let transit = lock(&self.shared.vault).is_transit(n).unwrap_or(false);
        let unchecked = transit
            && (lock(&self.shared.vault).chunks_in(n))
                .map_or(true, |ids| ids.iter().any(|id| !covered.contains(id)));
        if failed.is_empty() && !unchecked {
            return true;
        }
        let (out, rest): (Vec<_>, Vec<_>) = group.drain(..).partition(|(lease, packs)| {
            packs.contains(&n) && (transit || failed.contains_key(&lease.job.job))
        });
        *group = rest;
        for (lease, _) in out {
            let why = (failed.get(&lease.job.job).cloned()).unwrap_or_else(|| {
                "another Version in it does not read whole, or was not checked".to_owned()
            });
            self.refuse(&lease, n, transit, &why);
        }
        group.iter().any(|(_, packs)| packs.contains(&n))
    }

    /// Renews each lease of `group` that would not outlast a put, leaving
    /// out the Jobs another Device holds now. Fails with `Lost` when none
    /// is left.
    fn renew(&self, group: &mut Vec<(Lease, Vec<u32>)>) -> Result<(), Failed> {
        let handle = tokio::runtime::Handle::current();
        let mut kept = Vec::new();
        for (mut lease, packs) in group.drain(..) {
            if lease.until_ms.saturating_sub(now_ms()) < RENEW_BELOW.as_millis() as u64 {
                let renewed = handle
                    .block_on(self.shared.catalog.renew(&mut lease, LEASE))
                    .map_err(|e| Failed::Catalog(e.to_string()))?;
                if !renewed {
                    continue;
                }
            }
            kept.push((lease, packs));
        }
        *group = kept;
        if group.is_empty() {
            return Err(Failed::Lost);
        }
        Ok(())
    }

    /// Puts the Vault's packs `batch` into `store` in one put, leaving the
    /// Jobs that need a pack that could not be put for another reason than
    /// the Store out of `group`. Returns whether the Store was given any.
    fn put_batch(
        &mut self,
        store: &Reached,
        group: &mut Vec<(Lease, Vec<u32>)>,
        batch: &[u32],
        versions: &HashMap<JobId, fridrive_vault::Checking>,
        checked: &mut HashSet<(JobId, u32)>,
    ) -> Result<bool, Failed> {
        let (mut names, mut packs) = (Vec::new(), Vec::new());
        for &n in batch {
            // Not held while the Store writes, so the Vault takes new
            // Versions meanwhile.
            let pack = lock(&self.shared.vault).pack(n).map_err(|e| e.to_string());
            // Checked as it goes out, so a Version damaged on this disk
            // before the pack was first given out gets no Copy (#202).
            let pack = match pack {
                Ok(pack) if !self.given_whole(group, n, &pack, versions, checked) => continue,
                pack => pack,
            };
            match pack.and_then(|pack| {
                let name = PackName::of(&pack).map_err(|e| e.to_string())?;
                Ok((name, pack))
            }) {
                Ok((name, pack)) => {
                    names.push((n, name));
                    packs.push(pack);
                }
                Err(e) => self.drop_needing(group, n, false, &e),
            }
        }
        if packs.is_empty() {
            return Ok(false);
        }
        let mut failed = None;
        let mut there = BTreeSet::new();
        for ((n, name), put) in names.into_iter().zip(store.put_all(&packs)) {
            match put {
                Ok(()) => {
                    self.put.insert(n, name);
                    there.insert(n);
                }
                Err(e @ fridrive_store::Error::Differs(_)) => {
                    self.drop_needing(group, n, true, &e.to_string());
                }
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
        let vault = hex(&lock(&self.shared.vault).id());
        there.append(&mut self.shared.put_packs(self.store, &vault));
        self.shared.keep_put_packs(self.store, vault, there);
        match failed {
            Some(e) => Err(Failed::Store(e)),
            None => Ok(true),
        }
    }

    /// Leaves the Jobs of `group` that need pack `n` out, as it could not
    /// be put for `why`: when the Store `differs`, holding a different pack
    /// under its name, their Versions go to another Store for a while;
    /// otherwise they are passed over until `RETRY` has passed.
    fn drop_needing(
        &mut self,
        group: &mut Vec<(Lease, Vec<u32>)>,
        n: u32,
        differs: bool,
        why: &str,
    ) {
        let (needing, rest): (Vec<_>, Vec<_>) =
            group.drain(..).partition(|(_, packs)| packs.contains(&n));
        *group = rest;
        for (lease, _) in needing {
            let JobKind::Copy { version, .. } = lease.job.kind;
            if differs {
                eprintln!(
                    "fridrive-agent: Store {} holds a different pack for Version {version}, \
                     trying others: {why}",
                    self.store
                );
                lock(&self.shared.state)
                    .refused
                    .insert((version, self.store), Instant::now());
                self.shared.replan.notify_one();
            } else {
                // A pack no longer as first given out is refused whole:
                // whether this Version reads from it is told by reading it.
                doubt(&lock(&self.shared.vault), version);
                self.skip(&lease, why);
            }
        }
    }

    /// How long to wait after the Catalog failed.
    fn catalog_wait(&mut self) -> Duration {
        let wait = catalog_backoff(self.catalog_waited, self.shared.retry);
        self.catalog_waited = Some(wait);
        wait
    }

    /// Records as lost every Copy in the Store that lacks one of its packs, as
    /// there again each it recorded lost that a Catalog Copy there reads after
    /// all, and as waiting each it cannot tell (`Checked::unsure`).
    fn check(&mut self, record: &StoreRecord, store: &Reached) {
        self.checked = Some(Instant::now());
        let found = match self.lost(record, store) {
            Ok(found) => found,
            Err(e) => {
                eprintln!("fridrive-agent: cannot check Store {}: {e}", self.store);
                return;
            }
        };
        let whole = found.whole;
        if whole {
            self.unread_wait = None;
            if self.shared.health.check_went_through(self.store) {
                eprintln!(
                    "fridrive-agent: the Copies in Store {} can be checked again",
                    self.store
                );
            }
        }
        // A Proton check counts as done only once it went through and what
        // it found is recorded: one cut short is tried again after `RETRY`,
        // not a day later.
        let done = |shared: &Shared| {
            if whole && matches!(store, Reached::Proton(_)) {
                shared.proton_checked(record.store);
            }
        };
        if !found.lost.is_empty() {
            // Packs are gone from it: each is put again, not taken as there.
            self.put.clear();
        }
        for version in &found.lost {
            // A Version fetched again goes into new transit packs.
            self.names_of.remove(version);
            eprintln!(
                "fridrive-agent: Store {} lost a pack of Version {version}; copying it again",
                self.store
            );
        }
        for version in &found.again {
            eprintln!(
                "fridrive-agent: Store {} holds the Copy of Version {version} recorded lost",
                self.store
            );
        }
        // From what the Catalog holds as this is written, as the check read it
        // long before: a loss recorded meanwhile stands, and what another
        // Device recorded lost is not this one's to find again.
        //
        // Lost and there again in one go, a Copy that counted waits for a
        // Catalog Copy that reads it, as one just put does (ADR 0012): so on
        // every Device nothing is let go for it.
        if !(found.lost.is_empty() && found.again.is_empty() && found.counted.is_empty()) {
            let (store, device) = (self.store, self.shared.device);
            let facts = |view: &fridrive_catalog::View| -> fridrive_catalog::Result<_> {
                let versions = found.lost.iter().chain(&found.counted).copied().collect();
                let held = view.read(HeldIn { store, versions })?;
                let lost_here = view.read(RecordedBy {
                    store,
                    device,
                    held: false,
                })?;
                let lost = |&version: &VersionId| Fact::CopyLost { version, store };
                let added = |&version: &VersionId| Fact::CopyAdded { version, store };
                let still = |v: &&VersionId| held.contains(v);
                let facts: Vec<Fact> = (found.lost.iter().filter(still).map(lost))
                    .chain((found.counted.iter().filter(still)).flat_map(|v| [lost(v), added(v)]))
                    .chain((found.again.iter().filter(|v| lost_here.contains(v))).map(added))
                    .collect();
                Ok((facts, ()))
            };
            let recorded = tokio::runtime::Handle::current()
                .block_on(self.shared.catalog.decide(Origin::Automatic, facts));
            if let Err(e) = recorded.and_then(|made| made) {
                eprintln!("fridrive-agent: cannot record what a check found: {e}");
                return;
            }
        }
        if whole {
            let (vault, packs) = found.put_packs;
            self.shared.keep_put_packs(self.store, vault, packs);
        }
        done(&self.shared);
        if found.reads_waiting || !found.again.is_empty() {
            // They count once the Store is given the next Catalog Copy.
            self.puts_uncounted = self.puts_uncounted.max(1);
        }
        if whole {
            self.leave_unsure(found.unsure, found.why);
        }
    }

    /// The last check that was done could not tell the Copies `unsure`, for
    /// `why`: `fri status` says so, and the next check comes sooner while that
    /// is new, as it may be a passing fault.
    fn leave_unsure(&mut self, unsure: HashSet<VersionId>, why: String) {
        let left = (!unsure.is_empty()).then_some((unsure.len() as u64, why.clone()));
        let was = !self.unsure.is_empty();
        self.unsure = unsure;
        if self.shared.health.left_unchecked(self.store, left) {
            eprintln!(
                "fridrive-agent: {} of the Copies in Store {} cannot be checked, and do not \
                 count until they can: {why}",
                self.unsure.len(),
                self.store
            );
        } else if was && self.unsure.is_empty() {
            eprintln!(
                "fridrive-agent: every Copy in Store {} can be checked again",
                self.store
            );
        }
        let since = self
            .shared
            .health
            .stores()
            .unchecked(self.store)
            .map(|u| u.since_ms);
        self.unsure_wait = since.map(|since| {
            let lasted = Duration::from_millis(now_ms().saturating_sub(since));
            unsure_wait(lasted, self.shared.retry, self.check_every)
        });
    }

    /// The Catalog Copies in `store` of other Vaults than `own`, as the maps of
    /// those Vaults, and why some may lack some of what theirs put, by Vault.
    /// This Vault's own map is taken from the Vault itself: the one there is
    /// older, or half put just now.
    fn maps_in(&self, store: &Reached, own: [u8; 16]) -> fridrive_store::Result<MapsIn> {
        let (found, _) = readable_catalog_copies(store, &self.shared.library_key)?;
        let maps = (found.copies.into_iter())
            .map(|copy| copy.map)
            .filter(|map| map.vault() != own)
            .collect();
        let mut unread = found.unread;
        unread.remove(&hex(&own));
        Ok((maps, unread))
    }

    /// The Copies in the Store that lack a pack, those it cannot tell, and
    /// whether the whole Store was checked. A Store it cannot reach, such as
    /// a disk not connected, is not checked.
    fn lost(&mut self, record: &StoreRecord, store: &Reached) -> Result<Checked, String> {
        let shared = self.shared.clone();
        let catalog = shared.catalog.clone();
        let placements = catalog.read(Placements).map_err(|e| e.to_string())?;
        let stores = catalog.read(Stores).map_err(|e| e.to_string())?;
        shared.keep_turns(&stores);
        let (writes, gained) = {
            let vault = lock(&shared.vault);
            (vault.writes(), vault.gained())
        };
        if writes != self.names_at {
            self.names_of.clear();
            self.unplaced.clear();
            self.names_at = writes;
        }
        if gained != self.unplaced_at {
            for version in self.unplaced.drain() {
                self.names_of.remove(&version);
            }
            self.unplaced_at = gained;
        }
        let mut found = Checked::default();
        let held = match store.list() {
            Ok(held) => held,
            Err(e) => {
                shared.store_failed(record.store, store, &e);
                return Ok(found);
            }
        };
        shared.listed(record.store, &self.skipped);
        let own_id = lock(&shared.vault).id();
        let vault = hex(&own_id);
        // The packs of this Vault among `names`, by number.
        let own_packs = |names: &mut dyn Iterator<Item = &str>| -> BTreeSet<u32> {
            names
                .filter_map(|name| name.strip_prefix(&vault)?.strip_prefix('-')?.parse().ok())
                .collect()
        };
        let packs = own_packs(&mut held.iter().map(|l| l.name.as_str()));
        found.put_packs = (vault.clone(), packs);
        // Those waiting for their Catalog Copy too: one put again now
        // counts once it is there.
        let copies: Vec<&Placement> = placements
            .iter()
            .filter(|p| p.stores.contains(&record.store) || p.unmapped.contains(&record.store))
            .collect();
        let recorded_here = |held| {
            let (store, device) = (record.store, shared.device);
            let by = RecordedBy {
                store,
                device,
                held,
            };
            catalog.read(by).map_err(|e| e.to_string())
        };
        // Those this Device itself recorded lost there: another may have by
        // what this one cannot see, as a pack changed in place.
        let mut lost_before = recorded_here(false)?;
        if copies.is_empty() && lost_before.is_empty() {
            found.whole = true;
            return Ok(found);
        }
        let waiting: HashSet<VersionId> = (copies.iter())
            .filter(|p| p.unmapped.contains(&record.store))
            .map(|p| p.version)
            .collect();
        // A transit pack found damaged before holds nothing.
        let known_damaged = shared.damaged_in(record.store);
        let mut held: HashMap<&str, u64> = (held.iter())
            .map(|l| (l.name.as_str(), l.len))
            .filter(|(name, _)| !known_damaged.contains(*name))
            .collect();
        // This Vault's packs held here that a Copy here needs, with those
        // Copies.
        let mut needed: BTreeMap<String, (u32, Vec<&Placement>)> = BTreeMap::new();
        for &copy in &copies {
            let names = self.pack_names(copy).map(<[_]>::to_vec);
            for (n, name) in names.unwrap_or_default() {
                if held.contains_key(name.as_str()) {
                    needed.entry(name).or_insert((n, Vec::new())).1.push(copy);
                }
            }
        }
        let damaged = match self.damaged(store, &needed, &held) {
            Ok(damaged) => damaged,
            Err(e) => {
                shared.store_failed(record.store, store, &e);
                return Ok(found);
            }
        };
        for name in &damaged {
            let n = needed[name].0;
            // A transit pack, or one the Vault forgot (ADR 0025): this
            // Device keeps no copy of it to put back.
            let vault = lock(&shared.vault);
            let not_here = vault
                .is_transit(n)
                .and_then(|transit| Ok(transit || vault.forgotten(n)?));
            drop(vault);
            let not_here = match not_here {
                Ok(not_here) => not_here,
                Err(e) => {
                    eprintln!("fridrive-agent: cannot check pack {name}: {e}");
                    continue;
                }
            };
            if not_here {
                // This Device holds no whole copy of it to put back, so
                // the Store's is kept; the Versions it held are put again
                // from this Vault, or fetched again into new transit packs.
                eprintln!(
                    "fridrive-agent: Store {} holds pack {name} damaged, which this Device \
                     no longer holds; keeping it and copying its Versions again",
                    record.store
                );

                shared.transit_damaged(record.store, name);
                // Taken as gone: the names check below records lost each
                // Copy no other pack there holds whole.
                held.remove(name.as_str());
                continue;
            } else if let Err(e) = self.vault_whole(n, &placements) {
                eprintln!(
                    "fridrive-agent: pack {name} in Store {} differs from this Device's, \
                     but this Device's is damaged, so the Store's is kept: {e}",
                    record.store
                );
                continue;
            } else {
                eprintln!(
                    "fridrive-agent: Store {} holds pack {name} damaged; putting it again",
                    record.store
                );
                let deleted = PackName::new(name.as_str()).and_then(|n| store.delete(&n));
                if let Err(e) = deleted {
                    shared.store_failed(record.store, store, &e);
                    // The rest of the Store is not checked now.
                    return Ok(found);
                }
            }
            held.remove(name.as_str());
            // Its Copies are lost now, whatever the names check below can
            // tell.
            (found.lost).extend(needed[name].1.iter().map(|copy| copy.version));
        }
        found.put_packs.1 = own_packs(&mut held.keys().copied());
        // Looked for once in what other Vaults have there: again once the
        // Store lists something else of theirs.
        let of_others: BTreeMap<String, u64> = (held.iter())
            .filter(|(name, _)| !name.starts_with("mail-") && !name.contains(&vault))
            .map(|(name, len)| ((*name).to_owned(), *len))
            .collect();
        let looked = (self.looked.take()).filter(|(there, _)| *there == of_others);
        let all_lost = lost_before.clone();
        if let Some((_, looked)) = &looked {
            lost_before.retain(|version| !looked.contains(version));
        }
        let content_of = |version| -> Result<Option<fridrive_vault::Version>, String> {
            let recorded = (catalog.read(VersionById(version))).map_err(|e| e.to_string())?;
            Ok(recorded.and_then(|r| serde_json::from_slice(&r.content).ok()))
        };
        // The Copies whose packs' names here do not tell that they are whole.
        let mut unsure = Vec::new();
        for copy in copies {
            // One whose packs this Vault cannot tell, as its Version's record
            // does not read, cannot be checked, nor copied again, from this
            // Device.
            let Some(names) = self.pack_names(copy) else {
                continue;
            };
            let names_held = names
                .iter()
                .all(|(_, name)| held.contains_key(name.as_str()));
            // The packs of a Version with a chunk this Vault places nowhere,
            // as on a Device recovered since, are not all of those it needs.
            let whole = names_held && !self.unplaced.contains(&copy.version);
            if whole || found.lost.contains(&copy.version) {
                continue;
            }
            unsure.extend(content_of(copy.version)?.map(|content| (copy.version, content)));
        }
        let lost_before: Vec<(VersionId, fridrive_vault::Version)> = (lost_before.into_iter())
            .filter_map(|v| content_of(v).map(|content| Some((v, content?))).transpose())
            .collect::<Result<_, String>>()?;
        // Leaves only those with a chunk that no pack held here, as `maps`
        // place it, still holds.
        let keep_unread = |unsure: &mut Vec<(VersionId, fridrive_vault::Version)>,
                           maps: &[PackMap]| {
            if unsure.is_empty() {
                return;
            }
            let versions: Vec<_> = unsure.iter().map(|(_, version)| version).collect();
            let read =
                fridrive_vault::all_mapped_into(&versions, maps, |name| held.get(name).copied());
            let mut read = read.into_iter();
            unsure.retain(|_| read.next() == Some(false));
        };
        if unsure.is_empty() && lost_before.is_empty() {
            self.looked = looked.map(|_| (of_others, all_lost));
            found.whole = true;
            return Ok(found);
        }
        // This Vault's own map, which places every pack it put, transit
        // packs too, before its Catalog Copy with them reaches the Store.
        // Read only for the Copies there.
        let mut own = Vec::new();
        if !unsure.is_empty() {
            own.push(lock(&shared.vault).map().map_err(|e| e.to_string())?);
        }
        let others = catalog_packs_of_others(held.keys().copied(), &own_id);
        let before: Vec<VersionId> = unsure.iter().map(|(version, _)| *version).collect();
        keep_unread(&mut unsure, &own);
        // Those this Device put, all in packs of this Vault that the Store held
        // until now: those packs are gone, whatever another Vault's Catalog
        // Copy says.
        let put_here: HashSet<VersionId> = if unsure.is_empty() {
            HashSet::new()
        } else {
            let by_me = recorded_here(true)?;
            let were = shared.put_packs(record.store, &vault);
            let was_there = |name: &str| {
                let there = own_packs(&mut [name].into_iter());
                there.is_subset(&were).then_some(u64::MAX)
            };
            let versions: Vec<_> = unsure.iter().map(|(_, version)| version).collect();
            let known = fridrive_vault::all_mapped_into(&versions, &own, was_there);
            (unsure.iter().zip(known))
                .filter(|((version, _), known)| *known && by_me.contains(version))
                .map(|((version, _), _)| *version)
                .collect()
        };
        if !unsure.is_empty() || !lost_before.is_empty() {
            // The maps of the Vaults whose Catalog Copies the Store holds.
            let kept = self.maps.take().filter(|(of, _)| *of == others);
            let mut old = kept.is_some();
            let mut read = match kept {
                Some((_, maps)) => Ok(maps),
                None => self.maps_in(store, own_id),
            };
            let mut again = false;
            loop {
                let (mut maps, unread) = match read {
                    Ok(read) => read,
                    Err(e) => {
                        // Only the Copies in a pack just deleted as damaged
                        // are recorded lost.
                        self.unread(store, &e);
                        return Ok(found);
                    }
                };
                // Together with this Vault's own, as a Version may have some
                // chunks in packs of each.
                let of_theirs = maps.len();
                maps.append(&mut own);
                let mut left = unsure.clone();
                keep_unread(&mut left, &maps);
                own = maps.split_off(of_theirs);
                // What another Vault's Catalog Copy lost can matter only while
                // the Store holds a pack of that Vault that no map knows.
                let unknown = fridrive_vault::vaults_unmapped(held.keys().copied(), &maps);
                let why: Vec<String> = (unread.iter())
                    .filter(|(vault, _)| unknown.contains(*vault))
                    .map(|(_, why)| why.clone())
                    .collect();
                let in_doubt = |v: &VersionId| !why.is_empty() && !put_here.contains(v);
                let counted = |v: &VersionId| in_doubt(v) && !waiting.contains(v);
                // It may read by now.
                if old && !why.is_empty() {
                    old = false;
                    read = self.maps_in(store, own_id);
                    continue;
                }
                // Read once more before a Copy that counts no longer does, as
                // one read may go wrong, over a network above all.
                if !again && left.iter().any(|(v, _)| counted(v)) {
                    again = true;
                    read = self.maps_in(store, own_id);
                    continue;
                }
                // One recorded lost that another Vault's packs hold after all,
                // as when the Catalog Copy that tells so was away. Never by
                // this Vault's own map, which is not among `maps`: a Version
                // damaged here before its packs were put has them there too,
                // and no Copy (#202).
                let missing: HashSet<VersionId> = {
                    let mut missing = lost_before.clone();
                    keep_unread(&mut missing, &maps);
                    missing.into_iter().map(|(version, _)| version).collect()
                };
                found.again = (lost_before.iter().map(|(version, _)| *version))
                    .filter(|version| !missing.contains(version))
                    .collect();
                // While one is in doubt, a Catalog Copy that reads under the
                // same name may still tell of them.
                self.looked = why.is_empty().then_some((of_others, all_lost));
                self.maps = Some((others, (maps, unread)));
                unsure = left;
                let left = unsure.iter().map(|(version, _)| *version);
                found.unsure = left.clone().filter(in_doubt).collect();
                found.counted = left.clone().filter(counted).collect();
                found.lost.extend(left.filter(|v| !in_doubt(v)));
                found.why = why.join("; ");
                break;
            }
        } else {
            self.looked = looked.map(|_| (of_others, all_lost));
        }
        let left: HashSet<VersionId> = unsure.iter().map(|(version, _)| *version).collect();
        found.reads_waiting = (before.iter()).any(|v| waiting.contains(v) && !left.contains(v));
        found.whole = true;
        Ok(found)
    }

    /// A check listed the Store, which then failed to give a Catalog Copy,
    /// for `why`. One that is there is not left out, as it may take puts
    /// and give other packs all the same: it is shown failing until a check
    /// goes through, whatever is put meanwhile. The check is tried again
    /// after `RETRY`, then twice as long each time, up to an hour.
    fn unread(&mut self, store: &Reached, why: &fridrive_store::Error) {
        match store.reach() {
            // The Agent stops: nothing is known of the Store.
            Err(fridrive_store::Error::Stopped) => return,
            Err(gone) => return self.shared.store_failed(self.store, store, &gone),
            Ok(()) => {}
        }
        let wait = backoff(self.unread_wait, self.shared.retry);
        self.unread_wait = Some(wait);
        let why = format!("a Catalog Copy there fails to read: {why}");
        let retry_ms = now_ms() + wait.as_millis() as u64;
        if self.shared.health.check_failed(self.store, &why, retry_ms) {
            eprintln!(
                "fridrive-agent: the Copies in Store {} cannot be checked: {why}",
                self.store
            );
        }
    }

    /// Whether the Vault's own pack `n` is whole, so a Store's pack that
    /// differs from it can be replaced by it: it still has the hash it was
    /// first given out with. A pack first given out before the Vault kept
    /// hashes is whole when every chunk in it decrypts, as part of a
    /// Version the Catalog knows; one that is part of none cannot be
    /// checked, so the pack is not taken as whole.
    fn vault_whole(&mut self, n: u32, placements: &[Placement]) -> Result<(), String> {
        let vault = self.shared.vault.clone();
        let given = lock(&vault).given_hash(n).map_err(|e| e.to_string())?;
        if given.is_none() {
            let mut checked = HashSet::new();
            for placement in placements {
                let needs = self
                    .pack_names(placement)
                    .is_some_and(|names| names.iter().any(|&(m, _)| m == n));
                if !needs {
                    continue;
                }
                let versions = (self.shared.catalog.read(Versions(placement.file)))
                    .map_err(|e| e.to_string())?;
                let version = vault_version(&versions, placement.version)?;
                // The Vault is let go between Versions, so saves go on.
                let vault = lock(&vault);
                let ids = (vault.checking(&version))
                    .and_then(|checking| vault.check_in_pack(n, &checking))
                    .map_err(|e| e.to_string())?;
                checked.extend(ids);
            }
            let ids = lock(&vault).chunks_in(n).map_err(|e| e.to_string())?;
            if ids.iter().any(|id| !checked.contains(id)) {
                return Err(format!(
                    "pack {n} holds a chunk of no Version known, which cannot be checked"
                ));
            }
        }
        // Refused when it no longer has the hash it was first given out
        // with; kept now when it had none.
        lock(&vault).pack(n).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Which of `needed`, this Vault's packs held in the Store that its
    /// Copies need, differ there from what the Store was given: each whose
    /// length differs from the Vault's, and the next in turn when its hash
    /// differs. Fails only when the Store does.
    fn damaged(
        &mut self,
        store: &Reached,
        needed: &BTreeMap<String, (u32, Vec<&Placement>)>,
        held: &HashMap<&str, u64>,
    ) -> fridrive_store::Result<Vec<String>> {
        let mut damaged = Vec::new();
        for (name, &(n, _)) in needed {
            let Some(len) = self.pack_len(n) else {
                continue;
            };
            if held.get(name.as_str()) != Some(&len) {
                damaged.push(name.clone());
            }
        }
        // The next pack after the one read last, by name, starting over
        // past the last.
        let key = self.store.to_string();
        let after = (lock(&self.shared.turns).get(&key).cloned()).unwrap_or_default();
        let next = (needed.range::<String, _>((Bound::Excluded(&after), Bound::Unbounded)))
            .chain(needed.iter())
            .find(|(name, _)| !damaged.contains(name));
        let Some((name, (n, _))) = next else {
            return Ok(damaged);
        };
        lock(&self.shared.turns).insert(key, name.clone());
        let pack_name = PackName::new(name.as_str())?;
        let Some(bytes) = store.get(&pack_name)? else {
            // Gone meanwhile: the names check finds it.
            return Ok(damaged);
        };
        // The hash the Store was given, kept by the Vault; read from the
        // Vault's pack only when it was first given out before hashes were.
        let vault = &self.shared.vault;
        let given = match lock(vault).given_hash(*n) {
            Ok(Some(given)) => Ok(given),
            Ok(None) => lock(vault).pack(*n).map(|pack| pack.hash()),
            Err(e) => Err(e),
        };
        match given {
            Ok(given) if *blake3::hash(&bytes).as_bytes() != given => damaged.push(name.clone()),
            Ok(_) => {}
            Err(e) => eprintln!("fridrive-agent: cannot check pack {name}: {e}"),
        }
        Ok(damaged)
    }

    /// The length of the Vault's closed pack `n`, found once.
    fn pack_len(&mut self, n: u32) -> Option<u64> {
        if !self.lens.contains_key(&n) {
            let len = lock(&self.shared.vault).pack_len(n).ok()?;
            self.lens.insert(n, len);
        }
        self.lens.get(&n).copied()
    }

    /// The numbers and names of every pack of this Vault holding a chunk of
    /// `copy`'s Version, own and transit alike, so whichever of them a
    /// Store holds is checked; found in the Vault once per Version, and
    /// again after the Vault stored a new chunk while it held a chunk of
    /// it in no pack (`unplaced`): such a Version, as one another Vault wrote
    /// to a Store, needs packs besides these, or has none here.
    /// `None` when the Vault cannot tell.
    fn pack_names(&mut self, copy: &Placement) -> Option<&[(u32, String)]> {
        if !self.names_of.contains_key(&copy.version) {
            let versions = self.shared.catalog.read(Versions(copy.file)).ok()?;
            let version = vault_version(&versions, copy.version).ok()?;
            let vault = lock(&self.shared.vault);
            let places = vault.places(&version).ok()?;
            if places.iter().any(Vec::is_empty) {
                self.unplaced.insert(copy.version);
            }
            let mut packs: Vec<u32> = Vec::new();
            for n in places.into_iter().flatten() {
                if !packs.contains(&n) {
                    packs.push(n);
                }
            }
            let names = (packs.into_iter())
                .map(|n| (n, vault.pack_name(n)))
                .collect();
            self.names_of.insert(copy.version, names);
        }
        self.names_of.get(&copy.version).map(Vec::as_slice)
    }
}

/// The wait before a Store is checked again after a check that left Copies in
/// doubt, which they have been for `lasted`: seven times as long, so 1 and 8
/// minutes, 1 and 9 hours after it began for a `retry` of a minute, and no
/// sooner than `retry` nor later than `every`. Each such check reads every
/// Catalog Copy of other Vaults there.
fn unsure_wait(lasted: Duration, retry: Duration, every: Duration) -> Duration {
    (lasted * 7).max(retry).min(every)
}

fn hex(id: &[u8; 16]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

/// The wait before a damaged pack is mended, or one that cannot be read
/// forgotten from, again, given the last one while it keeps failing:
/// `retry`, then twice the last, up to `MEND_AT_MOST`.
fn backoff(last: Option<Duration>, retry: Duration) -> Duration {
    last.map_or(retry, |last| last * 2).min(MEND_AT_MOST)
}

/// The wait after the Catalog failed, given the last one while it keeps
/// failing: `CATALOG_RETRY`, then twice the last, up to `retry`. A Catalog
/// busy a moment is soon written; one that stays unwritable, as on a full
/// disk, is not tried, nor a Store listed for it, every second.
fn catalog_backoff(last: Option<Duration>, retry: Duration) -> Duration {
    last.map_or(CATALOG_RETRY, |last| last * 2).min(retry)
}

/// How long until something done every `every`, last done `at`, is due
/// again; zero when it is, or was never done.
fn due(at: Option<Instant>, every: Duration) -> Duration {
    at.map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed()))
}

/// The local-disk Store `id` of `library`, in the folder `path`.
pub(crate) fn local_disk(library: &str, id: StoreId, path: PathBuf) -> LocalDisk {
    LocalDisk::open(path, &marker(library, id))
}

/// Says in the log each pack `forgot` found changed since it was first
/// given out, could not read whole, or, not given out yet, holding a
/// chunk that does not decrypt, which the Vault keeps as it is
/// rather than rewrite: its damage never goes into a new pack, and Stores
/// keep their copies. Each pack it could not check or read now is said too.
/// One `said`, what the try before found, names alike is not said again.
fn say_damaged(forgot: &fridrive_vault::Forgot, said: &fridrive_vault::Forgot) {
    for n in forgot.damaged.iter().filter(|n| !said.damaged.contains(n)) {
        eprintln!(
            "fridrive-agent: pack {n} in the Vault has changed since it was first given out, \
             cannot be read whole, or, not given out yet, holds a chunk that does not \
             decrypt, so it is kept as it is and not rewritten; Stores keep their copies of it"
        );
    }
    for n in forgot.unread.iter().filter(|n| !said.unread.contains(n)) {
        eprintln!(
            "fridrive-agent: pack {n} in the Vault cannot be read now, so it is left as it is \
             and tried again later"
        );
    }
    for n in (forgot.unchecked.iter()).filter(|n| !said.unchecked.contains(n)) {
        eprintln!(
            "fridrive-agent: pack {n} in the Vault may have been given out before the Vault \
             kept hashes, so whether it is whole cannot be told; it is kept as it is and not \
             rewritten, which costs space"
        );
    }
}

/// Says a use of `version`'s Copy in `vault` failed, so the Mover looks
/// whether it is lost at its next look at the disks (`lose_doubted`). Not
/// kept, it is found at the next try to mend.
pub(crate) fn doubt(vault: &Vault, version: VersionId) {
    if let Err(e) = vault.doubt(version.0) {
        eprintln!("fridrive-agent: cannot keep that Version {version} may be damaged: {e}");
    }
}

/// What the Vault needs to find the packs of `version`, one of `versions`.
fn vault_version(
    versions: &[fridrive_catalog::Version],
    version: VersionId,
) -> Result<fridrive_vault::Version, String> {
    let recorded = versions
        .iter()
        .find(|v| v.version == version)
        .ok_or("the Catalog has no such Version")?;
    serde_json::from_slice(&recorded.content).map_err(|e| e.to_string())
}

/// What is kept as JSON at `path`; the default when it cannot be read.
fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

/// The pack each Store's checks read last, as kept at `path`; none when
/// it cannot be read, so the turn starts over.
fn read_turns(path: &Path) -> HashMap<String, String> {
    std::fs::read(path)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

/// When each Proton Store was last checked, as kept at `path`; none when it
/// cannot be read, so each is due a check's time from now.
fn read_checks(path: &Path) -> HashMap<String, u64> {
    std::fs::read(path)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

/// Writes `value` to `path` as JSON, whole or not at all.
fn write_json(path: &Path, value: &impl serde::Serialize) {
    if let Ok(json) = serde_json::to_vec(value) {
        let _ = crate::durable::write(path, &json);
    }
}

/// The next multiple of `every` since the Unix epoch: when the pack being
/// filled closes. Now, when `every` is zero. Never more than `every` away,
/// whatever the wall clock says.
pub(crate) fn next_close(every: Duration) -> Instant {
    let every_ms = every.as_millis();
    if every_ms == 0 {
        return Instant::now();
    }
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let left = every_ms - since % every_ms;
    Instant::now() + Duration::from_millis(left as u64)
}

/// Milliseconds since the Unix epoch, as the Catalog's clock gives them.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_that_stays_as_it_is_is_tried_less_and_less_often_up_to_an_hour() {
        let minutes = |m: u64| Duration::from_secs(60 * m);
        let mut last = None;
        let waits: Vec<Duration> = (0..8)
            .map(|_| *last.insert(backoff(last, minutes(1))))
            .collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60].map(minutes));
    }

    #[test]
    fn copies_in_doubt_are_checked_again_a_few_times_in_the_first_day() {
        let minutes = |m: u64| Duration::from_secs(60 * m);
        let mut at = Duration::ZERO;
        let checks: Vec<Duration> = (0..5)
            .map(|_| {
                at += unsure_wait(at, minutes(1), minutes(24 * 60));
                at
            })
            .collect();
        let day = 24 * 60;
        assert_eq!(checks, [1, 8, 64, 512, 512 + day].map(minutes));
        // Never less often than a disk is checked anyway.
        assert_eq!(
            unsure_wait(minutes(5), minutes(1), minutes(10)),
            minutes(10)
        );
    }

    #[test]
    fn a_wait_gone_by_with_nothing_damaged_never_makes_every_round_look_again() {
        let now = Instant::now();
        let past = now - Duration::from_secs(5);
        let soon = now + Duration::from_secs(5);
        let s = Duration::from_secs;
        // Nothing waits: no wait, however the last one stands.
        assert_eq!(
            mend_schedule(Some(past), None, now, false, false),
            Schedule::Idle
        );
        assert_eq!(
            mend_schedule(Some(soon), None, now, false, true),
            Schedule::Idle
        );
        assert_eq!(mend_schedule(None, None, now, false, false), Schedule::Idle);
        // Something waits: now once the wait is over, or there was none.
        assert_eq!(
            mend_schedule(Some(past), None, now, true, false),
            Schedule::Now
        );
        assert_eq!(mend_schedule(None, None, now, true, false), Schedule::Now);
        assert_eq!(
            mend_schedule(Some(soon), None, now, true, false),
            Schedule::Later(s(5))
        );
        // A pack newly found damaged does not wait for the backoff.
        assert_eq!(
            mend_schedule(Some(soon), None, now, true, true),
            Schedule::Now
        );
    }

    #[test]
    fn packs_left_unmended_are_read_again_on_time_and_never_shorten_a_wait_to_nothing() {
        let now = Instant::now();
        let past = now - Duration::from_secs(5);
        let soon = now + Duration::from_secs(5);
        let later = now + Duration::from_secs(50);
        let s = Duration::from_secs;
        // Due, whatever the backoff of the packs still waiting.
        assert_eq!(
            mend_schedule(Some(later), Some(past), now, true, false),
            Schedule::Now
        );
        assert_eq!(
            mend_schedule(None, Some(past), now, false, false),
            Schedule::Now
        );
        // Not due: the sooner of the two, never nothing.
        assert_eq!(
            mend_schedule(Some(later), Some(soon), now, true, false),
            Schedule::Later(s(5))
        );
        assert_eq!(
            mend_schedule(Some(soon), Some(later), now, true, false),
            Schedule::Later(s(5))
        );
        assert_eq!(
            mend_schedule(None, Some(later), now, false, false),
            Schedule::Later(s(50))
        );
        // A backoff left from packs no longer waiting counts for nothing.
        assert_eq!(
            mend_schedule(Some(soon), Some(later), now, false, false),
            Schedule::Later(s(50))
        );
    }
}
