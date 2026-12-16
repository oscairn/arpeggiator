// SPDX-License-Identifier: MIT
#include "midi_import.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <map>
#include <tuple>

#include "phrase.h"

namespace arp {
namespace {

constexpr uint32_t kOutPpq = 480;
constexpr size_t kMaxFile = 16u << 20;

struct Raw { uint64_t tick; uint8_t status; uint8_t d0, d1; bool end; };
struct Note { uint32_t tick; int key, velocity; uint32_t gate; };
struct Other { uint32_t tick; std::string text; };

bool vlq(const uint8_t* b, size_t n, size_t& i, uint32_t& v) {
    v = 0;
    for (int k = 0; k < 4; ++k) {
        if (i >= n) return false;
        const uint8_t c = b[i++];
        v = v << 7 | (c & 0x7F);
        if (!(c & 0x80)) return true;
    }
    return false;
}

// Python's round(): halves to even.
uint32_t scaled(uint64_t tick, uint32_t ppq) { return uint32_t(std::nearbyint(double(tick) * kOutPpq / ppq)); }

bool readSmf(const uint8_t* d, size_t n, uint32_t& ppq, std::vector<std::vector<Raw>>& tracks, std::string& error) {
    auto be32 = [&](size_t i) { return uint32_t(d[i]) << 24 | uint32_t(d[i + 1]) << 16 | uint32_t(d[i + 2]) << 8 | d[i + 3]; };
    if (n < 14 || n > kMaxFile || std::string(reinterpret_cast<const char*>(d), 4) != "MThd") { error = "not a Standard MIDI File"; return false; }
    const uint32_t hlen = be32(4);
    const unsigned count = unsigned(d[10]) << 8 | d[11], div = unsigned(d[12]) << 8 | d[13];
    if (div & 0x8000) { error = "SMPTE time division is not supported"; return false; }
    if (!(div & 0x7FFF)) { error = "the clip has no ticks per quarter note"; return false; }
    ppq = div & 0x7FFF;
    size_t i = 8 + size_t(hlen);
    while (i + 8 <= n && tracks.size() < count) {
        const uint32_t len = be32(i + 4);
        const bool track = std::string(reinterpret_cast<const char*>(d + i), 4) == "MTrk";
        const size_t at = i + 8;
        if (len > n - at) { error = "the file is cut short"; return false; }
        i = at + len;
        if (!track) continue;
        std::vector<Raw> ev;
        uint64_t tick = 0;
        int running = -1;
        size_t j = at;
        while (j < at + len) {
            uint32_t delta;
            if (!vlq(d, at + len, j, delta)) { error = "the file is cut short"; return false; }
            tick += delta;
            if (j >= at + len) { error = "the file is cut short"; return false; }
            const uint8_t st = d[j];
            if (st == 0xFF) {
                if (j + 1 >= at + len) { error = "the file is cut short"; return false; }
                const uint8_t kind = d[j + 1];
                j += 2;
                uint32_t m;
                if (!vlq(d, at + len, j, m) || m > at + len - j) { error = "the file is cut short"; return false; }
                if (kind == 0x2F) { ev.push_back({tick, 0, 0, 0, true}); break; }
                j += m;
                continue;
            }
            if (st == 0xF0 || st == 0xF7) {
                ++j;
                uint32_t m;
                if (!vlq(d, at + len, j, m) || m > at + len - j) { error = "the file is cut short"; return false; }
                j += m;
                continue;
            }
            if (st & 0x80) { running = st; ++j; }
            else if (running < 0) { error = "running status without a status byte"; return false; }
            const int size = (running & 0xF0) == 0xC0 || (running & 0xF0) == 0xD0 ? 1 : 2;
            if (j + size > at + len) { error = "the file is cut short"; return false; }
            ev.push_back({tick, uint8_t(running), d[j], size == 2 ? d[j + 1] : uint8_t(0), false});
            j += size;
        }
        tracks.push_back(std::move(ev));
    }
    return true;
}

std::string source(int key, ImportMode mode, const std::vector<int>& chord) {
    char b[32];
    if (mode == ImportMode::Fixed) { std::snprintf(b, sizeof b, "k%d", key); return b; }
    if (mode == ImportMode::Chord) {
        for (size_t pos = 0; pos < chord.size(); ++pos) {
            if (chord[pos] % 12 != key % 12) continue;
            const int diff = key - chord[pos], octave = diff >= 0 ? diff / 12 : -((-diff + 11) / 12);
            if (octave) std::snprintf(b, sizeof b, "p%zu%+d", pos, octave);
            else std::snprintf(b, sizeof b, "p%zu", pos);
            return b;
        }
    }
    std::snprintf(b, sizeof b, "r%d", key);
    return b;
}

}  // namespace

std::string importMidi(const uint8_t* data, size_t size, const MidiImportOptions& o, std::string& error) {
    error.clear();
    uint32_t ppq = 0;
    std::vector<std::vector<Raw>> tracks;
    if (!readSmf(data, size, ppq, tracks, error)) return {};
    std::vector<Raw> events;
    for (size_t t = 0; t < tracks.size(); ++t)
        if (o.track < 0 || size_t(o.track) == t) events.insert(events.end(), tracks[t].begin(), tracks[t].end());
    std::stable_sort(events.begin(), events.end(), [](const Raw& a, const Raw& b) { return a.tick < b.tick; });

    std::map<int, std::vector<std::pair<uint32_t, int>>> open;  // key -> (start, velocity), first in first out
    std::vector<Note> notes;
    std::vector<Other> other;
    for (const Raw& e : events) {
        if (e.end) continue;
        const uint32_t t = scaled(e.tick, ppq);
        const int kind = e.status & 0xF0;
        char b[64];
        if (kind == 0x90 && e.d1 > 0) open[e.d0].push_back({t, e.d1});
        else if (kind == 0x80 || kind == 0x90) {
            auto& l = open[e.d0];
            if (!l.empty()) {
                const auto [t0, v] = l.front();
                l.erase(l.begin());
                notes.push_back({t0, e.d0, v, std::max<uint32_t>(1, t - t0)});
            }
        } else if (kind == 0xB0) { std::snprintf(b, sizeof b, "cc %u %d %d", t, e.d0, e.d1); other.push_back({t, b}); }
        else if (kind == 0xE0) { std::snprintf(b, sizeof b, "bend %u %d", t, (e.d0 | e.d1 << 7) - 8192); other.push_back({t, b}); }
        else if (kind == 0xD0) { std::snprintf(b, sizeof b, "pressure %u %d", t, e.d0); other.push_back({t, b}); }
    }
    uint32_t end = 0;
    for (const Note& n : notes) end = std::max(end, n.tick + n.gate);
    for (const Other& x : other) end = std::max(end, x.tick);
    for (auto& [key, l] : open)  // notes never released end with the clip
        for (auto [t0, v] : l) notes.push_back({t0, key, v, std::max<uint32_t>(1, end - t0)});
    if (notes.empty() && other.empty()) { error = "the clip has no notes or controllers"; return {}; }
    std::sort(notes.begin(), notes.end(), [](const Note& a, const Note& b) {
        return std::tie(a.tick, a.key, a.velocity, a.gate) < std::tie(b.tick, b.key, b.velocity, b.gate);
    });

    std::vector<int> chord = o.chord;
    if (o.mode == ImportMode::Chord && chord.empty() && !notes.empty())
        for (const Note& n : notes) if (n.tick == notes[0].tick) chord.push_back(n.key);
    std::sort(chord.begin(), chord.end());
    chord.erase(std::unique(chord.begin(), chord.end()), chord.end());
    const int root = o.root >= 0 ? o.root : !chord.empty() ? chord[0] : !notes.empty() ? notes[0].key : 60;
    const uint32_t bar = kOutPpq * 4;
    const uint32_t length = o.bars > 0 ? uint32_t(o.bars) * bar : std::max<uint32_t>(bar, (end + bar - 1) / bar * bar);

    std::vector<std::pair<uint32_t, std::string>> body;
    char line[160];
    for (const Note& n : notes) {
        if (n.tick >= length) continue;
        std::snprintf(line, sizeof line, "  note %u %s v%d g%u", n.tick, source(n.key, o.mode, chord).c_str(), n.velocity, n.gate);
        body.push_back({n.tick, line});
    }
    for (const Other& x : other) if (x.tick < length) body.push_back({x.tick, "  " + x.text});
    if (body.size() > size_t(kMaxEvents)) { error = "the clip has more events than a phrase holds"; return {}; }
    std::stable_sort(body.begin(), body.end(), [](const auto& a, const auto& b) { return a.first < b.first; });

    std::string name = o.name ? o.name : "Imported";
    std::replace(name.begin(), name.end(), '"', '\'');
    std::string out = "oscairn-phrase 1\nname \"" + name + "\"\nppq 480\nlength " + std::to_string(length) + "\nmeter 4 4\ntrack\n  select index\n  root " + std::to_string(root) + "\n";
    for (const auto& b : body) out += b.second + "\n";
    return out + "end\n";
}

}  // namespace arp
