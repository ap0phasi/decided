//! Public API tests for the locked-down DuckDB execution module.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use decided::db::{
    CheckFailure, CheckOutcome, DuckDbExecutor, QueryParams, ReadyOutcome, SandboxConfig, SqlValue,
};

struct TempFixture {
    base: PathBuf,
    sources: PathBuf,
    secret_csv: PathBuf,
}

impl TempFixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "decided-db-integration-{}-{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("data")).unwrap();

        fs::write(
            base.join("data/imu.csv"),
            "dt_us,noise_rms\n1000,0.01\n1000,0.02\n1012,0.03\n",
        )
        .unwrap();
        let secret_csv = base.join("secret.csv");
        fs::write(&secret_csv, "secret\n42\n").unwrap();

        let sources = base.join("sources.sql");
        fs::write(
            &sources,
            "-- Fixture sources for DuckDB execution tests.\n\
             CREATE VIEW imu AS\n\
             SELECT * FROM read_csv_auto('data/imu.csv');\n",
        )
        .unwrap();

        Self {
            base,
            sources,
            secret_csv,
        }
    }

    fn executor(&self) -> DuckDbExecutor {
        DuckDbExecutor::open(SandboxConfig::new().with_sources(&self.sources)).unwrap()
    }
}

impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn checks_pass_on_zero_rows_and_fail_on_returned_rows() {
    let fixture = TempFixture::new();
    let executor = fixture.executor();
    let params = QueryParams::new();

    assert_eq!(
        executor.run_check("SELECT * FROM imu WHERE dt_us < 500", &params),
        CheckOutcome::Pass
    );
    assert_eq!(
        executor.run_check("SELECT * FROM imu WHERE dt_us > 500", &params),
        CheckOutcome::Fail {
            failure: CheckFailure::ReturnedRows { row_count: 3 }
        }
    );
    let outcome = executor.run_check("SELECT * FROM imu WHERE dt_us > 500", &params);
    assert!(outcome.is_fail());
    assert!(CheckOutcome::Pass.is_pass());
}

#[test]
fn missing_data_and_query_errors_fail_checks() {
    let fixture = TempFixture::new();
    let executor = fixture.executor();
    let params = QueryParams::new();

    // Missing CSV data behind a declared view is a check failure.
    fs::remove_file(fixture.base.join("data/imu.csv")).unwrap();
    match executor.run_check("SELECT * FROM imu", &params) {
        CheckOutcome::Fail {
            failure: CheckFailure::QueryError { message },
        } => assert!(
            message.to_ascii_lowercase().contains("imu.csv")
                || message.to_ascii_lowercase().contains("no files found"),
            "unexpected missing-data message: {message}"
        ),
        other => panic!("expected query error for missing data, got {other:?}"),
    }

    // Missing relation is a check failure.
    match executor.run_check("SELECT * FROM no_such_view", &params) {
        CheckOutcome::Fail {
            failure: CheckFailure::QueryError { message },
        } => assert!(
            message.to_ascii_lowercase().contains("no_such_view"),
            "unexpected missing-view message: {message}"
        ),
        other => panic!("expected query error for missing view, got {other:?}"),
    }

    // Syntax/type errors are check failures.
    assert!(matches!(
        executor.run_check("SELECT FROM WHERE", &params),
        CheckOutcome::Fail {
            failure: CheckFailure::QueryError { .. }
        }
    ));
    assert!(matches!(
        executor.run_check("SELECT nonexistent_column FROM imu", &params),
        CheckOutcome::Fail {
            failure: CheckFailure::QueryError { .. }
        }
    ));

    // Non-SELECT and multi-statement blocks are rejected as check failures.
    for invalid in [
        "DELETE FROM imu",
        "CREATE TABLE t (x INT)",
        "SELECT * FROM imu; DROP TABLE imu",
        "SELECT * FROM read_csv_auto('data/imu.csv')",
    ] {
        assert!(
            matches!(
                executor.run_check(invalid, &params),
                CheckOutcome::Fail {
                    failure: CheckFailure::QueryError { .. }
                }
            ),
            "expected check failure for {invalid:?}"
        );
    }
}

