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
    watching_with(home, folder, &[])
}

fn watching_with(home: &Path, folder: &Path, env: &[(&str, &Path)]) -> RunningAgent {
    let agent = RunningAgent(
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

#[test]
fn restore_into_a_folder_skipped_now_says_so_and_names_get() {
    let root = tempfile::tempdir().unwrap();
    let (home, folder) = (root.path().join("home"), root.path().join("watched"));
    let env = folder.join("env/bin");
    std::fs::create_dir_all(&env).unwrap();
    let env = env.canonicalize().unwrap();
    let file = env.join("notes.txt");
    std::fs::write(&file, "notes").unwrap();
    let _agent = watching(&home, &folder);
    std::fs::write(folder.join("env/pyvenv.cfg"), "home = /usr/bin").unwrap();
    std::fs::write(&file, "changed since").unwrap();

    let (path, dir) = (file.display(), env.display());
    let out = fri(&home, &["restore", &path.to_string(), "--at", "2100-01-01"]);
    assert!(!out.status.success());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!(
            "fri: {dir} is skipped, so what is at {path} now is not recorded, and nothing was \
             overwritten; its newest Version can be written to another place: `fri get {path} \
             <to>` (code -32602)\n"
        )
    );
}

/// A File whose file was deleted in a folder skipped now is not in the
/// Trash, and is put back all the same.
#[test]
fn a_file_gone_from_a_skipped_folder_is_said_to_be_put_back() {
    let (_root, home, folder, tax) = with_tax(&["deleted", "same"]);
    let _agent = watching(&home, &folder);
    let tag = "Signature: 8a477f597d28d172789f06886806bc55";
    std::fs::write(tax.join("CACHEDIR.TAG"), tag).unwrap();
    wait_until(&home, &["skipped"], |said| {
        said.contains(tax.to_str().unwrap())
    });
    let file = tax.join("deleted");
    let path = file.to_str().unwrap();

    std::fs::remove_file(&file).unwrap();
    let said = ok(fri(&home, &["restore", path, "--at", "now"]));
    assert!(
        said.starts_with(&format!(
            "No file was at {path}; put it back, with its Version from 20"
        )),
        "{said}"
    );
    assert!(file.exists());
    let said = ok(fri(&home, &["restore", path, "--at", "now"]));
    assert!(said.ends_with("; nothing changed\n"), "{said}");

    std::fs::remove_file(&file).unwrap();
    let tax = tax.to_str().unwrap();
    let said = ok(fri(&home, &["restore", tax, "--at", "now"]));
    assert!(
        said.ends_with(
            ":\n    1 File put back where no file was\n    1 File already as it was then\n"
        ),
        "{said}"
    );
    assert!(file.exists());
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

/// Runs `fri` until what it says satisfies `done`.
fn wait_until(home: &Path, args: &[&str], done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let said = ok(fri(home, args));
        if done(&said) {
            return said;
        }
        assert!(Instant::now() < deadline, "{args:?} still says {said}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A home, and a watched folder with these files in it, below `Tax`.
/// Resolved, as the Agent keeps paths.
fn with_tax(files: &[&str]) -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, folder) = (real.join("home"), real.join("watched"));
    let tax = folder.join("Tax");
    for file in files {
        let file = tax.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("{} at first", file.display())).unwrap();
    }
    (root, home, folder, tax)
}

#[test]
fn a_deleted_folder_is_listed_in_the_trash_and_put_back_whole() {
    let files = ["a.pdf", "b.pdf", "2025/c.pdf"];
    let (_root, home, folder, tax) = with_tax(&files);
    // Beside it, with a path that only starts the same.
    let beside = folder.join("Taxes.txt");
    std::fs::write(&beside, "beside").unwrap();
    let _agent = watching(&home, &folder);
    assert_eq!(ok(fri(&home, &["trash"])), "The Trash is empty.\n");

    std::fs::remove_dir_all(&tax).unwrap();
    std::fs::remove_file(&beside).unwrap();
    // Four Files and the line that says how to put them back.
    let listed = wait_until(&home, &["trash"], |said| said.lines().count() == 5);
    let lines: Vec<&str> = listed.lines().collect();
    let mut paths = files.map(|f| tax.join(f)).to_vec();
    paths.push(beside.clone());
    paths.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    for (line, path) in lines.iter().zip(&paths) {
        let versions = ok(fri(&home, &["versions", path.to_str().unwrap()]));
        assert!(
            versions.contains(&format!("(in the Trash since {})", &line[..23])),
            "{line} but {versions}"
        );
        assert!(line.contains(" bytes  "), "{line}");
        assert!(line.ends_with(path.to_str().unwrap()), "{listed}");
    }
    assert_eq!(
        lines[4],
        "`fri restore <file or folder> --at now` puts them back; a folder restored to a \
         time gets back only what went to the Trash after it."
    );

    // Whatever its case, as `fri files` narrows its list.
    let narrowed = ok(fri(&home, &["trash", "C.PDF"]));
    assert_eq!(narrowed.lines().count(), 2, "{narrowed}");
    assert!(narrowed.contains("2025/c.pdf"), "{narrowed}");
    assert_eq!(
        ok(fri(&home, &["trash", "nowhere"])),
        "No File in the Trash has a path holding \"nowhere\"\n"
    );

    // Given from beside it, with a slash at its end.
    let out = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", &home)
        .env("TZ", "UTC")
        .current_dir(&folder)
        .args(["restore", "Tax/", "--at", "now"])
        .output()
        .unwrap();
    let said = ok(out);
    let (first, rest) = said.split_once('\n').unwrap();
    assert!(
        first.starts_with(&format!("Restored {} to 20", tax.display())),
        "{said}"
    );
    assert_eq!(rest, "    3 Files put back from the Trash\n");
    for file in files.map(|f| tax.join(f)) {
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{} at first", file.display())
        );
    }
    assert!(!beside.exists());

    // Again, as after one that was stopped midway: nothing is left to do.
    let said = ok(fri(
        &home,
        &["restore", tax.to_str().unwrap(), "--at", "now"],
    ));
    assert!(
        said.ends_with(":\n    3 Files already as they were then\n"),
        "{said}"
    );
}

