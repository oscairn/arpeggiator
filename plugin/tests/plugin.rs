// SPDX-License-Identifier: MIT
//! The plugin as a host meets it: descriptor and ports, parameters, notes in and out at any block size, state round
//! trip with phrases, phrase assets (found, or missing with the embedded copy playing), phrases pushed on the note
//! input, and main-thread calls running while another thread processes.

mod common;

use common::*;
use oscairn_clap_sys::clap_sys;

use clap_sys::ext::audio_ports::{clap_plugin_audio_ports, CLAP_EXT_AUDIO_PORTS};
use clap_sys::ext::note_ports::{clap_plugin_note_ports, CLAP_EXT_NOTE_PORTS};
use clap_sys::ext::preset_load::{clap_plugin_preset_load, CLAP_EXT_PRESET_LOAD};
use std::ffi::{CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

const DOWN: &str =
    "oscairn-phrase 1\nlength 480\ntrack\n  select down\n  note 0 p0 v100 g60\n  note 120 p0 v100 g60\n  \
    note 240 p0 v100 g60\n  note 360 p0 v100 g60\nend\n";

fn new() -> Instance {
    Instance::new(Offers::default())
}
fn up() -> Instance {
    playing(UP, Offers::default())
}
/// On for good: the transport plays through the whole run.
const PLAYING: Song = Song { playing_until: i64::MAX, jump_at: None };

/// A file that is gone when the test ends.
struct TempFile(std::path::PathBuf);

impl TempFile {
    fn new(name: &str, text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("oscairn-arpeggiator-{}-{name}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        Self(path)
    }
}
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn descriptor() {
    let factory = factory();
    unsafe {
        assert_eq!(factory.get_plugin_count.unwrap()(factory), 1);
        let text = |text| CStr::from_ptr(text).to_str().unwrap();
        let d = &*factory.get_plugin_descriptor.unwrap()(factory, 0);
        assert_eq!(text(d.id), "org.oscairn.arpeggiator");
        assert_eq!((text(d.name), text(d.vendor)), ("Oscairn Arpeggiator", "Oscairn"));
        assert_eq!(text(d.version), env!("CARGO_PKG_VERSION"));
        assert_eq!((text(*d.features), *d.features.add(1)), ("note-effect", ptr::null()));
        assert!(factory.get_plugin_descriptor.unwrap()(factory, 1).is_null());
        assert!(factory.create_plugin.unwrap()(factory, ptr::null(), c"org.oscairn.other".as_ptr()).is_null());
    }
}

#[test]
fn ports_and_parameters() {
    let p = new();
    let audio: &clap_plugin_audio_ports = p.extension(CLAP_EXT_AUDIO_PORTS).unwrap();
    let notes: &clap_plugin_note_ports = p.extension(CLAP_EXT_NOTE_PORTS).unwrap();
    for input in [true, false] {
        assert_eq!(unsafe { audio.count.unwrap()(p.plugin, input) }, 0);
        assert_eq!(unsafe { notes.count.unwrap()(p.plugin, input) }, 1);
    }
    assert!(p.extension::<u8>(c"clap.gui").is_none());
    let infos = p.infos();
    assert_eq!(infos.iter().map(|i| i.id).collect::<Vec<_>>(), (1..=49).collect::<Vec<_>>());
    for i in &infos {
        assert!(i.min_value <= i.default_value && i.default_value <= i.max_value);
        assert_eq!(p.value(i.id), i.default_value);
    }
    let unknown = |id| unsafe { p.params.get_value.unwrap()(p.plugin, id, &mut 0.0) };
    assert!(!unknown(0) && !unknown(50));
}

#[test]
fn value_texts() {
    let p = new();
    let texts = [
        (8, 6.0, "200%"),
        (10, 30.0, "30%"),
        (11, -7.0, "-7"),
        (16, 0.0, "C-2"),
        (17, 61.0, "C#3"),
        (21, 0.0, "Off"),
        (21, 90.0, "90"),
        (28, 2.0, "3"),
        (30, -100.0, "-100%"),
        (44, 5.0, "5%"),
        (48, 1.0, "Harmony"),
    ];
    for (id, value, text) in texts {
        assert_eq!(p.value_text(id, value), text);
    }
    // Outside a parameter's range the nearest value's text; the default's for no number.
    for i in p.infos() {
        let (low, high) = (p.value_text(i.id, i.min_value), p.value_text(i.id, i.max_value));
        for (value, text) in [(i.min_value - 1.0, &low), (-1e9, &low), (i.max_value + 1.0, &high), (1e9, &high)] {
            assert_eq!(p.value_text(i.id, value), *text);
        }
        assert_eq!(p.value_text(i.id, f64::NAN), p.value_text(i.id, i.default_value));
    }
    // The number a text starts with.
    let values = [("12", 12.0), ("  -3.5 ticks", -3.5), ("1e2%", 100.0), (".5", 0.5), ("+7x", 7.0)];
    for (text, value) in values {
        assert_eq!(p.text_value(11, text), Some(value), "{text:?}");
    }
    assert_eq!(p.text_value(28, "3"), Some(2.0)); // slots count from 1
    assert_eq!((p.text_value(11, "Off"), p.text_value(11, "")), (None, None));
    for non_finite in ["NaN", "nan", "inf", "-inf", "Infinity", "info", "nanoseconds"] {
        assert_eq!(p.text_value(11, non_finite), None, "{non_finite:?}");
    }
    assert_eq!(p.text_value(50, "1"), None);
    // A buffer too short cuts the text.
    let mut short = [b'x' as _; 4];
    assert!(unsafe { p.params.value_to_text.unwrap()(p.plugin, 48, 1.0, short.as_mut_ptr(), 4) });
    assert_eq!(text(&short), "Har");
}

#[test]
fn notes_in_and_out_independent_of_block_size() {
    let run =
        |block| up().run(&[(100, on(60, 1)), (100, on(64, 2)), (48000, off(60, 1)), (48000, off(64, 2))], 72000, block);
    let (a, b) = (run(37), run(512));
    assert_eq!(a.events, b.events);
    assert_eq!(a.count(CLAP_EVENT_NOTE_END), 2);
    assert_eq!(a.ons(), [60, 64, 60, 64, 60, 64, 60, 64]);
}

#[test]
fn keys_pass_straight_through_without_a_phrase_or_with_the_switch_off() {
    assert_eq!(new().run(&[(10, on(61, 7)), (500, off(61, 7))], 1000, 128).ons(), [61]);
    assert_eq!(up().run(&[(0, param(1, 0.0)), (10, on(62, 7))], 48000, 256).ons(), [62]);
}

#[test]
fn a_passed_through_key_keeps_its_expressions_under_its_output_identity() {
    let out = new().run(&[(10, on(61, 7)), (20, expression(6, 7, 61, 0.5))], 256, 256);
    let [(10, Sent::Note { type_: CLAP_EVENT_NOTE_ON, id: note_id, .. }), (20, Sent::Expression { id, value, .. })] =
        out.events[..]
    else {
        panic!("{:?}", out.events)
    };
    assert_eq!((id, value), (note_id, 0.5));
}

#[test]
fn state_round_trip_keeps_parameters_and_phrases_and_bad_states_are_refused() {
    let a = new();
    assert!(a.load(HEADER.to_owned() + &slot(3, UP)));
    a.run(&[(0, param(8, 6.0)), (0, param(28, 3.0))], 64, 64);
    let saved = a.save();
    let b = new();
    assert!(b.load(&saved));
    assert_eq!(b.value(8), 6.0);
    assert_eq!(b.save(), saved);
    assert!(saved.contains("slot 3"));
    assert!(!b.load("nonsense"));
    assert!(!b.load(state("oscairn-phrase 1\ntrack\n  note 0 q1 v1 g1\nend\n")));
    for line in ["slot 0 99999\nshort", "slot 8 0\n\n", "slot 0 -1\n", "unknown 1 2\n", "param 1 1"] {
        assert!(!b.load(HEADER.to_owned() + line), "{line:?}");
    }
    // Unknown parameters and what follows a line's numbers do not count.
    assert!(b.load(HEADER.to_owned() + "param 8 2 more\nparam 99 1\n\n"));
    assert_eq!(b.value(8), 2.0);
}

#[test]
fn a_phrase_asset_is_optional_and_replaces_the_embedded_copy_when_found() {
    let hash = "c".repeat(64);
    let line = format!("asset 0 user {hash} 0123/My Up.ophr\n");
    let two_keys = |p: &Instance| {
        p.main_thread();
        p.run(&[(0, on(60, 1)), (0, on(64, 2))], 24000, 256).ons()
    };
    let missing = Instance::new(Offers { assets: Some(None), ..Offers::default() });
    assert!(missing.load(HEADER.to_owned() + &line + &slot(0, UP)));
    assert_eq!(two_keys(&missing), [60, 64, 60, 64]); // the embedded "up"
    let [asset] = missing.assets()[..] else { panic!("{} assets", missing.assets().len()) };
    let fields = (text(&asset.library), text(&asset.path), text(&asset.sha256));
    assert_eq!(fields, ("user".into(), "0123/My Up.ophr".into(), hash));
    assert!(missing.save().contains(&line));
    let log = missing.host.log.lock().unwrap().join("\n");
    assert!(log.contains("slot 1: phrase 0123/My Up.ophr unavailable (0123/My Up.ophr not found)"), "{log}");

    // Found: the asset file plays, and a hash the state did not give is filled in.
    let file = TempFile::new("asset.ophr", DOWN);
    let found = Instance::new(Offers { assets: Some(Some(file.0.clone())), ..Offers::default() });
    let shared = "asset 0 user - x/Down.ophr\nasset 1 user - x/Down.ophr\n";
    assert!(found.load(HEADER.to_owned() + shared + &slot(0, UP)));
    assert_eq!(two_keys(&found), [64, 60, 64, 60]);
    assert!(found.save().contains(&format!("asset 0 user {} x/Down.ophr\n", "a".repeat(64))));
    assert_eq!(found.assets().len(), 1); // two slots, one asset

    // A state without the line leaves no asset.
    assert!(found.load(state(UP)));
    assert_eq!(found.assets().len(), 0);
    assert!(!found.load(HEADER.to_owned() + "asset 0 user short x.ophr\n"));
}

#[test]
fn a_phrase_file_loads_into_the_selected_slot() {
    let file = TempFile::new("preset.ophr", DOWN);
    let p = up();
    let table: &clap_plugin_preset_load = p.extension(CLAP_EXT_PRESET_LOAD).unwrap();
    let load = |path: &str| {
        let path = CString::new(path).unwrap();
        unsafe { table.from_location.unwrap()(p.plugin, 0, path.as_ptr(), ptr::null()) }
    };
    p.run(&[(0, param(28, 1.0))], 64, 64);
    assert!(load(file.0.to_str().unwrap()));
    assert!(!load("/no/such/phrase.ophr"));
    assert!(p.save().contains(&slot(1, DOWN)));
    assert_eq!(p.run(&[(0, on(60, 1)), (0, on(64, 2))], 12000, 256).ons(), [64, 60]);
}

#[test]
fn chord_source_harmony_plays_the_parts_chord() {
    let offers = Offers { harmony: true, ..Offers::default() };
    let chord = (0, harmony(&[48, 52, 55]));
    let p = playing(UP, offers.clone());
    let out = p.run(&[(0, param(48, 1.0)), chord.clone(), (0, on(84, 1))], 24000, 256);
    assert_eq!(out.ons(), [48, 52, 55, 48]);
    assert!(p.save().contains("param 48 1\n"));
    assert_eq!(playing(UP, offers).run(&[chord, (0, on(84, 1))], 24000, 256).ons(), [84; 4]);
    // off: the own keys
}

/// Every note ended without a choke, and none starts from the block after `stop` on.
fn assert_stopped(out: &Output, stop: i64) {
    assert!(out.count(CLAP_EVENT_NOTE_ON) > 0);
    assert_eq!(out.count(CLAP_EVENT_NOTE_ON), out.count(CLAP_EVENT_NOTE_OFF));
    assert!(out.on_frames().iter().all(|&frame| frame < stop + 256));
}

#[test]
fn the_transport_stopping_releases_the_arpeggio() {
    let mut out = Output::default();
    let song = Song { playing_until: 6000, ..Song::default() };
    up().run_song(&mut out, &[(0, on(60, 1))], 0, 12000, 256, song);
    assert_stopped(&out, 6000);
    assert_eq!(out.count(CLAP_EVENT_NOTE_CHOKE), 0);
}

#[test]
fn cc_123_is_stop_and_cc_120_a_panic() {
    // The second case's transport stops in the same block as the controller comes.
    for (status, controller, playing_until) in [(0xB5, 123, 0), (0xB0, 123, 6100), (0xB0, 120, 0)] {
        let mut out = Output::default();
        let song = Song { playing_until, ..Song::default() };
        up().run_song(&mut out, &[(0, on(60, 1)), (6000, midi(status, controller, 0))], 0, 12000, 256, song);
        assert_stopped(&out, 6000);
        // Only the panic chokes and goes on downstream.
        let panics = usize::from(controller == 120);
        assert_eq!((out.count(CLAP_EVENT_NOTE_CHOKE), out.midis()), (panics, panics));
    }
}

#[test]
fn record_mode_turns_a_bar_of_played_notes_into_the_selected_slots_phrase() {
    let p = new();
    // Arm, then play C and E together and G an eighth later (24000 frames per quarter at 120 BPM, 48 kHz).
    let events = [
        (0, param(45, 1.0)),
        (1000, on(60, 1)),
        (1000, on(64, 2)),
        (13000, on(67, 3)),
        (20000, off(67, 3)),
        (30000, off(60, 1)),
        (30000, off(64, 2)),
    ];
    let out = p.run(&events, 100_000, 256);
    assert_eq!(out.ons(), [60, 64, 67]); // played through while recording
    assert_eq!(p.value(45), 0.0); // switched itself off after the bar, and told the host
    assert_eq!(out.events.last().map(|e| e.1), Some(Sent::Param { id: 45, value: 0.0 }));
    p.main_thread();
    let saved = p.save();
    assert!(saved.contains("note 0 p0 v") && saved.contains("note 240 r67"), "{saved}");
    // The recorded phrase, on a D chord.
    let mut out = Output::default();
    p.run_song(&mut out, &[(0, on(62, 9)), (0, on(66, 10))], 100_000, 20000, 256, Song::default());
    assert_eq!(out.ons(), [62, 66, 69]);
}

#[test]
fn a_recording_in_progress_keeps_the_plugin_processing() {
    // A host may stop calling process after SLEEP.
    let p = new();
    p.run(&[(0, param(45, 1.0)), (100, on(60, 1)), (200, off(60, 1))], 2000, 256);
    assert_eq!(p.status.get(), CLAP_PROCESS_CONTINUE);
    p.run(&[(0, param(45, 0.0))], 512, 256); // the block after the event takes it up
    assert_eq!(p.status.get(), CLAP_PROCESS_SLEEP);
}

#[test]
fn a_relocation_while_playing_starts_the_phrase_again() {
    let mut out = Output::default();
    let song = Song { jump_at: Some(8960), ..PLAYING };
    up().run_song(&mut out, &[(0, on(60, 1)), (0, on(64, 2)), (0, on(67, 3))], 0, 16000, 256, song);
    assert_eq!(out.ons(), [60, 64, 60, 64]);
    assert_eq!(out.on_frames()[2..], [8960, 14960]);
}

#[test]
fn sync_quantize_lines_up_on_the_hosts_free_beat_while_stopped() {
    // The second instance starts processing later: its own clock differs.
    for start in [0, 7000] {
        let mut p = playing(UP, Offers { beat: true, ..Offers::default() });
        p.free_beat = Some(0.3);
        let mut out = Output::default();
        let events = [(start, param(27, 7.0)), (30000, on(60, 1))];
        p.run_song(&mut out, &events, start, 60000 - start, 256, Song::default());
        // Beat 1.55 at frame 30000; the next whole beat, 2, is at frame (2 - 0.3) * 24000.
        assert_eq!(out.on_frames()[0], 40800);
    }
}

#[test]
fn a_phrase_pushed_on_the_note_input_is_installed_by_the_main_thread() {
    let p = new();
    p.run(&[(0, push(0, UP))], 256, 256);
    assert_eq!(p.host.callbacks.load(Ordering::Relaxed), 1);
    p.main_thread();
    assert!(p.save().contains(&slot(0, UP)));
    assert_eq!(p.run(&[(0, on(60, 1)), (0, on(67, 2))], 24000, 256).ons(), [60, 67, 60, 67]);
    // Not pushes: another id, a slot too high, no text.
    for bytes in [&b"\xF0\x7DOPHX\0text\xF7"[..], b"\xF0\x7DOPHR\x08text\xF7", b"\xF0\x7DOPHR\0\xF7", b"\xF0"] {
        p.run(&[(0, sysex(bytes.to_vec()))], 256, 256);
    }
    p.main_thread();
    assert!(p.save().ends_with(&slot(0, UP)));
}

#[test]
fn main_thread_calls_race_with_processing() {
    let p = up();
    let done = AtomicBool::new(false);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            let mut events = vec![];
            for i in 0..54 {
                let (frame, key) = (i64::from(i) * 9000, 60 + i as i16 % 12);
                events.extend([(frame, on(key, i)), (frame + 4000, off(key, i))]);
            }
            events.insert(20, (81000, push(2, DOWN)));
            p.run(&events, 480_000, 128);
            done.store(true, Ordering::Release);
        });
        let mut loads = 0;
        while !done.load(Ordering::Acquire) || loads < 2 {
            p.value(12);
            p.save();
            p.main_thread();
            assert!(p.load(HEADER.to_owned() + &slot(loads % 8, UP)));
            loads += 1;
        }
    });
    p.main_thread();
}

