//! The Catalog's Copies: the Catalog, kept in a Store as encrypted packs
//! like any other, so a Library can be rebuilt from the Recovery phrase and
//! one Store alone.
//!
//! A Catalog Copy holds the Catalog's whole change log, as opaque bytes, and
//! the [`PackMap`] of the Vault that wrote it, without which no Device but
//! that Vault's could read the Copies of Versions in the Store. Each Vault
//! writes its own, so every Device reaching one Store (Proton, later) keeps
//! its own Catalog Copy there and no two ever write the same pack.
//!
//! Packs are never replaced, so a Catalog Copy is a generation of packs: a
//! whole Copy first ([`put_catalog`]), then the changes after it, each
//! put's as packs of their own ([`add_to_catalog`]), so a change costs the
//! size of the change and not of the Catalog. Once the changes would take
//! more room than the whole Copy they follow, the Copy is put whole again
//! as a new generation, written whole before older ones are removed:
//!
//! ```text
//! catalog-<vault id>-<generation>-<step>-<part>-<parts>
//! ```
//!
//! Step 0 is the whole Copy, step 1 the first changes after it, and so on.
//! A step larger than one pack is cut into parts. Every part is sealed
//! under the Library key and bound to its name ([`Pack::seal`]), so nothing
//! in it is readable without the key, and a part moved, swapped or changed
//! is refused. A generation whose whole Copy has parts missing (the writer
//! stopped midway), damaged or unreadable is passed over for the one
//! before it: each writer keeps its newest generation that opens before
//! the current one. Changes are read in order up to the first one that is
//! not whole or does not open; the Copy is read without it and those after
//! it.
//!
//! A part is sealed to its name only, so a Store that gives back an older
//! pack once deleted under a name used again (one that caches, or lists
//! late) could splice it into a newer Copy. So a new generation is
//! numbered after the highest one the Store lists, even one deleted for
//! not opening, and a name is never used twice. The one exception is
//! names planted at the highest numbers: they cannot stop puts, so the
//! number after the kept generation is then used again. A failed addition
//! is never retried under its name; the Copy is put whole instead.
//!
//! Every step is padded to sizes a quarter apart, from 64 KB, so its
//! size shows only roughly how large the Catalog is, or how much it
//! changed in one put, and not how much one save added (ADR 0012).

use std::collections::{BTreeMap, BTreeSet};

use fridrive_vault::{Pack, PackMap, SEALED_LIMIT};

use crate::{Error, PackName, Result, Store};

/// What one Vault keeps of the Catalog in a Store, or changes added to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogCopy {
    /// The Catalog's change log, as the Catalog gives it out. Read back,
    /// it is the whole log followed by each of the changes added to it.
    pub catalog: Vec<u8>,
    /// Where each chunk of the writing Vault's packs is; in changes, only
    /// the chunks placed since.
    pub map: PackMap,
}

/// Where one Vault's Catalog Copy stands in a Store after it was put or
/// added to: what [`add_to_catalog`] adds the next changes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    writer: String,
    generation: u64,
    /// How many changes follow the whole Copy.
    steps: usize,
    /// The bytes the whole Copy takes, padded.
    whole: usize,
    /// The bytes all the changes take, padded.
    added: usize,
}

const PREFIX: &str = "catalog-";
const MAGIC: &[u8] = b"fridrive catalog copy 3\n";
/// At most this many parts in a step, so a part number fits its three
/// digits.
const MAX_PARTS: usize = 999;
/// At most this many changes after a whole Copy, so a step number fits its
/// three digits.
const MAX_STEPS: usize = 999;
/// The smallest size a step is padded to; each larger size is a quarter
/// more, rounded up to a multiple of this.
const PAD_STEP: usize = 64 * 1024;
/// The highest generation, so its number fits its eight digits: a name
/// with more is not a Catalog Copy's, and is left alone.
const MAX_GENERATION: u64 = 99_999_999;

/// One generation's steps, by number, each with its parts by number.
type Steps = BTreeMap<usize, BTreeMap<usize, Part>>;
/// Each Vault's generations, by number.
type Held = BTreeMap<String, BTreeMap<u64, Steps>>;

