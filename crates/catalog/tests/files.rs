use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, FileAt, FileId, FileRecord, Files, FilesFrom, Get,
    LibraryId, Listed, Origin, Place, Summary, VersionId, Versions,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl ManualClock {
    fn set(&self, ms: u64) {
        self.0.store(ms, Ordering::SeqCst);
    }
}

fn catalog() -> (Catalog, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let catalog = Catalog::open(
        Db::Memory,
        LIBRARY,
        DeviceKey::from_bytes(&[7; 32]),
        clock.clone(),
    )
    .unwrap();
    (catalog, clock)
}

fn added(file: FileId, path: &str) -> Fact {
    Fact::FileAdded {
        file,
        path: PathBuf::from(path),
    }
}

fn version(file: FileId, path: &str, version: VersionId, content: &[u8]) -> Fact {
    Fact::VersionAdded {
        file,
        version,
        path: PathBuf::from(path),
        content: content.to_vec(),
        size: content.len() as u64,
        modified_ms: 500,
    }
}

#[tokio::test]
async fn a_file_keeps_its_identity_when_moved() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    catalog
        .record(Origin::User, vec![added(file, "/home/me/notes.txt")])
        .await
        .unwrap();
    catalog
        .record(
            Origin::User,
            vec![Fact::FileMoved {
                file,
                path: PathBuf::from("/home/me/old/notes-2026.txt"),
            }],
        )
        .await
        .unwrap();

    let at = |p: &str| catalog.read(FileAt(PathBuf::from(p))).unwrap();
    assert_eq!(at("/home/me/old/notes-2026.txt"), Some(file));
    assert_eq!(at("/home/me/notes.txt"), None);
    assert_eq!(catalog.read(Summary).unwrap().files, 1);
}

#[tokio::test]
async fn versions_are_listed_oldest_first_with_their_recorded_times() {
    let (catalog, clock) = catalog();
    let file = FileId::new();
    let (first, second) = (VersionId::new(), VersionId::new());
    catalog
        .record(
            Origin::User,
            vec![added(file, "/a"), version(file, "/a", first, b"one")],
        )
        .await
        .unwrap();
    clock.set(2_000);
    catalog
        .record(Origin::User, vec![version(file, "/a", second, b"two")])
        .await
        .unwrap();

    let versions = catalog.read(Versions(file)).unwrap();
    let listed: Vec<_> = versions
        .iter()
        .map(|v| (v.version, v.content.as_slice(), v.recorded_ms))
        .collect();
    assert_eq!(
        listed,
        vec![
            (first, b"one".as_slice(), 1_000),
            (second, b"two".as_slice(), 2_000)
        ]
    );
    assert_eq!((versions[0].size, versions[0].modified_ms), (3, 500));
}

#[tokio::test]
async fn summary_counts_files_and_versions() {
    let (catalog, _) = catalog();
    let (a, b) = (FileId::new(), FileId::new());
    catalog
        .record(
            Origin::User,
            vec![
                added(a, "/a"),
                added(b, "/b"),
                version(a, "/a", VersionId::new(), b"a1"),
                version(a, "/a", VersionId::new(), b"a2"),
                version(b, "/b", VersionId::new(), b"b1"),
            ],
        )
        .await
        .unwrap();
    let summary = catalog.read(Summary).unwrap();
    assert_eq!((summary.files, summary.versions), (2, 3));
}

#[tokio::test]
async fn recording_the_same_version_twice_changes_nothing() {
    let (catalog, clock) = catalog();
    let file = FileId::new();
    let v = VersionId::new();
    let facts = vec![added(file, "/a"), version(file, "/a", v, b"x")];
    catalog.record(Origin::User, facts.clone()).await.unwrap();
    clock.set(9_000);
    catalog.record(Origin::User, facts).await.unwrap();

    let versions = catalog.read(Versions(file)).unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].recorded_ms, 1_000);
    let summary = catalog.read(Summary).unwrap();
    assert_eq!((summary.files, summary.versions), (1, 1));
}

