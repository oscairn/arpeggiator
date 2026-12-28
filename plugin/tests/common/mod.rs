// SPDX-License-Identifier: MIT
//! A host for the plugin's tests: it drives the plugin through its C interface, as linked into the test, or as the
//! built file named by ARP_CLAP.
#![allow(dead_code)] // each test uses a part

use oscairn_clap_sys::{
    clap_sys, ids, oscairn_asset_ref, oscairn_host_assets, oscairn_item, oscairn_plugin_asset_dependencies,
    oscairn_plugin_item_choice,
};
use oscairn_clap_sys::{oscairn_event_beat, oscairn_event_harmony, OSCAIRN_EVENT_BEAT, OSCAIRN_EVENT_HARMONY};

use clap_sys::entry::clap_plugin_entry;
pub use clap_sys::events::*;
use clap_sys::ext::event_registry::{clap_host_event_registry, CLAP_EXT_EVENT_REGISTRY};
use clap_sys::ext::log::{clap_host_log, CLAP_EXT_LOG};
pub use clap_sys::ext::params::*;
use clap_sys::ext::state::{clap_plugin_state, CLAP_EXT_STATE};
use clap_sys::factory::plugin_factory::{clap_plugin_factory, CLAP_PLUGIN_FACTORY_ID};
use clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
pub use clap_sys::process::*;
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::clap_version;
use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::{mem, ptr};

/// The plugin's entry: of the file ARP_CLAP names, else of the linked crate.
pub fn entry() -> &'static clap_plugin_entry {
    static ENTRY: OnceLock<&clap_plugin_entry> = OnceLock::new();
    ENTRY.get_or_init(|| {
        let entry = match std::env::var("ARP_CLAP") {
            Ok(path) => open(&path),
            Err(_) => &oscairn_arpeggiator::clap_entry,
        };
        assert!(unsafe { entry.init.unwrap()(c"".as_ptr()) });
        entry
    })
}

#[cfg(unix)]
fn open(path: &str) -> &'static clap_plugin_entry {
    extern "C" {
        fn dlopen(path: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const RTLD_NOW: i32 = 2;
    let c_path = CString::new(path).unwrap();
    // SAFETY: the library stays open; its `clap_entry` is a plugin entry.
    unsafe {
        let library = dlopen(c_path.as_ptr(), RTLD_NOW);
        assert!(!library.is_null(), "cannot open {path}");
        dlsym(library, c"clap_entry".as_ptr()).cast::<clap_plugin_entry>().as_ref().expect("clap_entry")
    }
}

#[cfg(windows)]
fn open(path: &str) -> &'static clap_plugin_entry {
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(path: *const c_char) -> *mut c_void;
        fn GetProcAddress(library: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    let c_path = CString::new(path).unwrap();
    // SAFETY: the library stays open; its `clap_entry` is a plugin entry.
    unsafe {
        let library = LoadLibraryA(c_path.as_ptr());
        assert!(!library.is_null(), "cannot open {path}");
        GetProcAddress(library, c"clap_entry".as_ptr()).cast::<clap_plugin_entry>().as_ref().expect("clap_entry")
    }
}

pub fn factory() -> &'static clap_plugin_factory {
    // SAFETY: the factory lives as long as the library.
    unsafe {
        let factory = entry().get_factory.unwrap()(CLAP_PLUGIN_FACTORY_ID.as_ptr());
        factory.cast::<clap_plugin_factory>().as_ref().expect("a plugin factory")
    }
}

pub const BEAT_SPACE: u16 = 0x4321;
pub const HARMONY_SPACE: u16 = 0x4322;

/// What the host offers besides its log.
#[derive(Clone, Default)]
pub struct Offers {
    /// The free-running beat (oscairn.beat).
    pub beat: bool,
    /// The part's chord (oscairn.harmony).
    pub harmony: bool,
    /// An asset store (oscairn.assets); `Some(None)`: with nothing in it, else with this file for every asset.
    pub assets: Option<Option<PathBuf>>,
    /// Installed model items `(id, sha256, path)` offered through `oscairn.assets/draft-5`.
    pub items: Vec<(String, String, PathBuf)>,
}

