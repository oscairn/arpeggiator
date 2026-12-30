// SPDX-License-Identifier: MIT
//! One test per playback rule, on synthetic phrases. At 120 BPM and 48 kHz one tick (480 per quarter) is exactly 50
//! frames.

use arp_core::phrase::Phrase;
use arp_core::player::{
    clean_tempo, Block, ChangeTiming, Clock, HoldMode, KeyMode, Output, OutputKind, Settings, Sink, TriggerMode,
    VelocityMode, MAX_BLOCK_EVENTS, MAX_STEPS, MAX_TEMPO, MIN_TEMPO,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Counts the allocations of this thread.
struct CountingAlloc;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

fn count() {
    // Not reachable while the thread's locals are torn down, which no test measures.
    let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count(); // the audio thread frees nothing either
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

fn allocations(run: impl FnOnce()) -> u64 {
    let before = ALLOCATIONS.get();
    run();
    ALLOCATIONS.get() - before
}

type Player<'a> = arp_core::player::Player<&'a Phrase>;

const TICK: i64 = 50;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Ev {
    frame: i64,
    channel: u8,
    kind: OutputKind,
}

impl Ev {
    /// The key and input id of a note-on.
    fn on(&self) -> Option<(u8, i32)> {
        match self.kind {
            OutputKind::NoteOn { key, input_id, .. } => Some((key, input_id)),
            _ => None,
        }
    }
    fn off(&self) -> Option<u8> {
        match self.kind {
            OutputKind::NoteOff { key, .. } => Some(key),
            _ => None,
        }
    }
    /// A note-on's velocity in 7 bits.
    fn velocity(&self) -> u16 {
        match self.kind {
            OutputKind::NoteOn { velocity, .. } => (velocity >> 9).max(1),
            _ => panic!("not a note-on: {self:?}"),
        }
    }
}

#[derive(Default)]
struct Collect {
    events: Vec<Ev>,
    base: i64,
}

impl Sink for Collect {
    fn push(&mut self, o: &Output) -> bool {
        self.events.push(Ev { frame: self.base + i64::from(o.frame), channel: o.channel, kind: o.kind });
        true
    }
}

#[derive(Clone, Copy)]
enum Play {
    On(u8, u8),
    Off(u8),
    Harmony([u64; 2]),
}

type Key = (i64, Play);

fn on(tick: i64, key: u8) -> Key {
    on_at(tick, key, 100)
}
fn on_at(tick: i64, key: u8, velocity: u8) -> Key {
    (tick, Play::On(key, velocity))
}
fn off(tick: i64, key: u8) -> Key {
    (tick, Play::Off(key))
}
fn harmony(tick: i64, keys: &[u8]) -> Key {
    let mut held = [0; 2];
    for key in keys {
        held[usize::from(key / 64)] |= 1 << (key % 64);
    }
    (tick, Play::Harmony(held))
}
fn chord(keys: &[u8]) -> Vec<Key> {
    keys.iter().map(|&k| on(0, k)).collect()
}
fn triad() -> Vec<Key> {
    chord(&[60, 64, 67])
}

fn phrase_with(body: &str, header: &str) -> Phrase {
    let text = format!("oscairn-phrase 1\n{header}\n{body}");
    Phrase::parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e}\n{text}"))
}
fn phrase(body: &str, length: u32) -> Phrase {
    phrase_with(body, &format!("length {length}"))
}

fn player<'a>(phrase: &'a Phrase, settings: Settings) -> Player<'a> {
    let mut p = Player::new();
    p.set_phrase(0, Some(phrase));
    p.set_settings(settings);
    p
}

struct Render<'a> {
    phrase: &'a Phrase,
    other: Option<&'a Phrase>,
    settings: Settings,
    changes: Vec<(i64, Settings)>,
    block: i64,
}

impl Render<'_> {
    fn run(&self, keys: &[Key], ticks: i64) -> Vec<Ev> {
        let mut p = player(self.phrase, self.settings);
        p.set_phrase(1, self.other);
        let mut keys: Vec<(usize, Key)> = keys.iter().copied().enumerate().collect();
        keys.sort_by_key(|(_, k)| k.0);
        let (mut keys, mut changes) = (keys.into_iter().peekable(), self.changes.iter().peekable());
        let mut c = Collect::default();
        let total = ticks * TICK;
        for pos in (0..total).step_by(self.block as usize) {
            let n = self.block.min(total - pos);
            c.base = pos;
            while let Some((_, settings)) = changes.next_if(|c| c.0 * TICK <= pos) {
                p.set_settings(*settings);
            }
            let mut b = p.begin(&Clock::default(), n as u32, &mut c);
            while let Some((index, (tick, play))) = keys.next_if(|(_, k)| k.0 * TICK < pos + n) {
                let frame = (tick * TICK - pos) as u32;
                match play {
                    Play::On(key, velocity) => b.key_on(frame, 0, key, velocity, index as i32),
                    Play::Off(key) => b.key_off(frame, 0, key, -1),
                    Play::Harmony(held) => b.set_harmony(frame, held),
                }
            }
            b.end();
        }
        c.events
    }
}

fn render(phrase: &Phrase, settings: Settings, keys: &[Key], ticks: i64) -> Vec<Ev> {
    Render { phrase, other: None, settings, changes: vec![], block: 256 }.run(keys, ticks)
}

/// The keys of the arpeggio's note-ons.
fn on_keys(events: &[Ev]) -> Vec<u8> {
    events.iter().filter_map(Ev::on).filter(|n| n.1 < 0).map(|n| n.0).collect()
}
/// The keys of every note-on, played keys passed through included.
fn all_on_keys(events: &[Ev]) -> Vec<u8> {
    events.iter().filter_map(Ev::on).map(|n| n.0).collect()
}
fn on_frames(events: &[Ev]) -> Vec<i64> {
    events.iter().filter(|e| e.on().is_some_and(|n| n.1 < 0)).map(|e| e.frame).collect()
}
fn at_ticks(ticks: &[i64]) -> Vec<i64> {
    ticks.iter().map(|t| t * TICK).collect()
}
fn played(phrase: &Phrase, settings: Settings, keys: &[Key], ticks: i64) -> Vec<u8> {
    on_keys(&render(phrase, settings, keys, ticks))
}
fn sorted(mut keys: Vec<u8>) -> Vec<u8> {
    keys.sort_unstable();
    keys
}

/// `count` 1/16 notes, taking their note-list positions from `sources` in turn.
fn steps_gate(select: &str, sources: &[&str], count: usize, gate: u32) -> String {
    let mut s = format!("track\n  select {select}\n");
    for (n, source) in sources.iter().cycle().take(count).enumerate() {
        s += &format!("  note {} {source} v100 g{gate}\n", n * 120);
    }
    s + "end\n"
}
fn steps(select: &str, sources: &[&str]) -> String {
    steps_gate(select, sources, sources.len(), 60)
}
fn walker(select: &str, count: usize) -> String {
    steps_gate(select, &["p0"], count, 60)
}

fn defaults() -> Settings {
    Settings::default()
}

#[test]
fn index_plays_positions_and_skips_missing() {
    let ph = phrase(&steps("index", &["p0", "p1", "p2", "p3"]), 480);
    assert_eq!(played(&ph, defaults(), &triad(), 480), [60, 64, 67]);
}

#[test]
fn index_last_clamps_and_index_first_falls_back() {
    let last = phrase(&steps("index-last", &["p0", "p3"]), 240);
    assert_eq!(played(&last, defaults(), &triad(), 240), [60, 67]);
    let first = phrase(&steps("index-first", &["p1", "p5"]), 240);
    assert_eq!(played(&first, defaults(), &triad(), 240), [64, 60]);
    // The fallback is the first held key even when template notes come first in the list.
    let with_template =
        "track\n  select index-first\n  keys template+held\n  template 48 a36\n  note 0 p9 v100 g60\nend\n";
    assert_eq!(played(&phrase(with_template, 240), defaults(), &triad(), 240), [60]);
}

#[test]
fn bounce_bounce2_and_cycle_positions() {
    let six = ["p0", "p1", "p2", "p3", "p4", "p5"];
    let b = phrase(&steps("bounce", &six), 720);
    assert_eq!(played(&b, defaults(), &triad(), 720), [60, 64, 67, 64, 60, 64]);
    let b2 = phrase(&steps("bounce2", &six), 720);
    assert_eq!(played(&b2, defaults(), &triad(), 720), [60, 64, 67, 67, 64, 60]);
    let c = phrase(&steps("cycle", &["p3", "p4", "p5"]), 360);
    assert_eq!(played(&c, defaults(), &triad(), 360), [60, 64, 67]);
}

#[test]
fn lift_raises_positions_past_the_threshold() {
    let ph = phrase("track\n  select index-last\n  lift 1\n  note 0 p0 v100 g60\n  note 120 p3 v100 g60\nend\n", 240);
    // p0 below the lift plays as is; p3 clamps to the last key and goes up an octave.
    assert_eq!(played(&ph, defaults(), &[on(0, 60)], 240), [60, 72]);
}

#[test]
fn walker_up_crosses_its_octaves_and_continues_across_loops() {
    let ph = phrase(&walker("up\n  octaves 2", 4), 480);
    assert_eq!(played(&ph, defaults(), &triad(), 960), [60, 64, 67, 72, 76, 79, 60, 64]);
}

#[test]
fn walker_down_updown_and_updown2() {
    let d = phrase(&walker("down", 4), 480);
    assert_eq!(played(&d, defaults(), &triad(), 480), [67, 64, 60, 67]);
    let ud = phrase(&walker("updown", 8), 960);
    assert_eq!(played(&ud, defaults(), &triad(), 960), [60, 64, 67, 64, 60, 64, 67, 64]);
    let ud2 = phrase(&walker("updown2", 8), 960);
    assert_eq!(played(&ud2, defaults(), &triad(), 960), [60, 64, 67, 67, 64, 60, 60, 64]);
}

#[test]
fn walker_random_stays_in_the_list_and_is_deterministic() {
    let ph = phrase(&walker("random", 8), 960);
    let a = played(&ph, defaults(), &triad(), 960);
    assert_eq!(a, played(&ph, defaults(), &triad(), 960));
    assert_eq!(a.len(), 8);
    assert!(a.iter().all(|k| [60, 64, 67].contains(k)));
    assert!(a.iter().any(|k| *k != a[0]));
}

