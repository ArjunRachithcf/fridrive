//! Two Devices with a file at the same path (ADR 0011), through real Agents
//! on this machine: the Devices share one watched folder, used by one at a
//! time, so the same path holds what each found there.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fridrive_protocol::{
    AnswerQuestion, Client, ClientError, FileEntry, ListFiles, Next, Reason, Restore, Restored,
    ReviewPage, RpcError, Rule, SamePathAnswer, Status, socket_path,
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

    async fn status(&self) -> Status {
        self.client().await.status().await.unwrap()
    }

    async fn files(&self) -> Vec<FileEntry> {
        self.client().await.files().await.unwrap().files
    }

    /// This Device's key.
    async fn key(&self) -> String {
        let devices = self.client().await.devices().await.unwrap().devices;
        devices.into_iter().find(|d| d.this).unwrap().device
    }
}

async fn start(home: &Path) -> RunningAgent {
    let agent = RunningAgent {
        child: Command::new(env!("CARGO_BIN_EXE_fridrive-agent"))
            .env("FRIDRIVE_HOME", home)
            .env("FRIDRIVE_LINKS", "direct")
            .env("FRIDRIVE_TEST_ANSWER_WAIT_FILE", home.join("hold-answer"))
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

/// Waits until `done`, for a minute at most: an Agent gives up a Link that
/// stands still after 30 seconds, then syncs again.
async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Homes for `n` Devices and the one folder they watch, resolved.
struct Dirs {
    _root: tempfile::TempDir,
    homes: Vec<PathBuf>,
    watched: PathBuf,
}

fn dirs(n: usize) -> Dirs {
    let root = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(root.path()).unwrap();
    let homes: Vec<PathBuf> = (0..n).map(|i| real.join(format!("h{i}"))).collect();
    let watched = real.join("watched");
    for dir in homes.iter().chain([&watched]) {
        std::fs::create_dir(dir).unwrap();
    }
    Dirs {
        _root: root,
        homes,
        watched,
    }
}

/// A first Device that made the Library and recorded `notes.txt` with
/// `contents`, then each other Device, joined through the one before it
/// (so the two reach each other) and holding that File.
///
/// The one before knows where the new one is only once a sync between
/// them went through. Holding the File does not show that, nor does
/// `join_finish`: the join's own sync may fail, as when it gives way to
/// the new Device's next one (`REPLACED`). Without address lookup, a
/// Device stopped before a sync went through and started again on another
/// port would reach the other no more, nor be reached.
async fn library(dirs: &Dirs, contents: &[u8]) -> Vec<RunningAgent> {
    let first = start(&dirs.homes[0]).await;
    let mut client = first.client().await;
    client.init().await.unwrap();
    client.confirm_phrase().await.unwrap();
    // One Copy: under the default Rule, the next Vault would keep the File
    // as a last resort (ADR 0022), and it would be a Placeholder nowhere.
    let one_copy = Rule {
        min_copies: 1,
        media: 1,
        offsite: 0,
    };
    client.set_rule(one_copy).await.unwrap();
    std::fs::write(dirs.watched.join("notes.txt"), contents).unwrap();
    client.add(&dirs.watched).await.unwrap();
    let mut agents = vec![first];
    for home in &dirs.homes[1..] {
        let agent = start(home).await;
        let mut joining = agent.client().await;
        let mut before = agents.last().unwrap().client().await;
        let ticket = before.invite().await.unwrap().ticket;
        let code = joining.join(&ticket).await.unwrap().code;
        before.approve(&code, None).await.unwrap();
        joining.join_finish().await.unwrap();
        wait_until("the new Device holds the File", async || {
            agent.files().await.len() == 1
        })
        .await;
        let key = agent.key().await;
        let previous = agents.last().unwrap();
        wait_until("the one before has synced with it", async || {
            let status = previous.status().await;
            status
                .syncs
                .iter()
                .any(|s| s.device == key && s.last_sync_ms.is_some())
        })
        .await;
        agents.push(agent);
    }
    agents
}

/// The sizes of the Versions of the File `fri versions <path>` lists.
async fn versions_of(agent: &RunningAgent, path: &Path) -> Vec<u64> {
    let versions = agent.client().await.versions(path).await.unwrap();
    versions.versions.iter().map(|v| v.size).collect()
}

/// What `fri get <path>` writes on `agent`.
async fn got(agent: &RunningAgent, path: &Path) -> Vec<u8> {
    let out = tempfile::tempdir().unwrap();
    let to = out.path().join("got");
    agent.client().await.get(path, &to).await.unwrap();
    std::fs::read(to).unwrap()
}

/// `fri restore <path>` to now, which brings back the newest Version.
async fn restore(agent: &RunningAgent, path: &Path) -> Result<Restored, ClientError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    agent.client().await.restore(path, now).await
}

fn notes(dirs: &Dirs) -> PathBuf {
    dirs.watched.join("notes.txt")
}

#[tokio::test]
async fn a_file_like_the_one_another_device_has_there_joins_it() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"the very same words").await;
    let b = agents.pop().unwrap();
    // A stops, and B finds the same file at the same path.
    drop(agents);
    b.client().await.add(&dirs.watched).await.unwrap();

    let status = b.status().await;
    assert_eq!((status.files, status.versions, status.questions), (1, 1, 0));
    let on_b = b.files().await;
    assert_eq!(on_b.len(), 1);
    assert!(!on_b[0].placeholder, "B's Vault holds it now: {on_b:?}");

    // A, back, sees no new Version and still holds its File.
    let a = start(&dirs.homes[0]).await;
    let b_key = b.key().await;
    wait_until("A hears that B's Vault holds a Copy", async || {
        a.status()
            .await
            .stores
            .iter()
            .any(|s| s.device.as_deref() == Some(&b_key) && s.last_copy_ms.is_some())
    })
    .await;
    let status = a.status().await;
    assert_eq!((status.files, status.versions, status.questions), (1, 1, 0));
    assert!(!a.files().await[0].placeholder);
}

