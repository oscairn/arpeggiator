// SPDX-License-Identifier: MIT
//! The states saved by each published version (tests/states/<version>/<name>.state) open in this build, which renders a
//! block and reads back the parameters they set, and every other at its default. The last version's save byte for byte the
//! same here.

mod common;

use common::*;

const VERSIONS: [&str; 11] =
    ["0.1.3", "0.1.4", "0.1.8", "0.1.9", "0.2.0", "0.2.3", "0.3.0", "0.3.2", "0.3.3", "0.4.0", "0.4.1"];
const STATES: [(&str, &[(u32, f64)]); 3] = [
    ("default", &[]),
    ("swing-octave", &[(11, 30.0), (14, 1.0)]), // Swing 30, Octave Range 1
    ("hold-direct", &[(2, 2.0), (3, 2.0), (5, 1.0)]), // Hold On, Key Mode Direct, Trigger Toggle
];

#[test]
fn states_of_published_versions_open() {
    for version in VERSIONS {
        for (name, set) in STATES {
            let path = format!("{}/../tests/states/{version}/{name}.state", env!("CARGO_MANIFEST_DIR"));
            let state = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
            let p = Instance::new(Offers::default());
            assert!(p.load(&state), "{path}");
            if version == VERSIONS[VERSIONS.len() - 1] {
                assert_eq!(p.save().as_bytes(), state, "{path}");
            }
            p.run(&[], 480, 480);
            assert_ne!(p.status.get(), CLAP_PROCESS_ERROR);
            let infos = p.infos();
            assert_eq!(infos.len(), 49);
            for info in infos {
                let expected = set.iter().find(|s| s.0 == info.id).map_or(info.default_value, |s| s.1);
                assert_eq!(p.value(info.id), expected, "{path}: parameter {}", info.id);
            }
        }
    }
}
