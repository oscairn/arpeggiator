# Oscairn Arpeggiator

Oscairn Arpeggiator (`org.oscairn.arpeggiator`) is a tempo-synced, phrase-based CLAP note effect that turns held chords into rhythmic riffs, backing grooves, strums, and melodic patterns.

## What it does

Place Oscairn Arpeggiator in front of any instrument in a part's chain to generate expressive, musical accompaniment in real time:

- **Classic & complex arpeggios** — patterns that sort or walk across the keys you hold, respond to chord voicings, and adapt automatically depending on whether you hold one, two, three, or more notes.
- **Grooves, strums, and drum patterns** — multi-track phrases (up to 16 tracks) with fixed-pitch notes, chord-relative notes, and synchronized MIDI controller and pitch-bend lanes.
- **Live performance switching** — store up to **8 phrase slots** per instance and switch between intro, verse, fill, and chorus patterns on the beat or immediately.

## How it works

Oscairn Arpeggiator runs a deterministic, sample-accurate phrase engine locked to the host tempo:

1. **Key capture & chord input** — listens to your held keys (with configurable key and velocity split windows) or follows the shared chord reported by Oscairn's harmony system (**Chord Source: Harmony**). Supports Hold (Off, On, Sync-Off), Gate or Toggle triggering, and Sort, Thru, and Direct key modes.
2. **Phrase playback** — plays looped multi-track phrases whose notes can reference held chord tones by position, walk up and down the chord, transpose template notes to fit the chord, or trigger absolute pitches (such as drum hits).
3. **Groove & humanization** — shape the feel in real time with **Unit Multiply** (50%–400% speed scaling), **Swing**, **Quantize Value & Strength**, **Velocity Rate**, **Gate Rate**, **Octave Range**, **Accent Threshold**, and **Random SFX** triggers.
4. **8 phrase slots** — switch among 8 loaded phrases with per-slot velocity and gate offsets and configurable change timing (immediate or quantized to the beat/bar).

## Phrases & customization

Unlike instrument plugins that use audio voicing models, Oscairn Arpeggiator is driven by portable **phrase files** in the open `.ophr` phrase format — it works out of the box with no extra downloads and ships no proprietary patterns.

- Load phrases into any of the 8 slots through the host's preset/library browser, save them embedded inside your Performances, or push phrases dynamically at run time.
- Author your own phrases directly in the open phrase format or convert standard MIDI clips into chord-relative, transposing, or fixed-pitch phrases.

## Further reading

- [Parameters reference](parameters.md) — all 49 real-time arpeggiator parameters.
- [Phrase format](../doc/phrase-format.md) — open specification for writing and converting `.ophr` phrases.
- [Hidden settings & limits](models.md) — polyphony, track, and timing limits.
- [Repository README](../README.md) — building from source and developer documentation.
