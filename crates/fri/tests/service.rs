//! `fri service`, against stand-ins for `systemctl` and `launchctl` that
//! only record how they were called: no real service is ever loaded, and
//! every file is written under a temporary HOME.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The Agent binary, built by cargo next to `fri`, where `fri service`
/// looks for it.
fn agent_exe() -> PathBuf {
    let fri = PathBuf::from(env!("CARGO_BIN_EXE_fri"));
    let mut build = Command::new(env!("CARGO"));
    build.args(["build", "-q", "-p", "fridrive-agent"]);
    if fri.parent().and_then(Path::file_name) == Some("release".as_ref()) {
        build.arg("--release");
    }
    assert!(build.status().unwrap().success());
    fri.with_file_name("fridrive-agent").canonicalize().unwrap()
}

/// A temporary HOME whose PATH holds only stand-ins for the service tools.
struct Machine {
    root: tempfile::TempDir,
}

impl Machine {
    /// Stand-ins that record their arguments and exit with `code`.
    fn new(code: i32) -> Machine {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for tool in ["systemctl", "launchctl"] {
            let script = bin.join(tool);
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\necho \"{tool} $*\" >> \"{}\"\nexit {code}\n",
                    root.path().join("calls").display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Machine { root }
    }

    fn home(&self) -> &Path {
        self.root.path()
    }

    fn fri(&self, args: &[&str]) -> Output {
        self.run(Path::new(env!("CARGO_BIN_EXE_fri")), args)
    }

    fn run(&self, fri: &Path, args: &[&str]) -> Output {
        Command::new(fri)
            .env_clear()
            .env("PATH", self.home().join("bin"))
            .env("HOME", self.home())
            .env("FRIDRIVE_HOME", self.home().join("fridrive"))
            .args(args)
            .output()
            .unwrap()
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.home().join("calls")).unwrap_or_default()
    }

