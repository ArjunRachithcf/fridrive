//! A Store used as a mailbox: the Link between two Devices that cannot
//! reach each other directly or through a relay (`Links::unreached`).
//! They leave each other letters of Catalog changes in a Proton Drive Store
//! both reach, so the Library still converges. A Version's contents need
//! no letter: its Copies are in the Store already, and `get` reads them
//! there (see `get`). What a letter says and when one is written is
//! `exchange`'s; this module carries letters. See ADR 0014.
//!
//! # Which Stores
//!
//! Every Proton Drive Store of the Library this Device's Proton Drive CLI
//! reaches: its own, and another Device's when the CLI is signed in to the
//! same account, which its folder's marker shows (it is checked once each
//! time the Agent starts, and again after a listing fails). A letter goes
//! to each of them, since this Device cannot tell which ones the other
//! Device reaches; one this Device's Mover leaves out for failing (see
//! `backoff`) is left out here too. A disk is never a mailbox: only one
//! Device reaches it. Nor is a Store a recovered Device has yet to take
//! over (see `takeover`): it writes nothing there until the code is
//! confirmed.
//!
//! # Letters
//!
//! A letter is a pack sealed under the Library key and bound to its name
//! (`Pack::seal`), like a Catalog Copy, so a Store sees nothing in it, and
//! a letter moved, cut or changed does not open. Inside, it is signed by
//! the key of the Device that wrote it, over its name and contents, so it
//! is known to come from that Device and not from another holder of the
//! Library key (the Recovery phrase, a Device removed). It is padded as a
//! Catalog Copy's changes are (ADR 0012), and is at most one pack:
//!
//! ```text
//! mail-<to>-<from>-<random>
//! ```
//!
//! `<to>` and `<from>` are tags: a keyed hash of each Device's key under a
//! key from the Library key, so a Store sees only that some letters go
//! between some pairs, not which Devices, and a Device finds the letters
//! for it, and the ones it wrote, by name alone. `<random>` makes every
//! name new, as a pack is never replaced.
//!
//! # A round
//!
//! Every `MAIL_EVERY` since the Unix epoch, as Catalog Copies are put,
//! while some Device is unreached, once more after, and once when the
//! Agent starts, this Device lists each mailbox Store once and:
//!
//! 1. takes in every letter for it, in the order they were written, then
//!    moves each to the Store's trash. One that does not open, is for
//!    another Device, is not signed by the Device it names, or is from a
//!    Device the Catalog does not list (yet) goes to the trash unread:
//!    the writer asks again later and sends it again (`exchange`). One
//!    `merge` fails on is tried again next round, and left alone for the
//!    rest of the run after `MERGE_TRIES`. Letters from a Device removed
//!    are taken in, and `merge` takes in or refuses their changes as over
//!    a Link (ADR 0010). A Device still joining (see `link`) leaves the
//!    letters from Devices other than the one it joins through for later;
//! 2. writes each unreached Device the letter `exchange` says is due;
//! 3. moves to the trash its own letters to Devices no longer in the
//!    Library, and to Devices it has synced level with directly since, so
//!    no letter outlives the outage it was for.
//!
//! The round after the last one with a Device unreached is done only once
//! it went through: a Store that failed to list, give a letter or take one
//! to the trash, a letter `merge` failed on that is to be tried again, or
//! a Store of this Device's left out for failing, or another Device's
//! Store reached earlier in this run and not now, makes another round
//! come, as a listing that fails while the other Device clears its letters
//! away would otherwise leave this Device's own in the Store. Another
//! Device's Store never reached is not waited for: it may be in another
//! Proton account. So a Store that fails for good (its folder gone, the
//! CLI signed out) has a round come every `MAIL_EVERY` until it works
//! again or the Agent restarts, starting the CLI once for each Store.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed25519_dalek::Signer;
use fridrive_catalog::{
    Catalog, DeviceId, Devices, Frontier, OpBatch, Removed, StoreId, StoreKind, Stores,
};
use fridrive_protocol::proton_cli;
use fridrive_store::{Listed, PackName, ProtonDrive, Store, padded};
use fridrive_vault::{Pack, SEALED_LIMIT};
use tokio::sync::watch;

