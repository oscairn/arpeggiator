// SPDX-License-Identifier: MIT
//! The arpeggiator without its plugin: the phrase format ([`phrase`]), the player that turns held keys into timed
//! notes and controllers ([`player`]), recording ([`record`]) and MIDI file import ([`midi_import`]).
//!
//! Playing, parsing a phrase and capturing a recording use fixed storage and never allocate. Only the functions that
//! return text (`write_phrase`, `recorded_phrase`, `import_midi`) need an allocator.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod fixed;
pub mod midi_import;
pub mod model;
pub mod phrase;
pub mod player;
pub mod record;
mod style_tables;

pub use fixed::FixedVec;
