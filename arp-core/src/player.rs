// SPDX-License-Identifier: MIT
//! The phrase player: held keys in, timed notes and controllers out. Real-time safe: fixed storage, no allocation,
//! locks or I/O. Deterministic for a given input, clock and seed.
//!
//! A [`Player`] holds the phrases and the state between blocks. [`Player::begin`] opens a [`Block`], which takes the
//! block's input in frame order, sends output to a [`Sink`] and is closed with [`Block::end`].

use crate::fixed::FixedVec;
use crate::model::ArpModel;
use crate::phrase::{
    Event, EventKind, Keys, Phrase, Select, Source, StyleRule, Track, ANY_COUNT, MAX_EVENTS, MAX_TEMPLATE, MAX_TRACKS,
};
use crate::style_tables::{style_change, Kind};
use alloc::boxed::Box;
use core::ops::Deref;

pub const SLOTS: usize = 8;
pub const MAX_HELD: usize = 32;
pub const MAX_SOUNDING: usize = 256;
pub const MAX_LIST: usize = MAX_TEMPLATE + MAX_HELD;
/// Output events one block may carry (note-offs of sounding notes included: generation stops while events sent plus
/// notes sounding would pass it); two arpeggiators can feed one instrument.
pub const MAX_BLOCK_EVENTS: usize = 128;
/// The tempo range the clock runs in.
pub const MIN_TEMPO: f64 = 20.0;
pub const MAX_TEMPO: f64 = 999.0;
/// Moments (note ends, event ticks, pass ends) a block handles at most; past that the arpeggio stops rather than hold
/// up the audio thread.
pub const MAX_STEPS: u32 = 1 << 16;
/// Unit Multiply steps; the clock runs at 12 / `UNIT_TWELFTHS[i]` of the phrase's own speed.
pub const UNIT_PERCENT: [i32; 10] = [50, 66, 75, 100, 133, 150, 200, 266, 300, 400];
pub const UNIT_TWELFTHS: [i32; 10] = [6, 8, 9, 12, 16, 18, 24, 32, 36, 48];

