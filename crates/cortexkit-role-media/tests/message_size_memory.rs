//! Checking a message's size counts its encoding without building it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use cortexkit_role_media::objects::check_message_budget;
use cortexkit_role_media::MESSAGE_MAX;
use serde_json::json;

/// The system allocator, counting the bytes each thread asks for.
struct Counting;

#[global_allocator]
static ALLOC: Counting = Counting;

thread_local! {
    static ALLOCATED: Cell<usize> = const { Cell::new(0) };
}

fn counted(bytes: usize) {
    let _ = ALLOCATED.try_with(|total| total.set(total.get() + bytes));
}

// SAFETY: every call is forwarded to `System` with the same arguments; the
// counting touches only a thread-local cell and never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        counted(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        counted(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        counted(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

fn bytes_allocated_in(f: impl FnOnce()) -> usize {
    let before = ALLOCATED.with(Cell::get);
    f();
    ALLOCATED.with(Cell::get) - before
}

/// Far less than any copy of the large values below.
const SMALL: usize = 64 * 1024;

#[test]
fn checking_a_message_size_keeps_no_encoded_copy() {
    // Two UTF-8 bytes and a two-byte escape for each repeated character pair.
    let near = json!("é\n".repeat(MESSAGE_MAX / 4 - 1));
    let over = json!("é\n".repeat(MESSAGE_MAX / 4));
    let allocated = bytes_allocated_in(|| {
        assert!(check_message_budget(&near).is_ok());
        assert!(check_message_budget(&over).is_err());
    });
    assert!(allocated < SMALL, "{allocated} bytes");
}