#[tokio::test]
async fn files_and_versions_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let clock: Arc<dyn Clock> = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let file = FileId::new();
    let v = VersionId::new();
    {
        let catalog = Catalog::open(
            Db::File(path.clone()),
            LIBRARY,
            DeviceKey::from_bytes(&[1; 32]),
            clock.clone(),
        )
        .unwrap();
        catalog
            .record(
                Origin::User,
                vec![added(file, "/a"), version(file, "/a", v, b"x")],
            )
            .await
            .unwrap();
    }
    let catalog = Catalog::open(
        Db::File(path),
        LIBRARY,
        DeviceKey::from_bytes(&[1; 32]),
        clock,
    )
    .unwrap();
    assert_eq!(
        catalog.read(FileAt(PathBuf::from("/a"))).unwrap(),
        Some(file)
    );
    let versions = catalog.read(Versions(file)).unwrap();
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![v]
    );
}

#[tokio::test]
async fn a_file_moved_onto_a_held_path_puts_the_other_in_the_trash() {
    let (catalog, _) = catalog();
    let (old, new) = (FileId::new(), FileId::new());
    let kept = VersionId::new();
    catalog
        .record(
            Origin::User,
            vec![
                added(old, "/docs/report.txt"),
                version(old, "/docs/report.txt", kept, b"old"),
                added(new, "/docs/.report.txt.tmp"),
            ],
        )
        .await
        .unwrap();
    // An atomic save: the editor renames its temporary File over the original.
    catalog
        .record(
            Origin::User,
            vec![Fact::FileMoved {
                file: new,
                path: PathBuf::from("/docs/report.txt"),
            }],
        )
        .await
        .unwrap();

    let at = |p: &str| catalog.read(FileAt(PathBuf::from(p))).unwrap();
    assert_eq!(at("/docs/report.txt"), Some(new));
    assert_eq!(at("/docs/.report.txt.tmp"), None);
    let replaced = catalog.read(Get(old)).unwrap().unwrap();
    assert_eq!(replaced.path, Some(PathBuf::from("/docs/report.txt")));
    assert!(replaced.trashed_ms.is_some());
    let versions = catalog.read(Versions(old)).unwrap();
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![kept]
    );
    assert_eq!(catalog.read(Summary).unwrap().files, 2);
}

#[tokio::test]
async fn adding_a_different_file_at_a_held_path_is_refused_and_nothing_is_recorded() {
    let (catalog, _) = catalog();
    let holder = FileId::new();
    catalog
        .record(Origin::User, vec![added(holder, "/a")])
        .await
        .unwrap();
    let refused = catalog
        .record(
            Origin::User,
            vec![added(FileId::new(), "/b"), added(FileId::new(), "/a")],
        )
        .await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("catalog: path /a is held by File {holder}")
    );
    assert_eq!(catalog.read(FileAt(PathBuf::from("/b"))).unwrap(), None);
    assert_eq!(catalog.read(Summary).unwrap().files, 1);
}

#[tokio::test]
async fn moving_an_unknown_file_is_refused() {
    let (catalog, _) = catalog();
    let unknown = FileId::new();
    let refused = catalog
        .record(
            Origin::User,
            vec![Fact::FileMoved {
                file: unknown,
                path: PathBuf::from("/a"),
            }],
        )
        .await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("catalog: no File {unknown}")
    );
    assert_eq!(catalog.read(FileAt(PathBuf::from("/a"))).unwrap(), None);
}

#[tokio::test]
async fn a_version_recorded_again_with_different_content_is_refused() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    let v = VersionId::new();
    catalog
        .record(
            Origin::User,
            vec![added(file, "/a"), version(file, "/a", v, b"x")],
        )
        .await
        .unwrap();
    let refused = catalog
        .record(Origin::User, vec![version(file, "/a", v, b"y")])
        .await;
    assert!(refused.is_err());
    let versions = catalog.read(Versions(file)).unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].content, b"x");
}

#[tokio::test]
async fn paths_are_found_in_their_canonical_form() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    catalog
        .record(Origin::User, vec![added(file, "/home/me/photos/")])
        .await
        .unwrap();
    for p in ["/home/me/photos", "/home/me/photos/", "/home/me/./photos"] {
        assert_eq!(
            catalog.read(FileAt(PathBuf::from(p))).unwrap(),
            Some(file),
            "{p}"
        );
    }
}

