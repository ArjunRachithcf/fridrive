//! A Store used as a mailbox: the Link between two Devices that cannot
//! reach each other directly or through a relay (`Links::unreached`).
//! They leave each other letters of Catalog changes in a Proton Drive Store
//! both reach, so the Library still converges. A Version's contents need
//! no letter: its Copies are in the Store already, and `get` reads them
//! there (see `get`). See ADR 0014.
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
//! Device reaches it.
//!
//! # Letters
//!
//! A letter is a pack sealed under the Library key and bound to its name
//! (`Pack::seal`), like a Catalog Copy, so a Store sees nothing in it, and
//! a letter moved, cut or changed does not open. Inside, it is signed by
//! the key of the Device that wrote it, over its name and contents, so it
//! is known to come from that Device and not from another holder of the
//! Library key (the Recovery phrase, a Device removed). It holds who wrote
//! it and to whom, the writer's Frontier, whether the writer asks to be
//! told what the reader holds, and changes the reader lacks; it is padded
//! as a Catalog Copy's changes are (ADR 0012), and is at most one pack:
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
//! while some Device is unreached, once more after (and once when the Agent
//! starts), this Device lists each mailbox Store once and:
//!
//! 1. takes in every letter for it, then moves it to the Store's trash.
//!    One that does not open, is for another Device or is not signed by
//!    the Device it names is trashed unread; one from a Device the Catalog
//!    does not list (yet) is left until the Devices change. Letters from a
//!    Device removed are taken in, and `merge` takes in or refuses their
//!    changes as over a Link (ADR 0010);
//! 2. writes each unreached Device a letter when there are changes it
//!    lacks that no letter carried yet, or when its own letter needs an
//!    answer: it carried something this Device lacked (whether taken in or
//!    held back, as when a letter between was lost), or asked. So each
//!    change goes out once while the other Device is away, however long,
//!    and nothing more is written until it answers; its answer says what
//!    it holds, and the next letter carries whatever it still lacks. With
//!    nothing known of what it holds (since the Agent started, no letter
//!    and no sync level with it), the one letter is a question;
//! 3. moves to the trash its own letters to Devices no longer in the
//!    Library, and to Devices it has synced level with directly since, so
//!    no letter outlives the outage it was for.
//!
//! A letter read twice, as one restored from the trash, changes nothing:
//! the changes are signed and taken in once, and an older Frontier only
//! makes the next letter carry more.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::Signer;
use fridrive_catalog::{
    Catalog, DeviceId, Devices, Frontier, OpBatch, Removed, StoreId, StoreKind, Stores,
};
use fridrive_protocol::proton_cli;
use fridrive_store::{Listed, PackName, ProtonDrive, Store, padded};
use fridrive_vault::{Pack, SEALED_LIMIT};
use tokio::sync::watch;

use crate::backoff::Retries;
use crate::library::library_id;
use crate::link::Links;
use crate::mover::{ms_from_env, next_close};
use crate::reached::marker;

/// How often letters are read and written while a Device is unreached.
/// `FRIDRIVE_MAIL_MS` overrides it.
const MAIL_EVERY: Duration = Duration::from_secs(5 * 60);
const PREFIX: &str = "mail-";
const MAGIC: &[u8] = b"fridrive letter 1\n";
/// What a letter's signature covers before its name and contents.
const SIGNED: &[u8] = b"fridrive letter 1 signed\0";
/// The most bytes of changes one letter carries; the rest go in the next
/// ones.
const LETTER_OPS: usize = SEALED_LIMIT as usize - (1 << 20);

/// Reads and writes letters until `stop` says the Library closes.
#[allow(clippy::too_many_arguments)] // each is a part of the Library
pub fn start(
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
        catalog,
        links,
        device,
        device_key,
        library,
        library_key,
        retries,
        peers: HashMap::new(),
        reached: HashSet::new(),
        refused: HashSet::new(),
        unknown: HashSet::new(),
        devices: BTreeSet::new(),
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
    catalog: Arc<Catalog>,
    links: Links,
    device: DeviceId,
    device_key: [u8; 32],
    library: String,
    library_key: [u8; 32],
    retries: Arc<Retries>,
    /// What is known of each unreached Device.
    peers: HashMap<DeviceId, Peer>,
    /// Other Devices' Proton Stores whose marker this Device's CLI read.
    reached: HashSet<StoreId>,
    /// Letters this Agent could not take in, so they are not fetched again
    /// while it runs: ones the trash did not take, and ones `merge` failed
    /// on.
    refused: HashSet<PackName>,
    /// Letters from a Device the Catalog does not list, left until
    /// `devices` changes.
    unknown: HashSet<PackName>,
    /// The Devices the Catalog listed at the last round.
    devices: BTreeSet<DeviceId>,
    /// Why each Store failed last, so each failure is logged once.
    failed: HashMap<StoreId, String>,
    /// Whether the next round runs even with no Device unreached.
    apart: bool,
}

