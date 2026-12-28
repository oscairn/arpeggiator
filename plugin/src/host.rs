// SPDX-License-Identifier: MIT
//! The host's side of the interface: its extensions and event lists.

use arp_core::player::{Output, OutputKind, Sink};
use oscairn_clap_sys::clap_sys;
use oscairn_clap_sys::{ids, oscairn_asset_ref, oscairn_host_assets, oscairn_item, OSCAIRN_ITEMS_MAX};

use clap_sys::events::*;
use clap_sys::ext::event_registry::{clap_host_event_registry, CLAP_EXT_EVENT_REGISTRY};
use clap_sys::ext::log::{clap_host_log, CLAP_EXT_LOG, CLAP_LOG_WARNING};
use clap_sys::ext::state::{clap_host_state, CLAP_EXT_STATE};
use clap_sys::host::clap_host;
use std::ffi::{c_char, CStr, CString};
use std::marker::PhantomData;
use std::mem;
use std::path::PathBuf;

/// The host, or null: then it offers nothing.
#[derive(Clone, Copy)]
pub struct Host(*const clap_host);

impl Host {
    /// # Safety
    /// `host` is null or a host that outlives this value.
    pub unsafe fn new(host: *const clap_host) -> Self {
        Self(host)
    }

    /// # Safety
    /// `T` is the type of the extension `id`.
    unsafe fn extension<T>(&self, id: &CStr) -> Option<&T> {
        // SAFETY: the host is valid (`new`), and its extensions are as long as it is.
        unsafe { (self.0.as_ref()?.get_extension?)(self.0, id.as_ptr()).cast::<T>().as_ref() }
    }

    /// Asks for a call on the main thread.
    pub fn request_callback(&self) {
        // SAFETY: the host is valid; any thread may ask.
        unsafe {
            if let Some(request) = self.0.as_ref().and_then(|h| h.request_callback) {
                request(self.0);
            }
        }
    }

    pub fn warn(&self, message: &str) {
        let Ok(message) = CString::new(message) else { return };
        // SAFETY: the extension's type is its id's.
        unsafe {
            if let Some(log) = self.extension::<clap_host_log>(CLAP_EXT_LOG).and_then(|l| l.log) {
                log(self.0, CLAP_LOG_WARNING, message.as_ptr());
            }
        }
    }

    /// Tells the host that the plugin's state changed (e.g. a new model item was selected).
    pub fn mark_dirty(&self) {
        // SAFETY: the extension's type is its id's.
        unsafe {
            if let Some(mark) = self.extension::<clap_host_state>(CLAP_EXT_STATE).and_then(|s| s.mark_dirty) {
                mark(self.0);
            }
        }
    }

    /// The host's number for an event space, if it has the space.
    pub fn event_space(&self, name: &CStr) -> Option<u16> {
        let mut space = u16::MAX;
        // SAFETY: the extension's type is its id's.
        unsafe {
            let query = self.extension::<clap_host_event_registry>(CLAP_EXT_EVENT_REGISTRY)?.query?;
            (query(self.0, name.as_ptr(), &mut space) && space != u16::MAX).then_some(space)
        }
    }

    /// The file of an asset; the host may fill in the reference's hash. The error says why there is none.
    pub fn resolve(&self, asset: &mut oscairn_asset_ref) -> Result<String, String> {
        let (mut path, mut message) = ([0; 4096], [0; 512]);
        // SAFETY: drafts 3, 4 and 5 share `resolve` at the same prefix of `oscairn_host_assets`; the buffers are as
        // long as the host is told.
        let resolved = unsafe {
            let assets = self
                .extension::<oscairn_host_assets>(ids::OSCAIRN_EXT_ASSETS)
                .or_else(|| self.extension::<oscairn_host_assets>(ids::OSCAIRN_EXT_ASSETS_DRAFT_4))
                .or_else(|| self.extension::<oscairn_host_assets>(ids::OSCAIRN_EXT_ASSETS_DRAFT_3));
            assets.and_then(|assets| assets.resolve).ok_or("the host has no asset store")?(
                self.0,
                asset,
                path.as_mut_ptr(),
                path.len() as u32,
                message.as_mut_ptr(),
                message.len() as u32,
            )
        };
        if resolved {
            Ok(string(&path))
        } else {
            Err(string(&message))
        }
    }

