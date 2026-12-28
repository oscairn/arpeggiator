# Models and hidden settings

The arpeggiator supports data-driven **model items** (RFC 0052) of type
`org.oscairn.arpeggiator.model` (version 1): a folder `<Name>.oarp-model`
containing `model.json`, declared in
[Types/org.oscairn.arpeggiator/model.json](../Types/org.oscairn.arpeggiator/model.json)
and selected through CLAP `oscairn.item-choice/draft-1` (picker `"model"`).

A model supplies two style-track data tables without recompiling the plugin:

- `style_cells`: an array of `[kind, table, source_type, chord_type, degree, semitones]`
  entries (`kind` 0 = root-transposed, 1 = root-fixed; `table` 0..10;
  `source_type` 0..34; `chord_type` 0..34; `degree` 0..11; `semitones` −24..+24).
- `guitar`: data-driven guitar chord voicing rules (`T 2`):
  `key_range` (`[low, high]`), `bass_midi` (12 MIDI roots C..B), `pc_map`
  (12 `[slot, offset]` pairs), `shapes` (up to 12 parametric 6-slot shapes
  `[role, offset, fallback]`), `root_shape` (12 shape indices), and `overrides`
  (`[root, chord_type, [6 offsets]]`).

Any field omitted from `model.json` inherits the built-in default. When no
model item is chosen (or a saved model item is unavailable in the host), the
built-in default plays (matching the shipped
[Models/yamaha/Yamaha Montage.oarp-model/model.json](../Models/yamaha/Yamaha%20Montage.oarp-model/model.json)).
No model sets parameter defaults: `Plugin` initializes every parameter to the
default in [parameters.md](parameters.md) (`plugin/src/params.rs`). A phrase is
not a model either: it is the pattern the plugin plays, it lives in the plugin
state or in a file, and its format is documented in
[doc/phrase-format.md](../doc/phrase-format.md).

What the repository also has is a set of hidden settings: compile-time
constants that shape playback but are not CLAP parameters. They are listed here
with their type, value, source and effect so anyone can change them. The table
is checked against the code by `plugin/tests/docs.rs` for the constants of
`arp-core`; those of the plugin crate are private to it, so they are documented
but not checked.

## Hidden settings

