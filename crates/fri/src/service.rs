//! `fri service`: runs the Agent at every login, and again after a crash,
//! as a systemd user service on Linux and a launchd job on the Mac.
//!
//! `fri` only writes the OS's own file for the job and asks `systemctl` or
//! `launchctl` (found on `PATH`) to load it; it touches no Agent state.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use std::time::{Duration, Instant};

use fridrive_protocol::{Client, ClientError, EXIT_ALREADY_RUNNING, home, socket_path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const UNIT: &str = "fridrive-agent.service";
const LABEL: &str = "org.fridrive.agent";
/// The Agent's log on the Mac, in the user's home.
pub const MAC_LOG: &str = "Library/Logs/fridrive-agent.log";

pub async fn install() -> Result<()> {
    let agent = agent_exe()?;
    // Written into the job, so the Agent uses the folder this `fri` talks
    // to, whatever environment the OS starts it with.
    let home = home()?;
    let file = job_file()?;
    // An Agent started some other way holds the lock, so the service's own
    // could never start, even one that speaks another protocol. Once
    // installed, the Agent answering is the service's, which a reinstall
    // replaces.
    let answers = matches!(
        Client::connect(&socket_path(&home)).await,
        Ok(_) | Err(ClientError::WrongProtocol { .. })
    );
    if !file.exists() && answers {
        return Err(format!(
            "an Agent is already running for {}; stop it, then run `fri service install` again",
            home.display()
        )
        .into());
    }
    let job = if cfg!(target_os = "macos") {
        plist(&agent, &home, &user_home()?.join(MAC_LOG))
    } else {
        unit(&agent, &home)
    };
    let dir = file.parent().expect("the job file is in a folder");
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::fs::write(&file, job).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    if cfg!(target_os = "macos") {
        // Unloads the job a previous install left, so this one replaces it,
        // and waits until it is gone: bootstrap fails while it is not.
        let target = launchd_target();
        let _ = quietly("launchctl", &["bootout", &target]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while quietly("launchctl", &["print", &target]) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        // Undoes any `launchctl disable`, which would make bootstrap fail.
        run("launchctl", &["enable", &target])?;
        run(
            "launchctl",
            &["bootstrap", &launchd_domain(), path_str(&file)?],
        )?;
    } else {
        run("systemctl", &["--user", "daemon-reload"])?;
        run("systemctl", &["--user", "enable", UNIT])?;
        // Restart, not start, so a reinstall runs the Agent named now.
        run("systemctl", &["--user", "restart", UNIT])?;
    }
    println!(
        "Installed {}.\nThe Agent runs now, at every login, and again after a crash.",
        file.display()
    );
    Ok(())
}

pub fn remove() -> Result<()> {
    let file = job_file()?;
    if !file.exists() {
        println!("The Agent is not installed as a service; nothing to remove.");
        return Ok(());
    }
    if cfg!(target_os = "macos") {
        // Fails when the job is already unloaded, which is what is wanted.
        let _ = quietly("launchctl", &["bootout", &launchd_target()]);
    } else {
        run("systemctl", &["--user", "disable", "--now", UNIT])?;
    }
    std::fs::remove_file(&file).map_err(|e| format!("cannot remove {}: {e}", file.display()))?;
    if !cfg!(target_os = "macos") {
        run("systemctl", &["--user", "daemon-reload"])?;
    }
    println!(
        "Removed {}.\nThe Agent is stopped and no longer starts at login.",
        file.display()
    );
    Ok(())
}

/// The Agent installed next to this `fri`, as cargo builds and installs
/// them, or next to the real one when this is a link to it: Linux names the
/// real one anyway, the Mac the link.
fn agent_exe() -> Result<PathBuf> {
    let fri = std::env::current_exe()?;
    let real = fri.canonicalize().unwrap_or_else(|_| fri.clone());
    agent_beside(&fri, &real)
}

/// The Agent next to `fri` as it was started, else next to the `real` one.
/// The first is not resolved further, so a link that outlives upgrades, such
/// as Homebrew's, stays the path the job runs.
fn agent_beside(fri: &Path, real: &Path) -> Result<PathBuf> {
    let mut places = vec![fri.with_file_name("fridrive-agent")];
    if real != fri {
        places.push(real.with_file_name("fridrive-agent"));
    }
    if let Some(agent) = places.iter().find(|agent| agent.is_file()) {
        return Ok(agent.clone());
    }
    let none: Vec<_> = (places.iter().map(|p| format!("no {}", p.display()))).collect();
    Err(format!(
        "the Agent is not next to fri ({}); install both together",
        none.join(", ")
    )
    .into())
}

/// Where the OS looks for this user's job: `~/Library/LaunchAgents` on the
/// Mac, the systemd user unit folder under `XDG_CONFIG_HOME` on Linux.
fn job_file() -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        return Ok(user_home()?.join(format!("Library/LaunchAgents/{LABEL}.plist")));
    }
    // The XDG spec says to ignore a relative XDG_CONFIG_HOME.
    let config = match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => dir,
        _ => user_home()?.join(".config"),
    };
    Ok(config.join("systemd/user").join(UNIT))
}

