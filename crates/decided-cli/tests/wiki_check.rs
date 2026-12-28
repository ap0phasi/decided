//! End-to-end CLI and ledger integration tests for `wiki check` and
//! `wiki accept`.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided::ledger::Ledger;
use decided::status::{BuildMode, Status};
use decided_cli::CheckReport;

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
            "decided-cli-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("wiki")).unwrap();
        fs::create_dir_all(base.join("data")).unwrap();
        fs::write(base.join("data/imu.csv"), "dt_us,flag\n1000,0\n1005,0\n").unwrap();
        let sources = base.join("sources.sql");
        fs::write(
            &sources,
            "CREATE VIEW imu AS SELECT * FROM read_csv_auto('data/imu.csv');\n",
        )
        .unwrap();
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

    fn command(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(args)
            .arg("--wiki-dir")
            .arg(&self.wiki)
            .arg("--sources")
            .arg(&self.sources)
            .arg("--ledger")
            .arg(&self.ledger)
            .output()
            .expect("run wiki binary")
    }

    fn check(&self, extra: &[&str]) -> Output {
        let mut args = vec!["check"];
        args.extend_from_slice(extra);
        self.command(&args)
    }

    fn accept(&self, id: &str) -> Output {
        self.command(&["accept", id])
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn parse_report(output: &Output) -> CheckReport {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON report: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn check_json_draft_passes_and_appends_ledger_rows_across_reruns() {
    let fixture = Fixture::new("pass");
    fixture.write_note(
        "imu_rate",
        "Samples at 1 kHz.\n\n\
         ```sql check=rate-holds\n\
         SELECT * FROM imu WHERE dt_us > 2000\n\
         ```\n\n\
         ```sql check=flag-clear\n\
         SELECT * FROM imu WHERE flag <> 0\n\
         ```\n",
    );

    let first = fixture.check(&["--json", "--draft"]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let report = parse_report(&first);
    assert_eq!(report.command, "check");
    assert_eq!(report.mode, BuildMode::Draft);
    assert_eq!(report.check_failures, 0);
    assert!(report.release_rejected.is_empty());
    assert_eq!(report.notes.len(), 1);
    assert_eq!(report.notes[0].note_id, "imu_rate");
    assert_eq!(report.notes[0].status, Status::Unaccepted);
    assert_eq!(report.notes[0].queries.len(), 2);
    assert_eq!(report.notes[0].queries[0].status, "PASS");
    assert_eq!(report.notes[0].queries[1].status, "PASS");
    assert!(report.data_snapshot.starts_with("sha256:"));
    assert!(!report.git_commit.is_empty());

    let ledger = Ledger::new(&fixture.ledger);
    let rows = ledger.read_all().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.note_id == "imu_rate"));
    assert!(rows.iter().all(|row| row.result_status == "PASS"));
    assert!(rows.iter().all(|row| row.git_commit == report.git_commit));
    assert!(rows
        .iter()
        .all(|row| row.data_snapshot == report.data_snapshot));
    assert!(rows
        .iter()
        .all(|row| row.decision_status.as_deref() == Some("UNACCEPTED")));
    let first_run_ids: Vec<String> = rows.iter().map(|row| row.run_id.clone()).collect();

    // Rerun: rows must append, never overwrite.
    let second = fixture.check(&["--json"]);
    assert_eq!(second.status.code(), Some(0));
    let second_report = parse_report(&second);
    assert_ne!(second_report.run_id, report.run_id);

    let rows = ledger.read_all().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().any(|row| row.run_id == report.run_id));
    assert!(rows.iter().any(|row| row.run_id == second_report.run_id));
    assert_eq!(
        rows.iter()
            .filter(|row| first_run_ids.contains(&row.run_id))
            .count(),
        2
    );
}

