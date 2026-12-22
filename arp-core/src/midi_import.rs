// SPDX-License-Identifier: MIT
//! Standard MIDI File import: a clip becomes a phrase (doc/phrase-format.md), as tools/midi_to_phrase.py does.

use crate::phrase::MAX_EVENTS;
use crate::record::{header, source, Convert};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const PPQ: u32 = 480;
const MAX_FILE: usize = 16 << 20;
const CUT_SHORT: &str = "the file is cut short";

#[derive(Clone, Debug)]
pub struct ImportOptions {
    pub name: String,
    /// Loop length in bars of 4/4; 0: the clip's length rounded up to whole bars (at least one).
    pub bars: u32,
    /// Only this track (from 0); `None`: all tracks.
    pub track: Option<usize>,
    pub convert: Convert,
    /// Chord conversion: the keys the clip was played against; empty: the notes sounding at its first tick.
    pub chord: Vec<u8>,
    /// Reference key for relative notes; `None`: the chord's lowest key, else the first note's.
    pub root: Option<u8>,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            name: String::from("Imported"),
            bars: 0,
            track: None,
            convert: Convert::Chord,
            chord: Vec::new(),
            root: None,
        }
    }
}

/// A channel message at a tick of the file.
struct Message {
    tick: u64,
    status: u8,
    data: [u8; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Note {
    tick: u32,
    key: u8,
    velocity: u8,
    gate: u32,
}

/// Reads a track's bytes; every read past the end is the file cut short.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let (taken, rest) = self.0.split_at_checked(n).ok_or(CUT_SHORT)?;
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }

    fn variable(&mut self) -> Result<u32, &'static str> {
        let mut value = 0;
        for _ in 0..4 {
            let byte = self.byte()?;
            value = value << 7 | u32::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(CUT_SHORT)
    }
}

fn read_track(track: &[u8]) -> Result<Vec<Message>, &'static str> {
    let mut reader = Reader(track);
    let mut messages = Vec::new();
    let mut tick = 0;
    let mut running = None;
    while !reader.0.is_empty() {
        tick += u64::from(reader.variable()?);
        match *reader.0.first().ok_or(CUT_SHORT)? {
            0xFF => {
                let kind = reader.take(2)?[1];
                let length = reader.variable()?;
                reader.take(length as usize)?;
                if kind == 0x2F {
                    break; // the end of the track
                }
                continue;
            }
            0xF0 | 0xF7 => {
                reader.byte()?;
                let length = reader.variable()?;
                reader.take(length as usize)?;
                continue;
            }
            status @ 0x80.. => {
                reader.byte()?;
                running = Some(status);
            }
            _ => {}
        }
        let status = running.ok_or("running status without a status byte")?;
        let data = match status & 0xF0 {
            0xC0 | 0xD0 => [reader.byte()?, 0],
            _ => [reader.byte()?, reader.byte()?],
        };
        messages.push(Message { tick, status, data });
    }
    Ok(messages)
}

/// The file's ticks per quarter and its tracks.
fn read_file(data: &[u8]) -> Result<(u32, Vec<Vec<Message>>), &'static str> {
    if data.len() < 14 || data.len() > MAX_FILE || !data.starts_with(b"MThd") {
        return Err("not a Standard MIDI File");
    }
    let be32 = |b: &[u8]| b[..4].iter().fold(0usize, |v, &b| v << 8 | usize::from(b));
    let count = usize::from(data[10]) << 8 | usize::from(data[11]);
    let division = u32::from(data[12]) << 8 | u32::from(data[13]);
    if division & 0x8000 != 0 {
        return Err("SMPTE time division is not supported");
    }
    if division == 0 {
        return Err("the clip has no ticks per quarter note");
    }
    let mut chunks = data[8..].get(be32(&data[4..])..).unwrap_or_default();
    let mut tracks = Vec::new();
    while chunks.len() >= 8 && tracks.len() < count {
        let (head, rest) = chunks.split_at(8);
        let (body, rest) = rest.split_at_checked(be32(&head[4..])).ok_or(CUT_SHORT)?;
        chunks = rest;
        if head.starts_with(b"MTrk") {
            tracks.push(read_track(body)?);
        }
    }
    Ok((division, tracks))
}

