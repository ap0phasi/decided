//! Source-scan, graph artifact, and manifest tests.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use decided::db::SqlValue;
use decided::graph::{
    validate_call_sites_with_decisions_and_data_flow, DataFlowEdge, Graph, MacroKind,
};
use decided::manifest::{GraphArtifact, Manifest, GRAPH_SCHEMA, MANIFEST_SCHEMA};
use decided::scan::{scan_sources, ScanError};
use decided::wiki::Wiki;
use serde_json::{json, Value};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "decided-graph-manifest-{label}-{}-{serial}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp root");
        Self { path }
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, contents).expect("write temp file");
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn planning_wiki(root: &TempRoot) {
    root.write("wiki/peak_flow.md", "Peak flow chosen.\n");
    root.write(
        "wiki/contact_time.md",
        "Not decided yet.\n\n```sql ready=pilot-results\nSELECT 1\n```\n",
    );
    root.write(
        "wiki/baffle_factor.md",
        "Baffle chosen. Rests on ![[tank_layout]].\n",
    );
    root.write("wiki/tank_layout.md", "Tank layout fact.\n");
    root.write("wiki/tank_volume.md", "Tank volume derived value.\n");
    root.write(
        "src/tank.rs",
        "fn build() {\n\
         \x20   let flow = decided!(\"peak_flow\", LitresPerSec(100.0));\n\
         \x20   let time = open!(\"contact_time\", assume: Minutes(30.0));\n\
         \x20   let baffle = decided!(\"baffle_factor\", 0.5);\n\
         \x20   let tank = derive!(\"tank_volume\", |flow, time, baffle|\n\
         \x20       contact_volume(flow, time, baffle));\n\
         }\n",
    );
}

