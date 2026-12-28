//! `fri` against a real Agent, and without one.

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
    start_with(home, &[])
}

/// `start`, with more of the Agent's environment. It syncs with other
/// Devices often, and sees the folder `disk` beside its home as a disk of
/// its own, as an external drive is, unless `env` says otherwise.
fn start_with(home: &Path, env: &[(&str, &Path)]) -> RunningAgent {
    let agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_TEST_DISKS", home.with_file_name("disk"))
            .envs(env.iter().copied())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .env("FRIDRIVE_CHECK_MS", "100")
            .env("FRIDRIVE_PROTON_CHECK_MS", "100")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_SYNC_MS", "200")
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
fn status_without_an_agent_says_how_to_run_it_and_where_its_log_is() {
    let home = tempfile::tempdir().unwrap();
    let out = fri(home.path(), &["status"]);
    assert!(!out.status.success());
    let err = text(out.stderr);
    let log = if cfg!(target_os = "macos") {
        "~/Library/Logs/fridrive-agent.log"
    } else {
        "journalctl --user -u fridrive-agent -e"
    };
    assert_eq!(
        err,
        format!(
            "fri: the FriDrive Agent is not running (no socket at {}).
  To run it now and at every login: fri service install
  If it should be running, its log says why it is not:
    {log}
",
            home.path().join("agent.sock").display()
        )
    );
}

#[test]
fn init_prints_the_phrase_once_with_a_warning() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());

    let out = common::init(home.path());
    assert!(out.status.success(), "{}", text(out.stderr));
    let shown = text(out.stdout);
    assert!(shown.contains("24. "), "{shown}");
    assert!(shown.contains("cannot be recovered"), "{shown}");

    let status = text(fri(home.path(), &["status"]).stdout);
    assert!(status.contains("Devices:  1"), "{status}");
    assert!(status.contains("Health:   ok"), "{status}");
}

#[test]
fn fri_devices_shows_each_device_by_name_and_renames_it() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    assert!(common::init(home.path()).status.success());
    let key = device_of(home.path());

    let renamed = fri(home.path(), &["devices", "rename", &key, "Spare", "laptop"]);
    assert!(renamed.status.success(), "{}", text(renamed.stderr));
    assert!(text(renamed.stdout).contains("is named Spare laptop"));
    let listed = text(fri(home.path(), &["devices"]).stdout);
    assert!(
        listed.starts_with("Spare laptop (this Device)\n  key:    "),
        "{listed}"
    );
    assert!(listed.contains("  runs:   "), "{listed}");
    assert!(listed.contains("  Stores: 1\n"), "{listed}");

    let blank = fri(home.path(), &["devices", "rename", &key, " "]);
    assert!(!blank.status.success());
    let said = text(blank.stderr);
    assert!(said.contains("cannot be empty"), "{said}");
}

#[test]
fn fri_week_shows_what_was_kept_day_by_day() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    let out = text(fri(&home, &["week"]).stdout);
    assert_eq!(out, "Nothing was kept today or in the six days before.\n");

    let watched = std::fs::canonicalize(root.path()).unwrap().join("watched");
    std::fs::create_dir(&watched).unwrap();
    std::fs::write(watched.join("plan.odt"), "x").unwrap();
    add(&home, &watched);
    let out = text(fri(&home, &["week"]).stdout);
    let done = "1 Version of 1 File kept, 1 File added";
    assert!(
        out.starts_with(&format!("Today and in the six days before: {done}.\n  20")),
        "{out}"
    );
    assert!(
        out.ends_with(&format!(
            "  {done}: {}\n",
            watched.join("plan.odt").display()
        )),
        "{out}"
    );
}

#[test]
fn fri_files_lists_the_newest_first_when_asked() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    let newest = |more: &[&str]| text(fri(&home, &[&["files", "--newest"], more].concat()).stdout);
    assert_eq!(newest(&[]), "No Files yet\n");

    let watched = std::fs::canonicalize(root.path()).unwrap().join("watched");
    std::fs::create_dir(&watched).unwrap();
    std::fs::write(watched.join("a.txt"), "x").unwrap();
    add(&home, &watched);
    std::fs::write(watched.join("b.txt"), "xy").unwrap();
    let line = |name: &str, size| format!("{size:>12} bytes  {}\n", watched.join(name).display());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let out = loop {
        let out = newest(&[]);
        if out.lines().count() == 2 {
            break out;
        }
        assert!(std::time::Instant::now() < deadline, "{out}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let (first, second) = out.split_at(out.find('\n').unwrap() + 1);
    assert!(first.starts_with("20"), "when it changed: {out}");
    assert!(first.ends_with(&line("b.txt", 2)), "{out}");
    assert!(second.ends_with(&line("a.txt", 1)), "{out}");
    assert_eq!(newest(&["A.TXT"]), second);
    assert_eq!(newest(&["zz"]), "No File's path holds \"zz\"\n");
    // By path without it.
    let by_path = [line("a.txt", 1), line("b.txt", 2)].concat();
    assert_eq!(text(fri(&home, &["files"]).stdout), by_path);
}

#[test]
fn a_second_init_refuses() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    assert!(common::init(home.path()).status.success());

    let again = fri(home.path(), &["init"]);
    assert!(!again.status.success());
    assert!(again.stdout.is_empty(), "no phrase may be shown again");
    assert!(text(again.stderr).contains("already has a Library"));
}

#[test]
fn init_asks_again_for_a_word_typed_wrong() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    let mut asked = Vec::new();
    let out = common::init_typing(home.path(), |phrase, check| {
        asked = check.to_vec();
        let word = |p: u32| phrase[p as usize - 1].clone();
        // The second word wrong, then right when asked again.
        format!(
            "{}\nnot-a-word\n{}\n{}\n",
            word(check[0]),
            word(check[2]),
            word(check[1])
        )
    });
    assert!(out.status.success(), "{}", text(out.stderr));
    let shown = text(out.stdout);
    assert_eq!(asked.len(), 3);
    assert!(
        shown.contains(&format!("Type word {} again.", asked[1])),
        "{shown}"
    );
    assert!(!common::init(home.path()).status.success());
}

#[test]
fn init_asks_for_new_words_when_another_init_came_meanwhile() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    let mut now_asked = Vec::new();
    let out = common::init_typing(home.path(), |phrase, check| {
        // Another `fri init`, stopped before typing, asks for others.
        now_asked = loop {
            let other = text(fri(home.path(), &["init"]).stdout);
            let line = other.lines().find(|l| l.starts_with("To check")).unwrap();
            let asked: Vec<u32> = line
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|n| n.parse().ok())
                .collect();
            if !asked.iter().all(|p| check.contains(p)) {
                break asked;
            }
        };
        let word = |p: &u32| format!("{}\n", phrase[*p as usize - 1]);
        let mut typed: String = check.iter().map(word).collect();
        // Then the words it now asks for that were not typed already.
        typed.extend(now_asked.iter().filter(|p| !check.contains(p)).map(word));
        typed
    });
    assert!(out.status.success(), "{}", text(out.stderr));
    let shown = text(out.stdout);
    assert!(shown.contains("\nNow type word"), "{shown}");
    assert!(!shown.contains("again."), "{shown}");
}

