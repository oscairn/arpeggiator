# Parameters

The arpeggiator (`org.oscairn.arpeggiator`) has 49 CLAP parameters. This file lists every one. The table is checked against the code by `tests/test_docs.cpp`: the ids, names, minimums, maximums, defaults, stepped flags and module strings must match the parameter list the built plugin reports through the CLAP `params` extension (`src/plugin.cpp`, `kBase`, `kRecordParams`, `kTailParams` and the slot offsets in `paramInfo`). The "Unit / value labels" and "What it does" columns are not checked by a test.

A parameter's id is its index plus one and never moves: host automation and saved states point at it. New parameters go at the end.

## How the host sees a parameter

- Every parameter is automatable and stepped: `kParams` sets `CLAP_PARAM_IS_AUTOMATABLE | CLAP_PARAM_IS_STEPPED` on every parameter, and `CLAP_PARAM_IS_ENUM` on the ones with value labels. A stepped parameter takes whole numbers.
- The CLAP `module` string is one of `Arpeggio`, `Timing`, `Limits`, `Accent and SFX`, `Phrases` or `Record` (the `module` column). There is no layout file in this repository; the module is the only grouping the host sees.
- Inside the plugin a parameter is one `double` in an atomic, set through `Plugin::setParam`, which clamps to the range and rounds (`std::clamp(std::round(v), p.min, p.max)`), so a value outside the table cannot reach the engine. The initial value of every parameter is its default below (`Plugin` constructor).
- The saved state is `oscairn-arpeggiator 1`, a text header, one `param <id> <value>` line per parameter, then each slot's phrase text (`Plugin::save`, `Plugin::load`). A state with any other header fails to load. The parameters a state does not mention keep their defaults.
- Value text: `value_to_text` uses the labels in the table for the choice parameters, `Off` for Accent Threshold at 0, `1`..`8` for Slot, note names (`C-2`..`G8`) for Note Low and Note High, and `%d%%` for Velocity Rate, Gate Rate, Quantize Strength and the slot offsets. `text_to_value` parses a number and subtracts one for Slot.

## The table

"Model default" says whether a model sets the parameter's default. This repository has no model, preset or voicing data and no model selection: `Plugin` initializes every parameter to the default below and nothing replaces it. See [models.md](models.md).

