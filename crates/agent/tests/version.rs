use std::process::Command;

#[test]
fn reports_its_version_and_protocol() {
    let out = Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("fridrive-agent "), "{text}");
    assert!(text.contains("protocol 11"), "{text}");
}
