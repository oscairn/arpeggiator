# Parameters

The arpeggiator (`org.oscairn.arpeggiator`) has 49 CLAP parameters. This file lists every one. The table is checked against the code by `plugin/tests/docs.rs`: the ids, names, minimums, maximums, defaults, stepped flags, module strings and the labels of the choice parameters must match what the plugin reports through the CLAP `params` extension (`PARAMS` in `plugin/src/params.rs`). The other "Unit / value labels" and the "What it does" column are not checked by a test.

A parameter's id is its index plus one and never moves: host automation and saved states point at it. New parameters go at the end.

## How the host sees a parameter

- Every parameter is automatable and stepped: the plugin sets `CLAP_PARAM_IS_AUTOMATABLE | CLAP_PARAM_IS_STEPPED` on every parameter, and `CLAP_PARAM_IS_ENUM` on the ones with value labels. A stepped parameter takes whole numbers.
- The CLAP `module` string is one of `Arpeggio`, `Timing`, `Limits`, `Accent and SFX`, `Phrases` or `Record` (the `module` column). `Layouts/arpeggiator.json` and `Layouts/arpeggiator-compact.json` provide Oscairn screen layouts.
- Inside the plugin a parameter is one atomic integer, set through `Values::set`, which rounds and clamps to the range, so a value outside the table cannot reach the engine. The initial value of every parameter is its default below.
- The saved state is `oscairn-arpeggiator 1`, a text header, one `param <id> <value>` line per parameter, an optional `model <id> <sha256>` reference, then each slot's optional `asset` reference and phrase text (`Plugin::save`, `Plugin::load`). A state with any other header fails to load. The parameters a state does not mention keep their defaults.
- Value text: `value_to_text` uses the labels in the table for the choice parameters, `Off` for Accent Threshold at 0, `1`..`8` for Slot, note names (`C-2`..`G8`) for Note Low and Note High, and `%d%%` for Velocity Rate, Gate Rate, Quantize Strength and the slot offsets. `text_to_value` parses a number and subtracts one for Slot.

## The table

"Model default" says whether a model sets the parameter's default. Arpeggiator model items supply style-track transposition tables and guitar voicings, not parameter defaults: `Plugin` initializes every parameter to the default below and nothing replaces it. See [models.md](models.md).

