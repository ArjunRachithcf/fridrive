use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_catalog::{
    Catalog, Clock, Db, DeviceKey, Fact, Frontier, LibraryId, Origin, Summary, SummaryOutput,
};

const LIBRARY: LibraryId = LibraryId([3; 16]);

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn catalog() -> (Catalog, DeviceKey) {
    let key = DeviceKey::from_bytes(&[7; 32]);
    let same = DeviceKey::from_bytes(&[7; 32]);
    let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
    (
        Catalog::open(Db::Memory, LIBRARY, key, clock).unwrap(),
        same,
    )
}

#[test]
fn a_new_catalog_is_empty() {
    let (catalog, _) = catalog();
    assert_eq!(
        catalog.read(Summary).unwrap(),
        SummaryOutput {
            devices: 0,
            files: 0,
            versions: 0
        }
    );
}

#[tokio::test]
async fn an_approved_device_is_counted_once() {
    let (catalog, key) = catalog();
    let fact = Fact::DeviceApproved {
        device: key.device(),
    };
    catalog
        .record(Origin::User, vec![fact.clone()])
        .await
        .unwrap();
    catalog.record(Origin::User, vec![fact]).await.unwrap();
    assert_eq!(catalog.read(Summary).unwrap().devices, 1);
}

#[tokio::test]
async fn records_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    let clock: Arc<dyn Clock> = Arc::new(ManualClock(AtomicU64::new(1_000)));
    let key = DeviceKey::from_bytes(&[1; 32]);
    let device = key.device();
    {
        let catalog = Catalog::open(Db::File(path.clone()), LIBRARY, key, clock.clone()).unwrap();
        catalog
            .record(Origin::User, vec![Fact::DeviceApproved { device }])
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
    assert_eq!(catalog.read(Summary).unwrap().devices, 1);
}

#[tokio::test]
async fn the_device_that_made_a_library_is_its_founder() {
    let open = |n: u8| {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000)));
        let key = DeviceKey::from_bytes(&[n; 32]);
        (
            Catalog::open(Db::Memory, LIBRARY, key, clock).unwrap(),
            DeviceKey::from_bytes(&[n; 32]).device(),
        )
    };
    let ((made, founder), (joined, joiner)) = (open(1), open(2));
    made.record(Origin::User, vec![Fact::DeviceApproved { device: founder }])
        .await
        .unwrap();
    made.record(Origin::User, vec![Fact::DeviceApproved { device: joiner }])
        .await
        .unwrap();
    // A Device that joined approves the one that let it in first.
    joined
        .record(Origin::User, vec![Fact::DeviceApproved { device: founder }])
        .await
        .unwrap();
    joined
        .merge(made.ops_after(&Frontier::default()).unwrap())
        .await
        .unwrap();
    let all = joined.ops_after(&Frontier::default()).unwrap();
    assert_eq!(all.founders(LIBRARY), vec![founder]);
    // Only for the Library it was signed for.
    assert!(all.founders(LibraryId([4; 16])).is_empty());
}
