# Oscairn Arpeggiator

A phrase-based arpeggiator for [Oscairn](https://github.com/oscairn/oscairn), as a CLAP note effect
for macOS and Linux. It plays *phrases*: looped patterns whose notes refer to the keys you hold, by
position in the chord, as walkers up and down the chord, as template notes that follow the chord, or
as absolute keys, with controller and pitch-bend lanes alongside. A phrase can hold different
patterns for one, two, three or more held keys.

It aims to play everything the arpeggiator of a hardware workstation does, so that arps converted
from such performances (by a separate converter, run on your own machine from your own
installation) play the same. This repository contains no instrument data
or phrases; it reads the open [phrase format](doc/phrase-format.md), which is also meant for writing
your own.

Every parameter is documented in [docs/parameters.md](docs/parameters.md) and the hidden settings in
[docs/models.md](docs/models.md); `tests/test_docs.cpp` fails if the docs and the code disagree.

This project is independent and is not affiliated with or endorsed by any instrument manufacturer.
It contains and distributes no manufacturer samples, presets, firmware or code. Product names, where
they appear at all, belong to their owners.

Status: early (version 0.1.8). See the [plan](doc/plan.md) for what is implemented, what is measured against the
reference and what is not.

## Build

```
cmake -S . -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build
ctest --test-dir build
```

This builds `build/oscairn-arpeggiator.clap`. The CLAP headers are vendored in `third_party/clap`
(MIT; commit in `third_party/clap/upstream.json`), and the Oscairn SDK headers it uses (`beat.h`,
`assets.h`, `harmony.h`) in `third_party/oscairn-clap` (MIT; commit in its `upstream.json`).

## Use

- Put the arpeggiator in front of an instrument in a part's chain; in Oscairn, give the node the
  role `arpeggiator` so device profiles can find it. Phrases
  live in eight slots in the plugin state; the **Slot** parameter selects one. Load a phrase file through the host's
  preset loading (it goes to the selected slot), restore a saved state, or push one in on the note
  input ([format](doc/phrase-format.md#pushing-a-phrase-at-run-time)).
- In Oscairn, a slot's phrase can also name the library asset it came from. The plugin declares
  those assets optional: if one is deleted, the Performance still loads (Oscairn shows a notice)
  and the slot plays the copy embedded in the state.
- **Chord Source** Harmony plays the phrase on the part's chord as Oscairn reports it
  (`oscairn.harmony`) instead of the keys the arpeggiator holds, which still start and stop it.
  It is off by default; see the [plan](doc/plan.md#44-chord-source).
- `tools/midi_to_phrase.py clip.mid out.ophr --mode chord --chord 60,64,67` turns a MIDI clip into
  a chord-relative phrase (`--mode fixed` or `relative` for absolute or transposing phrases).
- `build/arp-render PHRASE [--set name=value]... on@0:60:100 off@2:60` prints what a phrase plays,
  offline and deterministically.

## Parameters

Switch, Hold (Sync-Off, Off, On), Key Mode (Sort, Thru, Direct, Sort+Direct, Thru+Direct),
Velocity Mode, Trigger (Gate, Toggle), Loop, Play Only, Unit Multiply, Quantize Value and Strength,
Swing, Velocity Rate, Gate Rate, Octave Range, Output Octave, Note and Velocity limits (a low limit
above the high one selects the outer ranges), Change Timing, Accent Threshold and Quantize,
Random SFX with its velocity settings, Fixed SD/BD, Sync Quantize, Slot, per-slot velocity and
gate offsets, and Chord Source (Own keys, Harmony).

## Releasing

A plugin's version changes whenever its shipped binary does, so every release (including the first
workflow build after hand-built packages) bumps it.

Bump the version in `CMakeLists.txt` and in the plugin descriptor (`src/plugin.cpp`; the release
scripts read it there), commit, then tag and push the tag:

```
git tag oscairn-v0.1.5
git push origin oscairn-v0.1.5
```

The [release workflow](.github/workflows/release.yml) builds the `.clap` for each platform, runs the
tests and the device dependency checks, and creates a GitHub Release holding
`oscairn-arpeggiator-<platform>.clap`, `licenses.tar.gz` and `oscairn-release.json`. The tag version
must match the version in the source; the release fails if it does not. To try the workflow without
a tag, run it manually (`workflow_dispatch`) with *dry run* checked: everything runs and the files
land as a workflow artifact instead of a release. The repo-specific facts (names, ids, licence) live
in `tools/release/release.conf`.

## Licence

MIT. See [LICENSE](LICENSE).
