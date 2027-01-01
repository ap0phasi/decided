//! End-to-end CLI tests for `wiki graph`, `wiki manifest`, and manifest-backed
//! `wiki check` value substitution.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use decided_cli::CheckReport;
use serde_json::Value;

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
            "decided-cli-graph-manifest-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("wiki")).unwrap();
        fs::create_dir_all(base.join("src")).unwrap();
        let sources = base.join("sources.sql");
        fs::write(&sources, "CREATE VIEW t AS SELECT 1 AS x;\n").unwrap();
        let wiki = base.join("wiki");
        let ledger = base.join("artifacts/ledger.duckdb");
        Self {
            base,
            wiki,
            sources,
            ledger,
        }
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.base.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn standard_wiki(&self) {
        self.write("wiki/peak_flow.md", "Peak flow chosen.\n");
        self.write("wiki/tank_layout.md", "Tank layout fact.\n");
        self.write(
            "wiki/baffle_factor.md",
            "Baffle chosen. Rests on ![[tank_layout]].\n",
        );
        self.write("wiki/tank_volume.md", "Derived tank volume.\n");
        self.write("wiki/plain.md", "Plain fact with no code site.\n");
        self.write(
            "src/main.rs",
            "fn main() {\n\
             \x20   let flow = decided!(\"peak_flow\", LitresPerSec(150.0));\n\
             \x20   let baffle = decided!(\"baffle_factor\", 0.5);\n\
             \x20   let tank = derive!(\"tank_volume\", |flow, baffle|\n\
             \x20       contact_volume(flow, baffle));\n\
             }\n",
        );
    }

    fn command(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wiki"))
            .args(args)
            .output()
            .expect("run wiki binary")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn parse_json_report<T: for<'de> serde::Deserialize<'de>>(output: &Output) -> T {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON report: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn graph_and_manifest_cli_write_default_and_explicit_outputs() {
    let fixture = Fixture::new("artifacts");
    fixture.standard_wiki();
    let base = fixture.base.to_str().unwrap();
    let wiki = fixture.wiki.to_str().unwrap();

    let artifact_root = fixture.base.join("custom-artifacts");
    let graph = fixture.command(&[
        "graph",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--artifact-root",
        artifact_root.to_str().unwrap(),
    ]);
    assert_eq!(
        graph.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&graph.stderr)
    );
    assert!(String::from_utf8_lossy(&graph.stdout).contains("wiki graph: wrote"));
    let graph_path = artifact_root.join("graph.json");
    let graph_json: Value =
        serde_json::from_str(&fs::read_to_string(&graph_path).unwrap()).unwrap();
    assert_eq!(graph_json["schema"], "decided.graph.v1");
    assert_eq!(graph_json["nodes"].as_array().unwrap().len(), 5);
    let edges = graph_json["edges"].as_array().unwrap();
    assert!(edges.iter().any(|edge| {
        edge["from"] == "baffle_factor"
            && edge["to"] == "tank_layout"
            && edge["kind"] == "justification"
    }));
    for from in ["peak_flow", "baffle_factor"] {
        assert!(edges.iter().any(|edge| {
            edge["from"] == from
                && edge["to"] == "tank_volume"
                && edge["kind"] == "data_flow"
                && edge["origin"] == "code"
        }));
    }

    let manifest_output = fixture.base.join("explicit/manifest.json");
    let manifest = fixture.command(&[
        "manifest",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--output",
        manifest_output.to_str().unwrap(),
    ]);
    assert_eq!(
        manifest.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&manifest.stderr)
    );
    let manifest_json: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_output).unwrap()).unwrap();
    assert_eq!(manifest_json["schema"], "decided.manifest.v1");
    let entries = manifest_json["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    let peak = entries
        .iter()
        .find(|entry| entry["id"] == "peak_flow")
        .expect("peak entry");
    assert_eq!(peak["value"], 150.0);
    assert_eq!(peak["unit"], "LitresPerSec");
    assert_eq!(peak["code_site"]["file"], "src/main.rs");
    assert_eq!(peak["code_site"]["line"], 2);
    let derived = entries
        .iter()
        .find(|entry| entry["id"] == "tank_volume")
        .expect("tank entry");
    assert_eq!(derived["kind"], "derive");
    assert_eq!(
        derived["upstream"],
        serde_json::json!(["peak_flow", "baffle_factor"])
    );
}

