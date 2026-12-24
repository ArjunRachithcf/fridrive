//! The `Client`'s side of events and of `hello` (ADR 0026), against a
//! stand-in Agent on a temporary socket: what it writes is exactly what the
//! test says.

use std::path::{Path, PathBuf};

use fridrive_protocol::{
    Client, ClientError, Event, OLDEST_PROTOCOL, PROTOCOL_VERSION, ProtocolRange, Reason, RpcError,
    Update,
};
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
            // An Agent from before operations knows no `cancel`, and is
            // never sent `start`, which would leave a Recovery phrase in
            // it unwiped.
            assert_ne!(request["method"], "start");
            if request["method"] == "cancel" {
                let error = json!({"code": -32601, "message": "unknown method `cancel`"});
                let reply = json!({"jsonrpc": "2.0", "id": id, "error": error});
                write
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                continue;
            }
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
                "files" => json!({"files": [
                    {"id": "a", "path": "/w/a", "size": 1, "placeholder": false},
                ]}),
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
/// fail. Nor does it know `start`: the long calls are made plainly.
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

/// An Agent from before `ListFiles::trashed` lists the Files not in the
/// Trash instead; none of them is taken for one in it.
#[tokio::test]
async fn an_agent_that_cannot_list_the_trash_puts_no_file_in_it() {
    let (_dir, socket) = agent(Vec::new(), 0, Vec::new()).await;
    let mut client = Client::connect(&socket).await.unwrap();
    assert_eq!(client.files().await.unwrap().files.len(), 1);
    assert!(client.trash(None).await.unwrap().files.is_empty());
}

/// A stand-in Agent that starts every long call as operation `7` and
/// writes `lines` after the reply.
async fn operating(lines: Vec<Value>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines_in = BufReader::new(read).lines();
        while let Some(line) = lines_in.next_line().await.unwrap() {
            let request: Value = serde_json::from_str(&line).unwrap();
            let id = request["id"].clone();
            let result = match request["method"].as_str().unwrap() {
                "hello" => json!({"protocol": PROTOCOL_VERSION}),
                "start" => json!({"operation": "7"}),
                "cancel" => json!({"stopping": false}),
                other => panic!("the client called {other}"),
            };
            let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
            let mut out = format!("{reply}\n");
            if request["method"] == "start" {
                lines.iter().for_each(|l| out.push_str(&format!("{l}\n")));
            }
            write.write_all(out.as_bytes()).await.unwrap();
        }
    });
    (dir, socket)
}

fn pushed(event: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "event", "params": event})
}

/// A long call waits for its operation's end, past its progress, even a
/// step it does not know, and keeps other events for `next_event`.
#[tokio::test]
async fn a_long_call_waits_for_its_operations_end() {
    let got = json!({"to": "/out/tax.pdf", "size": 3, "was_kept": false});
    let (_dir, socket) = operating(vec![
        pushed(
            json!({"seq": 0, "event": "operation_progress", "operation": "7",
            "step": "writing", "done": 1, "total": 3}),
        ),
        pushed(json!({"seq": 5, "event": "review_changed", "questions": 2})),
        pushed(
            json!({"seq": 0, "event": "operation_progress", "operation": "7",
            "step": "something_new"}),
        ),
        pushed(json!({"seq": 0, "event": "operation_ended", "operation": "7", "result": got})),
    ])
    .await;
    let mut client = Client::connect(&socket).await.unwrap();
    let (file, to) = (Path::new("/w/tax.pdf"), Path::new("/out/tax.pdf"));
    assert_eq!(client.get(file, to).await.unwrap().size, 3);
    assert_eq!(questions(client.next_event().await.unwrap()), 2);
}

/// One whose operation was cancelled fails with that.
#[tokio::test]
async fn a_long_call_whose_operation_was_cancelled_fails_with_it() {
    let error = json!({"code": -32009, "message": "cancelled; nothing was changed",
        "data": {"reason": "cancelled"}});
    let (_dir, socket) = operating(vec![pushed(json!({
        "seq": 0, "event": "operation_ended", "operation": "7", "error": error,
    }))])
    .await;
    let mut client = Client::connect(&socket).await.unwrap();
    match client.join_finish().await.unwrap_err() {
        ClientError::Rpc(e) => {
            assert_eq!(e.code, RpcError::CANCELLED);
            assert_eq!(e.reason(), Reason::Cancelled);
        }
        other => panic!("{other}"),
    }
}

