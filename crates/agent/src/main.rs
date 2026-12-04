fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!(
            "fridrive-agent {} (protocol {})",
            env!("CARGO_PKG_VERSION"),
            fridrive_protocol::PROTOCOL_VERSION
        );
        return;
    }
    eprintln!("fridrive-agent: nothing to do yet");
    std::process::exit(2);
}
