//! Lists read a page at a time (ADR 0026, point 15), through a real Agent
//! and its socket: `files`, searched or not, `versions` and `short_files`;
//! and `stores` and `alerts`, read apart from `status`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{
    AlertKind, Client, ClientError, FileList, ListFiles, PAGE_DEFAULT, Reason, Rule, SHORT_LISTED,
    ShortFiles, ShortFilesPage, VersionsOf, socket_path,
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

impl RunningAgent {
    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

/// An Agent with a Library, watching `folder`.
async fn watching(home: &Path, folder: &Path) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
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
    let mut client = agent.client().await;
    client.init().await.unwrap();
    client.add(folder).await.unwrap();
    agent
}

/// A folder to watch and a home for the Agent, side by side, resolved.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let folder = real.join("watched");
    std::fs::create_dir(&folder).unwrap();
    (root, real.join("home"), folder)
}

fn paths(list: &FileList) -> Vec<PathBuf> {
    list.files.iter().map(|f| f.path.clone()).collect()
}

/// Waits until the Library lists `n` Files.
async fn wait_for_files(agent: &RunningAgent, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while agent.client().await.files().await.unwrap().files.len() != n {
        assert!(Instant::now() < deadline, "never got to {n} Files");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn more_files_than_a_page_are_read_page_by_page_each_once() {
    let (_root, home, folder) = dirs();
    let many = PAGE_DEFAULT as usize + 50;
    for i in 0..many {
        std::fs::write(folder.join(format!("file {i:04}.txt")), format!("{i}")).unwrap();
    }
    let agent = watching(&home, &folder).await;
    let mut client = agent.client().await;

    // A client from before paging asks with nothing and gets everything.
    let whole = client.files_page(ListFiles::default()).await.unwrap();
    assert_eq!(whole.files.len(), many);
    assert_eq!(whole.next, None);

    // A page with no limit holds the default.
    let first = (client.files_page(ListFiles {
        query: Some(String::new()),
        ..ListFiles::default()
    }))
    .await
    .unwrap();
    assert_eq!(first.files.len(), PAGE_DEFAULT as usize);
    assert!(first.next.is_some());

    // Pages of 100; Files added meanwhile on either side of the place
    // reached shift none of those there all along.
    let mut asked = ListFiles {
        limit: Some(100),
        ..ListFiles::default()
    };
    let mut paged = Vec::new();
    loop {
        let page = client.files_page(asked.clone()).await.unwrap();
        assert!(page.files.len() <= 100);
        paged.extend(paths(&page));
        if paged.len() == 100 {
            std::fs::write(folder.join("a first.txt"), "before").unwrap();
            std::fs::write(folder.join("zz last.txt"), "after").unwrap();
            wait_for_files(&agent, many + 2).await;
        }
        match page.next {
            Some(next) => asked.after = Some(next),
            None => break,
        }
    }
    let mut expected = paths(&whole);
    expected.push(folder.join("zz last.txt"));
    assert_eq!(paged, expected, "each once, in order, the later one too");

    // The whole list, read by the client page by page, is the same as the
    // one reply.
    let all = client.files().await.unwrap();
    assert_eq!(all.files.len(), many + 2);
    assert_eq!(all.next, None);
}

#[tokio::test]
async fn a_query_keeps_the_files_whose_path_holds_it_whatever_its_case() {
    let (_root, home, folder) = dirs();
    for name in ["Notes.txt", "old notes.md", "photo.jpg"] {
        std::fs::write(folder.join(name), name).unwrap();
    }
    let agent = watching(&home, &folder).await;
    let mut client = agent.client().await;
    let found = client.search(Some("NOTES")).await.unwrap();
    assert_eq!(
        paths(&found),
        vec![folder.join("Notes.txt"), folder.join("old notes.md")]
    );
    // Paged, a query and a cursor go together.
    let first = (client.files_page(ListFiles {
        limit: Some(1),
        query: Some("notes".into()),
        ..ListFiles::default()
    }))
    .await
    .unwrap();
    assert_eq!(paths(&first), vec![folder.join("Notes.txt")]);
    let second = (client.files_page(ListFiles {
        after: first.next,
        limit: Some(1),
        query: Some("notes".into()),
        ..ListFiles::default()
    }))
    .await
    .unwrap();
    assert_eq!(paths(&second), vec![folder.join("old notes.md")]);
    assert_eq!(second.next, None);
    assert!(
        client
            .search(Some("nothing"))
            .await
            .unwrap()
            .files
            .is_empty()
    );
}

/// What a client that shows a long list reads: the newest first, page by
/// page, and again those it shows (point 25).
#[tokio::test]
async fn the_newest_are_read_first_and_those_shown_again_by_their_ids() {
    let (_root, home, folder) = dirs();
    for i in 0..5 {
        std::fs::write(folder.join(format!("{i}.txt")), "first").unwrap();
    }
    let agent = watching(&home, &folder).await;
    let mut client = agent.client().await;
    let newest = |after: Option<String>| ListFiles {
        after,
        limit: Some(2),
        newest: true,
        ..ListFiles::default()
    };
    // Saved again one after the other, each once the one before is recorded.
    let shown = async |client: &mut Client, first: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let page = client.files_page(newest(None)).await.unwrap();
            if page.files[0].path == folder.join(first) {
                return page;
            }
            assert!(Instant::now() < deadline, "{first} never came first");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    for i in [3, 1, 4, 0, 2] {
        std::fs::write(folder.join(format!("{i}.txt")), "saved again").unwrap();
        shown(&mut client, &format!("{i}.txt")).await;
    }
    let first = client.files_page(newest(None)).await.unwrap();
    assert_eq!(paths(&first), [folder.join("2.txt"), folder.join("0.txt")]);

    // One still to come changes: the next page goes on without it, and the
    // front has it.
    std::fs::write(folder.join("1.txt"), "and once more").unwrap();
    shown(&mut client, "1.txt").await;
    let second = client.files_page(newest(first.next)).await.unwrap();
    assert_eq!(paths(&second), [folder.join("4.txt"), folder.join("3.txt")]);
    assert_eq!(second.next, None);

    // One of those shown is deleted: it says so, by its id.
    let gone = &first.files[1];
    std::fs::remove_file(&gone.path).unwrap();
    let ids = vec![
        second.files[0].id.clone(),
        "00000000-0000-4000-8000-000000000000".into(),
        gone.id.clone(),
    ];
    let named = |after: Option<String>, limit| ListFiles {
        after,
        limit,
        ids: ids.clone(),
        ..ListFiles::default()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let again = loop {
        let again = client.files_page(named(None, None)).await.unwrap();
        if again.files[1].trashed_ms.is_some() {
            break again;
        }
        assert!(Instant::now() < deadline, "it never went to the Trash");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(again.files[0], second.files[0]);
    assert_eq!((&again.files[1].id, again.files.len()), (&gone.id, 2));
    let one = client.files_page(named(None, Some(1))).await.unwrap();
    assert_eq!(one.files, again.files[..1]);
    let other = client.files_page(named(one.next, Some(1))).await.unwrap();
    assert_eq!(other.files, again.files[1..]);
    // Named twice, each is given once, and the pages end.
    let twice = |after| ListFiles {
        after,
        limit: Some(1),
        ids: [&ids[..1], &ids[..1], &ids[2..], &ids[..1]].concat(),
        ..ListFiles::default()
    };
    let one = client.files_page(twice(None)).await.unwrap();
    let last = client.files_page(twice(one.next)).await.unwrap();
    assert_eq!([one.files, last.files].concat(), again.files);
    assert_eq!(last.next, None);
    // In the Trash it is the newest.
    let trash = ListFiles {
        trashed: true,
        ..newest(None)
    };
    assert_eq!(client.files_page(trash).await.unwrap().files, other.files);
    let status = client.status().await.unwrap();
    assert_eq!((status.files, status.trashed), (5, 1));

    for (bad, why) in [
        (newest(Some("x.2f.y".into())), Reason::BadCursor),
        (
            ListFiles {
                newest: true,
                ..named(None, None)
            },
            Reason::BadParams,
        ),
        (
            ListFiles {
                ids: vec!["one".into()],
                ..ListFiles::default()
            },
            Reason::BadParams,
        ),
    ] {
        match client.files_page(bad).await {
            Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), why),
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_bad_cursor_or_an_empty_page_is_refused_with_its_reason() {
    let (_root, home, folder) = dirs();
    std::fs::write(folder.join("a.txt"), "a").unwrap();
    let agent = watching(&home, &folder).await;
    let mut client = agent.client().await;
    let refused = |result: Result<FileList, ClientError>| match result {
        Err(ClientError::Rpc(e)) => e.reason(),
        other => panic!("{other:?}"),
    };
    let bad = ListFiles {
        after: Some("not hex".into()),
        ..ListFiles::default()
    };
    assert_eq!(refused(client.files_page(bad).await), Reason::BadCursor);
    let empty = ListFiles {
        limit: Some(0),
        ..ListFiles::default()
    };
    assert_eq!(refused(client.files_page(empty).await), Reason::BadParams);
}

#[tokio::test]
async fn a_long_list_asked_whole_is_refused_and_read_by_pages_instead() {
    let (_root, home, folder) = dirs();
    // Long paths, so some thousand Files pass what one line holds, each
    // path still within what macOS takes (1024 bytes, `PATH_MAX`).
    let mut deep = folder.clone();
    for i in 0..3 {
        deep = deep.join(format!("{i:02}{}", "d".repeat(238)));
    }
    std::fs::create_dir_all(&deep).unwrap();
    let many = 1200;
    for i in 0..many {
        let file = deep.join(format!("{i:04}{}", "f".repeat(96)));
        assert!(file.as_os_str().len() < 1000, "{}", file.display());
        std::fs::write(file, "x").unwrap();
    }
    let agent = watching(&home, &folder).await;
    let mut client = agent.client().await;
    match client.files_page(ListFiles::default()).await {
        Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::NeedsPaging),
        other => panic!("{other:?}"),
    }
    // Pages end before they grow past what a line holds, whatever the limit.
    let first = (client.files_page(ListFiles {
        limit: Some(1000),
        ..ListFiles::default()
    }))
    .await
    .unwrap();
    assert!(first.files.len() < many && first.next.is_some());
    assert_eq!(client.files().await.unwrap().files.len(), many);
}

#[tokio::test]
async fn a_history_is_read_a_page_at_a_time() {
    let (_root, home, folder) = dirs();
    let file = folder.join("notes.txt");
    std::fs::write(&file, "0").unwrap();
    let agent = watching(&home, &folder).await;
    for i in 1..5 {
        std::fs::write(&file, "edit ".repeat(i)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while agent
            .client()
            .await
            .versions(&file)
            .await
            .unwrap()
            .versions
            .len()
            != i + 1
        {
            assert!(Instant::now() < deadline, "edit {i} never recorded");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let mut client = agent.client().await;
    let whole = client.versions(&file).await.unwrap();
    assert_eq!(whole.versions.len(), 5);

    let mut asked = VersionsOf {
        file: file.clone(),
        limit: Some(2),
        ..VersionsOf::default()
    };
    let mut sizes = Vec::new();
    loop {
        let page = client.versions_page(asked.clone()).await.unwrap();
        assert!(page.versions.len() <= 2);
        assert_eq!(page.path, file);
        sizes.extend(page.versions.iter().map(|v| v.size));
        match page.next {
            Some(next) => asked.after = Some(next),
            None => break,
        }
    }
    let all: Vec<u64> = whole.versions.iter().map(|v| v.size).collect();
    assert_eq!(sizes, all);

    asked.after = Some("no such version".into());
    match client.versions_page(asked).await {
        Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::BadCursor),
        other => panic!("{other:?}"),
    }
}

/// Waits until `status` counts `n` Files short of the Rule.
async fn wait_for_short(agent: &RunningAgent, n: u64) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while agent.client().await.status().await.unwrap().files_short != n {
        assert!(Instant::now() < deadline, "never got to {n} Files short");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A Rule of two Copies, which a Library with only its Vault cannot meet.
fn two_copies() -> Rule {
    Rule {
        min_copies: 2,
        media: 1,
        offsite: 0,
    }
}

/// `short_files` lists every File short of the Rule, page by page, the
/// first page being the Files `status` lists (ADR 0026, point 16).
#[tokio::test]
async fn every_short_file_is_read_page_by_page_each_once() {
    let (_root, home, folder) = dirs();
    for i in 0..12 {
        std::fs::write(folder.join(format!("file {i:02}.txt")), format!("{i}")).unwrap();
    }
    let agent = watching(&home, &folder).await;
    wait_for_files(&agent, 12).await;
    // Only the Vault holds Copies, so every File is short.
    let mut client = agent.client().await;
    client.set_rule(two_copies()).await.unwrap();
    wait_for_short(&agent, 12).await;
    let status = client.status().await.unwrap();
    assert_eq!(status.short.len(), SHORT_LISTED);

    let mut asked = ShortFilesPage {
        after: None,
        limit: Some(5),
    };
    let (mut pages, mut ids) = (Vec::new(), Vec::new());
    loop {
        let page = client.short_files_page(asked.clone()).await.unwrap();
        assert_eq!(page.events_run, status.events_run);
        assert!(page.events_seq >= status.events_seq);
        pages.push(page.files.len());
        ids.extend(page.files.iter().map(|f| f.id.clone()));
        // A File saved meanwhile goes past the place reached, and is given.
        if ids.len() == 5 {
            std::fs::write(folder.join("a new one.txt"), "new").unwrap();
            wait_for_short(&agent, 13).await;
        }
        match page.next {
            Some(next) => asked.after = Some(next),
            None => break,
        }
    }
    assert_eq!(pages, [5, 5, 3]);
    let listed: Vec<String> = status.short.iter().map(|f| f.id.clone()).collect();
    assert_eq!(
        ids[..SHORT_LISTED],
        listed[..],
        "status lists the first page"
    );
    let mut each_once = ids.clone();
    each_once.sort();
    each_once.dedup();
    assert_eq!(each_once.len(), 13, "{ids:?}");

    // Read whole by the client, page by page.
    let all = client.short_files().await.unwrap();
    let all_ids: Vec<String> = all.files.iter().map(|f| f.id.clone()).collect();
    assert_eq!((all_ids, all.next), (ids, None));

    // A cursor this list did not give, or an empty page, is refused.
    let refused = |result: Result<ShortFiles, ClientError>| match result {
        Err(ClientError::Rpc(e)) => e.reason(),
        other => panic!("{other:?}"),
    };
    let bad = ShortFilesPage {
        after: Some("not a version".into()),
        limit: None,
    };
    let bad = client.short_files_page(bad).await;
    assert_eq!(refused(bad), Reason::BadCursor);
    let empty = ShortFilesPage {
        after: None,
        limit: Some(0),
    };
    let empty = client.short_files_page(empty).await;
    assert_eq!(refused(empty), Reason::BadParams);
}

/// `stores` and `alerts` list what `status` does, for a client's screens
/// of their own, with which events they already show (point 16).
#[tokio::test]
async fn stores_and_alerts_are_read_on_their_own_as_status_lists_them() {
    let (_root, home, folder) = dirs();
    let agent = watching(&home, &folder).await;
    let mut client = agent.client().await;
    client.set_rule(two_copies()).await.unwrap();
    let mut status = client.status().await.unwrap();
    let mut stores = client.stores().await.unwrap();
    let alerts = client.alerts().await.unwrap();
    // The room on the disk moves by itself: it is there, and set aside.
    for store in stores.stores.iter_mut().chain(&mut status.stores) {
        assert!(store.space.take().is_some());
    }
    assert_eq!(stores.stores, status.stores);
    assert_eq!(stores.stores.len(), 1);
    assert_eq!(alerts.alerts, status.alerts);
    assert_eq!(alerts.alerts[0].kind, AlertKind::RuleUnmeetable);
    for (run, seq) in [
        (&stores.events_run, stores.events_seq),
        (&alerts.events_run, alerts.events_seq),
    ] {
        assert_eq!(run, &status.events_run);
        assert!(seq >= status.events_seq);
    }
}

/// What was kept, day by day, as a client's own days have it (point 24).
#[tokio::test]
async fn activity_says_what_was_kept_on_each_day_asked_about() {
    let (_root, home, folder) = dirs();
    for name in ["a.txt", "b.txt"] {
        std::fs::write(folder.join(name), name).unwrap();
    }
    let agent = watching(&home, &folder).await;
    let mut client = agent.client().await;
    let now = client.files().await.unwrap().files[0].changed_ms.unwrap();
    const HOUR: u64 = 3_600_000;
    let activity = client.activity(vec![now - HOUR, now - 1000]).await.unwrap();
    assert_eq!((activity.all.versions, activity.all.added), (2, 2));
    let [before, today] = &activity.days[..] else {
        panic!("{activity:#?}");
    };
    assert_eq!((before.from_ms, before.versions), (now - HOUR, 0));
    assert_eq!((today.files, today.added, today.trashed), (2, 2, 0));
    assert_eq!(today.path.as_deref(), Some(folder.as_path()));
    assert!(today.device.is_some());

    for days in [vec![], vec![now, now - 1], vec![now; 32]] {
        match client.activity(days).await {
            Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::BadParams),
            other => panic!("{other:?}"),
        }
    }
}
