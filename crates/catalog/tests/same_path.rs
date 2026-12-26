//! Two Files found at one path on two Devices (ADR 0011): the one found
//! second is kept beside the first, the Review queue asks whether they are
//! one File, and the first answer is the one every Device keeps.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Answer, Catalog, Clock, Db, DeviceKey, Fact, FileAt, FileId, Files, FilesFrom, Get, LibraryId,
    Listed, Origin, OutlookOf, Question, ReviewQueue, Summary, VersionId, Versions,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);
const NOTES: &str = "/home/u/notes.txt";

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Device {
    catalog: Catalog,
    clock: Arc<ManualClock>,
    key: DeviceKey,
}

fn device(n: u8) -> Device {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000 * u64::from(n))));
    let catalog = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[n; 32]),
        clock.clone(),
    )
    .unwrap();
    Device {
        catalog,
        clock,
        key: DeviceKey::from_bytes(&[n; 32]),
    }
}

async fn send(from: &Device, to: &Device) {
    let batch = from
        .catalog
        .ops_after(&to.catalog.frontier().unwrap())
        .unwrap();
    let report = to.catalog.merge(batch).await.unwrap();
    assert_eq!(report.held_back, vec![]);
}

/// Two Devices of one Library, each approving the other.
async fn two() -> (Device, Device) {
    let (a, b) = (device(1), device(2));
    let approve = |d: &Device| Fact::DeviceApproved {
        device: d.key.device(),
    };
    a.catalog
        .record(Origin::User, vec![approve(&a), approve(&b)])
        .await
        .unwrap();
    b.catalog
        .record(Origin::User, vec![approve(&a)])
        .await
        .unwrap();
    send(&a, &b).await;
    send(&b, &a).await;
    (a, b)
}

fn version(file: FileId, path: &str, content: &[u8], modified_ms: u64) -> Fact {
    Fact::VersionAdded {
        file,
        version: VersionId::new(),
        path: PathBuf::from(path),
        content: content.to_vec(),
        size: content.len() as u64,
        modified_ms,
    }
}

fn contents(catalog: &Catalog, file: FileId) -> Vec<Vec<u8>> {
    let versions = catalog.read(Versions(file)).unwrap();
    versions.into_iter().map(|v| v.content).collect()
}

/// A has `notes.txt` as F; B, which took in F, finds its own, other
/// `notes.txt` and records it as G beside F. Returns (F, G).
async fn found_on_both(a: &Device, b: &Device) -> (FileId, FileId) {
    let (f, g) = (FileId::new(), FileId::new());
    a.catalog
        .record(
            Origin::User,
            vec![
                Fact::FileAdded {
                    file: f,
                    path: NOTES.into(),
                },
                version(f, NOTES, b"A's notes", 100),
            ],
        )
        .await
        .unwrap();
    send(a, b).await;
    b.clock.0.store(5_000, Ordering::SeqCst);
    b.catalog
        .record(
            Origin::User,
            vec![
                Fact::FileAddedBeside {
                    file: g,
                    path: NOTES.into(),
                    beside: f,
                },
                version(g, NOTES, b"B's notes", 200),
            ],
        )
        .await
        .unwrap();
    (f, g)
}

#[tokio::test]
async fn a_file_found_beside_another_is_its_own_file_and_asks() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    send(&b, &a).await;

    for catalog in [&a.catalog, &b.catalog] {
        let at = |file| Listed {
            file,
            path: NOTES.into(),
        };
        let mut listed = catalog.read(Files).unwrap();
        listed.sort_by_key(|l| l.file != f);
        assert_eq!(listed, vec![at(f), at(g)]);
        assert_eq!(catalog.read(FileAt(NOTES.into())).unwrap(), Some(f));
        assert_eq!(contents(catalog, f), vec![b"A's notes".to_vec()]);
        assert_eq!(contents(catalog, g), vec![b"B's notes".to_vec()]);
        assert_eq!(catalog.read(Summary).unwrap().files, 2);
        assert_eq!(
            catalog.read(ReviewQueue).unwrap(),
            vec![Question {
                file: g,
                beside: f,
                path: NOTES.into(),
                device: b.key.device(),
                asked_ms: 5_000,
            }]
        );
    }
}