#[test]
fn the_sustain_pedal_is_followed_with_the_arpeggio_off_too() {
    // Pedal down with the arpeggio on, Switch off, pedal up (passed through), then a key pressed and released.
    let events =
        [(0, midi(0xB0, 64, 127)), (100, param(1, 0.0)), (200, midi(0xB0, 64, 0)), (300, on(62, 5)), (400, off(62, 5))];
    assert_eq!(up().run(&events, 1000, 256).count(CLAP_EVENT_NOTE_OFF), 1);
}

#[test]
fn performance_arp_switch_stops_the_arpeggio_as_switch_does() {
    let run = |id| up().run(&[(0, param(id, 0.0)), (100, on(60, 1)), (9000, off(60, 1))], 24000, 256);
    let (switch, performance) = (run(1), run(49));
    assert_eq!(switch.ons(), [60]); // passed through once, not arpeggiated
    assert_eq!(switch.events, performance.events);
    // On by default: the phrase plays.
    assert!(up().run(&[(100, on(60, 1)), (9000, off(60, 1))], 24000, 256).ons().len() > 1);
}

#[test]
fn a_parameter_event_takes_effect_at_its_frame() {
    // Switch off at frame 6100: the step at frame 6000 (tick 120) still plays.
    assert_eq!(up().run(&[(0, on(60, 1)), (6100, param(1, 0.0))], 24000, 24000).ons(), [60, 60]);
}

