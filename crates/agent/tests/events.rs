//! Push events over the socket (#164, ADR 0026): a client that subscribes
//! hears what changes as it happens, and still makes calls; a client that
//! never subscribes gets only replies, as before. Through a real Agent,
//! its socket and temporary folders standing in for disks.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{
    AlertKind, Client, Event, Health, Need, Next, ProblemKind, Rule, StoreEntry, StoreStatus,
    socket_path,
};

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
            .env("FRIDRIVE_PACK_WAIT_MS", "0")
            .env("FRIDRIVE_RETRY_MS", "200")
            .env("FRIDRIVE_REACH_MS", "100")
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
        Client::connect(&self.socket).await.unwrap()
    }

    async fn subscribed(&self) -> Client {
        let mut client = self.client().await;
        client.subscribe().await.unwrap();
        client
    }
}

/// A home for the Agent, a folder to watch and a folder for a Store, with
/// symbolic links resolved.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let (home, watched, disk) = (real.join("home"), real.join("watched"), real.join("disk"));
    std::fs::create_dir(&watched).unwrap();
    std::fs::create_dir(&disk).unwrap();
    (root, home, watched, disk)
}

/// The next event `found` picks, skipping the others; fails after a while.
async fn heard<T>(client: &mut Client, found: impl Fn(&Event) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = tokio::time::timeout(left, client.next_event())
            .await
            .expect("the event never came")
            .unwrap();
        if let Some(found) = found(&event) {
            return found;
        }
    }
}

/// The Store at `path` in an event, once it changes as `done` says.
fn store_at(
    event: &Event,
    path: &Path,
    done: impl Fn(&StoreStatus) -> bool,
) -> Option<StoreStatus> {
    match event {
        Event::StoreChanged { store }
            if store.kind == (StoreEntry::LocalDisk { path: path.into() }) && done(store) =>
        {
            Some(store.clone())
        }
        _ => None,
    }
}