#[test]
fn a_folder_restored_to_a_time_says_what_became_of_each_file() {
    let (_root, home, folder, tax) = with_tax(&["edited", "deleted", "same"]);
    let _agent = watching(&home, &folder);
    let path = |name: &str| tax.join(name).to_str().unwrap().to_owned();
    let at = ["edited", "deleted", "same"]
        .map(|name| listed_times(&home, &tax.join(name)).remove(0))
        .into_iter()
        .max()
        .unwrap();

    std::fs::write(tax.join("edited"), "edited since").unwrap();
    std::fs::remove_file(tax.join("deleted")).unwrap();
    std::fs::write(tax.join("created"), "created since").unwrap();
    wait_for_versions(&home, &tax.join("edited"), 2);
    wait_until(&home, &["trash"], |said| said.contains(&path("deleted")));
    wait_until(&home, &["files"], |said| said.contains(&path("created")));

    let said = ok(fri(&home, &["restore", tax.to_str().unwrap(), "--at", &at]));
    assert_eq!(
        said,
        format!(
            "Restored {} to {at}:\n    \
             1 File put back from the Trash\n    \
             1 File restored to an earlier Version\n    \
             1 File already as it was then\n    \
             1 File first saved after that time, left as it is\n",
            tax.display()
        )
    );
    for name in ["edited", "deleted", "same"] {
        assert_eq!(
            std::fs::read_to_string(tax.join(name)).unwrap(),
            format!("{} at first", path(name))
        );
    }
    assert_eq!(
        std::fs::read_to_string(tax.join("created")).unwrap(),
        "created since"
    );
    // What it replaced stays in history.
    assert_eq!(listed_times(&home, &tax.join("edited")).len(), 3);
}

#[test]
fn a_file_that_cannot_be_restored_is_named_and_stops_no_other() {
    let (_root, home, folder, tax) = with_tax(&["a", "b", "c"]);
    let _agent = watching(&home, &folder);
    std::fs::remove_dir_all(&tax).unwrap();
    wait_until(&home, &["trash"], |said| said.lines().count() == 4);
    // A folder stands where one of them was.
    std::fs::create_dir_all(tax.join("b")).unwrap();

    let out = fri(&home, &["restore", tax.to_str().unwrap(), "--at", "now"]);
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8(out.stdout).unwrap();
    let b = tax.join("b");
    let expected = format!(
        "    2 Files put back from the Trash\n\
         1 File could not be restored:\n  {}: {} is no longer a file",
        b.display(),
        b.display()
    );
    assert!(said.contains(&expected), "{said}");
    assert!(tax.join("a").is_file() && b.is_dir() && tax.join("c").is_file());
}