use crate::backoff::Retries;
use crate::exchange::{Exchange, Letter};
use crate::library::library_id;
use crate::link::Links;
use crate::mover::{ms_from_env, next_close};
use crate::reached::marker;

/// How often letters are read and written while a Device is unreached.
/// `FRIDRIVE_MAIL_MS` overrides it.
const MAIL_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long letters go unanswered before their writer asks again.
/// `FRIDRIVE_MAIL_RESEND_MS` overrides it.
const RESEND_AFTER: Duration = Duration::from_secs(6 * 60 * 60);
/// How many rounds a letter `merge` fails on is tried.
const MERGE_TRIES: u32 = 3;
const PREFIX: &str = "mail-";
const MAGIC: &[u8] = b"fridrive letter 1\n";
/// What a letter's signature covers before its name and contents.
const SIGNED: &[u8] = b"fridrive letter 1 signed\0";

/// Reads and writes letters until `stop` says the Library closes; the
/// last run of letters is kept in `home`.
#[allow(clippy::too_many_arguments)] // each is a part of the Library
pub fn start(
    home: &std::path::Path,
    catalog: Arc<Catalog>,
    links: Links,
    device: DeviceId,
    device_key: [u8; 32],
    library: String,
    library_key: [u8; 32],
    retries: Arc<Retries>,
    mut stop: watch::Receiver<bool>,
) {
    let every = ms_from_env("FRIDRIVE_MAIL_MS", MAIL_EVERY);
    let mut mailbox = Mailbox {
        home: home.to_owned(),
        catalog,
        links,
        device,
        device_key,
        library,
        library_key,
        retries,
        exchange: Exchange::new(
            ms_from_env("FRIDRIVE_MAIL_RESEND_MS", RESEND_AFTER),
            Some(home.join("mailbox-run")),
        ),
        reached: HashSet::new(),
        used: HashSet::new(),
        tries: HashMap::new(),
        failed: HashMap::new(),
        // So the first round takes in, or clears away, what an earlier run
        // left.
        apart: true,
    };
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next_close(every).into()) => {}
                _ = stop.changed() => return,
            }
            // Dropped midway when the Library closes: the Store calls
            // under way hold no part of it.
            tokio::select! {
                () = mailbox.round() => {}
                _ = stop.changed() => return,
            }
            if every.is_zero() {
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(50)) => {}
                    _ = stop.changed() => return,
                }
            }
        }
    });
}

struct Mailbox {
    /// Where a recovered Library keeps the Proton Stores it takes over
    /// once their code is confirmed: never used before (`takeover`).
    home: std::path::PathBuf,
    catalog: Arc<Catalog>,
    links: Links,
    device: DeviceId,
    device_key: [u8; 32],
    library: String,
    library_key: [u8; 32],
    retries: Arc<Retries>,
    exchange: Exchange,
    /// Other Devices' Proton Stores whose marker this Device's CLI read.
    reached: HashSet<StoreId>,
    /// Other Devices' Proton Stores this Device's CLI reached since the
    /// Agent started, and so may hold its letters.
    used: HashSet<StoreId>,
    /// How many rounds each letter `merge` failed on was tried.
    tries: HashMap<PackName, u32>,
    /// Why each Store failed last, so each failure is logged once.
    failed: HashMap<StoreId, String>,
    /// Whether the next round runs even with no Device unreached: one
    /// was in the last round, or that round did not go through.
    apart: bool,
}

/// A letter for this Device, found in a Store and opened.
struct Found {
    id: StoreId,
    store: Arc<ProtonDrive>,
    name: PackName,
    letter: Letter,
}