#[test]
fn check_failure_exits_nonzero_and_human_output_is_stable() {
    let fixture = Fixture::new("fail");
    fixture.write_note(
        "imu_rate",
        "Samples at 1 kHz.\n\n\
         ```sql check=rate-holds\n\
         SELECT * FROM imu WHERE dt_us > 500\n\
         ```\n",
    );

    let output = fixture.check(&["--draft"]);
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("wiki check (draft)"));
    assert!(stdout.contains("note imu_rate FAIL"));
    assert!(stdout.contains("check rate-holds: FAIL (returned 2 row(s))"));
    assert!(stdout.contains("summary: notes=1 queries=1 check_failures=1 release_rejected=0"));
    assert!(output.stderr.is_empty());

    let rows = Ledger::new(&fixture.ledger).read_all().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].result_status, "FAIL");
    assert_eq!(rows[0].decision_status.as_deref(), Some("FAIL"));
    assert!(rows[0]
        .detail
        .as_deref()
        .unwrap_or_default()
        .contains("returned 2 row(s)"));

    let json = fixture.check(&["--json", "--draft"]);
    assert_eq!(json.status.code(), Some(1));
    let report = parse_report(&json);
    assert_eq!(report.check_failures, 1);
    assert_eq!(report.statuses["imu_rate"], Status::Fail);
    assert_eq!(report.notes[0].queries[0].status, "FAIL");
    assert_eq!(Ledger::new(&fixture.ledger).row_count().unwrap(), 2);
}

#[test]
fn draft_allows_provisional_and_release_rejects_it() {
    let fixture = Fixture::new("provisional");
    fixture.write_note(
        "contact_time",
        "Not decided yet.\n\n\
         ```sql check=cutoff-ok\n\
         SELECT * FROM imu WHERE dt_us < 0\n\
         ```\n\n\
         ```sql ready=pilot-results\n\
         SELECT * FROM imu WHERE dt_us > 9999\n\
         ```\n",
    );

    let draft = fixture.check(&["--json", "--draft"]);
    assert_eq!(
        draft.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&draft.stderr)
    );
    let draft_report = parse_report(&draft);
    assert_eq!(draft_report.mode, BuildMode::Draft);
    assert!(draft_report.release_rejected.is_empty());
    assert_eq!(draft_report.statuses["contact_time"], Status::Provisional);
    assert_eq!(draft_report.notes[0].queries[0].status, "PASS");
    assert_eq!(draft_report.notes[0].queries[1].status, "WAITING");

    let rows = Ledger::new(&fixture.ledger).read_all().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row.query_kind == "check"
        && row.check_id == "cutoff-ok"
        && row.result_status == "PASS"));
    assert!(rows.iter().any(|row| row.query_kind == "ready"
        && row.check_id == "pilot-results"
        && row.result_status == "WAITING"));
    assert!(rows
        .iter()
        .all(|row| row.decision_status.as_deref() == Some("PROVISIONAL")));

    let release = fixture.check(&["--json", "--release"]);
    assert_eq!(release.status.code(), Some(1));
    let release_report = parse_report(&release);
    assert_eq!(release_report.mode, BuildMode::Release);
    assert_eq!(release_report.release_rejected, vec!["contact_time"]);
    assert_eq!(release_report.statuses["contact_time"], Status::Provisional);
    assert_eq!(release_report.check_failures, 0);
    assert_eq!(Ledger::new(&fixture.ledger).row_count().unwrap(), 4);
}

