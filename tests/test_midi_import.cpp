// SPDX-License-Identifier: MIT
#include <memory>
#include <string>
#include <vector>

#include "check.h"
#include "midi_import.h"
#include "phrase.h"

using namespace arp;

namespace {
void vlq(std::vector<uint8_t>& o, uint32_t v) {
    uint8_t b[5];
    int n = 0;
    b[n++] = v & 0x7F;
    while (v >>= 7) b[n++] = 0x80 | (v & 0x7F);
    while (n) o.push_back(b[--n]);
}
// A format 0 file: events are (tick, bytes) in order.
std::vector<uint8_t> smf(const std::vector<std::pair<uint32_t, std::vector<uint8_t>>>& events, uint16_t ppq = 96) {
    std::vector<uint8_t> body;
    uint32_t last = 0;
    for (const auto& [t, e] : events) { vlq(body, t - last); last = t; body.insert(body.end(), e.begin(), e.end()); }
    body.insert(body.end(), {0, 0xFF, 0x2F, 0});
    std::vector<uint8_t> f = {'M', 'T', 'h', 'd', 0, 0, 0, 6, 0, 0, 0, 1, uint8_t(ppq >> 8), uint8_t(ppq), 'M', 'T', 'r', 'k',
                              uint8_t(body.size() >> 24), uint8_t(body.size() >> 16), uint8_t(body.size() >> 8), uint8_t(body.size())};
    f.insert(f.end(), body.begin(), body.end());
    return f;
}
// The same clip as tools/test_midi_to_phrase.py: a C major triad at tick 0, then E5 and F4 against it.
std::vector<uint8_t> clip() {
    return smf({{0, {0x90, 60, 100}}, {0, {0x90, 64, 100}}, {0, {0x90, 67, 100}}, {48, {0x80, 60, 0}}, {48, {0x80, 64, 0}}, {48, {0x80, 67, 0}},
                {96, {0x90, 76, 80}}, {120, {0x80, 76, 0}}, {144, {0x90, 65, 80}}, {168, {0x90, 65, 0}}, {168, {0xB0, 74, 32}}, {180, {0xE0, 0, 64}}});
}
bool has(const std::string& text, const char* line) { return text.find(std::string("\n") + line + "\n") != std::string::npos; }
}  // namespace

TEST(midi_import_chord_mode_matches_the_python_tool) {
    const auto f = clip();
    std::string err;
    MidiImportOptions o;
    o.name = "t";
    const std::string text = importMidi(f.data(), f.size(), o, err);
    CHECK(err.empty());
    CHECK(text.compare(0, 17, "oscairn-phrase 1\n") == 0);
    CHECK(has(text, "length 1920"));
    CHECK(has(text, "  note 0 p0 v100 g240"));      // gate scaled 96 -> 480 ppq
    CHECK(has(text, "  note 480 p1+1 v80 g120"));    // E5 is position 1 an octave up
    CHECK(has(text, "  note 720 r65 v80 g120"));     // F is not a chord tone
    CHECK(has(text, "  cc 840 74 32"));
    CHECK(has(text, "  bend 900 0"));
    CHECK(text.size() > 4 && text.compare(text.size() - 4, 4, "end\n") == 0);
    auto p = std::make_unique<Phrase>();
    char perr[128];
    CHECK(parsePhrase(text.data(), text.size(), *p, perr, sizeof perr));
}

TEST(midi_import_modes_bars_and_a_chord_given) {
    const auto f = clip();
    std::string err;
    MidiImportOptions o;
    o.mode = ImportMode::Fixed;
    const std::string fixed = importMidi(f.data(), f.size(), o, err);
    CHECK(has(fixed, "  note 480 k76 v80 g120"));
    CHECK(has(fixed, "  root 60"));
    o.mode = ImportMode::Chord;
    o.bars = 2;
    CHECK(has(importMidi(f.data(), f.size(), o, err), "length 3840"));
    o.bars = 0;
    o.chord = {60, 64, 67, 72};  // the clip was played against a chord that already has its octave
    CHECK(has(importMidi(f.data(), f.size(), o, err), "  note 0 p0 v100 g240"));
    o.chord = {64};
    CHECK(has(importMidi(f.data(), f.size(), o, err), "  note 0 r60 v100 g240"));  // not in this chord
}

TEST(midi_import_refuses_what_it_cannot_read) {
    std::string err;
    MidiImportOptions o;
    const uint8_t riff[] = {'R', 'I', 'F', 'F', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
    CHECK(importMidi(riff, sizeof riff, o, err).empty() && !err.empty());
    auto smpte = clip();
    smpte[12] = 0xE7;  // negative frames per second
    CHECK(importMidi(smpte.data(), smpte.size(), o, err).empty() && err.find("SMPTE") != std::string::npos);
    const auto f = clip();
    for (size_t cut = 0; cut < f.size(); ++cut) {  // every truncation: refused or imported, never a crash
        std::string e;
        (void)importMidi(f.data(), cut, o, e);
    }
    const auto empty = smf({});
    CHECK(importMidi(empty.data(), empty.size(), o, err).empty() && err.find("no notes") != std::string::npos);
    auto cut = f;
    cut.resize(30);
    CHECK(importMidi(cut.data(), cut.size(), o, err).empty());
}
