//! A Store in a folder of the user's Proton Drive, reached through the
//! official Proton Drive CLI (`proton-drive`), run as a separate program
//! with `--json` and never compiled in. The CLI holds the session, signed
//! in through the browser with `proton-drive auth login`, in the system
//! keychain; FriDrive never sees the password.
//!
//! Each pack is a file `<name>.pack` in the folder, uploaded whole (the
//! CLI documents whole-file transfers only, ADR 0005) from a temporary
//! file and downloaded into one. Proton keeps a file out of the folder
//! until its upload is finished, so `get` never finds half a pack. The
//! folder holds a marker file, `fridrive-store`, with the Store's id, as a
//! local-disk Store's does; `list` fails while the folder or its marker is
//! missing, so an emptied or other folder is never taken for a Store that
//! lost its packs.
//!
//! Every call starts the CLI, which takes seconds, so a Proton Store is
//! slow by nature: each call is one CLI run, and `put` costs one upload
//! and one look at the file it left. `put_all` sends several
//! packs in one upload, which the CLI carries out side by side (three 4 MB
//! files took about as long as one with cli-drive 0.9.0), so the Mover
//! sends a few packs in one run rather than one run each.
//!
//! A pack is removed by moving it to Proton's trash, which empties itself
//! after 30 days; FriDrive never deletes anything in the trash, where it
//! could not tell its own packs from the user's files by path alone
//! (ADR 0013).

use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::{Error, Listed, PACK_LIMIT, Pack, PackName, Result, Store, Unusable, different};

const MARKER: &str = "fridrive-store";
const PACK_EXT: &str = ".pack";
/// What the CLI says when no session is signed in.
const SIGNED_OUT: &str = "You need to login first";
/// How many characters are kept of what the CLI says as it fails.
const SAID_KEPT: usize = 2000;
/// How long a call that moves no pack may take before it is given up.
const META_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// How long an upload or download of one pack may take.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// How long after the CLI was ended by a signal FriDrive may be told to
/// stop for that call to count as stopped.
const TOLD_TOO: Duration = Duration::from_secs(1);
/// What a program that handles SIGINT or SIGTERM exits with by custom.
const ENDED: [i32; 2] = [130, 143];

/// The Proton Drive CLI, and how it is run.
#[derive(Clone)]
pub struct ProtonCli {
    pub program: PathBuf,
    /// The folder a call keeps its temporary files in, in a folder of its
    /// own removed as the call ends. Made when it is not there.
    pub transfers: PathBuf,
    /// Once set, each call ends soon with [`Error::Stopped`]: the CLI it
    /// started is killed, and none is started after.
    pub stop: Arc<AtomicBool>,
}

/// A Store in the Proton Drive folder `folder`, such as
/// `/my-files/FriDrive`, through the CLI `cli`.
pub struct ProtonDrive {
    cli: ProtonCli,
    folder: String,
    id: String,
}

impl ProtonDrive {
    /// Makes `folder` the Store `id`: creates it when it is not there (its
    /// parent must be) and writes its marker. Doing it again for the same
    /// `id` changes nothing; a folder that is already another Store, or a
    /// file, is refused.
    pub fn create(cli: ProtonCli, folder: &str, id: &str) -> Result<ProtonDrive> {
        check_folder(folder)?;
        let store = ProtonDrive::open(cli, folder, id);
        match store.info(folder)? {
            Some(node) if node["type"] == "folder" => {}
            Some(_) => {
                return Err(Error::Failed(format!(
                    "{folder} in Proton Drive is not a folder"
                )));
            }
            None => {
                let (parent, name) = folder.rsplit_once('/').expect("checked above");
                let parent = if parent.is_empty() { "/" } else { parent };
                store.cli(&["filesystem", "create-folder", parent, name], META_TIMEOUT)?;
            }
        }
        match store.marker()? {
            Some(found) if found == id => Ok(store),
            Some(_) => Err(store.another()),
            None => {
                let tmp = Scratch::new(&store.cli.transfers)?;
                let file = tmp.path().join(MARKER);
                std::fs::write(&file, id).map_err(|e| store.io(e))?;
                store.upload(&[&file])?;
                match store.marker()? {
                    Some(found) if found == id => Ok(store),
                    _ => Err(store.another()),
                }
            }
        }
    }