#[test]
fn a_folder_with_no_file_below_it_is_refused_as_a_file_fridrive_does_not_know() {
    let (_root, home, folder, tax) = with_tax(&["a"]);
    std::fs::create_dir(folder.join("empty")).unwrap();
    let _agent = watching(&home, &folder);

    for name in ["empty", "Ta"] {
        let given = folder.join(name);
        let out = fri(&home, &["restore", given.to_str().unwrap(), "--at", "now"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        let expected = format!("fri: FriDrive has no File at {}", given.display());
        assert!(err.starts_with(&expected), "{err}");
    }
    assert!(tax.join("a").is_file());
}

/// `--at now` is each File's newest Version, also one timed later than
/// this Device's clock, as another whose clock is ahead records them: the
/// one before it never takes its place.
#[test]
fn now_takes_the_newest_version_even_when_its_time_is_ahead() {
    let (root, home, folder, tax) = with_tax(&["a"]);
    let clock = root.path().join("clock");
    std::fs::write(&clock, "0").unwrap();
    let _agent = watching_with(&home, &folder, &[("FRIDRIVE_TEST_CLOCK_FILE", &clock)]);
    std::fs::write(&clock, "600000").unwrap();
    std::fs::write(tax.join("a"), "newest").unwrap();
    wait_for_versions(&home, &tax.join("a"), 2);

    for given in [tax.join("a"), tax.clone()] {
        ok(fri(
            &home,
            &["restore", given.to_str().unwrap(), "--at", "now"],
        ));
        assert_eq!(std::fs::read_to_string(tax.join("a")).unwrap(), "newest");
    }
}

/// A File called `name` in the watched folder is deleted, and later a
/// folder of that name with three Files in it.
fn a_file_then_a_folder_deleted(home: &Path, folder: &Path, name: &str) -> PathBuf {
    let at = folder.join(name);
    std::fs::remove_file(&at).unwrap();
    wait_until(home, &["trash"], |said| said.lines().count() == 2);
    std::fs::create_dir(&at).unwrap();
    for file in ["a", "b", "c"] {
        std::fs::write(at.join(file), file).unwrap();
    }
    wait_until(home, &["files"], |said| said.lines().count() == 3);
    std::fs::remove_dir_all(&at).unwrap();
    wait_until(home, &["trash"], |said| said.lines().count() == 5);
    at
}

fn restored_now(home: &Path, given: &Path) -> (Option<i32>, String) {
    restored(home, given, "now")
}

/// `fri restore <given> --at <at>`, its exit status and what it says after
/// the line with the time.
fn restored(home: &Path, given: &Path, at: &str) -> (Option<i32>, String) {
    let out = fri(home, &["restore", given.to_str().unwrap(), "--at", at]);
    let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    let rest = said.split_once('\n').map(|(_, rest)| rest.to_owned());
    (out.status.code(), rest.unwrap_or(said))
}

#[test]
fn a_folder_that_once_was_a_file_is_put_back_as_the_folder() {
    let (_root, home, folder, _) = with_tax(&[]);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("Tax"), "a file").unwrap();
    let _agent = watching(&home, &folder);
    let tax = a_file_then_a_folder_deleted(&home, &folder, "Tax");
    let left = format!(
        "The File once at {} itself stays in the Trash: other Files lie below that path\n",
        tax.display()
    );

    let (code, said) = restored_now(&home, &tax);
    assert_eq!(said, format!("    3 Files put back from the Trash\n{left}"));
    assert_eq!(code, Some(0));
    for file in ["a", "b", "c"] {
        assert_eq!(std::fs::read_to_string(tax.join(file)).unwrap(), file);
    }
}

#[test]
fn a_folder_on_the_disk_that_once_was_a_file_is_restored() {
    let (_root, home, folder, _) = with_tax(&[]);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("Doc"), "a file").unwrap();
    let _agent = watching(&home, &folder);
    let doc = a_file_then_a_folder_deleted(&home, &folder, "Doc");
    std::fs::create_dir(&doc).unwrap();

    let (code, said) = restored_now(&home, &doc);
    assert_eq!(
        said,
        format!(
            "    3 Files put back from the Trash\n\
             The File once at {} itself stays in the Trash: other Files lie below that path\n",
            doc.display()
        )
    );
    assert_eq!(code, Some(0));
    assert_eq!(std::fs::read_to_string(doc.join("b")).unwrap(), "b");
}