fn triad(press: i64, release: i64) -> Vec<(i64, Event)> {
    let keys = [(60, 1), (64, 2), (67, 3)];
    let pressed = keys.map(|(key, id)| (press, on(key, id)));
    pressed.into_iter().chain(keys.map(|(key, id)| (release, off(key, id)))).collect()
}

/// A chord on the arpeggio's own clock (or, playing, on the host's beats): what the plugin sends, and the state it
/// saves afterwards.
fn chord_after(p: &Instance, song: Song) -> (Vec<(i64, Sent)>, String) {
    let mut out = Output::default();
    p.run_song(&mut out, &triad(201_000, 260_000), 200_000, 100_000, 256, song);
    p.main_thread();
    (out.events, p.save())
}

/// A whole state, as a host keeps it.
fn whole_state(part: &str) -> String {
    let p = new();
    assert!(p.load(part));
    p.save()
}
/// The phrase walks at random; Sync Quantize 480.
fn random_state() -> String {
    whole_state(&(state(&UP.replace("select up", "select random")) + "param 27 7\n"))
}

#[test]
fn reset_and_a_state_load_play_as_a_fresh_instance() {
    let random = random_state();
    // The up phrase in slot 3, selected.
    let other = whole_state(&(HEADER.to_owned() + &slot(2, UP) + "param 28 2\n"));
    #[derive(PartialEq, Debug, Clone, Copy)]
    enum Case {
        SameState,
        OtherState,
        NoLoad,
        OtherWhileDeactivated,
        SameWhilePlaying,
    }
    use Case::*;
    for case in [SameState, OtherState, NoLoad, OtherWhileDeactivated, SameWhilePlaying] {
        let offers = Offers { beat: true, ..Offers::default() };
        // A used instance: the transport and the free-running beat play, the random walk and the arp clock run, and
        // Record is armed with a note captured.
        let mut used = Instance::new(offers.clone());
        assert!(used.load(&random));
        used.main_thread();
        used.free_beat = Some(0.3);
        let mut events = triad(1000, 50000);
        events.extend([(72000, param(45, 1.0)), (80000, on(62, 4)), (90000, off(62, 4))]);
        used.run_song(&mut Output::default(), &events, 0, 96000, 256, PLAYING);
        used.free_beat = None;

        let next = match case {
            SameState | SameWhilePlaying => random.clone(),
            NoLoad => used.save(),
            OtherState | OtherWhileDeactivated => other.clone(),
        };
        used.reset();
        if case == OtherWhileDeactivated {
            used.stop();
        }
        if case != NoLoad {
            assert!(used.load(&next));
        }
        if case == OtherWhileDeactivated {
            used.start(48000.0);
        }
        used.main_thread();
        let fresh = Instance::new(offers);
        assert!(fresh.load(&next));
        fresh.main_thread();
        // Playing, the beats jump on from the history's.
        let song = if case == SameWhilePlaying { PLAYING } else { Song::default() };
        let expected = chord_after(&fresh, song);
        let ons = expected.0.iter().filter(|e| matches!(e.1, Sent::Note { type_: CLAP_EVENT_NOTE_ON, .. })).count();
        assert!(ons > if case == NoLoad { 2 } else { 4 }); // with Record armed the keys pass through
        assert_eq!(chord_after(&used, song), expected, "{case:?}");
    }
}

