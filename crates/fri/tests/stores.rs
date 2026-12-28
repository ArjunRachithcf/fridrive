//! `fri store add` and `fri rules` against a real Agent.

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

/// `fri add` says how many Files the folder holds, as the Agent counts
/// them once it is scanned.
#[test]
fn fri_add_says_how_many_files_the_folder_holds() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, one, two) = (root.join("home"), root.join("one"), root.join("two"));
    std::fs::create_dir(&one).unwrap();
    std::fs::create_dir_all(two.join("sub")).unwrap();
    std::fs::write(one.join("a"), b"a").unwrap();
    std::fs::write(two.join("a"), b"a").unwrap();
    std::fs::write(two.join("sub/b"), b"b").unwrap();
    let _agent = start(&home);
    assert!(common::init(&home).status.success());

    let out = fri(&home, &["add", one.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(out.stderr));
    assert_eq!(
        text(out.stdout),
        format!("Watching {}: 1 File.\n", one.display())
    );
    let out = fri(&home, &["add", two.to_str().unwrap()]);
    assert_eq!(
        text(out.stdout),
        format!("Watching {}: 2 Files.\n", two.display())
    );
}

/// `fri folders` lists what is watched, and `fri unwatch` says what becomes
/// of the Files of a folder no longer watched.
#[test]
fn fri_folders_lists_the_watched_folders_and_fri_unwatch_takes_one_out() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, one, two) = (root.join("home"), root.join("one"), root.join("two"));
    let inner = two.join("inner");
    std::fs::create_dir(&one).unwrap();
    std::fs::create_dir_all(&inner).unwrap();
    for file in [
        one.join("a"),
        one.join("b~"),
        two.join("a"),
        two.join("b"),
        inner.join("c"),
    ] {
        std::fs::write(file, b"x").unwrap();
    }
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    let said = |args: &[&str]| {
        let out = fri(&home, args);
        assert!(out.status.success(), "{}", text(out.stderr));
        text(out.stdout)
    };
    assert_eq!(
        said(&["folders"]),
        "No folder is watched yet; `fri add <folder>` watches one.\n"
    );
    let [one_, two_, inner_] = [&one, &two, &inner].map(|folder| folder.to_str().unwrap());
    for folder in [one_, two_, inner_] {
        said(&["add", folder]);
    }
    assert_eq!(
        said(&["folders"]),
        format!("{one_}: 1 File, 1 skipped\n{two_}: 3 Files\n{inner_}: 1 File\n")
    );

    assert_eq!(
        said(&["unwatch", inner_]),
        format!(
            "No longer watching {inner_} on its own. It is in {two_}, which is still watched, so \
             changes to its 1 File are still recorded.\n"
        )
    );
    said(&["add", inner_]);
    let away = root.join("away");
    std::fs::rename(&inner, &away).unwrap();
    assert_eq!(
        said(&["unwatch", inner_]),
        format!(
            "No longer watching {inner_} on its own. It is missing, or another disk is there; \
             its 1 File stays in the Library with its Versions and Copies. It is in {two_}, \
             which is still watched, so what is there now is recorded. If its own disk comes \
             back, `fri add {inner_}` has it looked at.\n"
        )
    );
    std::fs::rename(&away, &inner).unwrap();
    said(&["add", inner_]);
    std::fs::rename(&two, &away).unwrap();
    assert_eq!(
        said(&["unwatch", inner_]),
        format!(
            "No longer watching {inner_} on its own. Its 1 File stays in the Library with its \
             Versions and Copies. It is in {two_}, which is missing: nothing there is recorded \
             until that is back.\n"
        )
    );
    std::fs::rename(&away, &two).unwrap();
    said(&["add", inner_]);
    assert_eq!(
        said(&["unwatch", two_]),
        format!(
            "No longer watching {two_}. Its 2 Files stay in the Library with their Versions and \
             Copies; changes to them are no longer recorded. `fri add {two_}` watches it again.\n\
             Still watching {inner_} in it.\n"
        )
    );
    let out = fri(&home, &["unwatch", two_]);
    assert!(!out.status.success());
    assert_eq!(
        text(out.stderr),
        format!("fri: {two_} is not a watched folder; `fri folders` lists them (code -32003)\n")
    );

    // One that is gone, by the path `fri folders` shows.
    std::fs::remove_dir_all(&one).unwrap();
    let gone = format!("{one_}: 1 File (missing)\n{inner_}: 1 File\n");
    let deadline = Instant::now() + Duration::from_secs(60);
    while said(&["folders"]) != gone {
        assert!(Instant::now() < deadline, "{}", said(&["folders"]));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        said(&["unwatch", one_]),
        format!(
            "No longer watching {one_}. Its 1 File stays in the Library with its Versions and \
             Copies; changes to it are no longer recorded. `fri add {one_}` watches it again.\n"
        )
    );
    assert_eq!(said(&["folders"]), format!("{inner_}: 1 File\n"));
    assert!(said(&["files"]).contains(one.join("a").to_str().unwrap()));
    assert_eq!(said(&["trash"]), "The Trash is empty.\n");
}

