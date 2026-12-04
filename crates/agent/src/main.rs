//! The FriDrive Agent: the one program on a Device that owns all state.
//! Every client talks to it over the local socket (ADR 0002).

use std::fs::File;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fridrive_protocol::{
    Health, Hello, Line, PROTOCOL_VERSION, Response, RpcError, Status, home, method, read_line,
    socket_path,
};
use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

struct Agent;

impl Agent {
    fn handle(&self, method: &str, _params: Value) -> Result<Value, RpcError> {
        match method {
            method::HELLO => Ok(to_value(Hello {
                protocol: PROTOCOL_VERSION,
            })),
            method::STATUS => Ok(to_value(Status {
                protocol: PROTOCOL_VERSION,
                devices: 0,
                files: 0,
                health: Health::NoLibrary,
            })),
            other => Err(rpc_error(
                RpcError::METHOD_NOT_FOUND,
                format!("unknown method `{other}`"),
            )),
        }
    }
}

fn to_value(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("protocol types always serialise")
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!(
            "fridrive-agent {} (protocol {PROTOCOL_VERSION})",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    if let Err(e) = home().and_then(run) {
        eprintln!("fridrive-agent: {e}");
        std::process::exit(1);
    }
}

#[tokio::main]
async fn run(home: PathBuf) -> Result<(), String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&home)
        .map_err(|e| format!("cannot create {}: {e}", home.display()))?;
    let _lock = lock(&home)?;
    let socket = socket_path(&home);
    let listener = bind(&socket)?;
    eprintln!("fridrive-agent: listening on {}", socket.display());

    let agent = Arc::new(Agent);
    let shutdown = async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("can listen for SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    };
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let agent = agent.clone();
                    tokio::spawn(async move { serve(agent, stream).await });
                }
                Err(e) => eprintln!("fridrive-agent: accept failed: {e}"),
            },
            _ = &mut shutdown => break,
        }
    }
    let _ = std::fs::remove_file(&socket);
    Ok(())
}

/// Takes the Agent's lock on `home` for as long as the returned file lives,
/// so only one Agent ever runs per home, even when two start at once.
fn lock(home: &Path) -> Result<File, String> {
    let path = home.join("agent.lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "another Agent is already running for {}",
            home.display()
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("cannot lock {}: {e}", path.display())),
    }
}

/// Binds the socket. Called with the lock held, so any socket file already
/// there was left by an Agent that died.
fn bind(socket: &Path) -> Result<UnixListener, String> {
    fridrive_protocol::check_socket_path(socket)?;
    match std::fs::remove_file(socket) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "cannot remove stale socket {}: {e}",
                socket.display()
            ));
        }
    }
    let listener = UnixListener::bind(socket)
        .map_err(|e| format!("cannot listen on {}: {e}", socket.display()))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot restrict {}: {e}", socket.display()))?;
    Ok(listener)
}

async fn serve(agent: Arc<Agent>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    loop {
        let (reply, close) = match read_line(&mut reader).await {
            Ok(Line::Text(line)) => (answer(&agent, &line), false),
            Ok(Line::TooLong) => (
                Some(Response::err(
                    Value::Null,
                    rpc_error(RpcError::INVALID_REQUEST, "request is too long"),
                )),
                true,
            ),
            Ok(Line::Closed) | Err(_) => break,
        };
        if let Some(reply) = reply {
            let mut out = serde_json::to_vec(&reply).expect("a response always serialises");
            out.push(b'\n');
            if write.write_all(&out).await.is_err() {
                break;
            }
        }
        if close {
            break;
        }
    }
}

/// Answers one JSON-RPC 2.0 message; notifications (no `id`) get no reply.
fn answer(agent: &Agent, line: &[u8]) -> Option<Response> {
    let message: Value = match serde_json::from_slice(line) {
        Ok(message) => message,
        Err(e) => {
            return Some(Response::err(
                Value::Null,
                rpc_error(RpcError::PARSE_ERROR, e.to_string()),
            ));
        }
    };
    let id = message.get("id").cloned();
    let valid_id = matches!(
        id,
        None | Some(Value::Null | Value::Number(_) | Value::String(_))
    );
    let is_v2 = message.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let method = message.get("method").and_then(Value::as_str);
    let (Some(method), true, true) = (method, valid_id, is_v2) else {
        return Some(Response::err(
            id.unwrap_or(Value::Null),
            rpc_error(RpcError::INVALID_REQUEST, "not a JSON-RPC 2.0 request"),
        ));
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = agent.handle(method, params);
    let id = id?;
    Some(match result {
        Ok(value) => Response::ok(id, value),
        Err(error) => Response::err(id, error),
    })
}

fn rpc_error(code: i64, message: impl Into<String>) -> RpcError {
    RpcError {
        code,
        message: message.into(),
    }
}