#[tokio::test]
async fn a_different_file_at_that_path_is_kept_beside_it_and_asks() {
    let dirs = dirs(3);
    let mut agents = library(&dirs, b"A's notes").await;
    let (c, b) = (agents.pop().unwrap(), agents.pop().unwrap());
    // B and C reach each other without A.
    let b_key = b.key().await;
    wait_until("C has synced with B", async || {
        let status = c.status().await;
        status
            .syncs
            .iter()
            .any(|s| s.device == b_key && s.last_sync_ms.is_some())
    })
    .await;
    drop(agents);
    std::fs::write(notes(&dirs), b"B's own notes, longer").unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();

    let status = b.status().await;
    assert_eq!((status.files, status.versions, status.questions), (2, 2, 1));
    let mut sizes: Vec<(PathBuf, u64)> = (b.files().await.into_iter())
        .map(|f| (f.path, f.size))
        .collect();
    sizes.sort();
    assert_eq!(sizes, vec![(notes(&dirs), 9), (notes(&dirs), 21)]);
    // While it waits, B's path commands reach the file on its disk.
    assert_eq!(versions_of(&b, &notes(&dirs)).await, vec![21]);
    assert_eq!(got(&b, &notes(&dirs)).await, b"B's own notes, longer");
    assert!(restore(&b, &notes(&dirs)).await.unwrap().already_newest);

    // C hears of it and answers: two Files.
    wait_until("C sees the question", async || {
        c.status().await.questions == 1
    })
    .await;
    let review = c.client().await.review().await.unwrap();
    let [question] = &review.questions[..] else {
        panic!("{review:?}");
    };
    assert_eq!(question.path, notes(&dirs));
    assert_eq!(question.device, b_key);
    assert_eq!((question.found.size, question.there_first.size), (21, 9));
    let id = &question.id[..8];
    let answered = c
        .client()
        .await
        .answer(id, SamePathAnswer::DifferentFiles)
        .await
        .unwrap();
    let renamed = dirs.watched.join(format!("notes ({}).txt", &b_key[..8]));
    assert_eq!(answered.path, renamed);
    // Two Files: each keeps its id, the one found second the question's.
    assert_eq!(answered.file, question.id);

    wait_until("B has the answer", async || b.status().await.questions == 0).await;
    let mut paths: Vec<PathBuf> = (b.files().await.into_iter()).map(|f| f.path).collect();
    paths.sort();
    assert_eq!(paths, vec![renamed.clone(), notes(&dirs)]);
    // Now each is found at its own path in the Library, on every Device.
    for agent in [&b, &c] {
        assert_eq!(versions_of(agent, &notes(&dirs)).await, vec![9]);
        assert_eq!(versions_of(agent, &renamed).await, vec![21]);
    }
    // A client is told where each really is on B's disk: the file there is
    // the one renamed, not the one listed at that path.
    let mut client = b.client().await;
    let listed = client.versions(&notes(&dirs)).await.unwrap();
    assert_eq!(listed.on_disk, None);
    let own = client.versions_by_id(&question.id).await.unwrap();
    assert_eq!(
        (own.path, own.on_disk),
        (renamed.clone(), Some(notes(&dirs)))
    );
    assert_eq!(got(&b, &renamed).await, b"B's own notes, longer");
    // B's file at that path is no longer the File listed there, whose
    // history `fri versions` shows: restoring it is refused, never done
    // from another history than the one shown.
    match restore(&b, &notes(&dirs)).await {
        Err(ClientError::Rpc(RpcError { code, message, .. })) => {
            assert_eq!(code, RpcError::NOT_FOUND);
            assert!(message.contains("rename it"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    // Answered once is answered.
    let again = c.client().await.answer(id, SamePathAnswer::SameFile).await;
    match again {
        Err(ClientError::Rpc(RpcError { code, .. })) => assert_eq!(code, RpcError::NOT_FOUND),
        other => panic!("{other:?}"),
    }

    // B goes on saving its file; it is B's File that changes, not A's.
    std::fs::write(notes(&dirs), b"B's notes, edited").unwrap();
    wait_until("B records the edit", async || {
        b.status().await.versions == 3
    })
    .await;
    let files = b.files().await;
    let size_of = |path: &Path| files.iter().find(|f| f.path == path).unwrap().size;
    assert_eq!(size_of(&renamed), 17);
    assert_eq!(size_of(&notes(&dirs)), 9);

    // Renamed on B's disk as the Library names it, it is restored there.
    std::fs::rename(notes(&dirs), &renamed).unwrap();
    wait_until("B restores it under its new name", async || {
        restore(&b, &renamed).await.is_ok()
    })
    .await;
    assert_eq!(b.status().await.versions, 3);
}

#[tokio::test]
async fn same_file_makes_one_file_with_the_newer_one_newest() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"A's notes").await;
    let b = agents.pop().unwrap();
    drop(agents);
    std::fs::write(notes(&dirs), b"B's own notes, newer").unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    let review = b.client().await.review().await.unwrap();
    let id = review.questions[0].id.clone();
    // The question names both Files by the ids `files` lists them by.
    let there_first = review.questions[0].there_first_file.clone();
    let mut listed: Vec<String> = (b.files().await.into_iter()).map(|f| f.id).collect();
    listed.sort();
    let mut asked = vec![id.clone(), there_first.clone()];
    asked.sort();
    assert_eq!(listed, asked);
    let found_version = b.client().await.versions_by_id(&id).await.unwrap().versions[0]
        .id
        .clone();

    let answered = b
        .client()
        .await
        .answer(&id, SamePathAnswer::SameFile)
        .await
        .unwrap();
    assert_eq!(answered.path, notes(&dirs));
    // One File: the one there first, which the other joined, by either id,
    // with each Version's id kept.
    assert_eq!(answered.file, there_first);
    assert_eq!(b.files().await[0].id, there_first);
    let joined = b.client().await.versions_by_id(&id).await.unwrap();
    assert_eq!(joined.id, there_first);
    assert_eq!(
        joined,
        b.client().await.versions_by_id(&there_first).await.unwrap()
    );
    assert_eq!(joined.versions[1].id, found_version);
    let restored = (b.client().await)
        .restore_version(&notes(&dirs), &found_version)
        .await
        .unwrap();
    assert!(restored.already_newest && restored.version == found_version);
    let status = b.status().await;
    assert_eq!((status.files, status.versions, status.questions), (1, 2, 0));
    let on_b = b.files().await;
    assert_eq!(on_b.len(), 1);
    assert_eq!(on_b[0].size, 20);
    assert!(!on_b[0].placeholder);
    let history = b.client().await.versions(&notes(&dirs)).await.unwrap();
    let sizes: Vec<u64> = history.versions.iter().map(|v| v.size).collect();
    assert_eq!(sizes, vec![9, 20]);
    assert!(restore(&b, &notes(&dirs)).await.unwrap().already_newest);

    // B's next save is a Version of the one File.
    std::fs::write(notes(&dirs), b"B, later").unwrap();
    wait_until("B records the edit", async || {
        b.status().await.versions == 3
    })
    .await;
    assert_eq!(b.files().await[0].size, 8);
}

/// An answer is never taken back, so one given to what is no longer so is
/// refused, and the question waits.
#[tokio::test]
async fn an_answer_about_files_that_changed_since_is_refused() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"A's notes").await;
    let b = agents.pop().unwrap();
    drop(agents);
    std::fs::write(notes(&dirs), b"B's own notes").unwrap();
    let mut client = b.client().await;
    client.add(&dirs.watched).await.unwrap();
    let seen = client.review().await.unwrap().questions.remove(0);
    std::fs::write(notes(&dirs), b"B's own notes, edited").unwrap();
    wait_until("B records the edit", async || {
        b.status().await.versions == 3
    })
    .await;

    let now = client.review().await.unwrap().questions.remove(0);
    let own = client.versions_by_id(&now.id).await.unwrap();
    assert_eq!(now.found.version, own.versions[1].id);
    assert_eq!(now.on_top, now.found.version);
    let answer = |seen: &str| AnswerQuestion {
        id: now.id.clone(),
        answer: SamePathAnswer::DifferentFiles,
        seen: Some(seen.to_owned()),
    };
    // A file with the name it would get changes what an answer does too.
    let named = now.apart.clone().unwrap();
    std::fs::write(&named, b"in the way").unwrap();
    wait_until("B records the file in the way", async || {
        b.status().await.files == 3
    })
    .await;
    for stale in [&seen, &now] {
        match client.answer_as(answer(&stale.seen)).await {
            Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::ChangedSince),
            other => panic!("{other:?}"),
        }
        assert_eq!(b.status().await.questions, 1);
    }
    let now = client.review().await.unwrap().questions.remove(0);
    let answered = client.answer_as(answer(&now.seen)).await.unwrap();
    assert_eq!(Some(&answered.path), now.apart.as_ref());
    assert_ne!(answered.path, named);
    assert_eq!(b.status().await.questions, 0);
}