#[test]
fn tracks_play_only_within_their_held_count() {
    let ph = phrase(
        "track\n  held 1 1\n  note 0 k40 v100 g60\nend\ntrack\n  held 2 2\n  note 0 k50 v100 g60\nend\n\
         track\n  held 3 any\n  note 0 k70 v100 g60\nend\n",
        480,
    );
    assert_eq!(played(&ph, defaults(), &chord(&[60]), 480), [40]);
    assert_eq!(played(&ph, defaults(), &chord(&[60, 62]), 480), [50]);
    assert_eq!(played(&ph, defaults(), &chord(&[60, 62, 65, 69]), 480), [70]);
}

#[test]
fn template_notes_follow_the_chord_and_snap_to_its_degrees() {
    // Template written in C; the minor 3rd and the 4th snap to the held major 3rd; 36 stays absolute.
    let five = steps("index\n  keys template+held\n  template 60 c60 c63 c65 a36", &["p0", "p1", "p2", "p3", "p4"]);
    assert_eq!(played(&phrase(&five, 960), defaults(), &chord(&[62, 66, 69]), 960), [62, 66, 66, 36, 62]);
    let upper = steps("index\n  keys template+upper\n  template 60 a36", &["p1", "p2"]);
    assert_eq!(played(&phrase(&upper, 240), defaults(), &triad(), 240), [64, 67]);
}

#[test]
fn key_mode_thru_keeps_played_order() {
    let ph = phrase(&steps("index", &["p0", "p1", "p2"]), 360);
    let keys = chord(&[67, 60, 64]);
    let thru = Settings { key_mode: KeyMode::Thru, ..defaults() };
    assert_eq!(played(&ph, thru, &keys, 360), [67, 60, 64]);
    assert_eq!(played(&ph, defaults(), &keys, 360), [60, 64, 67]);
}

#[test]
fn direct_passes_keys_and_plays_only_controllers() {
    let ph = phrase("track\n  note 0 p0 v100 g60\n  cc 0 74 20\nend\n", 480);
    let direct = Settings { key_mode: KeyMode::Direct, ..defaults() };
    let ev = render(&ph, direct, &[on(0, 60), off(200, 60)], 480);
    assert_eq!(all_on_keys(&ev), [60]);
    assert_eq!(ev[0].on(), Some((60, 0)));
    assert_eq!(ev.iter().filter(|e| e.kind == OutputKind::Control { number: 74, value: 20 }).count(), 1);
    let both = Settings { key_mode: KeyMode::SortDirect, ..defaults() };
    assert_eq!(all_on_keys(&render(&ph, both, &[on(0, 60)], 480)), [60, 60]);
}

#[test]
fn velocity_original_thru_rates_and_clamps() {
    let ph = phrase("track\n  note 0 p0 v80 g60\nend\n", 480);
    let velocity = |s: Settings| render(&ph, s, &[on_at(0, 60, 30)], 480)[0].velocity();
    assert_eq!(velocity(defaults()), 80);
    assert_eq!(velocity(Settings { velocity_mode: VelocityMode::Thru, ..defaults() }), 30);
    assert_eq!(velocity(Settings { velocity_rate: 50, ..defaults() }), 40);
    assert_eq!(velocity(Settings { velocity_rate: 0, ..defaults() }), 1);
    assert_eq!(velocity(Settings { velocity_rate: 200, ..defaults() }), 127);
    let mut offset = defaults();
    offset.slot_velocity_offset[0] = -50;
    assert_eq!(velocity(offset), 40);
}

#[test]
fn gate_rate_scales_gates_with_a_one_tick_minimum() {
    let ph = phrase("track\n  note 0 p0 v80 g100\nend\n", 480);
    let length = |s: Settings| {
        let ev = render(&ph, s, &[on(0, 60)], 480);
        ev[1].frame - ev[0].frame
    };
    assert_eq!(length(defaults()), 100 * TICK);
    assert_eq!(length(Settings { gate_rate: 50, ..defaults() }), 50 * TICK);
    assert_eq!(length(Settings { gate_rate: 0, ..defaults() }), TICK);
    let mut offset = defaults();
    offset.slot_gate_offset[0] = 100;
    assert_eq!(length(offset), 200 * TICK);
}

#[test]
fn unit_multiply_scales_time_exactly() {
    let ph = phrase(&steps("index", &["p0", "p0"]), 240);
    let step = |unit| {
        let t = on_frames(&render(&ph, Settings { unit, ..defaults() }, &triad(), 480));
        t[1] - t[0]
    };
    assert_eq!(step(6), 240 * TICK); // 200 %
    assert_eq!(step(1), 80 * TICK); // 66 %: two thirds
}

#[test]
fn quantize_strength_and_swing() {
    let ph = phrase("track\n  note 0 p0 v80 g10\n  note 100 p0 v80 g10\n  note 240 p0 v80 g10\nend\n", 480);
    let times = |quantize_strength, swing| {
        let s = Settings { quantize_ticks: 120, quantize_strength, swing, ..defaults() };
        on_frames(&render(&ph, s, &[on(0, 60)], 480))
    };
    assert_eq!(times(100, 0), at_ticks(&[0, 120, 240]));
    assert_eq!(times(50, 0), at_ticks(&[0, 110, 240]));
    assert_eq!(times(100, 40), at_ticks(&[0, 160, 240])); // the second grid position is late
                                                          // Measured: a sum past 120 is not limited; the late position goes past the next grid line.
    assert_eq!(times(100, 167), at_ticks(&[0, 240, 287]));
}

#[test]
fn octave_range_climbs_each_pass_and_widens_walkers() {
    let ph = phrase("track\n  note 0 p0 v80 g10\nend\n", 120);
    let range = |octave_range| Settings { octave_range, ..defaults() };
    assert_eq!(played(&ph, range(2), &[on(0, 60)], 480), [60, 72, 84, 60]);
    assert_eq!(played(&ph, range(-1), &[on(0, 60)], 360), [60, 48, 60]);
    let up = phrase(&walker("up", 4), 480);
    assert_eq!(played(&up, range(1), &chord(&[60, 64]), 480), [60, 64, 72, 76]);
}

#[test]
fn walker_span_has_no_ceiling_beyond_the_parameters() {
    let notes: String = (0..7).map(|i| format!("  note {} p0 v100 g10\n", i * 60)).collect();
    let ph = phrase(&format!("track\n  select up\n  octaves 4\n{notes}end\n"), 480);
    // Four walked octaves plus three: seven octaves from key 24.
    let s = Settings { octave_range: 3, ..defaults() };
    assert_eq!(played(&ph, s, &[on(0, 24)], 420), [24, 36, 48, 60, 72, 84, 96]);
}

#[test]
fn output_octave_moves_chord_notes_but_not_absolute_template_notes() {
    let ph = phrase(&steps("index\n  keys template+held\n  template 60 a36", &["p0", "p1"]), 240);
    let s = Settings { output_octave: 1, ..defaults() };
    assert_eq!(played(&ph, s, &[on(0, 60)], 240), [36, 72]);
}

#[test]
fn hold_off_stops_at_release() {
    let ph = phrase(&steps_gate("index", &["p0"], 4, 200), 480);
    let ev = render(&ph, defaults(), &[on(0, 60), off(130, 60)], 960);
    assert_eq!(on_keys(&ev).len(), 2);
    let last = ev.last().unwrap();
    assert_eq!((last.off(), last.frame), (Some(60), 130 * TICK)); // the sounding note ends with the arp
}

#[test]
fn hold_on_keeps_playing_and_a_new_gesture_replaces_the_chord() {
    let ph = phrase(&steps_gate("index", &["p0"], 4, 30), 480);
    let s = Settings { hold: HoldMode::On, ..defaults() };
    let keys = [on(0, 60), off(10, 60), on(450, 62), off(460, 62)];
    assert_eq!(played(&ph, s, &keys, 900), [60, 60, 60, 60, 62, 62, 62, 62]);
}

#[test]
fn chord_source_harmony_plays_the_hosts_chord_while_own_keys_hold_the_arp() {
    let ph = phrase(&steps_gate("index", &["p0", "p1", "p2", "p0"], 4, 30), 480);
    let s = Settings { harmony_chord: true, ..defaults() };
    // Own key 84 starts it; the phrase walks the host's chord, which changes at 480 and empties at 960 (the last chord
    // stays); releasing 84 stops it.
    let keys =
        [harmony(0, &[48, 52, 55]), on_at(0, 84, 90), harmony(480, &[50, 53, 57]), harmony(960, &[]), off(1440, 84)];
    assert_eq!(played(&ph, s, &keys, 1920), [48, 52, 55, 48, 50, 53, 57, 50, 50, 53, 57, 50]);
    // Own keys: the option off, or no chord from the host yet (index: one key, p1 and p2 missing).
    assert_eq!(played(&ph, defaults(), &keys, 480), [84, 84]);
    assert_eq!(played(&ph, s, &[on(0, 84)], 480), [84, 84]);
    // Velocity Thru gives the host's keys the velocity of the held key.
    let thru = Settings { velocity_mode: VelocityMode::Thru, ..s };
    let own = Settings { harmony_chord: false, ..thru };
    let velocities = |s, keys: &[Key]| -> Vec<_> {
        render(&ph, s, keys, 480).iter().filter(|e| e.on().is_some()).map(|e| e.kind).map(velocity_of).collect()
    };
    let own_keys = [on_at(0, 48, 90), on_at(0, 52, 90), on_at(0, 55, 90)];
    assert_eq!(velocities(thru, &keys), velocities(own, &own_keys));
    // Hold On keeps the arp going after the release, on the chord the host has now.
    let hold = Settings { hold: HoldMode::On, ..s };
    let keys = [harmony(0, &[48, 52, 55]), on(0, 84), off(10, 84), harmony(480, &[50, 53, 57])];
    assert_eq!(played(&ph, hold, &keys, 960), [48, 52, 55, 48, 50, 53, 57, 50]);
}

fn velocity_of(kind: OutputKind) -> Option<u16> {
    match kind {
        OutputKind::NoteOn { velocity, .. } => Some(velocity),
        _ => None,
    }
}