#[test]
fn a_load_drops_what_was_handed_over_before_it() {
    let used = up();
    let mut out = Output::default();
    used.run_song(&mut out, &[], 0, 256, 256, Song::default());
    assert!(used.load(state(DOWN))); // replaces "up", which waits for the main thread to free it
    let events = [(256, push(0, DOWN)), (256, param(45, 1.0)), (1000, on(62, 1)), (2000, off(62, 1))];
    used.run_song(&mut out, &events, 256, 100_000, 256, Song::default());
    assert_eq!(used.value(45), 0.0); // the recording finished
    used.reset();
    let random = random_state();
    // No main-thread call before it plays: the host need not make one.
    let fresh = new();
    assert!(used.load(&random) && fresh.load(&random));
    assert_eq!(chord_after(&used, Song::default()), chord_after(&fresh, Song::default()));
}

#[test]
fn nothing_is_sent_about_the_notes_from_before_a_reset() {
    let sounding = || {
        let p = up();
        assert!(!p.run(&[(0, on(60, 1))], 1000, 256).events.is_empty());
        p
    };
    // A note then plays at once.
    let p = sounding();
    p.reset();
    assert!(p.load(state(UP)));
    p.main_thread();
    let out = p.run(&[(0, on(64, 2))], 256, 256);
    assert_eq!((out.events.len(), out.ons()), (1, vec![64]));
    // Past where the note would have ended on its own.
    let p = sounding();
    p.reset();
    assert_eq!(p.run(&[], 5000, 256).events, []);
    let p = sounding();
    p.stop();
    p.start(48000.0);
    assert_eq!(p.run(&[], 5000, 256).events, []);
}

