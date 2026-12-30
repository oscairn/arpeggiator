// SPDX-License-Identifier: MIT
//! A plugin instance: what its threads share, and the CLAP calls that reach each thread's part.
//!
//! The audio thread owns the player ([`Audio`]), the main thread the phrase texts ([`Main`]) and all allocation. A new
//! phrase reaches the audio thread through its slot's `pending` pointer; the one it replaces comes back through
//! `retired` and is freed on the main thread.

use crate::audio::Audio;
use crate::ext;
use crate::host::Host;
use crate::main_thread::Main;
use crate::params::Values;
use arp_core::model::ArpModel;
use arp_core::phrase::Phrase;
use arp_core::player::SLOTS;
use arp_core::record::Recorder;
use oscairn_clap_sys::clap_sys;

use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::{clap_process, clap_process_status, CLAP_PROCESS_ERROR};
use std::cell::{RefCell, UnsafeCell};
use std::ffi::{c_char, c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU8, AtomicUsize, Ordering};

/// A boxed value handed from one thread to another, or none.
pub struct HandOver<T>(AtomicPtr<T>);

impl<T> Default for HandOver<T> {
    fn default() -> Self {
        Self(AtomicPtr::new(ptr::null_mut()))
    }
}

impl<T> HandOver<T> {
    /// Hands `value` over and returns the one still waiting.
    pub fn swap(&self, value: Option<Box<T>>) -> Option<Box<T>> {
        let old = self.0.swap(value.map_or(ptr::null_mut(), Box::into_raw), Ordering::AcqRel);
        // SAFETY: a pointer in here came from `into_raw` above, and the swap took it out.
        (!old.is_null()).then(|| unsafe { Box::from_raw(old) })
    }

    pub fn is_empty(&self) -> bool {
        self.0.load(Ordering::Acquire).is_null()
    }
}

impl<T> Drop for HandOver<T> {
    fn drop(&mut self) {
        self.swap(None);
    }
}

/// A slot's phrases between the threads.
#[derive(Default)]
pub struct Slot {
    /// To the audio thread.
    pub pending: HandOver<Phrase>,
    /// To the main thread, to be freed.
    pub retired: HandOver<Phrase>,
}

/// The active arpeggiator model handed between the threads.
#[derive(Default)]
pub struct ModelSlot {
    /// To the audio thread.
    pub pending: HandOver<ArpModel>,
    /// To the main thread, to be freed.
    pub retired: HandOver<ArpModel>,
}

/// Record mode's state, which says whose the recorder is.
pub mod recording {
    /// The audio thread's, which may arm it.
    pub const OFF: u8 = 0;
    /// The audio thread's, which captures.
    pub const ON: u8 = 1;
    /// The main thread's, which makes the phrase.
    pub const DONE: u8 = 2;
}

pub const INBOX_SIZE: usize = 1 << 18;

/// A phrase pushed in on the note input, waiting for the main thread to parse it.
pub struct Inbox {
    text: UnsafeCell<Box<[u8]>>,
    slot: AtomicUsize,
    /// Above 0 the text is the main thread's, until it sets 0 again.
    size: AtomicUsize,
}

impl Inbox {
    /// Audio thread: takes a text of 1 to [`INBOX_SIZE`] bytes; false when the last one still waits.
    pub fn put(&self, slot: usize, text: &[u8]) -> bool {
        if self.size.load(Ordering::Acquire) != 0 {
            return false;
        }
        // SAFETY: with size 0 the text is the audio thread's.
        unsafe { (&mut *self.text.get())[..text.len()].copy_from_slice(text) };
        self.slot.store(slot, Ordering::Relaxed);
        self.size.store(text.len(), Ordering::Release);
        true
    }

    /// Main thread: the waiting text, which leaves the inbox.
    pub fn take(&self) -> Option<(usize, Vec<u8>)> {
        let size = self.size.load(Ordering::Acquire);
        if size == 0 {
            return None;
        }
        // SAFETY: above size 0 the text is the main thread's.
        let text = unsafe { (&*self.text.get())[..size].to_vec() };
        let slot = self.slot.load(Ordering::Relaxed);
        self.size.store(0, Ordering::Release);
        Some((slot, text))
    }
}

pub struct Plugin {
    api: clap_plugin,
    pub host: Host,
    pub values: Values,
    pub slots: [Slot; SLOTS],
    pub model: ModelSlot,
    pub inbox: Inbox,
    /// One of [`recording`].
    pub recording: AtomicU8,
    /// Used by the thread `recording` names.
    pub recorder: UnsafeCell<Recorder>,
    /// Used by the audio thread, and by the main thread while the plugin is not active.
    audio: UnsafeCell<Audio>,
    /// Used by the main thread.
    pub main: RefCell<Main>,
}