/// A sync can bring another Device's answer while this one's is on its way.
#[tokio::test]
async fn an_answer_a_sync_came_before_is_told_it_is_settled() {
    let dirs = dirs(3);
    let mut agents = library(&dirs, b"A's notes").await;
    let (c, b) = (agents.pop().unwrap(), agents.pop().unwrap());
    drop(agents);
    std::fs::write(notes(&dirs), b"B's own notes").unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    wait_until("C sees the question", async || {
        c.status().await.questions == 1
    })
    .await;
    let question = (c.client().await.review().await.unwrap().questions).remove(0);

    let hold = dirs.homes[2].join("hold-answer");
    std::fs::write(&hold, b"").unwrap();
    let mut client = c.client().await;
    let mine = AnswerQuestion {
        id: question.id.clone(),
        answer: SamePathAnswer::SameFile,
        seen: Some(question.seen.clone()),
    };
    let late = tokio::spawn(async move { client.answer_as(mine).await });
    let held = dirs.homes[2].join("hold-answer.waiting");
    wait_until("C holds its answer", async || held.exists()).await;
    let before = b.status().await.syncs;
    b.client()
        .await
        .answer(&question.id[..8], SamePathAnswer::DifferentFiles)
        .await
        .unwrap();
    let c_key = &before[1].device;
    wait_until("C has B's answer", async || {
        let now = b.status().await.syncs;
        let of = |syncs: &[fridrive_protocol::SyncStatus]| {
            syncs
                .iter()
                .find(|s| s.device == *c_key)
                .unwrap()
                .last_sync_ms
        };
        of(&now) > of(&before)
    })
    .await;
    std::fs::remove_file(&hold).unwrap();
    match late.await.unwrap() {
        Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::NoSuchQuestion),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn same_file_where_this_device_had_the_older_one_restores_nothing_it_lacks() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"A's notes").await;
    let b = agents.pop().unwrap();
    drop(agents);
    // B's own notes were last modified a day ago: A's are newer.
    let older = b"B's own, older notes";
    std::fs::write(notes(&dirs), older).unwrap();
    let day_ago = std::time::SystemTime::now() - Duration::from_secs(86_400);
    std::fs::File::options()
        .write(true)
        .open(notes(&dirs))
        .unwrap()
        .set_modified(day_ago)
        .unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    let id = b.client().await.review().await.unwrap().questions[0]
        .id
        .clone();
    b.client()
        .await
        .answer(&id, SamePathAnswer::SameFile)
        .await
        .unwrap();
    let on_b = b.files().await;
    assert_eq!(on_b[0].size, 9);
    assert!(on_b[0].placeholder, "A's newest is not on B yet: {on_b:?}");

    // Restoring the newest is not reported done while B's disk still
    // holds its older contents; it says what to do instead, and names the
    // Version by its id and time, so no client reads them from the words.
    let history = b.client().await.versions(&notes(&dirs)).await.unwrap();
    let newest = history.versions.last().unwrap();
    match restore(&b, &notes(&dirs)).await {
        Err(ClientError::Rpc(e)) => {
            assert_eq!(e.code, RpcError::NOT_FOUND);
            assert_eq!(e.reason(), Reason::NotOnDevice);
            assert!(!e.message.contains("fri "), "{}", e.message);
            assert_eq!(e.next_step(), Some(&Next::Get { file: notes(&dirs) }));
            let data = e.data.as_deref().unwrap();
            assert_eq!(data.version.as_deref(), Some(newest.id.as_str()));
            assert_eq!(data.recorded_ms, Some(newest.recorded_ms));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(std::fs::read(notes(&dirs)).unwrap(), older);

    // B's own notes were recorded after A's, yet the join set them aside:
    // just before B's next save, A's is still the Version by then, and B's
    // set-aside notes are not brought back.
    std::fs::write(notes(&dirs), b"B, later").unwrap();
    wait_until("B records the edit", async || {
        b.status().await.versions == 3
    })
    .await;
    let history = b.client().await.versions(&notes(&dirs)).await.unwrap();
    let (set_aside, a_s, later) = (&history.versions[0], newest, &history.versions[2]);
    assert!(set_aside.recorded_ms > a_s.recorded_ms);
    let refused = (b.client().await)
        .restore(&notes(&dirs), later.recorded_ms - 1)
        .await;
    let Err(ClientError::Rpc(e)) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(e.reason(), Reason::NotOnDevice);
    let data = e.data.as_deref().unwrap();
    assert_eq!(data.version.as_deref(), Some(a_s.id.as_str()));
    // Not the newest, it can be got here all the same.
    assert!(e.message.contains("get a copy of it"), "{}", e.message);
    assert_eq!(std::fs::read(notes(&dirs)).unwrap(), b"B, later");
}

/// What a restore replaced is what this Device's disk held, which is not
/// the newest Version where another Device's is.
#[tokio::test]
async fn a_restore_over_an_older_file_than_the_newest_version_is_undone_to_what_it_held() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"A's notes").await;
    let b = agents.pop().unwrap();
    drop(agents);
    // B's own, both last modified before A's.
    let save = |text: &str, hours: u64| {
        let file = std::fs::File::create(notes(&dirs)).unwrap();
        std::io::Write::write_all(&mut &file, text.as_bytes()).unwrap();
        let then = std::time::SystemTime::now() - Duration::from_secs(hours * 3600);
        file.set_modified(then).unwrap();
    };
    save("B's first", 48);
    let mut client = b.client().await;
    client.add(&dirs.watched).await.unwrap();
    save("B's second", 24);
    wait_until("B records the edit", async || {
        b.status().await.versions == 3
    })
    .await;
    let id = client.review().await.unwrap().questions[0].id.clone();
    client.answer(&id, SamePathAnswer::SameFile).await.unwrap();

    let history = client.versions(&notes(&dirs)).await.unwrap();
    let [first, second, a_s] = &history.versions[..] else {
        panic!("{history:?}");
    };
    assert_eq!((first.size, second.size, a_s.size), (9, 10, 9));
    assert_eq!(history.on_disk_version.as_ref(), Some(&second.id));
    let restored = client
        .restore_version(&notes(&dirs), &first.id)
        .await
        .unwrap();
    assert_eq!(restored.replaced.as_ref(), Some(&second.id));
    assert_eq!(std::fs::read(notes(&dirs)).unwrap(), b"B's first");

    let undo = Restore {
        file: notes(&dirs),
        id: Some(history.id),
        version: restored.replaced,
        newest: restored.newest,
        ..Restore::default()
    };
    client.restore_as(undo).await.unwrap();
    assert_eq!(std::fs::read(notes(&dirs)).unwrap(), b"B's second");
}

