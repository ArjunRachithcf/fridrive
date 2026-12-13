//! Signs the Proton Drive CLI in (`proton_sign_in`, ADR 0002, ADR 0026),
//! so no client needs a terminal for it.
//!
//! The Agent runs the CLI's `auth login` with no terminal: its input is
//! empty, and what it says is read. The CLI opens the browser itself where
//! it can, says the page to sign in at in case it could not (which works
//! on another device too), and waits until the user signed in there; it
//! asks nothing on its input (cli-drive 0.9.0, by its help and what it
//! prints). The page goes to the client that started the sign-in, never to
//! a log or an error, as it holds a one-time request for this sign-in. The
//! session the CLI makes is its own, in the system keychain, and the
//! password is typed into Proton's page only: FriDrive never sees it.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use fridrive_protocol::{Reason, RpcError, Step};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;

use crate::operations::Op;

/// How long the user has to sign in before the sign-in is given up.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long what the CLI said last is waited for once it ended. Not
/// longer: a browser it started may hold its output open.
const LAST_WORDS: Duration = Duration::from_millis(500);
/// How long the CLI has to end once asked to, before it is killed.
const GRACE: Duration = Duration::from_secs(2);
/// What cli-drive 0.9.0 says before the page to sign in at.
const PAGE_FOLLOWS: &str = "Open following URL manually";

/// Runs `cli`'s `auth login` until it ends: signed in, or not as said in
/// the error. A cancel, or the connection closing, stops it until then by
/// ending the CLI, which then keeps no session.
pub async fn sign_in(cli: &Path, op: &Op) -> Result<(), RpcError> {
    op.tell(Step::SigningIn, None, None);
    // Killed if this call is dropped before it ends the CLI itself.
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
    let mut pages = Pages::default();
    let mut said = Vec::new();
    let mut hear = async |line: String, said: &mut Vec<String>| match pages.hear(&line) {
        Heard::Page(url) => op.tell_url(Step::SigningIn, url).await,
        Heard::Said(words) => said.push(words),
        Heard::Nothing => {}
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
    let ran = match ran {
        Ok(Ok(ran)) => ran,
        Err(stopped) => {
            end(&mut child).await;
            return Err(stopped.into());
        }
        Ok(Err(_)) => {
            end(&mut child).await;
            return Err(failed(format!(
                "Proton Drive was not signed in within {} minutes; sign in again",
                SIGN_IN_TIMEOUT.as_secs() / 60
            )));
        }
    };
    let status = ran.map_err(|e| failed(format!("the Proton Drive CLI: {e}")))?;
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

/// Asks the CLI to end, kills it if it has not within `GRACE`, and waits
/// for it, so none is left running.
async fn end(child: &mut Child) {
    if let Some(pid) = child.id().and_then(|pid| i32::try_from(pid).ok()) {
        // SAFETY: a signal to the CLI started here, not yet waited for, so
        // its pid is still its own.
        unsafe { libc::kill(pid, libc::SIGTERM) };
        if tokio::time::timeout(GRACE, child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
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

/// What a line of the CLI's is to the sign-in.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    /// The page to sign in at, to tell the client: the first one, or the
    /// one said after `PAGE_FOLLOWS`, which takes the place of another
    /// told before it.
    Page(String),
    /// Words to give in the error if the sign-in fails; never a line with
    /// a page in it.
    Said(String),
    Nothing,
}

/// Picks the page to sign in at out of what the CLI says.
#[derive(Default)]
struct Pages {
    /// The page told, if one was.
    told: Option<String>,
    /// Whether `PAGE_FOLLOWS` was said and no page since.
    follows: bool,
    /// Whether the page told came after `PAGE_FOLLOWS`.
    settled: bool,
}

impl Pages {
    fn hear(&mut self, line: &str) -> Heard {
        let line = without_escapes(line);
        if line.contains(PAGE_FOLLOWS) {
            self.follows = true;
        }
        let Some(at) = line.find("https://") else {
            let words = line.trim();
            return match words.is_empty() {
                true => Heard::Nothing,
                false => Heard::Said(words.to_owned()),
            };
        };
        let page = page_at(&line[at..]);
        let after_follows = std::mem::take(&mut self.follows);
        if self.settled || page.len() <= "https://".len() {
            return Heard::Nothing;
        }
        if self.told.is_some() && !after_follows {
            return Heard::Nothing;
        }
        if self.told.as_deref() == Some(page) {
            self.settled = true;
            return Heard::Nothing;
        }
        self.settled = after_follows;
        self.told = Some(page.to_owned());
        Heard::Page(page.to_owned())
    }
}

/// The page that `from`, starting with `https://`, starts with: up to a
/// space, quote or bracket, without the punctuation after it.
fn page_at(from: &str) -> &str {
    let end = from
        .find(|c: char| c.is_whitespace() || "\"'<>`()[]{}".contains(c))
        .unwrap_or(from.len());
    from[..end].trim_end_matches(['.', ',', ';', ':', '!', '?'])
}

/// `line` without terminal escapes, such as colours.
fn without_escapes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters, then one final letter.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC, such as a hyperlink: up to BEL or ESC \.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn failed(why: String) -> RpcError {
    RpcError::new(RpcError::SIGNED_OUT, why).because(Reason::SignInFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://account.proton.me/sign-in?request=1";

    fn heard(lines: &[&str]) -> Vec<Heard> {
        let mut pages = Pages::default();
        lines.iter().map(|line| pages.hear(line)).collect()
    }

    #[test]
    fn the_page_on_a_line_of_its_own_after_the_cli_says_it_follows() {
        assert_eq!(
            heard(&[
                "Sign in in your browser.",
                "Open following URL manually (can be on another device) if browser did not open automatically:",
                PAGE,
            ]),
            [
                Heard::Said("Sign in in your browser.".into()),
                Heard::Said(
                    "Open following URL manually (can be on another device) if browser did not open automatically:"
                        .into()
                ),
                Heard::Page(PAGE.into()),
            ]
        );
    }

    #[test]
    fn a_coloured_quoted_or_bracketed_page_is_found_without_its_dressing() {
        for line in [
            format!("\x1b[1;34m{PAGE}\x1b[0m"),
            format!("\"{PAGE}\""),
            format!("<{PAGE}>"),
            format!("Open following URL manually: {PAGE}."),
            format!("\x1b]8;;{PAGE}\x1b\\{PAGE}\x1b]8;;\x1b\\"),
        ] {
            assert_eq!(heard(&[&line]), [Heard::Page(PAGE.into())], "{line:?}");
        }
    }

    #[test]
    fn the_page_after_the_cli_says_it_follows_replaces_another_link_said_first() {
        assert_eq!(
            heard(&[
                "See https://proton.me/support/drive-cli for help",
                "Open following URL manually if browser did not open automatically:",
                PAGE,
                "or https://proton.me/elsewhere",
            ])[2..],
            [Heard::Page(PAGE.into()), Heard::Nothing]
        );
    }

    #[test]
    fn a_line_with_a_link_is_never_kept_for_the_error() {
        let heard = heard(&[
            &format!("\x1b[1;34m{PAGE}\x1b[0m"),
            "https://",
            &format!("again: {PAGE}"),
        ]);
        assert!(
            heard.iter().all(|h| !matches!(h, Heard::Said(_))),
            "{heard:?}"
        );
    }
}
