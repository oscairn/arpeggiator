// SPDX-License-Identifier: MIT
//! Data-driven arpeggiator model: style-track chord-transposition cells and guitar chord voicing rules.
//!
//! Fixed-capacity, `no_std`, and real-time safe: [`ArpModel`] holds bounded inline storage with no heap allocation
//! during playback.

use crate::fixed::FixedVec;
use crate::style_tables::{pack_key, CELLS};

/// Most style-transposition table cells an [`ArpModel`] holds.
pub const MAX_STYLE_CELLS: usize = 4096;
/// Most parametric guitar chord shapes an [`ArpModel`] holds.
pub const MAX_GUITAR_SHAPES: usize = 12;
/// Most explicit per-`(root, chord_type)` guitar voicing overrides an [`ArpModel`] holds.
pub const MAX_GUITAR_OVERRIDES: usize = 512;
/// Number of chord types (0..33) supported by guitar voicing overrides.
pub const GUITAR_CHORD_TYPES: usize = 34;

/// Role of a voice slot inside a [`GuitarShape`].
pub mod guitar_role {
    /// Fixed semitone offset from `bass_midi[root]`.
    pub const FIXED: u8 = 0;
    /// Chord 3rd (default 4) + `offset`.
    pub const THIRD: u8 = 1;
    /// Chord 5th (default 7) + `offset`.
    pub const FIFTH: u8 = 2;
    /// Chord 7th + `offset`, or `fallback` when the chord has no 7th.
    pub const SEVENTH_OR: u8 = 3;
}

/// One voice slot in a [`GuitarShape`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuitarSlot {
    /// One of [`guitar_role`].
    pub role: u8,
    /// Semitone offset added to the role's tone (or fixed offset for [`guitar_role::FIXED`]).
    pub offset: i8,
    /// Fallback semitone offset from `bass_midi[root]` when [`guitar_role::SEVENTH_OR`] has no 7th.
    pub fallback: i8,
}

impl GuitarSlot {
    pub const fn fixed(offset: i8) -> Self {
        Self { role: guitar_role::FIXED, offset, fallback: 0 }
    }
    pub const fn third(offset: i8) -> Self {
        Self { role: guitar_role::THIRD, offset, fallback: 0 }
    }
    pub const fn fifth(offset: i8) -> Self {
        Self { role: guitar_role::FIFTH, offset, fallback: 0 }
    }
    pub const fn seventh_or(offset: i8, fallback: i8) -> Self {
        Self { role: guitar_role::SEVENTH_OR, offset, fallback }
    }

    fn resolve(self, third: i32, fifth: i32, seventh: Option<i32>) -> i32 {
        match self.role {
            guitar_role::THIRD => third + i32::from(self.offset),
            guitar_role::FIFTH => fifth + i32::from(self.offset),
            guitar_role::SEVENTH_OR => seventh.map_or(i32::from(self.fallback), |sv| sv + i32::from(self.offset)),
            _ => i32::from(self.offset),
        }
    }
}

/// Six voice slots (5 guitar strings + the `pc == 4` bass-third slot) for one chord shape.
pub type GuitarShape = [GuitarSlot; 6];

/// Explicit per-`(root, chord_type)` guitar voicing override: 6 semitone offsets above `bass_midi[root]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuitarOverride {
    /// Packed `root * 34 + chord_type`, sorted in [`GuitarVoicing::overrides`].
    pub key: u16,
    pub offsets: [i8; 6],
}

impl GuitarOverride {
    pub const fn pack_key(root: u8, chord_type: u8) -> Option<u16> {
        if root >= 12 || chord_type as usize >= GUITAR_CHORD_TYPES {
            return None;
        }
        Some(root as u16 * GUITAR_CHORD_TYPES as u16 + chord_type as u16)
    }

    pub const fn new(root: u8, chord_type: u8, offsets: [i8; 6]) -> Option<Self> {
        match Self::pack_key(root, chord_type) {
            Some(key) => Some(Self { key, offsets }),
            None => None,
        }
    }
}

