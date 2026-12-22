// SPDX-License-Identifier: MIT

use arp_core::phrase::{write_phrase, EventKind, Keys, Phrase, Select, Source, ANY_COUNT, MAX_EVENTS};

fn parse(text: &str) -> Phrase {
    Phrase::parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e}\n{text}"))
}
fn error(text: &str) -> String {
    Phrase::parse(text.as_bytes()).err().unwrap_or_else(|| panic!("parsed:\n{text}")).to_string()
}

#[test]
fn parses_all_event_kinds() {
    let p = parse(
        "# comment\noscairn-phrase 1\nname \"Two words\"\nppq 480\nlength 960\nmeter 2 4\n\
         sfx 120 127 30 50 100\n\
         track\n  select index-last\n  keys template+upper\n  held 2 3\n  template 48 c55 a36\n  accent\n  \
         randomize 0 127 2 127 -1 1 -3 3\n  note 0 p0 v100 g60\n  note 120 p1+1 v90 g60\n  \
         note 240 p2-1/k64 v80 g30\n  note 360 k60 v1 g1\n  note 480 r62 v127 g480\n  cc 480 74 10\n  \
         bend 600 -8192\n  pressure 700 5\nend\n",
    );
    assert_eq!(&p.name[..], b"Two words");
    assert_eq!((p.ppq, p.length, p.meter), (480, 960, (2, 4)));
    let [track] = p.tracks() else { panic!("{} tracks", p.tracks().len()) };
    assert_eq!((track.select, track.keys, track.accent), (Select::IndexLast, Keys::TemplateUpper, true));
    let template: Vec<_> = track.template.iter().map(|n| (n.key, n.follows)).collect();
    assert_eq!(template, [(55, true), (36, false)]);
    assert_eq!(track.randomize[0].vel_min, -3);
    assert_eq!((p.sfx.len(), p.sfx[0].gate), (1, 100));
    assert_eq!((track.min_held, track.max_held, track.count), (2, 3, 8));
    let kinds: Vec<_> = p.events.iter().map(|e| (e.tick, e.kind)).collect();
    let position = |index, octave, fallback| Source::Position { index, octave, fallback };
    assert_eq!(
        kinds,
        [
            (0, EventKind::Note { source: position(0, 0, None), velocity: 100, gate: 60 }),
            (120, EventKind::Note { source: position(1, 1, None), velocity: 90, gate: 60 }),
            (240, EventKind::Note { source: position(2, -1, Some(64)), velocity: 80, gate: 30 }),
            (360, EventKind::Note { source: Source::Key(60), velocity: 1, gate: 1 }),
            (480, EventKind::Note { source: Source::Relative(62), velocity: 127, gate: 480 }),
            (480, EventKind::Control { number: 74, value: 10 }),
            (600, EventKind::Bend(-8192)),
            (700, EventKind::Pressure(5)),
        ]
    );
    assert!(p.has_accent);
}

#[test]
fn round_trips_through_text() {
    let a = parse(
        "oscairn-phrase 1\nname \"x\"\nauthor \"Example Author\"\ntags \"bass, 8 steps\"\nlength 1920\ntrack\n  \
         select up\n  octaves 2\n  channel 10\n  held 4 any\n  note 0 p0 v100 g60\n  cc 5 1 2\nend\ntrack\n  \
         select style\n  chords 0x0f0 0x3ffffffff\n  style 7 8\n  rule low 1 3 1 5 0 255 4\n  note 10 k36 v100 g60\n\
         end\n",
    );
    let written = write_phrase(&a);
    let b = Phrase::parse(&written).unwrap();
    assert_eq!(written, write_phrase(&b));
    assert_eq!(&b.author[..], b"Example Author");
    assert_eq!(&b.tags[..], b"bass, 8 steps");
    let [first, second] = b.tracks() else { panic!("{} tracks", b.tracks().len()) };
    assert_eq!((first.octaves, first.channel, first.min_held, first.max_held), (2, 10, 4, ANY_COUNT));
    assert_eq!((second.first, second.root_mask, second.type_mask), (2, 0x0f0, 0x3_ffff_ffff));
    assert_eq!((second.rules[0].bass, second.rules[0].high, second.rules[0].retrigger), (true, 255, 4));
    assert_eq!(second.style_type, 8);
}

