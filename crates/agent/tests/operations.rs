//! Long calls as operations (#164, ADR 0026): `start` replies at once with
//! an id, the operation tells its progress and its end as events, and
//! `cancel` or closing the connection stops it having changed nothing. A
//! slow call holds up no other call on its connection. Through a real
//! Agent, its socket and temporary folders.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{
    Client, ClientError, Got, Reason, RpcError, Step, Watched, method, socket_path,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

struct RunningAgent {
    child: Child,
    socket: PathBuf,
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A home, a watched folder holding `tax.pdf`, a folder to get Files
/// into, and the file that holds a `get` up while it exists.
struct Dirs {
    _root: tempfile::TempDir,
    home: PathBuf,
    watched: PathBuf,
    out: PathBuf,
    hold: PathBuf,
}

fn dirs() -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let dirs = Dirs {
        home: real.join("home"),
        watched: real.join("watched"),
        out: real.join("out"),
        hold: real.join("hold"),
        _root: root,
    };
    std::fs::create_dir(&dirs.watched).unwrap();
    std::fs::create_dir(&dirs.out).unwrap();
    std::fs::write(dirs.watched.join("tax.pdf"), b"the return").unwrap();
    dirs
}

/// An Agent whose `get`s wait while `dirs.hold` exists, with a Library
/// watching `dirs.watched`.
async fn start(dirs: &Dirs) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", &dirs.home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_TEST_GET_WAIT_FILE", &dirs.hold)
            .spawn()
            .unwrap(),
        socket: socket_path(&dirs.home),
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(&agent.socket).await.is_err() {
        assert!(
            Instant::now() < deadline,
            "the Agent never opened its socket"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    client.add(&dirs.watched).await.unwrap();
    agent
}

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

fn get_params(dirs: &Dirs, to: &Path) -> Value {
    json!({"file": dirs.watched.join("tax.pdf"), "to": to})
}

/// Waits until the held `get` to `to` has got as far as the hold.
async fn held(to: &Path) {
    let mut waiting = to.as_os_str().to_owned();
    waiting.push(".waiting");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !Path::new(&waiting).exists() {
        assert!(Instant::now() < deadline, "the get never got to the hold");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn rpc(error: ClientError) -> RpcError {
    match error {
        ClientError::Rpc(error) => error,
        other => panic!("not an Agent error: {other}"),
    }
}

/// What is in `dir` but what the hold leaves (`*.waiting`).
fn left_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with(".waiting"))
        .collect();
    names.sort();
    names
}

/// A raw connection, for what the `Client` never does: two calls at once.
struct Raw {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    write: tokio::net::unix::OwnedWriteHalf,
}

impl Raw {
    async fn connect(socket: &Path) -> Raw {
        let (read, write) = UnixStream::connect(socket).await.unwrap().into_split();
        Raw {
            lines: BufReader::new(read).lines(),
            write,
        }
    }

    async fn send(&mut self, id: u64, method: &str, params: Value) {
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let line = format!("{line}\n");
        self.write.write_all(line.as_bytes()).await.unwrap();
    }

    async fn next(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(30), self.lines.next_line())
            .await
            .expect("nothing came")
            .unwrap()
            .expect("the Agent closed the connection");
        serde_json::from_str(&line).unwrap()
    }

    /// Closes the connection as the Agent sees it, and waits until it
    /// closed its side: it does once every call of the connection ended.
    async fn close(mut self) {
        self.write.shutdown().await.unwrap();
        let ended = async { while self.lines.next_line().await.unwrap().is_some() {} };
        tokio::time::timeout(Duration::from_secs(30), ended)
            .await
            .expect("the calls of a closed connection never ended");
    }
}

#[tokio::test]
async fn a_slow_call_holds_up_no_other_call_on_its_connection() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    std::fs::write(&dirs.hold, b"").unwrap();
    let to = dirs.out.join("tax.pdf");

    // A `get` made the old way, as a plain call, waits at the hold; a
    // `status` sent after it on the same connection is answered meanwhile.
    let mut raw = Raw::connect(&agent.socket).await;
    raw.send(1, method::GET, get_params(&dirs, &to)).await;
    held(&to).await;
    raw.send(2, method::STATUS, Value::Null).await;
    let first = raw.next().await;
    assert_eq!(first["id"], 2, "{first}");
    assert_eq!(first["result"]["files"], 1, "{first}");

    // Let go, the `get` replies as it always did.
    std::fs::remove_file(&dirs.hold).unwrap();
    let second = raw.next().await;
    assert_eq!(second["id"], 1, "{second}");
    assert_eq!(second["result"]["size"], 10, "{second}");
    assert_eq!(std::fs::read(&to).unwrap(), b"the return");
}