pub struct Host {
    offers: Offers,
    pub callbacks: AtomicU32,
    pub log: Mutex<Vec<String>>,
}

impl Host {
    unsafe fn of<'a>(host: *const clap_host) -> &'a Self {
        unsafe { &*(*host).host_data.cast() }
    }
}

const NO_ASSETS: oscairn_host_assets = oscairn_host_assets {
    resolve: None,
    library_root: None,
    create: None,
    item_count: None,
    item_get: None,
    resolve_sample: None,
};

unsafe extern "C" fn host_extension(host: *const clap_host, id: *const c_char) -> *const c_void {
    static LOG: clap_host_log = clap_host_log { log: Some(host_log) };
    static REGISTRY: clap_host_event_registry = clap_host_event_registry { query: Some(host_query) };
    static ASSETS: oscairn_host_assets = oscairn_host_assets {
        resolve: Some(host_resolve),
        item_count: Some(host_item_count),
        item_get: Some(host_item_get),
        ..NO_ASSETS
    };
    let id = unsafe { CStr::from_ptr(id) };
    let offers = &unsafe { Host::of(host) }.offers;
    if id == CLAP_EXT_LOG {
        ptr::from_ref(&LOG).cast()
    } else if id == CLAP_EXT_EVENT_REGISTRY {
        ptr::from_ref(&REGISTRY).cast()
    } else if (id == ids::OSCAIRN_EXT_ASSETS || id == ids::OSCAIRN_EXT_ASSETS_DRAFT_3)
        && (offers.assets.is_some() || !offers.items.is_empty())
    {
        ptr::from_ref(&ASSETS).cast()
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn host_item_count(host: *const clap_host, format: *const c_char, _version: u32) -> u32 {
    if format.is_null() {
        return 0;
    }
    if unsafe { CStr::from_ptr(format) }.to_str() != Ok("org.oscairn.arpeggiator.model") {
        return 0;
    }
    unsafe { Host::of(host) }.offers.items.len() as u32
}

unsafe extern "C" fn host_item_get(host: *const clap_host, index: u32, out: *mut oscairn_item) -> bool {
    let Some((id, sha256, path)) = unsafe { Host::of(host) }.offers.items.get(index as usize) else {
        return false;
    };
    if out.is_null() {
        return false;
    }
    let item = make_item("org.oscairn.arpeggiator.model", 1, id, sha256, path);
    unsafe { out.write(item) };
    true
}

pub fn make_item(item_type: &str, version: u32, id: &str, sha256: &str, path: &std::path::Path) -> oscairn_item {
    let copy = |dst: &mut [c_char], src: &[u8]| {
        let len = src.len().min(dst.len().saturating_sub(1));
        for (to, &from) in dst.iter_mut().zip(&src[..len]) {
            *to = from as c_char;
        }
        dst[len] = 0;
    };
    let mut item = oscairn_item { version, ..oscairn_item::default() };
    copy(&mut item.type_, item_type.as_bytes());
    copy(&mut item.id, id.as_bytes());
    copy(&mut item.sha256, sha256.as_bytes());
    copy(&mut item.path, path.to_string_lossy().as_bytes());
    item
}

unsafe extern "C" fn host_log(host: *const clap_host, _: i32, message: *const c_char) {
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned();
    unsafe { Host::of(host) }.log.lock().unwrap().push(message);
}

unsafe extern "C" fn host_query(host: *const clap_host, name: *const c_char, space: *mut u16) -> bool {
    let (offers, name) = unsafe { (&Host::of(host).offers, CStr::from_ptr(name)) };
    let found = if name == ids::OSCAIRN_EVENT_SPACE_BEAT && offers.beat {
        BEAT_SPACE
    } else if name == ids::OSCAIRN_EVENT_SPACE_HARMONY && offers.harmony {
        HARMONY_SPACE
    } else {
        return false;
    };
    unsafe { space.write(found) };
    true
}

unsafe extern "C" fn host_resolve(
    host: *const clap_host,
    asset: *mut oscairn_asset_ref,
    path: *mut c_char,
    path_size: u32,
    message: *mut c_char,
    message_size: u32,
) -> bool {
    let write = |to: *mut c_char, size: u32, text: &str| {
        let text = CString::new(text).unwrap();
        let bytes = text.as_bytes_with_nul();
        assert!(bytes.len() <= size as usize);
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr().cast(), to, bytes.len()) };
    };
    let asset = unsafe { &mut *asset };
    if let Some(Some(file)) = &unsafe { Host::of(host) }.offers.assets {
        write(path, path_size, file.to_str().unwrap());
        if asset.sha256[0] == 0 {
            asset.sha256[..64].fill(b'a' as c_char); // the host fills in an unknown hash
        }
        true
    } else {
        write(message, message_size, &format!("{} not found", text(&asset.path)));
        false
    }
}

