//! Writes the Agent's local state files whole or not at all (#220).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Writes `bytes` to `path`, readable by this user only: beside it first,
/// synced, then renamed over it, then its folder synced. A crash or a
/// power cut leaves the file as it was or as written, never empty or cut
/// short. An error means it was not written. Once the file is in place,
/// a folder that cannot be synced is said, not returned: the file may
/// then be lost to a power cut, but not torn.
///
/// One writer per path: two at once would share the file beside it.
pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut aside = path.as_os_str().to_owned();
    aside.push(".new");
    let aside = PathBuf::from(aside);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&aside)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&aside, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&aside);
        return written;
    }
    sync_folder_or_say(path);
    Ok(())
}

/// Syncs the folder `path` is in, saying so when it cannot.
pub fn sync_folder_or_say(path: &Path) {
    if let Err(e) = sync_folder(path) {
        eprintln!(
            "fridrive-agent: cannot sync the folder of {}: {e}; a power cut may lose it",
            path.display()
        );
    }
}

/// Syncs the folder `path` is in, so a file just renamed or made there
/// is kept.
fn sync_folder(path: &Path) -> std::io::Result<()> {
    let folder = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    std::fs::File::open(folder)?.sync_all()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_file_is_written_whole_for_this_user_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        std::fs::write(&path, b"old").unwrap();
        super::write(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names: Vec<_> = (std::fs::read_dir(dir.path()).unwrap())
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["state.json"], "nothing left beside it");
    }

    #[test]
    fn a_file_that_cannot_be_written_is_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        std::fs::write(&path, b"old").unwrap();
        // Where it would be written first is taken.
        std::fs::create_dir(dir.path().join("state.json.new")).unwrap();
        assert!(super::write(&path, b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }
}
