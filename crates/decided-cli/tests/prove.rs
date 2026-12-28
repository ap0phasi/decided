//! End-to-end CLI and persistence tests for `wiki prove`.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided::ledger::Ledger;
use decided::proof::{ProofLockFile, ProofResult, PROOF_LOCK_SCHEMA};
use decided_cli::ProveReport;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    wiki: PathBuf,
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
            "decided-cli-prove-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("wiki")).unwrap();
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src/lib.rs"), "pub fn checked() {}\n").unwrap();
        let wiki = base.join("wiki");
        let ledger = base.join("artifacts/ledger.duckdb");
        fs::create_dir_all(ledger.parent().unwrap()).unwrap();
        Self { base, wiki, ledger }
    }

    fn write_note(&self, id: &str, content: &str) {
        fs::write(self.wiki.join(format!("{id}.md")), content).unwrap();
    }

    fn proof_note(&self, check: &str, command: &str) -> String {
        format!(
            "Proof claim.\n\n```proof check={check}\ncomponent = crate::checked\nharness = {check}_harness\nsources = src/lib.rs\ncommand = {command}\n```\n"
        )
    }

    fn prove(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .arg("prove")
            .arg("--wiki-dir")
            .arg(&self.wiki)
            .arg("--ledger")
            .arg(&self.ledger)
            .args(extra)
            .output()
            .expect("run wiki prove")
    }

    fn lock_path(&self) -> PathBuf {
        self.ledger.parent().unwrap().join("proof-locks.json")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn parse_report(output: &Output) -> ProveReport {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON report: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn prove_success_runs_from_wiki_root_and_writes_report_locks_and_ledger() {
    let fixture = Fixture::new("success");
    let canonical_base = fs::canonicalize(&fixture.base).unwrap();
    fixture.write_note(
        "verified_claim",
        &fixture.proof_note(
            "claim-holds",
            "pwd > ran_from.txt && test -f src/lib.rs && echo proof-ok",
        ),
    );

    let output = fixture.prove(&["--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = parse_report(&output);
    assert_eq!(report.command, "prove");
    assert_eq!(report.wiki_dir, fixture.wiki.display().to_string());
    assert_eq!(report.root, fixture.base.display().to_string());
    assert_eq!(report.lock_file, fixture.lock_path().display().to_string());
    assert_eq!(report.ledger, fixture.ledger.display().to_string());
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.proofs.len(), 1);
    let proof = &report.proofs[0];
    assert_eq!(proof.note_id, "verified_claim");
    assert_eq!(proof.check_name, "claim-holds");
    assert_eq!(proof.component, "crate::checked");
    assert_eq!(proof.harness, "claim-holds_harness");
    assert!(proof.command.contains("pwd > ran_from.txt"));
    assert_eq!(proof.result, ProofResult::Pass);
    assert!(proof.input_hash.starts_with("sha256:"));
    assert_eq!(proof.input_hash.len(), "sha256:".len() + 64);
    assert!(proof.detail.as_deref().unwrap_or("").contains("proof-ok"));
    assert!(!report.git_commit.is_empty());

    let ran_from = fs::read_to_string(fixture.base.join("ran_from.txt")).unwrap();
    assert_eq!(ran_from.trim(), canonical_base.to_string_lossy());

    let lock_json = fs::read_to_string(fixture.lock_path()).unwrap();
    assert!(lock_json.ends_with('\n'));
    let lock = ProofLockFile::from_json(&lock_json).unwrap();
    assert_eq!(lock.schema, PROOF_LOCK_SCHEMA);
    let record = lock.record("verified_claim", "claim-holds").unwrap();
    assert_eq!(record.result, ProofResult::Pass);
    assert_eq!(record.input_hash, proof.input_hash);
    assert_eq!(record.run_id, report.run_id);
    assert_eq!(record.run_timestamp, report.run_timestamp);
    assert_eq!(record.git_commit, report.git_commit);

    let ledger = Ledger::new(&fixture.ledger);
    let rows = ledger.read_proof_rows().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].run_id, report.run_id);
    assert_eq!(rows[0].run_timestamp, report.run_timestamp);
    assert_eq!(rows[0].note_id, "verified_claim");
    assert_eq!(rows[0].check_name, "claim-holds");
    assert_eq!(rows[0].harness, "claim-holds_harness");
    assert_eq!(rows[0].component, "crate::checked");
    assert_eq!(rows[0].result, "PASS");
    assert_eq!(rows[0].input_hashes, proof.input_hash);
    assert_eq!(rows[0].git_commit, report.git_commit);
    assert_eq!(rows[0].duration_ms, proof.duration_ms);
}

#[test]
fn prove_failure_exits_one_and_records_fail_in_ledger_and_lock() {
    let fixture = Fixture::new("failure");
    fixture.write_note(
        "verified_claim",
        &fixture.proof_note("claim-holds", "echo proof-boom >&2; exit 7"),
    );

    let output = fixture.prove(&["--json"]);
    assert_eq!(output.status.code(), Some(1));
    let report = parse_report(&output);
    assert_eq!(report.passed, 0);
    assert_eq!(report.failed, 1);
    let proof = &report.proofs[0];
    assert_eq!(proof.result, ProofResult::Fail);
    let detail = proof.detail.as_deref().unwrap_or("");
    assert!(detail.contains("exit status: 7"), "{detail}");
    assert!(detail.contains("proof-boom"), "{detail}");

    let lock = ProofLockFile::load(fixture.lock_path()).unwrap();
    let record = lock.record("verified_claim", "claim-holds").unwrap();
    assert_eq!(record.result, ProofResult::Fail);
    let rows = Ledger::new(&fixture.ledger).read_proof_rows().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].result, "FAIL");
    assert!(rows[0]
        .detail
        .as_deref()
        .unwrap_or("")
        .contains("proof-boom"));
}