unsafe extern "C" fn host_request(_: *const clap_host) {}

unsafe extern "C" fn host_callback(host: *const clap_host) {
    unsafe { Host::of(host) }.callbacks.fetch_add(1, Ordering::Relaxed);
}

/// The text of a NUL-terminated buffer.
pub fn text(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8(bytes).unwrap()
}

/// A C struct of plain values.
pub struct Plain<T>(T);

impl<T> Clone for Plain<T> {
    fn clone(&self) -> Self {
        // SAFETY: the bindings leave out `Clone`; a copy of plain values is one.
        Self(unsafe { ptr::read(&self.0) })
    }
}

/// An event for the plugin.
#[derive(Clone)]
pub enum Event {
    Note(clap_event_note),
    Expression(clap_event_note_expression),
    Param(clap_event_param_value),
    Midi(clap_event_midi),
    /// Its bytes; the event's buffer points to them from then on.
    Sysex(Vec<u8>, clap_event_midi_sysex),
    Beat(Plain<oscairn_event_beat>),
    Harmony(Plain<oscairn_event_harmony>),
}

fn header<T>(space_id: u16, type_: u16) -> clap_event_header {
    clap_event_header { size: mem::size_of::<T>() as u32, time: 0, space_id, type_, flags: 0 }
}

pub fn note(type_: u16, key: i16, velocity: f64, note_id: i32) -> Event {
    let header = header::<clap_event_note>(CLAP_CORE_EVENT_SPACE_ID, type_);
    Event::Note(clap_event_note { header, note_id, port_index: 0, channel: 0, key, velocity })
}
pub fn on(key: i16, id: i32) -> Event {
    note(CLAP_EVENT_NOTE_ON, key, 0.8, id)
}
pub fn off(key: i16, id: i32) -> Event {
    note(CLAP_EVENT_NOTE_OFF, key, 0.0, id)
}
pub fn midi(status: u8, first: u8, second: u8) -> Event {
    let header = header::<clap_event_midi>(CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI);
    Event::Midi(clap_event_midi { header, port_index: 0, data: [status, first, second] })
}
pub fn param(id: u32, value: f64) -> Event {
    Event::Param(clap_event_param_value {
        header: header::<clap_event_param_value>(CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_PARAM_VALUE),
        param_id: id,
        cookie: ptr::null_mut(),
        note_id: -1,
        port_index: -1,
        channel: -1,
        key: -1,
        value,
    })
}
pub fn expression(expression_id: i32, note_id: i32, key: i16, value: f64) -> Event {
    let header = header::<clap_event_note_expression>(CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_NOTE_EXPRESSION);
    Event::Expression(clap_event_note_expression {
        header,
        expression_id,
        note_id,
        port_index: 0,
        channel: 0,
        key,
        value,
    })
}
pub fn sysex(bytes: Vec<u8>) -> Event {
    let header = header::<clap_event_midi_sysex>(CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI_SYSEX);
    Event::Sysex(bytes, clap_event_midi_sysex { header, port_index: 0, buffer: ptr::null(), size: 0 })
}
/// A phrase pushed into a slot on the note input.
pub fn push(slot: u8, phrase: &str) -> Event {
    sysex([b"\xF0\x7DOPHR", &[slot][..], phrase.as_bytes(), b"\xF7"].concat())
}
pub fn beat(beats: f64, tempo: f64) -> Event {
    let header = header::<oscairn_event_beat>(BEAT_SPACE, OSCAIRN_EVENT_BEAT as u16);
    Event::Beat(Plain(oscairn_event_beat { header, beats: fixed(beats), tempo }))
}
pub fn harmony(keys: &[u8]) -> Event {
    let mut event = oscairn_event_harmony {
        header: header::<oscairn_event_harmony>(HARMONY_SPACE, OSCAIRN_EVENT_HARMONY as u16),
        ..oscairn_event_harmony::default()
    };
    for key in keys {
        event.harmony.held[usize::from(key / 64)] |= 1 << (key % 64);
    }
    Event::Harmony(Plain(event))
}
fn fixed(beats: f64) -> i64 {
    (beats * CLAP_BEATTIME_FACTOR as f64).round() as i64
}

