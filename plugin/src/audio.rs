// SPDX-License-Identifier: MIT
//! The audio thread: nothing here allocates, locks or waits.

use crate::host::{events, forwarded, header, note_event, Event, Host, InputEvent, Out};
use crate::params::id;
use crate::plugin::{recording, Plugin, INBOX_SIZE};
use arp_core::phrase::Phrase;
use arp_core::player::{clean_tempo, Block, Clock, Player};
use arp_core::record::Recorder;
use oscairn_clap_sys::{clap_sys, ids, oscairn_event_beat, oscairn_event_harmony};
use oscairn_clap_sys::{OSCAIRN_EVENT_BEAT, OSCAIRN_EVENT_HARMONY};

use clap_sys::events::*;
use clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;
use clap_sys::process::{clap_process, clap_process_status, CLAP_PROCESS_CONTINUE, CLAP_PROCESS_SLEEP};
use std::ptr;
use std::sync::atomic::Ordering;

/// Before a phrase pushed by system exclusive: the non-commercial id, then "OPHR". The slot, the phrase text and an
/// optional F7 follow.
const SYSEX_ID: &[u8] = b"\xF0\x7DOPHR";

/// How far from the last block's end, in beats, a block may start without being a jump.
const JUMP: f64 = 1e-3;

/// The host's free-running beat (oscairn.beat), where it gives one: Sync Quantize lines up on it while the transport
/// is stopped, so parts started together start together.
#[derive(Clone, Copy)]
struct FreeBeat {
    beats: f64,
    tempo: f64,
}

pub struct Audio {
    player: Player<Box<Phrase>>,
    rate: f64,
    beat_space: Option<u16>,
    /// oscairn.harmony: the part's chord, for Chord Source Harmony.
    harmony_space: Option<u16>,
    /// The transport played in the last block.
    playing: bool,
    free_beat: Option<FreeBeat>,
    /// Where the host's beat is at the end of the last block, to notice relocations; `None` unless that block's beats
    /// came from the playing transport.
    next_beats: Option<f64>,
    /// Ticks at 480 per quarter.
    record_clock: f64,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            player: Player::new(),
            rate: 48000.0,
            beat_space: None,
            harmony_space: None,
            playing: false,
            free_beat: None,
            next_beats: None,
            record_clock: 0.0,
        }
    }
}

impl Audio {
    pub fn find_spaces(&mut self, host: &Host) {
        self.beat_space = host.event_space(ids::OSCAIRN_EVENT_SPACE_BEAT);
        self.harmony_space = host.event_space(ids::OSCAIRN_EVENT_SPACE_HARMONY);
    }

    pub fn set_rate(&mut self, rate: f64) {
        self.rate = rate;
    }

    pub fn reset(&mut self) {
        self.player.reset();
        self.playing = false;
        self.free_beat = None;
        self.next_beats = None;
    }

    /// Takes the phrases waiting for slots whose last replaced phrase the main thread has freed.
    fn take_phrases(&mut self, plugin: &Plugin) {
        let mut replaced = false;
        for (index, slot) in plugin.slots.iter().enumerate() {
            if !slot.retired.is_empty() || slot.pending.is_empty() {
                continue;
            }
            let Some(phrase) = slot.pending.swap(None) else { continue };
            if let Some(old) = self.player.set_phrase(index, Some(phrase)) {
                // Empty, as only this thread fills it: nothing is freed here.
                let none = slot.retired.swap(Some(old));
                debug_assert!(none.is_none());
                replaced = true;
            }
        }
        if plugin.model.retired.is_empty() && !plugin.model.pending.is_empty() {
            if let Some(model) = plugin.model.pending.swap(None) {
                if let Some(old) = self.player.set_model(Some(model)) {
                    let none = plugin.model.retired.swap(Some(old));
                    debug_assert!(none.is_none());
                    replaced = true;
                }
            }
        }
        if replaced {
            plugin.host.request_callback();
        }
    }