/// One Device saved every Version, but another one: this Device's disk holds
/// the older it joined as identical, not the newest.
#[tokio::test]
async fn a_restore_over_a_file_only_another_device_saved_names_what_this_disk_held() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"the very same words").await;
    let b = agents.pop().unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    drop(b);
    drop(agents);
    // Each Device has a disk of its own from here on, B's put aside as it is
    // while A edits the File on its own. That one is unplugged as B hears.
    let (as_disk, bs_disk) = (
        dirs.watched.with_file_name("a"),
        dirs.watched.with_file_name("b"),
    );
    std::fs::rename(&dirs.watched, &bs_disk).unwrap();
    std::fs::create_dir(&dirs.watched).unwrap();
    std::fs::write(notes(&dirs), b"A's later words").unwrap();
    let a = start(&dirs.homes[0]).await;
    wait_until("A records the edit", async || {
        a.status().await.versions == 2
    })
    .await;
    std::fs::rename(&dirs.watched, &as_disk).unwrap();
    let b = start(&dirs.homes[1]).await;
    wait_until("B hears of A's edit", async || {
        b.status().await.versions == 2
    })
    .await;
    drop(a);
    std::fs::rename(&bs_disk, &dirs.watched).unwrap();
    wait_until("B has its disk again", async || {
        let versions = b.client().await.versions(&notes(&dirs)).await.unwrap();
        versions.on_disk.is_some()
    })
    .await;

    let mut client = b.client().await;
    let history = client.versions(&notes(&dirs)).await.unwrap();
    let [held, a_s] = &history.versions[..] else {
        panic!("{history:?}");
    };
    assert_eq!(held.device, a_s.device, "A saved both");
    let restored = client
        .restore_version(&notes(&dirs), &held.id)
        .await
        .unwrap();
    assert!(!restored.already_newest);
    assert_eq!(restored.replaced, None, "it held these already");
}

#[tokio::test]
async fn two_files_at_one_path_are_each_listed_when_a_page_ends_between_them() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"A's notes").await;
    let b = agents.pop().unwrap();
    drop(agents);
    std::fs::write(notes(&dirs), b"B's own notes, longer").unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    let mut client = b.client().await;
    let whole = client.files_page(ListFiles::default()).await.unwrap();
    assert_eq!(whole.files.len(), 2);
    assert_eq!(
        whole.files[0].path, whole.files[1].path,
        "two Files at one path"
    );

    let mut asked = ListFiles {
        limit: Some(1),
        ..ListFiles::default()
    };
    let mut paged = Vec::new();
    loop {
        let page = client.files_page(asked.clone()).await.unwrap();
        paged.extend(page.files.into_iter().map(|f| f.id));
        match page.next {
            Some(next) => asked.after = Some(next),
            None => break,
        }
    }
    let all: Vec<String> = whole.files.into_iter().map(|f| f.id).collect();
    assert_eq!(paged, all, "both Files at the path, each once");
}