#[test]
fn graph_manifest_validate_required_decided_sites() {
    let fixture = Fixture::new("required");
    fixture.standard_wiki();
    let output = fixture.command(&[
        "graph",
        "--wiki-dir",
        fixture.wiki.to_str().unwrap(),
        "--scan",
        fixture.base.to_str().unwrap(),
        "--output",
        fixture.base.join("graph.json").to_str().unwrap(),
        "--require-decided",
        "plain",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("decision note `plain` must have exactly one decided! site"));

    let invalid = fixture.command(&[
        "manifest",
        "--wiki-dir",
        fixture.wiki.to_str().unwrap(),
        "--scan",
        fixture.base.to_str().unwrap(),
        "--output",
        fixture.base.join("manifest.json").to_str().unwrap(),
        "--require-decided",
        "missing_note",
    ]);
    assert_eq!(invalid.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("does not exist in the wiki"));
}

#[test]
fn check_uses_manifest_values_for_sql_parameters_and_locks() {
    let fixture = Fixture::new("manifest-values");
    fixture.write(
        "wiki/peak_flow.md",
        "Peak flow chosen.\n\n```sql check=below-limit\nSELECT * FROM t WHERE $peak_flow < 100\n```\n",
    );
    fixture.write(
        "src/main.rs",
        "fn main() { let flow = decided!(\"peak_flow\", LitresPerSec(150.0)); }\n",
    );

    let check = fixture.command(&[
        "check",
        "--json",
        "--draft",
        "--wiki-dir",
        fixture.wiki.to_str().unwrap(),
        "--sources",
        fixture.sources.to_str().unwrap(),
        "--ledger",
        fixture.ledger.to_str().unwrap(),
    ]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&check.stderr)
    );
    let report: CheckReport = parse_json_report(&check);
    assert_eq!(report.check_failures, 0);
    assert_eq!(report.notes[0].queries[0].status, "PASS");

    let accept = fixture.command(&[
        "accept",
        "peak_flow",
        "--json",
        "--wiki-dir",
        fixture.wiki.to_str().unwrap(),
        "--sources",
        fixture.sources.to_str().unwrap(),
        "--ledger",
        fixture.ledger.to_str().unwrap(),
    ]);
    assert_eq!(
        accept.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&accept.stderr)
    );

    // Changing the manifest value changes the status lock.
    fixture.write(
        "src/main.rs",
        "fn main() { let flow = decided!(\"peak_flow\", LitresPerSec(50.0)); }\n",
    );
    let rerun = fixture.command(&[
        "check",
        "--json",
        "--draft",
        "--wiki-dir",
        fixture.wiki.to_str().unwrap(),
        "--sources",
        fixture.sources.to_str().unwrap(),
        "--ledger",
        fixture.ledger.to_str().unwrap(),
    ]);
    assert_eq!(rerun.status.code(), Some(1));
    let rerun_report: CheckReport = parse_json_report(&rerun);
    assert_eq!(rerun_report.check_failures, 1);
    assert_eq!(rerun_report.notes[0].queries[0].status, "FAIL");
}