| Id | Name | Module | Min | Max | Default | Stepped | Unit / value labels | Model default | What it does |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | Switch | Arpeggio | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | Master switch: with `Off` played keys pass straight through and the phrase does not run (`Settings::on`, `Block::key_on`). |
| 2 | Hold | Arpeggio | 0 | 2 | 1 | yes | 0 `Sync-Off`, 1 `Off`, 2 `On` | No | What happens when the last arp key is released: `Off` stops, `On` latches the chord, `Sync-Off` ends the notes but keeps the phrase running silently and resumes in place (`HoldMode`, `Block::stop_without_keys`). |
| 3 | Key Mode | Arpeggio | 0 | 4 | 0 | yes | 0 `Sort`, 1 `Thru`, 2 `Direct`, 3 `Sort+Direct`, 4 `Thru+Direct` | No | How the held keys are ordered and whether played keys also sound: `Sort` by pitch, `Thru` in the order played, `Direct` plays only the phrase's controllers and passes the played keys (`KeyMode`, `State::build_list`, `Block::key_on`). |
| 4 | Velocity Mode | Arpeggio | 0 | 1 | 0 | yes | 0 `Original`, 1 `Thru` | No | Where an arp note's velocity comes from: the phrase's own (`Original`) or the played key's (`Thru`) (`VelocityMode`, `Block::play_event`). |
| 5 | Trigger | Arpeggio | 0 | 1 | 0 | yes | 0 `Gate`, 1 `Toggle` | No | `Gate` starts on a key press and stops on release; `Toggle` starts on a gesture and the next gesture stops it (`TriggerMode`, `Block::key_on`). |
| 6 | Loop | Arpeggio | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | `Off` plays one pass per gesture and stops; `On` repeats the phrase (`Settings::looped`, `Block::advance_to` pass end). |
| 7 | Play Only | Arpeggio | 0 | 1 | 0 | yes | 0 `Off`, 1 `On` | No | With `On`, keys the arpeggio plays never sound themselves; only the arp's notes are heard (`Settings::play_only`, `Block::key_on`). |
| 8 | Unit Multiply | Timing | 0 | 9 | 3 | yes | 0 `50%`, 1 `66%`, 2 `75%`, 3 `100%`, 4 `133%`, 5 `150%`, 6 `200%`, 7 `266%`, 8 `300%`, 9 `400%` | No | Scales the phrase's event times and gates by the percentage: the phrase's tick clock runs at `12 / UNIT_TWELFTHS[i]` of its own speed, so 200% plays at half speed and 50% at twice (`UNIT_PERCENT`, `UNIT_TWELFTHS`, `Player::begin`, `ticks_per_frame`). |
| 9 | Quantize Value | Timing | 0 | 6 | 2 | yes | 0 `1/32`, 1 `1/16T`, 2 `1/16`, 3 `1/8T`, 4 `1/8`, 5 `1/4T`, 6 `1/4` | No | The grid events are quantized toward, in ticks at 480 per quarter (60, 80, 120, 160, 240, 320, 480) (`Settings::quantize_ticks`, `Block::update_schedule`). |
| 10 | Quantize Strength | Timing | 0 | 100 | 0 | yes | percent, 0 to 100 | No | How far an event moves toward the Quantize Value grid: 0 leaves it, 100 puts it on the grid (`Settings::quantize_strength`, `Block::update_schedule`). |
| 11 | Swing | Timing | -240 | 240 | 0 | yes | ticks at 480 per quarter, -240 to 240 | No | Delays the grid's even-numbered positions by this many ticks, with or without quantize strength (`Settings::swing`, `Block::update_schedule`). |
| 12 | Velocity Rate | Arpeggio | 0 | 200 | 100 | yes | percent, 0 to 200 | No | Scales an arp note's velocity by this percentage, plus the selected slot's velocity offset, clamped to 0..200 (`Settings::velocity_rate`, `Block::send_note`). |
| 13 | Gate Rate | Arpeggio | 0 | 200 | 100 | yes | percent, 0 to 200 | No | Scales an arp note's gate length by this percentage, plus the selected slot's gate offset, clamped to 0..200 (`Settings::gate_rate`, `Block::send_note`). |
| 14 | Octave Range | Arpeggio | -3 | 3 | 0 | yes | octaves, -3 to 3 | No | Moves the whole phrase one octave further on each repetition until the range is reached, then starts over; walkers widen the walked octaves (`Settings::octave_range`, `Block::advance_to`, `Block::play_event`). |
| 15 | Output Octave | Arpeggio | -10 | 10 | 0 | yes | octaves, -10 to 10 | No | Shifts every chord-relative note by this many octaves; absolute notes stay (`Settings::output_octave`, `Block::play_event`). |
| 16 | Note Low | Limits | 0 | 127 | 0 | yes | MIDI key, shown as a note name | No | Low note limit: with the arp on, keys outside the note limits do not sound. Low above High selects the outer ranges (`Settings::note_low`, `Settings::in_note_range`). |
| 17 | Note High | Limits | 0 | 127 | 127 | yes | MIDI key, shown as a note name | No | High note limit; see Note Low (`Settings::note_high`, `Settings::in_note_range`). |
| 18 | Velocity Low | Limits | 1 | 127 | 1 | yes | 1 to 127 | No | Low velocity limit: keys inside the note limits but outside the velocity limits play as they are and do not feed the arp. Low above High selects the outer ranges (`Settings::velocity_low`, `Settings::in_velocity_range`). |
| 19 | Velocity High | Limits | 1 | 127 | 127 | yes | 1 to 127 | No | High velocity limit; see Velocity Low (`Settings::velocity_high`, `Settings::in_velocity_range`). |
| 20 | Change Timing | Timing | 0 | 1 | 1 | yes | 0 `Real-time`, 1 `Measure` | No | When a new Slot takes over: immediately (`Real-time`) or at the next bar line (`Measure`) (`ChangeTiming`, `Block::set_settings`). |
| 21 | Accent Threshold | Accent and SFX | 0 | 127 | 0 | yes | 0 `Off`, else 1 to 127 | No | A played velocity at or above this adds the phrase's accent tracks for one pass; 0 is off (`Settings::accent_threshold`, `Block::key_on`). |
| 22 | Accent Quantize | Accent and SFX | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | With `On`, an accent starts on the Quantize Value grid instead of at the key press (`Settings::accent_quantize`, `Block::key_on`). |
| 23 | Random SFX | Accent and SFX | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | With `On`, a key release the arpeggio plays on through plays a random note from the phrase's SFX ranges (`Settings::random_sfx`, `Block::play_sfx`). |
| 24 | SFX Velocity Offset | Accent and SFX | -64 | 63 | 0 | yes | -64 to 63, added to the SFX velocity | No | Added to an SFX note's velocity (the key's, or a random one in its range), clamped to 1..127 (`Settings::sfx_velocity_offset`, `Block::play_sfx`). |
| 25 | SFX Key Velocity | Accent and SFX | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | With `On`, an SFX note takes the released key's velocity instead of a random one in its range (`Settings::sfx_key_velocity`, `Block::play_sfx`). |
| 26 | Fixed SD/BD | Arpeggio | 0 | 1 | 0 | yes | 0 `Off`, 1 `On` | No | Maps the phrase's absolute kick and snare variants onto the kit's main kick (36) and snare (38) (`Settings::fixed_sd_bd`, `sd_bd`, `Block::play_event`). |
| 27 | Sync Quantize | Timing | 0 | 7 | 0 | yes | 0 `Off`, 1 `1/32`, 2 `1/16T`, 3 `1/16`, 4 `1/8T`, 5 `1/8`, 6 `1/4T`, 7 `1/4` | No | A starting arp waits for the next line of this grid (ticks at 480 per quarter: 60, 80, 120, 160, 240, 320, 480) so parts started together stay together; 0 starts at the key (`Settings::sync_quantize`, `Block::start_phrase`). |
| 28 | Slot | Phrases | 0 | 7 | 0 | yes | 0 to 7, shown as `1` to `8` | No | Selects which of the eight phrase slots plays (`Settings::slot`, `Block::set_settings`). |
| 29 | Slot 1 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 1 is selected (`Settings::slot_velocity_offset`, `Block::send_note`). |
| 30 | Slot 2 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 2 is selected; see Slot 1 Velocity Offset. |
| 31 | Slot 3 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 3 is selected; see Slot 1 Velocity Offset. |
| 32 | Slot 4 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 4 is selected; see Slot 1 Velocity Offset. |
| 33 | Slot 5 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 5 is selected; see Slot 1 Velocity Offset. |
| 34 | Slot 6 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 6 is selected; see Slot 1 Velocity Offset. |
| 35 | Slot 7 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 7 is selected; see Slot 1 Velocity Offset. |
| 36 | Slot 8 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 8 is selected; see Slot 1 Velocity Offset. |
| 37 | Slot 1 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 1 is selected (`Settings::slot_gate_offset`, `Block::send_note`). |
| 38 | Slot 2 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 2 is selected; see Slot 1 Gate Offset. |
| 39 | Slot 3 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 3 is selected; see Slot 1 Gate Offset. |
| 40 | Slot 4 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 4 is selected; see Slot 1 Gate Offset. |
| 41 | Slot 5 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 5 is selected; see Slot 1 Gate Offset. |
| 42 | Slot 6 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 6 is selected; see Slot 1 Gate Offset. |
| 43 | Slot 7 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 7 is selected; see Slot 1 Gate Offset. |
| 44 | Slot 8 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 8 is selected; see Slot 1 Gate Offset. |
| 45 | Record | Record | 0 | 1 | 0 | yes | 0 `Off`, 1 `Armed` | No | `Armed` captures played notes for Record Bars; when the bars are up it switches itself off and the main thread makes the selected slot's phrase (`Plugin::recording`, `Audio::process`, `Plugin::on_main_thread`). |
| 46 | Record Bars | Record | 1 | 8 | 1 | yes | bars, 1 to 8 | No | How many bars Record captures (`Recorder::arm`, `Audio::process`). |
| 47 | Record Convert | Record | 0 | 2 | 2 | yes | 0 `Fixed`, 1 `Relative`, 2 `Chord` | No | How the recording is written: `Fixed` absolute keys, `Relative` keys relative to the first, `Chord` chord-relative (`Convert`, `recorded_phrase`, `Plugin::on_main_thread`). |
| 48 | Chord Source | Arpeggio | 0 | 1 | 0 | yes | 0 `Own keys`, 1 `Harmony` | No | Which keys the phrase plays on: the arpeggiator's own held keys, or the part's chord as the host reports it (`oscairn.harmony`); the own keys still start, hold and stop it (`Settings::harmony_chord`, `State::chord_keys`). |
| 49 | Performance Arp Switch | Arpeggio | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | The Performance-level arpeggio switch, for one host control to drive on every part's arpeggiator: with `Off` the arpeggio stops exactly as with Switch `Off` (played keys pass through, the phrase does not run). Both must be `On` for the arpeggio to run (`Settings::on`, `Values::settings`). |
