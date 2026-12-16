// SPDX-License-Identifier: MIT
// Loads the built plugin and checks it as a host would: descriptor and ports, parameters, notes in and
// out at any block size, state round trip with phrases, phrase assets (found, or missing with the embedded
// copy playing), phrases pushed on the note input, and main-thread calls running while another thread
// processes (for ThreadSanitizer). With a states directory, the states saved by each published version open with
// their parameters (tests/states).
#include <clap/clap.h>
#ifdef _WIN32
#define NOMINMAX
#include <windows.h>
#else
#include <dlfcn.h>
#endif
#include <oscairn-clap/assets.h>
#include <oscairn-clap/beat.h>
#include <oscairn-clap/harmony.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
#include <string>
#include <thread>
#include <vector>

static int failures = 0;
#define CHECK(c) do { if (!(c)) { ++failures; std::printf("  %s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #c); } } while (0)

namespace {

std::atomic<int> callbacks{0};
const clap_host_t kHost = {CLAP_VERSION, nullptr, "test", "oscairn", "", "1",
                           [](const clap_host_t*, const char*) -> const void* { return nullptr; },
                           [](const clap_host_t*) {}, [](const clap_host_t*) {},
                           [](const clap_host_t*) { ++callbacks; }};
// A host that gives the free-running beat (oscairn.beat) in event space 0x4321.
constexpr uint16_t kBeatSpace = 0x4321;
const clap_host_event_registry_t kRegistry = {[](const clap_host_t*, const char* space, uint16_t* id) {
    if (std::strcmp(space, OSCAIRN_EVENT_SPACE_BEAT)) return false;
    *id = kBeatSpace;
    return true;
}};
const clap_host_t kBeatHost = {CLAP_VERSION, nullptr, "test", "oscairn", "", "1",
                               [](const clap_host_t*, const char* id) -> const void* { return std::strcmp(id, CLAP_EXT_EVENT_REGISTRY) ? nullptr : &kRegistry; },
                               [](const clap_host_t*) {}, [](const clap_host_t*) {}, [](const clap_host_t*) { ++callbacks; }};

// A host that gives the part's harmony (oscairn.harmony) in event space 0x4322.
constexpr uint16_t kHarmonySpace = 0x4322;
const clap_host_event_registry_t kHarmonyRegistry = {[](const clap_host_t*, const char* space, uint16_t* id) {
    if (std::strcmp(space, OSCAIRN_EVENT_SPACE_HARMONY)) return false;
    *id = kHarmonySpace;
    return true;
}};
const clap_host_t kHarmonyHost = {CLAP_VERSION, nullptr, "test", "oscairn", "", "1",
                                  [](const clap_host_t*, const char* id) -> const void* { return std::strcmp(id, CLAP_EXT_EVENT_REGISTRY) ? nullptr : &kHarmonyRegistry; },
                                  [](const clap_host_t*) {}, [](const clap_host_t*) {}, [](const clap_host_t*) { ++callbacks; }};
oscairn_event_harmony_t harmonyEvent(std::initializer_list<int> keys) {
    oscairn_event_harmony_t e{};
    e.header = {sizeof e, 0, kHarmonySpace, OSCAIRN_EVENT_HARMONY, 0};
    for (int k : keys) e.harmony.held[k / 64] |= uint64_t(1) << (k % 64);
    return e;
}

// A host with an asset store (oscairn.assets) holding one file, assetFile; empty: nothing resolves.
std::string assetFile;
const oscairn_host_assets_t kAssets = {[](const clap_host_t*, oscairn_asset_ref_t* ref, char* path, uint32_t cap, char* msg, uint32_t msgCap) {
    if (assetFile.empty()) return std::snprintf(msg, msgCap, "%s not found", ref->path), false;
    std::snprintf(path, cap, "%s", assetFile.c_str());
    if (!ref->sha256[0]) std::memset(ref->sha256, 'a', 64);  // the host fills in an unknown hash
    return true;
}, nullptr, nullptr};  // library_root (draft 2) and create (draft 3): this host has only resolve
const clap_host_t kAssetHost = {CLAP_VERSION, nullptr, "test", "oscairn", "", "1",
                                [](const clap_host_t*, const char* id) -> const void* { return std::strcmp(id, OSCAIRN_EXT_ASSETS) ? nullptr : &kAssets; },
                                [](const clap_host_t*) {}, [](const clap_host_t*) {}, [](const clap_host_t*) { ++callbacks; }};

struct InEvents {
    std::vector<std::vector<uint8_t>> events;
    clap_input_events_t api{this, [](const clap_input_events_t* l) { return uint32_t(static_cast<const InEvents*>(l->ctx)->events.size()); },
                            [](const clap_input_events_t* l, uint32_t i) {
                                return reinterpret_cast<const clap_event_header_t*>(static_cast<const InEvents*>(l->ctx)->events[i].data());
                            }};
    template <class T> void add(const T& e) { events.emplace_back(reinterpret_cast<const uint8_t*>(&e), reinterpret_cast<const uint8_t*>(&e) + sizeof e); }
};
struct OutEvents {
    struct Note { int type; int64_t frame; int key; int channel; int id; double velocity; };
    std::vector<Note> notes;
    int64_t base = 0;
    // Every event's time is checked against the block and the one before it; `limit` events are taken per block (-1: all).
    uint32_t frames = UINT32_MAX, last = 0;
    int limit = -1, taken = 0, bad = 0, all = 0, midis = 0;
    clap_output_events_t api{this, [](const clap_output_events_t* l, const clap_event_header_t* h) {
        auto* o = static_cast<OutEvents*>(l->ctx);
        if (h->time >= o->frames || h->time < o->last) ++o->bad;  // counted even when refused
        if (o->limit >= 0 && o->taken >= o->limit) return false;
        ++o->taken; ++o->all;
        o->last = h->time;
        if (h->type == CLAP_EVENT_MIDI) ++o->midis;
        if (h->type == CLAP_EVENT_NOTE_EXPRESSION) {
            const auto* n = reinterpret_cast<const clap_event_note_expression_t*>(h);
            o->notes.push_back({h->type, o->base + h->time, n->key, n->channel, n->note_id, n->value});
        }
        if (h->type == CLAP_EVENT_NOTE_ON || h->type == CLAP_EVENT_NOTE_OFF || h->type == CLAP_EVENT_NOTE_END || h->type == CLAP_EVENT_NOTE_CHOKE) {
            const auto* n = reinterpret_cast<const clap_event_note_t*>(h);
            o->notes.push_back({h->type, o->base + h->time, n->key, n->channel, n->note_id, n->velocity});
        }
        return true;
    }};
};

clap_event_note_t note(uint16_t type, uint32_t time, int key, double vel = 0.8, int id = -1) {
    clap_event_note_t e{};
    e.header = {sizeof e, time, CLAP_CORE_EVENT_SPACE_ID, type, 0};
    e.note_id = id; e.port_index = 0; e.channel = 0; e.key = int16_t(key); e.velocity = vel;
    return e;
}
clap_event_midi_t midi(uint8_t status, uint8_t d1, uint8_t d2) {
    clap_event_midi_t e{};
    e.header = {sizeof e, 0, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI, 0};
    e.port_index = 0; e.data[0] = status; e.data[1] = d1; e.data[2] = d2;
    return e;
}
clap_event_param_value_t param(clap_id id, double v) {
    clap_event_param_value_t e{};
    e.header = {sizeof e, 0, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_PARAM_VALUE, 0};
    e.param_id = id; e.note_id = -1; e.port_index = -1; e.channel = -1; e.key = -1; e.value = v;
    return e;
}

struct Instance {
    const clap_plugin_t* p;
    const clap_plugin_params_t* params;
    const clap_plugin_state_t* state;
    double beatOffset = -1;  // >= 0: send the free-running beat, pos / 24000 + beatOffset, each block
    clap_process_status status = CLAP_PROCESS_ERROR;  // of the last process call
    Instance(const clap_plugin_factory_t* f, const clap_host_t* host = &kHost) {
        p = f->create_plugin(f, host, "org.oscairn.arpeggiator");
        p->init(p);
        params = static_cast<const clap_plugin_params_t*>(p->get_extension(p, CLAP_EXT_PARAMS));
        state = static_cast<const clap_plugin_state_t*>(p->get_extension(p, CLAP_EXT_STATE));
        p->activate(p, 48000, 1, 4096);
        p->start_processing(p);
    }
    ~Instance() { p->stop_processing(p); p->deactivate(p); p->destroy(p); }
    // Renders `frames`, delivering each timed input in the block that contains it.
    void run(OutEvents& out, std::vector<std::pair<long, std::vector<uint8_t>>> in, long frames, uint32_t block, long start = 0, long playingUntil = -1,
             long jumpAt = -1) {
        size_t k = 0;
        for (long pos = start; pos < start + frames; pos += block) {
            const uint32_t n = uint32_t(std::min<long>(block, start + frames - pos));
            InEvents ev;
            if (beatOffset >= 0) {
                oscairn_event_beat_t be{};
                be.header = {sizeof be, 0, kBeatSpace, OSCAIRN_EVENT_BEAT, 0};
                be.beats = clap_beattime(std::llround((pos / 24000.0 + beatOffset) * CLAP_BEATTIME_FACTOR));
                be.tempo = 120;
                ev.add(be);
            }
            while (k < in.size() && in[k].first < pos + n) {
                ev.events.push_back(in[k].second);
                reinterpret_cast<clap_event_header_t*>(ev.events.back().data())->time = uint32_t(std::max<long>(0, in[k].first - pos));
                ++k;
            }
            out.base = pos;
            out.frames = n; out.last = 0; out.taken = 0;
            clap_event_transport_t tr{};
            tr.header = {sizeof tr, 0, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_TRANSPORT, 0};
            tr.flags = CLAP_TRANSPORT_HAS_TEMPO | CLAP_TRANSPORT_HAS_BEATS_TIMELINE | (pos < playingUntil ? CLAP_TRANSPORT_IS_PLAYING : 0);
            // Beats follow the frames (120 BPM, 48 kHz), plus ten beats once past jumpAt.
            const double beats = pos / 24000.0 + (jumpAt >= 0 && pos >= jumpAt ? 10 : 0);
            tr.song_pos_beats = clap_beattime(std::llround(beats * CLAP_BEATTIME_FACTOR));
            tr.tempo = 120;
            clap_process_t b{};
            b.steady_time = pos; b.frames_count = n; b.transport = &tr; b.in_events = &ev.api; b.out_events = &out.api;
            status = p->process(p, &b);
        }
    }
};
template <class T> std::pair<long, std::vector<uint8_t>> at(long frame, const T& e) {
    return {frame, std::vector<uint8_t>(reinterpret_cast<const uint8_t*>(&e), reinterpret_cast<const uint8_t*>(&e) + sizeof e)};
}

struct Stream {
    std::string data;
    size_t pos = 0;
    clap_ostream_t out{this, [](const clap_ostream_t* s, const void* b, uint64_t n) -> int64_t {
        static_cast<Stream*>(s->ctx)->data.append(static_cast<const char*>(b), n); return int64_t(n); }};
    clap_istream_t in{this, [](const clap_istream_t* s, void* b, uint64_t n) -> int64_t {
        auto* st = static_cast<Stream*>(s->ctx);
        const size_t k = std::min<size_t>(n, std::min<size_t>(7, st->data.size() - st->pos));  // short reads on purpose
        std::memcpy(b, st->data.data() + st->pos, k); st->pos += k; return int64_t(k); }};
};

const char* kUp = "oscairn-phrase 1\nname \"up\"\nlength 480\ntrack\n  select up\n  note 0 p0 v100 g60\n  note 120 p0 v100 g60\n"
                  "  note 240 p0 v100 g60\n  note 360 p0 v100 g60\nend\n";

std::string stateWith(const char* phrase, int slot = 0) {
    std::string t = phrase;
    return "oscairn-arpeggiator 1\nslot " + std::to_string(slot) + " " + std::to_string(t.size()) + "\n" + t + "\n";
}
bool load(Instance& in, const std::string& s) {
    Stream st;
    st.data = s;
    return in.state->load(in.p, &st.in);
}
std::vector<int> ons(const OutEvents& o) {
    std::vector<int> k;
    for (auto& n : o.notes) if (n.type == CLAP_EVENT_NOTE_ON) k.push_back(n.key);
    return k;
}

// The states saved by each published version (tests/states/<version>/<name>.state): each opens in this build,
// renders a block, and reads back its parameters: the ones it sets, and every other at its default.
struct SavedState { const char* name; std::vector<std::pair<clap_id, double>> set; };
const SavedState kSavedStates[] = {
    {"default", {}},
    {"swing-octave", {{11, 30}, {14, 1}}},  // Swing 30, Octave Range 1
    {"hold-direct", {{2, 2}, {3, 2}, {5, 1}}},  // Hold On, Key Mode Direct, Trigger Toggle
};
const char* const kSavedVersions[] = {"0.1.3", "0.1.4", "0.1.8", "0.1.9", "0.2.0"};

void savedStates(const clap_plugin_factory_t* factory, const std::string& dir) {
    for (const char* version : kSavedVersions) {
        for (const SavedState& s : kSavedStates) {
            const std::string path = dir + "/" + version + "/" + s.name + ".state";
            std::ifstream file(path, std::ios::binary);
            CHECK(file.good());
            const std::string data((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());
            Instance in(factory);
            CHECK(load(in, data));
            OutEvents out;
            in.run(out, {}, 480, 480);
            CHECK(in.status != CLAP_PROCESS_ERROR);
            CHECK(in.params->count(in.p) == 49);
            for (uint32_t i = 0; i < in.params->count(in.p); ++i) {
                clap_param_info_t info{};
                CHECK(in.params->get_info(in.p, i, &info));
                double want = info.default_value;
                for (const auto& [id, value] : s.set) if (id == info.id) want = value;
                double got = -1;
                CHECK(in.params->get_value(in.p, info.id, &got) && got == want);
            }
        }
    }
}

}  // namespace

int main(int argc, char** argv) {
    if (argc < 2) { std::printf("usage: plugin_tests PLUGIN.clap [STATES_DIR]\n"); return 2; }
#ifdef _WIN32
    HMODULE lib = LoadLibraryA(argv[1]);
    if (!lib) { std::printf("LoadLibraryA: error %lu\n", GetLastError()); return 1; }
    auto* entry = reinterpret_cast<const clap_plugin_entry_t*>(GetProcAddress(lib, "clap_entry"));
#else
    void* lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!lib) { std::printf("dlopen: %s\n", dlerror()); return 1; }
    auto* entry = static_cast<const clap_plugin_entry_t*>(dlsym(lib, "clap_entry"));
#endif
    CHECK(entry && entry->init(argv[1]));
    auto* factory = static_cast<const clap_plugin_factory_t*>(entry->get_factory(CLAP_PLUGIN_FACTORY_ID));
    CHECK(factory && factory->get_plugin_count(factory) == 1);
    CHECK(!std::strcmp(factory->get_plugin_descriptor(factory, 0)->id, "org.oscairn.arpeggiator"));
    if (argc > 2) {  // the saved states only (the CMake test saved_states)
        savedStates(factory, argv[2]);
        entry->deinit();
#ifdef _WIN32
        FreeLibrary(lib);
#else
        dlclose(lib);
#endif
        std::printf("saved states %s (%d failed checks)\n", failures ? "FAIL" : "ok", failures);
        return failures ? 1 : 0;
    }

