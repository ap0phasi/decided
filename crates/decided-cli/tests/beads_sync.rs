#![cfg(unix)]

//! Integration tests for the Beads synchronization runner and `wiki beads sync`.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided::beads::{
    sync_beads, BdAdapter, BeadAction, BeadIssue, BeadIssueKind, BeadKey, BeadSyncOptions,
    DependencyAction, FakeBdAdapter,
};
use decided::db::QueryParams;
use decided::status::BuildMode;
use decided_cli::beads::{execute_beads_sync, BeadsSyncOptions, BeadsSyncReport};
use decided_cli::{execute_accept, AcceptOptions, CheckOptions};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    wiki: PathBuf,
    sources: PathBuf,
    ledger: PathBuf,
    lock_file: PathBuf,
    bd: PathBuf,
    bd_log: PathBuf,
    bd_list: PathBuf,
    bd_counter: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "decided-beads-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("wiki")).unwrap();
        fs::create_dir_all(base.join("data")).unwrap();
        fs::create_dir_all(base.join("artifacts")).unwrap();
        fs::write(base.join("data/imu.csv"), "dt_us,flag\n1000,1\n1005,0\n").unwrap();
        let sources = base.join("sources.sql");
        fs::write(
            &sources,
            "CREATE VIEW imu AS SELECT * FROM read_csv_auto('data/imu.csv');\n",
        )
        .unwrap();
        let wiki = base.join("wiki");
        let ledger = base.join("artifacts/ledger.duckdb");
        let lock_file = base.join("artifacts/acceptance-locks.json");
        let bd = base.join("fake-bd");
        let bd_log = base.join("bd.log");
        let bd_list = base.join("bd-list.json");
        let bd_counter = base.join("bd-counter");
        fs::write(&bd_list, "[]").unwrap();
        fs::write(
            &bd,
            r#"#!/bin/sh
set -e
{
  for arg in "$@"; do
    printf '%s\t' "$arg"
  done
  printf '\n'
} >> "${FAKE_BD_LOG:?}"
if [ "$1" = "-C" ]; then
  shift 2
fi
cmd="$1"
shift
case "$cmd" in
  list)
    if [ -n "${FAKE_BD_LIST:-}" ] && [ -f "$FAKE_BD_LIST" ]; then
      cat "$FAKE_BD_LIST"
    else
      printf '[]'
    fi
    ;;
  create)
    n=1
    if [ -n "${FAKE_BD_COUNTER:-}" ] && [ -f "$FAKE_BD_COUNTER" ]; then
      n=$(( $(cat "$FAKE_BD_COUNTER") + 1 ))
    fi
    if [ -n "${FAKE_BD_COUNTER:-}" ]; then
      printf '%s' "$n" > "$FAKE_BD_COUNTER"
    fi
    printf '{"id":"bd-fake-%s"}' "$n"
    ;;
  *)
    printf '{}'
    ;;
