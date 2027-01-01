//! End-to-end integration tests for artifact provenance recording and
//! freshness reporting in `wiki check`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided::artifact::{ArtifactLockFile, ArtifactResult, ARTIFACT_LOCK_SCHEMA};
use decided::ledger::Ledger;
use decided::status::Status;
use decided_cli::{
    execute_artifact_record, ArtifactRecordOptions, ArtifactRecordReport, CheckReport,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    wiki: PathBuf,
    sources: PathBuf,
    ledger: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "decided-cli-artifact-record-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("wiki")).unwrap();
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src/data.txt"), "v1\n").unwrap();
        let sources = base.join("sources.sql");
        fs::write(&sources, "CREATE VIEW t AS SELECT 1 AS x;\n").unwrap();
        let wiki = base.join("wiki");
        let ledger = base.join("artifacts/ledger.duckdb");
        fs::create_dir_all(ledger.parent().unwrap()).unwrap();
        Self {
            base,
            wiki,
            sources,
            ledger,
        }
    }

    fn write_note(&self, id: &str, content: &str) {
        fs::write(self.wiki.join(format!("{id}.md")), content).unwrap();
    }

    fn check(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(["check", "--wiki-dir"])
            .arg(&self.wiki)
            .arg("--sources")
            .arg(&self.sources)
            .arg("--ledger")
            .arg(&self.ledger)
            .args(extra)
            .output()
            .expect("run wiki check")
    }

    fn record(&self, note_id: &str, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(["artifact", "record", note_id, "--wiki-dir"])
            .arg(&self.wiki)
            .arg("--ledger")
            .arg(&self.ledger)
            .args(extra)
            .output()
            .expect("run wiki artifact record")
    }

    fn artifact_lock_path(&self) -> PathBuf {
        self.ledger.parent().unwrap().join("artifact-locks.json")
    }

    fn acceptance_lock_path(&self) -> PathBuf {
        self.ledger.parent().unwrap().join("acceptance-locks.json")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn parse_json<T: for<'de> serde::Deserialize<'de>>(output: &Output) -> T {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn parse_check(output: &Output) -> CheckReport {
    parse_json(output)
}

fn parse_record(output: &Output) -> ArtifactRecordReport {
    parse_json(output)
}

fn note_artifact<'a>(
    report: &'a CheckReport,
    note_id: &str,
    name: &str,
) -> &'a decided_cli::ArtifactReport {
    let note = report
        .notes
        .iter()
        .find(|note| note.note_id == note_id)
        .unwrap_or_else(|| panic!("missing note report for {note_id}"));
    note.artifacts
        .iter()
        .find(|artifact| artifact.name == name)
        .unwrap_or_else(|| panic!("missing artifact `{name}` on {note_id}"))
}

const REPORT_NOTE: &str = "Evidence artifact.\n\n\
```artifact name=report\n\
command = python should-not-run.py -- command-ran.txt\n\
sources = src/data.txt\n\
```\n";

