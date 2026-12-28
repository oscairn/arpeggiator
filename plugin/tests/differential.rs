// SPDX-License-Identifier: MIT
//! The plugin sends what its C++ predecessor sent: random phrases, parameters, input, transports and state changes,
//! each case's output and saved state against golden/cpp-0.2.3.txt, recorded from the C++ plugin 0.2.3 built with
//! `-ffp-contract=off`, which computes as an x86-64 build does. The released arm64 builds fuse multiply-adds, so there
//! a gate recorded by Record can come out one tick apart.
//!
//! To record it again: `ARP_CLAP=<that .clap> ARP_RECORD=1 cargo test --release --test differential`. To compare one
//! case by eye, dump it from both with ARP_CASE=<number>, with and without ARP_CLAP.

mod common;

use common::*;
use std::fmt::Write;
use std::sync::atomic::Ordering;

const CASES: u32 = 1500;
const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/cpp-0.2.3.txt");

struct Random(u32);

impl Random {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % n
    }
    fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }
    fn range(&mut self, low: i32, high: i32) -> i32 {
        low + self.below((high - low + 1) as u32) as i32
    }
    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u32) as usize]
    }
}

const SELECTS: [&str; 12] = [
    "index",
    "index-last",
    "index-first",
    "bounce",
    "bounce2",
    "cycle",
    "up",
    "down",
    "updown",
    "updown2",
    "random",
    "style",
];

/// Chords by their semitones above the root.
#[rustfmt::skip]
const CHORDS: [&[i16]; 34] = [
    &[0, 4, 7], &[0, 4, 7, 9], &[0, 4, 7, 11], &[0, 4, 6, 7, 11], &[0, 2, 4, 7], &[0, 2, 4, 7, 11], &[0, 2, 4, 7, 9],
    &[0, 4, 8], &[0, 3, 7], &[0, 3, 7, 9], &[0, 3, 7, 10], &[0, 3, 6, 10], &[0, 2, 3, 7], &[0, 2, 3, 7, 10],
    &[0, 3, 5, 7, 10], &[0, 3, 7, 11], &[0, 2, 3, 7, 11], &[0, 3, 6], &[0, 3, 6, 9], &[0, 4, 7, 10], &[0, 5, 7, 10],
    &[0, 4, 6, 10], &[0, 2, 4, 7, 10], &[0, 4, 6, 7, 10], &[0, 4, 7, 9, 10], &[0, 1, 4, 7, 10], &[0, 4, 7, 8, 10],
    &[0, 3, 4, 7, 10], &[0, 4, 8, 11], &[0, 4, 8, 10], &[0, 12], &[0, 7], &[0, 5, 7], &[0, 2, 7],
];