#[test]
fn init_stopped_before_the_words_are_typed_shows_the_phrase_again() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    let first = common::init_typing(home.path(), |_, _| String::new());
    assert!(!first.status.success());
    assert!(text(first.stderr.clone()).contains("not confirmed"));

    let again = common::init(home.path());
    assert!(again.status.success(), "{}", text(again.stderr));
    let phrase = |out: &Output| -> Vec<String> {
        text(out.stdout.clone())
            .lines()
            .filter(|l| l.trim_start().starts_with(|c: char| c.is_ascii_digit()))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(phrase(&first), phrase(&again));
    assert_eq!(phrase(&first).len(), 4);
}

#[test]
fn status_lists_files_below_their_minimum_until_the_rule_is_met() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (root.join("home"), root.join("watched"), root.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    // The disk is on the Vault's disk, as every folder of a test is.
    let _agent = start_with(&home, &[("FRIDRIVE_TEST_DISKS", Path::new(""))]);
    assert!(common::init(&home).status.success());
    assert!(
        fri(&home, &["add", watched.to_str().unwrap()])
            .status
            .success()
    );

    // Only the Vault holds a Copy, and the Library has no other Store: the
    // Rule cannot be met, and no File is listed.
    assert!(fri(&home, &["rules", "--copies", "2"]).status.success());
    let status = text(fri(&home, &["status"]).stdout);
    assert!(
        status.contains("at least 2 Copies (cannot be met)\n"),
        "{status}"
    );
    assert!(!status.contains("tax.pdf"), "{status}");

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
        status.contains("  this Device's Vault (Device disk): last Copy 20"),
        "{status}"
    );
    // Added with --same-disk: a Device disk, as the Vault is, since it is
    // lost with it, and this Device, which reaches it, says why (#193).
    let disk_shown = format!("  {} (local disk, Device disk)", disk.display());
    assert!(
        status.contains(&format!(
            "{disk_shown}, on this Device's own disk: last Copy 20"
        )),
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

/// Waits until `fri status` on `home` shows what `done` takes, and returns
/// it.
fn status_until(home: &Path, what: &str, done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = text(fri(home, &["status"]).stdout);
        if done(&status) {
            return status;
        }
        assert!(Instant::now() < deadline, "{what}: {status}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A fake Proton Drive account, signed in, and a CLI that reaches it,
/// standing in for `proton-drive`: no test reaches a real account.
fn proton_account(root: &Path) -> (PathBuf, PathBuf) {
    let account = root.join("account");
    let cli = account.join("proton-drive");
    std::fs::create_dir(&account).unwrap();
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/tests/fake-proton-drive");
    std::os::unix::fs::symlink(fake, &cli).unwrap();
    std::fs::write(account.join("signed-in"), b"").unwrap();
    (account, cli)
}

/// `fri store add --proton` on `home`, through `cli`.
fn add_proton(home: &Path, cli: &Path) {
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_PROTON_CLI", cli)
        .args(["store", "add", "--proton"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(out.stderr));
}

/// `fri store add --same-disk <disk>` on `home`.
fn add_disk(home: &Path, disk: &Path) {
    let out = fri(
        home,
        &["store", "add", "--same-disk", disk.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
}

/// Takes a disk Store's folder away, leaving its mountpoint empty, as
/// unplugging its drive does.
fn unplug(disk: &Path) {
    std::fs::rename(disk, disk.with_file_name("unplugged")).unwrap();
    std::fs::create_dir(disk).unwrap();
}

fn add(home: &Path, watched: &Path) {
    let out = fri(home, &["add", watched.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(out.stderr));
}

fn rules(home: &Path, args: &[&str]) {
    let out = fri(home, &[&["rules"], args].concat());
    assert!(out.status.success(), "{}", text(out.stderr));
}

#[test]
fn status_lists_each_short_part_of_a_file_and_each_stores_kind_of_media() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (root.join("home"), root.join("watched"), root.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    let (account, cli) = proton_account(&root);
    let _agent = start_with(&home, &[("FRIDRIVE_PROTON_CLI", &cli)]);
    assert!(common::init(&home).status.success());
    add_disk(&home, &disk);
    add_proton(&home, &cli);

    // Both Stores out of reach: the File stays in the Vault alone, though
    // the Stores could meet the Rule.
    unplug(&disk);
    std::fs::write(account.join("offline"), b"").unwrap();
    rules(&home, &["--copies", "3", "--media", "2", "--offsite", "1"]);
    add(&home, &watched);
    let status = status_until(&home, "the File is not listed", |s| s.contains("tax.pdf"));
    assert!(
        status.contains(
            "Rule:     Every Version keeps at least 3 Copies, on 2 kinds of media, \
             1 of them offsite (short for 1 File)\n"
        ),
        "{status}"
    );
    let tax = watched.join("tax.pdf");
    assert!(
        status.contains(&format!(
            "  {}: 1 of 3 Copies; 1 of 2 kinds of media; 0 of 1 offsite\n",
            tax.display()
        )),
        "{status}"
    );

    // Each Store line names its kind of media, and offsite when it is.
    assert!(
        status.contains("\n  this Device's Vault (Device disk): "),
        "{status}"
    );
    assert!(
        status.contains(&format!(
            "\n  {} (local disk, external disk): ",
            disk.display()
        )),
        "{status}"
    );
    assert!(
        status.contains("\n  /my-files/FriDrive (Proton Drive, cloud, offsite): "),
        "{status}"
    );
}

#[test]
fn status_lists_the_first_files_short_and_fri_rules_lists_them_all() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (root.join("home"), root.join("watched"), root.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    for i in 0..7 {
        std::fs::write(watched.join(format!("file {i}.txt")), format!("{i}")).unwrap();
    }
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    add_disk(&home, &disk);
    // The disk out of reach: the Files stay in the Vault alone, though the
    // Stores could meet the Rule.
    unplug(&disk);
    rules(&home, &["--copies", "2"]);
    add(&home, &watched);
    let status = status_until(&home, "not every File is short", |s| {
        s.contains("(short for 7 Files)")
    });
    assert!(
        status.contains("  and 2 more; `fri rules` lists them all\n"),
        "{status}"
    );

    let shown = text(fri(&home, &["rules"]).stdout);
    assert!(
        shown.starts_with("Every Version keeps at least 2 Copies (short for 7 Files)\n"),
        "{shown}"
    );
    for i in 0..7 {
        let file = watched.join(format!("file {i}.txt"));
        let line = format!("  {}: 1 of 2 Copies\n", file.display());
        assert!(shown.contains(&line), "{shown}");
    }
    assert!(!shown.contains("more"), "{shown}");
}

/// An Agent from before `short_files` (ADR 0026, point 16), at the same
/// protocol version: `status` lists 2 of 3 Files short.
fn agent_before_short_files(home: &Path) {
    use serde_json::json;
    let short =
        |name: &str| json!({"path": format!("/w/{name}"), "copies": 1, "media": 1, "offsite": 0});
    fake_agent(
        home,
        json!({
            "health": "ok",
            "rule": {"min_copies": 2, "media": 1, "offsite": 0},
            "files_short": 3, "short": [short("a"), short("b")],
        }),
    );
}

/// An Agent at this protocol version whose `status` replies with
/// `fields`, beside 1 Device and 3 Files of 3 Versions, and that answers
/// any other call as an unknown method.
fn fake_agent(home: &Path, fields: serde_json::Value) {
    fake_agent_answering(home, fields, serde_json::json!({}));
}

/// `fake_agent`, that answers each call named in `answers` with the
/// replies listed for it, `{"result": …}` or `{"error": …}`, one a call
/// in turn.
fn fake_agent_answering(home: &Path, fields: serde_json::Value, answers: serde_json::Value) {
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};
    let listener = std::os::unix::net::UnixListener::bind(home.join("agent.sock")).unwrap();
    let protocol = fridrive_protocol::PROTOCOL_VERSION;
    let mut status = json!({"protocol": protocol, "devices": 1, "files": 3, "versions": 3});
    status
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    let answers = std::sync::Arc::new(std::sync::Mutex::new(answers));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            let status = status.clone();
            let answers = answers.clone();
            std::thread::spawn(move || {
                let mut out = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines() {
                    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    let id = request["id"].clone();
                    let method = request["method"].as_str().unwrap();
                    let answer = (answers.lock().unwrap().get_mut(method))
                        .and_then(Value::as_array_mut)
                        .filter(|a| !a.is_empty())
                        .map(|a| a.remove(0));
                    if let Some(Value::Object(mut answer)) = answer {
                        answer.insert("jsonrpc".into(), json!("2.0"));
                        answer.insert("id".into(), id);
                        writeln!(out, "{}", Value::Object(answer)).unwrap();
                        continue;
                    }
                    let reply = match method {
                        "hello" => {
                            json!({"jsonrpc": "2.0", "id": id, "result": {"protocol": protocol}})
                        }
                        "status" => json!({"jsonrpc": "2.0", "id": id, "result": status}),
                        _ => {
                            let error = json!({"code": -32601, "message": "unknown method"});
                            json!({"jsonrpc": "2.0", "id": id, "error": error})
                        }
                    };
                    writeln!(out, "{reply}").unwrap();
                }
            });
        }
    });
}

#[test]
fn fri_rules_against_an_agent_before_short_files_lists_what_status_does() {
    let home = tempfile::tempdir().unwrap();
    agent_before_short_files(home.path());
    let out = fri(home.path(), &["rules"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    assert_eq!(
        text(out.stdout),
        "Every Version keeps at least 2 Copies (short for 3 Files)\n  \
         /w/a: 1 of 2 Copies\n  \
         /w/b: 1 of 2 Copies\n  \
         and 1 more, which this Agent can list once it is updated\n"
    );
}

#[test]
fn a_store_kind_media_need_or_health_from_a_newer_agent_is_shown_as_not_known() {
    let home = tempfile::tempdir().unwrap();
    fake_agent(
        home.path(),
        serde_json::json!({
            "health": "melting",
            "rule": {"min_copies": 3, "media": 3, "offsite": 0},
            "stores": [
                {"id": "a1b2c3d4e5f6", "kind": "tape", "reel": 7, "media": "tape"},
                {"id": "f6e5d4c3b2a1", "kind": "vault", "media": "device_disk"},
            ],
            "unmeetable": {"stores": 2, "media": ["device_disk", "tape"], "offsite": 0,
                           "needs": [{"devices": 1}, {"stores": 1}],
                           "ways": [[], [{"step": "add_store"}]]},
        }),
    );
    let out = fri(home.path(), &["status"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let shown = text(out.stdout);
    assert!(
        shown.contains("Health:   not known to this `fri`: update FriDrive here to see it\n"),
        "{shown}"
    );
    assert!(
        shown.contains(
            "  Store a1b2c3d4 of a kind this `fri` does not know (unknown media): no Copies yet\n"
        ),
        "{shown}"
    );
    assert!(
        shown.contains("of 2 kinds of media (Device disk, unknown media); the Rule asks for 3"),
        "{shown}"
    );
    assert!(
        shown.contains(
            "  The Rule also needs something this `fri` does not know: update FriDrive here \
             to see what\n"
        ),
        "{shown}"
    );
    assert!(
        shown.contains("  Add an external disk: fri store add <folder>\n"),
        "{shown}"
    );
}

#[test]
fn fri_store_remove_names_a_store_of_a_kind_it_does_not_know_by_its_id() {
    use serde_json::json;
    let home = tempfile::tempdir().unwrap();
    let only_copies = json!({"code": -32000, "message": "the Store holds the only Copy of 2 Versions",
                             "data": {"reason": "only_copies", "store": "a1b2c3d4e5f6", "versions": 2}});
    let removed = json!({"result": {"store": {"kind": "tape", "reel": 7}, "copies_lost": 4,
                                    "versions_lost": 2}});
    fake_agent_answering(
        home.path(),
        json!({
            "health": "ok",
            "stores": [{"id": "a1b2c3d4e5f6", "kind": "tape", "reel": 7, "media": "tape",
                        "device": "0123456789abcdef"}],
        }),
        json!({"remove_store": [{"error": only_copies}, {"error": only_copies}, removed]}),
    );

    // Asked with no terminal, the refusal names it as `status` does.
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home.path())
        .args(["store", "remove", "--lost", "a1b2c3d4"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let why = text(out.stderr);
    assert!(
        why.contains(
            "retiring Store a1b2c3d4 of a kind this `fri` does not know (of Device 01234567) \
             loses 2 Versions for good"
        ),
        "{why}"
    );

    let out = fri(
        home.path(),
        &["store", "remove", "--lost", "--yes", "a1b2c3d4"],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    assert!(
        said.starts_with(
            "Retired Store a1b2c3d4 of a kind this `fri` does not know: its 4 Copies no longer \
             count"
        ),
        "{said}"
    );
    assert!(!said.contains("Store a Store"), "{said}");
}

#[test]
fn fri_store_remove_shortens_only_an_id_for_a_store_of_a_kind_it_does_not_know() {
    use serde_json::json;
    let home = tempfile::tempdir().unwrap();
    let removed = json!({"result": {"store": {"kind": "tape", "reel": 7}, "copies_lost": 4}});
    // Without the Store's id, as an older Agent might refuse.
    let only_copies = json!({"error": {"code": -32000, "message": "the Store holds the only Copy of 2 Versions",
                                       "data": {"reason": "only_copies", "versions": 2}}});
    fake_agent_answering(
        home.path(),
        json!({"health": "ok"}),
        json!({"remove_store": [removed, removed, only_copies, removed]}),
    );
    let retired = |args: &[&str]| {
        let out = fri(home.path(), args);
        assert!(out.status.success(), "{}", text(out.stderr));
        text(out.stdout)
    };

    let said = retired(&["store", "remove", "/mnt/tapes/reel7"]);
    assert!(
        said.starts_with(
            "Retired the Store /mnt/tapes/reel7, of a kind this `fri` does not know: its 4 \
             Copies"
        ),
        "{said}"
    );
    let said = retired(&["store", "remove", "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d"]);
    assert!(
        said.starts_with("Retired Store a1b2c3d4 of a kind this `fri` does not know: its 4 Copies"),
        "{said}"
    );
    let said = retired(&["store", "remove", "--lost", "--yes", "/mnt/tapes/reel7"]);
    assert!(
        said.starts_with(
            "Retired the Store /mnt/tapes/reel7, of a kind this `fri` does not know: its 4 \
             Copies"
        ),
        "{said}"
    );
}

#[test]
fn with_only_a_vault_status_says_once_the_rule_cannot_be_met_and_what_to_add() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched) = (root.join("home"), root.join("watched"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    add(&home, &watched);
    rules(&home, &["--copies", "2", "--media", "2"]);

    let status = text(fri(&home, &["status"]).stdout);
    assert_eq!(status.matches("cannot be met").count(), 1, "{status}");
    assert!(
        status.contains(
            "Rule:     Every Version keeps at least 2 Copies, on 2 kinds of media \
             (cannot be met)\n"
        ),
        "{status}"
    );
    assert!(
        status.contains(
            "  The Library's Stores are of 1 kind of media (Device disk); \
             the Rule asks for 2.\n"
        ),
        "{status}"
    );
    assert!(
        status.contains("an external disk: fri store add <folder>\n"),
        "{status}"
    );
    assert!(
        status.contains("an offsite Store: fri store add --proton\n"),
        "{status}"
    );
    assert!(!status.contains("tax.pdf"), "no File is listed: {status}");
}

/// Joins the Device with home `b` to the Library of `a`, through `a`;
/// returns what `fri join` said once approved.
fn join_through(a: &Path, b: &Path) -> String {
    use std::io::{BufRead, BufReader};
    let after = |out: &str, command: &str| {
        let at = out.find(command).unwrap_or_else(|| panic!("{out}")) + command.len();
        out[at..].split_whitespace().next().unwrap().to_owned()
    };
    let invite = fri(a, &["invite"]);
    assert!(invite.status.success());
    let ticket = after(&text(invite.stdout), "fri join ");
    let mut join = RunningAgent(
        Command::new(env!("CARGO_BIN_EXE_fri"))
            .env("FRIDRIVE_HOME", b)
            .env("FRIDRIVE_LINKS", "direct")
            .args(["join", &ticket])
            .stdout(std::process::Stdio::piped())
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
    assert!(join.0.wait().unwrap().success());
    lines.map(|l| l.unwrap() + "\n").collect()
}

/// The Device of `home` as `fri status` shows it: its key's first 8 digits.
fn device_of(home: &Path) -> String {
    let listed = text(fri(home, &["devices"]).stdout);
    let mut lines = listed.lines();
    lines
        .find(|l| l.ends_with(" (this Device)"))
        .unwrap_or_else(|| panic!("{listed}"));
    let key = lines
        .next()
        .unwrap()
        .trim_start()
        .strip_prefix("key:")
        .unwrap();
    key.trim()[..8].to_owned()
}

#[test]
fn three_devices_show_a_file_short_only_of_media_and_an_offsite_part_none_can_meet() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let [a, b, c, watched, disk, into] =
        ["a", "b", "c", "watched", "disk", "into"].map(|d| root.join(d));
    for dir in [&watched, &disk, &into] {
        std::fs::create_dir(dir).unwrap();
    }
    let tax = watched.join("tax.pdf");
    std::fs::write(&tax, b"first").unwrap();
    let (_account, cli) = proton_account(&root);
    let _a_agent = start_with(&a, &[("FRIDRIVE_PROTON_CLI", &cli)]);
    let (_b_agent, _c_agent) = (start(&b), start(&c));
    assert!(common::init(&a).status.success());
    // Met by the Vault alone, so no Copy goes to B's disk before it is
    // unplugged.
    rules(&a, &["--copies", "1"]);
    join_through(&a, &b);
    join_through(&a, &c);
    add(&a, &watched);

    // Every Vault gets it: three Copies, all on Device disk.
    for home in [&b, &c] {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let got = Command::new(env!("CARGO_BIN_EXE_fri"))
                .env("FRIDRIVE_HOME", home)
                .args(["get", tax.to_str().unwrap()])
                .current_dir(&into)
                .output()
                .unwrap();
            if got.status.success() {
                break;
            }
            assert!(Instant::now() < deadline, "{}", text(got.stderr));
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::remove_file(into.join("tax.pdf")).unwrap();
    }
    // B's disk, which would give a second kind of media, is unplugged.
    add_disk(&b, &disk);
    unplug(&disk);
    status_until(&b, "B never sees its disk unplugged", |s| {
        s.contains("is its disk connected?")
    });
    rules(&a, &["--copies", "3", "--media", "2"]);
    let line = format!(
        "\n  {}: 3 of 3 Copies; 1 of 2 kinds of media\n",
        tax.display()
    );
    let status = status_until(&a, "A never shows the File short of media", |s| {
        s.contains(&line) && s.contains("(local disk, external disk)")
    });
    assert!(status.contains("(short for 1 File)"), "{status}");
    // Other Devices' Stores are listed under their Device.
    let under_b = format!(
        "\n  Device {}:\n    Vault (Device disk): last Copy 20",
        device_of(&b)
    );
    assert!(status.contains(&under_b), "{status}");
    assert!(
        status.contains(&format!(
            "\n    {} (local disk, external disk): ",
            disk.display()
        )),
        "{status}"
    );

    // One offsite Store in the Library, and a Rule asking for two: every
    // Device says the Rule cannot be met.
    add_proton(&a, &cli);
    rules(&a, &["--copies", "3", "--media", "2", "--offsite", "2"]);
    for home in [&a, &b, &c] {
        let status = status_until(home, "the Rule is not shown as unmeetable", |s| {
            s.contains("2 of them offsite (cannot be met)\n")
                && s.contains("(Proton Drive, cloud, offsite)")
        });
        assert!(
            status.contains("  The Library has 1 offsite Store; the Rule asks for 2.\n"),
            "{status}"
        );
        assert!(
            status.contains(
                "an offsite Store in another place or provider: fri store add --proton\n"
            ),
            "{status}"
        );
        assert!(!status.contains("tax.pdf"), "{status}");
    }
}

#[test]
fn a_file_waiting_for_an_asleep_device_names_it_and_when_it_was_last_seen() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let [a, b, c, watched, disk] = ["a", "b", "c", "watched", "disk"].map(|d| root.join(d));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    let _a_agent = start(&a);
    let b_agent = start(&b);
    // C stays awake with only its Vault, a Store of last resort: it does
    // not act while B's disk could.
    let _c_agent = start(&c);
    assert!(common::init(&a).status.success());
    join_through(&a, &b);
    join_through(&a, &c);
    add_disk(&b, &disk);
    rules(&a, &["--copies", "2", "--media", "2"]);
    status_until(&a, "A never learns of B's disk", |s| {
        s.contains("(local disk, external disk)") && s.matches(": last synced 20").count() == 2
    });

    // B sleeps; a File saved on A meanwhile can get its second Copy, on a
    // second kind of media, only through B's disk.
    let b_key = device_of(&b);
    drop(b_agent);
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    add(&a, &watched);
    let line = format!(
        "\n  {}: 1 of 2 Copies; 1 of 2 kinds of media; waits for Device {b_key}, last seen 20",
        watched.join("tax.pdf").display(),
    );
    let status = status_until(&a, "the File never says it waits for B", |s| {
        s.contains(&line)
    });
    // B's Store still counts for what the Rule can have.
    assert!(!status.contains("cannot be met"), "{status}");
    assert!(status.contains("(short for 1 File)"), "{status}");
}

#[test]
fn a_file_whose_copy_waited_a_day_in_a_store_unplugged_for_good_says_where() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let [a, b, watched, disk] = ["a", "b", "watched", "disk"].map(|d| root.join(d));
    for dir in [&watched, &disk] {
        std::fs::create_dir(dir).unwrap();
    }
    // Waiting over 2 seconds counts as waiting a day.
    let day = [("FRIDRIVE_ALERT_MS", Path::new("2000"))];
    let _a_agent = start_with(&a, &day);
    let reach = [day[0], ("FRIDRIVE_REACH_MS", Path::new("100"))];
    let _b_agent = start_with(&b, &reach);
    assert!(common::init(&a).status.success());
    join_through(&a, &b);
    add_disk(&b, &disk);
    rules(&a, &["--copies", "2", "--media", "2"]);
    status_until(&a, "A never learns of B's disk", |s| {
        s.contains("(local disk, external disk)")
    });

    // B stays online, but its disk is gone for good: the File saved on A
    // can get its second kind of media only there.
    unplug(&disk);
    status_until(&b, "B never sees its disk unplugged", |s| {
        s.contains("is its disk connected?")
    });
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    add(&a, &watched);
    let line = format!(
        "1 of 2 kinds of media; its Copy in {} (local disk) on Device {} has waited over a day",
        disk.display(),
        device_of(&b),
    );
    for home in [&a, &b] {
        status_until(home, "the File never says where its Copy waits", |s| {
            s.contains(&line)
        });
    }
}

#[test]
fn an_offsite_store_added_on_a_third_device_lets_the_others_meet_the_default_rule() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let [a, b, c] = ["a", "b", "c"].map(|d| root.join(d));
    let (_account, cli) = proton_account(&root);
    let (_a_agent, _b_agent) = (start(&a), start(&b));
    let _c_agent = start_with(&c, &[("FRIDRIVE_PROTON_CLI", &cli)]);
    assert!(common::init(&a).status.success());
    // `fri join` ends with the Library's Rule and what it still needs.
    let joined = join_through(&a, &b);
    assert!(
        joined.ends_with(
            "Rule: every Version keeps at least 2 Copies, on 2 kinds of media, \
             1 of them offsite.\n\
             The Rule still needs an offsite Store: fri store add --proton\n"
        ),
        "{joined}"
    );
    join_through(&a, &c);
    let rule = "Rule:     Every Version keeps at least 2 Copies, on 2 kinds of media, \
                1 of them offsite";
    status_until(&a, "A never says the Rule cannot be met", |s| {
        s.contains(&format!("{rule} (cannot be met)\n"))
    });

    add_proton(&c, &cli);
    for home in [&a, &b] {
        let status = status_until(home, "the offsite Store never lets it meet the Rule", |s| {
            s.contains("(Proton Drive, cloud, offsite)") && s.contains(&format!("{rule} (met)\n"))
        });
        assert!(!status.contains("Alert:"), "{status}");
    }
}

#[test]
fn a_library_made_without_a_rule_keeps_none_and_status_suggests_the_default() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let agent = start(&home);
    assert!(common::init(&home).status.success());
    assert!(fri(&home, &["rules", "--copies", "3"]).status.success());
    drop(agent);

    // A Library with a Rule keeps it as it is.
    let agent = start(&home);
    let shown = text(fri(&home, &["rules"]).stdout);
    assert!(
        shown.starts_with("Every Version keeps at least 3 Copies (cannot be met)\n"),
        "{shown}"
    );
    drop(agent);

    // A Library `fri init` made before a new one started with a Rule: the
    // fixture is one, made by FriDrive at 7194452 and left as it was.
    let home = root.path().join("old");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/library-without-a-rule");
    copy_dir(&fixture, &home);
    for _ in 0..2 {
        let _agent = start(&home);
        let suggested = "No Rule set; to keep every Version on 2 kinds of media, \
                         1 of them offsite: fri rules --copies 2 --media 2 --offsite 1";
        let status = text(fri(&home, &["status"]).stdout);
        assert!(
            status.contains(&format!("Rule:     {suggested}\n")),
            "{status}"
        );
        assert!(!status.contains("Alert:"), "{status}");
        assert_eq!(
            text(fri(&home, &["rules"]).stdout),
            format!("{suggested}\n")
        );
    }
}

/// Copies the folder `from` to `to`, its keys readable only by the user,
/// as the Agent writes them.
fn copy_dir(from: &Path, to: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
}

#[test]
fn a_takeover_file_that_cannot_be_read_is_said_with_what_to_do() {
    let home = tempfile::tempdir().unwrap();
    let _agent = start(home.path());
    assert!(common::init(home.path()).status.success());
    let file = home.path().join("takeover");
    std::fs::write(&file, b"{").unwrap();

    let shown = text(fri(home.path(), &["status"]).stdout);
    assert!(
        shown.contains("Health:   a file of the Agent cannot be read\n"),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("  {} cannot be read. ", file.display())),
        "{shown}"
    );
    let steps = [
        "Leave it there",
        "fri join <ticket>",
        "If that Device has itself stopped",
        "fri devices remove",
        "fri store add --proton",
        "move the file",
    ];
    let at = steps.map(|s| shown.find(s).unwrap_or_else(|| panic!("{s}: {shown}")));
    assert!(at.is_sorted(), "{shown}");

    let refused = fri(home.path(), &["approve", "123-456"]);
    assert!(!refused.status.success());
    let err = text(refused.stderr);
    assert!(err.contains("`fri status` says what to do"), "{err}");
}

#[test]
fn fri_join_with_a_takeover_that_cannot_be_read_says_what_is_left() {
    let root = tempfile::tempdir().unwrap();
    let (a, b) = (root.path().join("a"), root.path().join("b"));
    let (_a_agent, _b_agent) = (start(&a), start(&b));
    assert!(common::init(&a).status.success());
    join_through(&a, &b);
    std::fs::write(b.join("takeover"), b"{").unwrap();
    let said = join_through(&a, &b);
    assert!(said.contains("Approved. The two Devices sync"), "{said}");
}

/// A watched folder gone missing is said with the command that adds it
/// again, though the Agent names none (ADR 0026).
#[test]
fn a_missing_watched_folder_is_said_with_the_command_that_adds_it_again() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched) = (root.join("home"), root.join("watched"));
    std::fs::create_dir(&watched).unwrap();
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    add(&home, &watched);

    std::fs::rename(&watched, root.join("away")).unwrap();
    let shown = status_until(&home, "the folder is shown missing", |s| {
        s.contains("is missing")
    });
    assert!(
        shown.contains(&format!(
            "  {0} is missing, or another disk is there; if it is the right one, run \
             `fri add {0}` again\n",
            watched.display()
        )),
        "{shown}"
    );
}

#[test]
fn status_says_versions_let_go_take_space_until_every_other_device_syncs_and_the_wait_is_over() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (a, b, clock) = (root.join("a"), root.join("b"), root.join("clock"));
    std::fs::write(&clock, "0").unwrap();
    let (a_agent, b_agent) = (start(&a), start(&b));
    assert!(common::init(&a).status.success());
    join_through(&a, &b);
    let b_key = device_of(&b);
    drop((a_agent, b_agent));
    // A Version let go some of whose chunks only a pin kept, as forgetting
    // it on a Vault from before #167 leaves (ADR 0027).
    let index = rusqlite::Connection::open(a.join("vault").join("index.sqlite")).unwrap();
    (index.execute(
        "INSERT INTO pin_held (version) VALUES (?1)",
        [&[7u8; 16][..]],
    ))
    .unwrap();
    drop(index);

    // B is offline: it has not shown A's Catalog whole.
    let _a_agent = start_with(&a, &[("FRIDRIVE_TEST_CLOCK_FILE", &clock)]);
    let waiting = format!(
        "\nSpace:    1 Version let go still takes space in the Vault: waiting for Device \
         {b_key} to sync with this one\n"
    );
    status_until(&a, "A never says it waits on B", |s| s.contains(&waiting));
    // Once A asks B to sync, B's answer shows it whole: the space waits
    // the old chunk wait, a day here.
    for bad in ["0", "3651", "soon"] {
        let refused = fri(&a, &["old-chunks", bad]);
        assert!(!refused.status.success());
        assert!(
            text(refused.stderr).contains("a number of days from 1 to 3650, or `never`"),
            "{bad}"
        );
    }
    let set = fri(&a, &["old-chunks", "1"]);
    assert!(set.status.success(), "{}", text(set.stderr));
    assert_eq!(
        text(set.stdout),
        "Old chunks are freed 1 day after every Catalog is shown to hold this Device's \
         changes.\n"
    );
    let _b_agent = start(&b);
    status_until(&a, "B's sync never shows A's Catalog whole", |s| {
        s.contains("Devices:  2")
            && s.contains("\nSpace:    1 Version let go still takes space in the Vault: freed ")
            && s.contains(", once the wait `fri old-chunks` sets is over\n")
    });
    // A day later, it goes.
    std::fs::write(&clock, (24 * 60 * 60 * 1000 + 60_000).to_string()).unwrap();
    status_until(&a, "the space is never freed once the wait is over", |s| {
        !s.contains("Space:")
    });
    let shown = fri(&a, &["old-chunks"]);
    assert!(text(shown.stdout).starts_with("Old chunks are freed 1 day after"));
}

#[test]
fn status_says_a_devices_changes_are_held_back_until_they_are_taken_in() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    let (a_clock, b_clock) = (root.join("a-clock"), root.join("b-clock"));
    std::fs::write(&a_clock, "0").unwrap();
    std::fs::write(&b_clock, "0").unwrap();
    let a_agent = start_with(&a, &[("FRIDRIVE_TEST_CLOCK_FILE", &a_clock)]);
    let _b_agent = start_with(&b, &[("FRIDRIVE_TEST_CLOCK_FILE", &b_clock)]);
    assert!(common::init(&a).status.success());
    join_through(&a, &b);
    let a_key = device_of(&a);
    status_until(&b, "B never syncs with A", |s| s.contains("last synced"));

    // A's clock runs two hours ahead, so B holds back its next change.
    std::fs::write(&a_clock, (2 * 60 * 60 * 1000).to_string()).unwrap();
    rules(&a, &["--copies", "1"]);
    let held = format!(
        "\n    changes from Device {a_key} are held back, as they are dated more than an \
         hour ahead of this Device's clock: check the clock on both Devices. If this one \
         is behind, set it right; if that one was ahead, set it right too, and the \
         changes it already made are taken in once this clock reaches their time\n"
    );
    status_until(&b, "B never says it holds back A's changes", |s| {
        s.contains(&held)
    });
    let devices = text(fri(&b, &["devices"]).stdout);
    assert!(
        devices.contains(&format!(
            "\n          changes from Device {a_key} are held back, as they are dated"
        )),
        "{devices}"
    );
    // A's later changes, and the rounds that leave out the ones held back,
    // keep them shown held back.
    rules(&a, &["--copies", "3"]);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        let status = text(fri(&b, &["status"]).stdout);
        assert!(status.contains(&held), "{status}");
    }

    // Once B's clock agrees, it takes them in, and says nothing more. A
    // sends them again at once when it starts again, rather than after the
    // minute it leaves them out for.
    std::fs::write(&b_clock, (2 * 60 * 60 * 1000).to_string()).unwrap();
    drop(a_agent);
    let _a_agent = start_with(&a, &[("FRIDRIVE_TEST_CLOCK_FILE", &a_clock)]);
    status_until(&b, "B never takes in A's changes", |s| {
        !s.contains("held back")
    });
    let rule = text(fri(&b, &["rules"]).stdout);
    assert!(rule.contains("at least 3 Copies"), "{rule}");
}