impl Mailbox {
    /// One round. A Device that stopped writing runs it too, as it still
    /// syncs over a Link (ADR 0010): it takes in the others' changes and
    /// gives them its own.
    async fn round(&mut self) {
        let (Ok(devices), Ok(removed)) = (self.catalog.read(Devices), self.catalog.read(Removed))
        else {
            eprintln!("fridrive-agent: cannot read the Devices to write to");
            return;
        };
        let others: BTreeSet<DeviceId> = (devices.iter().copied())
            .filter(|d| *d != self.device)
            .collect();
        self.exchange.keep_only(&others);
        for &device in &others {
            self.exchange.level(device, self.links.level_with(device));
        }
        let unreached: Vec<DeviceId> = (self.links.unreached().into_iter())
            .filter(|d| others.contains(d))
            .collect();
        // Once every Device is reached again, one more round takes in the
        // letters still waiting and clears away this Device's own.
        if unreached.is_empty() && !std::mem::take(&mut self.apart) {
            return;
        }
        // Whether this round went through, so no other is needed.
        let (stores, mut done) = self.stores().await;
        let mine = tag(&self.library_key, self.device);
        let mut lists = Vec::new();
        for (id, store) in stores {
            let listed = blocking(store.clone(), |s| s.list()).await;
            match listed {
                Ok(listed) => {
                    self.failed.remove(&id);
                    lists.push((id, store, listed));
                }
                Err(e) => {
                    done = false;
                    self.reached.remove(&id);
                    self.store_failed(id, &e);
                }
            }
        }
        // 1. The letters for this Device, in the order they were written.
        // While it joins, only those from the Device it joins through: the
        // others' wait in the Store, as any of them may be removed by
        // changes still to come (ADR 0010; see `link`).
        let joining = (self.links.joining()).map(|by| tag(&self.library_key, by));
        let mut found = Vec::new();
        for (id, store, listed) in &lists {
            let picked =
                |to: &str, from: &str| to == mine && joining.as_ref().is_none_or(|by| from == by);
            for name in names(listed, picked) {
                if self.tries.get(&name).is_some_and(|&n| n >= MERGE_TRIES) {
                    continue;
                }
                let got = blocking(store.clone(), {
                    let name = name.clone();
                    move |s| s.get(&name)
                })
                .await;
                let bytes = match got {
                    Ok(Some(bytes)) => bytes,
                    // Gone since the listing.
                    Ok(None) => continue,
                    Err(e) => {
                        done = false;
                        self.store_failed(*id, &e);
                        break;
                    }
                };
                let letter = open(&self.library_key, &name, &bytes)
                    .inspect(|l| {
                        // It may hold a change the Catalog lacks (ADR 0027).
                        if !devices.contains(&l.from) && !removed.contains(&l.from) {
                            self.links.heard_from(l.from);
                        }
                    })
                    .and_then(|l| match l.to == self.device {
                        true => Ok(l),
                        false => Err("it is for another Device".into()),
                    })
                    .and_then(
                        |l| match devices.contains(&l.from) || removed.contains(&l.from) {
                            true => Ok(l),
                            false => {
                                Err(format!("it is from Device {}, not in this Library", l.from))
                            }
                        },
                    );
                match letter {
                    Ok(letter) => found.push(Found {
                        id: *id,
                        store: store.clone(),
                        name,
                        letter,
                    }),
                    Err(why) => {
                        eprintln!(
                            "fridrive-agent: letter {name} in Store {id} put in the trash \
                             unread: {why}"
                        );
                        done &= self.trash(*id, store, &name).await;
                    }
                }
            }
        }
        found.sort_by_key(|f| (f.letter.from, f.letter.run, f.letter.n));
        for Found {
            id,
            store,
            name,
            letter,
        } in found
        {
            let from = letter.from;
            let made_by = letter.ops.0.iter().map(|op| op.device()).collect();
            match self.exchange.take(&self.catalog, letter).await {
                Ok(report) => {
                    self.links.merged(made_by, &report);
                    if report.forged > 0 || !report.held_back.is_empty() {
                        eprintln!(
                            "fridrive-agent: changes from Device {from} not taken in: {report:?}"
                        );
                    }
                    self.tries.remove(&name);
                    done &= self.trash(id, &store, &name).await;
                }
                Err(e) => {
                    eprintln!("fridrive-agent: cannot take in letter {name}: {e}");
                    let tries = self.tries.entry(name).or_default();
                    *tries += 1;
                    done &= *tries >= MERGE_TRIES;
                }
            }
        }
        self.apart = !unreached.is_empty() || !done;
        if lists.is_empty() {
            return;
        }
        // 2. The letter due to each unreached Device.
        for &to in &unreached {
            if let Err(e) = self.write(to, &lists).await {
                eprintln!("fridrive-agent: cannot write to Device {to}: {e}");
            }
        }
        // 3. Its own letters to Devices no longer in the Library, or
        // synced level with directly since.
        let waiting: HashSet<String> = (others.iter())
            .filter(|d| unreached.contains(d) || self.links.level_with(**d).is_none())
            .map(|d| tag(&self.library_key, *d))
            .collect();
        for (id, store, listed) in &lists {
            for name in names(listed, |to, from| from == mine && !waiting.contains(to)) {
                if !self.trash(*id, store, &name).await {
                    self.apart = true;
                }
            }
        }
    }