#[test]
fn sync_off_runs_silently_and_resumes_in_place() {
    let ph = phrase(&walker("index", 4), 480);
    let keys = [on(0, 60), off(130, 60), on(300, 62)];
    let ev = render(&ph, Settings { hold: HoldMode::SyncOff, ..defaults() }, &keys, 480);
    // Released during the second step, pressed again during the fourth: the phrase did not restart.
    assert_eq!(on_frames(&ev), at_ticks(&[0, 120, 360]));
    // The note sounding at the release ends there.
    let second_off = ev.iter().find(|e| e.off().is_some() && e.frame > 120 * TICK).unwrap();
    assert_eq!(second_off.frame, 130 * TICK);
    assert_eq!(on_frames(&render(&ph, defaults(), &keys, 480)), at_ticks(&[0, 120, 300, 420]));
}

#[test]
fn toggle_trigger_starts_and_stops_with_gestures() {
    let ph = phrase(&steps_gate("index", &["p0"], 4, 30), 480);
    let s = Settings { trigger: TriggerMode::Toggle, ..defaults() };
    assert_eq!(played(&ph, s, &[on(0, 60), off(10, 60), on(250, 60), off(260, 60)], 960).len(), 3);
    // A chord pressed together is one toggle: the second gesture stops the arpeggio for good.
    let mut keys = vec![];
    for start in [0, 250] {
        keys.extend([on(start, 60), on(start, 64), off(start + 10, 60), off(start + 10, 64)]);
    }
    assert_eq!(played(&ph, s, &keys, 960).len(), 3);
}

#[test]
fn loop_off_plays_one_pass() {
    let ph = phrase(&steps_gate("index", &["p0"], 4, 30), 480);
    assert_eq!(played(&ph, Settings { looped: false, ..defaults() }, &[on(0, 60)], 1440).len(), 4);
}

#[test]
fn note_and_velocity_limits_with_inverted_ranges() {
    let ph = phrase("track\n  note 0 p0 v100 g60\nend\n", 480);
    // Low above high: the arpeggio plays below 60 and above 71.
    let s = Settings { note_low: 72, note_high: 59, ..defaults() };
    assert_eq!(render(&ph, s, &[on(0, 65)], 480), []); // outside the limits: neither arpeggiated nor passed through
    assert_eq!(played(&ph, s, &[on(0, 50)], 480), [50]);
    let s = Settings { velocity_low: 90, velocity_high: 40, ..defaults() };
    let quiet = render(&ph, s, &[on_at(0, 60, 60)], 480);
    // Not arpeggiated, but played as it is.
    assert_eq!(quiet.iter().map(Ev::on).collect::<Vec<_>>(), [Some((60, 0))]);
    assert_eq!(played(&ph, s, &[on(0, 60)], 480), [60]);
}

#[test]
fn play_only_silences_played_keys() {
    let ph = phrase("track\n  note 0 p0 v100 g60\nend\n", 480);
    let s = Settings { key_mode: KeyMode::SortDirect, play_only: true, ..defaults() };
    assert_eq!(all_on_keys(&render(&ph, s, &[on(0, 60)], 480)), [60]);
}

#[test]
fn accent_adds_accent_tracks_for_one_pass() {
    let ph = phrase(
        "track\n  note 0 k40 v100 g10\n  note 240 k40 v100 g10\nend\ntrack\n  accent\n  note 0 k90 v100 g10\nend\n",
        480,
    );
    let s = Settings { accent_threshold: 100, accent_quantize: false, ..defaults() };
    assert_eq!(played(&ph, s, &[on_at(0, 60, 80)], 960), [40, 40, 40, 40]);
    assert_eq!(played(&ph, s, &[on_at(0, 60, 110)], 960), [90, 40, 40, 40, 40]);
    assert_eq!(played(&ph, Settings { accent_threshold: 0, ..s }, &[on_at(0, 60, 127)], 480), [40, 40]);
}

#[test]
fn random_sfx_plays_at_release_within_its_ranges() {
    let ph = phrase_with("track\n  note 0 p0 v100 g60\nend\n", "length 480\nsfx 120 122 30 50 100");
    let s = Settings { sfx_key_velocity: false, ..defaults() };
    // A release the arpeggio plays on through sounds an SFX note; the last release, which ends it, none.
    let ev = render(&ph, s, &[on_at(0, 60, 90), on_at(0, 64, 90), off(200, 60), off(400, 64)], 600);
    let sfx: Vec<&Ev> = ev.iter().filter(|e| e.on().is_some_and(|n| n.0 >= 120)).collect();
    assert_eq!(sfx.len(), 1);
    assert!((30..=50).contains(&sfx[0].velocity()) && sfx[0].on().unwrap().0 <= 122);
    let sfx_off = ev.iter().find(|e| e.off().is_some_and(|k| k >= 120)).unwrap();
    assert_eq!((sfx[0].frame, sfx_off.frame), (200 * TICK, 300 * TICK)); // at the release, for its own gate
    assert_eq!(played(&ph, s, &[on_at(0, 60, 90), off(200, 60)], 480).len(), 1); // the only key: no SFX
    let s = Settings { sfx_key_velocity: true, sfx_velocity_offset: 10, ..defaults() };
    let keys = [on_at(0, 60, 90), on_at(0, 64, 90), off(200, 60)];
    let ev = render(&ph, s, &keys, 480);
    let velocities = ev.iter().filter(|e| e.on().is_some_and(|n| n.0 >= 120)).map(Ev::velocity);
    assert_eq!(velocities.collect::<Vec<_>>(), [100]);
    // Switched off: the arp note alone.
    assert_eq!(played(&ph, Settings { random_sfx: false, ..s }, &keys, 480).len(), 1);
}

#[test]
fn fixed_sd_bd_maps_kick_and_snare_variants() {
    let ph = phrase(
        "track\n  keys template+held\n  template 48 a35 a40 a42\n  note 0 p0 v100 g10\n  note 0 p1 v100 g10\n  \
         note 0 p2 v100 g10\nend\n",
        480,
    );
    let s = Settings { fixed_sd_bd: true, ..defaults() };
    assert_eq!(sorted(played(&ph, s, &[on(0, 60)], 100)), [36, 38, 42]);
}

#[test]
fn controllers_need_the_held_count_and_the_chord_filter() {
    let ph = phrase(
        "track\n  held 2 any\n  cc 0 1 64\n  bend 0 100\nend\ntrack\n  chords 0x001 0x7ffffffff\n  cc 10 2 5\nend\n",
        480,
    );
    let count = |keys: &[u8]| {
        let ev = render(&ph, defaults(), &chord(keys), 480);
        let bends = ev.iter().filter(|e| matches!(e.kind, OutputKind::Bend(_))).count();
        (bends, ev.iter().filter(|e| matches!(e.kind, OutputKind::Control { .. })).count())
    };
    assert_eq!(count(&[62]), (0, 0)); // root D is outside the second track's C-only filter
    assert_eq!(count(&[60, 64, 67]), (1, 2));
}

#[test]
fn change_timing_measure_waits_for_the_pass_end() {
    let a = phrase(&steps_gate("index", &["p0"], 4, 30), 480);
    let b = phrase(&steps_gate("index", &["k90"], 4, 30), 480);
    let run = |change_timing| {
        let s = Settings { change_timing, ..defaults() };
        let changes = vec![(130, Settings { slot: 1, ..s })];
        on_keys(&Render { phrase: &a, other: Some(&b), settings: s, changes, block: 50 }.run(&[on(0, 60)], 960))
    };
    assert_eq!(run(ChangeTiming::Measure), [60, 60, 60, 60, 90, 90, 90, 90]);
    assert_eq!(run(ChangeTiming::Realtime), [60, 60, 90, 90, 90, 90, 90, 90]);
}

#[test]
fn sync_quantize_waits_for_the_grid() {
    let ph = phrase(&steps_gate("index", &["p0"], 2, 30), 240);
    let s = Settings { sync_quantize: 480, ..defaults() };
    assert_eq!(on_frames(&render(&ph, s, &[on(100, 60)], 960))[0], 480 * TICK);
}

#[test]
fn output_does_not_depend_on_block_size() {
    let ph = phrase(
        "track\n  select updown\n  octaves 2\n  note 0 p0 v90 g70\n  note 90 p0 v80 g200\n  note 333 p0 v70 g5\n  \
         cc 400 7 9\nend\n",
        480,
    );
    let settings = Settings { swing: 30, quantize_strength: 60, octave_range: 1, ..defaults() };
    let keys = [on(3, 60), on(17, 64), off(700, 64), on(900, 67), off(1500, 60)];
    let run = |block| Render { phrase: &ph, other: None, settings, changes: vec![], block }.run(&keys, 2000);
    assert_eq!(run(37), run(512));
}

#[test]
fn randomize_moves_keys_within_its_window() {
    let notes: String = (0..6).map(|i| format!("  note {} p0 v100 g10\n", i * 60)).collect();
    let ph = phrase(&format!("track\n  randomize 0 127 0 127 0 2 0 0\n{notes}end\n"), 480);
    let keys = played(&ph, defaults(), &[on(0, 60)], 480);
    assert_eq!(keys.len(), 6);
    assert!(keys.iter().all(|k| (60..=62).contains(k)));
    assert!(keys.iter().any(|&k| k != 60));
}

#[test]
fn relative_and_fallback_sources() {
    let ph = phrase(
        "track\n  root 60\n  note 0 r67 v100 g10\n  note 120 p3/k30 v100 g10\n  note 240 p0/k30 v100 g10\nend\n",
        480,
    );
    assert_eq!(played(&ph, defaults(), &[on(0, 62)], 480), [69, 30, 62]);
}

/// A style track written for a source chord `(root, chord_type)` with one rule for its three zones, playing `keys` at
/// `spacing` ticks.
fn style_phrase_for(root: u8, chord_type: u8, rule: &str, keys: &[u8], spacing: usize) -> Phrase {
    let mut body = format!("track\n  select style\n  style {root} {chord_type}\n");
    for zone in ["low", "mid", "high"] {
        body += &format!("  rule {zone} {rule}\n");
    }
    for (i, key) in keys.iter().enumerate() {
        body += &format!("  note {} k{key} v80 g10\n", i * spacing);
    }
    phrase(&(body + "end\n"), 480)
}

/// A style track written for C major 7 with one rule for its three zones, playing `keys` at `spacing` ticks.
fn style_phrase(rule: &str, keys: &[u8], spacing: usize) -> Phrase {
    style_phrase_for(0, 2, rule, keys, spacing)
}

