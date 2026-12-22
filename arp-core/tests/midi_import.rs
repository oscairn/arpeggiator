// SPDX-License-Identifier: MIT

use arp_core::midi_import::{import_midi, ImportOptions};
use arp_core::phrase::Phrase;
use arp_core::record::Convert;

fn variable(out: &mut Vec<u8>, value: u32) {
    for shift in (0..4).rev().map(|n| n * 7) {
        if shift == 0 {
            out.push((value & 0x7F) as u8);
        } else if value >> shift != 0 {
            out.push((value >> shift & 0x7F) as u8 | 0x80);
        }
    }
}

/// A format 0 file at 96 ticks per quarter: events are (tick, bytes) in order.
fn midi_file(events: &[(u32, &[u8])]) -> Vec<u8> {
    let mut body = vec![];
    let mut last = 0;
    for (tick, bytes) in events {
        variable(&mut body, tick - last);
        last = *tick;
        body.extend_from_slice(bytes);
    }
    body.extend([0, 0xFF, 0x2F, 0]);
    let mut file = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk".to_vec();
    file.extend((body.len() as u32).to_be_bytes());
    file.extend(body);
    file
}

/// The same clip as tools/test_midi_to_phrase.py: a C major triad at tick 0, then E5 and F4 against it.
fn clip() -> Vec<u8> {
    midi_file(&[
        (0, &[0x90, 60, 100]),
        (0, &[0x90, 64, 100]),
        (0, &[0x90, 67, 100]),
        (48, &[0x80, 60, 0]),
        (48, &[0x80, 64, 0]),
        (48, &[0x80, 67, 0]),
        (96, &[0x90, 76, 80]),
        (120, &[0x80, 76, 0]),
        (144, &[0x90, 65, 80]),
        (168, &[0x90, 65, 0]),
        (168, &[0xB0, 74, 32]),
        (180, &[0xE0, 0, 64]),
    ])
}

fn has(text: &str, line: &str) -> bool {
    text.lines().any(|l| l == line)
}

#[test]
fn chord_mode_matches_the_python_tool() {
    let text = import_midi(&clip(), &ImportOptions { name: "t".into(), ..ImportOptions::default() }).unwrap();
    assert!(text.starts_with("oscairn-phrase 1\n") && text.ends_with("end\n"));
    for line in [
        "length 1920",
        "  note 0 p0 v100 g240",    // gate scaled 96 -> 480 per quarter
        "  note 480 p1+1 v80 g120", // E5 is position 1 an octave up
        "  note 720 r65 v80 g120",  // F is not a chord tone
        "  cc 840 74 32",
        "  bend 900 0",
    ] {
        assert!(has(&text, line), "{line}\n{text}");
    }
    Phrase::parse(text.as_bytes()).unwrap();
}

#[test]
fn modes_bars_and_a_chord_given() {
    let import = |options| import_midi(&clip(), &options).unwrap();
    let default = ImportOptions::default;
    let fixed = import(ImportOptions { convert: Convert::Fixed, ..default() });
    assert!(has(&fixed, "  note 480 k76 v80 g120"));
    assert!(has(&fixed, "  root 60"));
    assert!(has(&import(ImportOptions { bars: 2, ..default() }), "length 3840"));
    // The clip was played against a chord that already has its octave.
    let octave = import(ImportOptions { chord: vec![60, 64, 67, 72], ..default() });
    assert!(has(&octave, "  note 0 p0 v100 g240"));
    let other = import(ImportOptions { chord: vec![64], ..default() });
    assert!(has(&other, "  note 0 r60 v100 g240")); // not in this chord
}

#[test]
fn refuses_what_it_cannot_read() {
    let import = |data: &[u8]| import_midi(data, &ImportOptions::default());
    assert!(import(b"RIFF\0\0\0\0\0\0\0\0\0\0").is_err());
    let mut smpte = clip();
    smpte[12] = 0xE7; // negative frames per second
    assert!(import(&smpte).unwrap_err().contains("SMPTE"));
    // Every truncation is refused or imported, never a panic.
    for cut in 0..clip().len() {
        let _ = import(&clip()[..cut]);
    }
    assert!(import(&midi_file(&[])).unwrap_err().contains("no notes"));
    assert!(import(&clip()[..30]).is_err());
}