impl Event {
    fn header(&mut self) -> *mut clap_event_header {
        match self {
            Event::Note(e) => ptr::from_mut(e).cast(),
            Event::Expression(e) => ptr::from_mut(e).cast(),
            Event::Param(e) => ptr::from_mut(e).cast(),
            Event::Midi(e) => ptr::from_mut(e).cast(),
            Event::Sysex(bytes, e) => {
                e.buffer = bytes.as_ptr();
                e.size = bytes.len() as u32;
                ptr::from_mut(e).cast()
            }
            Event::Beat(e) => ptr::from_mut(&mut e.0).cast(),
            Event::Harmony(e) => ptr::from_mut(&mut e.0).cast(),
        }
    }

    pub fn at(mut self, time: u32) -> Self {
        unsafe { (*self.header()).time = time };
        self
    }
}

/// The events as CLAP lists them, valid while `events` stays in place.
pub fn event_headers(events: &mut [Event]) -> Vec<*const clap_event_header> {
    events.iter_mut().map(|e| e.header().cast_const()).collect()
}

/// What the plugin sent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sent {
    Note { type_: u16, id: i32, port: i16, channel: i16, key: i16, velocity: f64 },
    Expression { expression: i32, id: i32, port: i16, channel: i16, key: i16, value: f64 },
    Midi { port: u16, data: [u8; 3] },
    Param { id: u32, value: f64 },
}

/// Receives the plugin's events and checks their times against the block and the one before.
pub struct Output {
    /// The start of the current block, and its length.
    pub base: i64,
    pub frames: u32,
    /// Events taken per block.
    pub limit: usize,
    taken: usize,
    last: u32,
    /// Events, refused ones too, outside the block or before the last one.
    pub bad: usize,
    pub events: Vec<(i64, Sent)>,
}

impl Default for Output {
    fn default() -> Self {
        // Room enough that taking events allocates nothing (no_alloc.rs).
        Self { base: 0, frames: 0, limit: usize::MAX, taken: 0, last: 0, bad: 0, events: Vec::with_capacity(1 << 14) }
    }
}

