// SPDX-License-Identifier: MIT
//! The arpeggiator as a CLAP note effect: one note input, one note output, no audio.

mod audio;
mod ext;
mod host;
mod json;
mod main_thread;
mod models;
mod params;
mod plugin;

use oscairn_clap_sys::clap_sys;

use clap_sys::entry::clap_plugin_entry;
use clap_sys::factory::plugin_factory::{clap_plugin_factory, CLAP_PLUGIN_FACTORY_ID};
use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::plugin_features::CLAP_PLUGIN_FEATURE_NOTE_EFFECT;
use clap_sys::version::clap_version;
use std::ffi::{c_char, c_void, CStr};
use std::ptr;

pub const PLUGIN_ID: &CStr = c"org.oscairn.arpeggiator";
pub const PLUGIN_NAME: &CStr = c"Oscairn Arpeggiator";

/// The CLAP version the plugin is written against (tools/release/release.conf names it too).
const CLAP_VERSION: clap_version = clap_version { major: 1, minor: 2, revision: 10 };

const VERSION: &CStr = match CStr::from_bytes_with_nul(concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes()) {
    Ok(version) => version,
    Err(_) => panic!("a version with a NUL"),
};

struct Features([*const c_char; 2]);
// SAFETY: pointers to string constants.
unsafe impl Sync for Features {}
static FEATURES: Features = Features([CLAP_PLUGIN_FEATURE_NOTE_EFFECT.as_ptr(), ptr::null()]);

static DESCRIPTOR: clap_plugin_descriptor = clap_plugin_descriptor {
    clap_version: CLAP_VERSION,
    id: PLUGIN_ID.as_ptr(),
    name: PLUGIN_NAME.as_ptr(),
    vendor: c"Oscairn".as_ptr(),
    url: c"https://github.com/oscairn/arpeggiator".as_ptr(),
    manual_url: c"".as_ptr(),
    support_url: c"".as_ptr(),
    version: VERSION.as_ptr(),
    description: c"Phrase-based arpeggiator".as_ptr(),
    features: FEATURES.0.as_ptr(),
};

static FACTORY: clap_plugin_factory = clap_plugin_factory {
    get_plugin_count: Some(plugin_count),
    get_plugin_descriptor: Some(plugin_descriptor),
    create_plugin: Some(create_plugin),
};

unsafe extern "C" fn plugin_count(_: *const clap_plugin_factory) -> u32 {
    1
}

unsafe extern "C" fn plugin_descriptor(_: *const clap_plugin_factory, index: u32) -> *const clap_plugin_descriptor {
    if index == 0 {
        &DESCRIPTOR
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn create_plugin(
    _: *const clap_plugin_factory,
    host: *const clap_host,
    id: *const c_char,
) -> *const clap_plugin {
    // SAFETY: the host passes a NUL-terminated id, and a host that outlives the plugin.
    unsafe {
        if id.is_null() || CStr::from_ptr(id) != PLUGIN_ID {
            return ptr::null();
        }
        plugin::Plugin::create(&DESCRIPTOR, host)
    }
}

unsafe extern "C" fn entry_init(_: *const c_char) -> bool {
    true
}

unsafe extern "C" fn entry_deinit() {}

unsafe extern "C" fn entry_factory(id: *const c_char) -> *const c_void {
    // SAFETY: the host passes a NUL-terminated id.
    if !id.is_null() && unsafe { CStr::from_ptr(id) } == CLAP_PLUGIN_FACTORY_ID {
        ptr::from_ref(&FACTORY).cast()
    } else {
        ptr::null()
    }
}

#[no_mangle]
#[allow(non_upper_case_globals)]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry {
    clap_version: CLAP_VERSION,
    init: Some(entry_init),
    deinit: Some(entry_deinit),
    get_factory: Some(entry_factory),
};
