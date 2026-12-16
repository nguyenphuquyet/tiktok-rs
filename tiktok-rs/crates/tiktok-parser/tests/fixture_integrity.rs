//! Fixture integrity: every copied fixture matches its recorded SHA-256, and
//! matches the research original when that tree is present.
//!
//! This test fails if a fixture is edited "to make a parser test pass". That is
//! the point.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn hex_digest(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn research_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../research/fixtures")
}

fn read_sums() -> Vec<(String, String)> {
    let path = fixtures_dir().join("SHA256SUMS");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (hash, relative) = line
            .split_once("  ")
            .unwrap_or_else(|| panic!("malformed SHA256SUMS line: {line}"));
        assert_eq!(hash.len(), 64, "not a sha256: {line}");
        entries.push((hash.to_owned(), relative.to_owned()));
    }
    entries
}

#[test]
fn every_copied_fixture_matches_its_recorded_hash() {
    let root = fixtures_dir();
    let entries = read_sums();
    // 28 distributed captures: the two raw session dumps
    // (`web/foryou_headers.json`, `web/observations.json`) are deliberately
    // excluded from the public tree — see MANIFEST.md — so the floor is 28.
    assert!(entries.len() >= 28, "expected at least 28 fixtures");
    for (expected, relative) in &entries {
        let path = root.join(relative);
        let bytes =
            std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        assert_eq!(
            &hex_digest(&bytes),
            expected,
            "fixture changed without updating SHA256SUMS: {relative}"
        );
    }
}

#[test]
fn every_copied_fixture_still_matches_the_research_original() {
    let research = research_dir();
    if !research.is_dir() {
        // The integration test tree may be consumed outside the research repo.
        // The recorded-hash test above still runs in that case.
        eprintln!(
            "note: {} is absent; original-byte comparison skipped",
            research.display()
        );
        return;
    }
    for (expected, relative) in read_sums() {
        if relative.starts_with("media/") {
            // Derived from a locally authorised user clip, not copied from
            // research/fixtures/; the recorded-hash test above still covers it.
            continue;
        }
        let original = research.join(&relative);
        let bytes = std::fs::read(&original)
            .unwrap_or_else(|error| panic!("read {}: {error}", original.display()));
        assert_eq!(
            &hex_digest(&bytes),
            &expected,
            "copy is not byte-identical to the research original: {relative}"
        );
    }
}

#[test]
fn the_load_bearing_fixtures_are_present() {
    let root = fixtures_dir();
    for required in [
        "web/foryou.body.txt",
        "web/foryou_items.json",
        "web/foryou_repeat_ids.json",
        "web/root_browser.body.txt",
        "web/api/comment_list_1.json",
        "media/testh264_3s.mp4",
        "media/testh264_seek.mp4",
        "media/testh264_gop.h264",
        "SHA256SUMS",
        "MANIFEST.md",
    ] {
        assert!(
            root.join(required).is_file(),
            "missing required fixture: {required}"
        );
    }
}

#[test]
fn executable_third_party_bundles_are_not_in_the_test_tree() {
    let root = fixtures_dir();
    let mut stack = vec![root];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).expect("read fixture directory") {
            let entry = entry.expect("directory entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|value| value.to_str()) == Some("js") {
                panic!(
                    "third-party JS must stay in research/fixtures, not tests/fixtures: {}",
                    path.display()
                );
            }
        }
    }
}
