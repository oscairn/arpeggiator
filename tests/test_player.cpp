// SPDX-License-Identifier: MIT
// One test per playback rule, on synthetic phrases. At 120 BPM and 48 kHz one tick (480 per quarter)
// is exactly 50 frames.
#include <algorithm>
#include <cmath>
#include <memory>
#include <string>
#include <tuple>
#include <vector>

#include "check.h"
#include "player.h"

#if defined(__x86_64__)
#include <xmmintrin.h>
#endif

using namespace arp;

namespace {

constexpr int kTick = 50;

struct Ev { int type; long frame; int key; int value; int velocity16; int channel; int bend; int32_t inputId; };
enum { ON, OFF, CC, BEND, PRESS };

struct Collect : Sink {
    std::vector<Ev> events;
    long base = 0;
    bool push(const Output& o) override {
        events.push_back({o.type == Output::NoteOn ? ON : o.type == Output::NoteOff ? OFF : o.type == Output::Control ? CC : o.type == Output::Bend ? BEND : PRESS,
                          base + long(o.frame), o.key, o.value, o.velocity, o.channel, o.bend, o.inputId});
        return true;
    }
};

struct Key { long tick; int kind; int key; int vel; uint64_t chord[2] = {0, 0}; };  // kind: 0 on, 1 off, 2 pedal, 3 harmony
Key on(long t, int k, int v = 100) { return {t, 0, k, v}; }
Key off(long t, int k) { return {t, 1, k, 0}; }
Key pedal(long t, bool down) { return {t, 2, 64, down ? 127 : 0}; }
Key harmony(long t, std::initializer_list<int> keys) {
    Key k{t, 3, 0, 0};
    for (int key : keys) k.chord[key / 64] |= uint64_t(1) << (key % 64);
    return k;
}

std::unique_ptr<Phrase> phrase(const std::string& body, const char* header = "length 1920") {
    auto p = std::make_unique<Phrase>();
    const std::string text = std::string("oscairn-phrase 1\n") + header + "\n" + body;
    char err[160] = {};
    if (!parsePhrase(text.data(), text.size(), *p, err, sizeof err)) { std::printf("  phrase error: %s\n", err); ++g_failures; }
    return p;
}

std::vector<Ev> render(const Phrase& ph, const Settings& s, std::vector<Key> keys, long ticks, int block = 256,
                       const Phrase* other = nullptr, std::vector<std::pair<long, Settings>> changes = {}) {
    Player p;
    p.setPhrase(0, &ph);
    if (other) p.setPhrase(1, other);
    p.setSettings(s);
    Collect c;
    Clock clock;
    const long total = ticks * kTick;
    std::stable_sort(keys.begin(), keys.end(), [](const Key& a, const Key& b) { return a.tick < b.tick; });
    size_t k = 0, ch = 0;
    for (long pos = 0; pos < total; pos += block) {
        const uint32_t n = uint32_t(std::min<long>(block, total - pos));
        c.base = pos;
        while (ch < changes.size() && changes[ch].first * kTick < pos + n && changes[ch].first * kTick <= pos) p.setSettings(changes[ch++].second);
        p.begin(clock, n, c);
        while (k < keys.size() && keys[k].tick * kTick < pos + n) {
            const uint32_t f = uint32_t(keys[k].tick * kTick - pos);
            if (keys[k].kind == 0) p.keyOn(f, 0, keys[k].key, keys[k].vel, int32_t(k));
            else if (keys[k].kind == 1) p.keyOff(f, 0, keys[k].key, -1);
            else if (keys[k].kind == 2) p.sustain(f, 0, keys[k].vel >= 64);
            else p.setHarmony(f, keys[k].chord);
            ++k;
        }
        p.end();
    }
    return c.events;
}

std::vector<int> onKeys(const std::vector<Ev>& ev, bool passThrough = false) {
    std::vector<int> out;
    for (const auto& e : ev) if (e.type == ON && (passThrough || e.inputId < 0)) out.push_back(e.key);
    return out;
}
std::vector<long> onTicks(const std::vector<Ev>& ev) {
    std::vector<long> out;
    for (const auto& e : ev) if (e.type == ON && e.inputId < 0) out.push_back(e.frame);
    return out;
}
std::vector<int> v(std::initializer_list<int> l) { return l; }

// Sixteen 1/16 notes, each at the given note-list position (p0 by default).
std::string steps(const char* select, std::initializer_list<const char*> sources, int count = 8, int gate = 60) {
    std::string s = std::string("track\n  select ") + select + "\n";
    int i = 0;
    for (int n = 0; n < count; ++n) {
        const char* src = sources.size() ? sources.begin()[n % sources.size()] : "p0";
        s += "  note " + std::to_string(n * 120) + " " + src + " v100 g" + std::to_string(gate) + "\n";
        ++i;
    }
    return s + "end\n";
}
const std::vector<Key> kTriad = {on(0, 60), on(0, 64), on(0, 67)};

}  // namespace

TEST(index_plays_positions_and_skips_missing) {
    auto ph = phrase(steps("index", {"p0", "p1", "p2", "p3"}, 4), "length 480");
    CHECK(onKeys(render(*ph, {}, kTriad, 480)) == v({60, 64, 67}));
}

TEST(index_last_clamps_and_index_first_falls_back) {
    auto last = phrase(steps("index-last", {"p0", "p3"}, 2), "length 240");
    CHECK(onKeys(render(*last, {}, kTriad, 240)) == v({60, 67}));
    auto first = phrase(steps("index-first", {"p1", "p5"}, 2), "length 240");
    CHECK(onKeys(render(*first, {}, kTriad, 240)) == v({64, 60}));
    // The fallback is the first held key even when template notes come first in the list.
    auto withTemplate = phrase("track\n  select index-first\n  keys template+held\n  template 48 a36\n  note 0 p9 v100 g60\nend\n", "length 240");
    CHECK(onKeys(render(*withTemplate, {}, kTriad, 240)) == v({60}));
}

TEST(bounce_bounce2_and_cycle_positions) {
    auto b = phrase(steps("bounce", {"p0", "p1", "p2", "p3", "p4", "p5"}, 6), "length 720");
    CHECK(onKeys(render(*b, {}, kTriad, 720)) == v({60, 64, 67, 64, 60, 64}));
    auto b2 = phrase(steps("bounce2", {"p0", "p1", "p2", "p3", "p4", "p5"}, 6), "length 720");
    CHECK(onKeys(render(*b2, {}, kTriad, 720)) == v({60, 64, 67, 67, 64, 60}));
    auto c = phrase(steps("cycle", {"p3", "p4", "p5"}, 3), "length 360");
    CHECK(onKeys(render(*c, {}, kTriad, 360)) == v({60, 64, 67}));
}

TEST(lift_raises_positions_past_the_threshold) {
    auto ph = phrase("track\n  select index-last\n  lift 1\n  note 0 p0 v100 g60\n  note 120 p3 v100 g60\nend\n", "length 240");
    // p0 below the lift plays as is; p3 clamps to the last key (no lift on non-zero positions).
    CHECK(onKeys(render(*ph, {}, {on(0, 60)}, 240)) == v({60, 72}));
}

TEST(walker_up_crosses_its_octaves_and_continues_across_loops) {
    auto ph = phrase("track\n  select up\n  octaves 2\n" + std::string("  note 0 p0 v100 g60\n  note 120 p0 v100 g60\n  note 240 p0 v100 g60\n  note 360 p0 v100 g60\nend\n"), "length 480");
    CHECK(onKeys(render(*ph, {}, kTriad, 960)) == v({60, 64, 67, 72, 76, 79, 60, 64}));
}

TEST(walker_down_updown_and_updown2) {
    auto d = phrase(steps("down", {}, 4), "length 480");
    CHECK(onKeys(render(*d, {}, kTriad, 480)) == v({67, 64, 60, 67}));
    auto ud = phrase(steps("updown", {}, 8), "length 960");
    CHECK(onKeys(render(*ud, {}, kTriad, 960)) == v({60, 64, 67, 64, 60, 64, 67, 64}));
    auto ud2 = phrase(steps("updown2", {}, 8), "length 960");
    CHECK(onKeys(render(*ud2, {}, kTriad, 960)) == v({60, 64, 67, 67, 64, 60, 60, 64}));
}

TEST(walker_random_stays_in_the_list_and_is_deterministic) {
    auto r = phrase(steps("random", {}, 8) , "length 960");
    const auto a = onKeys(render(*r, {}, kTriad, 960)), b = onKeys(render(*r, {}, kTriad, 960));
    CHECK(a == b);
    CHECK(a.size() == 8);
    for (int k : a) CHECK(k == 60 || k == 64 || k == 67);
    CHECK(std::count(a.begin(), a.end(), a[0]) < 8);
}

