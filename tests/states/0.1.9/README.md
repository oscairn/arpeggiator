# Saved states: 0.1.9

Each file is the plugin's CLAP state as the 0.1.9 macOS arm64 build saved it, with the parameters set as listed below.
The build came from the published release oscairn-v0.1.9, whose macOS arm64 plugin (`oscairn-arpeggiator-macos-arm64.clap`) is sha256 `d31bfca409fa7df6754693751e036cf338e31a2ee0dfd5d17cd5e276f0563b52`.

| File | Parameters set from the default |
| --- | --- |
| `default.state` | none |
| `swing-octave.state` | Swing 30, Octave Range 1 |
| `hold-direct.state` | Hold On, Key Mode Direct, Trigger Toggle |

The states hold parameters only: no phrases and no assets.

These files were saved by loading this build into a small test host, loading the matching 0.1.8 state into it and saving the state it then held (so the build wrote every byte). The parameters read back as set, and the tests in `tests/test_plugin.cpp` (the `saved_states` test) open each file with the current build.
