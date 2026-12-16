// SPDX-License-Identifier: MIT
// docs/parameters.md and docs/models.md agree with the code (owner rule 2026-12-05).
// Checked against the code: every parameter's id, name, min, max, default, stepped flag and module
// (against the CLAP `params` extension of the built plugin, which reads `src/plugin.cpp`), and the value
// labels of every enum parameter (against `value_to_text`); the `arp::` hidden settings in docs/models.md
// (against the constants in `src/player.h`, `src/phrase.h` and `src/record.h`). Not checked: the other
// "Unit / value labels" cells, the "What it does" column, and the `src/plugin.cpp` constants.
#include <clap/clap.h>
#ifdef _WIN32
#define NOMINMAX
#include <windows.h>
#else
#include <dlfcn.h>
#endif

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include "phrase.h"
#include "player.h"
#include "record.h"
#include <string>
#include <vector>

static int failures = 0;
#define CHECK(c) do { if (!(c)) { ++failures; std::printf("  %s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #c); } } while (0)

// The cells of every table row of `path` whose first cell is a number.
static std::vector<std::vector<std::string>> rows(const char* path) {
    std::ifstream f(path);
    if (!f) { std::printf("  cannot open %s\n", path); ++failures; return {}; }
    std::vector<std::vector<std::string>> out;
    std::string line;
    while (std::getline(f, line)) {
        if (line.empty() || line[0] != '|') continue;
        std::vector<std::string> cells;
        size_t pos = 1;  // skip the leading '|'
        while (pos < line.size()) {
            size_t bar = line.find('|', pos);
            if (bar == std::string::npos) break;
            std::string cell = line.substr(pos, bar - pos);
            // trim
            size_t a = cell.find_first_not_of(" \t");
            size_t b = cell.find_last_not_of(" \t");
            cell = a == std::string::npos ? "" : cell.substr(a, b - a + 1);
            // drop `backticks`
            std::string clean;
            for (char c : cell) if (c != '`') clean += c;
            cells.push_back(clean);
            pos = bar + 1;
        }
        if (cells.empty()) continue;
        char* end = nullptr;
        std::strtol(cells[0].c_str(), &end, 10);
        if (end != cells[0].c_str() && *end == '\0') out.push_back(cells);
    }
    return out;
}

// The `arp::` hidden-settings rows of docs/models.md: name, then the value the docs give.
static std::vector<std::pair<std::string, std::string>> hidden_rows(const char* path) {
    std::ifstream f(path);
    if (!f) { std::printf("  cannot open %s\n", path); ++failures; return {}; }
    std::vector<std::pair<std::string, std::string>> out;
    std::string line;
    while (std::getline(f, line)) {
        if (line.rfind("| `arp::", 0) != 0) continue;
        std::vector<std::string> cells;
        size_t pos = 1;
        while (pos < line.size()) {
            size_t bar = line.find('|', pos);
            if (bar == std::string::npos) break;
            std::string cell = line.substr(pos, bar - pos);
            size_t a = cell.find_first_not_of(" \t");
            size_t b = cell.find_last_not_of(" \t");
            cell = a == std::string::npos ? "" : cell.substr(a, b - a + 1);
            std::string clean;
            for (char c : cell) if (c != '`') clean += c;
            cells.push_back(clean);
            pos = bar + 1;
        }
        if (cells.size() >= 3) out.push_back({cells[0], cells[2]});
    }
    return out;
}

// The docs write a parameter number as a whole number; every parameter is stepped.
static std::string num(double v) {
    char b[32];
    std::snprintf(b, sizeof b, "%lld", (long long)v);
    return b;
}