    /// Finds an installed library item of `format` (at most `version`) matching `id` (and preferring `sha256` when
    /// given) via `oscairn.assets/draft-5`.
    pub fn find_item(&self, format: &str, version: u32, id: &str, sha256: &str) -> Option<(String, String, PathBuf)> {
        let format_c = CString::new(format).ok()?;
        // SAFETY: `OSCAIRN_EXT_ASSETS` is draft 5, which has `item_count` and `item_get`.
        let assets = unsafe { self.extension::<oscairn_host_assets>(ids::OSCAIRN_EXT_ASSETS) }?;
        let (count_fn, get_fn) = (assets.item_count?, assets.item_get?);
        let count = unsafe { count_fn(self.0, format_c.as_ptr(), version) }.min(OSCAIRN_ITEMS_MAX);
        let mut fallback = None;
        for index in 0..count {
            let mut item = oscairn_item::default();
            // SAFETY: `item` is a valid out-pointer for `item_get`.
            if !unsafe { get_fn(self.0, index, &mut item) } {
                continue;
            }
            let item_id = string(&item.id);
            if item_id != id {
                continue;
            }
            let item_sha = string(&item.sha256);
            let path = fixed_path(&item.path);
            if path.as_os_str().is_empty() {
                continue;
            }
            if !sha256.is_empty() && item_sha == sha256 {
                return Some((item_id, item_sha, path));
            }
            if fallback.is_none() {
                fallback = Some((item_id, item_sha, path));
            }
        }
        fallback
    }
}

/// A filesystem path from a NUL-terminated buffer.
pub fn fixed_path(buffer: &[c_char]) -> PathBuf {
    let bytes: Vec<u8> = buffer.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(&bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// The text of a NUL-terminated buffer.
pub fn string(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Copies `text`, cut to what fits, into a NUL-terminated buffer.
pub fn copy_text(buffer: &mut [c_char], text: &str) {
    if let Some(room) = buffer.len().checked_sub(1) {
        let length = text.len().min(room);
        for (to, from) in buffer.iter_mut().zip(&text.as_bytes()[..length]) {
            *to = *from as c_char;
        }
        buffer[length] = 0;
    }
}

/// A CLAP event: a `repr(C)` struct that starts with its header.
///
/// # Safety
/// As it says, and `TYPES` are the core event types that have this struct.
pub unsafe trait Event: Copy {
    const TYPES: &'static [clap_event_type];
    fn header_mut(&mut self) -> &mut clap_event_header;
}
macro_rules! event {
    ($($event:ident: $($type_:ident)*;)*) => {$(
        // SAFETY: as CLAP's events.h has them.
        unsafe impl Event for $event {
            const TYPES: &'static [clap_event_type] = &[$($type_),*];
            fn header_mut(&mut self) -> &mut clap_event_header {
                &mut self.header
            }
        }
    )*};
}
event! {
    clap_event_note: CLAP_EVENT_NOTE_ON CLAP_EVENT_NOTE_OFF CLAP_EVENT_NOTE_CHOKE CLAP_EVENT_NOTE_END;
    clap_event_note_expression: CLAP_EVENT_NOTE_EXPRESSION;
    clap_event_param_value: CLAP_EVENT_PARAM_VALUE;
    clap_event_midi: CLAP_EVENT_MIDI;
    clap_event_midi_sysex: CLAP_EVENT_MIDI_SYSEX;
}

/// An event of the host, valid during the call it came with.
#[derive(Clone, Copy)]
pub struct InputEvent<'a> {
    /// Of the whole event, which may be longer than its header.
    event: *const clap_event_header,
    call: PhantomData<&'a clap_event_header>,
}

impl<'a> InputEvent<'a> {
    fn header(&self) -> &'a clap_event_header {
        // SAFETY: a valid event (`events`).
        unsafe { &*self.event }
    }

    pub fn time(&self) -> u32 {
        self.header().time
    }

    /// The event as a core event of type `T`.
    pub fn core<T: Event>(&self) -> Option<&'a T> {
        let is = self.header().space_id == CLAP_CORE_EVENT_SPACE_ID && T::TYPES.contains(&self.header().type_);
        // SAFETY: a core event of these types is a `T`.
        is.then(|| unsafe { self.whole() }).flatten()
    }

    /// The event as `T`, if it is this event of an event space the host has.
    ///
    /// # Safety
    /// `T` is the `repr(C)` struct of that event.
    pub unsafe fn custom<T>(&self, space: Option<u16>, event: u32) -> Option<&'a T> {
        let is = Some(self.header().space_id) == space && u32::from(self.header().type_) == event;
        // SAFETY: the caller's.
        is.then(|| unsafe { self.whole() }).flatten()
    }

    /// # Safety
    /// The event is a `T`, or shorter.
    unsafe fn whole<T>(&self) -> Option<&'a T> {
        // SAFETY: the event has `size` bytes, enough for a `T`.
        (self.header().size as usize >= mem::size_of::<T>()).then(|| unsafe { &*self.event.cast::<T>() })
    }
}