#[test]
fn artifact_record_writes_lock_and_ledger_without_executing_or_affecting_status() {
    let fixture = Fixture::new("record-check");
    fixture.write_note("evidence", REPORT_NOTE);
    fs::write(
        fixture.base.join("should-not-run.py"),
        "from pathlib import Path\nPath('command-ran.txt').write_text('ran')\n",
    )
    .unwrap();

    // Unrecorded artifacts never change decision status or exit code.
    let before = fixture.check(&["--json", "--draft"]);
    assert_eq!(
        before.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&before.stderr)
    );
    let before_report = parse_check(&before);
    assert_eq!(before_report.artifacts, 1);
    assert_eq!(before_report.artifacts_current, 0);
    assert_eq!(before_report.artifacts_stale, 0);
    assert_eq!(before_report.artifacts_unrecorded, 1);
    assert_eq!(before_report.statuses["evidence"], Status::Unaccepted);
    let unrecorded = note_artifact(&before_report, "evidence", "report");
    assert_eq!(unrecorded.result, ArtifactResult::Unrecorded);
    assert!(unrecorded.detail.is_none());

    let recorded = fixture.record("evidence", &["--recorded-by", "tester", "--json"]);
    assert_eq!(
        recorded.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&recorded.stderr)
    );
    let report = parse_record(&recorded);
    assert_eq!(report.note_id, "evidence");
    assert_eq!(report.recorded.len(), 1);
    let record = &report.recorded[0];
    assert_eq!(record.note_id, "evidence");
    assert_eq!(record.artifact_name, "report");
    assert_eq!(
        record.command,
        "python should-not-run.py -- command-ran.txt"
    );
    assert_eq!(record.sources, vec!["src/data.txt".to_string()]);
    assert!(record.note_hash.starts_with("sha256:"));
    assert_eq!(
        record.source_hashes.keys().cloned().collect::<Vec<_>>(),
        vec!["src/data.txt".to_string()]
    );
    assert!(record.input_hash.starts_with("sha256:"));
    assert_eq!(record.recorded_by, "tester");
    assert_eq!(record.recorded_at, report.recorded_at);
    assert!(!record.git_commit.is_empty());

    // The declared command must never run, and acceptance locks stay untouched.
    assert!(!fixture.base.join("command-ran.txt").exists());
    assert!(!fixture.acceptance_lock_path().exists());

    let lock_path = fixture.artifact_lock_path();
    assert!(lock_path.is_file());
    let lock = ArtifactLockFile::load(&lock_path).unwrap();
    assert_eq!(lock.schema, ARTIFACT_LOCK_SCHEMA);
    assert_eq!(lock.record("evidence", "report"), Some(record));

    let ledger = Ledger::new(&fixture.ledger);
    assert_eq!(ledger.row_count().unwrap(), 0);
    assert_eq!(ledger.artifact_row_count().unwrap(), 1);
    let rows = ledger.read_artifact_rows().unwrap();
    assert_eq!(rows[0].note_id, "evidence");
    assert_eq!(rows[0].artifact_name, "report");
    assert_eq!(
        rows[0].command,
        "python should-not-run.py -- command-ran.txt"
    );
    assert_eq!(rows[0].sources_json, "[\"src/data.txt\"]");
    assert_eq!(rows[0].note_hash, record.note_hash);
    let ledger_hashes: BTreeMap<String, String> =
        serde_json::from_str(&rows[0].source_hashes_json).unwrap();
    assert_eq!(ledger_hashes, record.source_hashes);
    assert_eq!(rows[0].input_hash, record.input_hash);
    assert_eq!(rows[0].recorded_by, "tester");
    assert_eq!(rows[0].git_commit, record.git_commit);

    // Current after recording; still no status or exit-code impact.
    let current = fixture.check(&["--json", "--draft"]);
    assert_eq!(
        current.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&current.stderr)
    );
    let current_report = parse_check(&current);
    assert_eq!(current_report.artifacts, 1);
    assert_eq!(current_report.artifacts_current, 1);
    assert_eq!(current_report.artifacts_stale, 0);
    assert_eq!(current_report.artifacts_unrecorded, 0);
    assert_eq!(current_report.statuses["evidence"], Status::Unaccepted);
    let current_artifact = note_artifact(&current_report, "evidence", "report");
    assert_eq!(current_artifact.result, ArtifactResult::Current);
    assert!(current_artifact.detail.is_none());

    // Editing a source makes the artifact stale without failing the check.
    fs::write(fixture.base.join("src/data.txt"), "v2\n").unwrap();
    let stale = fixture.check(&["--json", "--draft"]);
    assert_eq!(
        stale.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&stale.stderr)
    );
    let stale_report = parse_check(&stale);
    assert_eq!(stale_report.artifacts, 1);
    assert_eq!(stale_report.artifacts_current, 0);
    assert_eq!(stale_report.artifacts_stale, 1);
    assert_eq!(stale_report.artifacts_unrecorded, 0);
    assert_eq!(stale_report.statuses["evidence"], Status::Unaccepted);
    let stale_artifact = note_artifact(&stale_report, "evidence", "report");
    assert_eq!(stale_artifact.result, ArtifactResult::Stale);
    assert_eq!(
        stale_artifact.detail.as_deref(),
        Some("artifact inputs or note changed since recording")
    );

    // Re-record after the source edit, then edit note prose: note change is
    // also stale.
    let rerecord = fixture.record("evidence", &["--name", "report", "--json"]);
    assert_eq!(rerecord.status.code(), Some(0));
    let fresh = fixture.check(&["--json", "--draft"]);
    assert_eq!(fresh.status.code(), Some(0));
    assert_eq!(parse_check(&fresh).artifacts_current, 1);

    let original = fs::read_to_string(fixture.wiki.join("evidence.md")).unwrap();
    fixture.write_note("evidence", &format!("{original}Revised prose.\n"));
    let stale_note = fixture.check(&["--json", "--draft"]);
    assert_eq!(stale_note.status.code(), Some(0));
    let stale_note_report = parse_check(&stale_note);
    assert_eq!(stale_note_report.artifacts_stale, 1);
    assert_eq!(stale_note_report.statuses["evidence"], Status::Unaccepted);
    assert_eq!(
        note_artifact(&stale_note_report, "evidence", "report").result,
        ArtifactResult::Stale
    );

    assert_eq!(
        Ledger::new(&fixture.ledger).artifact_row_count().unwrap(),
        2
    );
    assert!(!fixture.base.join("command-ran.txt").exists());
    assert!(!fixture.acceptance_lock_path().exists());
}

