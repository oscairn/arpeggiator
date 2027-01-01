// SPDX-License-Identifier: MIT
//! The parameters: ids, ranges, defaults and texts (docs/parameters.md), and their values.

use arp_core::player::{ChangeTiming, HoldMode, KeyMode, Settings, TriggerMode, VelocityMode, SLOTS};
use std::array;
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

/// How a value reads.
#[derive(Clone, Copy)]
pub enum Text {
    /// A name per value, from the lowest.
    Names(&'static [&'static str]),
    Number,
    Percent,
    /// Counted from 1.
    Slot,
    /// 0 reads "Off".
    OffNumber,
    /// A key, 60 = C3.
    Key,
}

pub struct Param {
    pub name: &'static str,
    pub module: &'static str,
    pub min: i32,
    pub max: i32,
    pub default: i32,
    pub text: Text,
}

/// Parameter ids. They count up from 1 in the order of [`PARAMS`]; saved states and hosts name parameters by them.
pub mod id {
    pub const SWITCH: u32 = 1;
    pub const HOLD: u32 = 2;
    pub const KEY_MODE: u32 = 3;
    pub const VELOCITY_MODE: u32 = 4;
    pub const TRIGGER: u32 = 5;
    pub const LOOP: u32 = 6;
    pub const PLAY_ONLY: u32 = 7;
    pub const UNIT: u32 = 8;
    pub const QUANTIZE: u32 = 9;
    pub const STRENGTH: u32 = 10;
    pub const SWING: u32 = 11;
    pub const VELOCITY_RATE: u32 = 12;
    pub const GATE_RATE: u32 = 13;
    pub const OCTAVE_RANGE: u32 = 14;
    pub const OUTPUT_OCTAVE: u32 = 15;
    pub const NOTE_LOW: u32 = 16;
    pub const NOTE_HIGH: u32 = 17;
    pub const VELOCITY_LOW: u32 = 18;
    pub const VELOCITY_HIGH: u32 = 19;
    pub const CHANGE_TIMING: u32 = 20;
    pub const ACCENT: u32 = 21;
    pub const ACCENT_QUANTIZE: u32 = 22;
    pub const SFX: u32 = 23;
    pub const SFX_VELOCITY: u32 = 24;
    pub const SFX_KEY_VELOCITY: u32 = 25;
    pub const FIXED_SD_BD: u32 = 26;
    pub const SYNC: u32 = 27;
    pub const SLOT: u32 = 28;
    /// Of slot 1; the other slots' follow.
    pub const SLOT_VELOCITY: u32 = 29;
    pub const SLOT_GATE: u32 = 37;
    pub const RECORD: u32 = 45;
    pub const RECORD_BARS: u32 = 46;
    pub const RECORD_CONVERT: u32 = 47;
    pub const CHORD_SOURCE: u32 = 48;
    pub const PERFORMANCE_SWITCH: u32 = 49;
}

const OFF_ON: Text = Text::Names(&["Off", "On"]);

const fn param(module: &'static str, name: &'static str, range: [i32; 2], default: i32, text: Text) -> Param {
    Param { name, module, min: range[0], max: range[1], default, text }
}

const fn offset(name: &'static str) -> Param {
    param("Phrases", name, [-100, 100], 0, Text::Percent)
}