/// A phrase that parses, of any statement of the format.
fn phrase(r: &mut Random) -> String {
    let ppq = r.pick(&[96, 480, 480, 480, 960]);
    let sixteenth = ppq / 4;
    let length = sixteenth * r.pick(&[1, 2, 4, 8, 16, 16, 32]);
    let mut t = format!("oscairn-phrase 1\nname \"case\"\nppq {ppq}\nlength {length}\n");
    if r.one_in(3) {
        let (key, velocity) = (r.range(80, 110), r.range(1, 90));
        let (keys, velocities, gate) = (key + r.range(0, 10), velocity + r.range(0, 30), r.range(10, 300));
        let _ = writeln!(t, "sfx {key} {keys} {velocity} {velocities} {gate}");
    }
    for _ in 0..1 + r.below(4) {
        let select = r.pick(&SELECTS);
        let _ = writeln!(t, "track\n  select {select}");
        if r.one_in(3) {
            let keys = r.pick(&["template+held", "template+upper"]);
            let _ = write!(t, "  keys {keys}\n  template {}", r.pick(&[48, 60, 62]));
            for _ in 0..1 + r.below(5) {
                let _ = write!(t, " {}{}", r.pick(&["c", "c", "a"]), r.range(30, 80));
            }
            t += "\n";
        }
        if r.one_in(4) {
            let least = r.range(1, 3);
            let most = if r.one_in(2) { "any".into() } else { (least + r.range(0, 3)).to_string() };
            let _ = writeln!(t, "  held {least} {most}");
        }
        if r.one_in(5) {
            t += "  accent\n";
        }
        if r.one_in(3) {
            let _ = writeln!(t, "  octaves {}", r.range(1, 4));
        }
        if r.one_in(5) {
            let _ = writeln!(t, "  lift {}", r.range(0, 5));
        }
        if r.one_in(3) {
            let _ = writeln!(t, "  root {}", r.range(36, 72));
        }
        if r.one_in(5) {
            let _ = writeln!(t, "  channel {}", r.range(1, 16));
        }
        for _ in 0..r.pick(&[0, 0, 1, 2]) {
            let (key, velocity) = (r.range(-12, 0), r.range(-20, 0));
            let _ = writeln!(t, "  randomize 0 127 1 127 {key} {} {velocity} {}", r.range(0, 12), r.range(0, 20));
        }
        if r.one_in(5) {
            let _ = writeln!(t, "  chords 0x{:03x} 0x{:09x}", r.below(0x1000), u64::from(r.below(u32::MAX)) << 3 | 7);
        }
        if select == "style" {
            let _ = writeln!(t, "  style {} {}", r.range(0, 11), if r.one_in(2) { 2 } else { r.range(0, 33) });
            if r.one_in(2) {
                let low = r.range(30, 60);
                let _ = writeln!(t, "  style-range {low} {}", low + r.range(5, 40));
            }
            for zone in ["low", "mid", "high"] {
                let (transpose, table, bass) = (r.range(0, 2), r.range(0, 10), r.below(2));
                let (high_key, low) = (r.range(0, 11), r.range(0, 60));
                let high = r.range(70, 127) + if r.one_in(5) { 128 } else { 0 };
                let _ =
                    writeln!(t, "  rule {zone} {transpose} {table} {bass} {high_key} {low} {high} {}", r.range(0, 4));
            }
        }
        let mut tick = 0;
        for _ in 0..r.below(24) {
            let few = r.range(0, 7);
            tick += r.pick(&[0, 0, sixteenth, sixteenth, sixteenth / 2, sixteenth * 2, few]);
            let _ = match r.below(12) {
                0 => writeln!(t, "  cc {tick} {} {}", r.range(0, 127), r.range(0, 127)),
                1 => writeln!(t, "  bend {tick} {}", r.range(-8192, 8191)),
                2 => writeln!(t, "  pressure {tick} {}", r.range(0, 127)),
                kind => {
                    let octave = r.pick(&["", "", "", "+1", "-1", "+2"]);
                    let source = match kind {
                        3 | 4 => format!("k{}", r.range(30, 90)),
                        5 => format!("r{}", r.range(30, 90)),
                        6 => format!("p{}{octave}/k{}", r.range(0, 9), r.range(30, 90)),
                        _ => format!("p{}{octave}", r.range(0, 6)),
                    };
                    writeln!(t, "  note {tick} {source} v{} g{}", r.range(1, 127), r.range(1, sixteenth * 3))
                }
            };
        }
        t += "end\n";
    }
    t
}

/// A parameter and a value for it, at times one no parameter has.
fn parameter(r: &mut Random, ranges: &[(u32, i32, i32)]) -> (u32, f64) {
    let (id, low, high) = r.pick(ranges);
    let value = match r.below(20) {
        0 => f64::from(high) + 5.0,
        1 => f64::from(low) - 0.6,
        2 => f64::from(r.range(low, high)) + 0.5,
        3 => f64::NAN,
        _ => f64::from(r.range(low, high)),
    };
    (id, value)
}

struct Song {
    beats: f64,
    tempo: f64,
    playing: bool,
    has_beats: bool,
    has_tempo: bool,
}