/// Puts `copy` in `store` whole, as a new generation of its Vault's Catalog
/// Copy. Of the Vault's generations before it, only the newest that opens
/// is kept, with its changes, to fall back on should the new one turn out
/// unreadable; finding it reads that generation back once. The new one is
/// read back once put, and this fails when it does not open. Once this
/// returns, the Store holds `copy` whole; if it fails, the Store still
/// holds the newest generation before it that opens.
pub fn put_catalog(
    store: &dyn Store,
    library_key: &[u8; 32],
    copy: &CatalogCopy,
) -> Result<Written> {
    let writer = hex(&copy.map.vault());
    let bytes = encoded(copy);
    if bytes.len().div_ceil(SEALED_LIMIT as usize) > MAX_PARTS {
        return Err(Error::Failed(format!(
            "the Catalog is too large for a Store: {} bytes",
            bytes.len()
        )));
    }
    // The newest generation that opens is kept to fall back on; every
    // other one is removed first, so nothing planted or damaged under this
    // Vault's names outlives it or holds its generation numbers back.
    let older = held(store)?.remove(&writer).unwrap_or_default();
    let mut kept = None;
    for (g, steps) in older.iter().rev() {
        if let Ok(Some(_)) = read_generation(store, library_key, steps)? {
            kept = Some(*g);
            break;
        }
    }
    for (g, steps) in &older {
        if Some(*g) != kept {
            for part in steps.values().flat_map(BTreeMap::values) {
                store.delete(&PackName::new(part.name())?)?;
            }
        }
    }
    // After the highest number listed, so no name is used twice; after the
    // kept one only when planted names took the highest numbers.
    let after = |g: Option<u64>| {
        g.map_or(Some(1), |g| g.checked_add(1))
            .filter(|g| *g <= MAX_GENERATION)
    };
    let generation = after(older.keys().next_back().copied())
        .or_else(|| after(kept))
        .ok_or_else(|| Error::Failed("this Vault has no Catalog Copy numbers left".into()))?;
    let written = Written {
        writer,
        generation,
        steps: 0,
        whole: bytes.len(),
        added: 0,
    };
    // Read back once, as each addition is: a Copy counts only once its
    // Catalog Copy is in the Store (#197).
    let parts = put_step(store, library_key, &written, 0, &bytes)?;
    if !matches!(read_step(store, library_key, &parts)?, Ok(Some(_))) {
        return Err(Error::Failed(
            "the Catalog put in the Store does not read back".into(),
        ));
    }
    Ok(written)
}

/// Adds `changes` to the Catalog Copy that `to` says `store` holds, as the
/// next step of its generation: only their own packs are put. `None`, with
/// nothing put, when the Copy is better put whole with [`put_catalog`]:
/// the changes would take more room than the whole Copy they follow, or
/// the Store no longer holds every step `to` names. The steps before are
/// looked for by name only; the new one is read back once put, and this
/// fails when it does not open. A step damaged in place later is found
/// when the Copy is read, and passed by once it is next put whole. Once
/// this returns a `Written`, the Store holds the changes; if it fails, it
/// may hold some of their parts, which are read as left out, so the Copy
/// is put whole next.
pub fn add_to_catalog(
    store: &dyn Store,
    library_key: &[u8; 32],
    to: &Written,
    changes: &CatalogCopy,
) -> Result<Option<Written>> {
    let bytes = encoded(changes);
    let added = to.added + bytes.len();
    if hex(&changes.map.vault()) != to.writer || to.steps >= MAX_STEPS || added > to.whole {
        return Ok(None);
    }
    let held = held(store)?;
    let steps = (held.get(&to.writer)).and_then(|generations| generations.get(&to.generation));
    let there = steps.is_some_and(|steps| {
        steps.len() == to.steps + 1
            && (steps.iter().enumerate()).all(|(i, (&n, parts))| n == i && whole(parts))
    });
    if !there {
        return Ok(None);
    }
    let step = to.steps + 1;
    let parts = put_step(store, library_key, to, step, &bytes)?;
    if !matches!(read_step(store, library_key, &parts)?, Ok(Some(_))) {
        return Err(Error::Failed(
            "the Catalog's changes put in the Store do not read back".into(),
        ));
    }
    Ok(Some(Written {
        steps: step,
        added,
        ..to.clone()
    }))
}