TEST(tracks_play_only_within_their_held_count) {
    auto ph = phrase("track\n  held 1 1\n  note 0 k40 v100 g60\nend\ntrack\n  held 2 2\n  note 0 k50 v100 g60\nend\n"
                     "track\n  held 3 any\n  note 0 k70 v100 g60\nend\n", "length 480");
    CHECK(onKeys(render(*ph, {}, {on(0, 60)}, 480)) == v({40}));
    CHECK(onKeys(render(*ph, {}, {on(0, 60), on(0, 62)}, 480)) == v({50}));
    CHECK(onKeys(render(*ph, {}, {on(0, 60), on(0, 62), on(0, 65), on(0, 69)}, 480)) == v({70}));
}

TEST(template_notes_follow_the_chord_and_snap_to_its_degrees) {
    // Template written in C; the minor 3rd and the 4th snap to the held major 3rd; 36 stays absolute.
    auto ph = phrase("track\n  keys template+held\n  template 60 c60 c63 c65 a36\n" + std::string(
                     "  note 0 p0 v100 g60\n  note 120 p1 v100 g60\n  note 240 p2 v100 g60\n  note 360 p3 v100 g60\n"
                     "  note 480 p4 v100 g60\nend\n"), "length 960");
    CHECK(onKeys(render(*ph, {}, {on(0, 62), on(0, 66), on(0, 69)}, 960)) == v({62, 66, 66, 36, 62}));
    auto upper = phrase("track\n  keys template+upper\n  template 60 a36\n  note 0 p1 v100 g60\n  note 120 p2 v100 g60\nend\n", "length 240");
    CHECK(onKeys(render(*upper, {}, kTriad, 240)) == v({64, 67}));
}

TEST(key_mode_thru_keeps_played_order) {
    auto ph = phrase(steps("index", {"p0", "p1", "p2"}, 3), "length 360");
    Settings s;
    s.keyMode = KeyMode::Thru;
    CHECK(onKeys(render(*ph, s, {on(0, 67), on(0, 60), on(0, 64)}, 360)) == v({67, 60, 64}));
    s.keyMode = KeyMode::Sort;
    CHECK(onKeys(render(*ph, s, {on(0, 67), on(0, 60), on(0, 64)}, 360)) == v({60, 64, 67}));
}

TEST(direct_passes_keys_and_plays_only_controllers) {
    auto ph = phrase("track\n  note 0 p0 v100 g60\n  cc 0 74 20\nend\n", "length 480");
    Settings s;
    s.keyMode = KeyMode::Direct;
    const auto ev = render(*ph, s, {on(0, 60), off(200, 60)}, 480);
    CHECK(onKeys(ev, true) == v({60}));
    CHECK(ev[0].inputId == 0);
    CHECK(std::count_if(ev.begin(), ev.end(), [](const Ev& e) { return e.type == CC && e.key == 74 && e.value == 20; }) == 1);
    s.keyMode = KeyMode::SortDirect;
    CHECK(onKeys(render(*ph, s, {on(0, 60)}, 480), true) == v({60, 60}));
}

TEST(velocity_original_thru_rates_and_clamps) {
    auto ph = phrase("track\n  note 0 p0 v80 g60\nend\n", "length 480");
    Settings s;
    auto vel = [&](int keyVel) { const auto ev = render(*ph, s, {on(0, 60, keyVel)}, 480); return ev.empty() ? -1 : ev[0].value; };
    CHECK_EQ(vel(30), 80);
    s.velocityMode = VelocityMode::Thru;
    CHECK_EQ(vel(30), 30);
    s.velocityMode = VelocityMode::Original;
    s.velocityRate = 50;
    CHECK_EQ(vel(30), 40);
    s.velocityRate = 0;
    CHECK_EQ(vel(30), 1);
    s.velocityRate = 200;
    CHECK_EQ(vel(30), 127);
    s.velocityRate = 100;
    s.slotVelocityOffset[0] = -50;
    CHECK_EQ(vel(30), 40);
}

TEST(gate_rate_scales_gates_with_a_one_tick_minimum) {
    auto ph = phrase("track\n  note 0 p0 v80 g100\nend\n", "length 480");
    Settings s;
    auto len = [&]() { const auto ev = render(*ph, s, {on(0, 60)}, 480); return ev.size() < 2 ? -1 : ev[1].frame - ev[0].frame; };
    CHECK_EQ(len(), 100 * kTick);
    s.gateRate = 50;
    CHECK_EQ(len(), 50 * kTick);
    s.gateRate = 0;
    CHECK_EQ(len(), 1 * kTick);
    s.gateRate = 100;
    s.slotGateOffset[0] = 100;
    CHECK_EQ(len(), 200 * kTick);
}

TEST(unit_multiply_scales_time_exactly) {
    auto ph = phrase(steps("index", {"p0"}, 2), "length 240");
    Settings s;
    s.unit = 6;  // 200 %
    auto t = onTicks(render(*ph, s, kTriad, 480));
    CHECK(t.size() >= 2 && t[1] - t[0] == 240 * kTick);
    s.unit = 1;  // 66 %: two thirds
    t = onTicks(render(*ph, s, kTriad, 480));
    CHECK(t.size() >= 2 && t[1] - t[0] == 80 * kTick);
}

TEST(quantize_strength_and_swing) {
    auto ph = phrase("track\n  note 0 p0 v80 g10\n  note 100 p0 v80 g10\n  note 240 p0 v80 g10\nend\n", "length 480");
    Settings s;
    s.quantizeTicks = 120;
    s.quantizeStrength = 100;
    CHECK(onTicks(render(*ph, s, {on(0, 60)}, 480)) == std::vector<long>({0, 120 * kTick, 240 * kTick}));
    s.quantizeStrength = 50;
    CHECK(onTicks(render(*ph, s, {on(0, 60)}, 480)) == std::vector<long>({0, 110 * kTick, 240 * kTick}));
    s.quantizeStrength = 100;
    s.swing = 40;  // the second grid position is late
    CHECK(onTicks(render(*ph, s, {on(0, 60)}, 480)) == std::vector<long>({0, 160 * kTick, 240 * kTick}));
    s.swing = 167;  // measured: a sum past 120 is not limited; the late position goes past the next grid line
    CHECK(onTicks(render(*ph, s, {on(0, 60)}, 480)) == std::vector<long>({0, 240 * kTick, 287 * kTick}));
}

TEST(octave_range_climbs_each_pass_and_widens_walkers) {
    auto ph = phrase("track\n  note 0 p0 v80 g10\nend\n", "length 120");
    Settings s;
    s.octaveRange = 2;
    CHECK(onKeys(render(*ph, s, {on(0, 60)}, 480)) == v({60, 72, 84, 60}));
    s.octaveRange = -1;
    CHECK(onKeys(render(*ph, s, {on(0, 60)}, 360)) == v({60, 48, 60}));
    auto up = phrase(steps("up", {}, 4), "length 480");
    s.octaveRange = 1;
    CHECK(onKeys(render(*up, s, {on(0, 60), on(0, 64)}, 480)) == v({60, 64, 72, 76}));
}

TEST(walker_span_has_no_ceiling_beyond_the_parameters) {
    std::string body = "track\n  select up\n  octaves 4\n";
    for (int i = 0; i < 7; ++i) body += "  note " + std::to_string(i * 60) + " p0 v100 g10\n";
    auto ph = phrase(body + "end\n", "length 480");
    Settings s;
    s.octaveRange = 3;  // four walked octaves plus three: seven octaves from key 24
    CHECK(onKeys(render(*ph, s, {on(0, 24)}, 420)) == v({24, 36, 48, 60, 72, 84, 96}));
}

TEST(output_octave_moves_chord_notes_but_not_absolute_template_notes) {
    auto ph = phrase("track\n  keys template+held\n  template 60 a36\n  note 0 p0 v100 g60\n  note 120 p1 v100 g60\nend\n", "length 240");
    Settings s;
    s.outputOctave = 1;
    CHECK(onKeys(render(*ph, s, {on(0, 60)}, 240)) == v({36, 72}));
}

TEST(hold_off_stops_at_release) {
    auto ph = phrase(steps("index", {"p0"}, 4, 200), "length 480");
    const auto ev = render(*ph, {}, {on(0, 60), off(130, 60)}, 960);
    CHECK(onKeys(ev).size() == 2);
    CHECK(ev.back().type == OFF && ev.back().frame == 130 * kTick);  // the sounding note ends with the arp
}

