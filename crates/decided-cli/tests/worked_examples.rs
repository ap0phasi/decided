//! End-to-end tests for the worked example notes, compiled call sites,
//! planning status fixtures, draft/release CLI smoke behavior, and README
//! scope documentation.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided::status::Status;
use decided::wiki::Wiki;
use decided_cli::CheckReport;
use serde_json::Value;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("decided-cli lives under <workspace>/crates")
        .to_path_buf()
}

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "decided-worked-{label}-{}-{nanos}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        Self {
            path: temp_dir(label),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn copy_dir_all(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create copy destination");
    for entry in fs::read_dir(from).expect("read source directory") {
        let entry = entry.expect("read source entry");
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if source.is_dir() {
            copy_dir_all(&source, &destination);
        } else {
            fs::copy(&source, &destination).expect("copy fixture file");
        }
    }
}

fn copy_fixture(name: &str) -> TempDir {
    let temp = TempDir::new(name);
    let source = workspace_root().join("tests").join("fixtures").join(name);
    copy_dir_all(&source, temp.path());
    temp
}

fn run_wiki(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wiki"))
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("run wiki binary")
}

fn parse_check(output: &Output) -> CheckReport {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid CheckReport JSON: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn status_report(report: &CheckReport, note_id: &str) -> Status {
    *report
        .statuses
        .get(note_id)
        .unwrap_or_else(|| panic!("missing status for {note_id}"))
}

fn query_status(report: &CheckReport, note_id: &str, query_name: &str) -> String {
    let note = report
        .notes
        .iter()
        .find(|note| note.note_id == note_id)
        .unwrap_or_else(|| panic!("missing note report for {note_id}"));
    note.queries
        .iter()
        .find(|query| query.name == query_name)
        .unwrap_or_else(|| panic!("missing query {query_name} on {note_id}"))
        .status
        .clone()
}

fn accept_notes(root: &Path, ledger: &Path, note_ids: &[&str]) {
    let wiki = root.join("wiki");
    let sources = root.join("sources.sql");
    for note_id in note_ids {
        let output = run_wiki(
            root,
            &[
                "accept",
                note_id,
                "--wiki-dir",
                wiki.to_str().unwrap(),
                "--sources",
                sources.to_str().unwrap(),
                "--ledger",
                ledger.to_str().unwrap(),
            ],
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "accept {note_id} failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn worked_example_notes_and_repo_cli_smoke_match_spec() {
    let root = workspace_root();
    let wiki_dir = root.join("examples/worked/wiki");

    // Directly pin the worked note syntax and SPEC check/links.
    let wiki = Wiki::load_dir(&wiki_dir).expect("load worked wiki notes");
    let sample_rate = wiki.get("imu_sample_rate").expect("sample rate note");
    assert!(sample_rate.check_block("rate-holds").is_some());
    let cutoff = wiki.get("imu_cutoff").expect("cutoff note");
    assert!(cutoff.check_block("below-nyquist").is_some());
    assert!(cutoff.check_block("noise-tolerable").is_some());
    assert!(cutoff
        .justifications
        .iter()
        .any(|link| link.target == "imu_sample_rate"));
    assert!(cutoff
        .mentions
        .iter()
        .any(|link| link.target == "overload_drop_oldest"));
    assert!(wiki.contains("overload_drop_oldest"));
    for id in [
        "peak_flow",
        "contact_time",
        "tank_layout",
        "baffle_factor",
        "tank_volume",
    ] {
        assert!(wiki.contains(id), "missing planning note {id}");
    }
    let contact_time = wiki.get("contact_time").expect("contact_time note");
    assert!(contact_time.ready_block("pilot-results").is_some());

    let temp = TempDir::new("repo-smoke");
    let wiki_arg = wiki_dir.to_str().unwrap();
    let sources_arg = root.join("examples/worked/sources.sql");
    let sources_arg = sources_arg.to_str().unwrap();

    let draft_ledger = temp.path().join("draft-ledger.duckdb");
    let draft = run_wiki(
        temp.path(),
        &[
            "check",
            "--json",
            "--draft",
            "--wiki-dir",
            wiki_arg,
            "--sources",
            sources_arg,
            "--ledger",
            draft_ledger.to_str().unwrap(),
        ],
    );
    assert_eq!(
        draft.status.code(),
        Some(0),
        "draft smoke failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&draft.stdout),
        String::from_utf8_lossy(&draft.stderr)
    );
    let draft_report = parse_check(&draft);
    assert_eq!(draft_report.mode, decided::status::BuildMode::Draft);
    assert_eq!(draft_report.check_failures, 0);
    assert!(draft_report.release_rejected.is_empty());
    assert_eq!(draft_report.open_decisions, vec!["contact_time"]);
    assert_eq!(
        status_report(&draft_report, "contact_time"),
        Status::Provisional
    );
    assert_eq!(
        status_report(&draft_report, "tank_volume"),
        Status::Provisional
    );
    assert_eq!(
        query_status(&draft_report, "imu_sample_rate", "rate-holds"),
        "PASS"
    );
    assert_eq!(
        query_status(&draft_report, "imu_cutoff", "below-nyquist"),
        "PASS"
    );
    assert_eq!(
        query_status(&draft_report, "imu_cutoff", "noise-tolerable"),
        "PASS"
    );
    assert_eq!(
        query_status(&draft_report, "contact_time", "pilot-results"),
        "WAITING"
    );
    assert!(draft_ledger.is_file());

    let release_ledger = temp.path().join("release-ledger.duckdb");
    let release = run_wiki(
        temp.path(),
        &[
            "check",
            "--json",
            "--release",
            "--wiki-dir",
            wiki_arg,
            "--sources",
            sources_arg,
            "--ledger",
            release_ledger.to_str().unwrap(),
        ],
    );
    assert_eq!(release.status.code(), Some(1));
    let release_report = parse_check(&release);
    assert_eq!(release_report.mode, decided::status::BuildMode::Release);
    assert_eq!(release_report.check_failures, 0);
    assert_eq!(
        release_report.release_rejected,
        vec!["contact_time".to_string(), "tank_volume".to_string()]
    );
}

#[test]
fn worked_examples_generate_expected_graph_and_manifest() {
    let root = workspace_root();
    let temp = TempDir::new("artifacts");
    let graph_path = temp.path().join("graph.json");
    let graph = run_wiki(
        temp.path(),
        &[
            "graph",
            "--wiki-dir",
            root.join("examples/worked/wiki").to_str().unwrap(),
            "--scan",
            root.to_str().unwrap(),
            "--output",
            graph_path.to_str().unwrap(),
        ],
    );
    assert_eq!(
        graph.status.code(),
        Some(0),
        "graph failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&graph.stdout),
        String::from_utf8_lossy(&graph.stderr)
    );
    let graph_json: Value =
        serde_json::from_str(&fs::read_to_string(&graph_path).unwrap()).unwrap();
    assert_eq!(graph_json["schema"], "decided.graph.v1");
    let nodes = graph_json["nodes"].as_array().unwrap();
    for id in [
        "imu_sample_rate",
        "imu_cutoff",
        "overload_drop_oldest",
        "peak_flow",
        "contact_time",
        "tank_layout",
        "baffle_factor",
        "tank_volume",
    ] {
        assert!(
            nodes.iter().any(|node| node["id"] == id),
            "missing graph node {id}"
        );
    }
    let cutoff_node = nodes
        .iter()
        .find(|node| node["id"] == "imu_cutoff")
        .unwrap();
    assert_eq!(cutoff_node["value_kind"], "decided");
    assert_eq!(
        cutoff_node["code_site"]["file"],
        "examples/worked/src/lib.rs"
    );
    let contact_node = nodes
        .iter()
        .find(|node| node["id"] == "contact_time")
        .unwrap();
    assert_eq!(contact_node["value_kind"], "open");
    let tank_node = nodes
        .iter()
        .find(|node| node["id"] == "tank_volume")
        .unwrap();
    assert_eq!(tank_node["value_kind"], "derive");

    let edges = graph_json["edges"].as_array().unwrap();
    assert!(edges.iter().any(|edge| {
        edge["from"] == "imu_cutoff"
            && edge["to"] == "imu_sample_rate"
            && edge["kind"] == "justification"
            && edge["origin"] == "wiki"
    }));
    assert!(edges.iter().any(|edge| {
        edge["from"] == "imu_cutoff"
            && edge["to"] == "overload_drop_oldest"
            && edge["kind"] == "mention"
    }));
    assert!(edges.iter().any(|edge| {
        edge["from"] == "baffle_factor"
            && edge["to"] == "tank_layout"
            && edge["kind"] == "justification"
    }));
    for upstream in ["peak_flow", "contact_time", "baffle_factor"] {
        assert!(edges.iter().any(|edge| {
            edge["from"] == upstream
                && edge["to"] == "tank_volume"
                && edge["kind"] == "data_flow"
                && edge["origin"] == "code"
        }));
    }

    let manifest_path = temp.path().join("manifest.json");
    let manifest = run_wiki(
        temp.path(),
        &[
            "manifest",
            "--wiki-dir",
            root.join("examples/worked/wiki").to_str().unwrap(),
            "--scan",
            root.to_str().unwrap(),
            "--output",
            manifest_path.to_str().unwrap(),
        ],
    );
    assert_eq!(
        manifest.status.code(),
        Some(0),
        "manifest failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&manifest.stdout),
        String::from_utf8_lossy(&manifest.stderr)
    );
    let manifest_json: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest_json["schema"], "decided.manifest.v1");
    let entries = manifest_json["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 6);
    let entry = |id: &str| {
        entries
            .iter()
            .find(|entry| entry["id"] == id)
            .unwrap_or_else(|| panic!("missing manifest entry {id}"))
    };
    let cutoff = entry("imu_cutoff");
    assert_eq!(cutoff["kind"], "decided");
    assert_eq!(cutoff["value"], 40.0);
    assert_eq!(cutoff["unit"], "Hertz");
    let overload = entry("overload_drop_oldest");
    assert_eq!(overload["value"], "DropOldest");
    assert_eq!(overload["unit"], "Overload");
    let peak = entry("peak_flow");
    assert_eq!(peak["value"], 100.0);
    assert_eq!(peak["unit"], "LitresPerSec");
    let contact = entry("contact_time");
    assert_eq!(contact["kind"], "open");
    assert_eq!(contact["value"], 30.0);
    assert_eq!(contact["unit"], "Minutes");
    assert_eq!(entry("baffle_factor")["value"], 0.5);
    let tank = entry("tank_volume");
    assert_eq!(tank["kind"], "derive");
    assert_eq!(
        tank["upstream"],
        serde_json::json!(["peak_flow", "contact_time", "baffle_factor"])
    );
}

#[test]
fn planning_status_fixture_matches_spec_after_tank_layout_revision() {
    let temp = copy_fixture("planning_status");
    let root = temp.path();
    let wiki = root.join("wiki");
    let sources = root.join("sources.sql");
    let ledger = root.join("artifacts/ledger.duckdb");

    accept_notes(
        root,
        &ledger,
        &[
            "peak_flow",
            "contact_time",
            "tank_layout",
            "baffle_factor",
            "tank_volume",
        ],
    );

    let baseline = run_wiki(
        root,
        &[
            "check",
            "--json",
            "--draft",
            "--wiki-dir",
            wiki.to_str().unwrap(),
            "--sources",
            sources.to_str().unwrap(),
            "--ledger",
            ledger.to_str().unwrap(),
        ],
    );
    assert_eq!(
        baseline.status.code(),
        Some(0),
        "baseline check failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&baseline.stdout),
        String::from_utf8_lossy(&baseline.stderr)
    );
    let baseline_report = parse_check(&baseline);
    for id in [
        "peak_flow",
        "contact_time",
        "tank_layout",
        "baffle_factor",
        "tank_volume",
    ] {
        assert_eq!(
            status_report(&baseline_report, id),
            Status::Ok,
            "expected accepted baseline {id} to be OK"
        );
    }

    let layout_path = wiki.join("tank_layout.md");
    let mut revised = fs::read_to_string(&layout_path).unwrap();
    revised.push_str("\nThe site survey was revised.\n");
    fs::write(&layout_path, revised).unwrap();

    let revised_check = run_wiki(
        root,
        &[
            "check",
            "--json",
            "--draft",
            "--wiki-dir",
            wiki.to_str().unwrap(),
            "--sources",
            sources.to_str().unwrap(),
            "--ledger",
            ledger.to_str().unwrap(),
        ],
    );
    assert_eq!(
        revised_check.status.code(),
        Some(0),
        "revised check failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&revised_check.stdout),
        String::from_utf8_lossy(&revised_check.stderr)
    );
    let report = parse_check(&revised_check);
    assert_eq!(report.check_failures, 0);
    assert_eq!(status_report(&report, "tank_layout"), Status::Unaccepted);
    assert_eq!(status_report(&report, "baffle_factor"), Status::Suspect);
    assert_eq!(status_report(&report, "tank_volume"), Status::Suspect);
    assert_eq!(status_report(&report, "contact_time"), Status::Ok);
    assert_eq!(status_report(&report, "peak_flow"), Status::Ok);
}

#[test]
fn open_decision_fixture_draft_and_release_match_spec() {
    let temp = copy_fixture("open_decision");
    let root = temp.path();
    let wiki = root.join("wiki");
    let sources = root.join("sources.sql");
    let ledger = root.join("artifacts/ledger.duckdb");

    accept_notes(
        root,
        &ledger,
        &[
            "peak_flow",
            "contact_time",
            "tank_layout",
            "baffle_factor",
            "tank_volume",
        ],
    );

    let draft = run_wiki(
        root,
        &[
            "check",
            "--json",
            "--draft",
            "--wiki-dir",
            wiki.to_str().unwrap(),
            "--sources",
            sources.to_str().unwrap(),
            "--ledger",
            ledger.to_str().unwrap(),
        ],
    );
    assert_eq!(
        draft.status.code(),
        Some(0),
        "draft open-decision check failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&draft.stdout),
        String::from_utf8_lossy(&draft.stderr)
    );
    let draft_report = parse_check(&draft);
    assert_eq!(draft_report.check_failures, 0);
    assert_eq!(draft_report.open_decisions, vec!["contact_time"]);
    assert_eq!(
        status_report(&draft_report, "contact_time"),
        Status::Provisional
    );
    assert_eq!(
        status_report(&draft_report, "tank_volume"),
        Status::Provisional
    );
    assert_eq!(status_report(&draft_report, "peak_flow"), Status::Ok);
    assert_eq!(status_report(&draft_report, "tank_layout"), Status::Ok);
    assert_eq!(status_report(&draft_report, "baffle_factor"), Status::Ok);
    assert_eq!(
        query_status(&draft_report, "contact_time", "pilot-results"),
        "WAITING"
    );
    assert!(draft_report.release_rejected.is_empty());

    let release = run_wiki(
        root,
        &[
            "check",
            "--json",
            "--release",
            "--wiki-dir",
            wiki.to_str().unwrap(),
            "--sources",
            sources.to_str().unwrap(),
            "--ledger",
            ledger.to_str().unwrap(),
        ],
    );
    assert_eq!(release.status.code(), Some(1));
    let release_report = parse_check(&release);
    assert_eq!(release_report.check_failures, 0);
    assert_eq!(
        release_report.release_rejected,
        vec!["contact_time".to_string(), "tank_volume".to_string()]
    );
}

#[test]
fn readme_documents_topics_and_explicit_scope() {
    let readme = fs::read_to_string(workspace_root().join("README.md")).expect("read README");
    for needle in [
        "Wiki note syntax",
        "Macros and value types",
        "wiki check",
        "--draft",
        "--release",
        "ledger.duckdb",
        "decided_ledger",
        "acceptance-locks.json",
        "graph.json",
        "manifest.json",
        "wiki beads sync",
        "dedup",
        "human acceptance gate",
        "dw-uck",
        "Explicitly out of scope",
        "Formal verifier integration",
        "DeltaDB",
        "Gantt",
        "non-DuckDB",
        "Open questions",
    ] {
        assert!(readme.contains(needle), "README missing `{needle}`");
    }
}
