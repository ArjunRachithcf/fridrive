//! `fri recover`, with the Recovery phrase given as `fri init` showed it.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// The Agent binary, built by cargo next to `fri`.
fn agent_exe() -> PathBuf {
    let fri = PathBuf::from(env!("CARGO_BIN_EXE_fri"));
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
        .args(args)
        .output()
        .unwrap()
}

/// `fri recover`, typing `phrase` on its standard input.
fn fri_recover(home: &Path, phrase: &str, stores: &[&Path]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home)
        .arg("recover")
        .args(stores)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(phrase.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(home: &Path) -> Running {
    let agent = Running(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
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
fn the_phrase_as_init_showed_it_recovers_the_library_and_a_wrong_one_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a, b, disk) = (real.join("a"), real.join("b"), real.join("disk"));
    std::fs::create_dir(&disk).unwrap();

    let _a_agent = start(&a);
    let shown = text(common::init(&a).stdout);
    let phrase: String = shown
        .lines()
        .filter(|line| line.trim_start().starts_with(|c: char| c.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        fri(&a, &["store", "add", "--same-disk", disk.to_str().unwrap()])
            .status
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    // Put whole: until then its name ends in `.partial`.
    while !std::fs::read_dir(&disk).unwrap().any(|e| {
        let name = e.unwrap().file_name().into_string().unwrap();
        name.starts_with("catalog-") && name.ends_with(".pack")
    }) {
        assert!(Instant::now() < deadline, "no Catalog Copy in the Store");
        std::thread::sleep(Duration::from_millis(50));
    }

    let _b_agent = start(&b);
    let wrong = phrase.replacen(". ", ". zoo zoo ", 1);
    let out = fri_recover(&b, &wrong, &[&disk]);
    assert_eq!(out.status.code(), Some(1));
    let error = text(out.stderr);
    assert!(error.contains("not a Recovery phrase"), "{error}");
    assert!(error.contains("nothing was changed"), "{error}");
    assert!(text(fri(&b, &["status"]).stdout).contains("no Library"));

    let out = fri_recover(&b, &phrase, &[&disk]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    assert!(
        said.contains("Recovered the Library: 0 Files, 0 Versions"),
        "{said}"
    );
    assert!(text(fri(&b, &["status"]).stdout).contains("Devices:  2"));
}

/// `fri recover <args>` reaching Proton Drive through `cli`, typing
/// `phrase` on its standard input. It may exit without reading it, as when
/// `args` are wrong: its exit status and what it says tell the outcome.
fn fri_recover_proton(home: &Path, cli: &Path, phrase: &str, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_PROTON_CLI", cli)
        .arg("recover")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let typed = child.stdin.take().unwrap().write_all(phrase.as_bytes());
    if let Err(e) = typed {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    child.wait_with_output().unwrap()
}

/// Starts an Agent reaching Proton Drive through `cli`.
fn start_proton(home: &Path, cli: &Path) -> Running {
    let agent = Running(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .env("FRIDRIVE_PROTON_CLI", cli)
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
fn fri_recovers_from_a_proton_folder_signing_in_first_and_a_wrong_phrase_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (a, b, account) = (real.join("a"), real.join("b"), real.join("account"));
    std::fs::create_dir(&account).unwrap();
    // A fake Proton Drive CLI and account: no test reaches a real one.
    let cli = account.join("proton-drive");
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/tests/fake-proton-drive");
    std::os::unix::fs::symlink(fake, &cli).unwrap();
    std::fs::write(account.join("signed-in"), b"").unwrap();
    let folder = account.join("drive/my-files/Backup");

    let a_agent = start_proton(&a, &cli);
    let shown = text(common::init(&a).stdout);
    let phrase: String = shown
        .lines()
        .filter(|line| line.trim_start().starts_with(|c: char| c.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join("\n");
    let added = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", &a)
        .env("FRIDRIVE_PROTON_CLI", &cli)
        .args(["store", "add", "--proton", "/my-files/Backup"])
        .output()
        .unwrap();
    assert!(added.status.success(), "{}", text(added.stderr));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !std::fs::read_dir(&folder).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("catalog-")
    }) {
        assert!(Instant::now() < deadline, "no Catalog Copy in Proton");
        std::thread::sleep(Duration::from_millis(50));
    }

    // Every Device is lost, and the new one's CLI is signed out.
    drop(a_agent);
    std::fs::remove_dir_all(&a).unwrap();
    std::fs::remove_file(account.join("signed-in")).unwrap();
    let _b_agent = start_proton(&b, &cli);
    let wrong = phrase.replacen(". ", ". zoo zoo ", 1);
    let out = fri_recover_proton(&b, &cli, &wrong, &["--proton", "/my-files/Backup"]);
    assert_eq!(out.status.code(), Some(1));
    let error = text(out.stderr);
    assert!(error.contains("not a Recovery phrase"), "{error}");
    assert!(error.contains("nothing was changed"), "{error}");
    assert!(text(fri(&b, &["status"]).stdout).contains("no Library"));
    let out = fri_recover_proton(&b, &cli, &phrase, &["--proton", "/my-files/Backup", "/x"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(out.stderr).contains("--proton takes one Proton Drive folder at most"));

    // Signed out: fri has the Agent sign the CLI in, then recovers.
    let out = fri_recover_proton(&b, &cli, &phrase, &["--proton", "/my-files/Backup"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stderr);
    assert!(
        said.contains("Proton Drive is signed out; signing in, in your browser"),
        "{said}"
    );
    assert!(
        said.contains("https://account.proton.me/fake-sign-in"),
        "{said}"
    );
    let said = text(out.stdout);
    assert!(
        said.contains("Recovered the Library: 0 Files, 0 Versions"),
        "{said}"
    );
    assert!(
        said.contains("  /my-files/Backup in Proton Drive, which Device "),
        "{said}"
    );
    // It waits for the code: shown, and shown again by `fri status`.
    let code = said
        .split("fri approve ")
        .nth(1)
        .and_then(|rest| rest.get(..7))
        .unwrap_or_else(|| panic!("no code in {said}"))
        .to_owned();
    assert!(said.contains("then `fri join <ticket>` here"), "{said}");
    let status = text(fri(&b, &["status"]).stdout);
    assert!(status.contains("Devices:  2"), "{status}");
    assert!(status.contains(&format!("fri approve {code}")), "{status}");
    // Until then the lost Device's Vault still counts, and that is said.
    assert!(
        status.contains("The Rule still counts the Copies in the Vaults of Device "),
        "{status}"
    );

    // No other Device runs: typed back here, the code takes it over.
    let out = fri(&b, &["approve", &code]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    assert!(
        said.contains(
            "This Device keeps Copies in /my-files/Backup in Proton Drive, which Device "
        ),
        "{said}"
    );
    let status = text(fri(&b, &["status"]).stdout);
    assert!(!status.contains("fri approve"), "{status}");
}
