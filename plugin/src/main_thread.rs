// SPDX-License-Identifier: MIT
//! The main thread: phrase texts, their library assets, and the saved state.

use crate::host::string;
use crate::models::{self, ModelEntry};
use crate::params::{id, PARAMS};
use crate::plugin::{recording, Plugin};
use arp_core::model::ArpModel;
use arp_core::phrase::Phrase;
use arp_core::player::SLOTS;
use arp_core::record::{recorded_phrase, Convert};
use oscairn_clap_sys::oscairn_asset_ref;
use std::ffi::c_char;
use std::fs::File;
use std::io::{self, Read};
use std::sync::atomic::Ordering;

const HEADER: &[u8] = b"oscairn-arpeggiator 1\n";
const MAX_STATE: u64 = 64 << 20;
const MAX_PHRASE_FILE: u64 = 16 << 20;

#[derive(Default)]
pub struct Main {
    /// The text form of each slot's phrase; empty: none.
    texts: [Vec<u8>; SLOTS],
    /// The library asset each slot came from.
    assets: [Option<oscairn_asset_ref>; SLOTS],
    /// The chosen model item's id (empty for the built-in default model).
    model_id: String,
    /// The chosen model item's SHA-256 hex digest (empty if not given).
    model_sha256: String,
}

fn same_asset(a: &oscairn_asset_ref, b: &oscairn_asset_ref) -> bool {
    (a.library, a.path, a.sha256) == (b.library, b.path, b.sha256)
}

impl Main {
    /// The assets, each once: slots may share one.
    pub fn assets(&self) -> impl Iterator<Item = &oscairn_asset_ref> {
        self.assets.iter().enumerate().filter_map(|(slot, asset)| {
            let asset = asset.as_ref()?;
            let repeats = self.assets[..slot].iter().flatten().any(|earlier| same_asset(earlier, asset));
            (!repeats).then_some(asset)
        })
    }
}

/// The start of a phrase file; `None` when it cannot be read.
fn read_file(path: &str) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path).ok()?.take(MAX_PHRASE_FILE).read_to_end(&mut data).ok()?;
    Some(data)
}

impl Plugin {
    /// Parses a text into a slot's phrase and queues it for the audio thread; a text that does not parse changes
    /// nothing.
    fn install(&self, slot: usize, text: &[u8]) -> bool {
        let mut phrase = Box::<Phrase>::default();
        if let Err(error) = phrase.parse_from(text) {
            self.host.warn(&error.to_string());
            return false;
        }
        let mut main = self.main.borrow_mut();
        main.texts[slot] = text.to_vec();
        main.assets[slot] = None; // a new phrase no longer is the asset
        self.slots[slot].pending.swap(Some(phrase));
        true
    }

    /// Loads a phrase file into the selected slot.
    pub fn load_phrase(&self, path: &str) -> bool {
        read_file(path).is_some_and(|text| self.install(self.values.get(id::SLOT) as usize, &text))
    }

    /// The host finds a slot's asset and it replaces the embedded copy; when it cannot, the embedded copy plays on
    /// (the asset is optional). The reference is kept either way, for the next save.
    fn use_asset(&self, slot: usize, mut asset: oscairn_asset_ref) {
        let loaded = self.host.resolve(&mut asset).and_then(|path| {
            let loads = read_file(&path).is_some_and(|text| self.install(slot, &text));
            loads.then_some(()).ok_or_else(|| format!("{path} does not load"))
        });
        if let Err(why) = loaded {
            let path = string(&asset.path);
            let slot = slot + 1;
            self.host.warn(&format!("slot {slot}: phrase {path} unavailable ({why}); playing the copy in the state"));
        }
        self.main.borrow_mut().assets[slot] = Some(asset);
    }

    fn free_retired(&self) {
        for slot in &self.slots {
            slot.retired.swap(None);
        }
        self.model.retired.swap(None);
    }

    /// Installs a chosen model item (or resets to the built-in default when `None`) and queues it for the audio thread.
    pub fn set_model_entry(&self, entry: Option<ModelEntry>) {
        let mut main = self.main.borrow_mut();
        match entry {
            Some(entry) => {
                main.model_id = entry.id;
                main.model_sha256 = entry.sha256;
                self.model.pending.swap(Some(Box::new(entry.model)));
            }
            None => {
                let was_custom = !main.model_id.is_empty();
                main.model_id.clear();
                main.model_sha256.clear();
                if was_custom {
                    self.model.pending.swap(Some(Box::new(ArpModel::built_in())));
                }
            }
        }
    }

