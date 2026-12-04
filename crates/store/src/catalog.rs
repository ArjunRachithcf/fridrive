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
//! packs, written whole before the ones before it are removed:
//!
//! ```text
//! catalog-<vault id>-<generation>-<part>-<parts>
//! ```
//!
//! A Catalog larger than one pack is cut into parts. Every part is sealed
//! under the Library key and bound to its name ([`Pack::seal`]), so nothing
//! in it is readable without the key, and a part moved, swapped or changed
//! is refused. A generation some of whose parts are missing (the writer
//! stopped midway) is passed over for the one before it, which is removed
//! only once a newer one is whole.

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
const MAGIC: &[u8] = b"fridrive catalog copy 1\n";
/// At most this many parts, so a part number fits its three digits.
const MAX_PARTS: usize = 999;

/// Puts `copy` in `store` as a new generation of its Vault's Catalog Copy,
/// then removes that Vault's older generations. Once this returns, the
/// Store holds `copy` whole; if it fails, the Store still holds the newest
/// whole generation before it.
pub fn put_catalog(store: &dyn Store, library_key: &[u8; 32], copy: &CatalogCopy) -> Result<()> {
    let writer = hex(&copy.map.vault());
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&(copy.catalog.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&copy.catalog);
    bytes.extend_from_slice(&copy.map.to_bytes());
    let parts: Vec<&[u8]> = bytes.chunks(SEALED_LIMIT as usize).collect();
    if parts.len() > MAX_PARTS {
        return Err(Error::Failed(format!(
            "the Catalog is too large for a Store: {} bytes",
            bytes.len()
        )));
    }
    let older: Vec<(Part, PackName)> = parts_in(store)?
        .into_iter()
        .filter(|(part, _)| part.writer == writer)
        .collect();
    let generation = older.iter().map(|(p, _)| p.generation).max().unwrap_or(0) + 1;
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
    for (_, name) in older {
        store.delete(&name)?;
    }
    Ok(())
}

/// The newest whole Catalog Copy of each Vault that put one in `store`.
/// Fails when one does not open with `library_key`: it is another
/// Library's, the key is wrong, or the Store changed it.
pub fn catalog_copies(store: &dyn Store, library_key: &[u8; 32]) -> Result<Vec<CatalogCopy>> {
    // Writer, then generation, then its parts by number.
    let mut held: BTreeMap<String, BTreeMap<u64, BTreeMap<usize, Part>>> = BTreeMap::new();
    for (part, _) in parts_in(store)? {
        held.entry(part.writer.clone())
            .or_default()
            .entry(part.generation)
            .or_default()
            .insert(part.part, part);
    }
    let mut copies = Vec::new();
    for generations in held.into_values() {
        for parts in generations.into_values().rev() {
            if let Some(copy) = read_whole(store, library_key, &parts)? {
                copies.push(copy);
                break;
            }
        }
    }
    Ok(copies)
}

/// The Catalog Copy in `parts`, one generation's, if every part is there.
fn read_whole(
    store: &dyn Store,
    library_key: &[u8; 32],
    parts: &BTreeMap<usize, Part>,
) -> Result<Option<CatalogCopy>> {
    let count = parts.values().next().map_or(0, |p| p.parts);
    let whole = parts.len() == count
        && parts
            .iter()
            .enumerate()
            .all(|(i, (&n, p))| n == i + 1 && p.parts == count);
    if !whole {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    for part in parts.values() {
        let name = part.name();
        let Some(held) = store.get(&PackName::new(name.clone())?)? else {
            return Ok(None);
        };
        bytes.extend(Pack::unseal(library_key, &name, &held).map_err(failed)?);
    }
    let bad = || Error::Failed("a Catalog Copy in the Store cannot be read".into());
    let rest = bytes.strip_prefix(MAGIC).ok_or_else(bad)?;
    let (len, rest) = rest.split_first_chunk::<8>().ok_or_else(bad)?;
    let len = usize::try_from(u64::from_le_bytes(*len)).map_err(|_| bad())?;
    let (catalog, map) = rest.split_at_checked(len).ok_or_else(bad)?;
    let map = PackMap::from_bytes(map).map_err(failed)?;
    if hex(&map.vault()) != parts.values().next().expect("whole").writer {
        return Err(bad());
    }
    Ok(Some(CatalogCopy {
        catalog: catalog.to_vec(),
        map,
    }))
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
        let generation = number(fields.next()?)?;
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

/// Every pack of a Catalog Copy that `store` holds.
fn parts_in(store: &dyn Store) -> Result<Vec<(Part, PackName)>> {
    Ok(store
        .list()?
        .into_iter()
        .filter_map(|name| Some((Part::parse(name.as_str())?, name)))
        .collect())
}

fn hex(id: &[u8; 16]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

fn failed(e: fridrive_vault::Error) -> Error {
    Error::Failed(e.to_string())
}
