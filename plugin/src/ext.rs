// SPDX-License-Identifier: MIT
//! The plugin's CLAP extensions. The host calls them with a plugin it created and has not destroyed, on the thread
//! CLAP names, with pointers that are valid during the call: that is what each `SAFETY` below stands on.

use crate::host::{copy_text, events};
use crate::params::{index_of, PARAMS};
use crate::plugin::Plugin;
use oscairn_clap_sys::{clap_sys, ids, oscairn_asset_ref, oscairn_plugin_asset_dependencies};

use clap_sys::events::{clap_event_param_value, clap_input_events, clap_output_events};
use clap_sys::ext::audio_ports::{clap_audio_port_info, clap_plugin_audio_ports, CLAP_EXT_AUDIO_PORTS};
use clap_sys::ext::note_ports::*;
use clap_sys::ext::params::*;
use clap_sys::ext::preset_load::{clap_plugin_preset_load, CLAP_EXT_PRESET_LOAD};
use clap_sys::ext::state::{clap_plugin_state, CLAP_EXT_STATE};
use clap_sys::factory::preset_discovery::CLAP_PRESET_DISCOVERY_LOCATION_FILE;
use clap_sys::plugin::clap_plugin;
use clap_sys::stream::{clap_istream, clap_ostream};
use std::ffi::{c_char, c_void, CStr};
use std::io::{self, Read, Write};
use std::ptr;

pub fn find(id: &CStr) -> *const c_void {
    let table = |table: &'static dyn std::any::Any| ptr::from_ref(table).cast();
    if id == CLAP_EXT_AUDIO_PORTS {
        table(&AUDIO_PORTS)
    } else if id == CLAP_EXT_NOTE_PORTS {
        table(&NOTE_PORTS)
    } else if id == CLAP_EXT_PARAMS {
        table(&PARAMETERS)
    } else if id == CLAP_EXT_STATE {
        table(&STATE)
    } else if id == CLAP_EXT_PRESET_LOAD {
        table(&PRESET_LOAD)
    } else if id == ids::OSCAIRN_EXT_ASSET_DEPENDENCIES {
        table(&ASSET_DEPENDENCIES)
    } else {
        ptr::null()
    }
}

static AUDIO_PORTS: clap_plugin_audio_ports =
    clap_plugin_audio_ports { count: Some(audio_port_count), get: Some(audio_port) };

unsafe extern "C" fn audio_port_count(_: *const clap_plugin, _: bool) -> u32 {
    0
}

unsafe extern "C" fn audio_port(_: *const clap_plugin, _: u32, _: bool, _: *mut clap_audio_port_info) -> bool {
    false
}

static NOTE_PORTS: clap_plugin_note_ports =
    clap_plugin_note_ports { count: Some(note_port_count), get: Some(note_port) };

unsafe extern "C" fn note_port_count(_: *const clap_plugin, _: bool) -> u32 {
    1
}

unsafe extern "C" fn note_port(_: *const clap_plugin, index: u32, input: bool, info: *mut clap_note_port_info) -> bool {
    if index != 0 {
        return false;
    }
    let mut port = clap_note_port_info {
        id: 0,
        supported_dialects: CLAP_NOTE_DIALECT_CLAP | CLAP_NOTE_DIALECT_MIDI,
        preferred_dialect: CLAP_NOTE_DIALECT_CLAP,
        name: [0; 256],
    };
    copy_text(&mut port.name, if input { "Notes In" } else { "Notes Out" });
    // SAFETY: a valid pointer to write to.
    unsafe { info.write(port) };
    true
}

static PARAMETERS: clap_plugin_params = clap_plugin_params {
    count: Some(param_count),
    get_info: Some(param_info),
    get_value: Some(param_value),
    value_to_text: Some(value_to_text),
    text_to_value: Some(text_to_value),
    flush: Some(flush),
};

unsafe extern "C" fn param_count(_: *const clap_plugin) -> u32 {
    PARAMS.len() as u32
}

unsafe extern "C" fn param_info(_: *const clap_plugin, index: u32, info: *mut clap_param_info) -> bool {
    let Some(param) = PARAMS.get(index as usize) else { return false };
    let named = if param.is_enum() { CLAP_PARAM_IS_ENUM } else { 0 };
    let mut out = clap_param_info {
        id: index + 1,
        flags: CLAP_PARAM_IS_AUTOMATABLE | CLAP_PARAM_IS_STEPPED | named,
        cookie: ptr::null_mut(),
        name: [0; 256],
        module: [0; 1024],
        min_value: param.min.into(),
        max_value: param.max.into(),
        default_value: param.default.into(),
    };
    copy_text(&mut out.name, param.name);
    copy_text(&mut out.module, param.module);
    // SAFETY: a valid pointer to write to.
    unsafe { info.write(out) };
    true
}

unsafe extern "C" fn param_value(plugin: *const clap_plugin, id: u32, value: *mut f64) -> bool {
    let known = index_of(id).is_some();
    if known {
        // SAFETY: a live plugin and a valid pointer to write to.
        unsafe { value.write(Plugin::of(plugin).values.get(id).into()) };
    }
    known
}