    /// Moves the letter `name` in `store` to its trash; whether it did.
    async fn trash(&mut self, id: StoreId, store: &Arc<ProtonDrive>, name: &PackName) -> bool {
        let gone = blocking(store.clone(), {
            let name = name.clone();
            move |s| s.delete(&name)
        })
        .await;
        match gone {
            Ok(()) => true,
            Err(e) => {
                self.store_failed(id, &e);
                false
            }
        }
    }

    /// Writes `to` the letter due to it, if any, in every Store of `lists`.
    async fn write(
        &mut self,
        to: DeviceId,
        lists: &[(StoreId, Arc<ProtonDrive>, Vec<Listed>)],
    ) -> Result<(), String> {
        let now = Instant::now();
        let Some(mut out) = self.exchange.letter(&self.catalog, self.device, to, now)? else {
            return Ok(());
        };
        self.exchange.number(&mut out);
        let pack = seal(&self.library_key, &self.device_key, &out.letter)?;
        let mut put = false;
        let mut why = Vec::new();
        for (id, store, _) in lists {
            let pack = pack.clone();
            match blocking(store.clone(), move |s| s.put(&pack)).await {
                Ok(()) => put = true,
                Err(e) => why.push(format!("Store {id}: {e}")),
            }
        }
        if !put {
            return Err(why.join("; "));
        }
        self.exchange.wrote(out, now);
        Ok(())
    }

    /// Every Proton Drive Store this Device's CLI reaches now, and whether
    /// none was left out for failing that may hold this Device's letters:
    /// one of its own, or another Device's it reached before.
    async fn stores(&mut self) -> (Vec<(StoreId, Arc<ProtonDrive>)>, bool) {
        let records = match self.catalog.read(Stores) {
            Ok(records) => records,
            Err(e) => {
                eprintln!("fridrive-agent: cannot read the Stores to use as a mailbox: {e}");
                return (Vec::new(), false);
            }
        };
        let mut stores = Vec::new();
        let mut all = true;
        // A recovered Device writes to no Store it has yet to take over.
        let waiting = crate::takeover::waiting(&self.home);
        for record in records {
            let StoreKind::Proton { device, folder } = record.kind else {
                continue;
            };
            let id = record.store;
            // Not knowing which wait, none of another Device's is used.
            let held = match &waiting {
                Some(waiting) => waiting.contains(&id),
                None => device != self.device,
            };
            if held {
                continue;
            }
            let store = Arc::new(ProtonDrive::open(
                proton_cli(),
                &folder,
                &marker(&self.library, id),
            ));
            if device == self.device {
                match self.retries.left(id) {
                    None => stores.push((id, store)),
                    Some(_) => all = false,
                }
                continue;
            }
            if !self.reached.contains(&id) {
                match blocking(store.clone(), |s| s.reach()).await {
                    Ok(()) => {
                        self.reached.insert(id);
                        self.used.insert(id);
                    }
                    Err(e) => {
                        all &= !self.used.contains(&id);
                        self.store_failed(id, &e);
                        continue;
                    }
                }
            }
            stores.push((id, store));
        }
        (stores, all)
    }