#[tokio::test]
async fn a_file_beside_one_not_at_that_path_is_refused() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    let elsewhere = Fact::FileAddedBeside {
        file: FileId::new(),
        path: "/home/u/other.txt".into(),
        beside: f,
    };
    assert!(
        b.catalog
            .record(Origin::User, vec![elsewhere])
            .await
            .is_err()
    );
    let again = Fact::FileAddedBeside {
        file: g,
        path: NOTES.into(),
        beside: f,
    };
    assert!(b.catalog.record(Origin::User, vec![again]).await.is_err());
}

#[tokio::test]
async fn same_file_makes_one_history_with_the_newer_one_newest_and_syncs() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    send(&b, &a).await;
    a.catalog
        .record(
            Origin::User,
            vec![Fact::Answered {
                file: g,
                answer: Answer::SameFile,
            }],
        )
        .await
        .unwrap();
    send(&a, &b).await;

    let history = vec![b"A's notes".to_vec(), b"B's notes".to_vec()];
    for catalog in [&a.catalog, &b.catalog] {
        assert_eq!(catalog.read(ReviewQueue).unwrap(), vec![]);
        assert_eq!(contents(catalog, f), history);
        // The File found second is the File it joined.
        assert_eq!(contents(catalog, g), history);
        assert_eq!(catalog.read(Get(g)).unwrap(), catalog.read(Get(f)).unwrap());
        assert_eq!(
            catalog.read(Files).unwrap(),
            vec![Listed {
                file: f,
                path: NOTES.into()
            }]
        );
        assert_eq!(catalog.read(Summary).unwrap().files, 1);
    }

    // B goes on saving to the File it found; it lands in the one File.
    b.catalog
        .record(Origin::User, vec![version(g, NOTES, b"B, later", 300)])
        .await
        .unwrap();
    send(&b, &a).await;
    assert_eq!(contents(&a.catalog, f).last().unwrap(), b"B, later");
}

#[tokio::test]
async fn same_file_keeps_the_one_modified_last_newest_whichever_was_recorded_last() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    // A edits its File after B found its own, but the edit is older on
    // disk than B's: B's stays the newest.
    send(&b, &a).await;
    a.clock.0.store(9_000, Ordering::SeqCst);
    a.catalog
        .record(Origin::User, vec![version(f, NOTES, b"A, edited", 150)])
        .await
        .unwrap();
    a.catalog
        .record(
            Origin::User,
            vec![Fact::Answered {
                file: g,
                answer: Answer::SameFile,
            }],
        )
        .await
        .unwrap();
    send(&a, &b).await;
    for catalog in [&a.catalog, &b.catalog] {
        assert_eq!(
            contents(catalog, f),
            vec![
                b"A's notes".to_vec(),
                b"A, edited".to_vec(),
                b"B's notes".to_vec()
            ]
        );
    }
}

#[tokio::test]
async fn different_files_renames_the_one_found_second_after_its_device_and_syncs() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    b.catalog
        .record(
            Origin::User,
            vec![Fact::Answered {
                file: g,
                answer: Answer::DifferentFiles,
            }],
        )
        .await
        .unwrap();
    send(&b, &a).await;

    let short = &b.key.device().to_string()[..8];
    let renamed = PathBuf::from(format!("/home/u/notes ({short}).txt"));
    for catalog in [&a.catalog, &b.catalog] {
        assert_eq!(catalog.read(ReviewQueue).unwrap(), vec![]);
        assert_eq!(
            catalog.read(Files).unwrap(),
            vec![
                Listed {
                    file: g,
                    path: renamed.clone()
                },
                Listed {
                    file: f,
                    path: NOTES.into()
                },
            ]
        );
        assert_eq!(catalog.read(FileAt(renamed.clone())).unwrap(), Some(g));
        assert_eq!(contents(catalog, f), vec![b"A's notes".to_vec()]);
        assert_eq!(contents(catalog, g), vec![b"B's notes".to_vec()]);
    }
    // Answered once is answered.
    let again = Fact::Answered {
        file: g,
        answer: Answer::SameFile,
    };
    assert!(a.catalog.record(Origin::User, vec![again]).await.is_err());
    let unasked = Fact::Answered {
        file: f,
        answer: Answer::SameFile,
    };
    assert!(a.catalog.record(Origin::User, vec![unasked]).await.is_err());
}

