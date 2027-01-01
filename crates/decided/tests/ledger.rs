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

#[test]
fn proof_ledger_appends_rows_without_changing_existing_ledger() {
    use decided::ledger::ProofLedgerRow;

    let dir = temp_dir("proof-append");
    let ledger = Ledger::new(dir.join("ledger.duckdb"));
    ledger
        .append_row(&row("run-1", "below-nyquist", "PASS"))
        .unwrap();

    let proof_row = ProofLedgerRow {
        run_timestamp: "2026-12-28T00:00:00Z".to_string(),
        run_id: "proof-run-1".to_string(),
        note_id: "dispatch_never_sheds_critical".to_string(),
        check_name: "dispatch-never-sheds-critical".to_string(),
        harness: "dispatch_never_sheds_critical".to_string(),
        component: "microgrid_controller::dispatch".to_string(),
        command: "cargo run -q -p microgrid-proofs -- dispatch".to_string(),
        result: "PASS".to_string(),
        detail: Some("ok".to_string()),
        duration_ms: 42,
        git_commit: "abc123".to_string(),
        input_hashes: "sha256:proof".to_string(),
    };
    ledger.append_proof_row(&proof_row).unwrap();
    let second = ProofLedgerRow {
        result: "FAIL".to_string(),
        check_name: "second".to_string(),
        detail: Some("boom".to_string()),
        duration_ms: 7,
        ..proof_row.clone()
    };
    ledger.append_proof_rows(&[second]).unwrap();

    assert_eq!(ledger.row_count().unwrap(), 1);
    assert_eq!(ledger.proof_row_count().unwrap(), 2);
    let existing = ledger.read_all().unwrap();
    assert_eq!(existing[0].check_id, "below-nyquist");
    let proof_rows = ledger.read_proof_rows().unwrap();
    assert_eq!(proof_rows.len(), 2);
    let pass = proof_rows
        .iter()
        .find(|row| row.result == "PASS")
        .expect("pass row");
    assert_eq!(pass.note_id, "dispatch_never_sheds_critical");
    assert_eq!(pass.check_name, "dispatch-never-sheds-critical");
    assert_eq!(pass.harness, "dispatch_never_sheds_critical");
    assert_eq!(pass.component, "microgrid_controller::dispatch");
    assert_eq!(pass.command, "cargo run -q -p microgrid-proofs -- dispatch");
    assert_eq!(pass.detail.as_deref(), Some("ok"));
    assert_eq!(pass.duration_ms, 42);
    assert_eq!(pass.git_commit, "abc123");
    assert_eq!(pass.input_hashes, "sha256:proof");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn artifact_ledger_appends_rows_without_changing_existing_ledgers() {
    use decided::ledger::ArtifactLedgerRow;

    let dir = temp_dir("artifact-append");
    let ledger = Ledger::new(dir.join("ledger.duckdb"));
    ledger
        .append_row(&row("run-1", "below-nyquist", "PASS"))
        .unwrap();
    ledger
        .append_proof_row(&decided::ledger::ProofLedgerRow {
            run_timestamp: "2026-12-28T00:00:00Z".to_string(),
            run_id: "proof-run-1".to_string(),
            note_id: "claim".to_string(),
            check_name: "claim-holds".to_string(),
            harness: "claim_holds".to_string(),
            component: "crate::claim".to_string(),
            command: "cargo test".to_string(),
            result: "PASS".to_string(),
            detail: None,
            duration_ms: 1,
            git_commit: "abc123".to_string(),
            input_hashes: "sha256:proof".to_string(),
        })
        .unwrap();

    let artifact_row = ArtifactLedgerRow {
        run_timestamp: "2026-12-28T00:00:00Z".to_string(),
        run_id: "artifact-run-1".to_string(),
        note_id: "evidence".to_string(),
        artifact_name: "report".to_string(),
        command: "make report".to_string(),
        sources_json: "[\"src/lib.rs\"]".to_string(),
        note_hash: "sha256:note".to_string(),
        source_hashes_json: "{\"src/lib.rs\":\"sha256:source\"}".to_string(),
        input_hash: "sha256:artifact".to_string(),
        recorded_by: "tester".to_string(),
        git_commit: "abc123".to_string(),
    };
    ledger.append_artifact_row(&artifact_row).unwrap();
    let second = ArtifactLedgerRow {
        artifact_name: "second".to_string(),
        input_hash: "sha256:artifact-2".to_string(),
        ..artifact_row.clone()
    };
    ledger.append_artifact_rows(&[second]).unwrap();

    assert_eq!(ledger.row_count().unwrap(), 1);
    assert_eq!(ledger.proof_row_count().unwrap(), 1);
    assert_eq!(ledger.artifact_row_count().unwrap(), 2);
    assert_eq!(ledger.read_all().unwrap()[0].check_id, "below-nyquist");
    let artifact_rows = ledger.read_artifact_rows().unwrap();
    let report = artifact_rows
        .iter()
        .find(|row| row.artifact_name == "report")
        .expect("report row");
    assert_eq!(report.note_id, "evidence");
    assert_eq!(report.command, "make report");
    assert_eq!(report.sources_json, "[\"src/lib.rs\"]");
    assert_eq!(report.note_hash, "sha256:note");
    assert_eq!(
        report.source_hashes_json,
        "{\"src/lib.rs\":\"sha256:source\"}"
    );
    assert_eq!(report.input_hash, "sha256:artifact");
    assert_eq!(report.recorded_by, "tester");
    assert_eq!(report.git_commit, "abc123");
    let _ = fs::remove_dir_all(&dir);
}
