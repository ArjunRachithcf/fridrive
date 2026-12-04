//! The protocol between the Agent and its clients (ADR 0002, ADR 0007):
//! JSON-RPC 2.0 over a local Unix socket, one JSON message per line.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

/// Version of the socket protocol; both sides refuse to talk on a mismatch.
pub const PROTOCOL_VERSION: u32 = 1;

/// The folder where the Agent keeps everything it owns on this Device.
/// `FRIDRIVE_HOME` overrides the platform default.
pub fn home() -> PathBuf {
    if let Some(dir) = std::env::var_os("FRIDRIVE_HOME") {
        return dir.into();
    }
    let user_home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        user_home.join("Library/Application Support/FriDrive")
    } else if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(data).join("fridrive")
    } else {
        user_home.join(".local/share/fridrive")
    }
}

/// The Agent's socket inside `home`.
pub fn socket_path(home: &Path) -> PathBuf {
    home.join("agent.sock")
}

pub mod method {
    pub const STATUS: &str = "status";
}

/// Result of the `status` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub protocol: u32,
    pub devices: u64,
    pub files: u64,
    pub health: Health,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// No Library on this Device yet; `fri init` creates one.
    NoLibrary,
    Ok,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub jsonrpc: String,
    pub id: Value,
    pub method: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Response {
    pub fn ok(id: Value, result: Value) -> Self {
        Response {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, error: RpcError) -> Self {
        Response {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub const PARSE_ERROR: i64 = -32700;
    pub const METHOD_NOT_FOUND: i64 = -32601;
}

#[derive(Debug)]
pub enum ClientError {
    /// No Agent is listening at this socket.
    NotRunning(PathBuf),
    Io(std::io::Error),
    Rpc(RpcError),
    BadReply(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::NotRunning(path) => {
                write!(
                    f,
                    "the FriDrive Agent is not running (no socket at {})",
                    path.display()
                )
            }
            ClientError::Io(e) => write!(f, "talking to the Agent failed: {e}"),
            ClientError::Rpc(e) => write!(f, "{} (code {})", e.message, e.code),
            ClientError::BadReply(why) => write!(f, "the Agent sent a reply we cannot read: {why}"),
        }
    }
}

impl std::error::Error for ClientError {}

/// A connection to the Agent.
pub struct Client {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    next_id: u64,
}

impl Client {
    pub async fn connect(socket: &Path) -> Result<Client, ClientError> {
        let stream = UnixStream::connect(socket)
            .await
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                    ClientError::NotRunning(socket.to_owned())
                }
                _ => ClientError::Io(e),
            })?;
        let (read, writer) = stream.into_split();
        Ok(Client {
            reader: BufReader::new(read),
            writer,
            next_id: 1,
        })
    }

    pub async fn call<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<T, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = Request {
            jsonrpc: "2.0".into(),
            id: id.into(),
            method: method.into(),
            params,
        };
        let mut line = serde_json::to_string(&request).expect("a request always serialises");
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(ClientError::Io)?;

        let mut reply = String::new();
        if self
            .reader
            .read_line(&mut reply)
            .await
            .map_err(ClientError::Io)?
            == 0
        {
            return Err(ClientError::BadReply(
                "the Agent closed the connection".into(),
            ));
        }
        let response: Response =
            serde_json::from_str(&reply).map_err(|e| ClientError::BadReply(e.to_string()))?;
        if let Some(error) = response.error {
            return Err(ClientError::Rpc(error));
        }
        serde_json::from_value(response.result.unwrap_or(Value::Null))
            .map_err(|e| ClientError::BadReply(e.to_string()))
    }

    pub async fn status(&mut self) -> Result<Status, ClientError> {
        self.call(method::STATUS, Value::Null).await
    }
}