// The value of each `arp::` constant the docs list, as the docs write it.
static std::string hidden_value(const std::string& name) {
    if (name == "arp::kSlots") return std::to_string(arp::kSlots);
    if (name == "arp::kMaxHeld") return std::to_string(arp::kMaxHeld);
    if (name == "arp::kMaxSounding") return std::to_string(arp::kMaxSounding);
    if (name == "arp::kMaxList") return std::to_string(arp::kMaxList);
    if (name == "arp::kMaxBlockEvents") return std::to_string(arp::kMaxBlockEvents);
    if (name == "arp::kMinTempo") return num(arp::kMinTempo);
    if (name == "arp::kMaxTempo") return num(arp::kMaxTempo);
    if (name == "arp::kUnitPercent") {
        std::string s;
        for (int i = 0; i < 10; ++i) { if (i) s += ", "; s += std::to_string(arp::kUnitPercent[i]); }
        return s;
    }
    if (name == "arp::kUnitTwelfths") {
        std::string s;
        for (int i = 0; i < 10; ++i) { if (i) s += ", "; s += std::to_string(arp::kUnitTwelfths[i]); }
        return s;
    }
    if (name == "arp::kMaxSteps") return std::to_string(arp::Player::kMaxSteps);
    if (name == "arp::kMaxTracks") return std::to_string(arp::kMaxTracks);
    if (name == "arp::kMaxEvents") return std::to_string(arp::kMaxEvents);
    if (name == "arp::kMaxTemplate") return std::to_string(arp::kMaxTemplate);
    if (name == "arp::kMaxRandomize") return std::to_string(arp::kMaxRandomize);
    if (name == "arp::kMaxSfx") return std::to_string(arp::kMaxSfx);
    if (name == "arp::kMaxRecorded") return std::to_string(arp::kMaxRecorded);
    if (name == "arp::kNameSize") return std::to_string(arp::kNameSize);
    if (name == "arp::kTagsSize") return std::to_string(arp::kTagsSize);
    if (name == "arp::kAnyCount") return std::to_string(arp::kAnyCount);
    return "";
}

int main(int argc, char** argv) {
    if (argc < 3) { std::printf("usage: test_docs PLUGIN.clap DOCS_DIR\n"); return 2; }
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
    const clap_plugin_t* p = factory->create_plugin(factory, nullptr, "org.oscairn.arpeggiator");
    CHECK(p && p->init(p));
    const clap_plugin_params_t* params = static_cast<const clap_plugin_params_t*>(p->get_extension(p, CLAP_EXT_PARAMS));
    CHECK(params != nullptr);

    const std::string doc = std::string(argv[2]) + "/parameters.md";
    auto doc_rows = rows(doc.c_str());
    const uint32_t n = params->count(p);
    CHECK(doc_rows.size() == n);
    for (uint32_t i = 0; i < n && i < doc_rows.size(); ++i) {
        clap_param_info_t info{};
        CHECK(params->get_info(p, i, &info));
        const auto& c = doc_rows[i];
        CHECK(c.size() >= 9);
        if (c.size() < 9) continue;
        CHECK(c[0] == std::to_string(info.id));
        CHECK(c[1] == info.name);
        CHECK(c[2] == info.module);
        CHECK(c[3] == num(info.min_value));
        CHECK(c[4] == num(info.max_value));
        CHECK(c[5] == num(info.default_value));
        CHECK(c[6] == (info.flags & CLAP_PARAM_IS_STEPPED ? "yes" : "no"));
        CHECK(c[8] == "No");  // no model sets a default (docs/models.md)
        if (info.flags & CLAP_PARAM_IS_ENUM) {
            // "0 Off, 1 On": every value and the text value_to_text gives it.
            std::string want;
            for (int v = int(info.min_value); v <= int(info.max_value); ++v) {
                char text[64] = "";
                CHECK(params->value_to_text(p, info.id, v, text, sizeof text));
                want += (v == int(info.min_value) ? "" : ", ") + std::to_string(v) + " " + text;
            }
            if (c[7] != want) { ++failures; std::printf("  parameter %u (%s): docs say labels \"%s\"; code says \"%s\"\n", i, info.name, c[7].c_str(), want.c_str()); }
        }
        if (c[0] != std::to_string(info.id) || c[1] != info.name || c[2] != info.module ||
            c[3] != num(info.min_value) || c[4] != num(info.max_value) || c[5] != num(info.default_value)) {
            std::printf("  parameter %u: docs say id=%s name=%s module=%s min=%s max=%s default=%s; code says id=%u name=%s module=%s min=%g max=%g default=%g\n",
                        i, c[0].c_str(), c[1].c_str(), c[2].c_str(), c[3].c_str(), c[4].c_str(), c[5].c_str(),
                        info.id, info.name, info.module, info.min_value, info.max_value, info.default_value);
        }
    }

    // The hidden-settings table: every `arp::` name in the docs is a constant, and its value matches.
    auto hidden = hidden_rows((std::string(argv[2]) + "/models.md").c_str());
    CHECK(!hidden.empty());
    for (const auto& [name, value] : hidden) {
        const std::string want = hidden_value(name);
        if (want.empty() || value != want) {
            ++failures;
            std::printf("  %s: docs say %s; code says %s\n", name.c_str(), value.c_str(), want.empty() ? "(no such constant)" : want.c_str());
        }
    }

    p->destroy(p);
    entry->deinit();
#ifdef _WIN32
    FreeLibrary(lib);
#else
    dlclose(lib);
#endif
    std::printf("%s (%d failed checks)\n", failures ? "FAIL" : "ok", failures);
    return failures ? 1 : 0;
}