#[test]
fn prove_selection_deduplicates_names_and_reports_unknown_checks() {
    let fixture = Fixture::new("selection");
    fixture.write_note("first", &fixture.proof_note("check-a", "true"));
    fixture.write_note("second", &fixture.proof_note("check-b", "true"));

    let selected = fixture.prove(&["--json", "check-a", "check-a"]);
    assert_eq!(selected.status.code(), Some(0));
    let report = parse_report(&selected);
    assert_eq!(report.proofs.len(), 1);
    assert_eq!(report.proofs[0].check_name, "check-a");
    assert_eq!(report.passed, 1);
    assert_eq!(Ledger::new(&fixture.ledger).proof_row_count().unwrap(), 1);

    let unknown = fixture.prove(&["missing-check"]);
    assert_eq!(unknown.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(
        stderr.contains("unknown proof check `missing-check`"),
        "{stderr}"
    );
    assert_eq!(Ledger::new(&fixture.ledger).proof_row_count().unwrap(), 1);
}

#[test]
fn prove_runs_all_blocks_by_default_and_appends_across_reruns() {
    let fixture = Fixture::new("all");
    fixture.write_note("first", &fixture.proof_note("check-a", "true"));
    fixture.write_note("second", &fixture.proof_note("check-b", "true"));

    let first = fixture.prove(&["--json"]);
    assert_eq!(first.status.code(), Some(0));
    let first_report = parse_report(&first);
    assert_eq!(first_report.proofs.len(), 2);
    assert_eq!(first_report.passed, 2);
    let second = fixture.prove(&["--json"]);
    assert_eq!(second.status.code(), Some(0));
    let second_report = parse_report(&second);
    assert_ne!(first_report.run_id, second_report.run_id);

    let rows = Ledger::new(&fixture.ledger).read_proof_rows().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter()
            .filter(|row| row.run_id == first_report.run_id)
            .count(),
        2
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row.run_id == second_report.run_id)
            .count(),
        2
    );
}