esac
"#,
        )
        .unwrap();
        let mut permissions = fs::metadata(&bd).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&bd, permissions).unwrap();
        Self {
            base,
            wiki,
            sources,
            ledger,
            lock_file,
            bd,
            bd_log,
            bd_list,
            bd_counter,
        }
    }

    fn write_note(&self, id: &str, content: &str) {
        fs::write(self.wiki.join(format!("{id}.md")), content).unwrap();
    }

    fn sync(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(["beads", "sync", "--wiki-dir"])
            .arg(&self.wiki)
            .arg("--sources")
            .arg(&self.sources)
            .arg("--ledger")
            .arg(&self.ledger)
            .arg("--bd")
            .arg(&self.bd)
            .args(extra)
            .env("FAKE_BD_LOG", &self.bd_log)
            .env("FAKE_BD_LIST", &self.bd_list)
            .env("FAKE_BD_COUNTER", &self.bd_counter)
            .output()
            .expect("run wiki binary")
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.bd_log).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = fs::remove_file(&self.bd_log);
    }

    fn command_count(&self, needle: &str) -> usize {
        self.log()
            .lines()
            .filter(|line| line.split('\t').any(|arg| arg == needle))
            .count()
    }

    fn check_options(&self, mode: BuildMode) -> CheckOptions {
        CheckOptions {
            wiki_dir: self.wiki.clone(),
            sources: self.sources.clone(),
            ledger: self.ledger.clone(),
            lock_file: self.lock_file.clone(),
            root: self.base.clone(),
            mode,
            ..CheckOptions::default()
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn parse_report(output: &Output) -> BeadsSyncReport {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON report: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn note_metadata(note_id: &str, kind: BeadIssueKind) -> BTreeMap<String, String> {
    let key = BeadKey::new(note_id, kind);
    BTreeMap::from([
        ("decided.note_id".to_string(), note_id.to_string()),
        ("decided.issue_kind".to_string(), kind.as_str().to_string()),
        ("decided.dedup_key".to_string(), key.dedup_key()),
    ])
}

#[test]
fn beads_sync_creates_issues_for_open_failed_suspect_ready_and_updates_deduped() {
    let fixture = Fixture::new("create-dedup");
    fixture.write_note(
        "contact_time",
        "Open decision.\n\n\
         ```sql ready=pilot-results\n\
         SELECT * FROM imu WHERE dt_us > 0\n\
         ```\n",
    );
    fixture.write_note(
        "base_fact",
        "A fact with a failing check.\n\n\
         ```sql check=flag-clear\n\
         SELECT * FROM imu WHERE flag <> 0\n\
         ```\n",
    );
    fixture.write_note("derived_value", "Rests on ![[base_fact]].\n");
    let notes_before = fs::read_to_string(fixture.wiki.join("base_fact.md")).unwrap();
    let sources_before = fs::read_to_string(&fixture.sources).unwrap();
    for note_id in ["base_fact", "derived_value"] {
        execute_accept(&AcceptOptions {
            note_id: note_id.to_string(),
            wiki_dir: fixture.wiki.clone(),
            lock_file: fixture.lock_file.clone(),
            root: fixture.base.clone(),
            values: QueryParams::new(),
            source_roots: Vec::new(),
            scan_sources: true,
            json: false,
        })
        .unwrap();
    }
    let lock_before = fs::read(&fixture.lock_file).unwrap();

    let first = fixture.sync(&["--json"]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let report = parse_report(&first);
    assert_eq!(report.command, "beads sync");
    assert!(!report.dry_run);
    assert_eq!(report.created, 4);
    assert_eq!(report.updated, 0);
    assert_eq!(report.check_failures, 1);
    let keys: Vec<String> = report.issues.iter().map(|i| i.key.dedup_key()).collect();
    assert_eq!(
        keys,
        vec![
            "base_fact:failed-check",
            "contact_time:open-decision",
            "contact_time:ready-query",
            "derived_value:suspect-decision",
        ]
    );
    assert_eq!(fixture.command_count("create"), 4);
    assert_eq!(fixture.command_count("update"), 0);
    let log = fixture.log();
    assert!(log.contains("decided.dedup_key"));
    assert!(log.contains("contact_time:open-decision"));
    assert!(log.contains("contact_time:ready-query"));
    assert!(log.contains("base_fact:failed-check"));
    assert!(log.contains("derived_value:suspect-decision"));
    assert!(log.contains("decided.human_acceptance_gate"));
    assert!(log.contains("Do not rewrite or loosen SQL"));
    assert_eq!(fs::read(&fixture.lock_file).unwrap(), lock_before);
    assert_eq!(
        fs::read_to_string(fixture.wiki.join("base_fact.md")).unwrap(),
        notes_before
    );
    assert_eq!(
        fs::read_to_string(&fixture.sources).unwrap(),
        sources_before
    );

    // Rerun against existing Beads: every work item updates, none duplicate.
    let existing = serde_json::json!([
        {
            "id": "bd-existing-1",
            "status": "open",
            "title": "old",
            "description": "old",
            "issue_type": "task",
            "priority": 2,
            "metadata": note_metadata("base_fact", BeadIssueKind::FailedCheck)
        },
        {
            "id": "bd-existing-2",
            "status": "open",
            "title": "old",
            "description": "old",
            "issue_type": "task",
            "priority": 2,
            "metadata": note_metadata("contact_time", BeadIssueKind::OpenDecision)
        },
        {
            "id": "bd-existing-3",
            "status": "open",
            "title": "old",
            "description": "old",
            "issue_type": "task",
            "priority": 2,
            "metadata": note_metadata("contact_time", BeadIssueKind::ReadyQuery)
        },
        {
            "id": "bd-existing-4",
            "status": "open",
            "title": "old",
            "description": "old",
            "issue_type": "task",
            "priority": 2,
            "metadata": note_metadata("derived_value", BeadIssueKind::SuspectDecision)
        }
    ]);
    fs::write(
        &fixture.bd_list,
        serde_json::to_string_pretty(&existing).unwrap(),
    )
    .unwrap();
    fixture.clear_log();

    let second = fixture.sync(&["--json"]);
    assert_eq!(second.status.code(), Some(0));
    let second_report = parse_report(&second);
    assert_eq!(second_report.created, 0);
    assert_eq!(second_report.updated, 4);
    assert_eq!(fixture.command_count("create"), 0);
    assert_eq!(fixture.command_count("update"), 4);
    assert!(second_report
        .issues
        .iter()
        .all(|issue| issue.action == BeadAction::Updated));
}

#[test]
fn beads_sync_dry_run_plans_without_mutating_beads_or_acceptance() {
    let fixture = Fixture::new("dry-run");
    fixture.write_note(
        "contact_time",
        "Open decision.\n\n\
         ```sql ready=pilot-results\n\
         SELECT * FROM imu WHERE dt_us > 0\n\
         ```\n",
    );
    let note_before = fs::read_to_string(fixture.wiki.join("contact_time.md")).unwrap();
    let output = fixture.sync(&["--dry-run", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = parse_report(&output);
    assert!(report.dry_run);
    assert_eq!(report.created, 0);
    assert_eq!(report.would_create, 2);
    assert_eq!(report.issues.len(), 2);
    assert!(report
        .issues
        .iter()
        .all(|issue| issue.action == BeadAction::WouldCreate));
    assert_eq!(fixture.command_count("list"), 1);
    assert_eq!(fixture.command_count("create"), 0);
    assert_eq!(fixture.command_count("update"), 0);
    assert_eq!(fixture.command_count("dep"), 0);
    assert_eq!(fixture.command_count("reopen"), 0);
    assert_eq!(fixture.command_count("close"), 0);
    assert!(!fixture.lock_file.exists());
    assert_eq!(
        fs::read_to_string(fixture.wiki.join("contact_time.md")).unwrap(),
        note_before
    );
}

#[test]
fn provisional_work_stays_unblocked_and_only_explicit_dependencies_block() {
    let open_key = BeadKey::new("contact_time", BeadIssueKind::OpenDecision);
    let release_key = BeadKey::new("release", BeadIssueKind::ReadyQuery);
    let provisional = BeadIssue::new(open_key.clone(), "Open decision", "provisional work")
        .with_provisional(true)
        .with_blocked_by(release_key.clone());
    let release = BeadIssue::new(release_key.clone(), "Release", "release cannot start yet")
        .with_blocked_by(open_key.clone());
    let issues = vec![provisional.clone(), release.clone()];

    let mut dry_adapter = FakeBdAdapter::new();
    let dry_report =
        sync_beads(&mut dry_adapter, &issues, BeadSyncOptions { dry_run: true }).unwrap();
    assert_eq!(dry_report.would_create, 2);
    assert_eq!(dry_report.dependencies_would_add, 1);
    assert_eq!(dry_report.dependencies_skipped_provisional, 1);
    assert_eq!(dry_adapter.calls, vec!["list"]);
    assert!(dry_adapter.beads.is_empty());

    let mut adapter = FakeBdAdapter::new();
    let report = sync_beads(&mut adapter, &issues, BeadSyncOptions { dry_run: false }).unwrap();
    assert_eq!(report.created, 2);
    assert_eq!(report.dependencies_added, 1);
    assert_eq!(report.dependencies_skipped_provisional, 1);
    let open_bead = adapter.bead_for_key(&open_key).unwrap().id.clone();
    let release_bead = adapter.bead_for_key(&release_key).unwrap().id.clone();
    assert!(adapter.blockers_of(&open_bead).is_empty());
    assert_eq!(adapter.blockers_of(&release_bead), vec![open_bead.clone()]);

    let open_result = report
        .issues
        .iter()
        .find(|issue| issue.key == open_key)
        .unwrap();
    assert_eq!(
        open_result.dependencies[0].action,
        DependencyAction::SkippedProvisional
    );
    let release_result = report
        .issues
        .iter()
        .find(|issue| issue.key == release_key)
        .unwrap();
    assert_eq!(
        release_result.dependencies[0].action,
        DependencyAction::Added
    );
    assert_eq!(
        release_result.dependencies[0].blocker_bead_id.as_deref(),
        Some(open_bead.as_str())
    );
}

#[test]
fn closing_a_deduped_bead_never_writes_or_changes_acceptance() {
    let fixture = Fixture::new("no-accept-close");
    fixture.write_note(
        "contact_time",
        "Open decision.\n\n\
         ```sql ready=pilot-results\n\
         SELECT * FROM imu WHERE dt_us > 0\n\
         ```\n",
    );
    let accept_options = AcceptOptions {
        note_id: "contact_time".to_string(),
        wiki_dir: fixture.wiki.clone(),
        lock_file: fixture.lock_file.clone(),
        root: fixture.base.clone(),
        values: QueryParams::new(),
        source_roots: Vec::new(),
        scan_sources: true,
        json: false,
    };
    execute_accept(&accept_options).unwrap();
    let lock_before = fs::read(&fixture.lock_file).unwrap();

    let options = BeadsSyncOptions {
        check: fixture.check_options(BuildMode::Draft),
        bd_binary: PathBuf::from("unused-fake-bd"),
        root: Some(fixture.base.clone()),
        dry_run: false,
    };
    let mut adapter = FakeBdAdapter::new();
    let report = execute_beads_sync(&options, &mut adapter).unwrap();
    assert!(report.created >= 1);
    assert_eq!(fs::read(&fixture.lock_file).unwrap(), lock_before);

    let open_key = BeadKey::new("contact_time", BeadIssueKind::OpenDecision);
    let bead_id = adapter.bead_for_key(&open_key).unwrap().id.clone();
    adapter
        .close_bead(&bead_id, "closed by reviewer without acceptance")
        .unwrap();
    assert_eq!(
        adapter.beads.get(&bead_id).unwrap().status.as_str(),
        "closed"
    );
    assert_eq!(fs::read(&fixture.lock_file).unwrap(), lock_before);
}

#[test]
fn failed_check_work_is_reported_without_rewriting_notes_or_queries() {
    let fixture = Fixture::new("failed-query");
    let note = "Fact.\n\n\
                ```sql check=flag-clear\n\
                SELECT * FROM imu WHERE flag <> 0\n\
                ```\n";
    fixture.write_note("base_fact", note);
    let note_before = fs::read_to_string(fixture.wiki.join("base_fact.md")).unwrap();
    let sources_before = fs::read_to_string(&fixture.sources).unwrap();
    let output = fixture.sync(&[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fixture.command_count("create"), 1);
    assert!(fixture.log().contains("Do not rewrite or loosen SQL"));
    assert_eq!(
        fs::read_to_string(fixture.wiki.join("base_fact.md")).unwrap(),
        note_before
    );
    assert_eq!(
        fs::read_to_string(&fixture.sources).unwrap(),
        sources_before
    );
    assert!(!fixture.lock_file.exists());
}

#[test]
fn failed_proofs_map_dedup_reopen_update_and_never_auto_accept() {
    let fixture = Fixture::new("failed-proof");
    fs::create_dir_all(fixture.base.join("src")).unwrap();
    fs::write(fixture.base.join("src/lib.rs"), "pub fn checked() {}\n").unwrap();
    let note = "Proof claim.\n\n\
                ```proof check=claim-holds\n\
                component = crate::checked\n\
                harness = claim_holds\n\
                sources = src/lib.rs\n\
                command = true\n\
                ```\n";
    fixture.write_note("verified_claim", note);
    fixture.write_note("dependent", "Rests on ![[verified_claim]].\n");

    let accept_options = AcceptOptions {
        note_id: "dependent".to_string(),
        wiki_dir: fixture.wiki.clone(),
        lock_file: fixture.lock_file.clone(),
        root: fixture.base.clone(),
        values: QueryParams::new(),
        source_roots: Vec::new(),
        scan_sources: true,
        json: false,
    };
    execute_accept(&accept_options).unwrap();
    let acceptance_before = fs::read(&fixture.lock_file).unwrap();
    let note_before = fs::read_to_string(fixture.wiki.join("verified_claim.md")).unwrap();
    let sources_before = fs::read_to_string(&fixture.sources).unwrap();

    // No proof lock yet: MISSING maps to one failed-proof item without
    // touching acceptance locks, wiki notes, or SQL sources.
    let first = fixture.sync(&["--json"]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_report = parse_report(&first);
    let proof_key = BeadKey::for_failed_proof("verified_claim", "claim-holds");
    let proof_issue = first_report
        .issues
        .iter()
        .find(|issue| issue.key == proof_key)
        .expect("failed-proof issue");
    assert_eq!(proof_issue.action, BeadAction::Created);
    assert!(proof_issue.bead_id.is_some());
    assert_eq!(fixture.command_count("create"), 2);
    let log = fixture.log();
    assert!(
        log.contains("verified_claim:failed-proof:claim-holds"),
        "{log}"
    );
    assert!(log.contains("decided.check_name"), "{log}");
    assert!(log.contains("decided.proof_result"), "{log}");
    assert!(log.contains("MISSING"), "{log}");
    assert!(log.contains("claim-holds"), "{log}");
    assert!(log.contains("verified_claim"), "{log}");
    assert_eq!(fs::read(&fixture.lock_file).unwrap(), acceptance_before);
    assert_eq!(
        fs::read_to_string(fixture.wiki.join("verified_claim.md")).unwrap(),
        note_before
    );
    assert_eq!(
        fs::read_to_string(&fixture.sources).unwrap(),
        sources_before
    );

    // Rerun against a closed existing Bead with the same dedup key: reopen and
    // update the same Bead, never create a duplicate.
    let proof_metadata = BTreeMap::from([
        ("decided.note_id".to_string(), "verified_claim".to_string()),
        ("decided.issue_kind".to_string(), "failed-proof".to_string()),
        (
            "decided.dedup_key".to_string(),
            "verified_claim:failed-proof:claim-holds".to_string(),
        ),
        ("decided.check_name".to_string(), "claim-holds".to_string()),
        ("decided.proof_result".to_string(), "MISSING".to_string()),
    ]);
    let closed_existing = serde_json::json!([
        {
            "id": "bd-proof-existing",
            "status": "closed",
            "title": "old",
            "description": "old",
            "issue_type": "task",
            "priority": 2,
            "metadata": proof_metadata
        }
    ]);
    fs::write(
        &fixture.bd_list,
        serde_json::to_string_pretty(&closed_existing).unwrap(),
    )
    .unwrap();
    fixture.clear_log();
    let reopened = fixture.sync(&["--json"]);
    assert_eq!(reopened.status.code(), Some(0));
    let reopened_report = parse_report(&reopened);
    let reopened_issue = reopened_report
        .issues
        .iter()
        .find(|issue| issue.key == proof_key)
        .expect("failed-proof issue");
    assert_eq!(reopened_issue.action, BeadAction::Reopened);
    assert_eq!(reopened_issue.bead_id.as_deref(), Some("bd-proof-existing"));
    assert_eq!(fixture.command_count("reopen"), 1);
    assert_eq!(
        reopened_report
            .issues
            .iter()
            .filter(|issue| issue.key == proof_key)
            .count(),
        1
    );

    // Flip the proof lock to FAIL through `wiki prove`; rerun updates the same
    // open Bead with FAIL result and detail, still without duplicating or
    // accepting anything.
    let failing_note = note.replace("command = true", "command = exit 7");
    fixture.write_note("verified_claim", &failing_note);
    let prove = Command::new(env!("CARGO_BIN_EXE_wiki"))
        .args(["prove", "--wiki-dir"])
        .arg(&fixture.wiki)
        .arg("--ledger")
        .arg(&fixture.ledger)
        .output()
        .expect("run wiki prove");
    assert_eq!(prove.status.code(), Some(1));
    let proof_lock_path = fixture.ledger.parent().unwrap().join("proof-locks.json");
    let proof_lock_before = fs::read(&proof_lock_path).unwrap();
    let acceptance_after_prove = fs::read(&fixture.lock_file).unwrap();
    assert_eq!(acceptance_after_prove, acceptance_before);
    let note_fail_before = fs::read_to_string(fixture.wiki.join("verified_claim.md")).unwrap();

    let open_existing = serde_json::json!([
        {
            "id": "bd-proof-existing",
            "status": "open",
            "title": "old",
            "description": "old",
            "issue_type": "task",
            "priority": 2,
            "metadata": proof_metadata
        }
    ]);
    fs::write(
        &fixture.bd_list,
        serde_json::to_string_pretty(&open_existing).unwrap(),
    )
    .unwrap();
    fixture.clear_log();
    let updated = fixture.sync(&["--json"]);
    assert_eq!(updated.status.code(), Some(0));
    let updated_report = parse_report(&updated);
    let updated_issue = updated_report
        .issues
        .iter()
        .find(|issue| issue.key == proof_key)
        .expect("failed-proof issue");
    assert_eq!(updated_issue.action, BeadAction::Updated);
    assert_eq!(updated_issue.bead_id.as_deref(), Some("bd-proof-existing"));
    let update_log = fixture.log();
    assert!(update_log.contains("FAIL"), "{update_log}");
    assert!(update_log.contains("exit status: 7"), "{update_log}");
    assert!(
        update_log.contains("verified_claim:failed-proof:claim-holds"),
        "{update_log}"
    );
    assert_eq!(fs::read(&proof_lock_path).unwrap(), proof_lock_before);
    assert_eq!(fs::read(&fixture.lock_file).unwrap(), acceptance_before);
    assert_eq!(
        fs::read_to_string(fixture.wiki.join("verified_claim.md")).unwrap(),
        note_fail_before
    );
}

#[test]
fn stale_proof_maps_to_failed_proof_bead_and_never_auto_accepts() {
    let fixture = Fixture::new("stale-proof");
    fs::create_dir_all(fixture.base.join("src")).unwrap();
    fs::write(fixture.base.join("src/lib.rs"), "pub fn checked() {}\n").unwrap();
    let note = "Proof claim.\n\n\
                ```proof check=claim-holds\n\
                component = crate::checked\n\
                harness = claim_holds\n\
                sources = src/lib.rs\n\
                command = true\n\
                ```\n";
    fixture.write_note("verified_claim", note);
    fixture.write_note("dependent", "Rests on ![[verified_claim]].\n");

    let accept_options = AcceptOptions {
        note_id: "dependent".to_string(),
        wiki_dir: fixture.wiki.clone(),
        lock_file: fixture.lock_file.clone(),
        root: fixture.base.clone(),
        values: QueryParams::new(),
        source_roots: Vec::new(),
        scan_sources: true,
        json: false,
    };
    execute_accept(&accept_options).unwrap();
    let acceptance_before = fs::read(&fixture.lock_file).unwrap();
    let note_before = fs::read_to_string(fixture.wiki.join("verified_claim.md")).unwrap();
    let sources_before = fs::read_to_string(&fixture.sources).unwrap();

    let prove = Command::new(env!("CARGO_BIN_EXE_wiki"))
        .args(["prove", "--wiki-dir"])
        .arg(&fixture.wiki)
        .arg("--ledger")
        .arg(&fixture.ledger)
        .output()
        .expect("run wiki prove");
    assert_eq!(
        prove.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&prove.stderr)
    );

    // Edit a declared proof source after the recorded PASS so freshness is STALE.
    fs::write(
        fixture.base.join("src/lib.rs"),
        "pub fn checked() { let _ = 1; }\n",
    )
    .unwrap();
    let source_after = fs::read_to_string(fixture.base.join("src/lib.rs")).unwrap();

    let dry = fixture.sync(&["--dry-run", "--json"]);
    assert_eq!(
        dry.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_report = parse_report(&dry);
    let proof_key = BeadKey::for_failed_proof("verified_claim", "claim-holds");
    assert_eq!(
        proof_key.dedup_key(),
        "verified_claim:failed-proof:claim-holds"
    );
    let dry_issue = dry_report
        .issues
        .iter()
        .find(|issue| issue.key == proof_key)
        .expect("STALE proof must map to a failed-proof item");
    assert_eq!(dry_issue.action, BeadAction::WouldCreate);
    assert_eq!(fixture.command_count("create"), 0);
    assert_eq!(fixture.command_count("update"), 0);
    assert_eq!(fixture.command_count("reopen"), 0);
    assert_eq!(fixture.command_count("close"), 0);
    assert_eq!(fs::read(&fixture.lock_file).unwrap(), acceptance_before);
    assert_eq!(
        fs::read_to_string(fixture.wiki.join("verified_claim.md")).unwrap(),
        note_before
    );
    assert_eq!(
        fs::read_to_string(&fixture.sources).unwrap(),
        sources_before
    );
    assert_eq!(
        fs::read_to_string(fixture.base.join("src/lib.rs")).unwrap(),
        source_after
    );

    // Applying through the fake `bd` adapter records STALE proof metadata on
    // the failed-proof Bead without writing acceptance.
    fixture.clear_log();
    let apply = fixture.sync(&["--json"]);
    assert_eq!(
        apply.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&apply.stderr)
    );
    let apply_report = parse_report(&apply);
    let applied_issue = apply_report
        .issues
        .iter()
        .find(|issue| issue.key == proof_key)
        .expect("failed-proof issue");
    assert_eq!(applied_issue.action, BeadAction::Created);
    let log = fixture.log();
    assert!(
        log.contains("verified_claim:failed-proof:claim-holds"),
        "{log}"
    );
    assert!(log.contains("decided.proof_result"), "{log}");
    assert!(log.contains("STALE"), "{log}");
    assert!(log.contains("decided.check_name"), "{log}");
    assert_eq!(fs::read(&fixture.lock_file).unwrap(), acceptance_before);
    assert_eq!(
        fs::read_to_string(&fixture.sources).unwrap(),
        sources_before
    );
}
