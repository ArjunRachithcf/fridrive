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

/// Starts a real Agent and waits until `fri status` reaches it.
fn start(home: &Path) -> RunningAgent {
    let agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", home)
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