#[tokio::test]
async fn the_review_queue_is_read_a_page_at_a_time() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"A's notes").await;
    let names = ["a.txt", "b.txt", "c.txt", "notes.txt"];
    for name in &names[..3] {
        std::fs::write(dirs.watched.join(name), b"A's").unwrap();
    }
    let b = agents.pop().unwrap();
    wait_until("B holds A's Files", async || b.files().await.len() == 4).await;
    drop(agents);
    for name in names {
        std::fs::write(dirs.watched.join(name), b"B's own, longer").unwrap();
    }
    b.client().await.add(&dirs.watched).await.unwrap();
    let whole = b.client().await.review().await.unwrap();
    assert_eq!(whole.questions.len(), 4, "{whole:?}");
    assert_eq!(whole.next, None);

    let mut client = b.client().await;
    let mut asked = ReviewPage {
        after: None,
        limit: Some(3),
    };
    let first = client.review_page(asked.clone()).await.unwrap();
    assert_eq!(first.questions.len(), 3);
    // Answered meanwhile, the last question given still marks the place.
    let last = first.questions[2].id.clone();
    client
        .answer(&last, SamePathAnswer::DifferentFiles)
        .await
        .unwrap();
    asked.after = first.next.clone();
    let second = client.review_page(asked.clone()).await.unwrap();
    assert_eq!(second.next, None);
    let paged: Vec<_> = (first.questions.iter().chain(&second.questions))
        .map(|q| q.id.clone())
        .collect();
    let all: Vec<_> = whole.questions.iter().map(|q| q.id.clone()).collect();
    assert_eq!(paged, all, "each question once, in the queue's order");

    asked.after = Some("not a cursor".into());
    match client.review_page(asked).await {
        Err(ClientError::Rpc(e)) => assert_eq!(e.reason(), Reason::BadCursor),
        other => panic!("{other:?}"),
    }
}

/// Takes the note of `path` out of the `folders.sqlite` of a stopped Agent,
/// as a power cut may: its last commits are not synced, while the Catalog's
/// are (#226). Nothing an Agent does shows that loss, and no test can cut
/// the power, so this one touches the file; its home is a throwaway one.
fn lose_the_note_of(home: &Path, path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let index = rusqlite::Connection::open(home.join("folders.sqlite")).unwrap();
    let lost = index
        .execute(
            "DELETE FROM seen WHERE path = ?1",
            [path.as_os_str().as_bytes()],
        )
        .unwrap();
    assert_eq!(lost, 1, "there was a note of {}", path.display());
}

/// The one Device's Agent, stopped, with `notes.txt` recorded.
async fn stopped_with_notes(dirs: &Dirs) -> String {
    let agent = library(dirs, b"first").await.pop().unwrap();
    agent.files().await.remove(0).id
}

#[tokio::test]
async fn a_new_file_whose_note_was_lost_goes_on_as_that_file_when_edited() {
    let dirs = dirs(1);
    let id = stopped_with_notes(&dirs).await;
    lose_the_note_of(&dirs.homes[0], &notes(&dirs));
    std::fs::write(notes(&dirs), b"first, then edited").unwrap();

    let agent = start(&dirs.homes[0]).await;
    agent.client().await.add(&dirs.watched).await.unwrap();
    let status = agent.status().await;
    assert_eq!((status.files, status.versions, status.questions), (1, 2, 0));
    assert_eq!(agent.files().await[0].id, id);
    assert_eq!(versions_of(&agent, &notes(&dirs)).await, vec![5, 18]);
}

#[tokio::test]
async fn a_new_file_renamed_before_its_note_was_lost_goes_on_as_that_file() {
    let dirs = dirs(1);
    let agent = library(&dirs, b"first").await.pop().unwrap();
    let id = agent.files().await.remove(0).id;
    let renamed = dirs.watched.join("renamed.txt");
    std::fs::rename(notes(&dirs), &renamed).unwrap();
    wait_until("the rename is recorded", async || {
        agent.files().await[0].path == renamed
            && agent.client().await.add(&dirs.watched).await.is_ok()
    })
    .await;
    drop(agent);
    lose_the_note_of(&dirs.homes[0], &renamed);
    std::fs::write(&renamed, b"first, then edited").unwrap();

    let agent = start(&dirs.homes[0]).await;
    agent.client().await.add(&dirs.watched).await.unwrap();
    let status = agent.status().await;
    assert_eq!((status.files, status.versions, status.questions), (1, 2, 0));
    assert_eq!(agent.files().await[0].id, id);
}

#[tokio::test]
async fn a_file_moved_onto_one_whose_note_was_lost_keeps_its_identity() {
    let dirs = dirs(1);
    let other = dirs.watched.join("other.txt");
    std::fs::write(&other, b"another File").unwrap();
    let agent = library(&dirs, b"first").await.pop().unwrap();
    let files = agent.files().await;
    let id_at = |path: &Path| files.iter().find(|f| f.path == path).unwrap().id.clone();
    let (gone, moved) = (id_at(&notes(&dirs)), id_at(&other));
    drop(agent);
    // `notes.txt` was deleted while the Agent was off, and the other File
    // is there now.
    lose_the_note_of(&dirs.homes[0], &notes(&dirs));
    std::fs::rename(&other, notes(&dirs)).unwrap();

    let agent = start(&dirs.homes[0]).await;
    agent.client().await.add(&dirs.watched).await.unwrap();
    let files = agent.files().await;
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!((&files[0].id, &files[0].path), (&moved, &notes(&dirs)));
    assert_eq!(agent.status().await.questions, 0);
    // What was there keeps its Version.
    let kept = agent.client().await.versions_by_id(&gone).await.unwrap();
    assert_eq!(kept.versions.len(), 1);
}

#[tokio::test]
async fn a_file_whose_note_was_lost_still_asks_once_another_device_changed_it() {
    let dirs = dirs(2);
    let mut agents = library(&dirs, b"A's notes").await;
    let b = agents.pop().unwrap();
    drop(agents);
    // B has the same file, joins it and saves it.
    b.client().await.add(&dirs.watched).await.unwrap();
    std::fs::write(notes(&dirs), b"A's notes, changed by B").unwrap();
    wait_until("B records its save", async || {
        b.status().await.versions == 2
    })
    .await;
    // A hears of it with its folder away, so it looks at nothing yet.
    let away = dirs.watched.with_file_name("away");
    std::fs::rename(&dirs.watched, &away).unwrap();
    let a = start(&dirs.homes[0]).await;
    wait_until("A has B's Version", async || a.status().await.versions == 2).await;
    drop((a, b));

    // A saved its own meanwhile, and the note of its File is lost.
    lose_the_note_of(&dirs.homes[0], &notes(&dirs));
    std::fs::rename(&away, &dirs.watched).unwrap();
    std::fs::write(notes(&dirs), b"A's notes, changed by A as well").unwrap();
    let a = start(&dirs.homes[0]).await;
    a.client().await.add(&dirs.watched).await.unwrap();
    let status = a.status().await;
    assert_eq!((status.files, status.versions, status.questions), (2, 3, 1));
    let question = a.client().await.review().await.unwrap().questions.remove(0);
    assert_eq!((question.found.size, question.there_first.size), (31, 23));
}

