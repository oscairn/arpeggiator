// SPDX-License-Identifier: MIT

use arp_core::phrase::Phrase;
use arp_core::record::{recorded_phrase, Convert, RecordedNote, Recorder};

fn note(tick: u32, gate: u32, key: u8, velocity: u8) -> RecordedNote {
    RecordedNote { tick, gate, key, velocity }
}

#[test]
fn captures_from_the_first_key_for_its_length() {
    let mut r = Recorder::default();
    r.arm(1920);
    assert!(!r.advance(5000.0)); // nothing played yet: the clock has not started
    r.key_on(1000.0, 60, 90); // starts the recording at tick 1000
    r.key_on(1000.0, 64, 80);
    r.key_off(1240.0, 60);
    r.key_on(1960.0, 76, 70);
    assert!(!r.advance(2900.0));
    assert!(r.advance(2920.0)); // 1920 ticks after the first key; 64 and 76 still held
    assert!(r.done());
    assert_eq!(r.notes(), [note(0, 240, 60, 90), note(0, 1920, 64, 80), note(960, 960, 76, 70)]);
}

#[test]
fn recorded_phrase_converts_like_the_import_modes() {
    let notes = [
        note(0, 240, 60, 90),
        note(0, 240, 64, 80),
        note(0, 240, 67, 80),
        note(480, 120, 76, 70),
        note(720, 120, 62, 60),
    ];
    let text = |convert| recorded_phrase(&notes, 1920, convert, "Recorded");
    let chord = text(Convert::Chord);
    Phrase::parse(chord.as_bytes()).unwrap();
    assert!(chord.contains("note 480 p1+1 v70 g120"));
    assert!(chord.contains("note 720 r62 v60 g120"));
    assert!(chord.contains("root 60"));
    assert!(text(Convert::Fixed).contains("note 480 k76"));
    let relative = text(Convert::Relative);
    assert!(relative.contains("note 0 r64"));
    Phrase::parse(relative.as_bytes()).unwrap();
}

#[test]
fn non_finite_and_backward_ticks_do_not_poison_or_finish_recording() {
    let mut r = Recorder::default();
    r.arm(1920);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        r.key_on(bad, 60, 100);
        r.key_off(bad, 60);
        assert!(!r.advance(bad));
    }
    assert!(r.notes().is_empty());
    assert!(!r.done());

    r.key_on(1000.0, 60, 100);
    r.key_on(500.0, 64, 90); // backward tick ignored
    r.key_off(f64::NAN, 60);
    assert!(!r.advance(f64::NAN));
    assert!(!r.done());
    assert!(r.advance(2920.0));
    assert!(r.done());
    assert_eq!(r.notes(), [note(0, 1920, 60, 100)]);
}
