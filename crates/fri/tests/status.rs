//! `fri status` against a real Agent, and without one.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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

#[test]
fn status_talks_to_the_agent() {
    let home = tempfile::tempdir().unwrap();
    let mut agent = Command::new(agent_exe())
        .env("FRIDRIVE_HOME", home.path())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let out = loop {
        let out = fri(home.path(), &["status"]);
        if out.status.success() || Instant::now() > deadline {
            break out;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    agent.kill().unwrap();
    agent.wait().unwrap();

    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("Devices: 0"), "{text}");
    assert!(text.contains("Files:   0"), "{text}");
    assert!(text.contains("fri init"), "{text}");
}

#[test]
fn status_without_an_agent_says_so() {
    let home = tempfile::tempdir().unwrap();
    let out = fri(home.path(), &["status"]);
    assert!(!out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("Agent is not running"), "{err}");
}
