// SPDX-License-Identifier: MIT
//! A phrase: timed events on up to [`MAX_TRACKS`] tracks that play together. Each note names its pitch absolutely,
//! relative to the lowest held key, or by its position in the track's note list (template notes, then held keys).
//! Fixed capacity, so a phrase can be parsed and swapped without allocating. The text form is documented in
//! doc/phrase-format.md.

use crate::fixed::FixedVec;
use alloc::vec::Vec;
use core::fmt;

pub const MAX_TRACKS: usize = 16;
/// Per phrase, all tracks together.
pub const MAX_EVENTS: usize = 4096;
pub const MAX_TEMPLATE: usize = 32;
pub const MAX_RANDOMIZE: usize = 4;
pub const MAX_SFX: usize = 8;
/// Bytes of a name or author, the ending zero of the first implementation included: 63 are kept.
pub const NAME_SIZE: usize = 64;
/// Bytes of the tags, counted as in [`NAME_SIZE`].
pub const TAGS_SIZE: usize = 128;
/// `held MIN any`
pub const ANY_COUNT: u8 = 128;

/// Where a note's pitch comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `k60`: this key (on style tracks: the source pitch to transpose).
    Key(u8),
    /// `r60`: this key moved by (lowest held key - track root).
    Relative(u8),
    /// `p2+1`: note-list position 2, one octave up. `p2/k64`: position 2 when the list has it, otherwise key 64.
    Position { index: u8, octave: i8, fallback: Option<u8> },
}