| Name | Type | Value | Source | Effect |
| --- | --- | --- | --- | --- |
| `player::SLOTS` | `usize` | 8 | `arp-core/src/player.rs` | Number of phrase slots; the Slot parameter and the slot offset parameters range over it. |
| `player::MAX_HELD` | `usize` | 32 | `arp-core/src/player.rs` | Most keys the arpeggiator holds at once; further keys are ignored (`Block::key_on`). |
| `player::MAX_LIST` | `usize` | 64 | `arp-core/src/player.rs` | Size of the note list a track builds (`MAX_TEMPLATE + MAX_HELD`, template notes plus held keys) (`State::build_list`). |
| `player::MAX_SOUNDING` | `usize` | 256 | `arp-core/src/player.rs` | Most notes sounding at once; a note beyond it is not started (`Block::note_on`). |
| `player::MAX_BLOCK_EVENTS` | `usize` | 128 | `arp-core/src/player.rs` | Most events one block may carry, note-offs included; generation stops while events sent plus notes sounding would pass it (`State::room`, `Block::emit`). |
| `player::MIN_TEMPO` | `f64` | 20 | `arp-core/src/player.rs` | Lowest host tempo the clock runs in (`clean_tempo`). |
| `player::MAX_TEMPO` | `f64` | 999 | `arp-core/src/player.rs` | Highest host tempo the clock runs in (`clean_tempo`). |
| `player::UNIT_PERCENT` | `[i32; 10]` | 50, 66, 75, 100, 133, 150, 200, 266, 300, 400 | `arp-core/src/player.rs` | The Unit Multiply labels, percent; index is the parameter value. |
| `player::UNIT_TWELFTHS` | `[i32; 10]` | 6, 8, 9, 12, 16, 18, 24, 32, 36, 48 | `arp-core/src/player.rs` | The Unit Multiply clock scale, twelfths; the tick clock runs at `12 / UNIT_TWELFTHS[i]` of the phrase's speed (`Player::begin`, `ticks_per_frame`). |
| `player::MAX_STEPS` | `u32` | 65536 | `arp-core/src/player.rs` | Most moments one block handles (`1 << 16`); past that the arpeggio stops rather than hold up the audio thread (`Block::advance_to`). |
| `phrase::MAX_TRACKS` | `usize` | 16 | `arp-core/src/phrase.rs` | Most tracks a phrase holds. |
| `phrase::MAX_EVENTS` | `usize` | 4096 | `arp-core/src/phrase.rs` | Most events a phrase holds, all tracks together. |
| `phrase::MAX_TEMPLATE` | `usize` | 32 | `arp-core/src/phrase.rs` | Most template notes a track holds. |
| `record::MAX_RECORDED` | `usize` | 2048 | `arp-core/src/record.rs` | Most notes one recording holds; further notes are not captured (`Recorder::key_on`). |
| `phrase::MAX_RANDOMIZE` | `usize` | 4 | `arp-core/src/phrase.rs` | Most randomize ranges a track holds. |
| `phrase::MAX_SFX` | `usize` | 8 | `arp-core/src/phrase.rs` | Most SFX ranges a phrase holds. |
| `phrase::NAME_SIZE` | `usize` | 64 | `arp-core/src/phrase.rs` | Bytes of a phrase's name and author. |
| `phrase::TAGS_SIZE` | `usize` | 128 | `arp-core/src/phrase.rs` | Bytes of a phrase's tags. |
| `phrase::ANY_COUNT` | `u8` | 128 | `arp-core/src/phrase.rs` | The `max_held` value that means "any held count" (`State::track_plays`). |
| `model::MAX_STYLE_CELLS` | `usize` | 4096 | `arp-core/src/model.rs` | Most style-transposition table cells an `ArpModel` holds. |
| `model::MAX_GUITAR_SHAPES` | `usize` | 12 | `arp-core/src/model.rs` | Most parametric guitar chord shapes an `ArpModel` holds. |
| `model::MAX_GUITAR_OVERRIDES` | `usize` | 512 | `arp-core/src/model.rs` | Most explicit per-`(root, chord_type)` guitar voicing overrides an `ArpModel` holds. |
| `SYSEX_ID` | `&[u8]` | `F0 7D 4F 50 48 52` | `plugin/src/audio.rs` | The system-exclusive header of a pushed phrase: the non-commercial manufacturer ID, then "OPHR" (`Input::sysex`, `doc/phrase-format.md`). |
| `PARAMS` | `[Param; 49]` | see [parameters.md](parameters.md) | `plugin/src/params.rs` | The CLAP parameters; the `params` extension reports this many. |
| `INBOX_SIZE` | `usize` | 1 << 18 (262144) | `plugin/src/plugin.rs` | Bytes of the main-thread inbox a pushed phrase waits in; a larger push is dropped (`Input::sysex`). |

## Making your own

To supply custom style-track transposition tables or guitar chord voicings
(e.g. for another arranger or custom voicing rules), create a folder
`<Name>.oarp-model` containing `model.json` with `"format": "org.oscairn.arpeggiator.model"`
and `"version": 1`, and select it via `oscairn.item-choice/draft-1` (picker
`"model"`). See
[Models/yamaha/Yamaha Montage.oarp-model/model.json](../Models/yamaha/Yamaha%20Montage.oarp-model/model.json)
for a complete example.

A phrase is the arpeggiator's pattern: write one in the
[phrase format](../doc/phrase-format.md), load it through the host's preset
loading into the selected slot, restore a saved state that embeds it, or push it
in on the note input. The repository ships no phrases; the format document is
meant for writing your own.

To change a hidden setting, edit the constant in the source named above and
rebuild (`cargo build --release`). The constants are
compile-time, so a change applies to every instance; there is no per-state or
per-model form.