use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use decided::graph::{
    validate_call_sites_with_decisions, CallSite, EdgeKind, Graph, GraphError, MacroKind,
};
use decided::wiki::{parse_note, SqlBlockKind, Wiki};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TempWikiDir {
    path: PathBuf,
}

impl TempWikiDir {
    fn new() -> Self {
        let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("decided-wiki-test-{}-{serial}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp wiki directory");
        Self { path }
    }

    fn write(&self, name: &str, contents: &str) {
        fs::write(self.path.join(name), contents).expect("write temp note");
    }
}

impl Drop for TempWikiDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn loads_note_ids_from_filenames_and_parses_full_syntax() {
    let dir = TempWikiDir::new();
    dir.write(
        "imu_sample_rate.md",
        "# IMU sample rate\n\nThe IMU samples at 1 kHz. See [the datasheet](evidence/imu.pdf).\n\n```sql check=rate-holds\nSELECT median(dt_us) FROM imu\nWHERE ts > $as_of::TIMESTAMP - INTERVAL 7 DAY\nHAVING count(*) = 0 OR median(dt_us) NOT BETWEEN 990 AND 1010\n```\n",
    );
    dir.write(
        "imu_cutoff.md",
        "I'd rather accept some noise than add lag, so {{imu_cutoff}}.\nRests on ![[imu_sample_rate]]. Related: [[overload_drop_oldest]].\n\n```sql check=below-nyquist\nSELECT $imu_cutoff AS cutoff WHERE $imu_cutoff >= 500\n```\n\n```sql check=noise-tolerable\nSELECT quantile_cont(noise_rms, 0.99) AS p99 FROM imu\nWHERE ts > $as_of::TIMESTAMP - INTERVAL 30 DAY\nHAVING count(*) = 0 OR p99 >= 0.05\n```\n",
    );
    dir.write("overload_drop_oldest.md", "A fresh sample is worth more.\n");
    dir.write("notes.txt", "not a note\n");

    let wiki = Wiki::load_dir(&dir.path).expect("wiki should load");
    let ids: Vec<&str> = wiki.ids().collect();
    assert_eq!(
        ids,
        vec!["imu_cutoff", "imu_sample_rate", "overload_drop_oldest"]
    );

    let cutoff = wiki.get("imu_cutoff").expect("cutoff note");
    assert_eq!(cutoff.mentions[0].target, "overload_drop_oldest");
    assert_eq!(cutoff.justifications[0].target, "imu_sample_rate");
    assert_eq!(cutoff.substitutions[0].id, "imu_cutoff");
    assert_eq!(cutoff.sql_blocks.len(), 2);
    assert_eq!(cutoff.sql_blocks[0].kind, SqlBlockKind::Check);
    assert_eq!(cutoff.sql_blocks[0].name, "below-nyquist");
    assert_eq!(cutoff.sql_blocks[1].name, "noise-tolerable");
    let param_names: Vec<&str> = cutoff.sql_blocks[0]
        .parameters
        .iter()
        .map(|param| param.name.as_str())
        .collect();
    assert_eq!(param_names, vec!["imu_cutoff", "imu_cutoff"]);

    let sample_rate = wiki.get("imu_sample_rate").expect("sample rate note");
    assert!(sample_rate.sql_block("rate-holds").is_some());
    assert_eq!(
        sample_rate
            .check_block("rate-holds")
            .expect("rate check")
            .code_parameters()
            .count(),
        0
    );

    let graph = Graph::from_wiki(&wiki).expect("graph should validate");
    assert_eq!(graph.notes.len(), 3);
    assert!(graph.edges.iter().any(|edge| {
        edge.from == "imu_cutoff"
            && edge.to == "imu_sample_rate"
            && edge.kind == EdgeKind::Justification
    }));
}

