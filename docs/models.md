# Models and hidden settings

This repository has **no model, preset or voicing data**. There is no model file
format, no model asset type, no model selector and no parameter whose default a
model sets: `Plugin` initializes every parameter to the default in
[parameters.md](parameters.md) and nothing replaces it (`src/plugin.cpp`). A
phrase is not a model either: it is the pattern the plugin plays, it lives in
the plugin state or in a file, and its format is documented in
[doc/phrase-format.md](../doc/phrase-format.md).

What the repository does have is a set of hidden settings: compile-time
constants that shape playback but are not CLAP parameters. They are listed here
with their type, value, source and effect so anyone can change them. The table
is checked against the code by `tests/test_docs.cpp` for the constants that are
reachable from a test (the `arp::` constants in `src/player.h` and
`src/phrase.h`); the `src/plugin.cpp` constants are in an anonymous namespace
and are not linked into the test, so they are documented but not checked.

## Hidden settings

| Name | Type | Value | Source | Effect |
| --- | --- | --- | --- | --- |
| `arp::kSlots` | `int` | 8 | `src/player.h:11` | Number of phrase slots; the Slot parameter and the slot offset parameters range over it. |
| `arp::kMaxHeld` | `int` | 32 | `src/player.h:12` | Most keys the arpeggiator holds at once; further keys are ignored (`Player::keyOn`). |
| `arp::kMaxList` | `int` | 64 | `src/player.h:14` | Size of the note list a track builds (`kMaxTemplate + kMaxHeld`, template notes plus held keys) (`Player::buildList`). |
| `arp::kMaxSounding` | `int` | 256 | `src/player.h:13` | Most notes sounding at once; a note beyond it is not started (`Player::noteOn`). |
| `arp::kMaxBlockEvents` | `int` | 128 | `src/player.h:17` | Most events one block may carry, note-offs included; generation stops while events sent plus notes sounding would pass it (`Player::room`, `Player::emit`). |
| `arp::kMinTempo` | `double` | 20 | `src/player.h:18` | Lowest host tempo the clock runs in (`arp::cleanTempo`). |
| `arp::kMaxTempo` | `double` | 999 | `src/player.h:18` | Highest host tempo the clock runs in (`arp::cleanTempo`). |
| `arp::kUnitPercent` | `int[10]` | 50, 66, 75, 100, 133, 150, 200, 266, 300, 400 | `src/player.h:29` | The Unit Multiply labels, percent; index is the parameter value. |
| `arp::kUnitTwelfths` | `int[10]` | 6, 8, 9, 12, 16, 18, 24, 32, 36, 48 | `src/player.h:30` | The Unit Multiply clock scale, twelfths; the tick clock runs at `12 / kUnitTwelfths[i]` of the phrase's speed (`Player::begin`, `ticksPerFrame_`). |
| `arp::kMaxSteps` | `uint32_t` | 65536 | `src/player.h:135` | Most moments one block handles (`1 << 16`); past that the arpeggio stops rather than hold up the audio thread (`Player::advanceTo`). |
| `arp::kMaxTracks` | `int` | 16 | `src/phrase.h:12` | Most tracks a phrase holds. |
| `arp::kMaxEvents` | `int` | 4096 | `src/phrase.h:13` | Most events a phrase holds, all tracks together. |
| `arp::kMaxTemplate` | `int` | 32 | `src/phrase.h:14` | Most template notes a track holds. |
| `arp::kMaxRecorded` | `int` | 2048 | `src/record.h:9` | Most notes one recording holds; further notes are not captured (`Recorder::keyOn`). |
| `arp::kMaxRandomize` | `int` | 4 | `src/phrase.h:15` | Most randomize ranges a track holds. |
| `arp::kMaxSfx` | `int` | 8 | `src/phrase.h:16` | Most SFX ranges a phrase holds. |
| `arp::kNameSize` | `int` | 64 | `src/phrase.h:17` | Bytes of a phrase's name and author. |
| `arp::kTagsSize` | `int` | 128 | `src/phrase.h:18` | Bytes of a phrase's tags. |
| `arp::kAnyCount` | `int` | 128 | `src/phrase.h:19` | The `maxHeld` value that means "any held count" (`Player::trackPlays`). |
| `kSysexId` | `uint8_t[6]` | `F0 7D 4F 50 48 52` | `src/plugin.cpp:107` | The system-exclusive header of a pushed phrase: the non-commercial manufacturer ID, then "OPHR" (`Plugin::sysex`, `doc/phrase-format.md`). |
| `kParamCount` | `int` | `kBaseCount + 16 + 3 + kTailCount` (28 + 16 + 3 + 2 = 49) | `src/plugin.cpp:87` | Number of CLAP parameters; the `params` extension reports this many. |
| `kInboxSize` | `size_t` | 1 << 18 (262144) | `src/plugin.cpp:108` | Bytes of the main-thread inbox a pushed phrase waits in; a larger push is dropped (`Plugin::sysex`). |

## Making your own

A phrase is the arpeggiator's pattern: write one in the
[phrase format](../doc/phrase-format.md), load it through the host's preset
loading into the selected slot, restore a saved state that embeds it, or push it
in on the note input. The repository ships no phrases; the format document is
meant for writing your own.

To change a hidden setting, edit the constant in the source named above and
rebuild (`cmake -S . -B build && cmake --build build`). The constants are
compile-time, so a change applies to every instance; there is no per-state or
per-model form.