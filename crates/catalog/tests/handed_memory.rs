//! What a removed Device sends makes the Catalog keep no more in memory than
//! it holds changes for (ADR 0010). On its own, as it counts every byte this
//! program has in use.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fridrive_catalog::{
    Catalog, Db, DeviceKey, Fact, FileId, LibraryId, OpBatch, Origin, SystemClock,
};

static IN_USE: AtomicUsize = AtomicUsize::new(0);

struct Counting;

// SAFETY: hands every call on to the system's allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        IN_USE.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

fn device(n: u8) -> (Catalog, DeviceKey) {
    let key = || DeviceKey::from_bytes(&[n; 32]);
    let library = LibraryId([3; 16]);
    let catalog = Catalog::open(Db::Memory, library, key(), Arc::new(SystemClock));
    (catalog.unwrap(), key())
}

/// `one` change, as bytes, over and over, each as if by another Device that
/// does not exist: `count` of them, from the one numbered `first`.
fn made_up(one: &[u8], first: u64, count: u64) -> OpBatch {
    let mut bytes = count.to_le_bytes().to_vec();
    for n in first..first + count {
        let mut op = one[8..].to_vec();
        op[..32].fill(0);
        op[..8].copy_from_slice(&n.to_be_bytes());
        bytes.extend(op);
    }
    OpBatch::from_bytes(&bytes).unwrap()
}

#[tokio::test]
async fn devices_a_removed_one_makes_up_leave_nothing_behind() {
    let (a, _) = device(1);
    let removed = [2, 3].map(|n| device(n).1.device());
    for device in removed {
        let facts = [
            Fact::DeviceApproved { device },
            Fact::DeviceRemoved { device },
        ];
        a.record(Origin::User, facts.to_vec()).await.unwrap();
    }
    let (stranger, _) = device(4);
    let added = Fact::FileAdded {
        file: FileId::new(),
        path: PathBuf::from("/l/a"),
    };
    stranger.record(Origin::User, vec![added]).await.unwrap();
    let one = stranger.ops_after(&Default::default()).unwrap().to_bytes();

    let mut after = Vec::new();
    for round in 0..6 {
        for (i, asker) in removed.into_iter().enumerate() {
            let first = 1 + (2 * round + i as u64) * 1000;
            let sent = made_up(&one, first, 1000);
            let report = a.merge_from_removed(asker, sent).await.unwrap();
            assert_eq!((report.added, report.forged), (0, 1000));
        }
        after.push(IN_USE.load(Ordering::Relaxed));
    }
    // 10,000 more made-up Devices, each of at least the 32 bytes of its key.
    let grew = after[5].saturating_sub(after[0]);
    assert!(grew < 32_000, "{grew} bytes more: {after:?}");
}
