//! `fri invite`, `fri join` and `fri approve` between two real Agents on
//! this machine.

mod common;

use std::io::{BufRead, BufReader};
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

fn fri_command(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fri"));
    command
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_LINKS", "direct")
        .args(args);
    command
}

fn fri(home: &Path, args: &[&str]) -> Output {
    fri_command(home, args).output().unwrap()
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
    start_with(home, &[])
}

fn start_with(home: &Path, env: &[(&str, &str)]) -> Running {
    let agent = Running(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .envs(env.iter().copied())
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

/// The word after `fri <command> ` in `out`.
fn after(out: &str, command: &str) -> String {
    let at = out.find(command).unwrap_or_else(|| panic!("{out}")) + command.len();
    out[at..].split_whitespace().next().unwrap().to_owned()
}

#[test]
fn a_second_device_joins_with_a_ticket_and_an_approved_code() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_a_agent, _b_agent) = (start(a.path()), start(b.path()));
    join(a.path(), b.path());

    // The Device asked, by the start of its key, and when they last synced,
    // once B has synced the Library.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = text(fri(b.path(), &["status"]).stdout);
        let device = status.lines().find(|l| l.starts_with("  Device "));
        if let Some(device) = device
            && device.contains(": last synced 20")
        {
            assert!(status.contains("Devices:  2"), "{status}");
            assert_eq!(device.find(':'), Some("  Device ".len() + 8), "{device}");
            break;
        }
        assert!(Instant::now() < deadline, "no sync shown: {status}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_file_saved_on_one_device_is_a_placeholder_on_the_other_until_got() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_a_agent, _b_agent) = (start(a.path()), start(b.path()));
    // One Copy: the default Rule would have B's Vault keep A's File as a
    // last resort (ADR 0022), so it would be a Placeholder only briefly.
    assert!(common::init(a.path()).status.success());
    assert!(fri(a.path(), &["rules", "--copies", "1"]).status.success());
    join_through(a.path(), b.path());
    let folder = tempfile::tempdir().unwrap();
    let watched = std::fs::canonicalize(folder.path()).unwrap();
    let saved = watched.join("note.txt");
    std::fs::write(&saved, b"written on A").unwrap();
    assert!(
        fri(a.path(), &["add", watched.to_str().unwrap()])
            .status
            .success()
    );

    let deadline = Instant::now() + Duration::from_secs(30);
    let listed = loop {
        let listed = text(fri(b.path(), &["files"]).stdout);
        if listed.contains("note.txt") {
            break listed;
        }
        assert!(Instant::now() < deadline, "B never listed A's File");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        listed.contains(&format!("{}  (Placeholder)", saved.display())),
        "{listed}"
    );

    // Into the folder `fri` runs in, under its own name.
    let into = tempfile::tempdir().unwrap();
    let got = fri_command(b.path(), &["get", saved.to_str().unwrap()])
        .current_dir(into.path())
        .output()
        .unwrap();
    assert!(got.status.success(), "{}", text(got.stderr));
    assert!(text(got.stdout).contains("Downloaded 12 bytes from Device"));
    let written = std::fs::read(into.path().join("note.txt")).unwrap();
    assert_eq!(written, b"written on A");
    let listed = text(fri(b.path(), &["files"]).stdout);
    assert!(!listed.contains("Placeholder"), "{listed}");
}

/// Joins the Device with home `b` to a new Library made on `a`.
fn join(a: &Path, b: &Path) {
    assert!(common::init(a).status.success());
    join_through(a, b);
}

/// Joins the Device with home `b` to the Library of `a`, through `a`.
fn join_through(a: &Path, b: &Path) {
    let invite = fri(a, &["invite"]);
    assert!(invite.status.success());
    let ticket = after(&text(invite.stdout), "fri join ");

    let mut join = Running(
        fri_command(b, &["join", &ticket])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut shown = String::new();
    let mut lines = BufReader::new(join.0.stdout.take().unwrap()).lines();
    while !shown.contains("Waiting") {
        shown += &lines.next().expect("`fri join` ended early").unwrap();
        shown.push('\n');
    }
    let code = after(&shown, "fri approve ");

    let approve = fri(a, &["approve", &code]);
    assert!(approve.status.success(), "{}", text(approve.stderr));
    assert!(text(approve.stdout).contains("joined the Library"));
    let joined = join.0.wait().unwrap();
    assert!(joined.success());
    let rest: Vec<String> = lines.map(Result::unwrap).collect();
    assert!(rest.concat().contains("Joined the Library"), "{rest:?}");
}

/// Waits until `fri rules` on `home` shows `rule`.
fn shows_rule(home: &Path, rule: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let shown = text(fri(home, &["rules"]).stdout);
        // Whether the Stores can meet it is said after it.
        if shown.starts_with(&format!("{rule} (cannot be met)\n")) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "never shown on {home:?}: {shown}{}",
            text(fri(home, &["status"]).stdout)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_rule_of_kinds_of_media_and_offsite_counts_reaches_a_third_device_through_the_second() {
    let (a, b, c) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (a_agent, _b_agent) = (start(a.path()), start(b.path()));
    join(a.path(), b.path());
    let set = fri(
        a.path(),
        &["rules", "--copies", "3", "--media", "2", "--offsite", "2"],
    );
    assert!(set.status.success(), "{}", text(set.stderr));
    let rule = "Every Version keeps at least 3 Copies, on 2 kinds of media, 2 of them offsite";
    shows_rule(b.path(), rule);
    // B answers C only once it has caught up with A (ADR 0010).
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = text(fri(b.path(), &["status"]).stdout);
        if status.contains(": last synced 20") && !status.contains("catching up") {
            break;
        }
        assert!(Instant::now() < deadline, "B never caught up: {status}");
        std::thread::sleep(Duration::from_millis(50));
    }

    // With A gone, C can only sync with B.
    drop(a_agent);
    let _c_agent = start(c.path());
    join_through(b.path(), c.path());
    shows_rule(c.path(), rule);
}

/// `fri status` on the Device asked lists who asks to join, without the
/// code, which the user reads on the Device joining; `fri refuse` turns
/// it away, and `fri join` there says so (#164).
#[test]
fn a_device_asking_to_join_is_listed_and_can_be_refused() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_a_agent, _b_agent) = (start(a.path()), start(b.path()));
    assert!(common::init(a.path()).status.success());
    let invite = fri(a.path(), &["invite"]);
    let ticket = after(&text(invite.stdout), "fri join ");
    let mut join = Running(
        fri_command(b.path(), &["join", &ticket])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut shown = String::new();
    let mut lines = BufReader::new(join.0.stdout.take().unwrap()).lines();
    while !shown.contains("Waiting") {
        shown += &lines.next().expect("`fri join` ended early").unwrap();
        shown.push('\n');
    }
    let code = after(&shown, "fri approve ");

    let status = text(fri(a.path(), &["status"]).stdout);
    let asking = (status.lines())
        .find(|l| l.starts_with("Joining:  Device "))
        .unwrap_or_else(|| panic!("{status}"));
    assert!(asking.contains("asks to join"), "{status}");
    assert!(!status.contains(&code), "{status}");
    let device = after(asking, "Joining:  Device ");
    // B shows where its request stands.
    let b_status = text(fri(b.path(), &["status"]).stdout);
    assert!(b_status.contains(&format!("approve {code}")), "{b_status}");

    let refused = fri(a.path(), &["refuse", &device]);
    assert!(refused.status.success(), "{}", text(refused.stderr));
    assert!(text(refused.stdout).contains("Turned away"));
    let ended = join.0.wait().unwrap();
    assert!(!ended.success());
    let mut err = String::new();
    std::io::Read::read_to_string(&mut join.0.stderr.take().unwrap(), &mut err).unwrap();
    assert!(err.contains("refused"), "{err}");
    let b_status = text(fri(b.path(), &["status"]).stdout);
    assert!(b_status.contains("did not go through"), "{b_status}");
}

#[test]
fn approving_a_code_nobody_asked_with_says_so() {
    let a = tempfile::tempdir().unwrap();
    let _agent = start(a.path());
    assert!(common::init(a.path()).status.success());
    let out = fri(a.path(), &["approve", "123-456"]);
    assert!(!out.status.success());
    let err = text(out.stderr);
    assert!(err.contains("no Device is asking to join"), "{err}");
}

#[test]
fn two_devices_with_different_files_at_one_path_are_asked_and_answered() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a_agent, _b_agent) = (start(a.path()), start(b.path()));
    join(a.path(), b.path());
    // One folder both Devices watch, in turn: the same path on each.
    let folder = tempfile::tempdir().unwrap();
    let watched = std::fs::canonicalize(folder.path()).unwrap();
    let saved = watched.join("note.txt");
    std::fs::write(&saved, b"written on A").unwrap();
    let add = |home: &Path| fri(home, &["add", watched.to_str().unwrap()]);
    assert!(add(a.path()).status.success());
    let deadline = Instant::now() + Duration::from_secs(30);
    while !text(fri(b.path(), &["files"]).stdout).contains("note.txt") {
        assert!(Instant::now() < deadline, "B never listed A's File");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(a_agent);
    std::fs::write(&saved, b"written on B, too").unwrap();
    assert!(add(b.path()).status.success());

    let status = text(fri(b.path(), &["status"]).stdout);
    assert!(status.contains("Review:   1 question waiting"), "{status}");
    let review = text(fri(b.path(), &["review"]).stdout);
    assert!(review.contains("1 question waits"), "{review}");
    assert!(
        review.contains(&format!("{} is on two Devices", saved.display())),
        "{review}"
    );
    let id = after(&review, "fri review ");
    let answered = fri(b.path(), &["review", &id, "different"]);
    assert!(answered.status.success(), "{}", text(answered.stderr));
    let shown = text(answered.stdout);
    assert!(shown.contains("note ("), "{shown}");

    let status = text(fri(b.path(), &["status"]).stdout);
    assert!(!status.contains("Review:"), "{status}");
    let review = text(fri(b.path(), &["review"]).stdout);
    assert!(review.contains("Nothing waits"), "{review}");
    let listed = text(fri(b.path(), &["files"]).stdout);
    assert_eq!(listed.matches("note").count(), 2, "{listed}");
    assert!(!fri(b.path(), &["review", &id, "maybe"]).status.success());
}