pub static PARAMS: [Param; 49] = {
    use Text::{Key, Names, Number, OffNumber, Percent, Slot};
    [
        param("Arpeggio", "Switch", [0, 1], 1, OFF_ON),
        param("Arpeggio", "Hold", [0, 2], 1, Names(&["Sync-Off", "Off", "On"])),
        param("Arpeggio", "Key Mode", [0, 4], 0, Names(&["Sort", "Thru", "Direct", "Sort+Direct", "Thru+Direct"])),
        param("Arpeggio", "Velocity Mode", [0, 1], 0, Names(&["Original", "Thru"])),
        param("Arpeggio", "Trigger", [0, 1], 0, Names(&["Gate", "Toggle"])),
        param("Arpeggio", "Loop", [0, 1], 1, OFF_ON),
        param("Arpeggio", "Play Only", [0, 1], 0, OFF_ON),
        param(
            "Timing",
            "Unit Multiply",
            [0, 9],
            3,
            Names(&["50%", "66%", "75%", "100%", "133%", "150%", "200%", "266%", "300%", "400%"]),
        ),
        param("Timing", "Quantize Value", [0, 6], 2, Names(&["1/32", "1/16T", "1/16", "1/8T", "1/8", "1/4T", "1/4"])),
        param("Timing", "Quantize Strength", [0, 100], 0, Percent),
        param("Timing", "Swing", [-240, 240], 0, Number),
        param("Arpeggio", "Velocity Rate", [0, 200], 100, Percent),
        param("Arpeggio", "Gate Rate", [0, 200], 100, Percent),
        param("Arpeggio", "Octave Range", [-3, 3], 0, Number),
        param("Arpeggio", "Output Octave", [-10, 10], 0, Number),
        param("Limits", "Note Low", [0, 127], 0, Key),
        param("Limits", "Note High", [0, 127], 127, Key),
        param("Limits", "Velocity Low", [1, 127], 1, Number),
        param("Limits", "Velocity High", [1, 127], 127, Number),
        param("Timing", "Change Timing", [0, 1], 1, Names(&["Real-time", "Measure"])),
        param("Accent and SFX", "Accent Threshold", [0, 127], 0, OffNumber),
        param("Accent and SFX", "Accent Quantize", [0, 1], 1, OFF_ON),
        param("Accent and SFX", "Random SFX", [0, 1], 1, OFF_ON),
        param("Accent and SFX", "SFX Velocity Offset", [-64, 63], 0, Number),
        param("Accent and SFX", "SFX Key Velocity", [0, 1], 1, OFF_ON),
        param("Arpeggio", "Fixed SD/BD", [0, 1], 0, OFF_ON),
        param(
            "Timing",
            "Sync Quantize",
            [0, 7],
            0,
            Names(&["Off", "1/32", "1/16T", "1/16", "1/8T", "1/8", "1/4T", "1/4"]),
        ),
        param("Phrases", "Slot", [0, 7], 0, Slot),
        offset("Slot 1 Velocity Offset"),
        offset("Slot 2 Velocity Offset"),
        offset("Slot 3 Velocity Offset"),
        offset("Slot 4 Velocity Offset"),
        offset("Slot 5 Velocity Offset"),
        offset("Slot 6 Velocity Offset"),
        offset("Slot 7 Velocity Offset"),
        offset("Slot 8 Velocity Offset"),
        offset("Slot 1 Gate Offset"),
        offset("Slot 2 Gate Offset"),
        offset("Slot 3 Gate Offset"),
        offset("Slot 4 Gate Offset"),
        offset("Slot 5 Gate Offset"),
        offset("Slot 6 Gate Offset"),
        offset("Slot 7 Gate Offset"),
        offset("Slot 8 Gate Offset"),
        param("Record", "Record", [0, 1], 0, Names(&["Off", "Armed"])),
        param("Record", "Record Bars", [1, 8], 1, Number),
        param("Record", "Record Convert", [0, 2], 2, Names(&["Fixed", "Relative", "Chord"])),
        // Where the phrase's chord comes from: the keys the arpeggiator holds, or the part's chord (oscairn.harmony).
        param("Arpeggio", "Chord Source", [0, 1], 0, Names(&["Own keys", "Harmony"])),
        // The Performance-level arpeggio switch: one host control can drive it on every part's arpeggiator.
        param("Arpeggio", "Performance Arp Switch", [0, 1], 1, OFF_ON),
    ]
};

pub fn index_of(id: u32) -> Option<usize> {
    let index = id.checked_sub(1)? as usize;
    (index < PARAMS.len()).then_some(index)
}

impl Param {
    pub fn is_enum(&self) -> bool {
        matches!(self.text, Text::Names(_))
    }

    /// The whole value in range nearest to `value`.
    fn clean(&self, value: f64) -> i32 {
        value.round().clamp(self.min.into(), self.max.into()) as i32
    }

    /// The text of a value; one outside the range reads as the nearest inside, one that is not finite as the default.
    pub fn value_to_text(&self, value: f64) -> String {
        const KEYS: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
        let value = if value.is_finite() { self.clean(value) } else { self.default };
        match self.text {
            Text::Names(names) => names[(value - self.min) as usize].into(),
            Text::Percent => format!("{value}%"),
            Text::Slot => (value + 1).to_string(),
            Text::OffNumber if value == 0 => "Off".into(),
            Text::Key => format!("{}{}", KEYS[(value % 12) as usize], value / 12 - 2),
            Text::Number | Text::OffNumber => value.to_string(),
        }
    }

