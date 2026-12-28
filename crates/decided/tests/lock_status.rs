use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use decided::lock::{
    default_lock_path, hash_code_value, hash_note_content, hash_serialized_value, lock_path,
    sha256_digest, sha256_hex, AcceptanceLock, AcceptanceMetadata, AcceptanceState, LockFile,
    LockFileError, LOCK_FILE_SCHEMA,
};
use decided::status::{
    compute_status, enforce_build_mode, provisional_decisions, BuildMode, DecisionStatusInput,
    Status, StatusError, StatusGraph,
};

fn lock(note: &str, value: &str, deps: &[(&str, &str)]) -> AcceptanceLock {
    AcceptanceLock::compute(note, value, deps.iter().copied())
}

fn input(current: &AcceptanceLock, accepted: Option<&AcceptanceLock>) -> DecisionStatusInput {
    DecisionStatusInput::new(current.clone(), accepted.cloned())
}

fn temp_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let pid = std::process::id();
    std::env::temp_dir().join(format!("decided-lock-status-{pid}-{nanos}/{name}"))
}

#[test]
fn sha256_matches_standard_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(sha256_hex(b"abc").len(), 64);
}

#[test]
fn lock_hashing_is_deterministic_and_sorted() {
    let forward = lock(
        "note content",
        "Hertz(40.0)",
        &[("a", "sha256:aaa"), ("b", "sha256:bbb")],
    );
    let reversed = lock(
        "note content",
        "Hertz(40.0)",
        &[("b", "sha256:bbb"), ("a", "sha256:aaa")],
    );
    assert_eq!(forward, reversed);
    assert_eq!(forward.hash, forward.recomputed_hash());
    assert_eq!(
        forward.note_hash,
        hash_note_content("note content"),
        "note hash must be raw content hash"
    );
    assert_eq!(
        forward.value_hash,
        hash_code_value("Hertz(40.0)"),
        "value hash must be raw value hash"
    );
    assert!(forward.hash.starts_with("sha256:"));
    assert_eq!(forward.hash.len(), "sha256:".len() + 64);
    assert_eq!(
        sha256_digest(b"abc"),
        format!("sha256:{}", sha256_hex(b"abc"))
    );
    assert!(default_lock_path().ends_with("plans/decided-mvp/build/acceptance-locks.json"));
    assert_eq!(
        lock_path("artifacts"),
        PathBuf::from("artifacts/acceptance-locks.json")
    );
}

#[test]
fn serialized_value_hashing_is_deterministic() {
    let value = BTreeMap::from([("cutoff", "40.0"), ("unit", "hz")]);
    let first = hash_serialized_value(&value).expect("serialize");
    let second = hash_serialized_value(&BTreeMap::from([("unit", "hz"), ("cutoff", "40.0")]))
        .expect("serialize");
    assert_eq!(first, second);
    assert_ne!(first, hash_serialized_value(&"40.0").expect("serialize"));
}

#[test]
fn note_value_and_dependency_hash_changes_are_detected() {
    let accepted = lock("original note", "40.0", &[("sample_rate", "sha256:rate1")]);
    let same = lock("original note", "40.0", &[("sample_rate", "sha256:rate1")]);
    assert!(accepted.matches(&same));
    assert!(accepted.diff(&same).is_match());

    let note_changed = lock("revised note", "40.0", &[("sample_rate", "sha256:rate1")]);
    let diff = accepted.diff(&note_changed);
    assert!(diff.note_changed);
    assert!(!diff.value_changed);
    assert!(diff.dependency_changes.is_empty());
    assert!(!accepted.matches(&note_changed));

    let value_changed = lock("original note", "41.0", &[("sample_rate", "sha256:rate1")]);
    let diff = accepted.diff(&value_changed);
    assert!(!diff.note_changed);
    assert!(diff.value_changed);
    assert!(!accepted.matches(&value_changed));

    let dep_changed = lock("original note", "40.0", &[("sample_rate", "sha256:rate2")]);
    let diff = accepted.diff(&dep_changed);
    assert_eq!(diff.dependency_changes, vec!["sample_rate".to_string()]);
    assert!(!accepted.matches(&dep_changed));

    let dep_added = lock(
        "original note",
        "40.0",
        &[
            ("sample_rate", "sha256:rate1"),
            ("cutoff", "sha256:cutoff1"),
        ],
    );
    assert_eq!(
        accepted.diff(&dep_added).dependency_changes,
        vec!["cutoff".to_string()]
    );

    let dep_removed = lock("original note", "40.0", &[]);
    assert_eq!(
        accepted.diff(&dep_removed).dependency_changes,
        vec!["sample_rate".to_string()]
    );
}

