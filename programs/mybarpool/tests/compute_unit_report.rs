//! The bench is harness-free; exercise its Markdown output in `cargo test`.

#[path = "../benches/report/mod.rs"]
mod report;

use std::time::{Duration, UNIX_EPOCH};

#[test]
fn first_run_and_repeat_keep_the_committed_format() {
    let now = UNIX_EPOCH + Duration::new(1_794_360_151, 793_167_163);
    let rows = [("initialize", 26387)];
    let history = report::update("", &rows, now, "solana-cli 4.3.2").unwrap();
    assert_eq!(
        history,
        "#### 2026-11-11 01:22:31.793167163 UTC\n\n\
         Solana CLI Version: solana-cli 4.3.2\n\n\
         | Name | CUs | Delta |\n\
         |------|------|-------|\n\
         | initialize | 26387 | - new - |\n\n"
    );
    assert!(report::update(&history, &rows, UNIX_EPOCH, "Unknown").is_none());
}

#[test]
fn deltas_use_only_the_latest_table_by_name_and_preserve_history() {
    let older = report::update("", &[("up", 2), ("new", 3)], UNIX_EPOCH, "Unknown").unwrap();
    let previous = [("up", 1), ("down", 2000), ("same", 10)];
    let history = report::update(&older, &previous, UNIX_EPOCH, "Unknown").unwrap();
    let rows = [("same", 10), ("down", 999), ("up", 1_000_001), ("new", 3)];
    let updated = report::update(&history, &rows, UNIX_EPOCH, "Unknown").unwrap();
    assert!(updated.ends_with(&format!(
        "| same | 10 | -- |\n\
         | down | 999 | -1,001 |\n\
         | up | 1000001 | +1,000,000 |\n\
         | new | 3 | - new - |\n\n{history}"
    )));
    assert!(report::update(&updated, &rows, UNIX_EPOCH, "Unknown").is_none());
}

#[test]
fn utc_handles_leap_centuries_and_fractional_seconds() {
    for (seconds, nanos, expected) in [
        (0, 0, "1970-01-01 00:00:00"),
        (951_782_400, 1_000_000, "2000-02-29 00:00:00.001"),
        (4_107_542_400, 12_000, "2100-03-01 00:00:00.000012"),
    ] {
        let now = UNIX_EPOCH + Duration::new(seconds, nanos);
        let table = report::update("", &[("test", 1)], now, "Unknown").unwrap();
        assert!(table.starts_with(&format!("#### {expected} UTC\n")));
    }
}