#[test]
fn style_tracks_move_source_chords_to_the_held_chord() {
    // Written for C major 7: C E G B. Held D minor 7 (D F A C): root moves up 2, the 3rd and 7th flatten.
    let ph = phrase(
        "track\n  select style\n  style 0 2\n  note 0 k60 v100 g10\n  note 0 k64 v100 g10\n  note 0 k67 v100 g10\n  \
         note 0 k71 v100 g10\nend\n",
        480,
    );
    assert_eq!(sorted(played(&ph, defaults(), &chord(&[50, 53, 57, 60]), 100)), [62, 65, 69, 72]);
}

const MAJOR: &[u8] = &[60, 64, 67];
const MAJOR_7: &[u8] = &[60, 64, 67, 71];
const AUGMENTED: &[u8] = &[60, 64, 68];
const MINOR: &[u8] = &[60, 63, 67];
const MINOR_7: &[u8] = &[60, 63, 67, 70];
const MINOR_7_B5: &[u8] = &[60, 63, 66, 70];
const DIMINISHED: &[u8] = &[60, 63, 66];
const DOMINANT_7: &[u8] = &[60, 64, 67, 70];
const SUS4: &[u8] = &[60, 65, 67];

#[test]
fn root_transposed_style_notes_follow_the_measured_tables() {
    // Measured (reference phrases, source chord C major 7, held chords on C): table 1 moves E to E flat and B to C on
    // C minor, and B to B flat on C minor 7 and C 7.
    let ph = style_phrase("0 1 0 6 0 127 1", &[64, 71], 100);
    assert_eq!(played(&ph, defaults(), &chord(MINOR), 200), [63, 72]);
    assert_eq!(played(&ph, defaults(), &chord(MINOR_7), 200), [63, 70]);
    assert_eq!(played(&ph, defaults(), &chord(DOMINANT_7), 200), [64, 70]);
}

#[test]
fn root_transposed_style_notes_follow_non_maj7_sources_and_table_6() {
    // Table 1, source C minor (8): degree 3 (Eb) moves +1 on major/maj7/aug/7 and +2 on sus4; degree 7 (G) moves +1
    // on aug and -1 on m7b5/dim.
    let min_t1 = style_phrase_for(0, 8, "0 1 0 6 0 127 1", &[63, 67], 100);
    assert_eq!(played(&min_t1, defaults(), &chord(MAJOR), 200), [64, 67]);
    assert_eq!(played(&min_t1, defaults(), &chord(AUGMENTED), 200), [64, 68]);
    assert_eq!(played(&min_t1, defaults(), &chord(MINOR_7_B5), 200), [63, 66]);
    assert_eq!(played(&min_t1, defaults(), &chord(SUS4), 200), [65, 67]);

    // Table 1, source C minor 7 (10): degree 10 (Bb) moves +2 on major/minor/dim/sus4, +1 on maj7, -2 on aug, 0 on
    // m7/7. Held-out root F (+5 semitones): F major 7 moves Bb (70) -> F+10+1 = 76 (E).
    let m7_t1 = style_phrase_for(0, 10, "0 1 0 6 0 127 1", &[63, 70], 100);
    assert_eq!(played(&m7_t1, defaults(), &chord(MAJOR), 200), [64, 72]);
    assert_eq!(played(&m7_t1, defaults(), &chord(MAJOR_7), 200), [64, 71]);
    assert_eq!(played(&m7_t1, defaults(), &chord(AUGMENTED), 200), [64, 68]);
    assert_eq!(played(&m7_t1, defaults(), &chord(DOMINANT_7), 200), [64, 70]);
    assert_eq!(played(&m7_t1, defaults(), &chord(&[65, 69, 72, 76]), 200), [69, 76]);

    // Table 2, source C major (0) and C minor (8): degree 0 (root) moves to the 7th on 7th chords (-1 on maj7, -2 on
    // m7/m7b5/7) and stays 0 on triads.
    let maj_t2 = style_phrase_for(0, 0, "0 2 0 6 0 127 1", &[60, 64, 67], 100);
    assert_eq!(played(&maj_t2, defaults(), &chord(MAJOR), 300), [60, 64, 67]);
    assert_eq!(played(&maj_t2, defaults(), &chord(MAJOR_7), 300), [59, 64, 67]);
    assert_eq!(played(&maj_t2, defaults(), &chord(MINOR_7), 300), [58, 63, 67]);
    assert_eq!(played(&maj_t2, defaults(), &chord(DOMINANT_7), 300), [58, 64, 67]);

    // Table 2, source C minor 7 (10): degree 10 moves +2 on aug (unlike table 1's -2), degree 8 moves -1 on aug.
    let m7_t2 = style_phrase_for(0, 10, "0 2 0 6 0 127 1", &[68, 70], 100);
    assert_eq!(played(&m7_t2, defaults(), &chord(AUGMENTED), 200), [67, 72]);

    // Table 2, source C minor 7 (11) (14): degree 5 (F) moves +2 on major/minor/7/sus4, +3 on aug, +1 on m7b5/dim.
    let m711_t2 = style_phrase_for(0, 14, "0 2 0 6 0 127 1", &[65], 100);
    assert_eq!(played(&m711_t2, defaults(), &chord(MAJOR), 100), [67]);
    assert_eq!(played(&m711_t2, defaults(), &chord(AUGMENTED), 100), [68]);
    assert_eq!(played(&m711_t2, defaults(), &chord(DIMINISHED), 100), [66]);

    // Table 6, source C major 7 (2): degree 4 stays 0 on sus4 (unlike table 1's +1), degree 9 moves -1 on minor/m7/dim.
    let maj7_t6 = style_phrase_for(0, 2, "0 6 0 6 0 127 1", &[64, 69], 100);
    assert_eq!(played(&maj7_t6, defaults(), &chord(SUS4), 200), [64, 69]);
    assert_eq!(played(&maj7_t6, defaults(), &chord(MINOR), 200), [63, 68]);
    assert_eq!(played(&maj7_t6, defaults(), &chord(MINOR_7), 200), [63, 68]);
}

#[test]
fn root_fixed_style_notes_follow_the_measured_tables() {
    // Measured (reference phrases, source chord C major 7): root fixed with table 0 leaves a note as written whatever
    // chord is held; with table 2 a note by itself moves to the chord's tone nearby (E to E flat on C minor, B to C on
    // C major, B to B flat on C 7).
    let bypass = style_phrase("1 0 0 7 0 127 1", &[64, 71], 100);
    assert_eq!(played(&bypass, defaults(), &chord(MINOR), 200), [64, 71]);
    assert_eq!(played(&bypass, defaults(), &chord(DOMINANT_7), 200), [64, 71]);
    let table2 = style_phrase("1 2 0 7 0 127 1", &[64, 71], 100);
    assert_eq!(played(&table2, defaults(), &chord(MINOR), 200), [63, 72]);
    assert_eq!(played(&table2, defaults(), &chord(MAJOR), 200), [64, 72]);
    assert_eq!(played(&table2, defaults(), &chord(DOMINANT_7), 200), [64, 70]);
}

#[test]
fn root_fixed_style_voices_move_together_to_the_held_chord() {
    // Measured (a reference phrase): G B E G written for C maj7, root fixed, plays G C E G on C, A C F A on D minor 7
    // and F B D F on G 7: tones in the voices' register, four-tone chords without their root, every tone covered,
    // least motion, ties upward.
    let ph = style_phrase("1 2 0 7 0 127 1", &[55, 59, 64, 67], 0);
    let voiced = |keys: &[u8]| sorted(played(&ph, defaults(), &chord(keys), 100));
    assert_eq!(voiced(&[60, 64, 67]), [55, 60, 64, 67]);
    assert_eq!(voiced(&[62, 65, 69, 72]), [57, 60, 65, 69]);
    assert_eq!(voiced(&[55, 59, 62, 65]), [53, 59, 62, 65]);
}

#[test]
fn processing_never_allocates() {
    // Enough events that a sort with a buffer would allocate.
    let controllers: String = (0..400).map(|i| format!("  cc {i} 1 {}\n", i % 128)).collect();
    let ph = phrase_with(
        &format!(
            "track\n  select updown\n  octaves 3\n  keys template+held\n  template 60 c64 a36\n  note 0 p0 v90 g70\n  \
             note 90 p1 v80 g200\n  cc 100 1 1\nend\ntrack\n  select style\n  note 0 k64 v100 g30\nend\n\
             track\n  accent\n  note 0 p0 v100 g30\nend\ntrack\n{controllers}end\n"
        ),
        "length 480\nsfx 100 110 1 127 50",
    );
    let other = phrase(&walker("random", 4), 480);
    let s = Settings { accent_threshold: 64, swing: 20, quantize_strength: 50, octave_range: 2, ..defaults() };
    let mut p = Player::new();
    p.set_phrase(0, Some(&ph));
    p.set_phrase(1, Some(&other));
    let mut c = Collect { events: Vec::with_capacity(100_000), base: 0 };
    let clock = Clock::default();
    let counted = allocations(|| {
        p.set_settings(s);
        for i in 0..4000 * TICK / 128 {
            if i == 300 {
                p.set_settings(Settings { slot: 1, quantize_strength: 80, ..s });
            }
            let mut b = p.begin(&clock, 128, &mut c);
            if i % 20 == 1 {
                b.key_on(5, 0, 60 + (i % 7) as u8, 70 + (i % 50) as u8, -1);
            }
            if i % 20 == 15 {
                b.key_off(9, 0, 60 + ((i - 14) % 7) as u8, -1);
            }
            if i == 700 || i == 900 {
                b.sustain(0, 0, i == 700);
            }
            b.end();
        }
        let mut b = p.begin(&clock, 128, &mut c);
        b.panic(0);
        b.end();
    });
    assert_eq!(counted, 0);
    assert!(c.events.len() > 100);
}