#[test]
fn acceptance_records_persist_in_json_lock_file() {
    let path = temp_path("nested/acceptance-locks.json");
    let mut file = LockFile::new();
    let stored = file.recompute_and_accept(
        "imu_cutoff",
        "imu note",
        "Hertz(40.0)",
        [("imu_sample_rate", "sha256:sample")],
        AcceptanceMetadata {
            accepted_at: Some("2026-12-28T00:00:00Z".to_string()),
            accepted_by: Some("tester".to_string()),
        },
    );

    let current = lock(
        "imu note",
        "Hertz(40.0)",
        &[("imu_sample_rate", "sha256:sample")],
    );
    assert_eq!(
        file.check("imu_cutoff", &current),
        AcceptanceState::Accepted
    );
    assert_eq!(
        file.check("unaccepted", &current),
        AcceptanceState::NotAccepted
    );
    assert_eq!(file.record("imu_cutoff").expect("record").lock, stored);
    assert_eq!(
        file.record("imu_cutoff")
            .expect("record")
            .metadata
            .accepted_by
            .as_deref(),
        Some("tester")
    );

    file.save(&path).expect("save lock file");
    let raw = std::fs::read_to_string(&path).expect("read lock file");
    assert!(raw.contains(LOCK_FILE_SCHEMA));
    assert!(raw.contains("\"imu_cutoff\""));
    assert!(raw.contains("\"accepted_by\": \"tester\""));
    assert!(raw.ends_with('\n'));

    let loaded = LockFile::load(&path).expect("load lock file");
    assert_eq!(loaded, file);
    assert_eq!(loaded.to_json().expect("serialize"), raw);
    assert_eq!(
        loaded.check("imu_cutoff", &current),
        AcceptanceState::Accepted
    );

    let changed = lock(
        "changed note",
        "Hertz(40.0)",
        &[("imu_sample_rate", "sha256:sample")],
    );
    match loaded.check("imu_cutoff", &changed) {
        AcceptanceState::Unaccepted(diff) => {
            assert!(diff.note_changed);
            assert!(!diff.is_match());
        }
        other => panic!("expected UNACCEPTED diff, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(path.parent().expect("parent").parent().expect("root"));
}

#[test]
fn lock_file_missing_defaults_and_rejects_bad_schema() {
    let missing = temp_path("missing-locks.json");
    let file = LockFile::load_or_default(&missing).expect("missing lock file is empty");
    assert!(file.records.is_empty());
    assert_eq!(file.schema, LOCK_FILE_SCHEMA);

    let mut bad = file.clone();
    bad.schema = "wrong".to_string();
    let err = bad
        .save(temp_path("bad.json"))
        .expect_err("bad schema rejected");
    assert!(matches!(err, LockFileError::UnsupportedSchema { .. }));

    let parse_err =
        LockFile::from_json("{\"schema\":\"decided.acceptance-locks.v1\",\"records\":{}")
            .expect_err("malformed json rejected");
    assert!(matches!(parse_err, LockFileError::Json(_)));
}

#[test]
fn status_precedence_is_deterministic() {
    let current = lock("note", "value", &[]);
    let accepted = current.clone();

    let provisional = input(&current, None)
        .with_provisional(true)
        .with_check_failed(true);
    assert_eq!(
        compute_status(&provisional, &[Status::Unaccepted]),
        Status::Provisional
    );

    // Proof failure is evaluated before provisional propagation and overrides
    // open!/ready provisional state as well as SQL check failures.
    let proof_failed = input(&current, None)
        .with_proof_failed(true)
        .with_provisional(true)
        .with_check_failed(true);
    assert_eq!(
        compute_status(&proof_failed, &[Status::Provisional]),
        Status::Fail
    );

    let failed = input(&current, None).with_check_failed(true);
    assert_eq!(compute_status(&failed, &[]), Status::Fail);
    assert_eq!(compute_status(&failed, &[Status::Unaccepted]), Status::Fail);

    let no_acceptance = input(&current, None);
    assert_eq!(compute_status(&no_acceptance, &[]), Status::Unaccepted);

    let changed_note = lock("changed", "value", &[]);
    let mismatch = input(&changed_note, Some(&accepted));
    assert_eq!(compute_status(&mismatch, &[]), Status::Unaccepted);

    let it_rests_on_bad = input(&current, Some(&accepted));
    assert_eq!(
        compute_status(&it_rests_on_bad, &[Status::Unaccepted]),
        Status::Suspect
    );
}

#[test]
fn status_precedence_with_valid_acceptance_and_dependencies() {
    let current = lock("note", "value", &[]);
    let accepted = current.clone();

    let healthy = input(&current, Some(&accepted));
    assert_eq!(compute_status(&healthy, &[]), Status::Ok);
    assert_eq!(compute_status(&healthy, &[Status::Ok]), Status::Ok);

    assert_eq!(
        compute_status(&healthy, &[Status::Unaccepted]),
        Status::Suspect
    );
    assert_eq!(compute_status(&healthy, &[Status::Fail]), Status::Suspect);
    assert_eq!(
        compute_status(&healthy, &[Status::Suspect]),
        Status::Suspect
    );
    assert_eq!(
        compute_status(&healthy, &[Status::Provisional]),
        Status::Provisional
    );

    let failed = input(&current, Some(&accepted)).with_check_failed(true);
    assert_eq!(compute_status(&failed, &[Status::Unaccepted]), Status::Fail);
    assert_eq!(compute_status(&failed, &[]), Status::Fail);

    let provisional = input(&current, Some(&accepted)).with_provisional(true);
    assert_eq!(
        compute_status(&provisional, &[Status::Fail]),
        Status::Provisional
    );
}

#[test]
fn unaccepted_propagates_transitively_as_suspect() {
    let mut graph = StatusGraph::new();
    let base_lock = lock("layout v1", "layout", &[]);
    let base_current = lock("layout v2", "layout", &[]);
    graph.insert("tank_layout", input(&base_current, Some(&base_lock)));
    let baffle_lock = lock("baffle", "0.5", &[("tank_layout", &base_lock.hash)]);
    graph.insert(
        "baffle_factor",
        input(&baffle_lock, Some(&baffle_lock)).with_dependencies(["tank_layout"]),
    );
    let tank_lock = lock(
        "tank",
        "360",
        &[
            ("baffle_factor", &baffle_lock.hash),
            ("contact_time", &lock("contact", "30", &[]).hash),
        ],
    );
    let contact_lock = lock("contact", "30", &[]);
    graph.insert(
        "tank_volume",
        input(&tank_lock, Some(&tank_lock)).with_dependencies(["baffle_factor", "contact_time"]),
    );
    graph.insert("contact_time", input(&contact_lock, Some(&contact_lock)));
    graph.insert("peak_flow", input(&contact_lock, Some(&contact_lock)));

    let statuses = graph.compute_all().expect("acyclic graph");
    assert_eq!(statuses["tank_layout"], Status::Unaccepted);
    assert_eq!(statuses["baffle_factor"], Status::Suspect);
    assert_eq!(statuses["tank_volume"], Status::Suspect);
    assert_eq!(statuses["contact_time"], Status::Ok);
    assert_eq!(statuses["peak_flow"], Status::Ok);
    assert_eq!(
        graph.status("tank_layout").expect("status"),
        Status::Unaccepted
    );
}

#[test]
fn unaccepted_propagates_multiple_levels_to_suspect() {
    let mut graph = StatusGraph::new();
    let accepted = lock("a", "value", &[]);
    graph.insert(
        "a",
        input(&lock("a changed", "value", &[]), Some(&accepted)),
    );
    let b_lock = lock("b", "value", &[("a", &accepted.hash)]);
    graph.insert("b", input(&b_lock, Some(&b_lock)).with_dependencies(["a"]));
    let c_lock = lock("c", "value", &[("b", &b_lock.hash)]);
    graph.insert("c", input(&c_lock, Some(&c_lock)).with_dependencies(["b"]));
    let d_lock = lock("d", "value", &[("c", &c_lock.hash)]);
    graph.insert("d", input(&d_lock, Some(&d_lock)).with_dependencies(["c"]));

    let statuses = graph.compute_all().expect("acyclic graph");
    assert_eq!(statuses["a"], Status::Unaccepted);
    assert_eq!(statuses["b"], Status::Suspect);
    assert_eq!(statuses["c"], Status::Suspect);
    assert_eq!(statuses["d"], Status::Suspect);
}

#[test]
fn provisional_propagates_through_derived_decisions() {
    let mut graph = StatusGraph::new();
    let contact_current = lock("contact", "30", &[]);
    let contact_accepted = contact_current.clone();
    graph.insert(
        "contact_time",
        input(&contact_current, Some(&contact_accepted)).with_provisional(true),
    );
    let tank_current = lock("tank", "360", &[("contact_time", &contact_current.hash)]);
    graph.insert(
        "tank_volume",
        input(&tank_current, Some(&tank_current)).with_dependencies(["contact_time"]),
    );
    let peak_current = lock("peak", "100", &[("tank_volume", &tank_current.hash)]);
    graph.insert(
        "peak_flow",
        input(&peak_current, Some(&peak_current)).with_dependencies(["tank_volume"]),
    );
    let independent = lock("independent", "1", &[]);
    graph.insert("independent", input(&independent, Some(&independent)));

    let statuses = graph.compute_all().expect("acyclic graph");
    assert_eq!(statuses["contact_time"], Status::Provisional);
    assert_eq!(statuses["tank_volume"], Status::Provisional);
    assert_eq!(statuses["peak_flow"], Status::Provisional);
    assert_eq!(statuses["independent"], Status::Ok);
    assert_eq!(
        provisional_decisions(&statuses),
        ["contact_time", "peak_flow", "tank_volume"]
            .into_iter()
            .map(String::from)
            .collect()
    );
}

#[test]
fn draft_allows_provisional_but_release_rejects_it() {
    let statuses = BTreeMap::from([
        ("contact_time".to_string(), Status::Provisional),
        ("tank_volume".to_string(), Status::Provisional),
        ("tank_layout".to_string(), Status::Unaccepted),
        ("imu_cutoff".to_string(), Status::Fail),
        ("imu_sample_rate".to_string(), Status::Ok),
        ("legacy".to_string(), Status::Suspect),
    ]);

    assert_eq!(enforce_build_mode(BuildMode::Draft, &statuses), Ok(()));
    assert_eq!(
        BuildMode::Draft.enforce_status("x", Status::Provisional),
        Ok(())
    );

    let error = enforce_build_mode(BuildMode::Release, &statuses).expect_err("release rejects");
    assert_eq!(
        error.decisions,
        vec!["contact_time".to_string(), "tank_volume".to_string()]
    );
    assert!(error.to_string().contains("contact_time"));
    assert!(!BuildMode::Release.permits(Status::Provisional));
    assert!(BuildMode::Release.permits(Status::Fail));
    assert!(BuildMode::Release.permits(Status::Unaccepted));
    assert!(BuildMode::Release.permits(Status::Suspect));
    assert!(BuildMode::Release.permits(Status::Ok));
}

#[test]
fn graph_reports_unknown_dependencies_and_cycles() {
    let base = lock("a", "1", &[]);
    let mut graph = StatusGraph::new();
    graph.insert(
        "a",
        input(&base, Some(&base)).with_dependencies(["missing"]),
    );
    assert_eq!(
        graph.compute_all().expect_err("unknown dependency"),
        StatusError::UnknownDependency {
            id: "a".to_string(),
            dependency: "missing".to_string(),
        }
    );

    let mut cyclic = StatusGraph::new();
    cyclic.insert("a", input(&base, Some(&base)).with_dependencies(["b"]));
    cyclic.insert("b", input(&base, Some(&base)).with_dependencies(["a"]));
    match cyclic.compute_all().expect_err("cycle") {
        StatusError::DependencyCycle(path) => {
            assert_eq!(path, vec!["a", "b", "a"]);
        }
        other => panic!("expected cycle error, got {other:?}"),
    }
    assert_eq!(
        cyclic.status("nope").expect_err("missing decision"),
        StatusError::UnknownDecision {
            id: "nope".to_string()
        }
    );
}

#[test]
fn dependency_hash_change_is_suspect_while_dependency_unaccepted_then_unaccepted_when_healthy() {
    let accepted_base = lock("layout v1", "layout", &[]);
    let current_base = lock("layout v2", "layout", &[]);
    let accepted_dependent = lock("baffle", "0.5", &[("tank_layout", &accepted_base.hash)]);
    let current_dependent = lock("baffle", "0.5", &[("tank_layout", &current_base.hash)]);
    let dependent_input = input(&current_dependent, Some(&accepted_dependent));

    assert_eq!(
        compute_status(&dependent_input, &[Status::Unaccepted]),
        Status::Suspect
    );
    assert_eq!(
        compute_status(&dependent_input, &[Status::Ok]),
        Status::Unaccepted
    );
}

#[test]
fn status_serializes_with_spec_spelling() {
    assert_eq!(serde_json::to_string(&Status::Ok).unwrap(), "\"OK\"");
    assert_eq!(serde_json::to_string(&Status::Fail).unwrap(), "\"FAIL\"");
    assert_eq!(
        serde_json::to_string(&Status::Suspect).unwrap(),
        "\"SUSPECT\""
    );
    assert_eq!(
        serde_json::to_string(&Status::Unaccepted).unwrap(),
        "\"UNACCEPTED\""
    );
    assert_eq!(
        serde_json::to_string(&Status::Provisional).unwrap(),
        "\"PROVISIONAL\""
    );
    assert_eq!(Status::Provisional.to_string(), "PROVISIONAL");
}
