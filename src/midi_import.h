// SPDX-License-Identifier: MIT
// Standard MIDI File import: a clip becomes a phrase (doc/phrase-format.md), as tools/midi_to_phrase.py does.
#pragma once
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace arp {

enum class ImportMode : uint8_t {
    Fixed,     // every note keeps its key (k)
    Relative,  // every note follows the lowest held key (r)
    Chord,     // chord tones become held-chord positions (p), other notes follow the lowest key (r)
};

struct MidiImportOptions {
    const char* name = "Imported";
    int bars = 0;       // loop length in bars of 4/4; 0: the clip's length rounded up to whole bars (at least one)
    int track = -1;     // only this track (from 0); -1: all tracks
    ImportMode mode = ImportMode::Chord;
    std::vector<int> chord;  // Chord mode: the keys the clip was played against; empty: the notes sounding at its first tick
    int root = -1;      // reference key for relative notes; -1: the chord's lowest key, else the first note's
};

// The phrase text for the clip, or an empty string with `error` set (a file that is not a Standard MIDI File, uses SMPTE time,
// is cut short or empty, or has more events than a phrase holds).
std::string importMidi(const uint8_t* data, size_t size, const MidiImportOptions& options, std::string& error);

}  // namespace arp
