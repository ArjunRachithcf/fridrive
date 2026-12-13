//! Signs the Proton Drive CLI in (`proton_sign_in`, ADR 0002, ADR 0026),
//! so no client needs a terminal for it.
//!
//! The Agent runs the CLI's `auth login` with no terminal: its input is
//! empty, and what it says is read. The CLI opens the browser itself where
//! it can, says the page to sign in at in case it could not (which works
//! on another device too), and waits until the user signed in there; it
//! asks nothing on its input (cli-drive 0.9.0, by its help and what it
//! prints). The page goes to the client that started the sign-in, never to
//! a log, as it holds a one-time request for this sign-in. The session the
//! CLI makes is its own, in the system keychain, and the password is typed
//! into Proton's page only: FriDrive never sees it.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use fridrive_protocol::{Reason, RpcError, Step};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::mpsc;

use crate::operations::Op;

/// How long the user has to sign in before the sign-in is given up.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long what the CLI said last is waited for once it ended. Not
/// longer: a browser it started may hold its output open.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// Runs `cli`'s `auth login` until it ends: signed in, or not as said in
/// the error. A cancel, or the connection closing, stops it until then by
/// ending the CLI, which then keeps no session.
pub async fn sign_in(cli: &Path, op: &Op) -> Result<(), RpcError> {
    op.tell(Step::SigningIn, None, None);
    // Ended with this call, however it ends.
    let mut child = tokio::process::Command::new(cli)
        .args(["auth", "login"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            failed(format!(
                "cannot run the Proton Drive CLI {}; is it installed? {e}",
                cli.display()
            ))
        })?;
    let (lines, mut heard) = mpsc::unbounded_channel();
    let readers = [
        tokio::spawn(read_lines(child.stdout.take(), lines.clone())),
        tokio::spawn(read_lines(child.stderr.take(), lines)),
    ];
    let mut said = Vec::new();
    let mut told = false;
    let mut hear = async |line: String, said: &mut Vec<String>| match page_in(&line) {
        Some(url) if !told => {
            told = true;
            op.tell_url(Step::SigningIn, url.to_owned()).await;
        }
        Some(_) => {}
        None if !line.trim().is_empty() => said.push(line.trim().to_owned()),
        None => {}
    };
    let run = async {
        let status = loop {
            tokio::select! {
                Some(line) = heard.recv() => hear(line, &mut said).await,
                status = child.wait() => break status,
            }
        };
        let _ = tokio::time::timeout(LAST_WORDS, async {
            while let Some(line) = heard.recv().await {
                hear(line, &mut said).await;
            }
        })
        .await;
        status
    };
    let ran = op
        .gate
        .until(tokio::time::timeout(SIGN_IN_TIMEOUT, run))
        .await;
    for reader in readers {
        reader.abort();
    }
    let status = match ran? {
        Ok(status) => status.map_err(|e| failed(format!("the Proton Drive CLI: {e}")))?,
        Err(_) => {
            return Err(failed(format!(
                "Proton Drive was not signed in within {} minutes; sign in again",
                SIGN_IN_TIMEOUT.as_secs() / 60
            )));
        }
    };
    if status.success() {
        return Ok(());
    }
    let said = said.join("; ");
    let said: String = said.chars().take(500).collect();
    Err(failed(format!(
        "signing in to Proton Drive failed ({status}){}",
        if said.is_empty() {
            String::new()
        } else {
            format!(": {said}")
        }
    )))
}

/// Sends each line `stream` says to `lines`, until it closes.
async fn read_lines(stream: Option<impl AsyncRead + Unpin>, lines: mpsc::UnboundedSender<String>) {
    let Some(stream) = stream else { return };
    let mut stream = BufReader::new(stream).lines();
    while let Ok(Some(line)) = stream.next_line().await {
        if lines.send(line).is_err() {
            return;
        }
    }
}

/// The page to sign in at that `line` names, if it names one.
fn page_in(line: &str) -> Option<&str> {
    line.split_whitespace()
        .find(|word| word.starts_with("https://"))
}

fn failed(why: String) -> RpcError {
    RpcError::new(RpcError::SIGNED_OUT, why).because(Reason::SignInFailed)
}
