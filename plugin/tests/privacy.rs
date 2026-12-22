// SPDX-License-Identifier: MIT
//! Opening a Performance with the plugin touches none of the user's protected folders and leaves nothing in the home
//! folder: tests/privacy-check.sh runs this test again under a temporary home, as the host.
#![cfg(unix)]

mod common;

use common::*;
use std::path::Path;
use std::process::Command;

const AS_HOST: &str = "ARP_PRIVACY_HOST";

#[test]
fn opening_a_performance_leaves_the_users_folders_alone() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests");
    if std::env::var_os(AS_HOST).is_none() {
        let mut check = Command::new(tests.join("privacy-check.sh"));
        let status = check.arg(std::env::current_exe().unwrap()).env(AS_HOST, "1").status().unwrap();
        assert!(status.success());
        return;
    }
    // The state names an asset of the library "user", which the host has.
    let asset = tests.join("privacy/library/0123/My Up.ophr");
    let offers = Offers { assets: Some(Some(asset)), ..Offers::default() };
    let play = |state: &[u8]| {
        let p = Instance::new(offers.clone());
        assert!(p.load(state));
        p.main_thread();
        assert!(!p.run(&[(0, on(60, 1)), (12000, off(60, 1))], 24000, 256).ons().is_empty());
        p.save()
    };
    let saved = play(&std::fs::read(tests.join("privacy/state")).unwrap());
    assert!(saved.contains("asset 0 user"));
    play(saved.as_bytes());
}