/// The ids and paths of what the Trash lists.
async fn in_trash(agent: &RunningAgent) -> Vec<(String, PathBuf)> {
    let listed = agent.client().await.trash(None).await.unwrap().files;
    listed.into_iter().map(|f| (f.id, f.path)).collect()
}

/// #356, over a sync: a File deleted on one Device stays in the Trash on
/// both when the other Device renames another File to its path, also once a
/// new file is saved there on the first: that one is asked about.
#[tokio::test]
async fn a_file_in_the_trash_stays_there_when_another_device_renames_one_to_its_path() {
    let dirs = dirs(2);
    // Both would watch the one folder, so B does once A has stopped.
    let mut agents = library(&dirs, b"deleted on A").await;
    let (b, a) = (agents.pop().unwrap(), agents.pop().unwrap());
    let gone = a.files().await.remove(0).id;
    std::fs::remove_file(notes(&dirs)).unwrap();
    for agent in [&a, &b] {
        wait_until("the File is in the Trash", async || {
            in_trash(agent).await == [(gone.clone(), notes(&dirs))]
        })
        .await;
    }
    drop(a);

    let other = dirs.watched.join("other.txt");
    std::fs::write(&other, "B's other file").unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    let moved = b.files().await.remove(0).id;
    std::fs::rename(&other, notes(&dirs)).unwrap();
    wait_until("the move is recorded", async || {
        b.files().await[0].path == notes(&dirs)
    })
    .await;
    assert_eq!(in_trash(&b).await, [(gone.clone(), notes(&dirs))]);

    // The folder is away while A takes in the move, so that neither Device
    // sees anything deleted or saved in it.
    let away = dirs.watched.with_extension("away");
    std::fs::rename(&dirs.watched, &away).unwrap();
    let a = start(&dirs.homes[0]).await;
    wait_until("the move reached A", async || {
        let seen = a.client().await.versions_by_id(&moved).await;
        seen.is_ok_and(|v| v.path == notes(&dirs))
    })
    .await;
    assert_eq!(in_trash(&a).await, [(gone.clone(), notes(&dirs))]);
    drop(b);

    // As A's disk is then: another file, saved where A deleted the first.
    std::fs::remove_file(away.join("notes.txt")).unwrap();
    std::fs::write(away.join("notes.txt"), "saved anew on A").unwrap();
    std::fs::rename(&away, &dirs.watched).unwrap();
    a.client().await.add(&dirs.watched).await.unwrap();
    wait_until("A asks about its file", async || {
        a.status().await.questions == 1
    })
    .await;
    assert_eq!(in_trash(&a).await, [(gone.clone(), notes(&dirs))]);
    let kept = a.client().await.versions_by_id(&gone).await.unwrap();
    assert_eq!(kept.versions.len(), 1, "no other file's contents");
}

/// Two Devices that each hold `notes.txt` on a disk of their own, one of
/// which deleted it. The disks take turns at the one watched folder, and
/// the Agents exchange changes while neither is there.
struct Deleted {
    a: RunningAgent,
    b: RunningAgent,
    a_disk: PathBuf,
    b_disk: PathBuf,
    id: String,
}

/// Waits until `agent` says its watched folder is missing.
async fn wait_missing(agent: &RunningAgent) {
    wait_until("the watched folder is missing", async || {
        !agent.status().await.problems.is_empty()
    })
    .await;
}

/// Waits until both have synced with the other since now.
async fn wait_synced(a: &RunningAgent, b: &RunningAgent) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    for (one, other) in [(a, b.key().await), (b, a.key().await)] {
        wait_until("they have synced", async || {
            let syncs = one.status().await.syncs;
            (syncs.iter()).any(|s| s.device == other && s.last_sync_ms > Some(now))
        })
        .await;
    }
}

/// `on_a` is what is done on A, its disk there, once it deleted the File;
/// `saved`, what A saves there before that. When this returns both Agents
/// run and know of all of it, and neither disk is there.
async fn deleted_on_a(
    dirs: &Dirs,
    saved: Option<&[u8]>,
    on_a: impl AsyncFnOnce(&RunningAgent),
) -> Deleted {
    let mut agents = library(dirs, b"first").await;
    let (b, a) = (agents.pop().unwrap(), agents.pop().unwrap());
    let id = a.files().await.remove(0).id;
    let a_disk = dirs.watched.with_extension("a");
    let b_disk = dirs.watched.with_extension("b");

    std::fs::create_dir(&b_disk).unwrap();
    std::fs::copy(notes(dirs), b_disk.join("notes.txt")).unwrap();
    drop(a);
    std::fs::rename(&dirs.watched, &a_disk).unwrap();
    std::fs::rename(&b_disk, &dirs.watched).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    assert!(!b.files().await[0].placeholder, "B holds the File too");
    std::fs::rename(&dirs.watched, &b_disk).unwrap();
    wait_missing(&b).await;

    let a = start(&dirs.homes[0]).await;
    wait_synced(&a, &b).await;
    drop(b);
    std::fs::rename(&a_disk, &dirs.watched).unwrap();
    a.client().await.add(&dirs.watched).await.unwrap();
    if let Some(contents) = saved {
        std::fs::write(notes(dirs), contents).unwrap();
        wait_until("A records its save", async || {
            a.status().await.versions == 2
        })
        .await;
    }
    std::fs::remove_file(notes(dirs)).unwrap();
    wait_until("A has the File in the Trash", async || {
        in_trash(&a).await == [(id.clone(), notes(dirs))]
    })
    .await;
    on_a(&a).await;
    std::fs::rename(&dirs.watched, &a_disk).unwrap();
    wait_missing(&a).await;
    let b = start(&dirs.homes[1]).await;
    wait_synced(&a, &b).await;
    assert_eq!(in_trash(&b).await, [(id.clone(), notes(dirs))]);
    Deleted {
        a,
        b,
        a_disk,
        b_disk,
        id,
    }
}