TEST(hold_on_keeps_playing_and_a_new_gesture_replaces_the_chord) {
    auto ph = phrase(steps("index", {"p0"}, 4, 30), "length 480");
    Settings s;
    s.hold = HoldMode::On;
    const auto ev = render(*ph, s, {on(0, 60), off(10, 60), on(450, 62), off(460, 62)}, 900);
    CHECK(onKeys(ev) == v({60, 60, 60, 60, 62, 62, 62, 62}));
}

TEST(chord_source_harmony_plays_the_hosts_chord_while_own_keys_hold_the_arp) {
    auto ph = phrase(steps("index", {"p0", "p1", "p2", "p0"}, 4, 30), "length 480");
    Settings s;
    s.harmonyChord = true;
    // Own key 84 starts it; the phrase walks the host's chord, which changes at 480 and empties at 960
    // (the last chord stays); releasing 84 stops it.
    const std::vector<Key> keys = {harmony(0, {48, 52, 55}), on(0, 84, 90), harmony(480, {50, 53, 57}), harmony(960, {}), off(1440, 84)};
    const auto ev = render(*ph, s, keys, 1920);
    CHECK(onKeys(ev) == v({48, 52, 55, 48, 50, 53, 57, 50, 50, 53, 57, 50}));
    // Own keys: the option off, or no chord from the host yet.
    CHECK(onKeys(render(*ph, {}, keys, 480)) == v({84, 84}));  // index: one key, p1 and p2 missing
    CHECK(onKeys(render(*ph, s, {on(0, 84)}, 480)) == v({84, 84}));
    // Velocity Thru gives the host's keys the velocity of the held key.
    s.velocityMode = VelocityMode::Thru;
    Settings own = s;
    own.harmonyChord = false;
    auto velocities = [](const std::vector<Ev>& ev) { std::vector<int> o; for (const auto& e : ev) if (e.type == ON) o.push_back(e.velocity16); return o; };
    CHECK(velocities(render(*ph, s, keys, 480)) == velocities(render(*ph, own, {on(0, 48, 90), on(0, 52, 90), on(0, 55, 90)}, 480)));
    // Hold On keeps the arp going after the release, on the chord the host has now.
    s.velocityMode = VelocityMode::Original;
    s.hold = HoldMode::On;
    CHECK(onKeys(render(*ph, s, {harmony(0, {48, 52, 55}), on(0, 84), off(10, 84), harmony(480, {50, 53, 57})}, 960)) ==
          v({48, 52, 55, 48, 50, 53, 57, 50}));
}

TEST(sync_off_runs_silently_and_resumes_in_place) {
    auto ph = phrase(steps("index", {"p0", "p0", "p0", "p0"}, 4, 60), "length 480");
    Settings s;
    s.hold = HoldMode::SyncOff;
    // Released during the second step, pressed again during the fourth: the phrase did not restart.
    const auto ev = render(*ph, s, {on(0, 60), off(130, 60), on(300, 62)}, 480);
    CHECK(onTicks(ev) == std::vector<long>({0, 120 * kTick, 360 * kTick}));
    // The note sounding at the release ends there.
    long secondOff = -1;
    for (const auto& e : ev) if (e.type == OFF && e.frame > 120 * kTick && secondOff < 0) secondOff = e.frame;
    CHECK_EQ(secondOff, 130 * kTick);
    s.hold = HoldMode::Off;
    const auto t2 = onTicks(render(*ph, s, {on(0, 60), off(130, 60), on(300, 62)}, 480));
    CHECK(t2 == std::vector<long>({0, 120 * kTick, 300 * kTick, 420 * kTick}));
}

TEST(toggle_trigger_starts_and_stops_with_gestures) {
    auto ph = phrase(steps("index", {"p0"}, 4, 30), "length 480");
    Settings s;
    s.trigger = TriggerMode::Toggle;
    CHECK(onKeys(render(*ph, s, {on(0, 60), off(10, 60), on(250, 60), off(260, 60)}, 960)).size() == 3);
    // A chord pressed together is one toggle: the second gesture stops the arpeggio for good.
    CHECK(onKeys(render(*ph, s, {on(0, 60), on(0, 64), off(10, 60), off(10, 64), on(250, 60), on(250, 64), off(260, 60), off(260, 64)}, 960)).size() == 3);
}

TEST(loop_off_plays_one_pass) {
    auto ph = phrase(steps("index", {"p0"}, 4, 30), "length 480");
    Settings s;
    s.loop = false;
    CHECK(onKeys(render(*ph, s, {on(0, 60)}, 1440)).size() == 4);
}

TEST(note_and_velocity_limits_with_inverted_ranges) {
    auto ph = phrase("track\n  note 0 p0 v100 g60\nend\n", "length 480");
    Settings s;
    s.noteLow = 72;  // above high: arp below 60 and above 72
    s.noteHigh = 59;
    const auto ev = render(*ph, s, {on(0, 65)}, 480);
    CHECK(ev.empty());  // outside the limits: neither arpeggiated nor passed through
    CHECK(onKeys(render(*ph, s, {on(0, 50)}, 480)) == v({50}));
    Settings vs;
    vs.velocityLow = 90;
    vs.velocityHigh = 40;
    const auto quiet = render(*ph, vs, {on(0, 60, 60)}, 480);
    CHECK(onKeys(quiet).empty());                         // not arpeggiated ...
    CHECK(quiet.size() == 1 && quiet[0].inputId == 0);   // ... but played as it is
    CHECK(onKeys(render(*ph, vs, {on(0, 60, 100)}, 480)) == v({60}));
}

TEST(play_only_silences_played_keys) {
    auto ph = phrase("track\n  note 0 p0 v100 g60\nend\n", "length 480");
    Settings s;
    s.keyMode = KeyMode::SortDirect;
    s.playOnly = true;
    CHECK(onKeys(render(*ph, s, {on(0, 60)}, 480), true) == v({60}));
}

TEST(accent_adds_accent_tracks_for_one_pass) {
    auto ph = phrase("track\n  note 0 k40 v100 g10\n  note 240 k40 v100 g10\nend\ntrack\n  accent\n  note 0 k90 v100 g10\nend\n", "length 480");
    Settings s;
    s.accentThreshold = 100;
    s.accentQuantize = false;
    CHECK(onKeys(render(*ph, s, {on(0, 60, 80)}, 960)) == v({40, 40, 40, 40}));
    CHECK(onKeys(render(*ph, s, {on(0, 60, 110)}, 960)) == v({90, 40, 40, 40, 40}));
    s.accentThreshold = 0;
    CHECK(onKeys(render(*ph, s, {on(0, 60, 127)}, 480)) == v({40, 40}));
}

TEST(random_sfx_plays_at_release_within_its_ranges) {
    auto ph = phrase("track\n  note 0 p0 v100 g60\nend\n", "length 480\nsfx 120 122 30 50 100");
    Settings s;
    s.sfxKeyVelocity = false;
    // A release the arpeggio plays on through sounds an SFX note; the last release, which ends it, none.
    const auto ev = render(*ph, s, {on(0, 60, 90), on(0, 64, 90), off(200, 60), off(400, 64)}, 600);
    const auto keys = onKeys(ev);
    int sfx = 0;
    for (int k : keys) sfx += k >= 120;
    CHECK(sfx == 1);
    for (const auto& e : ev) if (e.type == ON && e.key >= 120) CHECK(e.value >= 30 && e.value <= 50 && e.key <= 122);
    long sfxOn = -1, sfxOff = -1;
    for (const auto& e : ev) if (e.key >= 120) (e.type == ON ? sfxOn : sfxOff) = e.frame;
    CHECK(sfxOn == 200 * kTick && sfxOff == 300 * kTick);  // at the release, for its own gate
    CHECK(onKeys(render(*ph, s, {on(0, 60, 90), off(200, 60)}, 480)).size() == 1);  // the only key: no SFX
    s.sfxKeyVelocity = true;
    s.sfxVelocityOffset = 10;
    for (const auto& e : render(*ph, s, {on(0, 60, 90), on(0, 64, 90), off(200, 60)}, 480)) if (e.type == ON && e.key >= 120) CHECK_EQ(e.value, 100);
    s.randomSfx = false;
    CHECK(onKeys(render(*ph, s, {on(0, 60, 90), on(0, 64, 90), off(200, 60)}, 480)).size() == 1);  // switched off: the arp note alone
}

TEST(fixed_sd_bd_maps_kick_and_snare_variants) {
    auto ph = phrase("track\n  keys template+held\n  template 48 a35 a40 a42\n  note 0 p0 v100 g10\n  note 0 p1 v100 g10\n  note 0 p2 v100 g10\nend\n", "length 480");
    Settings s;
    s.fixedSdBd = true;
    auto k = onKeys(render(*ph, s, {on(0, 60)}, 100));
    std::sort(k.begin(), k.end());
    CHECK(k == v({36, 38, 42}));
}