/// `copy` as one step holds it, padded.
fn encoded(copy: &CatalogCopy) -> Vec<u8> {
    let map = copy.map.to_bytes();
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&(copy.catalog.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&copy.catalog);
    bytes.extend_from_slice(&(map.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&map);
    bytes.resize(padded(bytes.len()), 0);
    bytes
}

/// Puts `bytes` as step `step` of the generation `of` names, cut into
/// parts; returns the parts.
fn put_step(
    store: &dyn Store,
    library_key: &[u8; 32],
    of: &Written,
    step: usize,
    bytes: &[u8],
) -> Result<BTreeMap<usize, Part>> {
    let parts: Vec<&[u8]> = bytes.chunks(SEALED_LIMIT as usize).collect();
    if parts.len() > MAX_PARTS {
        return Err(Error::Failed(format!(
            "the Catalog is too large for a Store: {} bytes",
            bytes.len()
        )));
    }
    let mut put = BTreeMap::new();
    for (i, bytes) in parts.iter().enumerate() {
        let part = Part {
            writer: of.writer.clone(),
            generation: of.generation,
            step,
            part: i + 1,
            parts: parts.len(),
        };
        let pack = Pack::seal(library_key, part.name(), bytes).map_err(failed)?;
        store.put(&pack)?;
        put.insert(part.part, part);
    }
    Ok(put)
}

/// The size `len` bytes are padded to, so a step's size shows only
/// roughly how large the Catalog or its changes are, and not how much each
/// change added: 64 KB, or sizes a quarter apart above it. Sealed packs of
/// other kinds, such as the mailbox's letters, are padded the same way.
pub fn padded(len: usize) -> usize {
    let mut size = PAD_STEP;
    while size < len {
        size = (size + size / 4).next_multiple_of(PAD_STEP);
    }
    size
}

/// The newest readable Catalog Copy of each Vault that put one in `store`,
/// with every change added to it that opens. A generation whose whole Copy
/// has a part missing, damaged or not sealed with `library_key` is passed
/// over for the one before it, and said so in [`Found::passed_over`], as
/// is a Vault none of whose generations opens; changes left out are said
/// so in [`Found::left_out`]. [`Found::unread`] says both by Vault.
/// Fails when the Store cannot be read, or with [`Error::NoCatalogCopy`]
/// when it holds parts of Catalog Copies and none opens: the key is wrong, no Copy is whole, or the Store
/// changed them all.
///
/// A Store can hide a Vault's newest generations or changes, so the
/// newest Copy here may not be the newest written, and a Device recovering
/// from one Store alone cannot tell. The Catalog's changes are signed, so
/// nothing is forged, but the changes after the ones read are missing
/// until another Store or Device gives them.
pub fn catalog_copies(store: &dyn Store, library_key: &[u8; 32]) -> Result<Found> {
    let (found, none) = readable_catalog_copies(store, library_key)?;
    match none {
        Some(why) => Err(Error::NoCatalogCopy(why)),
        None => Ok(found),
    }
}

/// What [`catalog_copies`] finds, and, where the Store holds parts of Catalog
/// Copies and none opens, why, which is no failure here. Only a failing Store
/// is one.
pub fn readable_catalog_copies(
    store: &dyn Store,
    library_key: &[u8; 32],
) -> Result<(Found, Option<String>)> {
    let mut found = Found::default();
    let mut unreadable = None;
    let held = held(store)?;
    for (writer, generations) in &held {
        // What of this Vault's did not read, the newest first, but for a
        // Copy with parts missing only where that is all: a writer that
        // stopped leaves one, for which no Copy ever counted (#197).
        let mut unread: Option<(bool, String)> = None;
        let mut note = |whole: bool, why: &str| {
            if unread.as_ref().is_none_or(|(was, _)| whole && !was) {
                unread = Some((whole, why.to_owned()));
            }
        };
        let mut read = false;
        for (g, steps) in generations.iter().rev() {
            let why = match read_generation(store, library_key, steps)? {
                Ok(Some((copy, left_out))) => {
                    found.copies.push(copy);
                    if let Some((step, why)) = left_out {
                        let why = format!(
                            "Catalog Copy {g} of Vault {writer} is read without its \
                             changes from {step} on: change {step} {why}"
                        );
                        note(true, &why);
                        found.left_out.push(why);
                    }
                    read = true;
                    break;
                }
                Ok(None) => {
                    let why = format!("Catalog Copy {g} of Vault {writer} has parts missing");
                    note(false, &why);
                    found.passed_over.push(why);
                    continue;
                }
                Err(why) => {
                    unreadable = Some(why.clone());
                    why
                }
            };
            let why = format!("Catalog Copy {g} of Vault {writer} {why}");
            note(true, &why);
            found.passed_over.push(why);
        }
        if !read {
            found
                .passed_over
                .push(format!("Vault {writer} has no readable Catalog Copy"));
        }
        if let Some((_, why)) = unread {
            found.unread.insert(writer.clone(), why);
        }
    }
    let none = (found.copies.is_empty() && !held.is_empty())
        .then(|| unreadable.unwrap_or_else(|| "the Store holds no whole Catalog Copy".to_owned()));
    Ok((found, none))
}

/// The change log of every generation of every Catalog Copy in `store`
/// that opens, each up to its first change that does not: all that any
/// Catalog Copy there still gives, older generations too (ADR 0027).
/// Fails only when the Store cannot be read.
pub fn every_catalog_copy(store: &dyn Store, library_key: &[u8; 32]) -> Result<Vec<Vec<u8>>> {
    let mut found = Vec::new();
    for generations in held(store)?.values() {
        for steps in generations.values() {
            if let Ok(Some((copy, _))) = read_generation(store, library_key, steps)? {
                found.push(copy.catalog);
            }
        }
    }
    Ok(found)
}

/// What `catalog_copies` found in a Store.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Found {
    /// The newest readable Catalog Copy of each Vault, with its changes.
    pub copies: Vec<CatalogCopy>,
    /// Every newer generation passed over, and every Vault with no
    /// readable Catalog Copy (whose Versions cannot be read from this
    /// Store), each said in words, for recovery to warn about.
    pub passed_over: Vec<String>,
    /// Every Copy read without some of the changes added to it, as when
    /// its writer stopped while adding them, said in words. What the Copy
    /// gives is right, but older than its writer's Catalog.
    pub left_out: Vec<String>,
    /// The Vaults, by id in hex, of which a Catalog Copy, or a change of
    /// one, was passed over or left out, each with why in words, that of
    /// the newest which was once whole where there is one: their maps may
    /// lack packs of theirs that the Store holds.
    pub unread: BTreeMap<String, String>,
}

