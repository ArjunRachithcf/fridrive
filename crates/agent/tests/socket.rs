//! The Agent, started as its own program, answers over its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{
    Client, ClientError, Health, Hello, OLDEST_PROTOCOL, OldChunkWait, PROTOCOL_VERSION,
    PhraseWord, ProtocolRange, Reason, RpcError, Update, socket_path,
};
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

fn spawn(home: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
        .env("FRIDRIVE_HOME", home)
        .env("FRIDRIVE_LINKS", "direct")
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
    let ClientError::Rpc(err) = err else {
        panic!("expected a refusal, got {err:?}");
    };
    assert_eq!(err.code, RpcError::METHOD_NOT_FOUND);
    assert_eq!(err.reason(), fridrive_protocol::Reason::UnknownMethod);
    // The connection stays usable after an error.
    client.status().await.unwrap();
}

/// `hello` picks the newest version the client and the Agent both speak;
/// a client that names none, as every one from before ranges, speaks only
/// version 11, which this Agent no longer does; one that shares none is refused, naming the side to update.
#[tokio::test]
async fn hello_picks_the_newest_shared_version_or_says_which_side_to_update() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    assert_eq!(client.protocol(), PROTOCOL_VERSION);
    let ours = ProtocolRange::OURS;

    let wide = json!({"protocols": {"min": 1, "max": PROTOCOL_VERSION + 5}});
    let hello: Hello = client.call("hello", wide).await.unwrap();
    assert_eq!(hello.protocol, PROTOCOL_VERSION);
    assert_eq!(hello.protocols, Some(ours));

    let range = |min, max| json!({"protocols": {"min": min, "max": max}});
    for (theirs, side) in [
        (
            range(PROTOCOL_VERSION + 1, PROTOCOL_VERSION + 3),
            Update::Agent,
        ),
        (range(1, OLDEST_PROTOCOL - 1), Update::Client),
        (Value::Null, Update::Client),
        (json!({}), Update::Client),
    ] {
        let err = client.call::<Hello>("hello", theirs).await.unwrap_err();
        let ClientError::Rpc(err) = err else {
            panic!("expected a refusal, got {err:?}");
        };
        assert_eq!(err.code, RpcError::WRONG_PROTOCOL);
        assert_eq!(err.reason(), Reason::WrongProtocol);
        let data = err.data.unwrap();
        assert_eq!((data.protocols, data.update), (Some(ours), Some(side)));
    }

    let backwards = json!({"protocols": {"min": PROTOCOL_VERSION + 1, "max": PROTOCOL_VERSION}});
    let err = client.call::<Hello>("hello", backwards).await.unwrap_err();
    let ClientError::Rpc(err) = err else {
        panic!("expected a refusal, got {err:?}");
    };
    assert_eq!(err.reason(), Reason::BadParams);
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

/// Sends raw lines and reads one reply line per expected reply.
async fn raw(socket: &Path, send: &[u8], replies: usize) -> Vec<serde_json::Value> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut stream = tokio::net::UnixStream::connect(socket).await.unwrap();
    stream.write_all(send).await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut out = Vec::new();
    for _ in 0..replies {
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        out.push(serde_json::from_str(&line).unwrap());
    }
    out
}

#[tokio::test]
async fn json_rpc_errors_follow_the_spec() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let replies = raw(
        &agent.socket,
        b"{not json\n\
          {\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"status\"}\n\
          {\"jsonrpc\":\"2.0\",\"method\":\"status\"}\n\
          {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"status\"}\n",
        3,
    )
    .await;
    assert_eq!(replies[0]["error"]["code"], RpcError::PARSE_ERROR);
    assert_eq!(replies[0]["error"]["data"]["reason"], "not_json");
    assert_eq!(replies[1]["error"]["code"], RpcError::INVALID_REQUEST);
    assert_eq!(replies[1]["error"]["data"]["reason"], "not_json_rpc");
    // The notification got no reply, so the next reply is for id 2.
    assert_eq!(replies[2]["id"], 2);
    assert!(replies[2]["result"].is_object());
}