#[test]
fn scans_macros_and_builds_snapshot_graph_and_manifest() {
    let root = TempRoot::new("planning");
    planning_wiki(&root);

    let scan = scan_sources(&root.path).expect("scan sources");
    assert_eq!(scan.sites.len(), 4);
    assert_eq!(scan.call_sites.len(), 4);
    let kinds: Vec<MacroKind> = scan.sites.iter().map(|site| site.kind).collect();
    assert_eq!(
        kinds,
        vec![
            MacroKind::Decided,
            MacroKind::Open,
            MacroKind::Decided,
            MacroKind::Derive
        ]
    );
    assert_eq!(
        scan.open_note_ids(),
        BTreeSet::from(["contact_time".to_string()])
    );
    assert_eq!(
        scan.decided_note_ids(),
        BTreeSet::from(["baffle_factor".to_string(), "peak_flow".to_string()])
    );
    assert_eq!(
        scan.derived_note_ids(),
        BTreeSet::from(["tank_volume".to_string()])
    );
    assert_eq!(scan.sites[0].line, 2);
    assert_eq!(scan.sites[0].column, 16);
    assert_eq!(scan.sites[0].arguments.len(), 2);
    assert!(scan.sites[0].arguments[0].contains("peak_flow"));
    assert!(scan.sites[0].arguments[1].contains("LitresPerSec"));

    let manifest = Manifest::from_scan(&scan);
    assert_eq!(manifest.schema, MANIFEST_SCHEMA);
    assert_eq!(manifest.entries.len(), 4);

    let peak = manifest.get("peak_flow").expect("peak entry");
    assert_eq!(
        serde_json::to_value(peak).unwrap(),
        json!({
            "id": "peak_flow",
            "kind": "decided",
            "value": 100.0,
            "unit": "LitresPerSec",
            "code_site": {"file": "src/tank.rs", "line": 2, "column": 16},
            "expression": "LitresPerSec (100.0)",
            "arguments": ["\"peak_flow\"", "LitresPerSec (100.0)"],
            "upstream": []
        })
    );
    let open = manifest.get("contact_time").expect("open entry");
    assert_eq!(open.kind, "open");
    assert_eq!(open.value, json!(30.0));
    assert_eq!(open.unit.as_deref(), Some("Minutes"));
    assert_eq!(open.code_site.line, 3);
    let baffle = manifest.get("baffle_factor").expect("baffle entry");
    assert_eq!(baffle.kind, "decided");
    assert_eq!(baffle.value, json!(0.5));
    assert_eq!(baffle.unit, None);
    let tank = manifest.get("tank_volume").expect("tank entry");
    assert_eq!(tank.kind, "derive");
    assert_eq!(
        tank.upstream,
        vec![
            "peak_flow".to_string(),
            "contact_time".to_string(),
            "baffle_factor".to_string()
        ]
    );
    assert_eq!(tank.arguments.len(), 2);
    assert!(tank.arguments[1].contains("contact_volume"));
    assert_eq!(tank.value, json!("contact_volume (flow , time , baffle)"));

    let params = manifest.to_query_params().expect("manifest params");
    assert_eq!(params.value("peak_flow"), Some(&SqlValue::Float(100.0)));
    assert_eq!(params.value("contact_time"), Some(&SqlValue::Float(30.0)));
    assert_eq!(params.value("baffle_factor"), Some(&SqlValue::Float(0.5)));
    let subst = manifest.substitution_values().expect("substitutions");
    assert_eq!(subst["peak_flow"], "100.0");
    assert_eq!(subst["baffle_factor"], "0.5");
    assert_eq!(
        subst["tank_volume"],
        "contact_volume (flow , time , baffle)"
    );

    let wiki = Wiki::load_dir(root.path.join("wiki")).expect("wiki");
    let graph = Graph::from_wiki_with_call_sites_and_data_flow(
        &wiki,
        &scan.call_sites,
        &scan.data_flow_edges,
    )
    .expect("graph");
    assert_eq!(
        graph.justification_dependencies("baffle_factor"),
        vec!["tank_layout"]
    );
    let data_flow: BTreeSet<(String, String)> = graph
        .data_flow_edges
        .iter()
        .map(|edge| (edge.from.clone(), edge.to.clone()))
        .collect();
    assert_eq!(
        data_flow,
        BTreeSet::from([
            ("baffle_factor".to_string(), "tank_volume".to_string()),
            ("contact_time".to_string(), "tank_volume".to_string()),
            ("peak_flow".to_string(), "tank_volume".to_string()),
        ])
    );

    let artifact = GraphArtifact::from_graph(&graph, &scan);
    assert_eq!(artifact.schema, GRAPH_SCHEMA);
    let rendered = artifact.render_json().expect("render graph json");
    let snapshot: Value = serde_json::from_str(&rendered).expect("parse snapshot");
    assert_eq!(snapshot["schema"], GRAPH_SCHEMA);
    let nodes = snapshot["nodes"].as_array().expect("nodes");
    assert!(nodes.iter().any(|node| {
        node["id"] == "tank_volume"
            && node["value_kind"] == "derive"
            && node["code_site"]["file"] == "src/tank.rs"
            && node["code_site"]["line"] == 5
    }));
    let edges = snapshot["edges"].as_array().expect("edges");
    assert!(edges.iter().any(|edge| {
        edge["from"] == "baffle_factor"
            && edge["to"] == "tank_layout"
            && edge["kind"] == "justification"
            && edge["origin"] == "wiki"
    }));
    for from in ["peak_flow", "contact_time", "baffle_factor"] {
        assert!(edges.iter().any(|edge| {
            edge["from"] == from
                && edge["to"] == "tank_volume"
                && edge["kind"] == "data_flow"
                && edge["origin"] == "code"
                && edge["file"] == "src/tank.rs"
                && edge["line"] == 5
        }));
    }

    // Pin the serialized graph JSON shape as a snapshot.
    let simple_artifact = GraphArtifact {
        schema: GRAPH_SCHEMA.to_string(),
        nodes: artifact.nodes.clone(),
        edges: artifact
            .edges
            .iter()
            .filter(|edge| edge.kind == "justification" || edge.kind == "data_flow")
            .cloned()
            .collect(),
        admissible_ranges: Vec::new(),
    };
    let simple_snapshot: Value =
        serde_json::from_str(&simple_artifact.render_json().unwrap()).unwrap();
    assert_eq!(
        simple_snapshot,
        json!({
            "schema": "decided.graph.v1",
            "nodes": [
                {"id": "baffle_factor", "value_kind": "decided", "code_site": {"file": "src/tank.rs", "line": 4, "column": 18}},
                {"id": "contact_time", "value_kind": "open", "code_site": {"file": "src/tank.rs", "line": 3, "column": 16}},
                {"id": "peak_flow", "value_kind": "decided", "code_site": {"file": "src/tank.rs", "line": 2, "column": 16}},
                {"id": "tank_layout", "value_kind": null, "code_site": null},
                {"id": "tank_volume", "value_kind": "derive", "code_site": {"file": "src/tank.rs", "line": 5, "column": 16}}
            ],
            "edges": [
                {"from": "baffle_factor", "to": "tank_layout", "kind": "justification", "origin": "wiki", "file": null, "line": 1},
                {"from": "baffle_factor", "to": "tank_volume", "kind": "data_flow", "origin": "code", "file": "src/tank.rs", "line": 5},
                {"from": "contact_time", "to": "tank_volume", "kind": "data_flow", "origin": "code", "file": "src/tank.rs", "line": 5},
                {"from": "peak_flow", "to": "tank_volume", "kind": "data_flow", "origin": "code", "file": "src/tank.rs", "line": 5}
            ]
        })
    );
}