#[test]
fn rejects_bad_input() {
    error("");
    assert!(error("oscairn-phrase 2\ntrack\nend\n").contains("version"));
    let backwards = "oscairn-phrase 1\ntrack\n  note 10 p0 v1 g1\n  note 5 p0 v1 g1\nend\n";
    assert!(error(backwards).contains("line 4"));
    error("oscairn-phrase 1\ntrack\n  note 0 p0 v1 g1\n");
    error("oscairn-phrase 1\nname \"x\"\n");
    for line in ["note 0 p0 v0 g1", "note 0 q0 v1 g1", "note 0 p0 v1 g1 loud", "note 0 p16 v1 g1", "template 60 x62"] {
        error(&format!("oscairn-phrase 1\ntrack\n  {line}\nend\n"));
    }
}

#[test]
fn rejects_too_many_events() {
    let events: String = (0..=MAX_EVENTS).map(|i| format!("  cc {i} 1 1\n")).collect();
    assert!(error(&format!("oscairn-phrase 1\ntrack\n{events}end\n")).contains("too many events"));
}

#[test]
fn rejects_an_empty_quoted_word_for_a_prefixed_one() {
    for text in ["note 0 p0 \"", "note 0 p0 \"\" g1\nend\n", "note 0 p0 v1 \"", "template 60 \"", "note 0 \""] {
        error(&format!("oscairn-phrase 1\ntrack\n  {text}"));
    }
}

#[test]
fn survives_mutations_and_writes_a_fixed_point() {
    // Random edits of a phrase that uses every statement: whatever parses writes to a text that parses to the same
    // text again.
    let base = "oscairn-phrase 1\nname \"Two words\"\nauthor \"J\"\ntags \"a, b\"\nppq 96\nlength 960\nmeter 2 4\n\
         sfx 120 127 30 50 100\n\
         track\n  select index-last\n  keys template+upper\n  held 2 3\n  template 48 c55 a36\n  accent\n  lift 1\n  \
         root 50\n  channel 3\n  randomize 0 127 2 127 -1 1 -3 3\n  chords 0x0f0 0x3ffffffff\n  note 0 p0 v100 g60\n  \
         note 120 p1+1 v90 g60\n  note 240 p2-1/k64 v80 g30\n  note 360 k60 v1 g1\n  note 480 r62 v127 g480\n  \
         cc 480 74 10\n  bend 600 -8192\n  pressure 700 5\nend\n\
         track\n  select style\n  style 7 8\n  style-range 40 90\n  rule low 1 3 1 5 0 255 4\n  note 10 k36 v100 g60\n\
         end\ntrack\n  select up\n  octaves 3\n  note 0 p0 v100 g10\nend\n";
    let alphabet = b"0123456789abcdefghijklmnopqrstuvwxyz \n\"#-+/x\t\r";
    let mut r = 0x9E37_79B9u32;
    let mut below = |n: usize| {
        r ^= r << 13;
        r ^= r >> 17;
        r ^= r << 5;
        r as usize % n
    };
    let mut parsed = 0;
    for _ in 0..3000 {
        let mut s = base.as_bytes().to_vec();
        for _ in 0..1 + below(3) {
            let at = below(s.len());
            match below(5) {
                0 => s[at] = alphabet[below(alphabet.len())],
                1 => drop(s.drain(at..(at + 1 + below(3)).min(s.len()))),
                2 => s.insert(at, alphabet[below(alphabet.len())]),
                3 if s[at].is_ascii_digit() => s[at] = b'0' + below(10) as u8, // another value
                3 => {}
                _ => {
                    let from = below(s.len());
                    let copy = s[from..(from + below(40)).min(s.len())].to_vec();
                    s.splice(at..at, copy);
                }
            }
        }
        let Ok(a) = Phrase::parse(&s) else { continue };
        parsed += 1;
        let written = write_phrase(&a);
        let text = String::from_utf8_lossy(&written);
        let b = Phrase::parse(&written).unwrap_or_else(|e| panic!("written phrase does not parse: {e}\n{text}"));
        assert_eq!(text, String::from_utf8_lossy(&write_phrase(&b)));
    }
    assert!(parsed > 300, "{parsed}");
}
