//! Spike 5: parse the saved `/foryou` page, and fail predictably on junk.
//!
//! Success is not "it did not crash": the ids, geometry, counters and variant
//! list must match the fixture, the parse must be fast enough to repeat on every
//! navigation, and every malformed input must return a typed error quickly and
//! without a panic.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use tiktok_parser::ParseError;

fn main() -> ExitCode {
    let path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/web/foryou.body.txt")
        });

    let html = match std::fs::read_to_string(&path) {
        Ok(html) => html,
        Err(error) => {
            eprintln!(
                "spike=island verdict=BLOCKED reason=read {}: {error}",
                path.display()
            );
            return ExitCode::from(2);
        }
    };

    let waf_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/web/root_browser.body.txt");
    let waf_stub = std::fs::read_to_string(&waf_path).unwrap_or_default();

    const RUNS: u32 = 100;
    let mut best_us = u128::MAX;
    let mut total_us = 0_u128;
    let mut timings = Vec::with_capacity(RUNS as usize);
    let mut page = None;

    for _ in 0..RUNS {
        let started = Instant::now();
        match tiktok_parser::parse_foryou_html(&html) {
            Ok(parsed) => {
                let elapsed = started.elapsed().as_micros();
                best_us = best_us.min(elapsed);
                total_us += elapsed;
                timings.push(elapsed as f64);
                page = Some(parsed);
            }
            Err(error) => {
                eprintln!("spike=island verdict=FAIL reason=parse: {error}");
                return ExitCode::FAILURE;
            }
        }
    }

    let Some(page) = page else {
        eprintln!("spike=island verdict=FAIL reason=no result");
        return ExitCode::FAILURE;
    };

    let mut failures = Vec::new();
    if page.items.len() != 2 {
        failures.push(format!("expected 2 items, got {}", page.items.len()));
    }
    let ids: Vec<&str> = page.items.iter().map(|item| item.id.as_str()).collect();
    if ids != ["7697248772358769938", "7693113599358864647"] {
        failures.push(format!("unexpected ids: {ids:?}"));
    }
    if let Some(first) = page.items.first() {
        if first.video.bitrate_info.len() != 4 {
            failures.push(format!(
                "first item has {} variants, expected 4",
                first.video.bitrate_info.len()
            ));
        }
        if first
            .video
            .bitrate_info
            .first()
            .map(|b| b.gear_name.as_str())
            != Some("normal_540_0")
        {
            failures.push("first variant is not normal_540_0".to_owned());
        }
        if first.stats.digg_count != 332_800 || first.stats_v2.digg_count != 332_800 {
            failures.push("counter mismatch between stats and statsV2".to_owned());
        }
    }

    let mean_us = total_us as f64 / f64::from(RUNS);
    let p95_us = percentile(&timings, 95);
    println!(
        "spike=island fixture={} bytes={} items={} runs={RUNS} best_us={best_us} mean_us={mean_us:.1} p95_us={p95_us:.1}",
        path.display(),
        html.len(),
        page.items.len()
    );
    for item in &page.items {
        println!(
            "  id={} author_id={} {}x{} {}s variants={} digg={}",
            item.id,
            item.author.id,
            item.video.width,
            item.video.height,
            item.video.duration,
            item.video.bitrate_info.len(),
            item.stats.digg_count
        );
    }

    // --- malformed inputs --------------------------------------------------
    // Each case must produce a typed error, not a panic and not a bogus page.
    let malformed: Vec<(&str, String)> = vec![
        ("empty", String::new()),
        ("waf-stub", waf_stub.clone()),
        (
            "truncated-json",
            "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">{\"__DEFAULT_SCOPE__\":</script>"
                .to_owned(),
        ),
        (
            "wrong-scope",
            "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">{\"other\":1}</script>".to_owned(),
        ),
        (
            "empty-scope",
            "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">{\"__DEFAULT_SCOPE__\":{}}</script>"
                .to_owned(),
        ),
        (
            "marker-in-text",
            "body text __UNIVERSAL_DATA_FOR_REHYDRATION__ <b>not a script</b>".to_owned(),
        ),
        (
            "no-close-tag",
            "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">{\"__DEFAULT_SCOPE__\":{}}"
                .to_owned(),
        ),
        ("one-megabyte", "x".repeat(1024 * 1024)),
    ];

    const ERROR_RUNS: u32 = 200;
    let mut malformed_failures = 0_u32;
    println!(
        "  malformed_cases={} runs_each={ERROR_RUNS}",
        malformed.len()
    );
    for (name, input) in &malformed {
        let mut best = u128::MAX;
        let mut total = 0_u128;
        let mut observed: Option<String> = None;
        let mut panicked = false;
        for _ in 0..ERROR_RUNS {
            let started = Instant::now();
            let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tiktok_parser::parse_foryou_html(input)
            }));
            let elapsed = started.elapsed().as_micros();
            best = best.min(elapsed);
            total += elapsed;
            match attempt {
                Ok(Ok(parsed)) => {
                    observed = Some(format!(
                        "UNEXPECTED_OK items={} status={}",
                        parsed.items.len(),
                        parsed.status_code
                    ));
                }
                Ok(Err(error)) => {
                    observed = Some(error_label(&error));
                }
                Err(_) => {
                    panicked = true;
                    observed = Some("PANIC".to_owned());
                }
            }
        }
        if panicked
            || observed
                .as_deref()
                .is_some_and(|text| text.starts_with("UNEXPECTED_OK"))
        {
            malformed_failures += 1;
            failures.push(format!("malformed case `{name}` did not fail cleanly"));
        }
        println!(
            "    case={name} bytes={} error={} best_us={best} mean_us={:.2}",
            input.len(),
            observed.as_deref().unwrap_or("none"),
            total as f64 / f64::from(ERROR_RUNS)
        );
    }

    if malformed_failures == 0 {
        println!("  malformed_all_typed_errors=true");
    }

    if failures.is_empty() {
        println!("spike=island verdict=PASS");
        ExitCode::SUCCESS
    } else {
        for failure in &failures {
            eprintln!("  FAIL: {failure}");
        }
        println!("spike=island verdict=FAIL");
        ExitCode::FAILURE
    }
}

fn error_label(error: &ParseError) -> String {
    match error {
        ParseError::IslandMissing => "IslandMissing".to_owned(),
        ParseError::ScopeMissing(scope) => format!("ScopeMissing({scope})"),
        ParseError::Json(_) => "Json".to_owned(),
    }
}

fn percentile(values: &[f64], percent: usize) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = ((sorted.len() - 1) * percent / 100).min(sorted.len() - 1);
    sorted[index]
}