| Id | Name | Module | Min | Max | Default | Stepped | Unit / value labels | Model default | What it does |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | Switch | Arpeggio | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | Master switch: with `Off` played keys pass straight through and the phrase does not run (`Settings::on`, `Player::keyOn`). |
| 2 | Hold | Arpeggio | 0 | 2 | 1 | yes | 0 `Sync-Off`, 1 `Off`, 2 `On` | No | What happens when the last arp key is released: `Off` stops, `On` latches the chord, `Sync-Off` ends the notes but keeps the phrase running silently and resumes in place (`HoldMode`, `Player::releaseKeysOff`). |
| 3 | Key Mode | Arpeggio | 0 | 4 | 0 | yes | 0 `Sort`, 1 `Thru`, 2 `Direct`, 3 `Sort+Direct`, 4 `Thru+Direct` | No | How the held keys are ordered and whether played keys also sound: `Sort` by pitch, `Thru` in the order played, `Direct` plays only the phrase's controllers and passes the played keys (`KeyMode`, `Player::buildList`, `Player::keyOn`). |
| 4 | Velocity Mode | Arpeggio | 0 | 1 | 0 | yes | 0 `Original`, 1 `Thru` | No | Where an arp note's velocity comes from: the phrase's own (`Original`) or the played key's (`Thru`) (`VelocityMode`, `Player::playEvent`). |
| 5 | Trigger | Arpeggio | 0 | 1 | 0 | yes | 0 `Gate`, 1 `Toggle` | No | `Gate` starts on a key press and stops on release; `Toggle` starts on a gesture and the next gesture stops it (`TriggerMode`, `Player::keyOn`). |
| 6 | Loop | Arpeggio | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | `Off` plays one pass per gesture and stops; `On` repeats the phrase (`Settings::loop`, `Player::advanceTo` pass end). |
| 7 | Play Only | Arpeggio | 0 | 1 | 0 | yes | 0 `Off`, 1 `On` | No | With `On`, keys the arpeggio plays never sound themselves; only the arp's notes are heard (`Settings::playOnly`, `Player::keyOn`). |
| 8 | Unit Multiply | Timing | 0 | 9 | 3 | yes | 0 `50%`, 1 `66%`, 2 `75%`, 3 `100%`, 4 `133%`, 5 `150%`, 6 `200%`, 7 `266%`, 8 `300%`, 9 `400%` | No | Scales the phrase's event times and gates by the percentage: the phrase's tick clock runs at `12 / kUnitTwelfths[i]` of its own speed, so 200% plays at half speed and 50% at twice (`kUnit`, `kUnitTwelfths`, `Player::begin`, `ticksPerFrame_`; the comment above `kUnitTwelfths` in `src/player.h` says the inverse, the code divides). |
| 9 | Quantize Value | Timing | 0 | 6 | 2 | yes | 0 `60`, 1 `80`, 2 `120`, 3 `160`, 4 `240`, 5 `320`, 6 `480` | No | The grid events are quantized toward, in ticks at 480 per quarter (`kGrid`, `kGridTicks`, `Player::rebuildSchedule`). |
| 10 | Quantize Strength | Timing | 0 | 100 | 0 | yes | percent, 0 to 100 | No | How far an event moves toward the Quantize Value grid: 0 leaves it, 100 puts it on the grid (`Settings::quantizeStrength`, `Player::rebuildSchedule`). |
| 11 | Swing | Timing | -240 | 240 | 0 | yes | ticks at 480 per quarter, -240 to 240 | No | Delays the grid's even-numbered positions by this many ticks, with or without quantize strength (`Settings::swing`, `Player::rebuildSchedule`). |
| 12 | Velocity Rate | Arpeggio | 0 | 200 | 100 | yes | percent, 0 to 200 | No | Scales an arp note's velocity by this percentage, plus the selected slot's velocity offset, clamped to 0..200 (`Settings::velocityRate`, `Player::sendNote`). |
| 13 | Gate Rate | Arpeggio | 0 | 200 | 100 | yes | percent, 0 to 200 | No | Scales an arp note's gate length by this percentage, plus the selected slot's gate offset, clamped to 0..200 (`Settings::gateRate`, `Player::sendNote`). |
| 14 | Octave Range | Arpeggio | -3 | 3 | 0 | yes | octaves, -3 to 3 | No | Moves the whole phrase one octave further on each repetition until the range is reached, then starts over; walkers widen the walked octaves (`Settings::octaveRange`, `Player::advanceTo`, `Player::playEvent`). |
| 15 | Output Octave | Arpeggio | -10 | 10 | 0 | yes | octaves, -10 to 10 | No | Shifts every chord-relative note by this many octaves; absolute notes stay (`Settings::outputOctave`, `Player::playEvent`). |
| 16 | Note Low | Limits | 0 | 127 | 0 | yes | MIDI key, shown as a note name | No | Low note limit: with the arp on, keys outside the note limits do not sound. Low above High selects the outer ranges (`Settings::noteLow`, `Player::inNoteRange`). |
| 17 | Note High | Limits | 0 | 127 | 127 | yes | MIDI key, shown as a note name | No | High note limit; see Note Low (`Settings::noteHigh`, `Player::inNoteRange`). |
| 18 | Velocity Low | Limits | 1 | 127 | 1 | yes | 1 to 127 | No | Low velocity limit: keys inside the note limits but outside the velocity limits play as they are and do not feed the arp. Low above High selects the outer ranges (`Settings::velocityLow`, `Player::inVelocityRange`). |
| 19 | Velocity High | Limits | 1 | 127 | 127 | yes | 1 to 127 | No | High velocity limit; see Velocity Low (`Settings::velocityHigh`, `Player::inVelocityRange`). |
| 20 | Change Timing | Timing | 0 | 1 | 1 | yes | 0 `Real-time`, 1 `Measure` | No | When a new Slot takes over: immediately (`Real-time`) or at the next bar line (`Measure`) (`ChangeTiming`, `Player::setSettings`). |
| 21 | Accent Threshold | Accent and SFX | 0 | 127 | 0 | yes | 0 `Off`, else 1 to 127 | No | A played velocity at or above this adds the phrase's accent tracks for one pass; 0 is off (`Settings::accentThreshold`, `Player::keyOn`). |
| 22 | Accent Quantize | Accent and SFX | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | With `On`, an accent starts on the Quantize Value grid instead of at the key press (`Settings::accentQuantize`, `Player::keyOn`). |
| 23 | Random SFX | Accent and SFX | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | With `On`, a key release the arpeggio plays on through plays a random note from the phrase's SFX ranges (`Settings::randomSfx`, `Player::playSfx`). |
| 24 | SFX Velocity Offset | Accent and SFX | -64 | 63 | 0 | yes | -64 to 63, added to the SFX velocity | No | Added to an SFX note's velocity (the key's, or a random one in its range), clamped to 1..127 (`Settings::sfxVelocityOffset`, `Player::playSfx`). |
| 25 | SFX Key Velocity | Accent and SFX | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | With `On`, an SFX note takes the released key's velocity instead of a random one in its range (`Settings::sfxKeyVelocity`, `Player::playSfx`). |
| 26 | Fixed SD/BD | Arpeggio | 0 | 1 | 0 | yes | 0 `Off`, 1 `On` | No | Maps the phrase's absolute kick and snare variants onto the kit's main kick (36) and snare (38) (`Settings::fixedSdBd`, `sdbd`, `Player::playEvent`). |
| 27 | Sync Quantize | Timing | 0 | 7 | 0 | yes | 0 `Off`, 1 `60`, 2 `80`, 3 `120`, 4 `160`, 5 `240`, 6 `320`, 7 `480` | No | A starting arp waits for the next line of this grid (ticks at 480 per quarter) so parts started together stay together; 0 starts at the key (`Settings::syncQuantize`, `Player::startPhrase`). |
| 28 | Slot | Phrases | 0 | 7 | 0 | yes | 0 to 7, shown as `1` to `8` | No | Selects which of the eight phrase slots plays (`Settings::slot`, `Player::setSettings`). |
| 29 | Slot 1 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 1 is selected (`Settings::slotVelocityOffset`, `Player::sendNote`). |
| 30 | Slot 2 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 2 is selected; see Slot 1 Velocity Offset. |
| 31 | Slot 3 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 3 is selected; see Slot 1 Velocity Offset. |
| 32 | Slot 4 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 4 is selected; see Slot 1 Velocity Offset. |
| 33 | Slot 5 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 5 is selected; see Slot 1 Velocity Offset. |
| 34 | Slot 6 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 6 is selected; see Slot 1 Velocity Offset. |
| 35 | Slot 7 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 7 is selected; see Slot 1 Velocity Offset. |
| 36 | Slot 8 Velocity Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Velocity Rate while slot 8 is selected; see Slot 1 Velocity Offset. |
| 37 | Slot 1 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 1 is selected (`Settings::slotGateOffset`, `Player::sendNote`). |
| 38 | Slot 2 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 2 is selected; see Slot 1 Gate Offset. |
| 39 | Slot 3 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 3 is selected; see Slot 1 Gate Offset. |
| 40 | Slot 4 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 4 is selected; see Slot 1 Gate Offset. |
| 41 | Slot 5 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 5 is selected; see Slot 1 Gate Offset. |
| 42 | Slot 6 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 6 is selected; see Slot 1 Gate Offset. |
| 43 | Slot 7 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 7 is selected; see Slot 1 Gate Offset. |
| 44 | Slot 8 Gate Offset | Phrases | -100 | 100 | 0 | yes | percent, -100 to 100 | No | Added to Gate Rate while slot 8 is selected; see Slot 1 Gate Offset. |
| 45 | Record | Record | 0 | 1 | 0 | yes | 0 `Off`, 1 `Armed` | No | `Armed` captures played notes for Record Bars; when the bars are up it switches itself off and the main thread makes the selected slot's phrase (`recordState`, `Plugin::process`, `Plugin::mainThread`). |
| 46 | Record Bars | Record | 1 | 8 | 1 | yes | bars, 1 to 8 | No | How many bars Record captures (`recorder.arm(Record Bars * 1920)`, `Plugin::process`). |
| 47 | Record Convert | Record | 0 | 2 | 2 | yes | 0 `Fixed`, 1 `Relative`, 2 `Chord` | No | How the recording is written: `Fixed` absolute keys, `Relative` keys relative to the first, `Chord` chord-relative (`RecordMode`, `arp::recordedPhrase`, `Plugin::mainThread`). |
| 48 | Chord Source | Arpeggio | 0 | 1 | 0 | yes | 0 `Own keys`, 1 `Harmony` | No | Which keys the phrase plays on: the arpeggiator's own held keys, or the part's chord as the host reports it (`oscairn.harmony`); the own keys still start, hold and stop it (`Settings::harmonyChord`, `Player::chordKeys`). |
| 49 | Performance Arp Switch | Arpeggio | 0 | 1 | 1 | yes | 0 `Off`, 1 `On` | No | The Performance-level arpeggio switch, for one host control to drive on every part's arpeggiator: with `Off` the arpeggio stops exactly as with Switch `Off` (played keys pass through, the phrase does not run). Both must be `On` for the arpeggio to run (`Settings::on`, `Plugin::settings`). |