#[tokio::test]
async fn a_size_beyond_range_is_refused() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    let refused = catalog
        .record(
            Origin::User,
            vec![
                added(file, "/a"),
                Fact::VersionAdded {
                    file,
                    version: VersionId::new(),
                    path: PathBuf::from("/a"),
                    content: vec![],
                    size: u64::MAX,
                    modified_ms: 0,
                },
            ],
        )
        .await;
    assert!(refused.is_err());
    assert_eq!(catalog.read(Summary).unwrap().files, 0);
}

#[tokio::test]
async fn each_version_keeps_the_name_the_file_had() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    catalog
        .record(
            Origin::User,
            vec![
                added(file, "/a"),
                version(file, "/a", VersionId::new(), b"one"),
            ],
        )
        .await
        .unwrap();
    catalog
        .record(
            Origin::User,
            vec![
                Fact::FileMoved {
                    file,
                    path: PathBuf::from("/b"),
                },
                version(file, "/b/", VersionId::new(), b"two"),
            ],
        )
        .await
        .unwrap();
    let names: Vec<_> = catalog
        .read(Versions(file))
        .unwrap()
        .into_iter()
        .map(|v| v.path)
        .collect();
    assert_eq!(names, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
}

#[tokio::test]
async fn a_clock_going_backwards_does_not_reorder_versions() {
    let (catalog, clock) = catalog();
    let file = FileId::new();
    let (first, second) = (VersionId::new(), VersionId::new());
    clock.set(5_000);
    catalog
        .record(
            Origin::User,
            vec![added(file, "/a"), version(file, "/a", first, b"one")],
        )
        .await
        .unwrap();
    clock.set(1_000);
    catalog
        .record(Origin::User, vec![version(file, "/a", second, b"two")])
        .await
        .unwrap();
    let order: Vec<_> = catalog
        .read(Versions(file))
        .unwrap()
        .into_iter()
        .map(|v| v.version)
        .collect();
    assert_eq!(order, vec![first, second]);
}

#[tokio::test]
async fn adding_a_known_file_at_another_path_is_refused() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    catalog
        .record(Origin::User, vec![added(file, "/a")])
        .await
        .unwrap();
    assert!(
        catalog
            .record(Origin::User, vec![added(file, "/b")])
            .await
            .is_err()
    );
    assert_eq!(
        catalog.read(FileAt(PathBuf::from("/a"))).unwrap(),
        Some(file)
    );
    assert_eq!(catalog.read(FileAt(PathBuf::from("/b"))).unwrap(), None);
}

#[tokio::test]
async fn a_version_recorded_again_with_a_different_modified_time_is_refused() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    let v = VersionId::new();
    let original = version(file, "/a", v, b"x");
    catalog
        .record(Origin::User, vec![added(file, "/a"), original.clone()])
        .await
        .unwrap();
    let Fact::VersionAdded {
        path,
        content,
        size,
        ..
    } = original
    else {
        unreachable!()
    };
    let refused = catalog
        .record(
            Origin::User,
            vec![Fact::VersionAdded {
                file,
                version: v,
                path,
                content,
                size,
                modified_ms: 999,
            }],
        )
        .await;
    assert!(refused.is_err());
    assert_eq!(catalog.read(Versions(file)).unwrap()[0].modified_ms, 500);
}

#[tokio::test]
async fn paths_that_are_empty_relative_or_climb_are_refused() {
    let (catalog, _) = catalog();
    for (path, why) in [
        ("", "path is empty"),
        ("notes.txt", "path notes.txt is not absolute"),
        ("./notes.txt", "path ./notes.txt is not absolute"),
        ("/home/me/../you", "path /home/me/../you contains .."),
    ] {
        let refused = catalog
            .record(Origin::User, vec![added(FileId::new(), path)])
            .await;
        assert_eq!(
            refused.unwrap_err().to_string(),
            format!("catalog: {why}"),
            "{path:?}"
        );
        assert!(
            catalog.read(FileAt(PathBuf::from(path))).is_err(),
            "{path:?}"
        );
    }
    assert_eq!(catalog.read(Summary).unwrap().files, 0);
}

#[tokio::test]
async fn a_dot_segment_anywhere_is_dropped() {
    let (catalog, _) = catalog();
    let file = FileId::new();
    catalog
        .record(Origin::User, vec![added(file, "/./home/./me/.")])
        .await
        .unwrap();
    assert_eq!(
        catalog.read(FileAt(PathBuf::from("/home/me"))).unwrap(),
        Some(file)
    );
}