#[test]
fn scanner_reports_duplicate_required_and_unknown_site_errors() {
    let root = TempRoot::new("invalid");
    root.write("wiki/a.md", "Decision a.\n");
    root.write("wiki/b.md", "Open b.\n");
    root.write("wiki/c.md", "Decision c.\n");
    root.write(
        "src/lib.rs",
        "fn f() {\n\
         \x20   let a1 = decided!(\"a\", 1);\n\
         \x20   let a2 = decided!(\"a\", 2);\n\
         \x20   let b = open!(\"b\", assume: 3);\n\
         \x20   let u = decided!(\"missing\", 4);\n\
         }\n",
    );
    let wiki = Wiki::load_dir(root.path.join("wiki")).unwrap();
    let scan = scan_sources(&root.path).unwrap();
    let errors = Graph::from_wiki_with_call_sites_and_data_flow(
        &wiki,
        &scan.call_sites,
        &scan.data_flow_edges,
    )
    .unwrap_err();
    let message = errors.to_string();
    assert!(message.contains("note `a` must have exactly one decided! site, found 2"));
    assert!(message.contains("references unknown ID `missing`"));

    // Required decision note c has no decided! site.
    let without_unknown: Vec<_> = scan
        .call_sites
        .iter()
        .filter(|site| site.note_id != "missing")
        .cloned()
        .collect();
    let errors = validate_call_sites_with_decisions_and_data_flow(
        &wiki,
        &without_unknown,
        &scan.data_flow_edges,
        ["a", "c"],
    )
    .unwrap_err();
    let message = errors.to_string();
    assert!(message.contains("decision note `c` must have exactly one decided! site, found none"));

    // Unknown derive data-flow endpoint is rejected too.
    let bogus_edge = DataFlowEdge {
        from: "ghost_upstream".to_string(),
        to: "c".to_string(),
        file: PathBuf::from("src/lib.rs"),
        line: 9,
    };
    let errors = validate_call_sites_with_decisions_and_data_flow(
        &wiki,
        &without_unknown[..1],
        &[bogus_edge],
        ["a"],
    )
    .unwrap_err();
    assert!(errors
        .to_string()
        .contains("data-flow edge at src/lib.rs:9 references unknown ID `ghost_upstream`"));
}