    /// The chosen model item's `(id, sha256)`; both empty for the built-in default.
    pub fn chosen_model(&self) -> (String, String) {
        let main = self.main.borrow();
        (main.model_id.clone(), main.model_sha256.clone())
    }

    pub fn on_main_thread(&self) {
        self.free_retired();
        if self.recording.load(Ordering::Acquire) == recording::DONE {
            let convert =
                [Convert::Fixed, Convert::Relative, Convert::Chord][self.values.get(id::RECORD_CONVERT) as usize];
            // SAFETY: a finished recording is the main thread's.
            let recorder = unsafe { &*self.recorder.get() };
            if !recorder.notes().is_empty() {
                let text = recorded_phrase(recorder.notes(), recorder.length(), convert, "Recorded");
                self.install(self.values.get(id::SLOT) as usize, text.as_bytes());
            }
            self.recording.store(recording::OFF, Ordering::Release);
        }
        if let Some((slot, text)) = self.inbox.take() {
            self.install(slot, &text);
        }
    }

    /// The state: a text header, the parameters, optional custom model reference, then each slot's asset and phrase
    /// text with its byte count.
    pub fn save(&self) -> Vec<u8> {
        let mut out = HEADER.to_vec();
        for id in 1..=PARAMS.len() as u32 {
            out.extend(format!("param {id} {}\n", self.values.get(id)).bytes());
        }
        let main = self.main.borrow();
        if !main.model_id.is_empty() {
            let hash = if main.model_sha256.is_empty() { "-" } else { &main.model_sha256 };
            out.extend(format!("model {} {hash}\n", main.model_id).bytes());
        }
        for (slot, (text, asset)) in main.texts.iter().zip(&main.assets).enumerate() {
            if let Some(asset) = asset {
                let hash = string(&asset.sha256);
                let hash = if hash.is_empty() { "-" } else { &hash };
                out.extend(format!("asset {slot} {} {hash} ", string(&asset.library)).bytes());
                out.extend(asset.path.iter().take_while(|&&c| c != 0).map(|&c| c as u8));
                out.push(b'\n');
            }
            if !text.is_empty() {
                out.extend(format!("slot {slot} {}\n", text.len()).bytes());
                out.extend(text);
                out.push(b'\n');
            }
        }
        out
    }

    pub fn load(&self, stream: impl Read) -> io::Result<()> {
        let mut data = Vec::new();
        stream.take(MAX_STATE + 1).read_to_end(&mut data)?;
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        if data.len() as u64 > MAX_STATE {
            return Err(invalid());
        }
        self.load_text(&data).ok_or_else(invalid)
    }

    /// `None` when the state is not valid; what comes before the error is loaded.
    fn load_text(&self, data: &[u8]) -> Option<()> {
        let mut rest = data.strip_prefix(HEADER)?;
        // Hand-overs from before the load belong to the state it replaces: a replaced phrase not yet freed would hold
        // the new one back a block, and a pushed phrase or a finished recording would land on the new state.
        self.free_retired();
        self.inbox.take();
        self.end_recording(recording::DONE);

        let mut has_text = [false; SLOTS];
        let mut assets = [None; SLOTS];
        let mut model_ref: Option<(String, String)> = None;
        while !rest.is_empty() {
            let end = rest.iter().position(|&b| b == b'\n')?;
            let line = &rest[..end];
            rest = &rest[end + 1..];
            if let Some([id, value]) = numbers(line, "param") {
                if let Ok(id) = u32::try_from(id) {
                    self.values.set(id, value as f64);
                }
            } else if let Some(spec) = line.strip_prefix(b"model ") {
                model_ref = Some(parse_model_ref(spec)?);
            } else if let Some([slot, length]) = numbers(line, "slot") {
                let slot = slot_index(slot)?;
                let text = rest.get(..usize::try_from(length).ok()?)?;
                if !self.install(slot, text) {
                    return None;
                }
                has_text[slot] = true;
                rest = rest.get(text.len() + 1..).unwrap_or_default();
            } else if let Some(asset) = line.strip_prefix(b"asset ") {
                let (slot, asset) = parse_asset(asset)?;
                assets[slot] = Some(asset);
            } else if !line.is_empty() {
                return None;
            }
        }
        match model_ref {
            None => self.set_model_entry(None),
            Some((id, _)) if models::is_built_in(&id) => self.set_model_entry(None),
            Some((id, sha256)) => self.load_model_ref(id, sha256),
        }
        for (slot, asset) in assets.into_iter().enumerate() {
            if !has_text[slot] {
                self.clear_slot(slot);
            }
            self.main.borrow_mut().assets[slot] = None;
            if let Some(asset) = asset {
                self.use_asset(slot, asset);
            }
        }
        Some(())
    }