#[test]
fn query_parameters_substitute_as_of_and_code_values() {
    let fixture = TempFixture::new();
    let executor = fixture.executor();

    // SPEC-style cutoff check: rows returned when cutoff >= 500.
    let low_cutoff = QueryParams::new().with_value("imu_cutoff", SqlValue::Float(40.0));
    assert_eq!(
        executor.run_check(
            "SELECT $imu_cutoff AS cutoff WHERE $imu_cutoff >= 500",
            &low_cutoff
        ),
        CheckOutcome::Pass
    );
    let high_cutoff = QueryParams::new().with_value("imu_cutoff", SqlValue::Float(600.0));
    assert_eq!(
        executor.run_check(
            "SELECT $imu_cutoff AS cutoff WHERE $imu_cutoff >= 500",
            &high_cutoff
        ),
        CheckOutcome::Fail {
            failure: CheckFailure::ReturnedRows { row_count: 1 }
        }
    );

    // $as_of substitutes into DuckDB timestamp casts.
    let before_epoch = QueryParams::new().with_as_of("2020-01-01T00:00:00");
    assert_eq!(
        executor.run_check(
            "SELECT 1 WHERE $as_of::TIMESTAMP < TIMESTAMP '2021-01-01 00:00:00'",
            &before_epoch
        ),
        CheckOutcome::Fail {
            failure: CheckFailure::ReturnedRows { row_count: 1 }
        }
    );
    let after_epoch = QueryParams::new().with_as_of("2026-12-28T00:00:00");
    assert_eq!(
        executor.run_check(
            "SELECT 1 WHERE $as_of::TIMESTAMP < TIMESTAMP '2021-01-01 00:00:00'",
            &after_epoch
        ),
        CheckOutcome::Pass
    );

    // Text values are quoted/escaped, including single quotes.
    let label = QueryParams::new().with_value("label", SqlValue::Text("O'Brien".into()));
    assert_eq!(
        executor.run_check("SELECT 1 WHERE $label = 'O''Brien'", &label),
        CheckOutcome::Fail {
            failure: CheckFailure::ReturnedRows { row_count: 1 }
        }
    );
    assert_eq!(
        executor.run_check("SELECT 1 WHERE $label = 'someone_else'", &label),
        CheckOutcome::Pass
    );

    // Unknown parameters fail closed.
    match executor.run_check("SELECT $missing_value", &QueryParams::new()) {
        CheckOutcome::Fail {
            failure: CheckFailure::QueryError { message },
        } => assert!(
            message.contains("missing_value"),
            "unexpected unknown-parameter message: {message}"
        ),
        other => panic!("expected unknown parameter failure, got {other:?}"),
    }
}

#[test]
fn ready_queries_use_the_same_constrained_execution_path() {
    let fixture = TempFixture::new();
    let executor = fixture.executor();
    let params = QueryParams::new();

    assert_eq!(
        executor.run_ready("SELECT * FROM imu WHERE dt_us > 500", &params),
        ReadyOutcome::Ready { row_count: 3 }
    );
    assert_eq!(
        executor.run_ready("SELECT * FROM imu WHERE dt_us < 500", &params),
        ReadyOutcome::Waiting
    );
    assert!(matches!(
        executor.run_ready("SELECT * FROM no_such_view", &params),
        ReadyOutcome::Error { .. }
    ));
    assert!(matches!(
        executor.run_ready("SELECT * FROM no_such_view", &params),
        ReadyOutcome::Error { message } if message.to_ascii_lowercase().contains("no_such_view")
    ));
    // The same read-only/multi-statement and undeclared-access constraints apply.
    for invalid in [
        "DELETE FROM imu",
        "SELECT * FROM imu; SELECT 1",
        "SELECT * FROM read_csv_auto('data/imu.csv')",
        "SELECT * FROM 'data/imu.csv'",
    ] {
        assert!(
            matches!(
                executor.run_ready(invalid, &params),
                ReadyOutcome::Error { .. }
            ),
            "expected ready error for {invalid:?}"
        );
    }
}

