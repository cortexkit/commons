//! Reads copy a stored value at most once, and never one the reader ignores.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use cortexkit_role_llm_runner::live::{LiveEvent, TextDelta};
use cortexkit_role_llm_runner::read::descriptors::{
    describe, media_refs, Payload, Reference, DESCRIPTOR_MESSAGE_MAX,
};
use cortexkit_role_llm_runner::subscribe::SubscribeEvent;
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
fn describing_a_message_copies_it_once_and_encodes_nothing_to_measure_it() {
    let text = "x".repeat(250 * 1024);
    let inline = json!({"content": vec![json!({"type":"text","text":text}); 20]});
    let payloads: Vec<_> = (0..20)
        .map(|index| Payload {
            pointer: format!("/content/{index}"),
            reference: Reference::text(Some(index.to_string()), &text),
            required: false,
        })
        .collect();
    let copy = 20 * text.len();
    let allocated = bytes_allocated_in(|| {
        describe(&inline, &payloads, DESCRIPTOR_MESSAGE_MAX).unwrap();
    });
    // Eight parts become references that repeat the first 4 KiB of their text.
    assert!(allocated < copy + 4 * SMALL, "{allocated} bytes");
}

#[test]
fn replacing_media_measures_nothing() {
    let data = "A".repeat(1024 * 1024);
    let inline = json!({"content": [{"type":"image","data":data}]});
    let payloads = [Payload {
        pointer: "/content/0".into(),
        reference: Reference::media(None, "image", "image/png", &[1, 2, 3], None),
        required: true,
    }];
    let allocated = bytes_allocated_in(|| {
        media_refs(&inline, &payloads).unwrap();
    });
    assert!(allocated < data.len() + SMALL, "{allocated} bytes");
}

#[test]
fn reading_an_event_copies_no_member_it_ignores() {
    let frame: SubscribeEvent = serde_json::from_value(json!({
        "kind": "display",
        "event": {"type": "text_delta", "delta": "hi", "mid": "m1", "part": "p1",
            "future": ["x".repeat(1024 * 1024)]}
    }))
    .unwrap();
    let allocated = bytes_allocated_in(|| {
        assert_eq!(
            frame.live_event(),
            Some(LiveEvent::TextDelta(TextDelta::new("", "hi", "m1", "p1")))
        );
    });
    assert!(allocated < SMALL, "{allocated} bytes");
}