#[test]
fn parses_ready_blocks_and_rejects_invalid_syntax_and_paths() {
    let note = parse_note(
        "contact_time",
        "Not decided. Needs inactivation results.\n\n```sql ready=pilot-results\nSELECT contact_min, min(log_inactivation) AS worst_case\nFROM pilot_runs GROUP BY contact_min\n```\n",
    )
    .expect("ready note");
    let ready = note.ready_block("pilot-results").expect("ready block");
    assert_eq!(ready.kind, SqlBlockKind::Ready);

    let invalid_cases = [
        ("bad-id", "x\n"),
        ("a", "value {{crate::setting}}\n"),
        ("a", "rests on ![[../secret]]\n"),
        ("a", "value {{imu_cutoff}} = 40\n"),
        ("a", "uses $imu_cutoff in prose\n"),
        ("a", "```sql check=bad\nUPDATE t SET x = 1\n```\n"),
        ("a", "```sql check=bad\nSELECT $path/to/file FROM t\n```\n"),
        ("a", "```sql check=bad\nSELECT 1; SELECT 2\n```\n"),
        ("a", "```sql check=bad\nSELECT 1\n"),
        (
            "a",
            "```sql check=bad\nSELECT 1\n```\n\n```sql check=bad\nSELECT 2\n```\n",
        ),
    ];
    for (id, source) in invalid_cases {
        let result = parse_note(id, source);
        assert!(
            result.is_err(),
            "expected invalid note to fail parsing: id={id:?}, source={source:?}"
        );
    }

    let dir = TempWikiDir::new();
    dir.write("not-a-note.md", "body\n");
    let error = Wiki::load_dir(&dir.path).unwrap_err();
    assert!(error.to_string().contains("invalid note ID"));
}

#[test]
fn graph_rejects_unknown_ids_and_justification_cycles() {
    let mut wiki = Wiki::new();
    wiki.notes.insert(
        "a".to_string(),
        parse_note(
            "a",
            "[[unknown_mention]] ![[b]] {{unknown_sub}}\n```sql check=c\nSELECT $unknown_param\n```\n",
        )
        .expect("note a"),
    );
    wiki.notes.insert(
        "b".to_string(),
        parse_note("b", "Rests on ![[a]].\n").expect("note b"),
    );

    let errors = Graph::from_wiki(&wiki).unwrap_err();
    assert_eq!(
        errors
            .errors()
            .iter()
            .filter(|error| matches!(error, GraphError::UnknownId { .. }))
            .count(),
        3
    );
    assert!(errors
        .to_string()
        .contains("justification cycle: a -> b -> a"));
}

#[test]
fn enforces_duplicate_and_required_decided_sites() {
    let mut wiki = Wiki::new();
    for id in ["a", "b", "c"] {
        wiki.notes.insert(
            id.to_string(),
            parse_note(id, "Decision note.\n").expect("decision note"),
        );
    }

    let duplicate_sites = vec![
        CallSite::decided("a", "src/lib.rs", 10),
        CallSite::decided("a", "src/lib.rs", 20),
        CallSite::decided("b", "src/lib.rs", 30),
        CallSite::open("c", "src/lib.rs", 40),
        CallSite::derive("c", "src/lib.rs", 50),
    ];

    let errors = Graph::from_wiki_with_call_sites(&wiki, &duplicate_sites).unwrap_err();
    let messages = errors.to_string();
    assert!(messages.contains("note `a` must have exactly one decided! site, found 2"));

    let errors =
        validate_call_sites_with_decisions(&wiki, &duplicate_sites, ["a", "b", "c"]).unwrap_err();
    let messages = errors.to_string();
    assert!(messages.contains("note `a` must have exactly one decided! site, found 2"));
    assert!(messages.contains("decision note `c` must have exactly one decided! site, found none"));

    let valid_sites = vec![
        CallSite::decided("a", "src/lib.rs", 10),
        CallSite::new("b", MacroKind::Decided, "src/lib.rs", 20),
    ];
    let graph =
        validate_call_sites_with_decisions(&wiki, &valid_sites, ["a", "b"]).expect("valid graph");
    assert_eq!(graph.call_sites.len(), 2);
}