#[test]
fn accept_locks_include_data_flow_dependencies_from_derive() {
    let fixture = Fixture::new("data-flow-locks");
    fixture.standard_wiki();
    fixture.write(
        "wiki/tank_volume.md",
        "Derived tank volume.\n\n```sql check=always-ok\nSELECT * FROM t WHERE x <> 1\n```\n",
    );

    let accept = |note: &str| {
        let output = fixture.command(&[
            "accept",
            note,
            "--wiki-dir",
            fixture.wiki.to_str().unwrap(),
            "--sources",
            fixture.sources.to_str().unwrap(),
            "--ledger",
            fixture.ledger.to_str().unwrap(),
        ]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "accept {note} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let check = || {
        let output = fixture.command(&[
            "check",
            "--json",
            "--draft",
            "--wiki-dir",
            fixture.wiki.to_str().unwrap(),
            "--sources",
            fixture.sources.to_str().unwrap(),
            "--ledger",
            fixture.ledger.to_str().unwrap(),
        ]);
        parse_json_report::<CheckReport>(&output)
    };

    for note in ["peak_flow", "tank_layout", "baffle_factor", "tank_volume"] {
        accept(note);
    }
    let baseline = check();
    assert_eq!(
        baseline.statuses.get("tank_volume"),
        Some(&decided::status::Status::Ok)
    );

    fixture.write(
        "src/main.rs",
        "fn main() {\n\
         \x20   let flow = decided!(\"peak_flow\", LitresPerSec(50.0));\n\
         \x20   let baffle = decided!(\"baffle_factor\", 0.5);\n\
         \x20   let tank = derive!(\"tank_volume\", |flow, baffle|\n\
         \x20       contact_volume(flow, baffle));\n\
         }\n",
    );
    let changed = check();
    assert_eq!(
        changed.statuses.get("peak_flow"),
        Some(&decided::status::Status::Unaccepted)
    );
    assert_eq!(
        changed.statuses.get("tank_volume"),
        Some(&decided::status::Status::Suspect)
    );

    // Re-accepting the upstream value restores it to OK, but the derived note
    // lock must still change because it includes data-flow dependencies.
    accept("peak_flow");
    let upstream_ok = check();
    assert_eq!(
        upstream_ok.statuses.get("peak_flow"),
        Some(&decided::status::Status::Ok)
    );
    assert_eq!(
        upstream_ok.statuses.get("tank_volume"),
        Some(&decided::status::Status::Unaccepted)
    );
}

#[test]
fn graph_manifest_cli_emits_additive_proof_obligations() {
    let fixture = Fixture::new("proof-obligations");
    fixture.write(
        "wiki/verified_claim.md",
        "Verified claim.\n\n```proof check=claim-holds\ncomponent = crate::claim\nharness = claim_holds\nsources = src/lib.rs, src/other.rs\ncommand = cargo test -q claim_holds\n```\n",
    );
    fixture.write("src/lib.rs", "fn f() {}\n");
    let output = fixture.command(&[
        "graph",
        "--wiki-dir",
        fixture.wiki.to_str().unwrap(),
        "--scan",
        fixture.base.to_str().unwrap(),
        "--output",
        fixture.base.join("proof-graph.json").to_str().unwrap(),
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph_json: Value =
        serde_json::from_str(&fs::read_to_string(fixture.base.join("proof-graph.json")).unwrap())
            .unwrap();
    let node = graph_json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "verified_claim")
        .expect("proof node");
    assert_eq!(
        node["proof_obligations"],
        serde_json::json!([{
            "check": "claim-holds",
            "component": "crate::claim",
            "harness": "claim_holds",
            "sources": ["src/lib.rs", "src/other.rs"],
            "command": "cargo test -q claim_holds",
            "line": 3
        }])
    );
}

#[test]
fn graph_manifest_cli_emits_additive_artifact_obligations() {
    let fixture = Fixture::new("artifact-obligations");
    fixture.write(
        "wiki/evidence.md",
        "Evidence note.\n\n```artifact name=report\ncommand = cargo run -q -p gen -- report\nsources = src/lib.rs, docs/out.md\n```\n",
    );
    fixture.write("src/lib.rs", "fn f() {}\n");
    let output = fixture.command(&[
        "graph",
        "--wiki-dir",
        fixture.wiki.to_str().unwrap(),
        "--scan",
        fixture.base.to_str().unwrap(),
        "--output",
        fixture.base.join("artifact-graph.json").to_str().unwrap(),
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph_json: Value = serde_json::from_str(
        &fs::read_to_string(fixture.base.join("artifact-graph.json")).unwrap(),
    )
    .unwrap();
    let node = graph_json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "evidence")
        .expect("artifact node");
    assert_eq!(
        node["artifacts"],
        serde_json::json!([{
            "name": "report",
            "command": "cargo run -q -p gen -- report",
            "sources": ["src/lib.rs", "docs/out.md"],
            "line": 3
        }])
    );
}

#[test]
fn graph_manifest_cli_emits_admissible_ranges() {
    let fixture = Fixture::new("admissible-ranges");
    fixture.standard_wiki();
    fs::create_dir_all(fixture.base.join("src")).unwrap();
    fs::write(
        fixture.base.join("src/units.rs"),
        "pub trait Admissible { const MIN: f64; const MAX: f64; }\n\
         impl Admissible for Percent { const MIN: f64 = 0.0; const MAX: f64 = 100.0; }\n",
    )
    .unwrap();
    let base = fixture.base.to_str().unwrap();
    let wiki = fixture.wiki.to_str().unwrap();
    let graph_path = fixture.base.join("ranges-graph.json");
    let graph = fixture.command(&[
        "graph",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--output",
        graph_path.to_str().unwrap(),
    ]);
    assert_eq!(
        graph.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&graph.stderr)
    );
    let graph_json: Value =
        serde_json::from_str(&fs::read_to_string(&graph_path).unwrap()).unwrap();
    let expected = serde_json::json!([{
        "unit": "Percent",
        "min": 0.0,
        "max": 100.0,
        "code_site": {"file": "src/units.rs", "line": 2, "column": 1}
    }]);
    assert_eq!(graph_json["admissible_ranges"], expected);

    let manifest_path = fixture.base.join("ranges-manifest.json");
    let manifest = fixture.command(&[
        "manifest",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--output",
        manifest_path.to_str().unwrap(),
    ]);
    assert_eq!(
        manifest.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&manifest.stderr)
    );
    let manifest_json: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest_json["admissible_ranges"], expected);
}