/// #372: B still has the file A deleted, with older contents than A's last.
#[tokio::test]
async fn a_deleted_file_another_device_holds_is_back_once_edited_there_and_not_before() {
    let dirs = dirs(2);
    let Deleted {
        a,
        b,
        a_disk,
        b_disk,
        id,
    } = deleted_on_a(&dirs, Some(b"second, saved on A"), async |_| {}).await;
    let deleted = [(id.clone(), notes(&dirs))];
    drop(a);

    // Looked at again, touched, or written again with the same contents.
    std::fs::rename(&b_disk, &dirs.watched).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    assert_eq!(in_trash(&b).await, deleted, "looked at again");
    for (n, what) in ["touched", "written again"].into_iter().enumerate() {
        if what == "touched" {
            let file = std::fs::File::options().write(true).open(notes(&dirs));
            (file.unwrap().set_modified(std::time::SystemTime::now())).unwrap();
        } else {
            let new = dirs.watched.join("notes.new");
            std::fs::write(&new, "first").unwrap();
            std::fs::rename(new, notes(&dirs)).unwrap();
        }
        // Saved after it, so once it is recorded, so would that be.
        std::fs::write(dirs.watched.join(format!("{n}.txt")), what).unwrap();
        wait_until("the file saved after it is recorded", async || {
            b.files().await.len() == n + 1
        })
        .await;
        b.client().await.add(&dirs.watched).await.unwrap();
        assert_eq!(in_trash(&b).await, deleted, "{what}");
        let kept = b.client().await.versions_by_id(&id).await.unwrap();
        assert_eq!(kept.versions.len(), 2, "{what}");
    }

    std::fs::write(notes(&dirs), "third, edited on B").unwrap();
    wait_until("the edit puts it back", async || {
        in_trash(&b).await.is_empty()
    })
    .await;
    let is_back = |files: Vec<FileEntry>| {
        (files.iter()).any(|f| f.id == id && f.path == notes(&dirs) && f.size == 18)
    };
    assert!(is_back(b.files().await));
    assert_eq!(versions_of(&b, &notes(&dirs)).await, vec![5, 18, 18]);

    // On A too, also once it looks at its own disk, where it is still gone.
    std::fs::rename(&dirs.watched, &b_disk).unwrap();
    let a = start(&dirs.homes[0]).await;
    wait_until("A hears of the edit", async || {
        in_trash(&a).await.is_empty()
    })
    .await;
    assert!(is_back(a.files().await));
    drop((a, b));
    std::fs::rename(&a_disk, &dirs.watched).unwrap();
    let a = start(&dirs.homes[0]).await;
    a.client().await.add(&dirs.watched).await.unwrap();
    assert_eq!(in_trash(&a).await, []);
    assert!(is_back(a.files().await));
}

/// #372: a restore of a File in the Trash whose file is still there, as it
/// was, says that it put it back, and does.
#[tokio::test]
async fn a_restore_puts_back_a_deleted_file_that_is_still_on_this_disk() {
    let dirs = dirs(2);
    let Deleted {
        a, b, b_disk, id, ..
    } = deleted_on_a(&dirs, None, async |_| {}).await;
    drop(a);
    std::fs::rename(&b_disk, &dirs.watched).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    assert_eq!(in_trash(&b).await.len(), 1);

    let restored = restore(&b, &notes(&dirs)).await.unwrap();
    assert!(restored.put_back && restored.already_newest && !restored.was_gone);
    assert_eq!(in_trash(&b).await, []);
    assert_eq!(b.files().await[0].id, id);
    // Then there is nothing to put back.
    let by_id = Restore {
        file: notes(&dirs),
        id: Some(id.clone()),
        version: Some(restored.version),
        ..Restore::default()
    };
    let again = b.client().await.restore_as(by_id).await.unwrap();
    assert!(!again.put_back && again.already_newest);
    assert_eq!(versions_of(&b, &notes(&dirs)).await, vec![5]);
    // And it can be deleted here too.
    std::fs::remove_file(notes(&dirs)).unwrap();
    wait_until("B's deletion is recorded", async || {
        in_trash(&b).await.len() == 1
    })
    .await;
}

/// #372: A deleted the File and has another at its path since, while B still
/// has the first there. By path or id, its restore says what to do.
#[tokio::test]
async fn a_deleted_file_on_this_disk_whose_path_was_taken_is_restored_once_renamed() {
    let dirs = dirs(2);
    let Deleted {
        a, b, b_disk, id, ..
    } = deleted_on_a(&dirs, None, async |a| {
        let other = dirs.watched.join("other.txt");
        std::fs::write(&other, "A's other file").unwrap();
        wait_until("A records it", async || a.files().await.len() == 1).await;
        std::fs::rename(&other, notes(&dirs)).unwrap();
        wait_until("A records the move", async || {
            a.files().await[0].path == notes(&dirs)
        })
        .await;
    })
    .await;
    drop(a);
    std::fs::rename(&b_disk, &dirs.watched).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    assert_eq!(in_trash(&b).await, [(id.clone(), notes(&dirs))]);
    assert_eq!(b.status().await.questions, 0);

    let mut asked = Restore {
        file: notes(&dirs),
        at_ms: Some(1 << 52),
        ..Restore::default()
    };
    for by_id in [None, Some(id.clone())] {
        asked.id = by_id;
        let Err(ClientError::Rpc(refused)) = b.client().await.restore_as(asked.clone()).await
        else {
            panic!("restored at a path another File has");
        };
        assert_eq!(refused.reason(), Reason::FileNotThere);
        let says = "rename it here, then restore it at its new path";
        assert!(refused.message.contains(says), "{}", refused.message);
    }

    asked.file = dirs.watched.join("renamed.txt");
    std::fs::rename(notes(&dirs), &asked.file).unwrap();
    wait_until("the rename is recorded", async || {
        in_trash(&b).await == [(id.clone(), asked.file.clone())]
    })
    .await;
    let restored = b.client().await.restore_as(asked).await.unwrap();
    assert!(restored.put_back && restored.already_newest);
    assert_eq!(in_trash(&b).await, []);
    assert_eq!(b.files().await.len(), 2);
}

/// Makes the notes of a stopped Agent those of one from before #372, which
/// do not say what was deleted here nor which Version a file holds.
fn notes_of_an_older_agent(home: &Path) {
    let index = rusqlite::Connection::open(home.join("folders.sqlite")).unwrap();
    index
        .execute_batch(
            "ALTER TABLE seen DROP COLUMN deleted; ALTER TABLE seen DROP COLUMN version;",
        )
        .unwrap();
}