/// Every part of a Catalog Copy that `store` holds.
fn held(store: &dyn Store) -> Result<Held> {
    let mut held = Held::new();
    for listed in store.list()? {
        if let Some(part) = Part::parse(listed.name.as_str()) {
            held.entry(part.writer.clone())
                .or_default()
                .entry(part.generation)
                .or_default()
                .entry(part.step)
                .or_default()
                .insert(part.part, part);
        }
    }
    Ok(held)
}

/// Those of `names` that are packs of the Catalog Copies of other Vaults
/// than `vault`: while a Store lists the same ones, it gives the same Copies
/// of theirs.
pub fn catalog_packs_of_others<'a>(
    names: impl Iterator<Item = &'a str>,
    vault: &[u8; 16],
) -> BTreeSet<String> {
    let own = hex(vault);
    names
        .filter(|name| Part::parse(name).is_some_and(|part| part.writer != own))
        .map(str::to_owned)
        .collect()
}

/// Whether `parts`, one step's, are all there by name.
fn whole(parts: &BTreeMap<usize, Part>) -> bool {
    let count = parts.values().next().map_or(0, |p| p.parts);
    parts.len() == count
        && parts
            .iter()
            .enumerate()
            .all(|(i, (&n, p))| n == i + 1 && p.parts == count)
}

/// A generation's Catalog Copy, read, and the first change left out of it
/// with why, if one was.
type Generation = (CatalogCopy, Option<(usize, String)>);