unsafe extern "C" fn value_to_text(_: *const clap_plugin, id: u32, value: f64, out: *mut c_char, size: u32) -> bool {
    let Some(index) = index_of(id) else { return false };
    if !out.is_null() {
        // SAFETY: the buffer has `size` bytes; any bytes are valid characters.
        let out = unsafe { std::slice::from_raw_parts_mut(out, size as usize) };
        copy_text(out, &PARAMS[index].value_to_text(value));
    }
    true
}

unsafe extern "C" fn text_to_value(_: *const clap_plugin, id: u32, text: *const c_char, value: *mut f64) -> bool {
    let Some(index) = index_of(id).filter(|_| !text.is_null()) else { return false };
    // SAFETY: a NUL-terminated text.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let parsed = PARAMS[index].text_to_value(&text);
    if let Some(parsed) = parsed {
        // SAFETY: a valid pointer to write to.
        unsafe { value.write(parsed) };
    }
    parsed.is_some()
}

unsafe extern "C" fn flush(plugin: *const clap_plugin, input: *const clap_input_events, _: *const clap_output_events) {
    // SAFETY: a live plugin; the events are valid during the call.
    unsafe {
        let plugin = Plugin::of(plugin);
        for value in events(input).filter_map(|e| e.core::<clap_event_param_value>()) {
            plugin.values.set(value.param_id, value.value);
        }
    }
}

static STATE: clap_plugin_state = clap_plugin_state { save: Some(save), load: Some(load) };

struct Stream<'a, T>(&'a T);

impl Write for Stream<'_, clap_ostream> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let write = self.0.write.ok_or(io::ErrorKind::Unsupported)?;
        // SAFETY: a valid stream, and `data` has the bytes the host is told.
        let written = unsafe { write(self.0, data.as_ptr().cast(), data.len() as u64) };
        usize::try_from(written).map_err(|_| io::ErrorKind::Other.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Stream<'_, clap_istream> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.0.read.ok_or(io::ErrorKind::Unsupported)?;
        // SAFETY: a valid stream, and `buffer` has room for the bytes the host is told.
        let count = unsafe { read(self.0, buffer.as_mut_ptr().cast(), buffer.len() as u64) };
        usize::try_from(count).map_err(|_| io::ErrorKind::Other.into())
    }
}

unsafe extern "C" fn save(plugin: *const clap_plugin, stream: *const clap_ostream) -> bool {
    // SAFETY: a live plugin and a valid stream.
    let (plugin, stream) = unsafe { (Plugin::of(plugin), stream.as_ref()) };
    stream.is_some_and(|s| Stream(s).write_all(&plugin.save()).is_ok())
}

unsafe extern "C" fn load(plugin: *const clap_plugin, stream: *const clap_istream) -> bool {
    // SAFETY: a live plugin and a valid stream.
    let (plugin, stream) = unsafe { (Plugin::of(plugin), stream.as_ref()) };
    stream.is_some_and(|s| plugin.load(Stream(s)).is_ok())
}

/// Loading a phrase file through the host's preset-load puts it in the selected slot.
static PRESET_LOAD: clap_plugin_preset_load = clap_plugin_preset_load { from_location: Some(preset_load) };

unsafe extern "C" fn preset_load(
    plugin: *const clap_plugin,
    kind: u32,
    location: *const c_char,
    _: *const c_char,
) -> bool {
    if kind != CLAP_PRESET_DISCOVERY_LOCATION_FILE || location.is_null() {
        return false;
    }
    // SAFETY: a live plugin and a NUL-terminated path.
    let (plugin, path) = unsafe { (Plugin::of(plugin), CStr::from_ptr(location)) };
    path.to_str().is_ok_and(|path| plugin.load_phrase(path))
}

/// Each slot's library asset, declared optional: the state embeds the phrase, so a host loads the plugin with the
/// asset missing and the embedded copy plays (oscairn.asset-dependencies draft 2).
static ASSET_DEPENDENCIES: oscairn_plugin_asset_dependencies =
    oscairn_plugin_asset_dependencies { count: Some(asset_count), get: Some(asset), optional: Some(asset_optional) };

unsafe extern "C" fn asset_count(plugin: *const clap_plugin) -> u32 {
    // SAFETY: a live plugin.
    unsafe { Plugin::of(plugin) }.main.borrow().assets().count() as u32
}

unsafe extern "C" fn asset(plugin: *const clap_plugin, index: u32, out: *mut oscairn_asset_ref) -> bool {
    // SAFETY: a live plugin.
    let main = unsafe { Plugin::of(plugin) }.main.borrow();
    let asset = main.assets().nth(index as usize).filter(|_| !out.is_null());
    if let Some(asset) = asset {
        // SAFETY: a valid pointer to write to.
        unsafe { out.write(*asset) };
    }
    asset.is_some()
}

unsafe extern "C" fn asset_optional(plugin: *const clap_plugin, index: u32) -> bool {
    // SAFETY: a live plugin.
    index < unsafe { asset_count(plugin) }
}