#[test]
fn reset_plays_as_a_new_player_and_never_allocates() {
    let ph = phrase_with(&walker("random", 8), "length 960\nsfx 100 110 1 127 50");
    let other = phrase(&walker("up", 4), 480);
    // A triad and the host's chord, released half-way through `blocks` blocks.
    let drive = |p: &mut Player, blocks: i64| {
        let mut c = Collect::default();
        for i in 0..blocks {
            c.base = i * 256;
            let mut b = p.begin(&Clock::default(), 256, &mut c);
            if i == 3 {
                b.set_harmony(0, [1 << 50 | 1 << 53 | 1 << 57, 0]);
                [60, 64, 67].iter().for_each(|&key| b.key_on(10, 0, key, 90, -1));
            }
            if i == blocks / 2 {
                [60, 64, 67].iter().for_each(|&key| b.key_off(0, 0, key, -1));
            }
            b.end();
        }
        c.events
    };
    let s = Settings { harmony_chord: true, quantize_strength: 50, ..defaults() };
    let mut used = player(&ph, s);
    used.set_phrase(1, Some(&other));
    drive(&mut used, 1000);
    // Left sounding: reset forgets it.
    let mut c = Collect::default();
    let mut b = used.begin(&Clock::default(), 1, &mut c);
    b.key_on(0, 0, 72, 100, -1);
    b.end();
    assert!(!used.idle());
    assert_eq!(allocations(|| used.reset()), 0);
    assert!(used.idle());
    let mut fresh = Player::new();
    fresh.set_phrase(0, Some(&ph));
    fresh.set_phrase(1, Some(&other));
    for next in [s, Settings { harmony_chord: false, ..s }] {
        let [a, b] = [&used, &fresh].map(|p| {
            let mut p = p.clone();
            p.set_settings(next);
            drive(&mut p, 200)
        });
        assert!(b.len() > 8);
        assert_eq!(a, b);
    }
}

/// Keys at times in seconds (velocity 0: released), rendered at `rate` with a host beat timeline from beat 0.3 on.
fn render_at(rate: f64, ph: &Phrase, s: Settings, keys: &[(f64, u8, u8)], seconds: f64) -> Vec<Ev> {
    let mut p = player(ph, s);
    let mut c = Collect::default();
    let mut keys = keys.iter().map(|&(at, key, velocity)| ((at * rate).ceil() as i64, key, velocity)).peekable();
    let total = (seconds * rate) as i64;
    for pos in (0..total).step_by(100) {
        let n = 100.min(total - pos);
        c.base = pos;
        let clock = Clock { sample_rate: rate, beats: Some(0.3 + pos as f64 * 2.0 / rate), ..Clock::default() };
        let mut b = p.begin(&clock, n as u32, &mut c);
        while let Some((at, key, velocity)) = keys.next_if(|k| k.0 < pos + n) {
            let frame = (at - pos) as u32;
            if velocity > 0 {
                b.key_on(frame, 0, key, velocity, -1);
            } else {
                b.key_off(frame, 0, key, -1);
            }
        }
        b.end();
    }
    c.events
}

#[test]
fn timing_is_the_same_at_every_sample_rate() {
    let body = walker("updown", 16) + "track\n  note 37 p0 v70 g333\n  cc 500 1 64\nend\n";
    let ph = phrase(&body, 1920);
    // 133 %: phrase ticks are not whole frames at any rate.
    let s = Settings { unit: 4, swing: 30, quantize_strength: 40, sync_quantize: 240, octave_range: 1, ..defaults() };
    let mut keys = vec![(0.1234, 60, 100), (0.1234, 64, 90), (0.1234, 67, 80)];
    keys.extend([60, 64, 67].map(|key| (2.7, key, 0)));
    let reference = render_at(48000.0, &ph, s, &keys, 4.0);
    assert!(reference.len() > 25);
    for rate in [44100.0, 48000.0, 88200.0, 96000.0, 192000.0] {
        let got = render_at(rate, &ph, s, &keys, 4.0);
        assert_eq!(got.len(), reference.len());
        for (got, want) in got.iter().zip(&reference) {
            assert_eq!(got.kind, want.kind);
            // Each event lands on the first frame at or after its time: within one frame of each rate.
            let apart = (got.frame as f64 / rate - want.frame as f64 / 48000.0).abs();
            assert!(apart <= 1.0 / rate + 1.0 / 48000.0 + 1e-9);
        }
    }
}

#[test]
fn an_accent_started_mid_phrase_silences_normal_notes_for_a_quarter() {
    // Measured (a reference phrase): normal-track notes in the accent's first quarter note are left out when the
    // accent starts after the phrase; one starting with the phrase leaves them in.
    let ph = phrase(
        "track\n  note 0 k40 v100 g10\n  note 600 k41 v100 g10\n  note 840 k42 v100 g10\n  note 1200 k43 v100 g10\nend\n\
         track\n  accent\n  note 0 k90 v100 g10\nend\n",
        1920,
    );
    let s = Settings { accent_threshold: 100, accent_quantize: false, ..defaults() };
    // 41 and 42 fall in 500..980.
    assert_eq!(played(&ph, s, &[on_at(0, 60, 80), on_at(500, 64, 110)], 1900), [40, 90, 43]);
    assert_eq!(played(&ph, s, &[on_at(0, 60, 110)], 1900), [90, 40, 41, 42, 43]);
}

/// Records every event with its block, and accepts only `accept` of them per block.
struct Strict {
    events: Vec<(i64, u32, OutputKind)>,
    accept: usize,
    taken: usize,
    block: i64,
}

impl Default for Strict {
    fn default() -> Self {
        Self { events: vec![], accept: usize::MAX, taken: 0, block: 0 }
    }
}

impl Sink for Strict {
    fn push(&mut self, o: &Output) -> bool {
        if self.taken >= self.accept {
            return false;
        }
        self.taken += 1;
        self.events.push((self.block, o.frame, o.kind));
        true
    }
}

fn is_on(kind: &OutputKind) -> bool {
    matches!(kind, OutputKind::NoteOn { .. })
}

impl Strict {
    fn ons(&self, blocks: std::ops::Range<i64>) -> usize {
        self.events.iter().filter(|e| blocks.contains(&e.0) && is_on(&e.2)).count()
    }

    /// Block and frame of every note-off.
    fn offs(&self) -> Vec<(i64, u32)> {
        let offs = self.events.iter().filter(|e| matches!(e.2, OutputKind::NoteOff { .. }));
        offs.map(|e| (e.0, e.1)).collect()
    }

    /// Every note-off ends a note that sounds, and at the end none does.
    fn assert_paired(&self) {
        let mut open = vec![];
        for (block, _, kind) in &self.events {
            match kind {
                OutputKind::NoteOn { id, .. } => open.push(*id),
                OutputKind::NoteOff { id, .. } => {
                    let at = open.iter().position(|o| o == id);
                    open.remove(at.unwrap_or_else(|| panic!("note-off without a note, block {block}")));
                }
                _ => {}
            }
        }
        assert_eq!(open, [], "notes left sounding");
    }
}

/// Drives blocks of 128 frames; `at` acts inside each.
fn drive(
    p: &mut Player,
    c: &mut Strict,
    blocks: std::ops::Range<i64>,
    mut at: impl FnMut(i64, &mut Block<&Phrase, Strict>),
) {
    for block in blocks {
        c.block = block;
        c.taken = 0;
        let mut b = p.begin(&Clock::default(), 128, c);
        at(block, &mut b);
        b.end();
    }
}

#[test]
fn a_degenerate_phrase_is_capped_per_block_without_losing_notes_or_position() {
    // A one-tick loop at 3840 per quarter, 999 BPM and unit 50 % (the fastest clock): ~10 passes per frame, far more
    // than the cap per 128-frame block, with eight keys held.
    let ph = phrase_with("track\n  select up\n  note 0 p0 v100 g1\nend\n", "ppq 3840\nlength 1");
    let mut p = player(&ph, Settings { unit: 0, ..defaults() });
    let mut c = Strict::default();
    let clock = Clock { tempo: 999.0, ..Clock::default() };
    let keys = [60, 62, 64, 65, 67, 69, 71, 72];
    for block in 0..700 {
        c.block = block;
        let mut b = p.begin(&clock, 128, &mut c);
        match block {
            0 => keys.iter().for_each(|&key| b.key_on(0, 0, key, 100, -1)),
            400 => keys.iter().for_each(|&key| b.key_off(0, 0, key, -1)),
            _ => {}
        }
        b.end();
    }
    let mut per_block = vec![0; 700];
    c.events.iter().for_each(|e| per_block[e.0 as usize] += 1);
    assert!(per_block.iter().all(|&n| n <= MAX_BLOCK_EVENTS));
    assert!(per_block[..400].iter().any(|&n| n >= MAX_BLOCK_EVENTS - 20)); // it did hit the cap
    let ons = c.events.iter().filter_map(|e| match e.2 {
        OutputKind::NoteOn { key, .. } => Some(key),
        _ => None,
    });
    let ons: Vec<u8> = ons.collect();
    // None lost or repeated: the walk goes on where it was.
    assert!(ons.iter().zip(keys.iter().cycle()).all(|(got, want)| got == want));
    assert!(ons.len() > 400 * 40);
    c.assert_paired();
}

#[test]
fn tempo_is_sanitized_to_a_range() {
    let ph = phrase(&walker("up", 8), 1920);
    let run = |tempo| {
        let mut p = player(&ph, defaults());
        let mut c = Collect::default();
        for block in 0..400 {
            c.base = block * 128;
            let mut b = p.begin(&Clock { tempo, ..Clock::default() }, 128, &mut c);
            if block == 0 {
                b.key_on(0, 0, 60, 100, -1);
            }
            b.end();
        }
        c.events
    };
    let (at_120, lowest, highest) = (run(120.0), run(MIN_TEMPO), run(MAX_TEMPO));
    assert!(lowest != at_120 && highest != at_120 && highest != lowest);
    for tempo in [f64::NAN, 0.0, -90.0] {
        assert_eq!(run(tempo), at_120);
    }
    assert_eq!(run(1e9), highest);
    assert_eq!(run(1e300), highest);
    assert_eq!(run(5.0), lowest);
    assert_eq!((clean_tempo(f64::INFINITY), clean_tempo(-f64::INFINITY)), (120.0, 120.0));
}

#[test]
fn a_host_that_refuses_events_leaves_no_stuck_note_and_no_orphan_note_off() {
    // A note every 500 frames lasting 400; the host refuses all but n events per block for three blocks of 128, then
    // takes everything for three, over and over.
    let ph = phrase(
        "track\n  select up\n  note 0 p0 v100 g8\n  note 10 p0 v100 g8\n  note 20 p0 v100 g8\n  note 30 p0 v100 g8\nend\n",
        40,
    );
    for accepted in 0..=3 {
        let mut p = player(&ph, defaults());
        let mut c = Strict::default();
        for block in 0..700 {
            c.accept = if block < 600 && block % 6 < 3 { accepted } else { usize::MAX };
            drive(&mut p, &mut c, block..block + 1, |_, b| match block {
                0 => [60, 64, 67].iter().for_each(|&key| b.key_on(0, 0, key, 100, -1)),
                500 => [60, 64, 67].iter().for_each(|&key| b.key_off(0, 0, key, -1)),
                _ => {}
            });
        }
        assert!(c.ons(0..700) > 100);
        c.assert_paired();
        assert!(p.idle(), "accepting {accepted} per block");
    }
}

