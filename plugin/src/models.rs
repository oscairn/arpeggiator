// SPDX-License-Identifier: MIT
//! Arpeggiator model items (RFC 0052): type `org.oscairn.arpeggiator.model`, version 1 (`docs/models.md`).
//!
//! An item is a `<Name>.oarp-model` folder holding `model.json`. Files are untrusted: unknown fields, wrong types,
//! duplicate keys and out-of-range values are refused, never clamped. What a file leaves out keeps the built-in
//! model's values.

use crate::json::{self, Value};
use arp_core::model::{
    ArpModel, GuitarOverride, GuitarShape, GuitarSlot, GuitarVoicing, GUITAR_CHORD_TYPES, MAX_GUITAR_OVERRIDES,
    MAX_GUITAR_SHAPES, MAX_STYLE_CELLS,
};
use arp_core::FixedVec;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The item type and document format.
pub const FORMAT: &str = "org.oscairn.arpeggiator.model";
/// The highest document version this build reads.
pub const VERSION: u32 = 1;
/// The picker name for `oscairn.item-choice/draft-1`.
pub const PICKER: &str = "model";
/// Maximum accepted `model.json` file size (1 MiB).
const MAX_FILE_BYTES: u64 = 1 << 20;

const BUILT_IN_IDS: [&str; 6] =
    ["", "0", "oscairn", "default", "org.oscairn.arpeggiator.oscairn", "org.oscairn.arpeggiator.default"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelEntry {
    /// Empty for the built-in model.
    pub id: String,
    pub name: String,
    /// The item's SHA-256 hex digest when the host gave one.
    pub sha256: String,
    pub model: ArpModel,
}

pub fn is_built_in(id: &str) -> bool {
    BUILT_IN_IDS.contains(&id)
}

pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
}

pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn check_known(fields: &BTreeMap<String, Value>, prefix: &str, allowed: &[&str]) -> Result<(), String> {
    for key in fields.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown field `{prefix}{key}`"));
        }
    }
    Ok(())
}

fn int_in(value: &Value, name: &str, min: i64, max: i64) -> Result<i64, String> {
    let n = value.as_i64().ok_or_else(|| format!("`{name}` is not a whole number"))?;
    if !(min..=max).contains(&n) {
        return Err(format!("`{name}` is {n}: {min} to {max}"));
    }
    Ok(n)
}

fn required_text<'a>(info: &'a BTreeMap<String, Value>, key: &str, max_len: usize) -> Result<&'a str, String> {
    let s = info.get(key).ok_or_else(|| format!("no `info.{key}`"))?;
    let s = s.as_str().ok_or_else(|| format!("`info.{key}` is not a string"))?;
    if s.is_empty() || s.len() > max_len {
        return Err(format!("`info.{key}` must be 1 to {max_len} bytes"));
    }
    Ok(s)
}

fn parse_info(root: &BTreeMap<String, Value>) -> Result<(String, String), String> {
    let info = root.get("info").and_then(Value::as_object).ok_or("missing or invalid `info` object")?;
    let optional_strings = ["description", "color", "revision", "parent", "hash"];
    check_known(
        info,
        "info.",
        &["id", "name", "tags", "origin", "description", "color", "revision", "parent", "hash"],
    )?;
    let id = required_text(info, "id", 64)?;
    if !valid_id(id) {
        return Err(format!("`info.id` \"{id}\" has a character other than A-Z, a-z, 0-9, '.', '-' and '_'"));
    }
    let name = required_text(info, "name", 256)?;
    if name.bytes().any(|c| c.is_ascii_control()) {
        return Err("`info.name` has a control character".into());
    }
    for key in optional_strings {
        if info.get(key).is_some_and(|v| !v.is_string()) {
            return Err(format!("`info.{key}` is not a string"));
        }
    }
    match info.get("tags") {
        None => {}
        Some(Value::Array(tags)) if tags.iter().all(Value::is_string) => {}
        Some(Value::Array(_)) => return Err("`info.tags` entry is not a string".into()),
        Some(_) => return Err("`info.tags` is not an array".into()),
    }
    if info.get("origin").is_some_and(|v| !v.is_null() && !v.is_object()) {
        return Err("`info.origin` must be null or an object".into());
    }
    Ok((id.to_owned(), name.to_owned()))
}