/// Runs a case and writes down everything the host sees of it.
fn run(case: u32, record: &mut String) {
    let r = &mut Random(case.wrapping_mul(0x9E37_79B9) | 1);
    let offers =
        Offers { beat: r.one_in(3), harmony: r.one_in(3), assets: r.one_in(8).then_some(None), ..Offers::default() };
    let instance = Instance::new(offers.clone());
    let ranges: Vec<(u32, i32, i32)> =
        instance.infos().iter().map(|i| (i.id, i.min_value as i32, i.max_value as i32)).collect();
    // The switches, limits and Record leave little to compare: change them in some cases only.
    let quiet = r.one_in(4);
    let usual: Vec<_> = ranges.iter().copied().filter(|p| quiet || !matches!(p.0, 1 | 16..=19 | 45 | 49)).collect();

    let mut state = HEADER.to_owned();
    for _ in 0..r.below(14) {
        let (id, low, high) = r.pick(&usual);
        let _ = writeln!(state, "param {id} {}", r.range(low, high));
    }
    if r.one_in(8) {
        state += "asset 1 user - some/Phrase one.ophr\n";
    }
    let slots = 1 + r.below(3) as usize;
    for index in 0..slots {
        state += &slot(index, &phrase(r));
    }
    let _ = writeln!(record, "load {}", instance.load(&state));
    if r.one_in(3) {
        instance.stop();
        instance.start(r.pick(&[44100.0, 88200.0, 96000.0, 192000.0]));
    }

    let mut song = Song {
        beats: f64::from(r.range(0, 4000)) / 1000.0,
        tempo: f64::from(r.range(200, 9990)) / if r.one_in(3) { 10.0 } else { 40.0 },
        playing: r.one_in(2),
        has_beats: !r.one_in(4),
        has_tempo: !r.one_in(6),
    };
    let usual_frames = r.pick(&[32, 64, 128, 256, 480, 512, 1024, 4096]);
    let refuses = r.one_in(6);
    let mut free_beat = 0.7;
    let mut keys = Vec::<(i16, i16, i32)>::new();
    let mut out = Output::default();
    let mut next_id = 0;
    for block in 0..400 {
        let frames = match r.below(24) {
            0 => 0,
            1 => 1 + r.below(2000),
            _ => usual_frames,
        };
        match r.below(120) {
            0 => instance.reset(),
            1 => {
                instance.stop();
                instance.start(48000.0);
            }
            2 => {
                let saved = instance.save();
                let _ = writeln!(record, "{saved}reload {}", instance.load(&saved));
            }
            3 => {
                let text =
                    format!("{HEADER}{}{}", slot(r.below(4) as usize, &phrase(r)), r.pick(&["", "param 2 2\n", "?\n"]));
                let _ = writeln!(record, "load {}", instance.load(text));
            }
            4 => song.playing = !song.playing,
            5 => song.beats = f64::from(r.range(0, 16)),
            6 => song.tempo = f64::from(r.range(20, 300)),
            _ => {}
        }
        if r.one_in(3) {
            instance.main_thread();
        }

        let mut events = vec![];
        if offers.beat && !r.one_in(5) {
            events.push(beat(free_beat, if r.one_in(9) { 0.0 } else { song.tempo }).at(0));
        }
        let mut times: Vec<u32> = (0..r.pick(&[0, 0, 0, 1, 1, 2, 3])).map(|_| r.below(frames.max(1) + 1)).collect();
        times.sort_unstable();
        for time in times {
            let channel = if r.one_in(12) { r.range(0, 15) as i16 } else { 0 };
            let event = match r.below(41) {
                0..=13 => {
                    let key = if r.one_in(10) { r.range(0, 127) } else { r.range(48, 72) } as i16;
                    let velocity = f64::from(r.range(0, 1000)) / 1000.0;
                    if r.one_in(4) {
                        keys.push((channel, key, -1));
                        midi(0x90 | channel as u8, key as u8, r.range(0, 127) as u8)
                    } else {
                        next_id += 1;
                        let id = if r.one_in(5) { -1 } else { next_id };
                        keys.push((channel, key, id));
                        on_channel(note(CLAP_EVENT_NOTE_ON, key, velocity, id), channel)
                    }
                }
                14..=25 if !keys.is_empty() => {
                    let (channel, key, id) = keys.remove(r.below(keys.len() as u32) as usize);
                    if id < 0 && r.one_in(2) {
                        midi(0x80 | channel as u8, key as u8, 64)
                    } else {
                        let kind = if r.one_in(8) { CLAP_EVENT_NOTE_CHOKE } else { CLAP_EVENT_NOTE_OFF };
                        on_channel(note(kind, key, 0.0, id), channel)
                    }
                }
                26..=28 => midi(0xB0, 64, r.range(0, 127) as u8),
                29 => midi(0xB0 | channel as u8, r.pick(&[1, 120, 123, 74]), r.range(0, 127) as u8),
                30 => midi(r.pick(&[0xE0, 0xD0, 0xC0, 0xA0]), r.range(0, 127) as u8, r.range(0, 127) as u8),
                31 | 32 => {
                    let (_, key, id) = keys.last().copied().unwrap_or((0, 60, 1));
                    expression(r.range(0, 6), id, key, f64::from(r.range(0, 100)) / 100.0)
                }
                33 if r.one_in(4) => note(CLAP_EVENT_NOTE_CHOKE, -1, 0.0, -1),
                34 => {
                    let text = if r.one_in(6) { "not a phrase".into() } else { phrase(r) };
                    push(r.below(9) as u8, &text)
                }
                35 if offers.harmony => {
                    let chord: Vec<u8> = (0..r.below(5)).map(|_| r.range(40, 80) as u8).collect();
                    harmony(&chord)
                }
                36 => {
                    // A chord, over its root or a tone of it, in place of the keys held.
                    for (channel, key, id) in keys.drain(..) {
                        events.push(on_channel(off(key, id), channel).at(time));
                    }
                    let chord = r.pick(&CHORDS);
                    let (root, inversion) = (r.range(36, 60) as i16, r.below(chord.len() as u32) as usize);
                    for (tone, above) in chord.iter().enumerate() {
                        let key = root + above + if tone < inversion { 12 } else { 0 };
                        next_id += 1;
                        keys.push((0, key, next_id));
                        events.push(on(key, next_id).at(time));
                    }
                    continue;
                }
                37 => param(45, f64::from(r.below(2))),
                _ => {
                    let from = if r.one_in(10) { &ranges } else { &usual };
                    let (id, value) = parameter(r, from);
                    param(id, value)
                }
            };
            events.push(event.at(time));
        }
        out.limit = if refuses && r.one_in(3) { r.below(4) as usize } else { usize::MAX };
        let transport = (!r.one_in(30)).then_some(Transport {
            playing: song.playing,
            beats: song.has_beats.then_some(song.beats),
            tempo: song.has_tempo.then_some(song.tempo),
        });
        out.events.clear();
        let status = instance.process(&mut out, frames, transport, &mut events);
        let _ = writeln!(record, "block {block} {frames} status {status}");
        for (frame, sent) in &out.events {
            let _ = writeln!(record, "  {frame} {sent:?}");
        }
        song.beats += f64::from(frames) * song.tempo / 60.0 / 48000.0;
        free_beat += f64::from(frames) * song.tempo / 60.0 / 48000.0;
    }
    instance.main_thread();
    let callbacks = instance.host.callbacks.load(Ordering::Relaxed);
    let _ = writeln!(record, "{}callbacks {callbacks} out of order {}", instance.save(), out.bad);
    for line in instance.host.log.lock().unwrap().iter() {
        let _ = writeln!(record, "log {line}");
    }
}