impl Source {
    /// The key the source names, 0 for a position without a fallback.
    pub(crate) fn key(self) -> u8 {
        match self {
            Source::Key(key) | Source::Relative(key) => key,
            Source::Position { fallback, .. } => fallback.unwrap_or(0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// `velocity` 1..127, `gate` the length in ticks.
    Note {
        source: Source,
        velocity: u8,
        gate: u32,
    },
    Control {
        number: u8,
        value: u8,
    },
    /// -8192..8191
    Bend(i16),
    Pressure(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub tick: u32,
    pub kind: EventKind,
}

impl Default for Event {
    fn default() -> Self {
        Self { tick: 0, kind: EventKind::Pressure(0) }
    }
}

/// How a track turns a note event into keys from its note list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Select {
    /// The event's position; none when the list is shorter.
    #[default]
    Index,
    /// ... the last entry when the list is shorter.
    IndexLast,
    /// ... the first held key when the list is shorter.
    IndexFirst,
    /// The position walks the list up and down, ends played once.
    Bounce,
    /// ... ends played twice.
    Bounce2,
    /// The position modulo the list length.
    Cycle,
    /// The walkers: one step per note event, positions ignored, across the track's octaves.
    Up,
    Down,
    /// Turning notes played once.
    UpDown,
    /// Turning notes played twice.
    UpDown2,
    Random,
    /// Source pitches transposed to the held chord.
    Style,
}

const SELECTS: [(&str, Select); 12] = [
    ("index", Select::Index),
    ("index-last", Select::IndexLast),
    ("index-first", Select::IndexFirst),
    ("bounce", Select::Bounce),
    ("bounce2", Select::Bounce2),
    ("cycle", Select::Cycle),
    ("up", Select::Up),
    ("down", Select::Down),
    ("updown", Select::UpDown),
    ("updown2", Select::UpDown2),
    ("random", Select::Random),
    ("style", Select::Style),
];

/// What a track's note list holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keys {
    /// The held keys.
    #[default]
    Held,
    /// Template notes, then the held keys.
    TemplateHeld,
    /// Template notes, then the held keys except the first.
    TemplateUpper,
}

const KEYS: [(&str, Keys); 3] =
    [("held", Keys::Held), ("template+held", Keys::TemplateHeld), ("template+upper", Keys::TemplateUpper)];
const RULES: [&str; 3] = ["low", "mid", "high"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TemplateNote {
    pub key: u8,
    /// Moves with the held chord.
    pub follows: bool,
}

/// Random spreads for the notes inside a key and velocity window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Randomize {
    pub key_low: u8,
    pub key_high: u8,
    pub vel_low: u8,
    pub vel_high: u8,
    pub key_min: i8,
    pub key_max: i8,
    pub vel_min: i8,
    pub vel_max: i8,
}

/// Style tracks: how a source note written for the style's root and type follows the held chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyleRule {
    /// 0 root transposition, 1 root fixed, 2 guitar.
    pub transpose: u8,
    /// Note transposition table 0..10.
    pub table: u8,
    /// Follow the bass note of an on-bass chord.
    pub bass: bool,
    /// 0..11, wrap point for root transposition.
    pub high_key: u8,
    /// Result range; bit 7 set: mute instead of folding.
    pub low: u8,
    pub high: u8,
    /// On a chord change: 0 stop, 1-2 bend, 3-4 retrigger.
    pub retrigger: u8,
}

impl Default for StyleRule {
    fn default() -> Self {
        Self { transpose: 0, table: 0, bass: false, high_key: 6, low: 0, high: 127, retrigger: 1 }
    }
}

#[derive(Clone, Debug)]
pub struct Track {
    pub select: Select,
    pub keys: Keys,
    /// Plays only while an accent is active.
    pub accent: bool,
    /// The track's notes play only within this held count.
    pub min_held: u8,
    pub max_held: u8,
    /// Walkers: octaves walked, 1..4.
    pub octaves: u8,
    /// IndexLast, IndexFirst, Bounce, Cycle: positions from here on go up an octave.
    pub lift: u8,
    /// Reference key for relative sources.
    pub root: u8,
    /// 0 = the channel of the played keys, else 1..16.
    pub channel: u8,
    pub template_key: u8,
    pub template: FixedVec<TemplateNote, MAX_TEMPLATE>,
    pub randomize: FixedVec<Randomize, MAX_RANDOMIZE>,
    /// Chord roots that let style notes and controllers play.
    pub root_mask: u16,
    /// Chord types that do, 0..34.
    pub type_mask: u64,
    pub style_root: u8,
    pub style_type: u8,
    pub style_low: u8,
    pub style_high: u8,
    /// Source below, inside, above the style range.
    pub rules: [StyleRule; 3],
    /// The track's events are `events[first..first + count]` of the phrase, sorted by tick.
    pub first: usize,
    pub count: usize,
}

const ALL_ROOTS: u16 = 0xFFF;
const ALL_TYPES: u64 = 0x7_FFFF_FFFF;

impl Default for Track {
    fn default() -> Self {
        Self {
            select: Select::Index,
            keys: Keys::Held,
            accent: false,
            min_held: 1,
            max_held: ANY_COUNT,
            octaves: 1,
            lift: 255,
            root: 60,
            channel: 0,
            template_key: 60,
            template: FixedVec::default(),
            randomize: FixedVec::default(),
            root_mask: ALL_ROOTS,
            type_mask: ALL_TYPES,
            style_root: 0,
            style_type: 2,
            style_low: 0,
            style_high: 127,
            rules: [StyleRule::default(); 3],
            first: 0,
            count: 0,
        }
    }
}

/// A sound played at a key's release: a random key and velocity in these ranges, for `gate` ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sfx {
    pub key_low: u8,
    pub key_high: u8,
    pub vel_low: u8,
    pub vel_high: u8,
    pub gate: u32,
}

#[derive(Clone, Debug)]
pub struct Phrase {
    /// Name, author and comma-separated tags (for library search), as the bytes of the text.
    pub name: FixedVec<u8, { NAME_SIZE - 1 }>,
    pub author: FixedVec<u8, { NAME_SIZE - 1 }>,
    pub tags: FixedVec<u8, { TAGS_SIZE - 1 }>,
    pub ppq: u32,
    /// Loop length in ticks.
    pub length: u32,
    pub meter: (u8, u8),
    tracks: [Track; MAX_TRACKS],
    track_count: usize,
    pub events: FixedVec<Event, MAX_EVENTS>,
    pub sfx: FixedVec<Sfx, MAX_SFX>,
    pub has_accent: bool,
}