TEST(controllers_need_the_held_count_and_the_chord_filter) {
    auto ph = phrase("track\n  held 2 any\n  cc 0 1 64\n  bend 0 100\nend\ntrack\n  chords 0x001 0x7ffffffff\n  cc 10 2 5\nend\n", "length 480");
    auto count = [](const std::vector<Ev>& ev, int type) { return std::count_if(ev.begin(), ev.end(), [type](const Ev& e) { return e.type == type; }); };
    auto one = render(*ph, {}, {on(0, 62)}, 480);
    CHECK(count(one, BEND) == 0);
    CHECK(count(one, CC) == 0);  // root D is outside the second track's C-only filter
    auto two = render(*ph, {}, {on(0, 60), on(0, 64), on(0, 67)}, 480);
    CHECK(count(two, BEND) == 1);
    CHECK(count(two, CC) == 2);
}

TEST(change_timing_measure_waits_for_the_pass_end) {
    auto a = phrase(steps("index", {"p0"}, 4, 30), "length 480");
    auto b = phrase("track\n  note 0 k90 v100 g30\n  note 120 k90 v100 g30\n  note 240 k90 v100 g30\n  note 360 k90 v100 g30\nend\n", "length 480");
    Settings s, t;
    t.slot = 1;
    auto keys = onKeys(render(*a, s, {on(0, 60)}, 960, 50, b.get(), {{130, t}}));
    CHECK(keys == v({60, 60, 60, 60, 90, 90, 90, 90}));
    s.changeTiming = t.changeTiming = ChangeTiming::Realtime;
    keys = onKeys(render(*a, s, {on(0, 60)}, 960, 50, b.get(), {{130, t}}));
    CHECK(keys == v({60, 60, 90, 90, 90, 90, 90, 90}));
}

TEST(sync_quantize_waits_for_the_grid) {
    auto ph = phrase(steps("index", {"p0"}, 2, 30), "length 240");
    Settings s;
    s.syncQuantize = 480;
    const auto t = onTicks(render(*ph, s, {on(100, 60)}, 960));
    CHECK(!t.empty() && t[0] == 480 * kTick);
}

TEST(output_does_not_depend_on_block_size) {
    auto ph = phrase("track\n  select updown\n  octaves 2\n  note 0 p0 v90 g70\n  note 90 p0 v80 g200\n  note 333 p0 v70 g5\n  cc 400 7 9\nend\n", "length 480");
    Settings s;
    s.swing = 30;
    s.quantizeStrength = 60;
    s.octaveRange = 1;
    const std::vector<Key> keys = {on(3, 60), on(17, 64), off(700, 64), on(900, 67), off(1500, 60)};
    const auto a = render(*ph, s, keys, 2000, 37), b = render(*ph, s, keys, 2000, 512);
    CHECK(a.size() == b.size());
    bool same = a.size() == b.size();
    for (size_t i = 0; same && i < a.size(); ++i) same = a[i].type == b[i].type && a[i].frame == b[i].frame && a[i].key == b[i].key && a[i].value == b[i].value;
    CHECK(same);
}

TEST(randomize_moves_keys_within_its_window) {
    auto ph = phrase("track\n  randomize 0 127 0 127 0 2 0 0\n" + std::string(
                     "  note 0 p0 v100 g10\n  note 60 p0 v100 g10\n  note 120 p0 v100 g10\n  note 180 p0 v100 g10\n"
                     "  note 240 p0 v100 g10\n  note 300 p0 v100 g10\nend\n"), "length 480");
    const auto k = onKeys(render(*ph, {}, {on(0, 60)}, 480));
    CHECK(k.size() == 6);
    for (int x : k) CHECK(x >= 60 && x <= 62);
    CHECK(std::count(k.begin(), k.end(), 60) < 6);
}

TEST(relative_and_fallback_sources) {
    auto ph = phrase("track\n  root 60\n  note 0 r67 v100 g10\n  note 120 p3/k30 v100 g10\n  note 240 p0/k30 v100 g10\nend\n", "length 480");
    CHECK(onKeys(render(*ph, {}, {on(0, 62)}, 480)) == v({69, 30, 62}));
}

TEST(style_tracks_move_source_chords_to_the_held_chord) {
    // Written for C major 7: C E G B. Held D minor 7 (D F A C): root moves up 2, the 3rd and 7th flatten.
    auto ph = phrase("track\n  select style\n  style 0 2\n  note 0 k60 v100 g10\n  note 0 k64 v100 g10\n  note 0 k67 v100 g10\n"
                     "  note 0 k71 v100 g10\nend\n", "length 480");
    auto k = onKeys(render(*ph, {}, {on(0, 50), on(0, 53), on(0, 57), on(0, 60)}, 100));
    std::sort(k.begin(), k.end());
    CHECK(k == v({62, 65, 69, 72}));
}

TEST(root_transposed_style_notes_follow_the_measured_tables) {
    // Measured (reference phrases, source chord C major 7, held chords on C): table 1 moves E to E flat and B to C on C minor, and
    // B to B flat on C minor 7 and C 7.
    auto written = [&](int table) {
        return phrase(("track\n  select style\n  style 0 2\n  rule low 0 " + std::to_string(table) + " 0 6 0 127 1\n  rule mid 0 " + std::to_string(table) +
                       " 0 6 0 127 1\n  rule high 0 " + std::to_string(table) + " 0 6 0 127 1\n  note 0 k64 v80 g10\n  note 100 k71 v80 g10\nend\n").c_str(),
                      "length 480");
    };
    auto played = [&](int table, std::vector<Key> keys) { return onKeys(render(*written(table), {}, keys, 200)); };
    const std::vector<Key> minor = {on(0, 60), on(0, 63), on(0, 67)}, minor7 = {on(0, 60), on(0, 63), on(0, 67), on(0, 70)},
                           dominant7 = {on(0, 60), on(0, 64), on(0, 67), on(0, 70)};
    CHECK(played(1, minor) == v({63, 72}));
    CHECK(played(1, minor7) == v({63, 70}));
    CHECK(played(1, dominant7) == v({64, 70}));
}

TEST(root_fixed_style_notes_follow_the_measured_tables) {
    // Measured (reference phrases, source chord C major 7): root fixed with table 0 leaves a note as written whatever chord is held;
    // with table 2 a note by itself moves to the chord's tone nearby (E to E flat on C minor, B to C on C major, B to B flat on C 7).
    auto written = [&](int table) {
        return phrase(("track\n  select style\n  style 0 2\n  rule low 1 " + std::to_string(table) + " 0 7 0 127 1\n  rule mid 1 " + std::to_string(table) +
                       " 0 7 0 127 1\n  rule high 1 " + std::to_string(table) + " 0 7 0 127 1\n  note 0 k64 v80 g10\n  note 100 k71 v80 g10\nend\n").c_str(),
                      "length 480");
    };
    auto played = [&](int table, std::vector<Key> keys) { return onKeys(render(*written(table), {}, keys, 200)); };
    const std::vector<Key> minor = {on(0, 60), on(0, 63), on(0, 67)}, major = {on(0, 60), on(0, 64), on(0, 67)},
                           dominant7 = {on(0, 60), on(0, 64), on(0, 67), on(0, 70)};
    CHECK(played(0, minor) == v({64, 71}));
    CHECK(played(0, dominant7) == v({64, 71}));
    CHECK(played(2, minor) == v({63, 72}));
    CHECK(played(2, major) == v({64, 72}));
    CHECK(played(2, dominant7) == v({64, 70}));
}

// Enough events that a sort which buffers (std::stable_sort does above a small size) would allocate.
static std::string manyControllers() {
    std::string t = "track\n";
    for (int i = 0; i < 400; ++i) t += "  cc " + std::to_string(i) + " 1 " + std::to_string(i % 128) + "\n";
    return t + "end\n";
}