/// The Agent's own 6,000 are in `crates/agent/tests/folders.rs`.
#[test]
fn fri_status_shows_the_first_problems_and_problems_lists_every_one() {
    use serde_json::json;
    let problem = |n: usize| {
        let path = format!("/w/{n:04}");
        json!({"kind": "cannot_record", "path": path, "what": format!("cannot record {path}")})
    };
    let pages: Vec<_> = (0..6)
        .map(|page| {
            let problems: Vec<_> = (page * 1000..(page + 1) * 1000).map(problem).collect();
            let next = (page < 5).then(|| page.to_string());
            json!({"result": {"problems": problems, "next": next}})
        })
        .collect();
    let home = tempfile::tempdir().unwrap();
    fake_agent_answering(
        home.path(),
        json!({
            "health": "incomplete",
            "why_incomplete": (0..50).map(problem).collect::<Vec<_>>(),
            "problems_total": 6000,
        }),
        json!({"problems": pages}),
    );
    let shown = text(fri(home.path(), &["status"]).stdout);
    assert!(
        shown.contains(
            "  cannot record /w/0004\n  \
             and 5995 more; `fri status --problems` lists them all\n"
        ),
        "{shown}"
    );
    let shown = text(fri(home.path(), &["status", "--problems"]).stdout);
    let expected: String = (0..6000)
        .map(|n| format!("cannot record /w/{n:04}\n"))
        .collect();
    assert!(shown == expected, "{} lines", shown.lines().count());

    let out = fri(home.path(), &["status", "--problem"]);
    assert_eq!(out.status.code(), Some(2), "no such flag");
}

