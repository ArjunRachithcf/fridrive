//! The FriDrive Agent: the one program on a Device that owns all state.
//! Every client talks to it over the local socket (ADR 0002).

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fridrive_protocol::{
    Health, PROTOCOL_VERSION, Request, Response, RpcError, Status, home, method, socket_path,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

struct Agent;

impl Agent {
    fn handle(&self, request: Request) -> Response {
        match request.method.as_str() {
            method::STATUS => Response::ok(request.id, self.status()),
            other => Response::err(
                request.id,
                RpcError {
                    code: RpcError::METHOD_NOT_FOUND,
                    message: format!("unknown method `{other}`"),
                },
            ),
        }
    }

    fn status(&self) -> Value {
        let status = Status {
            protocol: PROTOCOL_VERSION,
            devices: 0,
            files: 0,
            health: Health::NoLibrary,
        };
        serde_json::to_value(status).expect("a status always serialises")
    }
}

#[tokio::main]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!(
            "fridrive-agent {} (protocol {PROTOCOL_VERSION})",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    if let Err(e) = run(home()).await {
        eprintln!("fridrive-agent: {e}");
        std::process::exit(1);
    }
}

async fn run(home: PathBuf) -> Result<(), String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&home)
        .map_err(|e| format!("cannot create {}: {e}", home.display()))?;
    let socket = socket_path(&home);
    let listener = bind(&socket).await?;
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

/// Binds the socket, clearing one left behind by an Agent that died,
/// but refusing to start next to an Agent that is still running.
async fn bind(socket: &Path) -> Result<UnixListener, String> {
    if socket.exists() {
        if UnixStream::connect(socket).await.is_ok() {
            return Err(format!(
                "another Agent is already running on {}",
                socket.display()
            ));
        }
        std::fs::remove_file(socket)
            .map_err(|e| format!("cannot remove stale socket {}: {e}", socket.display()))?;
    }
    let listener = UnixListener::bind(socket)
        .map_err(|e| format!("cannot listen on {}: {e}", socket.display()))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot restrict {}: {e}", socket.display()))?;
    Ok(listener)
}

async fn serve(agent: Arc<Agent>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => agent.handle(request),
            Err(e) => Response::err(
                Value::Null,
                RpcError {
                    code: RpcError::PARSE_ERROR,
                    message: e.to_string(),
                },
            ),
        };
        let mut out = serde_json::to_string(&response).expect("a response always serialises");
        out.push('\n');
        if write.write_all(out.as_bytes()).await.is_err() {
            break;
        }
    }
}