/// An Agent from before events (ADR 0026), at the same protocol version:
/// it answers `subscribe` as an unknown method, and says this Device is
/// still catching up.
fn older_agent(home: &Path) {
    use serde_json::{Value, json};
    use std::io::Write;
    let listener = std::os::unix::net::UnixListener::bind(home.join("agent.sock")).unwrap();
    let protocol = fridrive_protocol::PROTOCOL_VERSION;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            std::thread::spawn(move || {
                let mut out = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines() {
                    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    let id = request["id"].clone();
                    let result = match request["method"].as_str().unwrap() {
                        "hello" => json!({"protocol": protocol}),
                        "join" => json!({"code": "123-456"}),
                        "join_finish" => Value::Null,
                        "status" => json!({
                            "protocol": protocol,
                            "devices": 2, "files": 0, "versions": 0, "health": "ok",
                            "syncs": [{"device": "ab".repeat(32), "catching_up": true}],
                        }),
                        _ => {
                            let error = json!({"code": -32601, "message": "unknown method"});
                            let reply = json!({"jsonrpc": "2.0", "id": id, "error": error});
                            writeln!(out, "{reply}").unwrap();
                            continue;
                        }
                    };
                    let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                    writeln!(out, "{reply}").unwrap();
                }
            });
        }
    });
}

