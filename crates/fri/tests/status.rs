//! `fri` against a real Agent, and without one.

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
    let built = build.status().unwrap();
    assert!(built.success());
    fri.with_file_name("fridrive-agent")
}

fn fri(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_LINKS", "direct")
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

struct RunningAgent(Child);

impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts a real Agent and waits until `fri status` reaches it. It copies
/// small Versions to a Store without waiting for their pack to fill, and
/// checks its Stores often.
fn start(home: &Path) -> RunningAgent {
    let agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CHECK_MS", "100")
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fri(home, &["status"]).status.success() {
        assert!(Instant::now() < deadline, "the Agent never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
    agent
}

#[test]
fn status_before_init_points_at_fri_init() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    let out = fri(home.path(), &["status"]);
    let shown = text(out.stdout);
    assert!(shown.contains("Devices:  0"), "{shown}");
    assert!(shown.contains("Files:    0"), "{shown}");
    assert!(shown.contains("fri init"), "{shown}");
}

#[test]
fn status_without_an_agent_says_so() {
    let home = tempfile::tempdir().unwrap();
    let out = fri(home.path(), &["status"]);
    assert!(!out.status.success());
    let err = text(out.stderr);
    assert!(err.contains("Agent is not running"), "{err}");
}

#[test]
fn init_prints_the_phrase_once_with_a_warning() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());

    let out = fri(home.path(), &["init"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let shown = text(out.stdout);
    assert!(shown.contains("24. "), "{shown}");
    assert!(shown.contains("cannot be recovered"), "{shown}");

    let status = text(fri(home.path(), &["status"]).stdout);
    assert!(status.contains("Devices:  1"), "{status}");
    assert!(status.contains("Health:   ok"), "{status}");
}

#[test]
fn a_second_init_refuses() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    assert!(fri(home.path(), &["init"]).status.success());

    let again = fri(home.path(), &["init"]);
    assert!(!again.status.success());
    assert!(again.stdout.is_empty(), "no phrase may be shown again");
    assert!(text(again.stderr).contains("already has a Library"));
}

#[test]
fn status_lists_files_below_their_minimum_until_the_rule_is_met() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (root.join("home"), root.join("watched"), root.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    let _agent = start(&home);
    assert!(fri(&home, &["init"]).status.success());
    assert!(
        fri(&home, &["add", watched.to_str().unwrap()])
            .status
            .success()
    );

    // Only the Vault holds a Copy.
    assert!(fri(&home, &["rules", "--copies", "2"]).status.success());
    let status = text(fri(&home, &["status"]).stdout);
    assert!(status.contains("(short for 1 File)"), "{status}");
    let tax = watched.join("tax.pdf");
    assert!(
        status.contains(&format!("  {}: 1 of 2 Copies", tax.display())),
        "{status}"
    );

    let out = fri(
        &home,
        &["store", "add", "--same-disk", disk.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = text(fri(&home, &["status"]).stdout);
        if status.contains("at least 2 Copies (met)") {
            assert!(!status.contains("tax.pdf"), "{status}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the Rule is still short: {status}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // When each Store last had a Copy put in it.
    let status = text(fri(&home, &["status"]).stdout);
    assert!(
        status.contains("  this Device's Vault: last Copy 20"),
        "{status}"
    );
    let disk_shown = format!("  {} (local disk)", disk.display());
    assert!(
        status.contains(&format!("{disk_shown}: last Copy 20")),
        "{status}"
    );
    assert!(!status.contains("cannot be used"), "{status}");

    // Unplugged, its mountpoint left empty: shown with since when and why.
    std::fs::rename(&disk, root.join("away")).unwrap();
    std::fs::create_dir(&disk).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = text(fri(&home, &["status"]).stdout);
        let line = status.lines().find(|l| l.starts_with(&disk_shown));
        if let Some(line) = line
            && line.contains("; cannot be used since 20")
        {
            assert!(line.contains("is its disk connected?"), "{line}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the unplugged disk is not shown: {status}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