fn parse_style_cells(value: &Value) -> Result<FixedVec<(u32, i8), MAX_STYLE_CELLS>, String> {
    let rows = value.as_array().ok_or("`style_cells` is not an array")?;
    if rows.len() > MAX_STYLE_CELLS {
        return Err(format!("`style_cells` has {} entries (max {MAX_STYLE_CELLS})", rows.len()));
    }
    let mut parsed = Vec::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        let items = row.as_array().ok_or_else(|| format!("`style_cells[{idx}]` is not an array"))?;
        if items.len() != 6 {
            return Err(format!(
                "`style_cells[{idx}]` must have 6 integers [kind, table, source, chord, degree, semitones]"
            ));
        }
        let kind = int_in(&items[0], "style_cells.kind", 0, 1)? as u8;
        let table = int_in(&items[1], "style_cells.table", 0, 10)? as u8;
        let source = int_in(&items[2], "style_cells.source", 0, 34)? as u8;
        let chord = int_in(&items[3], "style_cells.chord", 0, 34)? as u8;
        let degree = int_in(&items[4], "style_cells.degree", 0, 11)? as u8;
        let semitones = int_in(&items[5], "style_cells.semitones", -24, 24)? as i8;
        let key = ArpModel::pack_style_key(kind, table, source, chord, degree)
            .ok_or_else(|| format!("`style_cells[{idx}]` key out of range"))?;
        parsed.push((key, semitones));
    }
    parsed.sort_unstable_by_key(|c| c.0);
    for pair in parsed.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(format!("duplicate `style_cells` key {}", pair[0].0));
        }
    }
    Ok(FixedVec::from_slice(&parsed))
}

fn parse_guitar(value: &Value, guitar: &mut GuitarVoicing) -> Result<(), String> {
    let obj = value.as_object().ok_or("`guitar` is not an object")?;
    check_known(obj, "guitar.", &["key_range", "bass_midi", "pc_map", "root_shape", "shapes", "overrides"])?;

    if let Some(v) = obj.get("key_range") {
        let range = v.as_array().ok_or("`guitar.key_range` is not an array")?;
        if range.len() != 2 {
            return Err("`guitar.key_range` must be [low, high]".into());
        }
        let low = int_in(&range[0], "guitar.key_range[0]", 0, 127)? as u8;
        let high = int_in(&range[1], "guitar.key_range[1]", 0, 127)? as u8;
        if low > high {
            return Err(format!("`guitar.key_range` low ({low}) > high ({high})"));
        }
        guitar.key_low = low;
        guitar.key_high = high;
    }

    if let Some(v) = obj.get("bass_midi") {
        let arr = v.as_array().ok_or("`guitar.bass_midi` is not an array")?;
        if arr.len() != 12 {
            return Err("`guitar.bass_midi` must have 12 entries (roots C..B)".into());
        }
        for (i, item) in arr.iter().enumerate() {
            guitar.bass_midi[i] = int_in(item, "guitar.bass_midi", 0, 127)? as u8;
        }
    }

    if let Some(v) = obj.get("pc_map") {
        let arr = v.as_array().ok_or("`guitar.pc_map` is not an array")?;
        if arr.len() != 12 {
            return Err("`guitar.pc_map` must have 12 entries (pitch classes 0..11)".into());
        }
        for (i, item) in arr.iter().enumerate() {
            let pair = item.as_array().ok_or("`guitar.pc_map` entry is not [slot, offset]")?;
            if pair.len() != 2 {
                return Err("`guitar.pc_map` entry must be [slot, offset]".into());
            }
            let slot = int_in(&pair[0], "guitar.pc_map.slot", 0, 5)? as u8;
            let offset = int_in(&pair[1], "guitar.pc_map.offset", -24, 24)? as i8;
            guitar.pc_map[i] = (slot, offset);
        }
    }

    if let Some(v) = obj.get("shapes") {
        let arr = v.as_array().ok_or("`guitar.shapes` is not an array")?;
        if arr.is_empty() || arr.len() > MAX_GUITAR_SHAPES {
            return Err(format!("`guitar.shapes` must have 1 to {MAX_GUITAR_SHAPES} shapes"));
        }
        let mut shapes = FixedVec::<GuitarShape, MAX_GUITAR_SHAPES>::default();
        for shape_val in arr {
            let slots = shape_val.as_array().ok_or("`guitar.shapes` entry is not an array of 6 slots")?;
            if slots.len() != 6 {
                return Err("each `guitar.shapes` entry must have 6 slots".into());
            }
            let mut shape = [GuitarSlot::default(); 6];
            for (s, slot_val) in slots.iter().enumerate() {
                let triple = slot_val.as_array().ok_or("guitar slot is not [role, offset, fallback]")?;
                if triple.len() != 3 {
                    return Err("guitar slot must be [role, offset, fallback]".into());
                }
                let role = int_in(&triple[0], "guitar.shapes.role", 0, 3)? as u8;
                let offset = int_in(&triple[1], "guitar.shapes.offset", -48, 48)? as i8;
                let fallback = int_in(&triple[2], "guitar.shapes.fallback", -48, 48)? as i8;
                shape[s] = GuitarSlot { role, offset, fallback };
            }
            shapes.push(shape);
        }
        guitar.shapes = shapes;
    }

    if let Some(v) = obj.get("root_shape") {
        let arr = v.as_array().ok_or("`guitar.root_shape` is not an array")?;
        if arr.len() != 12 {
            return Err("`guitar.root_shape` must have 12 entries (roots C..B)".into());
        }
        let max_shape = (guitar.shapes.len() as i64) - 1;
        for (i, item) in arr.iter().enumerate() {
            guitar.root_shape[i] = int_in(item, "guitar.root_shape", 0, max_shape)? as u8;
        }
    } else if guitar.root_shape.iter().any(|&s| usize::from(s) >= guitar.shapes.len()) {
        return Err("`guitar.root_shape` index exceeds `guitar.shapes` length".into());
    }

    if let Some(v) = obj.get("overrides") {
        let arr = v.as_array().ok_or("`guitar.overrides` is not an array")?;
        if arr.len() > MAX_GUITAR_OVERRIDES {
            return Err(format!("`guitar.overrides` has {} entries (max {MAX_GUITAR_OVERRIDES})", arr.len()));
        }
        let mut parsed = Vec::with_capacity(arr.len());
        for entry in arr {
            let items = entry.as_array().ok_or("`guitar.overrides` entry is not [root, chord_type, [6 offsets]]")?;
            if items.len() != 3 {
                return Err("`guitar.overrides` entry must be [root, chord_type, [6 offsets]]".into());
            }
            let root = int_in(&items[0], "guitar.overrides.root", 0, 11)? as u8;
            let chord_type =
                int_in(&items[1], "guitar.overrides.chord_type", 0, (GUITAR_CHORD_TYPES - 1) as i64)? as u8;
            let off_arr = items[2].as_array().ok_or("`guitar.overrides` offsets is not an array")?;
            if off_arr.len() != 6 {
                return Err("`guitar.overrides` offsets must have 6 integers".into());
            }
            let mut offsets = [0i8; 6];
            for (s, ov) in off_arr.iter().enumerate() {
                offsets[s] = int_in(ov, "guitar.overrides.offset", -48, 60)? as i8;
            }
            let ov = GuitarOverride::new(root, chord_type, offsets).ok_or("guitar override key out of range")?;
            parsed.push(ov);
        }
        parsed.sort_unstable_by_key(|o| o.key);
        for pair in parsed.windows(2) {
            if pair[0].key == pair[1].key {
                return Err(format!("duplicate `guitar.overrides` key {}", pair[0].key));
            }
        }
        guitar.overrides = FixedVec::from_slice(&parsed);
    }

    Ok(())
}