/// With very long paths the Agent lists fewer than `fri status` would show.
#[test]
fn fri_status_counts_the_problems_it_does_not_show_from_what_it_was_given() {
    let home = tempfile::tempdir().unwrap();
    let problem = |path| serde_json::json!({"kind": "cannot_list", "path": path, "what": path});
    fake_agent(
        home.path(),
        serde_json::json!({
            "health": "incomplete",
            "why_incomplete": [problem("/w/a"), problem("/w/b")],
            "problems_total": 60,
        }),
    );
    let shown = text(fri(home.path(), &["status"]).stdout);
    assert!(shown.contains("  /w/b\n  and 58 more;"), "{shown}");
}

/// An Agent from before `problems` lists them all in `status`.
#[test]
fn fri_status_problems_says_each_on_one_line_also_with_an_agent_before_the_call() {
    let home = tempfile::tempdir().unwrap();
    fake_agent(
        home.path(),
        serde_json::json!({
            "health": "incomplete",
            "why_incomplete": [
                {"kind": "takeover_unreadable", "path": "/h/takeover.json", "what": "x"},
                {"kind": "folder_missing", "path": "/w", "what": "x"},
            ],
        }),
    );
    let shown = text(fri(home.path(), &["status", "--problems"]).stdout);
    let [takeover, missing] = shown.lines().collect::<Vec<_>>()[..] else {
        panic!("{shown}");
    };
    assert!(takeover.contains("cannot be read") && takeover.contains(" 4. Only then"));
    assert!(missing.starts_with("/w is missing"), "{missing}");
}