/// A key given twice in one object is refused, wherever it is, as JSON
/// leaves open which counts: a path's `bytes` above all (ADR 0026,
/// point 17).
#[tokio::test]
async fn a_key_given_twice_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let replies = raw(
        &agent.socket,
        b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"versions\",\"params\":\
          {\"file\":{\"display\":\"a\",\"bytes\":\"L3cvYQ==\",\"bytes\":\"L3cvYg==\"}}}\n\
          {\"jsonrpc\":\"2.0\",\"id\":2,\"id\":3,\"method\":\"status\"}\n\
          {\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"status\"}\n",
        3,
    )
    .await;
    for refused in &replies[..2] {
        assert_eq!(refused["error"]["code"], RpcError::PARSE_ERROR, "{refused}");
        assert_eq!(refused["error"]["data"]["reason"], "not_json");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains("given twice"), "{message}");
    }
    assert_eq!(replies[2]["id"], 4);
    assert!(replies[2]["result"].is_object());
}

#[tokio::test]
async fn an_overlong_request_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut huge = vec![b'x'; fridrive_protocol::MAX_LINE + 10];
    huge.push(b'\n');
    let replies = raw(&agent.socket, &huge, 1).await;
    assert_eq!(replies[0]["error"]["code"], RpcError::INVALID_REQUEST);
    assert_eq!(replies[0]["error"]["data"]["reason"], "too_long");
}

#[tokio::test]
async fn init_creates_a_library_with_a_24_word_phrase() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();

    let init = client.init().await.unwrap();
    assert_eq!(init.recovery_phrase.len(), 24);

    let status = client.status().await.unwrap();
    assert_eq!(status.health, Health::Ok);
    assert_eq!((status.devices, status.files), (1, 0));
}

#[tokio::test]
async fn the_phrase_is_given_again_until_confirmed() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    let first = client.init().await.unwrap();
    let key = std::fs::read(home.path().join("keys/library.key")).unwrap();

    // The client died before showing it: the same Library, the same phrase.
    let again = client.init().await.unwrap();
    assert_eq!(again.recovery_phrase, first.recovery_phrase);
    assert_eq!(
        std::fs::read(home.path().join("keys/library.key")).unwrap(),
        key
    );

    client.confirm_phrase().await.unwrap();
    let err = client.init().await.unwrap_err();
    assert!(matches!(
        err,
        ClientError::Rpc(RpcError {
            code: RpcError::LIBRARY_EXISTS,
            ..
        })
    ));
    assert_eq!(
        std::fs::read(home.path().join("keys/library.key")).unwrap(),
        key
    );
}

#[tokio::test]
async fn the_library_is_there_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let phrase = {
        let agent = start(home.path()).await;
        let mut client = Client::connect(&agent.socket).await.unwrap();
        client.init().await.unwrap()
    };
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    assert_eq!(client.status().await.unwrap().health, Health::Ok);
    // Not confirmed before the restart, so it is still given out.
    assert_eq!(
        client.init().await.unwrap().recovery_phrase,
        phrase.recovery_phrase
    );
    client.confirm_phrase().await.unwrap();
    drop(agent);

    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    assert!(client.init().await.is_err());
}

#[tokio::test]
async fn the_old_chunk_wait_is_set_over_the_socket_and_kept() {
    let home = tempfile::tempdir().unwrap();
    let never = OldChunkWait {
        days: 0,
        never: true,
    };
    let days = |days| OldChunkWait { days, never: false };
    {
        let agent = start(home.path()).await;
        let mut client = Client::connect(&agent.socket).await.unwrap();
        assert_eq!(client.status().await.unwrap().old_chunk_wait, None);
        let err = client.set_old_chunk_wait(days(7)).await.unwrap_err();
        assert!(matches!(err, ClientError::Rpc(e) if e.reason() == Reason::NoLibrary));
        client.init().await.unwrap();
        let status = client.status().await.unwrap();
        assert_eq!(status.old_chunk_wait, Some(OldChunkWait::DEFAULT));
        assert_eq!(client.set_old_chunk_wait(days(7)).await.unwrap(), days(7));
        assert_eq!(client.status().await.unwrap().old_chunk_wait, Some(days(7)));
        // At least a day, and at most `MAX_DAYS`.
        for bad in [days(0), days(OldChunkWait::MAX_DAYS + 1)] {
            let err = client.set_old_chunk_wait(bad).await.unwrap_err();
            let ClientError::Rpc(err) = err else {
                panic!("{err:?}");
            };
            assert_eq!(err.reason(), Reason::BadOldChunkWait);
            let range = err.data.unwrap().days_range.unwrap();
            assert_eq!((range.min, range.max, range.default), (1, 3650, 30));
        }
        assert_eq!(client.set_old_chunk_wait(never).await.unwrap(), never);
        // As JSON.
        let status = serde_json::to_value(client.status().await.unwrap()).unwrap();
        assert_eq!(status["old_chunk_wait"], json!({"never": true}));
    }
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    assert_eq!(client.status().await.unwrap().old_chunk_wait, Some(never));
}