#[test]
fn event_times_stay_inside_the_block_and_in_order() {
    let ph = phrase(&walker("up", 8), 1920);
    let mut p = player(&ph, defaults());
    let mut c = Strict::default();
    for block in 0..200 {
        let frames = if block % 7 == 3 { 0 } else { 128 };
        c.block = block;
        c.taken = 0;
        c.accept = if block % 5 == 4 { 1 } else { usize::MAX };
        let first = c.events.len();
        let mut b = p.begin(&Clock::default(), frames, &mut c);
        match block {
            1 => {
                b.key_on(127, 0, 60, 100, -1);
                b.key_on(0, 0, 64, 100, -1);
            }
            60 => b.panic(0),
            61 => {
                b.key_on(5, 0, 62, 100, -1);
                b.key_off(127, 0, 62, -1);
            }
            _ => {}
        }
        b.end();
        let times: Vec<u32> = c.events[first..].iter().map(|e| e.1).collect();
        assert!(times.is_sorted() && times.iter().all(|&t| t < frames));
    }
}

#[test]
fn stop_releases_the_arpeggio_clears_the_latch_and_keeps_hold() {
    let ph = phrase(&walker("up", 4), 1920);
    let mut p = player(&ph, Settings { hold: HoldMode::On, ..defaults() });
    let mut c = Strict::default();
    drive(&mut p, &mut c, 0..400, |block, b| match block {
        1 => {
            b.key_on(0, 0, 60, 100, -1); // latched
            b.key_off(5, 0, 60, -1);
        }
        300 => b.stop(7),
        _ => {}
    });
    assert!(c.ons(0..300) > 2);
    assert_eq!(c.ons(300..400), 0); // nothing after STOP until a key
    assert!(c.offs().iter().filter(|o| **o == (300, 7)).count() <= 1);
    c.assert_paired();
    assert!(p.idle());
    // Hold is still On: the next key latches again and starts from the top of the phrase.
    drive(&mut p, &mut c, 400..700, |block, b| {
        if block == 401 {
            b.key_on(0, 0, 62, 100, -1);
            b.key_off(5, 0, 62, -1);
        }
    });
    assert!(c.ons(400..700) > 2);
    let first = c.events.iter().find(|e| e.0 >= 400 && is_on(&e.2)).unwrap();
    assert!(matches!(first.2, OutputKind::NoteOn { key: 62, .. }));
}

#[test]
fn stop_with_nothing_running_sends_nothing_and_twice_changes_nothing() {
    let ph = phrase(&walker("up", 4), 1920);
    let mut p = player(&ph, defaults());
    let mut c = Strict::default();
    drive(&mut p, &mut c, 0..3, |_, b| {
        b.stop(0);
        b.stop(0);
    });
    assert_eq!(c.events, []);
    drive(&mut p, &mut c, 3..13, |block, b| match block {
        3 => b.key_on(0, 0, 60, 100, -1),
        6 => {
            b.stop(3);
            b.stop(3);
        }
        _ => {}
    });
    c.assert_paired();
    assert_eq!(c.ons(7..13), 0);
}

#[test]
fn a_note_between_its_on_and_off_gets_one_off_at_the_stop_frame() {
    let ph = phrase("track\n  select up\n  note 0 p0 v100 g8000\nend\n", 1920);
    let mut p = player(&ph, defaults());
    let mut c = Strict::default();
    drive(&mut p, &mut c, 0..4, |block, b| match block {
        0 => b.key_on(0, 0, 60, 100, -1),
        2 => b.stop(50),
        _ => {}
    });
    assert_eq!((c.ons(0..4), c.offs()), (1, vec![(2, 50)]));
}

#[test]
fn a_key_after_the_stop_frame_starts_afresh_and_one_before_it_is_stopped() {
    let ph = phrase("track\n  select up\n  note 0 p0 v100 g8000\nend\n", 1920);
    let mut p = player(&ph, defaults());
    let mut c = Strict::default();
    drive(&mut p, &mut c, 0..3, |block, b| {
        if block == 1 {
            b.key_on(10, 0, 60, 100, -1);
            b.stop(20);
            b.key_on(30, 0, 64, 100, -1);
        }
    });
    // The first ends at 20; the second is still sounding.
    assert_eq!((c.ons(0..3), c.offs()), (2, vec![(1, 20)]));
    drive(&mut p, &mut c, 3..4, |_, b| b.stop(0));
    assert_eq!(c.offs().len(), 2);
}

#[test]
fn stop_leaves_played_keys_that_pass_through_and_releases_those_the_pedal_holds() {
    let pass = Settings { on: false, ..defaults() };
    let mut p = Player::new();
    p.set_settings(pass);
    let mut c = Strict::default();
    drive(&mut p, &mut c, 0..3, |block, b| match block {
        0 => {
            b.key_on(0, 0, 60, 100, -1);
            b.sustain(1, 0, true);
            b.key_on(2, 0, 64, 100, -1);
            b.key_off(3, 0, 64, -1);
        }
        1 => b.stop(9),
        _ => b.sustain(0, 0, false),
    });
    // 64 was held by the pedal: released at the stop frame; 60 is held by the finger and untouched.
    assert_eq!(c.offs(), [(1, 9)]);
    assert!(c.events.iter().any(|e| matches!(e.2, OutputKind::NoteOff { key: 64, .. })));
    drive(&mut p, &mut c, 3..4, |_, b| b.key_off(0, 0, 60, -1));
    assert_eq!(c.offs().len(), 2);
    // A panic still ends them all.
    let mut p = Player::new();
    p.set_settings(pass);
    let mut c = Strict::default();
    drive(&mut p, &mut c, 0..2, |block, b| if block == 0 { b.key_on(0, 0, 60, 100, -1) } else { b.panic(4) });
    assert_eq!(c.offs(), [(1, 4)]);
}

/// The C++ tests' generator: the same cases.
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
}

const HOLDS: [HoldMode; 3] = [HoldMode::SyncOff, HoldMode::Off, HoldMode::On];

#[test]
fn every_note_on_has_one_note_off_through_stops_and_panics() {
    let mut r = Random(777);
    let ph = phrase(&walker("up", 6), 1920);
    for _ in 0..40 {
        let settings = Settings { on: !r.one_in(5), hold: HOLDS[r.below(3) as usize], ..defaults() };
        let mut p = player(&ph, settings);
        let mut c = Strict::default();
        let (mut keys, mut pedal, mut stopped) = ([false; 4], false, false);
        let mut quiet = vec![]; // blocks after a stop with no key since
        drive(&mut p, &mut c, 0..300, |block, b| {
            let mut was_stopped = stopped;
            if r.one_in(6) {
                let k = r.below(4) as usize;
                let (frame, key) = (r.below(128), 60 + k as u8);
                keys[k] = !keys[k];
                if keys[k] {
                    b.key_on(frame, 0, key, 100, -1);
                    (stopped, was_stopped) = (false, false);
                } else {
                    b.key_off(frame, 0, key, -1);
                }
            }
            if r.one_in(30) {
                pedal = !pedal;
                b.sustain(r.below(128), 0, pedal);
            }
            if r.one_in(40) {
                let mut changed = settings; // struct update syntax in a closure crashes rustc 1.95.0
                changed.hold = HOLDS[r.below(3) as usize];
                b.set_settings(changed);
            }
            if r.one_in(25) {
                b.stop(r.below(128));
                stopped = true;
            } else if r.one_in(60) {
                b.panic(r.below(128));
                keys = [false; 4];
                stopped = true;
            }
            if was_stopped {
                quiet.push(block);
            }
        });
        // Release everything still held, then every note must be closed.
        drive(&mut p, &mut c, 300..303, |block, b| {
            if block == 300 {
                (60..64).zip(keys).filter(|k| k.1).for_each(|k| b.key_off(0, 0, k.0, -1));
                b.sustain(0, 0, false);
                b.stop(0);
            }
        });
        c.assert_paired();
        assert!(quiet.iter().all(|&block| c.ons(block..block + 1) == 0));
    }
}

#[test]
fn a_block_of_no_frames_sends_nothing_and_the_note_off_waits() {
    let mut p = Player::new();
    p.set_settings(Settings { on: false, ..defaults() }); // keys pass through
    let mut c = Strict::default();
    for (block, frames) in [128, 0, 0, 128].into_iter().enumerate() {
        c.block = block as i64;
        let mut b = p.begin(&Clock::default(), frames, &mut c);
        match block {
            0 => b.key_on(10, 0, 60, 100, -1),
            1 => b.key_off(0, 0, 60, -1),
            _ => {}
        }
        b.end();
    }
    // The on, then the off at the start of the next block with frames.
    assert_eq!((c.events.len(), c.ons(0..1), c.offs()), (2, 1, vec![(3, 0)]));
    assert!(p.idle());
}