#[tokio::test]
async fn two_devices_answering_at_once_keep_the_earliest_answer_by_clock_everywhere() {
    for a_first in [true, false] {
        let (a, b) = two().await;
        let (f, g) = found_on_both(&a, &b).await;
        send(&b, &a).await;
        // Each answers before hearing of the other's answer, the one
        // whose clock is earlier first.
        let (early, late) = if a_first { (&a, &b) } else { (&b, &a) };
        early.clock.0.store(10_000, Ordering::SeqCst);
        late.clock.0.store(11_000, Ordering::SeqCst);
        let answer = |answer| Fact::Answered { file: g, answer };
        early
            .catalog
            .record(Origin::User, vec![answer(Answer::DifferentFiles)])
            .await
            .unwrap();
        late.catalog
            .record(Origin::User, vec![answer(Answer::SameFile)])
            .await
            .unwrap();
        // The Device that answered later had already applied its own
        // answer; the earlier one, arriving, takes its place there.
        send(early, late).await;
        send(late, early).await;

        for catalog in [&a.catalog, &b.catalog] {
            let paths: Vec<PathBuf> = (catalog.read(Files).unwrap().into_iter())
                .map(|l| l.path)
                .collect();
            assert_eq!(paths.len(), 2, "{paths:?}");
            assert!(paths.contains(&PathBuf::from(NOTES)));
            assert_eq!(contents(catalog, f), vec![b"A's notes".to_vec()]);
            assert_eq!(contents(catalog, g), vec![b"B's notes".to_vec()]);
            assert_eq!(catalog.read(ReviewQueue).unwrap(), vec![]);
        }
        assert_eq!(
            a.catalog.read(Files).unwrap(),
            b.catalog.read(Files).unwrap()
        );
    }
}

/// Paths two Files share in `catalog`'s listing.
fn shared_paths(catalog: &Catalog) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = (catalog.read(Files).unwrap().into_iter())
        .map(|l| l.path)
        .collect();
    paths.sort();
    let mut shared: Vec<PathBuf> = paths
        .windows(2)
        .filter(|w| w[0] == w[1])
        .map(|w| w[0].clone())
        .collect();
    shared.dedup();
    shared
}

#[tokio::test]
async fn a_file_added_unaware_at_a_path_with_a_question_moves_both_aside() {
    let (a, b) = two().await;
    let c = device(3);
    let approve = |d: &Device| Fact::DeviceApproved {
        device: d.key.device(),
    };
    a.catalog
        .record(Origin::User, vec![approve(&c)])
        .await
        .unwrap();
    c.catalog
        .record(Origin::User, vec![approve(&a)])
        .await
        .unwrap();
    send(&a, &c).await;
    send(&c, &a).await;
    // C adds its own notes before hearing of A's, but later by clock.
    let (f, g) = found_on_both(&a, &b).await;
    c.clock.0.store(20_000, Ordering::SeqCst);
    let y = FileId::new();
    c.catalog
        .record(
            Origin::User,
            vec![Fact::FileAdded {
                file: y,
                path: NOTES.into(),
            }],
        )
        .await
        .unwrap();
    for _ in 0..2 {
        for (from, to) in [(&a, &b), (&b, &a), (&a, &c), (&c, &a), (&b, &c), (&c, &b)] {
            send(from, to).await;
        }
    }
    for catalog in [&a.catalog, &b.catalog, &c.catalog] {
        assert_eq!(shared_paths(catalog), Vec::<PathBuf>::new());
        assert_eq!(catalog.read(FileAt(NOTES.into())).unwrap(), Some(y));
        // The question about G beside F stays.
        let queue = catalog.read(ReviewQueue).unwrap();
        assert_eq!((queue.len(), queue[0].file, queue[0].beside), (1, g, f));
    }
    // No longer sharing a path, G keeps its name when they are answered
    // different.
    let aside = a.catalog.read(Get(g)).unwrap().unwrap().path;
    a.catalog
        .record(
            Origin::User,
            vec![Fact::Answered {
                file: g,
                answer: Answer::DifferentFiles,
            }],
        )
        .await
        .unwrap();
    assert_eq!(a.catalog.read(Get(g)).unwrap().unwrap().path, aside);
    assert_eq!(a.catalog.read(ReviewQueue).unwrap(), vec![]);
}

