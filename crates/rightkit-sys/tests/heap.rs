use std::alloc::{GlobalAlloc, Layout};

use rightkit_sys::heap::{TaggedHeap, enter, usage};

fn held(tag: u8) -> (u64, u64) {
    usage()
        .and_then(|all| all.into_iter().find(|(t, _, _)| *t == tag))
        .map_or((0, 0), |(_, bytes, blocks)| (bytes, blocks))
}

#[test]
fn a_block_stays_charged_to_the_area_that_allocated_it() {
    assert!(usage().is_none(), "nothing counted yet reads as unknown");
    let small = Layout::from_size_align(100, 16).expect("layout");
    let large = Layout::from_size_align(300, 16).expect("layout");
    let allocating = enter(3);
    // SAFETY: the layout is not empty.
    let block = unsafe { TaggedHeap.alloc(small) };
    assert!(!block.is_null());
    drop(allocating);
    let _other = enter(5);
    assert_eq!(held(3), (100, 1));
    // SAFETY: `block` came from this allocator with `small`.
    let block = unsafe { TaggedHeap.realloc(block, small, 300) };
    assert!(!block.is_null());
    assert_eq!((held(3), held(5)), ((300, 1), (0, 0)));
    // SAFETY: `block` now has the layout `large`.
    unsafe { TaggedHeap.dealloc(block, large) };
    assert_eq!((held(3), held(5)), ((0, 0), (0, 0)));
}
