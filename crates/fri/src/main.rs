//! `fri`, the FriDrive command line. A thin client: it only talks to the
//! Agent over the local socket and never opens the database or keys (ADR 0002).

use std::io::Write;

use fridrive_protocol::{Client, Health, PROTOCOL_VERSION, Status, home, socket_path};

const USAGE: &str = "usage: fri <command>

commands:
  init           create a new Library on this Device
  add <folder>   watch a folder and keep a Version of every saved change
  status         show the Library's state";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
        Some("status") => runtime.block_on(status()),
        Some("add") if args.len() == 2 => runtime.block_on(add(&args[1])),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("fri: {e}");
        std::process::exit(1);
    }
}

async fn init() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    let init = agent.init().await?;
    let mut out = std::io::stdout().lock();
    out.write_all(render_phrase(&init.recovery_phrase).as_bytes())?;
    out.flush()?;
    // Only now that the phrase is on screen may the Agent stop giving it out.
    agent.confirm_phrase().await?;
    Ok(())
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

async fn add(folder: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Resolved here: the Agent runs in another working directory.
    let folder = std::fs::canonicalize(folder).map_err(|e| format!("{folder}: {e}"))?;
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    agent.add(&folder).await?;
    println!("Watching {}", folder.display());
    Ok(())
}

async fn status() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render(&agent.status().await?));
    Ok(())
}

fn render(status: &Status) -> String {
    let health = match status.health {
        Health::NoLibrary => "no Library on this Device yet (run `fri init`)",
        Health::Ok => "ok",
        Health::Incomplete => "some Files or folders are not being recorded",
    };
    let mut out = format!(
        "Devices:  {}\nFiles:    {}\nVersions: {}\nHealth:   {health}\n",
        status.devices, status.files, status.versions
    );
    const SHOWN: usize = 5;
    for problem in status.problems.iter().take(SHOWN) {
        out.push_str(&format!("  {problem}\n"));
    }
    if status.problems.len() > SHOWN {
        out.push_str(&format!("  and {} more\n", status.problems.len() - SHOWN));
    }
    out
}