#[tokio::test]
async fn a_file_moved_off_its_path_and_joined_takes_the_path_of_the_one_joining() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    send(&b, &a).await;
    // On A, another File is moved over F's path: F is in the Trash, and G,
    // waiting beside it, moves aside.
    let z = FileId::new();
    a.clock.0.store(9_000, Ordering::SeqCst);
    a.catalog
        .record(
            Origin::User,
            vec![Fact::FileAdded {
                file: z,
                path: "/home/u/z.txt".into(),
            }],
        )
        .await
        .unwrap();
    a.catalog
        .record(
            Origin::User,
            vec![Fact::FileMoved {
                file: z,
                path: NOTES.into(),
            }],
        )
        .await
        .unwrap();
    let replaced = a.catalog.read(Get(f)).unwrap().unwrap();
    assert!(replaced.trashed_ms.is_some());
    assert_eq!(shared_paths(&a.catalog), Vec::<PathBuf>::new());
    let aside = a.catalog.read(Get(g)).unwrap().unwrap().path.unwrap();
    assert_ne!(aside, PathBuf::from(NOTES));

    a.catalog
        .record(
            Origin::User,
            vec![Fact::Answered {
                file: g,
                answer: Answer::SameFile,
            }],
        )
        .await
        .unwrap();
    send(&a, &b).await;
    for catalog in [&a.catalog, &b.catalog] {
        assert_eq!(
            catalog.read(Get(f)).unwrap().unwrap().path,
            Some(aside.clone())
        );
        assert_eq!(catalog.read(FileAt(aside.clone())).unwrap(), Some(f));
        assert_eq!(contents(catalog, f).last().unwrap(), b"B's notes");
    }
}

#[tokio::test]
async fn a_catalog_from_before_shared_paths_keeps_its_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let open = || {
        Catalog::open(
            Db::File(path.clone()),
            LIBRARY,
            DeviceKey::from_bytes(&[1; 32]),
            Arc::new(ManualClock(AtomicU64::new(1_000))),
        )
        .unwrap()
    };
    let f = FileId::new();
    {
        let catalog = open();
        let device = DeviceKey::from_bytes(&[1; 32]).device();
        catalog
            .record(
                Origin::User,
                vec![
                    Fact::DeviceApproved { device },
                    Fact::FileAdded {
                        file: f,
                        path: NOTES.into(),
                    },
                    version(f, NOTES, b"old", 1),
                ],
            )
            .await
            .unwrap();
    }
    // As an older Agent made it: one File to a path.
    let db = rusqlite::Connection::open(&path).unwrap();
    let triggers: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for trigger in triggers {
        db.execute_batch(&format!("DROP TRIGGER {trigger}"))
            .unwrap();
    }
    db.execute_batch(
        "PRAGMA foreign_keys = OFF;
         DROP TABLE listed;
         DROP INDEX files_by_path_and_id;
         CREATE TABLE old_files (id BLOB PRIMARY KEY, path BLOB UNIQUE,
                                 added_at_ms INTEGER NOT NULL);
         INSERT INTO old_files SELECT id, path, added_at_ms FROM files;
         DROP TABLE files;
         ALTER TABLE old_files RENAME TO files;",
    )
    .unwrap();
    let sql: String = db
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'files'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sql.contains("UNIQUE"));
    drop(db);

    let catalog = open();
    assert_eq!(
        catalog.read(FileAt(Path::new(NOTES).into())).unwrap(),
        Some(f)
    );
    assert_eq!(contents(&catalog, f), vec![b"old".to_vec()]);
    let newest = || {
        let part = catalog
            .read(FilesFrom {
                after: None,
                query: None,
                trashed: false,
                newest: true,
                unreached: false,
                most: 9,
                within: 9,
            })
            .unwrap();
        part.files.iter().map(|l| l.file).collect::<Vec<_>>()
    };
    assert_eq!(newest(), [f], "it is listed as any is made now");
    let g = FileId::new();
    catalog
        .record(
            Origin::User,
            vec![Fact::FileAddedBeside {
                file: g,
                path: NOTES.into(),
                beside: f,
            }],
        )
        .await
        .unwrap();
    assert_eq!(catalog.read(ReviewQueue).unwrap().len(), 1);
    assert_eq!(newest(), [f, g]);
}