/// Said by an Agent only on a recovered Device another one refuses, which
/// `crates/agent/tests/proton.rs` covers.
#[test]
fn a_device_not_approved_by_another_is_said_with_how_to_be_approved() {
    let home = tempfile::tempdir().unwrap();
    fake_agent(
        home.path(),
        serde_json::json!({
            "health": "incomplete",
            "problems": ["said by the Agent"],
            "why_incomplete": [
                {"kind": "not_approved_by", "device": "ab".repeat(32), "what": "said by the Agent"}
            ],
        }),
    );
    let shown = text(fri(home.path(), &["status"]).stdout);
    let steps = [
        "Health:   apart from another Device of the Library\n",
        "Device abababab says this Device is not approved",
        "fri invite",
        "fri join <ticket>",
        "fri approve",
        "If Device abababab has itself stopped",
        "Do not remove Device abababab while it still runs",
    ];
    let at = steps.map(|s| shown.find(s).unwrap_or_else(|| panic!("{s}: {shown}")));
    assert!(at.is_sorted(), "{shown}");
}

/// A disk a recovered Device takes over is said before the approval and
/// after, with what to do with it.
#[test]
fn a_disk_an_approval_hands_over_is_said_before_and_after() {
    let home = tempfile::tempdir().unwrap();
    let recovered = "ab".repeat(32);
    let disk = serde_json::json!({"store": "s1", "kind": "local_disk", "path": "/mnt/d"});
    fake_agent_answering(
        home.path(),
        serde_json::json!({
            "health": "ok",
            "joins_asked": [{
                "id": "12", "device": recovered, "code": "123-456", "recovered": true,
                "asked_ms": 0, "until_ms": 0, "gives_up": [disk],
            }],
        }),
        serde_json::json!({"approve": [{"result": {
            "device": recovered, "gives_up": ["/mnt/d"], "gives_up_stores": [disk],
        }}]}),
    );
    let shown = text(fri(home.path(), &["status"]).stdout);
    assert!(
        shown.contains(
            "  approving it hands over the disk at /mnt/d, to connect there from now on\n"
        ),
        "{shown}"
    );
    let approved = fri(home.path(), &["approve", "123-456"]);
    assert!(approved.status.success(), "{}", text(approved.stderr));
    let said = text(approved.stdout);
    assert!(
        said.contains("keeps Copies in /mnt/d from now on"),
        "{said}"
    );
    assert!(
        said.contains("Connect each of those disks to that Device from now on.\n"),
        "{said}"
    );
}

