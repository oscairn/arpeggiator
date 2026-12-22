# Models and hidden settings

This repository has **no model, preset or voicing data**. There is no model file
format, no model asset type, no model selector and no parameter whose default a
model sets: `Plugin` initializes every parameter to the default in
[parameters.md](parameters.md) and nothing replaces it (`plugin/src/params.rs`). A
phrase is not a model either: it is the pattern the plugin plays, it lives in
the plugin state or in a file, and its format is documented in
[doc/phrase-format.md](../doc/phrase-format.md).

What the repository does have is a set of hidden settings: compile-time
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
| `SYSEX_ID` | `&[u8]` | `F0 7D 4F 50 48 52` | `plugin/src/audio.rs` | The system-exclusive header of a pushed phrase: the non-commercial manufacturer ID, then "OPHR" (`Input::sysex`, `doc/phrase-format.md`). |
| `PARAMS` | `[Param; 49]` | see [parameters.md](parameters.md) | `plugin/src/params.rs` | The CLAP parameters; the `params` extension reports this many. |
| `INBOX_SIZE` | `usize` | 1 << 18 (262144) | `plugin/src/plugin.rs` | Bytes of the main-thread inbox a pushed phrase waits in; a larger push is dropped (`Input::sysex`). |

## Making your own

A phrase is the arpeggiator's pattern: write one in the
[phrase format](../doc/phrase-format.md), load it through the host's preset
loading into the selected slot, restore a saved state that embeds it, or push it
in on the note input. The repository ships no phrases; the format document is
meant for writing your own.

To change a hidden setting, edit the constant in the source named above and
rebuild (`cargo build --release`). The constants are
compile-time, so a change applies to every instance; there is no per-state or
per-model form.