#[tokio::test]
async fn a_file_found_beside_one_that_left_the_path_shares_it_with_no_one() {
    // B's clock before A's moves, then after.
    for b_ms in [2_500, 5_000] {
        let (a, b) = two().await;
        let f = FileId::new();
        a.catalog
            .record(
                Origin::User,
                vec![
                    Fact::FileAdded {
                        file: f,
                        path: NOTES.into(),
                    },
                    version(f, NOTES, b"A's notes", 100),
                ],
            )
            .await
            .unwrap();
        send(&a, &b).await;
        // A moves its notes away and a draft into their place, while B,
        // unaware, finds its own notes there.
        a.clock.0.store(3_000, Ordering::SeqCst);
        let w = FileId::new();
        let moved = |file, path: &str| Fact::FileMoved {
            file,
            path: path.into(),
        };
        a.catalog
            .record(Origin::User, vec![moved(f, "/home/u/old.txt")])
            .await
            .unwrap();
        a.catalog
            .record(
                Origin::User,
                vec![Fact::FileAdded {
                    file: w,
                    path: "/home/u/draft.txt".into(),
                }],
            )
            .await
            .unwrap();
        a.catalog
            .record(Origin::User, vec![moved(w, NOTES)])
            .await
            .unwrap();
        b.clock.0.store(b_ms, Ordering::SeqCst);
        let y = FileId::new();
        b.catalog
            .record(
                Origin::User,
                vec![Fact::FileAddedBeside {
                    file: y,
                    path: NOTES.into(),
                    beside: f,
                }],
            )
            .await
            .unwrap();
        send(&a, &b).await;
        send(&b, &a).await;

        for catalog in [&a.catalog, &b.catalog] {
            assert_eq!(shared_paths(catalog), Vec::<PathBuf>::new(), "{b_ms}");
            // The newer takes the path; the other moved aside.
            let at_notes = catalog.read(FileAt(NOTES.into())).unwrap();
            assert_eq!(at_notes, Some(if b_ms > 3_000 { y } else { w }), "{b_ms}");
        }
        assert_eq!(
            a.catalog.read(Files).unwrap(),
            b.catalog.read(Files).unwrap()
        );
        assert_eq!(
            a.catalog.read(ReviewQueue).unwrap(),
            b.catalog.read(ReviewQueue).unwrap()
        );
    }
}

#[tokio::test]
async fn a_file_moved_over_the_one_this_device_found_replaces_that_one() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    // On B's disk the path holds G; B moves another of its files over it.
    let z = FileId::new();
    b.catalog
        .record(
            Origin::User,
            vec![Fact::FileAdded {
                file: z,
                path: "/home/u/z.txt".into(),
            }],
        )
        .await
        .unwrap();
    b.catalog
        .record(
            Origin::User,
            vec![Fact::FileMoved {
                file: z,
                path: NOTES.into(),
            }],
        )
        .await
        .unwrap();
    send(&b, &a).await;
    for catalog in [&a.catalog, &b.catalog] {
        let replaced = catalog.read(Get(g)).unwrap().unwrap();
        assert_eq!(replaced.path, Some(NOTES.into()));
        assert!(replaced.trashed_ms.is_some());
        assert_eq!(catalog.read(FileAt(NOTES.into())).unwrap(), Some(z));
        // A's File, which B never held, moves aside: kept, at a path.
        let aside = catalog.read(Get(f)).unwrap().unwrap().path.unwrap();
        assert_ne!(aside, PathBuf::from(NOTES));
        assert_eq!(shared_paths(catalog), Vec::<PathBuf>::new());
        assert_eq!(catalog.read(ReviewQueue).unwrap(), vec![]);
    }
}

