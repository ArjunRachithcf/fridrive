//! What was recorded in the Library, day by day (`Activity`, #379).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Activity, Catalog, Clock, Db, DeviceKey, Done, Fact, FileId, LibraryId, Origin, VersionId,
};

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
    let clock = Arc::new(ManualClock(AtomicU64::new(0)));
    let library = LibraryId([3; 16]);
    let catalog = Catalog::open(
        Db::Memory,
        library,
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

impl Device {
    async fn at(&self, ms: u64, facts: Vec<Fact>) {
        self.clock.0.store(ms, Ordering::SeqCst);
        self.catalog.record(Origin::User, facts).await.unwrap();
    }

    fn since(&self, starts: &[u64]) -> (Done, Vec<Done>) {
        let starts = starts.to_vec();
        let done = self.catalog.read(Activity { starts }).unwrap();
        (done.all, done.spans)
    }
}

fn saved(file: FileId, path: &str) -> Fact {
    let version = VersionId::new();
    Fact::VersionAdded {
        file,
        version,
        path: path.into(),
        content: version.0.to_vec(),
        size: 1,
        modified_ms: 1,
    }
}

fn added(file: FileId, path: &str) -> Vec<Fact> {
    vec![
        Fact::FileAdded {
            file,
            path: path.into(),
        },
        saved(file, path),
    ]
}

#[tokio::test]
async fn each_day_says_what_was_kept_of_which_files_and_where() {
    let d = device(1);
    let [plan, a, b] = [FileId::new(), FileId::new(), FileId::new()];
    // Before what is asked about.
    d.at(50, added(plan, "/l/work/plan.odt")).await;
    // The first day: one File, saved twice.
    d.at(100, vec![saved(plan, "/l/work/plan.odt")]).await;
    d.at(199, vec![saved(plan, "/l/work/plan.odt")]).await;
    // The second: nothing. The third: two added, one in a folder below.
    d.at(300, added(a, "/l/pictures/a.jpg")).await;
    d.at(301, added(b, "/l/pictures/walk/b.jpg")).await;
    // The fourth: one deleted.
    d.at(400, vec![Fact::FileTrashed { file: a }]).await;

    let (all, days) = d.since(&[100, 200, 300, 400]);
    let me = Some(d.key.device());
    let on = |from_ms, versions, files, added, trashed, path: Option<&str>, device| Done {
        from_ms,
        versions,
        files,
        added,
        trashed,
        path: path.map(|p| Path::new(p).to_owned()),
        device,
    };
    assert_eq!(all, on(100, 4, 3, 2, 1, Some("/l"), me));
    assert_eq!(
        days,
        [
            on(100, 2, 1, 0, 0, Some("/l/work/plan.odt"), me),
            on(200, 0, 0, 0, 0, None, None),
            on(300, 2, 2, 2, 0, Some("/l/pictures"), me),
            on(400, 0, 0, 0, 1, Some("/l/pictures/a.jpg"), None),
        ]
    );
    assert_eq!(d.since(&[]), (Done::default(), vec![]));
}

#[tokio::test]
async fn versions_of_two_devices_name_neither_and_a_file_is_where_it_is_now() {
    let (x, y) = (device(1), device(2));
    let approve = |d: &Device| Fact::DeviceApproved {
        device: d.key.device(),
    };
    x.at(1, vec![approve(&x), approve(&y)]).await;
    y.at(1, vec![approve(&x)]).await;
    let file = FileId::new();
    x.at(100, added(file, "/l/a.txt")).await;
    let send = async |from: &Device, to: &Device| {
        let batch = from
            .catalog
            .ops_after(&to.catalog.frontier().unwrap())
            .unwrap();
        assert_eq!(to.catalog.merge(batch).await.unwrap().held_back, vec![]);
    };
    send(&x, &y).await;
    y.at(110, vec![saved(file, "/l/a.txt")]).await;
    y.at(
        120,
        vec![Fact::FileMoved {
            file,
            path: "/l/b.txt".into(),
        }],
    )
    .await;
    send(&y, &x).await;
    let (all, _) = x.since(&[100]);
    assert_eq!((all.versions, all.files, all.added), (2, 1, 1));
    assert_eq!(all.path.as_deref(), Some(Path::new("/l/b.txt")));
    assert_eq!(all.device, None);
}