    /// The Store `id` in `folder`, as `create` made it. Nothing is checked
    /// until a call.
    pub fn open(cli: ProtonCli, folder: &str, id: &str) -> ProtonDrive {
        ProtonDrive {
            cli,
            folder: folder.to_owned(),
            id: id.to_owned(),
        }
    }

    /// The same Store, whose calls end once `stop` is set, not as `cli`
    /// said.
    pub fn stopped_by(&self, stop: Arc<AtomicBool>) -> ProtonDrive {
        ProtonDrive {
            cli: ProtonCli {
                stop,
                ..self.cli.clone()
            },
            folder: self.folder.clone(),
            id: self.id.clone(),
        }
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// The Store id in the marker of the Proton Drive folder `folder`, if
    /// it is there and has one.
    pub fn id_in(cli: ProtonCli, folder: &str) -> Result<Option<String>> {
        check_folder(folder)?;
        let store = ProtonDrive::open(cli, folder, "");
        match store.marker() {
            Ok(found) => Ok(found),
            // The folder itself is not there.
            Err(Error::Failed(_) | Error::Unusable(Unusable::NotThere, _))
                if store.info(folder)?.is_none() =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Fails unless the Store is there to be used now: the CLI is signed
    /// in and its folder holds this Store's marker. Downloads the marker.
    pub fn reach(&self) -> Result<()> {
        match self.marker()? {
            Some(found) if found == self.id => Ok(()),
            Some(_) => Err(self.another()),
            None => Err(self.missing()),
        }
    }

    /// The id in the folder's marker, if it has one.
    fn marker(&self) -> Result<Option<String>> {
        let Some(bytes) = self.download(MARKER)? else {
            return Ok(None);
        };
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn path_of(&self, name: &str) -> String {
        format!("{}/{name}", self.folder)
    }

    /// The node at `path`, or `None` when there is none.
    fn info(&self, path: &str) -> Result<Option<Value>> {
        match self.cli(&["filesystem", "info", path], META_TIMEOUT) {
            Ok(out) => Ok(Some(json(&out)?)),
            Err(Cli::NotFound(name)) if Some(name.as_str()) == path.rsplit('/').next() => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Uploads the files `locals` into the folder in one run, each unless
    /// a file of its name is there; returns how many were.
    fn upload(&self, locals: &[&Path]) -> Result<u64> {
        let mut args = vec!["filesystem", "upload", "-f", "skip", "-t"];
        for local in locals {
            args.push(
                local
                    .to_str()
                    .ok_or_else(|| Error::Failed("a temporary path is not UTF-8".into()))?,
            );
        }
        args.push(&self.folder);
        let out = self.cli(&args, TRANSFER_TIMEOUT).map_err(|e| match e {
            Cli::NotFound(_) => self.missing(),
            e => e.into(),
        })?;
        let report = json(&out)?;
        let count = |field: &str| report[field].as_u64();
        let all = locals.len() as u64;
        match (
            count("transferredItems"),
            count("skippedItems"),
            count("failedItems"),
        ) {
            (Some(moved), Some(skipped), Some(0)) if moved + skipped == all => Ok(skipped),
            (Some(_), Some(_), Some(failed)) if failed > 0 => {
                let why = report["failures"][0]["error"]
                    .as_str()
                    .unwrap_or("the upload failed");
                Err(Error::Failed(format!(
                    "Proton Drive {}: {why}",
                    self.folder
                )))
            }
            // Anything else, as from a CLI that reports otherwise, is
            // never taken for the files being there.
            _ => Err(unexpected(&out)),
        }
    }

    /// What the file `file_name` in the folder is to the pack `pack`, by
    /// the length and SHA-1 Proton keeps with its finished upload; `None`
    /// when there is no such file.
    fn holds(&self, file_name: &str, pack: &Pack) -> Result<Option<Held>> {
        let Some(node) = self.info(&self.path_of(file_name))? else {
            return Ok(None);
        };
        let revision = &node["activeRevision"];
        if revision["state"] != "active" {
            return Ok(Some(Held::Unsure));
        }
        let len = revision["claimedSize"].as_u64();
        let sha1 = revision["claimedDigests"]["sha1"].as_str();
        let own_len = pack.bytes().len() as u64;
        let own_sha1 = sha1_smol::Sha1::from(pack.bytes()).digest().to_string();
        Ok(Some(match (len, sha1) {
            (Some(len), Some(sha1)) if len == own_len && sha1 == own_sha1 => Held::Same,
            (Some(len), _) if len != own_len => Held::Other,
            (_, Some(sha1)) if sha1 != own_sha1 => Held::Other,
            _ => Held::Unsure,
        }))
    }

    /// Whether the pack `pack`, new to the folder by an upload that said
    /// so, is there: `holds`, one `info` for it, whose cost does not grow
    /// with the folder as a listing's does. The CLI's report only counts
    /// files (its byte count is one total), so without this a pack it took
    /// for moved but Proton never finished would be counted as a Copy. Not
    /// read back, which would cost the pack's bytes again: the length and
    /// SHA-1 are what the CLI declared from the file it read, so they show
    /// that Proton finished an upload of this pack, not that every byte
    /// arrived intact.
    ///
    /// A file there whose finished upload has another length or SHA-1 came
    /// from this very upload, so it is moved to the trash (ADR 0013) and
    /// the pack put again next time; left there, every later put would
    /// skip it and meet `Differs`. One that cannot be told apart, as with
    /// no finished upload or a field missing, is left: a CLI that reports
    /// otherwise must never have each upload trashed and made again.
    fn uploaded(&self, name: &PackName, file_name: &str, pack: &Pack) -> Result<()> {
        let fail = |what: &str| {
            Error::Failed(format!(
                "Proton Drive {}: {file_name} was uploaded, but {what}",
                self.folder
            ))
        };
        match self.holds(file_name, pack)? {
            Some(Held::Same) => Ok(()),
            Some(Held::Other) => {
                self.delete(name)?;
                Err(fail(
                    "Proton holds another length or SHA-1 for it; moved to the trash to put again",
                ))
            }
            Some(Held::Unsure) => Err(fail("Proton shows no finished upload of it whole")),
            None => Err(fail("Proton holds no file of its name")),
        }
    }

    /// The file `name` in the folder, or `None` when there is none.
    fn download(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let tmp = Scratch::new(&self.cli.transfers)?;
        let into = tmp
            .path()
            .to_str()
            .ok_or_else(|| Error::Failed("a temporary path is not UTF-8".into()))?;
        let path = self.path_of(name);
        let args = ["filesystem", "download", "-f", "remove", &path, into];
        match self.cli(&args, TRANSFER_TIMEOUT) {
            Ok(_) => {}
            Err(Cli::NotFound(missing)) if missing == name => return Ok(None),
            Err(Cli::NotFound(_)) => return Err(self.missing()),
            Err(e) => return Err(e.into()),
        }
        let file = std::fs::File::open(tmp.path().join(name)).map_err(|e| self.io(e))?;
        let mut bytes = Vec::new();
        file.take(PACK_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| self.io(e))?;
        if bytes.len() as u64 > PACK_LIMIT {
            return Err(Error::Failed(format!("{path} is larger than any pack")));
        }
        Ok(Some(bytes))
    }

    /// Runs the CLI with `args` and `--json`, giving up after `timeout`, or
    /// once told to stop.
    fn cli(&self, args: &[&str], timeout: Duration) -> std::result::Result<String, Cli> {
        let stopped = || self.cli.stop.load(Ordering::Relaxed);
        if stopped() {
            return Err(Cli::Stopped);
        }
        let mut child = Command::new(&self.cli.program)
            .args(args)
            .arg("--json")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                Cli::Failed(format!(
                    "cannot run the Proton Drive CLI {}; is it installed? {e}",
                    self.cli.program.display()
                ))
            })?;
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let out = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stdout.read_to_string(&mut s);
            s
        });
        let err = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let ends = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if stopped() => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Cli::Stopped);
                }
                Ok(None) if Instant::now() < ends => std::thread::sleep(Duration::from_millis(20)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Cli::Failed(format!(
                        "the Proton Drive CLI gave no answer within {} s",
                        timeout.as_secs()
                    )));
                }
                Err(e) => return Err(Cli::Failed(format!("the Proton Drive CLI: {e}"))),
            }
        };
        let (out, err) = (
            out.join().unwrap_or_default(),
            err.join().unwrap_or_default(),
        );
        if status.success() {
            return Ok(out);
        }
        // A service manager, or Ctrl-C in a terminal, ends the CLI as it
        // ends FriDrive, which may be told a moment later.
        if status.signal().is_some() || status.code().is_some_and(|c| ENDED.contains(&c)) {
            let ended = Instant::now();
            while !stopped() && ended.elapsed() < TOLD_TOO {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        if stopped() {
            return Err(Cli::Stopped);
        }
        let said = [err.trim(), out.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        if said.contains(SIGNED_OUT) {
            return Err(Cli::SignedOut);
        }
        // `Node not found: <name>` on a line of its own, naming the first
        // part of the path that is not there; a download says it after a
        // report of what it moved, on the other stream.
        let not_found = (err.lines().chain(out.lines()))
            .find_map(|line| line.trim().strip_prefix("Node not found: "));
        if let Some(name) = not_found {
            return Err(Cli::NotFound(name.to_owned()));
        }
        // `status` shows it, in more than one place.
        let said: String = said.chars().take(SAID_KEPT).collect();
        Err(Cli::Failed(format!("Proton Drive {}: {said}", self.folder)))
    }

    fn missing(&self) -> Error {
        Error::Unusable(
            Unusable::NotThere,
            format!(
                "the Store {} is not in Proton Drive; was its folder moved or removed?",
                self.folder
            ),
        )
    }

    fn another(&self) -> Error {
        Error::Unusable(
            Unusable::AnotherStore,
            format!(
                "{} in Proton Drive holds another Store, of this or another Library",
                self.folder
            ),
        )
    }

    fn io(&self, e: std::io::Error) -> Error {
        Error::Failed(format!("the Store {}: {e}", self.folder))
    }
}

impl Store for ProtonDrive {
    /// Uploads the pack unless a file of its name is there; one that is
    /// there is the same pack when its length and SHA-1, which Proton
    /// keeps with it, are the pack's. One with no finished upload (no
    /// active revision) is never taken for the pack: it is refused as
    /// `Differs`, so only the Versions that need that pack go to another
    /// Store for a while, and the Store itself is not taken as failing. An
    /// upload killed midway leaves nothing under the name with the CLI
    /// checked (cli-drive 0.9.0), so this is not expected. A file this
    /// put's own upload left that is not the pack fails the put instead,
    /// and goes to the trash (`uploaded`).
    fn put(&self, pack: &Pack) -> Result<()> {
        self.put_all(std::slice::from_ref(pack))
            .pop()
            .expect("one result per pack")
    }

    /// One upload for all of `packs`; then a look at each, as `uploaded`
    /// checks a new one, or, when some were there already, as `put` takes
    /// one that was there.
    fn put_all(&self, packs: &[Pack]) -> Vec<Result<()>> {
        if packs.is_empty() {
            return Vec::new();
        }
        let all = |e: Error| packs.iter().map(|_| Err(e.clone())).collect();
        let tmp = match Scratch::new(&self.cli.transfers) {
            Ok(tmp) => tmp,
            Err(e) => return all(e),
        };
        let mut files = Vec::new();
        for pack in packs {
            let written = PackName::of(pack).and_then(|name| {
                let file_name = format!("{name}{PACK_EXT}");
                let file = tmp.path().join(&file_name);
                std::fs::write(&file, pack.bytes()).map_err(|e| self.io(e))?;
                Ok((name, file_name, file))
            });
            match written {
                Ok(file) => files.push(file),
                Err(e) => return all(e),
            }
        }
        let locals: Vec<&Path> = files.iter().map(|(_, _, file)| file.as_path()).collect();
        match self.upload(&locals) {
            Ok(0) => (files.iter().zip(packs))
                .map(|((name, file_name, _), pack)| self.uploaded(name, file_name, pack))
                .collect(),
            Ok(_) => (files.iter().zip(packs))
                .map(
                    |((name, file_name, _), pack)| match self.holds(file_name, pack)? {
                        Some(Held::Same) => Ok(()),
                        Some(Held::Other | Held::Unsure) => Err(different(name)),
                        None => Err(Error::Failed(format!(
                            "{} was there, then was not",
                            self.path_of(file_name)
                        ))),
                    },
                )
                .collect(),
            Err(e) => all(e),
        }
    }

    fn get(&self, name: &PackName) -> Result<Option<Vec<u8>>> {
        self.download(&format!("{name}{PACK_EXT}"))
    }

    fn delete(&self, name: &PackName) -> Result<()> {
        let file_name = format!("{name}{PACK_EXT}");
        match self.cli(
            &["filesystem", "trash", &self.path_of(&file_name)],
            META_TIMEOUT,
        ) {
            Ok(_) => Ok(()),
            Err(Cli::NotFound(missing)) if missing == file_name => Ok(()),
            Err(Cli::NotFound(_)) => Err(self.missing()),
            Err(e) => Err(e.into()),
        }
    }

    /// The lengths are the ones Proton keeps with each file, as given at
    /// its upload.
    fn list(&self) -> Result<Vec<Listed>> {
        let out = self
            .cli(
                &["filesystem", "list", "-t", "file", &self.folder],
                META_TIMEOUT,
            )
            .map_err(|e| match e {
                Cli::NotFound(_) => self.missing(),
                e => e.into(),
            })?;
        let nodes = json(&out)?;
        let nodes = nodes.as_array().ok_or_else(|| unexpected(&out))?;
        let mut marked = false;
        let mut listed = Vec::new();
        for node in nodes {
            let Some(file_name) = node["name"]["value"].as_str() else {
                continue;
            };
            if file_name == MARKER {
                marked = true;
                continue;
            }
            let name = file_name.strip_suffix(PACK_EXT);
            // A pack without a finished upload, or without a size, is not
            // held; it does not stop the rest being listed.
            let len = node["activeRevision"]["claimedSize"].as_u64();
            if let (Some(name), Some(len)) = (name.and_then(|n| PackName::new(n).ok()), len) {
                listed.push(Listed { name, len });
            }
        }
        if !marked {
            return Err(self.missing());
        }
        Ok(listed)
    }
}

/// What a file in the folder is to a pack, by what Proton keeps with it.
enum Held {
    /// Its finished upload has the pack's length and SHA-1.
    Same,
    /// Its finished upload has another length or SHA-1.
    Other,
    /// No finished upload, or what tells it apart is missing.
    Unsure,
}

/// How a run of the CLI failed.
enum Cli {
    SignedOut,
    /// `Node not found`, naming the first part of the path not there.
    NotFound(String),
    /// Told to stop.
    Stopped,
    Failed(String),
}

impl From<Cli> for Error {
    fn from(e: Cli) -> Error {
        match e {
            Cli::SignedOut => Error::SignedOut,
            Cli::NotFound(name) => Error::Failed(format!("Proton Drive has no {name}")),
            Cli::Stopped => Error::Stopped,
            Cli::Failed(why) => Error::Failed(why),
        }
    }
}

/// A folder path in Proton Drive FriDrive may use: absolute, inside one of
/// its top-level sections such as `/my-files`, with no empty part.
fn check_folder(folder: &str) -> Result<()> {
    let parts: Vec<&str> = folder.split('/').collect();
    let ok = parts.len() >= 3
        && parts[0].is_empty()
        && parts[1..]
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != "..")
        && !folder.contains('\\');
    if ok {
        Ok(())
    } else {
        Err(Error::Failed(format!(
            "{folder:?} is not a folder FriDrive can use in Proton Drive; \
             give one such as /my-files/FriDrive"
        )))
    }
}

fn json(out: &str) -> Result<Value> {
    serde_json::from_str(out).map_err(|_| unexpected(out))
}

fn unexpected(out: &str) -> Error {
    let start: String = out.chars().take(200).collect();
    Error::Failed(format!(
        "the Proton Drive CLI said what FriDrive does not understand: {start}"
    ))
}

/// Names each temporary folder apart from the others.
static SCRATCH: AtomicU64 = AtomicU64::new(0);

/// A temporary folder in `transfers`, which only this user reads, removed
/// with what it holds when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(transfers: &Path) -> Result<Scratch> {
        use std::os::unix::fs::DirBuilderExt;
        let path = transfers.join(format!(
            "{}-{}",
            std::process::id(),
            SCRATCH.fetch_add(1, Ordering::Relaxed)
        ));
        let mut dir = std::fs::DirBuilder::new();
        dir.mode(0o700);
        (dir.recursive(true).create(transfers))
            .and_then(|()| dir.recursive(false).create(&path))
            .map_err(|e| Error::Failed(format!("cannot make {}: {e}", path.display())))?;
        Ok(Scratch(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