#[tokio::test]
async fn after_different_files_a_move_over_the_old_path_never_drops_the_file_there_first() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    b.catalog
        .record(
            Origin::User,
            vec![Fact::Answered {
                file: g,
                answer: Answer::DifferentFiles,
            }],
        )
        .await
        .unwrap();
    // B's disk still holds G at the old path; B moves another file over it.
    let z = FileId::new();
    b.catalog
        .record(
            Origin::User,
            vec![Fact::FileAdded {
                file: z,
                path: "/home/u/z.txt".into(),
            }],
        )
        .await
        .unwrap();
    b.catalog
        .record(
            Origin::User,
            vec![Fact::FileMoved {
                file: z,
                path: NOTES.into(),
            }],
        )
        .await
        .unwrap();
    send(&b, &a).await;
    for catalog in [&a.catalog, &b.catalog] {
        assert_eq!(catalog.read(FileAt(NOTES.into())).unwrap(), Some(z));
        // F, which B never held, moves aside and stays listed.
        let listed: Vec<FileId> = (catalog.read(Files).unwrap().into_iter())
            .map(|l| l.file)
            .collect();
        assert!(listed.contains(&f) && listed.contains(&g), "{listed:?}");
        assert_eq!(shared_paths(catalog), Vec::<PathBuf>::new());
    }
}

#[tokio::test]
async fn a_file_is_held_at_its_path_by_the_device_that_last_put_it_there() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    send(&b, &a).await;
    let held = |file| a.catalog.read(Get(file)).unwrap().unwrap().held_by;
    let (a_id, b_id) = (Some(a.key.device()), Some(b.key.device()));
    assert_eq!((held(f), held(g)), (a_id, b_id));

    // B renames G in the Library alone: on its disk it is where it was,
    // also when saved there again.
    let different = Fact::Answered {
        file: g,
        answer: Answer::DifferentFiles,
    };
    let saved = version(g, NOTES, b"B, later", 300);
    for fact in [different, saved] {
        b.catalog.record(Origin::User, vec![fact]).await.unwrap();
        send(&b, &a).await;
        assert_eq!((held(f), held(g)), (a_id, None));
    }

    // Moved by the Device that holds it, it is still held there; moved or
    // changed by another, no longer.
    let moved = |path: &str| Fact::FileMoved {
        file: f,
        path: path.into(),
    };
    a.clock.0.store(6_000, Ordering::SeqCst);
    a.catalog
        .record(Origin::User, vec![moved("/home/u/a.txt")])
        .await
        .unwrap();
    assert_eq!(held(f), a_id);
    send(&a, &b).await;
    b.clock.0.store(7_000, Ordering::SeqCst);
    let by_b = version(f, "/home/u/a.txt", b"by B", 400);
    b.catalog.record(Origin::User, vec![by_b]).await.unwrap();
    send(&b, &a).await;
    assert_eq!(held(f), b_id);
    a.clock.0.store(8_000, Ordering::SeqCst);
    a.catalog
        .record(Origin::User, vec![moved("/home/u/b.txt")])
        .await
        .unwrap();
    assert_eq!(held(f), None);
}

#[tokio::test]
async fn a_catalog_made_before_it_kept_who_holds_a_file_learns_it_from_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let key = || DeviceKey::from_bytes(&[1; 32]);
    let open = || {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
        Catalog::open(Db::File(path.clone()), LIBRARY, key(), clock).unwrap()
    };
    let file = FileId::new();
    let added = Fact::FileAdded {
        file,
        path: NOTES.into(),
    };
    let catalog = open();
    catalog
        .record(
            Origin::User,
            vec![added, version(file, NOTES, b"mine", 100)],
        )
        .await
        .unwrap();
    drop(catalog);
    // As a Catalog made before it kept that (a throwaway one).
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("ALTER TABLE files DROP COLUMN held_by", [])
        .unwrap();
    drop(db);

    let record = open().read(Get(file)).unwrap().unwrap();
    assert_eq!(record.held_by, Some(key().device()));
}