TEST(processing_never_allocates) {
    if (!g_allocationCounting) { std::printf("  skipped: allocations cannot be counted in this build\n"); return; }
    auto ph = phrase("track\n  select updown\n  octaves 3\n  keys template+held\n  template 60 c64 a36\n  note 0 p0 v90 g70\n"
                     "  note 90 p1 v80 g200\n  cc 100 1 1\nend\ntrack\n  select style\n  note 0 k64 v100 g30\nend\n"
                     "track\n  accent\n  note 0 p0 v100 g30\nend\n" + manyControllers(), "length 480\nsfx 100 110 1 127 50");
    auto other = phrase(steps("random", {}, 4), "length 480");
    Settings s;
    s.accentThreshold = 64;
    s.swing = 20;
    s.quantizeStrength = 50;
    s.octaveRange = 2;
    Settings t = s;
    t.slot = 1;
    t.quantizeStrength = 80;
    g_allocations = 0;
    // render() itself allocates its vectors before and after; count only inside the player's calls.
    Player p;
    p.setPhrase(0, ph.get());
    p.setPhrase(1, other.get());
    Collect c;
    c.events.reserve(100000);
    Clock clock;
    g_countAllocations = true;
    p.setSettings(s);
    for (long pos = 0, i = 0; pos < 4000 * kTick; pos += 128, ++i) {
        if (i == 300) p.setSettings(t);
        p.begin(clock, 128, c);
        if (i % 20 == 1) p.keyOn(5, 0, 60 + int(i % 7), 70 + int(i % 50), -1);
        if (i % 20 == 15) p.keyOff(9, 0, 60 + int((i - 14) % 7), -1);
        if (i == 700) p.sustain(0, 0, true);
        if (i == 900) p.sustain(0, 0, false);
        p.end();
    }
    p.panic(0);
    g_countAllocations = false;
    CHECK_EQ(g_allocations, 0);
    CHECK(c.events.size() > 100);
}

TEST(reset_plays_as_a_new_player_and_never_allocates) {
    auto ph = phrase(steps("random", {}, 8), "length 960\nsfx 100 110 1 127 50");
    auto other = phrase(steps("up", {}, 4), "length 480");
    // Drives a player through `blocks` blocks of 256 frames: a triad and the host's chord, released half-way.
    auto drive = [](Player& p, int blocks, Collect& c) {
        Clock clock;
        const uint64_t chord[2] = {(uint64_t(1) << 50) | (uint64_t(1) << 53) | (uint64_t(1) << 57), 0};
        for (int i = 0; i < blocks; ++i) {
            c.base = long(i) * 256;
            p.begin(clock, 256, c);
            if (i == 3) { p.setHarmony(0, chord); p.keyOn(10, 0, 60, 90, -1); p.keyOn(10, 0, 64, 90, -1); p.keyOn(10, 0, 67, 90, -1); }
            if (i == blocks / 2) { p.keyOff(0, 0, 60, -1); p.keyOff(0, 0, 64, -1); p.keyOff(0, 0, 67, -1); }
            p.end();
        }
    };
    Settings s;
    s.harmonyChord = true;
    s.quantizeStrength = 50;
    Player used;
    used.setPhrase(0, ph.get());
    used.setPhrase(1, other.get());
    used.setSettings(s);
    Collect ignored;
    ignored.events.reserve(100000);
    drive(used, 1000, ignored);
    used.keyOn(0, 0, 72, 100, -1);  // left sounding: reset forgets it
    g_allocations = 0;
    g_countAllocations = true;
    used.reset();
    g_countAllocations = false;
    if (g_allocationCounting) CHECK_EQ(g_allocations, 0);
    Player fresh;
    fresh.setPhrase(0, ph.get());
    fresh.setPhrase(1, other.get());
    CHECK(used.idle());
    Settings t = s;
    t.harmonyChord = false;
    for (const Settings& next : {s, t}) {
        Player a = used, b = fresh;
        a.setSettings(next);
        b.setSettings(next);
        Collect ca, cb;
        drive(a, 200, ca);
        drive(b, 200, cb);
        CHECK(cb.events.size() > 8);
        CHECK(ca.events.size() == cb.events.size());
        bool same = ca.events.size() == cb.events.size();
        for (size_t i = 0; same && i < ca.events.size(); ++i)
            same = std::tie(ca.events[i].type, ca.events[i].frame, ca.events[i].key, ca.events[i].velocity16, ca.events[i].inputId) ==
                   std::tie(cb.events[i].type, cb.events[i].frame, cb.events[i].key, cb.events[i].velocity16, cb.events[i].inputId);
        CHECK(same);
    }
}

// Keys at times in seconds, rendered at `rate` with a host beat timeline (the free-running beat while
// stopped, starting at beat 0.3); events as (seconds, type, key, velocity).
static std::vector<std::tuple<double, int, int, int>> renderAt(double rate, const Phrase& ph, const Settings& s,
                                                        std::vector<std::tuple<double, int, int>> keys, double seconds) {
    Player p;
    p.setPhrase(0, &ph);
    p.setSettings(s);
    Collect c;
    Clock clock;
    clock.sampleRate = rate;
    clock.hasBeats = true;
    const long total = long(seconds * rate);
    size_t k = 0;
    for (long pos = 0; pos < total; pos += 100) {
        const uint32_t n = uint32_t(std::min<long>(100, total - pos));
        clock.beats = 0.3 + pos * 2.0 / rate;
        c.base = pos;
        p.begin(clock, n, c);
        while (k < keys.size() && std::ceil(std::get<0>(keys[k]) * rate) < pos + n) {
            const uint32_t f = uint32_t(std::ceil(std::get<0>(keys[k]) * rate) - pos);
            if (std::get<2>(keys[k])) p.keyOn(f, 0, std::get<1>(keys[k]), std::get<2>(keys[k]), -1);
            else p.keyOff(f, 0, std::get<1>(keys[k]), -1);
            ++k;
        }
        p.end();
    }
    std::vector<std::tuple<double, int, int, int>> out;
    for (const auto& e : c.events) out.emplace_back(e.frame / rate, e.type, e.key, e.velocity16);
    return out;
}

TEST(timing_is_the_same_at_every_sample_rate) {
    auto ph = phrase(steps("updown", {}, 16, 60) + "track\n  note 37 p0 v70 g333\n  cc 500 1 64\nend\n", "length 1920");
    Settings s;
    s.unit = 4;  // 133 %: phrase ticks are not whole frames at any rate
    s.swing = 30;
    s.quantizeStrength = 40;
    s.syncQuantize = 240;
    s.octaveRange = 1;
    const std::vector<std::tuple<double, int, int>> keys = {{0.1234, 60, 100}, {0.1234, 64, 90}, {0.1234, 67, 80},
                                                            {2.7182, 60, 0}, {2.7182, 64, 0}, {2.7182, 67, 0}};
    const double rates[] = {44100, 48000, 88200, 96000, 192000};
    const auto ref = renderAt(48000, *ph, s, keys, 4.0);
    CHECK(ref.size() > 25);
    for (double rate : rates) {
        const auto got = renderAt(rate, *ph, s, keys, 4.0);
        CHECK_EQ(got.size(), ref.size());
        for (size_t i = 0; i < std::min(got.size(), ref.size()); ++i) {
            CHECK(std::get<1>(got[i]) == std::get<1>(ref[i]) && std::get<2>(got[i]) == std::get<2>(ref[i]) &&
                  std::get<3>(got[i]) == std::get<3>(ref[i]));
            // Each event lands on the first frame at or after its time: within one frame of each rate.
            CHECK(std::fabs(std::get<0>(got[i]) - std::get<0>(ref[i])) <= 1.0 / rate + 1.0 / 48000 + 1e-9);
        }
    }
}

TEST(root_fixed_style_voices_move_together_to_the_held_chord) {
    // Measured (a reference phrase): G B E G written for C maj7, root fixed, plays G C E G on C, A C F A on
    // D minor 7 and F B D F on G 7: tones in the voices' register, four-tone chords without their root,
    // every tone covered, least motion, ties upward.
    auto ph = phrase("track\n  select style\n  style 0 2\n  rule low 1 2 0 7 0 127 1\n  rule mid 1 2 0 7 0 127 1\n"
                     "  rule high 1 2 0 7 0 127 1\n  note 0 k55 v80 g10\n  note 0 k59 v80 g10\n  note 0 k64 v80 g10\n"
                     "  note 0 k67 v80 g10\nend\n", "length 480");
    auto voiced = [&](std::vector<Key> keys) { auto k = onKeys(render(*ph, {}, keys, 100)); std::sort(k.begin(), k.end()); return k; };
    CHECK(voiced({on(0, 60), on(0, 64), on(0, 67)}) == v({55, 60, 64, 67}));
    CHECK(voiced({on(0, 62), on(0, 65), on(0, 69), on(0, 72)}) == v({57, 60, 65, 69}));
    CHECK(voiced({on(0, 55), on(0, 59), on(0, 62), on(0, 65)}) == v({53, 59, 62, 65}));
}

TEST(an_accent_started_mid_phrase_silences_normal_notes_for_a_quarter) {
    // Measured (a reference phrase): normal-track notes in the accent's first quarter note are left out when the
    // accent starts after the phrase; one starting with the phrase leaves them in.
    auto ph = phrase("track\n  note 0 k40 v100 g10\n  note 600 k41 v100 g10\n  note 840 k42 v100 g10\n  note 1200 k43 v100 g10\nend\n"
                     "track\n  accent\n  note 0 k90 v100 g10\nend\n", "length 1920");
    Settings s;
    s.accentThreshold = 100;
    s.accentQuantize = false;
    CHECK(onKeys(render(*ph, s, {on(0, 60, 80), on(500, 64, 110)}, 1900)) == v({40, 90, 43}));  // 41 and 42 fall in 500..980
    CHECK(onKeys(render(*ph, s, {on(0, 60, 110)}, 1900)) == v({90, 40, 41, 42, 43}));
}

