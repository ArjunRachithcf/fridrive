//! `fri`, the FriDrive command line. A thin client: it only talks to the
//! Agent over the local socket and never opens the database or keys (ADR 0002).
//! Proton Drive is signed in through the Agent too (`proton_sign_in`); only
//! with an Agent from before that call does it run the Proton Drive CLI's
//! `auth login` itself, in the user's terminal. Either way the sign-in is
//! in the browser, the session is the CLI's own, and FriDrive never sees
//! the password.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use fridrive_protocol::{
    Activity, Alert, AlertKind, Client, ClientError, Done, Event, Failing, FailingKind, FileEntry,
    FileList, FileVersions, Got, Health, HeldBack, JoinAsking, JoinState, LeftOutKind, ListFiles,
    Media, Need, Next, OldChunkWait, PROTOCOL_VERSION, PhraseWord, Pinned, PinnedWhy, Problem,
    ProblemKind, REMOVAL_START, Reason, Refuse, Restored, Review, RpcError, Rule, SamePathAnswer,
    SetRule, ShortFile, SkippedEntry, SkippedKind, Status, Stop, StopKind, StoreAdded, StoreEntry,
    StoreStatus, Unmeetable, Unreached, Unwatched, Watched, home, proton_cli, socket_path,
};
use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use zeroize::{Zeroize, Zeroizing};

mod service;

/// The Proton Drive folder `fri store add proton` uses when none is given.
const PROTON_FOLDER: &str = "/my-files/FriDrive";

const USAGE: &str = "usage: fri <command>

commands:
  init           create a new Library on this Device
  invite         show a ticket one more Device can join this Library with,
                 for the next 10 minutes
  join <ticket>  ask the Device that showed this ticket to let this Device
                 into its Library; shows a code and waits until that
                 Device approves it. On a Device that stopped (see `fri
                 status`), it joins again as a new Device, and approving
                 it removes the old one; one that joined but never
                 learned it was approved joins again in its place. On a
                 recovered Device whose takeover waits for its code, or
                 whose code was typed back while a Device taken as lost
                 may still run, it asks that Device to approve it with
                 that code instead; so does any other recovered Device
                 that Device does not know, with a new code
  approve <code> [--replacing <device>]
                 let the Device asking to join with this code into the
                 Library; one joining in place of a Device that stopped is
                 let in only with --replacing naming that Device, which is
                 then removed. On a recovered Device, its own takeover
                 code confirms the takeover, when no other Device runs
  refuse <device>
                 turn away the Device asking to join, named by its key or
                 the start of it, as `fri status` lists it
  devices        list the Devices in the Library: each one's name, key,
                 platform, Stores and how syncing with it goes
  devices rename <device> <name>
                 give a Device, named by its key or the start of it, a new
                 name, shown on every Device; until then it goes by its
                 host name
  devices remove [--yes] <device>
                 remove a Device, named by its key or at least its first 8
                 characters, from the Library for good, as when it was lost
                 or its key was copied: nothing it does after counts, on
                 any Device, and it can come back only by joining again as
                 a new Device. It keeps the Library's key: removing it does
                 not take back what it can already read. It names the
                 Device and asks for a yes first; --yes removes it without
                 asking, as standard input that is not a terminal needs
  recover [<store folder>...] [--proton [<folder>]]
                 rebuild the Library on this Device, once every Device is
                 lost, from its Recovery phrase (asked for, or read from
                 standard input) and the Stores it kept Copies in: folders
                 on disks, and with --proton a folder in your Proton Drive
                 (by default /my-files/FriDrive), reached through the
                 Proton Drive CLI, signing in as `store add --proton`
                 does. This Device keeps Copies in them from now on,
                 except that a Proton folder is only read until a code
                 it shows is confirmed, as the Device that reached it
                 may still run (`fri status` shows the code again). Its
                 Files are Placeholders here until `fri get` fetches them.
                 On a Device that stopped with no other Device to approve
                 it joining again, it replaces the old Device
  add <folder>   watch a folder and keep a Version of every saved change,
                 but for caches (as `node_modules`, the `bin`, `include`,
                 `lib` and `lib64` of a Python environment, and folders a
                 tool marked with a CACHEDIR.TAG), files programs
                 write while they work (as `.tmp`, `.part` and `~` files)
                 and symbolic links
  folders        list every watched folder: how many Files the Library
                 holds in it, how many items in it are not recorded, and
                 whether it is missing
  unwatch <folder>
                 stop watching a folder, also one that is missing, by the
                 path `folders` shows. Its Files stay in the Library with
                 every Version and Copy, whatever becomes of the folder;
                 changes in it are no longer recorded, until `add` watches
                 it again
  skipped [<folder>]
                 list what is not recorded in the watched folders, or in
                 one of them, and why
  status         show the Library's state: when this Device last synced
                 with each other one, when each Store last had a Copy put
                 in it, what cannot be reached, and which Files have fewer
                 Copies than the Rule asks for
  status --problems
                 list everything that is wrong on this Device, such as each
                 file it cannot read, one per line; `status` shows the first
                 few
  store add [--same-disk] <folder>
                 keep encrypted Copies in a folder, such as one on an
                 external drive; --same-disk accepts a folder on the disk
                 FriDrive's own storage is on, whose Copies are lost with it
  store add --proton [<folder>]
                 keep encrypted Copies, offsite, in a folder of your Proton
                 Drive (by default /my-files/FriDrive), made if it is not
                 there, through the official Proton Drive CLI
                 (`proton-drive`). When it is signed out, its sign-in opens
                 in your browser; FriDrive never sees your password
  store remove [--lost [--yes]] <store>
                 retire a Store gone for good, such as a lost or broken
                 disk, named by its folder as `fri status` shows it or by
                 its id or at least its first 8 characters: its Copies no
                 longer count, and those the Rule needs are made again in
                 other Stores, or kept in a Device's Vault as a last
                 resort. Nothing in it is deleted. --lost retires it even
                 when it holds the only Copy of a Version, which is then
                 lost, once a yes is given to how many are lost; --yes
                 retires it without asking, as standard input that is not
                 a terminal needs. A Store this Device has not
                 reached for 90 days is retired on its own, after `fri
                 status` warned of it for 30 days, unless it holds such a
                 Copy
  rules          show the Rule every File follows, and every File short
                 of it
  rules --copies <n> [--media <m>] [--offsite [<k>]]
                 keep at least n Copies of every Version, on m kinds of
                 media (a Device's disk, an external disk, the cloud; 1 if
                 not given), k of them offsite, in a different place or
                 provider such as Proton Drive (1 for --offsite alone);
                 only Copies held encrypted in a Store count, never the
                 original in a watched folder. The flags go in any order
  old-chunks [<days> | never]
                 show, or set, how long this Device's Vault waits, once
                 every other Device has shown its Catalog lacks none of
                 this Device's changes, before it frees what it kept from
                 before it counted its writes, and old chunks no Version
                 names as crashes leave: 30 days unless set, from 1 to
                 3650. The
                 wait lets a Catalog restored from a backup show itself
                 first; `never` keeps them for good
  files [--newest | --unreached] [<text>]
                 list every File in the Library, whichever Device saved
                 it, or only those whose path holds <text>, whatever its
                 case; a Placeholder's contents are not on this Device yet.
                 By path, or with --newest by when each changed, the last
                 first; with --unreached only those with a Version no Device
                 reaches a Copy of any more
  get <file> [<to>]
                 write the newest Version of a File, as `fri files` lists
                 it, to <to> (by default its name in this folder), never
                 over anything there; a Placeholder is read first from
                 a Store or downloaded from a Device that holds it, and
                 stays on this Device
  week           show what was kept today and in the six days before, on
                 every Device, day by day
  versions <file>
                 list a File's Versions, oldest first
  review         list the questions FriDrive could not settle on its own,
                 such as two Devices with different files at one path;
                 both are kept until answered, and nothing waits on them
  review <id> same | different
                 answer one, named by its id or the start of it: `same`
                 makes them one File, the one modified last its newest
                 Version; `different` keeps two Files and renames the one
                 found second after its Device. The answer reaches every
                 Device
  trash [<text>] list the Files in the Trash, or only those whose path holds
                 <text>, whatever its case, with when each went there
  restore <file or folder> --at <time | now>
                 bring back the last Version in history, as `versions`
                 lists it, recorded by that time; the one it has now stays
                 in history. A File in the Trash is put back first, unless
                 another File has its path now: that one is restored. The
                 restored file keeps the permissions of the one it replaces,
                 not its owner, extended attributes or ACLs. `now` takes
                 the newest Version. A folder brings back every File below
                 it, but leaves one first saved after that time as it is,
                 and one already in the Trash then in the Trash; `--at now`
                 brings everything back. A File moved out of the folder
                 since is not below it now, and is not touched. A folder
                 above the watched folders restores every File below it, in
                 each of them
  service install
                 run the Agent now, at every login, and again after a
                 crash: a systemd user service on Linux, a launchd job on
                 the Mac; it uses the FriDrive folder this fri uses. On
                 Linux it stops at logout unless lingering is on
                 (`loginctl enable-linger`), as a headless machine needs
  service remove stop the Agent and stop starting it at login

Versions are timed by when FriDrive recorded them, not by the file's
modified time: changes made while the Agent was stopped are recorded, and
timed, when it starts again.

times are local, as `fri versions` shows them (2026-12-04 14:30:05.123), or
shorter (2026-12-04 14:30, 2026-12-04), or RFC 3339 (2026-12-04T13:30:05Z);
a time covers all of its last unit, so 14:30 means up to 14:30:59.";

fn main() {
    // A path given may be any bytes, as an old Latin-1 name on Linux:
    // commands taking a File or folder read it from `paths`, as given.
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let args: Vec<String> = paths
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("can start the runtime");
    let result = match args.first().map(String::as_str) {
        Some("--version") => {
            println!(
                "fri {} (protocol {PROTOCOL_VERSION})",
                env!("CARGO_PKG_VERSION")
            );
            Ok(())
        }
        Some("init") => runtime.block_on(init()),
        Some("status") if args.len() == 1 => runtime.block_on(status()),
        Some("status") if args[1..] == ["--problems"] => runtime.block_on(problems()),
        Some("invite") if args.len() == 1 => runtime.block_on(invite()),
        Some("join") if args.len() == 2 => runtime.block_on(join(&args[1])),
        Some("approve") if args.len() == 2 => runtime.block_on(approve(&args[1], None)),
        Some("approve") if args.len() == 4 && args[2] == "--replacing" => {
            runtime.block_on(approve(&args[1], Some(&args[3])))
        }
        Some("refuse") if args.len() == 2 => runtime.block_on(refuse(&args[1])),
        Some("devices") if args.len() == 1 => runtime.block_on(devices()),
        Some("devices") if args.len() >= 3 && args[1] == "remove" => match &args[2..] {
            [device] => runtime.block_on(remove_device(device, false)),
            [yes, device] | [device, yes] if yes == "--yes" => {
                runtime.block_on(remove_device(device, true))
            }
            _ => {
                eprintln!("{USAGE}");
                std::process::exit(2);
            }
        },
        Some("devices") if args.len() >= 4 && args[1] == "rename" => {
            runtime.block_on(rename_device(&args[2], &args[3..].join(" ")))
        }
        Some("recover") if args.len() >= 2 => {
            // Folders on disks, then --proton with at most one folder.
            let at = args.iter().position(|a| a == "--proton");
            let (folders, proton) = match at {
                None => (&paths[1..], None),
                Some(at) if args.len() - at <= 2 => (
                    &paths[1..at],
                    Some(args.get(at + 1).map_or(PROTON_FOLDER, String::as_str)),
                ),
                Some(_) => {
                    eprintln!("fri: --proton takes one Proton Drive folder at most, given last");
                    std::process::exit(2);
                }
            };
            runtime.block_on(recover(folders, proton))
        }
        Some("add") if args.len() == 2 => runtime.block_on(add(&paths[1])),
        Some("folders") if args.len() == 1 => runtime.block_on(folders()),
        Some("unwatch") if args.len() == 2 => runtime.block_on(unwatch(&paths[1])),
        Some("skipped") if args.len() <= 2 => {
            runtime.block_on(skipped(paths.get(1).map(PathBuf::as_path)))
        }
        Some("store") if (3..=4).contains(&args.len()) && args[1..3] == ["add", "--proton"] => {
            runtime.block_on(add_proton_store(
                args.get(3).map_or(PROTON_FOLDER, String::as_str),
            ))
        }
        Some("store") if args.len() == 3 && args[1] == "add" => {
            runtime.block_on(add_store(&paths[2], false))
        }
        Some("store") if args.len() == 4 && args[1] == "add" && args[2] == "--same-disk" => {
            runtime.block_on(add_store(&paths[3], true))
        }
        // --lost and --yes in any order, then the Store.
        Some("store")
            if (3..=5).contains(&args.len())
                && args[1] == "remove"
                && (args[2..args.len() - 1].iter()).all(|a| a == "--lost" || a == "--yes") =>
        {
            let flags = &args[2..args.len() - 1];
            let has = |flag: &str| flags.iter().any(|a| a == flag);
            runtime.block_on(remove_store(
                &args[args.len() - 1],
                has("--lost"),
                has("--yes"),
            ))
        }
        Some("rules") if args.len() == 1 => runtime.block_on(rules()),
        Some("old-chunks") if args.len() <= 2 => runtime.block_on(old_chunks(args.get(1))),
        Some("rules") => runtime.block_on(set_rule(&args[1..])),
        Some("files")
            if args.len() <= 3
                && (args.get(1)).is_some_and(|a| a == "--newest" || a == "--unreached") =>
        {
            let unreached = args[1] == "--unreached";
            runtime.block_on(newest_files(args.get(2).map(String::as_str), unreached))
        }
        Some("files") if args.len() <= 2 => {
            runtime.block_on(files(args.get(1).map(String::as_str)))
        }
        Some("trash") if args.len() <= 2 => {
            runtime.block_on(trash(args.get(1).map(String::as_str)))
        }
        Some("get") if args.len() == 2 || args.len() == 3 => {
            runtime.block_on(get(&paths[1], paths.get(2).map(PathBuf::as_path)))
        }
        Some("week") if args.len() == 1 => runtime.block_on(week()),
        Some("versions") if args.len() == 2 => runtime.block_on(versions(&paths[1])),
        Some("review") if args.len() == 1 => runtime.block_on(review()),
        Some("review") if args.len() == 3 => runtime.block_on(answer(&args[1], &args[2])),
        Some("restore") if args.len() == 4 && args[2] == "--at" => {
            runtime.block_on(restore(&paths[1], &args[3]))
        }
        Some("service") if args.len() == 2 && args[1] == "install" => {
            runtime.block_on(service::install())
        }
        Some("service") if args.len() == 2 && args[1] == "remove" => service::remove(),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        match e.downcast_ref::<ClientError>() {
            Some(ClientError::Rpc(e)) => eprintln!("fri: {}", render_error(e)),
            Some(ClientError::NotRunning(socket)) => eprintln!("fri: {}", not_running(socket)),
            _ => eprintln!("fri: {e}"),
        }
        std::process::exit(1);
    }
}