    /// The free-running beat comes at sample 0 of a host block; later process calls of a split block carry none, and
    /// the position moves on at its tempo.
    fn read_beat(&mut self, block: &clap_process) {
        if self.beat_space.is_none() {
            return;
        }
        // SAFETY: the block's events are valid during the process call.
        for event in unsafe { events(block.in_events) }.take_while(|e| e.time() == 0) {
            // SAFETY: the event's type in the space oscairn.beat.
            let beat = unsafe { event.custom::<oscairn_event_beat>(self.beat_space, OSCAIRN_EVENT_BEAT) };
            if let Some(beat) = beat {
                let last = self.free_beat.map_or(120.0, |b| b.tempo);
                let valid = beat.tempo > 0.0 && beat.tempo.is_finite();
                let tempo = if valid { clean_tempo(beat.tempo) } else { last };
                self.free_beat = Some(FreeBeat { beats: beat.beats as f64 / CLAP_BEATTIME_FACTOR as f64, tempo });
            }
        }
    }

    pub fn process(&mut self, plugin: &Plugin, block: &clap_process) -> clap_process_status {
        let frames = block.frames_count;
        let values = &plugin.values;
        self.take_phrases(plugin);

        let mut clock = Clock { sample_rate: self.rate, ..Clock::default() };
        // SAFETY: null or valid during the process call.
        let transport = unsafe { block.transport.as_ref() };
        let has = |flag| transport.is_some_and(|t| t.flags & flag != 0);
        let mut stopped = false;
        if let Some(transport) = transport {
            if has(CLAP_TRANSPORT_HAS_TEMPO) {
                clock.tempo = clean_tempo(transport.tempo);
            }
            let playing = has(CLAP_TRANSPORT_IS_PLAYING);
            if playing && has(CLAP_TRANSPORT_HAS_BEATS_TIMELINE) {
                clock.beats = Some(transport.song_pos_beats as f64 / CLAP_BEATTIME_FACTOR as f64);
            }
            stopped = self.playing && !playing;
            self.playing = playing;
        }
        self.read_beat(block);
        let transport_beats = clock.beats;
        if let (None, Some(free)) = (clock.beats, self.free_beat) {
            clock.beats = Some(free.beats);
            if !has(CLAP_TRANSPORT_HAS_TEMPO) {
                clock.tempo = free.tempo;
            }
        }
        let beats_per_frame = clock.tempo / 60.0 / self.rate;
        let record_ticks_per_frame = clock.tempo / 60.0 * 480.0 / self.rate;

        let armed = values.get(id::RECORD) != 0;
        match plugin.recording.load(Ordering::Acquire) {
            recording::OFF if armed => {
                let bars = values.get(id::RECORD_BARS) as u32;
                // SAFETY: while off, the recorder is this thread's.
                unsafe { (*plugin.recorder.get()).arm(bars * 1920) };
                plugin.recording.store(recording::ON, Ordering::Release);
            }
            recording::ON if !armed => plugin.recording.store(recording::OFF, Ordering::Release),
            _ => {}
        }

        self.player.set_settings(plugin.settings());
        // SAFETY: null or valid during the process call.
        let out = unsafe { Out::new(block.out_events) };
        let mut sink = out;
        let mut input = Input {
            block: self.player.begin(&clock, frames, &mut sink),
            plugin,
            out,
            frames,
            harmony_space: self.harmony_space,
            record_clock: self.record_clock,
            record_ticks_per_frame,
        };
        if stopped {
            input.block.stop(0);
        }
        if let (Some(beats), Some(expected)) = (transport_beats, self.next_beats) {
            if (beats - expected).abs() > JUMP {
                input.block.relocate(0);
            }
        }
        self.next_beats = transport_beats.map(|beats| beats + f64::from(frames) * beats_per_frame);
        if let Some(free) = &mut self.free_beat {
            free.beats += f64::from(frames) * free.tempo / 60.0 / self.rate;
        }
        // SAFETY: the block's events are valid during the process call.
        for event in unsafe { events(block.in_events) } {
            input.event(event);
        }
        input.block.end();

        self.record_clock += record_ticks_per_frame * f64::from(frames);
        if plugin.with_recorder(|r| r.advance(self.record_clock)) == Some(true) {
            // Done: switch Record off, tell the host, and let the main thread make the phrase.
            values.set(id::RECORD, 0.0);
            if let Some(last_frame) = frames.checked_sub(1) {
                out.push_event(&clap_event_param_value {
                    header: header::<clap_event_param_value>(last_frame, CLAP_EVENT_PARAM_VALUE),
                    param_id: id::RECORD,
                    cookie: ptr::null_mut(),
                    note_id: -1,
                    port_index: -1,
                    channel: -1,
                    key: -1,
                    value: 0.0,
                });
            }
            plugin.recording.store(recording::DONE, Ordering::Release);
            plugin.host.request_callback();
        }
        // A recording needs the clock to run on; a host may stop calling process after SLEEP.
        if self.player.idle() && !plugin.is_recording() {
            CLAP_PROCESS_SLEEP
        } else {
            CLAP_PROCESS_CONTINUE
        }
    }
}