impl Default for Phrase {
    /// An empty phrase, without tracks.
    fn default() -> Self {
        Self {
            name: FixedVec::default(),
            author: FixedVec::default(),
            tags: FixedVec::default(),
            ppq: 480,
            length: 1920,
            meter: (4, 4),
            tracks: core::array::from_fn(|_| Track::default()),
            track_count: 0,
            events: FixedVec::default(),
            sfx: FixedVec::default(),
            has_accent: false,
        }
    }
}

impl Phrase {
    pub fn tracks(&self) -> &[Track] {
        &self.tracks[..self.track_count]
    }

    /// Parses the text form into a phrase of its own.
    pub fn parse(text: &[u8]) -> Result<Self, ParseError> {
        let mut phrase = Self::default();
        phrase.parse_from(text)?;
        Ok(phrase)
    }

    /// Parses the text form over this phrase, without allocating. After an error the phrase is incomplete.
    pub fn parse_from(&mut self, text: &[u8]) -> Result<(), ParseError> {
        let mut parser = Parser { text, pos: 0, line: 1 };
        parser.phrase(self).map_err(|what| ParseError { line: parser.line, what })
    }
}

/// The first error in a phrase's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: u32,
    pub what: &'static str,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.what)
    }
}

impl core::error::Error for ParseError {}

struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
    line: u32,
}

/// The signed decimal (or 0x hex) a word starts with, and how many bytes it takes.
fn leading_number(word: &[u8]) -> Option<(i64, usize)> {
    let (sign, unsigned) = match word {
        [b'-', rest @ ..] => (-1, rest),
        [b'+', rest @ ..] => (1, rest),
        _ => (1, word),
    };
    let (radix, max, digits) = match unsigned.strip_prefix(b"0x") {
        Some(hex) => (16, (1 << 60) - 1, hex), // 15 digits
        None => (10, 1_000_000_000, unsigned),
    };
    let mut value = 0i64;
    let mut count = 0;
    for digit in digits.iter().map_while(|&c| char::from(c).to_digit(radix)) {
        value = value * i64::from(radix) + i64::from(digit);
        if value > max {
            return None;
        }
        count += 1;
    }
    (count > 0).then_some((sign * value, word.len() - digits.len() + count))
}

/// A word that is a number and nothing else, within `lo..=hi`.
fn number(word: &[u8], lo: i64, hi: i64) -> Option<i64> {
    let (value, used) = leading_number(word)?;
    (used == word.len() && (lo..=hi).contains(&value)).then_some(value)
}

/// `number` behind a letter: `v100`, `g60`.
fn lettered(word: &[u8], letter: u8, lo: i64, hi: i64) -> Option<i64> {
    let (&first, rest) = word.split_first()?;
    (first == letter).then(|| number(rest, lo, hi)).flatten()
}

fn source(word: &[u8]) -> Option<Source> {
    let (&kind, rest) = word.split_first()?;
    match kind {
        b'k' => return Some(Source::Key(number(rest, 0, 127)? as u8)),
        b'r' => return Some(Source::Relative(number(rest, 0, 127)? as u8)),
        b'p' if !matches!(rest.first(), Some(b'-' | b'+')) => {}
        _ => return None,
    }
    let (index, used) = leading_number(rest)?;
    let mut rest = &rest[used..];
    let mut octave = 0;
    if matches!(rest.first(), Some(b'-' | b'+')) {
        let used;
        (octave, used) = leading_number(rest)?;
        rest = &rest[used..];
    }
    if !(0..=15).contains(&index) || !(-10..=10).contains(&octave) {
        return None;
    }
    let fallback = if rest.is_empty() { None } else { Some(number(rest.strip_prefix(b"/k")?, 0, 127)? as u8) };
    Some(Source::Position { index: index as u8, octave: octave as i8, fallback })
}