#[test]
fn what_is_not_recorded_is_counted_and_listed() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let folder = root.path().join("watched");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    std::fs::write(folder.join("report.docx"), "kept").unwrap();
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    let named = folder.to_str().unwrap();
    let ok = |args: &[&str]| {
        let out = fri(&home, args);
        assert!(out.status.success(), "{}", text(out.stderr));
        text(out.stdout)
    };

    assert_eq!(ok(&["add", named]), format!("Watching {named}: 1 File.\n"));
    assert_eq!(
        ok(&["skipped"]),
        "Nothing in the watched folders is skipped.\n"
    );
    assert_eq!(
        ok(&["skipped", named]),
        format!("Nothing in {named} is skipped.\n")
    );
    let shown = ok(&["status"]);
    assert!(!shown.contains("Skipped:"), "{shown}");

    std::fs::write(folder.join("report.docx~"), "x").unwrap();
    assert_eq!(
        ok(&["add", named]),
        format!(
            "Watching {named}: 1 File.\nNot recorded: 1 item that looks like a cache, a temporary \
             file or a link. `fri skipped` lists it.\n"
        )
    );
    let shown = ok(&["status"]);
    assert!(
        shown.contains(
            "Skipped:  1 item in watched folders is not recorded; `fri skipped` lists it\n"
        ),
        "{shown}"
    );

    std::fs::create_dir_all(folder.join("app/node_modules/pkg")).unwrap();
    std::os::unix::fs::symlink(&home, folder.join("z")).unwrap();
    assert_eq!(
        ok(&["add", named]),
        format!(
            "Watching {named}: 1 File.\nNot recorded: 3 items that look like caches, temporary \
             files or links. `fri skipped` lists them.\n"
        )
    );
    let listed = format!(
        "{named}/app/node_modules (cache folder)\n{named}/report.docx~ (temporary file)\n\
         {named}/z (link)\n"
    );
    assert_eq!(ok(&["skipped"]), listed);
    // Named as `add` takes it, through a link too.
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&folder, &link).unwrap();
    assert_eq!(ok(&["skipped", link.to_str().unwrap()]), listed);
    let shown = ok(&["status"]);
    assert!(
        shown.contains(
            "Health:   ok\nSkipped:  3 items in watched folders are not recorded; `fri skipped` \
             lists them\n"
        ),
        "{shown}"
    );

    let out = fri(&home, &["skipped", folder.join("app").to_str().unwrap()]);
    assert!(!out.status.success());
    let err = text(out.stderr);
    assert!(err.contains("app is not a watched folder"), "{err}");
}

