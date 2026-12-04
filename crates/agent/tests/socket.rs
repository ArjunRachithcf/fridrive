//! The Agent, started as its own program, answers over its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{Client, ClientError, Health, PROTOCOL_VERSION, RpcError, socket_path};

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

fn spawn(home: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
        .env("FRIDRIVE_HOME", home)
        .spawn()
        .unwrap()
}

async fn start(home: &Path) -> RunningAgent {
    let agent = RunningAgent {
        child: spawn(home),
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

#[tokio::test]
async fn status_before_init_reports_no_library() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let status = Client::connect(&agent.socket)
        .await
        .unwrap()
        .status()
        .await
        .unwrap();
    assert_eq!(status.protocol, PROTOCOL_VERSION);
    assert_eq!((status.devices, status.files), (0, 0));
    assert_eq!(status.health, Health::NoLibrary);
}

#[tokio::test]
async fn unknown_method_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    let err = client
        .call::<serde_json::Value>("nope", serde_json::Value::Null)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ClientError::Rpc(RpcError {
            code: RpcError::METHOD_NOT_FOUND,
            ..
        })
    ));
    // The connection stays usable after an error.
    client.status().await.unwrap();
}

#[tokio::test]
async fn a_second_agent_refuses_to_start() {
    let home = tempfile::tempdir().unwrap();
    let _first = start(home.path()).await;
    let status = spawn(home.path()).wait().unwrap();
    assert!(!status.success());
}

#[tokio::test]
async fn a_stale_socket_is_replaced() {
    let home = tempfile::tempdir().unwrap();
    let stale = std::os::unix::net::UnixListener::bind(socket_path(home.path())).unwrap();
    drop(stale); // the file stays, nobody listens
    let agent = start(home.path()).await;
    Client::connect(&agent.socket)
        .await
        .unwrap()
        .status()
        .await
        .unwrap();
}