/// A File whose path such an Agent saw gone was deleted here if its file is
/// not there as it was.
#[tokio::test]
async fn a_file_deleted_before_an_upgrade_is_back_when_saved_again_after_it() {
    let dirs = dirs(1);
    let agent = library(&dirs, b"first").await.pop().unwrap();
    std::fs::remove_file(notes(&dirs)).unwrap();
    wait_until("the File is in the Trash", async || {
        in_trash(&agent).await.len() == 1
    })
    .await;
    drop(agent);
    notes_of_an_older_agent(&dirs.homes[0]);
    std::fs::write(notes(&dirs), "first").unwrap();

    let agent = start(&dirs.homes[0]).await;
    wait_until("the File is back", async || {
        in_trash(&agent).await.is_empty()
    })
    .await;
    assert_eq!(versions_of(&agent, &notes(&dirs)).await, vec![5]);
}

/// Both Agents are updated while neither disk is there: B's untouched file
/// puts nothing back, and A, which deleted it, does not do so again.
#[tokio::test]
async fn an_upgrade_with_the_disk_out_neither_puts_back_nor_deletes_again() {
    let dirs = dirs(2);
    let Deleted {
        a,
        b,
        a_disk,
        b_disk,
        id,
    } = deleted_on_a(&dirs, None, async |_| {}).await;
    // One after the other, so each knows where the other is.
    drop(a);
    notes_of_an_older_agent(&dirs.homes[0]);
    let a = start(&dirs.homes[0]).await;
    wait_synced(&a, &b).await;
    drop(b);
    notes_of_an_older_agent(&dirs.homes[1]);
    let b = start(&dirs.homes[1]).await;
    wait_synced(&a, &b).await;
    drop(a);
    std::fs::rename(&b_disk, &dirs.watched).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    assert_eq!(in_trash(&b).await, [(id, notes(&dirs))]);

    std::fs::write(notes(&dirs), "edited on B").unwrap();
    wait_until("the edit puts it back", async || {
        in_trash(&b).await.is_empty()
    })
    .await;
    std::fs::rename(&dirs.watched, &b_disk).unwrap();
    wait_missing(&b).await;
    let a = start(&dirs.homes[0]).await;
    wait_until("A hears of the edit", async || {
        in_trash(&a).await.is_empty()
    })
    .await;
    drop(b);
    std::fs::rename(&a_disk, &dirs.watched).unwrap();
    a.client().await.add(&dirs.watched).await.unwrap();
    assert_eq!(in_trash(&a).await, []);
}

/// #372: B had an older Version than A's last. Its file is changed to be
/// like that one, which is an edit as any other.
#[tokio::test]
async fn a_deleted_file_changed_to_be_as_its_newest_version_is_back() {
    let dirs = dirs(2);
    let Deleted {
        a, b, b_disk, id, ..
    } = deleted_on_a(&dirs, Some(b"second, saved on A"), async |_| {}).await;
    drop(a);
    std::fs::rename(&b_disk, &dirs.watched).unwrap();
    b.client().await.add(&dirs.watched).await.unwrap();
    assert_eq!(in_trash(&b).await.len(), 1);
    std::fs::write(notes(&dirs), "second, saved on A").unwrap();
    wait_until("the edit puts it back", async || {
        in_trash(&b).await.is_empty()
    })
    .await;
    assert_eq!(b.files().await[0].id, id);
    assert_eq!(versions_of(&b, &notes(&dirs)).await, vec![5, 18]);
}

/// Deleted, then written at its path again for longer than a file is given
/// to settle, as by a slow copy, and deleted before it was read.
#[tokio::test]
async fn a_deleted_file_being_written_again_and_deleted_is_in_the_trash() {
    use std::io::Write;
    let dirs = dirs(1);
    let agent = library(&dirs, b"first").await.pop().unwrap();
    std::fs::remove_file(notes(&dirs)).unwrap();
    wait_until("the File is in the Trash", async || {
        in_trash(&agent).await.len() == 1
    })
    .await;
    let mut copy = std::fs::File::create(notes(&dirs)).unwrap();
    wait_until("the File is back while it is written", async || {
        copy.write_all(&[7; 4096]).unwrap();
        in_trash(&agent).await.is_empty()
    })
    .await;
    std::fs::remove_file(notes(&dirs)).unwrap();
    wait_until("the File is in the Trash again", async || {
        in_trash(&agent).await.len() == 1
    })
    .await;
    assert_eq!(agent.status().await.versions, 1, "it was never read");
}

/// The same, once found settled: gone, or changed again and then gone, by
/// the time it is read. Another File's move, recorded first, waits for the
/// Catalog and holds the Agent until then.
#[tokio::test]
async fn a_deleted_file_saved_again_and_gone_as_it_is_read_is_in_the_trash() {
    for changed in [false, true] {
        let dirs = dirs(1);
        let agent = library(&dirs, b"first").await.pop().unwrap();
        std::fs::write(dirs.watched.join("other.txt"), "other").unwrap();
        wait_until("the other is recorded", async || {
            agent.files().await.len() == 2
        })
        .await;
        std::fs::remove_file(notes(&dirs)).unwrap();
        wait_until("the File is in the Trash", async || {
            in_trash(&agent).await.len() == 1
        })
        .await;
        let there = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
        let held =
            rusqlite::Connection::open_with_flags(dirs.homes[0].join("library.sqlite"), there)
                .unwrap();
        held.execute_batch("BEGIN IMMEDIATE").unwrap();
        let moved = dirs.watched.join("moved.txt");
        std::fs::rename(dirs.watched.join("other.txt"), &moved).unwrap();
        std::fs::write(notes(&dirs), "saved again").unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        match changed {
            true => std::fs::write(notes(&dirs), "saved again, then more").unwrap(),
            false => std::fs::remove_file(notes(&dirs)).unwrap(),
        }
        held.execute_batch("ROLLBACK").unwrap();
        wait_until("the move is recorded", async || {
            agent.files().await.iter().any(|f| f.path == moved)
        })
        .await;
        if changed {
            wait_until("the File is back", async || {
                in_trash(&agent).await.is_empty()
            })
            .await;
            std::fs::remove_file(notes(&dirs)).unwrap();
        }
        wait_until("the File is in the Trash again", async || {
            in_trash(&agent).await.len() == 1
        })
        .await;
        if !changed {
            assert_eq!(agent.status().await.versions, 2, "it was never read");
        }
    }
}
