// SPDX-License-Identifier: MIT
//! Record mode: played notes captured on the audio thread, turned into a phrase on the main thread.

use crate::fixed::FixedVec;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

pub const MAX_RECORDED: usize = 2048;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordedNote {
    pub tick: u32,
    pub gate: u32,
    pub key: u8,
    pub velocity: u8,
}

/// How a recorded or imported note names its key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Convert {
    /// Every note keeps its key (k).
    Fixed,
    /// Every note follows the lowest held key (r).
    Relative,
    /// Notes of the chord become positions (p), others follow the lowest key.
    #[default]
    Chord,
}

/// The source of a note at `key`, given the chord it was played against in pitch order.
pub(crate) fn source(key: u8, convert: Convert, chord: &[u8], max_octaves: i32) -> String {
    let mut out = String::new();
    let position = chord.iter().position(|c| c % 12 == key % 12).filter(|_| convert == Convert::Chord);
    // Writing into a String cannot fail.
    let _ = match (convert, position) {
        (Convert::Fixed, _) => write!(out, "k{key}"),
        (_, None) => write!(out, "r{key}"),
        (_, Some(position)) => {
            // The same pitch class: an exact multiple.
            match ((i32::from(key) - i32::from(chord[position])) / 12).clamp(-max_octaves, max_octaves) {
                0 => write!(out, "p{position}"),
                octave => write!(out, "p{position}{octave:+}"),
            }
        }
    };
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Idle,
    Armed,
    /// Since the first key.
    Capturing,
    Done,
}

/// Capture on the audio thread: fixed storage, no allocation. Its clock runs at 480 ticks per quarter; the first
/// key-on starts the recording at 0.
#[derive(Clone, Debug)]
pub struct Recorder {
    notes: FixedVec<RecordedNote, MAX_RECORDED>,
    /// The sounding note per key.
    open: [Option<u16>; 128],
    length: u32,
    origin: f64,
    stage: Stage,
}

impl Default for Recorder {
    fn default() -> Self {
        Self { notes: FixedVec::default(), open: [None; 128], length: 1920, origin: 0.0, stage: Stage::Idle }
    }
}

impl Recorder {
    pub fn arm(&mut self, length: u32) {
        self.notes.clear();
        self.open = [None; 128];
        self.length = length;
        self.stage = Stage::Armed;
    }

    pub fn done(&self) -> bool {
        self.stage == Stage::Done
    }

    pub fn notes(&self) -> &[RecordedNote] {
        &self.notes
    }

    pub fn length(&self) -> u32 {
        self.length
    }

    pub fn key_on(&mut self, tick: f64, key: u8, velocity: u8) {
        if !tick.is_finite() {
            return;
        }
        if self.stage == Stage::Armed {
            self.stage = Stage::Capturing;
            self.origin = tick;
        }
        let at = tick - self.origin;
        if self.stage != Stage::Capturing
            || key > 127
            || at < 0.0
            || at >= f64::from(self.length)
            || self.notes.is_full()
        {
            return;
        }
        self.key_off(tick, key);
        self.open[usize::from(key)] = Some(self.notes.len() as u16);
        self.notes.push(RecordedNote { tick: at as u32, gate: 0, key, velocity: velocity.clamp(1, 127) });
    }

    pub fn key_off(&mut self, tick: f64, key: u8) {
        if self.stage != Stage::Capturing || !tick.is_finite() {
            return;
        }
        let Some(open) = self.open.get_mut(usize::from(key)).and_then(Option::take) else {
            return;
        };
        let note = &mut self.notes[usize::from(open)];
        let end = (tick - self.origin).min(f64::from(self.length));
        note.gate = (end - f64::from(note.tick)).max(1.0) as u32;
    }

    /// Advances the clock; true when the recording just finished. Keys still held then last to its end.
    pub fn advance(&mut self, tick: f64) -> bool {
        if self.stage != Stage::Capturing || !tick.is_finite() || tick - self.origin < f64::from(self.length) {
            return false;
        }
        let end = self.origin + f64::from(self.length);
        for key in 0..128 {
            self.key_off(end, key);
        }
        self.stage = Stage::Done;
        true
    }
}

/// The phrase text for recorded notes (main thread).
pub fn recorded_phrase(notes: &[RecordedNote], length: u32, convert: Convert, name: &str) -> String {
    let mut notes = Vec::from(notes);
    notes.sort_by_key(|n| (n.tick, n.key));
    // The chord: the notes that start within 30 ticks of the first.
    let start = notes.first().map_or(0, |n| n.tick);
    let mut chord: Vec<u8> = notes.iter().filter(|n| n.tick <= start + 30).map(|n| n.key).collect();
    chord.sort_unstable();
    let root = chord.first().copied().unwrap_or(60);
    chord.truncate(16); // the positions a phrase can name
    let mut out = header(name, length, root.into());
    for n in &notes {
        let source = source(n.key, convert, &chord, 10);
        let _ = writeln!(out, "  note {} {source} v{} g{}", n.tick, n.velocity, n.gate.max(1));
    }
    out + "end\n"
}

/// The start of a phrase of one index track at 480 ticks per quarter in 4/4.
pub(crate) fn header(name: &str, length: u32, root: i32) -> String {
    alloc::format!(
        "oscairn-phrase 1\nname \"{name}\"\nppq 480\nlength {length}\nmeter 4 4\ntrack\n  select index\n  root {root}\n"
    )
}