    fn store_failed(&mut self, store: StoreId, why: &str) {
        if self.failed.get(&store).map(String::as_str) != Some(why) {
            eprintln!("fridrive-agent: cannot use Store {store} as a mailbox: {why}");
            self.failed.insert(store, why.to_owned());
        }
    }
}

/// Runs `f` on `store` off the async threads: every Proton Drive call
/// starts its CLI and waits for it.
async fn blocking<T: Send + 'static, E: std::fmt::Display>(
    store: Arc<ProtonDrive>,
    f: impl FnOnce(&ProtonDrive) -> Result<T, E> + Send + 'static,
) -> Result<T, String> {
    match tokio::task::spawn_blocking(move || f(&store).map_err(|e| e.to_string())).await {
        Ok(done) => done,
        Err(e) => Err(e.to_string()),
    }
}

/// The names of letters in `listed` whose tags (to, from) `pick` takes.
fn names(listed: &[Listed], pick: impl Fn(&str, &str) -> bool) -> Vec<PackName> {
    (listed.iter())
        .filter(|l| {
            let Some(rest) = l.name.as_str().strip_prefix(PREFIX) else {
                return false;
            };
            let mut parts = rest.split('-');
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some(to), Some(from), Some(_), None) => pick(to, from),
                _ => false,
            }
        })
        .map(|l| l.name.clone())
        .collect()
}

/// The changes of every letter in `store` that opens, whoever it is for,
/// each as a change log: one not taken in yet may hold changes its
/// writer's Catalog lost since (ADR 0027). Each is left where it is. A
/// letter that cannot be got is tried again at once, `LETTER_TRIES` times
/// in all, then fails the whole read: one passed over could hold the
/// change that matters.
pub(crate) fn every_letter(
    store: &dyn Store,
    library_key: &[u8; 32],
) -> fridrive_store::Result<Vec<Vec<u8>>> {
    let mut found = Vec::new();
    for name in names(&store.list()?, |_, _| true) {
        let mut tries = 1;
        let got = loop {
            match store.get(&name) {
                Err(_) if tries < LETTER_TRIES => tries += 1,
                got => break got?,
            }
        };
        if let Some(bytes) = got
            && let Ok(letter) = open(library_key, &name, &bytes)
        {
            found.push(letter.ops.to_bytes());
        }
    }
    Ok(found)
}

/// How many times `every_letter` tries to get each letter.
const LETTER_TRIES: u32 = 3;

/// The tag a letter's name gives `device` in this Library.
fn tag(library_key: &[u8; 32], device: DeviceId) -> String {
    let key = blake3::derive_key("fridrive 2026 mailbox tag", library_key);
    hex(&blake3::keyed_hash(&key, &device.0).as_bytes()[..8])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a letter's signature covers.
fn signed(library_key: &[u8; 32], name: &str, body: &[u8]) -> Vec<u8> {
    let mut signed = SIGNED.to_vec();
    signed.extend_from_slice(&library_id(library_key).0);
    signed.extend_from_slice(&(name.len() as u64).to_le_bytes());
    signed.extend_from_slice(name.as_bytes());
    signed.extend_from_slice(body);
    signed
}

/// `letter` as a pack, signed with `device_key` and sealed under
/// `library_key`, under a new name.
fn seal(library_key: &[u8; 32], device_key: &[u8; 32], letter: &Letter) -> Result<Pack, String> {
    let mut random = [0; 8];
    getrandom::fill(&mut random).map_err(|e| format!("no randomness available: {e}"))?;
    let name = format!(
        "{PREFIX}{}-{}-{}",
        tag(library_key, letter.to),
        tag(library_key, letter.from),
        hex(&random)
    );
    let frontier = letter.frontier.to_bytes();
    let ops = letter.ops.to_bytes();
    let mut body = letter.from.0.to_vec();
    body.extend_from_slice(&letter.to.0);
    body.push(u8::from(letter.asks));
    for n in [
        letter.run,
        letter.n,
        letter.read_run,
        letter.read,
        letter.seen,
    ] {
        body.extend_from_slice(&n.to_le_bytes());
    }
    body.extend_from_slice(&(frontier.len() as u64).to_le_bytes());
    body.extend_from_slice(&frontier);
    body.extend_from_slice(&(ops.len() as u64).to_le_bytes());
    body.extend_from_slice(&ops);
    let key = ed25519_dalek::SigningKey::from_bytes(device_key);
    let signature = key.sign(&signed(library_key, &name, &body));
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&signature.to_bytes());
    bytes.extend_from_slice(&body);
    bytes.resize(padded(bytes.len()).min(SEALED_LIMIT as usize), 0);
    Pack::seal(library_key, name, &bytes).map_err(|e| e.to_string())
}

