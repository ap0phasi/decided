//! End-to-end integration tests for proof freshness inside `wiki check`:
//! PASS/FAIL/STALE/MISSING reporting without command execution, proof failure
//! precedence over provisional inputs, draft/release exit codes, and dependent
//! SUSPECT propagation.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided::proof::ProofResult;
use decided::status::Status;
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
            "decided-cli-proof-check-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("wiki")).unwrap();
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src/lib.rs"), "pub fn checked() {}\n").unwrap();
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

    fn proof_note(&self, command: &str) -> String {
        format!(
            "Proof claim.\n\n```proof check=claim-holds\ncomponent = crate::checked\nharness = claim_holds\nsources = src/lib.rs\ncommand = {command}\n```\n"
        )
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

    fn prove(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(["prove", "--wiki-dir"])
            .arg(&self.wiki)
            .arg("--ledger")
            .arg(&self.ledger)
            .args(extra)
            .output()
            .expect("run wiki prove")
    }

    fn accept(&self, id: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(["accept", id, "--wiki-dir"])
            .arg(&self.wiki)
            .arg("--sources")
            .arg(&self.sources)
            .arg("--ledger")
            .arg(&self.ledger)
            .output()
            .expect("run wiki accept")
    }

    fn proof_lock_path(&self) -> PathBuf {
        self.ledger.parent().unwrap().join("proof-locks.json")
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

fn assert_proof_state(
    fixture: &Fixture,
    mode: &str,
    expected: ProofResult,
    expected_exit: i32,
    expected_status: Status,
) -> CheckReport {
    let output = fixture.check(&["--json", mode]);
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report = parse_report(&output);
    assert_eq!(report.notes.len(), 1);
    let note = &report.notes[0];
    assert_eq!(note.status, expected_status);
    assert_eq!(note.proofs.len(), 1);
    assert_eq!(note.proofs[0].name, "claim-holds");
    assert_eq!(note.proofs[0].result, expected);
    assert_eq!(report.statuses["verified_claim"], expected_status);
    match expected {
        ProofResult::Pass => {
            assert_eq!(report.proved, 1);
            assert_eq!(report.failed, 0);
            assert_eq!(report.stale, 0);
            assert_eq!(report.missing, 0);
        }
        ProofResult::Fail => {
            assert_eq!(report.proved, 0);
            assert_eq!(report.failed, 1);
            assert_eq!(report.stale, 0);
            assert_eq!(report.missing, 0);
        }
        ProofResult::Stale => {
            assert_eq!(report.proved, 0);
            assert_eq!(report.failed, 0);
            assert_eq!(report.stale, 1);
            assert_eq!(report.missing, 0);
        }
        ProofResult::Missing => {
            assert_eq!(report.proved, 0);
            assert_eq!(report.failed, 0);
            assert_eq!(report.stale, 0);
            assert_eq!(report.missing, 1);
        }
    }
    report
}

#[test]
fn check_reports_pass_fail_stale_missing_without_executing_proof_commands() {
    let fixture = Fixture::new("freshness");
    fixture.write_note(
        "verified_claim",
        &fixture.proof_note("touch command-ran.txt && echo proof-ok"),
    );
    let marker = fixture.base.join("command-ran.txt");

    // Never run: MISSING in both draft and release, command not executed.
    let missing = assert_proof_state(&fixture, "--draft", ProofResult::Missing, 1, Status::Fail);
    assert!(missing.notes[0].proofs[0].detail.is_none());
    assert_proof_state(&fixture, "--release", ProofResult::Missing, 1, Status::Fail);
    assert!(
        !marker.exists(),
        "wiki check must not execute proof commands"
    );

    // Run wiki prove once to record a passing input hash, then remove the
    // marker before checking freshness.
    let proved = fixture.prove(&["--json"]);
    assert_eq!(
        proved.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&proved.stderr)
    );
    assert!(marker.exists());
    fs::remove_file(&marker).unwrap();

    // Matching stored pass: PASS and exit 0 in both modes; command still not
    // executed by check.
    assert_proof_state(
        &fixture,
        "--draft",
        ProofResult::Pass,
        0,
        Status::Unaccepted,
    );
    assert_proof_state(
        &fixture,
        "--release",
        ProofResult::Pass,
        0,
        Status::Unaccepted,
    );
    assert!(
        !marker.exists(),
        "wiki check must not execute proof commands for fresh PASS"
    );

    // Missing source after a stored pass reports STALE and details the input
    // error, still without executing the command.
    fs::remove_file(fixture.base.join("src/lib.rs")).unwrap();
    let missing_source =
        assert_proof_state(&fixture, "--draft", ProofResult::Stale, 1, Status::Fail);
    let detail = missing_source.notes[0].proofs[0]
        .detail
        .as_deref()
        .unwrap_or("");
    assert!(detail.contains("src/lib.rs"), "{detail}");
    assert!(detail.contains("missing"), "{detail}");
    assert!(!marker.exists());

    // Changed source after a stored pass reports STALE.
    fs::write(fixture.base.join("src/lib.rs"), "pub fn changed() {}\n").unwrap();
    assert_proof_state(&fixture, "--draft", ProofResult::Stale, 1, Status::Fail);
    assert_proof_state(&fixture, "--release", ProofResult::Stale, 1, Status::Fail);
    assert!(!marker.exists());

    // Stored command failure reports FAIL and exits 1.
    fixture.write_note("verified_claim", &fixture.proof_note("exit 9"));
    let failed = fixture.prove(&["--json"]);
    assert_eq!(failed.status.code(), Some(1));
    let failed_report = assert_proof_state(&fixture, "--draft", ProofResult::Fail, 1, Status::Fail);
    let detail = failed_report.notes[0].proofs[0]
        .detail
        .as_deref()
        .unwrap_or("");
    assert!(detail.contains("9"), "{detail}");
    assert_proof_state(&fixture, "--release", ProofResult::Fail, 1, Status::Fail);

    // Missing sources never override a stored failure.
    fs::remove_file(fixture.base.join("src/lib.rs")).unwrap();
    assert_proof_state(&fixture, "--draft", ProofResult::Fail, 1, Status::Fail);

    // Removed lock file with missing inputs still reports MISSING (never run)
    // and exits 1.
    fs::remove_file(fixture.proof_lock_path()).unwrap();
    assert_proof_state(&fixture, "--draft", ProofResult::Missing, 1, Status::Fail);

    // Human output includes per-note proof state and summary counts.
    let human = fixture.check(&["--draft"]);
    assert_eq!(human.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("note verified_claim FAIL"), "{stdout}");
    assert!(stdout.contains("proof claim-holds: MISSING"), "{stdout}");
    assert!(
        stdout.contains("proved=0 failed=0 stale=0 missing=1"),
        "{stdout}"
    );
    assert!(
        !marker.exists(),
        "wiki check must never execute proof commands"
    );
}

#[test]
fn proof_failure_overrides_provisional_and_marks_dependents_suspect_in_both_modes() {
    let fixture = Fixture::new("precedence");
    fmt_note(&fixture);
    fs::write(
        fixture.base.join("src/main.rs"),
        "fn main() { let _ = open!(\"verified_claim\", assume: 1.0); }\n",
    )
    .unwrap();
    fixture.write_note("dependent", "Rests on ![[verified_claim]].\n");

    // Record a failing proof lock.
    let proved = fixture.prove(&["--json"]);
    assert_eq!(proved.status.code(), Some(1));

    // Accept the dependent so its only reason for non-OK is the failed proof
    // dependency propagating as SUSPECT.
    let accepted = fixture.accept("dependent");
    assert_eq!(
        accepted.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );

    for mode in ["--draft", "--release"] {
        let output = fixture.check(&["--json", mode]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "mode {mode} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report = parse_report(&output);
        // The note has both an open! scan site and a sql ready block, but the
        // proof failure is evaluated before provisional propagation.
        assert_eq!(report.open_decisions, vec!["verified_claim"]);
        assert_eq!(report.statuses["verified_claim"], Status::Fail);
        assert_eq!(report.statuses["dependent"], Status::Suspect);
        assert!(report.release_rejected.is_empty());
        assert_eq!(report.failed, 1);
        let proof_note = report
            .notes
            .iter()
            .find(|note| note.note_id == "verified_claim")
            .unwrap();
        assert_eq!(proof_note.status, Status::Fail);
        assert_eq!(proof_note.proofs[0].result, ProofResult::Fail);
    }
}

#[test]
fn editing_proof_block_declaration_reports_stale_without_executing_command() {
    let fixture = Fixture::new("declaration-stale");
    fixture.write_note(
        "verified_claim",
        &fixture.proof_note("touch command-ran.txt && echo proof-ok"),
    );
    let marker = fixture.base.join("command-ran.txt");

    let proved = fixture.prove(&["--json"]);
    assert_eq!(
        proved.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&proved.stderr)
    );
    assert!(marker.exists());
    fs::remove_file(&marker).unwrap();

    // Edit a declaration field other than `sources` (keep command identical).
    let original = fs::read_to_string(fixture.wiki.join("verified_claim.md")).unwrap();
    let edited = original.replace("component = crate::checked", "component = crate::changed");
    assert_ne!(edited, original);
    fixture.write_note("verified_claim", &edited);

    let draft = assert_proof_state(&fixture, "--draft", ProofResult::Stale, 1, Status::Fail);
    let detail = draft.notes[0].proofs[0].detail.as_deref().unwrap_or("");
    assert!(
        detail.to_lowercase().contains("changed") || detail.contains("input"),
        "{detail}"
    );
    assert_proof_state(&fixture, "--release", ProofResult::Stale, 1, Status::Fail);
    assert!(
        !marker.exists(),
        "wiki check must not execute proof commands for a stale declaration"
    );
}

fn fmt_note(fixture: &Fixture) {
    let content = fixture.proof_note("exit 3");
    let content = content.replace(
        "```\n",
        "```\n\n```sql ready=pilot-results\nSELECT * FROM t WHERE x < 0\n```\n",
    );
    fixture.write_note("verified_claim", &content);
}