#[test]
fn a_file_never_takes_the_place_of_a_folder_restored_with_it() {
    let (_root, home, folder, _) = with_tax(&[]);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("Tax"), "a file").unwrap();
    let _agent = watching(&home, &folder);
    let tax = a_file_then_a_folder_deleted(&home, &folder, "Tax");

    let (code, said) = restored_now(&home, &folder);
    assert_eq!(
        said,
        format!(
            "    3 Files put back from the Trash\n\
             1 File could not be restored:\n  \
             {}: other Files lie below this path, which cannot be both a file and a folder\n",
            tax.display()
        )
    );
    assert_eq!(code, Some(1));
    for file in ["a", "b", "c"] {
        assert_eq!(std::fs::read_to_string(tax.join(file)).unwrap(), file);
    }
}

/// A symbolic link where a folder was leads to another File, which is not
/// restored in the name of the one in the Trash.
#[test]
fn a_file_behind_a_symbolic_link_is_not_restored_for_the_one_in_the_trash() {
    let (_root, home, folder, tax) = with_tax(&["old/a"]);
    let other = folder.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("a"), "first").unwrap();
    let _agent = watching(&home, &folder);
    let at = [other.join("a"), tax.join("old/a")]
        .map(|file| listed_times(&home, &file).remove(0))
        .into_iter()
        .max()
        .unwrap();
    std::fs::write(other.join("a"), "second").unwrap();
    wait_for_versions(&home, &other.join("a"), 2);
    std::fs::remove_dir_all(tax.join("old")).unwrap();
    wait_until(&home, &["trash"], |said| said.lines().count() == 2);
    std::os::unix::fs::symlink(&other, tax.join("old")).unwrap();

    let out = fri(&home, &["restore", tax.to_str().unwrap(), "--at", &at]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!(
            "1 File could not be restored:\n  {}: this path now leads to {}\n",
            tax.join("old/a").display(),
            other.join("a").display()
        )
    );
    assert_eq!(std::fs::read_to_string(other.join("a")).unwrap(), "second");
}

/// A folder restored to a time is as it was then: a File in the Trash by
/// then, to the millisecond, stays there. `--at now` brings back every one.
#[test]
fn a_folder_restored_to_a_time_leaves_what_was_in_the_trash_by_then() {
    let (_root, home, folder, tax) = with_tax(&["before", "after"]);
    let _agent = watching(&home, &folder);
    let given = tax.to_str().unwrap();
    let deleted = |name: &str| {
        let file = tax.join(name);
        std::fs::remove_file(&file).unwrap();
        let file = file.to_str().unwrap();
        wait_until(&home, &["trash"], |said| said.contains(file));
        ok(fri(&home, &["trash", file]))[..23].to_owned()
    };
    let at = deleted("before");
    deleted("after");

    // At the very time it went there.
    let said = ok(fri(&home, &["restore", given, "--at", &at]));
    let left = "    1 File already in the Trash then, left there\n";
    assert_eq!(
        said,
        format!("Restored {given} to {at}:\n    1 File put back from the Trash\n{left}")
    );
    assert!(tax.join("after").is_file() && !tax.join("before").exists());

    // All that is below was in the Trash then.
    std::fs::remove_file(tax.join("after")).unwrap();
    let after = tax.join("after").to_str().unwrap().to_owned();
    wait_until(&home, &["trash"], |said| said.contains(&after));
    let (code, said) = restored(&home, &tax, "2100-01-01");
    assert_eq!(code, Some(0));
    assert_eq!(said, "    2 Files already in the Trash then, left there\n");
    assert!(!tax.join("before").exists() && !tax.join("after").exists());

    let (code, said) = restored(&home, &tax, "now");
    assert_eq!(code, Some(0));
    assert_eq!(said, "    2 Files put back from the Trash\n");
}