/// A host tempo as the clock uses it: 120 for zero, negative or non-finite, else clamped to the range.
pub fn clean_tempo(tempo: f64) -> f64 {
    if tempo > 0.0 && tempo.is_finite() {
        tempo.clamp(MIN_TEMPO, MAX_TEMPO)
    } else {
        120.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldMode {
    SyncOff,
    Off,
    On,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMode {
    Sort,
    Thru,
    Direct,
    SortDirect,
    ThruDirect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VelocityMode {
    Original,
    Thru,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerMode {
    Gate,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeTiming {
    Realtime,
    Measure,
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub on: bool,
    pub hold: HoldMode,
    pub key_mode: KeyMode,
    pub velocity_mode: VelocityMode,
    pub trigger: TriggerMode,
    pub change_timing: ChangeTiming,
    pub looped: bool,
    /// Played keys never sound themselves.
    pub play_only: bool,
    /// Index into [`UNIT_PERCENT`]; 3 = 100 %.
    pub unit: usize,
    /// Grid at 480 per quarter: 60, 80, 120, 160, 240, 320, 480.
    pub quantize_ticks: i32,
    /// Percent.
    pub quantize_strength: i32,
    /// Ticks at 480 per quarter, -240..240 (a part's -120..120 plus a Common offset).
    pub swing: i32,
    /// Percent 0..200.
    pub velocity_rate: i32,
    pub gate_rate: i32,
    /// -3..3
    pub octave_range: i32,
    /// -10..10
    pub output_octave: i32,
    /// low > high: the keys outside (high, low).
    pub note_low: i32,
    pub note_high: i32,
    pub velocity_low: i32,
    pub velocity_high: i32,
    /// 0 off, else 1..127.
    pub accent_threshold: i32,
    pub accent_quantize: bool,
    pub random_sfx: bool,
    /// -64..63
    pub sfx_velocity_offset: i32,
    /// SFX take the released key's velocity instead of a random one.
    pub sfx_key_velocity: bool,
    pub fixed_sd_bd: bool,
    /// Ticks at 480 per quarter, 0 = start at the key.
    pub sync_quantize: i32,
    /// The selected phrase, 0..7.
    pub slot: usize,
    /// Percent -100..100.
    pub slot_velocity_offset: [i32; SLOTS],
    pub slot_gate_offset: [i32; SLOTS],
    /// Chord Source Harmony: the phrase plays on the host's chord ([`Block::set_harmony`]) instead of the held keys;
    /// the held keys still start, hold and stop it.
    pub harmony_chord: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: true,
            hold: HoldMode::Off,
            key_mode: KeyMode::Sort,
            velocity_mode: VelocityMode::Original,
            trigger: TriggerMode::Gate,
            change_timing: ChangeTiming::Measure,
            looped: true,
            play_only: false,
            unit: 3,
            quantize_ticks: 120,
            quantize_strength: 0,
            swing: 0,
            velocity_rate: 100,
            gate_rate: 100,
            octave_range: 0,
            output_octave: 0,
            note_low: 0,
            note_high: 127,
            velocity_low: 1,
            velocity_high: 127,
            accent_threshold: 0,
            accent_quantize: true,
            random_sfx: true,
            sfx_velocity_offset: 0,
            sfx_key_velocity: true,
            fixed_sd_bd: false,
            sync_quantize: 0,
            slot: 0,
            slot_velocity_offset: [0; SLOTS],
            slot_gate_offset: [0; SLOTS],
            harmony_chord: false,
        }
    }
}

impl Settings {
    /// Keys stay in the chord after their release.
    fn latches(&self) -> bool {
        self.hold == HoldMode::On || self.trigger == TriggerMode::Toggle
    }

    fn in_note_range(&self, key: u8) -> bool {
        in_range(i32::from(key), self.note_low, self.note_high)
    }

    fn in_velocity_range(&self, velocity: u8) -> bool {
        in_range(i32::from(velocity), self.velocity_low, self.velocity_high)
    }
}

/// Within `low..=high`, or with `low` above `high` outside the gap between them.
fn in_range(value: i32, low: i32, high: i32) -> bool {
    if low <= high {
        (low..=high).contains(&value)
    } else {
        value <= high || value >= low
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    /// `velocity` is 16-bit, 1..65535; `id` the identity of the output note; `input_id` that of a played key passed
    /// through, else -1.
    NoteOn {
        key: u8,
        velocity: u16,
        id: i32,
        input_id: i32,
    },
    NoteOff {
        key: u8,
        id: i32,
        input_id: i32,
    },
    Control {
        number: u8,
        value: u8,
    },
    Bend(i16),
    Pressure(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub frame: u32,
    pub channel: u8,
    pub kind: OutputKind,
}

/// Receives output events in time order. Returning false means the destination is full: nothing more is sent until the
/// next block, and note-offs not delivered go first then (their notes stay sounding until the host takes them).
pub trait Sink {
    fn push(&mut self, event: &Output) -> bool;
}

#[derive(Clone, Copy, Debug)]
pub struct Clock {
    /// Quarter notes per minute.
    pub tempo: f64,
    pub sample_rate: f64,
    /// The host's position in quarter notes at the block start, while its transport plays with a beats timeline.
    pub beats: Option<f64>,
}

impl Default for Clock {
    fn default() -> Self {
        Self { tempo: 120.0, sample_rate: 48000.0, beats: None }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Held {
    key: u8,
    velocity: u8,
    channel: u8,
    order: u32,
    down: bool,
}

/// Style-track origin of a sounding note, used to stop or retrigger it on a chord change.
#[derive(Clone, Copy, Debug)]
struct StyleOrigin {
    track: u8,
    source_key: u8,
    velocity: u16,
    retrigger: u8,
}

#[derive(Clone, Copy, Debug)]
struct Sounding {
    key: u8,
    channel: u8,
    id: i32,
    input_id: i32,
    /// Below 0: its note-off was refused by the host and goes out first in the next block.
    off_tick: f64,
    pass_through: bool,
    wait_pedal: bool,
    style: Option<StyleOrigin>,
}

/// A phrase event at its quantized tick.
#[derive(Clone, Copy, Debug, Default)]
struct Scheduled {
    tick: f64,
    event: u16,
    track: u8,
}

type Schedule = FixedVec<Scheduled, MAX_EVENTS>;

/// A key of a track's note list; absolute ones do not move with octaves.
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    key: u8,
    velocity: u8,
    absolute: bool,
}

#[derive(Clone, Copy, Debug)]
struct Walk {
    step: usize,
    octave: i32,
    down: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Chord {
    root: usize,
    kind: usize,
    bass: usize,
}

/// The chord type of no chord.
const NO_CHORD: usize = 34;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Accent {
    Off,
    /// Waiting for its clock tick.
    Waiting(f64),
    /// Playing since clock tick `start`, up to position `pos`.
    Playing {
        start: f64,
        pos: f64,
    },
}

/// When and where a note is sent: the frame, the clock tick that falls on it, and the channel.
#[derive(Clone, Copy)]
struct Moment {
    frame: u32,
    tick: f64,
    channel: u8,
}

/// The earliest thing left to do.
#[derive(Clone, Copy)]
enum Next {
    NoteEnd(usize),
    DelayedStart,
    AccentStart,
    Event(usize),
    PassEnd,
    AccentEvent(usize),
    AccentEnd,
}

/// Everything but the phrases and their schedules: what a reset sets back.
#[derive(Clone)]
struct State {
    settings: Settings,
    pending_slot: Option<usize>,
    schedule_dirty: bool,

    held: FixedVec<Held, MAX_HELD>,
    /// The host's chord, lowest keys first; kept when it goes empty.
    harmony: FixedVec<Held, MAX_HELD>,
    order: u32,
    pedal: [bool; 16],
    /// Arp-range keys physically down per channel, toggling ones included.
    down: [u128; 16],
    last_channel: u8,
    chord: Chord,

    sounding: [Option<Sounding>; MAX_SOUNDING],
    /// Just past the last sounding note's place, so that a block does not look through the empty ones after it.
    sounding_end: usize,
    next_id: i32,

    /// The arp clock at the block start: phrase ticks scaled by Unit Multiply.
    clock_tick: f64,
    ticks_per_frame: f64,
    host_beats: Option<f64>,
    beats_per_frame: f64,
    block_frames: u32,
    cursor_frame: u32,
    /// Moments handled in this block.
    steps: u32,
    /// Events sent this block, and the time of the last one.
    emitted: usize,
    last_frame: u32,
    overflow: bool,

    /// Clock tick of the current pass's start.
    origin: f64,
    /// A start waiting for its quantize line.
    start_at: Option<f64>,
    /// Phrase position still to play in this pass.
    next_pos: f64,
    /// The phrase position advances.
    running: bool,
    /// Notes sound (Sync-Off runs silently).
    audible: bool,
    toggled_on: bool,
    /// Semitones added this pass by the octave range.
    octave_step: i32,
    accent: Accent,
    /// An accent started mid-phrase: normal-track notes from its start to this clock tick stay silent.
    mute: Option<(f64, f64)>,
    walks: [Option<Walk>; MAX_TRACKS],
    random: u32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            pending_slot: None,
            schedule_dirty: true,
            held: FixedVec::default(),
            harmony: FixedVec::default(),
            order: 0,
            pedal: [false; 16],
            down: [0; 16],
            last_channel: 0,
            chord: Chord { root: 0, kind: NO_CHORD, bass: 0 },
            sounding: [None; MAX_SOUNDING],
            sounding_end: 0,
            next_id: 0,
            clock_tick: 0.0,
            ticks_per_frame: 0.0,
            host_beats: None,
            beats_per_frame: 0.0,
            block_frames: 0,
            cursor_frame: 0,
            steps: 0,
            emitted: 0,
            last_frame: 0,
            overflow: false,
            origin: 0.0,
            start_at: None,
            next_pos: 0.0,
            running: false,
            audible: false,
            toggled_on: false,
            octave_step: 0,
            accent: Accent::Off,
            mute: None,
            walks: [None; MAX_TRACKS],
            random: 0x2545_F491,
        }
    }
}

fn fold(mut key: i32) -> u8 {
    while key < 0 {
        key += 12;
    }
    while key > 127 {
        key -= 12;
    }
    key as u8
}

fn velocity16(velocity: i32) -> i32 {
    let v = velocity.clamp(0, 127);
    if v >= 64 {
        v << 9 | v << 2 | v >> 5 // reach 0xFFFF at 127
    } else {
        v << 9
    }
}

/// The first whole number not below `x`, for positions the clock reaches.
fn ceil(x: f64) -> f64 {
    let whole = trunc(x);
    if whole < x {
        whole + 1.0
    } else {
        whole
    }
}

/// To the nearest whole number, halves up, for `x` from 0 on.
fn round(x: f64) -> f64 {
    let whole = trunc(x);
    if x - whole >= 0.5 {
        whole + 1.0
    } else {
        whole
    }
}

/// `core` has no rounding functions; from 2^52 on every f64 is whole.
fn trunc(x: f64) -> f64 {
    if x.abs() < 4_503_599_627_370_496.0 {
        x as i64 as f64
    } else {
        x
    }
}

/// Chord types 0..33 as pitch-class sets above the root (bit i = i semitones); 34 = no chord.
#[rustfmt::skip]
const CHORD_SHAPES: [u16; 34] = [
    0x091, 0x291, 0x891, 0x8D1, 0x095, 0x895, 0x295, 0x111, // M 6 M7 M7#11 add9 M7(9) 6(9) aug
    0x089, 0x289, 0x489, 0x449, 0x08D, 0x48D, 0x4A9, 0x889, // m m6 m7 m7b5 m(9) m7(9) m7(11) mM7
    0x88D, 0x049, 0x249, 0x491, 0x4A1, 0x451, 0x495, 0x4D1, // mM7(9) dim dim7 7 7sus4 7b5 7(9) 7#11
    0x691, 0x493, 0x591, 0x499, 0x911, 0x511, 0x001, 0x081, // 7(13) 7b9 7b13 7#9 M7aug 7aug 1+8 1+5
    0x0A1, 0x085,                                           // sus4 1+2+5
];
/// The type an unrecognised chord counts as: its bass alone.
const BASS_ALONE: usize = 30;

/// The third, fifth and seventh of a chord shape: the first of each row it has.
const TONES: [[i32; 3]; 3] = [[4, 3, 5], [7, 6, 8], [10, 11, 9]];

fn tone_of(shape: u16, tones: &[i32; 3]) -> Option<i32> {
    tones.iter().copied().find(|t| shape >> t & 1 != 0)
}

/// Chord-following template notes: a degree the held chord lacks moves to the nearest degree it has within its group
/// (2nds; 3rds and 4th; 5ths and b6; 6th and 7ths, which may also reach the octave). Returns the move.
fn snap(degree: i32, held_mask: u32) -> i32 {
    let (low, high) = match degree {
        1..=2 => (1, 2),
        3..=5 => (3, 5),
        6..=8 => (6, 8),
        9..=11 => (9, 12),
        _ => return 0,
    };
    // Ties go down among 3rds/4th, up elsewhere.
    let down_first = low == 3;
    (low..=high)
        .filter(|d| held_mask >> d & 1 != 0)
        .map(|d| d - degree)
        .min_by_key(|&by| (by.abs(), if down_first { by } else { -by }))
        .unwrap_or(0)
}

/// Kick and snare variants on one key each.
fn sd_bd(key: i32) -> i32 {
    match key {
        33 | 35 | 36 => 36,
        31 | 34 | 40 => 38,
        _ => key,
    }
}

/// Guitar rule (`T 2`): maps a guitar-string source key (`48..=95`) to the held chord's voicing in the guitar's
/// register (`40..=71`), measured across all 12 roots and 9 chord types on the reference.
fn guitar_pitch(written: i32, root: usize, kind: usize) -> i32 {
    let shape = CHORD_SHAPES[kind];
    let third = tone_of(shape, &[4, 3, 5]).unwrap_or(4);
    let fifth = tone_of(shape, &[7, 6, 8]).unwrap_or(7);
    let seventh = tone_of(shape, &[11, 10, 9]);
    let is_minor7 = third == 3 && fifth == 7 && seventh == Some(10);
    let bass = if root < 4 { 48 + root as i32 } else { 36 + root as i32 };
    let strings: [i32; 5] = match root {
        0..=3 => {
            let s1 = if root == 3 && fifth == 7 && third == 4 { 4 } else { fifth };
            let s2 = if is_minor7 { 12 } else { seventh.unwrap_or(12) };
            let s4 = if is_minor7 { 22 } else { 12 + fifth };
            [bass, bass + s1, bass + s2, bass + 12 + third, bass + s4]
        }
        4..=6 => {
            let s3 = if let Some(sv) = seventh { 12 + sv } else { 24 };
            [bass, bass + 12, bass + 12 + fifth, bass + s3, bass + 24 + third]
        }
        _ => {
            let s4 = if let Some(sv) = seventh { 12 + sv } else { 24 };
            [bass, bass + 12, bass + 12 + third, bass + 12 + fifth, bass + s4]
        }
    };
    let pc = written.rem_euclid(12);
    if pc == 4 {
        return bass + third;
    }
    let (idx, offset) = match pc {
        0..=3 => (0, pc),
        5..=6 => (1, pc - 5),
        7..=8 => (2, pc - 7),
        9..=10 => (3, pc - 9),
        _ => (4, 0),
    };
    strings[idx] + offset
}

/// The style range of a track, at least an octave wide.
fn style_range(track: &Track) -> (u8, u8) {
    let (low, high) = (track.style_low, track.style_high);
    if i32::from(high) >= i32::from(low) + 11 {
        (low, high)
    } else if high >= 11 {
        (high - 11, high)
    } else {
        (0, 11)
    }
}

fn style_rule(track: &Track, key: u8) -> &StyleRule {
    let (low, high) = style_range(track);
    &track.rules[if key < low {
        0
    } else if key > high {
        2
    } else {
        1
    }]
}

impl State {
    fn next_random(&mut self) -> u32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random
    }

    /// A random number in `low..=high`.
    fn random_in(&mut self, low: i32, high: i32) -> i32 {
        low + (self.next_random() % (high - low + 1) as u32) as i32
    }

    /// Takes new settings; a slot change may wait for the pass end.
    fn set_settings(&mut self, new: Settings) {
        let old = self.settings;
        self.settings = Settings { unit: new.unit.min(UNIT_TWELFTHS.len() - 1), slot: old.slot, ..new };
        if old.harmony_chord != new.harmony_chord {
            self.detect_chord();
        }
        if (old.quantize_ticks, old.quantize_strength, old.swing)
            != (new.quantize_ticks, new.quantize_strength, new.swing)
        {
            self.schedule_dirty = true;
        }
        let want = new.slot.min(SLOTS - 1);
        self.pending_slot = None; // a change undone before the bar line does not happen
        if want != old.slot {
            if new.change_timing == ChangeTiming::Realtime || !self.running {
                self.settings.slot = want;
                self.schedule_dirty = true;
            } else {
                self.pending_slot = Some(want);
            }
        }
        if old.on && !new.on {
            self.stop_phrase();
        }
    }

    fn stop_phrase(&mut self) {
        self.running = false;
        self.audible = false;
        self.start_at = None;
        self.accent = Accent::Off;
    }

    /// Forgets the held keys, latch, pedal and toggle.
    fn forget_keys(&mut self) {
        self.held.clear();
        self.down = [0; 16];
        self.toggled_on = false;
        self.pedal = [false; 16];
    }

    fn sounding(&self) -> impl Iterator<Item = &Sounding> {
        self.sounding[..self.sounding_end].iter().flatten()
    }

    /// Whether `events` more fit in this block, with the note-offs of everything sounding.
    fn room(&self, events: usize) -> bool {
        self.emitted + self.sounding().count() + events <= MAX_BLOCK_EVENTS
    }

    fn stamp(&mut self, frame: u32) -> u32 {
        self.last_frame = frame.max(self.last_frame).min(self.block_frames.saturating_sub(1));
        self.last_frame
    }

    fn tick_at(&self, frame: u32) -> f64 {
        self.clock_tick + self.ticks_per_frame * f64::from(frame)
    }

    /// The first frame at or after `tick`, never before the frames already rendered; may be past the block.
    fn frame_at(&self, tick: f64) -> u32 {
        if self.ticks_per_frame <= 0.0 {
            return self.cursor_frame;
        }
        // The tolerance covers the host beat's resolution (2^-31 beat, up to ~1e-5 frame at slow tempos and high
        // rates).
        let frame = ceil((tick - self.clock_tick) / self.ticks_per_frame - 1e-4);
        (frame as u32).max(self.cursor_frame)
    }

    fn plays_harmony(&self) -> bool {
        self.settings.harmony_chord && !self.harmony.is_empty() && !self.held.is_empty()
    }

    fn chord_count(&self) -> usize {
        if self.plays_harmony() {
            self.harmony.len()
        } else {
            self.held.len()
        }
    }

    /// The keys the phrase plays on: the held keys, or with Chord Source Harmony and a chord from the host, that
    /// chord's keys in pitch order (Key Mode Thru has no order to keep), each with the velocity of the first held key.
    fn chord_keys(&self) -> FixedVec<Held, MAX_HELD> {
        if !self.plays_harmony() {
            return self.held.clone();
        }
        let mut keys = self.harmony.clone();
        for key in keys.iter_mut() {
            key.velocity = self.held[0].velocity;
        }
        keys
    }

    /// The chord keys in the order of the Key Mode.
    fn ordered_keys(&self) -> FixedVec<Held, MAX_HELD> {
        let mut keys = self.chord_keys();
        if matches!(self.settings.key_mode, KeyMode::Thru | KeyMode::ThruDirect) {
            keys.sort_unstable_by_key(|k| k.order);
        } else {
            keys.sort_unstable_by_key(|k| (k.key, k.order));
        }
        keys
    }

    /// Root, type and bass of the chord keys, for style tracks and chord filters. Returns true if the chord changed.
    fn detect_chord(&mut self) -> bool {
        let prev = self.chord;
        let keys = self.chord_keys();
        self.chord.kind = NO_CHORD;
        let Some(lowest) = keys.iter().map(|k| k.key).min() else {
            return self.chord != prev;
        };
        let classes = keys.iter().fold(0u32, |set, k| set | 1 << (k.key % 12));
        let bass = usize::from(lowest % 12);
        self.chord = Chord { root: bass, kind: BASS_ALONE, bass };
        for root in (bass..bass + 12).map(|r| r % 12) {
            // The bass is preferred as the root.
            let above = (classes >> root | classes << (12 - root)) & 0xFFF;
            if let Some(kind) = CHORD_SHAPES.iter().position(|&shape| u32::from(shape) == above) {
                self.chord = Chord { root, kind, bass };
                return self.chord != prev;
            }
        }
        self.chord != prev
    }

    fn chord_plays(&self, track: &Track) -> bool {
        track.root_mask >> self.chord.root & 1 != 0 && track.type_mask >> self.chord.kind & 1 != 0
    }

    fn track_plays(&self, track: &Track) -> bool {
        let n = self.chord_count();
        n >= usize::from(track.min_held) && (track.max_held >= ANY_COUNT || n <= usize::from(track.max_held))
    }

    fn channel_of(&self, track: &Track) -> u8 {
        track.channel.checked_sub(1).unwrap_or(self.last_channel)
    }

    /// The track's note list: template notes (moved with the chord or absolute), then held keys; and the first held
    /// key.
    fn build_list(&self, track: &Track) -> (FixedVec<Entry, MAX_LIST>, Entry) {
        let keys = self.ordered_keys();
        let mut list = FixedVec::default();
        let Some(lowest) = keys.iter().map(|k| i32::from(k.key)).min() else {
            return (list, Entry::default());
        };
        let first = Entry { key: keys[0].key, velocity: keys[0].velocity, absolute: false };
        if track.keys != Keys::Held {
            let mask = keys.iter().map(|k| i32::from(k.key) - lowest).filter(|&above| above > 0);
            let mask = mask.fold(1u32, |mask, above| mask | 1 << ((above - 1) % 12 + 1));
            for note in track.template.iter() {
                let key = if note.follows {
                    let above = i32::from(note.key) - i32::from(track.template_key);
                    fold(above + lowest + snap(above.rem_euclid(12), mask))
                } else {
                    note.key
                };
                list.push(Entry { key, velocity: first.velocity, absolute: !note.follows });
            }
        }
        for k in keys.iter().skip(usize::from(track.keys == Keys::TemplateUpper)) {
            list.push(Entry { key: k.key, velocity: k.velocity, absolute: false });
        }
        (list, first)
    }

    /// The next entry a walker plays and its octave: positions are ignored, the walkers step through the `len` entries
    /// of the list over their octave span.
    fn walk(&mut self, track_index: usize, track: &Track, len: usize) -> (usize, i32) {
        // No ceiling on the span beyond the parameter ranges (notes still fold into 0..127).
        let range = 12 * self.settings.octave_range;
        let lower = range.min(0);
        let upper = 12 * (i32::from(track.octaves) - 1) + range.max(0);
        let mut walk = self.walks[track_index].unwrap_or(Walk { step: 0, octave: lower, down: false });
        walk.octave = walk.octave.clamp(lower, upper);
        let played = match track.select {
            Select::Random => {
                walk.octave = lower + 12 * self.random_in(0, (upper - lower) / 12);
                (self.random_in(0, len as i32 - 1) as usize, walk.octave)
            }
            Select::Up | Select::Down => {
                if walk.step >= len {
                    walk.octave = if walk.octave < upper { walk.octave + 12 } else { lower };
                    walk.step = 0;
                }
                walk.step += 1;
                if track.select == Select::Up {
                    (walk.step - 1, walk.octave)
                } else {
                    (len - walk.step, -walk.octave)
                }
            }
            _ => {
                // Up-down: the step is the index about to play; ends are played once (UpDown) or twice.
                let twice = track.select == Select::UpDown2;
                let played = (walk.step.min(len - 1), walk.octave);
                if !walk.down {
                    if walk.step + 1 < len {
                        walk.step += 1;
                    } else if walk.octave < upper {
                        walk.octave += 12;
                        walk.step = 0;
                    } else {
                        walk.down = true;
                        walk.step = if twice { len - 1 } else { len.saturating_sub(2) };
                        if len == 1 {
                            walk.octave = lower.max(walk.octave - 12);
                        }
                    }
                } else if walk.step > 0 && len > 1 {
                    walk.step -= 1;
                } else if walk.octave > lower {
                    walk.octave -= 12;
                    walk.step = len - 1;
                } else {
                    walk.down = false;
                    walk.step = if twice { 0 } else { 1.min(len - 1) };
                    if len == 1 {
                        walk.octave = upper.min(walk.octave + 12);
                    }
                }
                if len == 1 {
                    walk.step = 0;
                }
                played
            }
        };
        self.walks[track_index] = Some(walk);
        played
    }
}

/// The player. `P` points to a phrase (`Box<Phrase>`, `&Phrase`); a phrase without tracks counts as none.
#[derive(Clone)]
pub struct Player<P> {
    slots: [Option<P>; SLOTS],
    model: Option<Box<ArpModel>>,
    normal: Schedule,
    accents: Schedule,
    state: State,
}

impl<P: Deref<Target = Phrase>> Default for Player<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Deref<Target = Phrase>> Player<P> {
    pub fn new() -> Self {
        Self {
            slots: [const { None }; SLOTS],
            model: None,
            normal: Schedule::default(),
            accents: Schedule::default(),
            state: State::default(),
        }
    }

    /// Replaces the active arpeggiator model (style transposition tables and guitar voicings) and returns the previous
    /// one. `None` uses the built-in default model.
    pub fn set_model(&mut self, model: Option<Box<ArpModel>>) -> Option<Box<ArpModel>> {
        core::mem::replace(&mut self.model, model)
    }

    /// The active custom model, or `None` when using the built-in default.
    pub fn model(&self) -> Option<&ArpModel> {
        self.model.as_deref()
    }

    /// Puts a phrase in a slot (0..7) and returns the one it replaces. Out-of-range slots return `phrase` unchanged.
    /// A running pass keeps its position: resetting it would replay the elapsed events at once.
    pub fn set_phrase(&mut self, slot: usize, phrase: Option<P>) -> Option<P> {
        let Some(target) = self.slots.get_mut(slot) else {
            return phrase;
        };
        if slot == self.state.settings.slot {
            self.state.schedule_dirty = true;
            self.state.walks = [None; MAX_TRACKS];
        }
        core::mem::replace(target, phrase)
    }

    pub fn set_settings(&mut self, settings: Settings) {
        self.state.set_settings(settings);
    }

    pub fn settings(&self) -> &Settings {
        &self.state.settings
    }

    pub fn seed(&mut self, seed: u32) {
        self.state.random = seed.max(1);
    }

    /// Back to a new player's state, phrases kept: the settings, clock, chords, random sequence and note identities
    /// start again, and sounding notes are forgotten without note-offs (CLAP reset).
    pub fn reset(&mut self) {
        self.state = State::default();
    }

    /// Nothing sounds, runs or is held.
    pub fn idle(&self) -> bool {
        let state = &self.state;
        !state.running && state.held.is_empty() && state.start_at.is_none() && state.sounding().next().is_none()
    }

    /// Moments handled in the last block, at most [`MAX_STEPS`].
    pub fn steps(&self) -> u32 {
        self.state.steps
    }

    /// Opens a block of `frames` frames. Its input goes in frame order, then [`Block::end`].
    pub fn begin<'a, S: Sink>(&'a mut self, clock: &Clock, frames: u32, sink: &'a mut S) -> Block<'a, P, S> {
        let Self { slots, model, normal, accents, state } = self;
        let mut block = Block { slots, model: model.as_deref(), normal, accents, state, sink };
        let ppq = block.ppq();
        let state = &mut *block.state;
        state.block_frames = frames;
        state.cursor_frame = 0;
        state.steps = 0;
        state.emitted = 0;
        state.last_frame = 0;
        state.overflow = false;
        let valid_rate = clock.sample_rate.is_finite() && (1.0..=1e7).contains(&clock.sample_rate);
        let rate = if valid_rate { clock.sample_rate } else { 48000.0 };
        state.beats_per_frame = clean_tempo(clock.tempo) / 60.0 / rate;
        state.ticks_per_frame = state.beats_per_frame * ppq * 12.0 / f64::from(UNIT_TWELFTHS[state.settings.unit]);
        state.host_beats = clock.beats.filter(|b| b.is_finite());
        block.update_schedule();
        // Note-offs the host refused in an earlier block go out first.
        block.note_offs(0, |s| s.off_tick < 0.0);
        block
    }
}

/// A block being played: input goes in here in frame order, and output to the sink.
#[must_use = "a block is finished with `end`"]
pub struct Block<'a, P, S> {
    slots: &'a [Option<P>; SLOTS],
    model: Option<&'a ArpModel>,
    normal: &'a mut Schedule,
    accents: &'a mut Schedule,
    state: &'a mut State,
    sink: &'a mut S,
}

impl<'a, P: Deref<Target = Phrase>, S: Sink> Block<'a, P, S> {
    /// The selected slot's phrase, if it has one.
    fn phrase(&self) -> Option<&'a Phrase> {
        self.slots[self.state.settings.slot].as_deref().filter(|p| !p.tracks().is_empty())
    }

    fn ppq(&self) -> f64 {
        self.phrase().map_or(480.0, |p| f64::from(p.ppq))
    }

    pub fn settings(&self) -> &Settings {
        &self.state.settings
    }

    /// The settings from the last rendered frame on.
    pub fn set_settings(&mut self, settings: Settings) {
        let was_on = self.state.settings.on;
        let prev_chord = self.state.chord;
        self.state.set_settings(settings);
        // The schedule must follow the phrase now: the old one would index the new phrase.
        self.update_schedule();
        if was_on && !settings.on {
            self.stop_arp(self.state.cursor_frame);
        } else if self.state.chord != prev_chord {
            self.retrigger_style_notes(self.state.cursor_frame);
        }
    }

    /// Renders up to `frame`, before passing other input on.
    pub fn advance(&mut self, frame: u32) {
        self.advance_to(frame);
    }

    /// Renders the rest of the block.
    pub fn end(mut self) {
        self.advance_to(self.state.block_frames);
        self.state.clock_tick += self.state.ticks_per_frame * f64::from(self.state.block_frames);
    }

    /// An output time for a caller's own event: not before the last one sent, inside the block.
    pub fn stamp(&mut self, frame: u32) -> u32 {
        self.state.stamp(frame)
    }

    /// The output identity of a played key passed through (matching the input id, or channel and key when the id is
    /// negative), if it is sounding.
    pub fn pass_through_id(&self, input_id: i32, channel: i16, key: i16) -> Option<i32> {
        let matches = |s: &&Sounding| {
            if input_id >= 0 {
                s.input_id == input_id
            } else {
                i16::from(s.channel) == channel && i16::from(s.key) == key
            }
        };
        self.state.sounding().filter(|s| s.pass_through).find(matches).map(|s| s.id)
    }

    fn update_schedule(&mut self) {
        if !core::mem::take(&mut self.state.schedule_dirty) {
            return;
        }
        self.normal.clear();
        self.accents.clear();
        let Some(phrase) = self.phrase() else { return };
        let settings = &self.state.settings;
        let scale = f64::from(phrase.ppq) / 480.0;
        let grid = f64::from(settings.quantize_ticks) * scale;
        let strength = f64::from(settings.quantize_strength) / 100.0;
        let swing = f64::from(settings.swing) * scale;
        for (index, track) in phrase.tracks().iter().enumerate() {
            let schedule = if track.accent { &mut *self.accents } else { &mut *self.normal };
            for i in track.first..track.first + track.count {
                let mut tick = f64::from(phrase.events[i].tick);
                if grid > 0.0 {
                    let line = round(tick / grid);
                    tick += (line * grid - tick) * strength;
                    if line % 2.0 == 1.0 {
                        tick += swing; // the grid's even-numbered positions
                    }
                }
                let tick = if tick > 0.0 { tick } else { 0.0 };
                schedule.push(Scheduled { tick, event: i as u16, track: index as u8 });
            }
        }
        // The event index breaks ties, so the unstable sort (which never allocates) is stable.
        for schedule in [&mut *self.normal, &mut *self.accents] {
            schedule.sort_unstable_by(|a, b| a.tick.total_cmp(&b.tick).then(a.event.cmp(&b.event)));
        }
    }

    /// Sends an event; false when it was not. One refusal ends the block's output (no retries), and a block without
    /// frames has none.
    fn emit(&mut self, frame: u32, channel: u8, kind: OutputKind) -> bool {
        let state = &mut *self.state;
        if state.overflow || state.block_frames == 0 {
            return false;
        }
        // Note-offs always have room; everything else stops at the cap.
        let has_room = match kind {
            OutputKind::NoteOff { .. } => true,
            OutputKind::NoteOn { .. } => state.room(2),
            _ => state.room(1),
        };
        if !has_room {
            return false;
        }
        let frame = state.stamp(frame);
        if !self.sink.push(&Output { frame, channel, kind }) {
            state.overflow = true;
            return false;
        }
        state.emitted += 1;
        true
    }

    fn note_off(&mut self, frame: u32, index: usize) {
        let Some(s) = self.state.sounding[index] else { return };
        // The note sounds until the host has its note-off.
        let off = OutputKind::NoteOff { key: s.key, id: s.id, input_id: s.input_id };
        let sent = self.emit(frame, s.channel, off);
        let state = &mut *self.state;
        state.sounding[index] = if sent { None } else { Some(Sounding { off_tick: -1.0, ..s }) };
        while state.sounding_end > 0 && state.sounding[state.sounding_end - 1].is_none() {
            state.sounding_end -= 1;
        }
    }

    /// Ends every sounding note `which` accepts.
    fn note_offs(&mut self, frame: u32, which: impl Fn(&Sounding) -> bool) {
        for i in 0..self.state.sounding_end {
            if self.state.sounding[i].as_ref().is_some_and(&which) {
                self.note_off(frame, i);
            }
        }
    }

    /// Starts a note that ends at `off_tick`: a played key passed through (`Some` input id, -1 without one) or a note
    /// of the arpeggio.
    fn note_on(&mut self, at: Moment, key: u8, velocity: u16, off_tick: f64, played: Option<i32>) {
        self.note_on_with_style(at, key, velocity, off_tick, played, None);
    }

    fn note_on_with_style(
        &mut self,
        at: Moment,
        key: u8,
        velocity: u16,
        off_tick: f64,
        played: Option<i32>,
        style: Option<StyleOrigin>,
    ) {
        let pass_through = played.is_some();
        let input_id = played.unwrap_or(-1);
        // A repeated key ends the note it is still sounding; a played key pressed again ends its earlier pass-through
        // note (one the pedal holds after its release stays, as on a piano).
        self.note_offs(at.frame, |s| {
            (s.pass_through, s.channel, s.key) == (pass_through, at.channel, key)
                && !(pass_through && (s.wait_pedal || (input_id >= 0 && s.input_id != input_id)))
        });
        let Some(free) = self.state.sounding.iter().position(Option::is_none) else {
            return;
        };
        if self.state.next_id == i32::MAX {
            self.state.next_id = 0;
        }
        let id = self.state.next_id;
        // A note counts as sounding only once the host has its note-on.
        if self.emit(at.frame, at.channel, OutputKind::NoteOn { key, velocity, id, input_id }) {
            self.state.next_id += 1;
            let channel = at.channel;
            self.state.sounding[free] =
                Some(Sounding { key, channel, id, input_id, off_tick, pass_through, wait_pedal: false, style });
            self.state.sounding_end = self.state.sounding_end.max(free + 1);
        }
    }

    fn start_phrase(&mut self, frame: u32) {
        let ppq = self.ppq();
        let state = &mut *self.state;
        let now = state.tick_at(frame);
        state.stop_phrase();
        state.running = true;
        state.audible = true;
        state.octave_step = 0;
        state.mute = None;
        state.next_pos = 0.0;
        state.walks = [None; MAX_TRACKS];
        state.origin = now;
        if state.settings.sync_quantize > 0 {
            // Wait for the next grid line of the host's beat timeline, or of the arp clock without one.
            let grid = f64::from(state.settings.sync_quantize) / 480.0; // in quarter notes
            let wait = if let Some(beats) = state.host_beats {
                let beat = beats + state.beats_per_frame * f64::from(frame);
                (ceil(beat / grid - 1e-9) * grid - beat) / state.beats_per_frame * state.ticks_per_frame
            } else {
                let grid = grid * ppq * 12.0 / f64::from(UNIT_TWELFTHS[state.settings.unit]);
                ceil(now / grid - 1e-9) * grid - now
            };
            if wait.is_finite() && wait > 1e-6 {
                state.start_at = Some(now + wait);
            }
        }
    }

    /// The host jumped: a running phrase starts again (at the next Sync Quantize line, if set).
    pub fn relocate(&mut self, frame: u32) {
        self.advance_to(frame);
        if self.state.running {
            let audible = self.state.audible;
            self.start_phrase(frame);
            self.state.audible = audible;
        }
    }

    fn stop_arp(&mut self, frame: u32) {
        self.state.stop_phrase();
        self.state.mute = None;
        self.note_offs(frame, |s| !s.pass_through);
    }

    /// Ends every sounding note at `frame` and forgets held keys (choke all, CC 120).
    pub fn panic(&mut self, frame: u32) {
        self.note_offs(frame, |_| true);
        self.state.forget_keys();
        self.state.stop_phrase();
    }

    /// STOP: the arpeggio's notes are released and its latch, pedal and toggle state forgotten. Played keys that pass
    /// through keep sounding (only those the pedal held for the arpeggio's sake are released); Hold keeps its setting.
    pub fn stop(&mut self, frame: u32) {
        self.advance_to(frame);
        self.stop_arp(frame);
        self.note_offs(frame, |s| s.wait_pedal);
        self.state.forget_keys();
    }

    /// The keys held on the part (oscairn.harmony), bit k of `keys[k / 64]` for key k. With none held the last chord
    /// stays.
    pub fn set_harmony(&mut self, frame: u32, keys: [u64; 2]) {
        self.advance_to(frame);
        if keys == [0, 0] {
            return;
        }
        let state = &mut *self.state;
        state.harmony.clear();
        for key in (0..128u8).filter(|k| keys[usize::from(k / 64)] >> (k % 64) & 1 != 0) {
            let order = state.harmony.len() as u32;
            state.harmony.push(Held { key, velocity: 100, channel: 0, order, down: true });
        }
        if state.detect_chord() {
            self.retrigger_style_notes(frame);
        }
    }

    /// A key pressed: `channel` 0..15, `key` 0..127, `input_id` its CLAP note id or -1.
    pub fn key_on(&mut self, frame: u32, channel: u8, key: u8, velocity: u8, input_id: i32) {
        self.advance_to(frame);
        if channel > 15 || key > 127 {
            return;
        }
        self.state.last_channel = channel;
        let velocity = velocity.clamp(1, 127);
        let settings = self.state.settings;
        let direct = matches!(settings.key_mode, KeyMode::Direct | KeyMode::SortDirect | KeyMode::ThruDirect);
        // With the arpeggio on, keys outside its note limits do not sound, while keys outside its velocity limits play
        // as they are (both measured); with it off every key passes through.
        let phrase = self.phrase().filter(|_| settings.on);
        if phrase.is_some() && !settings.in_note_range(key) {
            return;
        }
        let phrase = phrase.filter(|_| settings.in_velocity_range(velocity));
        if (phrase.is_none() || direct) && !(settings.play_only && settings.on) {
            let at = Moment { frame, tick: self.state.tick_at(frame), channel };
            self.note_on(at, key, velocity16(velocity.into()) as u16, f64::INFINITY, Some(input_id));
        }
        let Some(phrase) = phrase else { return };
        if self.state.held.is_full() {
            return;
        }
        // A gesture starts when no arp key is physically down; keys pressed with it belong to it.
        let gesture_start = self.state.down == [0; 16];
        self.state.down[usize::from(channel)] |= 1 << key;
        if settings.trigger == TriggerMode::Toggle && gesture_start {
            self.state.toggled_on = !self.state.toggled_on;
            if !self.state.toggled_on {
                self.state.held.clear();
                self.stop_arp(frame);
                return;
            }
        }
        if gesture_start && settings.latches() {
            self.state.held.clear(); // a new gesture replaces the latched chord
        }
        let order = self.state.order;
        self.state.order = order.wrapping_add(1);
        self.state.held.push(Held { key, velocity, channel, order, down: true });
        let chord_changed = self.state.detect_chord();
        let resume = settings.hold == HoldMode::SyncOff && self.state.running && settings.looped;
        if gesture_start {
            if resume {
                self.state.audible = true;
            } else {
                self.start_phrase(frame);
            }
        } else if chord_changed {
            self.retrigger_style_notes(frame);
        }
        let accented = settings.accent_threshold > 0 && i32::from(velocity) >= settings.accent_threshold;
        if phrase.has_accent && accented && self.state.accent == Accent::Off {
            let state = &mut *self.state;
            let ppq = f64::from(phrase.ppq);
            let mut at = state.tick_at(frame);
            if settings.accent_quantize && settings.quantize_ticks > 0 {
                let grid = f64::from(settings.quantize_ticks) * ppq / 480.0;
                let pos = (at - state.origin).max(0.0);
                at = state.origin + ceil(pos / grid - 1e-9) * grid;
            }
            let at = state.start_at.map_or(at, |start| at.max(start));
            state.accent = Accent::Waiting(at);
            // Started after the phrase: the normal tracks' notes in the accent's first quarter note stay silent
            // (measured at four starting points: dropped up to 288 ticks after it, kept from 485; one quarter is the
            // fitted window). An accent starting with the phrase mutes nothing.
            state.mute = (!gesture_start || resume).then_some((at, at + ppq));
        }
    }

    /// A key released.
    pub fn key_off(&mut self, frame: u32, channel: u8, key: u8, input_id: i32) {
        self.advance_to(frame);
        if channel > 15 || key > 127 {
            return;
        }
        let pedal = self.state.pedal[usize::from(channel)];
        self.state.down[usize::from(channel)] &= !(1 << key);
        let passed = self.state.sounding[..self.state.sounding_end].iter().position(|s| {
            s.is_some_and(|s| {
                s.pass_through
                    && (s.channel, s.key) == (channel, key)
                    && !s.wait_pedal
                    && (input_id < 0 || s.input_id == input_id)
            })
        });
        if let Some(i) = passed {
            if pedal {
                if let Some(s) = &mut self.state.sounding[i] {
                    s.wait_pedal = true;
                }
            } else {
                self.note_off(frame, i);
            }
        }
        let state = &mut *self.state;
        let released = state.held.iter_mut().find(|h| h.down && (h.channel, h.key) == (channel, key));
        let Some(released) = released else { return };
        released.down = false;
        let Held { velocity, order, .. } = *released;
        if !state.settings.latches() && !pedal {
            state.held.retain(|h| h.order != order);
        }
        let chord_changed = state.detect_chord();
        self.stop_without_keys(frame);
        if chord_changed {
            self.retrigger_style_notes(frame);
        }
        // Only a release the arpeggio plays on through sounds an SFX note: the release that ends it plays none
        // (measured: releases one by one sound two, the last none).
        if self.state.running && self.state.audible {
            self.play_sfx(frame, channel, velocity);
        }
    }

    /// After a release: with nothing left to play, Hold Off stops and Sync-Off goes silent.
    fn stop_without_keys(&mut self, frame: u32) {
        if self.state.held.is_empty() {
            self.stop_arp(frame);
            // Sync-Off is silent, but the phrase keeps its place; sounding notes end now, as with Hold Off.
            let settings = &self.state.settings;
            self.state.running = settings.hold == HoldMode::SyncOff && settings.looped;
        }
    }

    /// The sustain pedal of a channel.
    pub fn sustain(&mut self, frame: u32, channel: u8, down: bool) {
        self.advance_to(frame);
        let Some(pedal) = self.state.pedal.get_mut(usize::from(channel)) else {
            return;
        };
        if core::mem::replace(pedal, down) == down || down {
            return;
        }
        self.note_offs(frame, |s| s.wait_pedal && s.channel == channel);
        if self.state.settings.latches() {
            return;
        }
        let before = self.state.held.len();
        self.state.held.retain(|h| h.down || h.channel != channel);
        if self.state.held.len() != before {
            let chord_changed = self.state.detect_chord();
            self.stop_without_keys(frame);
            if chord_changed {
                self.retrigger_style_notes(frame);
            }
        }
    }

    fn play_sfx(&mut self, frame: u32, channel: u8, velocity: u8) {
        let settings = self.state.settings;
        let Some(phrase) = self.phrase().filter(|p| settings.random_sfx && !p.sfx.is_empty()) else {
            return;
        };
        let state = &mut *self.state;
        let sfx = phrase.sfx[state.next_random() as usize % phrase.sfx.len()];
        let mut between = |a: u8, b: u8| state.random_in(a.min(b).into(), a.max(b).into());
        let key = between(sfx.key_low, sfx.key_high);
        let velocity = if settings.sfx_key_velocity { velocity.into() } else { between(sfx.vel_low, sfx.vel_high) };
        let velocity = (velocity + settings.sfx_velocity_offset).clamp(1, 127);
        let at = Moment { frame, tick: state.tick_at(frame), channel };
        self.note_on(at, key as u8, velocity16(velocity) as u16, at.tick + f64::from(sfx.gate), None);
    }

    fn send_note(&mut self, track: &Track, at: Moment, key: u8, velocity: u8, gate: u32) {
        self.send_note_with_style(track, at, key, velocity, gate, None);
    }

    fn send_note_with_style(
        &mut self,
        track: &Track,
        at: Moment,
        mut key: u8,
        velocity: u8,
        gate: u32,
        style: Option<(u8, u8, u8)>,
    ) {
        let state = &mut *self.state;
        if !state.audible {
            return;
        }
        let settings = &state.settings;
        let velocity_rate = (settings.velocity_rate + settings.slot_velocity_offset[settings.slot]).clamp(0, 200);
        let gate_rate = (settings.gate_rate + settings.slot_gate_offset[settings.slot]).clamp(0, 200);
        let mut v = velocity16(velocity.into()) * velocity_rate / 100;
        let limit = |velocity: u8| if velocity < 2 { 0 } else { velocity16(velocity.into()) };
        let window = track
            .randomize
            .iter()
            .find(|r| (r.key_low..=r.key_high).contains(&key) && (limit(r.vel_low)..=limit(r.vel_high)).contains(&v));
        if let Some(r) = window {
            if r.key_max >= r.key_min {
                key = fold(i32::from(key) + state.random_in(r.key_min.into(), r.key_max.into()));
            }
            let spread = |by: i8| {
                let by = i32::from(by);
                if by.abs() <= 1 {
                    0
                } else {
                    by.signum() * velocity16(by.abs())
                }
            };
            let (low, high) = (spread(r.vel_min), spread(r.vel_max));
            if high >= low {
                v += state.random_in(low, high);
            }
        }
        let velocity = v.clamp(1, 65535) as u16;
        let gate = (f64::from(gate) * f64::from(gate_rate) / 100.0).clamp(1.0, f64::from((1u32 << 28) - 1));
        let origin = style.map(|(track, source_key, retrigger)| StyleOrigin { track, source_key, velocity, retrigger });
        self.note_on_with_style(at, key, velocity, at.tick + gate, None, origin);
    }

    fn play_event(&mut self, track_index: usize, track: &Track, event: &Event, frame: u32, tick: f64) {
        if !self.state.track_plays(track) {
            return;
        }
        let at = Moment { frame, tick, channel: self.state.channel_of(track) };
        let chord_plays = self.state.chord_plays(track);
        let control = match event.kind {
            EventKind::Note { .. } if self.state.settings.key_mode == KeyMode::Direct => return,
            EventKind::Note { source, velocity, gate } => {
                if track.select != Select::Style {
                    self.play_note(track_index, track, at, source, velocity, gate);
                } else if chord_plays {
                    self.play_style(track_index, track, at, StyleNote { key: source.key(), velocity, gate }, None);
                }
                return;
            }
            EventKind::Control { number, value } => OutputKind::Control { number, value },
            EventKind::Bend(value) => OutputKind::Bend(value),
            EventKind::Pressure(value) => OutputKind::Pressure(value),
        };
        if self.state.audible && chord_plays {
            self.emit(frame, at.channel, control);
        }
    }

    /// A note of a track that is not a style track.
    fn play_note(&mut self, track_index: usize, track: &Track, at: Moment, source: Source, velocity: u8, gate: u32) {
        let state = &mut *self.state;
        let settings = state.settings;
        let written = |key: u8| Entry { key, velocity, absolute: false };
        let step = state.octave_step;
        // The key, the octaves the event or walker adds, and those the octave range adds.
        let (entry, octave, climb) = match source {
            Source::Key(key) => (written(key), 0, step),
            Source::Relative(key) => {
                let keys = state.chord_keys();
                let Some(lowest) = keys.iter().map(|k| i32::from(k.key)).min() else {
                    return;
                };
                let key = fold(i32::from(key) + lowest - i32::from(track.root));
                (Entry { key, velocity: keys[0].velocity, absolute: false }, 0, step)
            }
            Source::Position { index, octave, fallback } => {
                let (list, first) = state.build_list(track);
                let len = list.len();
                let position = usize::from(index);
                let own = 12 * i32::from(octave);
                // Lifted positions go up an octave where the event adds none.
                let lifted = if octave == 0 && index >= track.lift { 12 } else { own };
                let at_index = |i: usize| (list[i], if i == 0 { lifted } else { own }, step);
                match track.select {
                    _ if len == 0 => match fallback {
                        Some(key) => (written(key), 0, step),
                        None => return,
                    },
                    Select::Index | Select::Style => match (list.get(position), fallback) {
                        (Some(&entry), _) => (entry, own, step),
                        (None, Some(key)) => (written(key), 0, step),
                        (None, None) => return,
                    },
                    Select::IndexLast => at_index(position.min(len - 1)),
                    Select::IndexFirst => match list.get(position) {
                        Some(&entry) => (entry, own, step),
                        None => (first, lifted, step),
                    },
                    Select::Bounce if len == 1 => at_index(0),
                    Select::Bounce => {
                        let p = position % (2 * len - 2);
                        at_index(if p < len { p } else { 2 * len - 2 - p })
                    }
                    Select::Bounce2 => {
                        let p = position % (2 * len);
                        at_index(if p < len { p } else { 2 * len - 1 - p })
                    }
                    Select::Cycle => at_index(position % len),
                    Select::Up | Select::Down | Select::UpDown | Select::UpDown2 | Select::Random => {
                        let (i, octave) = state.walk(track_index, track, len);
                        (list[i], own + octave, 0)
                    }
                }
            }
        };
        let key = i32::from(entry.key) + octave;
        let key = match (entry.absolute, settings.fixed_sd_bd) {
            (true, true) => sd_bd(key),
            (true, false) => key,
            (false, _) => key + climb + 12 * settings.output_octave,
        };
        let velocity = if settings.velocity_mode == VelocityMode::Thru { entry.velocity } else { velocity };
        self.send_note(track, at, fold(key), velocity, gate);
    }

    /// The notes a style track starts together are voiced together: its root-fixed voices move to tones of the held
    /// chord in their own register, a chord of four or more tones leaving out its root, every tone used where there are
    /// voices enough, with the least motion and ties going up (measured on a major triad, a minor 7th and a dominant
    /// 7th: G B E G written for C maj7 plays G C E G, A C F A and F B D F). Other voices go one by one through
    /// `play_style`.
    fn play_style_group(&mut self, track_index: usize, track: &Track, notes: &[StyleNote], frame: u32, tick: f64) {
        let state = &*self.state;
        if !state.track_plays(track) || state.settings.key_mode == KeyMode::Direct || !state.chord_plays(track) {
            return;
        }
        let at = Moment { frame, tick, channel: state.channel_of(track) };
        // The tones to voice: the held chord's pitch classes, without the root from four tones up.
        let kind = if state.chord.kind == NO_CHORD { BASS_ALONE } else { state.chord.kind };
        let root = state.chord.root;
        let shape = u32::from(CHORD_SHAPES[kind]);
        let mut tones = (shape << root | shape << root >> 12) & 0xFFF;
        if tones.count_ones() >= 4 {
            tones &= !(1 << root);
        }
        let mut voices = FixedVec::<StyleNote, 8>::default();
        for note in notes {
            let rule = style_rule(track, note.key);
            // Root fixed with table 0 (bypass) leaves the note as written (measured); the other tables voice it with
            // the group.
            if !(rule.transpose == 1 && rule.table != 0 && voices.push(*note)) {
                self.play_style(track_index, track, at, *note, None);
            }
        }
        if voices.is_empty() {
            return;
        }
        // Each voice's candidates: the nearest tone below (or at) and above it.
        let is_tone = |key: i32| tones >> key.rem_euclid(12) & 1 != 0;
        let mut moves = FixedVec::<[i32; 2], 8>::default();
        for voice in voices.iter() {
            let key = i32::from(voice.key);
            let down = (0..12).find(|by| is_tone(key - by)).unwrap_or(12);
            let up = (0..12).find(|by| is_tone(key + by)).unwrap_or(12);
            moves.push([-down, up]);
        }
        // Least total motion covering min(voices, tones) distinct tones; ties: more upward motion.
        let need = tones.count_ones().min(voices.len() as u32);
        let mut best = None;
        for choice in 0..1usize << voices.len() {
            let (mut used, mut cost, mut upward) = (0u32, 0, 0);
            for (v, voice) in voices.iter().enumerate() {
                let by = moves[v][choice >> v & 1];
                used |= 1 << (i32::from(voice.key) + by).rem_euclid(12);
                cost += by.abs();
                upward += by;
            }
            if used.count_ones() >= need && best.is_none_or(|(c, u, _): (i32, i32, _)| (cost, -upward) < (c, -u)) {
                best = Some((cost, upward, choice));
            }
        }
        for (v, voice) in voices.iter().enumerate() {
            let [down, up] = moves[v];
            let mut by = match best {
                Some((_, _, choice)) => moves[v][choice >> v & 1],
                None if up < -down => up,
                None => down,
            };
            // A note by itself (table 2, source C major 7) over a chord on the source's own root takes the measured
            // change where there is one (other roots were measured too and follow no rule found yet: they keep the
            // voicing above).
            let alone = notes.len() == 1 && style_rule(track, voice.key).table == 2;
            if alone && track.style_type == 2 && root == usize::from(track.style_root) {
                let degree = (i32::from(voice.key) - root as i32).rem_euclid(12);
                by = self.style_change(Kind::RootFixed, 2, 2, kind, degree).unwrap_or(by);
            }
            self.play_style(track_index, track, at, *voice, Some(i32::from(voice.key) + by));
        }
    }

    fn style_change(&self, kind: Kind, table: u8, source: u8, chord_type: usize, degree: i32) -> Option<i32> {
        match self.model {
            Some(model) => model.style_change(kind as u8, table, source, chord_type, degree),
            None => style_change(kind, table, source, chord_type, degree),
        }
    }

    fn guitar_pitch(&self, written: i32, root: usize, kind: usize) -> Option<i32> {
        if let Some(model) = self.model {
            let shape = CHORD_SHAPES[kind];
            let third = tone_of(shape, &[4, 3, 5]).unwrap_or(4);
            let fifth = tone_of(shape, &[7, 6, 8]).unwrap_or(7);
            let seventh = tone_of(shape, &[11, 10, 9]);
            model.guitar.pitch(written, root, kind, third, fifth, seventh)
        } else if (48..=95).contains(&written) {
            Some(guitar_pitch(written, root, kind))
        } else {
            None
        }
    }

    /// Computes the output MIDI key for a style-track source note under the current chord, or `None` if muted.
    fn style_note_pitch(&self, track: &Track, source_key: u8, voiced: Option<i32>) -> Option<u8> {
        let state = &*self.state;
        let rule = style_rule(track, source_key);
        let written = i32::from(source_key);
        let kind = if state.chord.kind == NO_CHORD { BASS_ALONE } else { state.chord.kind };
        let root = if rule.bass { state.chord.bass } else { state.chord.root };
        let style_root = i32::from(track.style_root);
        let mut key = if rule.transpose == 1 {
            if let Some(key) = voiced.filter(|&k| k >= 0) {
                key
            } else if rule.table == 0 {
                written
            } else {
                // Single-voice root-fixed fallback (used on mid-note chord retrigger).
                let shape = u32::from(CHORD_SHAPES[kind]);
                let mut tones = (shape << root | shape << root >> 12) & 0xFFF;
                if tones.count_ones() >= 4 {
                    tones &= !(1 << root);
                }
                let is_tone = |k: i32| tones >> k.rem_euclid(12) & 1 != 0;
                let down = (0..12).find(|by| is_tone(written - by)).unwrap_or(12);
                let up = (0..12).find(|by| is_tone(written + by)).unwrap_or(12);
                let mut by = if up <= down { up } else { -down };
                if rule.table == 2 && track.style_type == 2 && root == usize::from(track.style_root) {
                    let degree = (written - style_root).rem_euclid(12);
                    by = self.style_change(Kind::RootFixed, 2, 2, kind, degree).unwrap_or(by);
                }
                written + by
            }
        } else if rule.transpose == 2 {
            self.guitar_pitch(written, root, kind)?
        } else {
            let degree = (written - style_root).rem_euclid(12);
            // Root-transposed notes follow the measured tables where there is a measured cell. Otherwise the tones of
            // the source chord move to the matching tones of the held chord.
            let measured = self.style_change(Kind::RootTransposed, rule.table, track.style_type, kind, degree);
            let change = measured.unwrap_or_else(|| {
                let from =
                    CHORD_SHAPES[if usize::from(track.style_type) < NO_CHORD { track.style_type.into() } else { 2 }];
                let tones = TONES.iter().find(|tones| tone_of(from, tones) == Some(degree));
                tones.and_then(|tones| tone_of(CHORD_SHAPES[kind], tones)).map_or(0, |to| to - degree)
            });
            let mut shift = (root as i32 - style_root).rem_euclid(12);
            if shift > i32::from(rule.high_key) {
                shift -= 12;
            }
            written + shift + change
        };
        let (low, high) = (i32::from(rule.low & 0x7F), i32::from(rule.high & 0x7F));
        if low <= high && !(low..=high).contains(&key) {
            if (rule.low | rule.high) & 0x80 != 0 {
                return None;
            }
            while key < low {
                key += 12;
            }
            while key > high {
                key -= 12;
            }
        }
        if !(rule.transpose == 1 && rule.table == 0) {
            key += state.octave_step + 12 * state.settings.output_octave;
        }
        Some(fold(key))
    }

    /// Style tracks: the note's key is a source pitch written for the style's root and type; move it to the held chord.
    /// Root-transposed voices follow measured tables and chord-tone rules; guitar voices (`T 2`) use the measured
    /// guitar chord voicing; root-fixed voices arrive with their key chosen by `play_style_group`.
    fn play_style(&mut self, track_index: usize, track: &Track, at: Moment, note: StyleNote, voiced: Option<i32>) {
        let Some(key) = self.style_note_pitch(track, note.key, voiced) else {
            return;
        };
        let rule = style_rule(track, note.key);
        let mut velocity = note.velocity;
        if self.state.settings.velocity_mode == VelocityMode::Thru {
            velocity = self.state.ordered_keys().first().map_or(velocity, |k| k.velocity);
        }
        self.send_note_with_style(
            track,
            at,
            key,
            velocity,
            note.gate,
            Some((track_index as u8, note.key, rule.retrigger)),
        );
    }

    /// On a chord change while style notes sound: stop notes whose `retrigger` is 0 or whose track chord filter no
    /// longer matches, and re-pitch/retrigger notes whose target pitch changed for their remaining gate (KD2,
    /// measured on retrigger 1, 2 and 4: unchanged pitches continue uninterrupted, changed pitches end and retrigger).
    fn retrigger_style_notes(&mut self, frame: u32) {
        if !self.state.running || !self.state.audible || self.state.held.is_empty() {
            return;
        }
        let Some(phrase) = self.phrase() else {
            return;
        };
        let mut indices = FixedVec::<usize, MAX_SOUNDING>::default();
        for i in 0..self.state.sounding_end {
            if let Some(s) = self.state.sounding[i] {
                if s.style.is_some() && !s.pass_through && s.off_tick >= 0.0 {
                    indices.push(i);
                }
            }
        }
        for &i in indices.iter() {
            let Some(s) = self.state.sounding[i] else {
                continue;
            };
            let Some(origin) = s.style else {
                continue;
            };
            let Some(track) = phrase.tracks().get(usize::from(origin.track)) else {
                continue;
            };
            if origin.retrigger == 0 || !self.state.chord_plays(track) {
                self.note_off(frame, i);
                continue;
            }
            let target = self.style_note_pitch(track, origin.source_key, None);
            if target == Some(s.key) {
                continue;
            }
            let (channel, off_tick) = (s.channel, s.off_tick);
            self.note_off(frame, i);
            if let Some(new_key) = target {
                let at = Moment { frame, tick: self.state.tick_at(frame), channel };
                self.note_on_with_style(at, new_key, origin.velocity, off_tick, None, Some(origin));
            }
        }
    }

    /// The most events a moment can need: an on and its off for each note of each event.
    fn moment_cost(&self, phrase: &Phrase, schedule: &[Scheduled]) -> usize {
        let together = schedule.iter().take_while(|s| s.tick == schedule[0].tick);
        let keys = self.state.chord_count();
        together.map(|s| 2 * (keys + phrase.tracks()[usize::from(s.track)].template.len()) + 1).sum()
    }

    /// The earliest pending moment and its clock tick: a note end, a delayed start, an accent start, the next event of
    /// either pass, or a pass's end. At equal ticks the first in this order goes first, note ends before all.
    fn next_moment(&self) -> Option<(f64, Next)> {
        let state = &*self.state;
        let mut next = (f64::INFINITY, None);
        let mut offer = |tick: f64, what: Next| {
            if tick < next.0 {
                next = (tick, Some(what));
            }
        };
        for (i, s) in state.sounding[..state.sounding_end].iter().enumerate() {
            if let Some(s) = s {
                offer(s.off_tick, Next::NoteEnd(i));
            }
        }
        if let Some(start) = state.start_at {
            offer(start, Next::DelayedStart);
        } else if let Some(phrase) = self.phrase().filter(|_| state.running) {
            let upcoming = |schedule: &[Scheduled], pos: f64| {
                let i = schedule.partition_point(|s| s.tick < pos);
                schedule.get(i).filter(|s| s.tick < f64::from(phrase.length)).map(|s| (i, s.tick))
            };
            let length = f64::from(phrase.length);
            match state.accent {
                Accent::Off => {}
                Accent::Waiting(at) => offer(at, Next::AccentStart),
                // Before the normal tracks, so its end at a tick lets the normal events at that tick play.
                Accent::Playing { start, pos } => match upcoming(self.accents, pos) {
                    Some((i, tick)) => offer(start + tick, Next::AccentEvent(i)),
                    None => offer(start + length, Next::AccentEnd),
                },
            }
            match upcoming(self.normal, state.next_pos) {
                Some((i, tick)) => offer(state.origin + tick, Next::Event(i)),
                None => offer(state.origin + length, Next::PassEnd),
            }
        }
        next.1.map(|what| (next.0, what))
    }

    fn advance_to(&mut self, frame: u32) {
        let frame = frame.min(self.state.block_frames);
        while !self.state.overflow {
            let Some((tick, next)) = self.next_moment() else { break };
            // Events belong to the first frame whose clock reaches them; that frame decides the block.
            let at = self.state.frame_at(tick);
            if at >= frame {
                break;
            }
            if let (Next::Event(i) | Next::AccentEvent(i), Some(phrase)) = (next, self.phrase()) {
                let schedule = if matches!(next, Next::Event(_)) { &self.normal[i..] } else { &self.accents[i..] };
                // A moment that plays notes waits for the next block when this one is full (a block's first moment
                // always plays, so a crowded one cannot starve); the position stays where it is.
                if self.state.emitted > 0 && !self.state.room(self.moment_cost(phrase, schedule)) {
                    break;
                }
            }
            // Safety net for a clock or phrase that leaves more to do than a block can afford.
            if self.state.steps == MAX_STEPS {
                self.stop_arp(at);
                break;
            }
            self.state.steps += 1;
            self.play_moment(tick, next, at);
        }
        self.state.cursor_frame = frame;
    }

    fn play_moment(&mut self, tick: f64, next: Next, frame: u32) {
        let state = &mut *self.state;
        match next {
            Next::NoteEnd(i) => self.note_off(frame, i),
            Next::DelayedStart => {
                state.origin = tick;
                state.start_at = None;
                state.next_pos = 0.0;
                if let Accent::Waiting(at) = state.accent {
                    state.accent = Accent::Waiting(at.max(tick));
                }
            }
            Next::AccentStart => state.accent = Accent::Playing { start: tick, pos: 0.0 },
            Next::AccentEnd => state.accent = Accent::Off,
            Next::AccentEvent(i) => {
                let at = self.accents[i].tick;
                self.play_events(i, true, frame, tick);
                if let Accent::Playing { pos, .. } = &mut self.state.accent {
                    *pos = just_past(at);
                }
            }
            Next::Event(i) => {
                if state.mute.is_some_and(|(_, until)| tick >= until) {
                    state.mute = None;
                }
                let at = self.normal[i].tick;
                self.play_events(i, false, frame, tick);
                self.state.next_pos = just_past(at);
            }
            Next::PassEnd => self.end_pass(frame),
        }
    }

    /// Plays the events that share the tick of a schedule's entry `from`. Accent tracks play on top of the normal ones
    /// (measured), from the accent's own start.
    fn play_events(&mut self, from: usize, accent: bool, frame: u32, clock_tick: f64) {
        let Some(phrase) = self.phrase() else { return };
        let muted = !accent && self.state.mute.is_some_and(|(start, _)| clock_tick >= start);
        let entry = |block: &Self, i: usize| if accent { block.accents.get(i) } else { block.normal.get(i) }.copied();
        let tick = entry(self, from).map(|s| s.tick);
        // Style notes starting together on a track are voiced together, after the others. (Events at a tick are in
        // event order, so each track's are next to each other.)
        let mut style = FixedVec::<(u8, StyleNote), 64>::default();
        for i in from.. {
            let Some(s) = entry(self, i).filter(|s| Some(s.tick) == tick) else {
                break;
            };
            let event = &phrase.events[usize::from(s.event)];
            let track = &phrase.tracks()[usize::from(s.track)];
            if let EventKind::Note { source, velocity, gate } = event.kind {
                let grouped = track.select == Select::Style;
                if muted || (grouped && style.push((s.track, StyleNote { key: source.key(), velocity, gate }))) {
                    continue;
                }
            }
            self.play_event(s.track.into(), track, event, frame, clock_tick);
        }
        for group in style.chunk_by(|a, b| a.0 == b.0) {
            let mut notes = FixedVec::<StyleNote, 64>::default();
            for (_, note) in group {
                notes.push(*note);
            }
            self.play_style_group(
                usize::from(group[0].0),
                &phrase.tracks()[usize::from(group[0].0)],
                &notes,
                frame,
                clock_tick,
            );
        }
    }

    /// A pass ends: switch a pending slot at the bar line, climb the octave range, loop or stop.
    fn end_pass(&mut self, frame: u32) {
        let length = self.phrase().map_or(0.0, |p| f64::from(p.length));
        let state = &mut *self.state;
        state.origin += length;
        state.next_pos = 0.0;
        if let Some(slot) = state.pending_slot.take() {
            state.settings.slot = slot;
            state.walks = [None; MAX_TRACKS];
            state.schedule_dirty = true;
            self.update_schedule();
            if self.phrase().is_none() {
                self.stop_arp(frame);
                return;
            }
        }
        let state = &mut *self.state;
        let range = 12 * state.settings.octave_range;
        let step = state.octave_step;
        state.octave_step = if step < range && range > 0 {
            step + 12
        } else if step > range && range < 0 {
            step - 12
        } else {
            0
        };
        if !state.settings.looped {
            state.running = false;
            state.audible = false;
        }
    }
}

/// A style track's note as written.
#[derive(Clone, Copy, Debug, Default)]
struct StyleNote {
    key: u8,
    velocity: u8,
    gate: u32,
}

/// Just past a tick, as a normal number: with flush-to-zero on (some plugins leave it on the audio thread) the denormal
/// just past 0 reads as 0, and tick 0 would play again forever.
fn just_past(tick: f64) -> f64 {
    tick.next_up().max(f64::MIN_POSITIVE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::GuitarVoicing;

    #[test]
    fn data_driven_guitar_voicing_matches_builtin_exhaustively() {
        let voicing = GuitarVoicing::built_in();
        for root in 0..12 {
            for (kind, &shape) in CHORD_SHAPES.iter().enumerate() {
                let third = tone_of(shape, &[4, 3, 5]).unwrap_or(4);
                let fifth = tone_of(shape, &[7, 6, 8]).unwrap_or(7);
                let seventh = tone_of(shape, &[11, 10, 9]);
                for written in 0..=127 {
                    let expected = (48..=95).contains(&written).then(|| guitar_pitch(written, root, kind));
                    let actual = voicing.pitch(written, root, kind, third, fifth, seventh);
                    assert_eq!(actual, expected, "mismatch at root={root} kind={kind} written={written}");
                }
            }
        }
    }
}