/// A Store refused as on the same disk is worded with the command that
/// adds it anyway, from the error's reason (ADR 0026).
#[test]
fn fri_store_add_on_the_same_disk_says_how_to_add_it_anyway() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, disk) = (root.join("home"), root.join("external"));
    std::fs::create_dir(&disk).unwrap();
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    let out = fri(&home, &["store", "add", disk.to_str().unwrap()]);
    assert!(!out.status.success());
    let said = text(out.stderr);
    let step = format!(
        ": `fri store add --same-disk {}` (code -32602)\n",
        disk.display()
    );
    assert!(said.ends_with(&step), "{said}");

    // Added, then added again: said to be already there.
    let add = ["store", "add", "--same-disk", disk.to_str().unwrap()];
    assert!(fri(&home, &add).status.success());
    let out = fri(&home, &add);
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    let already = format!(
        "Already keeping Copies in {} (Device disk, not offsite).\n",
        disk.display()
    );
    assert!(said.starts_with(&already), "{said}");
}

#[test]
fn fri_adds_a_local_disk_store_and_sets_a_rule_of_2_copies() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, disk) = (root.join("home"), root.join("external"));
    std::fs::create_dir(&disk).unwrap();
    let _agent = start(&home);
    assert!(common::init(&home).status.success());

    let shown = text(fri(&home, &["rules"]).stdout);
    assert!(shown.starts_with(DEFAULT_RULE), "{shown}");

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
        status.contains(&format!("{} (local disk, Device disk)", disk.display())),
        "{status}"
    );
    assert!(
        status.contains("Rule:     Every Version keeps at least 2 Copies ("),
        "{status}"
    );
    let shown = text(fri(&home, &["rules"]).stdout);
    assert_eq!(shown, "Every Version keeps at least 2 Copies\n");
}

#[test]
fn fri_refuses_a_rule_of_no_copies() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    for bad in ["0", "-1", "two"] {
        let out = fri(&home, &["rules", "--copies", bad]);
        assert!(!out.status.success(), "{bad}");
        assert!(text(out.stderr).contains("at least 1"), "{bad}");
    }
}

#[test]
fn fri_rules_as_before_shows_and_writes_the_rule_as_before() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    for (args, shown) in [
        (
            &["--copies", "2", "--offsite"][..],
            "Every Version keeps at least 2 Copies, 1 of them offsite\n",
        ),
        (
            &["--offsite", "--copies", "2"][..],
            "Every Version keeps at least 2 Copies, 1 of them offsite\n",
        ),
        (
            &["--copies", "1"][..],
            "Every Version keeps at least 1 Copy\n",
        ),
        (
            &["--copies", "1", "--offsite"][..],
            "Every Version keeps at least 1 Copy, offsite\n",
        ),
        (
            &["--copies", "2", "--media", "1", "--offsite", "0"][..],
            "Every Version keeps at least 2 Copies\n",
        ),
    ] {
        let out = fri(&home, &[&["rules"][..], args].concat());
        assert!(out.status.success(), "{args:?}: {}", text(out.stderr));
        // Nothing said of older Devices: they read it as before.
        let said = text(out.stdout);
        assert!(!said.contains("older FriDrive"), "{args:?}: {said}");
        assert_eq!(rule_line(&said), shown.trim_end(), "{args:?}");
        let again = text(fri(&home, &["rules"]).stdout);
        assert_eq!(rule_line(&again), shown.trim_end(), "{args:?}");
    }
}

