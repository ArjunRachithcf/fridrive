//! The Vault: this Device's encrypted store of Version contents.
//!
//! `write` cuts a File's bytes into content-defined chunks (about 1 MiB on
//! average, at most 4 MiB), encrypts each with XChaCha20-Poly1305 under the File's own key,
//! and appends the new ones to packs of at most 16 MB (ADR 0005): a
//! Version's new chunks go whole into the current pack when they fit there,
//! and otherwise into fresh packs of their own, which nothing else joins. `read` streams the bytes
//! back. `packs` and `pack` give out a Version's closed packs, the only
//! thing a Store ever holds; `close` closes the pack being filled.
//!
//! `write_transit` writes Versions fetched only to be put in a Store into
//! transit packs (ADR 0021): packs of their own, under the Vault's next pack
//! numbers, closed at once and given out like any other, but never read
//! back by `read`, and never taken as already stored by a later `write`.
//! `drop_transit` deletes one's file once it is put; its place stays in the
//! map and the index, as a Store still holds it.
//!
//! `forget` gives back the space of Versions this Device let go of here
//! (ADR 0017, ADR 0025), keeping every chunk another Version still needs:
//! a pack all of whose chunks go is deleted, and a closed pack at least
//! half of which goes has the other chunks copied, as they are, into new
//! packs under the next numbers, then is deleted. A forgotten pack keeps its place in the map and the index, as
//! a Store may hold it, so the map still only grows. The chunks of a
//! Version written are kept until `settle` says the Catalog has it, and
//! those being read with `chunks` until the read ends. Whatever the
//! Catalog says, a chunk is dropped only when every put of it, by a write
//! or `hold`, is answered by a Version let go with the same contents that
//! made that put itself: the Vault counts, in its own index, the puts of
//! each chunk by Version tag, the Versions `recorded` since their put,
//! and the Versions let go, so a Catalog rolled back cannot make it drop
//! a chunk another Version needs (#163, #167). Chunks held before it
//! counted are pinned: dropped only on the Catalog's word, once the
//! caller has shown the Catalog whole (`shown_whole`, ADR 0027).
//!
//! A closed pack found damaged, as it is read, given out, checked or
//! forgotten, or, if it is the newest, as the Vault opens, is kept in the
//! index (`damaged`) until `mend` writes back the bytes it was first given
//! out with, from a Store; meanwhile a write never takes a chunk held only
//! there as stored, and stores it afresh (#201).
//!
//! A Device that never held this Vault reads its packs from a Store with
//! `read_packed`, given the Vault's `map` of which pack holds each chunk.
//! That map, and the Catalog, go into Stores as packs made by `Pack::seal`.
//!
//! ```text
//! <dir>/lock                held while a Vault is open on this directory
//! <dir>/index.sqlite        which pack, offset and length holds each chunk,
//!                           and the tail before a write still in progress
//! <dir>/packs/00000001.pack encrypted chunks, each a 24-byte nonce + ciphertext
//! <dir>/transit/00000002.pack a transit pack, until it is put; any left
//!                           when the Vault opens are deleted
//! ```
//!
//! A crash while forgetting leaves either the old packs or the new ones
//! recorded: a new pack not recorded yet, or an old pack whose deletion
//! was recorded, is deleted when the Vault opens.
//!
//! # Keys, and chunks stored once
//!
//! Every File has its own random content key, kept only wrapped (encrypted)
//! inside a [`FileKey`] by a subkey of the Library root key. Separate
//! subkeys of the File key name, encrypt, cut and list its chunks: a chunk's
//! id is its BLAKE3 hash keyed by the File's id subkey, and chunk boundaries
//! come from a gear table seeded by the File's cut subkey. That seed is
//! only 64 bits mixed into FastCDC's gear table, and attacks on keyed
//! content-defined chunking can still learn about the content from chunk
//! lengths; hiding those (padding) is left to the Store design. The Versions of one File share its key, so a
//! chunk they have in common is stored once; the same chunk in two Files is
//! stored once per File, each stored chunk readable with that File's key
//! alone. Neither a [`Version`] nor the Vault directory holds a plain hash
//! of the content, so seeing them does not confirm whether a known file is
//! inside.
//!
//! Nothing in the Vault directory is plaintext File content.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use fastcdc::v2020::{Normalization, StreamCDC};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// The most a pack holds, in bytes.
pub const PACK_LIMIT: u64 = 16_000_000;
const PACK_LIMIT_I64: i64 = PACK_LIMIT as i64;
const MIN_CHUNK: usize = 256 * 1024;
const AVG_CHUNK: usize = 1024 * 1024;
const MAX_CHUNK: usize = 4 * 1024 * 1024;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const MAX_STORED: i64 = (MAX_CHUNK + NONCE_LEN + TAG_LEN) as i64;
/// The extension of a pack's whole bytes being written back (`mend`)
/// before they take its place.
const MENDING: &str = "mending";
const _: () = assert!(
    MAX_STORED <= PACK_LIMIT_I64,
    "every chunk fits in a fresh pack"
);

const WRAP_CONTEXT: &str = "fridrive vault 2026 file key wrapping";
const ID_CONTEXT: &str = "fridrive vault 2026 chunk id";
const SEAL_CONTEXT: &str = "fridrive vault 2026 chunk encryption";
const LIST_CONTEXT: &str = "fridrive vault 2026 chunk list";
const CUT_CONTEXT: &str = "fridrive vault 2026 chunk boundaries";
const SEALED_CONTEXT: &str = "fridrive vault 2026 sealed pack";

/// A File's content key, wrapped by the Library root key. Every Version of
/// a File is written with the same `FileKey`, so their unchanged chunks are
/// stored once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileKey(Vec<u8>);

/// What the Vault needs to read one Version's contents back: the File's
/// wrapped key, its chunk ids in order, its length, and a keyed hash over
/// both so a reordered or truncated list is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    key: FileKey,
    chunks: Vec<[u8; 32]>,
    len: u64,
    tag: [u8; 32],
}

impl Version {
    /// The key of the File this Version belongs to; write the File's next
    /// Version with it, so their unchanged chunks are stored once.
    pub fn key(&self) -> &FileKey {
        &self.key
    }
}

/// One closed pack of encrypted chunks, at most [`PACK_LIMIT`] bytes, as
/// the Vault hands it to a Store. Only the Vault makes one, so a Store never
/// sees anything but encrypted packs; and a closed pack never changes, so a
/// Store is given each pack once, whole.
#[derive(Clone, PartialEq, Eq)]
pub struct Pack {
    name: String,
    bytes: Vec<u8>,
}

impl Pack {
    /// The name it is kept under in every Store: this Vault's random id and
    /// the pack's number, so packs from two Devices, or from a Vault made
    /// again, never share a name.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The BLAKE3 hash of its bytes, to check a Store still holds it whole.
    /// It is a hash of ciphertext, so it says nothing about the contents.
    pub fn hash(&self) -> [u8; 32] {
        *blake3::hash(&self.bytes).as_bytes()
    }
}

impl std::fmt::Debug for Pack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pack({}, {} bytes)", self.name, self.bytes.len())
    }
}

/// The most [`Pack::seal`] takes, in bytes: what fits in a pack once
/// encrypted.
pub const SEALED_LIMIT: u64 = PACK_LIMIT - (NONCE_LEN + TAG_LEN) as u64;

impl Pack {
    /// A pack of `bytes` that are not a Version's chunks, such as a Catalog
    /// Copy, to be kept under `name`: encrypted under a subkey of the
    /// Library root key and bound to `name`, so it opens only with that key
    /// and only under that name. At most [`SEALED_LIMIT`] bytes.
    pub fn seal(library_key: &[u8; 32], name: String, bytes: &[u8]) -> Result<Pack> {
        if bytes.len() as u64 > SEALED_LIMIT {
            return Err(Error(format!(
                "{} bytes do not fit in one pack",
                bytes.len()
            )));
        }
        let bytes = seal(&sealed_cipher(library_key), bytes, name.as_bytes())?;
        Ok(Pack { name, bytes })
    }

    /// What [`Pack::seal`] put in the pack kept under `name`, from the bytes
    /// a Store returned. Fails when they were not sealed under `name` with
    /// this Library key, or were changed since.
    pub fn unseal(library_key: &[u8; 32], name: &str, held: &[u8]) -> Result<Vec<u8>> {
        unseal(&sealed_cipher(library_key), held, name.as_bytes()).ok_or_else(|| {
            Error(format!(
                "pack {name} does not open with this Library key, or was changed"
            ))
        })
    }
}

fn sealed_cipher(library_key: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&Key::from(blake3::derive_key(SEALED_CONTEXT, library_key)))
}

/// Where each chunk of one Vault's closed packs is: which pack, at what
/// offset and of what length. It is what a Device that never held that
/// Vault needs to read a Version from the packs in a Store, so it is kept,
/// encrypted, with the Catalog's Copies. Chunk ids are keyed hashes, so the
/// map says nothing about the contents, but it shows how large Versions
/// are: it is only ever kept sealed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackMap {
    vault: [u8; 16],
    chunks: Vec<Mapped>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mapped {
    id: [u8; 32],
    pack: u32,
    offset: u32,
    len: u32,
}

const MAPPED_LEN: usize = 32 + 4 + 4 + 4;

impl PackMap {
    /// The id of the Vault whose packs it maps, as in their names.
    pub fn vault(&self) -> [u8; 16] {
        self.vault
    }

    /// How many chunks it places.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// The chunks it places after its first `n`: what a map taken from
    /// [`Vault::map`] adds to one taken earlier that placed `n`.
    pub fn after(&self, n: usize) -> PackMap {
        PackMap {
            vault: self.vault,
            chunks: self.chunks.get(n..).unwrap_or_default().to_vec(),
        }
    }

    /// Adds the chunks `more` places, which must be of the same Vault.
    pub fn extend(&mut self, more: PackMap) -> Result<()> {
        if more.vault != self.vault {
            return Err(Error("the maps are of different Vaults".into()));
        }
        self.chunks.extend(more.chunks);
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Vec::with_capacity(16 + 8 + self.chunks.len() * MAPPED_LEN);
        w.extend_from_slice(&self.vault);
        w.extend_from_slice(&(self.chunks.len() as u64).to_le_bytes());
        for c in &self.chunks {
            w.extend_from_slice(&c.id);
            w.extend_from_slice(&c.pack.to_le_bytes());
            w.extend_from_slice(&c.offset.to_le_bytes());
            w.extend_from_slice(&c.len.to_le_bytes());
        }
        w
    }

    /// Reads a map made by `to_bytes`.
    pub fn from_bytes(bytes: &[u8]) -> Result<PackMap> {
        let bad = || Error("not a pack map".into());
        let (vault, rest) = bytes.split_first_chunk::<16>().ok_or_else(bad)?;
        let (n, rest) = rest.split_first_chunk::<8>().ok_or_else(bad)?;
        let n = usize::try_from(u64::from_le_bytes(*n)).map_err(|_| bad())?;
        if n.checked_mul(MAPPED_LEN) != Some(rest.len()) {
            return Err(bad());
        }
        let u32_at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().expect("4"));
        let chunks = rest
            .as_chunks::<MAPPED_LEN>()
            .0
            .iter()
            .map(|b| Mapped {
                id: b[..32].try_into().expect("32 bytes"),
                pack: u32_at(b, 32),
                offset: u32_at(b, 36),
                len: u32_at(b, 40),
            })
            .collect();
        Ok(PackMap {
            vault: *vault,
            chunks,
        })
    }
}

/// For each of `versions`, whether a Store holds every chunk of it where one
/// of `maps` places it: `held` gives the length of a pack the Store lists,
/// by its name, and a chunk past the end of a pack cut short is not held.
/// How a Store's packs are checked for Versions another Vault wrote there:
/// only their names and lengths are looked at, and the maps are read once
/// for all of the Versions.
pub fn all_mapped_into(
    versions: &[&Version],
    maps: &[PackMap],
    held: impl Fn(&str) -> Option<u64>,
) -> Vec<bool> {
    let wanted: HashSet<&[u8; 32]> = versions.iter().flat_map(|v| &v.chunks).collect();
    let mut found: HashSet<&[u8; 32]> = HashSet::new();
    let mut packs: HashMap<([u8; 16], u32), u64> = HashMap::new();
    for map in maps {
        for c in map.chunks.iter().filter(|c| wanted.contains(&c.id)) {
            // A pack not listed holds nothing, as no chunk ends at 0.
            let len = *(packs.entry((map.vault, c.pack)))
                .or_insert_with(|| held(&pack_name(&map.vault, c.pack)).unwrap_or(0));
            if u64::from(c.offset) + u64::from(c.len) <= len {
                found.insert(&c.id);
            }
        }
    }
    (versions.iter())
        .map(|v| v.chunks.iter().all(|c| found.contains(c)))
        .collect()
}

/// The Vaults, by id in hex, of which `packs` names a pack that none of `maps`
/// places a chunk in: what is in it is not known. A map places every chunk of
/// a pack or none, as it names closed packs only.
pub fn vaults_unmapped<'a>(
    packs: impl IntoIterator<Item = &'a str>,
    maps: &[PackMap],
) -> HashSet<String> {
    let mapped: HashSet<String> = (maps.iter())
        .flat_map(|map| {
            let packs: HashSet<u32> = map.chunks.iter().map(|c| c.pack).collect();
            packs.into_iter().map(|n| pack_name(&map.vault, n))
        })
        .collect();
    let digits = |s: &str, hex| {
        s.bytes()
            .all(|b| b.is_ascii_digit() || hex && b.is_ascii_hexdigit())
    };
    (packs.into_iter())
        .filter(|name| !mapped.contains(*name))
        .filter_map(|name| name.split_once('-'))
        .filter(|(vault, n)| vault.len() == 32 && digits(vault, true) && digits(n, false))
        .map(|(vault, _)| vault.to_owned())
        .collect()
}

/// Writes the contents of `version` to `out`, read from packs a Store
/// holds rather than from a Vault: `maps` say which pack holds each chunk,
/// and `pack` fetches a pack by name (`Ok(None)` when the Store has no
/// such pack). Only the Library key is needed, so a Device that never held
/// the Vault the packs came from reads them. Everything a Store returns is
/// checked: a chunk that does not decrypt to its id is refused.
pub fn read_packed(
    library_key: &[u8; 32],
    version: &Version,
    maps: &[PackMap],
    mut pack: impl FnMut(&str) -> std::result::Result<Option<Vec<u8>>, String>,
    mut out: impl Write,
) -> Result<()> {
    let wrap = XChaCha20Poly1305::new(&Key::from(blake3::derive_key(WRAP_CONTEXT, library_key)));
    let keys = file_keys(&wrap, &version.key)?;
    if list_tag(&keys.list, &version.chunks, version.len) != blake3::Hash::from(version.tag) {
        return Err(Error("this Version has been altered".into()));
    }
    let wanted: HashSet<&[u8; 32]> = version.chunks.iter().collect();
    let mut places: HashMap<[u8; 32], Vec<(String, &Mapped)>> = HashMap::new();
    for map in maps {
        for c in map.chunks.iter().filter(|c| wanted.contains(&c.id)) {
            places
                .entry(c.id)
                .or_default()
                .push((pack_name(&map.vault, c.pack), c));
        }
    }
    // Chunks of a Version mostly follow one another in a pack, now and
    // then from an older pack holding the chunks it shares with an earlier
    // Version, so the last two packs fetched are kept, newest last.
    let mut fetched: Vec<(String, Vec<u8>)> = Vec::new();
    let mut len = 0u64;
    for id in &version.chunks {
        let mut data = None;
        let mut failed = None;
        for (name, c) in places.get(id).into_iter().flatten() {
            let at = match fetched.iter().position(|(held, _)| held == name) {
                Some(at) => at,
                None => match pack(name) {
                    Ok(Some(bytes)) => {
                        if fetched.len() == 2 {
                            fetched.remove(0);
                        }
                        fetched.push((name.clone(), bytes));
                        fetched.len() - 1
                    }
                    Ok(None) => continue,
                    // Another place may still give the chunk.
                    Err(e) => {
                        failed = Some(e);
                        continue;
                    }
                },
            };
            let (start, end) = (c.offset as usize, c.offset as usize + c.len as usize);
            let found = fetched[at]
                .1
                .get(start..end)
                .and_then(|blob| unseal(&keys.seal, blob, id))
                .filter(|data| blake3::keyed_hash(&keys.id, data) == *id);
            if found.is_some() {
                data = found;
                break;
            }
        }
        let data = data.ok_or_else(|| match failed {
            Some(e) => Error(format!("a chunk of this Version cannot be fetched: {e}")),
            None => Error("a chunk of this Version is in no pack the Store holds".into()),
        })?;
        len += data.len() as u64;
        out.write_all(&data)?;
    }
    if len != version.len {
        return Err(Error(
            "this Version is not the length it was written".into(),
        ));
    }
    Ok(())
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error(format!("vault index: {e}"))
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error(format!("vault: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn corrupt(what: &str) -> Error {
    Error(format!("the Vault is corrupt: {what}"))
}

/// The pack new chunks are appended to, and where its indexed data ends.
type Tail = Option<(u32, i64)>;

/// A stored chunk's place: id, pack, offset, length.
type Placed = ([u8; 32], u32, i64, i64);

/// A pack to rewrite: its number, the chunks it keeps, in order, and the
/// ids of those that go.
type Rewrite = (u32, Vec<Placed>, Vec<[u8; 32]>);

/// Where each chunk copied went, and each new pack's hash.
type Copied = (Vec<Placed>, Vec<(u32, [u8; 32])>);

pub struct Vault {
    /// Random, made when the Vault is; part of every pack's name.
    id: [u8; 16],
    index: Connection,
    packs: PathBuf,
    wrap: XChaCha20Poly1305,
    tail: Tail,
    /// Whether the tail pack is closed: it holds a large Version's last
    /// chunks, or was closed to be given out, so nothing else may join it.
    /// Every pack before the tail is closed.
    tail_closed: bool,
    /// Held for the Vault's life, so one directory has one writer. Last, so
    /// it is given up only once the index is closed.
    _lock: Lock,
    transit: PathBuf,
    /// The highest pack number taken, own or transit.
    last: u32,
    /// See [`Vault::writes`].
    writes: u64,
    /// See [`Vault::gained`].
    gained: u64,
    /// Chunks of Versions written and not settled yet, with how many such
    /// writes hold each: `forget` keeps them.
    unsettled: HashMap<[u8; 32], usize>,
    /// Writes since the Vault opened not yet counted as a Version
    /// (`recorded`) nor discarded, by the tag of what each wrote.
    uncounted: HashMap<[u8; 32], usize>,
    /// Chunks of Versions being read with `chunks`, with how many reads
    /// hold each: `forget` keeps them.
    reading: Arc<Mutex<HashMap<[u8; 32], usize>>>,
    /// See [`Vault::doubt`].
    doubted: Mutex<HashSet<[u8; 16]>>,
    /// See [`Vault::finds`].
    finds: Arc<Finds>,
    /// Where `forget` dies, for crash tests.
    crash: Option<ForgetCrash>,
}

/// Where [`Vault::forget`] dies when told to, as a process killed there
/// would: for tests only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgetCrash {
    /// The new packs are written, but the index does not record them yet.
    BeforeCommit,
    /// The index is updated, but the old packs are not deleted yet.
    AfterCommit,
}

/// What [`Vault::forget`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Forgot {
    /// Bytes given back on this disk.
    pub freed: u64,
    /// Whether chunks no Version kept needs were held back as they are
    /// being read: forgetting again once the read ends frees them.
    pub waiting: bool,
    /// The packs to rewrite that no longer have the hash they were first
    /// given out with, cannot be read whole, or, not given out yet, hold
    /// a chunk to keep that does not decrypt: each is left as it is, never
    /// rewritten, as its damage would go into a new pack with a hash of
    /// its own.
    pub damaged: Vec<u32>,
    /// The packs to rewrite that may have been given out before the Vault
    /// kept hashes, so whether they are whole cannot be told: each is left
    /// as it is, which costs space, never data.
    pub unchecked: Vec<u32>,
    /// The packs to rewrite that could not be read now for a passing
    /// reason, such as too many files open or a permission refused: each
    /// is left as it is this time, and found damaged for nothing (#201).
    pub unread: Vec<u32>,
    /// The Versions let go, by the caller's ids, with a chunk in a pack of
    /// `unread`: the caller keeps them listed, and forgets them again
    /// later, so the space comes back once the pack reads (#215).
    pub unread_let_go: Vec<[u8; 16]>,
}

