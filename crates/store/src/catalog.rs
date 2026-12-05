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
//! Packs are never replaced, so each Catalog Copy is a new generation of
//! packs, written whole before older ones are removed:
//!
//! ```text
//! catalog-<vault id>-<generation>-<part>-<parts>
//! ```
//!
//! A Catalog larger than one pack is cut into parts. Every part is sealed
//! under the Library key and bound to its name ([`Pack::seal`]), so nothing
//! in it is readable without the key, and a part moved, swapped or changed
//! is refused. A generation some of whose parts are missing (the writer
//! stopped midway), damaged or unreadable is passed over for the one
//! before it: each writer keeps its newest whole generation before the
//! current one. Copies are padded to sizes a quarter apart, so their size
//! does not show how much each change added (ADR 0005).

use std::collections::BTreeMap;

use fridrive_vault::{Pack, PackMap, SEALED_LIMIT};

use crate::{Error, PackName, Result, Store};

/// What one Vault keeps of the Catalog in a Store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogCopy {
    /// The Catalog's change log, as the Catalog gives it out.
    pub catalog: Vec<u8>,
    /// Where each chunk of the writing Vault's packs is.
    pub map: PackMap,
}

const PREFIX: &str = "catalog-";
const MAGIC: &[u8] = b"fridrive catalog copy 2\n";
/// At most this many parts, so a part number fits its three digits.
const MAX_PARTS: usize = 999;
/// The smallest size a Catalog Copy is padded to; each larger size is a
/// quarter more, rounded up to a multiple of this.
const PAD_STEP: usize = 64 * 1024;
/// The highest generation, so its number fits its eight digits: a name
/// with more is not a Catalog Copy's, and is left alone.
const MAX_GENERATION: u64 = 99_999_999;

/// Each Vault's generations, by number, each with its parts by number.
type Held = BTreeMap<String, BTreeMap<u64, BTreeMap<usize, Part>>>;

/// Puts `copy` in `store` as a new generation of its Vault's Catalog Copy.
/// Of the Vault's generations before it, only the newest that opens is
/// kept, to fall back on should the new one turn out unreadable; finding
/// it reads that generation back once. Once this returns, the Store holds
/// `copy` whole; if it fails, the Store still holds the newest generation
/// before it that opens.
pub fn put_catalog(store: &dyn Store, library_key: &[u8; 32], copy: &CatalogCopy) -> Result<()> {
    let writer = hex(&copy.map.vault());
    let map = copy.map.to_bytes();
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&(copy.catalog.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&copy.catalog);
    bytes.extend_from_slice(&(map.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&map);
    bytes.resize(padded(bytes.len()), 0);
    let parts: Vec<&[u8]> = bytes.chunks(SEALED_LIMIT as usize).collect();
    if parts.len() > MAX_PARTS {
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
    for (g, parts) in older.iter().rev().filter(|(_, p)| whole(p)) {
        if let Ok(Some(_)) = read_whole(store, library_key, parts)? {
            kept = Some(*g);
            break;
        }
    }
    for (g, parts) in &older {
        if Some(*g) != kept {
            for part in parts.values() {
                store.delete(&PackName::new(part.name())?)?;
            }
        }
    }
    let generation = kept
        .map_or(Some(1), |g| g.checked_add(1))
        .filter(|g| *g <= MAX_GENERATION)
        .ok_or_else(|| Error::Failed("this Vault has no Catalog Copy numbers left".into()))?;
    for (i, bytes) in parts.iter().enumerate() {
        let part = Part {
            writer: writer.clone(),
            generation,
            part: i + 1,
            parts: parts.len(),
        };
        let pack = Pack::seal(library_key, part.name(), bytes).map_err(failed)?;
        store.put(&pack)?;
    }
    Ok(())
}

/// The size `len` bytes are padded to, so a Catalog Copy's size shows only
/// roughly how large the Catalog is, and not how much each change added.
fn padded(len: usize) -> usize {
    let mut size = PAD_STEP;
    while size < len {
        size = (size + size / 4).next_multiple_of(PAD_STEP);
    }
    size
}

/// The newest readable Catalog Copy of each Vault that put one in `store`.
/// A generation with a part missing, damaged or not sealed with
/// `library_key` is passed over for the one before it, and said so in
/// [`Found::passed_over`], as is a Vault none of whose generations opens.
/// Fails when the Store cannot be read, or when it holds parts of Catalog
/// Copies and none opens: the key is wrong, no Copy is whole, or the Store
/// changed them all.
///
/// A Store can hide a Vault's newest generations, so the newest one here
/// may not be the newest written, and a Device recovering from one Store
/// alone cannot tell. The Catalog's changes are signed, so nothing is
/// forged, but the changes after the generation read are missing until
/// another Store or Device gives them.
pub fn catalog_copies(store: &dyn Store, library_key: &[u8; 32]) -> Result<Found> {
    let mut found = Found::default();
    let mut unreadable = None;
    let held = held(store)?;
    for (writer, generations) in &held {
        let mut read = false;
        for (g, parts) in generations.iter().rev() {
            let why = if !whole(parts) {
                "has parts missing".to_owned()
            } else {
                match read_whole(store, library_key, parts)? {
                    Ok(Some(copy)) => {
                        found.copies.push(copy);
                        read = true;
                        break;
                    }
                    Ok(None) => "lost a part while being read".to_owned(),
                    Err(why) => {
                        unreadable = Some(why.clone());
                        why
                    }
                }
            };
            found
                .passed_over
                .push(format!("Catalog Copy {g} of Vault {writer} {why}"));
        }
        if !read {
            found
                .passed_over
                .push(format!("Vault {writer} has no readable Catalog Copy"));
        }
    }
    if found.copies.is_empty() && !held.is_empty() {
        return Err(Error::Failed(unreadable.unwrap_or_else(|| {
            "the Store holds no whole Catalog Copy".to_owned()
        })));
    }
    Ok(found)
}

/// What `catalog_copies` found in a Store.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Found {
    /// The newest readable Catalog Copy of each Vault.
    pub copies: Vec<CatalogCopy>,
    /// Every newer generation passed over, and every Vault with no
    /// readable Catalog Copy (whose Versions cannot be read from this
    /// Store), each said in words, for recovery to warn about.
    pub passed_over: Vec<String>,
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
                .insert(part.part, part);
        }
    }
    Ok(held)
}

/// Whether `parts`, one generation's, are all there by name.
fn whole(parts: &BTreeMap<usize, Part>) -> bool {
    let count = parts.values().next().map_or(0, |p| p.parts);
    parts.len() == count
        && parts
            .iter()
            .enumerate()
            .all(|(i, (&n, p))| n == i + 1 && p.parts == count)
}

/// The Catalog Copy in `parts`, one whole generation's: `None` when a part
/// went from the Store meanwhile, and why when it cannot be read. Only a
/// failing Store is an error.
fn read_whole(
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

/// The Catalog Copy `put_catalog` wrote as `bytes`, if it is `writer`'s.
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
    part: usize,
    parts: usize,
}

impl Part {
    fn name(&self) -> String {
        format!(
            "{PREFIX}{}-{:08}-{:03}-{:03}",
            self.writer, self.generation, self.part, self.parts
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