fn named<T: Copy>(names: &[(&str, T)], word: &[u8]) -> Option<T> {
    names.iter().find(|(name, _)| name.as_bytes() == word).map(|&(_, value)| value)
}

fn name_of<T: PartialEq>(names: &[(&'static str, T)], value: T) -> &'static str {
    names.iter().find(|(_, v)| *v == value).map_or("", |(name, _)| name)
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    fn take_until(&mut self, end: impl Fn(u8) -> bool) -> &'a [u8] {
        let rest = &self.text[self.pos..];
        let taken = &rest[..rest.iter().position(|&c| end(c)).unwrap_or(rest.len())];
        self.pos += taken.len();
        taken
    }

    /// The next whitespace-separated word on the line; a quoted string keeps its spaces and may be empty.
    fn word(&mut self) -> Option<&'a [u8]> {
        let space = |c| matches!(c, b' ' | b'\t' | b'\r');
        self.take_until(|c| !space(c));
        match self.peek()? {
            b'\n' | b'#' => None,
            b'"' => {
                self.pos += 1;
                let quoted = self.take_until(|c| matches!(c, b'"' | b'\n'));
                if self.peek() == Some(b'"') {
                    self.pos += 1;
                }
                Some(quoted)
            }
            _ => Some(self.take_until(|c| space(c) || matches!(c, b'\n' | b'#'))),
        }
    }

    fn next_line(&mut self) {
        self.take_until(|c| c == b'\n');
        if self.peek().is_some() {
            self.pos += 1;
            self.line += 1;
        }
    }

    fn number(&mut self, lo: i64, hi: i64) -> Option<i64> {
        number(self.word()?, lo, hi)
    }

    /// One number within each of the ranges.
    fn numbers<const N: usize>(&mut self, ranges: [(i64, i64); N]) -> Option<[i64; N]> {
        let mut out = [0; N];
        for (value, (lo, hi)) in out.iter_mut().zip(ranges) {
            *value = self.number(lo, hi)?;
        }
        Some(out)
    }

    fn phrase(&mut self, out: &mut Phrase) -> Result<(), &'static str> {
        out.track_count = 0;
        out.events.clear();
        out.sfx.clear();
        out.name.clear();
        out.author.clear();
        out.tags.clear();
        (out.ppq, out.length, out.meter, out.has_accent) = (480, 1920, (4, 4), false);
        let first = loop {
            match self.word() {
                Some(word) => break word,
                None if self.peek().is_none() => break &[],
                None => self.next_line(),
            }
        };
        if first != b"oscairn-phrase" || self.peek().is_none() {
            return Err("expected 'oscairn-phrase 1'");
        }
        if self.number(1, 1000).ok_or("missing format version")? != 1 {
            return Err("unsupported format version");
        }
        self.next_line();
        let mut in_track = false;
        let mut last_tick = 0;
        while self.peek().is_some() {
            if let Some(word) = self.word() {
                if in_track {
                    in_track = self.track_line(word, out, &mut last_tick)?;
                } else {
                    in_track = self.header_line(word, out)?;
                    last_tick = 0;
                }
                if self.word().is_some() {
                    return Err("unexpected text at end of line");
                }
            }
            self.next_line();
        }
        if in_track {
            return Err("track without 'end'");
        }
        if out.track_count == 0 {
            return Err("no tracks");
        }
        Ok(())
    }

    /// A line outside a track; true when it starts one.
    fn header_line(&mut self, keyword: &[u8], out: &mut Phrase) -> Result<bool, &'static str> {
        match keyword {
            b"name" | b"author" | b"tags" => {
                let value = self.word().ok_or("name, author and tags need a value")?;
                match keyword {
                    b"name" => out.name = FixedVec::from_slice(value),
                    b"author" => out.author = FixedVec::from_slice(value),
                    _ => out.tags = FixedVec::from_slice(value),
                }
            }
            b"ppq" => out.ppq = self.number(24, 3840).ok_or("ppq must be 24..3840")? as u32,
            b"length" => {
                out.length = self.number(1, 100_000_000).ok_or("length must be 1..100000000 ticks")? as u32;
            }
            b"meter" => {
                let [num, den] = self.numbers([(1, 64); 2]).ok_or("meter needs two numbers 1..64")?;
                out.meter = (num as u8, den as u8);
            }
            b"sfx" => {
                if out.sfx.is_full() {
                    return Err("too many sfx lines");
                }
                let ranges = self.numbers([(0, 127); 4]).ok_or("sfx needs key low/high, velocity low/high, gate")?;
                let gate = self.number(1, 100_000_000).ok_or("sfx gate must be positive")? as u32;
                let [key_low, key_high, vel_low, vel_high] = ranges.map(|v| v as u8);
                out.sfx.push(Sfx { key_low, key_high, vel_low, vel_high, gate });
            }
            b"track" => {
                let track = out.tracks.get_mut(out.track_count).ok_or("too many tracks")?;
                *track = Track { first: out.events.len(), ..Track::default() };
                out.track_count += 1;
                return Ok(true);
            }
            _ => return Err("unknown header keyword"),
        }
        Ok(false)
    }

    /// A line inside the last track; false when it ends it.
    fn track_line(&mut self, keyword: &[u8], out: &mut Phrase, last_tick: &mut u32) -> Result<bool, &'static str> {
        let track = &mut out.tracks[out.track_count - 1];
        match keyword {
            b"end" => {
                track.count = out.events.len() - track.first;
                return Ok(false);
            }
            b"select" => {
                let word = self.word().ok_or("select needs a value")?;
                track.select = named(&SELECTS, word).ok_or("unknown select")?;
            }
            b"keys" => {
                let word = self.word().ok_or("keys needs a value")?;
                track.keys = named(&KEYS, word).ok_or("keys must be held, template+held or template+upper")?;
            }
            b"accent" => {
                track.accent = true;
                out.has_accent = true;
            }
            b"held" => {
                track.min_held = self.number(1, 127).ok_or("held needs a minimum 1..127")? as u8;
                track.max_held = match self.word().ok_or("held needs a maximum")? {
                    b"any" => ANY_COUNT,
                    word => number(word, 1, 127).ok_or("held maximum must be 1..127 or any")? as u8,
                };
            }
            b"octaves" => track.octaves = self.number(1, 4).ok_or("octaves must be 1..4")? as u8,
            b"lift" => track.lift = self.number(0, 15).ok_or("lift must be 0..15")? as u8,
            b"root" => track.root = self.number(0, 127).ok_or("root must be 0..127")? as u8,
            b"channel" => track.channel = self.number(0, 16).ok_or("channel must be 0..16")? as u8,
            b"template" => {
                track.template_key = self.number(0, 127).ok_or("template needs its key first")? as u8;
                track.template.clear();
                while let Some(word) = self.word() {
                    if track.template.is_full() {
                        return Err("too many template notes");
                    }
                    let follows = lettered(word, b'c', 0, 127);
                    let key = follows
                        .or_else(|| lettered(word, b'a', 0, 127))
                        .ok_or("template notes are c<key> (follows the chord) or a<key> (absolute)")?;
                    track.template.push(TemplateNote { key: key as u8, follows: follows.is_some() });
                }
            }
            b"randomize" => {
                if track.randomize.is_full() {
                    return Err("too many randomize lines");
                }
                let window = self.numbers([(0, 127); 4]).ok_or("randomize needs key low/high, velocity low/high")?;
                let spreads = self.numbers([(-64, 63); 4]).ok_or("randomize needs key and velocity spreads -64..63")?;
                let [key_low, key_high, vel_low, vel_high] = window.map(|v| v as u8);
                let [key_min, key_max, vel_min, vel_max] = spreads.map(|v| v as i8);
                track.randomize.push(Randomize {
                    key_low,
                    key_high,
                    vel_low,
                    vel_high,
                    key_min,
                    key_max,
                    vel_min,
                    vel_max,
                });
            }
            b"chords" => {
                let [roots, types] = self
                    .numbers([(0, i64::from(ALL_ROOTS)), (0, ALL_TYPES as i64)])
                    .ok_or("chords needs a root mask and a type mask")?;
                (track.root_mask, track.type_mask) = (roots as u16, types as u64);
            }
            b"style" => {
                let [root, kind] =
                    self.numbers([(0, 11), (0, 34)]).ok_or("style needs a root 0..11 and a chord type 0..34")?;
                (track.style_root, track.style_type) = (root as u8, kind as u8);
            }
            b"style-range" => {
                let [low, high] = self.numbers([(0, 127); 2]).ok_or("style-range needs low and high")?;
                (track.style_low, track.style_high) = (low as u8, high as u8);
            }
            b"rule" => {
                let word = self.word().unwrap_or_default();
                let rule = RULES.iter().position(|r| r.as_bytes() == word).ok_or("rule needs low, mid or high")?;
                let [transpose, table, bass, high_key, low, high, retrigger] = self
                    .numbers([(0, 2), (0, 10), (0, 1), (0, 11), (0, 255), (0, 255), (0, 4)])
                    .ok_or("rule needs transpose table bass high-key low high retrigger")?
                    .map(|v| v as u8);
                track.rules[rule] = StyleRule { transpose, table, bass: bass != 0, high_key, low, high, retrigger };
            }
            b"note" | b"cc" | b"bend" | b"pressure" => {
                if out.events.is_full() {
                    return Err("too many events");
                }
                let tick = self.number(0, 100_000_000).ok_or("event needs a tick")? as u32;
                if tick < *last_tick {
                    return Err("events must be in tick order");
                }
                *last_tick = tick;
                out.events.push(Event { tick, kind: self.event(keyword)? });
            }
            _ => return Err("unknown track keyword"),
        }
        Ok(true)
    }

    fn event(&mut self, keyword: &[u8]) -> Result<EventKind, &'static str> {
        Ok(match keyword {
            b"note" => {
                let source = self.word().and_then(source).ok_or("bad note source (k60, r60, p2, p2+1, p2/k64)")?;
                let velocity = self.word().and_then(|w| lettered(w, b'v', 1, 127)).ok_or("note needs v1..v127")? as u8;
                let gate = self.word().and_then(|w| lettered(w, b'g', 1, 100_000_000)).ok_or("note needs g<ticks>")?;
                EventKind::Note { source, velocity, gate: gate as u32 }
            }
            b"cc" => {
                let [number, value] = self.numbers([(0, 127); 2]).ok_or("cc needs number and value")?;
                EventKind::Control { number: number as u8, value: value as u8 }
            }
            b"bend" => EventKind::Bend(self.number(-8192, 8191).ok_or("bend must be -8192..8191")? as i16),
            _ => EventKind::Pressure(self.number(0, 127).ok_or("pressure must be 0..127")? as u8),
        })
    }
}