/// That no Agent listens at `socket`, how to start it and where its log is.
fn not_running(socket: &Path) -> String {
    let log = if cfg!(target_os = "macos") {
        format!("~/{}", service::MAC_LOG)
    } else {
        "journalctl --user -u fridrive-agent -e".into()
    };
    format!(
        "the FriDrive Agent is not running (no socket at {}).
  To run it now and at every login: fri service install
  If it should be running, its log says why it is not:
    {log}",
        socket.display()
    )
}

/// An error from the Agent, with the step it names worded as the `fri`
/// command that takes it, as the Agent names none (ADR 0026).
fn render_error(e: &RpcError) -> String {
    // An Agent from before ADR 0026 names the command itself.
    let named = e.message.contains("`fri ");
    let path = e.data.as_ref().and_then(|d| d.path.as_ref());
    let step = match (e.next_step(), e.reason(), path) {
        (Some(next), _, _) => step(next),
        (None, Reason::SameDisk, Some(path)) => {
            format!(": `fri store add --same-disk {}`", path.display())
        }
        (None, Reason::NoSuchFolder, _) => "; `fri folders` lists them".into(),
        (None, Reason::TakeoverUnreadable, _) => "; `fri status` says what to do".into(),
        (None, _, _) if e.code == RpcError::NO_LIBRARY && !named => "; run `fri init` first".into(),
        (None, _, _) => String::new(),
    };
    format!("{}{step} (code {})", e.message, e.code)
}

/// The `fri` command that takes `next`, to end the sentence that asks for
/// it.
fn step(next: &Next) -> String {
    match next {
        Next::Join { through } => format!(
            "; run `fri invite` on {}, then `fri join <ticket>` here",
            devices_named(through)
        ),
        Next::Recover => {
            "; run `fri recover <store folder>...` here with the Recovery phrase".into()
        }
        Next::Approve { code } => format!(": `fri approve {code}`"),
        Next::ApproveReplacing { code, replacing } => {
            format!(": `fri approve {code} --replacing {}`", short(replacing))
        }
        Next::RemoveDevice { device } => format!(": `fri devices remove {}`", short(device)),
        Next::RemoveStoreLost { store } => format!(": `fri store remove --lost {}`", short(store)),
        Next::Get { file } => format!(": `fri get {} <to>`", file.display()),
        Next::Versions { file } => format!("; `fri versions {}` lists them", file.display()),
        Next::AddStore | Next::AddProtonStore | Next::Invite => {
            format!(": `{}`", adding(next).map_or("", |(_, command)| command))
        }
        Next::Other => String::new(),
    }
}

/// What a step that adds a Store adds, and the `fri` command that takes
/// it.
fn adding(next: &Next) -> Option<(&'static str, &'static str)> {
    match next {
        Next::AddStore => Some(("an external disk", "fri store add <folder>")),
        Next::AddProtonStore => Some(("an offsite Store", "fri store add --proton")),
        Next::Invite => Some(("another Device", "fri invite")),
        _ => None,
    }
}

/// `another Device (ab12cd34, ...)` for these Devices, or any Device of
/// the Library when none is named.
fn devices_named(devices: &[String]) -> String {
    match devices {
        [] => "a Device of this Library".into(),
        devices => {
            let named: Vec<&str> = devices.iter().map(|d| short(d)).collect();
            format!("another Device ({})", named.join(", "))
        }
    }
}

async fn init() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let mut init = agent.init().await?;
    let mut out = std::io::stdout().lock();
    out.write_all(Zeroizing::new(render_phrase(&init.recovery_phrase)).as_bytes())?;
    out.flush()?;
    init.recovery_phrase.zeroize();
    if init.check.is_empty() {
        // An Agent from before the check: only now that the phrase is on
        // screen may it stop giving it out.
        agent.confirm_phrase().await?;
    } else {
        check_phrase(&mut agent, &mut out, &init.check).await?;
    }
    // The Rule a new Library starts with, and the Store it needs (ADR 0022).
    let rule = agent.status().await?.rule;
    writeln!(
        out,
        "\nRule: {}.\n\
         Now each Version is only in this Device's Vault. To meet the Rule, add an offsite Store:\n  \
         fri store add --proton        a folder in your Proton Drive\n\
         See or change the Rule with `fri rules`.",
        rule_sentence(rule)
    )?;
    Ok(())
}

/// Asks for the words of the Recovery phrase at `check` (ADR 0026, point
/// 11), and again for those the Agent finds wrong, until it confirms the
/// phrase. At a terminal the phrase is cleared from the screen first, so
/// the words come from where the user wrote it down. Reading standard
/// input blocks, which holds up nothing: this is `fri`'s only call.
async fn check_phrase(
    agent: &mut Client,
    out: &mut impl Write,
    check: &[u32],
) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::IsTerminal;
    let not_confirmed = || -> Box<dyn std::error::Error> {
        "the Recovery phrase is not confirmed, so this Device still gives it out: \
         run `fri init` again to see it"
            .into()
    };
    let read = |line: &mut Zeroizing<String>| -> Result<(), Box<dyn std::error::Error>> {
        line.zeroize();
        match std::io::stdin().read_line(line)? {
            0 => Err(not_confirmed()),
            _ => Ok(()),
        }
    };
    let mut line = Zeroizing::new(String::new());
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        write!(out, "\nPress Enter once you have written it down. ")?;
        out.flush()?;
        read(&mut line)?;
        // The screen and what scrolled off it.
        write!(out, "\x1b[2J\x1b[3J\x1b[H")?;
    }
    writeln!(
        out,
        "\nTo check you wrote it down, type words {} of it.",
        numbers(check)
    )?;
    let mut asked = check.to_vec();
    let mut shown: Vec<u32> = check.to_vec();
    let mut words: Vec<PhraseWord> = Vec::new();
    loop {
        for &position in &asked {
            write!(out, "Word {position}: ")?;
            out.flush()?;
            read(&mut line)?;
            words.retain(|w| w.position != position);
            words.push(PhraseWord {
                position,
                word: line.trim().to_owned(),
            });
        }
        match agent.confirm_phrase_with(&words).await {
            Ok(()) => return Ok(()),
            Err(ClientError::Rpc(err))
                if err.reason() == Reason::WrongWords && !err.phrase_positions().is_empty() =>
            {
                asked = err.phrase_positions().to_vec();
                let plural = if asked.len() == 1 { "" } else { "s" };
                // Others than those asked, as when the Agent restarted or
                // another client called `init` meanwhile.
                if asked.iter().all(|p| shown.contains(p)) {
                    writeln!(
                        out,
                        "\nNot what your Recovery phrase has there. Type word{plural} {} again.",
                        numbers(&asked)
                    )?;
                } else {
                    writeln!(out, "\nNow type word{plural} {} of it.", numbers(&asked))?;
                    shown.extend(&asked);
                }
            }
            Err(err) => return Err(err.into()),
        }
    }
}

/// `3, 9 and 17`.
fn numbers(positions: &[u32]) -> String {
    match positions {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => {
            let rest: Vec<String> = rest.iter().map(u32::to_string).collect();
            format!("{} and {last}", rest.join(", "))
        }
    }
}

/// The Rule as the middle of a sentence: `every Version keeps ...`.
fn rule_sentence(rule: Option<Rule>) -> String {
    let rule = render_rule(rule);
    match rule.strip_prefix("Every") {
        Some(rest) => format!("every{rest}"),
        None => rule,
    }
}

fn render_phrase(words: &[String]) -> String {
    let mut out = String::from(
        "Created a new Library on this Device.\n\n\
         Your Recovery phrase (shown only this once):\n\n",
    );
    for (row, chunk) in words.chunks(6).enumerate() {
        let line: Vec<String> = chunk
            .iter()
            .enumerate()
            .map(|(i, w)| format!("{:>2}. {w:<9}", row * 6 + i + 1))
            .collect();
        out.push_str("  ");
        out.push_str(line.join(" ").trim_end());
        out.push('\n');
    }
    out.push_str(
        "\nWrite it down and keep it somewhere safe, away from your Devices.\n\
         If you lose this phrase and every Device, your data cannot be recovered.\n\
         Nobody, including FriDrive, can get it back for you.\n",
    );
    out
}

async fn invite() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let ticket = agent.invite().await?.ticket;
    println!(
        "On the Device to add, run:\n\n  fri join {ticket}\n\n\
         then approve the code it shows with `fri approve <code>` here."
    );
    Ok(())
}

async fn join(ticket: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    // Read while the Library this Device had is still here: joining again
    // in its own place, it reaches none of its Stores any more.
    let reached: Vec<String> = match agent.status().await {
        Ok(status) => (status.stores.iter())
            .filter(|s| s.device.is_none())
            .filter_map(add_again)
            .collect(),
        Err(_) => Vec::new(),
    };
    let asked = agent.join(ticket).await?;
    let code = asked.code;
    let approve = match &asked.replaces {
        Some(old) => format!(
            "fri approve {code} --replacing {}\n\nwhich removes this Device's old key, {old}",
            &old[..8.min(old.len())]
        ),
        None => format!("fri approve {code}"),
    };
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "Asked to join. On the other Device, run:\n\n  {approve}\n\nWaiting for approval..."
    )?;
    out.flush()?;
    drop(out);
    agent.join_finish().await?;
    if asked.recovered {
        println!(
            "Approved. The two Devices sync from now on. That Device stops keeping Copies in \
             the Stores it was shown to hand over, and this one goes on there; `fri status` \
             shows each Store, and what is left to do, if anything."
        );
        return Ok(());
    }
    println!(
        "Joined the Library. Its Files arrive as this Device syncs; `fri status` shows it \
         catching up with the other Device until they are level."
    );
    // Joined: what follows only tells, and never fails the join.
    if let Err(e) = joined_rule(&mut agent).await {
        eprintln!("fri: cannot show the Library's Rule yet ({e}); `fri rules` shows it");
    }
    if asked.replaces.is_some() && !reached.is_empty() {
        println!(
            "The Stores this Device reached before do not count until it adds them again:\n  {}",
            reached.join("\n  ")
        );
    }
    Ok(())
}

/// The Library's Rule and what it still needs, once the Agent says this
/// Device holds it (`Status::rule_catching_up`), as the Rule comes with
/// the Catalog of the Device it joined through. Until then it waits a
/// little, for the Agent to say the Rule changed rather than asking it
/// again and again.
async fn joined_rule(agent: &mut Client) -> Result<(), ClientError> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    const LATER: &str = "`fri rules` shows the Library's Rule once this Device has caught up.";
    // Before reading, so the end of catching up is never missed. An Agent
    // from before events (ADR 0026) is read once.
    let subscribed = match agent.subscribe().await {
        Ok(()) => true,
        Err(ClientError::Rpc(e)) if e.code == RpcError::METHOD_NOT_FOUND => false,
        Err(e) => return Err(e),
    };
    // An Agent from before `rule_catching_up` says it of the sync alone.
    let catching_up = |s: &Status| s.rule_catching_up || s.syncs.iter().any(|s| s.catching_up);
    let status = loop {
        let status = agent.status().await?;
        if !catching_up(&status) {
            break status;
        }
        if !subscribed {
            println!("{LATER}");
            return Ok(());
        }
        let changed = tokio::time::timeout_at(deadline, async {
            loop {
                match agent.next_event().await? {
                    Event::RuleChanged {
                        rule_catching_up: false,
                        ..
                    } => return Ok(()),
                    // From an Agent before `Event::RuleChanged`.
                    Event::SyncChanged { sync } if !sync.catching_up => return Ok(()),
                    Event::Missed => return Ok(()),
                    _ => {}
                }
            }
        });
        match changed.await {
            Ok(read_again) => read_again?,
            Err(_) => {
                println!("{LATER}");
                return Ok(());
            }
        }
    };
    match status.rule {
        None => println!("{}", render_rule(None)),
        Some(_) => print!(
            "Rule: {}.\n{}",
            rule_sentence(status.rule),
            render_needs(status.rule, status.unmeetable.as_ref())
        ),
    }
    Ok(())
}

async fn approve(code: &str, replacing: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let approved = agent.approve(code, replacing).await?;
    if approved.confirmed {
        for store in &approved.taken_over {
            println!("This Device keeps Copies in {store}.");
        }
        println!(
            "Recovery is confirmed: the Copies in the Vaults of the Devices that did not \
             approve this one are counted lost. If one of them does still run, run \
             `fri invite` there, `fri join <ticket>` here, and approve it there with this \
             same code: it then counts its own Copies again and stops keeping Copies in \
             the Stores this Device took over."
        );
        return Ok(());
    }
    println!("Device {} joined the Library.", approved.device);
    for store in &approved.gives_up {
        println!(
            "It was recovered, and keeps Copies in {store} from now on; this Device stops \
             keeping Copies there."
        );
    }
    if (approved.gives_up_stores.iter()).any(|s| matches!(s.place, StoreEntry::LocalDisk { .. })) {
        println!("Connect each of those disks to that Device from now on.");
    }
    if let Some(replaced) = approved.replaced {
        println!("It replaces Device {replaced}, which is removed from the Library.");
    }
    Ok(())
}