#[test]
fn scanner_handles_multiline_and_skips_fixtures_and_target() {
    let root = TempRoot::new("skip");
    root.write("wiki/a.md", "Decision a.\n");
    root.write(
        "src/lib.rs",
        "// decided!(\"ghost\", 1);\n\
         fn f() {\n\
         \x20   let _ = \"decided!(\\\"ghost\\\", 1)\";\n\
         \x20   let x = decided!(\n\
         \x20       \"a\",\n\
         \x20       7\n\
         \x20   );\n\
         }\n",
    );
    root.write(
        "tests/fixtures/case/src/main.rs",
        "fn fixture() { let _ = decided!(\"ghost\", 1); }\n",
    );
    root.write(
        "target/generated.rs",
        "fn generated() { let _ = decided!(\"ghost\", 1); }\n",
    );

    let scan = scan_sources(&root.path).unwrap();
    assert_eq!(scan.sites.len(), 1);
    assert_eq!(scan.sites[0].note_id, "a");
    assert_eq!(scan.sites[0].kind, MacroKind::Decided);
    assert_eq!(scan.sites[0].value, json!(7));
    assert_eq!(scan.sites[0].line, 4);
    assert_eq!(scan.sites[0].file, PathBuf::from("src/lib.rs"));

    let bad_root = TempRoot::new("bad-syntax");
    bad_root.write("src/lib.rs", "fn f() { let _ = open!(\"a\", wrong: 1); }\n");
    let error = scan_sources(&bad_root.path).unwrap_err();
    match error {
        ScanError::UnsupportedMacroSyntax { macro_name, .. } => assert_eq!(macro_name, "open"),
        other => panic!("expected unsupported syntax error, got {other:?}"),
    }
}

#[test]
fn graph_manifest_artifact_exposes_proof_obligations_additively() {
    let root = TempRoot::new("proof-blocks");
    root.write(
        "wiki/verified_claim.md",
        "Verified claim.\n\n```proof check=claim-holds\ncomponent = crate::claim\nharness = claim_holds\nsources = src/lib.rs, src/other.rs\ncommand = cargo test -q claim_holds\n```\n",
    );
    root.write("wiki/plain.md", "Plain note.\n");
    root.write("src/lib.rs", "fn f() {}\n");

    let wiki = Wiki::load_dir(root.path.join("wiki")).expect("wiki");
    let graph = Graph::from_wiki(&wiki).expect("graph");
    let scan = scan_sources(&root.path).expect("scan");
    let artifact = GraphArtifact::from_graph(&graph, &scan);
    let snapshot: Value =
        serde_json::from_str(&artifact.render_json().expect("render")).expect("json");
    let nodes = snapshot["nodes"].as_array().expect("nodes");
    let proof_node = nodes
        .iter()
        .find(|node| node["id"] == "verified_claim")
        .expect("proof node");
    assert_eq!(
        proof_node["proof_obligations"],
        json!([{
            "check": "claim-holds",
            "component": "crate::claim",
            "harness": "claim_holds",
            "sources": ["src/lib.rs", "src/other.rs"],
            "command": "cargo test -q claim_holds",
            "line": 3
        }])
    );
    let plain_node = nodes
        .iter()
        .find(|node| node["id"] == "plain")
        .expect("plain node");
    assert!(plain_node.get("proof_obligations").is_none());
}

#[test]
fn graph_manifest_artifact_exposes_artifacts_additively() {
    let root = TempRoot::new("artifact-blocks");
    root.write(
        "wiki/evidence.md",
        "Evidence note.\n\n```artifact name=report\ncommand = cargo run -q -p gen -- report\nsources = src/lib.rs, docs/out.md\n```\n",
    );
    root.write("wiki/plain.md", "Plain note.\n");
    root.write("src/lib.rs", "fn f() {}\n");

    let wiki = Wiki::load_dir(root.path.join("wiki")).expect("wiki");
    let graph = Graph::from_wiki(&wiki).expect("graph");
    let scan = scan_sources(&root.path).expect("scan");
    let artifact = GraphArtifact::from_graph(&graph, &scan);
    let snapshot: Value =
        serde_json::from_str(&artifact.render_json().expect("render")).expect("json");
    let nodes = snapshot["nodes"].as_array().expect("nodes");
    let evidence_node = nodes
        .iter()
        .find(|node| node["id"] == "evidence")
        .expect("evidence node");
    assert_eq!(
        evidence_node["artifacts"],
        json!([{
            "name": "report",
            "command": "cargo run -q -p gen -- report",
            "sources": ["src/lib.rs", "docs/out.md"],
            "line": 3
        }])
    );
    let plain_node = nodes
        .iter()
        .find(|node| node["id"] == "plain")
        .expect("plain node");
    assert!(plain_node.get("artifacts").is_none());
}