/// An operation's end read while waiting for another event is kept for
/// `wait`, not lost.
#[tokio::test]
async fn an_operations_end_read_by_next_event_is_kept_for_wait() {
    let got = json!({"to": "/out/tax.pdf", "size": 3, "was_kept": false});
    let (_dir, socket) = operating(vec![
        pushed(json!({"seq": 0, "event": "operation_ended", "operation": "7", "result": got})),
        pushed(json!({"seq": 5, "event": "review_changed", "questions": 2})),
    ])
    .await;
    let mut client = Client::connect(&socket).await.unwrap();
    let operation = client.start("get", Value::Null).await.unwrap();
    assert_eq!(questions(client.next_event().await.unwrap()), 2);
    let got: fridrive_protocol::Got = client.wait(&operation, |_, _, _| {}).await.unwrap();
    assert_eq!(got.size, 3);
}

/// A stand-in Agent that answers `hello` alone, with `reply` as its
/// `result` or, if it has a `code`, its `error`; what the client sent as
/// `hello`'s params comes out of the receiver.
async fn greeting(reply: Value) -> (tempfile::TempDir, PathBuf, std::sync::mpsc::Receiver<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (sent, params) = std::sync::mpsc::channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let line = lines.next_line().await.unwrap().unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "hello");
        let _ = sent.send(request["params"].clone());
        let key = if reply.get("code").is_some() {
            "error"
        } else {
            "result"
        };
        let line = json!({"jsonrpc": "2.0", "id": request["id"], key: reply});
        write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        // Held open until the client goes.
        let _ = lines.next_line().await;
    });
    (dir, socket, params)
}

/// A client tells the Agent the versions it speaks, and talks to an Agent
/// from before ranges, which ignores them and names its one version, when
/// that version is one of the client's.
#[tokio::test]
async fn a_client_talks_to_an_agent_from_before_ranges_in_its_version() {
    let (_dir, socket, params) = greeting(json!({"protocol": PROTOCOL_VERSION})).await;
    let client = Client::connect(&socket).await.unwrap();
    assert_eq!(client.protocol(), PROTOCOL_VERSION);
    assert_eq!(
        params.recv().unwrap(),
        json!({"protocols": {"min": OLDEST_PROTOCOL, "max": PROTOCOL_VERSION}})
    );
}

/// An Agent older than every version the client speaks is refused, naming
/// the Agent as the side to update.
#[tokio::test]
async fn an_agent_older_than_the_client_is_refused_naming_the_agent() {
    let old = OLDEST_PROTOCOL - 1;
    let (_dir, socket, _) = greeting(json!({"protocol": old})).await;
    match Client::connect(&socket).await.err().unwrap() {
        ClientError::WrongProtocol { agent, update } => {
            assert_eq!(agent, ProtocolRange::only(old));
            assert_eq!(update, Update::Agent);
        }
        other => panic!("{other}"),
    }
}

/// A newer Agent's refusal comes out as the same error, with the side to
/// update it names.
#[tokio::test]
async fn an_agents_refusal_names_the_side_to_update() {
    let theirs = ProtocolRange {
        min: PROTOCOL_VERSION + 1,
        max: PROTOCOL_VERSION + 2,
    };
    let refusal = RpcError::wrong_protocol(theirs, ProtocolRange::OURS, Update::Client);
    let (_dir, socket, _) = greeting(serde_json::to_value(refusal).unwrap()).await;
    let err = Client::connect(&socket).await.err().unwrap();
    match &err {
        ClientError::WrongProtocol { agent, update } => {
            assert_eq!(*agent, theirs);
            assert_eq!(*update, Update::Client);
        }
        other => panic!("{other}"),
    }
    assert!(err.to_string().ends_with("update this client"), "{err}");
}

/// An Agent from before ranges newer than every version the client speaks
/// is refused, naming the client as the side to update.
#[tokio::test]
async fn an_agent_from_before_ranges_newer_than_the_client_names_the_client() {
    let new = PROTOCOL_VERSION + 1;
    let (_dir, socket, _) = greeting(json!({"protocol": new})).await;
    match Client::connect(&socket).await.err().unwrap() {
        ClientError::WrongProtocol { agent, update } => {
            assert_eq!(agent, ProtocolRange::only(new));
            assert_eq!(update, Update::Client);
        }
        other => panic!("{other}"),
    }
}

/// A refusal that names no range or side is not made up into one: it
/// stays the error the Agent sent.
#[tokio::test]
async fn a_refusal_without_its_data_stays_as_sent() {
    let refusal = json!({
        "code": RpcError::WRONG_PROTOCOL, "message": "no",
        "data": {"reason": "wrong_protocol"},
    });
    let (_dir, socket, _) = greeting(refusal).await;
    match Client::connect(&socket).await.err().unwrap() {
        ClientError::Rpc(e) => assert_eq!(e.reason(), Reason::WrongProtocol),
        other => panic!("{other}"),
    }
}

