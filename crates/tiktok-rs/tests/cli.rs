//! Integration tests for the Phase 0 binary. These launch the real executable
//! and read its stdout; there is no network and no fixture mutation.

use std::path::Path;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tiktok-rs"))
        .args(args)
        .output()
        .expect("spawn tiktok-rs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/web")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[test]
fn version_is_printed_and_exits_zero() {
    let output = run(&["--version"]);
    assert!(output.status.success());
    assert!(stdout(&output).starts_with("tiktok-rs 0.0.0"));
}

#[test]
fn the_capability_table_reports_gated_rows() {
    let output = run(&["--caps"]);
    assert!(output.status.success());
    let text = stdout(&output);
    assert!(text.contains("Phase 8 desktop build"));
    assert!(text.contains("FeedPagination"));
    assert!(text.contains("available"));
    assert!(text.contains("gated"));
    assert!(text.contains("B2"));
    assert!(text.contains("For You (anonymous sample)"));
}

#[test]
fn the_json_table_has_every_capability_and_unlocks_feed_pagination() {
    let output = run(&["--caps", "--json"]);
    assert!(output.status.success());
    let rows: Vec<serde_json::Value> = serde_json::from_str(&stdout(&output)).expect("json rows");
    assert_eq!(rows.len(), 28);
    let pagination = rows
        .iter()
        .find(|row| row["capability"] == "FeedPagination")
        .expect("FeedPagination row");
    assert_eq!(pagination["state"], "available");
    assert!(pagination["barrier"].is_null());
    assert_eq!(pagination["detail"], "works");

    let search = rows
        .iter()
        .find(|row| row["capability"] == "SearchResults")
        .expect("SearchResults row");
    assert_eq!(search["state"], "available");
    assert!(search["barrier"].is_null());
    assert!(action_detail_mentions_signed_or_works(search));
}

fn action_detail_mentions_signed_or_works(row: &serde_json::Value) -> bool {
    let detail = row["detail"].as_str().unwrap_or_default();
    detail == "works" || detail.to_ascii_lowercase().contains("signed")
}

#[test]
fn the_auth_map_is_labeled_phase_8() {
    let output = run(&["--caps", "--auth-map"]);
    assert!(output.status.success());
    let text = stdout(&output);
    assert!(text.contains("Phase 8 isolated window"));
    assert!(text.contains("WebViewLogin"));
    assert!(text.contains("isolated window"));
    assert!(text.contains("SessionPersistence"));
    assert!(text.contains("available"));
    assert!(!text.contains("design only"));
}

#[test]
fn the_fixture_demo_shows_two_items_and_a_variant_choice() {
    let output = run(&["--fixture", &fixture("foryou.body.txt")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = stdout(&output);
    assert!(text.contains("items=2"));
    assert!(text.contains("7697248772358769938"));
    assert!(text.contains("variants=4"));
    assert!(text.contains("best=normal_540_0"));
}

#[test]
fn a_challenge_fixture_fails_as_a_parse_error_not_as_a_silent_empty_feed() {
    let output = run(&["--fixture", &fixture("root_browser.body.txt")]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("hydration island not found"));
}

#[test]
fn unknown_arguments_exit_two() {
    let output = run(&["--definitely-not-a-flag"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown argument"));
}

#[test]
fn help_documents_offline_live_probe_and_media_flags() {
    let output = run(&["--help"]);
    assert!(output.status.success());
    let text = stdout(&output);
    assert!(text.contains("--offline"));
    assert!(text.contains("--live-probe"));
    assert!(text.contains("--open-comments"));
    assert!(text.contains("--media <path>"));
    assert!(text.contains("--no-media"));
    assert!(text.contains("--seek <seconds>"));
    assert!(text.contains("--paused"));
    assert!(text.contains("--media-bench"));
    assert!(text.contains("--memory-bench"));
    assert!(text.contains("--audio <mode>"));
    assert!(text.contains("--items <n>"));
}

#[test]
fn audio_and_memory_flag_validation_is_explicit() {
    let output = run(&["--audio", "loud"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--audio expects"));

    let output = run(&["--memory-bench", "--no-media"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--no-media"));

    let output = run(&["--memory-bench", "--items", "0"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("positive count"));
}

#[test]
fn memory_bench_cycles_items_and_reports_bounded_rss() {
    let media = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/media/testh264_3s.mp4")
        .to_string_lossy()
        .into_owned();
    let output = run(&[
        "--memory-bench",
        "--items",
        "2",
        "--media",
        &media,
        "--audio",
        "silent",
        "--offline",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = stdout(&output);
    assert!(text.contains("items=2"), "{text}");
    assert!(text.contains("memory-bench item=1"), "{text}");
    assert!(text.contains("verdict=PASS"), "{text}");
}

#[test]
fn a_missing_explicit_media_file_fails_before_the_bench() {
    let output = run(&[
        "--media",
        "definitely-not-a-clip.mp4",
        "--media-bench",
        "--offline",
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("media file not found"), "{stderr}");
}

#[test]
fn media_bench_refuses_no_media_and_bad_seek_values() {
    let output = run(&["--media-bench", "--no-media"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--no-media"));

    let output = run(&["--seek", "not-a-number"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid seek time"));

    let output = run(&["--seek", "-1"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("non-negative"));
}

#[test]
fn media_and_no_media_are_mutually_exclusive() {
    let output = run(&["--media", "clip.mp4", "--no-media"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be combined"));
}

#[test]
fn live_probe_refuses_the_offline_combination() {
    let output = run(&["--live-probe", "--offline"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be combined with --offline"));
}

#[test]
fn offline_fixture_demo_does_not_need_the_network() {
    let output = run(&["--offline", "--fixture", &fixture("foryou.body.txt")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = stdout(&output);
    assert!(text.contains("items=2"));
}
