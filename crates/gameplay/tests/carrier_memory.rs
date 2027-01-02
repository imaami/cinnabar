//! How much memory the block tables keep for as long as the game runs.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use gameplay::movement::PhysicsCollisionRegistries;

/// Counts the bytes in use.
struct InUse;

static BYTES: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: InUse = InUse;

// SAFETY: the system allocator does all the work.
unsafe impl GlobalAlloc for InUse {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's layout is passed on as it is.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `alloc` got the block from the same allocator with the same layout.
        unsafe { System.dealloc(pointer, layout) }
    }
}

/// Most states look and behave like others. With a copy of its own for each, the tables would take
/// several times as much, which a console with 471 MiB and no swap cannot spare.
#[test]
fn block_tables_share_what_their_states_have_in_common() {
    let load = || {
        PhysicsCollisionRegistries::bind_coherent_assets(
            assets::pinned_block_registry_bytes(),
            include_bytes!("../../assets/data/block-physics-v2259.bin"),
            Path::new("installed/physics/block-physics.bin"),
            Path::new("installed/assets/world.mcbea"),
            assets::active_content_registry_protocol(),
        )
        .unwrap()
    };
    // The first time also prepares what the whole program shares.
    drop(load());
    let before = BYTES.load(Ordering::Relaxed);
    let tables = load();
    let kept = BYTES.load(Ordering::Relaxed) - before;
    let each = kept / tables.available_record_count();
    assert!(each < 600, "{each} bytes for each state");
}