async fn refuse(device: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let asking = agent.status().await?.joins_asked;
    let named = device.trim().to_lowercase();
    let fits: Vec<&JoinAsking> = (asking.iter())
        .filter(|a| !named.is_empty() && a.device.starts_with(&named))
        .collect();
    let asking = match fits[..] {
        [asking] => asking,
        [] => return Err(format!("no Device {device} is asking to join").into()),
        _ => {
            return Err(format!("more than one Device asking to join starts with {device}").into());
        }
    };
    // The request just read, and not one it made since.
    agent
        .refuse_as(Refuse {
            device: asking.device.clone(),
            request: Some(asking.id.clone()),
        })
        .await?;
    println!("Turned away Device {}.", asking.device);
    Ok(())
}

async fn devices() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render_devices(&agent.devices().await?.devices));
    Ok(())
}

async fn rename_device(device: &str, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let renamed = agent.rename_device(device, name).await?;
    println!(
        "Device {} is named {} from now on, on every Device as they sync. Devices \
         running a FriDrive from before names hold back this Device's changes from \
         now on, until they are updated.",
        short(&renamed.device),
        renamed.name.as_deref().unwrap_or(name)
    );
    Ok(())
}

/// A Device's platform, as a person reads it.
fn platform_shown(platform: &str) -> &str {
    match platform {
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    }
}

/// The name `fri devices` lists a Device under: its own, or its platform
/// and the start of its key.
fn device_name(d: &fridrive_protocol::DeviceEntry) -> String {
    let platform = d.platform.as_deref().map(platform_shown);
    (d.name.clone())
        .unwrap_or_else(|| format!("{} {}", platform.unwrap_or("Device"), short(&d.device)))
}

/// Each Device, as `fri devices` lists it.
fn render_devices(devices: &[fridrive_protocol::DeviceEntry]) -> String {
    let mut out = String::new();
    for d in devices {
        let platform = d.platform.as_deref().map(platform_shown);
        let name = device_name(d);
        let this = if d.this { " (this Device)" } else { "" };
        out.push_str(&format!("{name}{this}\n  key:    {}\n", d.device));
        if let Some(platform) = platform {
            out.push_str(&format!("  runs:   {platform}\n"));
        }
        out.push_str(&format!("  Stores: {}\n", d.stores.len()));
        if let Some(sync) = &d.sync {
            out.push_str(&format!("  sync:   {}", synced(sync)));
            out.push_str(&failing("cannot reach it", sync.failing.as_ref()));
            out.push('\n');
            if let Some(held) = held_back(sync) {
                out.push_str(&format!("          {held}\n"));
            }
        }
        if let Some(ms) = d.last_heard_ms {
            out.push_str(&format!("  heard:  last heard of {}\n", shown_time(ms)));
        }
    }
    out
}

/// That this Device holds back another's changes, and what to do, as
/// `fri status` and `fri devices` say it.
fn held_back(sync: &fridrive_protocol::SyncStatus) -> Option<String> {
    let why = match sync.held_back? {
        HeldBack::Unreadable => {
            ", as this version of FriDrive cannot read them: update FriDrive here".to_owned()
        }
        HeldBack::Reused => format!(
            ", as it numbered two different changes the same, as when its Catalog is \
             restored from a backup: it must join again as a new Device. Run `fri invite` \
             here and `fri join <ticket>` there, then `fri approve <code> --replacing {}` \
             here",
            sync.device
        ),
        HeldBack::Ahead => ", as they are dated more than an hour ahead of this Device's \
                            clock: check the clock on both Devices. If this one is behind, \
                            set it right; if that one was ahead, set it right too, and the \
                            changes it already made are taken in once this clock reaches \
                            their time"
            .to_owned(),
        HeldBack::Other => ": update FriDrive here to see why".to_owned(),
    };
    Some(format!(
        "changes from Device {} are held back{why}",
        short(&sync.device)
    ))
}

/// How syncing with another Device goes, as `fri status` and `fri devices`
/// say it.
fn synced(sync: &fridrive_protocol::SyncStatus) -> String {
    match sync.last_sync_ms {
        _ if sync.catching_up => "catching up with it; until then what this shows \
                                  may be out of date, such as a Device removed since"
            .into(),
        Some(ms) => format!("last synced {}", shown_time(ms)),
        None => "not synced yet".into(),
    }
}

/// What `fri devices remove` asks before it removes the Device `named`.
fn removal_question(named: &str) -> String {
    format!(
        "Remove {named} from the Library for good? Nothing it does from then on counts, its \
         Vault's Copies are counted lost, those in its other Stores do not count until \
         another Device adds them, and it can come back only by joining again as a new \
         Device.\n\n\
         Removing it does not lock it out of what it already has. It keeps the Library's \
         key, so whoever holds it can still read the Copies in its own Vault and in any \
         Store it can still get at. If it was lost or stolen: sign it out of Proton Drive \
         (in your Proton account's settings, under Security and privacy, end its session), \
         and keep disks that hold Copies away from it."
    )
}

/// Removes the Device named, once the person said yes to it by name, as
/// nothing undoes it (#223).
async fn remove_device(device: &str, yes: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let given = device.trim().to_lowercase();
    // Refused here too, so no Agent from before #223 removes one unasked;
    // otherwise the Device asked about is the one removed, by its whole key.
    if given.chars().count() < REMOVAL_START {
        return Err(format!(
            "give at least {REMOVAL_START} characters of the Device's key to remove it, \
             as removing is for good; `fri devices` lists them"
        )
        .into());
    }
    let devices = agent.devices().await?.devices;
    let fits: Vec<_> = (devices.iter())
        .filter(|d| d.device.starts_with(&given))
        .collect();
    let device = match fits[..] {
        [] => {
            return Err(format!(
                "no Device in the Library is or starts with {device:?}; `fri devices` lists them"
            )
            .into());
        }
        // This Device is the Agent's to refuse.
        [d] if d.this => d.device.clone(),
        [d] => {
            let named = format!("Device {} (key {})", device_name(d), short(&d.device));
            confirmed(
                &removal_question(&named),
                &format!("removing {named} is for good"),
                yes,
            )?;
            d.device.clone()
        }
        _ => {
            return Err(format!(
                "more than one Device starts with {device:?}; give more of its key"
            )
            .into());
        }
    };
    let removed = agent.remove_device(&device).await?;
    println!(
        "Removed Device {} from the Library for good: nothing it does from now on \
         counts, its Vault's Copies are counted lost, those in its other Stores do not \
         count until another Device adds them, and it can come back only by \
         joining again as a new Device (`fri join`). If it removed this Device \
         unaware, both are removed.\n\
         It still holds the Library's key. If it was lost or stolen, end its Proton Drive \
         session in your Proton account's settings.",
        removed.device
    );
    Ok(())
}

async fn review() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render_review(&agent.review().await?));
    Ok(())
}

fn render_review(review: &Review) -> String {
    let mut out = match review.questions.len() {
        0 => return "Nothing waits in the Review queue.\n".into(),
        1 => "1 question waits in the Review queue.\n".to_string(),
        n => format!("{n} questions wait in the Review queue.\n"),
    };
    for q in &review.questions {
        let id = short(&q.id);
        let found = format!("found on Device {}:", short(&q.device));
        let width = found.len();
        out.push_str(&format!(
            "\n{} is on two Devices, with different contents.\n\
             \x20 {found} {} bytes, modified {}\n\
             \x20 {:<width$} {} bytes, modified {}\n\
             \x20 one File:  fri review {id} same\n\
             \x20 two Files: fri review {id} different\n",
            q.path.display(),
            q.found.size,
            shown_time(q.found.modified_ms),
            "there first:",
            q.there_first.size,
            shown_time(q.there_first.modified_ms),
        ));
    }
    out
}

async fn answer(id: &str, answer: &str) -> Result<(), Box<dyn std::error::Error>> {
    let answer = match answer {
        "same" => SamePathAnswer::SameFile,
        "different" => SamePathAnswer::DifferentFiles,
        other => return Err(format!("answer `same` or `different`, not {other:?}").into()),
    };
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let answered = agent.answer(id, answer).await?;
    match answer {
        SamePathAnswer::SameFile => println!(
            "One File now, at {}: the one modified last is its newest Version, the \
             other an older one.",
            answered.path.display()
        ),
        SamePathAnswer::DifferentFiles => println!(
            "Two Files: the one found second is now {}.",
            answered.path.display()
        ),
    }
    Ok(())
}

/// Recovers from the Store folders `folders` and the Proton Drive
/// folder `proton`. While the Proton Drive CLI is signed out, signs it
/// in, then tries once more.
async fn recover(
    folders: &[PathBuf],
    proton: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Resolved here: the Agent runs in another working directory.
    let stores = folders
        .iter()
        .map(|f| std::fs::canonicalize(f).map_err(|e| format!("{}: {e}", f.display())))
        .collect::<Result<Vec<_>, _>>()?;
    let proton: Vec<String> = proton.into_iter().map(str::to_owned).collect();
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    // Read, never taken as an argument, so it shows in no process list.
    let phrase = read_phrase()?;
    let recovered = match agent.recover_from(&phrase, &stores, &proton).await {
        Err(ClientError::Rpc(e)) if e.code == RpcError::SIGNED_OUT => {
            sign_in(&mut agent).await?;
            agent.recover_from(&phrase, &stores, &proton).await?
        }
        result => result?,
    };
    print!("{}", render_recovered(&recovered));
    Ok(())
}

/// The words of the Recovery phrase, from standard input, as typed or as
/// `fri init` showed them, numbered. Typed at a terminal, they are not
/// shown. What was read is wiped once done with.
fn read_phrase() -> Result<Zeroizing<Vec<String>>, Box<dyn std::error::Error>> {
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    let _hidden = if stdin.is_terminal() {
        eprint!("Recovery phrase (24 words, not shown as you type): ");
        std::io::stderr().flush()?;
        Some(Unechoed::start()?)
    } else {
        None
    };
    let mut words = Zeroizing::new(Vec::new());
    let mut line = Zeroizing::new(String::new());
    while words.len() < 24 {
        line.zeroize();
        if stdin.read_line(&mut line)? == 0 {
            break;
        }
        words.extend(
            line.split_whitespace()
                .filter(|w| !w.trim_end_matches('.').chars().all(|c| c.is_ascii_digit()))
                .map(str::to_lowercase),
        );
    }
    Ok(words)
}

/// The terminal on standard input, not echoing what is typed until this
/// is dropped, or the process is interrupted or stopped by a signal.
struct Unechoed(libc::termios);

/// The terminal's settings before echo was turned off, for the signal
/// handler to put back.
static ECHOED: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();
const RESTORED_ON: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// Puts the terminal back as it was, then dies of `signal` as it would
/// have. Only async-signal-safe calls.
extern "C" fn put_back_and_die(signal: libc::c_int) {
    if let Some(was) = ECHOED.get() {
        // SAFETY: tcsetattr, signal and raise are async-signal-safe.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, was) };
    }
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

impl Unechoed {
    fn start() -> std::io::Result<Unechoed> {
        // SAFETY: tcgetattr fills the termios it is given; it is read only
        // once that succeeded.
        let mut was = unsafe { std::mem::zeroed::<libc::termios>() };
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut was) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _ = ECHOED.set(was);
        let handler = put_back_and_die as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for signal in RESTORED_ON {
            // SAFETY: installs a handler that only makes signal-safe calls.
            unsafe { libc::signal(signal, handler) };
        }
        let mut quiet = was;
        quiet.c_lflag &= !libc::ECHO;
        quiet.c_lflag |= libc::ECHONL;
        // SAFETY: a termios got from tcgetattr, with flags changed.
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &quiet) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Unechoed(was))
    }
}