/// A File that moved later in the list of Files short while the client
/// read it, as when a Copy of its first short Version landed, is kept
/// once, as the later page gives it (ADR 0026, point 16).
#[tokio::test]
async fn a_short_file_given_twice_while_paging_is_kept_once_as_given_later() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let file = |id: &str, copies: u32| json!({"id": id, "path": format!("/w/{id}"), "copies": copies, "media": 1, "offsite": 0});
    let first = json!({"files": [file("a", 1), file("b", 1)], "next": "v-b"});
    let second = json!({"files": [file("c", 1), file("a", 2)]});
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines_in = BufReader::new(read).lines();
        while let Some(line) = lines_in.next_line().await.unwrap() {
            let request: Value = serde_json::from_str(&line).unwrap();
            let result = match request["method"].as_str().unwrap() {
                "hello" => json!({"protocol": PROTOCOL_VERSION}),
                "short_files" if request["params"]["after"].is_null() => first.clone(),
                "short_files" => second.clone(),
                other => panic!("the client called {other}"),
            };
            let reply = json!({"jsonrpc": "2.0", "id": request["id"], "result": result});
            write
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let mut client = Client::connect(&socket).await.unwrap();
    let all = client.short_files().await.unwrap();
    let got: Vec<(&str, u32)> = all
        .files
        .iter()
        .map(|f| (f.id.as_str(), f.copies))
        .collect();
    assert_eq!(got, [("b", 1), ("c", 1), ("a", 2)]);
}

/// A plain call the Agent never answers fails once the timeout passes,
/// rather than waiting forever, and the connection takes no more calls.
#[tokio::test]
async fn a_call_the_agent_never_answers_fails_after_the_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        // `hello` is answered; nothing after it is.
        while let Ok(Some(line)) = lines.next_line().await {
            let request: Value = serde_json::from_str(&line).unwrap();
            if request["method"] == "hello" {
                let result = json!({"protocol": PROTOCOL_VERSION});
                let reply = json!({"jsonrpc": "2.0", "id": request["id"], "result": result});
                write
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
            }
        }
    });
    let mut client = Client::connect(&socket).await.unwrap();
    let timeout = std::time::Duration::from_millis(200);
    client.set_timeout(timeout);
    let started = std::time::Instant::now();
    assert!(matches!(
        client.status().await,
        Err(ClientError::NoAnswer(waited)) if waited == timeout
    ));
    assert!(started.elapsed() >= timeout);
    assert!(matches!(
        client.devices().await,
        Err(ClientError::Unanswered)
    ));
    assert!(matches!(
        client.next_event().await,
        Err(ClientError::Unanswered)
    ));
}

/// An Agent not restarted since `fri` was updated runs operations, but
/// not `restore`, `join` or `approve`, which it refuses to start
/// (`not_an_operation`): each is then made as a plain call, with the same
/// parameters, waited for past the plain calls' limit, as it may take long.
#[tokio::test]
async fn a_call_the_agent_cannot_start_is_made_plainly_without_a_limit() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (sent, plain) = std::sync::mpsc::channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        while let Some(line) = lines.next_line().await.unwrap() {
            let request: Value = serde_json::from_str(&line).unwrap();
            let id = request["id"].clone();
            let refused = |code: i64, reason: &str| {
                let error = json!({"code": code, "message": "no", "data": {"reason": reason}});
                json!({"jsonrpc": "2.0", "id": id, "error": error})
            };
            let reply = match request["method"].as_str().unwrap() {
                "hello" => json!({"jsonrpc": "2.0", "id": id,
                    "result": {"protocol": PROTOCOL_VERSION}}),
                "cancel" => refused(-32004, "no_such_operation"),
                "start" => refused(-32602, "not_an_operation"),
                method => {
                    sent.send((method.to_owned(), request["params"].clone()))
                        .unwrap();
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    let result = match method {
                        "restore" => json!({"path": "/w/a.txt", "from_ms": 1,
                            "put_back": false, "already_newest": false}),
                        "join" => json!({"code": "123-456"}),
                        "approve" => json!({"device": "ab"}),
                        other => panic!("the client called {other}"),
                    };
                    json!({"jsonrpc": "2.0", "id": id, "result": result})
                }
            };
            write
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let mut client = Client::connect(&socket).await.unwrap();
    client.set_timeout(std::time::Duration::from_millis(200));

    let restored = client.restore(Path::new("/w/a.txt"), 1).await.unwrap();
    assert_eq!(restored.from_ms, 1);
    assert_eq!(
        plain.recv().unwrap(),
        ("restore".into(), json!({"file": "/w/a.txt", "at_ms": 1}))
    );
    assert_eq!(client.join("fri123").await.unwrap().code, "123-456");
    assert_eq!(
        plain.recv().unwrap(),
        ("join".into(), json!({"ticket": "fri123"}))
    );
    assert_eq!(client.approve("123456", None).await.unwrap().device, "ab");
    assert_eq!(
        plain.recv().unwrap(),
        ("approve".into(), json!({"code": "123456"}))
    );
}