    fn clear_slot(&self, slot: usize) {
        if !std::mem::take(&mut self.main.borrow_mut().texts[slot]).is_empty() {
            // An empty phrase stands for none; the audio thread swaps it in like any other.
            self.slots[slot].pending.swap(Some(Box::default()));
        }
    }

    /// Resolves a saved `model <id> <sha256>` reference through the host's installed library items; falls back to the
    /// built-in model if unavailable while keeping the reference for the next save.
    fn load_model_ref(&self, id: String, sha256: String) {
        if let Some((item_id, item_sha, path)) = self.host.find_item(models::FORMAT, models::VERSION, &id, &sha256) {
            match models::read_item(&path, &item_id, &item_sha) {
                Ok(entry) => {
                    self.set_model_entry(Some(entry));
                    return;
                }
                Err(why) => {
                    self.host.warn(&format!("model {id} failed to load ({why}); using built-in default"));
                }
            }
        } else {
            self.host.warn(&format!("model {id} unavailable; using built-in default"));
        }
        let mut main = self.main.borrow_mut();
        main.model_id = id;
        main.model_sha256 = sha256;
        self.model.pending.swap(Some(Box::new(ArpModel::built_in())));
    }
}

/// The rest of a `model` line: `ID SHA256`, with `-` for a hash not known.
fn parse_model_ref(mut line: &[u8]) -> Option<(String, String)> {
    let id = std::str::from_utf8(word(&mut line)).ok()?;
    if !models::is_built_in(id) && !models::valid_id(id) {
        return None;
    }
    let hash = match word(&mut line) {
        b"" | b"-" => String::new(),
        h => {
            let s = std::str::from_utf8(h).ok()?;
            if !models::valid_sha256(s) {
                return None;
            }
            s.to_owned()
        }
    };
    Some((id.to_owned(), hash))
}

fn slot_index(slot: i64) -> Option<usize> {
    usize::try_from(slot).ok().filter(|&slot| slot < SLOTS)
}

/// Takes the next word, after white space.
fn word<'a>(line: &mut &'a [u8]) -> &'a [u8] {
    let text = line.trim_ascii_start();
    let end = text.iter().position(u8::is_ascii_whitespace).unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    *line = rest;
    word
}

/// Takes the whole number the line goes on with, after white space.
fn number(line: &mut &[u8]) -> Option<i64> {
    let text = line.trim_ascii_start();
    let digits = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    let end = text[digits..].iter().position(|b| !b.is_ascii_digit()).map_or(text.len(), |n| digits + n);
    let number = std::str::from_utf8(&text[..end]).ok()?.parse().ok()?;
    *line = &text[end..];
    Some(number)
}

/// The two numbers after `keyword`; what follows them does not count.
fn numbers(line: &[u8], keyword: &str) -> Option<[i64; 2]> {
    let mut line = line.strip_prefix(keyword.as_bytes())?;
    Some([number(&mut line)?, number(&mut line)?])
}

/// The rest of an asset line: `SLOT LIBRARY SHA256 PATH`, with `-` for a hash not known.
fn parse_asset(mut line: &[u8]) -> Option<(usize, oscairn_asset_ref)> {
    let mut asset = oscairn_asset_ref::default();
    let slot = slot_index(number(&mut line)?)?;
    set(&mut asset.library, word(&mut line))?;
    match word(&mut line) {
        b"-" => {}
        hash if hash.len() == 64 => set(&mut asset.sha256, hash)?,
        _ => return None,
    }
    let path = line.trim_ascii_start();
    set(&mut asset.path, path)?;
    (asset.library[0] != 0).then_some((slot, asset))
}

/// Puts a text in a field that starts as zeros; `None` when it does not fit with its NUL.
fn set(field: &mut [c_char], text: &[u8]) -> Option<()> {
    (text.len() < field.len()).then(|| field.iter_mut().zip(text).for_each(|(to, &from)| *to = from as c_char))
}