#[test]
fn event_times_stay_inside_the_block_and_in_order() {
    let fast = "oscairn-phrase 1\nlength 40\ntrack\n  select up\n  note 0 p0 v100 g8\n  note 10 p0 v100 g8\n  \
        note 20 p0 v100 g8\n  note 30 p0 v100 g8\nend\n";
    let p = playing(fast, Offers::default());
    let mut out = Output::default();
    let events = [
        (0, on(60, 1)),
        (10, on(64, 2)),
        (1030, midi(0xB0, 123, 0)),
        (1500, on(67, 3)),
        (2300, midi(0xB0, 120, 0)),
        (2301, midi(0xB0, 7, 100)),
        (2500, on(60, 4)),
        (4100, off(60, 4)),
        (4101, off(67, 3)),
    ];
    let until = |playing_until| Song { playing_until, ..Song::default() };
    p.run_song(&mut out, &events, 0, 3000, 256, until(2900)); // the transport stops at 2900
    out.limit = 1; // plays again, and the host takes one event per block
    p.run_song(&mut out, &[], 3000, 600, 256, until(3600));
    out.limit = usize::MAX;
    let before = out.events.len();
    p.process(&mut out, 0, None, &mut []);
    assert_eq!(out.events.len(), before); // a block of no frames sends nothing
    p.run_song(&mut out, &[], 3600, 1500, 256, until(5100));
    assert_eq!(out.bad, 0);
    assert!(out.events.len() > 20);

    // A host event at the block's end (out of spec) and a host that refuses events.
    let p = new();
    let mut out = Output::default();
    out.limit = 1;
    let events = [(0, param(1, 0.0)), (0, on(60, 1)), (5, on(62, 2))];
    p.run_song(&mut out, &events, 0, 255, 256, Song::default());
    out.limit = 0;
    p.process(&mut out, 256, None, &mut [on(65, 4).at(256)]);
    assert_eq!(out.bad, 0);
}