/// A Store whose Device was removed is said to count for nothing, with what
/// to do about it, and retiring it, with how to keep the only Copies there.
#[test]
fn a_store_whose_device_was_removed_is_said_with_what_to_do() {
    use serde_json::json;
    let home = tempfile::tempdir().unwrap();
    let removed = "0123456789abcdef";
    let store = |id: &str, kind: &str, at: &str, copies: u64| {
        let field = if kind == "proton" { "folder" } else { "path" };
        json!({"id": id, "kind": kind, field: at, "media": "external_disk", "device": removed,
               "device_removed": true, "copies_unreached": copies})
    };
    let only_copies = |id: &str, place: &str| {
        json!({"error": {
            "code": -32602,
            "message": format!("3 Versions have their only Copy in {place}, which Device Old \
                                laptop reached before it was removed. To keep them, add it on a \
                                Device it is connected to"),
            "data": {"reason": "only_copies", "store": id, "versions": 3, "device": removed,
                     "next": {"step": "remove_store_lost", "store": id}},
        }})
    };
    fake_agent_answering(
        home.path(),
        json!({
            "health": "ok",
            "stores": [
                store("a1b2c3d4e5f6", "local_disk", "/media/backup", 214),
                store("b1b2c3d4e5f6", "proton", "/FriDrive", 1),
                store("c1b2c3d4e5f6", "local_disk", "/media/empty", 0),
            ],
        }),
        json!({"remove_store": [
            only_copies("a1b2c3d4e5f6", "/media/backup"),
            only_copies("b1b2c3d4e5f6", "/FriDrive in Proton Drive"),
        ]}),
    );
    let shown = text(fri(home.path(), &["status"]).stdout);
    let lines = "  Device 01234567:
    /media/backup (local disk, external disk)
      its Device was removed: its 214 Copies do not count until a Device takes it over
      (`fri store add /media/backup` on the Device it is connected to), or it is retired
      (`fri store remove`)
    /FriDrive (Proton Drive, external disk)
      its Device was removed: its 1 Copy does not count until a Device takes it over
      (`fri store add --proton /FriDrive` on the Device it is connected to), or it is retired
      (`fri store remove`)
    /media/empty (local disk, external disk)
      its Device was removed: its Copies do not count until a Device takes it over
      (`fri store add /media/empty` on the Device it is connected to), or it is retired
      (`fri store remove`)
";
    assert!(shown.contains(lines), "{shown}");

    for (named, place, add) in [
        ("/media/backup", "/media/backup", "/media/backup"),
        (
            "/FriDrive",
            "/FriDrive in Proton Drive",
            "--proton /FriDrive",
        ),
    ] {
        let out = fri(home.path(), &["store", "remove", named]);
        assert!(!out.status.success());
        let why = text(out.stderr);
        let said = format!(
            "3 Versions have their only Copy in {place}, which Device Old laptop reached before \
             it was removed. To keep them, add it on a Device it is connected to: `fri store add \
             {add}`. Retire it with --lost only if it is gone for good (code -32602)"
        );
        assert!(why.contains(&said), "{why}");
    }
}