#[test]
fn prove_refreshes_selected_locks_and_preserves_unselected_records() {
    let fixture = Fixture::new("refresh");
    fixture.write_note("first", &fixture.proof_note("check-a", "true"));
    fixture.write_note("second", &fixture.proof_note("check-b", "true"));

    assert_eq!(fixture.prove(&["check-a"]).status.code(), Some(0));
    let after_a = ProofLockFile::load(fixture.lock_path()).unwrap();
    assert_eq!(after_a.records.len(), 1);
    let first_hash = after_a
        .record("first", "check-a")
        .unwrap()
        .input_hash
        .clone();

    assert_eq!(fixture.prove(&["check-b"]).status.code(), Some(0));
    let after_b = ProofLockFile::load(fixture.lock_path()).unwrap();
    assert_eq!(after_b.records.len(), 2);
    assert!(after_b.record("first", "check-a").is_some());
    let preserved_b = after_b.record("second", "check-b").unwrap().clone();

    fs::write(
        fixture.base.join("src/lib.rs"),
        "pub fn checked() { /* changed */ }\n",
    )
    .unwrap();
    assert_eq!(fixture.prove(&["check-a"]).status.code(), Some(0));
    let refreshed = ProofLockFile::load(fixture.lock_path()).unwrap();
    let refreshed_a = refreshed.record("first", "check-a").unwrap();
    assert_ne!(refreshed_a.input_hash, first_hash);
    assert_eq!(refreshed.record("second", "check-b"), Some(&preserved_b));
    let leftovers: Vec<_> = fs::read_dir(fixture.lock_path().parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn prove_custom_lock_file_and_missing_sources_fail_deterministically() {
    let fixture = Fixture::new("missing-source");
    let custom_lock = fixture.base.join("custom/locks.json");
    fixture.write_note(
        "verified_claim",
        "Proof claim.\n\n```proof check=claim-holds\ncomponent = crate::checked\nharness = claim_holds\nsources = src/missing.rs\ncommand = touch should_not_run.txt\n```\n",
    );

    let first = fixture.prove(&["--json", "--lock-file", custom_lock.to_str().unwrap()]);
    assert_eq!(first.status.code(), Some(1));
    assert!(!fixture.lock_path().exists());
    assert!(!fixture.base.join("should_not_run.txt").exists());
    let report = parse_report(&first);
    assert_eq!(report.lock_file, custom_lock.display().to_string());
    assert_eq!(report.proofs[0].result, ProofResult::Fail);
    assert!(report.proofs[0]
        .detail
        .as_deref()
        .unwrap_or("")
        .contains("missing"));
    assert!(report.proofs[0]
        .detail
        .as_deref()
        .unwrap_or("")
        .contains("src/missing.rs"));

    let first_detail = report.proofs[0].detail.clone();
    let second = fixture.prove(&["--json", "--lock-file", custom_lock.to_str().unwrap()]);
    assert_eq!(second.status.code(), Some(1));
    let second_report = parse_report(&second);
    assert_eq!(second_report.proofs[0].result, ProofResult::Fail);
    assert_eq!(second_report.proofs[0].detail, first_detail);

    let lock = ProofLockFile::load(&custom_lock).unwrap();
    let record = lock.record("verified_claim", "claim-holds").unwrap();
    assert_eq!(record.result, ProofResult::Fail);
    let rows = Ledger::new(&fixture.ledger).read_proof_rows().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.result == "FAIL"));
}

#[test]
fn prove_usage_errors_use_exit_code_two() {
    let fixture = Fixture::new("usage");
    let output = fixture.prove(&["--bogus"]);
    assert_eq!(output.status.code(), Some(2));
    let output = fixture.prove(&["--lock-file"]);
    assert_eq!(output.status.code(), Some(2));
    let output = fixture.prove(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("wiki prove"));
}
