//! The relay's diff-engine golden fixtures (`Tests/DiffEngineTests/Fixtures/*.json`).
//!
//! Each fixture holds a `before` screen, an `after` screen, and the ops the relay emits for
//! that transition. The client never computes diffs, so the property that matters here is
//! that applying the relay's ops to `before` reproduces `after`. Where the column count is
//! unchanged, [`diff::compute`] must also match the relay byte for byte.

// Integration-test helpers panic on failure by design; clippy's test allowances only
// cover `#[test]` functions themselves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::PathBuf;

use cmux_proto::{DiffOp, Screen, diff, hasher};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    before: Screen,
    after: Screen,
    expected_ops: Vec<DiffOp>,
}

fn fixtures() -> Vec<(String, Fixture)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/diff");
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let fixture = serde_json::from_slice(&fs::read(&path).unwrap())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            (name, fixture)
        })
        .collect()
}

#[test]
fn all_seven_fixtures_are_present() {
    assert_eq!(fixtures().len(), 7);
}

#[test]
fn applying_relay_ops_reproduces_the_after_screen() {
    for (name, fix) in fixtures() {
        let mut screen = fix.before.clone();
        diff::apply(&fix.expected_ops, &mut screen).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(screen.rows, fix.after.rows, "{name}: rows");
        assert_eq!(screen.cursor, fix.after.cursor, "{name}: cursor");
        // Geometry never travels in a diff, so applying ops leaves the column count alone.
        assert_eq!(screen.cols, fix.before.cols, "{name}: cols");
        assert_eq!(
            hasher::hash(&screen),
            hasher::hash(&fix.after),
            "{name}: checksum"
        );
    }
}

#[test]
fn compute_matches_relay_when_geometry_is_unchanged() {
    let mut skipped = Vec::new();
    for (name, fix) in fixtures() {
        if fix.before.cols != fix.after.cols {
            skipped.push(name);
            continue;
        }
        assert_eq!(
            diff::compute(&fix.before, &fix.after),
            fix.expected_ops,
            "{name}"
        );
    }
    // Only the resize fixture changes the column count. A new fixture that lands on this list
    // by accident would silently lose its `compute` check.
    assert_eq!(skipped, ["05-clear-resize.json"]);
}

#[test]
fn ops_survive_a_wire_round_trip() {
    for (name, fix) in fixtures() {
        let text = serde_json::to_string(&fix.expected_ops).unwrap();
        let back: Vec<DiffOp> = serde_json::from_str(&text).unwrap();
        assert_eq!(back, fix.expected_ops, "{name}");
    }
}