#[test]
fn model_item_choice_overrides_style_and_guitar_and_round_trips_state() {
    let dir = std::env::temp_dir().join(format!("arp-model-test-{}", std::process::id()));
    let item_dir = dir.join("Custom Arranger.oarp-model");
    std::fs::create_dir_all(&item_dir).unwrap();
    let model_path = item_dir.join("model.json");
    let sha = "a".repeat(64);
    let custom_json = r#"{
      "format": "org.oscairn.arpeggiator.model",
      "version": 1,
      "info": { "id": "com.example.custom", "name": "Custom Arranger" },
      "style_cells": [[0, 3, 2, 8, 4, 7]],
      "guitar": {
        "key_range": [48, 72],
        "bass_midi": [36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47],
        "root_shape": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        "shapes": [[[0, 0, 0], [2, 0, 0], [0, 12, 0], [1, 12, 0], [2, 12, 0], [1, 0, 0]]],
        "overrides": [[0, 0, [5, 7, 12, 16, 19, 4]]]
      }
    }"#;
    std::fs::write(&model_path, custom_json).unwrap();

    // Phrase with two tracks: track 0 root-transposed (table 3, src maj7, k64), track 1 guitar (T 2, k48).
    let style_and_guitar = "oscairn-phrase 1\nlength 480\ntrack\n  select style\n  style 0 2\n  \
        rule low 0 3 0 6 0 127 1\n  rule mid 0 3 0 6 0 127 1\n  rule high 0 3 0 6 0 127 1\n  \
        note 0 k64 v100 g60\nend\ntrack\n  select style\n  style 0 0\n  \
        rule low 2 0 0 6 0 127 1\n  rule mid 2 0 0 6 0 127 1\n  rule high 2 0 0 6 0 127 1\n  \
        note 240 k48 v100 g60\nend\n";

    let play_chords = |p: &Instance| -> (Vec<i16>, Vec<i16>) {
        // C minor (60, 63, 67): tests style_cells (track 0 at tick 0 -> 64 + change).
        let minor = p.run(&[(0, on(60, 1)), (0, on(63, 2)), (0, on(67, 3))], 6000, 256).ons();
        p.reset();
        // C major (60, 64, 67): tests guitar (track 1 at tick 240 -> 12000 frames).
        let major = p.run(&[(0, on(60, 1)), (0, on(64, 2)), (0, on(67, 3))], 18000, 256).ons();
        p.reset();
        (minor, major)
    };

    let offers =
        Offers { items: vec![("com.example.custom".into(), sha.clone(), model_path.clone())], ..Offers::default() };
    let p = playing(style_and_guitar, offers.clone());
    assert_eq!(p.get_item("model"), Some((String::new(), String::new())));
    assert_eq!(p.get_item("other"), None);

    // Built-in: C minor k64 -> 63 (-1); C major k64 -> 64, k48 -> 48.
    let (builtin_min, builtin_maj) = play_chords(&p);
    assert_eq!(builtin_min[0], 63);
    assert_eq!(builtin_maj, vec![64, 48]);

    // Select custom model via oscairn.item-choice/draft-1.
    let item = make_item("org.oscairn.arpeggiator.model", 1, "com.example.custom", &sha, &model_path);
    p.set_item("model", "org.oscairn.arpeggiator.model", Some(&item)).unwrap();
    assert_eq!(p.get_item("model"), Some(("com.example.custom".into(), sha.clone())));

    // Custom: C minor k64 -> 64 + 7 = 71; C major k48 -> bass(36) + override[0](5) = 41.
    let (custom_min, custom_maj) = play_chords(&p);
    assert_eq!(custom_min[0], 71);
    assert_eq!(custom_maj[1], 41);

    // State round-trip preserves the model choice and loads it via oscairn.assets/draft-5.
    let saved = p.save();
    assert!(saved.contains(&format!("model com.example.custom {sha}\n")));

    let restored = Instance::new(offers);
    assert!(restored.load(&saved));
    restored.main_thread();
    assert_eq!(restored.get_item("model"), Some(("com.example.custom".into(), sha.clone())));
    let (restored_min, restored_maj) = play_chords(&restored);
    assert_eq!(restored_min[0], 71);
    assert_eq!(restored_maj[1], 41);

    // Missing model in host falls back safely to built-in default while preserving the reference on save.
    let no_items = Instance::new(Offers::default());
    assert!(no_items.load(&saved));
    no_items.main_thread();
    assert_eq!(no_items.get_item("model"), Some(("com.example.custom".into(), sha.clone())));
    let (fb_min, fb_maj) = play_chords(&no_items);
    assert_eq!(fb_min[0], 63);
    assert_eq!(fb_maj, vec![64, 48]);
    assert!(no_items.save().contains(&format!("model com.example.custom {sha}\n")));

    // Invalid item-choice calls are rejected without changing the active model.
    assert!(p.set_item("wrong", "org.oscairn.arpeggiator.model", None).is_err());
    assert!(p.set_item("model", "org.oscairn.other", None).is_err());
    let bad_ver = make_item("org.oscairn.arpeggiator.model", 2, "com.example.custom", &sha, &model_path);
    assert!(p.set_item("model", "org.oscairn.arpeggiator.model", Some(&bad_ver)).is_err());
    let wrong_id = make_item("org.oscairn.arpeggiator.model", 1, "com.example.other", &sha, &model_path);
    assert!(p.set_item("model", "org.oscairn.arpeggiator.model", Some(&wrong_id)).is_err());
    assert_eq!(p.get_item("model"), Some(("com.example.custom".into(), sha)));

    // Resetting to null restores built-in default and omits `model` line in state.
    p.set_item("model", "org.oscairn.arpeggiator.model", None).unwrap();
    assert_eq!(p.get_item("model"), Some((String::new(), String::new())));
    assert!(!p.save().contains("model "));
    let (reset_min, reset_maj) = play_chords(&p);
    assert_eq!(reset_min[0], 63);
    assert_eq!(reset_maj, vec![64, 48]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn activate_rejects_invalid_sample_rates_and_null_extension_pointers_are_safe() {
    let p = new();
    p.stop();
    let activate = unsafe { (*p.plugin).activate.unwrap() };
    for bad_rate in [0.0, -48000.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e-308, 1e308] {
        assert!(!unsafe { activate(p.plugin, bad_rate, 1, 4096) }, "rate={bad_rate}");
    }
    p.start(48000.0);

    let notes: &clap_plugin_note_ports = p.extension(CLAP_EXT_NOTE_PORTS).unwrap();
    unsafe {
        assert!(!notes.get.unwrap()(p.plugin, 0, true, ptr::null_mut()));
        assert!(!p.params.get_info.unwrap()(p.plugin, 0, ptr::null_mut()));
        assert!(!p.params.get_value.unwrap()(p.plugin, 1, ptr::null_mut()));
        assert!(!p.params.get_value.unwrap()(ptr::null(), 1, &mut 0.0));
        assert!(!p.params.text_to_value.unwrap()(p.plugin, 1, c"1".as_ptr(), ptr::null_mut()));
    }
}
