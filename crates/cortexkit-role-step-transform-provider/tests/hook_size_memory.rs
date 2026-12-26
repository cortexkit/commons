//! Checking a hook request's size counts its encoding without building it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use cortexkit_role_step_transform_provider::hook::{
    HookCall, HookProblem, Subject, DEFAULT_HOOK_CAP_BYTES,
};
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
fn checking_a_hook_size_keeps_no_encoded_copy() {
    let call = HookCall::new(Subject::PreUser {
        blocks: vec![],
        mark: None,
        delivery: None,
        at_ms: None,
    })
    .with_subject_identity("m0", 1)
    .with_message(json!("é\n".repeat(500_000)));
    let allocated = bytes_allocated_in(|| {
        assert_eq!(call.check_message_size(DEFAULT_HOOK_CAP_BYTES), Ok(()));
        assert_eq!(
            call.check_message_size(2_000_000),
            Err(HookProblem::RequestTooLarge)
        );
    });
    assert!(allocated < SMALL, "{allocated} bytes");
}