#[tokio::test]
async fn a_version_of_an_unknown_file_is_refused() {
    let (catalog, _) = catalog();
    let unknown = FileId::new();
    let refused = catalog
        .record(
            Origin::User,
            vec![version(unknown, "/a", VersionId::new(), b"x")],
        )
        .await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("catalog: no File {unknown}")
    );
}

#[tokio::test]
async fn re_adding_a_file_another_replaced_says_to_record_a_move() {
    let (catalog, _) = catalog();
    let (old, new) = (FileId::new(), FileId::new());
    catalog
        .record(Origin::User, vec![added(old, "/a"), added(new, "/a.tmp")])
        .await
        .unwrap();
    catalog
        .record(
            Origin::User,
            vec![Fact::FileMoved {
                file: new,
                path: PathBuf::from("/a"),
            }],
        )
        .await
        .unwrap();
    let refused = catalog.record(Origin::User, vec![added(old, "/b")]).await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("catalog: File {old} is already at /a; record a move to change it")
    );
    assert_eq!(catalog.read(Summary).unwrap().files, 2);
}

#[tokio::test]
async fn a_trashed_file_keeps_its_path_and_versions_until_put_back() {
    let (catalog, clock) = catalog();
    let file = FileId::new();
    catalog
        .record(
            Origin::User,
            vec![
                added(file, "/docs/a.txt"),
                version(file, "/docs/a.txt", VersionId::new(), b"a"),
            ],
        )
        .await
        .unwrap();
    let get = || catalog.read(Get(file)).unwrap().unwrap();
    assert_eq!(
        get(),
        FileRecord {
            path: Some(PathBuf::from("/docs/a.txt")),
            trashed_ms: None,
            held_by: Some(DeviceKey::from_bytes(&[7; 32]).device()),
        }
    );

    clock.set(2_000);
    catalog
        .record(Origin::User, vec![Fact::FileTrashed { file }])
        .await
        .unwrap();
    clock.set(3_000);
    // Trashed again: it keeps the time it first went to the Trash.
    catalog
        .record(Origin::User, vec![Fact::FileTrashed { file }])
        .await
        .unwrap();
    assert_eq!(get().trashed_ms, Some(2_000));
    assert_eq!(
        catalog.read(FileAt(PathBuf::from("/docs/a.txt"))).unwrap(),
        Some(file)
    );
    assert_eq!(catalog.read(Versions(file)).unwrap().len(), 1);
    assert_eq!(catalog.read(Summary).unwrap().files, 1);

    catalog
        .record(Origin::User, vec![Fact::FilePutBack { file }])
        .await
        .unwrap();
    assert_eq!(get().trashed_ms, None);
    // Putting back a File that is not in the Trash changes nothing.
    catalog
        .record(Origin::User, vec![Fact::FilePutBack { file }])
        .await
        .unwrap();
    assert_eq!(get().trashed_ms, None);
}

#[tokio::test]
async fn trashing_an_unknown_file_is_refused_and_get_finds_nothing() {
    let (catalog, _) = catalog();
    let unknown = FileId::new();
    for fact in [
        Fact::FileTrashed { file: unknown },
        Fact::FilePutBack { file: unknown },
    ] {
        let refused = catalog.record(Origin::User, vec![fact]).await;
        assert_eq!(
            refused.unwrap_err().to_string(),
            format!("catalog: no File {unknown}")
        );
    }
    assert_eq!(catalog.read(Get(unknown)).unwrap(), None);
}

#[tokio::test]
async fn files_lists_every_file_at_a_path_and_out_of_the_trash_by_path() {
    let (catalog, _) = catalog();
    let (a, b, trashed, moved_off) = (FileId::new(), FileId::new(), FileId::new(), FileId::new());
    catalog
        .record(
            Origin::User,
            vec![
                added(b, "/docs/b"),
                added(a, "/docs/a"),
                added(trashed, "/docs/t"),
                added(moved_off, "/docs/m"),
                Fact::FileTrashed { file: trashed },
                Fact::FileMoved {
                    file: b,
                    path: "/docs/m".into(),
                },
            ],
        )
        .await
        .unwrap();
    let listed = |file, path: &str| Listed {
        file,
        path: path.into(),
    };
    assert_eq!(
        catalog.read(Files).unwrap(),
        vec![listed(a, "/docs/a"), listed(b, "/docs/m")]
    );
}