/// The letter kept under `name`, from the bytes a Store gave: it must open
/// with the Library key under that name and be signed by the Device it
/// says wrote it.
fn open(library_key: &[u8; 32], name: &PackName, held: &[u8]) -> Result<Letter, String> {
    let bytes = Pack::unseal(library_key, name.as_str(), held).map_err(|e| e.to_string())?;
    let bad = || "it is not a letter FriDrive reads".to_owned();
    let rest = bytes.strip_prefix(MAGIC).ok_or_else(bad)?;
    let (signature, body) = rest.split_at_checked(64).ok_or_else(bad)?;
    let mut r = body;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let (taken, rest) = r.split_at_checked(n).ok_or_else(bad)?;
        r = rest;
        Ok(taken)
    };
    let from = DeviceId(take(32)?.try_into().expect("32 bytes"));
    let to = DeviceId(take(32)?.try_into().expect("32 bytes"));
    let asks = match take(1)?[0] {
        0 => false,
        1 => true,
        _ => return Err(bad()),
    };
    let mut number =
        || -> Result<u64, String> { Ok(u64::from_le_bytes(take(8)?.try_into().expect("8 bytes"))) };
    let (run, n, read_run, read, seen) = (number()?, number()?, number()?, number()?, number()?);
    let len = number()?;
    let frontier = take(usize::try_from(len).map_err(|_| bad())?)?;
    let frontier = Frontier::from_bytes(frontier).map_err(|_| bad())?;
    let len = u64::from_le_bytes(take(8)?.try_into().expect("8 bytes"));
    let ops = take(usize::try_from(len).map_err(|_| bad())?)?;
    let ops = OpBatch::from_bytes(ops).map_err(|_| bad())?;
    let used = body.len() - r.len();
    let signature = ed25519_dalek::Signature::from_bytes(signature.try_into().expect("64 bytes"));
    let signer = ed25519_dalek::VerifyingKey::from_bytes(&from.0).map_err(|_| bad())?;
    signer
        .verify_strict(
            &signed(library_key, name.as_str(), &body[..used]),
            &signature,
        )
        .map_err(|_| "it is not signed by the Device it names".to_owned())?;
    Ok(Letter {
        from,
        to,
        frontier,
        asks,
        run,
        n,
        read_run,
        read,
        seen,
        ops,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARY: [u8; 32] = [7; 32];
    const A: [u8; 32] = [1; 32];
    const B: [u8; 32] = [2; 32];

    fn device(key: &[u8; 32]) -> DeviceId {
        DeviceId(
            ed25519_dalek::SigningKey::from_bytes(key)
                .verifying_key()
                .to_bytes(),
        )
    }

    fn letter(from: &[u8; 32]) -> Letter {
        Letter {
            from: device(from),
            to: device(&B),
            frontier: Frontier::default(),
            asks: true,
            run: 7,
            n: 3,
            read_run: 5,
            read: 1,
            seen: 2,
            ops: OpBatch::default(),
        }
    }

    fn name(pack: &Pack) -> PackName {
        PackName::of(pack).unwrap()
    }

    #[test]
    fn a_letter_opens_under_its_name_with_the_library_key() {
        let pack = seal(&LIBRARY, &A, &letter(&A)).unwrap();
        let opened = open(&LIBRARY, &name(&pack), pack.bytes()).unwrap();
        assert_eq!((opened.from, opened.to), (device(&A), device(&B)));
        assert_eq!(opened.frontier, Frontier::default());
        assert!(opened.asks);
        let numbers = (
            opened.run,
            opened.n,
            opened.read_run,
            opened.read,
            opened.seen,
        );
        assert_eq!(numbers, (7, 3, 5, 1, 2));
        // Named by tags, never by the Devices' keys.
        let (to, from) = (tag(&LIBRARY, device(&B)), tag(&LIBRARY, device(&A)));
        assert!(pack.name().starts_with(&format!("mail-{to}-{from}-")));
        assert!(!pack.name().contains(&device(&A).to_string()[..16]));
        // Padded as a Catalog Copy's changes are.
        assert!(pack.bytes().len() >= 64 * 1024);
    }

    #[test]
    fn a_letter_moved_or_under_another_library_key_does_not_open() {
        let pack = seal(&LIBRARY, &A, &letter(&A)).unwrap();
        let other = seal(&LIBRARY, &A, &letter(&A)).unwrap();
        assert_ne!(pack.name(), other.name(), "every letter has a new name");
        assert!(open(&LIBRARY, &name(&other), pack.bytes()).is_err());
        assert!(open(&[8; 32], &name(&pack), pack.bytes()).is_err());
    }

    /// A Store whose first `.2` gets of each pack fail, as one cut off for
    /// a moment.
    #[derive(Default)]
    struct Flaky(
        fridrive_store::Fake,
        std::sync::Mutex<HashMap<PackName, u32>>,
        u32,
    );

    impl Store for Flaky {
        fn put(&self, pack: &Pack) -> fridrive_store::Result<()> {
            self.0.put(pack)
        }

        fn get(&self, name: &PackName) -> fridrive_store::Result<Option<Vec<u8>>> {
            let mut failed = self.1.lock().unwrap();
            let failed = failed.entry(name.clone()).or_default();
            *failed += 1;
            match *failed <= self.2 {
                true => Err(fridrive_store::Error::Failed("cut off".into())),
                false => self.0.get(name),
            }
        }

        fn delete(&self, name: &PackName) -> fridrive_store::Result<()> {
            self.0.delete(name)
        }

        fn list(&self) -> fridrive_store::Result<Vec<Listed>> {
            self.0.list()
        }
    }

    #[test]
    fn every_letter_reads_one_for_another_device_and_leaves_it_in_the_store() {
        let store = Flaky(Default::default(), Default::default(), 1);
        // From A to B: read by a Device that is neither.
        let pack = seal(&LIBRARY, &A, &letter(&A)).unwrap();
        store.put(&pack).unwrap();
        let read = every_letter(&store, &LIBRARY).unwrap();
        assert_eq!(read, vec![OpBatch::default().to_bytes()]);
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(store.0.get(&name(&pack)).unwrap().is_some());
        // Under another Library key, none opens.
        assert!(every_letter(&store, &[8; 32]).unwrap().is_empty());
    }

    #[test]
    fn every_letter_fails_while_a_letter_cannot_be_got() {
        let store = Flaky(Default::default(), Default::default(), LETTER_TRIES);
        store
            .put(&seal(&LIBRARY, &A, &letter(&A)).unwrap())
            .unwrap();
        assert!(every_letter(&store, &LIBRARY).is_err());
        // Got at the next read.
        assert_eq!(every_letter(&store, &LIBRARY).unwrap().len(), 1);
    }

    #[test]
    fn a_letter_signed_by_another_device_than_it_names_is_refused() {
        // B's key signs a letter that says it is from A.
        let pack = seal(&LIBRARY, &B, &letter(&A)).unwrap();
        let why = open(&LIBRARY, &name(&pack), pack.bytes()).err().unwrap();
        assert!(why.contains("not signed"), "{why}");
    }
}
