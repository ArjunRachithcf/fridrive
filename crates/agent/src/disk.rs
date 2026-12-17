//! Which disk a folder is on, to keep two Copies off one disk.
//!
//! On Linux it is the mount's source in `/proc/self/mountinfo` (such as
//! `/dev/nvme0n1p3`), so btrfs subvolumes and bind mounts, which each have
//! their own device number, are seen as the disk they are on. Elsewhere,
//! and for mounts without a device (tmpfs, network shares), it is the
//! device number. When `/proc/self/mountinfo` cannot be read it is an
//! error, not the device number, so one folder is never told by its mount
//! once and by its device number the next time. Two partitions or APFS volumes of one physical disk still
//! look like two disks; telling them apart needs the platform's disk APIs.
//!
//! Tests cannot plug in a disk, so each folder `FRIDRIVE_TEST_DISKS` names
//! (separated by `:`) is a disk of its own, with what is in it (debug
//! builds only).

use std::path::Path;

/// An identity shared by folders on the same disk. `path` exists and has
/// its symbolic links resolved.
pub fn of(path: &Path) -> Result<String, String> {
    let dev = std::os::unix::fs::MetadataExt::dev(
        &std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?,
    );
    // Only in debug builds, which tests use.
    #[cfg(debug_assertions)]
    if let Some(disks) = std::env::var_os("FRIDRIVE_TEST_DISKS") {
        for (n, disk) in std::env::split_paths(&disks).enumerate() {
            let disk = std::fs::canonicalize(&disk).unwrap_or(disk);
            if !disk.as_os_str().is_empty() && path.starts_with(&disk) {
                return Ok(format!("test disk {n}"));
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(source) = mount_source(path)? {
        return Ok(source);
    }
    Ok(format!("device {dev}"))
}

/// The device the mount holding `path` comes from, when it is one.
#[cfg(target_os = "linux")]
fn mount_source(path: &Path) -> Result<Option<String>, String> {
    let mounts = std::fs::read_to_string("/proc/self/mountinfo")
        .map_err(|e| format!("cannot tell which disk {} is on: {e}", path.display()))?;
    Ok(source_in(&mounts, path))
}

/// The device the mount holding `path` comes from in `mounts`, as
/// `/proc/self/mountinfo` lists them, when it is one.
#[cfg(target_os = "linux")]
fn source_in(mounts: &str, path: &Path) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for line in mounts.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let point = unescape(fields.get(4)?);
        let dash = fields.iter().position(|f| *f == "-")?;
        let source = fields.get(dash + 2)?;
        let len = point.len();
        // A later mount on the same point hides the earlier one.
        if Path::new(&point).is_absolute()
            && path.starts_with(&point)
            && best.as_ref().is_none_or(|(b, _)| len >= *b)
        {
            best = Some((len, source.to_string()));
        }
    }
    best.map(|(_, source)| source)
        .filter(|source| source.starts_with("/dev/"))
}

/// mountinfo writes a space, tab, newline and backslash as `\040` and so on.
#[cfg(target_os = "linux")]
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes.get(i + 1..i + 4).and_then(|d| {
            std::str::from_utf8(d)
                .ok()
                .and_then(|d| u8::from_str_radix(d, 8).ok())
        });
        match (bytes[i], octal) {
            (b'\\', Some(byte)) => {
                out.push(byte);
                i += 4;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
