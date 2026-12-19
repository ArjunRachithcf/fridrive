//! `fri versions` and `fri restore` against a real Agent.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::time::{Duration, Instant};

/// The Agent binary, built by cargo next to `fri`.
fn agent_exe() -> PathBuf {
    let fri = PathBuf::from(env!("CARGO_BIN_EXE_fri"));
    // Build it with the same profile as `fri`, so the test never runs a stale Agent.
    let mut build = Command::new(env!("CARGO"));
    build.args(["build", "-q", "-p", "fridrive-agent"]);
    if fri.parent().and_then(Path::file_name) == Some("release".as_ref()) {
        build.arg("--release");
    }
    assert!(build.status().unwrap().success());
    fri.with_file_name("fridrive-agent")
}

/// Runs `fri` in UTC, so the times it shows and reads are predictable.
fn fri(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_LINKS", "direct")
        .env("TZ", "UTC")
        .args(args)
        .output()
        .unwrap()
}

fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

struct RunningAgent(Child);

impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts a real Agent with a Library watching `folder`.
fn watching(home: &Path, folder: &Path) -> RunningAgent {
    let agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fri(home, &["status"]).status.success() {
        assert!(Instant::now() < deadline, "the Agent never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
    ok(common::init(home));
    ok(fri(home, &["add", folder.to_str().unwrap()]));
    agent
}

/// The times `fri versions` lists, oldest first.
fn listed_times(home: &Path, file: &Path) -> Vec<String> {
    ok(fri(home, &["versions", file.to_str().unwrap()]))
        .lines()
        .skip(1)
        .map(|line| line.trim_start()[..23].to_string())
        .collect()
}

fn wait_for_versions(home: &Path, file: &Path, count: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let times = listed_times(home, file);
        if times.len() == count {
            return times;
        }
        assert!(Instant::now() < deadline, "have {times:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn restore_at_a_listed_time_brings_that_version_back() {
    let root = tempfile::tempdir().unwrap();
    let (home, folder) = (root.path().join("home"), root.path().join("watched"));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("letter.txt");
    std::fs::write(&file, "Dear landlord,").unwrap();
    let _agent = watching(&home, &folder);

    std::fs::write(&file, "Dear landlord, about the heating").unwrap();
    let times = wait_for_versions(&home, &file, 2);

    // Given as listed, from inside the folder.
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", &home)
        .env("FRIDRIVE_LINKS", "direct")
        .env("TZ", "UTC")
        .current_dir(&folder)
        .args(["restore", "letter.txt", "--at", &times[0]])
        .output()
        .unwrap();
    let said = ok(out);
    assert!(said.contains(&format!("from {}", times[0])), "{said}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Dear landlord,");

    let listed = ok(fri(&home, &["versions", file.to_str().unwrap()]));
    let lines: Vec<&str> = listed.lines().collect();
    assert_eq!(lines.len(), 4, "{listed}");
    assert!(lines[0].ends_with("letter.txt"), "{listed}");
    assert!(lines[2].contains(&times[1]), "{listed}");
    assert!(lines[3].contains("(newest)"), "{listed}");
}

#[test]
fn restore_before_the_file_existed_or_at_a_bad_time_fails_clearly() {
    let root = tempfile::tempdir().unwrap();
    let (home, folder) = (root.path().join("home"), root.path().join("watched"));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("notes.txt");
    std::fs::write(&file, "notes").unwrap();
    let _agent = watching(&home, &folder);
    let path = file.to_str().unwrap();

    let out = fri(&home, &["restore", path, "--at", "2000-01-01"]);
    assert!(!out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("has no Version of"), "{err}");
    assert!(err.contains("fri versions"), "{err}");

    let out = fri(&home, &["restore", path, "--at", "yesterday-ish"]);
    assert!(!out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("cannot read the time"), "{err}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "notes");
}

/// A File whose name is not UTF-8, as an old Latin-1 name on Linux, is
/// listed with U+FFFD in place of what is not, and restored by its name as
/// the shell gives it (ADR 0026, point 17).
#[cfg(target_os = "linux")]
#[test]
fn a_file_whose_name_is_not_utf8_is_listed_readably_and_restored() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let root = tempfile::tempdir().unwrap();
    let (home, folder) = (root.path().join("home"), root.path().join("watched"));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join(OsString::from_vec(b"caf\xe9.txt".to_vec()));
    std::fs::write(&file, "first").unwrap();
    let _agent = watching(&home, &folder);

    let listed = ok(fri(&home, &["files"]));
    assert!(listed.contains("caf\u{FFFD}.txt"), "{listed}");
    ok(fri(&home, &["status"]));

    std::fs::write(&file, "second").unwrap();
    let fri_os = |args: &[&std::ffi::OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_fri"))
            .env("FRIDRIVE_HOME", &home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("TZ", "UTC")
            .args(args)
            .output()
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let times: Vec<String> = loop {
        let listed = ok(fri_os(&["versions".as_ref(), file.as_os_str()]));
        let times: Vec<String> = listed
            .lines()
            .skip(1)
            .map(|line| line.trim_start()[..23].to_string())
            .collect();
        if times.len() == 2 {
            break times;
        }
        assert!(Instant::now() < deadline, "{listed}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let said = ok(fri_os(&[
        "restore".as_ref(),
        file.as_os_str(),
        "--at".as_ref(),
        times[0].as_ref(),
    ]));
    assert!(said.contains("caf\u{FFFD}.txt"), "{said}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first");
}