/// The Alert that Files have no Copy left leads to the lines below it that say
/// what lists them, which it does not say again; and `fri versions` tells such a
/// Version from one that nothing holds.
#[test]
fn files_with_no_copy_left_are_an_alert_with_what_lists_them() {
    use serde_json::json;
    let home = tempfile::tempdir().unwrap();
    let alert = json!({
        "id": "no_copy", "kind": "no_copy", "since_ms": 1_766_000_000_000_u64,
        "what": "3 Files have no Copy left that a Device is known to reach", "why": "WHY",
        "data": {"files": 3, "left_behind": 2},
    });
    let unreached = json!({
        "versions": 3, "files": 3, "waiting": 0, "newest": 3,
        "stores": [{"store": "a1", "versions": 2}], "gone": 1, "newest_gone": 1,
    });
    let fields = json!({"health": "ok", "alerts": [alert], "unreached": unreached});
    fake_agent(home.path(), fields);
    let shown = text(fri(home.path(), &["status"]).stdout);
    let mut lines = shown.lines().skip_while(|l| !l.starts_with("Alert: "));
    let alert = lines.next().unwrap();
    let said = "Alert:    3 Files have no Copy left that a Device is known to reach since 2025-12-";
    assert!(alert.starts_with(said), "{alert}");
    assert!(alert.ends_with(": WHY; see `No Copy` below"), "{alert}");
    assert!(lines.next().unwrap().starts_with("No Copy:  "), "{shown}");
    assert_eq!(shown.matches("fri files --unreached").count(), 1, "{shown}");

    let home = tempfile::tempdir().unwrap();
    let version = |n: u64, unreached| {
        json!({"id": n.to_string(), "recorded_ms": n, "size": 1, "path": "/w/tax.pdf",
               "stores": [], "unreached": unreached})
    };
    fake_agent_answering(
        home.path(),
        json!({}),
        json!({"versions": [{"result": {
            "id": "f", "path": "/w/tax.pdf",
            "versions": [version(1, json!(["a1"])), version(2, json!([]))],
        }}]}),
    );
    let shown = text(fri(home.path(), &["versions", "/w/tax.pdf"]).stdout);
    let lines: Vec<&str> = shown.lines().skip(1).collect();
    assert!(lines[0].ends_with("1 bytes  (no Device reaches a Copy)"));
    assert!(lines[1].ends_with("1 bytes  (newest)  (no Copy known)"));
}

/// Versions no Device reaches a Copy of are never said to wait, nor the Rule to
/// be met whole, and only what helps is said to.
#[test]
fn versions_out_of_reach_are_said_with_what_brings_them_back() {
    use serde_json::json;
    let status = |unreached| {
        let home = tempfile::tempdir().unwrap();
        let rule = json!({"min_copies": 1, "media": 1, "offsite": 0});
        fake_agent(
            home.path(),
            json!({"health": "ok", "devices": 2, "rule": rule, "unreached": unreached}),
        );
        text(fri(home.path(), &["status"]).stdout)
    };
    let both = status(json!({
        "versions": 8, "files": 7, "waiting": 0, "newest": 6,
        "stores": [{"store": "a1", "versions": 5}], "gone": 3, "newest_gone": 1,
    }));
    let said = "No Copy:  no Device is known to reach a Copy of 8 Versions of 7 Files (the newest \
                of 6 Files among them, the others older);\n  none is made again until one does; \
                `fri files --unreached` lists them\n  \
                5 Versions: a Store below, whose Device was removed, holds them; once a Device \
                takes it over, they count again\n  \
                3 Versions: no Store is known to hold a Copy that can still be read; a Device \
                that has not synced since may, and it counts again once that syncs; 1 of them \
                the newest of a File: if you still have such a file, save it again at the same path in a watched folder\n";
    assert!(both.contains(said), "{both}");
    assert!(both.ends_with(" (met, but for the Versions above that have no Copy in reach)\n"));

    let trashed = status(json!({
        "versions": 3, "files": 3, "waiting": 0, "newest": 0, "newest_trashed": 2, "gone": 0,
        "newest_gone": 0,
    }));
    let said = "3 Files (the newest of 2 Files in the Trash among them, the others older);";
    assert!(trashed.contains(said), "{trashed}");

    let older = status(json!({
        "versions": 1, "files": 1, "waiting": 0, "newest": 0, "gone": 1, "newest_gone": 0,
    }));
    let said = "1 Version of 1 File (older ones, not the newest of any File);";
    assert!(older.contains(said), "{older}");
    assert!(
        older.contains("  1 Version: no Store is known to hold a Copy")
            && older.contains(" may, and it counts again once that syncs\n"),
        "{older}"
    );

    // No other Device may hold one where there is none.
    let home = tempfile::tempdir().unwrap();
    let unreached = json!({
        "versions": 1, "files": 1, "waiting": 0, "newest": 0, "gone": 1, "newest_gone": 0,
    });
    fake_agent(
        home.path(),
        json!({"health": "ok", "devices": 1, "unreached": unreached}),
    );
    let alone = text(fri(home.path(), &["status"]).stdout);
    assert!(
        alone.contains("  1 Version: no Store is known to hold a Copy that can still be read\n"),
        "{alone}"
    );
}