impl Plugin {
    fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Relaxed) == recording::ON
    }

    /// Audio thread: the recorder, while it captures.
    fn with_recorder<T>(&self, act: impl FnOnce(&mut Recorder) -> T) -> Option<T> {
        // SAFETY: while a recording is on, the recorder is the audio thread's.
        self.is_recording().then(|| act(unsafe { &mut *self.recorder.get() }))
    }

    fn settings(&self) -> arp_core::player::Settings {
        self.values.settings(self.is_recording())
    }
}

/// The input of one block on its way to the player.
struct Input<'a> {
    block: Block<'a, Box<Phrase>, Out>,
    plugin: &'a Plugin,
    out: Out,
    frames: u32,
    harmony_space: Option<u16>,
    record_clock: f64,
    record_ticks_per_frame: f64,
}

impl Input<'_> {
    /// Every event sent past the player goes through here: its time inside the block and not before the last one
    /// sent; nothing at all in a block without frames. One the host refuses is dropped: it holds no note.
    fn send<T: Event>(&mut self, mut event: T) {
        if self.frames > 0 {
            let time = &mut event.header_mut().time;
            *time = self.block.stamp(*time);
            self.out.push_event(&event);
        }
    }

    fn record(&self, frame: u32, act: impl FnOnce(&mut Recorder, f64)) {
        let tick = self.record_clock + f64::from(frame) * self.record_ticks_per_frame;
        self.plugin.with_recorder(|r| act(r, tick));
    }

    fn event(&mut self, event: InputEvent) {
        let frame = event.time().min(self.frames.saturating_sub(1));
        // SAFETY: the event's type in the space oscairn.harmony.
        let harmony = unsafe { event.custom::<oscairn_event_harmony>(self.harmony_space, OSCAIRN_EVENT_HARMONY) };
        if let Some(harmony) = harmony {
            self.block.set_harmony(frame, harmony.harmony.held);
        } else if let Some(value) = event.core::<clap_event_param_value>() {
            self.plugin.values.set(value.param_id, value.value);
            self.block.advance(frame);
            self.block.set_settings(self.plugin.settings());
        } else if let Some(note) = event.core::<clap_event_note>() {
            self.note(frame, note);
        } else if let Some(midi) = event.core::<clap_event_midi>() {
            self.midi(frame, midi);
        } else if let Some(expression) = event.core::<clap_event_note_expression>() {
            self.expression(frame, expression);
        } else if let Some(sysex) = event.core::<clap_event_midi_sysex>() {
            self.sysex(sysex);
        }
    }

    fn key_on(&mut self, frame: u32, channel: u8, key: u8, velocity: u8, id: i32) {
        self.record(frame, |r, tick| r.key_on(tick, key, velocity));
        self.block.key_on(frame, channel, key, velocity, id);
    }

    fn key_off(&mut self, frame: u32, channel: u8, key: u8, id: i32) {
        self.record(frame, |r, tick| r.key_off(tick, key));
        self.block.key_off(frame, channel, key, id);
    }

    fn note(&mut self, frame: u32, note: &clap_event_note) {
        if note.port_index > 0 {
            return;
        }
        if note.header.type_ == CLAP_EVENT_NOTE_CHOKE && (note.key < 0 || note.channel < 0) {
            return self.recover(frame);
        }
        let (Ok(key @ 0..=127), Ok(channel @ 0..=15)) = (u8::try_from(note.key), u8::try_from(note.channel)) else {
            return;
        };
        match note.header.type_ {
            CLAP_EVENT_NOTE_ON => {
                let velocity = if note.velocity.is_finite() { note.velocity } else { 0.0 };
                self.key_on(frame, channel, key, (velocity * 127.0).round().clamp(1.0, 127.0) as u8, note.note_id);
            }
            CLAP_EVENT_NOTE_OFF | CLAP_EVENT_NOTE_CHOKE => {
                self.key_off(frame, channel, key, note.note_id);
                if note.note_id >= 0 {
                    self.send(forwarded(note, frame, CLAP_EVENT_NOTE_END));
                }
            }
            _ => {}
        }
    }

    fn midi(&mut self, frame: u32, midi: &clap_event_midi) {
        if midi.port_index != 0 {
            return;
        }
        let [status, first, second] = midi.data;
        let (channel, key) = (status & 15, first & 127);
        match (status & 0xF0, first) {
            (0x90, _) if second != 0 => return self.key_on(frame, channel, key, second & 127, -1),
            (0x80 | 0x90, _) => return self.key_off(frame, channel, key, -1),
            (0xB0, 64) => {
                // The player follows the pedal with the arpeggio off too, or a key released after it comes up would
                // wait for it.
                self.block.sustain(frame, channel, second >= 64);
                if self.block.settings().on {
                    return;
                }
            }
            // STOP: the arpeggio's note-offs only; no choke, and the controller is not passed on.
            (0xB0, 123) => return self.block.stop(frame),
            (0xB0, 120) => {
                self.block.advance(frame);
                self.recover(frame);
            }
            _ => {}
        }
        self.block.advance(frame);
        self.send(forwarded(midi, frame, CLAP_EVENT_MIDI));
    }

    /// Ends every note, here and downstream.
    fn recover(&mut self, frame: u32) {
        self.block.panic(frame);
        self.send(note_event(frame, CLAP_EVENT_NOTE_CHOKE, -1, -1, -1, 0.0));
    }

    /// Expressions follow played keys that pass through; arpeggiated keys have no single output.
    fn expression(&mut self, frame: u32, e: &clap_event_note_expression) {
        if e.port_index > 0 {
            return;
        }
        self.block.advance(frame);
        if let Some(note_id) = self.block.pass_through_id(e.note_id, e.channel, e.key) {
            let expression = forwarded(e, frame, CLAP_EVENT_NOTE_EXPRESSION);
            self.send(clap_event_note_expression { note_id, port_index: 0, ..expression });
        }
    }

    fn sysex(&mut self, event: &clap_event_midi_sysex) {
        if event.port_index != 0 || event.buffer.is_null() {
            return;
        }
        // SAFETY: the buffer has `size` bytes during the process call.
        let message = unsafe { std::slice::from_raw_parts(event.buffer, event.size as usize) };
        let Some((&slot, text)) = message.strip_prefix(SYSEX_ID).and_then(|rest| rest.split_first()) else { return };
        let text = text.strip_suffix(b"\xF7").unwrap_or(text);
        let slot = usize::from(slot);
        // shortcut: one phrase in flight, a second push before the main thread took the first is dropped; queue them
        // if a host ever sends several at once.
        if slot < self.plugin.slots.len() && (1..=INBOX_SIZE).contains(&text.len()) && self.plugin.inbox.put(slot, text)
        {
            self.plugin.host.request_callback();
        }
    }
}