/// The Catalog Copy in `steps`, one generation's: its whole Copy and the
/// changes after it, up to the first one that is not whole or does not
/// open. `None` when the whole Copy is not all there, as when a part went
/// from the Store meanwhile, and why when it cannot be read. Only a
/// failing Store is an error.
fn read_generation(
    store: &dyn Store,
    library_key: &[u8; 32],
    steps: &Steps,
) -> Result<std::result::Result<Option<Generation>, String>> {
    let Some(first) = steps.get(&0).filter(|parts| whole(parts)) else {
        return Ok(Ok(None));
    };
    let mut copy = match read_step(store, library_key, first)? {
        Ok(Some(copy)) => copy,
        Ok(None) => return Ok(Ok(None)),
        Err(why) => return Ok(Err(why)),
    };
    let last = steps.keys().next_back().copied().unwrap_or(0);
    for step in 1..=last {
        let why = match steps.get(&step) {
            None => "is missing".to_owned(),
            Some(parts) if !whole(parts) => "has parts missing".to_owned(),
            Some(parts) => match read_step(store, library_key, parts)? {
                Ok(Some(changes)) => {
                    copy.catalog.extend(changes.catalog);
                    match copy.map.extend(changes.map) {
                        Ok(()) => continue,
                        Err(e) => e.to_string(),
                    }
                }
                Ok(None) => "has parts missing".to_owned(),
                Err(why) => why,
            },
        };
        return Ok(Ok(Some((copy, Some((step, why))))));
    }
    Ok(Ok(Some((copy, None))))
}

/// The step in `parts`, all of its parts: `None` when a part went from
/// the Store meanwhile, and why when it cannot be read.
fn read_step(
    store: &dyn Store,
    library_key: &[u8; 32],
    parts: &BTreeMap<usize, Part>,
) -> Result<std::result::Result<Option<CatalogCopy>, String>> {
    let mut bytes = Vec::new();
    for part in parts.values() {
        let name = part.name();
        let Some(held) = store.get(&PackName::new(name.clone())?)? else {
            return Ok(Ok(None));
        };
        match Pack::unseal(library_key, &name, &held) {
            Ok(opened) => bytes.extend(opened),
            Err(e) => return Ok(Err(e.to_string())),
        }
    }
    let writer = &parts.values().next().expect("whole").writer;
    Ok(decode(&bytes, writer)
        .map(Some)
        .ok_or_else(|| "a Catalog Copy in the Store cannot be read".to_owned()))
}

/// The step `put_step` wrote as `bytes`, if it is `writer`'s.
fn decode(bytes: &[u8], writer: &str) -> Option<CatalogCopy> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let (len, rest) = rest.split_first_chunk::<8>()?;
    let (catalog, rest) = rest.split_at_checked(usize::try_from(u64::from_le_bytes(*len)).ok()?)?;
    let (len, rest) = rest.split_first_chunk::<8>()?;
    let (map, _padding) = rest.split_at_checked(usize::try_from(u64::from_le_bytes(*len)).ok()?)?;
    let map = PackMap::from_bytes(map).ok()?;
    (hex(&map.vault()) == writer).then(|| CatalogCopy {
        catalog: catalog.to_vec(),
        map,
    })
}

/// One pack of a Catalog Copy, as its name tells it.
#[derive(Debug, Clone)]
struct Part {
    writer: String,
    generation: u64,
    step: usize,
    part: usize,
    parts: usize,
}

impl Part {
    fn name(&self) -> String {
        format!(
            "{PREFIX}{}-{:08}-{:03}-{:03}-{:03}",
            self.writer, self.generation, self.step, self.part, self.parts
        )
    }

    fn parse(name: &str) -> Option<Part> {
        let mut fields = name.strip_prefix(PREFIX)?.split('-');
        let writer = fields.next()?;
        let number = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| s.parse().ok())?
        };
        let generation = number(fields.next()?).filter(|g| *g <= MAX_GENERATION)?;
        let step = number(fields.next()?)? as usize;
        let part = number(fields.next()?)? as usize;
        let parts = number(fields.next()?)? as usize;
        let ok = fields.next().is_none()
            && writer.len() == 32
            && writer
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && (1..=parts).contains(&part);
        let part = Part {
            writer: writer.to_owned(),
            generation,
            step,
            part,
            parts,
        };
        // Only the name it would be written under, so one pack is one part.
        (ok && part.name() == name).then_some(part)
    }
}

fn hex(id: &[u8; 16]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

fn failed(e: fridrive_vault::Error) -> Error {
    Error::Failed(e.to_string())
}