// Records every event with its note identity, and accepts only `accept` per block (-1: all).
struct Strict : Sink {
    struct E { Output::Type type; uint32_t frame; int32_t id; int key; long block; };
    std::vector<E> events;
    int accept = -1, taken = 0;
    long block = 0;
    bool push(const Output& o) override {
        if (accept >= 0 && taken >= accept) return false;
        ++taken;
        events.push_back({o.type, o.frame, o.id, o.key, block});
        return true;
    }
};

TEST(a_degenerate_phrase_is_capped_per_block_without_losing_notes_or_position) {
    // A one-tick loop at 3840 per quarter, 999 BPM and unit 50 % (the fastest clock): ~10 passes per frame, far more than
    // the cap per 128-frame block, with eight keys held.
    auto ph = phrase("track\n  select up\n  note 0 p0 v100 g1\nend\n", "ppq 3840\nlength 1");
    Settings s;
    s.unit = 0;  // 50 %: the fastest clock
    Player p;
    p.setPhrase(0, ph.get());
    p.setSettings(s);
    Strict c;
    Clock clock;
    clock.tempo = 999;
    const int keys[8] = {60, 62, 64, 65, 67, 69, 71, 72};
    for (int b = 0; b < 700; ++b) {
        c.block = b;
        c.taken = 0;
        p.begin(clock, 128, c);
        if (b == 0) for (int k : keys) p.keyOn(0, 0, k, 100, -1);
        if (b == 400) for (int k : keys) p.keyOff(0, 0, k, -1);
        p.end();
    }
    std::vector<int> perBlock(700, 0);
    for (const auto& e : c.events) ++perBlock[e.block];
    CHECK(*std::max_element(perBlock.begin(), perBlock.end()) <= kMaxBlockEvents);
    CHECK(*std::max_element(perBlock.begin(), perBlock.begin() + 400) >= kMaxBlockEvents - 20);  // it did hit the cap
    long ons = 0, offs = 0;
    std::vector<int> open;
    for (const auto& e : c.events) {
        if (e.type == Output::NoteOn) {
            CHECK_EQ(e.key, keys[ons % 8]);  // none lost or repeated: the walk goes on where it was
            ++ons; open.push_back(e.id);
        } else {
            ++offs;
            auto it = std::find(open.begin(), open.end(), e.id);
            CHECK(it != open.end());
            if (it != open.end()) open.erase(it);
        }
    }
    CHECK(ons > 400 * 40);
    CHECK_EQ(ons, offs);
    CHECK(open.empty());
}

TEST(b_tempo_is_sanitized_to_a_range) {
    auto ph = phrase(steps("up", {}, 8));
    auto run = [&](double tempo) {
        Settings s;
        Clock clock;
        clock.tempo = tempo;
        Player p;
        p.setPhrase(0, ph.get());
        p.setSettings(s);
        Collect c;
        for (int b = 0; b < 400; ++b) {
            c.base = long(b) * 128;
            p.begin(clock, 128, c);
            if (b == 0) p.keyOn(0, 0, 60, 100, -1);
            p.end();
        }
        return c.events.size() * 1000003u + (c.events.empty() ? 0 : size_t(c.events.back().frame));
    };
    const size_t at120 = run(120), lowest = run(kMinTempo), highest = run(kMaxTempo);
    CHECK(lowest != at120 && highest != at120 && highest != lowest);
    CHECK_EQ(run(std::nan("")), at120);
    CHECK_EQ(run(0), at120);
    CHECK_EQ(run(-90), at120);
    CHECK_EQ(run(1e9), highest);
    CHECK_EQ(run(1e300), highest);
    CHECK_EQ(run(5), lowest);
    CHECK(cleanTempo(INFINITY) == 120 && cleanTempo(-INFINITY) == 120);
}

TEST(c_a_host_that_refuses_events_leaves_no_stuck_note_and_no_orphan_note_off) {
    // A note every 500 frames lasting 400; the host refuses all but n events per block for three blocks
    // of 128, then takes everything for three, over and over.
    auto ph = phrase("track\n  select up\n  note 0 p0 v100 g8\n  note 10 p0 v100 g8\n  note 20 p0 v100 g8\n  note 30 p0 v100 g8\nend\n", "length 40");
    for (int n = 0; n <= 3; ++n) {
        Settings s;
        Player p;
        p.setPhrase(0, ph.get());
        p.setSettings(s);
        Strict c;
        Clock clock;
        for (int b = 0; b < 700; ++b) {
            c.block = b;
            c.taken = 0;
            c.accept = b < 600 && b % 6 < 3 ? n : -1;
            p.begin(clock, 128, c);
            if (b == 0) { p.keyOn(0, 0, 60, 100, -1); p.keyOn(0, 0, 64, 100, -1); p.keyOn(0, 0, 67, 100, -1); }
            if (b == 500) { p.keyOff(0, 0, 60, -1); p.keyOff(0, 0, 64, -1); p.keyOff(0, 0, 67, -1); }
            p.end();
        }
        std::vector<int> open;
        bool orphan = false;
        long ons = 0;
        for (const auto& e : c.events) {
            if (e.type == Output::NoteOn) { open.push_back(e.id); ++ons; }
            else {
                auto it = std::find(open.begin(), open.end(), e.id);
                orphan |= it == open.end();
                if (it != open.end()) open.erase(it);
            }
        }
        CHECK(ons > 100);
        CHECK(!orphan);
        CHECK(open.empty());
        CHECK(p.idle());
        if (open.size() || orphan || !p.idle()) std::printf("  accepting %d per block\n", n);
    }
}

TEST(d_event_times_stay_inside_the_block_and_in_order) {
    auto ph = phrase(steps("up", {}, 8));
    Settings s;
    Player p;
    p.setPhrase(0, ph.get());
    p.setSettings(s);
    Strict c;
    Clock clock;
    for (int b = 0; b < 200; ++b) {
        const uint32_t frames = b % 7 == 3 ? 0 : 128;
        c.block = b;
        c.taken = 0;
        c.accept = b % 5 == 4 ? 1 : -1;
        p.begin(clock, frames, c);
        if (b == 1) { p.keyOn(frames ? 127 : 0, 0, 60, 100, -1); p.keyOn(0, 0, 64, 100, -1); }
        if (b == 60) p.panic(0);
        if (b == 61) { p.keyOn(5, 0, 62, 100, -1); p.keyOff(127, 0, 62, -1); }
        p.end();
        uint32_t last = 0;
        bool empty = frames == 0;
        for (const auto& e : c.events) {
            if (e.block != b) continue;
            CHECK(!empty);
            CHECK(e.frame < 128);
            CHECK(e.frame >= last);
            last = e.frame;
        }
    }
}

// Drives `blocks` blocks of 128 frames; `at(block, p)` runs inside each block, after begin.
template <class F> void drive(Player& p, Strict& c, int blocks, F at, int first = 0) {
    Clock clock;
    for (int b = first; b < first + blocks; ++b) { c.block = b; p.begin(clock, 128, c); at(b); p.end(); }
}
long countIn(const Strict& c, long from, long to, Output::Type type) {
    long n = 0;
    for (const auto& e : c.events) n += e.block >= from && e.block < to && e.type == type;
    return n;
}

TEST(stop_releases_the_arpeggio_clears_the_latch_and_keeps_hold) {
    auto ph = phrase(steps("up", {}, 4));
    Settings s;
    s.hold = HoldMode::On;
    Player p;
    p.setPhrase(0, ph.get());
    p.setSettings(s);
    Strict c;
    drive(p, c, 400, [&](int b) {
        if (b == 1) { p.keyOn(0, 0, 60, 100, -1); p.keyOff(5, 0, 60, -1); }  // latched
        if (b == 300) p.stop(7);
    });
    CHECK(countIn(c, 0, 300, Output::NoteOn) > 2);
    CHECK_EQ(countIn(c, 300, 400, Output::NoteOn), 0);  // nothing after STOP until a key
    long offsAtStop = 0;
    for (const auto& e : c.events) offsAtStop += e.block == 300 && e.type == Output::NoteOff && e.frame == 7;
    CHECK(offsAtStop <= 1);
    const long ons = countIn(c, 0, 400, Output::NoteOn);
    CHECK_EQ(countIn(c, 0, 400, Output::NoteOff), ons);
    CHECK(p.idle());
    // Hold is still On: the next key latches again and starts from the top of the phrase.
    drive(p, c, 300, [&](int b) {
        if (b == 401) { p.keyOn(0, 0, 62, 100, -1); p.keyOff(5, 0, 62, -1); }
    }, 400);
    CHECK(countIn(c, 400, 700, Output::NoteOn) > 2);
    long first = -1;
    for (const auto& e : c.events) if (e.block >= 400 && e.type == Output::NoteOn) { first = e.key; break; }
    CHECK_EQ(first, 62);
}