/// Data-driven guitar chord voicing rules (`T 2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuitarVoicing {
    /// Active source key range (inclusive); source notes outside this range are muted.
    pub key_low: u8,
    pub key_high: u8,
    /// Bass MIDI note for each chord root `0..12` (C..B).
    pub bass_midi: [u8; 12],
    /// For each source pitch class `0..12`: `(slot_index 0..=5, chromatic_offset)`.
    pub pc_map: [(u8, i8); 12],
    /// Shape index (`0..shapes.len()`) for each chord root `0..12`.
    pub root_shape: [u8; 12],
    /// Parametric chord shapes.
    pub shapes: FixedVec<GuitarShape, MAX_GUITAR_SHAPES>,
    /// Sorted explicit `(root, chord_type)` overrides.
    pub overrides: FixedVec<GuitarOverride, MAX_GUITAR_OVERRIDES>,
}

/// Built-in bass MIDI notes for roots C..B (E2=40..D#3=51).
pub const DEFAULT_GUITAR_BASS: [u8; 12] = [48, 49, 50, 51, 40, 41, 42, 43, 44, 45, 46, 47];

/// Built-in pitch-class to `(slot, chromatic_offset)` mapping.
pub const DEFAULT_GUITAR_PC_MAP: [(u8, i8); 12] =
    [(0, 0), (0, 1), (0, 2), (0, 3), (5, 0), (1, 0), (1, 1), (2, 0), (2, 1), (3, 0), (3, 1), (4, 0)];

/// Built-in shape index per root (C..D# -> 0, E..F# -> 1, G..B -> 2).
pub const DEFAULT_GUITAR_ROOT_SHAPE: [u8; 12] = [0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 2, 2];

/// Built-in 3-shape guitar chord voicing recipes.
pub const DEFAULT_GUITAR_SHAPES: [GuitarShape; 3] = [
    // Shape 0 (C..D#): [bass, +fifth, +seventh_or_12, +12+third, +12+fifth, +third]
    [
        GuitarSlot::fixed(0),
        GuitarSlot::fifth(0),
        GuitarSlot::seventh_or(0, 12),
        GuitarSlot::third(12),
        GuitarSlot::fifth(12),
        GuitarSlot::third(0),
    ],
    // Shape 1 (E..F#): [bass, +12, +12+fifth, +12+seventh_or_24, +24+third, +third]
    [
        GuitarSlot::fixed(0),
        GuitarSlot::fixed(12),
        GuitarSlot::fifth(12),
        GuitarSlot::seventh_or(12, 24),
        GuitarSlot::third(24),
        GuitarSlot::third(0),
    ],
    // Shape 2 (G..B): [bass, +12, +12+third, +12+fifth, +12+seventh_or_24, +third]
    [
        GuitarSlot::fixed(0),
        GuitarSlot::fixed(12),
        GuitarSlot::third(12),
        GuitarSlot::fifth(12),
        GuitarSlot::seventh_or(12, 24),
        GuitarSlot::third(0),
    ],
];