const TWO_ARTIFACTS_NOTE: &str = "Two artifacts.\n\n\
```artifact name=alpha\n\
command = make alpha\n\
sources = src/data.txt\n\
```\n\n\
```artifact name=beta\n\
command = make beta\n\
```\n";

#[test]
fn artifact_record_selects_named_or_all_blocks_and_handles_errors_and_usage() {
    let fixture = Fixture::new("selection");
    fixture.write_note("evidence", TWO_ARTIFACTS_NOTE);
    fixture.write_note("plain", "No artifacts here.\n");

    // Record only one named artifact.
    let named = fixture.record("evidence", &["--name", "beta", "--json"]);
    assert_eq!(
        named.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&named.stderr)
    );
    let named_report = parse_record(&named);
    assert_eq!(named_report.recorded.len(), 1);
    assert_eq!(named_report.recorded[0].artifact_name, "beta");
    let default_lock = ArtifactLockFile::load(fixture.artifact_lock_path()).unwrap();
    assert!(default_lock.record("evidence", "beta").is_some());
    assert!(default_lock.record("evidence", "alpha").is_none());

    let partial = fixture.check(&["--json", "--draft"]);
    assert_eq!(partial.status.code(), Some(0));
    let partial_report = parse_check(&partial);
    assert_eq!(partial_report.artifacts, 2);
    assert_eq!(partial_report.artifacts_current, 1);
    assert_eq!(partial_report.artifacts_unrecorded, 1);
    assert_eq!(
        note_artifact(&partial_report, "evidence", "alpha").result,
        ArtifactResult::Unrecorded
    );
    assert_eq!(
        note_artifact(&partial_report, "evidence", "beta").result,
        ArtifactResult::Current
    );

    // Record all blocks into a custom artifact lock file.
    let custom_lock = fixture.base.join("custom/artifacts.json");
    let all = fixture.record(
        "evidence",
        &[
            "--artifact-lock-file",
            custom_lock.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(
        all.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&all.stderr)
    );
    let all_report = parse_record(&all);
    let names: Vec<&str> = all_report
        .recorded
        .iter()
        .map(|record| record.artifact_name.as_str())
        .collect();
    assert_eq!(names, vec!["alpha", "beta"]);
    let custom = ArtifactLockFile::load(&custom_lock).unwrap();
    assert!(custom.record("evidence", "alpha").is_some());
    assert!(custom.record("evidence", "beta").is_some());
    // The default lock was not touched by the custom-lock run.
    let default_after = ArtifactLockFile::load(fixture.artifact_lock_path()).unwrap();
    assert!(default_after.record("evidence", "alpha").is_none());
    assert!(default_after.record("evidence", "beta").is_some());

    assert_eq!(
        Ledger::new(&fixture.ledger).artifact_row_count().unwrap(),
        3
    );

    // Human-readable output.
    let human = fixture.record(
        "evidence",
        &["--artifact-lock-file", custom_lock.to_str().unwrap()],
    );
    assert_eq!(human.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("wiki artifact record evidence"), "{stdout}");
    assert!(stdout.contains("artifact alpha:"), "{stdout}");
    assert!(stdout.contains("artifact beta:"), "{stdout}");
    assert!(stdout.contains("summary: recorded=2"), "{stdout}");
    assert_eq!(
        Ledger::new(&fixture.ledger).artifact_row_count().unwrap(),
        5
    );

    // Runtime errors exit 1.
    let unknown_artifact = fixture.record("evidence", &["--name", "missing"]);
    assert_eq!(unknown_artifact.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown_artifact.stderr).contains("unknown artifact"));

    let no_artifacts = fixture.record("plain", &[]);
    assert_eq!(no_artifacts.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&no_artifacts.stderr).contains("has no artifact blocks"));

    let unknown_note = fixture.record("missing_note", &[]);
    assert_eq!(unknown_note.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown_note.stderr).contains("unknown wiki note"));

    // Usage errors exit 2; help exits 0.
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(args)
            .output()
            .expect("run wiki binary")
    };
    assert_eq!(run(&["artifact"]).status.code(), Some(2));
    assert_eq!(run(&["artifact", "nope"]).status.code(), Some(2));
    assert_eq!(run(&["artifact", "record"]).status.code(), Some(2));
    assert_eq!(
        run(&["artifact", "record", "evidence", "--bogus"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        run(&["artifact", "record", "--help"]).status.code(),
        Some(0)
    );
}

#[test]
fn execute_artifact_record_uses_options_timestamp_run_id_and_sorted_sources() {
    let fixture = Fixture::new("api");
    fixture.write_note(
        "evidence",
        "Artifact.\n\n```artifact name=alpha\ncommand = make alpha\nsources = src/data.txt, src/other.txt\n```\n",
    );
    fs::write(fixture.base.join("src/other.txt"), "other\n").unwrap();
    let custom_lock = fixture.base.join("locks/artifact-locks.json");
    let ledger_path = fixture.base.join("api/ledger.duckdb");
    let options = ArtifactRecordOptions {
        wiki_dir: fixture.wiki.clone(),
        artifact_lock_file: custom_lock.clone(),
        ledger: ledger_path.clone(),
        root: fixture.base.clone(),
        note_id: "evidence".to_string(),
        artifact_name: Some("alpha".to_string()),
        recorded_by: Some("tester".to_string()),
        json: false,
        git_commit: Some("abc123".to_string()),
        run_timestamp: Some("2026-12-28T00:00:00Z".to_string()),
        run_id: Some("run-1".to_string()),
    };
    let report = execute_artifact_record(&options).unwrap();
    assert_eq!(report.recorded_at, "2026-12-28T00:00:00Z");
    assert_eq!(report.recorded_by, "tester");
    assert_eq!(report.recorded.len(), 1);
    let record = &report.recorded[0];
    assert_eq!(record.git_commit, "abc123");
    assert_eq!(record.recorded_at, "2026-12-28T00:00:00Z");
    assert_eq!(
        record.source_hashes.keys().cloned().collect::<Vec<_>>(),
        vec!["src/data.txt".to_string(), "src/other.txt".to_string()]
    );
    let lock = ArtifactLockFile::load(&custom_lock).unwrap();
    assert_eq!(lock.record("evidence", "alpha"), Some(record));

    let ledger = Ledger::new(&ledger_path);
    let rows = ledger.read_artifact_rows().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].run_id, "run-1");
    assert_eq!(rows[0].run_timestamp, "2026-12-28T00:00:00Z");
    assert_eq!(rows[0].sources_json, "[\"src/data.txt\",\"src/other.txt\"]");
    assert_eq!(rows[0].input_hash, record.input_hash);
}