/// The words of `phrase` at `positions`, as a user types them back.
fn typed(phrase: &[String], positions: &[u32]) -> Vec<PhraseWord> {
    positions
        .iter()
        .map(|&position| PhraseWord {
            position,
            word: phrase[position as usize - 1].clone(),
        })
        .collect()
}

/// The refusal `confirm_phrase_with` ended with.
fn refusal(result: Result<(), ClientError>) -> RpcError {
    match result {
        Err(ClientError::Rpc(err)) => err,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn the_agent_checks_words_of_the_phrase_back_before_it_stops_giving_it_out() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    let init = client.init().await.unwrap();
    let phrase = &init.recovery_phrase;
    assert_eq!(init.check.len(), 3);
    assert!(
        init.check.windows(2).all(|w| w[0] < w[1]),
        "{:?}",
        init.check
    );
    assert!(
        init.check
            .iter()
            .all(|&p| (1..=phrase.len() as u32).contains(&p))
    );

    // One word wrong: named, and the phrase still unconfirmed.
    let mut words = typed(phrase, &init.check);
    words[1].word = "not-a-word".into();
    let err = refusal(client.confirm_phrase_with(&words).await);
    assert_eq!(err.code, RpcError::INVALID_PARAMS);
    assert_eq!(err.reason(), Reason::WrongWords);
    assert_eq!(err.phrase_positions(), &[init.check[1]]);
    assert!(!err.message.contains(&words[1].word));

    // One left out: named as well.
    let err = refusal(
        client
            .confirm_phrase_with(&typed(phrase, &init.check[..2]))
            .await,
    );
    assert_eq!(err.reason(), Reason::WrongWords);
    assert_eq!(err.phrase_positions(), &[init.check[2]]);
    let again = client.init().await.unwrap();
    assert_eq!(&again.recovery_phrase, phrase);

    // The words the last `init` asked for, typed loosely, confirm it.
    let mut words = typed(phrase, &again.check);
    words[0].word = format!("  {} ", words[0].word.to_uppercase());
    client.confirm_phrase_with(&words).await.unwrap();
    let err = client.init().await.unwrap_err();
    assert!(matches!(
        err,
        ClientError::Rpc(RpcError {
            code: RpcError::LIBRARY_EXISTS,
            ..
        })
    ));
}

#[tokio::test]
async fn each_init_asks_for_other_words() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    let first = client.init().await.unwrap().check;
    let mut differs = false;
    for _ in 0..20 {
        differs |= client.init().await.unwrap().check != first;
    }
    assert!(differs, "every init asked for {first:?}");
}

#[tokio::test]
async fn words_not_in_a_list_are_refused_without_being_echoed() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    let init = client.init().await.unwrap();
    // All of them: a single one, such as `word`, may be in the refusal itself.
    let secret = init.recovery_phrase.join(" ");
    let err = client
        .call::<serde_json::Value>("confirm_phrase", serde_json::json!({ "words": secret }))
        .await
        .unwrap_err();
    let ClientError::Rpc(err) = err else {
        panic!("expected a refusal, got {err:?}");
    };
    assert_eq!(err.code, RpcError::INVALID_PARAMS);
    assert_eq!(err.reason(), Reason::BadParams);
    assert!(!err.message.contains(&secret), "{}", err.message);
    // Still unconfirmed.
    assert!(client.init().await.is_ok());
}

#[tokio::test]
async fn words_typed_back_once_confirmed_change_nothing() {
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    let init = client.init().await.unwrap();
    client
        .confirm_phrase_with(&typed(&init.recovery_phrase, &init.check))
        .await
        .unwrap();
    let words = [PhraseWord {
        position: 1,
        word: "not-a-word".into(),
    }];
    client.confirm_phrase_with(&words).await.unwrap();
    assert!(client.init().await.is_err());
}

