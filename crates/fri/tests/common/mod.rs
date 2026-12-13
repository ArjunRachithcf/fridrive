//! Shared by the `fri` tests: `fri init`, typing back the words it asks.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// `fri init`, typing back the words of the Recovery phrase it asks for.
/// Its output is as `Command::output` gives it.
pub fn init(home: &Path) -> Output {
    init_typing(home, |phrase, asked| {
        asked
            .iter()
            .map(|&p| format!("{}\n", phrase[p as usize - 1]))
            .collect()
    })
}

/// `fri init`, typing what `typed` makes of the phrase shown and the
/// positions asked; nothing when it asks for none.
pub fn init_typing(home: &Path, typed: impl FnOnce(&[String], &[u32]) -> String) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fri"))
        .env("FRIDRIVE_HOME", home)
        .arg("init")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut shown = String::new();
    loop {
        let mut line = String::new();
        if stdout.read_line(&mut line).unwrap() == 0 {
            break;
        }
        shown.push_str(&line);
        if line.starts_with("To check") {
            let asked: Vec<u32> = line
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|n| n.parse().ok())
                .collect();
            stdin
                .write_all(typed(&phrase(&shown), &asked).as_bytes())
                .unwrap();
            break;
        }
    }
    drop(stdin);
    stdout.read_to_string(&mut shown).unwrap();
    let mut out = child.wait_with_output().unwrap();
    out.stdout = shown.into_bytes();
    out
}

/// The words of the Recovery phrase as `fri init` shows them, numbered.
fn phrase(shown: &str) -> Vec<String> {
    let mut words = vec![String::new(); 24];
    for line in shown.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for pair in tokens.windows(2) {
            if let Some(Ok(n)) = pair[0].strip_suffix('.').map(str::parse::<usize>)
                && (1..=24).contains(&n)
            {
                words[n - 1] = pair[1].to_owned();
            }
        }
    }
    words
}