/// Parses and validates a `model.json` document.
pub fn parse(json_bytes: &[u8]) -> Result<ModelEntry, String> {
    let root = json::parse(json_bytes).map_err(|e| format!("not valid JSON: {e}"))?;
    let root = root.as_object().ok_or("not a JSON object")?;
    check_known(root, "", &["format", "version", "info", "style_cells", "guitar"])?;

    match root.get("format").and_then(Value::as_str) {
        None => return Err(format!("no `format`: an arpeggiator model says \"format\": \"{FORMAT}\"")),
        Some(f) if f != FORMAT => return Err(format!("`format` is not \"{FORMAT}\": not an arpeggiator model")),
        _ => {}
    }
    match root.get("version").and_then(Value::as_i64) {
        Some(v) if v == i64::from(VERSION) => {}
        _ => return Err(format!("unsupported `version`: this arpeggiator reads version {VERSION}")),
    }

    let (id, name) = parse_info(root)?;
    let mut model = ArpModel::built_in();
    if let Some(cells) = root.get("style_cells") {
        model.cells = parse_style_cells(cells)?;
    }
    if let Some(guitar) = root.get("guitar") {
        parse_guitar(guitar, &mut model.guitar)?;
    }
    Ok(ModelEntry { id, name, sha256: String::new(), model })
}

/// Reads and validates a `model.json` file.
pub fn read(path: &Path) -> Result<ModelEntry, String> {
    let shown = path.display();
    let mut data = Vec::new();
    let file = File::open(path).map_err(|_| format!("{shown}: cannot open file"))?;
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut data).map_err(|_| format!("{shown}: cannot read file"))?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("{shown}: larger than {MAX_FILE_BYTES} bytes"));
    }
    parse(&data).map_err(|why| format!("{shown}: {why}"))
}