/// The Rule as `fri rules` shows it, without whether the Stores can meet
/// it: this Library has only its Vault.
fn rule_line(shown: &str) -> &str {
    let line = shown.lines().next().unwrap_or_default();
    line.strip_suffix(" (cannot be met)").unwrap_or(line)
}

#[test]
fn fri_rules_sets_kinds_of_media_and_offsite_counts_and_says_older_devices_hold_it_back() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    let out = fri(
        &home,
        &["rules", "--offsite", "2", "--media", "2", "--copies", "3"],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    let rule = "Every Version keeps at least 3 Copies, on 2 kinds of media, 2 of them offsite";
    assert_eq!(rule_line(&said), rule, "{said}");
    assert!(
        said.contains(
            "Devices running an older FriDrive cannot read this Rule: they hold back \
             this Device's changes until they are updated."
        ),
        "{said}"
    );
    assert_eq!(rule_line(&text(fri(&home, &["rules"]).stdout)), rule);
    let status = text(fri(&home, &["status"]).stdout);
    assert!(status.contains(&format!("Rule:     {rule}")), "{status}");
}

#[test]
fn fri_rules_refuses_kinds_of_media_or_offsite_copies_a_rule_cannot_have() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    assert!(fri(&home, &["rules", "--copies", "2"]).status.success());
    for (args, why) in [
        (&["--copies", "2", "--media", "0"][..], "at least 1"),
        (
            &["--copies", "4", "--media", "4"][..],
            "at most 3 kinds of media",
        ),
        (
            &["--media", "3", "--copies", "2"][..],
            "3 kinds of media need at least 3 Copies",
        ),
        (
            &["--copies", "2", "--offsite", "3"][..],
            "3 offsite Copies need at least 3 Copies",
        ),
    ] {
        let out = fri(&home, &[&["rules"][..], args].concat());
        assert!(!out.status.success(), "{args:?}");
        let err = text(out.stderr);
        assert!(err.contains(why), "{args:?}: {err}");
    }
    assert_eq!(
        rule_line(&text(fri(&home, &["rules"]).stdout)),
        "Every Version keeps at least 2 Copies"
    );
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
    assert!(common::init(&home).status.success());

    // Signed out: fri has the Agent run the CLI's sign-in, which is the
    // browser's job, shows the page in case no browser opened, then adds
    // the Store. fri reaches no CLI itself.
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", &home)
        .env("FRIDRIVE_PROTON_CLI", root.join("no-cli-here"))
        .args(["store", "add", "--proton"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stderr);
    assert!(
        said.contains("Proton Drive is signed out; signing in, in your browser"),
        "{said}"
    );
    assert!(
        said.contains(
            "sign in at this page, on any device:\n  https://account.proton.me/fake-sign-in"
        ),
        "{said}"
    );
    assert!(
        text(out.stdout.clone())
            .contains("Keeping Copies in /my-files/FriDrive in Proton Drive (cloud, offsite)"),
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
        status.contains("/my-files/FriDrive (Proton Drive, cloud, offsite)"),
        "{status}"
    );
    assert!(
        status.contains("Rule:     Every Version keeps at least 2 Copies, 1 of them offsite"),
        "{status}"
    );
}