/// An own pack found damaged, from [`Vault::damaged`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Damaged {
    pub pack: u32,
    /// When it was first found damaged, in ms since the epoch.
    pub since_ms: u64,
    /// The hash it was first given out with, which a whole copy in a
    /// Store has ([`Vault::given_hash`]); `None` when it was never given
    /// out, or first given out before the Vault kept hashes, so no copy
    /// can be told whole.
    pub given: Option<[u8; 32]>,
    /// Whether the caller found nothing holding it whole ([`Vault::unmended`]).
    pub unmended: bool,
    /// The Versions, by the caller's ids, whose Copies here were recorded
    /// lost for it ([`Vault::lost_for`]).
    pub lost: Vec<[u8; 16]>,
}

/// What waited on packs found damaged that no longer are, from
/// [`Vault::whole_again`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WholeAgain {
    /// Versions let go, by the caller's ids, that only such a pack kept.
    pub relist: Vec<[u8; 16]>,
    /// Versions, by the caller's ids, whose Copies here were recorded lost
    /// for such a pack, with the pack.
    pub lost: Vec<([u8; 16], u32)>,
}

/// The packs `copy_kept` left as they are, by why.
#[derive(Default)]
struct Left {
    damaged: Vec<u32>,
    unchecked: Vec<u32>,
    unread: Vec<u32>,
}

/// What a pack to be rewritten was found to be.
enum Checked {
    /// Its bytes, as they were given out, or, not given out yet, with
    /// every chunk kept from it decrypting.
    Whole(Vec<u8>),
    /// It no longer has the hash it was first given out with, cannot be
    /// read whole, or, not given out yet, holds a chunk to keep that does
    /// not decrypt.
    Damaged,
    /// It may have been given out before the Vault kept hashes, so
    /// whether it is whole cannot be told.
    Unknown,
    /// It could not be read now, for a passing reason.
    Unread,
}

/// What [`Vault::forget`] is to forget, made by [`Vault::forgetting`]:
/// the chunks of the Versions let go, and of those, the ones a Version
/// kept needs. Only those are kept in memory, however many Versions are
/// kept.
pub struct Forgetting {
    vault: [u8; 16],
    wrap: XChaCha20Poly1305,
    /// The Versions let go, by the caller's id for each.
    let_go: HashMap<[u8; 16], Version>,
    dropped: HashSet<[u8; 32]>,
    needed: HashSet<[u8; 32]>,
    /// Pinned chunks go on the word of the Versions kept.
    whole: bool,
    /// The chunks of the packs not given out yet that hold a chunk let go:
    /// such a pack has no hash to check, so its kept chunks are decrypted
    /// before it is rewritten (#202).
    ungiven: HashSet<[u8; 32]>,
    /// The File key of each chunk of `ungiven` a Version given holds.
    keys: HashMap<[u8; 32], FileKey>,
}

impl Forgetting {
    /// Keeps every chunk `version` needs, in any order, once or more: one
    /// let go is then kept whole too.
    ///
    /// Refused when `version` has been altered: then nothing is to be
    /// forgotten, as what it needs cannot be told.
    pub fn keep(&mut self, version: &Version) -> Result<()> {
        self.checked(version)?;
        let dropped = &self.dropped;
        (self.needed).extend(
            version
                .chunks
                .iter()
                .filter(|id| dropped.contains(*id))
                .copied(),
        );
        self.key_ungiven(version);
        Ok(())
    }

    /// Keeps `version`'s File key for its chunks in packs not given out.
    fn key_ungiven(&mut self, version: &Version) {
        for id in version
            .chunks
            .iter()
            .filter(|id| self.ungiven.contains(*id))
        {
            if !self.keys.contains_key(id) {
                self.keys.insert(*id, version.key.clone());
            }
        }
    }

    /// The Version let go as `id` is not forgotten after all, as one held
    /// here again: its chunks are kept, and it is not counted let go.
    pub fn spare(&mut self, id: [u8; 16]) {
        if let Some(version) = self.let_go.remove(&id) {
            (self.needed).extend(version.chunks.iter().copied());
        }
    }

    fn checked(&self, version: &Version) -> Result<()> {
        let keys = file_keys(&self.wrap, &version.key)?;
        if list_tag(&keys.list, &version.chunks, version.len) != blake3::Hash::from(version.tag) {
            return Err(Error("this Version has been altered".into()));
        }
        Ok(())
    }
}

/// The Devices and the Stores given to [`Vault::saw`].
pub type Seen = (Vec<[u8; 32]>, Vec<[u8; 16]>);

/// The days [`Vault::old_chunk_wait`] gives until set.
pub const OLD_CHUNK_WAIT: u32 = 30;

/// What was last given to [`Vault::shown_whole`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeAt {
    pub heads: Vec<u8>,
    /// Whether pinned chunks still go on the Catalog's word: not once
    /// another Agent stored chunks here since, or the caller doubted it.
    pub counts: bool,
    /// When it was shown whole, in ms since the epoch.
    pub since_ms: u64,
    /// How long it has waited since, as [`Vault::count_wait`] counted.
    pub waited_ms: u64,
    /// When [`Vault::count_wait`] last counted, in ms since the epoch.
    pub seen_ms: u64,
    /// The Device's start and clock since then it was last given; an empty
    /// id when never.
    pub boot: Boot,
}

/// Which start of the Device, and how long since it, by a clock that runs
/// on while the Device sleeps and is never set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Boot {
    pub id: String,
    pub ms: u64,
}

/// The pinned chunks no Version given to [`Naming::name`] names yet, made
/// by [`Vault::leftovers`]; needs no Vault, as the Catalog is read with it
/// free.
pub struct Naming {
    unnamed: HashSet<[u8; 32]>,
    /// The chunks of the packs not given out yet that hold one unnamed,
    /// and the File key of each a Version named holds, to check them
    /// before such a pack is rewritten (#202).
    ungiven: HashSet<[u8; 32]>,
    keys: HashMap<[u8; 32], FileKey>,
}

impl Naming {
    /// `version` names each of its chunks.
    pub fn name(&mut self, version: &Version) {
        for id in &version.chunks {
            self.unnamed.remove(id);
            if self.ungiven.contains(id) && !self.keys.contains_key(id) {
                self.keys.insert(*id, version.key.clone());
            }
        }
    }

    /// How many pinned chunks no Version given names.
    pub fn unnamed(&self) -> usize {
        self.unnamed.len()
    }
}

/// The lock on a Vault's directory, given up when dropped. Closing the
/// file is not enough: a program being started by another thread holds a
/// copy of the file until it runs, and with it the lock.
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// A checked Version's chunks, read one at a time with `next`. While it
/// lives, `forget` keeps them.
pub struct Chunks {
    keys: FileKeys,
    ids: Vec<[u8; 32]>,
    next: usize,
    reading: Arc<Mutex<HashMap<[u8; 32], usize>>>,
}

impl Drop for Chunks {
    fn drop(&mut self) {
        let mut reading = lock(&self.reading);
        for id in distinct(&self.ids) {
            if let Some(n) = reading.get_mut(&id) {
                *n -= 1;
                if *n == 0 {
                    reading.remove(&id);
                }
            }
        }
    }
}

impl Chunks {
    /// The next chunk of the contents from `vault`, the Vault that made
    /// this, or `None` past the last. Joined in order they are the
    /// Version's contents; the caller checks the length.
    pub fn next(&mut self, vault: &Vault) -> Result<Option<Vec<u8>>> {
        let Some(id) = self.ids.get(self.next) else {
            return Ok(None);
        };
        let chunk = vault.chunk(&self.keys, id)?;
        self.next += 1;
        Ok(Some(chunk))
    }
}

/// A Version's keys and chunk ids, to check it in each pack it is in:
/// made by [`Vault::checking`].
pub struct Checking {
    keys: FileKeys,
    ids: HashSet<[u8; 32]>,
}

/// What was newly found that may cost a Version its Copy in the Vault: an own
/// pack found damaged, a Version kept lost for one ([`Vault::lost_for`]), or
/// one doubted ([`Vault::doubt`]). Read without the Vault, so what was told
/// from it before can be known to be old where the Vault cannot be waited for.
#[derive(Debug, Default)]
pub struct Finds(Mutex<Found>);

#[derive(Debug, Default)]
struct Found {
    /// How often anything was.
    count: u64,
    /// `count` as the last pack was, and as each Version last was.
    pack: u64,
    versions: HashMap<[u8; 16], u64>,
}

/// What was found since [`Finds::count`] was told.
#[derive(Debug, PartialEq, Eq)]
pub struct Since {
    /// Whether a pack was: which Versions it costs, its chunks tell.
    pub pack: bool,
    /// The Versions that were by themselves, by the caller's ids.
    pub versions: Vec<[u8; 16]>,
}

impl Finds {
    /// How often anything was found.
    pub fn count(&self) -> u64 {
        lock(&self.0).count
    }

    /// What was once `count` was told.
    pub fn since(&self, count: u64) -> Since {
        let found = lock(&self.0);
        Since {
            pack: found.pack > count,
            versions: (found.versions.iter())
                .filter(|(_, at)| **at > count)
                .map(|(version, _)| *version)
                .collect(),
        }
    }

    fn pack(&self) {
        let mut found = lock(&self.0);
        found.count += 1;
        found.pack = found.count;
    }

    fn version(&self, version: [u8; 16]) {
        let mut found = lock(&self.0);
        found.count += 1;
        let at = found.count;
        found.versions.insert(version, at);
    }
}

/// Where the chunks read from one own pack are in it, to tell which Versions
/// read whole from it without the Vault: made by [`Vault::in_pack`].
pub struct InPack {
    path: PathBuf,
    places: HashMap<[u8; 32], (i64, i64)>,
    wrap: XChaCha20Poly1305,
    /// Opened for the first chunk checked.
    file: Option<File>,
}