/// Reads a library item's `model.json` and verifies its `info.id` matches the host's item id.
pub fn read_item(path: &Path, id: &str, sha256: &str) -> Result<ModelEntry, String> {
    let entry = read(path)?;
    if entry.id != id {
        return Err(format!("{}: its id is {}, expected {id}", path.display(), entry.id));
    }
    Ok(ModelEntry { sha256: sha256.to_owned(), ..entry })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal(extra: &str) -> String {
        format!(r#"{{"format":"{FORMAT}","version":1,"info":{{"id":"a.b","name":"A"}}{extra}}}"#)
    }

    #[test]
    fn parses_minimal_and_inherits_builtin() {
        let entry = parse(minimal("").as_bytes()).unwrap();
        assert_eq!(entry.id, "a.b");
        assert_eq!(entry.name, "A");
        assert_eq!(entry.model, ArpModel::built_in());
    }

    #[test]
    fn parses_custom_style_cells_and_guitar() {
        let json = minimal(
            r#","style_cells":[[0,1,2,7,4,3],[1,2,2,0,7,-2]],"guitar":{"key_range":[36,84],"bass_midi":[36,37,38,39,40,41,42,43,44,45,46,47],"root_shape":[0,0,0,0,0,0,0,0,0,0,0,0],"shapes":[[[0,0,0],[1,12,0],[2,12,0],[3,12,24],[0,24,0],[1,0,0]]],"overrides":[[0,0,[0,4,7,12,16,4]]]}"#,
        );
        let entry = parse(json.as_bytes()).unwrap();
        assert_eq!(entry.model.cells.len(), 2);
        assert_eq!(entry.model.style_change(0, 1, 2, 7, 4), Some(3));
        assert_eq!(entry.model.style_change(1, 2, 2, 0, 7), Some(-2));
        assert_eq!(entry.model.guitar.key_low, 36);
        assert_eq!(entry.model.guitar.key_high, 84);
        assert_eq!(entry.model.guitar.shapes.len(), 1);
        assert_eq!(entry.model.guitar.overrides.len(), 1);
    }

    #[test]
    fn rejects_invalid_documents() {
        for (doc, snippet) in [
            (minimal(r#","bogus":1"#), "unknown field `bogus`"),
            (minimal("").replace(FORMAT, "other"), "not an arpeggiator model"),
            (minimal("").replace(":1,", ":2,"), "unsupported `version`"),
            (minimal("").replace(":1,", ":1.0,"), "unsupported `version`"),
            (minimal("").replace("a.b", "a b"), "`info.id`"),
            (minimal(r#","style_cells":[[0,1,2,7,4,3],[0,1,2,7,4,-1]]"#), "duplicate `style_cells`"),
            (minimal(r#","style_cells":[[0,11,0,0,0,0]]"#), "style_cells.table"),
            (minimal(r#","guitar":{"key_range":[60,48]}"#), "low (60) > high (48)"),
            (minimal(r#","guitar":{"unknown":1}"#), "unknown field `guitar.unknown`"),
        ] {
            let err = parse(doc.as_bytes()).unwrap_err();
            assert!(err.contains(snippet), "expected `{snippet}` in `{err}`");
        }
    }

    #[test]
    fn shipped_yamaha_model_matches_builtin_bit_for_bit() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Models/yamaha/Yamaha Montage.oarp-model/model.json");
        let entry = read(&path).expect("shipped Yamaha model.json must parse");
        assert_eq!(entry.id, "org.oscairn.arpeggiator.yamaha");
        assert_eq!(entry.name, "Yamaha Montage");
        assert_eq!(entry.model, ArpModel::built_in());
    }

    #[test]
    fn type_manifest_is_valid() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Types/org.oscairn.arpeggiator/model.json");
        let bytes = std::fs::read(&path).expect("type manifest must exist");
        let root = json::parse(&bytes).expect("type manifest must be valid JSON");
        let obj = root.as_object().unwrap();
        assert_eq!(obj["format"].as_str(), Some("oscairn.type"));
        assert_eq!(obj["version"].as_i64(), Some(1));
        assert_eq!(obj["id"].as_str(), Some(FORMAT));
        let rec = obj["recognize"].as_object().unwrap();
        assert_eq!(rec["folder"].as_str(), Some(".oarp-model"));
        assert_eq!(rec["document"].as_str(), Some("model.json"));
        assert_eq!(rec["format"].as_str(), Some(FORMAT));
    }
}