impl Drop for Unechoed {
    fn drop(&mut self) {
        // SAFETY: puts back the termios tcgetattr gave, then the default
        // handling of the signals.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.0) };
        for signal in RESTORED_ON {
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
}

fn render_recovered(r: &fridrive_protocol::Recovered) -> String {
    let mut out = format!(
        "Recovered the Library: {} Files, {} Versions.\n\
         Its Files are Placeholders on this Device; `fri get` fetches each from a Store.\n",
        r.files, r.versions
    );
    if r.left_out.is_empty() {
        for warning in &r.warnings {
            out.push_str(&format!("  left out: {warning}\n"));
        }
    }
    for left_out in &r.left_out {
        out.push_str(&format!("  left out: {}", left_out.what));
        if let (LeftOutKind::OtherKind, Some(StoreEntry::Proton { folder })) =
            (left_out.kind, &left_out.instead)
        {
            out.push_str(&format!("; `fri recover --proton {folder}` reaches it"));
        }
        out.push('\n');
    }
    if let Some(takeover) = &r.takeover {
        out.push_str(&render_takeover(takeover));
    }
    out
}

/// The Devices asking to join this one, and the requests this one made
/// that wait or did not go through. The code of a Device asking is left
/// out: the user reads it on that Device and types it here.
fn render_joins(status: &Status) -> String {
    let mut out = String::new();
    for asking in &status.joins_asked {
        let device = short(&asking.device);
        let what = match (&asking.replaces, asking.recovered) {
            (_, true) => "asks to be approved, as it was recovered".to_owned(),
            (Some(old), false) => format!("asks to join in place of Device {}", short(old)),
            (None, false) => "asks to join".to_owned(),
        };
        let approve = match &asking.replaces {
            Some(old) => format!("`fri approve <code> --replacing {}`", short(old)),
            None => "`fri approve <code>`".to_owned(),
        };
        out.push_str(&format!(
            "Joining:  Device {device} {what}; {approve} with the code it shows lets it in, \
             `fri refuse {device}` turns it away\n"
        ));
        for store in &asking.gives_up {
            let place = match &store.place {
                StoreEntry::LocalDisk { path } => {
                    format!(
                        "the disk at {}, to connect there from now on",
                        path.display()
                    )
                }
                StoreEntry::Proton { folder } => format!("{folder} in Proton Drive"),
                StoreEntry::Vault | StoreEntry::Other => {
                    format!(
                        "Store {} of a kind this `fri` does not know",
                        short(&store.store)
                    )
                }
            };
            out.push_str(&format!("  approving it hands over {place}\n"));
        }
    }
    for join in &status.joins_out {
        let device = short(&join.device);
        let approve = match &join.replaces {
            Some(old) => format!("`fri approve {} --replacing {}`", join.code, short(old)),
            None => format!("`fri approve {}`", join.code),
        };
        match join.state {
            JoinState::Asked => {
                out.push_str(&format!("Joining:  asking Device {device}\n"));
            }
            JoinState::Waiting | JoinState::TakeoverWaiting => out.push_str(&format!(
                "Joining:  waiting for Device {device} to approve this one: {approve} there\n"
            )),
            JoinState::Refused => {
                let why = join.error.as_ref().map_or("", |e| e.message.as_str());
                out.push_str(&format!(
                    "Joining:  the request to Device {device} did not go through: {why}\n"
                ));
            }
            JoinState::Approved | JoinState::Other => {}
        }
    }
    out
}

/// What a recovered Device's takeover waits for, and how to confirm it.
fn render_takeover(t: &fridrive_protocol::Takeover) -> String {
    let mut out = String::from("Recovery waits for its code, as other Devices may still run.\n");
    if !t.stores.is_empty() {
        out.push_str("  This Device reads these Stores but does not keep Copies in them yet:\n");
        for store in &t.stores {
            out.push_str(&format!("    {store}\n"));
        }
    }
    if !t.devices.is_empty() {
        out.push_str(&format!(
            "  The Rule still counts the Copies in the Vaults of Device {}, which may be \
             gone, so Files may have fewer Copies than shown.\n",
            (t.devices.iter().map(|d| short(d)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    out.push_str(&format!(
        "Confirm with the code {code}:\n\
         - for each other Device of this Library still running, run `fri invite` there, \
         then `fri join <ticket>` here, and approve it there with `fri approve {code}`;\n\
         - once no other Device runs, run `fri approve {code}` here.\n",
        code = t.code
    ));
    out
}

async fn add(folder: &Path) -> Result<(), Box<dyn std::error::Error>> {
    // Resolved here: the Agent runs in another working directory.
    let folder = std::fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    match agent.add(&folder).await? {
        Some(Watched {
            folder,
            files,
            skipped,
            ..
        }) => {
            println!("Watching {}: {}.", folder.display(), n_files(files));
            match skipped {
                0 => {}
                1 => println!(
                    "Not recorded: 1 item that looks like a cache, a temporary file or a link. \
                     `fri skipped` lists it."
                ),
                n => println!(
                    "Not recorded: {n} items that look like caches, temporary files or links. \
                     `fri skipped` lists them."
                ),
            }
        }
        // An Agent from before it said what it watches.
        None => println!("Watching {}", folder.display()),
    }
    Ok(())
}

fn n_files(n: u64) -> String {
    match n {
        1 => "1 File".to_owned(),
        n => format!("{n} Files"),
    }
}

async fn folders() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let folders = agent.folders().await?.folders;
    if folders.is_empty() {
        println!("No folder is watched yet; `fri add <folder>` watches one.");
    }
    for Watched {
        folder,
        files,
        skipped,
        missing,
    } in folders
    {
        let skipped = match skipped {
            0 => String::new(),
            n => format!(", {n} skipped"),
        };
        let missing = if missing { " (missing)" } else { "" };
        println!("{}: {}{skipped}{missing}", folder.display(), n_files(files));
    }
    Ok(())
}

async fn unwatch(folder: &Path) -> Result<(), Box<dyn std::error::Error>> {
    // Links are followed by the Agent, which knows a watched folder by its
    // path though a link took its place.
    let folder = std::path::absolute(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render_unwatched(&agent.remove_folder(&folder).await?));
    Ok(())
}

/// What `fri unwatch` says of a folder no longer watched.
fn render_unwatched(unwatched: &Unwatched) -> String {
    let folder = unwatched.folder.display();
    let files = n_files(unwatched.files);
    let (stay, their, them) = match unwatched.files {
        1 => ("stays", "its", "it"),
        _ => ("stay", "their", "them"),
    };
    let mut out = match &unwatched.within {
        None => format!(
            "No longer watching {folder}. Its {files} {stay} in the Library with {their} \
             Versions and Copies; changes to {them} are no longer recorded. \
             `fri add {folder}` watches it again.\n"
        ),
        Some(within) if unwatched.within_missing => format!(
            "No longer watching {folder} on its own. Its {files} {stay} in the Library with \
             {their} Versions and Copies. It is in {}, which is missing: nothing there is \
             recorded until that is back.\n",
            within.display()
        ),
        Some(within) if unwatched.missing => format!(
            "No longer watching {folder} on its own. It is missing, or another disk is there; \
             its {files} {stay} in the Library with {their} Versions and Copies. It is in {}, \
             which is still watched, so what is there now is recorded. If its own disk comes \
             back, `fri add {folder}` has it looked at.\n",
            within.display()
        ),
        Some(within) => format!(
            "No longer watching {folder} on its own. It is in {}, which is still watched, so \
             changes to its {files} are still recorded.\n",
            within.display()
        ),
    };
    for inner in &unwatched.inner {
        out.push_str(&format!("Still watching {} in it.\n", inner.display()));
    }
    out
}

async fn skipped(folder: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let folder = folder.map(resolve).transpose()?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let entries = agent.skipped(folder.as_deref()).await?;
    if entries.is_empty() {
        match folder {
            None => println!("Nothing in the watched folders is skipped."),
            Some(folder) => println!("Nothing in {} is skipped.", folder.display()),
        }
    }
    for SkippedEntry { path, kind } in entries {
        let why = match kind {
            SkippedKind::CacheFolder => "cache folder",
            SkippedKind::TemporaryFile => "temporary file",
            SkippedKind::Link => "link",
            SkippedKind::Other => "not known to this `fri`: update FriDrive here to see it",
        };
        println!("{} ({why})", path.display());
    }
    Ok(())
}

async fn add_store(folder: &Path, same_disk: bool) -> Result<(), Box<dyn std::error::Error>> {
    // Resolved here: the Agent runs in another working directory.
    let folder = std::fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let store = agent.add_store(&folder, same_disk).await?;
    let entry = StoreEntry::LocalDisk {
        path: folder.clone(),
    };
    added(&mut agent, &folder.display().to_string(), store, entry).await
}

/// Asks the person at the terminal to say yes to `question`, unless `yes`
/// already did; with no terminal to ask at, refuses, saying what `doing`
/// is. Nothing is done unless it returns `Ok`.
fn confirmed(question: &str, doing: &str, yes: bool) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::IsTerminal;
    if yes {
        return Ok(());
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return Err(format!(
            "{doing}, so it asks for a yes, and standard input or error is not a terminal \
             to ask at; nothing was done. Add --yes to go ahead without asking"
        )
        .into());
    }
    eprint!("{question}\nType yes to go ahead: ");
    std::io::stderr().flush()?;
    match said_yes(&mut std::io::stdin().lock())? {
        true => Ok(()),
        false => Err("not a yes; nothing was done".into()),
    }
}

/// Whether the line read from `answer` is `yes`, whatever its case; an
/// end of input is no yes.
fn said_yes(answer: &mut impl std::io::BufRead) -> std::io::Result<bool> {
    let mut line = String::new();
    answer.read_line(&mut line)?;
    Ok(line.trim().eq_ignore_ascii_case("yes"))
}

/// A Store, by its place and the Device that reaches it, as a question
/// names it: `the Store <place> (…)`, or `Store <id> of a kind…`.
fn store_named(store: &StoreStatus) -> String {
    let device = store
        .device
        .as_deref()
        .map_or("this Device".to_owned(), |d| format!("Device {}", short(d)));
    let id = short(&store.id);
    let place = match &store.kind {
        StoreEntry::LocalDisk { path } => path.display().to_string(),
        StoreEntry::Proton { folder } => format!("{folder} in Proton Drive"),
        StoreEntry::Vault => "Vault".to_owned(),
        StoreEntry::Other => {
            return format!("Store {id} of a kind this `fri` does not know (of {device})");
        }
    };
    format!("the Store {place} (of {device}, id {id})")
}

/// The `fri` command that adds the Store again, or takes it over from a
/// Device removed (ADR 0024); none for a Vault, which no Device can add.
fn add_again(store: &StoreStatus) -> Option<String> {
    match &store.kind {
        StoreEntry::LocalDisk { path } => {
            let same_disk = if store.own_disk { "--same-disk " } else { "" };
            Some(format!("fri store add {same_disk}{}", path.display()))
        }
        StoreEntry::Proton { folder } => Some(format!("fri store add --proton {folder}")),
        StoreEntry::Vault | StoreEntry::Other => None,
    }
}

/// Retires the Store `named` (ADR 0024); with `lost`, once the person said
/// yes to the Versions lost with it (#223).
async fn remove_store(
    named: &str,
    lost: bool,
    yes: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // A relative folder that is there is resolved here, as the Agent runs
    // in another working directory. A whole path is sent as given, so the
    // Agent compares it with disk folders and Proton folders alike, and
    // says so when it fits both.
    let resolved = (!named.starts_with('/'))
        .then(|| std::fs::canonicalize(named).ok())
        .flatten();
    let named = resolved
        .as_deref()
        .and_then(|p| p.to_str())
        .unwrap_or(named);
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    // The short id of the Store retired: the Agent's once it gave one,
    // else what the user typed when it reads as an id, not a folder.
    let looks_like_id =
        !named.is_empty() && named.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    let mut retired = looks_like_id.then(|| short(named).to_owned());
    // Asked first without `lost`: only a Store holding the only Copy of a
    // Version needs it, and the refusal says how many are lost.
    let result = match agent.remove_store(named, false).await {
        Err(ClientError::Rpc(e)) if lost && e.reason() == Reason::OnlyCopies => {
            let data = e.data.unwrap_or_default();
            let versions = data.versions.unwrap_or_default();
            // Named as the Agent found it: its place and the Device that
            // reaches it.
            let stores = agent.status().await?.stores;
            let found = (stores.iter()).find(|s| Some(&s.id) == data.store.as_ref());
            let asked = found.map_or_else(|| format!("the Store {named}"), store_named);
            confirmed(
                &format!(
                    "Retire {asked} for good? {versions} Versions have their only Copy \
                     there and are lost with it."
                ),
                &format!("retiring {asked} loses {versions} Versions for good"),
                yes,
            )?;
            // By its whole id, so the Store asked about is the one retired.
            if let Some(id) = &data.store {
                retired = Some(short(id).to_owned());
            }
            let store = data.store.unwrap_or_else(|| named.to_owned());
            agent.remove_store(&store, true).await
        }
        result => result,
    };
    let removed = match result {
        // One of a Device removed is kept by adding it on another.
        Err(ClientError::Rpc(e))
            if e.reason() == Reason::OnlyCopies
                && e.data.as_ref().is_some_and(|d| d.device.is_some()) =>
        {
            let id = e.data.as_ref().and_then(|d| d.store.as_ref());
            let stores = agent.status().await?.stores;
            let add = (stores.iter().find(|s| Some(&s.id) == id)).and_then(add_again);
            let add = add.map_or(String::new(), |add| format!(": `{add}`"));
            return Err(format!(
                "{}{add}. Retire it with --lost only if it is gone for good (code {})",
                e.message, e.code
            )
            .into());
        }
        // Worded with the name the user gave.
        Err(ClientError::Rpc(e)) if matches!(e.next_step(), Some(Next::RemoveStoreLost { .. })) => {
            return Err(format!(
                "{}: `fri store remove --lost {named}` (code {})",
                e.message, e.code
            )
            .into());
        }
        Err(ClientError::Rpc(e))
            if e.code == RpcError::NOT_FOUND && !e.message.contains("`fri ") =>
        {
            return Err(format!("{}; `fri status` lists them (code {})", e.message, e.code).into());
        }
        result => result?,
    };
    let store = match &removed.store {
        StoreEntry::LocalDisk { path } => format!("the Store {}", path.display()),
        StoreEntry::Proton { folder } => format!("the Store {folder} in Proton Drive"),
        StoreEntry::Vault => "the Store Vault".to_owned(),
        StoreEntry::Other => match &retired {
            Some(id) => format!("Store {id} of a kind this `fri` does not know"),
            None => format!("the Store {named}, of a kind this `fri` does not know"),
        },
    };
    let mut out = format!(
        "Retired {store}: its {} Copies no longer count, and those the Rule \
         needs are made again in other Stores, or kept in a Device's Vault as a last \
         resort. Nothing in it was deleted.\n",
        removed.copies_lost
    );
    if removed.versions_lost > 0 {
        out.push_str(&format!(
            "{} Versions had their only Copy there and are lost.\n",
            removed.versions_lost
        ));
    }
    out.push_str(
        "Devices running an older FriDrive hold back this Device's changes from now on, \
         until they are updated.\n",
    );
    let status = agent.status().await?;
    if status.unmeetable.is_some() {
        out.push_str(&render_needs(status.rule, status.unmeetable.as_ref()));
    }
    print!("{out}");
    Ok(())
}

/// What `fri store add` says once a Store is added: the Store, its kind
/// of media and whether it is offsite, then what the Rule still needs, as
/// the Agent returned them in `added`. An Agent from before it returned
/// them says them in `status`, where the Store is found as `entry`.
async fn added(
    agent: &mut Client,
    what: &str,
    added: Option<StoreAdded>,
    entry: StoreEntry,
) -> Result<(), Box<dyn std::error::Error>> {
    let added = match added {
        Some(added) => added,
        None => {
            let status = agent.status().await?;
            let store = (status.stores.into_iter()).find(|s| s.kind == entry && s.device.is_none());
            let Some(store) = store else {
                println!("Keeping Copies in {what}.");
                print!("{}", render_needs(status.rule, status.unmeetable.as_ref()));
                return Ok(());
            };
            StoreAdded {
                store,
                rule: status.rule,
                unmeetable: status.unmeetable,
                already_there: false,
            }
        }
    };
    let offsite = if added.store.offsite {
        "offsite"
    } else {
        "not offsite"
    };
    let media = media_name(added.store.media);
    let keeping = match added.already_there {
        true => "Already keeping",
        false => "Keeping",
    };
    let failing = store_failing(&added.store);
    println!("{keeping} Copies in {what} ({media}, {offsite}){failing}.");
    // On the Device's own disk, recorded as such (`StoreMedia`, #193): a
    // kind of change a FriDrive from before cannot read.
    if matches!(added.store.kind, StoreEntry::LocalDisk { .. })
        && added.store.media == Media::DeviceDisk
    {
        println!(
            "It is on this Device's own disk, so it adds no kind of media. Devices running \
             an older FriDrive hold back this Device's changes from now on, until they are \
             updated."
        );
    }
    print!("{}", render_needs(added.rule, added.unmeetable.as_ref()));
    Ok(())
}

/// What the Library still needs for its Stores to meet the Rule, as the
/// Agent counts it, by the commands that add it, as the Agent names their
/// steps, or that they now can (ADR 0022, P5).
fn render_needs(rule: Option<Rule>, unmeetable: Option<&Unmeetable>) -> String {
    if rule.is_none() {
        return format!("{}\n", render_rule(None));
    }
    let Some(have) = unmeetable else {
        return "The Library's Stores can now meet the Rule.\n".into();
    };
    let mut out = String::new();
    for (i, need) in have.needs.iter().enumerate() {
        let what = match need {
            Need::Offsite(1) => "an offsite Store".to_owned(),
            Need::Offsite(n) => format!("{n} more offsite Stores"),
            Need::Media { more: 1, .. } => "another kind of media".to_owned(),
            Need::Media { more, .. } => format!("{more} more kinds of media"),
            Need::Stores(1) => "another Store".to_owned(),
            Need::Stores(n) => format!("{n} more Stores"),
            Need::Other => {
                "something this `fri` does not know (update FriDrive here to see what)".to_owned()
            }
        };
        // None from an Agent before `Unmeetable::ways`.
        let how: Vec<&str> = (have.ways.get(i).into_iter().flatten())
            .filter_map(|next| Some(adding(next)?.1))
            .collect();
        match how.as_slice() {
            [] => out.push_str(&format!("The Rule still needs {what}.\n")),
            [one] => out.push_str(&format!("The Rule still needs {what}: {one}\n")),
            [some @ .., last] => out.push_str(&format!(
                "The Rule still needs {what}: {} or {last}\n",
                some.join(", ")
            )),
        }
    }
    out
}

/// Adds a Proton Drive folder as a Store. While the Proton Drive CLI is
/// signed out, signs it in, then tries once more.
async fn add_proton_store(folder: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let store = match agent.add_proton_store(folder).await {
        Err(ClientError::Rpc(e)) if e.code == RpcError::SIGNED_OUT => {
            sign_in(&mut agent).await?;
            agent.add_proton_store(folder).await?
        }
        result => result?,
    };
    let entry = StoreEntry::Proton {
        folder: folder.to_owned(),
    };
    added(
        &mut agent,
        &format!("{folder} in Proton Drive"),
        store,
        entry,
    )
    .await
}

/// Signs the Proton Drive CLI in through the Agent, which runs its
/// `auth login`: the browser opens, and the page to sign in at is shown in
/// case it did not. With an Agent from before that call, runs `auth login`
/// here instead (`sign_in_here`).
async fn sign_in(agent: &mut Client) -> Result<(), Box<dyn std::error::Error>> {
    eprintln!("Proton Drive is signed out; signing in, in your browser");
    let signed_in = agent
        .proton_sign_in(|page| {
            eprintln!("If no browser opened, sign in at this page, on any device:\n  {page}");
        })
        .await;
    match signed_in {
        Err(ClientError::Rpc(e))
            if e.code == RpcError::METHOD_NOT_FOUND || e.reason() == Reason::NotAnOperation =>
        {
            sign_in_here()
        }
        signed_in => Ok(signed_in?),
    }
}

/// Runs the Proton Drive CLI's `auth login` here, in this terminal, which
/// signs in in the browser.
fn sign_in_here() -> Result<(), Box<dyn std::error::Error>> {
    let cli = proton_cli();
    eprintln!(
        "signing in through the Proton Drive CLI ({}), in your browser",
        cli.display()
    );
    let signed_in = std::process::Command::new(&cli)
        .args(["auth", "login"])
        .status()
        .map_err(|e| format!("cannot run {}: {e}", cli.display()))?;
    if !signed_in.success() {
        return Err(format!("signing in to Proton Drive failed ({signed_in})").into());
    }
    Ok(())
}

/// The Rule, whether the Stores can meet it, and every File short of it.
async fn rules() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let status = agent.status().await?;
    let Some(rule) = status
        .rule
        .filter(|_| status.unmeetable.is_none() && status.files_short > 0)
    else {
        print!("{}", render_rule_whether_met(&status));
        return Ok(());
    };
    let mut out = render_rule(Some(rule));
    match agent.short_files().await {
        Ok(all) => {
            let count = all.files.len() as u64;
            render_short(&mut out, rule, count, &all.files, "");
        }
        // An Agent from before `short_files` lists only the first few.
        Err(ClientError::Rpc(e)) if e.code == RpcError::METHOD_NOT_FOUND => {
            let more = ", which this Agent can list once it is updated";
            render_short(&mut out, rule, status.files_short, &status.short, more);
        }
        Err(e) => return Err(e.into()),
    }
    print!("{out}");
    Ok(())
}

/// `fri old-chunks [<days> | never]`: shows the old chunk wait, or sets it
/// first.
async fn old_chunks(set: Option<&String>) -> Result<(), Box<dyn std::error::Error>> {
    let usage = format!(
        "fri old-chunks takes a number of days from {} to {}, or `never`",
        OldChunkWait::MIN_DAYS,
        OldChunkWait::MAX_DAYS
    );
    const OLDER: &str = "this Agent is older than the old chunk wait; update FriDrive first";
    let wait = match set.map(String::as_str) {
        None => None,
        Some("never") => Some(OldChunkWait {
            days: 0,
            never: true,
        }),
        Some(days) => match days.parse() {
            Ok(days) if (OldChunkWait::MIN_DAYS..=OldChunkWait::MAX_DAYS).contains(&days) => {
                Some(OldChunkWait { days, never: false })
            }
            _ => return Err(usage.into()),
        },
    };
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let wait = match wait {
        Some(wait) => match agent.set_old_chunk_wait(wait).await {
            Err(ClientError::Rpc(e)) if e.code == RpcError::METHOD_NOT_FOUND => {
                return Err(OLDER.into());
            }
            set => set?,
        },
        None => {
            let status = agent.status().await?;
            match (status.old_chunk_wait, status.health) {
                (Some(wait), _) => wait,
                (None, Health::NoLibrary) => {
                    return Err("no Library on this Device yet (run `fri init`)".into());
                }
                (None, _) => return Err(OLDER.into()),
            }
        }
    };
    println!("{}", render_old_chunk_wait(wait));
    Ok(())
}

fn render_old_chunk_wait(wait: OldChunkWait) -> String {
    match wait {
        OldChunkWait { never: true, .. } => {
            "Old chunks are kept for good, even once every Catalog is shown to hold this \
             Device's changes."
                .to_owned()
        }
        OldChunkWait { days: 1, .. } => {
            "Old chunks are freed 1 day after every Catalog is shown to hold this Device's \
             changes."
                .to_owned()
        }
        OldChunkWait { days, .. } => format!(
            "Old chunks are freed {days} days after every Catalog is shown to hold this \
             Device's changes."
        ),
    }
}

/// The Rule as `fri rules` shows it, then, when the Library's Stores
/// cannot meet it, why and what to add (ADR 0022, P5).
fn render_rule_whether_met(status: &Status) -> String {
    let mut out = render_rule(status.rule);
    match (status.rule, &status.unmeetable) {
        (Some(rule), Some(have)) => {
            out.push_str(" (cannot be met)\n");
            render_unmeetable(&mut out, rule, have);
        }
        _ => out.push('\n'),
    }
    out
}

/// `fri rules --copies <n> [--media <m>] [--offsite [<k>]]`, the flags in
/// any order. The Agent refuses a Rule that cannot mean anything.
async fn set_rule(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let rule = parse_rule(args)?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let set = agent.set_rule(rule).await?;
    // Set even when the Stores cannot meet it: the user may be about to
    // add what it needs.
    print!("{}", render_rule_whether_met(&agent.status().await?));
    if set.older_fridrive_holds_back {
        println!(
            "Devices running an older FriDrive cannot read this Rule: they hold back \
             this Device's changes until they are updated."
        );
    }
    Ok(())
}

/// The Rule asked for, leaving out `--media` and `--offsite` where not
/// given, for the Agent to fill in (`Rule`). `--offsite` alone asks for
/// one offsite Copy.
fn parse_rule(args: &[String]) -> Result<SetRule, String> {
    const USAGE: &str = "fri rules takes --copies <n> [--media <m>] [--offsite [<k>]]";
    let count = |flag: &str, value: Option<&String>, least: u32| -> Result<u32, String> {
        let value = value.ok_or_else(|| format!("{flag} needs a number"))?;
        value.parse().ok().filter(|n| *n >= least).ok_or_else(|| {
            format!("{flag} takes a whole number of at least {least}, not {value:?}")
        })
    };
    let (mut copies, mut media, mut offsite) = (None, None, None);
    let mut rest = args.iter().peekable();
    while let Some(flag) = rest.next() {
        let slot = match flag.as_str() {
            "--copies" => &mut copies,
            "--media" => &mut media,
            "--offsite" => &mut offsite,
            _ => return Err(USAGE.into()),
        };
        if slot.is_some() {
            return Err(format!("{flag} is given twice"));
        }
        *slot = Some(match flag.as_str() {
            "--copies" => count(flag, rest.next(), 1)?,
            "--media" => count(flag, rest.next(), 1)?,
            _ => match rest.next_if(|v| !v.starts_with("--")) {
                Some(k) => count(flag, Some(k), 0)?,
                None => 1,
            },
        });
    }
    Ok(SetRule {
        min_copies: copies.ok_or(USAGE)?,
        media,
        offsite,
        seen: None,
    })
}

fn render_rule(rule: Option<Rule>) -> String {
    match rule {
        // A Library made before a new one started with a Rule (ADR 0022, P1).
        None => "No Rule set; to keep every Version on 2 kinds of media, 1 of them \
                 offsite: fri rules --copies 2 --media 2 --offsite 1"
            .into(),
        Some(Rule {
            min_copies,
            media,
            offsite,
        }) => {
            // Each part at its smallest is left out.
            let copies = match min_copies {
                1 => "1 Copy".to_owned(),
                n => format!("{n} Copies"),
            };
            let media = match media {
                0 | 1 => String::new(),
                m => format!(", on {m} kinds of media"),
            };
            let offsite = match (offsite, min_copies) {
                (0, _) => String::new(),
                (1, 1) => ", offsite".to_owned(),
                (k, _) => format!(", {k} of them offsite"),
            };
            format!("Every Version keeps at least {copies}{media}{offsite}")
        }
    }
}

async fn files(text: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render_files(&agent.search(text).await?, text));
    Ok(())
}

/// The Files, or only those with a Version out of reach (and then those in the
/// Trash too), a page at a time, each printed as it is read: the first of a
/// large Library are there at once.
async fn newest_files(
    text: Option<&str>,
    unreached: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let mut asked = ListFiles {
        query: text.map(str::to_owned),
        newest: true,
        unreached,
        ..ListFiles::default()
    };
    let mut out = std::io::stdout().lock();
    let mut none = true;
    loop {
        let page = agent.files_page(asked.clone()).await?;
        for file in &page.files {
            let changed = file.changed_ms.map_or("-".into(), shown_time);
            // Such as `head`, which reads the first alone.
            match write!(out, "{changed}  {}", file_line(file)) {
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
                written => written?,
            }
            none = false;
        }
        match page.next {
            None if unreached && !asked.trashed => {
                asked.after = None;
                asked.trashed = true;
            }
            None => break,
            next => asked.after = next,
        }
    }
    if none && unreached {
        println!("Every Version of them has a Copy that a Device reaches");
    } else if none {
        print!("{}", no_files(text));
    }
    Ok(())
}

fn no_files(text: Option<&str>) -> String {
    match text {
        Some(text) => format!("No File's path holds {text:?}\n"),
        None => "No Files yet\n".into(),
    }
}

fn file_line(file: &FileEntry) -> String {
    let mut line = format!("{:>12} bytes  {}", file.size, file.path.display());
    if file.placeholder {
        line.push_str("  (Placeholder)");
    }
    if file.newest_unreached {
        line.push_str("  (no Device reaches a Copy)");
    } else if file.unreached > 0 {
        line.push_str("  (no Device reaches a Copy of an older Version)");
    }
    line.push('\n');
    line
}

fn render_files(list: &FileList, text: Option<&str>) -> String {
    match list.files.is_empty() {
        true => no_files(text),
        false => list.files.iter().map(file_line).collect(),
    }
}

async fn week() -> Result<(), Box<dyn std::error::Error>> {
    let today = Timestamp::now().to_zoned(TimeZone::system()).date();
    let mut days = Vec::new();
    for before in (0..7).rev() {
        let day = today.checked_sub(jiff::Span::new().days(before))?;
        days.push(day.to_zoned(TimeZone::system())?.timestamp());
    }
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let ms = days.iter().map(|d| d.as_millisecond() as u64).collect();
    print!("{}", render_week(&agent.activity(ms).await?));
    Ok(())
}

fn render_week(week: &Activity) -> String {
    let mut out = match done(&week.all) {
        Some(all) => format!("Today and in the six days before: {all}.\n"),
        None => return "Nothing was kept today or in the six days before.\n".into(),
    };
    for day in week.days.iter().rev() {
        let Some(what) = done(day) else { continue };
        let place = match &day.path {
            Some(path) => format!(": {}", path.display()),
            None => String::new(),
        };
        // The date alone.
        let date = shown_time(day.from_ms);
        let date = date.split(' ').next().unwrap_or_default();
        out.push_str(&format!("  {date}  {what}{place}\n"));
    }
    out
}

/// What was done, in words; none if nothing was.
fn done(done: &Done) -> Option<String> {
    let count = |n: u64, one: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    };
    let mut parts = Vec::new();
    if done.versions > 0 {
        parts.push(format!(
            "{} of {} kept",
            count(done.versions, "Version"),
            count(done.files, "File")
        ));
    }
    if done.added > 0 {
        parts.push(format!("{} added", count(done.added, "File")));
    }
    if done.trashed > 0 {
        parts.push(format!("{} deleted", count(done.trashed, "File")));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

async fn trash(text: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render_trash(&agent.trash(text).await?, text));
    Ok(())
}

fn render_trash(list: &FileList, text: Option<&str>) -> String {
    if list.files.is_empty() {
        return match text {
            Some(text) => format!("No File in the Trash has a path holding {text:?}\n"),
            None => "The Trash is empty.\n".into(),
        };
    }
    let mut out = String::new();
    for file in &list.files {
        out.push_str(&format!(
            "{}  {:>12} bytes  {}\n",
            shown_time(file.trashed_ms.unwrap_or_default()),
            file.size,
            file.path.display()
        ));
    }
    out.push_str(
        "`fri restore <file or folder> --at now` puts them back; a folder restored to a \
         time gets back only what went to the Trash after it.\n",
    );
    out
}

async fn get(file: &Path, to: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    // A Library path as `fri files` lists it, kept as given: it may be
    // another Device's.
    let path = std::path::absolute(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let to = match to {
        Some(to) => to.to_owned(),
        None => PathBuf::from(
            path.file_name()
                .ok_or_else(|| format!("{} names no file", file.display()))?,
        ),
    };
    // Resolved here: the Agent runs in another working directory.
    let to = std::path::absolute(&to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    println!("{}", render_got(&agent.get(&path, &to).await?));
    Ok(())
}

fn render_got(got: &Got) -> String {
    let to = got.to.display();
    let mut out = match (&got.from, &got.store) {
        (Some(device), _) => format!(
            "Downloaded {} bytes from Device {device} to {to}; it stays on this Device",
            got.size
        ),
        (None, Some(store)) => format!(
            "Read {} bytes from the Store {} to {to}; it stays on this Device",
            got.size,
            store.display()
        ),
        (None, None) => format!("Wrote {} bytes to {to}", got.size),
    };
    if got.was_kept {
        out.push_str(
            "\nThis Device's Vault kept it as a last resort; now it stays here. Devices \
             running an older FriDrive hold back this Device's changes from now on, until \
             they are updated.",
        );
    }
    out
}

async fn versions(file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let path = resolve(file)?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render_versions(&agent.versions(&path).await?));
    Ok(())
}

fn render_versions(file: &FileVersions) -> String {
    let mut out = file.path.display().to_string();
    if let Some(ms) = file.trashed_ms {
        out.push_str(&format!(" (in the Trash since {})", shown_time(ms)));
    }
    out.push('\n');
    for (i, version) in file.versions.iter().enumerate() {
        out.push_str(&format!(
            "  {}  {:>12} bytes",
            shown_time(version.recorded_ms),
            version.size
        ));
        if version.path != file.path {
            out.push_str(&format!("  as {}", version.path.display()));
        }
        if i + 1 == file.versions.len() {
            out.push_str("  (newest)");
        }
        match &version.unreached {
            None => {}
            Some(held) if held.is_empty() => out.push_str("  (no Copy known)"),
            Some(_) => out.push_str("  (no Device reaches a Copy)"),
        }
        out.push('\n');
    }
    out
}

async fn restore(file: &Path, at: &str) -> Result<(), Box<dyn std::error::Error>> {
    let path = resolve(file)?;
    let (at_ms, shown_ms) = match at {
        // Each File's newest Version, whatever its time: one saved just now
        // is recorded, and so timed, only as it is restored, and another
        // Device's clock may be ahead. By this Device's clock, the Version
        // before would take its place.
        "now" => (u64::MAX, Timestamp::now().as_millisecond() as u64),
        at => parse_time(at).map(|ms| (ms, ms))?,
    };
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    // A File in the Trash may have had the path of what was a folder
    // since: what lies below comes first, unless a file is there now.
    let mut below = Below::default();
    let is_file = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    if !is_file(&path) {
        below = Below::of(&mut agent, &path).await?;
    }
    if below.files.is_empty() {
        let not_a_file = match agent.restore(&path, at_ms).await {
            Err(ClientError::Rpc(e))
                if matches!(e.reason(), Reason::NoSuchFile | Reason::NotAFile) =>
            {
                e
            }
            Ok(restored) => {
                println!("{}", render_restored(&restored));
                if let Some(others) = others_in_trash(&mut agent, &path).await? {
                    println!("{others}");
                }
                return Ok(());
            }
            Err(ClientError::Rpc(e)) => {
                let others = others_in_trash(&mut agent, &path).await?;
                return Err(match others {
                    Some(others) => format!("{}\n{others}", render_error(&e)).into(),
                    None => ClientError::Rpc(e).into(),
                });
            }
            Err(e) => return Err(e.into()),
        };
        // The Agent has looked there by now.
        below = Below::of(&mut agent, &path).await?;
        if below.files.is_empty() {
            return Err(ClientError::Rpc(not_a_file).into());
        }
    }
    let mut done = FolderRestored {
        itself_in_trash: below.itself_in_trash,
        ..FolderRestored::default()
    };
    // As the folder was then: without what was in the Trash already. Now
    // is asked to bring all of it back.
    let mut files = below.files;
    if at != "now" {
        let all = files.len();
        files.retain(|_, trashed_ms| trashed_ms.is_none_or(|ms| ms > at_ms));
        done.in_trash_then = all - files.len();
    }
    for ms in below.path_taken {
        match at != "now" && ms <= at_ms {
            true => done.in_trash_then += 1,
            false => done.path_taken += 1,
        }
    }
    let mut files = files.into_keys().peekable();
    while let Some(file) = files.next() {
        // The file there now keeps its place.
        if let Some(there) = file.ancestors().skip(1).find(|above| is_file(above)) {
            let why = format!("a file stands at {}", there.display());
            done.refused.push((file, why));
            continue;
        }
        // Paths sort with those below one right after it.
        if !is_file(&file) && files.peek().is_some_and(|next| next.starts_with(&file)) {
            let why = "other Files lie below this path, which cannot be both a file and a folder";
            done.refused.push((file, why.into()));
            continue;
        }
        // The Agent follows a symbolic link now in the path to another
        // File, which is not the one listed here.
        if let Ok(real) = fridrive_protocol::resolve(&file)
            && real != file
        {
            let why = format!("this path now leads to {}", real.display());
            done.refused.push((file, why));
            continue;
        }
        match agent.restore(&file, at_ms).await {
            Ok(r) if r.put_back => done.put_back += 1,
            Ok(r) if r.already_newest && r.was_gone => done.written_back += 1,
            Ok(r) if r.already_newest => done.unchanged += 1,
            Ok(_) => done.restored += 1,
            Err(ClientError::Rpc(e)) if e.reason() == Reason::NoSuchVersion => done.newer += 1,
            Err(ClientError::Rpc(e)) => done.refused.push((file, render_error(&e))),
            // The Agent is gone, for the Files after this one too.
            Err(e) => return Err(e.into()),
        }
    }
    print!("{}", render_folder_restored(&path, shown_ms, &done));
    if !done.refused.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

/// What to say of the Files in the Trash deleted from `path`, if another
/// File has that path now.
async fn others_in_trash(agent: &mut Client, path: &Path) -> Result<Option<String>, ClientError> {
    let taken = matches!(agent.versions(path).await, Ok(there) if there.trashed_ms.is_none());
    let trashed = agent.trash(Some(&path.to_string_lossy())).await?.files;
    let count = trashed.iter().filter(|f| f.path == path).count();
    if !taken || count == 0 {
        return Ok(None);
    }
    let (files, stay, it) = match count {
        1 => ("File", "stays", "it"),
        _ => ("Files", "stay", "the last of them"),
    };
    let path = path.display();
    Ok(Some(format!(
        "{count} other {files} deleted from {path} {stay} in the Trash, as its path is taken: \
         to put {it} back, move or rename the file there now, then restore {path} again"
    )))
}

/// The Files at a folder's path and below it.
#[derive(Default)]
struct Below {
    /// The paths of those below, each once, as Files can share one, with
    /// when it went to the Trash, if it is there.
    files: BTreeMap<PathBuf, Option<u64>>,
    /// When each other File below it went to the Trash, whose path one of
    /// `files` has.
    path_taken: Vec<u64>,
    /// Whether the Trash has a File that was at the folder's own path.
    itself_in_trash: bool,
}

impl Below {
    async fn of(agent: &mut Client, folder: &Path) -> Result<Below, ClientError> {
        // Finds more than those below it, as in another case.
        let text = folder.to_string_lossy();
        let files = agent.search(Some(&text)).await?.files;
        let mut trashed = agent.trash(Some(&text)).await?.files;
        let mut below = Below {
            itself_in_trash: trashed.iter().any(|f| f.path == folder),
            ..Below::default()
        };
        // Of those at one path, the Agent restores the one not in the Trash,
        // or else the last to go there: the last here.
        trashed.sort_by_key(|f| f.trashed_ms);
        for f in trashed.into_iter().chain(files) {
            if f.path != folder && f.path.starts_with(folder) {
                let other = below.files.insert(f.path, f.trashed_ms);
                below.path_taken.extend(other.flatten());
            }
        }
        Ok(below)
    }
}

/// What `fri restore` of a folder made of the Files below it.
#[derive(Default)]
struct FolderRestored {
    put_back: usize,
    /// Not in the Trash, with no file at their path.
    written_back: usize,
    restored: usize,
    unchanged: usize,
    /// First saved after the time asked for.
    newer: usize,
    /// In the Trash by the time asked for.
    in_trash_then: usize,
    /// In the Trash, with another File at their path.
    path_taken: usize,
    /// Each with the reason, mostly the Agent's.
    refused: Vec<(PathBuf, String)>,
    /// Whether a File that was at the folder's own path is left in the
    /// Trash.
    itself_in_trash: bool,
}

fn render_folder_restored(folder: &Path, at_ms: u64, done: &FolderRestored) -> String {
    let lines: String = [
        (
            done.put_back,
            "File put back from the Trash",
            "Files put back from the Trash",
        ),
        (
            done.written_back,
            "File put back where no file was",
            "Files put back where no file was",
        ),
        (
            done.restored,
            "File restored to an earlier Version",
            "Files restored to an earlier Version",
        ),
        (
            done.unchanged,
            "File already as it was then",
            "Files already as they were then",
        ),
        (
            done.newer,
            "File first saved after that time, left as it is",
            "Files first saved after that time, left as they are",
        ),
        (
            done.in_trash_then,
            "File already in the Trash then, left there",
            "Files already in the Trash then, left there",
        ),
        (
            done.path_taken,
            "File left in the Trash, as another has its path now",
            "Files left in the Trash, as others have their paths now",
        ),
    ]
    .into_iter()
    .filter(|(count, ..)| *count > 0)
    .map(|(count, one, many)| format!("{count:>5} {}\n", if count == 1 { one } else { many }))
    .collect();
    let mut out = String::new();
    if !lines.is_empty() {
        out = format!(
            "Restored {} to {}:\n{lines}",
            folder.display(),
            shown_time(at_ms)
        );
    }
    if done.itself_in_trash {
        out.push_str(&format!(
            "The File once at {} itself stays in the Trash: other Files lie below that path\n",
            folder.display()
        ));
    }
    match done.refused.len() {
        0 => {}
        1 => out.push_str("1 File could not be restored:\n"),
        n => out.push_str(&format!("{n} Files could not be restored:\n")),
    }
    for (file, why) in &done.refused {
        out.push_str(&format!("  {}: {why}\n", file.display()));
    }
    out
}

fn render_restored(r: &Restored) -> String {
    let (path, from) = (r.path.display(), shown_time(r.from_ms));
    let kept = format!("the Version it had stays in history (`fri versions {path}`)");
    match (r.put_back, r.already_newest) {
        (false, true) if r.was_gone => {
            format!("No file was at {path}; put it back, with its Version from {from}")
        }
        (false, true) => format!("{path} already has its Version from {from}; nothing changed"),
        (true, true) => format!("Put {path} back from the Trash, with its Version from {from}"),
        (false, false) => format!("Restored {path} to its Version from {from}; {kept}"),
        (true, false) => {
            format!("Put {path} back from the Trash and restored its Version from {from}; {kept}")
        }
    }
}

/// `file` as the Agent knows it: see `fridrive_protocol::resolve`.
fn resolve(file: &Path) -> Result<PathBuf, String> {
    let path = std::path::absolute(file).map_err(|e| format!("{}: {e}", file.display()))?;
    fridrive_protocol::resolve(&path)
}

/// A time in milliseconds since the Unix epoch as `fri` shows it: local,
/// to the millisecond, in the form `parse_time` reads.
fn shown_time(ms: u64) -> String {
    match Timestamp::from_millisecond(ms as i64) {
        Ok(t) => t
            .to_zoned(TimeZone::system())
            .strftime("%Y-%m-%d %H:%M:%S%.3f")
            .to_string(),
        Err(_) => format!("{ms} ms after 1970"),
    }
}

/// Milliseconds since the Unix epoch for a time given on the command line,
/// at the end of its last unit, so a time as `fri versions` shows it
/// includes the Version shown there. See `USAGE`.
fn parse_time(at: &str) -> Result<u64, String> {
    let bad = |why: String| format!("cannot read the time {at:?}: {why}");
    let tz = TimeZone::system();
    let end_ms = if let Ok(date) = at.parse::<Date>()
        && !at.contains([' ', 'T', 't'])
    {
        let next = date.tomorrow().map_err(|e| bad(e.to_string()))?;
        next.to_zoned(tz)
            .map_err(|e| bad(e.to_string()))?
            .timestamp()
            .as_millisecond()
            - 1
    } else {
        let start = match at.parse::<Timestamp>() {
            Ok(exact) => exact,
            Err(_) => at
                .parse::<DateTime>()
                .and_then(|civil| civil.to_zoned(tz))
                .map_err(|e| bad(format!("give it like 2026-12-04 14:30 ({e})")))?
                .timestamp(),
        };
        let time = at.split_once([' ', 'T', 't']).map_or("", |(_, t)| t);
        let time = time.split(['Z', 'z', '+', '-']).next().unwrap_or("");
        let unit = if time.contains(['.', ',']) {
            1
        } else if time.matches(':').count() >= 2 {
            1_000
        } else {
            60_000
        };
        start.as_millisecond() + unit - 1
    };
    u64::try_from(end_ms).map_err(|_| bad("it is before 1970".into()))
}

async fn status() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render(&agent.status().await?));
    Ok(())
}

/// Everything wrong on this Device, one line each.
async fn problems() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let problems = match agent.problems().await {
        // An Agent from before `problems` lists them all in `status`.
        Err(ClientError::Rpc(e)) if e.code == RpcError::METHOD_NOT_FOUND => {
            agent.status().await?.why_incomplete
        }
        problems => problems?,
    };
    if problems.is_empty() {
        println!("No problems to list; `fri status` shows how this Device is.");
    }
    for problem in &problems {
        let lines = render_problem(problem);
        println!(
            "{}",
            lines.lines().map(str::trim).collect::<Vec<_>>().join(" ")
        );
    }
    Ok(())
}

/// The `fri` command that deals with `alert`, worded here, as the Agent
/// names none (ADR 0026).
fn next_step(alert: &Alert, status: &Status) -> String {
    let store = (status.stores.iter())
        .find(|s| Some(&s.id) == alert.store.as_ref())
        .and_then(|s| match &s.kind {
            StoreEntry::LocalDisk { path } => Some(path.display().to_string()),
            StoreEntry::Proton { folder } => Some(folder.clone()),
            StoreEntry::Vault | StoreEntry::Other => None,
        });
    match (alert.kind, store) {
        (AlertKind::RuleUnmeetable, _) => "; `fri rules` says what to add".into(),
        (AlertKind::StoreRetiring, Some(store)) => {
            format!(": `fri store remove {store}`")
        }
        (AlertKind::CatalogCopyFailing, _) => {
            ": check that the Store has room and that it can be written to".into()
        }
        // Nothing to run: what helps is to keep what is there.
        (AlertKind::CopiesUnchecked, _) => {
            ". Keep what is in the Store, and put back what was deleted from it, as from Proton \
             Drive's trash. If you still have a file that `fri rules` lists as short, save it \
             again in its folder"
                .into()
        }
        // What lists them, and the Store to add, is said there.
        (AlertKind::NoCopy, _) => "; see `No Copy` below".into(),
        (AlertKind::StoreUnreached, Some(store)) => {
            format!(": `fri store remove --lost {store}`")
        }
        _ => String::new(),
    }
}

fn render(status: &Status) -> String {
    let only = |kind| {
        !status.why_incomplete.is_empty() && status.why_incomplete.iter().all(|p| p.kind == kind)
    };
    let health = match status.health {
        Health::NoLibrary => "no Library on this Device yet (run `fri init`)",
        Health::Ok => "ok",
        Health::Incomplete if only(ProblemKind::TakeoverUnreadable) => {
            "a file of the Agent cannot be read"
        }
        Health::Incomplete if only(ProblemKind::NotApprovedBy) => {
            "apart from another Device of the Library"
        }
        Health::Incomplete => "some Files or folders are not being recorded",
        Health::Stopped => "stopped: this Device records nothing",
        Health::Other => "not known to this `fri`: update FriDrive here to see it",
    };
    let mut out = format!("Devices:  {}\n", status.devices);
    for sync in &status.syncs {
        let synced = synced(sync);
        out.push_str(&format!("  Device {}: {synced}", short(&sync.device)));
        out.push_str(&failing("cannot reach it", sync.failing.as_ref()));
        out.push('\n');
        if let Some(held) = held_back(sync) {
            out.push_str(&format!("    {held}\n"));
        }
    }
    out.push_str(&format!(
        "Files:    {}{}\nVersions: {}\nHealth:   {health}\n",
        status.files,
        match status.trashed {
            0 => String::new(),
            trashed => format!(", {trashed} of them in the Trash"),
        },
        status.versions
    ));
    const SHOWN: usize = 5;
    let problems: Vec<String> = match status.why_incomplete.is_empty() {
        true => status.problems.clone(),
        false => status.why_incomplete.iter().map(render_problem).collect(),
    };
    for problem in problems.iter().take(SHOWN) {
        out.push_str(&format!("  {problem}\n"));
    }
    // An Agent from before `problems_total` lists them all.
    let all = (status.problems_total as usize).max(problems.len());
    let more = all - problems.len().min(SHOWN);
    if more > 0 {
        out.push_str(&format!(
            "  and {more} more; `fri status --problems` lists them all\n"
        ));
    }
    match (&status.why_stopped, &status.stopped) {
        (Some(stop), Some(said)) => out.push_str(&format!("  {}\n", render_stop(stop, said))),
        (None, Some(said)) => out.push_str(&format!("  {said}\n")),
        (_, None) => {}
    }
    if let Some(takeover) = &status.takeover {
        out.push_str(&render_takeover(takeover));
    }
    match status.skipped {
        0 => {}
        1 => out.push_str(
            "Skipped:  1 item in watched folders is not recorded; `fri skipped` lists it\n",
        ),
        n => out.push_str(&format!(
            "Skipped:  {n} items in watched folders are not recorded; `fri skipped` lists them\n"
        )),
    }
    for alert in &status.alerts {
        out.push_str(&format!(
            "Alert:    {} since {}: {}{}\n",
            alert.what,
            shown_time(alert.since_ms),
            alert.why,
            next_step(alert, status)
        ));
    }
    if let Some(unreached) = &status.unreached {
        render_unreached(&mut out, unreached, status.devices == 1);
    }
    match status.questions {
        0 => {}
        1 => out.push_str("Review:   1 question waiting; `fri review` shows it\n"),
        n => out.push_str(&format!(
            "Review:   {n} questions waiting; `fri review` shows them\n"
        )),
    }
    if let Some(pinned) = &status.pinned {
        out.push_str(&render_pinned(pinned));
    }
    out.push_str(&render_joins(status));
    if status.health == Health::NoLibrary {
        return out;
    }
    out.push_str(&format!("Stores:   {}\n", status.stores.len()));
    // This Device's Stores, then each other Device's under it.
    let mut others: Vec<&str> = Vec::new();
    for device in status.stores.iter().filter_map(|s| s.device.as_deref()) {
        if !others.contains(&device) {
            others.push(device);
        }
    }
    for of in [None].into_iter().chain(others.into_iter().map(Some)) {
        let indent = match of {
            None => "  ",
            Some(device) => {
                out.push_str(&format!("  Device {}:\n", short(device)));
                "    "
            }
        };
        for store in status.stores.iter().filter(|s| s.device.as_deref() == of) {
            out.push_str(indent);
            render_store(&mut out, store);
            if store.device_removed {
                render_device_removed(&mut out, &format!("{indent}  "), store);
            }
        }
    }
    render_rule_status(&mut out, status);
    out
}

/// The Versions no Device reaches a Copy of, which is not to wait for it, with
/// what brings them back, if anything does. `alone`, this is the Library's only
/// Device, so no other may hold one still.
fn render_unreached(out: &mut String, unreached: &Unreached, alone: bool) {
    let versions = |n: u64| match n {
        1 => "1 Version".to_owned(),
        n => format!("{n} Versions"),
    };
    let files = |n: u64| match n {
        1 => "1 File".to_owned(),
        n => format!("{n} Files"),
    };
    let newest: Vec<String> = [
        (unreached.newest, ""),
        (unreached.newest_trashed, " in the Trash"),
    ]
    .into_iter()
    .filter(|&(n, _)| n > 0)
    .map(|(n, which)| format!("the newest of {}{which}", files(n)))
    .collect();
    let of = match newest.join(" and ") {
        none if none.is_empty() => "older ones, not the newest of any File".to_owned(),
        newest if unreached.newest + unreached.newest_trashed == unreached.files => {
            format!("{newest} among them")
        }
        newest => format!("{newest} among them, the others older"),
    };
    out.push_str(&format!(
        "No Copy:  no Device is known to reach a Copy of {} of {} ({of});\n  \
         none is made again until one does; `fri files --unreached` lists them\n",
        versions(unreached.versions),
        files(unreached.files)
    ));
    let held = unreached.versions - unreached.gone;
    if held > 0 {
        out.push_str(&format!(
            "  {}: a Store below, whose Device was removed, holds {}; once a Device takes it \
             over, {} again\n",
            versions(held),
            if held == 1 { "it" } else { "them" },
            if held == 1 { "it counts" } else { "they count" },
        ));
    }
    if unreached.gone > 0 {
        out.push_str(&format!(
            "  {}: no Store is known to hold a Copy that can still be read",
            versions(unreached.gone)
        ));
        if !alone {
            out.push_str(
                "; a Device that has not synced since may, and it counts again once that syncs",
            );
        }
        if unreached.newest_gone > 0 {
            out.push_str(&format!(
                "; {} of them the newest of a File: if you still have such a file, save it \
                 again at the same path in a watched folder",
                unreached.newest_gone
            ));
        }
        out.push('\n');
    }
}

/// The line saying how many Versions let go, and pieces no Version
/// names, still take space in the Vault, as the Catalog is not shown
/// whole yet or the old chunk wait is not over (ADR 0027), and why; the
/// Agent's words for a reason this `fri` does not know.
fn render_pinned(pinned: &Pinned) -> String {
    let device = pinned.device.as_deref().map(short).unwrap_or("?");
    let store = pinned.store.as_deref().unwrap_or("?");
    let why = match pinned.why {
        PinnedWhy::Stopped => "this Device stopped".to_owned(),
        PinnedWhy::Behind => "this Device's Catalog was rolled back, as when restored from a \
                              backup"
            .to_owned(),
        PinnedWhy::DeviceNotShown => {
            format!("waiting for Device {device} to sync with this one")
        }
        PinnedWhy::DeviceUnknown => format!(
            "Device {device} was heard from, but the Catalog does not name it, as when \
             restored from a backup"
        ),
        PinnedWhy::DeviceRemoved => format!(
            "Device {device} was removed, and may hold changes this Catalog lacks, so it \
             is kept for good"
        ),
        PinnedWhy::StoreUnknown => format!(
            "Store {store} was seen, but the Catalog does not name it, as when restored \
             from a backup"
        ),
        PinnedWhy::WaitingForTime => match pinned.free_at_ms {
            Some(ms) => format!(
                "freed {}, once the wait `fri old-chunks` sets is over",
                shown_time(ms)
            ),
            None => "freed once the wait `fri old-chunks` sets is over".to_owned(),
        },
        PinnedWhy::WaitIsNever => "kept for good, as `fri old-chunks` is set to never".to_owned(),
        PinnedWhy::ClockSetBack => "this Device's clock was set back, so the wait starts again \
                                     once every Catalog is shown to hold its changes again"
            .to_owned(),
        PinnedWhy::HeardTooMany => {
            "too many Devices asked to sync since the Agent started".to_owned()
        }
        PinnedWhy::Other => pinned.what.clone(),
    };
    let mut what = Vec::new();
    match pinned.versions {
        0 => {}
        1 => what.push("1 Version let go".to_owned()),
        n => what.push(format!("{n} Versions let go")),
    }
    match pinned.chunks.unwrap_or(0) {
        0 => {}
        1 => what.push("1 old chunk no Version names".to_owned()),
        n => what.push(format!("{n} old chunks no Version names")),
    }
    let verb = match pinned.versions + pinned.chunks.unwrap_or(0) {
        1 => "takes",
        _ => "take",
    };
    format!(
        "Space:    {} still {verb} space in the Vault: {why}\n",
        what.join(" and ")
    )
}

/// A problem as `fri status` says it, with the command that deals with
/// it.
fn render_problem(problem: &Problem) -> String {
    match (problem.kind, &problem.path, &problem.device) {
        (ProblemKind::FolderMissing, Some(folder), _) => format!(
            "{0} is missing, or another disk is there; if it is the right one, run \
             `fri add {0}` again",
            folder.display()
        ),
        (ProblemKind::RemovedBy, _, Some(by)) => format!(
            "Device {} says this Device was removed from the Library; if so, it stops once \
             it sees the removal, and joins again with `fri join`",
            short(by)
        ),
        (ProblemKind::NotApprovedBy, _, Some(by)) => format!(
            "Device {by} says this Device is not approved in the Library, and no Device it \
             knows approved it, so the two do not sync. Run `fri invite` there, \
             `fri join <ticket>` here, then the `fri approve` command it shows, there. That \
             Device then stops keeping Copies in the Stores both reach, and this one goes \
             on. If Device {by} has itself stopped, do first what its own `fri status` says. \
             Do not remove Device {by} while it still runs: it would not learn of it, and \
             would keep writing to its Stores.",
            by = short(by)
        ),
        (ProblemKind::TakeoverUnreadable, Some(file), _) => format!(
            "{0} cannot be read. It holds what this recovered Device waited for before it \
             takes over other Devices' Stores. While the file is there, this Device frees no \
             Copy from its Vault and writes to no other Device's Store. Leave it there until \
             every other Device is dealt with:\n    \
             1. For each Device that still runs but does not sync with this one, as \
             `fri devices` shows: run `fri invite` there, `fri join <ticket>` here, then the \
             `fri approve` command it shows, there. If that Device has itself stopped, do \
             first what its own `fri status` says.\n    \
             2. For each Device gone for good: `fri devices remove <device>`. This cannot be \
             undone. Never remove a Device that still runs: it may not learn of it, and would \
             keep writing to its Stores.\n    \
             3. For each Store a removed Device reached that you still have: \
             `fri store add --proton <folder>`, or `fri store add <folder>` for a disk.\n    \
             4. Only then move the file away. If it is moved earlier, Copies on Devices that \
             are gone still count, so this Device may free one still needed.",
            file.display()
        ),
        _ => problem.what.clone(),
    }
}

/// Why this Device stopped, and the commands that let it go on; the
/// Agent's words, `said`, for a kind or step this `fri` does not know.
fn render_stop(stop: &Stop, said: &str) -> String {
    let why = match stop.kind {
        StopKind::RolledBack => {
            "this Device's Catalog was rolled back, as when restored from a backup, so it \
             stopped writing rather than reuse its change numbers"
        }
        StopKind::Removed => "another Device removed this one from the Library",
        StopKind::NotApproved => {
            "the Device that let this one into the Library was removed before it did, so \
             no approval of this Device counts and it stopped writing"
        }
        StopKind::Other => return said.to_owned(),
    };
    match &stop.next {
        Next::Join { through } => format!(
            "{why}. Join the Library again as a new Device: run `fri invite` on {} and \
             `fri join <ticket>` here; approving it there removes this Device's old key",
            devices_named(through)
        ),
        Next::Recover => format!(
            "{why}, and no other Device is left to let it join again. Run \
             `fri recover <store folder>...` here with the Recovery phrase"
        ),
        _ => said.to_owned(),
    }
}

/// A Store's line in `fri status`, after its indent: what it is, its kind
/// of media, and how it is doing.
fn render_store(out: &mut String, store: &StoreStatus) {
    let (what, kind) = match (&store.kind, &store.device) {
        (StoreEntry::Vault, None) => ("this Device's Vault".to_owned(), ""),
        (StoreEntry::Vault, Some(_)) => ("Vault".to_owned(), ""),
        (StoreEntry::LocalDisk { path }, _) => (path.display().to_string(), "local disk, "),
        (StoreEntry::Proton { folder }, _) => (folder.clone(), "Proton Drive, "),
        (StoreEntry::Other, _) => (
            format!(
                "Store {} of a kind this `fri` does not know",
                short(&store.id)
            ),
            "",
        ),
    };
    let media = media_name(store.media);
    let offsite = if store.offsite { ", offsite" } else { "" };
    out.push_str(&format!("{what} ({kind}{media}{offsite})"));
    if store.own_disk {
        out.push_str(", on this Device's own disk");
    }
    match store.last_copy_ms {
        Some(ms) => out.push_str(&format!(": last Copy {}", shown_time(ms))),
        // Those there are said with why they do not count.
        None if store.device_removed => {}
        None => out.push_str(": no Copies yet"),
    }
    match (store.copies_to_put, store.putting) {
        (0, _) => {}
        (n, putting) => {
            let copies = if n == 1 { "Copy" } else { "Copies" };
            let now = if putting { ", putting one now" } else { "" };
            out.push_str(&format!("; {n} {copies} to put{now}"));
        }
    }
    // Those that cannot be checked wait too, and are said with why.
    let unchecked = store.unchecked.as_ref();
    let waiting = (store.copies_waiting).saturating_sub(unchecked.map_or(0, |u| u.copies));
    match waiting {
        0 => {}
        1 => out.push_str("; 1 Copy there counts once it holds the Catalog that reads it"),
        n => out.push_str(&format!(
            "; {n} Copies there count once it holds the Catalog that reads them"
        )),
    }
    if let Some(u) = unchecked {
        let (copies, do_not, they) = match u.copies {
            1 => ("1 Copy".to_owned(), "does not", "it"),
            n => (format!("{n} Copies"), "do not", "they"),
        };
        out.push_str(&format!(
            "; {copies} there cannot be checked since {}, and {do_not} count until {they} can: {}",
            shown_time(u.since_ms),
            u.why
        ));
    }
    out.push_str(&store_failing(store));
    if let Some(ms) = store.failing.as_ref().and_then(|f| f.retry_ms) {
        out.push_str(&format!("; trying again {}", shown_time(ms)));
    }
    out.push('\n');
}

/// Under the Store of a Device removed, each line after `indent`: that its
/// Copies do not count, and what to do about it (ADR 0024).
fn render_device_removed(out: &mut String, indent: &str, store: &StoreStatus) {
    let copies = match store.copies_unreached {
        0 => "Copies do".to_owned(),
        1 => "1 Copy does".to_owned(),
        n => format!("{n} Copies do"),
    };
    out.push_str(&format!(
        "{indent}its Device was removed: its {copies} not count"
    ));
    if let Some(add) = add_again(store) {
        out.push_str(&format!(
            " until a Device takes it over\n\
             {indent}(`{add}` on the Device it is connected to), or it is retired\n\
             {indent}(`fri store remove`)"
        ));
    }
    out.push('\n');
}

fn media_name(media: Media) -> &'static str {
    match media {
        Media::DeviceDisk => "Device disk",
        Media::ExternalDisk => "external disk",
        Media::Cloud => "cloud",
        Media::Other => "unknown media",
    }
}

/// The Rule's lines in `fri status`: whether it is met, and either what
/// the Stores lack to meet it at all, with what to add, or each File short
/// of it, with the parts it is short of.
fn render_rule_status(out: &mut String, status: &Status) {
    out.push_str(&format!("Rule:     {}", render_rule(status.rule)));
    let Some(rule) = status.rule else {
        out.push('\n');
        return;
    };
    if let Some(have) = &status.unmeetable {
        out.push_str(" (cannot be met)\n");
        render_unmeetable(out, rule, have);
        return;
    }
    let more = "; `fri rules` lists them all";
    if status.files_short == 0 && status.unreached.is_some() {
        out.push_str(" (met, but for the Versions above that have no Copy in reach)\n");
        return;
    }
    render_short(out, rule, status.files_short, &status.short, more);
}

/// Whether `rule` is met, after the Rule's line, and each File short of
/// it listed in `files` with the parts it is short of, of `count` in all;
/// `more` follows how many more there are.
fn render_short(out: &mut String, rule: Rule, count: u64, files: &[ShortFile], more: &str) {
    match count {
        0 => out.push_str(" (met)\n"),
        1 => out.push_str(" (short for 1 File)\n"),
        n => out.push_str(&format!(" (short for {n} Files)\n")),
    }
    for file in files {
        // Copies always; the other parts only when short.
        let mut parts = vec![format!("{} of {} Copies", file.copies, rule.min_copies)];
        if file.media < rule.media {
            parts.push(format!("{} of {} kinds of media", file.media, rule.media));
        }
        if file.offsite < rule.offsite {
            parts.push(format!("{} of {} offsite", file.offsite, rule.offsite));
        }
        if let Some(waits) = &file.waits_for {
            let seen = match waits.last_seen_ms {
                Some(ms) => format!("last seen {}", shown_time(ms)),
                None => "never seen".to_owned(),
            };
            parts.push(format!("waits for Device {}, {seen}", short(&waits.device)));
        }
        if let Some(waited) = &file.waited_in {
            parts.push(format!(
                "its Copy in {} on Device {} has waited over a day",
                waited.store,
                short(&waited.device)
            ));
        }
        out.push_str(&format!(
            "  {}: {}\n",
            file.path.display(),
            parts.join("; ")
        ));
    }
    let listed = files.len() as u64;
    if count > listed {
        out.push_str(&format!("  and {} more{more}\n", count - listed));
    }
}

/// What the Library's Stores lack to meet `rule` at all, what to add, and
/// the most they can meet, as the Agent says them (ADR 0022, P5).
fn render_unmeetable(out: &mut String, rule: Rule, have: &Unmeetable) {
    let kinds = u32::try_from(have.media.len()).unwrap_or(u32::MAX);
    if have.stores < rule.min_copies {
        let stores = match have.stores {
            1 => "1 Store".to_owned(),
            n => format!("{n} Stores"),
        };
        out.push_str(&format!(
            "  The Library has {stores}; the Rule asks for {} Copies, each in its own Store.\n",
            rule.min_copies
        ));
    }
    if kinds < rule.media {
        let named: Vec<&str> = have.media.iter().map(|m| media_name(*m)).collect();
        let kind = if kinds == 1 { "kind" } else { "kinds" };
        out.push_str(&format!(
            "  The Library's Stores are of {kinds} {kind} of media ({}); the Rule asks for {}.\n",
            named.join(", "),
            rule.media
        ));
    }
    if have.offsite < rule.offsite {
        let stores = if have.offsite == 1 { "Store" } else { "Stores" };
        out.push_str(&format!(
            "  The Library has {} offsite {stores}; the Rule asks for {}.\n",
            have.offsite, rule.offsite
        ));
    }
    if have.needs.contains(&Need::Other) {
        out.push_str(
            "  The Rule also needs something this `fri` does not know: update FriDrive here \
             to see what\n",
        );
    }
    // What would add each need, each command once.
    let mut said: Vec<&str> = Vec::new();
    let ways = (have.needs.iter().zip(&have.ways))
        .flat_map(|(need, ways)| ways.iter().map(move |next| (need, next)));
    for (need, next) in ways {
        let Some((what, command)) = adding(next) else {
            continue;
        };
        let what = match need {
            Need::Offsite(_) => "an offsite Store in another place or provider",
            _ => what,
        };
        if said.contains(&command) {
            continue;
        }
        let lead = if said.is_empty() { "Add" } else { "Or add" };
        out.push_str(&format!("  {lead} {what}: {command}\n"));
        said.push(command);
    }
    // None from an Agent before `Unmeetable::meetable`.
    if let Some(most) = have.meetable {
        let mut lower = format!("fri rules --copies {}", most.min_copies);
        if most.media > 1 {
            lower.push_str(&format!(" --media {}", most.media));
        }
        if most.offsite > 0 {
            lower.push_str(&format!(" --offsite {}", most.offsite));
        }
        out.push_str(&format!("  Or lower the Rule: {lower}\n"));
    }
}

/// A Device's key as `status` shows it: its first 8 digits, enough to tell
/// one's own Devices apart.
fn short(device: &str) -> &str {
    device.get(..8).unwrap_or(device)
}

/// `; <what> since <time>: <why>` when something is failing.
fn failing(what: &str, failing: Option<&Failing>) -> String {
    match failing {
        Some(f) => format!("; {what} since {}: {}", shown_time(f.since_ms), f.why),
        None => String::new(),
    }
}

/// What of `store` fails, as `failing` says it.
fn store_failing(store: &StoreStatus) -> String {
    let what = match store.failing.as_ref().map(|f| f.kind) {
        Some(FailingKind::Unchecked) => "its Copies cannot be checked",
        _ => "cannot be used",
    };
    failing(what, store.failing.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_whose_copies_cannot_be_checked_is_not_said_to_be_unusable() {
        let store = |kind: &str| {
            let failing = serde_json::json!({"since_ms": 0, "kind": kind, "why": "a read error"});
            let mut out = String::new();
            let store = serde_json::from_value(serde_json::json!({
                "id": "b", "kind": "local_disk", "path": "/media/b", "media": "external_disk",
                "offsite": false, "copies_to_put": 0, "failing": failing,
            }));
            render_store(&mut out, &store.unwrap());
            out
        };
        let since = shown_time(0);
        let unchecked = format!("; its Copies cannot be checked since {since}: a read error\n");
        assert!(store("unchecked").ends_with(&unchecked));
        let unusable = format!("; cannot be used since {since}: a read error\n");
        assert!(store("not_there").ends_with(&unusable));
    }

    #[test]
    fn copies_that_cannot_be_checked_are_said_apart_from_those_that_wait() {
        let store = |waiting: u64, unchecked: u64| {
            let mut out = String::new();
            let store = serde_json::from_value(serde_json::json!({
                "id": "b", "kind": "local_disk", "path": "/media/b", "media": "external_disk",
                "copies_waiting": waiting,
                "unchecked": {"copies": unchecked, "since_ms": 0, "why": "damaged"},
            }));
            render_store(&mut out, &store.unwrap());
            out
        };
        let since = shown_time(0);
        let start = "/media/b (local disk, external disk): no Copies yet";
        assert_eq!(
            store(1, 1),
            format!(
                "{start}; 1 Copy there cannot be checked since {since}, and does not count \
                 until it can: damaged\n"
            )
        );
        assert_eq!(
            store(14, 12),
            format!(
                "{start}; 2 Copies there count once it holds the Catalog that reads them; \
                 12 Copies there cannot be checked since {since}, and do not count until they \
                 can: damaged\n"
            )
        );
    }

    #[test]
    fn a_folder_restored_counts_its_files_and_names_those_refused() {
        let done = FolderRestored {
            put_back: 214,
            written_back: 2,
            restored: 12,
            unchanged: 180,
            newer: 3,
            in_trash_then: 12,
            path_taken: 4,
            refused: ["a", "b"]
                .map(|n| (format!("/Tax/{n}.pdf").into(), format!("why {n}")))
                .to_vec(),
            itself_in_trash: false,
        };
        let said = render_folder_restored(Path::new("/Tax"), 0, &done);
        let (first, rest) = said.split_once('\n').unwrap();
        assert_eq!(first, format!("Restored /Tax to {}:", shown_time(0)));
        assert_eq!(
            rest,
            "  214 Files put back from the Trash
    2 Files put back where no file was
   12 Files restored to an earlier Version
  180 Files already as they were then
    3 Files first saved after that time, left as they are
   12 Files already in the Trash then, left there
    4 Files left in the Trash, as others have their paths now
2 Files could not be restored:
  /Tax/a.pdf: why a
  /Tax/b.pdf: why b
"
        );

        // None restored is not said to be.
        let none = FolderRestored {
            refused: vec![("/Tax/a.pdf".into(), "why".into())],
            ..FolderRestored::default()
        };
        assert_eq!(
            render_folder_restored(Path::new("/Tax"), 0, &none),
            "1 File could not be restored:\n  /Tax/a.pdf: why\n"
        );
    }

    #[test]
    fn removing_a_device_says_it_keeps_the_key_before_the_yes() {
        assert_eq!(
            removal_question("Device studio (key abababab)"),
            "Remove Device studio (key abababab) from the Library for good? Nothing it does \
             from then on counts, its Vault's Copies are counted lost, those in its other \
             Stores do not count until another Device adds them, and it can come back only by \
             joining again as a new Device.\n\n\
             Removing it does not lock it out of what it already has. It keeps the Library's \
             key, so whoever holds it can still read the Copies in its own Vault and in any \
             Store it can still get at. If it was lost or stolen: sign it out of Proton Drive \
             (in your Proton account's settings, under Security and privacy, end its \
             session), and keep disks that hold Copies away from it."
        );
        let usage = USAGE.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(usage.contains(
            "It keeps the Library's key: removing it does not take back what it can already read."
        ));
    }

    #[test]
    fn only_yes_is_a_yes() {
        for (typed, yes) in [
            (&b"yes\n"[..], true),
            (b"  YES \n", true),
            (b"y\n", false),
            (b"no\n", false),
            (b"", false),
        ] {
            assert_eq!(said_yes(&mut &typed[..]).unwrap(), yes, "{typed:?}");
        }
    }
}