#[tokio::test]
async fn after_a_restart_the_agent_says_which_words_it_asks_for() {
    let home = tempfile::tempdir().unwrap();
    let phrase = {
        let agent = start(home.path()).await;
        let mut client = Client::connect(&agent.socket).await.unwrap();
        client.init().await.unwrap()
    };
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    // Asked for nothing in this run yet, so it asks now, whatever is given.
    let words: Vec<PhraseWord> = phrase
        .check
        .iter()
        .map(|&position| PhraseWord {
            position,
            word: "not-a-word".into(),
        })
        .collect();
    let err = refusal(client.confirm_phrase_with(&words).await);
    assert_eq!(err.reason(), Reason::WrongWords);
    let asked = err.phrase_positions().to_vec();
    assert_eq!(asked.len(), 3);

    client
        .confirm_phrase_with(&typed(&phrase.recovery_phrase, &asked))
        .await
        .unwrap();
    assert!(client.init().await.is_err());
}

#[tokio::test]
async fn keys_are_readable_only_by_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let agent = start(home.path()).await;
    Client::connect(&agent.socket)
        .await
        .unwrap()
        .init()
        .await
        .unwrap();
    for file in ["keys/library.key", "keys/device.key"] {
        let mode = std::fs::metadata(home.path().join(file))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }
    assert!(!home.path().join("library.sqlite.new").exists());
}

/// Moves the Catalog, with its SQLite side files, from `from` to `to` in
/// `home`.
fn move_catalog(home: &Path, from: &str, to: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::rename(
            home.join(format!("{from}{suffix}")),
            home.join(format!("{to}{suffix}")),
        );
    }
}

#[tokio::test]
async fn keys_without_their_catalog_are_never_removed_or_overwritten() {
    let home = tempfile::tempdir().unwrap();
    let key = || std::fs::read(home.path().join("keys/library.key")).unwrap();
    {
        let agent = start(home.path()).await;
        let mut client = Client::connect(&agent.socket).await.unwrap();
        client.init().await.unwrap();
    }
    let before = key();
    // As when a backup tool moved the Catalog aside.
    move_catalog(home.path(), "library.sqlite", "moved.sqlite");
    {
        let agent = start(home.path()).await;
        let mut client = Client::connect(&agent.socket).await.unwrap();
        assert_eq!(client.status().await.unwrap().health, Health::NoLibrary);
        assert!(client.init().await.is_err());
        assert!(client.join("fri-anything").await.is_err());
    }
    assert_eq!(key(), before);
    assert!(home.path().join("keys/device.key").exists());

    move_catalog(home.path(), "moved.sqlite", "library.sqlite");
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    assert_eq!(client.status().await.unwrap().devices, 1);
}

#[tokio::test]
async fn keys_a_library_being_made_left_behind_are_removed() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("keys")).unwrap();
    std::fs::write(home.path().join("keys/library.key"), [1; 32]).unwrap();
    std::fs::write(home.path().join("keys/device.key"), [2; 32]).unwrap();
    std::fs::write(home.path().join("founding"), b"").unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    assert_eq!(client.status().await.unwrap().health, Health::NoLibrary);
    assert!(!home.path().join("keys/library.key").exists());
    assert!(!home.path().join("founding").exists());
    client.init().await.unwrap();
}

#[tokio::test]
async fn a_library_made_but_not_opened_is_kept_for_the_next_start() {
    let home = tempfile::tempdir().unwrap();
    // The Vault cannot be made where a file is.
    std::fs::write(home.path().join("vault"), b"in the way").unwrap();
    {
        let agent = start(home.path()).await;
        let mut client = Client::connect(&agent.socket).await.unwrap();
        assert!(client.init().await.is_err());
        assert!(client.init().await.is_err(), "never made over it");
    }
    assert!(home.path().join("library.sqlite").exists());
    assert!(home.path().join("keys/library.key").exists());
    assert!(!home.path().join("founding").exists());

    std::fs::remove_file(home.path().join("vault")).unwrap();
    let agent = start(home.path()).await;
    let mut client = Client::connect(&agent.socket).await.unwrap();
    let status = client.status().await.unwrap();
    assert_eq!((status.health, status.devices), (Health::Ok, 1));
}