#[test]
fn undeclared_external_access_is_rejected_while_declared_views_work() {
    let fixture = TempFixture::new();
    let executor = fixture.executor();
    let params = QueryParams::new();

    // Declared views execute normally.
    let output = executor
        .execute_select("SELECT count(*) AS n FROM imu", &params)
        .unwrap();
    assert_eq!(output.columns, vec!["n".to_owned()]);
    assert_eq!(output.rows, vec![vec![SqlValue::Integer(3)]]);

    // Direct table function to an undeclared file is rejected.
    let secret = fixture.secret_csv.to_str().unwrap();
    let direct_function =
        executor.run_check(&format!("SELECT * FROM read_csv_auto('{secret}')"), &params);
    assert!(
        direct_function.is_fail(),
        "direct read_csv_auto unexpectedly succeeded"
    );

    // Replacement scan of an undeclared file is rejected by validation and,
    // even if validation were bypassed, DuckDB's locked-down file access blocks
    // it. Here we assert the public path rejects it.
    let replacement = executor.run_check(&format!("SELECT * FROM '{secret}'"), &params);
    assert!(
        replacement.is_fail(),
        "replacement scan unexpectedly succeeded"
    );

    // A check that references the secret through SQL shipped in a view-like
    // string is still blocked.
    let as_literal = executor.run_check(
        &format!("SELECT 1 WHERE length('{secret}') = length('{secret}')"),
        &params,
    );
    // Pure string literal comparison is not external access; it returns a row.
    assert!(as_literal.is_fail());
}

#[test]
fn sandbox_settings_are_locked_read_only_and_limited() {
    let fixture = TempFixture::new();
    let executor = fixture.executor();
    let params = QueryParams::new();

    let setting = |name: &str| -> SqlValue {
        let output = executor
            .execute_select(
                &format!("SELECT current_setting('{name}') AS value"),
                &params,
            )
            .unwrap();
        output.rows[0][0].clone()
    };

    assert_eq!(
        setting("access_mode"),
        SqlValue::Text("read_only".to_owned())
    );
    assert_eq!(setting("threads"), SqlValue::Integer(2));
    assert_eq!(setting("temp_directory"), SqlValue::Text(String::new()));
    assert_eq!(
        setting("max_temp_directory_size"),
        SqlValue::Text("0 bytes".to_owned())
    );
    assert_eq!(setting("lock_configuration"), SqlValue::Bool(true));
    assert_eq!(setting("enable_external_access"), SqlValue::Bool(false));

    let memory_limit = match setting("memory_limit") {
        SqlValue::Text(value) => value,
        other => panic!("expected text memory_limit, got {other:?}"),
    };
    let numeric: f64 = memory_limit
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        numeric > 0.0 && numeric <= 256.0,
        "unexpected memory limit: {memory_limit}"
    );
    assert_eq!(executor.limits().threads, 2);
    assert_eq!(executor.limits().memory_limit, "256MB");

    let allowed = executor
        .execute_select("SELECT current_setting('allowed_paths') AS paths", &params)
        .unwrap();
    let allowed_text = format!("{:?}", allowed.rows[0][0]);
    assert!(
        allowed_text.contains(
            Path::new(&fixture.base)
                .join("data/imu.csv")
                .to_str()
                .unwrap()
        ),
        "declared source missing from allowlist: {allowed_text}"
    );
    assert!(
        !allowed_text.contains("secret.csv"),
        "undeclared secret unexpectedly allowlisted: {allowed_text}"
    );
}

#[test]
fn source_views_can_use_globs_declared_in_sources_sql() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("decided-db-glob-{}-{}", std::process::id(), id));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("data")).unwrap();
    fs::write(base.join("data/a.csv"), "x\n1\n").unwrap();
    fs::write(base.join("data/b.csv"), "x\n2\n").unwrap();
    let sources = base.join("sources.sql");
    fs::write(
        &sources,
        "CREATE VIEW all_data AS SELECT * FROM read_csv_auto('data/*.csv');\n",
    )
    .unwrap();

    let executor = DuckDbExecutor::open(SandboxConfig::new().with_sources(&sources)).unwrap();
    assert_eq!(
        executor.run_check("SELECT * FROM all_data", &QueryParams::new()),
        CheckOutcome::Fail {
            failure: CheckFailure::ReturnedRows { row_count: 2 }
        }
    );

    let _ = base;
    let _ = fs::remove_dir_all(&base);
}