TEST(stop_with_nothing_running_sends_nothing_and_twice_changes_nothing) {
    auto ph = phrase(steps("up", {}, 4));
    Settings s;
    Player p;
    p.setPhrase(0, ph.get());
    p.setSettings(s);
    Strict c;
    drive(p, c, 3, [&](int) { p.stop(0); p.stop(0); });
    CHECK(c.events.empty());
    drive(p, c, 10, [&](int b) { if (b == 3) p.keyOn(0, 0, 60, 100, -1); if (b == 6) { p.stop(3); p.stop(3); } }, 3);
    CHECK_EQ(countIn(c, 0, 13, Output::NoteOff), countIn(c, 0, 13, Output::NoteOn));
    CHECK_EQ(countIn(c, 7, 13, Output::NoteOn), 0);
}

TEST(a_note_between_its_on_and_off_gets_one_off_at_the_stop_frame) {
    auto ph = phrase("track\n  select up\n  note 0 p0 v100 g8000\nend\n", "length 1920");
    Settings s;
    Player p;
    p.setPhrase(0, ph.get());
    p.setSettings(s);
    Strict c;
    drive(p, c, 4, [&](int b) { if (b == 0) p.keyOn(0, 0, 60, 100, -1); if (b == 2) p.stop(50); });
    CHECK_EQ(countIn(c, 0, 4, Output::NoteOn), 1);
    CHECK_EQ(countIn(c, 0, 4, Output::NoteOff), 1);
    for (const auto& e : c.events) if (e.type == Output::NoteOff) CHECK(e.block == 2 && e.frame == 50);
}

TEST(a_key_after_the_stop_frame_starts_afresh_and_one_before_it_is_stopped) {
    auto ph = phrase("track\n  select up\n  note 0 p0 v100 g8000\nend\n", "length 1920");
    Settings s;
    Player p;
    p.setPhrase(0, ph.get());
    p.setSettings(s);
    Strict c;
    drive(p, c, 3, [&](int b) { if (b == 1) { p.keyOn(10, 0, 60, 100, -1); p.stop(20); p.keyOn(30, 0, 64, 100, -1); } });
    CHECK_EQ(countIn(c, 0, 3, Output::NoteOn), 2);
    CHECK_EQ(countIn(c, 0, 3, Output::NoteOff), 1);  // the first, at 20; the second is still sounding
    drive(p, c, 1, [&](int) { p.stop(0); }, 3);
    CHECK_EQ(countIn(c, 0, 4, Output::NoteOff), 2);
}

TEST(stop_leaves_played_keys_that_pass_through_and_releases_those_the_pedal_holds) {
    Settings s;
    s.on = false;  // keys pass through
    Player p;
    p.setSettings(s);
    Strict c;
    drive(p, c, 3, [&](int b) {
        if (b == 0) { p.keyOn(0, 0, 60, 100, -1); p.sustain(1, 0, true); p.keyOn(2, 0, 64, 100, -1); p.keyOff(3, 0, 64, -1); }
        if (b == 1) p.stop(9);
        if (b == 2) { p.sustain(0, 0, false); }
    });
    // 64 was held by the pedal: released at the stop frame; 60 is held by the finger and untouched.
    CHECK_EQ(countIn(c, 0, 3, Output::NoteOff), 1);
    for (const auto& e : c.events) if (e.type == Output::NoteOff) CHECK(e.key == 64 && e.block == 1 && e.frame == 9);
    drive(p, c, 1, [&](int) { p.keyOff(0, 0, 60, -1); }, 3);
    CHECK_EQ(countIn(c, 0, 4, Output::NoteOff), 2);
    // PANIC still ends them all.
    Player q;
    q.setSettings(s);
    Strict d;
    drive(q, d, 2, [&](int b) { if (b == 0) q.keyOn(0, 0, 60, 100, -1); if (b == 1) q.panic(4); });
    CHECK_EQ(countIn(d, 0, 2, Output::NoteOff), 1);
}

TEST(d_every_note_on_has_one_note_off_through_stops_and_panics) {
    uint32_t r = 777;
    auto rnd = [&](int n) { r ^= r << 13; r ^= r >> 17; r ^= r << 5; return int(r % uint32_t(n)); };
    auto ph = phrase(steps("up", {}, 6));
    for (int round = 0; round < 40; ++round) {
        Settings s;
        s.on = rnd(5) != 0;
        s.hold = HoldMode(rnd(3));
        Player p;
        p.setPhrase(0, ph.get());
        p.setSettings(s);
        Strict c;
        bool keys[4] = {}, pedalDown = false;
        bool quiet_ = false;
        std::vector<int> quiet;
        drive(p, c, 300, [&](int b) {
            bool wasQuiet = quiet_;
            if (rnd(6) == 0) {
                const int k = rnd(4);
                if (keys[k]) p.keyOff(rnd(128), 0, 60 + k, -1); else p.keyOn(rnd(128), 0, 60 + k, 100, -1);
                keys[k] = !keys[k];
                if (keys[k]) quiet_ = wasQuiet = false;
            }
            if (rnd(30) == 0) { pedalDown = !pedalDown; p.sustain(rnd(128), 0, pedalDown); }
            if (rnd(40) == 0) { Settings t = s; t.hold = HoldMode(rnd(3)); p.setSettings(t); }
            if (rnd(25) == 0) { p.stop(rnd(128)); quiet_ = true; }
            else if (rnd(60) == 0) { p.panic(rnd(128)); for (auto& k : keys) k = false; quiet_ = true; }
            if (wasQuiet) quiet.push_back(b);
        });
        // Release everything still held, then every note must be closed.
        drive(p, c, 3, [&](int b) {
            if (b == 300) { for (int k = 0; k < 4; ++k) if (keys[k]) p.keyOff(0, 0, 60 + k, -1); p.sustain(0, 0, false); p.stop(0); }
        }, 300);
        std::vector<int> open;
        bool orphan = false;
        for (const auto& e : c.events) {
            if (e.type == Output::NoteOn) open.push_back(e.id);
            else {
                auto it = std::find(open.begin(), open.end(), e.id);
                orphan |= it == open.end();
                if (it != open.end()) open.erase(it);
            }
        }
        CHECK(!orphan);
        CHECK(open.empty());
        for (int b : quiet) CHECK_EQ(countIn(c, b, b + 1, Output::NoteOn), 0);
    }
}

TEST(d_a_block_of_no_frames_sends_nothing_and_the_note_off_waits) {
    Settings s;
    s.on = false;  // keys pass through
    Player p;
    Strict c;
    Clock clock;
    const uint32_t frames[4] = {128, 0, 0, 128};
    for (int b = 0; b < 4; ++b) {
        c.block = b;
        p.begin(clock, frames[b], c);
        if (b == 0) { p.setSettings(s); p.keyOn(10, 0, 60, 100, -1); }
        if (b == 1) p.keyOff(0, 0, 60, -1);
        p.end();
        long n = 0;
        for (const auto& e : c.events) n += e.block == b;
        if (frames[b] == 0) CHECK_EQ(n, 0);
    }
    CHECK_EQ(c.events.size(), 2u);  // the on, then the off at the start of the next block with frames
    CHECK(c.events.size() == 2 && c.events[1].type == Output::NoteOff && c.events[1].block == 3 && c.events[1].frame == 0);
    CHECK(p.idle());
}