/// One millisecond before it went to the Trash, a File was still there.
#[test]
fn a_file_that_went_to_the_trash_just_after_the_time_is_put_back() {
    let (_root, home, folder, tax) = with_tax(&["a"]);
    let _agent = watching(&home, &folder);
    std::fs::remove_file(tax.join("a")).unwrap();
    let listed = wait_until(&home, &["trash"], |said| said.lines().count() == 2);
    let then: jiff::civil::DateTime = listed[..23].parse().unwrap();
    let before = then - jiff::SignedDuration::from_millis(1);

    let (code, said) = restored(&home, &tax, &format!("{before:.3}"));
    assert_eq!(code, Some(0));
    assert_eq!(said, "    1 File put back from the Trash\n");
    assert!(tax.join("a").is_file());
}

/// A file moved to where a folder was is restored with the folder above
/// it, as by its own path; only what was below that path is refused.
#[test]
fn a_file_standing_where_a_folder_was_is_restored_and_those_below_it_refused() {
    let (_root, home, folder, tax) = with_tax(&["a", "2025/b"]);
    let letter = folder.join("letter");
    std::fs::write(&letter, "first").unwrap();
    let _agent = watching(&home, &folder);
    let at = [letter.clone(), tax.join("a"), tax.join("2025/b")]
        .map(|file| listed_times(&home, &file).remove(0))
        .into_iter()
        .max()
        .unwrap();
    std::fs::write(&letter, "second").unwrap();
    wait_for_versions(&home, &letter, 2);
    std::fs::remove_dir_all(&tax).unwrap();
    wait_until(&home, &["trash"], |said| said.lines().count() == 3);
    std::fs::rename(&letter, &tax).unwrap();
    let moved = format!("{}\n", tax.display());
    wait_until(&home, &["files"], |said| said.ends_with(&moved));

    let (code, said) = restored(&home, &folder, &at);
    let tax_shown = tax.display();
    assert_eq!(
        said,
        format!(
            "    1 File restored to an earlier Version\n\
             2 Files could not be restored:\n  \
             {tax_shown}/2025/b: a file stands at {tax_shown}\n  \
             {tax_shown}/a: a file stands at {tax_shown}\n"
        )
    );
    assert_eq!(code, Some(1));
    assert_eq!(std::fs::read_to_string(&tax).unwrap(), "first");
}

/// #356: `fri trash` goes on listing a File whose path another took, and
/// restoring that path, or its folder, says why it stays there.
#[test]
fn a_file_in_the_trash_whose_path_is_taken_is_listed_and_said_to_stay_there() {
    let (_root, home, _folder, tax) = with_tax(&["a.pdf", "b.pdf"]);
    let (a, b) = (tax.join("a.pdf"), tax.join("b.pdf"));
    let _agent = watching(&home, &tax);
    std::fs::remove_file(&a).unwrap();
    let listed = wait_until(&home, &["trash"], |said| said.lines().count() == 2);
    std::fs::rename(&b, &a).unwrap();
    wait_until(&home, &["files"], |said| said.contains("a.pdf"));
    assert_eq!(ok(fri(&home, &["trash"])), listed);

    let path = a.to_str().unwrap();
    let (code, said) = restored_now(&home, &a);
    assert_eq!(code, Some(0), "{said}");
    let stays = format!(
        "1 other File deleted from {path} stays in the Trash, as its path is taken: to put it \
         back, move or rename the file there now, then restore {path} again\n"
    );
    assert!(said.ends_with(&stays), "{said}");
    // Also where the File there now is no answer.
    let (code, said) = restored(&home, &a, "2001-01-01");
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains(stays.trim_end()), "{said}");
    let (code, said) = restored_now(&home, &tax);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.ends_with(
            "    1 File already as it was then\n    \
             1 File left in the Trash, as another has its path now\n"
        ),
        "{said}"
    );
    assert_eq!(ok(fri(&home, &["trash"])), listed);

    std::fs::rename(&a, &b).unwrap();
    wait_until(&home, &["files"], |said| said.contains("b.pdf"));
    let said = ok(fri(&home, &["restore", path, "--at", "now"]));
    assert!(said.starts_with(&format!("Put {path} back from the Trash")));
    assert_eq!(said.lines().count(), 1, "{said}");
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        format!("{path} at first")
    );
}
