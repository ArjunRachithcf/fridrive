//! `fri`, the FriDrive command line. A thin client: it only talks to the
//! Agent over the local socket and never opens the database or keys (ADR 0002).

use fridrive_protocol::{Client, Health, PROTOCOL_VERSION, Status, home, socket_path};

const USAGE: &str = "usage: fri <command>

commands:
  status     show the Library's state";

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
        Some("status") => runtime.block_on(status()),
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

async fn status() -> Result<(), Box<dyn std::error::Error>> {
    let mut agent = Client::connect(&socket_path(&home()?)).await?;
    print!("{}", render(&agent.status().await?));
    Ok(())
}

fn render(status: &Status) -> String {
    let health = match status.health {
        Health::NoLibrary => "no Library on this Device yet (run `fri init`)",
        Health::Ok => "ok",
    };
    format!(
        "Devices: {}\nFiles:   {}\nHealth:  {health}\n",
        status.devices, status.files
    )
}
