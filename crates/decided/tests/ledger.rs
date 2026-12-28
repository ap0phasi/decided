//! Integration tests for append-only DuckDB ledger persistence.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided::ledger::{compute_data_snapshot, Ledger, LedgerRow};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "decided-ledger-{label}-{}-{nanos}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn row(run_id: &str, check_id: &str, status: &str) -> LedgerRow {
    LedgerRow {
        run_timestamp: "2026-12-28T00:00:00Z".to_string(),
        run_id: run_id.to_string(),
        note_id: "imu_cutoff".to_string(),
        check_id: check_id.to_string(),
        query_kind: "check".to_string(),
        result_status: status.to_string(),
        detail: None,
        decision_status: Some("OK".to_string()),
        git_commit: "abc123".to_string(),
        data_snapshot: "sha256:snapshot".to_string(),
    }
}

#[test]
fn ledger_appends_rows_and_preserves_earlier_runs() {
    let dir = temp_dir("append");
    let ledger = Ledger::new(dir.join("nested/ledger.duckdb"));
    assert_eq!(ledger.row_count().unwrap(), 0);

    let first = row("run-1", "below-nyquist", "PASS");
    ledger.append_row(&first).unwrap();
    assert_eq!(ledger.row_count().unwrap(), 1);

    let second = row("run-2", "below-nyquist", "FAIL");
    let third = row("run-2", "noise-tolerable", "PASS");
    ledger.append_rows(&[second, third]).unwrap();

    let rows = ledger.read_all().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().filter(|item| item.run_id == "run-1").count(), 1);
    assert_eq!(rows.iter().filter(|item| item.run_id == "run-2").count(), 2);
    assert!(rows.iter().any(|item| item.result_status == "FAIL"));
    // Rows retain the exact fields that were inserted.
    assert_eq!(
        rows.iter()
            .find(|item| item.check_id == "noise-tolerable")
            .unwrap()
            .result_status,
        "PASS"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ledger_database_can_be_queried_directly_as_append_only_table() {
    let dir = temp_dir("query");
    let path = dir.join("ledger.duckdb");
    let ledger = Ledger::new(&path);
    ledger
        .append_rows(&[row("run-1", "a", "PASS"), row("run-1", "b", "PASS")])
        .unwrap();
    ledger.append_row(&row("run-2", "a", "FAIL")).unwrap();

    let conn = duckdb::Connection::open(&path).unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM decided_ledger", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 3);
    let distinct_runs: i64 = conn
        .query_row(
            "SELECT count(DISTINCT run_id) FROM decided_ledger",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(distinct_runs, 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn data_snapshot_changes_when_declared_data_changes() {
    let dir = temp_dir("snapshot");
    fs::create_dir_all(dir.join("data")).unwrap();
    fs::write(dir.join("data/imu.csv"), "dt_us\n1000\n").unwrap();
    let sources = dir.join("sources.sql");
    fs::write(
        &sources,
        "-- comment 'ignored.csv'\nCREATE VIEW imu AS SELECT * FROM read_csv_auto('data/imu.csv');\n",
    )
    .unwrap();

    let first = compute_data_snapshot(Some(&sources), &dir);
    assert!(first.starts_with("sha256:"));
    let same = compute_data_snapshot(Some(&sources), &dir);
    assert_eq!(first, same);

    fs::write(dir.join("data/imu.csv"), "dt_us\n1000\n1010\n").unwrap();
    let changed = compute_data_snapshot(Some(&sources), &dir);
    assert_ne!(first, changed);
    let _ = fs::remove_dir_all(&dir);
}