    /// The finite number a text starts with, as `strtod` reads decimal ones.
    pub fn text_to_value(&self, text: &str) -> Option<f64> {
        let text = text.trim_start();
        let ends = text.char_indices().map(|(at, c)| at + c.len_utf8()).rev();
        let value: f64 = ends.into_iter().find_map(|end| text[..end].parse::<f64>().ok().filter(|v| v.is_finite()))?;
        Some(if matches!(self.text, Text::Slot) { value - 1.0 } else { value })
    }
}

/// The parameter values, shared by the threads: always in range.
pub struct Values([AtomicI32; PARAMS.len()]);

impl Default for Values {
    fn default() -> Self {
        Self(array::from_fn(|i| AtomicI32::new(PARAMS[i].default)))
    }
}

impl Values {
    pub fn get(&self, id: u32) -> i32 {
        index_of(id).map_or(0, |i| self.0[i].load(Relaxed))
    }

    /// Sets the nearest whole value in range; an unknown id or a value that is not finite changes nothing.
    pub fn set(&self, id: u32, value: f64) {
        if let Some(i) = index_of(id).filter(|_| value.is_finite()) {
            self.0[i].store(PARAMS[i].clean(value), Relaxed);
        }
    }

    /// The player's settings; `recording` keeps the arpeggio off.
    pub fn settings(&self, recording: bool) -> Settings {
        const GRIDS: [i32; 7] = [60, 80, 120, 160, 240, 320, 480];
        let on = |id| self.get(id) != 0;
        let index = |id| self.get(id) as usize; // these start at 0
        let offsets = |first: u32| array::from_fn::<_, SLOTS, _>(|slot| self.get(first + slot as u32));
        Settings {
            on: on(id::SWITCH) && on(id::PERFORMANCE_SWITCH) && !recording,
            hold: [HoldMode::SyncOff, HoldMode::Off, HoldMode::On][index(id::HOLD)],
            key_mode: [KeyMode::Sort, KeyMode::Thru, KeyMode::Direct, KeyMode::SortDirect, KeyMode::ThruDirect]
                [index(id::KEY_MODE)],
            velocity_mode: [VelocityMode::Original, VelocityMode::Thru][index(id::VELOCITY_MODE)],
            trigger: [TriggerMode::Gate, TriggerMode::Toggle][index(id::TRIGGER)],
            change_timing: [ChangeTiming::Realtime, ChangeTiming::Measure][index(id::CHANGE_TIMING)],
            looped: on(id::LOOP),
            play_only: on(id::PLAY_ONLY),
            unit: index(id::UNIT),
            quantize_ticks: GRIDS[index(id::QUANTIZE)],
            quantize_strength: self.get(id::STRENGTH),
            swing: self.get(id::SWING),
            velocity_rate: self.get(id::VELOCITY_RATE),
            gate_rate: self.get(id::GATE_RATE),
            octave_range: self.get(id::OCTAVE_RANGE),
            output_octave: self.get(id::OUTPUT_OCTAVE),
            note_low: self.get(id::NOTE_LOW),
            note_high: self.get(id::NOTE_HIGH),
            velocity_low: self.get(id::VELOCITY_LOW),
            velocity_high: self.get(id::VELOCITY_HIGH),
            accent_threshold: self.get(id::ACCENT),
            accent_quantize: on(id::ACCENT_QUANTIZE),
            random_sfx: on(id::SFX),
            sfx_velocity_offset: self.get(id::SFX_VELOCITY),
            sfx_key_velocity: on(id::SFX_KEY_VELOCITY),
            fixed_sd_bd: on(id::FIXED_SD_BD),
            sync_quantize: index(id::SYNC).checked_sub(1).map_or(0, |grid| GRIDS[grid]),
            slot: index(id::SLOT),
            slot_velocity_offset: offsets(id::SLOT_VELOCITY),
            slot_gate_offset: offsets(id::SLOT_GATE),
            harmony_chord: on(id::CHORD_SOURCE),
        }
    }
}