/// Built-in per-`(root, chord_type)` overrides for the measured Yamaha guitar voicing:
/// - `m7`, `m7(9)`, `m7(11)` on roots C..D# use `[0, 7, 12, 15, 22, 3]`
/// - `D#` (`root == 3`) with major 3rd and perfect 5th uses `s1 = 4` (major 3rd) instead of `7`.
///
/// Sorted by `root * 34 + chord_type`.
pub const DEFAULT_GUITAR_OVERRIDES: [GuitarOverride; 29] = [
    // root 0 (C): m7 (10), m7(9) (13), m7(11) (14)
    GuitarOverride { key: 10, offsets: [0, 7, 12, 15, 22, 3] },
    GuitarOverride { key: 13, offsets: [0, 7, 12, 15, 22, 3] },
    GuitarOverride { key: 14, offsets: [0, 7, 12, 15, 22, 3] },
    // root 1 (C#): m7 (10), m7(9) (13), m7(11) (14)
    GuitarOverride { key: 34 + 10, offsets: [0, 7, 12, 15, 22, 3] },
    GuitarOverride { key: 34 + 13, offsets: [0, 7, 12, 15, 22, 3] },
    GuitarOverride { key: 34 + 14, offsets: [0, 7, 12, 15, 22, 3] },
    // root 2 (D): m7 (10), m7(9) (13), m7(11) (14)
    GuitarOverride { key: 68 + 10, offsets: [0, 7, 12, 15, 22, 3] },
    GuitarOverride { key: 68 + 13, offsets: [0, 7, 12, 15, 22, 3] },
    GuitarOverride { key: 68 + 14, offsets: [0, 7, 12, 15, 22, 3] },
    // root 3 (D#/Eb): major-3rd + perfect-5th chords (s1 = 4) and m7 family
    GuitarOverride { key: 102, offsets: [0, 4, 12, 16, 19, 4] }, // 0: M
    GuitarOverride { key: 102 + 1, offsets: [0, 4, 9, 16, 19, 4] }, // 1: 6
    GuitarOverride { key: 102 + 2, offsets: [0, 4, 11, 16, 19, 4] }, // 2: M7
    GuitarOverride { key: 102 + 3, offsets: [0, 4, 11, 16, 19, 4] }, // 3: M7#11
    GuitarOverride { key: 102 + 4, offsets: [0, 4, 12, 16, 19, 4] }, // 4: add9
    GuitarOverride { key: 102 + 5, offsets: [0, 4, 11, 16, 19, 4] }, // 5: M7(9)
    GuitarOverride { key: 102 + 6, offsets: [0, 4, 9, 16, 19, 4] }, // 6: 6(9)
    GuitarOverride { key: 102 + 10, offsets: [0, 7, 12, 15, 22, 3] }, // 10: m7
    GuitarOverride { key: 102 + 13, offsets: [0, 7, 12, 15, 22, 3] }, // 13: m7(9)
    GuitarOverride { key: 102 + 14, offsets: [0, 7, 12, 15, 22, 3] }, // 14: m7(11)
    GuitarOverride { key: 102 + 19, offsets: [0, 4, 10, 16, 19, 4] }, // 19: 7
    GuitarOverride { key: 102 + 22, offsets: [0, 4, 10, 16, 19, 4] }, // 22: 7(9)
    GuitarOverride { key: 102 + 23, offsets: [0, 4, 10, 16, 19, 4] }, // 23: 7#11
    GuitarOverride { key: 102 + 24, offsets: [0, 4, 10, 16, 19, 4] }, // 24: 7(13)
    GuitarOverride { key: 102 + 25, offsets: [0, 4, 10, 16, 19, 4] }, // 25: 7b9
    GuitarOverride { key: 102 + 26, offsets: [0, 4, 10, 16, 19, 4] }, // 26: 7b13
    GuitarOverride { key: 102 + 27, offsets: [0, 4, 10, 16, 19, 4] }, // 27: 7#9
    GuitarOverride { key: 102 + 30, offsets: [0, 4, 12, 16, 19, 4] }, // 30: 1+8
    GuitarOverride { key: 102 + 31, offsets: [0, 4, 12, 16, 19, 4] }, // 31: 1+5
    GuitarOverride { key: 102 + 33, offsets: [0, 4, 12, 16, 19, 4] }, // 33: 1+2+5
];

impl Default for GuitarVoicing {
    fn default() -> Self {
        Self::built_in()
    }
}

impl GuitarVoicing {
    /// The built-in measured guitar voicing.
    pub fn built_in() -> Self {
        Self {
            key_low: 48,
            key_high: 95,
            bass_midi: DEFAULT_GUITAR_BASS,
            pc_map: DEFAULT_GUITAR_PC_MAP,
            root_shape: DEFAULT_GUITAR_ROOT_SHAPE,
            shapes: FixedVec::from_slice(&DEFAULT_GUITAR_SHAPES),
            overrides: FixedVec::from_slice(&DEFAULT_GUITAR_OVERRIDES),
        }
    }