/// What `review` says each answer does is what it then does, whatever
/// became of the two Files since they were found.
#[tokio::test]
async fn an_outlook_is_what_each_answer_then_does() {
    let moved = |file, path: &str| Fact::FileMoved {
        file,
        path: path.into(),
    };
    for case in 0..7 {
        for answer in [Answer::SameFile, Answer::DifferentFiles] {
            let (a, b) = two().await;
            let (f, g) = found_on_both(&a, &b).await;
            send(&b, &a).await;
            let short = &b.key.device().to_string()[..8];
            let z = FileId::new();
            let since = match case {
                0 => vec![],
                // Another File has the name it would get.
                1 => vec![Fact::FileAdded {
                    file: FileId::new(),
                    path: format!("/home/u/notes ({short}).txt").into(),
                }],
                2 => vec![moved(f, "/home/u/later.txt")],
                // Modified at the same time, either recorded last.
                3 => vec![version(f, NOTES, b"as old as B's", 200)],
                4 => vec![version(g, NOTES, b"as old as A's", 100)],
                5 => vec![Fact::FileTrashed { file: f }],
                // Another File was moved over the one there first.
                _ => vec![
                    Fact::FileAdded {
                        file: z,
                        path: "/home/u/z.txt".into(),
                    },
                    moved(z, NOTES),
                ],
            };
            for fact in since {
                a.catalog.record(Origin::User, vec![fact]).await.unwrap();
            }

            let question = a.catalog.read(ReviewQueue).unwrap().remove(0);
            let outlook = a.catalog.read(OutlookOf(&question)).unwrap();
            let newest = |file| a.catalog.read(Versions(file)).unwrap().pop().unwrap();
            assert_eq!(outlook.found.unwrap().version, newest(g).version);
            assert_eq!(outlook.there_first.unwrap().version, newest(f).version);
            let seen = outlook.clone();
            assert!(a.catalog.answer(question, seen, answer).await.unwrap());

            let after = |file| a.catalog.read(Get(file)).unwrap().unwrap();
            match answer {
                Answer::SameFile => {
                    assert_eq!(outlook.on_top, Some(newest(f).version), "{case}");
                    let at = outlook.there_first_path.or(outlook.path);
                    assert_eq!(at, after(f).path, "{case}");
                    let trashed = outlook.found_trashed && outlook.there_first_trashed;
                    assert_eq!(trashed, after(f).trashed_ms.is_some(), "{case}");
                }
                Answer::DifferentFiles => {
                    let to = outlook.apart.or(outlook.path);
                    assert_eq!(to, after(g).path, "{case}");
                    match outlook.there_first_path {
                        Some(at) => assert_eq!(Some(at), after(f).path, "{case}"),
                        // Another took its path: it stays in the Trash.
                        None => assert!(after(f).trashed_ms.is_some(), "{case}"),
                    }
                }
            }
        }
    }
}

/// An answer is never taken back, so it is recorded only in a write that
/// finds the Files as they were shown.
#[tokio::test]
async fn an_answer_to_what_is_no_longer_so_is_not_recorded() {
    let (a, b) = two().await;
    let (f, g) = found_on_both(&a, &b).await;
    let question = b.catalog.read(ReviewQueue).unwrap().remove(0);
    for since in [
        version(f, NOTES, b"A's notes, edited", 300),
        Fact::FileTrashed { file: f },
        Fact::FileMoved {
            file: g,
            path: "/home/u/later.txt".into(),
        },
    ] {
        let seen = b.catalog.read(OutlookOf(&question)).unwrap();
        b.catalog.record(Origin::User, vec![since]).await.unwrap();
        let answer = b.catalog.answer(question.clone(), seen, Answer::SameFile);
        assert!(!answer.await.unwrap());
        assert_eq!(b.catalog.read(ReviewQueue).unwrap().len(), 1);
    }
    // Nor to one answered meanwhile, though nothing about its Files changed.
    let seen = b.catalog.read(OutlookOf(&question)).unwrap();
    let mine = b
        .catalog
        .answer(question.clone(), seen.clone(), Answer::DifferentFiles);
    assert!(mine.await.unwrap());
    assert_eq!(b.catalog.read(OutlookOf(&question)).unwrap(), seen);
    let late = b.catalog.answer(question, seen, Answer::SameFile);
    assert!(!late.await.unwrap());
}