#[tokio::test]
async fn a_started_get_replies_at_once_tells_its_progress_and_ends_with_what_it_got() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    std::fs::write(&dirs.hold, b"").unwrap();
    let to = dirs.out.join("tax.pdf");
    let mut client = agent.client().await;

    // The reply comes while the `get` is held.
    let operation = client
        .start(method::GET, get_params(&dirs, &to))
        .await
        .unwrap();
    held(&to).await;
    std::fs::remove_file(&dirs.hold).unwrap();

    let mut steps = Vec::new();
    let got: Got = client
        .wait(&operation, |step, done, total| {
            steps.push((step, done, total))
        })
        .await
        .unwrap();
    assert_eq!(got.size, 10);
    assert_eq!(std::fs::read(&to).unwrap(), b"the return");
    // It said it was writing, and how much, last all of it.
    assert!(
        steps.contains(&(Step::Writing, Some(10), Some(10))),
        "{steps:?}"
    );

    // The connection serves calls as before.
    assert_eq!(client.status().await.unwrap().files, 1);
}

#[tokio::test]
async fn a_cancelled_get_leaves_nothing_at_to() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    std::fs::write(&dirs.hold, b"").unwrap();
    let to = dirs.out.join("tax.pdf");
    let mut client = agent.client().await;

    let operation = client
        .start(method::GET, get_params(&dirs, &to))
        .await
        .unwrap();
    held(&to).await;
    assert!(client.cancel(&operation).await.unwrap());
    let error = rpc(client
        .wait::<Got>(&operation, |_, _, _| {})
        .await
        .unwrap_err());
    assert_eq!(error.code, RpcError::CANCELLED, "{}", error.message);
    assert_eq!(error.reason(), Reason::Cancelled);

    // Let go, nothing goes on: no file at `to`, nor beside it.
    std::fs::remove_file(&dirs.hold).unwrap();
    let again = dirs.out.join("again.pdf");
    client
        .get(&dirs.watched.join("tax.pdf"), &again)
        .await
        .unwrap();
    assert_eq!(left_in(&dirs.out), vec!["again.pdf".to_string()]);

    // It is over: cancelling it again names no operation.
    let error = rpc(client.cancel(&operation).await.unwrap_err());
    assert_eq!(error.code, RpcError::NOT_FOUND);
    assert_eq!(error.reason(), Reason::NoSuchOperation);
}