    {  // ports and parameters
        Instance in(factory);
        auto* audio = static_cast<const clap_plugin_audio_ports_t*>(in.p->get_extension(in.p, CLAP_EXT_AUDIO_PORTS));
        auto* notes = static_cast<const clap_plugin_note_ports_t*>(in.p->get_extension(in.p, CLAP_EXT_NOTE_PORTS));
        CHECK(audio && audio->count(in.p, true) == 0 && audio->count(in.p, false) == 0);
        CHECK(notes && notes->count(in.p, true) == 1 && notes->count(in.p, false) == 1);
        const uint32_t n = in.params->count(in.p);
        CHECK(n == 49);
        std::vector<clap_id> ids;
        for (uint32_t i = 0; i < n; ++i) {
            clap_param_info_t info;
            CHECK(in.params->get_info(in.p, i, &info));
            CHECK(info.min_value <= info.default_value && info.default_value <= info.max_value);
            for (clap_id id : ids) CHECK(id != info.id);
            ids.push_back(info.id);
        }
        char text[64];
        CHECK(in.params->value_to_text(in.p, 8, 6, text, sizeof text) && !std::strcmp(text, "200%"));
    }

    {  // notes in and out, independent of block size
        std::vector<int> keys[2];
        std::vector<long> frames[2];
        const uint32_t blocks[2] = {37, 512};
        for (int b = 0; b < 2; ++b) {
            Instance in(factory);
            CHECK(load(in, stateWith(kUp)));
            in.p->on_main_thread(in.p);
            OutEvents out;
            in.run(out, {at(100, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(100, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2)),
                         at(48000, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 1)), at(48000, note(CLAP_EVENT_NOTE_OFF, 0, 64, 0, 2))},
                   72000, blocks[b]);
            keys[b] = ons(out);
            for (auto& x : out.notes) frames[b].push_back(x.frame);
            int ends = 0;
            for (auto& x : out.notes) ends += x.type == CLAP_EVENT_NOTE_END;
            CHECK(ends == 2);
        }
        CHECK(keys[0] == keys[1] && frames[0] == frames[1]);
        CHECK(keys[0].size() == 8 && keys[0][0] == 60 && keys[0][1] == 64 && keys[0][2] == 60);
    }

    {  // without a phrase or with the switch off, keys pass straight through
        Instance in(factory);
        OutEvents out;
        in.run(out, {at(10, note(CLAP_EVENT_NOTE_ON, 0, 61, 0.5, 7)), at(500, note(CLAP_EVENT_NOTE_OFF, 0, 61, 0, 7))}, 1000, 128);
        CHECK(ons(out) == std::vector<int>({61}));
        Instance off(factory);
        CHECK(load(off, stateWith(kUp)));
        off.p->on_main_thread(off.p);
        OutEvents o2;
        off.run(o2, {at(0, param(1, 0)), at(10, note(CLAP_EVENT_NOTE_ON, 0, 62, 0.5, 7))}, 48000, 256);
        CHECK(ons(o2) == std::vector<int>({62}));
    }

    {  // a passed-through key keeps its expressions, under its output identity
        Instance in(factory);
        clap_event_note_expression_t ex{};
        ex.header = {sizeof ex, 0, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_NOTE_EXPRESSION, 0};
        ex.expression_id = CLAP_NOTE_EXPRESSION_PRESSURE; ex.note_id = 7; ex.port_index = 0; ex.channel = 0; ex.key = 61; ex.value = 0.5;
        OutEvents out;
        in.run(out, {at(10, note(CLAP_EVENT_NOTE_ON, 0, 61, 0.5, 7)), at(20, ex)}, 256, 256);
        int onId = -2, exId = -3;
        for (auto& n : out.notes) { if (n.type == CLAP_EVENT_NOTE_ON) onId = n.id; if (n.type == CLAP_EVENT_NOTE_EXPRESSION) exId = n.id; }
        CHECK(onId == exId);
    }

    {  // state round trip keeps parameters and phrases; bad states are refused
        Instance a(factory);
        CHECK(load(a, stateWith(kUp, 3)));
        OutEvents o;
        a.run(o, {at(0, param(8, 6)), at(0, param(28, 3))}, 64, 64);
        Stream st;
        CHECK(a.state->save(a.p, &st.out));
        Instance b(factory);
        Stream st2;
        st2.data = st.data;
        CHECK(b.state->load(b.p, &st2.in));
        double v = 0;
        CHECK(b.params->get_value(b.p, 8, &v) && v == 6);
        Stream st3;
        CHECK(b.state->save(b.p, &st3.out));
        CHECK(st3.data == st.data);
        CHECK(st.data.find("slot 3") != std::string::npos);
        CHECK(!load(b, "nonsense"));
        CHECK(!load(b, stateWith("oscairn-phrase 1\ntrack\n  note 0 q1 v1 g1\nend\n")));
        CHECK(!load(b, "oscairn-arpeggiator 1\nslot 0 99999\nshort"));
    }

    {  // a slot's phrase asset: declared optional; missing, the embedded copy plays; found, it replaces the copy
        const std::string sha(64, 'c');
        const std::string withAsset = "oscairn-arpeggiator 1\nasset 0 user " + sha + " 0123/My Up.ophr\n" + stateWith(kUp).substr(22);
        auto play = [](Instance& in) {
            in.p->on_main_thread(in.p);
            OutEvents out;
            in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(0, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2))}, 24000, 256);
            return ons(out);
        };
        Instance in(factory, &kAssetHost);
        assetFile.clear();
        CHECK(load(in, withAsset));
        CHECK(play(in) == std::vector<int>({60, 64, 60, 64}));  // missing: the embedded "up"
        auto* deps = static_cast<const oscairn_plugin_asset_dependencies_t*>(in.p->get_extension(in.p, OSCAIRN_EXT_ASSET_DEPENDENCIES));
        CHECK(deps && deps->count(in.p) == 1 && deps->optional && deps->optional(in.p, 0) && !deps->optional(in.p, 1));
        oscairn_asset_ref_t r{};
        CHECK(deps && deps->get(in.p, 0, &r) && !std::strcmp(r.library, "user") && !std::strcmp(r.path, "0123/My Up.ophr") && r.sha256 == sha);
        Stream st;
        CHECK(in.state->save(in.p, &st.out) && st.data.find("asset 0 user " + sha + " 0123/My Up.ophr\n") != std::string::npos);

        // Found: the asset file plays ("down"), and a hash the state did not give is filled in.
        assetFile = std::string(argv[1]) + ".test-asset.ophr";
        std::ofstream(assetFile) << "oscairn-phrase 1\nlength 480\ntrack\n  select down\n  note 0 p0 v100 g60\n  note 120 p0 v100 g60\n"
                                    "  note 240 p0 v100 g60\n  note 360 p0 v100 g60\nend\n";
        Instance found(factory, &kAssetHost);
        CHECK(load(found, "oscairn-arpeggiator 1\nasset 0 user - x/Down.ophr\nasset 1 user - x/Down.ophr\n" + stateWith(kUp).substr(22)));
        CHECK(play(found) == std::vector<int>({64, 60, 64, 60}));
        Stream st2;
        CHECK(found.state->save(found.p, &st2.out) && st2.data.find("asset 0 user " + std::string(64, 'a') + " x/Down.ophr\n") != std::string::npos);
        CHECK(deps && deps->count(found.p) == 1);  // two slots, one asset
        std::remove(assetFile.c_str());
        assetFile.clear();

        // A state without the line, or a phrase loaded over the slot, leaves no asset.
        CHECK(load(found, stateWith(kUp)) && deps && deps->count(found.p) == 0);
        CHECK(!load(found, "oscairn-arpeggiator 1\nasset 0 user short x.ophr\n"));
    }

    {  // Chord Source Harmony: the part's chord from oscairn.harmony drives the phrase; off, the own keys do
        char text[64];
        Instance in(factory, &kHarmonyHost);
        CHECK(in.params->value_to_text(in.p, 48, 1, text, sizeof text) && !std::strcmp(text, "Harmony"));
        CHECK(load(in, stateWith(kUp)));
        in.p->on_main_thread(in.p);
        OutEvents out;
        in.run(out, {at(0, param(48, 1)), at(0, harmonyEvent({48, 52, 55})), at(0, note(CLAP_EVENT_NOTE_ON, 0, 84, 0.8, 1))}, 24000, 256);
        CHECK(ons(out) == std::vector<int>({48, 52, 55, 48}));
        Stream st;
        CHECK(in.state->save(in.p, &st.out) && st.data.find("param 48 1\n") != std::string::npos);
        Instance own(factory, &kHarmonyHost);
        CHECK(load(own, stateWith(kUp)));
        own.p->on_main_thread(own.p);
        OutEvents o2;
        own.run(o2, {at(0, harmonyEvent({48, 52, 55})), at(0, note(CLAP_EVENT_NOTE_ON, 0, 84, 0.8, 1))}, 24000, 256);
        CHECK(ons(o2) == std::vector<int>({84, 84, 84, 84}));
    }

    {  // the transport stopping releases what the arpeggio sounds: note-offs, no choke, nothing more until a key
        Instance in(factory);
        CHECK(load(in, stateWith(kUp)));
        in.p->on_main_thread(in.p);
        OutEvents out;
        in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1))}, 12000, 256, 0, 6000);
        int chokes = 0, ons = 0, offs = 0, late = 0;
        for (auto& n : out.notes) {
            chokes += n.type == CLAP_EVENT_NOTE_CHOKE;
            ons += n.type == CLAP_EVENT_NOTE_ON;
            offs += n.type == CLAP_EVENT_NOTE_OFF;
            late += n.type == CLAP_EVENT_NOTE_ON && n.frame >= 6000 + 256;
        }
        CHECK(chokes == 0 && ons > 0 && ons == offs && late == 0);
    }

    {  // CC 123 is STOP on any channel (no choke, not forwarded), also in a block where the transport stops; CC 120 stays a panic
        for (int mode = 0; mode < 3; ++mode) {
            Instance in(factory);
            CHECK(load(in, stateWith(kUp)));
            in.p->on_main_thread(in.p);
            OutEvents out;
            const uint8_t cc = mode == 2 ? 120 : 123;
            // mode 1: the transport stops in the same block as the CC (at 6000, in the block starting at 5888)
            in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(6000, midi(uint8_t(0xB0 | (mode == 0 ? 5 : 0)), cc, 0))}, 12000, 256, 0, mode == 1 ? 6100 : -1);
            int chokes = 0, ons = 0, offs = 0, late = 0;
            for (auto& n : out.notes) {
                chokes += n.type == CLAP_EVENT_NOTE_CHOKE;
                ons += n.type == CLAP_EVENT_NOTE_ON;
                offs += n.type == CLAP_EVENT_NOTE_OFF;
                late += n.type == CLAP_EVENT_NOTE_ON && n.frame >= 6000 + 256;
            }
            CHECK(ons > 0 && ons == offs && late == 0);
            CHECK(chokes == (mode == 2 ? 1 : 0));
            CHECK(out.midis == (mode == 2 ? 1 : 0));  // CC 120 goes on downstream, CC 123 does not
        }
    }

    {  // record mode: one bar of played notes becomes the selected slot's phrase
        Instance in(factory);
        OutEvents out;
        // Arm, then play C and E together and G an eighth later (24000 frames per quarter at 120 BPM, 48 kHz).
        in.run(out, {at(0, param(45, 1)), at(1000, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(1000, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2)),
                     at(13000, note(CLAP_EVENT_NOTE_ON, 0, 67, 0.8, 3)), at(20000, note(CLAP_EVENT_NOTE_OFF, 0, 67, 0, 3)),
                     at(30000, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 1)), at(30000, note(CLAP_EVENT_NOTE_OFF, 0, 64, 0, 2))}, 100000, 256);
        CHECK(ons(out) == std::vector<int>({60, 64, 67}));  // played through while recording
        double v = 1;
        CHECK(in.params->get_value(in.p, 45, &v) && v == 0);  // switched itself off after the bar
        in.p->on_main_thread(in.p);
        Stream st;
        CHECK(in.state->save(in.p, &st.out));
        CHECK(st.data.find("note 0 p0 v") != std::string::npos);
        CHECK(st.data.find("note 240 r67") != std::string::npos);
        OutEvents o2;
        in.run(o2, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 62, 0.8, 9)), at(0, note(CLAP_EVENT_NOTE_ON, 0, 66, 0.8, 10))}, 20000, 256, 100000);
        CHECK(ons(o2) == std::vector<int>({62, 66, 69}));  // the recorded phrase, on a D chord
    }

    {  // a relocation while playing starts the phrase again
        Instance in(factory);
        CHECK(load(in, stateWith(kUp)));
        in.p->on_main_thread(in.p);
        OutEvents out;
        in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(0, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2)),
                     at(0, note(CLAP_EVENT_NOTE_ON, 0, 67, 0.8, 3))}, 16000, 256, 0, 1 << 30, 8960);
        std::vector<long> f;
        for (auto& n : out.notes) if (n.type == CLAP_EVENT_NOTE_ON) f.push_back(n.frame);
        CHECK(ons(out) == std::vector<int>({60, 64, 60, 64}));
        CHECK(f.size() == 4 && f[2] == 8960 && f[3] == 14960);
    }

    {  // stopped transport: Sync Quantize lines up on the host's free-running beat, not each instance's own clock
        long first[2] = {-1, -1};
        const long starts[2] = {0, 7000};  // the second instance starts processing later
        for (int i = 0; i < 2; ++i) {
            Instance in(factory, &kBeatHost);
            in.beatOffset = 0.3;
            CHECK(load(in, stateWith(kUp)));
            in.p->on_main_thread(in.p);
            OutEvents out;
            in.run(out, {at(starts[i], param(27, 7)), at(30000, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1))}, 60000 - starts[i], 256, starts[i]);
            for (auto& n : out.notes) if (n.type == CLAP_EVENT_NOTE_ON && first[i] < 0) first[i] = n.frame;
        }
        // Beat 1.55 at frame 30000; the next whole beat, 2, is at frame (2 - 0.3) * 24000.
        CHECK(first[0] == 40800 && first[1] == 40800);
    }

    {  // a phrase pushed on the note input is installed by the main thread
        Instance in(factory);
        std::vector<uint8_t> sx = {0xF0, 0x7D, 'O', 'P', 'H', 'R', 0};
        sx.insert(sx.end(), kUp, kUp + std::strlen(kUp));
        sx.push_back(0xF7);
        clap_event_midi_sysex_t e{};
        e.header = {sizeof e, 0, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI_SYSEX, 0};
        e.port_index = 0; e.buffer = sx.data(); e.size = uint32_t(sx.size());
        OutEvents out;
        const int before = callbacks.load();
        in.run(out, {at(0, e)}, 256, 256);
        CHECK(callbacks.load() > before);
        in.p->on_main_thread(in.p);
        in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(0, note(CLAP_EVENT_NOTE_ON, 0, 67, 0.8, 2))}, 24000, 256, 256);
        CHECK(ons(out).size() == 4 && ons(out)[1] == 67);
    }

    {  // main-thread calls race with processing on another thread
        Instance in(factory);
        CHECK(load(in, stateWith(kUp)));
        in.p->on_main_thread(in.p);
        std::atomic<bool> done{false};
        std::thread audio([&] {
            OutEvents out;
            std::vector<std::pair<long, std::vector<uint8_t>>> evs;
            for (long f = 0; f < 480000; f += 9000) {
                evs.push_back(at(f, note(CLAP_EVENT_NOTE_ON, 0, 60 + int(f / 9000 % 12), 0.7, int(f))));
                evs.push_back(at(f + 4000, note(CLAP_EVENT_NOTE_OFF, 0, 60 + int(f / 9000 % 12), 0, int(f))));
            }
            in.run(out, evs, 480000, 128);
            done = true;
        });
        int saves = 0;
        while (!done) {
            double v;
            in.params->get_value(in.p, 12, &v);
            Stream st;
            in.state->save(in.p, &st.out);
            in.p->on_main_thread(in.p);
            Stream ld;
            ld.data = stateWith(kUp, saves % 8);
            in.state->load(in.p, &ld.in);
            ++saves;
        }
        audio.join();
        in.p->on_main_thread(in.p);
        CHECK(saves > 0);
    }

    {  // the sustain pedal is followed with the arpeggio off too: a release after it comes up still ends the key
        Instance in(factory);
        CHECK(load(in, stateWith(kUp)));
        in.p->on_main_thread(in.p);
        OutEvents out;
        // Pedal down with the arpeggio on, Switch off, pedal up (passed through), then a key pressed and released.
        in.run(out, {at(0, midi(0xB0, 64, 127)), at(100, param(1, 0)), at(200, midi(0xB0, 64, 0)),
                     at(300, note(CLAP_EVENT_NOTE_ON, 0, 62, 0.8, 5)), at(400, note(CLAP_EVENT_NOTE_OFF, 0, 62, 0, 5))}, 1000, 256);
        int offs = 0;
        for (auto& n : out.notes) offs += n.type == CLAP_EVENT_NOTE_OFF && n.key == 62;
        CHECK(offs == 1);
    }

    {  // a recording in progress keeps the plugin processing: a host may stop calling process after SLEEP
        Instance in(factory);
        OutEvents out;
        in.run(out, {at(0, param(45, 1)), at(100, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(200, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 1))}, 2000, 256);
        CHECK(in.status == CLAP_PROCESS_CONTINUE);
    }

    {  // Performance Arp Switch (49) off stops the arpeggio exactly as Switch (1) off does
        std::vector<int> keys[2];
        std::vector<long> frames[2];
        const clap_id ids[2] = {1, 49};
        for (int k = 0; k < 2; ++k) {
            Instance in(factory);
            CHECK(load(in, stateWith(kUp)));
            in.p->on_main_thread(in.p);
            OutEvents out;
            in.run(out, {at(0, param(ids[k], 0)), at(100, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)),
                         at(9000, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 1))}, 24000, 256);
            keys[k] = ons(out);
            for (auto& x : out.notes) frames[k].push_back(x.frame);
            CHECK(keys[k] == std::vector<int>({60}));  // passed through once, not arpeggiated
        }
        CHECK(frames[0] == frames[1]);
        Instance on(factory);
        CHECK(load(on, stateWith(kUp)));
        on.p->on_main_thread(on.p);
        OutEvents out;
        on.run(out, {at(100, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(9000, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 1))}, 24000, 256);
        CHECK(ons(out).size() > 1);  // on by default: the phrase plays
    }

    {  // a parameter event inside a block takes effect at its frame, not at the block's start
        Instance in(factory);
        CHECK(load(in, stateWith(kUp)));
        in.p->on_main_thread(in.p);
        OutEvents out;
        // Switch off at frame 6100: the step at frame 6000 (tick 120) still plays.
        in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(6100, param(1, 0))}, 24000, 24000);
        CHECK(ons(out) == std::vector<int>({60, 60}));
    }

    {  // value_to_text with values outside a parameter's range
        Instance in(factory);
        char text[64], expect[64];
        for (uint32_t i = 0; i < in.params->count(in.p); ++i) {
            clap_param_info_t info;
            CHECK(in.params->get_info(in.p, i, &info));
            for (double v : {info.min_value - 1, info.max_value + 1, -1e9, 1e9, std::nan("")}) {
                const double edge = v != v ? info.default_value : v < info.min_value ? info.min_value : info.max_value;
                CHECK(in.params->value_to_text(in.p, info.id, edge, expect, sizeof expect));
                CHECK(in.params->value_to_text(in.p, info.id, v, text, sizeof text) && !std::strcmp(text, expect));
            }
        }
    }

    {  // reset, then a state load (or none), plays exactly as a fresh instance with that state
        const std::string kRandom = std::string(kUp).replace(std::string(kUp).find("select up"), 9, "select random");
        auto saved = [&](const std::string& partial) {  // a whole state, as a host keeps it
            Instance in(factory);
            CHECK(load(in, partial));
            Stream st;
            CHECK(in.state->save(in.p, &st.out));
            return st.data;
        };
        const std::string stateA = saved(stateWith(kRandom.c_str()) + "param 27 7\n");  // Sync Quantize 480
        const std::string stateB = saved(stateWith(kUp, 2) + "param 28 2\n");          // the up phrase in slot 3, selected
        // A used instance: the transport and the free-running beat play, the random walk and the arp clock run,
        // and Record is armed with a note captured.
        auto history = [&](Instance& in) {
            CHECK(load(in, stateA));
            in.p->on_main_thread(in.p);
            in.beatOffset = 0.3;
            OutEvents out;
            in.run(out, {at(1000, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(1000, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2)),
                         at(1000, note(CLAP_EVENT_NOTE_ON, 0, 67, 0.8, 3)), at(50000, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 1)),
                         at(50000, note(CLAP_EVENT_NOTE_OFF, 0, 64, 0, 2)), at(50000, note(CLAP_EVENT_NOTE_OFF, 0, 67, 0, 3)),
                         at(72000, param(45, 1)), at(80000, note(CLAP_EVENT_NOTE_ON, 0, 62, 0.8, 4)),
                         at(90000, note(CLAP_EVENT_NOTE_OFF, 0, 62, 0, 4))}, 96000, 256, 0, 1 << 30);
            in.beatOffset = -1;
        };
        // Then: no free-running beat and the transport stopped, a chord on the arp's own clock (or, playing, on the
        // host's beats); what it sends and the state it saves afterwards (a recording finished into a slot).
        bool transportPlays = false;
        auto play = [&](Instance& in, std::vector<OutEvents::Note>& notes, std::string& saved) {
            OutEvents out;
            in.run(out, {at(201000, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(201000, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2)),
                         at(201000, note(CLAP_EVENT_NOTE_ON, 0, 67, 0.8, 3)), at(260000, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 1)),
                         at(260000, note(CLAP_EVENT_NOTE_OFF, 0, 64, 0, 2)), at(260000, note(CLAP_EVENT_NOTE_OFF, 0, 67, 0, 3))},
                   100000, 256, 200000, transportPlays ? 1 << 30 : -1);
            in.p->on_main_thread(in.p);
            notes = out.notes;
            Stream st;
            CHECK(in.state->save(in.p, &st.out));
            saved = st.data;
        };
        auto same = [](const std::vector<OutEvents::Note>& a, const std::vector<OutEvents::Note>& b) {
            if (a.size() != b.size()) return false;
            for (size_t i = 0; i < a.size(); ++i)
                if (a[i].type != b[i].type || a[i].frame != b[i].frame || a[i].key != b[i].key || a[i].channel != b[i].channel ||
                    a[i].id != b[i].id || a[i].velocity != b[i].velocity) return false;
            return true;
        };
        for (int c = 0; c < 5; ++c) {  // the same state again, another one, none, another one while deactivated, the same
                                       // with the transport playing, its beats jumping on from the history's
            transportPlays = c == 4;
            Instance used(factory, &kBeatHost);
            history(used);
            Stream before;
            CHECK(used.state->save(used.p, &before.out));
            const std::string next = c == 0 || c == 4 ? stateA : c == 2 ? before.data : stateB;
            used.p->reset(used.p);
            if (c == 3) { used.p->stop_processing(used.p); used.p->deactivate(used.p); }
            if (c != 2) CHECK(load(used, next));
            if (c == 3) { CHECK(used.p->activate(used.p, 48000, 1, 4096)); CHECK(used.p->start_processing(used.p)); }
            used.p->on_main_thread(used.p);
            Instance fresh(factory, &kBeatHost);
            CHECK(load(fresh, next));
            fresh.p->on_main_thread(fresh.p);
            std::vector<OutEvents::Note> a, b;
            std::string sa, sb;
            play(used, a, sa);
            play(fresh, b, sb);
            CHECK(std::count_if(b.begin(), b.end(), [](const OutEvents::Note& n) { return n.type == CLAP_EVENT_NOTE_ON; }) > (c == 2 ? 2 : 4));  // with Record armed (case 2) the keys pass through
            CHECK(same(a, b));
            CHECK(sa == sb);
            if (!same(a, b) || sa != sb) std::printf("  reset case %d differs from a fresh instance\n", c);
        }
        {  // a load drops what was handed over before it: a replaced phrase not yet freed, a pushed phrase, a finished recording
            const std::string kDown = std::string(kUp).replace(std::string(kUp).find("select up"), 9, "select down");
            std::vector<uint8_t> sx = {0xF0, 0x7D, 'O', 'P', 'H', 'R', 0};
            sx.insert(sx.end(), kDown.begin(), kDown.end());
            sx.push_back(0xF7);
            clap_event_midi_sysex_t push{};
            push.header = {sizeof push, 0, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI_SYSEX, 0};
            push.port_index = 0; push.buffer = sx.data(); push.size = uint32_t(sx.size());
            Instance used(factory);
            CHECK(load(used, stateWith(kUp)));
            used.p->on_main_thread(used.p);
            OutEvents o;
            used.run(o, {}, 256, 256);
            CHECK(load(used, stateWith(kDown.c_str())));  // replaces "up", which waits for the main thread to free it
            used.run(o, {at(256, push), at(256, param(45, 1)), at(1000, note(CLAP_EVENT_NOTE_ON, 0, 62, 0.8, 1)),
                         at(2000, note(CLAP_EVENT_NOTE_OFF, 0, 62, 0, 1))}, 100000, 256, 256);
            double rec = 1;
            CHECK(used.params->get_value(used.p, 45, &rec) && rec == 0);  // the recording finished
            used.p->reset(used.p);
            CHECK(load(used, stateA));  // no main-thread call before it plays: the host need not make one
            Instance fresh(factory);
            CHECK(load(fresh, stateA));
            std::vector<OutEvents::Note> a, b;
            std::string sa, sb;
            play(used, a, sa);
            play(fresh, b, sb);
            CHECK(same(a, b));
            CHECK(sa == sb);
        }
        {  // reset with notes sounding ends them downstream at the next block's start; a note then plays at once
            Instance in(factory);
            CHECK(load(in, stateWith(kUp)));
            in.p->on_main_thread(in.p);
            OutEvents out;
            in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1))}, 1000, 256);
            in.p->reset(in.p);
            CHECK(load(in, stateWith(kUp)));
            in.p->on_main_thread(in.p);
            OutEvents o2;
            in.run(o2, {at(1000, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2))}, 256, 256, 1000);
            CHECK(o2.notes.size() == 1 && o2.notes[0].type == CLAP_EVENT_NOTE_ON && o2.notes[0].key == 64 && o2.notes[0].frame == 1000);
        }
        {  // e: after a reset, and after a deactivate and activate, nothing is sent about the notes from before
            for (int how = 0; how < 2; ++how) {
                Instance in(factory);
                CHECK(load(in, stateWith(kUp)));
                in.p->on_main_thread(in.p);
                OutEvents out;
                in.run(out, {at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1))}, 1000, 256);
                CHECK(out.all > 0);
                if (how == 0) in.p->reset(in.p);
                else { in.p->stop_processing(in.p); in.p->deactivate(in.p); CHECK(in.p->activate(in.p, 48000, 1, 4096)); CHECK(in.p->start_processing(in.p)); }
                OutEvents o2;
                in.run(o2, {}, 5000, 256, 1000);  // past where the note would have ended on its own
                CHECK((o2.all) == (0));
            }
        }
        {  // d: times in [0, frames) and not decreasing through CC 120 and 123, a transport stop and start, refusals and a block of no frames
            const char* kFast = "oscairn-phrase 1\nlength 40\ntrack\n  select up\n  note 0 p0 v100 g8\n  note 10 p0 v100 g8\n  note 20 p0 v100 g8\n  note 30 p0 v100 g8\nend\n";
            Instance in(factory);
            CHECK(load(in, stateWith(kFast)));
            in.p->on_main_thread(in.p);
            OutEvents out;
            std::vector<std::pair<long, std::vector<uint8_t>>> ev = {
                at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)), at(10, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 2)),
                at(1030, midi(0xB0, 123, 0)), at(1500, note(CLAP_EVENT_NOTE_ON, 0, 67, 0.8, 3)),
                at(2300, midi(0xB0, 120, 0)), at(2301, midi(0xB0, 7, 100)), at(2500, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 4)),
                at(4100, note(CLAP_EVENT_NOTE_OFF, 0, 60, 0, 4)), at(4101, note(CLAP_EVENT_NOTE_OFF, 0, 67, 0, 3))};
            in.run(out, ev, 3000, 256, 0, 2900);  // the transport stops at 2900
            out.limit = 1;
            in.run(out, {}, 600, 256, 3000, 3600);  // plays again, and the host takes one event per block
            out.limit = -1;
            clap_process_t z{};
            InEvents none;
            z.frames_count = 0; z.in_events = &none.api; z.out_events = &out.api;
            out.frames = 0;
            const int before = out.all;
            in.p->process(in.p, &z);
            CHECK((out.all) == (before));  // a block of no frames sends nothing
            in.run(out, {}, 1500, 256, 3600, 5100);
            CHECK((out.bad) == (0));
            {  // a host event at time == frames_count (out of spec) and a host that refuses events: nothing sent outside [0, frames)
                Instance off(factory);
                OutEvents o3;
                o3.limit = 1;
                std::vector<std::pair<long, std::vector<uint8_t>>> evs = {at(0, param(1, 0)), at(0, note(CLAP_EVENT_NOTE_ON, 0, 60, 0.8, 1)),
                                                                           at(5, note(CLAP_EVENT_NOTE_ON, 0, 62, 0.8, 2)), at(256, note(CLAP_EVENT_NOTE_ON, 0, 64, 0.8, 3))};
                off.run(o3, evs, 255, 256);
                InEvents late;
                late.add(note(CLAP_EVENT_NOTE_ON, 256, 65, 0.8, 4));
                clap_process_t pr{};
                pr.frames_count = 256; pr.in_events = &late.api; pr.out_events = &o3.api;
                o3.frames = 256; o3.last = 0; o3.taken = 0; o3.limit = 0;
                off.p->process(off.p, &pr);
                CHECK((o3.bad) == (0));
            }
            CHECK(out.all > 20);
        }
    }

    entry->deinit();
#ifdef _WIN32
    FreeLibrary(lib);
#else
    dlclose(lib);
#endif
    std::printf("%s (%d failed checks)\n", failures ? "FAIL" : "ok", failures);
    return failures ? 1 : 0;
}