unsafe extern "C" fn try_push(list: *const clap_output_events, event: *const clap_event_header) -> bool {
    let (out, h) = unsafe { (&mut *(*list).ctx.cast::<Output>(), &*event) };
    if h.time >= out.frames || h.time < out.last {
        out.bad += 1;
    }
    if out.taken >= out.limit {
        return false;
    }
    out.taken += 1;
    out.last = h.time;
    assert_eq!(h.space_id, CLAP_CORE_EVENT_SPACE_ID);
    let sent = unsafe {
        match h.type_ {
            CLAP_EVENT_NOTE_ON | CLAP_EVENT_NOTE_OFF | CLAP_EVENT_NOTE_CHOKE | CLAP_EVENT_NOTE_END => {
                let e = &*event.cast::<clap_event_note>();
                let (id, port) = (e.note_id, e.port_index);
                Sent::Note { type_: h.type_, id, port, channel: e.channel, key: e.key, velocity: e.velocity }
            }
            CLAP_EVENT_NOTE_EXPRESSION => {
                let e = &*event.cast::<clap_event_note_expression>();
                let (expression, id, port) = (e.expression_id, e.note_id, e.port_index);
                Sent::Expression { expression, id, port, channel: e.channel, key: e.key, value: e.value }
            }
            CLAP_EVENT_MIDI => {
                let e = &*event.cast::<clap_event_midi>();
                Sent::Midi { port: e.port_index, data: e.data }
            }
            CLAP_EVENT_PARAM_VALUE => {
                let e = &*event.cast::<clap_event_param_value>();
                Sent::Param { id: e.param_id, value: e.value }
            }
            other => panic!("event type {other}"),
        }
    };
    out.events.push((out.base + i64::from(h.time), sent));
    true
}

impl Output {
    fn notes(&self, type_: u16) -> impl Iterator<Item = (i64, i16)> + '_ {
        self.events.iter().filter_map(move |(frame, sent)| match sent {
            Sent::Note { type_: t, key, .. } if *t == type_ => Some((*frame, *key)),
            _ => None,
        })
    }
    /// The keys of the note-ons.
    pub fn ons(&self) -> Vec<i16> {
        self.notes(CLAP_EVENT_NOTE_ON).map(|n| n.1).collect()
    }
    pub fn on_frames(&self) -> Vec<i64> {
        self.notes(CLAP_EVENT_NOTE_ON).map(|n| n.0).collect()
    }
    pub fn count(&self, type_: u16) -> usize {
        self.notes(type_).count()
    }
    pub fn midis(&self) -> usize {
        self.events.iter().filter(|e| matches!(e.1, Sent::Midi { .. })).count()
    }
}

/// The transport of a process call: playing or not at a beat, with a tempo.
#[derive(Clone, Copy)]
pub struct Transport {
    pub playing: bool,
    pub beats: Option<f64>,
    pub tempo: Option<f64>,
}

unsafe fn input_events<'a>(list: *const clap_input_events) -> &'a [*const clap_event_header] {
    unsafe { *(*list).ctx.cast() }
}
unsafe extern "C" fn event_count(list: *const clap_input_events) -> u32 {
    unsafe { input_events(list) }.len() as u32
}
unsafe extern "C" fn event_get(list: *const clap_input_events, index: u32) -> *const clap_event_header {
    let events = unsafe { input_events(list) };
    events[index as usize]
}

/// A plugin instance, activated at 48 kHz and processing.
pub struct Instance {
    pub plugin: *const clap_plugin,
    pub params: &'static clap_plugin_params,
    state: &'static clap_plugin_state,
    pub host: Box<Host>,
    api: Box<clap_host>,
    /// Send the free-running beat each block of `run`: beat `frame / 24000 +` this.
    pub free_beat: Option<f64>,
    /// Of the last process call.
    pub status: Cell<i32>,
}

// SAFETY: the plugin's calls keep CLAP's thread rules in these tests.
unsafe impl Sync for Instance {}

/// `run`'s transport: at 120 BPM, playing before frame `playing_until`; from `jump_at` on ten beats further.
#[derive(Clone, Copy, Default)]
pub struct Song {
    pub playing_until: i64,
    pub jump_at: Option<i64>,
}