#[test]
fn nested_wiki_isolated_from_root_scans_and_visible_to_example_scans() {
    let fixture = Fixture::new("nested-wiki");
    fixture.standard_wiki();
    fixture.write(
        "wiki/tank_volume.md",
        "Derived tank volume.\n\n```sql check=always-ok\nSELECT * FROM t WHERE x <> 1\n```\n",
    );
    let base = fixture.base.to_str().unwrap();
    let wiki = fixture.wiki.to_str().unwrap();
    let baseline_graph = fixture.base.join("baseline-graph.json");
    let baseline_manifest = fixture.base.join("baseline-manifest.json");

    let graph_before = fixture.command(&[
        "graph",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--output",
        baseline_graph.to_str().unwrap(),
    ]);
    assert_eq!(
        graph_before.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&graph_before.stderr)
    );
    let manifest_before = fixture.command(&[
        "manifest",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--output",
        baseline_manifest.to_str().unwrap(),
    ]);
    assert_eq!(
        manifest_before.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&manifest_before.stderr)
    );
    let check_before_output = fixture.command(&[
        "check",
        "--json",
        "--draft",
        "--wiki-dir",
        wiki,
        "--sources",
        fixture.sources.to_str().unwrap(),
        "--ledger",
        fixture.ledger.to_str().unwrap(),
    ]);
    let check_before: CheckReport = parse_json_report(&check_before_output);
    let graph_before_bytes = fs::read(&baseline_graph).unwrap();
    let manifest_before_bytes = fs::read(&baseline_manifest).unwrap();

    fixture.write(
        "examples/microgrid/wiki/nested_only.md",
        "Nested example note.\n",
    );
    fixture.write(
        "examples/microgrid/src/lib.rs",
        "pub fn nested() {\n\
         \x20   let nested = decided!(\"nested_only\", LitresPerSec(42.0));\n\
         }\n",
    );

    let graph_after = fixture.base.join("after-graph.json");
    let graph_after_output = fixture.command(&[
        "graph",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--output",
        graph_after.to_str().unwrap(),
    ]);
    assert_eq!(
        graph_after_output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&graph_after_output.stderr)
    );
    assert_eq!(fs::read(&graph_after).unwrap(), graph_before_bytes);

    let manifest_after = fixture.base.join("after-manifest.json");
    let manifest_after_output = fixture.command(&[
        "manifest",
        "--wiki-dir",
        wiki,
        "--scan",
        base,
        "--output",
        manifest_after.to_str().unwrap(),
    ]);
    assert_eq!(
        manifest_after_output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&manifest_after_output.stderr)
    );
    assert_eq!(fs::read(&manifest_after).unwrap(), manifest_before_bytes);
    let manifest_json: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_after).unwrap()).unwrap();
    assert_eq!(manifest_json["entries"].as_array().unwrap().len(), 3);

    let check_after_output = fixture.command(&[
        "check",
        "--json",
        "--draft",
        "--wiki-dir",
        wiki,
        "--sources",
        fixture.sources.to_str().unwrap(),
        "--ledger",
        fixture.ledger.to_str().unwrap(),
    ]);
    let check_after: CheckReport = parse_json_report(&check_after_output);
    assert_eq!(check_after.notes, check_before.notes);
    assert_eq!(check_after.statuses, check_before.statuses);
    assert_eq!(check_after.open_decisions, check_before.open_decisions);
    assert_eq!(check_after.check_failures, check_before.check_failures);

    let nested = fixture.base.join("examples/microgrid");
    let nested_graph = fixture.base.join("nested-graph.json");
    let nested_graph_output = fixture.command(&[
        "graph",
        "--wiki-dir",
        nested.join("wiki").to_str().unwrap(),
        "--scan",
        nested.to_str().unwrap(),
        "--output",
        nested_graph.to_str().unwrap(),
    ]);
    assert_eq!(
        nested_graph_output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&nested_graph_output.stderr)
    );
    let nested_graph_json: Value =
        serde_json::from_str(&fs::read_to_string(&nested_graph).unwrap()).unwrap();
    let nodes = nested_graph_json["nodes"].as_array().unwrap();
    assert!(nodes.iter().any(|node| {
        node["id"] == "nested_only"
            && node["code_site"]["file"] == "src/lib.rs"
            && node["code_site"]["line"] == 2
    }));

    let nested_manifest = fixture.base.join("nested-manifest.json");
    let nested_manifest_output = fixture.command(&[
        "manifest",
        "--wiki-dir",
        nested.join("wiki").to_str().unwrap(),
        "--scan",
        nested.to_str().unwrap(),
        "--output",
        nested_manifest.to_str().unwrap(),
    ]);
    assert_eq!(
        nested_manifest_output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&nested_manifest_output.stderr)
    );
    let nested_manifest_json: Value =
        serde_json::from_str(&fs::read_to_string(&nested_manifest).unwrap()).unwrap();
    assert_eq!(nested_manifest_json["entries"].as_array().unwrap().len(), 1);
    assert_eq!(nested_manifest_json["entries"][0]["id"], "nested_only");
}