TEST(work_per_block_stays_bounded_for_any_phrase_and_clock) {
    // Random phrases, settings, tempos, block sizes and keys: no block handles more than kMaxSteps
    // moments, so the audio thread is never held up. The first case alone needs far more than that: a
    // one-tick loop at 3840 per quarter, 50 %, at the fastest tempo.
    uint32_t r = 12345;
    auto rnd = [&](int n) { r ^= r << 13; r ^= r >> 17; r ^= r << 5; return int(r % uint32_t(n)); };
    const char* selects[] = {"index", "index-last", "index-first", "bounce", "bounce2", "cycle", "up", "down", "updown", "updown2", "random", "style"};
    const char* keyLists[] = {"held", "template+held", "template+upper"};
    const int ppqs[] = {24, 96, 480, 3840};
    for (int c = 0; c < 300; ++c) {
        const int ppq = c ? ppqs[rnd(4)] : 3840;
        const int length = c ? 1 + rnd(rnd(2) ? 8 : 8000) : 1;
        std::string text = "ppq " + std::to_string(ppq) + "\nlength " + std::to_string(length);
        std::string body;
        for (int t = 0, tracks = 1 + rnd(3); t < tracks; ++t) {
            body += std::string("track\n  select ") + selects[rnd(12)] + "\n  keys " + keyLists[rnd(3)] + "\n  template 60 c64 a36\n";
            if (rnd(4) == 0) body += "  accent\n";
            if (rnd(3) == 0) body += "  held " + std::to_string(1 + rnd(3)) + " any\n";
            long tick = 0;
            for (int e = 0, n = rnd(40); e < n; ++e) {
                tick += rnd(3) ? 0 : rnd(length + 1);  // many on one tick, some past the end
                const std::string at = std::to_string(tick);
                if (rnd(4) == 0) body += "  cc " + at + " 74 " + std::to_string(rnd(128)) + "\n";
                else body += "  note " + at + " p" + std::to_string(rnd(4)) + (rnd(2) ? "+1" : "") + " v" + std::to_string(1 + rnd(127)) +
                             " g" + std::to_string(1 + rnd(2000)) + "\n";
            }
            body += "end\n";
        }
        auto ph = phrase(body, text.c_str());
        Settings s;
        s.unit = c ? rnd(10) : 0;
        s.hold = HoldMode(rnd(3));
        s.loop = rnd(4) != 0;
        s.octaveRange = rnd(7) - 3;
        s.quantizeStrength = rnd(2) ? 0 : rnd(101);
        s.swing = rnd(241) - 120;
        s.accentThreshold = rnd(2) ? 0 : 1 + rnd(127);
        s.syncQuantize = rnd(2) ? 0 : 120;
        Player p;
        p.setPhrase(0, ph.get());
        p.setSettings(s);
        Collect sink;
        Clock clock;
        clock.tempo = c ? 20 * std::pow(50.0, rnd(1001) / 1000.0) : 30000;  // 20 .. 1000 BPM
        const uint32_t block = c ? 1 + rnd(2048) : 1024;
        uint32_t most = 0;
        for (int b = 0; b < 40; ++b) {
            sink.events.clear();
            p.begin(clock, block, sink);
            for (uint32_t k = 0, n = rnd(3), f = 0; k < n; ++k) {
                f = std::max(f, uint32_t(rnd(int(block))));  // input in frame order
                const int key = 48 + rnd(24);
                if (rnd(3)) p.keyOn(f, 0, key, 1 + rnd(127), -1);
                else p.keyOff(f, 0, key, -1);
            }
            p.end();
            most = std::max(most, p.steps());
        }
        CHECK(most <= Player::kMaxSteps);
    }
}

namespace {
// Flush-to-zero with denormal inputs read as zero, as some plugins leave it on a host's audio thread.
struct FlushToZero {
#if defined(__aarch64__)
    uint64_t saved;
    FlushToZero() { asm volatile("mrs %0, fpcr" : "=r"(saved)); asm volatile("msr fpcr, %0" ::"r"(saved | (uint64_t(1) << 24))); }
    ~FlushToZero() { asm volatile("msr fpcr, %0" ::"r"(saved)); }
#elif defined(__x86_64__)
    unsigned saved = _mm_getcsr();
    FlushToZero() { _mm_setcsr(saved | 0x8040); }
    ~FlushToZero() { _mm_setcsr(saved); }
#endif
};
}  // namespace

TEST(phrases_play_the_same_with_flush_to_zero) {
    // The patterns of the arps in three converted Performances that stalled hosted (with an event on
    // tick 0): a two-key octave climb for 1-2 held keys, a three-key one for exactly 3, and 1/16 up/down.
    auto two = phrase("track\n  keys template+held\n  held 1 2\n  note 0 p0 v100 g120\n  note 120 p1 v100 g120\n"
                      "  note 240 p0+1 v100 g120\n  note 360 p1+1 v100 g120\n  note 480 p0+2 v100 g120\n  note 600 p1+2 v100 g120\nend\n",
                      "length 960\nmeter 2 4");
    auto three = phrase("track\n  keys template+held\n  held 3 3\n  note 0 p0 v100 g120\n  note 120 p1 v100 g120\n"
                        "  note 240 p2 v100 g120\n  note 360 p0+1 v100 g120\n  note 480 p1+1 v100 g120\n  note 600 p2+1 v100 g120\nend\n",
                        "length 960\nmeter 2 4");
    auto updown = phrase(steps("updown", {}, 16, 100), "length 1920");
    const std::vector<std::vector<Key>> chords = {{on(10, 60)}, {on(10, 60), on(10, 64)}, kTriad};
    for (const Phrase* ph : {two.get(), three.get(), updown.get()})
        for (const auto& keys : chords) {
            const auto plain = render(*ph, {}, keys, 4000, 64);
            FlushToZero ftz;
            const auto flushed = render(*ph, {}, keys, 4000, 64);
            CHECK_EQ(flushed.size(), plain.size());
            CHECK(onKeys(flushed) == onKeys(plain) && onTicks(flushed) == onTicks(plain));
        }
}

TEST(a_phrase_replacing_the_playing_slot_carries_on_in_place) {
    // A phrase pushed or loaded into the slot that is playing takes over where the pass is, not by
    // replaying every event the pass has already passed at once.
    auto a = phrase(steps("index", {"p0"}, 4, 30), "length 480");
    auto b = phrase("track\n  note 0 k90 v100 g30\n  note 120 k91 v100 g30\n  note 240 k92 v100 g30\n  note 360 k93 v100 g30\nend\n", "length 480");
    Player p;
    p.setPhrase(0, a.get());
    p.setSettings({});
    Collect c;
    Clock clock;
    for (long tick = 0; tick < 600; ++tick) {  // one-tick blocks; b replaces a between the blocks at tick 300
        if (tick == 300) p.setPhrase(0, b.get());
        c.base = tick * kTick;
        p.begin(clock, kTick, c);
        if (tick == 0) p.keyOn(0, 0, 60, 100, -1);
        p.end();
    }
    CHECK(onKeys(c.events) == v({60, 60, 60, 93, 90}));
    CHECK(onTicks(c.events) == std::vector<long>({0, 120 * kTick, 240 * kTick, 360 * kTick, 480 * kTick}));
}

TEST(a_real_time_slot_change_inside_a_block_plays_the_new_phrase) {
    // The schedule follows the phrase at once: the old phrase's schedule must not index the new one.
    auto a = phrase(steps("index", {"p0"}, 4, 30), "length 480");
    auto b = phrase("track\n  note 0 k90 v100 g30\nend\n", "length 480");
    Settings s, t;
    s.changeTiming = t.changeTiming = ChangeTiming::Realtime;
    t.slot = 1;
    Player p;
    p.setPhrase(0, a.get());
    p.setPhrase(1, b.get());
    p.setSettings(s);
    Collect c;
    Clock clock;
    p.begin(clock, 480 * kTick, c);
    p.keyOn(0, 0, 60, 100, -1);
    p.advance(130 * kTick);
    p.setSettings(t);
    p.end();
    CHECK(onKeys(c.events) == v({60, 60}));  // b's only note, at tick 0, is behind the pass position
    p.begin(clock, 480 * kTick, c);
    p.end();
    CHECK(onKeys(c.events) == v({60, 60, 90}));
}

TEST(a_played_key_pressed_again_ends_its_earlier_pass_through_note) {
    Settings s;
    s.on = false;
    for (int32_t id : {7, -1}) {
        Player p;
        p.setSettings(s);
        Collect c;
        Clock clock;
        p.begin(clock, 1000, c);
        p.keyOn(0, 0, 60, 100, id);
        p.keyOn(100, 0, 60, 100, id);
        p.keyOff(200, 0, 60, id);
        p.end();
        std::vector<int> types;
        for (const auto& e : c.events) types.push_back(e.type);
        CHECK(types == v({ON, OFF, ON, OFF}));
        CHECK(p.idle());
    }
}

TEST(a_slot_change_undone_before_the_bar_does_not_happen) {
    auto a = phrase(steps("index", {"p0"}, 4, 30), "length 480");
    auto b = phrase("track\n  note 0 k90 v100 g30\n  note 120 k90 v100 g30\n  note 240 k90 v100 g30\n  note 360 k90 v100 g30\nend\n", "length 480");
    Settings s, t;
    t.slot = 1;
    // Measure timing: Slot goes to 2 at tick 130 and back to 1 at tick 200, before the bar line at 480.
    CHECK(onKeys(render(*a, s, {on(0, 60)}, 960, 50, b.get(), {{130, t}, {200, s}})) == v({60, 60, 60, 60, 60, 60, 60, 60}));
}