/// Where a File stands by its path.
fn place((path, file): (PathBuf, FileId)) -> Place {
    Place {
        at_ms: 0,
        path,
        file,
    }
}

#[tokio::test]
async fn files_from_reads_part_of_files_from_a_place_keeping_those_a_query_fits() {
    let (catalog, _) = catalog();
    let (a, b, c, trashed) = (FileId::new(), FileId::new(), FileId::new(), FileId::new());
    catalog
        .record(
            Origin::User,
            vec![
                added(c, "/docs/Ärger.txt"),
                added(a, "/docs/a.txt"),
                added(b, "/docs/b.md"),
                added(trashed, "/docs/t.txt"),
                Fact::FileTrashed { file: trashed },
            ],
        )
        .await
        .unwrap();
    let from = |after: Option<(PathBuf, FileId)>, query: Option<&str>, most| {
        let listed = catalog.read(FilesFrom {
            after: after.map(place),
            query: query.map(str::to_owned),
            trashed: false,
            newest: false,
            unreached: false,
            most,
            within: usize::MAX,
        });
        (listed.unwrap().files.into_iter())
            .map(|l| l.file)
            .collect::<Vec<_>>()
    };
    assert_eq!(from(None, None, 2), vec![a, b]);
    assert_eq!(from(Some(("/docs/b.md".into(), b)), None, 2), vec![c]);
    // At the same path, only past the File given.
    let before_b = Some(("/docs/b.md".into(), FileId([0; 16])));
    assert_eq!(from(before_b, None, 9), vec![b, c]);
    // Whatever its case, past ASCII too.
    assert_eq!(from(None, Some("äRGER"), 9), vec![c]);
    assert_eq!(from(None, Some(".TXT"), 9), vec![a, c]);
    assert_eq!(from(None, Some(""), 9), vec![a, b, c]);

    // The Trash alone, read the same way.
    let trash = |after: Option<(PathBuf, FileId)>, query: Option<&str>| {
        let listed = catalog.read(FilesFrom {
            after: after.map(place),
            query: query.map(str::to_owned),
            trashed: true,
            newest: false,
            unreached: false,
            most: 9,
            within: usize::MAX,
        });
        (listed.unwrap().files.into_iter())
            .map(|l| l.file)
            .collect::<Vec<_>>()
    };
    assert_eq!(trash(None, Some("DOCS")), vec![trashed]);
    assert_eq!(trash(None, Some("a.txt")), vec![]);
    let there = Some(("/docs/a.txt".into(), a));
    assert_eq!(trash(there, None), vec![trashed]);
    let past = Some(("/docs/t.txt".into(), trashed));
    assert_eq!(trash(past, None), vec![]);
}

#[tokio::test]
async fn files_at_one_path_are_each_read_once_wherever_a_part_ends() {
    let (catalog, _) = catalog();
    let (first, before, after) = (FileId::new(), FileId::new(), FileId::new());
    let (second, third) = (FileId::new(), FileId::new());
    let beside = |file| Fact::FileAddedBeside {
        file,
        path: "/d/m".into(),
        beside: first,
    };
    catalog
        .record(
            Origin::User,
            vec![
                added(after, "/d/z"),
                added(first, "/d/m"),
                added(before, "/d/a"),
                beside(second),
                beside(third),
            ],
        )
        .await
        .unwrap();
    let all = catalog.read(Files).unwrap();
    assert_eq!(all.len(), 5);
    assert_eq!(
        all.iter()
            .filter(|l| l.path.as_path() == std::path::Path::new("/d/m"))
            .count(),
        3
    );
    for most in [1, 2] {
        let mut read: Vec<Listed> = Vec::new();
        loop {
            let after = read.last().map(|l| place((l.path.clone(), l.file)));
            let part = catalog
                .read(FilesFrom {
                    after,
                    query: None,
                    trashed: false,
                    newest: false,
                    unreached: false,
                    most,
                    within: usize::MAX,
                })
                .unwrap()
                .files;
            if part.is_empty() {
                break;
            }
            assert!(part.len() <= most);
            read.extend(part);
        }
        assert_eq!(read, all, "parts of {most}");
    }
}