#[tokio::test]
async fn a_get_whose_name_is_taken_meanwhile_says_so_and_leaves_what_took_it() {
    let dirs = dirs();
    // Large, so that it is still being written out when the name is taken.
    let tax = dirs.watched.join("tax.pdf");
    std::fs::write(&tax, vec![7; 8 << 20]).unwrap();
    let agent = start(&dirs).await;
    let to = dirs.out.join("tax.pdf");
    let mut client = agent.client().await;
    let (got, ()) = tokio::join!(client.get(&tax, &to), async {
        let deadline = Instant::now() + Duration::from_secs(30);
        while left_in(&dirs.out).is_empty() {
            assert!(Instant::now() < deadline, "the get never began to write");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        std::fs::write(&to, b"another").unwrap();
    });
    assert_eq!(rpc(got.unwrap_err()).reason(), Reason::AlreadyExists);
    assert_eq!(std::fs::read(&to).unwrap(), b"another");
    assert_eq!(left_in(&dirs.out), ["tax.pdf"]);
}

#[tokio::test]
async fn closing_the_connection_cancels_its_operations() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    std::fs::write(&dirs.hold, b"").unwrap();
    let to = dirs.out.join("tax.pdf");

    // A `get` made the old way, by a client that then goes away, as `fri`
    // does when the user presses Ctrl-C.
    let mut client = agent.client().await;
    let path = dirs.watched.join("tax.pdf");
    let to_now = to.clone();
    let get = tokio::spawn(async move { client.get(&path, &to_now).await });
    held(&to).await;
    get.abort();
    let _ = get.await;

    std::fs::remove_file(&dirs.hold).unwrap();
    let again = dirs.out.join("again.pdf");
    let mut client = agent.client().await;
    client
        .get(&dirs.watched.join("tax.pdf"), &again)
        .await
        .unwrap();
    // The `get` stopped may still be deleting what it wrote.
    let deadline = Instant::now() + Duration::from_secs(30);
    while left_in(&dirs.out) != ["again.pdf"] {
        assert!(Instant::now() < deadline, "{:?}", left_in(&dirs.out));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_folder_being_added_is_not_stopped_but_its_operation_still_ends() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    let more = dirs.watched.with_file_name("more");
    std::fs::create_dir(&more).unwrap();
    std::fs::write(more.join("deed.pdf"), b"deed").unwrap();
    let mut client = agent.client().await;

    let operation = client
        .start(method::ADD, json!({"folder": more}))
        .await
        .unwrap();
    // The folder is watched from the moment it is asked: no cancel
    // undoes that.
    let stopping = match client.cancel(&operation).await {
        Ok(stopping) => stopping,
        // It may well be over already.
        Err(e) => {
            assert_eq!(rpc(e).reason(), Reason::NoSuchOperation);
            false
        }
    };
    assert!(!stopping);
    let watched: Watched = client.wait(&operation, |_, _, _| {}).await.unwrap();
    assert_eq!(watched.files, 1);
}

/// A started `restore` never stops: `cancel` says `stopping: false`, and
/// the client going away does not stop it, so the Version is brought back
/// all the same (ADR 0026, point 5).
#[tokio::test]
async fn a_started_restore_goes_on_past_a_cancel_and_its_client_closing() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    let file = dirs.watched.join("tax.pdf");
    let first = agent.client().await.versions(&file).await.unwrap();
    std::fs::write(&file, b"the amended return").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while agent
        .client()
        .await
        .versions(&file)
        .await
        .unwrap()
        .versions
        .len()
        < 2
    {
        assert!(Instant::now() < deadline, "the edit was never recorded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    {
        let mut client = agent.client().await;
        let version = &first.versions[0].id;
        let operation = client
            .start(method::RESTORE, json!({"file": file, "version": version}))
            .await
            .unwrap();
        match client.cancel(&operation).await {
            Ok(stopping) => assert!(!stopping),
            // It may well be over already.
            Err(e) => assert_eq!(rpc(e).reason(), Reason::NoSuchOperation),
        }
        // Dropped here: the connection closes with the restore running.
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read(&file).unwrap() != b"the return" {
        assert!(Instant::now() < deadline, "the restore stopped");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn only_long_calls_are_started() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    let mut client = agent.client().await;
    let error = rpc(client.start(method::STATUS, Value::Null).await.unwrap_err());
    assert_eq!(error.code, RpcError::INVALID_PARAMS);
    assert_eq!(error.reason(), Reason::NotAnOperation);

    // An operation's own refusal is its end.
    let operation = client
        .start(
            method::GET,
            json!({"file": "/nowhere", "to": dirs.out.join("x")}),
        )
        .await
        .unwrap();
    let error = rpc(client
        .wait::<Got>(&operation, |_, _, _| {})
        .await
        .unwrap_err());
    assert_eq!(error.reason(), Reason::NoSuchFile);
}

#[tokio::test]
async fn a_call_past_the_most_a_connection_runs_is_refused_and_cancel_still_answered() {
    let dirs = dirs();
    let agent = start(&dirs).await;
    std::fs::write(&dirs.hold, b"").unwrap();
    let mut raw = Raw::connect(&agent.socket).await;

    // 63 plain `get`s and one started, all held.
    for n in 1..=63 {
        let to = dirs.out.join(format!("{n}.pdf"));
        raw.send(n, method::GET, get_params(&dirs, &to)).await;
    }
    let last = dirs.out.join("64.pdf");
    let start = json!({"method": method::GET, "params": get_params(&dirs, &last)});
    raw.send(64, method::START, start).await;
    let started = raw.next().await;
    assert_eq!(started["id"], 64, "{started}");
    let operation = started["result"]["operation"].clone();
    for n in 1..=64 {
        held(&dirs.out.join(format!("{n}.pdf"))).await;
    }

    // The 65th is refused at once, as busy.
    raw.send(65, method::STATUS, Value::Null).await;
    let refused = raw.next().await;
    assert_eq!(refused["id"], 65, "{refused}");
    assert_eq!(refused["error"]["code"], RpcError::BUSY, "{refused}");
    assert_eq!(refused["error"]["data"]["reason"], "too_many_calls");

    // `cancel` is still read and answered.
    raw.send(66, method::CANCEL, json!({"operation": operation}))
        .await;
    let mut cancelled = false;
    let mut ended = false;
    while !(cancelled && ended) {
        let line = raw.next().await;
        if line["id"] == 66 {
            assert_eq!(line["result"]["stopping"], true, "{line}");
            cancelled = true;
        } else if line["params"]["event"] == "operation_ended" {
            assert_eq!(line["params"]["error"]["code"], RpcError::CANCELLED);
            ended = true;
        }
    }

    // So is the close: every held `get` stops while it is held, and writes
    // nothing.
    raw.close().await;
    std::fs::remove_file(&dirs.hold).unwrap();
    let again = dirs.out.join("again.pdf");
    let mut client = agent.client().await;
    client
        .get(&dirs.watched.join("tax.pdf"), &again)
        .await
        .unwrap();
    assert_eq!(left_in(&dirs.out), vec!["again.pdf".to_string()]);
}