/// Text written into bytes: a phrase's names need not be UTF-8.
struct Writer(Vec<u8>);

impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// The bytes a quoted word can hold.
fn writable(c: u8) -> bool {
    !matches!(c, 0 | b'"' | b'\n' | b'\r')
}

impl Writer {
    fn quoted(&mut self, keyword: &str, value: &[u8]) {
        self.0.extend_from_slice(keyword.as_bytes());
        self.0.extend_from_slice(b" \"");
        self.0.extend(value.iter().filter(|&&c| writable(c)));
        self.0.extend_from_slice(b"\"\n");
    }
}

/// The text form of a phrase.
pub fn write_phrase(phrase: &Phrase) -> Vec<u8> {
    let mut out = Writer(Vec::new());
    // Writing into a Vec cannot fail.
    let _ = write_to(phrase, &mut out);
    out.0
}

fn write_to(phrase: &Phrase, out: &mut Writer) -> fmt::Result {
    use fmt::Write;
    writeln!(out, "oscairn-phrase 1")?;
    out.quoted("name", &phrase.name);
    for (keyword, value) in [("author", &phrase.author[..]), ("tags", &phrase.tags[..])] {
        if value.iter().any(|&c| writable(c)) {
            out.quoted(keyword, value);
        }
    }
    let (num, den) = phrase.meter;
    writeln!(out, "ppq {}\nlength {}\nmeter {num} {den}", phrase.ppq, phrase.length)?;
    for s in phrase.sfx.iter() {
        writeln!(out, "sfx {} {} {} {} {}", s.key_low, s.key_high, s.vel_low, s.vel_high, s.gate)?;
    }
    for track in phrase.tracks() {
        writeln!(out, "track\n  select {}", name_of(&SELECTS, track.select))?;
        if track.keys != Keys::Held {
            writeln!(out, "  keys {}", name_of(&KEYS, track.keys))?;
        }
        if track.accent {
            writeln!(out, "  accent")?;
        }
        if track.max_held != ANY_COUNT {
            writeln!(out, "  held {} {}", track.min_held, track.max_held)?;
        } else if track.min_held != 1 {
            writeln!(out, "  held {} any", track.min_held)?;
        }
        for (keyword, value, default) in [
            ("octaves", track.octaves, 1),
            ("lift", track.lift, 255),
            ("root", track.root, 60),
            ("channel", track.channel, 0),
        ] {
            if value != default {
                writeln!(out, "  {keyword} {value}")?;
            }
        }
        if !track.template.is_empty() {
            write!(out, "  template {}", track.template_key)?;
            for note in track.template.iter() {
                write!(out, " {}{}", if note.follows { 'c' } else { 'a' }, note.key)?;
            }
            writeln!(out)?;
        }
        for r in track.randomize.iter() {
            write!(out, "  randomize {} {} {} {}", r.key_low, r.key_high, r.vel_low, r.vel_high)?;
            writeln!(out, " {} {} {} {}", r.key_min, r.key_max, r.vel_min, r.vel_max)?;
        }
        if (track.root_mask, track.type_mask) != (ALL_ROOTS, ALL_TYPES) {
            writeln!(out, "  chords {:#05x} {:#011x}", track.root_mask, track.type_mask)?;
        }
        if track.select == Select::Style {
            writeln!(out, "  style {} {}", track.style_root, track.style_type)?;
            if (track.style_low, track.style_high) != (0, 127) {
                writeln!(out, "  style-range {} {}", track.style_low, track.style_high)?;
            }
            for (name, r) in RULES.iter().zip(&track.rules) {
                write!(out, "  rule {name} {} {} {}", r.transpose, r.table, u8::from(r.bass))?;
                writeln!(out, " {} {} {} {}", r.high_key, r.low, r.high, r.retrigger)?;
            }
        }
        for event in &phrase.events[track.first..track.first + track.count] {
            let tick = event.tick;
            match event.kind {
                EventKind::Note { source, velocity, gate } => {
                    write!(out, "  note {tick} ")?;
                    match source {
                        Source::Key(key) => write!(out, "k{key}")?,
                        Source::Relative(key) => write!(out, "r{key}")?,
                        Source::Position { index, octave, fallback } => {
                            write!(out, "p{index}")?;
                            if octave != 0 {
                                write!(out, "{octave:+}")?;
                            }
                            if let Some(key) = fallback {
                                write!(out, "/k{key}")?;
                            }
                        }
                    }
                    writeln!(out, " v{velocity} g{gate}")?;
                }
                EventKind::Control { number, value } => writeln!(out, "  cc {tick} {number} {value}")?,
                EventKind::Bend(value) => writeln!(out, "  bend {tick} {value}")?,
                EventKind::Pressure(value) => writeln!(out, "  pressure {tick} {value}")?,
            }
        }
        writeln!(out, "end")?;
    }
    Ok(())
}
