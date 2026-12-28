// SPDX-License-Identifier: MIT
//! docs/parameters.md and docs/models.md agree with the code: every parameter's id, name, module, range, default,
//! stepped flag and value names, and the constants in the hidden-settings table. The other "Unit / value labels" cells
//! and the prose are not checked.

mod common;

use arp_core::{model, phrase, player, record};
use common::*;

/// The cells of the table rows of a document in docs/, without backticks.
fn rows(name: &str) -> Vec<Vec<String>> {
    let path = format!("{}/../docs/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let rows = text.lines().filter_map(|line| line.strip_prefix('|')?.strip_suffix('|'));
    rows.map(|row| row.split('|').map(|cell| cell.trim().replace('`', "")).collect()).collect()
}

#[test]
fn parameters_agree() {
    let mut rows = rows("parameters.md");
    rows.retain(|row| row[0].parse::<u32>().is_ok());
    let p = Instance::new(Offers::default());
    let infos = p.infos();
    assert_eq!(rows.len(), infos.len());
    for (row, info) in rows.iter().zip(infos) {
        let expected = [
            info.id.to_string(),
            text(&info.name),
            text(&info.module),
            info.min_value.to_string(),
            info.max_value.to_string(),
            info.default_value.to_string(),
            if info.flags & CLAP_PARAM_IS_STEPPED != 0 { "yes" } else { "no" }.to_owned(),
        ];
        assert_eq!(row[..7], expected);
        if info.flags & CLAP_PARAM_IS_ENUM != 0 {
            // "0 Off, 1 On": every value and its text.
            let values = info.min_value as i32..=info.max_value as i32;
            let names: Vec<_> = values.map(|v| format!("{v} {}", p.value_text(info.id, v.into()))).collect();
            assert_eq!(row[7], names.join(", "));
        }
        assert_eq!(row[8], "No"); // no model sets a default (docs/models.md)
    }
}

#[test]
fn hidden_settings_agree() {
    let list = |values: &[i32]| values.iter().map(i32::to_string).collect::<Vec<_>>().join(", ");
    let expected = [
        ("player::SLOTS", player::SLOTS.to_string()),
        ("player::MAX_HELD", player::MAX_HELD.to_string()),
        ("player::MAX_LIST", player::MAX_LIST.to_string()),
        ("player::MAX_SOUNDING", player::MAX_SOUNDING.to_string()),
        ("player::MAX_BLOCK_EVENTS", player::MAX_BLOCK_EVENTS.to_string()),
        ("player::MIN_TEMPO", player::MIN_TEMPO.to_string()),
        ("player::MAX_TEMPO", player::MAX_TEMPO.to_string()),
        ("player::UNIT_PERCENT", list(&player::UNIT_PERCENT)),
        ("player::UNIT_TWELFTHS", list(&player::UNIT_TWELFTHS)),
        ("player::MAX_STEPS", player::MAX_STEPS.to_string()),
        ("phrase::MAX_TRACKS", phrase::MAX_TRACKS.to_string()),
        ("phrase::MAX_EVENTS", phrase::MAX_EVENTS.to_string()),
        ("phrase::MAX_TEMPLATE", phrase::MAX_TEMPLATE.to_string()),
        ("record::MAX_RECORDED", record::MAX_RECORDED.to_string()),
        ("phrase::MAX_RANDOMIZE", phrase::MAX_RANDOMIZE.to_string()),
        ("phrase::MAX_SFX", phrase::MAX_SFX.to_string()),
        ("phrase::NAME_SIZE", phrase::NAME_SIZE.to_string()),
        ("phrase::TAGS_SIZE", phrase::TAGS_SIZE.to_string()),
        ("phrase::ANY_COUNT", phrase::ANY_COUNT.to_string()),
        ("model::MAX_STYLE_CELLS", model::MAX_STYLE_CELLS.to_string()),
        ("model::MAX_GUITAR_SHAPES", model::MAX_GUITAR_SHAPES.to_string()),
        ("model::MAX_GUITAR_OVERRIDES", model::MAX_GUITAR_OVERRIDES.to_string()),
    ];
    let mut rows = rows("models.md");
    rows.retain(|row| row[0].contains("::"));
    let documented: Vec<(&str, &str)> = rows.iter().map(|row| (&*row[0], &*row[2])).collect();
    assert_eq!(documented, expected.each_ref().map(|(name, value)| (*name, &**value)));
}