/// A file tick at 480 per quarter, halves to even as Python's `round`.
fn scaled(tick: u64, ppq: u32) -> u32 {
    let (ticks, ppq) = (tick * u64::from(PPQ), u64::from(ppq));
    let (whole, rest) = (ticks / ppq, ticks % ppq);
    (whole + u64::from(2 * rest + (whole & 1) > ppq)) as u32
}

/// The phrase text for the clip; an error for a file that is not a Standard MIDI File, uses SMPTE time, is cut short or
/// empty, or has more events than a phrase holds.
pub fn import_midi(data: &[u8], options: &ImportOptions) -> Result<String, &'static str> {
    let (ppq, tracks) = read_file(data)?;
    let mut messages: Vec<Message> = Vec::new();
    for (index, track) in tracks.into_iter().enumerate() {
        if options.track.is_none_or(|only| only == index) {
            messages.extend(track);
        }
    }
    messages.sort_by_key(|m| m.tick);

    let mut open: BTreeMap<u8, VecDeque<(u32, u8)>> = BTreeMap::new(); // key -> (start, velocity), first in first out
    let mut notes: Vec<Note> = Vec::new();
    let mut lines: Vec<(u32, String)> = Vec::new();
    for Message { tick, status, data: [a, b] } in messages {
        let tick = scaled(tick, ppq);
        match status & 0xF0 {
            0x90 if b > 0 => open.entry(a).or_default().push_back((tick, b)),
            0x80 | 0x90 => {
                if let Some((start, velocity)) = open.get_mut(&a).and_then(VecDeque::pop_front) {
                    notes.push(Note { tick: start, key: a, velocity, gate: tick.saturating_sub(start).max(1) });
                }
            }
            0xB0 => lines.push((tick, format!("  cc {tick} {a} {b}\n"))),
            0xE0 => {
                let bend = (i32::from(a) | i32::from(b) << 7) - 8192;
                lines.push((tick, format!("  bend {tick} {bend}\n")));
            }
            0xD0 => lines.push((tick, format!("  pressure {tick} {a}\n"))),
            _ => {}
        }
    }
    let note_ends = notes.iter().map(|n| n.tick.saturating_add(n.gate));
    let end = note_ends.chain(lines.iter().map(|l| l.0)).max().unwrap_or(0);
    // Notes never released end with the clip.
    for (key, starts) in open {
        let gate = |start| end.saturating_sub(start).max(1);
        notes.extend(starts.into_iter().map(|(tick, velocity)| Note { tick, key, velocity, gate: gate(tick) }));
    }
    if notes.is_empty() && lines.is_empty() {
        return Err("the clip has no notes or controllers");
    }
    notes.sort_unstable();

    let mut chord = options.chord.clone();
    if options.convert == Convert::Chord && chord.is_empty() {
        chord = notes.iter().take_while(|n| n.tick == notes[0].tick).map(|n| n.key).collect();
    }
    chord.sort_unstable();
    chord.dedup();
    let root = options.root.or(chord.first().copied()).or(notes.first().map(|n| n.key)).unwrap_or(60);
    let bar = 4 * PPQ;
    let bars = if options.bars > 0 { options.bars } else { end.div_ceil(bar).max(1) };
    let length = bars.saturating_mul(bar);

    let notes = notes.iter().map(|n| {
        let source = source(n.key, options.convert, &chord, i32::MAX);
        (n.tick, format!("  note {} {source} v{} g{}\n", n.tick, n.velocity, n.gate))
    });
    let mut body: Vec<(u32, String)> = notes.chain(lines).filter(|l| l.0 < length).collect();
    if body.len() > MAX_EVENTS {
        return Err("the clip has more events than a phrase holds");
    }
    body.sort_by_key(|l| l.0);
    let mut out = header(&options.name.replace('"', "'"), length, root.into());
    out.extend(body.into_iter().map(|l| l.1));
    Ok(out + "end\n")
}