fn user_home() -> Result<PathBuf> {
    Ok(std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .ok_or("HOME is not set to an absolute path")?)
}

fn path_str(path: &Path) -> Result<&str> {
    Ok(path
        .to_str()
        .ok_or_else(|| format!("{} is not valid UTF-8", path.display()))?)
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if !status.success() {
        return Err(format!("`{program} {}` failed ({status})", args.join(" ")).into());
    }
    Ok(())
}

/// Whether `program` succeeds, with its output hidden.
fn quietly(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn launchd_domain() -> String {
    // SAFETY: getuid cannot fail and touches no memory.
    format!("gui/{}", unsafe { libc::getuid() })
}

fn launchd_target() -> String {
    format!("{}/{LABEL}", launchd_domain())
}

/// The systemd user unit. `Restart=on-failure` starts the Agent again after
/// a crash but not after it is stopped, nor when another Agent holds the
/// lock; one that keeps failing is given up on after 5 starts in 5 minutes.
/// `default.target` starts it at login.
fn unit(agent: &Path, home: &Path) -> String {
    format!(
        "[Unit]\n\
         Description=FriDrive Agent\n\
         StartLimitIntervalSec=300\n\
         StartLimitBurst=5\n\
         \n\
         [Service]\n\
         ExecStart={}\n\
         Environment={}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         RestartPreventExitStatus={EXIT_ALREADY_RUNNING}\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        systemd_quoted(&agent.to_string_lossy(), true),
        systemd_quoted(&format!("FRIDRIVE_HOME={}", home.to_string_lossy()), false),
    )
}

/// `value` in double quotes, with what systemd would otherwise expand
/// escaped: specifiers (`%`) everywhere, variables (`$`) in commands.
fn systemd_quoted(value: &str, command: bool) -> String {
    let mut out = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    if command {
        out = out.replace('$', "$$");
    }
    format!("\"{out}\"")
}

/// The launchd job. `RunAtLoad` starts the Agent at login; `KeepAlive`
/// starts it again when it crashes or exits with an error, not when it is
/// stopped cleanly.
fn plist(agent: &Path, home: &Path, log: &Path) -> String {
    let [agent, home, log] = [agent, home, log].map(|p| xml_escaped(&p.to_string_lossy()));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{agent}</string>
	</array>
	<key>EnvironmentVariables</key>
	<dict>
		<key>FRIDRIVE_HOME</key>
		<string>{home}</string>
	</dict>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
		<key>Crashed</key>
		<true/>
	</dict>
	<key>StandardErrorPath</key>
	<string>{log}</string>
</dict>
</plist>
"#
    )
}

fn xml_escaped(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn the_agent_is_found_beside_fri_as_started_then_beside_the_real_one() {
        let [links, real] = [(); 2].map(|()| tempfile::tempdir().unwrap());
        let [link, fri] = [&links, &real].map(|dir| dir.path().join("fri"));
        std::fs::write(&fri, "").unwrap();
        symlink(&fri, &link).unwrap();
        let [linked, agent] = [&links, &real].map(|dir| dir.path().join("fridrive-agent"));

        let none = agent_beside(&link, &fri).unwrap_err().to_string();
        for place in [&linked, &agent] {
            assert!(none.contains(&place.display().to_string()), "{none}");
        }
        // One place is named once.
        let none = agent_beside(&fri, &fri).unwrap_err().to_string();
        assert_eq!(none.matches("fridrive-agent").count(), 1, "{none}");

        std::fs::write(&agent, "").unwrap();
        assert_eq!(agent_beside(&link, &fri).unwrap(), agent);

        // A link that outlives upgrades, as Homebrew's, is kept.
        symlink(&agent, &linked).unwrap();
        assert_eq!(agent_beside(&link, &fri).unwrap(), linked);
    }
}