/// The events of a host's input list; none for a null one.
///
/// # Safety
/// `list` is null or valid, with its events, for `'a`.
pub unsafe fn events<'a>(list: *const clap_input_events) -> impl Iterator<Item = InputEvent<'a>> {
    // SAFETY: the caller's.
    let calls = unsafe { list.as_ref() }.and_then(|l| Some((l.size?, l.get?)));
    calls.into_iter().flat_map(move |(size, get)| {
        // SAFETY: the list is valid, and `get` gives a valid event or null for an index below its size.
        unsafe {
            (0..size(list))
                .map(move |i| get(list, i))
                .filter(|e| !e.is_null())
                .map(|event| InputEvent { event, call: PhantomData })
        }
    })
}

/// The host's output list during a process call; a null one takes nothing.
#[derive(Clone, Copy)]
pub struct Out(*const clap_output_events);

impl Out {
    /// # Safety
    /// `list` is null or valid as long as this value is used.
    pub unsafe fn new(list: *const clap_output_events) -> Self {
        Self(list)
    }

    /// Sends an event; false when the host refuses it.
    pub fn push_event<T: Event>(&self, event: &T) -> bool {
        // SAFETY: the list is valid (`new`), and an `Event` starts with its header.
        unsafe {
            let push = self.0.as_ref().and_then(|l| l.try_push);
            push.is_some_and(|push| push(self.0, std::ptr::from_ref(event).cast()))
        }
    }
}

/// The header of an event the plugin sends.
pub fn header<T: Event>(time: u32, type_: clap_event_type) -> clap_event_header {
    clap_event_header { size: mem::size_of::<T>() as u32, time, space_id: CLAP_CORE_EVENT_SPACE_ID, type_, flags: 0 }
}

/// A copy of a host's event to send on at `time` as a `type_`.
pub fn forwarded<T: Event>(event: &T, time: u32, type_: clap_event_type) -> T {
    let mut event = *event;
    let flags = event.header_mut().flags;
    *event.header_mut() = clap_event_header { flags, ..header::<T>(time, type_) };
    event
}

pub fn note_event(
    time: u32,
    type_: clap_event_type,
    id: i32,
    channel: i16,
    key: i16,
    velocity: f64,
) -> clap_event_note {
    let header = header::<clap_event_note>(time, type_);
    clap_event_note { header, note_id: id, port_index: 0, channel, key, velocity }
}

fn midi_event(time: u32, data: [u8; 3]) -> clap_event_midi {
    clap_event_midi { header: header::<clap_event_midi>(time, CLAP_EVENT_MIDI), port_index: 0, data }
}

impl Sink for Out {
    fn push(&mut self, o: &Output) -> bool {
        let channel = i16::from(o.channel);
        match o.kind {
            OutputKind::NoteOn { key, velocity, id, .. } => {
                let velocity = f64::from(velocity) / 65535.0;
                self.push_event(&note_event(o.frame, CLAP_EVENT_NOTE_ON, id, channel, key.into(), velocity))
            }
            OutputKind::NoteOff { key, id, .. } => {
                self.push_event(&note_event(o.frame, CLAP_EVENT_NOTE_OFF, id, channel, key.into(), 0.0))
            }
            OutputKind::Control { number, value } => {
                self.push_event(&midi_event(o.frame, [0xB0 | o.channel, number, value]))
            }
            OutputKind::Bend(bend) => {
                let bend = i32::from(bend) + 8192;
                self.push_event(&midi_event(o.frame, [0xE0 | o.channel, (bend & 127) as u8, (bend >> 7) as u8]))
            }
            OutputKind::Pressure(value) => self.push_event(&midi_event(o.frame, [0xD0 | o.channel, value, 0])),
        }
    }
}
