// SPDX-License-Identifier: MIT
//! The audio thread neither allocates nor frees: through phrases taken and replaced, every kind of input, a phrase
//! pushed in, a recording, a reset and an idle block.

mod common;

use common::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    /// Calls of the allocator, while counting.
    static CALLS: Cell<Option<u64>> = const { Cell::new(None) };
}

struct CountingAlloc;

fn count() {
    let _ = CALLS.try_with(|calls| calls.set(calls.get().map(|n| n + 1)));
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

/// The allocator calls of `run` on this thread.
fn calls(run: impl FnOnce()) -> u64 {
    CALLS.set(Some(0));
    run();
    CALLS.take().unwrap()
}

#[test]
fn the_counter_counts() {
    assert_eq!(calls(|| drop(std::hint::black_box(Box::new(1)))), 2);
}

#[test]
fn processing_never_allocates() {
    // Enough events that a sort with a buffer would allocate.
    let controllers: String = (0..400).map(|i| format!("  cc {i} 1 {}\n", i % 128)).collect();
    let busy = format!(
        "oscairn-phrase 1\nlength 480\nsfx 100 110 1 127 50\ntrack\n  select updown\n  octaves 3\n  keys template+held\n  \
         template 60 c64 a36\n  note 0 p0 v90 g70\n  note 90 p1 v80 g200\nend\ntrack\n  select style\n  \
         note 0 k64 v100 g30\nend\ntrack\n  accent\n  note 0 p0 v100 g30\nend\ntrack\n{controllers}end\n"
    );
    let p = playing(&busy, Offers { beat: true, harmony: true, ..Offers::default() });
    let yamaha_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../Models/yamaha/Yamaha Montage.oarp-model/model.json");
    let yamaha_item = make_item("org.oscairn.arpeggiator.model", 1, "org.oscairn.arpeggiator.yamaha", "", &yamaha_path);
    let mut out = Output::default();
    let mut total = 0;
    for block in 0..2000u32 {
        // The main thread's part, not counted: new phrases, model swaps, and the replaced ones freed.
        if block % 100 == 50 {
            assert!(p.load(state(if block % 200 == 50 { UP } else { &busy })));
            let item = (block % 200 == 50).then_some(&yamaha_item);
            p.set_item("model", "org.oscairn.arpeggiator.model", item).unwrap();
        }
        if block % 100 == 60 {
            p.main_thread();
        }
        let key = 48 + (block / 8 % 24) as i16;
        let mut events = vec![beat(f64::from(block) / 90.0, 120.0)];
        match block % 40 {
            0 | 8 | 16 => events.push(on(key, block as i32)),
            12 => events.push(off(key - 1, block as i32 - 12)),
            20 => events.push(harmony(&[48, 52, 55, 58])),
            22 => events.push(midi(0xB0, 64, if block % 80 == 22 { 127 } else { 0 })),
            24 => events.push(expression(6, block as i32 - 8, key, 0.4)),
            26 => events.push(param(6 + block / 40 % 10, f64::from(block / 40 % 3))),
            28 => events.push(push(1, UP)),
            30 => events.push(midi(0xB0, if block % 120 == 30 { 120 } else { 123 }, 0)),
            32 => events.push(param(1, 1.0)),
            34 => events.push(midi(0xE0, 0, 70)),
            _ => {}
        }
        if block == 500 {
            events.push(param(45, 1.0)); // a recording, finished within the run
        }
        let headers = event_headers(&mut events);
        let transport =
            Transport { playing: block % 300 > 100, beats: Some(f64::from(block) / 90.0), tempo: Some(120.0) };
        total += calls(|| {
            p.process_headers(&mut out, 256, Some(transport), &headers);
            if block % 700 == 699 {
                p.reset();
            }
        });
    }
    assert_eq!(total, 0);
    assert!(out.ons().len() > 100, "{}", out.ons().len());
    assert!(out.events.iter().any(|e| matches!(e.1, Sent::Param { id: 45, .. })), "no recording finished");
}