impl Instance {
    pub fn new(offers: Offers) -> Self {
        let host = Box::new(Host { offers, callbacks: AtomicU32::new(0), log: Mutex::default() });
        let api = Box::new(clap_host {
            clap_version: clap_version { major: 1, minor: 2, revision: 10 },
            host_data: ptr::from_ref(&*host).cast_mut().cast(),
            name: c"test".as_ptr(),
            vendor: c"oscairn".as_ptr(),
            url: c"".as_ptr(),
            version: c"1".as_ptr(),
            get_extension: Some(host_extension),
            request_restart: Some(host_request),
            request_process: Some(host_request),
            request_callback: Some(host_callback),
        });
        unsafe {
            let plugin = factory().create_plugin.unwrap()(factory(), &*api, c"org.oscairn.arpeggiator".as_ptr());
            assert!(!plugin.is_null() && (*plugin).init.unwrap()(plugin));
            let instance = Self {
                plugin,
                params: extension(plugin, CLAP_EXT_PARAMS).unwrap(),
                state: extension(plugin, CLAP_EXT_STATE).unwrap(),
                host,
                api,
                free_beat: None,
                status: Cell::new(CLAP_PROCESS_ERROR),
            };
            instance.start(48000.0);
            instance
        }
    }

    pub fn extension<T>(&self, id: &CStr) -> Option<&'static T> {
        unsafe { extension(self.plugin, id) }
    }

    pub fn start(&self, rate: f64) {
        unsafe {
            assert!((*self.plugin).activate.unwrap()(self.plugin, rate, 1, 4096));
            assert!((*self.plugin).start_processing.unwrap()(self.plugin));
        }
    }
    pub fn stop(&self) {
        unsafe {
            (*self.plugin).stop_processing.unwrap()(self.plugin);
            (*self.plugin).deactivate.unwrap()(self.plugin);
        }
    }
    pub fn reset(&self) {
        unsafe { (*self.plugin).reset.unwrap()(self.plugin) }
    }
    pub fn main_thread(&self) {
        unsafe { (*self.plugin).on_main_thread.unwrap()(self.plugin) }
    }

    pub fn load(&self, state: impl AsRef<[u8]>) -> bool {
        unsafe extern "C" fn read(stream: *const clap_istream, buffer: *mut c_void, size: u64) -> i64 {
            unsafe {
                let rest = &mut *(*stream).ctx.cast::<&[u8]>();
                let (now, later) = rest.split_at(rest.len().min(size as usize).min(7)); // short reads on purpose
                ptr::copy_nonoverlapping(now.as_ptr(), buffer.cast(), now.len());
                *rest = later;
                now.len() as i64
            }
        }
        let mut rest = state.as_ref();
        let stream = clap_istream { ctx: ptr::from_mut(&mut rest).cast(), read: Some(read) };
        unsafe { self.state.load.unwrap()(self.plugin, &stream) }
    }

    pub fn save(&self) -> String {
        unsafe extern "C" fn write(stream: *const clap_ostream, buffer: *const c_void, size: u64) -> i64 {
            unsafe {
                let bytes = std::slice::from_raw_parts(buffer.cast::<u8>(), size as usize);
                (*(*stream).ctx.cast::<Vec<u8>>()).extend(bytes);
            }
            size as i64
        }
        let mut data = Vec::<u8>::new();
        let stream = clap_ostream { ctx: ptr::from_mut(&mut data).cast(), write: Some(write) };
        assert!(unsafe { self.state.save.unwrap()(self.plugin, &stream) });
        String::from_utf8(data).unwrap()
    }

    /// Every parameter's description.
    pub fn infos(&self) -> Vec<clap_param_info> {
        let count = unsafe { self.params.count.unwrap()(self.plugin) };
        let info = |index| unsafe {
            let mut info = mem::MaybeUninit::<clap_param_info>::zeroed();
            assert!(self.params.get_info.unwrap()(self.plugin, index, info.as_mut_ptr()));
            info.assume_init()
        };
        (0..count).map(info).collect()
    }
    pub fn value(&self, id: u32) -> f64 {
        let mut value = f64::NAN;
        assert!(unsafe { self.params.get_value.unwrap()(self.plugin, id, &mut value) });
        value
    }
    pub fn value_text(&self, id: u32, value: f64) -> String {
        let mut buffer = [0; 64];
        assert!(unsafe { self.params.value_to_text.unwrap()(self.plugin, id, value, buffer.as_mut_ptr(), 64) });
        text(&buffer)
    }
    pub fn text_value(&self, id: u32, text: &str) -> Option<f64> {
        let text = CString::new(text).unwrap();
        let mut value = f64::NAN;
        let parsed = unsafe { self.params.text_to_value.unwrap()(self.plugin, id, text.as_ptr(), &mut value) };
        parsed.then_some(value)
    }

    pub fn assets(&self) -> Vec<oscairn_asset_ref> {
        let table: &oscairn_plugin_asset_dependencies = self.extension(ids::OSCAIRN_EXT_ASSET_DEPENDENCIES).unwrap();
        let count = unsafe { table.count.unwrap()(self.plugin) };
        let assets = (0..count).map(|index| {
            let mut asset = oscairn_asset_ref::default();
            unsafe {
                assert!(table.get.unwrap()(self.plugin, index, &mut asset));
                assert!(table.optional.unwrap()(self.plugin, index));
            }
            asset
        });
        let assets = assets.collect();
        assert!(!unsafe { table.optional.unwrap()(self.plugin, count) });
        assets
    }

    pub fn set_item(&self, picker: &str, item_type: &str, item: Option<&oscairn_item>) -> Result<(), String> {
        let table: &oscairn_plugin_item_choice = self.extension(ids::OSCAIRN_EXT_ITEM_CHOICE).unwrap();
        let picker = CString::new(picker).unwrap();
        let item_type = CString::new(item_type).unwrap();
        let mut msg = [0 as c_char; 512];
        let ok = unsafe {
            table.set_item.unwrap()(
                self.plugin,
                picker.as_ptr(),
                item_type.as_ptr(),
                item.map_or(ptr::null(), ptr::from_ref),
                msg.as_mut_ptr(),
                msg.len() as u32,
            )
        };
        if ok {
            Ok(())
        } else {
            Err(text(&msg))
        }
    }

    pub fn get_item(&self, picker: &str) -> Option<(String, String)> {
        let table: &oscairn_plugin_item_choice = self.extension(ids::OSCAIRN_EXT_ITEM_CHOICE).unwrap();
        let picker = CString::new(picker).unwrap();
        let (mut id, mut sha) = ([0 as c_char; 65], [0 as c_char; 65]);
        let ok = unsafe { table.get_item.unwrap()(self.plugin, picker.as_ptr(), id.as_mut_ptr(), sha.as_mut_ptr()) };
        ok.then(|| (text(&id), text(&sha)))
    }

    /// One process call. `events` come as the host sends them, their times set.
    pub fn process(&self, out: &mut Output, frames: u32, transport: Option<Transport>, events: &mut [Event]) -> i32 {
        self.process_headers(out, frames, transport, &event_headers(events))
    }

    pub fn process_headers(
        &self,
        out: &mut Output,
        frames: u32,
        transport: Option<Transport>,
        mut headers: &[*const clap_event_header],
    ) -> i32 {
        (out.frames, out.last, out.taken) = (frames, 0, 0);
        let transport = transport.map(|t| clap_event_transport {
            header: header::<clap_event_transport>(CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_TRANSPORT),
            flags: if t.playing { CLAP_TRANSPORT_IS_PLAYING } else { 0 }
                | t.beats.map_or(0, |_| CLAP_TRANSPORT_HAS_BEATS_TIMELINE)
                | t.tempo.map_or(0, |_| CLAP_TRANSPORT_HAS_TEMPO),
            song_pos_beats: fixed(t.beats.unwrap_or(0.0)),
            song_pos_seconds: 0,
            tempo: t.tempo.unwrap_or(0.0),
            tempo_inc: 0.0,
            loop_start_beats: 0,
            loop_end_beats: 0,
            loop_start_seconds: 0,
            loop_end_seconds: 0,
            bar_start: 0,
            bar_number: 0,
            tsig_num: 0,
            tsig_denom: 0,
        });
        let input = clap_input_events {
            ctx: ptr::from_mut(&mut headers).cast(),
            size: Some(event_count),
            get: Some(event_get),
        };
        let output = clap_output_events { ctx: ptr::from_mut(out).cast(), try_push: Some(try_push) };
        let block = clap_process {
            steady_time: -1,
            frames_count: frames,
            transport: transport.as_ref().map_or(ptr::null(), ptr::from_ref),
            audio_inputs: ptr::null(),
            audio_outputs: ptr::null_mut(),
            audio_inputs_count: 0,
            audio_outputs_count: 0,
            in_events: &input,
            out_events: &output,
        };
        let status = unsafe { (*self.plugin).process.unwrap()(self.plugin, &block) };
        self.status.set(status);
        status
    }

    /// Renders `frames` from frame `start` on in blocks, each event (at its frame) in the block that contains it.
    pub fn run_song(&self, out: &mut Output, events: &[(i64, Event)], start: i64, frames: i64, block: u32, song: Song) {
        let mut events = events.iter().peekable();
        for pos in (start..start + frames).step_by(block as usize) {
            let n = i64::from(block).min(start + frames - pos);
            let mut now: Vec<Event> =
                self.free_beat.iter().map(|&from| beat(pos as f64 / 24000.0 + from, 120.0)).collect();
            while let Some((frame, event)) = events.next_if(|e| e.0 < pos + n) {
                now.push(event.clone().at((frame - pos).max(0) as u32));
            }
            let jumped = if song.jump_at.is_some_and(|at| pos >= at) { 10.0 } else { 0.0 };
            let beats = Some(pos as f64 / 24000.0 + jumped);
            let transport = Transport { playing: pos < song.playing_until, beats, tempo: Some(120.0) };
            out.base = pos;
            self.process(out, n as u32, Some(transport), &mut now);
        }
    }

    /// Renders from frame 0 with the transport stopped.
    pub fn run(&self, events: &[(i64, Event)], frames: i64, block: u32) -> Output {
        let mut out = Output::default();
        self.run_song(&mut out, events, 0, frames, block, Song::default());
        out
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.stop();
        unsafe { (*self.plugin).destroy.unwrap()(self.plugin) };
    }
}

unsafe fn extension<T>(plugin: *const clap_plugin, id: &CStr) -> Option<&'static T> {
    unsafe { (*plugin).get_extension.unwrap()(plugin, id.as_ptr()).cast::<T>().as_ref() }
}

/// Four 1/16 notes walking up the held keys.
pub const UP: &str = "oscairn-phrase 1\nname \"up\"\nlength 480\ntrack\n  select up\n  note 0 p0 v100 g60\n  \
    note 120 p0 v100 g60\n  note 240 p0 v100 g60\n  note 360 p0 v100 g60\nend\n";

pub const HEADER: &str = "oscairn-arpeggiator 1\n";

/// The state line and text of a phrase in a slot.
pub fn slot(slot: usize, phrase: &str) -> String {
    format!("slot {slot} {}\n{phrase}\n", phrase.len())
}
pub fn state(phrase: &str) -> String {
    HEADER.to_owned() + &slot(0, phrase)
}

/// An instance with the phrase in slot 1.
pub fn playing(phrase: &str, offers: Offers) -> Instance {
    let instance = Instance::new(offers);
    assert!(instance.load(state(phrase)));
    instance.main_thread();
    instance
}