#[test]
fn work_per_block_stays_bounded_for_any_phrase_and_clock() {
    // Random phrases, settings, tempos, block sizes and keys: no block handles more than MAX_STEPS moments, so the
    // audio thread is never held up. The first case alone needs far more than that: a one-tick loop at 3840 per
    // quarter, 50 %, at the fastest tempo.
    let mut r = Random(12345);
    let selects = "index index-last index-first bounce bounce2 cycle up down updown updown2 random style";
    let selects: Vec<&str> = selects.split(' ').collect();
    for case in 0..300 {
        let first = case == 0;
        let ppq = if first { 3840 } else { [24, 96, 480, 3840][r.below(4) as usize] };
        let longest = if r.one_in(2) { 8000 } else { 8 };
        let length = if first { 1 } else { 1 + r.below(longest) };
        let mut body = String::new();
        for _ in 0..1 + r.below(3) {
            let select = selects[r.below(12) as usize];
            let keys = ["held", "template+held", "template+upper"][r.below(3) as usize];
            body += &format!("track\n  select {select}\n  keys {keys}\n  template 60 c64 a36\n");
            if r.one_in(4) {
                body += "  accent\n";
            }
            if r.one_in(3) {
                body += &format!("  held {} any\n", 1 + r.below(3));
            }
            let mut tick = 0;
            for _ in 0..r.below(40) {
                // Many on one tick, some past the end.
                if r.one_in(3) {
                    tick += r.below(length + 1);
                }
                if r.one_in(4) {
                    body += &format!("  cc {tick} 74 {}\n", r.below(128));
                } else {
                    let (position, octave) = (r.below(4), if r.one_in(2) { "" } else { "+1" });
                    let (velocity, gate) = (1 + r.below(127), 1 + r.below(2000));
                    body += &format!("  note {tick} p{position}{octave} v{velocity} g{gate}\n");
                }
            }
            body += "end\n";
        }
        let ph = phrase_with(&body, &format!("ppq {ppq}\nlength {length}"));
        let settings = Settings {
            unit: if first { 0 } else { r.below(10) as usize },
            hold: HOLDS[r.below(3) as usize],
            looped: !r.one_in(4),
            octave_range: r.below(7) as i32 - 3,
            quantize_strength: if r.one_in(2) { r.below(101) as i32 } else { 0 },
            swing: r.below(241) as i32 - 120,
            accent_threshold: if r.one_in(2) { 1 + r.below(127) as i32 } else { 0 },
            sync_quantize: if r.one_in(2) { 120 } else { 0 },
            ..defaults()
        };
        let mut p = player(&ph, settings);
        let tempo = if first { 30000.0 } else { 20.0 * 50f64.powf(f64::from(r.below(1001)) / 1000.0) };
        let clock = Clock { tempo, ..Clock::default() }; // 20 .. 1000 BPM
        let frames = if first { 1024 } else { 1 + r.below(2048) };
        for _ in 0..40 {
            let mut c = Collect::default();
            let mut b = p.begin(&clock, frames, &mut c);
            let mut frame = 0;
            for _ in 0..r.below(3) {
                frame = r.below(frames).max(frame);
                let key = 48 + r.below(24) as u8;
                if r.one_in(3) {
                    b.key_off(frame, 0, key, -1);
                } else {
                    b.key_on(frame, 0, key, 1 + r.below(127) as u8, -1);
                }
            }
            b.end();
            assert!(p.steps() <= MAX_STEPS);
        }
    }
}

/// Runs with flush-to-zero and denormal inputs read as zero, as some plugins leave it on a host's audio thread.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn flushing_to_zero<T>(run: impl FnOnce() -> T) -> T {
    use std::arch::asm;
    #[cfg(target_arch = "aarch64")]
    fn swap(change: impl FnOnce(u64) -> u64) -> u64 {
        let old: u64;
        // SAFETY: reads and sets this thread's floating-point control register.
        unsafe {
            asm!("mrs {}, fpcr", out(reg) old);
            asm!("msr fpcr, {}", in(reg) change(old));
        }
        old
    }
    #[cfg(target_arch = "x86_64")]
    fn swap(change: impl FnOnce(u32) -> u32) -> u32 {
        let mut old = 0u32;
        // SAFETY: stores this thread's floating-point control register to `old` and loads it from `new`.
        unsafe {
            asm!("stmxcsr [{}]", in(reg) &mut old);
            let new = change(old);
            asm!("ldmxcsr [{}]", in(reg) &new);
        }
        old
    }
    let flush = if cfg!(target_arch = "aarch64") { 1 << 24 } else { 0x8040 };
    let old = swap(|bits| bits | flush);
    let result = run();
    swap(|_| old);
    result
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn phrases_play_the_same_with_flush_to_zero() {
    // The patterns of the arps in three converted Performances that stalled hosted (with an event on tick 0): a
    // two-key octave climb for 1-2 held keys, a three-key one for exactly 3, and 1/16 up/down.
    let long = |select: &str, sources: &[&str]| steps_gate(select, sources, sources.len(), 120);
    let header = "length 960\nmeter 2 4";
    let two = ["p0", "p1", "p0+1", "p1+1", "p0+2", "p1+2"];
    let three = ["p0", "p1", "p2", "p0+1", "p1+1", "p2+1"];
    let phrases = [
        phrase_with(&long("index\n  keys template+held\n  held 1 2", &two), header),
        phrase_with(&long("index\n  keys template+held\n  held 3 3", &three), header),
        phrase(&steps_gate("updown", &["p0"], 16, 100), 1920),
    ];
    for ph in &phrases {
        for keys in [vec![on(10, 60)], vec![on(10, 60), on(10, 64)], triad()] {
            let r = Render { phrase: ph, other: None, settings: defaults(), changes: vec![], block: 64 };
            let plain = r.run(&keys, 4000);
            assert_eq!(flushing_to_zero(|| r.run(&keys, 4000)), plain);
        }
    }
}

#[test]
fn a_phrase_replacing_the_playing_slot_carries_on_in_place() {
    // A phrase pushed or loaded into the slot that is playing takes over where the pass is, not by replaying every
    // event the pass has already passed at once.
    let a = phrase(&steps_gate("index", &["p0"], 4, 30), 480);
    let b = phrase(&steps("index", &["k90", "k91", "k92", "k93"]), 480);
    let mut p = player(&a, defaults());
    let mut c = Collect::default();
    // One-tick blocks; b replaces a between the blocks at tick 300.
    for tick in 0..600 {
        if tick == 300 {
            p.set_phrase(0, Some(&b));
        }
        c.base = tick * TICK;
        let mut block = p.begin(&Clock::default(), TICK as u32, &mut c);
        if tick == 0 {
            block.key_on(0, 0, 60, 100, -1);
        }
        block.end();
    }
    assert_eq!(on_keys(&c.events), [60, 60, 60, 93, 90]);
    assert_eq!(on_frames(&c.events), at_ticks(&[0, 120, 240, 360, 480]));
}

#[test]
fn a_real_time_slot_change_inside_a_block_plays_the_new_phrase() {
    // The schedule follows the phrase at once: the old phrase's schedule must not index the new one.
    let a = phrase(&steps_gate("index", &["p0"], 4, 30), 480);
    let b = phrase("track\n  note 0 k90 v100 g30\nend\n", 480);
    let s = Settings { change_timing: ChangeTiming::Realtime, ..defaults() };
    let mut p = player(&a, s);
    p.set_phrase(1, Some(&b));
    let mut c = Collect::default();
    let frames = (480 * TICK) as u32;
    let mut block = p.begin(&Clock::default(), frames, &mut c);
    block.key_on(0, 0, 60, 100, -1);
    block.advance((130 * TICK) as u32);
    block.set_settings(Settings { slot: 1, ..s });
    block.end();
    assert_eq!(on_keys(&c.events), [60, 60]); // b's only note, at tick 0, is behind the pass position
    p.begin(&Clock::default(), frames, &mut c).end();
    assert_eq!(on_keys(&c.events), [60, 60, 90]);
}

#[test]
fn a_played_key_pressed_again_ends_its_earlier_pass_through_note() {
    for id in [7, -1] {
        let mut p = Player::new();
        p.set_settings(Settings { on: false, ..defaults() });
        let mut c = Collect::default();
        let mut b = p.begin(&Clock::default(), 1000, &mut c);
        b.key_on(0, 0, 60, 100, id);
        b.key_on(100, 0, 60, 100, id);
        b.key_off(200, 0, 60, id);
        b.end();
        assert_eq!(c.events.iter().map(|e| is_on(&e.kind)).collect::<Vec<_>>(), [true, false, true, false]);
        assert!(p.idle());
    }
}

#[test]
fn a_slot_change_undone_before_the_bar_does_not_happen() {
    let a = phrase(&steps_gate("index", &["p0"], 4, 30), 480);
    let b = phrase(&steps_gate("index", &["k90"], 4, 30), 480);
    let s = defaults();
    // Measure timing: Slot goes to 2 at tick 130 and back to 1 at tick 200, before the bar line at 480.
    let changes = vec![(130, Settings { slot: 1, ..s }), (200, s)];
    let r = Render { phrase: &a, other: Some(&b), settings: s, changes, block: 50 };
    assert_eq!(on_keys(&r.run(&[on(0, 60)], 960)), [60; 8]);
}

#[test]
fn guitar_style_rule_voices_chords_in_guitar_register() {
    // Measured on the reference across all 12 roots and 9 chord types (5-string strum keys 60, 65, 67, 69, 71).
    let ph = phrase(
        "track\n  select style\n  style 0 0\n  rule low 2 1 0 3 0 127 1\n  rule mid 2 1 0 3 0 127 1\n  \
         rule high 2 1 0 3 0 127 1\n  note 0 k60 v100 g60\n  note 10 k65 v100 g60\n  note 20 k67 v100 g60\n  \
         note 30 k69 v100 g60\n  note 40 k71 v100 g60\n  note 50 k99 v100 g60\nend\n",
        480,
    );
    let play = |chord: &[u8]| {
        let keys: Vec<_> = chord.iter().map(|&k| on(0, k)).collect();
        played(&ph, defaults(), &keys, 100)
    };
    // Key 99 is outside 48..=95 and muted; the 5 guitar strings land on the measured barre-chord shapes.
    assert_eq!(play(&[60, 64, 67]), [48, 55, 60, 64, 67]); // C maj (A-shape)
    assert_eq!(play(&[62, 66, 69]), [50, 57, 62, 66, 69]); // D maj (A-shape)
    assert_eq!(play(&[63, 67, 70]), [51, 55, 63, 67, 70]); // Eb maj
    assert_eq!(play(&[64, 68, 71]), [40, 52, 59, 64, 68]); // E maj (E-shape)
    assert_eq!(play(&[65, 69, 72]), [41, 53, 60, 65, 69]); // F maj (E-shape)
    assert_eq!(play(&[67, 71, 74]), [43, 55, 59, 62, 67]); // G maj (G-shape)
    assert_eq!(play(&[69, 73, 76]), [45, 57, 61, 64, 69]); // A maj (G-shape)
                                                           // Chord types on C:
    assert_eq!(play(&[60, 64, 67, 71]), [48, 55, 59, 64, 67]); // C maj7
    assert_eq!(play(&[60, 64, 68]), [48, 56, 60, 64, 68]); // C aug
    assert_eq!(play(&[60, 63, 67]), [48, 55, 60, 63, 67]); // C m
    assert_eq!(play(&[60, 63, 67, 70]), [48, 55, 60, 63, 70]); // C m7
    assert_eq!(play(&[60, 63, 66]), [48, 54, 60, 63, 66]); // C dim
    assert_eq!(play(&[60, 64, 67, 70]), [48, 55, 58, 64, 67]); // C 7
    assert_eq!(play(&[60, 65, 67]), [48, 55, 60, 65, 67]); // C sus4
}