fn on_channel(event: Event, channel: i16) -> Event {
    match event {
        Event::Note(e) => Event::Note(clap_event_note { channel, ..e }),
        other => other,
    }
}

/// FNV-1a.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

#[test]
fn plays_as_the_cpp_plugin() {
    if let Ok(case) = std::env::var("ARP_CASE") {
        let mut record = String::new();
        run(case.parse().unwrap(), &mut record);
        println!("{record}");
        return;
    }
    let mut lines = vec![];
    let mut notes = 0;
    for case in 0..CASES {
        let mut record = String::new();
        run(case, &mut record);
        notes += record.matches("Note { type_: 0,").count();
        lines.push(format!("{case} {:016x}", hash(&record)));
    }
    assert!(notes > 100_000, "only {notes} note-ons to compare");
    if std::env::var_os("ARP_RECORD").is_some() {
        std::fs::write(GOLDEN, lines.join("\n") + "\n").unwrap();
        return;
    }
    let golden = std::fs::read_to_string(GOLDEN).unwrap();
    let golden: Vec<&str> = golden.lines().collect();
    assert_eq!(golden.len(), lines.len());
    let differ: Vec<&str> = golden.iter().zip(&lines).filter(|(g, l)| *g != l).map(|(g, _)| *g).collect();
    assert!(differ.is_empty(), "{} cases differ from the C++ plugin: {differ:?}", differ.len());
}
