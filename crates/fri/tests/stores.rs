//! `fri store add` and `fri rules` against a real Agent.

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

fn start(home: &Path) -> RunningAgent {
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
    agent
}

#[test]
fn fri_adds_a_local_disk_store_and_sets_a_rule_of_2_copies() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, disk) = (root.join("home"), root.join("external"));
    std::fs::create_dir(&disk).unwrap();
    let _agent = start(&home);
    assert!(fri(&home, &["init"]).status.success());

    let shown = text(fri(&home, &["rules"]).stdout);
    assert!(shown.contains("No Rule set"), "{shown}");

    let out = fri(
        &home,
        &["store", "add", "--same-disk", disk.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    assert!(text(out.stdout).contains("Keeping Copies in"));
    let out = fri(&home, &["rules", "--copies", "2"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    assert!(text(out.stdout).contains("at least 2 Copies"));

    let status = text(fri(&home, &["status"]).stdout);
    assert!(status.contains("Stores:   2"), "{status}");
    assert!(status.contains("this Device's Vault"), "{status}");
    assert!(
        status.contains(&format!("{} (local disk)", disk.display())),
        "{status}"
    );
    assert!(
        status.contains("Rule:     Every Version keeps at least 2 Copies"),
        "{status}"
    );
    let shown = text(fri(&home, &["rules"]).stdout);
    assert!(shown.contains("at least 2 Copies"), "{shown}");
}

#[test]
fn fri_refuses_a_rule_of_no_copies() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    assert!(fri(&home, &["init"]).status.success());
    for bad in ["0", "-1", "two"] {
        let out = fri(&home, &["rules", "--copies", bad]);
        assert!(!out.status.success(), "{bad}");
        assert!(text(out.stderr).contains("at least 1"), "{bad}");
    }
}

/// A fake Proton Drive account, signed out, and a CLI that reaches it,
/// standing in for `proton-drive`: no test reaches a real account.
fn proton_account(root: &Path) -> (PathBuf, PathBuf) {
    let account = root.join("account");
    let cli = account.join("proton-drive");
    std::fs::create_dir(&account).unwrap();
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/tests/fake-proton-drive");
    std::os::unix::fs::symlink(fake, &cli).unwrap();
    (account, cli)
}

#[test]
fn fri_signs_in_to_proton_through_its_cli_and_adds_it_as_an_offsite_store() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let home = root.join("home");
    let (account, cli) = proton_account(&root);
    let _agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", &home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PROTON_CLI", &cli)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fri(&home, &["status"]).status.success() {
        assert!(Instant::now() < deadline, "the Agent never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(fri(&home, &["init"]).status.success());

    // Signed out: fri runs the CLI's sign-in, which is the browser's job,
    // then adds the Store.
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", &home)
        .env("FRIDRIVE_PROTON_CLI", &cli)
        .args(["store", "add", "--proton"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stderr);
    assert!(
        said.contains("signing in through the Proton Drive CLI"),
        "{said}"
    );
    assert!(
        text(out.stdout.clone()).contains("Keeping Copies, offsite, in /my-files/FriDrive"),
        "{}",
        text(out.stdout)
    );
    let calls = std::fs::read_to_string(account.join("calls")).unwrap();
    assert!(calls.lines().any(|c| c == "auth login"), "{calls}");
    assert!(
        account
            .join("drive/my-files/FriDrive/fridrive-store")
            .exists()
    );

    let out = fri(&home, &["rules", "--copies", "2", "--offsite"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    assert!(
        text(out.stdout.clone()).contains("at least 2 Copies, 1 of them offsite"),
        "{}",
        text(out.stdout)
    );
    let status = text(fri(&home, &["status"]).stdout);
    assert!(
        status.contains("/my-files/FriDrive (Proton Drive, offsite)"),
        "{status}"
    );
    assert!(
        status.contains("Rule:     Every Version keeps at least 2 Copies, 1 of them offsite"),
        "{status}"
    );
}