#[test]
fn accept_locks_statuses_then_detects_changes_and_suspect_propagation() {
    let fixture = Fixture::new("accept");
    fixture.write_note(
        "base_fact",
        "Believed about data.\n\n\
         ```sql check=flag-clear\n\
         SELECT * FROM imu WHERE flag <> 0\n\
         ```\n",
    );
    fixture.write_note(
        "derived_value",
        "Rests on ![[base_fact]].\n\n\
         ```sql check=always-ok\n\
         SELECT * FROM imu WHERE dt_us < 0\n\
         ```\n",
    );
    fixture.write_note("plain_fact", "A plain note with no queries.\n");

    assert_eq!(fixture.accept("base_fact").status.code(), Some(0));
    assert_eq!(fixture.accept("derived_value").status.code(), Some(0));
    assert_eq!(fixture.accept("plain_fact").status.code(), Some(0));
    let lock_file = fixture
        .ledger
        .parent()
        .unwrap()
        .join("acceptance-locks.json");
    assert!(lock_file.is_file());

    let ok = fixture.check(&["--json"]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let ok_report = parse_report(&ok);
    assert_eq!(ok_report.statuses["base_fact"], Status::Ok);
    assert_eq!(ok_report.statuses["derived_value"], Status::Ok);
    assert_eq!(ok_report.statuses["plain_fact"], Status::Ok);

    // Change only the data behind a check. The note locks still match, so the
    // dependency failure propagates as SUSPECT.
    fs::write(
        fixture.base.join("data/imu.csv"),
        "dt_us,flag\n1000,1\n1005,0\n",
    )
    .unwrap();
    let suspect = fixture.check(&["--json"]);
    assert_eq!(suspect.status.code(), Some(1));
    let suspect_report = parse_report(&suspect);
    assert_eq!(suspect_report.statuses["base_fact"], Status::Fail);
    assert_eq!(suspect_report.statuses["derived_value"], Status::Suspect);
    assert_eq!(suspect_report.statuses["plain_fact"], Status::Ok);

    // Revise a note after acceptance: its status becomes UNACCEPTED.
    let revised = format!(
        "{}Revised prose.\n",
        fs::read_to_string(fixture.wiki.join("plain_fact.md")).unwrap()
    );
    fs::write(fixture.wiki.join("plain_fact.md"), revised).unwrap();
    let changed = fixture.check(&["--json"]);
    let changed_report = parse_report(&changed);
    assert_eq!(changed_report.statuses["plain_fact"], Status::Unaccepted);
}

#[test]
fn check_validates_graph_and_accept_rejects_unknown_note() {
    let fixture = Fixture::new("invalid");
    fixture.write_note("broken", "See [[missing_note]].\n");

    let output = fixture.check(&["--draft"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown ID `missing_note`"));

    let accepted = fixture.accept("missing_note");
    assert_eq!(accepted.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&accepted.stderr).contains("unknown wiki note `missing_note`"));

    // Invalid options are usage errors.
    let bad_flag = fixture.check(&["--bogus"]);
    assert_eq!(bad_flag.status.code(), Some(2));
    let conflicting = fixture.check(&["--draft", "--release"]);
    assert_eq!(conflicting.status.code(), Some(2));
}

#[test]
fn check_validates_admissible_ranges_and_open_assumptions() {
    let fixture = Fixture::new("admissible");
    fixture.write_note("setpoint", "Setpoint decision.\n");
    fixture.write_note("assumption", "Assumed duty.\n");
    fs::create_dir_all(fixture.base.join("src")).unwrap();

    let write_units = |setpoint: &str, assumption: &str| {
        let source = format!(
            r#"pub trait Admissible {{
    const MIN: f64;
    const MAX: f64;
}}
pub struct Percent(pub f64);
impl Admissible for Percent {{
    const MIN: f64 = 0.0;
    const MAX: f64 = 100.0;
}}
fn check_values() {{
    let _setpoint = decided!("setpoint", {setpoint});
    let _assumption = open!("assumption", assume: {assumption});
}}
"#
        );
        fs::write(fixture.base.join("src/units.rs"), source).unwrap();
    };

    write_units("Percent(75.0)", "Percent(90.0)");
    let ok = fixture.check(&["--json"]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );

    // Inclusive bounds are admissible.
    write_units("Percent(0.0)", "Percent(100.0)");
    let bounds = fixture.check(&["--json"]);
    assert_eq!(
        bounds.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&bounds.stderr)
    );

    write_units("Percent(150.0)", "Percent(90.0)");
    let decided_out = fixture.check(&["--json"]);
    assert_eq!(decided_out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&decided_out.stderr);
    assert!(stderr.contains("setpoint"), "{stderr}");
    assert!(stderr.contains("Percent"), "{stderr}");
    assert!(stderr.contains("150"), "{stderr}");
    assert!(stderr.contains("[0, 100]"), "{stderr}");

    write_units("Percent(75.0)", "Percent(120.0)");
    let open_out = fixture.check(&["--json"]);
    assert_eq!(open_out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&open_out.stderr);
    assert!(stderr.contains("assumption"), "{stderr}");
    assert!(stderr.contains("Percent"), "{stderr}");
    assert!(stderr.contains("120"), "{stderr}");
    assert!(stderr.contains("[0, 100]"), "{stderr}");
}