#[test]
fn style_notes_stop_or_retrigger_on_mid_note_chord_change() {
    // Measured (KD2): changing the chord mid-note stops retrigger=0 notes and re-pitches/retriggers retrigger>=1 notes
    // for their remaining gate, while leaving notes whose target pitch did not change uninterrupted.
    let make = |retrig: u8| {
        phrase(
            &format!(
                "track\n  select style\n  style 0 2\n  rule low 0 1 0 6 0 127 {retrig}\n  \
                 rule mid 0 1 0 6 0 127 {retrig}\n  rule high 0 1 0 6 0 127 {retrig}\n  \
                 note 0 k60 v100 g400\n  note 0 k64 v100 g400\nend\n"
            ),
            960,
        )
    };
    // Hold C major (60, 64, 67) at tick 0, change to C minor (60, 63, 67) at tick 200 while keeping 60 and 67 down.
    let change = [on(0, 60), on(0, 64), on(0, 67), off(200, 64), on(200, 63)];
    // retrigger=1: C (60) stays uninterrupted until tick 400; E (64) stops at tick 200 and retriggers as Eb (63) until
    // tick 400.
    let ev1 =
        Render { phrase: &make(1), other: None, settings: defaults(), changes: vec![], block: 64 }.run(&change, 500);
    let ons1: Vec<(i64, u8)> = ev1
        .iter()
        .filter_map(|e| match e.kind {
            OutputKind::NoteOn { key, .. } => Some((e.frame / TICK, key)),
            _ => None,
        })
        .collect();
    let offs1: Vec<(i64, u8)> = ev1
        .iter()
        .filter_map(|e| match e.kind {
            OutputKind::NoteOff { key, .. } => Some((e.frame / TICK, key)),
            _ => None,
        })
        .collect();
    assert_eq!(ons1, [(0, 60), (0, 64), (200, 63)]);
    assert_eq!(offs1, [(200, 64), (400, 60), (400, 63)]);

    // retrigger=0: both sounding style notes stop at tick 200 with no retrigger.
    let ev0 =
        Render { phrase: &make(0), other: None, settings: defaults(), changes: vec![], block: 64 }.run(&change, 500);
    let ons0: Vec<(i64, u8)> = ev0
        .iter()
        .filter_map(|e| match e.kind {
            OutputKind::NoteOn { key, .. } => Some((e.frame / TICK, key)),
            _ => None,
        })
        .collect();
    let offs0: Vec<(i64, u8)> = ev0
        .iter()
        .filter_map(|e| match e.kind {
            OutputKind::NoteOff { key, .. } => Some((e.frame / TICK, key)),
            _ => None,
        })
        .collect();
    assert_eq!(ons0, [(0, 60), (0, 64)]);
    assert_eq!(offs0, [(200, 60), (200, 64)]);
}

#[test]
fn root_transposed_style_notes_follow_tables_3_4_7_8_10_and_dom7_sources() {
    let run_table = |table: u8, src_type: u8, src_key: u8, chord: &[u8]| {
        let ph = phrase(
            &format!(
                "track\n  select style\n  style 0 {src_type}\n  rule low 0 {table} 0 6 0 127 1\n  \
                 rule mid 0 {table} 0 6 0 127 1\n  rule high 0 {table} 0 6 0 127 1\n  note 0 k{src_key} v100 g60\nend\n"
            ),
            480,
        );
        let keys: Vec<_> = chord.iter().map(|&k| on(0, k)).collect();
        played(&ph, defaults(), &keys, 100)[0]
    };
    // Table 7 (src m7(9)=13), degree 10 (Bb=70): +1 on C major -> 71, 0 on C m7 -> 70.
    assert_eq!(run_table(7, 13, 70, &[60, 64, 67]), 71);
    assert_eq!(run_table(7, 13, 70, &[60, 63, 67, 70]), 70);
    // Table 8 (src minor=8), degree 3 (Eb=63): +1 on C major -> 64, 0 on C minor -> 63.
    assert_eq!(run_table(8, 8, 63, &[60, 64, 67]), 64);
    assert_eq!(run_table(8, 8, 63, &[60, 63, 67]), 63);
    // Table 10 (src maj7=2), degree 4 (E=64): -2 on C minor -> 62.
    assert_eq!(run_table(10, 2, 64, &[60, 63, 67]), 62);
    // Table 1 (src dom7=19), degree 10 (Bb=70): +2 on C major -> 72, +1 on C maj7 -> 71, 0 on C 7 -> 70.
    assert_eq!(run_table(1, 19, 70, &[60, 64, 67]), 72);
    assert_eq!(run_table(1, 19, 70, &[60, 64, 67, 71]), 71);
    assert_eq!(run_table(1, 19, 70, &[60, 64, 67, 70]), 70);
    // Table 3 (src maj7=2), degree 4 (E=64): -1 on C minor -> 63, 0 on C major -> 64.
    assert_eq!(run_table(3, 2, 64, &[60, 63, 67]), 63);
    assert_eq!(run_table(3, 2, 64, &[60, 64, 67]), 64);
}

#[test]
fn custom_model_overrides_style_tables_and_guitar_voicing() {
    use arp_core::model::{ArpModel, GuitarOverride, GuitarSlot};
    use arp_core::FixedVec;

    // 1. Style table override: table 3, src maj7 (2), chord minor (8), degree 4 (E=64) -> built-in is -1 (63),
    // custom model sets +5 (69).
    let style_ph = phrase(
        "track\n  select style\n  style 0 2\n  rule low 0 3 0 6 0 127 1\n  \
         rule mid 0 3 0 6 0 127 1\n  rule high 0 3 0 6 0 127 1\n  note 0 k64 v100 g60\nend\n",
        480,
    );
    let mut custom = ArpModel::built_in();
    let key = ArpModel::pack_style_key(0, 3, 2, 8, 4).unwrap();
    custom.cells = FixedVec::from_slice(&[(key, 5)]);

    // 2. Guitar voicing override: custom baritone bass (C2 = 36), tighter key range 48..=72, custom shape & override.
    custom.guitar.key_low = 48;
    custom.guitar.key_high = 72;
    custom.guitar.bass_midi = [36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47];
    custom.guitar.root_shape = [0; 12];
    custom.guitar.shapes = FixedVec::from_slice(&[[
        GuitarSlot::fixed(0),
        GuitarSlot::fifth(0),
        GuitarSlot::fixed(12),
        GuitarSlot::third(12),
        GuitarSlot::fifth(12),
        GuitarSlot::third(0),
    ]]);
    custom.guitar.overrides = FixedVec::from_slice(&[GuitarOverride::new(0, 0, [2, 9, 14, 18, 21, 6]).unwrap()]);

    let run_with_model = |ph: &Phrase, model: Option<Box<ArpModel>>, chord: &[u8]| -> Vec<u8> {
        let mut p = player(ph, defaults());
        p.set_model(model);
        let mut c = Collect::default();
        let mut b = p.begin(&Clock::default(), 5000, &mut c);
        for (i, &k) in chord.iter().enumerate() {
            b.key_on(0, 0, k, 100, i as i32);
        }
        b.end();
        on_keys(&c.events)
    };

    // Built-in vs custom style table:
    assert_eq!(run_with_model(&style_ph, None, &[60, 63, 67]), vec![63]);
    assert_eq!(run_with_model(&style_ph, Some(Box::new(custom.clone())), &[60, 63, 67]), vec![69]);

    // Guitar phrase: k48 (pc=0, slot 0) and k80 (outside custom key_high=72, inside built-in 48..=95).
    let guitar_ph = phrase(
        "track\n  select style\n  style 0 0\n  rule low 2 0 0 6 0 127 1\n  \
         rule mid 2 0 0 6 0 127 1\n  rule high 2 0 0 6 0 127 1\n  note 0 k48 v100 g60\n  note 0 k80 v100 g60\nend\n",
        480,
    );
    // Built-in on C major: k48 -> 48, k80 (pc=8 -> slot 2 + 1 = 60+1=61) -> both sound.
    assert_eq!(run_with_model(&guitar_ph, None, &[60, 64, 67]), vec![48, 61]);
    // Custom on C major: k48 -> bass(36) + override[0](2) = 38; k80 > key_high(72) -> muted!
    assert_eq!(run_with_model(&guitar_ph, Some(Box::new(custom)), &[60, 64, 67]), vec![38]);
}

#[test]
fn out_of_range_slot_and_extreme_clock_values_do_not_panic_or_poison() {
    let ph = phrase(&steps_gate("index", &["p0"], 4, 60), 480);
    let mut p = Player::new();
    // Out-of-range slot returns the phrase unchanged without panicking.
    assert!(p.set_phrase(arp_core::player::SLOTS, Some(&ph)).is_some());
    assert!(p.set_phrase(99, Some(&ph)).is_some());

    // Invalid and extreme finite sample rates fall back cleanly to 48 kHz without NaN/Inf poisoning.
    let run_rate = |sample_rate: f64| {
        let mut p = player(&ph, Settings { sync_quantize: 120, ..defaults() });
        let mut c = Strict::default();
        let clock = Clock { sample_rate, beats: Some(0.0), ..Clock::default() };
        for block in 0..40 {
            c.block = block;
            let mut b = p.begin(&clock, 256, &mut c);
            if block == 0 {
                b.key_on(0, 0, 60, 100, -1);
            } else if block == 30 {
                b.key_off(0, 0, 60, -1);
            }
            b.end();
        }
        c.assert_paired();
        c.events
    };
    let expected = run_rate(48000.0);
    assert!(!expected.is_empty());
    for bad_rate in [0.0, -48000.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e-308, 1e308] {
        assert_eq!(run_rate(bad_rate), expected, "sample_rate={bad_rate}");
    }

    // Huge finite host beats with Sync Quantize does not stall start_at at infinity.
    let mut p = player(&ph, Settings { sync_quantize: 120, ..defaults() });
    let mut c = Strict::default();
    let clock = Clock { sample_rate: 48000.0, beats: Some(1e308), ..Clock::default() };
    for block in 0..40 {
        c.block = block;
        let mut b = p.begin(&clock, 256, &mut c);
        if block == 0 {
            b.key_on(0, 0, 60, 100, -1);
        } else if block == 30 {
            b.key_off(0, 0, 60, -1);
        }
        b.end();
    }
    assert!(c.ons(0..40) > 0);
    c.assert_paired();
}
