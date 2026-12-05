//! `fri recover`, with the Recovery phrase given as `fri init` showed it.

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
    let shown = text(fri(&a, &["init"]).stdout);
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
    while !std::fs::read_dir(&disk).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("catalog-")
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