#[test]
fn scanner_extracts_admissible_ranges_and_rejects_duplicate_impls() {
    let root = TempRoot::new("admissible-scan");
    root.write(
        "src/units.rs",
        "pub trait Admissible { const MIN: f64; const MAX: f64; }\n\
         impl Admissible for Percent { const MIN: f64 = 0.0; const MAX: f64 = 100.0; }\n\
         impl Admissible for Celsius { const MIN: f64 = -40.0; const MAX: f64 = 120.0; }\n",
    );
    let scan = scan_sources(&root.path).expect("scan admissible ranges");
    assert_eq!(scan.admissible.len(), 2);
    let percent = scan
        .admissible
        .iter()
        .find(|range| range.unit == "Percent")
        .expect("percent range");
    assert_eq!(percent.min, 0.0);
    assert_eq!(percent.max, 100.0);
    assert_eq!(percent.file, PathBuf::from("src/units.rs"));
    assert_eq!(percent.line, 2);
    let celsius = scan
        .admissible
        .iter()
        .find(|range| range.unit == "Celsius")
        .expect("celsius range");
    assert_eq!(celsius.min, -40.0);
    assert_eq!(celsius.max, 120.0);
    assert_eq!(celsius.line, 3);

    let duplicate = TempRoot::new("admissible-duplicate");
    duplicate.write(
        "src/a.rs",
        "impl Admissible for Percent { const MIN: f64 = 0.0; const MAX: f64 = 100.0; }\n",
    );
    duplicate.write(
        "src/b.rs",
        "impl Admissible for Percent { const MIN: f64 = 0.0; const MAX: f64 = 90.0; }\n",
    );
    let error = scan_sources(&duplicate.path).expect_err("duplicate impl should fail");
    let message = error.to_string();
    assert!(
        message.contains("duplicate Admissible implementation"),
        "{message}"
    );
    assert!(message.contains("Percent"), "{message}");
    assert!(message.contains("src/a.rs:1"), "{message}");
    assert!(message.contains("src/b.rs:1"), "{message}");
}

#[test]
fn graph_manifest_artifacts_expose_admissible_ranges_additively() {
    let root = TempRoot::new("admissible-artifacts");
    root.write("wiki/setpoint.md", "Setpoint note.\n");
    root.write(
        "src/units.rs",
        "pub trait Admissible { const MIN: f64; const MAX: f64; }\n\
         impl Admissible for Percent { const MIN: f64 = 0.0; const MAX: f64 = 100.0; }\n\
         fn f() { let _ = decided!(\"setpoint\", Percent(50.0)); }\n",
    );

    let scan = scan_sources(&root.path).expect("scan");
    let wiki = Wiki::load_dir(root.path.join("wiki")).expect("wiki");
    let graph = Graph::from_wiki_with_call_sites_and_data_flow(
        &wiki,
        &scan.call_sites,
        &scan.data_flow_edges,
    )
    .expect("graph");
    let graph_artifact = GraphArtifact::from_graph(&graph, &scan);
    let graph_json: Value =
        serde_json::from_str(&graph_artifact.render_json().expect("render graph")).expect("json");
    assert_eq!(graph_json["schema"], GRAPH_SCHEMA);
    assert_eq!(
        graph_json["admissible_ranges"],
        json!([{
            "unit": "Percent",
            "min": 0.0,
            "max": 100.0,
            "code_site": {"file": "src/units.rs", "line": 2, "column": 1}
        }])
    );

    let manifest = Manifest::from_scan(&scan);
    assert_eq!(manifest.schema, MANIFEST_SCHEMA);
    assert_eq!(manifest.admissible_ranges.len(), 1);
    assert_eq!(manifest.admissible_ranges[0].unit, "Percent");
    let manifest_json: Value =
        serde_json::from_str(&manifest.render_json().expect("render manifest")).expect("json");
    assert_eq!(
        manifest_json["admissible_ranges"],
        graph_json["admissible_ranges"]
    );
    assert_eq!(manifest_json["entries"][0]["id"], "setpoint");
    assert_eq!(manifest_json["entries"][0]["value"], 50.0);
}
