//! Committed end-to-end evidence for REQ-011 missing/empty microgrid CSVs.
//!
//! Runs the real `wiki check --json --draft` CLI on temporary copies of the
//! crafted `examples/microgrid` tree so the checked-in evidence is untouched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided_cli::CheckReport;

static NEXT: AtomicU64 = AtomicU64::new(0);

const SQL_CHECKS: [(&str, &str); 5] = [
    ("site_load_profile", "peak-demand-within-decision"),
    ("site_load_profile", "nightly-energy-within-decision"),
    ("outage_profile", "outage-within-decision"),
    ("winter_solar_yield", "winter-yield-above-floor"),
    (
        "battery_temperature_profile",
        "charging-temperature-within-range",
    ),
];

const EVIDENCE_CSVS: [&str; 4] = [
    "load.csv",
    "solar.csv",
    "outage.csv",
    "battery_temperature.csv",
];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("decided-cli lives under <workspace>/crates")
        .to_path_buf()
}

fn copy_example_sources(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create copy destination");
    for entry in fs::read_dir(from).expect("read example directory") {
        let entry = entry.expect("read example entry");
        let source = entry.path();
        let name = entry.file_name();
        if source.is_dir() {
            if name == "target" {
                continue;
            }
            copy_example_sources(&source, &to.join(&name));
            continue;
        }
        let file_name = name.to_string_lossy();
        if file_name.ends_with(".duckdb") || file_name.ends_with(".duckdb.wal") {
            continue;
        }
        fs::copy(&source, to.join(&name)).expect("copy example file");
    }
}

struct ExampleCopy {
    path: PathBuf,
}

impl ExampleCopy {
    fn new(label: &str) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "decided-microgrid-evidence-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        copy_example_sources(&workspace_root().join("examples/microgrid"), &path);
        Self { path }
    }

    fn check_draft(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .current_dir(&self.path)
            .args(["check", "--json", "--draft"])
            .output()
            .expect("run wiki check")
    }
}

impl Drop for ExampleCopy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn parse_report(output: &Output) -> CheckReport {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid CheckReport JSON: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn query<'a>(report: &'a CheckReport, note_id: &str, name: &str) -> &'a decided_cli::QueryReport {
    let note = report
        .notes
        .iter()
        .find(|note| note.note_id == note_id)
        .unwrap_or_else(|| panic!("missing note report for {note_id}"));
    note.queries
        .iter()
        .find(|query| query.name == name)
        .unwrap_or_else(|| panic!("missing query {name} on {note_id}"))
}

#[test]
fn header_only_evidence_fails_all_five_sql_checks() {
    let copy = ExampleCopy::new("header-only");
    for file in EVIDENCE_CSVS {
        let path = copy.path.join("evidence").join(file);
        let content = fs::read_to_string(&path).expect("read evidence CSV");
        let header = content.lines().next().expect("CSV header line");
        fs::write(&path, format!("{header}\n")).expect("write header-only CSV");
    }

    let output = copy.check_draft();
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = parse_report(&output);
    assert_eq!(report.check_failures, 5);
    for (note_id, query_name) in SQL_CHECKS {
        let row = query(&report, note_id, query_name);
        assert_eq!(row.status, "FAIL", "{note_id}/{query_name}: {row:?}");
        assert_eq!(
            row.detail.as_deref(),
            Some("returned 1 row(s)"),
            "header-only evidence must trigger synthetic missing-data violation for {note_id}/{query_name}"
        );
    }
}

#[test]
fn missing_evidence_csv_fails_its_sql_checks_closed() {
    let copy = ExampleCopy::new("missing-load");
    fs::remove_file(copy.path.join("evidence/load.csv")).expect("remove load.csv");

    let output = copy.check_draft();
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "missing evidence must fail before rendering a check report"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DuckDB error"), "{stderr}");
    assert!(stderr.contains("No files found"), "{stderr}");
    assert!(stderr.contains("load.csv"), "{stderr}");
}
