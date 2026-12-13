//! The `Client`'s side of events (ADR 0026), against a stand-in Agent on a
//! temporary socket: what it writes is exactly what the test says.

use std::path::PathBuf;

use fridrive_protocol::{Client, Event, PROTOCOL_VERSION};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

/// An event line as the Agent pushes it.
fn event(seq: u64, questions: u64) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": "event",
        "params": {"seq": seq, "event": "review_changed", "questions": questions},
    })
    .to_string()
}

/// A stand-in Agent that answers `hello` and `subscribe`, and answers
/// `status` with `before` written first and `events_seq` set to `seq`;
/// after it, `after` is written.
async fn agent(before: Vec<String>, seq: u64, after: Vec<String>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        while let Some(line) = lines.next_line().await.unwrap() {
            let request: Value = serde_json::from_str(&line).unwrap();
            let id = request["id"].clone();
            let mut out = String::new();
            let result = match request["method"].as_str().unwrap() {
                "hello" => json!({"protocol": PROTOCOL_VERSION}),
                "status" => {
                    before.iter().for_each(|l| out.push_str(&format!("{l}\n")));
                    json!({
                        "protocol": PROTOCOL_VERSION, "devices": 1, "files": 0,
                        "versions": 0, "health": "ok", "events_seq": seq,
                        "events_run": "r1",
                    })
                }
                _ => Value::Null,
            };
            out.push_str(&format!(
                "{}\n",
                json!({"jsonrpc": "2.0", "id": id, "result": result})
            ));
            if request["method"] == "status" {
                after.iter().for_each(|l| out.push_str(&format!("{l}\n")));
            }
            write.write_all(out.as_bytes()).await.unwrap();
        }
    });
    (dir, socket)
}

fn questions(event: Event) -> u64 {
    match event {
        Event::ReviewChanged { questions } => questions,
        other => panic!("not a Review event: {other:?}"),
    }
}

/// Events a `status` read already shows, by their `seq`, are skipped,
/// whether they came before its reply or after.
#[tokio::test]
async fn events_a_status_read_shows_are_skipped() {
    let before = vec![event(1, 1), event(2, 2), event(3, 3)];
    let after = vec![event(2, 20), event(4, 4)];
    let (_dir, socket) = agent(before, 2, after).await;
    let mut client = Client::connect(&socket).await.unwrap();
    client.subscribe().await.unwrap();
    let status = client.status().await.unwrap();
    assert_eq!((status.events_seq, status.events_run.as_str()), (2, "r1"));
    assert_eq!(questions(client.next_event().await.unwrap()), 3);
    assert_eq!(questions(client.next_event().await.unwrap()), 4);
}

/// Past 1024 events kept while a call waits, the oldest make way for one
/// `Missed`, which comes first and is never skipped, whatever `status`
/// showed.
#[tokio::test]
async fn too_many_events_waiting_make_way_for_missed() {
    let before = (1..=1030).map(|n| event(n, n)).collect();
    let (_dir, socket) = agent(before, 2000, Vec::new()).await;
    let mut client = Client::connect(&socket).await.unwrap();
    client.subscribe().await.unwrap();
    client.status().await.unwrap();
    assert_eq!(client.next_event().await.unwrap(), Event::Missed);
}

/// An Agent from before `add`, `add_store` and `add_proton_store` returned
/// what they made answers with nothing; the client says so, and does not
/// fail.
#[tokio::test]
async fn an_agent_returning_nothing_for_what_it_added_reads_as_none() {
    let (_dir, socket) = agent(Vec::new(), 0, Vec::new()).await;
    let mut client = Client::connect(&socket).await.unwrap();
    assert_eq!(client.add(std::path::Path::new("/w")).await.unwrap(), None);
    let store = client.add_store(std::path::Path::new("/d"), false).await;
    assert_eq!(store.unwrap(), None);
    let proton = client.add_proton_store("/my-files/FriDrive").await;
    assert_eq!(proton.unwrap(), None);
}
