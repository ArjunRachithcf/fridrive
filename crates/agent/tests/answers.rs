//! Every call is answered, whatever its paths hold (ADR 0026, point 17):
//! a File whose name is not UTF-8 is listed and acted on through the
//! socket, and a call that fails inside the Agent is answered `INTERNAL`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{Client, ClientError, RpcError, socket_path};
use serde_json::{Value, json};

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

async fn start(home: &Path, env: &[(&str, &str)]) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .envs(env.iter().copied())
            .spawn()
            .unwrap(),
        socket: socket_path(home),
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(&agent.socket).await.is_err() {
        assert!(
            Instant::now() < deadline,
            "the Agent never opened its socket"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent
}

impl RunningAgent {
    async fn client(&self) -> Client {
        let mut client = Client::connect(&self.socket).await.unwrap();
        // A call left unanswered fails the test rather than hanging it.
        client.set_timeout(Duration::from_secs(20));
        client
    }
}

/// A folder to watch and a home for the Agent, resolved as the Agent keeps
/// them.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let home = real.join("home");
    let folder = real.join("watched");
    std::fs::create_dir(&folder).unwrap();
    (root, home, folder)
}

/// Sends one request as a raw line and reads its reply, so the test sees
/// the wire as a client in another language does.
#[cfg(target_os = "linux")]
async fn raw(socket: &Path, method: &str, params: Value) -> Value {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut stream = tokio::net::UnixStream::connect(socket).await.unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    stream
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    tokio::time::timeout(Duration::from_secs(20), reader.read_line(&mut line))
        .await
        .expect("the Agent answers")
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

/// macOS keeps every name UTF-8; on Linux a name is any bytes, and old
/// Latin-1 names are common.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_whose_name_is_not_utf8_is_listed_restored_and_fetched() {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let (_root, home, folder) = dirs();
    let name = OsString::from_vec(b"caf\xe9.txt".to_vec());
    let file = folder.join(&name);
    std::fs::write(&file, "first").unwrap();
    let agent = start(&home, &[]).await;
    agent.client().await.init().await.unwrap();
    let watched = agent.client().await.add(&folder).await.unwrap().unwrap();
    assert_eq!(watched.files, 1);

    // On the wire: the path is shown with U+FFFD and carried as its bytes.
    let wire = json!({"display": format!("{}/caf\u{FFFD}.txt", folder.display()),
        "bytes": data_encoding::BASE64.encode(file.as_os_str().as_bytes())});
    let files = raw(&agent.socket, "files", Value::Null).await;
    assert_eq!(files["result"]["files"][0]["path"], wire, "{files}");
    let status = raw(&agent.socket, "status", Value::Null).await;
    assert_eq!(status["result"]["files"], 1, "{status}");

    // Through the `Client`, the path is the File's own.
    let listed = agent.client().await.files().await.unwrap();
    assert_eq!(listed.files[0].path, file);
    agent.client().await.status().await.unwrap();

    // A second Version, then the first restored by the path as listed.
    std::fs::write(&file, "second").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let versions = loop {
        let versions = agent.client().await.versions(&file).await.unwrap();
        if versions.versions.len() == 2 {
            break versions;
        }
        assert!(Instant::now() < deadline, "the edit was never recorded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(versions.path, file);
    let restored = raw(
        &agent.socket,
        "restore",
        json!({"file": wire, "version": versions.versions[0].id}),
    )
    .await;
    assert_eq!(restored["result"]["path"], wire, "{restored}");
    assert_eq!(std::fs::read(&file).unwrap(), b"first");

    // Fetched to a name that is not UTF-8 either.
    let to = home.join(OsString::from_vec(b"copy \xe9".to_vec()));
    let got = agent.client().await.get(&file, &to).await.unwrap();
    assert_eq!(got.to, to);
    assert_eq!(std::fs::read(&to).unwrap(), b"first");

    // A Store in a folder whose name is not UTF-8 is added and listed.
    let store = home
        .parent()
        .unwrap()
        .join(OsString::from_vec(b"st\xf8re".to_vec()));
    std::fs::create_dir(&store).unwrap();
    let added = agent
        .client()
        .await
        .add_store(&store, true)
        .await
        .unwrap()
        .unwrap();
    let local = fridrive_protocol::StoreEntry::LocalDisk { path: store };
    assert_eq!(added.store.kind, local);
    let status = agent.client().await.status().await.unwrap();
    assert!(status.stores.iter().any(|s| s.kind == local), "{status:?}");
}

#[tokio::test]
async fn a_call_that_panics_is_answered_internal_and_the_agent_goes_on() {
    let (_root, home, folder) = dirs();
    let agent = start(&home, &[("FRIDRIVE_TEST_PANIC_METHOD", "add")]).await;
    let mut client = agent.client().await;
    client.init().await.unwrap();

    let internal = |result: Result<_, ClientError>| match result {
        Err(ClientError::Rpc(e)) => assert_eq!(e.code, RpcError::INTERNAL, "{e:?}"),
        other => panic!("not answered INTERNAL: {other:?}"),
    };
    // Plain, and as an operation.
    let plain = client
        .call::<Value>("add", json!({"folder": folder}))
        .await
        .map(drop);
    internal(plain);
    internal(client.add(&folder).await.map(drop));
    // The connection and the Agent still answer.
    client.status().await.unwrap();
    agent.client().await.status().await.unwrap();
}