#[tokio::test]
async fn a_subscriber_hears_the_rules_alert_raised_changed_and_cleared() {
    let (_root, home, _, _) = dirs();
    let agent = start(&home, &[]).await;
    let mut events = agent.subscribed().await;
    let mut calls = agent.client().await;
    calls.init().await.unwrap();
    calls.confirm_phrase().await.unwrap();

    // The default Rule asks for 2 Copies on 2 kinds of media, 1 offsite:
    // the Vault alone cannot meet it, so there is an Alert, said as data.
    let raised = heard(&mut events, |e| match e {
        Event::AlertRaised { alert } => Some(alert.clone()),
        _ => None,
    })
    .await;
    assert_eq!(raised.kind, AlertKind::RuleUnmeetable);
    assert!(!raised.id.is_empty());
    assert_eq!(raised.store, None);
    let unmeetable = raised.data.unmeetable.clone().unwrap();
    assert_eq!(unmeetable.stores, 1);
    assert!(!raised.why.contains("fri "), "{raised:?}");
    // `status` lists the same Alert.
    let status = calls.status().await.unwrap();
    assert_eq!(status.alerts, vec![raised.clone()]);
    assert!(!status.events_run.is_empty());

    // Another Rule it cannot meet: the same Alert, its data changed.
    let three = Rule {
        min_copies: 3,
        media: 1,
        offsite: 0,
    };
    calls.set_rule(three).await.unwrap();
    let changed = heard(&mut events, |e| match e {
        Event::AlertRaised { alert } if alert.data.rule == Some(three) => Some(alert.clone()),
        _ => None,
    })
    .await;
    assert_eq!(changed.id, raised.id);
    assert_eq!(
        changed.data.unmeetable.unwrap().needs,
        vec![Need::Stores(2)]
    );

    // A Rule the Vault meets: the Alert is cleared, by its id. The
    // subscribed connection still answers calls meanwhile.
    events
        .set_rule(Rule {
            min_copies: 1,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    let cleared = heard(&mut events, |e| match e {
        Event::AlertCleared { id } => Some(id.clone()),
        _ => None,
    })
    .await;
    assert_eq!(cleared, raised.id);
    assert!(events.status().await.unwrap().alerts.is_empty());
}

#[tokio::test]
async fn a_subscriber_hears_the_rule_and_what_to_add_for_it_whole() {
    let (_root, home, _, disk) = dirs();
    let agent = start(&home, &[]).await;
    let mut calls = agent.client().await;
    calls.init().await.unwrap();
    calls.confirm_phrase().await.unwrap();
    let mut events = agent.subscribed().await;
    let rule_told = |e: &Event| match e {
        Event::RuleChanged {
            rule,
            unmeetable,
            rule_catching_up,
        } => Some((*rule, unmeetable.clone(), *rule_catching_up)),
        _ => None,
    };

    // A Rule set is told whole, with what the Stores lack and the steps
    // that add it, as `status` says them: nothing for a client to work out.
    let three = Rule {
        min_copies: 3,
        media: 1,
        offsite: 0,
    };
    calls.set_rule(three).await.unwrap();
    let (rule, unmeetable, catching_up) = heard(&mut events, |e| {
        rule_told(e).filter(|(rule, _, _)| *rule == Some(three))
    })
    .await;
    let status = calls.status().await.unwrap();
    assert_eq!((rule, &unmeetable), (status.rule, &status.unmeetable));
    assert!(!catching_up && !status.rule_catching_up);
    let unmeetable = unmeetable.unwrap();
    assert_eq!(unmeetable.needs, vec![Need::Stores(2)]);
    assert_eq!(
        unmeetable.ways,
        vec![vec![Next::AddStore, Next::AddProtonStore, Next::Invite]]
    );
    assert_eq!(
        unmeetable.meetable,
        Some(Rule {
            min_copies: 1,
            media: 1,
            offsite: 0
        })
    );

    // A Store added changes what the Stores lack, the Rule unchanged.
    calls.add_store(&disk, true).await.unwrap();
    let (rule, unmeetable, _) = heard(&mut events, |e| {
        rule_told(e).filter(|(_, u, _)| u.as_ref().is_some_and(|u| u.stores == 2))
    })
    .await;
    assert_eq!(rule, Some(three));
    assert_eq!(unmeetable.unwrap().needs, vec![Need::Stores(1)]);
}

#[tokio::test]
async fn a_subscriber_hears_a_store_added_and_its_copies_put() {
    let (_root, home, watched, disk) = dirs();
    let agent = start(&home, &[]).await;
    let mut calls = agent.client().await;
    calls.init().await.unwrap();
    calls.confirm_phrase().await.unwrap();
    let mut events = agent.subscribed().await;

    calls.add_store(&disk, true).await.unwrap();
    heard(&mut events, |e| {
        matches!(e, Event::CatalogChanged).then_some(())
    })
    .await;
    let added = heard(&mut events, |e| store_at(e, &disk, |_| true)).await;
    // The Store's id is the one `status` gives it.
    let status = calls.status().await.unwrap();
    let listed = (status.stores.iter())
        .find(|s| s.kind == added.kind)
        .unwrap();
    assert_eq!(listed.id, added.id);
    assert!(!added.id.is_empty());

    // A File saved: its Copy is put in the Store, as progress.
    std::fs::write(watched.join("tax.pdf"), b"first").unwrap();
    calls.add(&watched).await.unwrap();
    let put = heard(&mut events, |e| {
        store_at(e, &disk, |s| {
            s.last_copy_ms.is_some() && s.copies_to_put == 0
        })
    })
    .await;
    assert_eq!(put.id, added.id);
}

#[tokio::test]
async fn a_store_failing_for_long_is_an_alert_naming_the_store() {
    let (root, home, _, disk) = dirs();
    let agent = start(&home, &[("FRIDRIVE_ALERT_MS", "0")]).await;
    let mut calls = agent.client().await;
    calls.init().await.unwrap();
    calls.confirm_phrase().await.unwrap();
    calls
        .set_rule(Rule {
            min_copies: 1,
            media: 1,
            offsite: 0,
        })
        .await
        .unwrap();
    calls.add_store(&disk, true).await.unwrap();
    let id = (calls.status().await.unwrap().stores.into_iter())
        .find(|s| matches!(&s.kind, StoreEntry::LocalDisk { .. }))
        .unwrap()
        .id;
    let mut events = agent.subscribed().await;

    std::fs::rename(&disk, root.path().join("away")).unwrap();
    let alert = heard(&mut events, |e| match e {
        Event::AlertRaised { alert } if alert.kind == AlertKind::StoreFailing => {
            Some(alert.clone())
        }
        _ => None,
    })
    .await;
    assert_eq!(alert.store.as_deref(), Some(id.as_str()));
    assert!(alert.id.contains(&id), "{alert:?}");

    // Plugged back in: cleared.
    std::fs::rename(root.path().join("away"), &disk).unwrap();
    let cleared = heard(&mut events, |e| match e {
        Event::AlertCleared { id } => Some(id.clone()),
        _ => None,
    })
    .await;
    assert_eq!(cleared, alert.id);
}

/// On the wire: the reply to `subscribe`, then JSON-RPC notifications with
/// no id, named `event`; a connection that never subscribed gets none.
#[tokio::test]
async fn events_are_json_rpc_notifications_only_after_subscribe() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (_root, home, _, _) = dirs();
    let agent = start(&home, &[]).await;
    agent.client().await.init().await.unwrap();

    let connect = || async {
        let stream = tokio::net::UnixStream::connect(&agent.socket)
            .await
            .unwrap();
        let (read, write) = stream.into_split();
        (BufReader::new(read).lines(), write)
    };
    let (mut quiet, mut quiet_w) = connect().await;
    let (mut loud, mut loud_w) = connect().await;
    loud_w
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"subscribe\"}\n")
        .await
        .unwrap();
    let reply: serde_json::Value =
        serde_json::from_str(&loud.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(reply["id"], 1);
    assert!(reply.get("error").is_none(), "{reply}");

    let rule =
        b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"set_rule\",\"params\":{\"min_copies\":1}}\n";
    quiet_w.write_all(rule).await.unwrap();
    let reply: serde_json::Value =
        serde_json::from_str(&quiet.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(reply["id"], 2);

    let event: serde_json::Value = tokio::time::timeout(Duration::from_secs(30), loud.next_line())
        .await
        .unwrap()
        .unwrap()
        .map(|l| serde_json::from_str(&l).unwrap())
        .unwrap();
    assert_eq!(event["jsonrpc"], "2.0");
    assert_eq!(event["method"], "event");
    assert!(event.get("id").is_none(), "{event}");
    assert!(event["params"]["event"].is_string(), "{event}");

    // The connection that did not subscribe hears nothing more.
    quiet_w
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"hello\"}\n")
        .await
        .unwrap();
    let next: serde_json::Value =
        serde_json::from_str(&quiet.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(next["id"], 3, "{next}");
}

/// A watched folder that goes missing, and one that is back, change no
/// Alert, Store or Catalog: `health_changed` says so, whole, as `status`
/// does (ADR 0026, point 18).
#[tokio::test]
async fn a_subscriber_hears_a_watched_folder_go_missing_and_come_back() {
    let (_root, home, watched, _) = dirs();
    let agent = start(&home, &[]).await;
    let mut calls = agent.client().await;
    calls.init().await.unwrap();
    calls.add(&watched).await.unwrap();
    let mut events = agent.subscribed().await;
    let status = events.status().await.unwrap();
    assert_eq!(status.health, Health::Ok);

    let away = watched.with_file_name("away");
    std::fs::rename(&watched, &away).unwrap();
    let told = heard(&mut events, |e| match e {
        Event::HealthChanged {
            health: Health::Incomplete,
            why_incomplete,
            problems_total: 1,
            stopped: None,
            why_stopped: None,
        } => Some(why_incomplete.clone()),
        _ => None,
    })
    .await;
    assert_eq!(told[0].kind, ProblemKind::FolderMissing);
    assert_eq!(told[0].path.as_deref(), Some(watched.as_path()));
    assert_eq!(calls.status().await.unwrap().why_incomplete, told);

    // Told once: not again at each look while nothing about it changes. The
    // Rule changed twice makes two looks, each telling the Rule before the
    // health.
    for copies in [1, 2] {
        let rule = Rule {
            min_copies: copies,
            media: 1,
            offsite: 0,
        };
        calls.set_rule(rule).await.unwrap();
        let again = heard(&mut events, |e| match e {
            Event::HealthChanged { .. } => Some(true),
            Event::RuleChanged { rule: Some(r), .. } if *r == rule => Some(false),
            _ => None,
        })
        .await;
        assert!(!again, "told again, though nothing changed");
    }

    std::fs::rename(&away, &watched).unwrap();
    calls.add(&watched).await.unwrap();
    heard(&mut events, |e| match e {
        Event::HealthChanged {
            health: Health::Ok,
            why_incomplete,
            ..
        } => {
            assert!(why_incomplete.is_empty());
            Some(())
        }
        _ => None,
    })
    .await;
}