impl Plugin {
    /// # Safety
    /// `host` is null or a host that outlives the plugin.
    pub unsafe fn create(desc: &'static clap_plugin_descriptor, host: *const clap_host) -> *const clap_plugin {
        let plugin = Box::into_raw(Box::new(Self {
            api: clap_plugin {
                desc,
                plugin_data: ptr::null_mut(),
                init: Some(init),
                destroy: Some(destroy),
                activate: Some(activate),
                deactivate: Some(reset),
                start_processing: Some(start_processing),
                stop_processing: Some(stop_processing),
                reset: Some(reset),
                process: Some(process),
                get_extension: Some(get_extension),
                on_main_thread: Some(on_main_thread),
            },
            // SAFETY: the caller's.
            host: unsafe { Host::new(host) },
            values: Values::default(),
            slots: Default::default(),
            model: ModelSlot::default(),
            inbox: Inbox {
                text: UnsafeCell::new(vec![0; INBOX_SIZE].into()),
                slot: AtomicUsize::new(0),
                size: AtomicUsize::new(0),
            },
            recording: AtomicU8::new(recording::OFF),
            recorder: UnsafeCell::default(),
            audio: UnsafeCell::default(),
            main: RefCell::default(),
        }));
        // SAFETY: just made, and not shared yet.
        unsafe {
            (*plugin).api.plugin_data = plugin.cast();
            &raw const (*plugin).api
        }
    }

    /// # Safety
    /// `plugin` came from [`Plugin::create`] and is not destroyed during `'a`.
    pub unsafe fn of<'a>(plugin: *const clap_plugin) -> &'a Self {
        // SAFETY: `create` points `plugin_data` at the instance.
        unsafe { &*(*plugin).plugin_data.cast() }
    }

    /// CLAP reset: back to a fresh instance's state at once, except the parameters and phrases (and a finished
    /// recording or a push the main thread already holds). The host ends the notes from before, so nothing is sent
    /// about them.
    ///
    /// # Safety
    /// On the audio thread, or on the main thread while the plugin does not process.
    unsafe fn reset(&self) {
        // SAFETY: the caller's.
        unsafe { (*self.audio.get()).reset() };
        self.end_recording(recording::ON); // Record re-arms from its parameter
    }

    /// Drops the recording if it is at `stage`.
    pub fn end_recording(&self, stage: u8) {
        let _ = self.recording.compare_exchange(stage, recording::OFF, Ordering::AcqRel, Ordering::Relaxed);
    }
}

// The host calls these as CLAP says: with a plugin it created and has not destroyed, on the right thread. That is what
// each `SAFETY` below stands on.

unsafe extern "C" fn init(plugin: *const clap_plugin) -> bool {
    // SAFETY: no other thread knows the plugin yet.
    unsafe {
        let plugin = Plugin::of(plugin);
        (*plugin.audio.get()).find_spaces(&plugin.host);
    }
    true
}

unsafe extern "C" fn destroy(plugin: *const clap_plugin) {
    // SAFETY: `create` made it with `Box::into_raw`, and this is its last call.
    drop(unsafe { Box::from_raw((*plugin).plugin_data.cast::<Plugin>()) });
}

unsafe extern "C" fn activate(plugin: *const clap_plugin, rate: f64, _: u32, _: u32) -> bool {
    if !(rate.is_finite() && (1.0..=1e7).contains(&rate)) {
        return false;
    }
    // SAFETY: the plugin does not process yet.
    unsafe {
        let plugin = Plugin::of(plugin);
        plugin.reset();
        (*plugin.audio.get()).set_rate(rate);
    }
    true
}

unsafe extern "C" fn start_processing(_: *const clap_plugin) -> bool {
    true
}

unsafe extern "C" fn stop_processing(_: *const clap_plugin) {}

/// Also `deactivate`: the host ends every note across a deactivation as it does at a reset.
unsafe extern "C" fn reset(plugin: *const clap_plugin) {
    // SAFETY: on the audio thread, or no longer processing.
    unsafe { Plugin::of(plugin).reset() }
}

unsafe extern "C" fn process(plugin: *const clap_plugin, process: *const clap_process) -> clap_process_status {
    // SAFETY: on the audio thread; `process` is valid during the call.
    unsafe {
        let plugin = Plugin::of(plugin);
        process.as_ref().map_or(CLAP_PROCESS_ERROR, |p| (*plugin.audio.get()).process(plugin, p))
    }
}

unsafe extern "C" fn get_extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
    if id.is_null() {
        return ptr::null();
    }
    // SAFETY: a NUL-terminated id.
    ext::find(unsafe { CStr::from_ptr(id) })
}

unsafe extern "C" fn on_main_thread(plugin: *const clap_plugin) {
    // SAFETY: a live plugin.
    unsafe { Plugin::of(plugin) }.on_main_thread();
}