#[test]
fn fri_join_against_an_agent_without_events_says_where_the_rule_shows() {
    let home = tempfile::tempdir().unwrap();
    older_agent(home.path());
    let out = fri(home.path(), &["join", "fri-ticket"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let stdout = text(out.stdout);
    assert!(
        stdout.contains("`fri rules` shows the Library's Rule once this Device has caught up."),
        "{stdout}"
    );
    assert_eq!(text(out.stderr), "");
}

/// The whole key of the Device other than `home`'s own, as `fri devices`
/// on `home` lists it, once it is listed.
fn other_device(home: &Path) -> Option<String> {
    let listed = text(fri(home, &["devices"]).stdout);
    let mut this = false;
    for line in listed.lines() {
        if !line.starts_with(' ') {
            this = line.ends_with("(this Device)");
        } else if let Some(key) = line.strip_prefix("  key:    ")
            && !this
        {
            return Some(key.to_owned());
        }
    }
    None
}

/// Removing a Device, or retiring a Store with the only Copy of a Version,
/// is for good: `fri` names what goes and asks for a yes, takes no start of
/// a key shorter than it shows, and with no terminal to ask at goes ahead
/// only with --yes (#223).
#[test]
fn removing_a_device_or_a_stores_only_copies_asks_for_a_yes() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let [a, b, watched, disk] = ["a", "b", "watched", "disk"].map(|n| root.join(n));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    let wait = [("FRIDRIVE_PACK_WAIT_MS", "0")];
    let (_a_agent, _b_agent) = (start_with(&a, &wait), start_with(&b, &wait));
    join(&a, &b);
    // A keeps the Version's Copies in its Vault and on its disk.
    let disk = disk.to_str().unwrap();
    for args in [
        &["store", "add", "--same-disk", disk][..],
        &["rules", "--copies", "2"],
        &["add", watched.to_str().unwrap()],
    ] {
        let out = fri(&a, args);
        assert!(out.status.success(), "{}", text(out.stderr));
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = text(fri(&b, &["status"]).stdout);
        let on_disk = (status.lines()).find(|l| l.trim_start().starts_with(&format!("{disk} ")));
        if status.contains("(met)")
            && status.contains("Versions: 1\n")
            && on_disk.is_some_and(|l| l.contains("last Copy"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "B never saw both Copies: {status}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let a_key = other_device(&b).expect("A listed on B");

    let out = fri(&b, &["devices", "remove", &a_key[..7]]);
    assert!(!out.status.success());
    let why = text(out.stderr);
    assert!(why.contains("at least 8 characters"), "{why}");
    let out = fri_command(&b, &["devices", "remove", &a_key[..8]])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let why = text(out.stderr);
    assert!(why.contains(&format!("(key {})", &a_key[..8])), "{why}");
    assert!(why.contains("not a terminal"), "{why}");
    assert!(why.contains("--yes"), "{why}");
    assert_eq!(other_device(&b).as_deref(), Some(a_key.as_str()));
    let out = fri(&b, &["devices", "remove", "--yes", &a_key[..8]]);
    assert!(out.status.success(), "{}", text(out.stderr));
    // With --yes nothing is asked, and what it does not do is said after.
    let asked = text(out.stderr);
    assert!(!asked.contains("lock it out"), "{asked}");
    let said = text(out.stdout);
    assert!(said.contains(&format!("Removed Device {a_key}")), "{said}");
    assert!(
        said.ends_with(
            "\nIt still holds the Library's key. If it was lost or stolen, end its Proton \
             Drive session in your Proton account's settings.\n"
        ),
        "{said}"
    );
    assert_eq!(other_device(&b), None);

    // A's Vault is gone with it: the disk holds the Version's only Copy.
    let out = fri_command(&b, &["store", "remove", "--lost", disk])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let why = text(out.stderr);
    assert!(why.contains("loses 1 Versions for good"), "{why}");
    assert!(
        why.contains(&format!("{disk} (of Device {}", &a_key[..8])),
        "{why}"
    );
    assert!(why.contains("not a terminal"), "{why}");
    let out = fri(&b, &["store", "remove", "--lost", "--yes", disk]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    assert!(
        said.contains("1 Versions had their only Copy there"),
        "{said}"
    );
}

/// A Device that joins again in its own place reaches none of the Stores
/// it did, so `fri join` ends with how to add each again.
#[test]
fn a_device_joining_again_is_told_to_add_its_stores_again() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let [a, b, disk] = ["a", "b", "disk"].map(|n| root.join(n));
    std::fs::create_dir(&disk).unwrap();
    let env = [
        ("FRIDRIVE_SYNC_MS", "200"),
        ("FRIDRIVE_CATALOG_WAIT_MS", "0"),
    ];
    let _a_agent = start_with(&a, &env);
    let b_agent = start_with(&b, &env);
    join(&a, &b);
    let disk = disk.to_str().unwrap();
    let out = fri(&b, &["store", "add", "--same-disk", disk]);
    assert!(out.status.success(), "{}", text(out.stderr));
    drop(b_agent);
    // B goes on after a backup of its Catalog, which is then put back.
    let catalog = ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"];
    let kept = catalog.map(|name| std::fs::read(b.join(name)).ok());
    let b_agent = start_with(&b, &env);
    let out = fri(&b, &["rules", "--copies", "5"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    shows_rule(&a, "Every Version keeps at least 5 Copies");
    drop(b_agent);
    for (name, kept) in catalog.iter().zip(kept) {
        let _ = std::fs::remove_file(b.join(name));
        if let Some(kept) = kept {
            std::fs::write(b.join(name), kept).unwrap();
        }
    }
    let _b_agent = start_with(&b, &env);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !text(fri(&b, &["status"]).stdout).contains("Health:   stopped") {
        assert!(Instant::now() < deadline, "B never stopped");
        std::thread::sleep(Duration::from_millis(50));
    }

    let ticket = after(&text(fri(&a, &["invite"]).stdout), "fri join ");
    let mut join = Running(
        fri_command(&b, &["join", &ticket])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut shown = String::new();
    let mut lines = BufReader::new(join.0.stdout.take().unwrap()).lines();
    while !shown.contains("Waiting") {
        shown += &lines.next().expect("`fri join` ended early").unwrap();
        shown.push('\n');
    }
    let code = after(&shown, "fri approve ");
    let old = after(&shown, "--replacing ");
    let approve = fri(&a, &["approve", &code, "--replacing", &old]);
    assert!(approve.status.success(), "{}", text(approve.stderr));
    let rest: Vec<String> = lines.map(Result::unwrap).collect();
    assert!(join.0.wait().unwrap().success());
    let add = format!("  fri store add --same-disk {disk}");
    assert_eq!(
        rest[rest.len() - 2..],
        [
            "The Stores this Device reached before do not count until it adds them again:",
            add.as_str(),
        ],
        "{rest:#?}"
    );
    // As it says: on A they count for nothing, until B adds them.
    let status = text(fri(&a, &["status"]).stdout);
    assert!(status.contains("its Device was removed"), "{status}");
    let out = fri(&b, &["store", "add", "--same-disk", disk]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let status = text(fri(&b, &["status"]).stdout);
    assert!(!status.contains("its Device was removed"), "{status}");
}
