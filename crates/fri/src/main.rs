fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!(
            "fri {} (protocol {})",
            env!("CARGO_PKG_VERSION"),
            fridrive_protocol::PROTOCOL_VERSION
        );
        return;
    }
    eprintln!("fri: nothing to do yet");
    std::process::exit(2);
}