#[test]
fn fri_status_shows_when_a_failing_proton_store_is_tried_next_and_raises_an_alert() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched) = (root.join("home"), root.join("watched"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    let (account, cli) = proton_account(&root);
    std::fs::write(account.join("signed-in"), b"").unwrap();
    let _agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", &home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PROTON_CLI", &cli)
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_ALERT_MS", "1000")
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fri(&home, &["status"]).status.success() {
        assert!(Instant::now() < deadline, "the Agent never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(common::init(&home).status.success());
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", &home)
        .env("FRIDRIVE_PROTON_CLI", &cli)
        .args(["store", "add", "--proton"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(out.stderr));
    std::fs::write(account.join("offline"), b"").unwrap();
    assert!(
        fri(&home, &["rules", "--copies", "2", "--offsite"])
            .status
            .success()
    );
    assert!(
        fri(&home, &["add", watched.to_str().unwrap()])
            .status
            .success()
    );

    // Failing, with when it is tried next; failing a while, an Alert.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = text(fri(&home, &["status"]).stdout);
        let line = (status.lines())
            .find(|l| l.starts_with("  /my-files/FriDrive (Proton Drive, cloud, offsite)"));
        let alert = status.lines().find(|l| l.starts_with("Alert:"));
        if let (Some(line), Some(alert)) = (line, alert)
            && line.contains("; trying again 20")
        {
            assert!(line.contains("; cannot be used since 20"), "{line}");
            let what =
                "Alert:    Copies cannot be put in /my-files/FriDrive (Proton Drive) since 20";
            assert!(alert.starts_with(what), "{alert}");
            assert!(alert.contains("offline"), "{alert}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no retry time or Alert shown: {status}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn fri_status_reaches_met_for_three_copies_on_two_kinds_one_offsite() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (root.join("home"), root.join("watched"), root.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    let (account, cli) = proton_account(&root);
    std::fs::write(account.join("signed-in"), b"").unwrap();
    let _agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", &home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PROTON_CLI", &cli)
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_CATALOG_WAIT_MS", "0")
            .env("FRIDRIVE_RETRY_MS", "200")
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fri(&home, &["status"]).status.success() {
        assert!(Instant::now() < deadline, "the Agent never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(common::init(&home).status.success());
    let out = fri(
        &home,
        &["store", "add", "--same-disk", disk.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", &home)
        .env("FRIDRIVE_PROTON_CLI", &cli)
        .args(["store", "add", "--proton"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(out.stderr));
    let rule = ["rules", "--copies", "3", "--media", "2", "--offsite", "1"];
    let out = fri(&home, &rule);
    assert!(out.status.success(), "{}", text(out.stderr));
    assert!(
        fri(&home, &["add", watched.to_str().unwrap()])
            .status
            .success()
    );

    let met = "Rule:     Every Version keeps at least 3 Copies, on 2 kinds of media, \
               1 of them offsite (met)";
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = text(fri(&home, &["status"]).stdout);
        // Met with the Version recorded and a Copy in each Store, not
        // because no Version is recorded yet.
        let disk_line = format!(
            "  {} (local disk, Device disk), on this Device's own disk: last Copy",
            disk.display()
        );
        if status.contains(met)
            && status.contains("Versions: 1\n")
            && status.contains(&disk_line)
            && status.contains("  /my-files/FriDrive (Proton Drive, cloud, offsite): last Copy")
        {
            assert!(!status.contains("tax.pdf"), "{status}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the Rule is still short: {status}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

const DEFAULT_RULE: &str =
    "Every Version keeps at least 2 Copies, on 2 kinds of media, 1 of them offsite";

/// `fri store add --proton` on `home`, through `cli`, signed in; what it
/// says.
fn add_proton(home: &Path, cli: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_PROTON_CLI", cli)
        .args(["store", "add", "--proton"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(out.stderr));
    text(out.stdout)
}

/// Starts an Agent that reaches Proton Drive through `cli`.
fn start_with_proton(home: &Path, cli: &Path) -> RunningAgent {
    let agent = RunningAgent(
        Command::new(agent_exe())
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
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
fn fri_init_records_the_default_rule_and_says_what_it_needs() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _agent = start(&home);
    let out = common::init(&home);
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    let rule = "\nRule: every Version keeps at least 2 Copies, on 2 kinds of media, \
                1 of them offsite.\n\
                Now each Version is only in this Device's Vault. To meet the Rule, \
                add an offsite Store:\n  \
                fri store add --proton        a folder in your Proton Drive\n\
                See or change the Rule with `fri rules`.\n";
    // After the Recovery phrase and its warning.
    let after = said.find("cannot be recovered").unwrap();
    assert!(said[after..].ends_with(rule), "{}", &said[after..]);

    let shown = text(fri(&home, &["rules"]).stdout);
    assert!(shown.starts_with(DEFAULT_RULE), "{shown}");
}

#[test]
fn fri_store_add_names_its_media_and_what_the_rule_still_needs() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, disk) = (root.join("home"), root.join("external"));
    std::fs::create_dir(&disk).unwrap();
    let (account, cli) = proton_account(&root);
    std::fs::write(account.join("signed-in"), b"").unwrap();
    let _agent = start_with_proton(&home, &cli);
    assert!(common::init(&home).status.success());

    let out = fri(
        &home,
        &["store", "add", "--same-disk", disk.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    assert_eq!(
        text(out.stdout),
        format!(
            "Keeping Copies in {} (Device disk, not offsite).\n\
             It is on this Device's own disk, so it adds no kind of media. Devices running \
             an older FriDrive hold back this Device's changes from now on, until they are \
             updated.\n\
             The Rule still needs an offsite Store: fri store add --proton\n",
            disk.display()
        )
    );

    assert_eq!(
        add_proton(&home, &cli),
        "Keeping Copies in /my-files/FriDrive in Proton Drive (cloud, offsite).\n\
         The Library's Stores can now meet the Rule.\n"
    );
    assert_eq!(
        text(fri(&home, &["rules"]).stdout),
        format!("{DEFAULT_RULE}\n")
    );
}

#[test]
fn fri_rules_sets_a_rule_the_stores_cannot_meet_and_says_what_to_add() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let home = root.join("home");
    let (account, cli) = proton_account(&root);
    std::fs::write(account.join("signed-in"), b"").unwrap();
    let _agent = start_with_proton(&home, &cli);
    assert!(common::init(&home).status.success());
    add_proton(&home, &cli);

    let out = fri(
        &home,
        &["rules", "--copies", "3", "--media", "2", "--offsite", "2"],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    let rule = "Every Version keeps at least 3 Copies, on 2 kinds of media, 2 of them offsite";
    // Said on setting it, and on showing it.
    for shown in [text(out.stdout), text(fri(&home, &["rules"]).stdout)] {
        assert!(
            shown.starts_with(&format!("{rule} (cannot be met)\n")),
            "{shown}"
        );
        assert!(
            shown.contains("  The Library has 2 Stores; the Rule asks for 3 Copies"),
            "{shown}"
        );
        assert!(
            shown.contains("  The Library has 1 offsite Store; the Rule asks for 2.\n"),
            "{shown}"
        );
        assert!(
            shown.contains(
                "  Add an offsite Store in another place or provider: fri store add --proton\n"
            ),
            "{shown}"
        );
        assert!(
            shown.contains("  Or lower the Rule: fri rules --copies 2 --media 2 --offsite 1\n"),
            "{shown}"
        );
    }
}

#[test]
fn a_rule_that_cannot_be_met_is_one_alert_until_a_store_meets_it() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (root.join("home"), root.join("watched"), root.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    for name in ["a.pdf", "b.pdf", "c.pdf"] {
        std::fs::write(watched.join(name), name).unwrap();
    }
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    assert!(fri(&home, &["rules", "--copies", "2"]).status.success());
    assert!(
        fri(&home, &["add", watched.to_str().unwrap()])
            .status
            .success()
    );

    let status = text(fri(&home, &["status"]).stdout);
    assert!(status.contains("Files:    3\n"), "{status}");
    let alerts: Vec<&str> = (status.lines())
        .filter(|l| l.starts_with("Alert:"))
        .collect();
    assert_eq!(alerts.len(), 1, "{status}");
    assert!(
        alerts[0].starts_with("Alert:    The Library's Stores cannot meet the Rule since 20"),
        "{status}"
    );
    assert!(alerts[0].contains(": 1 of 2 Stores"), "{status}");
    // `fri` words the next step; the Agent names no command (ADR 0026).
    assert!(
        alerts[0].ends_with("; `fri rules` says what to add"),
        "{status}"
    );

    let out = fri(
        &home,
        &["store", "add", "--same-disk", disk.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    assert!(
        said.ends_with("The Library's Stores can now meet the Rule.\n"),
        "{said}"
    );
    let status = text(fri(&home, &["status"]).stdout);
    assert!(!status.contains("Alert:"), "{status}");
}

#[test]
fn fri_store_remove_retires_a_store_and_says_what_follows() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (home, disk) = (root.join("home"), root.join("external"));
    std::fs::create_dir(&disk).unwrap();
    let _agent = start(&home);
    assert!(common::init(&home).status.success());
    let disk = disk.to_str().unwrap();
    let out = fri(&home, &["store", "add", "--same-disk", disk]);
    assert!(out.status.success(), "{}", text(out.stderr));

    let out = fri(&home, &["store", "remove", disk]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let said = text(out.stdout);
    assert!(
        said.starts_with(&format!("Retired the Store {disk}")),
        "{said}"
    );
    assert!(said.contains("older FriDrive"), "{said}");
    assert!(!text(fri(&home, &["status"]).stdout).contains(disk));

    let out = fri(&home, &["store", "remove", disk]);
    assert!(!out.status.success());
    let why = text(out.stderr);
    assert!(why.contains("no Store"), "{why}");
}