    /// Maps a guitar-string source key to the held chord's MIDI pitch, or `None` if outside `key_low..=key_high`.
    pub fn pitch(
        &self,
        written: i32,
        root: usize,
        kind: usize,
        third: i32,
        fifth: i32,
        seventh: Option<i32>,
    ) -> Option<i32> {
        if written < i32::from(self.key_low) || written > i32::from(self.key_high) {
            return None;
        }
        let root = root % 12;
        let bass = i32::from(self.bass_midi[root]);
        let pc = written.rem_euclid(12) as usize;
        let (slot_idx, chromatic) = self.pc_map[pc];
        let slot_idx = usize::from(slot_idx).min(5);
        let key = u16::try_from(root * GUITAR_CHORD_TYPES + kind).ok();
        let offset = if let Some(found) = key.and_then(|k| self.overrides.binary_search_by_key(&k, |o| o.key).ok()) {
            i32::from(self.overrides[found].offsets[slot_idx])
        } else if let Some(shape) = self.shapes.get(usize::from(self.root_shape[root])) {
            shape[slot_idx].resolve(third, fifth, seventh)
        } else {
            0
        };
        Some(bass + offset + i32::from(chromatic))
    }
}

/// A complete data-driven arpeggiator model: style-transposition table cells and guitar chord voicing rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArpModel {
    /// Sorted `(packed_key, semitones)` style-transposition cells.
    pub cells: FixedVec<(u32, i8), MAX_STYLE_CELLS>,
    /// Guitar chord voicing rules (`T 2`).
    pub guitar: GuitarVoicing,
}

impl Default for ArpModel {
    fn default() -> Self {
        Self::built_in()
    }
}

impl ArpModel {
    /// The built-in default model (the measured 971 style-table cells and 3-shape guitar voicing).
    pub fn built_in() -> Self {
        Self { cells: FixedVec::from_slice(&CELLS), guitar: GuitarVoicing::built_in() }
    }

    /// Packs `(kind, table, source, chord_type, degree)` into the cell key, or `None` if out of range.
    pub const fn pack_style_key(kind: u8, table: u8, source: u8, chord_type: u8, degree: u8) -> Option<u32> {
        pack_key(kind, table, source, chord_type, degree)
    }

    /// Looks up a style-transposition cell in `self.cells`.
    pub fn style_change(&self, kind: u8, table: u8, source: u8, chord_type: usize, degree: i32) -> Option<i32> {
        let chord_type = u8::try_from(chord_type).ok()?;
        let degree = u8::try_from(degree).ok()?;
        let key = pack_key(kind, table, source, chord_type, degree)?;
        let cell = self.cells.binary_search_by_key(&key, |c| c.0).ok()?;
        Some(i32::from(self.cells[cell].1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_overrides_are_strictly_sorted() {
        for pair in DEFAULT_GUITAR_OVERRIDES.windows(2) {
            assert!(pair[0].key < pair[1].key, "DEFAULT_GUITAR_OVERRIDES not strictly sorted at {:?}", pair);
        }
    }

    #[test]
    fn built_in_model_matches_static_style_tables() {
        let model = ArpModel::built_in();
        assert_eq!(model.cells.len(), CELLS.len());
        for &(key, semitones) in &CELLS {
            let deg = (key % 12) as i32;
            let r = key / 12;
            let ct = (r % 35) as usize;
            let r = r / 35;
            let st = (r % 35) as u8;
            let r = r / 35;
            let table = (r % 11) as u8;
            let kind = (r / 11) as u8;
            assert_eq!(model.style_change(kind, table, st, ct, deg), Some(i32::from(semitones)));
        }
    }
}