impl InPack {
    /// Whether every chunk of `version` that was in the pack decrypts from
    /// its file, as [`Vault::reads_whole_in`] checks it, `true` too of one
    /// with none there. Damage it finds is not kept. One whose chunk list
    /// was altered says nothing of the pack, so it reads whole here. A read
    /// that fails for a passing reason fails.
    pub fn reads_whole(&mut self, version: &Version) -> Result<bool> {
        let mut here = (version.chunks.iter())
            .filter_map(|id| Some((id, *self.places.get(id)?)))
            .peekable();
        if here.peek().is_none() {
            return Ok(true);
        }
        let Ok(keys) = checked_keys(&self.wrap, version) else {
            return Ok(true);
        };
        for (id, (offset, size)) in here {
            let (true, Ok(at)) = ((0..=MAX_STORED).contains(&size), u64::try_from(offset)) else {
                return Ok(false);
            };
            let mut blob = vec![0; size as usize];
            let read = match &self.file {
                Some(file) => file.read_exact_at(&mut blob, at),
                None => File::open(&self.path)
                    .and_then(|file| self.file.insert(file).read_exact_at(&mut blob, at)),
            };
            match read {
                Ok(()) if opens(&keys, &blob, id, 0, size) => {}
                Ok(()) => return Ok(false),
                Err(e) if is_damage(&e) => return Ok(false),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(true)
    }
}

/// The subkeys of one File's content key.
struct FileKeys {
    id: [u8; 32],
    seal: XChaCha20Poly1305,
    list: [u8; 32],
    cut: u64,
}

impl Vault {
    /// Opens the Vault in `dir`, creating it if needed, and cuts away what
    /// a write interrupted by a crash left in the packs. Fails while another
    /// Vault is open on the same directory, and when the packs hold anything
    /// else the index does not know about (a missing or stale index):
    /// packs are never deleted on a guess. The newest pack cut short or
    /// gone, as on a failing disk, is closed and found damaged
    /// ([`Vault::damaged`]), its file left as it is.
    pub fn open(dir: &Path, library_key: &[u8; 32]) -> Result<Vault> {
        let packs = dir.join("packs");
        std::fs::create_dir_all(&packs)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("lock"))?;
        lock.try_lock()
            .map_err(|e| Error(format!("the Vault in {} is in use: {e}", dir.display())))?;
        // Given up on every way out from here, a failed open too.
        let lock = Lock(lock);

        let mut index = Connection::open(dir.join("index.sqlite"))?;
        index.execute_batch(
            "PRAGMA synchronous = FULL;
             PRAGMA fullfsync = ON;
             PRAGMA checkpoint_fullfsync = ON;
             CREATE TABLE IF NOT EXISTS chunks (
                 id     BLOB PRIMARY KEY,
                 pack   INTEGER NOT NULL,
                 offset INTEGER NOT NULL,
                 len    INTEGER NOT NULL
             ) WITHOUT ROWID;
             -- What a pack holds, so `forget` reads only the packs it
             -- may give back.
             CREATE INDEX IF NOT EXISTS chunks_by_pack ON chunks (pack, offset, len);
             CREATE TABLE IF NOT EXISTS pending (
                 one       INTEGER PRIMARY KEY CHECK (one = 1),
                 tail_pack INTEGER NOT NULL,
                 tail_end  INTEGER NOT NULL
             );
             -- Packs closed while they were the tail.
             CREATE TABLE IF NOT EXISTS closed (pack INTEGER PRIMARY KEY);
             -- The hash of each pack when it was first given out.
             CREATE TABLE IF NOT EXISTS hashes (
                 pack INTEGER PRIMARY KEY,
                 hash BLOB NOT NULL
             );
             -- The first pack whose hash was kept from its first giving
             -- out; a pack before it was first given out by a Vault that
             -- kept none.
             CREATE TABLE IF NOT EXISTS hashed_from (
                 one  INTEGER PRIMARY KEY CHECK (one = 1),
                 pack INTEGER NOT NULL
             );
             -- Only a closed pack can have been given out: the pack being
             -- filled, if any, is first given out from now on.
             INSERT OR IGNORE INTO hashed_from (one, pack)
                 SELECT 1, COALESCE(tail, 0)
                     + EXISTS (SELECT 1 FROM closed WHERE pack = tail)
                 FROM (SELECT MAX(pack) AS tail FROM chunks);
             CREATE TABLE IF NOT EXISTS vault (
                 one INTEGER PRIMARY KEY CHECK (one = 1),
                 id  BLOB NOT NULL
             );
             -- Chunks of transit packs, kept apart from the Vault's own:
             -- never read, never taken as stored.
             CREATE TABLE IF NOT EXISTS transit (
                 pack   INTEGER NOT NULL,
                 id     BLOB NOT NULL,
                 offset INTEGER NOT NULL,
                 len    INTEGER NOT NULL,
                 PRIMARY KEY (pack, id)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS transit_ids ON transit (id);
             -- Closed packs, own and transit, in the order they closed:
             -- the order of the map.
             CREATE TABLE IF NOT EXISTS mapped (
                 seq  INTEGER PRIMARY KEY,
                 pack INTEGER NOT NULL UNIQUE
             );
             -- Chunks of own packs `forget` deleted: kept in the map, as a
             -- Store may hold the pack, but never read.
             CREATE TABLE IF NOT EXISTS gone (
                 pack   INTEGER NOT NULL,
                 id     BLOB NOT NULL,
                 offset INTEGER NOT NULL,
                 len    INTEGER NOT NULL,
                 PRIMARY KEY (pack, id)
             ) WITHOUT ROWID;
             -- Packs `forget` wrote, closed at once: never the pack being
             -- filled, whatever their numbers.
             CREATE TABLE IF NOT EXISTS rewritten (pack INTEGER PRIMARY KEY);
             -- Packs `forget` is writing and has not recorded yet: any left
             -- when the Vault opens are deleted.
             CREATE TABLE IF NOT EXISTS rewriting (pack INTEGER PRIMARY KEY);
             -- Versions let go, by the caller's id, some of whose chunks
             -- only a pin kept: let go again once the Catalog is shown
             -- whole (ADR 0027).
             CREATE TABLE IF NOT EXISTS pin_held (version BLOB PRIMARY KEY) WITHOUT ROWID;
             -- Own closed packs found damaged (#201): no longer the hash
             -- they were first given out with, cut short, gone or on a bad
             -- sector, or holding a chunk that does not decrypt. Since
             -- when, in ms since the epoch, and whether the caller found
             -- that nothing holds one whole to mend it from.
             CREATE TABLE IF NOT EXISTS damaged (
                 pack     INTEGER PRIMARY KEY,
                 since_ms INTEGER NOT NULL,
                 unmended INTEGER NOT NULL DEFAULT 0
             );
             -- Versions, by the caller's id, whose Copies here the caller
             -- recorded lost as they did not read whole from a damaged
             -- pack: recorded again once it reads whole (#201).
             CREATE TABLE IF NOT EXISTS damage_lost (
                 version BLOB NOT NULL,
                 pack    INTEGER NOT NULL,
                 PRIMARY KEY (version, pack)
             ) WITHOUT ROWID;
             -- Versions let go, by the caller's id, some of whose chunks
             -- only a damaged pack kept, as `forget` leaves one as it is:
             -- let go again once it is mended (#201).
             CREATE TABLE IF NOT EXISTS damage_held (
                 version BLOB NOT NULL,
                 pack    INTEGER NOT NULL,
                 PRIMARY KEY (version, pack)
             ) WITHOUT ROWID;
             -- Chunks a write discarded here left with no put: pinned at
             -- the next opening as this Agent's own, not another's.
             CREATE TABLE IF NOT EXISTS discarded (id BLOB PRIMARY KEY) WITHOUT ROWID;
             -- What the Catalog held of each Device's changes when it was
             -- last shown whole, whether that still counts: not once
             -- another Agent stored chunks meanwhile, or the caller
             -- doubted it; since when, in ms since the epoch, how long the
             -- caller counted it waited since, and when it last counted.
             CREATE TABLE IF NOT EXISTS shown_whole (
                 one       INTEGER PRIMARY KEY CHECK (one = 1),
                 heads     BLOB NOT NULL,
                 counts    INTEGER NOT NULL,
                 since_ms  INTEGER NOT NULL DEFAULT 0,
                 waited_ms INTEGER NOT NULL DEFAULT 0,
                 seen_ms   INTEGER NOT NULL DEFAULT 0,
                 boot_id   TEXT NOT NULL DEFAULT '',
                 boot_ms   INTEGER NOT NULL DEFAULT 0
             );
             -- How many days after the Catalog is shown whole pinned
             -- chunks may go; NULL for never. No row: `OLD_CHUNK_WAIT`.
             CREATE TABLE IF NOT EXISTS old_chunk_wait (
                 one  INTEGER PRIMARY KEY CHECK (one = 1),
                 days INTEGER
             );
             -- Every Device and Store the caller ever said it saw, kept
             -- here so a Catalog restored from a backup cannot forget
             -- one (ADR 0027).
             CREATE TABLE IF NOT EXISTS seen_devices (id BLOB PRIMARY KEY) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS seen_stores (id BLOB PRIMARY KEY) WITHOUT ROWID;
             -- Every Device the caller said this Vault was opened for:
             -- more than one once a recovery or a rejoin kept it.
             CREATE TABLE IF NOT EXISTS owners (id BLOB PRIMARY KEY) WITHOUT ROWID;",
        )?;
        dated_shown_whole(&mut index)?;
        count_puts(&mut index)?;
        let mut id = [0; 16];
        random(&mut id)?;
        index.execute("INSERT OR IGNORE INTO vault (one, id) VALUES (1, ?1)", [id])?;
        let id: [u8; 16] = index.query_row("SELECT id FROM vault", [], |r| r.get(0))?;
        finish_forgetting(&index, &packs)?;
        let (tail, tail_closed) = find_tail(&index)?;
        let pending: Option<(i64, i64)> = index
            .query_row("SELECT tail_pack, tail_end FROM pending", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;

        let transit = dir.join("transit");
        // A transit pack left over is not needed: a Job still open fetches
        // its Version again.
        if transit.exists() {
            std::fs::remove_dir_all(&transit)?;
        }
        std::fs::create_dir_all(&transit)?;
        let last: Option<i64> = index.query_row(
            "SELECT MAX(pack) FROM (SELECT pack FROM chunks UNION ALL SELECT pack FROM transit
                 UNION ALL SELECT pack FROM gone)",
            [],
            |r| r.get(0),
        )?;
        let last = match last {
            None => 0,
            Some(n) if (1..u32::MAX as i64).contains(&n) => n as u32,
            Some(_) => return Err(corrupt("the index points outside any pack")),
        };

        let mut vault = Vault {
            id,
            index,
            packs,
            transit,
            last,
            writes: 0,
            gained: 0,
            unsettled: HashMap::new(),
            uncounted: HashMap::new(),
            reading: Arc::new(Mutex::new(HashMap::new())),
            doubted: Mutex::new(HashSet::new()),
            finds: Arc::default(),
            crash: None,
            wrap: XChaCha20Poly1305::new(&Key::from(blake3::derive_key(WRAP_CONTEXT, library_key))),
            tail,
            tail_closed,
            _lock: lock,
        };
        if let Some(pending) = pending {
            let (n, end) = vault.tail.unwrap_or((0, 0));
            // An Agent from before `find_tail` counted the chunks stored
            // afresh elsewhere kept the end of those still read from the
            // pack; the pack is cut to neither.
            let was = [end, vault.chunks_end(n)?];
            if pending.0 != i64::from(n) || !was.contains(&pending.1) {
                return Err(corrupt("an unfinished write does not match the index"));
            }
            vault.cut_to_tail()?;
            vault.index.execute("DELETE FROM pending", [])?;
        }
        let tail_damaged = vault.check_packs()?;
        // A pack being mended when the Vault last closed: its own file is
        // still the damaged one, mended again by the caller.
        for entry in std::fs::read_dir(&vault.packs)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == MENDING) {
                std::fs::remove_file(&path)?;
            }
        }
        // Packs closed before the Vault kept the order, in pack order, which
        // was the map's order then: once, as a Vault since keeps it.
        let kept: bool =
            (vault.index).query_row("SELECT EXISTS (SELECT 1 FROM mapped)", [], |r| r.get(0))?;
        if !kept {
            vault.index.execute(
                "INSERT OR IGNORE INTO mapped (pack)
                     SELECT DISTINCT pack FROM chunks WHERE pack != ?1 ORDER BY pack",
                [vault.filling().unwrap_or(0)],
            )?;
        }
        // Closed, so nothing joins it; a crash before it is kept as damaged
        // has it found again at the next opening.
        if let (true, Some((n, _))) = (tail_damaged, vault.tail) {
            vault.close()?;
            vault.keep_damaged(n)?;
        }
        Ok(vault)
    }

    /// A new random content key for a new File.
    pub fn new_file_key(&self) -> Result<FileKey> {
        let mut key = [0; 32];
        random(&mut key)?;
        Ok(FileKey(seal(&self.wrap, &key, WRAP_CONTEXT.as_bytes())?))
    }

    /// Stores `content` as a Version of the File whose key is `key`. Only
    /// chunks the Vault does not already hold for that File are stored.
    /// Once this returns, the Version survives a crash; if it fails, the
    /// packs are cut back to what the index holds.
    pub fn write(&mut self, key: &FileKey, content: impl Read) -> Result<Version> {
        let keys = self.file_keys(key)?;
        let stored = match self.store(&keys, content) {
            Ok((chunks, len, packed, afresh)) => {
                let closes = packed.own.then_some(packed.tail).flatten();
                let filling = (!packed.own).then_some(packed.tail).flatten();
                let gained = !packed.added.is_empty();
                let tag = *list_tag(&keys.list, &chunks, len).as_bytes();
                self.commit(
                    &packed.added,
                    (&chunks, &tag),
                    closes,
                    filling.map(|(n, _)| n),
                )
                .map(|()| (chunks, len, tag, packed.tail, packed.own, gained, afresh))
            }
            Err(e) => Err(e),
        };
        let (chunks, len, tag, tail, own, gained, afresh) = match stored {
            Ok(stored) => stored,
            Err(e) => {
                if self.cut_to_tail().is_ok() {
                    let _ = self.index.execute("DELETE FROM pending", []);
                }
                return Err(e);
            }
        };
        if own {
            self.tail_closed = true;
        } else if tail != self.tail {
            self.tail_closed = false;
        }
        self.tail = tail;
        self.last = self.last.max(tail.map_or(0, |(n, _)| n));
        // Only a write giving a chunk a pack besides a transit one, or
        // besides a damaged one, changes what `places` says of a Version
        // written before.
        if afresh || self.in_transit(&chunks)? {
            self.writes += 1;
        }
        if gained {
            self.gained += 1;
        }
        for id in distinct(&chunks) {
            *self.unsettled.entry(id).or_default() += 1;
        }
        *self.uncounted.entry(tag).or_default() += 1;
        Ok(Version {
            key: key.clone(),
            chunks,
            len,
            tag,
        })
    }

    /// Says the Catalog now records what `write` returned as `version`, or
    /// never will: until then `forget` keeps its chunks, even those no
    /// Version it is given needs. Once for each `write`; a write never
    /// settled holds its chunks until the Vault is opened again.
    pub fn settle(&mut self, version: &Version) {
        for id in distinct(&version.chunks) {
            if let Some(n) = self.unsettled.get_mut(&id) {
                *n -= 1;
                if *n == 0 {
                    self.unsettled.remove(&id);
                }
            }
        }
    }

    /// Says the Catalog records, or is about to record, what `write`
    /// returned as `version` as Version `id` held here, or as its Copy
    /// here. The Vault then counts that Version: once let go, and only
    /// then, it answers for the puts of that write (ADR 0025). A write
    /// never counted keeps its chunks for good, costing space, never data.
    ///
    /// Refused, changing nothing, when no write of `version` since the
    /// Vault opened is left uncounted, or `id` was counted with other
    /// contents.
    pub fn recorded(&mut self, id: [u8; 16], version: &Version) -> Result<()> {
        if !self.uncounted.contains_key(&version.tag) {
            return Err(Error("no write of this Version is left to count".into()));
        }
        let tx = self.index.transaction()?;
        count(&tx, &id, &version.tag)?;
        tx.commit()?;
        take_one(&mut self.uncounted, &version.tag);
        Ok(())
    }

    /// Says the Catalog will never record what `write` returned as
    /// `version` as a Version or Copy held here, as for a read found torn,
    /// or one whose contents are the File's newest Version already: it is
    /// settled, and its put taken back, so it never keeps its chunks from
    /// being forgotten. In place of `settle`, once for each `write` never
    /// `recorded`.
    ///
    /// Refused, changing nothing, when no write of `version` since the
    /// Vault opened is left uncounted.
    pub fn discard(&mut self, version: &Version) -> Result<()> {
        if !self.uncounted.contains_key(&version.tag) {
            return Err(Error("no write of this Version is left to discard".into()));
        }
        let tx = self.index.transaction()?;
        for id in distinct(&version.chunks) {
            tx.execute(
                "UPDATE puts SET n = n - 1 WHERE id = ?1 AND tag = ?2",
                params![id, version.tag],
            )?;
            tx.execute(
                "DELETE FROM puts WHERE id = ?1 AND tag = ?2 AND n <= 0",
                params![id, version.tag],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO discarded (id)
                     SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM puts WHERE id = ?1)",
                [id],
            )?;
        }
        tx.commit()?;
        take_one(&mut self.uncounted, &version.tag);
        self.settle(version);
        Ok(())
    }

    /// Says `version`, whose chunks the Vault already holds, is about to be
    /// recorded held here as the new Version `id` without a write, as a
    /// restore of an older Version's contents is: it puts its chunks, as a
    /// write would, and is counted, so they are forgotten only once it is
    /// let go too (ADR 0025). Call it before the Catalog records it.
    ///
    /// Refused, changing nothing, when a chunk of it is not held, as when
    /// the Version was forgotten meanwhile: it cannot be recorded held.
    pub fn hold(&mut self, id: [u8; 16], version: &Version) -> Result<()> {
        let tx = self.index.transaction()?;
        for chunk in distinct(&version.chunks) {
            if !held(&tx, &chunk)? {
                return Err(Error("a chunk of this Version is missing".into()));
            }
            put(&tx, &chunk, &version.tag)?;
        }
        count(&tx, &id, &version.tag)?;
        tx.commit()?;
        Ok(())
    }

    /// Says the Version `id`, `version`, whose chunks this Vault holds
    /// whole, is about to be recorded held here again without a write, as
    /// a Copy another Device recorded lost is. One counted and not let go
    /// since is as it was. Any other takes back each let go of its chunks
    /// that is still answered for, and puts each other chunk again, so it
    /// is counted afresh: a chunk forgotten and stored again since, by
    /// another write, is never taken as its own. Call it before the
    /// Catalog records it.
    ///
    /// Refused, changing nothing, when a chunk of it is not held.
    pub fn held_again(&mut self, id: [u8; 16], version: &Version) -> Result<()> {
        let tx = self.index.transaction()?;
        for chunk in distinct(&version.chunks) {
            if !held(&tx, &chunk)? {
                return Err(Error("a chunk of this Version is missing".into()));
            }
        }
        let counted: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM counted WHERE version = ?1 AND tag = ?2)",
            params![id, version.tag],
            |r| r.get(0),
        )?;
        if !counted {
            for chunk in distinct(&version.chunks) {
                let taken_back = tx.execute(
                    "DELETE FROM let_go WHERE id = ?1 AND version = ?2 AND tag = ?3",
                    params![chunk, id, version.tag],
                )?;
                if taken_back == 0 {
                    put(&tx, &chunk, &version.tag)?;
                }
            }
            count(&tx, &id, &version.tag)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What `write` would return for `content` under `key`, storing
    /// nothing, as to tell whether a file holds a Version.
    pub fn version_of(&self, key: &FileKey, content: impl Read) -> Result<Version> {
        let keys = self.file_keys(key)?;
        let (chunks, len) = cut(&keys, content, |_, _| Ok(()))?;
        let tag = *list_tag(&keys.list, &chunks, len).as_bytes();
        Ok(Version {
            key: key.clone(),
            chunks,
            len,
            tag,
        })
    }

    /// Records each Version of `let_go` that is counted as answering for
    /// one put of each of its chunks the Vault holds, pinned or not, and
    /// counts it no more, all in one transaction: so a Version let go
    /// again, as after a crash, or after its chunks went and others stored
    /// them again, never answers twice, nor for another's put. A Version
    /// not counted, as one written before the Vault counted, answers for
    /// nothing.
    fn record_let_go(&mut self, let_go: &HashMap<[u8; 16], Version>) -> Result<()> {
        let tx = self.index.transaction()?;
        for (id, version) in let_go {
            let counted = tx.execute(
                "DELETE FROM counted WHERE version = ?1 AND tag = ?2",
                params![id, version.tag],
            )?;
            if counted == 0 {
                continue;
            }
            for chunk in distinct(&version.chunks) {
                tx.execute(
                    "INSERT OR IGNORE INTO let_go (id, version, tag)
                         SELECT ?1, ?2, ?3
                         WHERE EXISTS (SELECT 1 FROM chunks WHERE id = ?1)",
                    params![chunk, id, version.tag],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether no Version but those let go can need chunk `id`: for each
    /// Version tag, its puts with that tag are at most the Versions let go
    /// with that tag that answer for one, and it has a put, or is pinned
    /// while the Catalog is shown `whole`. Every Version held here put each
    /// of its chunks with its own tag, by its own write or `hold`, and a
    /// Version answers only for a put it made itself, once; so then every
    /// Version that has this chunk is let go. A pinned chunk may also have
    /// Versions from before the count, which no put stands for: only the
    /// Catalog, shown whole, knows them, and keeps them (ADR 0027).
    fn freeable(&self, id: &[u8; 32], whole: bool) -> Result<bool> {
        let mut stmt = (self.index).prepare_cached(
            "SELECT CASE WHEN EXISTS (SELECT 1 FROM pinned WHERE id = ?1) THEN ?2
                    ELSE EXISTS (SELECT 1 FROM puts WHERE id = ?1 AND n > 0) END
                AND NOT EXISTS (
                    SELECT 1 FROM puts WHERE id = ?1
                        AND n > (SELECT COUNT(*) FROM let_go
                                 WHERE let_go.id = ?1 AND let_go.tag = puts.tag))",
        )?;
        Ok(stmt.query_row(params![id, whole], |r| r.get(0))?)
    }

    /// Writes the contents of `version` to `out`, exactly as written, one
    /// chunk at a time. Fails before writing anything if the Version's chunk
    /// list has been altered.
    pub fn read(&self, version: &Version, mut out: impl Write) -> Result<()> {
        let keys = self.checked_keys(version)?;
        let mut len = 0u64;
        for id in &version.chunks {
            let data = self.chunk(&keys, id)?;
            len += data.len() as u64;
            out.write_all(&data)?;
        }
        if len != version.len {
            return Err(Error(
                "this Version is not the length it was written".into(),
            ));
        }
        Ok(())
    }

    /// `read`, one chunk at a time, so a caller can let go of the Vault
    /// between chunks: the Version is checked once, here.
    pub fn chunks(&self, version: &Version) -> Result<Chunks> {
        let keys = self.checked_keys(version)?;
        let mut reading = lock(&self.reading);
        for id in distinct(&version.chunks) {
            *reading.entry(id).or_default() += 1;
        }
        Ok(Chunks {
            keys,
            ids: version.chunks.clone(),
            next: 0,
            reading: self.reading.clone(),
        })
    }

    /// The keys of `version`'s File, once its chunk list is checked.
    fn checked_keys(&self, version: &Version) -> Result<FileKeys> {
        checked_keys(&self.wrap, version)
    }

    /// One stored chunk, decrypted and checked against its id.
    fn chunk(&self, keys: &FileKeys, id: &[u8; 32]) -> Result<Vec<u8>> {
        let (n, offset, size): (u32, i64, i64) = self
            .index
            .query_row(
                "SELECT pack, offset, len FROM chunks WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| Error("a chunk of this Version is missing".into()))?;
        let inside = offset
            .checked_add(size)
            .is_some_and(|end| end <= PACK_LIMIT_I64);
        if !(0..=MAX_STORED).contains(&size) || offset < 0 || !inside {
            return Err(corrupt("an index entry points outside its pack"));
        }
        let mut blob = vec![0; size as usize];
        let read =
            File::open(self.pack_path(n)).and_then(|f| f.read_exact_at(&mut blob, offset as u64));
        if let Err(e) = read {
            if is_damage(&e) {
                self.found_damaged(n);
            }
            return Err(e.into());
        }
        let Some(data) = unseal(&keys.seal, &blob, id) else {
            self.found_damaged(n);
            return Err(Error("a chunk of this Version cannot be decrypted".into()));
        };
        if blake3::keyed_hash(&keys.id, &data) != *id {
            self.found_damaged(n);
            return Err(corrupt("a stored chunk does not match its id"));
        }
        Ok(data)
    }

    /// The numbers of the packs that hold `version`'s chunks, in the order
    /// they are first needed. A Version whose new chunks did not fit in the
    /// pack being filled has packs of its own, holding nothing else.
    pub fn packs(&self, version: &Version) -> Result<Vec<u32>> {
        let keys = self.file_keys(&version.key)?;
        if list_tag(&keys.list, &version.chunks, version.len) != blake3::Hash::from(version.tag) {
            return Err(Error("this Version has been altered".into()));
        }
        let mut packs = Vec::new();
        let mut own = true;
        for id in &version.chunks {
            let n: Option<u32> = self
                .index
                .query_row("SELECT pack FROM chunks WHERE id = ?1", [id], |r| r.get(0))
                .optional()?;
            let Some(n) = n else {
                own = false;
                break;
            };
            if !packs.contains(&n) {
                packs.push(n);
            }
        }
        if own {
            return Ok(packs);
        }
        // Not all in the Vault's own packs: the transit packs it went into
        // last.
        packs.clear();
        for id in &version.chunks {
            let n: Option<u32> =
                self.index
                    .query_row("SELECT MAX(pack) FROM transit WHERE id = ?1", [id], |r| {
                        r.get(0)
                    })?;
            let n = n.ok_or_else(|| Error("a chunk of this Version is missing".into()))?;
            if !packs.contains(&n) {
                packs.push(n);
            }
        }
        Ok(packs)
    }

    /// For each of `version`'s chunks, every pack holding it, own, transit
    /// and forgotten alike: where a Store may hold it, whichever pack this
    /// Vault put there. A chunk this Vault never held has none.
    pub fn places(&self, version: &Version) -> Result<Vec<Vec<u32>>> {
        let keys = self.file_keys(&version.key)?;
        if list_tag(&keys.list, &version.chunks, version.len) != blake3::Hash::from(version.tag) {
            return Err(Error("this Version has been altered".into()));
        }
        let mut stmt = self.index.prepare(
            "SELECT pack FROM chunks WHERE id = ?1 UNION SELECT pack FROM transit WHERE id = ?1
             UNION SELECT pack FROM gone WHERE id = ?1 ORDER BY pack",
        )?;
        let mut places = Vec::new();
        for id in &version.chunks {
            let packs = stmt
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<u32>>>()?;
            places.push(packs);
        }
        Ok(places)
    }

    /// Writes each of `contents`, as a Version of the File whose key comes
    /// with it, into new transit packs (ADR 0021), and returns each Version
    /// with the transit packs that hold it: [`Vault::transit`], one
    /// [`Transit::write`] each, then [`Vault::commit_transit`], with the
    /// Vault held throughout.
    pub fn write_transit<'k, R: Read>(
        &mut self,
        contents: impl IntoIterator<Item = (&'k FileKey, R)>,
    ) -> Result<Vec<(Version, Vec<u32>)>> {
        let mut transit = self.transit();
        let mut written = Vec::new();
        for (key, content) in contents {
            written.push(transit.write(key, content, || self.new_pack_number())?);
        }
        self.commit_transit(transit)?;
        Ok(written)
    }

    /// Starts writing transit packs (ADR 0021): Versions fetched only to be
    /// put in a Store. The [`Transit`] works apart from the Vault, which
    /// is needed only for a new pack's number, so saves and puts go on
    /// while Versions are cut and encrypted.
    pub fn transit(&self) -> Transit {
        Transit {
            wrap: self.wrap.clone(),
            dir: self.transit.clone(),
            file: None,
            made: Vec::new(),
            added: Vec::new(),
            placed: HashMap::new(),
            committed: false,
        }
    }

    /// Takes the next number of the Vault's pack sequence for a transit
    /// pack, so no other pack, own or transit, takes it.
    pub fn new_pack_number(&mut self) -> Result<u32> {
        let n = (self.last.checked_add(1))
            .filter(|n| *n < u32::MAX)
            .ok_or_else(|| Error("the Vault has no pack numbers left".into()))?;
        self.last = n;
        Ok(n)
    }

    /// Closes the transit packs `transit` wrote: once this returns they
    /// are mapped, after every pack closed before, and given out by `pack`
    /// like any closed pack, but `read` refuses their chunks. If it fails,
    /// they are deleted.
    pub fn commit_transit(&mut self, mut transit: Transit) -> Result<()> {
        if let Some((_, last, _)) = transit.file.take() {
            last.sync_all()?;
        }
        File::open(&self.transit)?.sync_all()?;
        let tx = self.index.transaction()?;
        for (id, n, offset, size) in &transit.added {
            tx.execute(
                "INSERT INTO transit (pack, id, offset, len) VALUES (?1, ?2, ?3, ?4)",
                params![n, id, offset, size],
            )?;
        }
        for n in &transit.made {
            tx.execute("INSERT INTO mapped (pack) VALUES (?1)", [n])?;
        }
        tx.commit()?;
        transit.committed = true;
        self.writes += 1;
        Ok(())
    }

    /// Deletes transit pack `n`'s file, once it is put where it is needed.
    /// Its place in the map and the index stays, as a Store holds it.
    pub fn drop_transit(&self, n: u32) -> Result<()> {
        match std::fs::remove_file(self.transit_path(n)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn transit_path(&self, n: u32) -> PathBuf {
        self.transit.join(format!("{n:08}.pack"))
    }

    /// Whether a transit pack holds any of `chunks`.
    fn in_transit(&self, chunks: &[[u8; 32]]) -> Result<bool> {
        let mut stmt = self
            .index
            .prepare_cached("SELECT 1 FROM transit WHERE id = ?1 LIMIT 1")?;
        for id in chunks {
            if stmt.exists([id])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether pack `n` is a transit pack: this Vault keeps no whole copy
    /// of it once it is put.
    pub fn is_transit(&self, n: u32) -> Result<bool> {
        Ok(self
            .index
            .query_row("SELECT 1 FROM transit WHERE pack = ?1 LIMIT 1", [n], |_| {
                Ok(())
            })
            .optional()?
            .is_some())
    }

    /// Whether pack `n` is one `forget` deleted: a Store may still hold
    /// it, and its place in the map and the index stays, but this Device
    /// keeps no copy of it to put back.
    pub fn forgotten(&self, n: u32) -> Result<bool> {
        Ok(self.index.query_row(
            "SELECT EXISTS (SELECT 1 FROM gone WHERE pack = ?1)
                 AND NOT EXISTS (SELECT 1 FROM chunks WHERE pack = ?1)",
            [n],
            |r| r.get(0),
        )?)
    }

    /// Makes the next `forget` die at `at`, as a process killed there
    /// would: for crash tests.
    #[doc(hidden)]
    pub fn crash_while_forgetting(&mut self, at: ForgetCrash) {
        self.crash = Some(at);
    }

    /// Starts forgetting `let_go`, the Versions this Device itself let go
    /// of here (ADR 0025), for [`Vault::forget`]. Every other Version that
    /// may share their chunks, which is any written with the same File
    /// key, of any File, is then given to [`Forgetting::keep`], which
    /// needs no Vault: the Catalog is read while the Vault is free.
    ///
    /// Each Version let go comes with its id, as given to `recorded`,
    /// `hold` or `held_again`: two Versions with the same contents are two
    /// Versions, and one let go again after a crash is the same one.
    ///
    /// `whole` says the caller has found the Catalog to hold what it held
    /// when last [`Vault::shown_whole`]: pinned chunks then go on the word
    /// of the Versions given to `keep`. It counts only while
    /// [`Vault::whole_at`] does.
    ///
    /// Refused when a Version given has been altered.
    pub fn forgetting(&self, let_go: &[([u8; 16], Version)], whole: bool) -> Result<Forgetting> {
        let whole = whole && self.whole_at()?.is_some_and(|w| w.counts);
        let mut plan = Forgetting {
            vault: self.id,
            wrap: self.wrap.clone(),
            let_go: HashMap::new(),
            dropped: HashSet::new(),
            needed: HashSet::new(),
            whole,
            ungiven: HashSet::new(),
            keys: HashMap::new(),
        };
        for (id, version) in let_go {
            plan.checked(version)?;
            plan.dropped.extend(version.chunks.iter().copied());
            plan.let_go.insert(*id, version.clone());
        }
        plan.ungiven = self.ungiven(&plan.dropped)?;
        let let_go: Vec<Version> = plan.let_go.values().cloned().collect();
        for version in &let_go {
            plan.key_ungiven(version);
        }
        Ok(plan)
    }

    /// Every chunk of the packs not given out yet that hold a chunk of
    /// `going`: such a pack has no hash to check its bytes against, so
    /// the chunks kept from it are decrypted with their File keys before
    /// it is rewritten (#202). A pack the one being filled closes after
    /// this is left as it is, as none of its keys are kept.
    fn ungiven(&self, going: &HashSet<[u8; 32]>) -> Result<HashSet<[u8; 32]>> {
        let from: u32 = self
            .index
            .query_row("SELECT pack FROM hashed_from", [], |r| r.get(0))?;
        let mut packs = BTreeSet::new();
        let mut stmt = (self.index).prepare_cached("SELECT pack FROM chunks WHERE id = ?1")?;
        for id in going {
            if let Some(n) = stmt.query_row([id], |r| r.get::<_, u32>(0)).optional()? {
                packs.insert(n);
            }
        }
        let mut stmt = (self.index).prepare_cached("SELECT id FROM chunks WHERE pack = ?1")?;
        let mut ungiven = HashSet::new();
        for n in packs {
            if n < from || self.kept_hash(n)?.is_some() {
                continue;
            }
            for id in stmt.query_map([n], |r| r.get::<_, [u8; 32]>(0))? {
                ungiven.insert(id?);
            }
        }
        Ok(ungiven)
    }

    /// Records that the Catalog, holding `heads` of each Device's changes
    /// as the caller tells them, was shown whole at `now_ms`: it lacks no
    /// change of this Device's that any other Catalog holds (ADR 0027).
    /// Pinned chunks then go on its word, once the caller's wait is over,
    /// while it still holds `heads`, until another Agent stores chunks in
    /// this Vault or the caller doubts it.
    pub fn shown_whole(&mut self, heads: &[u8], now_ms: u64) -> Result<()> {
        self.index.execute(
            "INSERT OR REPLACE INTO shown_whole
                 (one, heads, counts, since_ms, waited_ms, seen_ms)
                 VALUES (1, ?1, 1, ?2, 0, ?2)",
            params![heads, now_ms.min(i64::MAX as u64) as i64],
        )?;
        Ok(())
    }

    /// Counts the time since the caller last did, at `now_ms` by the wall
    /// clock, as waited since the Catalog was shown whole, but at most
    /// `most_ms`, and none when the clock went back; and keeps `boot`, the
    /// caller's clock since the Device started, for the caller to tell
    /// `most_ms` next time. Only while it counts. Returns what is kept
    /// then.
    pub fn count_wait(
        &mut self,
        now_ms: u64,
        most_ms: u64,
        boot: &Boot,
    ) -> Result<Option<WholeAt>> {
        let Some(at) = self.whole_at()? else {
            return Ok(None);
        };
        if at.counts {
            let gone = now_ms.saturating_sub(at.seen_ms).min(most_ms);
            self.index.execute(
                "UPDATE shown_whole SET waited_ms = ?1, seen_ms = ?2, boot_id = ?3, boot_ms = ?4",
                params![
                    at.waited_ms.saturating_add(gone).min(i64::MAX as u64) as i64,
                    now_ms.min(i64::MAX as u64) as i64,
                    boot.id,
                    boot.ms.min(i64::MAX as u64) as i64
                ],
            )?;
        }
        self.whole_at()
    }

    /// What was last given to [`Vault::shown_whole`], if anything.
    pub fn whole_at(&self) -> Result<Option<WholeAt>> {
        Ok(self
            .index
            .query_row(
                "SELECT heads, counts, since_ms, waited_ms, seen_ms, boot_id, boot_ms
                     FROM shown_whole",
                [],
                |r| {
                    let since_ms = r.get::<_, i64>(2)?.max(0) as u64;
                    Ok(WholeAt {
                        heads: r.get(0)?,
                        // A record with no time never counts: it was not
                        // made by `shown_whole`.
                        counts: r.get::<_, bool>(1)? && since_ms > 0,
                        since_ms,
                        waited_ms: r.get::<_, i64>(3)?.max(0) as u64,
                        seen_ms: r.get::<_, i64>(4)?.max(0) as u64,
                        boot: Boot {
                            id: r.get(5)?,
                            ms: r.get::<_, i64>(6)?.max(0) as u64,
                        },
                    })
                },
            )
            .optional()?)
    }

    /// Pinned chunks no longer go on the Catalog's word, until it is shown
    /// whole again: the caller found a sign it may have been rolled back.
    pub fn doubt_whole(&mut self) -> Result<()> {
        self.index
            .execute("UPDATE shown_whole SET counts = 0", [])?;
        Ok(())
    }

    /// How many days after the Catalog is shown whole pinned chunks may
    /// go, as set by [`Vault::set_old_chunk_wait`]; `None` for never.
    pub fn old_chunk_wait(&self) -> Result<Option<u32>> {
        let set: Option<Option<i64>> = (self.index)
            .query_row("SELECT days FROM old_chunk_wait", [], |r| r.get(0))
            .optional()?;
        Ok(match set {
            None => Some(OLD_CHUNK_WAIT),
            Some(days) => days.map(|d| d.clamp(0, u32::MAX as i64) as u32),
        })
    }

    /// Sets [`Vault::old_chunk_wait`]: `None` for never.
    pub fn set_old_chunk_wait(&mut self, days: Option<u32>) -> Result<()> {
        self.index.execute(
            "INSERT OR REPLACE INTO old_chunk_wait (one, days) VALUES (1, ?1)",
            [days],
        )?;
        Ok(())
    }

    /// Every pinned chunk the Vault holds, to give the ones no Version
    /// names to [`Vault::forget_leftovers`]: left by a crash, a torn read
    /// or a discarded write, or a Version no Catalog names (ADR 0027).
    pub fn leftovers(&self) -> Result<Naming> {
        let mut stmt = self.index.prepare(
            "SELECT id FROM pinned
                 WHERE EXISTS (SELECT 1 FROM chunks WHERE chunks.id = pinned.id)",
        )?;
        let unnamed: HashSet<[u8; 32]> =
            (stmt.query_map([], |r| r.get(0))?).collect::<rusqlite::Result<_>>()?;
        Ok(Naming {
            ungiven: self.ungiven(&unnamed)?,
            unnamed,
            keys: HashMap::new(),
        })
    }

    /// Gives back the space of the pinned chunks `naming` left unnamed,
    /// as [`Vault::forget`] does: but those `busy` needs, a write not
    /// settled yet holds, a read holds, or a counted put keeps. Only while
    /// the Catalog's word counts ([`Vault::whole_at`]); the caller checks
    /// its wait is over and that the Catalog still holds the heads.
    pub fn forget_leftovers(&mut self, naming: Naming, busy: &[Version]) -> Result<Forgot> {
        if !self.whole_at()?.is_some_and(|w| w.counts) {
            return Ok(Forgot::default());
        }
        let mut busy_chunks: HashSet<[u8; 32]> = HashSet::new();
        for version in busy {
            self.checked_keys(version)?;
            busy_chunks.extend(version.chunks.iter().copied());
        }
        let Naming {
            unnamed: dropped,
            keys,
            ..
        } = naming;
        let mut packs: BTreeSet<u32> = BTreeSet::new();
        for id in dropped.difference(&busy_chunks) {
            if !self.freeable(id, true)? {
                continue;
            }
            let mut stmt = (self.index).prepare_cached("SELECT pack FROM chunks WHERE id = ?1")?;
            if let Some(n) = stmt.query_row([id], |r| r.get(0)).optional()? {
                packs.insert(n);
            }
        }
        let mut by_pack: BTreeMap<u32, Vec<Placed>> = BTreeMap::new();
        {
            let mut stmt = self.index.prepare_cached(
                "SELECT id, pack, offset, len FROM chunks WHERE pack = ?1 ORDER BY offset",
            )?;
            for n in packs {
                let rows =
                    stmt.query_map([n], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                by_pack.insert(n, rows.collect::<rusqlite::Result<_>>()?);
            }
        }
        let needed = busy_chunks.clone();
        self.drop_unused(&dropped, &needed, &busy_chunks, by_pack, true, &keys)
    }

    /// The Versions let go, by the caller's id, some of whose chunks only
    /// a pin kept when they were forgotten: to let go again once the
    /// Catalog is shown whole, then given to [`Vault::relisted`].
    pub fn pin_held(&self) -> Result<Vec<[u8; 16]>> {
        let mut stmt = self.index.prepare("SELECT version FROM pin_held")?;
        let ids = stmt.query_map([], |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps that the caller saw each Device of `devices` and each Store
    /// of `stores`, for good: a Catalog restored from a backup may no
    /// longer name one, which may yet hold a change the Catalog lacks.
    pub fn saw(&mut self, devices: &[[u8; 32]], stores: &[[u8; 16]]) -> Result<()> {
        // Written, and synced, only when one is new: the Mover tells it
        // every Device and Store at every round.
        let (seen_devices, seen_stores) = self.seen()?;
        let new = devices.iter().any(|d| !seen_devices.contains(d))
            || stores.iter().any(|s| !seen_stores.contains(s));
        if !new {
            return Ok(());
        }
        let tx = self.index.transaction()?;
        for id in devices {
            tx.execute("INSERT OR IGNORE INTO seen_devices (id) VALUES (?1)", [id])?;
        }
        for id in stores {
            tx.execute("INSERT OR IGNORE INTO seen_stores (id) VALUES (?1)", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Keeps, for good, that this Vault was opened for the Device `device`,
    /// as each start of the Agent says: a recovery or a rejoin gives the
    /// Vault to a new Device, and the Versions its old self recorded are
    /// then not the new one's (ADR 0027).
    pub fn opened_for(&mut self, device: [u8; 32]) -> Result<()> {
        self.index
            .execute("INSERT OR IGNORE INTO owners (id) VALUES (?1)", [device])?;
        Ok(())
    }

    /// Every Device given to [`Vault::opened_for`].
    pub fn opened_by(&self) -> Result<Vec<[u8; 32]>> {
        let mut stmt = self.index.prepare("SELECT id FROM owners")?;
        let ids = stmt.query_map([], |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Every Device and every Store given to [`Vault::saw`].
    pub fn seen(&self) -> Result<Seen> {
        let mut devices = self.index.prepare("SELECT id FROM seen_devices")?;
        let devices = devices.query_map([], |r| r.get(0))?;
        let mut stores = self.index.prepare("SELECT id FROM seen_stores")?;
        let stores = stores.query_map([], |r| r.get(0))?;
        Ok((
            devices.collect::<rusqlite::Result<_>>()?,
            stores.collect::<rusqlite::Result<_>>()?,
        ))
    }

    /// Says the caller listed `ids`, given by [`Vault::pin_held`] or
    /// [`Vault::whole_again`], as let go again.
    pub fn relisted(&mut self, ids: &[[u8; 16]]) -> Result<()> {
        let tx = self.index.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM pin_held WHERE version = ?1", [id])?;
            tx.execute("DELETE FROM damage_held WHERE version = ?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Gives back the space of the chunks of the Versions `plan` lets go
    /// that no Version it keeps, nor one of `busy`, needs: `busy`, those a
    /// worker may be putting into a Store now, whose packs are therefore
    /// never rewritten. Only a chunk of a Version let go is ever dropped,
    /// and only one each of whose puts, by a write or `hold`, is answered
    /// for by the Version let go that made it, now or at an earlier
    /// forget; the chunks of a write not settled yet, and of a Version
    /// being read with `chunks`, are kept too. A Version written and
    /// settled after `plan` was made is kept only once given to `plan`.
    ///
    /// Each Version let go is recorded as answering for its puts before
    /// anything is dropped, and counted no more, in one transaction: so a
    /// Version forgotten again, after a crash, never answers twice.
    ///
    /// A pack all of whose chunks are dropped is deleted, the pack being
    /// filled too. A closed pack at least half of whose bytes are dropped
    /// has the others copied, as they are, into new packs under the
    /// Vault's next numbers, closed at once, and is deleted. A pack less
    /// unused is left whole, its chunks still read. A deleted pack's
    /// entries stay in the map, as a Store may hold it, and the new packs'
    /// are added at its end, so a map given out before is still where the
    /// next one starts. Every Version not let go reads the same before,
    /// during, after, and after a crash at any point.
    ///
    /// Only the packs holding a chunk that may go are looked at, so the
    /// time it takes follows what is let go, not the size of the Vault.
    ///
    /// Refused, changing nothing, when a Version of `busy` has been
    /// altered, or `plan` was made by another Vault.
    pub fn forget(&mut self, plan: Forgetting, busy: &[Version]) -> Result<Forgot> {
        if plan.vault != self.id {
            return Err(Error("this was made to forget in another Vault".into()));
        }
        let Forgetting {
            let_go,
            mut needed,
            dropped,
            whole,
            keys,
            ..
        } = plan;
        let mut busy_chunks: HashSet<[u8; 32]> = HashSet::new();
        for version in busy {
            self.checked_keys(version)?;
            busy_chunks.extend(version.chunks.iter().copied());
        }
        needed.extend(busy_chunks.iter().copied());
        self.record_let_go(&let_go)?;
        // A pack holding no chunk that may go gives nothing back.
        let mut packs: BTreeSet<u32> = BTreeSet::new();
        let mut pin_held: HashSet<[u8; 32]> = HashSet::new();
        for id in dropped.difference(&needed) {
            if !self.freeable(id, whole)? {
                if !whole && self.freeable(id, true)? {
                    pin_held.insert(*id);
                }
                continue;
            }
            let mut stmt = (self.index).prepare_cached("SELECT pack FROM chunks WHERE id = ?1")?;
            if let Some(n) = stmt.query_row([id], |r| r.get(0)).optional()? {
                packs.insert(n);
            }
        }
        let mut by_pack: BTreeMap<u32, Vec<Placed>> = BTreeMap::new();
        {
            let mut stmt = self.index.prepare_cached(
                "SELECT id, pack, offset, len FROM chunks WHERE pack = ?1 ORDER BY offset",
            )?;
            for n in packs {
                let rows =
                    stmt.query_map([n], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                by_pack.insert(n, rows.collect::<rusqlite::Result<_>>()?);
            }
        }
        // Kept only by a pin, they are let go again once the Catalog is
        // shown whole; this lost, it costs space, never data.
        for (v, version) in &let_go {
            if version.chunks.iter().any(|c| pin_held.contains(c)) {
                (self.index)
                    .execute("INSERT OR IGNORE INTO pin_held (version) VALUES (?1)", [v])?;
            }
        }
        let mut forgot =
            self.drop_unused(&dropped, &needed, &busy_chunks, by_pack, whole, &keys)?;
        let unread = self.let_go_in(&let_go, &forgot.unread)?;
        let unread: BTreeSet<[u8; 16]> = unread.into_iter().map(|(v, _)| v).collect();
        forgot.unread_let_go = unread.into_iter().collect();
        // Kept only by a pack left as it is, damaged, they are let go
        // again once it is mended (#201); this lost, it costs space,
        // never data.
        for (v, n) in self.let_go_in(&let_go, &forgot.damaged)? {
            (self.index).execute(
                "INSERT OR IGNORE INTO damage_held (version, pack)
                     SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM damaged WHERE pack = ?2)",
                params![v, n],
            )?;
        }
        Ok(forgot)
    }

    /// Each Version of `let_go` with a chunk in one of `packs`, with that
    /// pack.
    fn let_go_in(
        &self,
        let_go: &HashMap<[u8; 16], Version>,
        packs: &[u32],
    ) -> Result<BTreeSet<([u8; 16], u32)>> {
        let mut held = BTreeSet::new();
        if packs.is_empty() {
            return Ok(held);
        }
        let mut stmt = (self.index).prepare_cached("SELECT pack FROM chunks WHERE id = ?1")?;
        for (v, version) in let_go {
            for id in distinct(&version.chunks) {
                let n: Option<u32> = stmt.query_row([id], |r| r.get(0)).optional()?;
                if let Some(n) = n.filter(|n| packs.contains(n)) {
                    held.insert((*v, n));
                }
            }
        }
        Ok(held)
    }

    /// Drops the chunks of `dropped` that `needed` lacks, that no write
    /// holds unsettled and no read holds, from the packs of `by_pack`, each
    /// given with every chunk it holds, in order. `busy` chunks' packs are
    /// never rewritten. A pack not given out yet is rewritten only when
    /// every chunk kept from it decrypts with its File key in `keys`.
    fn drop_unused(
        &mut self,
        dropped: &HashSet<[u8; 32]>,
        needed: &HashSet<[u8; 32]>,
        busy: &HashSet<[u8; 32]>,
        by_pack: BTreeMap<u32, Vec<Placed>>,
        shown_whole: bool,
        keys: &HashMap<[u8; 32], FileKey>,
    ) -> Result<Forgot> {
        let reading: HashSet<[u8; 32]> = lock(&self.reading).keys().copied().collect();
        let filling = self.filling();
        let mut waiting = false;
        let mut whole = Vec::new();
        let mut rewrite: Vec<Rewrite> = Vec::new();
        // The chunks that go, whose counts then go with them.
        let mut going: Vec<[u8; 32]> = Vec::new();
        for (n, rows) in by_pack {
            let (mut total, mut unused, mut holds_busy) = (0i64, 0i64, false);
            let mut kept = Vec::new();
            let mut unused_ids = Vec::new();
            for row in rows {
                let (id, _, _, size) = row;
                total += size;
                holds_busy |= busy.contains(&id);
                if !dropped.contains(&id)
                    || needed.contains(&id)
                    || self.unsettled.contains_key(&id)
                    || !self.freeable(&id, shown_whole)?
                {
                    kept.push(row);
                } else if reading.contains(&id) {
                    waiting = true;
                    kept.push(row);
                } else {
                    unused += size;
                    unused_ids.push(id);
                }
            }
            if unused == 0 {
                continue;
            }
            if kept.is_empty() {
                whole.push(n);
                going.extend(unused_ids);
            } else if Some(n) != filling
                && !holds_busy
                && unused * 2 >= total
                && self.checkable(n, &kept, keys, shown_whole)?
            {
                rewrite.push((n, kept, unused_ids));
            }
        }
        if whole.is_empty() && rewrite.is_empty() {
            return Ok(Forgot {
                waiting,
                ..Forgot::default()
            });
        }

        let mut made: Vec<u32> = Vec::new();
        let mut left = Left::default();
        let copied = self.copy_kept(&mut rewrite, &mut made, &mut left, keys);
        let Left {
            damaged,
            unchecked,
            unread,
        } = left;
        let (added, hashes) = match copied {
            Ok(copied) => copied,
            Err(e) => {
                for n in &made {
                    let _ = std::fs::remove_file(self.pack_path(*n));
                }
                let _ = self.index.execute("DELETE FROM rewriting", []);
                return Err(e);
            }
        };
        for (_, _, unused_ids) in &mut rewrite {
            going.append(unused_ids);
        }
        if whole.is_empty() && rewrite.is_empty() {
            return Ok(Forgot {
                waiting,
                damaged,
                unchecked,
                unread,
                ..Forgot::default()
            });
        }
        if self.crash == Some(ForgetCrash::BeforeCommit) {
            panic!("the process dies before the rewrite is recorded");
        }
        let old: Vec<u32> = (whole.iter().copied())
            .chain(rewrite.iter().map(|(n, _, _)| *n))
            .collect();
        let tx = self.index.transaction()?;
        for n in &old {
            tx.execute(
                "INSERT INTO gone (pack, id, offset, len)
                     SELECT pack, id, offset, len FROM chunks WHERE pack = ?1",
                [n],
            )?;
            tx.execute("DELETE FROM chunks WHERE pack = ?1", [n])?;
            tx.execute("DELETE FROM damaged WHERE pack = ?1", [n])?;
        }
        for (id, n, offset, size) in &added {
            tx.execute(
                "INSERT INTO chunks (id, pack, offset, len) VALUES (?1, ?2, ?3, ?4)",
                params![id, n, offset, size],
            )?;
        }
        // A chunk stored again later starts its counts afresh.
        for id in &going {
            tx.execute("DELETE FROM puts WHERE id = ?1", [id])?;
            tx.execute("DELETE FROM let_go WHERE id = ?1", [id])?;
            tx.execute("DELETE FROM pinned WHERE id = ?1", [id])?;
            tx.execute("DELETE FROM discarded WHERE id = ?1", [id])?;
        }
        // Taken over the bytes copied from packs shown whole, so damage to
        // a new pack before it is first given out is refused too.
        for (n, hash) in &hashes {
            tx.execute(
                "INSERT OR REPLACE INTO hashes (pack, hash) VALUES (?1, ?2)",
                params![n, hash],
            )?;
        }
        for n in &made {
            tx.execute("INSERT INTO rewritten (pack) VALUES (?1)", [n])?;
            tx.execute("INSERT OR IGNORE INTO closed (pack) VALUES (?1)", [n])?;
        }
        mark_closed(&tx, &made)?;
        // A pack that becomes the tail only as the one after it went was
        // closed before; said so, so it is never appended to.
        if let (Some((n, _)), _) = find_tail(&tx)?
            && self.tail.is_some_and(|(old, _)| old != n)
        {
            tx.execute("INSERT OR IGNORE INTO closed (pack) VALUES (?1)", [n])?;
        }
        tx.execute("DELETE FROM rewriting", [])?;
        tx.commit()?;
        if self.crash == Some(ForgetCrash::AfterCommit) {
            panic!("the process dies before the old packs are deleted");
        }

        let mut freed = 0u64;
        for n in &old {
            let path = self.pack_path(*n);
            if let Ok(meta) = path.metadata() {
                freed += meta.len();
            }
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        File::open(&self.packs)?.sync_all()?;
        let new: u64 = added.iter().map(|(_, _, _, size)| *size as u64).sum();
        (self.tail, self.tail_closed) = find_tail(&self.index)?;
        // Chunks moved: what `places` says of a Version may have changed.
        self.writes += 1;
        Ok(Forgot {
            freed: freed.saturating_sub(new),
            waiting,
            damaged,
            unchecked,
            unread,
            ..Forgot::default()
        })
    }

    /// Copies the `kept` chunks of each pack of `rewrite`, as they are,
    /// into new packs of at most [`PACK_LIMIT`], each recorded as being
    /// written before it is made and pushed to `made`. Returns where each
    /// chunk went, and each new pack's hash; the packs are on disk,
    /// synced, once it returns.
    ///
    /// Only a pack shown whole is copied: one that no longer has the hash
    /// it was first given out with is taken out of `rewrite` and pushed to
    /// `left.damaged`, and one whose hash cannot be told is taken out too
    /// and pushed to `left.unchecked`, so no damage seen ever goes into a
    /// new pack under a hash of its own; one that cannot be read now is
    /// taken out and pushed to `left.unread`.
    fn copy_kept(
        &mut self,
        rewrite: &mut Vec<Rewrite>,
        made: &mut Vec<u32>,
        left: &mut Left,
        keys: &HashMap<[u8; 32], FileKey>,
    ) -> Result<Copied> {
        let mut added = Vec::new();
        let mut hashes = Vec::new();
        let mut out: Option<(u32, File, i64, blake3::Hasher)> = None;
        let mut copied = Vec::new();
        for (n, kept, unused) in std::mem::take(rewrite) {
            let bytes = match self.checked_pack(n, &kept, keys)? {
                Checked::Whole(bytes) => bytes,
                Checked::Damaged => {
                    self.found_damaged(n);
                    left.damaged.push(n);
                    continue;
                }
                Checked::Unknown => {
                    left.unchecked.push(n);
                    continue;
                }
                Checked::Unread => {
                    left.unread.push(n);
                    continue;
                }
            };
            for &(id, _, offset, size) in &kept {
                let blob = (usize::try_from(offset).ok())
                    .filter(|_| (0..=MAX_STORED).contains(&size))
                    .and_then(|at| bytes.get(at..at + size as usize))
                    .ok_or_else(|| corrupt("an index entry points outside its pack"))?;
                if out
                    .as_ref()
                    .is_none_or(|(_, _, end, _)| end + size > PACK_LIMIT_I64)
                {
                    if let Some((done, full, _, hasher)) = out.take() {
                        full.sync_all()?;
                        hashes.push((done, *hasher.finalize().as_bytes()));
                    }
                    let n = self.new_pack_number()?;
                    self.index
                        .execute("INSERT INTO rewriting (pack) VALUES (?1)", [n])?;
                    made.push(n);
                    let file = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .open(self.pack_path(n))?;
                    out = Some((n, file, 0, blake3::Hasher::new()));
                }
                let (to, file, end, hasher) = out.as_mut().expect("opened above");
                file.write_all_at(blob, *end as u64)?;
                hasher.update(blob);
                added.push((id, *to, *end, size));
                *end += size;
            }
            copied.push((n, kept, unused));
        }
        *rewrite = copied;
        if let Some((n, last, _, hasher)) = out {
            last.sync_all()?;
            hashes.push((n, *hasher.finalize().as_bytes()));
        }
        File::open(&self.packs)?.sync_all()?;
        Ok((added, hashes))
    }

    /// Whether pack `n`, to be rewritten keeping `kept`, can be checked
    /// first: it was given out, so its hash checks it, or every chunk of
    /// `kept` has its File key in `keys`, or no Version but those let go
    /// can need it, so its bytes matter to none. One holding a chunk a
    /// write not recorded yet, a pin, or a Version the Catalog lacks keeps,
    /// with no key in hand, is left as it is: that costs space, never data
    /// (#202).
    fn checkable(
        &self,
        n: u32,
        kept: &[Placed],
        keys: &HashMap<[u8; 32], FileKey>,
        shown_whole: bool,
    ) -> Result<bool> {
        let from: u32 = self
            .index
            .query_row("SELECT pack FROM hashed_from", [], |r| r.get(0))?;
        if n < from || self.kept_hash(n)?.is_some() {
            return Ok(true);
        }
        for (id, ..) in kept {
            if !keys.contains_key(id) && !self.freeable(id, shown_whole)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Reads closed pack `n` whole, to be rewritten, and checks it against
    /// the hash it was first given out with. One that cannot be read
    /// whole, as one cut short, gone or on a bad sector, is damaged too:
    /// left as it is, so it never keeps every other pack from giving its
    /// space back; one that cannot be read now for a passing reason is
    /// left as it is this time, found damaged for nothing. One found
    /// damaged already is never rewritten. A pack not given out yet has no hash, so each chunk of
    /// `kept` with its File key in `keys` is decrypted from its bytes
    /// instead, and no damage a Version could need goes into a new pack
    /// under a hash of its own (#202); [`Vault::checkable`] has made sure
    /// no other chunk of `kept` is needed.
    fn checked_pack(
        &self,
        n: u32,
        kept: &[Placed],
        keys: &HashMap<[u8; 32], FileKey>,
    ) -> Result<Checked> {
        let from: u32 = self
            .index
            .query_row("SELECT pack FROM hashed_from", [], |r| r.get(0))?;
        if n < from {
            return Ok(Checked::Unknown);
        }
        // Found damaged already, as one damaged before it was first given
        // out, whose bytes still have that hash (#202): its damage never
        // goes into a new pack, out of sight (#201).
        let found: bool = self.index.query_row(
            "SELECT EXISTS (SELECT 1 FROM damaged WHERE pack = ?1)",
            [n],
            |r| r.get(0),
        )?;
        if found {
            return Ok(Checked::Damaged);
        }
        let hash = self.kept_hash(n)?;
        let mut bytes = vec![0; self.pack_len(n)? as usize];
        let read = File::open(self.pack_path(n)).and_then(|f| f.read_exact_at(&mut bytes, 0));
        match read {
            Err(e) if is_damage(&e) => return Ok(Checked::Damaged),
            // A passing failure, such as too many files open: left as it
            // is this time, keeping no other pack from giving space back.
            Err(_) => return Ok(Checked::Unread),
            Ok(()) => {}
        }
        let whole = match hash {
            Some(hash) => hash == *blake3::hash(&bytes).as_bytes(),
            None => {
                let mut whole = true;
                for (id, _, offset, size) in kept {
                    if let Some(key) = keys.get(id) {
                        whole &= opens(&self.file_keys(key)?, &bytes, id, *offset, *size);
                    }
                }
                whole
            }
        };
        Ok(match whole {
            true => Checked::Whole(bytes),
            false => Checked::Damaged,
        })
    }

    /// Counts the writes since the Vault opened that may have given a
    /// chunk written before another pack: transit writes, and own writes
    /// of chunks a transit pack holds. While it stays the same, no chunk
    /// gained a pack ([`Vault::places`]).
    pub fn writes(&self) -> u64 {
        self.writes
    }

    /// Counts the own writes since the Vault opened that stored a chunk
    /// it held in no own pack before. While it and [`Vault::writes`] stay
    /// the same, a chunk [`Vault::places`] gives no pack still has none.
    pub fn gained(&self) -> u64 {
        self.gained
    }

    /// This Vault's random id, made with it: a Vault made again in the
    /// same place has another one.
    pub fn id(&self) -> [u8; 16] {
        self.id
    }

    /// The number of the pack being filled, which `pack` does not give out
    /// until it is closed, if there is one.
    pub fn filling(&self) -> Option<u32> {
        self.tail.filter(|_| !self.tail_closed).map(|(n, _)| n)
    }

    /// Closes the pack being filled, so it can be given out with `pack`;
    /// the next Version starts a new one.
    ///
    /// Never close per File or per Version: a pack holding one small File
    /// shows that File's size and when it was saved, which batching small
    /// Versions into packs exists to hide (ADR 0005), and costs one upload
    /// each. A pack closes by itself when full; the Mover closes the one
    /// being filled only once it has waited long enough (a timer) or the
    /// pack has grown large enough, and never because one File changed.
    pub fn close(&mut self) -> Result<()> {
        if let Some((n, _)) = self.tail
            && !self.tail_closed
        {
            let tx = self.index.transaction()?;
            tx.execute("INSERT OR IGNORE INTO closed (pack) VALUES (?1)", [n])?;
            mark_closed(&tx, &[n])?;
            tx.commit()?;
            self.tail_closed = true;
        }
        Ok(())
    }

    /// Pack `n`, what a Store is given (ADR 0005). Only a closed pack is
    /// given out, so a Store never holds a pack that later grows: putting
    /// one again each time it grew would cost a whole upload per small File
    /// and show each File's size and time in the jumps.
    ///
    /// The pack's hash is kept the first time it is given out, and a pack
    /// that no longer has it is refused, so damage on this disk is never
    /// handed to a Store or another Device. A pack `forget` made has its
    /// hash from the bytes it copied, taken as they were written. Damage
    /// before a pack is first given out is hashed with it: a caller
    /// counting a Version as held in a Store checks it first with
    /// [`Vault::check_in_pack`] (#202).
    pub fn pack(&self, n: u32) -> Result<Pack> {
        if self.tail.is_some_and(|(last, _)| last == n) && !self.tail_closed {
            return Err(Error(format!(
                "pack {n} is still being filled; close it first"
            )));
        }
        if self.forgotten(n)? {
            return Err(Error(format!("pack {n} is no longer held on this Device")));
        }
        let mut bytes = vec![0; self.pack_len(n)? as usize];
        let path = match self.is_transit(n)? {
            true => self.transit_path(n),
            false => self.pack_path(n),
        };
        if let Err(e) = File::open(path).and_then(|f| f.read_exact_at(&mut bytes, 0)) {
            if is_damage(&e) {
                self.found_damaged(n);
            }
            return Err(e.into());
        }
        let pack = Pack {
            name: self.pack_name(n),
            bytes,
        };
        match self.kept_hash(n)? {
            Some(kept) if kept != pack.hash() => {
                self.found_damaged(n);
                return Err(corrupt(&format!(
                    "pack {n} has changed since it was first given out"
                )));
            }
            Some(_) => {}
            None => {
                self.index.execute(
                    "INSERT OR IGNORE INTO hashes (pack, hash) VALUES (?1, ?2)",
                    params![n, pack.hash()],
                )?;
            }
        }
        Ok(pack)
    }

    /// The hash pack `n` had when `pack` first gave it out, which every
    /// Store it was put in was given, without reading the pack; for a pack
    /// `forget` made, the hash it was written with, which it is first
    /// given out with too. `None` when it has not been given out yet, or
    /// was first given out before the Vault kept hashes, so its first hash
    /// is not known.
    pub fn given_hash(&self, n: u32) -> Result<Option<[u8; 32]>> {
        let from: u32 = self
            .index
            .query_row("SELECT pack FROM hashed_from", [], |r| r.get(0))?;
        if n < from {
            return Ok(None);
        }
        self.kept_hash(n)
    }

    /// Keeps that own pack `n` was found damaged, unless it is a transit
    /// pack, which the caller drops and writes again (#202), the pack
    /// being filled, which is checked as it is first given out, or holds
    /// no chunk read from it any more. A failure to keep it is not said:
    /// the damage is found again at the next read.
    fn found_damaged(&self, n: u32) {
        if self.filling() != Some(n) {
            let _ = self.keep_damaged(n);
        }
    }

    fn keep_damaged(&self, n: u32) -> Result<()> {
        let kept = self.index.execute(
            "INSERT OR IGNORE INTO damaged (pack, since_ms)
                 SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM transit WHERE pack = ?1)
                     AND EXISTS (SELECT 1 FROM chunks WHERE pack = ?1)",
            params![n, now_ms() as i64],
        )?;
        if kept > 0 {
            self.finds.pack();
        }
        Ok(())
    }

    /// What is newly found that may cost a Version its Copy here.
    pub fn finds(&self) -> Arc<Finds> {
        self.finds.clone()
    }

    /// Where the chunks read from own pack `n` are, to check many Versions
    /// in it without holding the Vault. A pack forgotten since holds none.
    pub fn in_pack(&self, n: u32) -> Result<InPack> {
        let mut stmt =
            (self.index).prepare_cached("SELECT id, offset, len FROM chunks WHERE pack = ?1")?;
        let places = stmt
            .query_map([n], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(InPack {
            path: self.pack_path(n),
            places,
            wrap: self.wrap.clone(),
            file: None,
        })
    }

    /// The own packs found damaged (#201), as `pack`, a read, a check or
    /// `forget` found them, that still hold a chunk read from them, in
    /// pack order. A new write never takes a chunk held in one as stored:
    /// it stores it afresh.
    pub fn damaged(&self) -> Result<Vec<Damaged>> {
        let mut stmt = self.index.prepare(
            "SELECT pack, since_ms, unmended FROM damaged
                 WHERE EXISTS (SELECT 1 FROM chunks WHERE chunks.pack = damaged.pack)
                 ORDER BY pack",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut lost = self
            .index
            .prepare("SELECT version FROM damage_lost WHERE pack = ?1 ORDER BY version")?;
        let mut damaged = Vec::new();
        for (pack, since_ms, unmended) in rows {
            damaged.push(Damaged {
                pack,
                since_ms: since_ms.max(0) as u64,
                given: self.given_hash(pack)?,
                unmended,
                lost: lost
                    .query_map([pack], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?,
            });
        }
        Ok(damaged)
    }

    /// Whether own pack `n`, given out, still has the hash it was first
    /// given out with: `false` when it does not, or is cut short, gone or
    /// on a bad sector. A read that fails for a passing reason fails.
    pub fn reads_as_given(&self, n: u32) -> Result<bool> {
        let given = self
            .given_hash(n)?
            .ok_or_else(|| Error(format!("pack {n} has no hash it was first given out with")))?;
        let mut bytes = vec![0; self.pack_len(n)? as usize];
        match File::open(self.pack_path(n)).and_then(|f| f.read_exact_at(&mut bytes, 0)) {
            Ok(()) => Ok(*blake3::hash(&bytes).as_bytes() == given),
            Err(e) if is_damage(&e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes `bytes` back as own pack `n`, found damaged, in place: only
    /// when they are the pack it first gave out, by its length and the
    /// hash every Store was given ([`Vault::given_hash`]). They go to a
    /// file beside it, synced, which then takes its name. Then the pack is
    /// no longer found damaged ([`Vault::whole_again`]). A crash before
    /// the rename leaves the damaged pack, to mend again; one after it
    /// leaves the whole pack still found damaged, which the caller tells
    /// by reading it ([`Vault::reads_as_given`]) and clears. The pack's
    /// place in the map never changes.
    pub fn mend(&mut self, n: u32, bytes: &[u8]) -> Result<()> {
        if self.is_transit(n)? || self.forgotten(n)? || self.filling() == Some(n) {
            return Err(Error(format!(
                "pack {n} is not a closed pack of this Vault's own"
            )));
        }
        let given = self
            .given_hash(n)?
            .ok_or_else(|| Error(format!("pack {n} has no hash it was first given out with")))?;
        if bytes.len() as u64 != self.pack_len(n)? || *blake3::hash(bytes).as_bytes() != given {
            return Err(Error(format!(
                "these are not the bytes pack {n} was first given out with"
            )));
        }
        let mending = self.packs.join(format!("{n:08}.{MENDING}"));
        let written = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&mending)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&mending, self.pack_path(n)))
            .and_then(|()| File::open(&self.packs)?.sync_all());
        if let Err(e) = written {
            let _ = std::fs::remove_file(&mending);
            return Err(e.into());
        }
        self.whole_now(n)?;
        Ok(())
    }

    /// Says pack `n`, found damaged, reads whole after all: it has the hash
    /// it was first given out with, as after a crash between `mend`'s
    /// rename and its record, or, with none, every Version the caller
    /// knows with a chunk in it reads whole, as after a read that failed
    /// for a passing reason. It is no longer found damaged
    /// ([`Vault::whole_again`]).
    ///
    /// Refused, returning `false`, when its file is gone, or shorter than
    /// the chunks read from it: one of them no Version the caller knows
    /// needs, as a write a crash left unrecorded, may still be written
    /// again, and must then be stored afresh. The pack stays found damaged.
    pub fn whole_now(&mut self, n: u32) -> Result<bool> {
        let len = match self.pack_path(n).metadata() {
            Ok(meta) => meta.len(),
            Err(e) if is_damage(&e) => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if len < self.chunks_end(n)? as u64 {
            return Ok(false);
        }
        self.index
            .execute("DELETE FROM damaged WHERE pack = ?1", [n])?;
        Ok(true)
    }

    /// Where the last chunk still read from own pack `n` ends in it; 0 when
    /// none is.
    fn chunks_end(&self, n: u32) -> Result<i64> {
        Ok(self.index.query_row(
            "SELECT COALESCE(MAX(offset + len), 0) FROM chunks WHERE pack = ?1",
            [n],
            |r| r.get(0),
        )?)
    }

    /// Keeps that the caller found nothing holding damaged pack `n` whole
    /// to mend it from: [`Vault::damaged`] says so from now on.
    pub fn unmended(&mut self, n: u32) -> Result<()> {
        self.index
            .execute("UPDATE damaged SET unmended = 1 WHERE pack = ?1", [n])?;
        Ok(())
    }

    /// Keeps that the caller records lost the Copies here of `versions`,
    /// by its ids, as they do not read whole from damaged pack `n`: kept
    /// before the caller records them, so a crash between the two still
    /// shows them, and they are recorded again once the pack reads whole
    /// ([`Vault::whole_again`]).
    pub fn lost_for(&mut self, n: u32, versions: &[[u8; 16]]) -> Result<()> {
        let tx = self.index.transaction()?;
        let mut kept = Vec::new();
        for v in versions {
            let new = tx.execute(
                "INSERT OR IGNORE INTO damage_lost (version, pack) VALUES (?1, ?2)",
                params![v, n],
            )?;
            kept.extend((new > 0).then_some(*v));
        }
        tx.commit()?;
        kept.into_iter().for_each(|v| self.finds.version(v));
        Ok(())
    }

    /// Says a use of Version `id` held here failed, as a read or a put to
    /// a Store: kept for [`Vault::take_doubted`], until the Vault is opened
    /// again, so the caller looks whether its Copy here is lost. Not kept while
    /// no pack is found damaged, or it is kept lost for each one that is
    /// ([`Vault::lost_for`]): nothing new can be told.
    pub fn doubt(&self, id: [u8; 16]) -> Result<()> {
        let new: bool = self.index.query_row(
            "SELECT EXISTS (SELECT 1 FROM damaged
                 WHERE EXISTS (SELECT 1 FROM chunks WHERE chunks.pack = damaged.pack)
                     AND NOT EXISTS (SELECT 1 FROM damage_lost
                         WHERE version = ?1 AND damage_lost.pack = damaged.pack))",
            [id],
            |r| r.get(0),
        )?;
        if new {
            lock(&self.doubted).insert(id);
            self.finds.version(id);
        }
        Ok(())
    }

    /// The Versions [`Vault::doubt`] kept, by the caller's ids, kept no
    /// more: one the caller cannot tell now it doubts again.
    pub fn take_doubted(&self) -> Vec<[u8; 16]> {
        lock(&self.doubted).drain().collect()
    }

    /// What waited on a pack found damaged that no longer is, mended,
    /// found whole after all, or forgotten: the Versions let go that only
    /// it kept, to list as let go again and then give to
    /// [`Vault::relisted`], and the Versions whose Copies here were
    /// recorded lost for it, with the pack, to record again where they
    /// read whole and then give to [`Vault::found_again`].
    pub fn whole_again(&self) -> Result<WholeAgain> {
        let mut relist = self.index.prepare(
            "SELECT DISTINCT version FROM damage_held
                 WHERE pack NOT IN (SELECT pack FROM damaged
                     WHERE EXISTS (SELECT 1 FROM chunks WHERE chunks.pack = damaged.pack))",
        )?;
        let relist = relist
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut lost = self.index.prepare(
            "SELECT version, pack FROM damage_lost
                 WHERE pack NOT IN (SELECT pack FROM damaged
                     WHERE EXISTS (SELECT 1 FROM chunks WHERE chunks.pack = damaged.pack))",
        )?;
        let lost = lost
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(WholeAgain { relist, lost })
    }

    /// Says the caller dealt with `lost`, given by [`Vault::whole_again`].
    pub fn found_again(&mut self, lost: &[([u8; 16], u32)]) -> Result<()> {
        let tx = self.index.transaction()?;
        for (v, n) in lost {
            tx.execute(
                "DELETE FROM damage_lost WHERE version = ?1 AND pack = ?2",
                params![v, n],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The ids of the chunks pack `n` holds. They are keyed hashes, so
    /// they say nothing about the contents.
    pub fn chunks_in(&self, n: u32) -> Result<Vec<[u8; 32]>> {
        let mut stmt = self.index.prepare(
            "SELECT id FROM chunks WHERE pack = ?1 UNION SELECT id FROM transit WHERE pack = ?1
             UNION SELECT id FROM gone WHERE pack = ?1",
        )?;
        let ids = stmt
            .query_map([n], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<[u8; 32]>>>()?;
        Ok(ids)
    }

    /// What [`Vault::check_in_pack`] and [`Vault::check_given`] check a
    /// Version by, made once for it, however many packs it is checked in.
    pub fn checking(&self, version: &Version) -> Result<Checking> {
        Ok(Checking {
            keys: self.checked_keys(version)?,
            ids: version.chunks.iter().copied().collect(),
        })
    }

    /// Decrypts and checks each of the Version's chunks held in pack `n`,
    /// read from pack `n`'s own file, transit or own, wherever else the
    /// Vault holds them; returns their ids, and fails on the first that is
    /// damaged, or when pack `n` is no longer held here.
    pub fn check_in_pack(&self, n: u32, checking: &Checking) -> Result<Vec<[u8; 32]>> {
        if self.forgotten(n)? {
            return Err(Error(format!("pack {n} is no longer held on this Device")));
        }
        let path = match self.is_transit(n)? {
            true => self.transit_path(n),
            false => self.pack_path(n),
        };
        let checked = self.check_in_file(n, &path, checking)?;
        checked.ok_or_else(|| does_not_decrypt(n))
    }

    /// Whether every chunk of the Version held in own pack `n` decrypts
    /// from its file, as [`Vault::check_in_pack`] checks it: `false` only
    /// for damage, which keeps the pack found damaged. A read that fails
    /// for a passing reason, such as too many files open, fails instead,
    /// telling nothing.
    pub fn reads_whole_in(&self, n: u32, checking: &Checking) -> Result<bool> {
        if self.forgotten(n)? || self.is_transit(n)? {
            return Err(Error(format!("pack {n} is not an own pack held here")));
        }
        Ok(self
            .check_in_file(n, &self.pack_path(n), checking)?
            .is_some())
    }

    /// [`Vault::check_chunks`] from the file at `path`, opened only for a
    /// chunk to check, so a Version with none there is not refused for a
    /// pack gone.
    fn check_in_file(
        &self,
        n: u32,
        path: &Path,
        checking: &Checking,
    ) -> Result<Option<Vec<[u8; 32]>>> {
        let mut file: Option<File> = None;
        self.check_chunks(n, checking, |offset, blob| {
            let file = match &mut file {
                Some(file) => file,
                None => file.insert(File::open(path)?),
            };
            file.read_exact_at(blob, offset)?;
            Ok(true)
        })
    }

    /// Decrypts and checks each of the Version's chunks held in pack `n`
    /// from `pack`, as [`Vault::pack`] gave it out, before it is put;
    /// returns their ids, and fails on the first that is damaged.
    pub fn check_given(&self, n: u32, pack: &Pack, checking: &Checking) -> Result<Vec<[u8; 32]>> {
        let checked = self.check_chunks(n, checking, |offset, blob| {
            Ok((usize::try_from(offset).ok())
                .and_then(|at| pack.bytes.get(at..at.checked_add(blob.len())?))
                .map(|bytes| blob.copy_from_slice(bytes))
                .is_some())
        })?;
        checked.ok_or_else(|| does_not_decrypt(n))
    }

    /// Checks each chunk of the Version held in pack `n`, read with `read`,
    /// which fills a buffer from an offset in the pack, `false` when the
    /// pack is too short for it. Returns their ids, or `None` on the first
    /// that is damaged, keeping the pack found damaged; fails, keeping
    /// nothing, when a read fails for a passing reason. Found from the
    /// smaller side: each of the Version's chunks by its id when the pack
    /// holds more, else each of the pack's rows against the Version's ids,
    /// so a large Version checked in each of its many packs costs no more
    /// than the rows of those packs.
    fn check_chunks(
        &self,
        n: u32,
        checking: &Checking,
        mut read: impl FnMut(u64, &mut [u8]) -> std::io::Result<bool>,
    ) -> Result<Option<Vec<[u8; 32]>>> {
        let table = match self.is_transit(n)? {
            true => "transit",
            false => "chunks",
        };
        let more: bool = self.index.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE pack = ?1 LIMIT 1 OFFSET ?2)"),
            params![n, checking.ids.len() as i64],
            |r| r.get(0),
        )?;
        let mut rows: Vec<([u8; 32], i64, i64)> = Vec::new();
        if more {
            let mut stmt = self.index.prepare_cached(&format!(
                "SELECT offset, len FROM {table} WHERE id = ?2 AND pack = ?1"
            ))?;
            for id in &checking.ids {
                if let Some((offset, size)) = stmt
                    .query_row(params![n, id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?
                {
                    rows.push((*id, offset, size));
                }
            }
        } else {
            let mut stmt = self.index.prepare_cached(&format!(
                "SELECT id, offset, len FROM {table} WHERE pack = ?1"
            ))?;
            for row in stmt.query_map([n], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
                let row: ([u8; 32], i64, i64) = row?;
                if checking.ids.contains(&row.0) {
                    rows.push(row);
                }
            }
        }
        let mut checked = Vec::new();
        for (id, offset, size) in rows {
            let mut whole = false;
            if let (true, Ok(at)) = ((0..=MAX_STORED).contains(&size), u64::try_from(offset)) {
                let mut blob = vec![0; size as usize];
                match read(at, &mut blob) {
                    Ok(read) => whole = read && opens(&checking.keys, &blob, &id, 0, size),
                    Err(e) if is_damage(&e) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            if !whole {
                self.found_damaged(n);
                return Ok(None);
            }
            checked.push(id);
        }
        Ok(Some(checked))
    }

    fn kept_hash(&self, n: u32) -> Result<Option<[u8; 32]>> {
        Ok(self
            .index
            .query_row("SELECT hash FROM hashes WHERE pack = ?1", [n], |r| r.get(0))
            .optional()?)
    }

    /// The length of pack `n` in bytes, as `pack` gives it out, found in
    /// the index without reading the pack. Refused for the pack being
    /// filled, which is not given out and still grows.
    pub fn pack_len(&self, n: u32) -> Result<u64> {
        if self.filling() == Some(n) {
            return Err(Error(format!(
                "pack {n} is still being filled; close it first"
            )));
        }
        let end: Option<i64> = self.index.query_row(
            "SELECT MAX(offset + len) FROM
                 (SELECT offset, len FROM chunks WHERE pack = ?1
                  UNION ALL SELECT offset, len FROM transit WHERE pack = ?1
                  UNION ALL SELECT offset, len FROM gone WHERE pack = ?1)",
            [n],
            |r| r.get(0),
        )?;
        let end = end.ok_or_else(|| Error(format!("the Vault has no pack {n}")))?;
        if !(0..=PACK_LIMIT_I64).contains(&end) {
            return Err(corrupt("an index entry points outside its pack"));
        }
        Ok(end as u64)
    }

    /// The name pack `n` is kept under in every Store (see [`Pack::name`]),
    /// to check a Store still holds it without reading it.
    pub fn pack_name(&self, n: u32) -> String {
        pack_name(&self.id, n)
    }

    /// Where every chunk of this Vault's closed packs is: the map a Device
    /// with none of this Vault needs to read its packs from a Store. A pack
    /// still being filled is left out, as no Store holds it yet.
    ///
    /// A map only grows at its end: a closed pack takes no more, a pack
    /// `forget` deleted keeps its entries, and packs are listed in the
    /// order they closed, transit and rewritten packs among them, so a map
    /// taken later starts with every one taken before it
    /// ([`PackMap::after`]), even when a transit pack closed while an own
    /// pack with a lower number was being filled.
    pub fn map(&self) -> Result<PackMap> {
        let mut stmt = self.index.prepare(
            "SELECT id, pack, offset, len FROM (
                 SELECT c.id, c.pack, c.offset, c.len, m.seq
                     FROM chunks c JOIN mapped m ON m.pack = c.pack
                 UNION ALL
                 SELECT t.id, t.pack, t.offset, t.len, m.seq
                     FROM transit t JOIN mapped m ON m.pack = t.pack
                 UNION ALL
                 SELECT g.id, g.pack, g.offset, g.len, m.seq
                     FROM gone g JOIN mapped m ON m.pack = g.pack
             ) ORDER BY seq, offset",
        )?;
        let chunks = stmt
            .query_map([], |r| {
                Ok(Mapped {
                    id: r.get(0)?,
                    pack: r.get(1)?,
                    offset: r.get(2)?,
                    len: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(PackMap {
            vault: self.id,
            chunks,
        })
    }

    /// Cuts `content` into chunks and appends the new ones to packs, without
    /// touching the index. Returns the chunk ids, the length, the new tail
    /// and where each new chunk went, and whether a chunk held in a pack
    /// found damaged was stored afresh: one is never taken as stored, so a
    /// new Version never needs damaged bytes (#201).
    fn store(
        &self,
        keys: &FileKeys,
        content: impl Read,
    ) -> Result<(Vec<[u8; 32]>, u64, Packed, bool)> {
        let space = match self.tail {
            Some((_, end)) if !self.tail_closed => PACK_LIMIT_I64 - end,
            _ => PACK_LIMIT_I64,
        };
        let mut packer = Packer::new(self, self.tail);
        let mut seen = HashSet::new();
        // New chunks wait here until it is clear whether the whole Version
        // fits in the current pack; once it cannot, they go to fresh packs.
        let mut waiting: Vec<([u8; 32], Vec<u8>)> = Vec::new();
        let mut waiting_size = 0i64;
        let mut own_packs = false;
        let mut afresh = false;

        let (chunks, len) = cut(keys, content, |id, data| {
            if !seen.insert(id) {
                return Ok(());
            }
            let size = (data.len() + NONCE_LEN + TAG_LEN) as i64;
            match self.stored_size(&id)? {
                Some((stored, _)) if stored != size => {
                    return Err(corrupt("a stored chunk has the wrong length"));
                }
                Some((_, false)) => return Ok(()),
                Some((_, true)) => afresh = true,
                None => {}
            }
            let blob = seal(&keys.seal, data, &id)?;
            if own_packs {
                return packer.put(id, &blob, true);
            }
            waiting_size += size;
            waiting.push((id, blob));
            if waiting_size > space {
                own_packs = true;
                for (id, blob) in waiting.drain(..) {
                    packer.put(id, &blob, true)?;
                }
            }
            Ok(())
        })?;
        for (id, blob) in waiting {
            packer.put(id, &blob, false)?;
        }
        Ok((chunks, len, packer.finish()?, afresh))
    }

    /// Records new chunks in the index; their packs are already on disk.
    /// `put` is the Version written, by its chunks and tag: each of its
    /// chunks is put once more with that tag. `closes` is the last pack of
    /// a Version with packs of its own; `filling` the pack being filled
    /// after the write, if any.
    fn commit(
        &mut self,
        added: &[Placed],
        (chunks, tag): (&[[u8; 32]], &[u8; 32]),
        closes: Option<(u32, i64)>,
        filling: Option<u32>,
    ) -> Result<()> {
        let tx = self.index.transaction()?;
        for (id, n, offset, size) in added {
            // Stored afresh, held in a damaged pack: its place there stays
            // in the map, as a Store may hold that pack, but is never read.
            tx.execute(
                "INSERT OR IGNORE INTO gone (pack, id, offset, len)
                     SELECT pack, id, offset, len FROM chunks WHERE id = ?1",
                [id],
            )?;
            tx.execute("DELETE FROM chunks WHERE id = ?1", [id])?;
            tx.execute(
                "INSERT INTO chunks (id, pack, offset, len) VALUES (?1, ?2, ?3, ?4)",
                params![id, n, offset, size],
            )?;
        }
        for id in distinct(chunks) {
            put(&tx, &id, tag)?;
        }
        if let Some((n, _)) = closes {
            tx.execute("INSERT OR IGNORE INTO closed (pack) VALUES (?1)", [n])?;
        }
        // The packs this write closed: the pack being filled before it, and
        // the packs it started, but for the one being filled now.
        let mut closed: Vec<u32> = (self.tail.map(|(n, _)| n).into_iter())
            .chain(added.iter().map(|(_, n, _, _)| *n))
            .filter(|n| Some(*n) != filling)
            .collect();
        closed.sort_unstable();
        closed.dedup();
        mark_closed(&tx, &closed)?;
        tx.execute("DELETE FROM pending", [])?;
        tx.commit()?;
        Ok(())
    }

    fn file_keys(&self, key: &FileKey) -> Result<FileKeys> {
        file_keys(&self.wrap, key)
    }

    /// The stored length of the chunk `id`, if the Vault holds it, and
    /// whether its pack was found damaged.
    fn stored_size(&self, id: &[u8; 32]) -> Result<Option<(i64, bool)>> {
        Ok(self
            .index
            .query_row(
                "SELECT len, EXISTS (SELECT 1 FROM damaged WHERE damaged.pack = chunks.pack)
                     FROM chunks WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Cuts what an unfinished write left past the last indexed chunk: the
    /// tail pack's unindexed end, and any later pack. Called only while the
    /// index records that write as pending. Packs are only ever shortened;
    /// a tail pack shorter than the index says, or gone, is damaged, and
    /// left as it is.
    fn cut_to_tail(&self) -> Result<()> {
        let (last, end) = self.tail.unwrap_or((0, 0));
        if last > 0 {
            let path = self.pack_path(last);
            match OpenOptions::new().write(true).open(&path) {
                Ok(file) => {
                    if file.metadata()?.len() > end as u64 {
                        file.set_len(end as u64)?;
                        file.sync_all()?;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(corrupt(&format!(
                        "{} cannot be opened: {e}",
                        path.display()
                    )));
                }
            }
        }
        let rewritten = self.rewritten()?;
        for (n, path) in self.pack_files()? {
            if n > last && !rewritten.contains(&n) {
                std::fs::remove_file(&path)?;
            }
        }
        Ok(())
    }

    /// The packs `forget` wrote that the index records.
    fn rewritten(&self) -> Result<HashSet<u32>> {
        let mut stmt = self.index.prepare("SELECT pack FROM rewritten")?;
        let packs = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<HashSet<u32>>>()?;
        Ok(packs)
    }

    /// Checks the packs hold nothing the index does not know about, and
    /// tells whether the tail pack is damaged: shorter than the index says,
    /// or gone.
    fn check_packs(&self) -> Result<bool> {
        let (last, end) = self.tail.unwrap_or((0, 0));
        let mut damaged = last > 0;
        let rewritten = self.rewritten()?;
        for (n, path) in self.pack_files()? {
            if rewritten.contains(&n) {
                // Synced whole before the index recorded it.
                continue;
            }
            let len = path.metadata()?.len();
            if n > last || (n == last && len > end as u64) {
                return Err(Error(format!(
                    "the Vault index is missing or stale: it does not know all of {}",
                    path.display()
                )));
            }
            if n == last && len == end as u64 {
                damaged = false;
            }
        }
        Ok(damaged)
    }

    fn pack_files(&self) -> Result<Vec<(u32, PathBuf)>> {
        let mut packs = Vec::new();
        for entry in std::fs::read_dir(&self.packs)? {
            let path = entry?.path();
            let n = path
                .file_name()
                .and_then(|name| name.to_str()?.strip_suffix(".pack")?.parse::<u32>().ok());
            if let Some(n) = n {
                packs.push((n, path));
            }
        }
        Ok(packs)
    }

    fn pack_path(&self, n: u32) -> PathBuf {
        self.packs.join(format!("{n:08}.pack"))
    }
}

/// Transit packs being written, from [`Vault::transit`]: every chunk of
/// each Version written goes in, whatever the Vault holds already, so a
/// transit pack depends on nothing else, and the Versions share packs of up
/// to [`PACK_LIMIT`]. Nothing is mapped until [`Vault::commit_transit`];
/// dropped before that, its packs are deleted.
pub struct Transit {
    wrap: XChaCha20Poly1305,
    dir: PathBuf,
    /// The pack being filled, and where its data ends.
    file: Option<(u32, File, i64)>,
    made: Vec<u32>,
    added: Vec<Placed>,
    placed: HashMap<[u8; 32], u32>,
    committed: bool,
}

impl Transit {
    /// The numbers of the transit packs written so far.
    pub fn made(&self) -> &[u32] {
        &self.made
    }

    /// Writes `content` as a Version of the File whose key is `key`, and
    /// returns it with the transit packs that hold it. `number` gives a new
    /// pack its number ([`Vault::new_pack_number`]).
    pub fn write(
        &mut self,
        key: &FileKey,
        content: impl Read,
        number: impl FnMut() -> Result<u32>,
    ) -> Result<(Version, Vec<u32>)> {
        let (added, placed) = (self.added.len(), self.placed.clone());
        let written = self.write_chunks(key, content, number);
        if written.is_err() {
            // What this Version left in its packs is never mapped.
            self.added.truncate(added);
            self.placed = placed;
        }
        written
    }

    fn write_chunks(
        &mut self,
        key: &FileKey,
        content: impl Read,
        mut number: impl FnMut() -> Result<u32>,
    ) -> Result<(Version, Vec<u32>)> {
        let keys = file_keys(&self.wrap, key)?;
        let (mut chunks, mut len, mut packs) = (Vec::new(), 0u64, Vec::new());
        let cuts = StreamCDC::with_level_and_seed(
            content,
            MIN_CHUNK,
            AVG_CHUNK,
            MAX_CHUNK,
            Normalization::Level1,
            keys.cut,
        );
        for chunk in cuts {
            let data = chunk
                .map_err(|e| Error(format!("cannot read the content: {e}")))?
                .data;
            len += data.len() as u64;
            let id = *blake3::keyed_hash(&keys.id, &data).as_bytes();
            chunks.push(id);
            if let Some(&n) = self.placed.get(&id) {
                if !packs.contains(&n) {
                    packs.push(n);
                }
                continue;
            }
            let blob = seal(&keys.seal, &data, &id)?;
            let size = blob.len() as i64;
            let full = (self.file.as_ref()).is_none_or(|(_, _, end)| end + size > PACK_LIMIT_I64);
            if full {
                if let Some((_, full, _)) = self.file.take() {
                    full.sync_all()?;
                }
                let n = number()?;
                self.made.push(n);
                let opened = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(self.dir.join(format!("{n:08}.pack")))?;
                self.file = Some((n, opened, 0));
            }
            let (n, out, end) = self.file.as_mut().expect("opened above");
            out.write_all_at(&blob, *end as u64)?;
            self.added.push((id, *n, *end, size));
            self.placed.insert(id, *n);
            if !packs.contains(n) {
                packs.push(*n);
            }
            *end += size;
        }
        let tag = *list_tag(&keys.list, &chunks, len).as_bytes();
        let version = Version {
            key: key.clone(),
            chunks,
            len,
            tag,
        };
        Ok((version, packs))
    }
}

impl Drop for Transit {
    fn drop(&mut self) {
        if !self.committed {
            for n in &self.made {
                let _ = std::fs::remove_file(self.dir.join(format!("{n:08}.pack")));
            }
        }
    }
}

/// Where a Version's new chunks went, and the tail after them.
struct Packed {
    tail: Tail,
    /// Whether the Version has packs of its own.
    own: bool,
    added: Vec<Placed>,
}

/// Appends one Version's new chunks to packs.
struct Packer<'a> {
    vault: &'a Vault,
    tail: Tail,
    /// The first pack this Version started, when it has packs of its own.
    own_from: Option<u32>,
    file: Option<(u32, File)>,
    added: Vec<Placed>,
    /// Whether the index records this write as pending yet.
    marked: bool,
}

impl<'a> Packer<'a> {
    fn new(vault: &'a Vault, tail: Tail) -> Packer<'a> {
        Packer {
            vault,
            tail,
            own_from: None,
            file: None,
            added: Vec::new(),
            marked: false,
        }
    }

    /// Appends `blob` to the current pack, or, with `own`, to a pack this
    /// Version started, starting a fresh one when it does not fit or when
    /// the current pack ends another Version that has packs of its own.
    fn put(&mut self, id: [u8; 32], blob: &[u8], own: bool) -> Result<()> {
        if !self.marked {
            // Before any pack changes, so a crash from here on is cut away
            // on the next open, and nothing else ever is.
            let (n, end) = self.vault.tail.unwrap_or((0, 0));
            self.vault.index.execute(
                "INSERT OR REPLACE INTO pending (one, tail_pack, tail_end) VALUES (1, ?1, ?2)",
                params![n, end],
            )?;
            self.marked = true;
        }
        let size = blob.len() as i64;
        let fits = |end: i64| end.checked_add(size).is_some_and(|e| e <= PACK_LIMIT_I64);
        let ours = |n: u32| self.own_from.is_some_and(|from| n >= from);
        let closed =
            |n: u32| self.vault.tail_closed && self.vault.tail.is_some_and(|(last, _)| last == n);
        // After every pack number taken, transit packs' too.
        let next = |n: u32| {
            n.max(self.vault.last)
                .checked_add(1)
                .filter(|n| *n < u32::MAX)
                .ok_or_else(|| Error("the Vault has no pack numbers left".into()))
        };
        let (n, end) = match self.tail {
            Some((n, end)) if (!own || ours(n)) && !closed(n) && fits(end) => (n, end),
            Some((n, _)) => (next(n)?, 0),
            None => (next(0)?, 0),
        };
        if own {
            self.own_from.get_or_insert(n);
        }
        if self.file.as_ref().is_none_or(|(open, _)| *open != n) {
            if let Some((_, full)) = self.file.take() {
                full.sync_all()?;
            }
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(end == 0)
                .open(self.vault.pack_path(n))?;
            if end == 0 {
                File::open(&self.vault.packs)?.sync_all()?;
            }
            self.file = Some((n, file));
        }
        let (_, file) = self.file.as_ref().expect("opened above");
        file.write_all_at(blob, end as u64)?;
        self.tail = Some((n, end + size));
        self.added.push((id, n, end, size));
        Ok(())
    }

    /// Flushes the packs to disk, before the index may point into them.
    fn finish(self) -> Result<Packed> {
        if let Some((_, last)) = self.file {
            last.sync_all()?;
        }
        Ok(Packed {
            tail: self.tail,
            own: self.own_from.is_some(),
            added: self.added,
        })
    }
}

/// Makes the tables that count each chunk's puts, the Versions counted
/// and those let go of each chunk (ADR 0025), once, in one transaction.
/// Every chunk held then is pinned, never forgotten: one from before
/// #163 may have been put by any number of writes, and one #163 listed as
/// put once may have been put by a Version since forgotten and stored
/// again by another, which nothing can tell apart.
///
/// An Agent from before this one, run on the Vault meanwhile, writes
/// without counting. One from #163 also makes its list again, holding
/// every chunk held when it started: every chunk on it is pinned. One
/// from before #163 makes no list. So at every opening, every chunk with
/// no put counted, which only another Agent's write, or a write later
/// discarded, leaves, is pinned too; and `freeable` never takes a chunk
/// with no put counted. A chunk such an Agent's write found held already
/// gets no put that can be told, as under #163: running an Agent from
/// before #163 on the Vault is not safe.
///
/// Pinned chunks go on the Catalog's word once it is shown whole (ADR
/// 0027), but not once another Agent may have stored chunks here since:
/// its Versions were never shown, and a later rollback could take them
/// from the Catalog. So a chunk found with no put, that no write discarded
/// here left, or a list from #163, makes that word no longer count.
fn count_puts(index: &mut Connection) -> Result<()> {
    let has = |index: &Connection, table: &str| -> Result<bool> {
        Ok(index.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |r| r.get(0),
        )?)
    };
    let (counted, listed) = (has(index, "puts")?, has(index, "held_twice")?);
    if counted && !listed {
        let tx = index.transaction()?;
        tx.execute_batch(
            "UPDATE shown_whole SET counts = 0 WHERE EXISTS (
                 SELECT 1 FROM chunks
                 WHERE NOT EXISTS (SELECT 1 FROM puts WHERE puts.id = chunks.id)
                   AND NOT EXISTS (SELECT 1 FROM pinned WHERE pinned.id = chunks.id)
                   AND NOT EXISTS (SELECT 1 FROM discarded WHERE discarded.id = chunks.id));
             INSERT OR IGNORE INTO pinned (id) SELECT id FROM chunks
                 WHERE NOT EXISTS (SELECT 1 FROM puts WHERE puts.id = chunks.id);
             DELETE FROM discarded;",
        )?;
        tx.commit()?;
        return Ok(());
    }
    let tx = index.transaction()?;
    if counted {
        tx.execute_batch(
            "UPDATE shown_whole SET counts = 0;
             INSERT OR IGNORE INTO pinned (id) SELECT id FROM held_twice;
             INSERT OR IGNORE INTO pinned (id) SELECT id FROM chunks
                 WHERE NOT EXISTS (SELECT 1 FROM puts WHERE puts.id = chunks.id);
             DELETE FROM puts WHERE id NOT IN (SELECT id FROM chunks);
             DELETE FROM let_go WHERE id NOT IN (SELECT id FROM chunks);
             DROP TABLE held_twice;",
        )?;
        tx.commit()?;
        return Ok(());
    }
    tx.execute_batch(
        "-- Chunks whose puts cannot be told: never forgotten.
         CREATE TABLE pinned (id BLOB PRIMARY KEY) WITHOUT ROWID;
         INSERT INTO pinned (id) SELECT id FROM chunks;
         -- How many times a write or `hold` of a Version tagged `tag` put
         -- each chunk held.
         CREATE TABLE puts (
             id  BLOB NOT NULL,
             tag BLOB NOT NULL,
             n   INTEGER NOT NULL,
             PRIMARY KEY (id, tag)
         ) WITHOUT ROWID;
         -- Versions, by the caller's id, that put every chunk of theirs
         -- and answer for none of those puts yet.
         CREATE TABLE counted (
             version BLOB PRIMARY KEY,
             tag     BLOB NOT NULL
         ) WITHOUT ROWID;
         -- The Versions let go that answer for one put each of a chunk
         -- held: rows go with the chunk.
         CREATE TABLE let_go (
             id      BLOB NOT NULL,
             version BLOB NOT NULL,
             tag     BLOB NOT NULL,
             PRIMARY KEY (id, version)
         ) WITHOUT ROWID;
         DROP TABLE IF EXISTS held_twice;",
    )?;
    tx.commit()?;
    Ok(())
}

/// Gives a `shown_whole` record from before it kept times the columns it
/// lacks, and has it count no more, all in one transaction: a crash
/// between the two would leave it counting with no time.
fn dated_shown_whole(index: &mut Connection) -> Result<()> {
    let tx = index.transaction()?;
    let mut added = false;
    for (column, kind) in [
        ("since_ms", "INTEGER NOT NULL DEFAULT 0"),
        ("waited_ms", "INTEGER NOT NULL DEFAULT 0"),
        ("seen_ms", "INTEGER NOT NULL DEFAULT 0"),
        ("boot_id", "TEXT NOT NULL DEFAULT ''"),
        ("boot_ms", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let has: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('shown_whole') WHERE name = ?1)",
            [column],
            |r| r.get(0),
        )?;
        if !has {
            tx.execute_batch(&format!(
                "ALTER TABLE shown_whole ADD COLUMN {column} {kind};"
            ))?;
            added = true;
        }
    }
    if added {
        tx.execute("UPDATE shown_whole SET counts = 0", [])?;
    }
    tx.commit()?;
    Ok(())
}

/// Finishes what a `forget` a crash cut short left: deletes the packs it
/// was writing and had not recorded, and the packs it recorded deleted.
fn finish_forgetting(index: &Connection, packs: &Path) -> Result<()> {
    let numbers = |sql: &str| -> Result<Vec<u32>> {
        let mut stmt = index.prepare(sql)?;
        let found = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<u32>>>()?;
        Ok(found)
    };
    let left = [
        numbers("SELECT pack FROM rewriting")?,
        numbers("SELECT DISTINCT pack FROM gone WHERE pack NOT IN (SELECT pack FROM chunks)")?,
    ]
    .concat();
    let mut deleted = false;
    for n in left {
        match std::fs::remove_file(packs.join(format!("{n:08}.pack"))) {
            Ok(()) => deleted = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    if deleted {
        File::open(packs)?.sync_all()?;
    }
    index.execute("DELETE FROM rewriting", [])?;
    Ok(())
}

/// The pack new chunks are appended to and where its data ends, and
/// whether it is closed: the own pack with the highest number, but for
/// the packs `forget` wrote, which are never filled. Its data ends past
/// any chunk of it stored afresh elsewhere since it was found damaged too:
/// its file still holds those bytes.
fn find_tail(index: &Connection) -> Result<(Tail, bool)> {
    let tail: Option<(i64, i64)> = index
        .query_row(
            "SELECT pack, MAX(MAX(offset + len),
                              (SELECT COALESCE(MAX(gone.offset + gone.len), 0)
                                   FROM gone WHERE gone.pack = chunks.pack))
             FROM chunks
             WHERE pack = (SELECT MAX(pack) FROM chunks
                           WHERE pack NOT IN (SELECT pack FROM rewritten))
             GROUP BY pack",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let tail = match tail {
        None => None,
        Some((n, end))
            if (1..u32::MAX as i64).contains(&n) && (0..=PACK_LIMIT_I64).contains(&end) =>
        {
            Some((n as u32, end))
        }
        Some(_) => return Err(corrupt("the index points outside any pack")),
    };
    // A pack is closed once mapped, and one closed while it was the tail
    // is kept so even in a Vault from before the map kept its order.
    let closed = match tail {
        Some((n, _)) => index.query_row(
            "SELECT EXISTS (SELECT 1 FROM closed WHERE pack = ?1)
                 OR EXISTS (SELECT 1 FROM mapped WHERE pack = ?1)",
            [n],
            |r| r.get(0),
        )?,
        None => false,
    };
    Ok((tail, closed))
}

/// The ids of `chunks`, each once.
/// Cuts `content` into chunks under `keys`, giving each to `each` with
/// its id. Returns the ids in order, and the length.
fn cut(
    keys: &FileKeys,
    content: impl Read,
    mut each: impl FnMut([u8; 32], &[u8]) -> Result<()>,
) -> Result<(Vec<[u8; 32]>, u64)> {
    let mut chunks = Vec::new();
    let mut len = 0u64;
    let cuts = StreamCDC::with_level_and_seed(
        content,
        MIN_CHUNK,
        AVG_CHUNK,
        MAX_CHUNK,
        Normalization::Level1,
        keys.cut,
    );
    for chunk in cuts {
        let data = chunk
            .map_err(|e| Error(format!("cannot read the content: {e}")))?
            .data;
        len += data.len() as u64;
        let id = *blake3::keyed_hash(&keys.id, &data).as_bytes();
        chunks.push(id);
        each(id, &data)?;
    }
    Ok((chunks, len))
}

/// Whether the Vault holds chunk `id`.
fn held(index: &Connection, id: &[u8; 32]) -> Result<bool> {
    Ok(index.query_row(
        "SELECT EXISTS (SELECT 1 FROM chunks WHERE id = ?1)",
        [id],
        |r| r.get(0),
    )?)
}

/// Counts Version `id`, tagged `tag`: it has put every chunk of it, and
/// answers for none of those puts yet. Refused when `id` was counted with
/// other contents.
fn count(index: &Connection, id: &[u8; 16], tag: &[u8; 32]) -> Result<()> {
    index.execute(
        "INSERT OR IGNORE INTO counted (version, tag) VALUES (?1, ?2)",
        params![id, tag],
    )?;
    let same: bool = index.query_row(
        "SELECT tag = ?2 FROM counted WHERE version = ?1",
        params![id, tag],
        |r| r.get(0),
    )?;
    if !same {
        return Err(Error("this Version was counted with other contents".into()));
    }
    Ok(())
}

/// Takes one from `tag`'s count in `counts`.
fn take_one(counts: &mut HashMap<[u8; 32], usize>, tag: &[u8; 32]) {
    if let Some(n) = counts.get_mut(tag) {
        *n -= 1;
        if *n == 0 {
            counts.remove(tag);
        }
    }
}

/// Counts one more put of chunk `id` by a Version tagged `tag`.
fn put(index: &Connection, id: &[u8; 32], tag: &[u8; 32]) -> Result<()> {
    index.execute(
        "INSERT INTO puts (id, tag, n) VALUES (?1, ?2, 1)
             ON CONFLICT (id, tag) DO UPDATE SET n = n + 1",
        params![id, tag],
    )?;
    Ok(())
}

fn distinct(chunks: &[[u8; 32]]) -> HashSet<[u8; 32]> {
    chunks.iter().copied().collect()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Marks `packs`, in this order, closed after every pack closed before.
fn mark_closed(index: &Connection, packs: &[u32]) -> Result<()> {
    for n in packs {
        index.execute("INSERT OR IGNORE INTO mapped (pack) VALUES (?1)", [n])?;
    }
    Ok(())
}

/// `Vault::checked_keys`, given the key that wraps the File keys.
fn checked_keys(wrap: &XChaCha20Poly1305, version: &Version) -> Result<FileKeys> {
    let keys = file_keys(wrap, &version.key)?;
    if list_tag(&keys.list, &version.chunks, version.len) != blake3::Hash::from(version.tag) {
        return Err(Error("this Version has been altered".into()));
    }
    Ok(keys)
}

/// The subkeys of the File key wrapped in `key`.
fn file_keys(wrap: &XChaCha20Poly1305, key: &FileKey) -> Result<FileKeys> {
    let file_key: [u8; 32] = unseal(wrap, &key.0, WRAP_CONTEXT.as_bytes())
        .and_then(|k| k.try_into().ok())
        .ok_or_else(|| Error("this File's key does not open with the Library key".into()))?;
    let cut = blake3::derive_key(CUT_CONTEXT, &file_key);
    Ok(FileKeys {
        id: blake3::derive_key(ID_CONTEXT, &file_key),
        seal: XChaCha20Poly1305::new(&Key::from(blake3::derive_key(SEAL_CONTEXT, &file_key))),
        list: blake3::derive_key(LIST_CONTEXT, &file_key),
        cut: u64::from_le_bytes(cut[..8].try_into().expect("8 bytes")),
    })
}

/// The name pack `n` of the Vault `vault` is kept under.
fn pack_name(vault: &[u8; 16], n: u32) -> String {
    let id: String = vault.iter().map(|b| format!("{b:02x}")).collect();
    format!("{id}-{n:08}")
}

/// A keyed hash over a Version's length and chunk ids, in order.
fn list_tag(key: &[u8; 32], chunks: &[[u8; 32]], len: u64) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new_keyed(key);
    hasher.update(&len.to_le_bytes());
    for id in chunks {
        hasher.update(id);
    }
    hasher.finalize()
}

/// Encrypts `msg` under a fresh random nonce: nonce, then ciphertext.
fn seal(cipher: &XChaCha20Poly1305, msg: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    random(&mut nonce)?;
    let sealed = cipher
        .encrypt(&XNonce::from(nonce), Payload { msg, aad })
        .map_err(|_| Error("encryption failed".into()))?;
    Ok([&nonce[..], &sealed].concat())
}

/// Whether the chunk `id`, `size` bytes at `offset` of `bytes`, decrypts
/// with `keys` and matches its id.
fn opens(keys: &FileKeys, bytes: &[u8], id: &[u8; 32], offset: i64, size: i64) -> bool {
    (usize::try_from(offset).ok())
        .filter(|_| (0..=MAX_STORED).contains(&size))
        .and_then(|at| bytes.get(at..at.checked_add(size as usize)?))
        .and_then(|blob| unseal(&keys.seal, blob, id))
        .is_some_and(|data| blake3::keyed_hash(&keys.id, &data) == *id)
}

fn unseal(cipher: &XChaCha20Poly1305, blob: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
    let (nonce, msg) = blob.split_at_checked(NONCE_LEN)?;
    let nonce: [u8; NONCE_LEN] = nonce.try_into().ok()?;
    cipher
        .decrypt(&XNonce::from(nonce), Payload { msg, aad })
        .ok()
}

/// The `EIO` of Linux and macOS: a read the disk could not make, as on a
/// bad sector.
const EIO: i32 = 5;

/// Whether reading a pack failed as damage makes it fail: cut short, gone,
/// or on a bad sector. Any other failure, such as too many files open, no
/// memory, an interrupted call or a permission refused, is passing: the
/// pack is not taken as damaged for it.
fn is_damage(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::NotFound
    ) || e.raw_os_error() == Some(EIO)
}

fn does_not_decrypt(n: u32) -> Error {
    Error(format!(
        "pack {n} holds a chunk of this Version that does not decrypt"
    ))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| Error(format!("no randomness: {e}")))
}

#[cfg(test)]
mod tests {
    //! `forget` against the way it chose what to drop before #160, with
    //! every Version kept given at once and every pack looked at: both
    //! must leave the same packs, byte for byte.

    use super::*;

    const LIBRARY_KEY: [u8; 32] = [9; 32];

    impl Vault {
        /// `forget` as it was: every chunk of every Version of `keep` and
        /// `busy` needed, and every pack read.
        fn forget_as_before(
            &mut self,
            let_go: &[Version],
            keep: &[Version],
            busy: &[Version],
        ) -> Result<Forgot> {
            let mut needed: HashSet<[u8; 32]> = HashSet::new();
            for version in keep.iter().chain(busy) {
                self.checked_keys(version)?;
                needed.extend(version.chunks.iter().copied());
            }
            let mut dropped: HashSet<[u8; 32]> = HashSet::new();
            for version in let_go {
                self.checked_keys(version)?;
                dropped.extend(version.chunks.iter().copied());
            }
            let busy: HashSet<[u8; 32]> = (busy.iter())
                .flat_map(|v| v.chunks.iter().copied())
                .collect();
            self.record_let_go(&let_go.iter().map(|v| (id_of(v), v.clone())).collect())?;
            let mut by_pack: BTreeMap<u32, Vec<Placed>> = BTreeMap::new();
            {
                let mut stmt = self
                    .index
                    .prepare("SELECT id, pack, offset, len FROM chunks ORDER BY pack, offset")?;
                let rows =
                    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                for row in rows {
                    let row: Placed = row?;
                    by_pack.entry(row.1).or_default().push(row);
                }
            }
            let keys: HashMap<[u8; 32], FileKey> = (keep.iter().chain(let_go))
                .flat_map(|v| v.chunks.iter().map(|id| (*id, v.key.clone())))
                .collect();
            self.drop_unused(&dropped, &needed, &busy, by_pack, false, &keys)
        }
    }

    /// The id the Catalog records `version` under: one for each contents,
    /// as every Version written here has contents of its own.
    fn id_of(version: &Version) -> [u8; 16] {
        version.tag[..16].try_into().unwrap()
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        fn bytes(&mut self, len: usize) -> Vec<u8> {
            let mut out: Vec<u8> = (0..len.div_ceil(8))
                .flat_map(|_| self.next().to_le_bytes())
                .collect();
            out.truncate(len);
            out
        }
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

    fn packs_on_disk(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        (std::fs::read_dir(dir.join("packs")).unwrap())
            .map(|e| e.unwrap().path())
            .map(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read(p).unwrap())
            })
            .collect()
    }

    /// A Vault of Files whose Versions share chunks, some Files under
    /// another's key, as one added beside it (ADR 0011): every Version,
    /// and its contents.
    fn library(dir: &Path, rng: &mut Rng) -> Vec<(Version, Vec<u8>)> {
        let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
        let mut versions = Vec::new();
        // Each File's key and first contents.
        let mut files: Vec<(FileKey, Vec<u8>)> = Vec::new();
        for _ in 0..3 {
            let file = match files.is_empty() || rng.below(3) > 0 {
                true => {
                    let len = 1_500_000 + rng.below(1_000_000) as usize;
                    (vault.new_file_key().unwrap(), rng.bytes(len))
                }
                false => files[rng.below(files.len() as u64) as usize].clone(),
            };
            files.push(file.clone());
            let (key, first) = file;
            for _ in 0..2 + rng.below(2) {
                // The first contents, then some of their own.
                let len = 300_000 + rng.below(200_000) as usize;
                let content = [first.clone(), rng.bytes(len)].concat();
                let version = vault.write(&key, content.as_slice()).unwrap();
                vault.recorded(id_of(&version), &version).unwrap();
                vault.settle(&version);
                versions.push((version, content.clone()));
                if rng.below(2) == 0 {
                    vault.close().unwrap();
                }
            }
        }
        versions
    }

    #[test]
    fn forget_leaves_the_same_packs_as_reading_every_version_kept_did() {
        let mut freed = 0;
        for seed in 1..=4u64 {
            let root = tempfile::tempdir().unwrap();
            let (a, b) = (root.path().join("a"), root.path().join("b"));
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let versions = library(&a, &mut rng);
            copy_dir(&a, &b);
            let (mut let_go, mut keep, mut busy) = (Vec::new(), Vec::new(), Vec::new());
            for (v, _) in &versions {
                match rng.below(10) {
                    0..5 => let_go.push(v.clone()),
                    5..8 => busy.push(v.clone()),
                    _ => keep.push(v.clone()),
                }
            }
            // A write not settled yet, and a read in progress, of Versions
            // let go, alike in both.
            let unsettled = let_go.first().cloned().filter(|_| seed % 2 == 0);
            let read = let_go.last().cloned().filter(|_| seed % 3 == 0);
            let mut forgot = Vec::new();
            for (dir, as_before) in [(&a, true), (&b, false)] {
                let mut vault = Vault::open(dir, &LIBRARY_KEY).unwrap();
                if let Some((v, content)) =
                    (versions.iter()).find(|(v, _)| Some(v) == unsettled.as_ref())
                {
                    vault.write(v.key(), content.as_slice()).unwrap();
                }
                let reading = read.as_ref().map(|v| vault.chunks(v).unwrap());
                forgot.push(match as_before {
                    true => vault.forget_as_before(&let_go, &keep, &busy).unwrap(),
                    false => {
                        let ids: Vec<_> = let_go.iter().map(|v| (id_of(v), v.clone())).collect();
                        let mut plan = vault.forgetting(&ids, false).unwrap();
                        // In another order, some twice.
                        for v in keep.iter().rev().chain(keep.iter().step_by(2)) {
                            plan.keep(v).unwrap();
                        }
                        vault.forget(plan, &busy).unwrap()
                    }
                });
                drop(reading);
                for (v, content) in &versions {
                    if !let_go.contains(v) {
                        let mut out = Vec::new();
                        vault.read(v, &mut out).unwrap();
                        assert_eq!(&out, content, "seed {seed}: a Version kept lost chunks");
                    }
                }
            }
            assert_eq!(forgot[0], forgot[1], "seed {seed}");
            freed += forgot[0].freed;
            assert_eq!(packs_on_disk(&a), packs_on_disk(&b), "seed {seed}");
        }
        assert!(freed > 0, "nothing was ever given back");
    }
}

#[cfg(test)]
mod mapped_tests {
    //! `all_mapped_into` against `mapped_into`, Version by Version.

    use super::*;

    fn version(chunks: &[u8]) -> Version {
        Version {
            key: FileKey(vec![1]),
            chunks: chunks.iter().map(|&c| [c; 32]).collect(),
            len: 0,
            tag: [0; 32],
        }
    }

    fn map(vault: u8, placed: &[(u8, u32)]) -> PackMap {
        PackMap {
            vault: [vault; 16],
            chunks: (placed.iter())
                .map(|&(c, pack)| Mapped {
                    id: [c; 32],
                    pack,
                    offset: 0,
                    len: 1,
                })
                .collect(),
        }
    }

    /// Whether every chunk of `version` is in a pack that `maps` place it in
    /// and `held` gives long enough, told for one Version alone.
    fn mapped_into(
        version: &Version,
        maps: &[PackMap],
        held: impl Fn(&str) -> Option<u64>,
    ) -> bool {
        let mut found: HashSet<&[u8; 32]> = HashSet::new();
        let wanted: HashSet<&[u8; 32]> = version.chunks.iter().collect();
        for map in maps {
            for c in map.chunks.iter().filter(|c| wanted.contains(&c.id)) {
                let end = u64::from(c.offset + c.len);
                if held(&pack_name(&map.vault, c.pack)).is_some_and(|len| end <= len) {
                    found.insert(&c.id);
                }
            }
        }
        found.len() == wanted.len()
    }

    #[test]
    fn a_vault_is_unmapped_while_a_pack_of_its_own_is_in_no_map() {
        let maps = [map(1, &[(1, 1), (2, 2)]), map(2, &[(3, 1)])];
        let packs = [
            pack_name(&[1; 16], 1),
            pack_name(&[2; 16], 1),
            "catalog-00000000000000000000000000000000-00000001-000-001-001".into(),
            "marker".into(),
        ];
        let unmapped = |more: Option<String>| {
            vaults_unmapped(packs.iter().chain(&more).map(String::as_str), &maps)
        };
        assert_eq!(unmapped(None), HashSet::new());
        let third = pack_name(&[1; 16], 3);
        assert_eq!(unmapped(Some(third)), HashSet::from(["01".repeat(16)]));
        let other = pack_name(&[3; 16], 1);
        assert_eq!(unmapped(Some(other)), HashSet::from(["03".repeat(16)]));
    }

    #[test]
    fn all_mapped_into_answers_as_mapped_into_does_for_each_version() {
        let maps = [map(1, &[(1, 1), (2, 2), (3, 3)]), map(2, &[(3, 1), (4, 2)])];
        // Pack 3 of the first Vault is not there; the second Vault's
        // pack 1 holds chunk 3 all the same. Chunk 5 is in no map.
        let held = [
            pack_name(&[1; 16], 1),
            pack_name(&[1; 16], 2),
            pack_name(&[2; 16], 1),
        ];
        let there = |name: &str| held.iter().any(|h| h == name).then_some(1);
        let versions = [
            version(&[1, 2]),
            version(&[1, 3]),
            version(&[4]),
            version(&[2, 5]),
            version(&[]),
        ];
        let all: Vec<&Version> = versions.iter().collect();
        let each: Vec<bool> = (versions.iter())
            .map(|v| mapped_into(v, &maps, there))
            .collect();
        assert_eq!(each, vec![true, true, false, false, true]);
        assert_eq!(all_mapped_into(&all, &maps, there), each);
    }
}