    fn job_file(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home()
                .join("Library/LaunchAgents/org.fridrive.agent.plist")
        } else {
            self.home()
                .join(".config/systemd/user/fridrive-agent.service")
        }
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

#[test]
fn install_runs_the_agent_at_login_and_after_a_crash() {
    let agent = agent_exe();
    let machine = Machine::new(0);
    let out = machine.fri(&["service", "install"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let job = std::fs::read_to_string(machine.job_file()).unwrap();
    let home = machine.home().join("fridrive");
    let calls = machine.calls();
    if cfg!(target_os = "macos") {
        assert!(
            job.contains(&format!("<string>{}</string>", agent.display())),
            "{job}"
        );
        assert!(
            job.contains(&format!("<string>{}</string>", home.display())),
            "{job}"
        );
        assert!(job.contains("<key>RunAtLoad</key>\n\t<true/>"), "{job}");
        assert!(
            job.contains("<key>SuccessfulExit</key>\n\t\t<false/>"),
            "{job}"
        );
        assert!(calls.contains("launchctl bootstrap gui/"), "{calls}");
        assert!(
            calls.contains(&machine.job_file().display().to_string()),
            "{calls}"
        );
    } else {
        assert!(
            job.contains(&format!("ExecStart=\"{}\"", agent.display())),
            "{job}"
        );
        assert!(
            job.contains(&format!("Environment=\"FRIDRIVE_HOME={}\"", home.display())),
            "{job}"
        );
        assert!(job.contains("Restart=on-failure"), "{job}");
        // Another Agent holding the lock exits 3, which is not retried.
        assert!(job.contains("RestartPreventExitStatus=3"), "{job}");
        assert!(job.contains("StartLimitBurst=5"), "{job}");
        assert!(job.contains("WantedBy=default.target"), "{job}");
        assert_eq!(
            calls,
            "systemctl --user daemon-reload\n\
             systemctl --user enable fridrive-agent.service\n\
             systemctl --user restart fridrive-agent.service\n"
        );
    }
}

#[test]
fn remove_stops_the_agent_and_deletes_the_job() {
    let _ = agent_exe();
    let machine = Machine::new(0);
    assert!(machine.fri(&["service", "install"]).status.success());
    std::fs::remove_file(machine.home().join("calls")).unwrap();

    let out = machine.fri(&["service", "remove"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    assert!(!machine.job_file().exists());
    let calls = machine.calls();
    if cfg!(target_os = "macos") {
        assert!(calls.starts_with("launchctl bootout gui/"), "{calls}");
        assert!(calls.contains("/org.fridrive.agent"), "{calls}");
    } else {
        assert_eq!(
            calls,
            "systemctl --user disable --now fridrive-agent.service\n\
             systemctl --user daemon-reload\n"
        );
    }

    let again = machine.fri(&["service", "remove"]);
    assert!(again.status.success());
    assert!(text(again.stdout).contains("not installed"));
}

#[test]
fn install_reports_a_service_manager_that_refuses() {
    let _ = agent_exe();
    let machine = Machine::new(1);
    let out = machine.fri(&["service", "install"]);
    assert!(!out.status.success());
    let err = text(out.stderr);
    assert!(err.contains("failed"), "{err}");
    // It is what starts the Agent, so it does not ask for itself.
    assert!(!err.contains("not running"), "{err}");
}

/// As a package links `fri` into a folder on `PATH`, without the Agent.
#[test]
fn install_through_a_link_to_fri_runs_the_agent_beside_the_real_one() {
    let agent = agent_exe();
    let machine = Machine::new(0);
    let link = machine.home().join("fri");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fri"), &link).unwrap();
    let out = machine.run(&link, &["service", "install"]);
    assert!(out.status.success(), "{}", text(out.stderr));
    let job = std::fs::read_to_string(machine.job_file()).unwrap();
    assert!(job.contains(&agent.display().to_string()), "{job}");
}

#[test]
fn install_refuses_while_an_agent_started_by_hand_runs() {
    let agent = agent_exe();
    let machine = Machine::new(0);
    let home = machine.home().join("fridrive");
    let mut running = Command::new(&agent)
        .env("FRIDRIVE_HOME", &home)
        .env("FRIDRIVE_LINKS", "direct")
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !home.join("agent.sock").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the Agent never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // A second Agent, as the service would start, exits 3, not as a crash.
    let second = Command::new(&agent)
        .env("FRIDRIVE_HOME", &home)
        .env("FRIDRIVE_LINKS", "direct")
        .output()
        .unwrap();
    let out = machine.fri(&["service", "install"]);
    let _ = running.kill();
    let _ = running.wait();

    assert_eq!(second.status.code(), Some(3));
    assert!(!out.status.success());
    let err = text(out.stderr);
    assert!(err.contains("already running"), "{err}");
    assert!(!machine.job_file().exists());
    assert_eq!(machine.calls(), "");
}

/// An Agent that answers but shares no protocol version with this `fri`
/// still holds the lock, so install refuses as for any running Agent.
#[test]
fn install_refuses_while_an_agent_of_another_protocol_runs() {
    use std::io::{BufRead, BufReader, Write};
    let machine = Machine::new(0);
    let home = machine.home().join("fridrive");
    std::fs::create_dir_all(&home).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(home.join("agent.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            let mut out = stream.try_clone().unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).unwrap();
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            let refusal = serde_json::json!({
                "jsonrpc": "2.0", "id": request["id"],
                "error": {
                    "code": -32010, "message": "the Agent speaks protocol 99",
                    "data": {
                        "reason": "wrong_protocol",
                        "protocols": {"min": 99, "max": 99}, "update": "client",
                    },
                },
            });
            let _ = writeln!(out, "{refusal}");
        }
    });

    let out = machine.fri(&["service", "install"]);
    assert!(!out.status.success());
    let err = text(out.stderr);
    assert!(err.contains("already running"), "{err}");
    assert!(!machine.job_file().exists());
    assert_eq!(machine.calls(), "");
}