/// What is known of one unreached Device.
#[derive(Default)]
struct Peer {
    /// What it holds at least: the Frontier in its last letter, or this
    /// Catalog's when they were last level.
    holds: Option<Frontier>,
    /// What it holds once it takes in every letter written to it since
    /// `holds`; the next letter carries the changes after it.
    sent: Option<Frontier>,
    /// Whether its last letter needs an answer.
    answer: bool,
    /// Whether this Device asked it what it holds, knowing nothing.
    asked: bool,
}

/// One letter, opened.
struct Letter {
    from: DeviceId,
    to: DeviceId,
    frontier: Frontier,
    /// Whether the writer asks to be told what the reader holds.
    asks: bool,
    ops: OpBatch,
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
        let listed: BTreeSet<DeviceId> = devices.iter().copied().collect();
        if listed != self.devices {
            self.unknown.clear();
            self.devices = listed;
        }
        let unreached: Vec<DeviceId> = (self.links.unreached().into_iter())
            .filter(|d| *d != self.device && devices.contains(d))
            .collect();
        self.peers.retain(|d, _| unreached.contains(d));
        // Once every Device is reached again, one more round takes in the
        // letters still waiting and clears away this Device's own.
        if unreached.is_empty() && !std::mem::take(&mut self.apart) {
            return;
        }
        self.apart = !unreached.is_empty();
        for &device in &unreached {
            self.peers.entry(device).or_insert_with(|| Peer {
                holds: self.links.level_with(device),
                ..Peer::default()
            });
        }
        let stores = self.stores().await;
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
                    self.reached.remove(&id);
                    self.store_failed(id, &e);
                }
            }
        }
        // 1. The letters for this Device.
        for (id, store, listed) in &lists {
            for name in names(listed, |to, _| to == mine) {
                if self.refused.contains(&name) || self.unknown.contains(&name) {
                    continue;
                }
                let got = blocking(store.clone(), {
                    let name = name.clone();
                    move |s| s.get(&name)
                })
                .await;
                let bytes = match got {
                    Ok(Some(bytes)) => bytes,
                    // Taken in from another Store already, or gone.
                    Ok(None) => continue,
                    Err(e) => {
                        self.store_failed(*id, &e.to_string());
                        break;
                    }
                };
                let letter = open(&self.library_key, &name, &bytes).and_then(|l| {
                    match l.to == self.device {
                        true => Ok(l),
                        false => Err("it is for another Device".into()),
                    }
                });
                let letter = match letter {
                    Ok(letter) => letter,
                    Err(why) => {
                        // Under this Device's tag, yet no letter it can
                        // read: put aside, never read again.
                        eprintln!(
                            "fridrive-agent: letter {name} in Store {id} put in the trash unread: {why}"
                        );
                        self.trash(*id, store, &name).await;
                        continue;
                    }
                };
                if !devices.contains(&letter.from) && !removed.contains(&letter.from) {
                    eprintln!(
                        "fridrive-agent: letter {name} in Store {id} is from Device {}, \
                         which this Catalog does not list yet; left for now",
                        letter.from
                    );
                    self.unknown.insert(name);
                    continue;
                }
                let before = self.catalog.frontier().ok();
                let news = before.is_none_or(|before| before.lacks(&letter.ops) > 0);
                let report = match self.catalog.merge(letter.ops).await {
                    Ok(report) => report,
                    Err(e) => {
                        eprintln!("fridrive-agent: cannot take in letter {name}: {e}");
                        self.refused.insert(name);
                        continue;
                    }
                };
                if report.forged > 0 || !report.held_back.is_empty() {
                    eprintln!(
                        "fridrive-agent: changes from Device {} not taken in: {report:?}",
                        letter.from
                    );
                }
                if let Some(peer) = self.peers.get_mut(&letter.from) {
                    // A letter older than one already taken in, as one given
                    // back from the trash, says nothing of what it holds now.
                    let older = (peer.holds.as_ref()).is_some_and(|holds| {
                        holds.includes(&letter.frontier) && !letter.frontier.includes(holds)
                    });
                    if !older {
                        peer.holds = Some(letter.frontier);
                        peer.sent = None;
                    }
                    peer.answer |= news || letter.asks;
                }
                self.trash(*id, store, &name).await;
            }
        }
        if lists.is_empty() {
            return;
        }
        // 2. A letter to each unreached Device that needs one.
        for &to in &unreached {
            if let Err(e) = self.write(to, &lists).await {
                eprintln!("fridrive-agent: cannot write to Device {to}: {e}");
            }
        }
        // 3. Its own letters to Devices no longer in the Library, or
        // synced level with directly since.
        let waiting: HashSet<String> = (devices.iter())
            .filter(|d| unreached.contains(d) || self.links.level_with(**d).is_none())
            .map(|d| tag(&self.library_key, *d))
            .collect();
        for (id, store, listed) in &lists {
            for name in names(listed, |to, from| from == mine && !waiting.contains(to)) {
                self.trash(*id, store, &name).await;
            }
        }
    }

    /// Moves the letter `name` in `store` to its trash; one the trash does
    /// not take is not fetched again while this Agent runs.
    async fn trash(&mut self, id: StoreId, store: &Arc<ProtonDrive>, name: &PackName) {
        let gone = blocking(store.clone(), {
            let name = name.clone();
            move |s| s.delete(&name)
        })
        .await;
        if let Err(e) = gone {
            self.refused.insert(name.clone());
            self.store_failed(id, &e);
        }
    }

    /// Writes `to` a letter, in every Store of `lists`, when it lacks
    /// changes no letter carried yet or its last letter needs an answer.
    async fn write(
        &mut self,
        to: DeviceId,
        lists: &[(StoreId, Arc<ProtonDrive>, Vec<Listed>)],
    ) -> Result<(), String> {
        let peer = self.peers.entry(to).or_default();
        // Taken first, so the changes read after it hold every one it names.
        let ours = self.catalog.frontier().map_err(|e| e.to_string())?;
        let (ops, covers, asks) = match peer.sent.as_ref().or(peer.holds.as_ref()) {
            // Nothing known of what it holds: ask, once.
            None if peer.asked => return Ok(()),
            None => (OpBatch::default(), None, true),
            Some(after) => {
                let ops = (self.catalog)
                    .ops_after_within(after, LETTER_OPS)
                    .map_err(|e| e.to_string())?;
                if after.lacks(&ops) == 0 && !peer.answer {
                    return Ok(());
                }
                let covers = after.with(&ops);
                (ops, Some(covers), false)
            }
        };
        let letter = Letter {
            from: self.device,
            to,
            frontier: ours,
            asks,
            ops,
        };
        let pack = seal(&self.library_key, &self.device_key, &letter)?;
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
        let peer = self.peers.entry(to).or_default();
        if covers.is_some() {
            peer.sent = covers;
        }
        peer.answer = false;
        peer.asked |= asks;
        Ok(())
    }

    /// Every Proton Drive Store this Device's CLI reaches now.
    async fn stores(&mut self) -> Vec<(StoreId, Arc<ProtonDrive>)> {
        let records = match self.catalog.read(Stores) {
            Ok(records) => records,
            Err(e) => {
                eprintln!("fridrive-agent: cannot read the Stores to use as a mailbox: {e}");
                return Vec::new();
            }
        };
        let mut stores = Vec::new();
        for record in records {
            let StoreKind::Proton { device, folder } = record.kind else {
                continue;
            };
            let id = record.store;
            let store = Arc::new(ProtonDrive::open(
                proton_cli(),
                &folder,
                &marker(&self.library, id),
            ));
            if device == self.device {
                if self.retries.left(id).is_none() {
                    stores.push((id, store));
                }
                continue;
            }
            if !self.reached.contains(&id) {
                match blocking(store.clone(), |s| s.reach()).await {
                    Ok(()) => {
                        self.reached.insert(id);
                    }
                    Err(e) => {
                        self.store_failed(id, &e);
                        continue;
                    }
                }
            }
            stores.push((id, store));
        }
        stores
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
    let len = u64::from_le_bytes(take(8)?.try_into().expect("8 bytes"));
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

    #[test]
    fn a_letter_signed_by_another_device_than_it_names_is_refused() {
        // B's key signs a letter that says it is from A.
        let pack = seal(&LIBRARY, &B, &letter(&A)).unwrap();
        let why = open(&LIBRARY, &name(&pack), pack.bytes()).err().unwrap();
        assert!(why.contains("not signed"), "{why}");
    }
}
