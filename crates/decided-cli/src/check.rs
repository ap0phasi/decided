//! `wiki check` orchestration and explicit acceptance support.
//!
//! The runner loads and validates the wiki graph, computes current acceptance
//! locks, executes every named `sql check` and `sql ready` block through the
//! locked DuckDB sandbox, computes decision statuses, enforces draft/release
//! mode, and appends every query result to the DuckDB ledger.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use decided::artifact::{artifact_lock_path, ArtifactError, ArtifactLockFile, ArtifactResult};
use decided::db::{
    CheckFailure, CheckOutcome, DbError, DuckDbExecutor, QueryParams, ReadyOutcome, SandboxConfig,
    SqlValue,
};
use decided::graph::{
    validate_call_sites_with_decisions_and_data_flow, CallSite, Graph, GraphErrors,
};
use decided::ledger::{
    compute_data_snapshot, current_utc_timestamp, new_run_id, Ledger, LedgerError, LedgerRow,
};
use decided::lock::{
    default_lock_path, AcceptanceLock, AcceptanceMetadata, LockFile, LockFileError,
    DEFAULT_LOCK_FILE_NAME,
};
use decided::manifest::{Manifest, ManifestError};
use decided::proof::{proof_lock_path, ProofError, ProofLockFile, ProofResult};
use decided::scan::{scan_roots_with_wiki, ScanError, SourceScan};
use decided::status::{
    enforce_build_mode, BuildMode, DecisionStatusInput, Status, StatusError, StatusGraph,
};
use decided::wiki::{SqlBlockKind, Wiki, WikiError};
use serde::{Deserialize, Serialize};

/// Configuration for one `wiki check` run.
#[derive(Clone, Debug)]
pub struct CheckOptions {
    /// Directory containing Markdown wiki notes.
    pub wiki_dir: PathBuf,
    /// Path to the source declarations (`sources.sql`).
    pub sources: PathBuf,
    /// Path to the append-only DuckDB ledger database.
    pub ledger: PathBuf,
    /// Path to the JSON acceptance lock file.
    pub lock_file: PathBuf,
    /// Path to the JSON proof lock file (defaults beside `lock_file`; only
    /// `wiki prove` writes it, `wiki check` only reads it).
    pub proof_lock_file: PathBuf,
    /// Path to the JSON artifact lock file (defaults beside `lock_file`; only
    /// `wiki artifact record` writes it, `wiki check` only reads it).
    pub artifact_lock_file: PathBuf,
    /// Repository/root directory used to resolve source paths.
    pub root: PathBuf,
    /// Build mode (`draft` by default, or `release`).
    pub mode: BuildMode,
    /// Whether to render JSON instead of human-readable text.
    pub json: bool,
    /// Code/manifest values available to SQL parameters and lock hashing.
    pub values: QueryParams,
    /// Explicit set of provisional/open note IDs. When `None`, notes with a
    /// `sql ready=` block or an `open!` scan site are treated as provisional.
    pub provisional_ids: Option<BTreeSet<String>>,
    /// Optional explicit decision note IDs checked for exactly one `decided!`.
    pub decision_ids: Option<BTreeSet<String>>,
    /// Optional code call sites supplied by source scanning.
    pub call_sites: Vec<CallSite>,
    /// Rust source roots scanned on every check run (defaults to `root`).
    pub source_roots: Vec<PathBuf>,
    /// Whether to run the fresh Rust source scan (default true).
    pub scan_sources: bool,
    /// Optional override for the current git commit.
    pub git_commit: Option<String>,
    /// Optional override for the data snapshot identifier.
    pub data_snapshot: Option<String>,
    /// Optional `$as_of` value; defaults to the current run timestamp.
    pub as_of: Option<String>,
    /// Optional fixed run timestamp.
    pub run_timestamp: Option<String>,
    /// Optional fixed run ID.
    pub run_id: Option<String>,
}

impl Default for CheckOptions {
    fn default() -> Self {
        let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let lock_file = default_lock_path();
        let proof_lock_file = proof_lock_path(&lock_file);
        let artifact_lock_file = artifact_lock_path(&lock_file);
        Self {
            wiki_dir: PathBuf::from("wiki"),
            sources: PathBuf::from("sources.sql"),
            ledger: decided::ledger::default_ledger_path(),
            lock_file,
            proof_lock_file,
            artifact_lock_file,
            root,
            mode: BuildMode::Draft,
            json: false,
            values: QueryParams::new(),
            provisional_ids: None,
            decision_ids: None,
            call_sites: Vec::new(),
            source_roots: Vec::new(),
            scan_sources: true,
            git_commit: None,
            data_snapshot: None,
            as_of: None,
            run_timestamp: None,
            run_id: None,
        }
    }
}

/// Derive the acceptance lock file path stored beside a configured ledger.
#[must_use]
pub fn derive_lock_file(ledger: &Path) -> PathBuf {
    ledger
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(DEFAULT_LOCK_FILE_NAME)
}

/// Derive the default proof lock file path beside an acceptance lock file.
#[must_use]
pub fn derive_proof_lock_file(acceptance_lock_file: &Path) -> PathBuf {
    proof_lock_path(acceptance_lock_file)
}

/// Derive the default artifact lock file path beside an acceptance lock file.
#[must_use]
pub fn derive_artifact_lock_file(acceptance_lock_file: &Path) -> PathBuf {
    artifact_lock_path(acceptance_lock_file)
}

/// Result of one named SQL query block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryReport {
    /// `check` or `ready`.
    pub kind: String,
    /// Block name from the note fence header.
    pub name: String,
    /// `PASS`, `FAIL`, `READY`, `WAITING`, or `ERROR`.
    pub status: String,
    /// Optional diagnostic detail.
    pub detail: Option<String>,
}

/// Proof freshness result for one `proof check=` block on a note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofReport {
    /// Proof check name from the note fence header.
    pub name: String,
    /// Freshness result computed from stored proof locks without execution.
    pub result: ProofResult,
    /// Optional freshness or stored-run diagnostic detail.
    pub detail: Option<String>,
}

/// Artifact freshness result for one `artifact name=` block on a note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactReport {
    /// Artifact name from the note fence header.
    pub name: String,
    /// Freshness result computed from stored artifact locks without execution.
    pub result: ArtifactResult,
    /// Optional freshness or source-error diagnostic detail.
    pub detail: Option<String>,
}

/// Computed status, query results, and proof freshness for one note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteCheckReport {
    /// Note ID.
    pub note_id: String,
    /// Computed decision status.
    pub status: Status,
    /// Query results in source order.
    pub queries: Vec<QueryReport>,
    /// Proof freshness results in source order.
    #[serde(default)]
    pub proofs: Vec<ProofReport>,
    /// Artifact freshness results in source order.
    #[serde(default)]
    pub artifacts: Vec<ArtifactReport>,
}

/// Stable machine-readable report returned by `wiki check`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    /// Command name.
    pub command: String,
    /// Build mode used for this run.
    pub mode: BuildMode,
    /// Wiki directory.
    pub wiki_dir: String,
    /// Source declarations path.
    pub sources: String,
    /// Ledger database path.
    pub ledger: String,
    /// Acceptance lock file path.
    pub lock_file: String,
    /// Run timestamp used in the ledger.
    pub run_timestamp: String,
    /// Unique run identifier used in the ledger.
    pub run_id: String,
    /// Git commit recorded with every ledger row.
    pub git_commit: String,
    /// Data snapshot identifier recorded with every ledger row.
    pub data_snapshot: String,
    /// Per-note status and query results, sorted by note ID.
    pub notes: Vec<NoteCheckReport>,
    /// Flat status map, sorted by note ID.
    pub statuses: BTreeMap<String, Status>,
    /// Directly open/provisional decision note IDs, sorted.
    #[serde(default)]
    pub open_decisions: Vec<String>,
    /// Provisional decisions rejected by release mode.
    pub release_rejected: Vec<String>,
    /// Number of `sql check` blocks that failed.
    pub check_failures: usize,
    /// Number of proof blocks whose freshness result is `PASS`.
    #[serde(default)]
    pub proved: usize,
    /// Number of proof blocks whose freshness result is `FAIL`.
    #[serde(default)]
    pub failed: usize,
    /// Number of proof blocks whose freshness result is `STALE`.
    #[serde(default)]
    pub stale: usize,
    /// Number of proof blocks whose freshness result is `MISSING`.
    #[serde(default)]
    pub missing: usize,
    /// Number of artifact blocks reported in total.
    #[serde(default)]
    pub artifacts: usize,
    /// Number of artifact blocks whose freshness result is `CURRENT`.
    #[serde(default)]
    pub artifacts_current: usize,
    /// Number of artifact blocks whose freshness result is `STALE`.
    #[serde(default)]
    pub artifacts_stale: usize,
    /// Number of artifact blocks whose freshness result is `UNRECORDED`.
    #[serde(default)]
    pub artifacts_unrecorded: usize,
}

impl CheckReport {
    /// Exit code convention: 1 when any check failed or release rejected a
    /// provisional decision, otherwise 0.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        if self.check_failures > 0
            || self.failed > 0
            || self.stale > 0
            || self.missing > 0
            || !self.release_rejected.is_empty()
        {
            1
        } else {
            0
        }
    }

    /// Render the report as stable pretty JSON.
    pub fn render_json(&self) -> Result<String, serde_json::Error> {
        let mut output = serde_json::to_string_pretty(self)?;
        output.push('\n');
        Ok(output)
    }

    /// Render a deterministic human-readable report.
    #[must_use]
    pub fn render_human(&self) -> String {
        let mut output = String::new();
        let mode = match self.mode {
            BuildMode::Draft => "draft",
            BuildMode::Release => "release",
        };
        let _ = writeln!(&mut output, "wiki check ({mode})");
        let _ = writeln!(&mut output, "wiki_dir: {}", self.wiki_dir);
        let _ = writeln!(&mut output, "sources: {}", self.sources);
        let _ = writeln!(&mut output, "ledger: {}", self.ledger);
        let _ = writeln!(&mut output, "lock_file: {}", self.lock_file);
        let _ = writeln!(&mut output, "run_timestamp: {}", self.run_timestamp);
        let _ = writeln!(&mut output, "run_id: {}", self.run_id);
        let _ = writeln!(&mut output, "git_commit: {}", self.git_commit);
        let _ = writeln!(&mut output, "data_snapshot: {}", self.data_snapshot);
        if !self.open_decisions.is_empty() {
            let _ = writeln!(
                &mut output,
                "open_decisions: {}",
                self.open_decisions.join(", ")
            );
        }
        for note in &self.notes {
            let _ = writeln!(&mut output, "note {} {}", note.note_id, note.status);
            for query in &note.queries {
                match &query.detail {
                    Some(detail) => {
                        let _ = writeln!(
                            &mut output,
                            "  {} {}: {} ({detail})",
                            query.kind, query.name, query.status
                        );
                    }
                    None => {
                        let _ = writeln!(
                            &mut output,
                            "  {} {}: {}",
                            query.kind, query.name, query.status
                        );
                    }
                }
            }
            for proof in &note.proofs {
                match &proof.detail {
                    Some(detail) if !detail.is_empty() => {
                        let _ = writeln!(
                            &mut output,
                            "  proof {}: {} ({detail})",
                            proof.name, proof.result
                        );
                    }
                    _ => {
                        let _ = writeln!(&mut output, "  proof {}: {}", proof.name, proof.result);
                    }
                }
            }
            for artifact in &note.artifacts {
                match &artifact.detail {
                    Some(detail) if !detail.is_empty() => {
                        let _ = writeln!(
                            &mut output,
                            "  artifact {}: {} ({detail})",
                            artifact.name, artifact.result
                        );
                    }
                    _ => {
                        let _ = writeln!(
                            &mut output,
                            "  artifact {}: {}",
                            artifact.name, artifact.result
                        );
                    }
                }
            }
        }
        let total_queries: usize = self.notes.iter().map(|note| note.queries.len()).sum();
        let _ = writeln!(
            &mut output,
            "summary: notes={} queries={} check_failures={} release_rejected={} proved={} failed={} stale={} missing={} artifacts={} artifacts_current={} artifacts_stale={} artifacts_unrecorded={}",
            self.notes.len(),
            total_queries,
            self.check_failures,
            self.release_rejected.len(),
            self.proved,
            self.failed,
            self.stale,
            self.missing,
            self.artifacts,
            self.artifacts_current,
            self.artifacts_stale,
            self.artifacts_unrecorded
        );
        if !self.release_rejected.is_empty() {
            let _ = writeln!(
                &mut output,
                "release rejected provisional decisions: {}",
                self.release_rejected.join(", ")
            );
        }
        output
    }
}

/// Errors produced while preparing or running `wiki check` or `wiki accept`.
#[derive(Debug)]
pub enum CheckError {
    /// Wiki parse/load error.
    Wiki(WikiError),
    /// Graph validation error.
    Graph(GraphErrors),
    /// DuckDB sandbox error.
    Db(DbError),
    /// Ledger persistence error.
    Ledger(LedgerError),
    /// Acceptance lock file error.
    Lock(LockFileError),
    /// Proof lock file or proof freshness error.
    Proof(ProofError),
    /// Artifact lock file or artifact freshness error.
    Artifact(ArtifactError),
    /// Status computation error.
    Status(StatusError),
    /// Requested note ID is not in the wiki.
    UnknownNote(String),
    /// JSON rendering error.
    Json(serde_json::Error),
    /// Rust source scan error.
    Scan(ScanError),
    /// Manifest value conversion error.
    Manifest(ManifestError),
    /// A manifest value is outside its unit's scanned admissible range.
    AdmissibleRange {
        /// Manifest note ID.
        note_id: String,
        /// Unit type name.
        unit: String,
        /// Manifest numeric value.
        value: f64,
        /// Inclusive lower bound.
        min: f64,
        /// Inclusive upper bound.
        max: f64,
    },
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wiki(error) => write!(f, "{error}"),
            Self::Graph(error) => write!(f, "{error}"),
            Self::Db(error) => write!(f, "{error}"),
            Self::Ledger(error) => write!(f, "{error}"),
            Self::Lock(error) => write!(f, "{error}"),
            Self::Proof(error) => write!(f, "{error}"),
            Self::Artifact(error) => write!(f, "{error}"),
            Self::Status(error) => write!(f, "{error}"),
            Self::UnknownNote(id) => write!(f, "unknown wiki note `{id}`"),
            Self::Json(error) => write!(f, "JSON error: {error}"),
            Self::Scan(error) => write!(f, "{error}"),
            Self::Manifest(error) => write!(f, "{error}"),
            Self::AdmissibleRange {
                note_id,
                unit,
                value,
                min,
                max,
            } => write!(
                f,
                "note `{note_id}` value {value} {unit} is outside admissible range [{min}, {max}]"
            ),
        }
    }
}

impl std::error::Error for CheckError {}

impl From<WikiError> for CheckError {
    fn from(value: WikiError) -> Self {
        Self::Wiki(value)
    }
}

impl From<GraphErrors> for CheckError {
    fn from(value: GraphErrors) -> Self {
        Self::Graph(value)
    }
}

impl From<DbError> for CheckError {
    fn from(value: DbError) -> Self {
        Self::Db(value)
    }
}

impl From<LedgerError> for CheckError {
    fn from(value: LedgerError) -> Self {
        Self::Ledger(value)
    }
}

impl From<LockFileError> for CheckError {
    fn from(value: LockFileError) -> Self {
        Self::Lock(value)
    }
}

impl From<ProofError> for CheckError {
    fn from(value: ProofError) -> Self {
        Self::Proof(value)
    }
}

impl From<ArtifactError> for CheckError {
    fn from(value: ArtifactError) -> Self {
        Self::Artifact(value)
    }
}

impl From<StatusError> for CheckError {
    fn from(value: StatusError) -> Self {
        Self::Status(value)
    }
}

impl From<serde_json::Error> for CheckError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<ScanError> for CheckError {
    fn from(value: ScanError) -> Self {
        Self::Scan(value)
    }
}

impl From<ManifestError> for CheckError {
    fn from(value: ManifestError) -> Self {
        Self::Manifest(value)
    }
}

fn run_source_scan(
    source_roots: &[PathBuf],
    fallback_root: &Path,
    wiki_dir: &Path,
    enabled: bool,
) -> Result<SourceScan, CheckError> {
    if !enabled {
        return Ok(SourceScan::default());
    }
    let roots: Vec<PathBuf> = if source_roots.is_empty() {
        vec![fallback_root.to_path_buf()]
    } else {
        source_roots.to_vec()
    };
    Ok(scan_roots_with_wiki(roots, Some(wiki_dir))?)
}

fn merge_manifest_values(
    manifest: &Manifest,
    base: &QueryParams,
) -> Result<QueryParams, CheckError> {
    let mut params = manifest.to_query_params()?;
    for (id, value) in base.iter() {
        params.insert_value(id.to_string(), value.clone());
    }
    if let Some(as_of) = base.as_of() {
        params.set_as_of(as_of);
    }
    Ok(params)
}

fn validate_admissible_ranges(manifest: &Manifest) -> Result<(), CheckError> {
    for entry in &manifest.entries {
        if entry.kind == "derive" {
            continue;
        }
        let Some(unit) = entry.unit.as_deref() else {
            continue;
        };
        let Some(value) = entry.value.as_f64() else {
            continue;
        };
        let Some(range) = manifest
            .admissible_ranges
            .iter()
            .find(|range| range.unit == unit)
        else {
            continue;
        };
        if value < range.min || value > range.max {
            return Err(CheckError::AdmissibleRange {
                note_id: entry.id.clone(),
                unit: unit.to_string(),
                value,
                min: range.min,
                max: range.max,
            });
        }
    }
    Ok(())
}

fn build_graph_with_scan(
    wiki: &Wiki,
    scan: &SourceScan,
    extra_call_sites: &[CallSite],
    decision_ids: &Option<BTreeSet<String>>,
) -> Result<Graph, GraphErrors> {
    let mut sites: Vec<CallSite> = scan.call_sites.clone();
    let mut seen: BTreeSet<CallSite> = sites.iter().cloned().collect();
    for site in extra_call_sites {
        if seen.insert(site.clone()) {
            sites.push(site.clone());
        }
    }
    sites.sort();
    match decision_ids {
        Some(ids) => validate_call_sites_with_decisions_and_data_flow(
            wiki,
            &sites,
            &scan.data_flow_edges,
            ids.iter().map(String::as_str),
        ),
        None => Graph::from_wiki_with_call_sites_and_data_flow(wiki, &sites, &scan.data_flow_edges),
    }
}

fn proof_root_for_check(wiki_dir: &Path, fallback_root: &Path) -> PathBuf {
    match wiki_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() && parent != Path::new(".") => {
            if parent.is_absolute() || wiki_dir.exists() {
                parent.to_path_buf()
            } else {
                fallback_root.join(parent)
            }
        }
        _ => fallback_root.to_path_buf(),
    }
}

/// Run `wiki check` with explicit options.
pub fn execute_check(options: &CheckOptions) -> Result<CheckReport, CheckError> {
    let wiki = Wiki::load_dir(&options.wiki_dir)?;
    let scan = run_source_scan(
        &options.source_roots,
        &options.root,
        &options.wiki_dir,
        options.scan_sources,
    )?;
    let graph = build_graph_with_scan(&wiki, &scan, &options.call_sites, &options.decision_ids)?;
    let manifest = Manifest::from_scan(&scan);
    validate_admissible_ranges(&manifest)?;
    let merged_values = merge_manifest_values(&manifest, &options.values)?;

    let current_locks = compute_current_locks(&wiki, &graph, &merged_values);
    let lock_file = LockFile::load_or_default(&options.lock_file)?;
    let proof_lock_file = ProofLockFile::load_or_default(&options.proof_lock_file)?;
    let artifact_lock_file = ArtifactLockFile::load_or_default(&options.artifact_lock_file)?;
    let proof_root = proof_root_for_check(&options.wiki_dir, &options.root);

    let run_timestamp = options
        .run_timestamp
        .clone()
        .unwrap_or_else(current_utc_timestamp);
    let as_of = options
        .as_of
        .clone()
        .or_else(|| options.values.as_of().map(str::to_owned))
        .unwrap_or_else(|| run_timestamp.clone());
    let mut query_params = merged_values;
    query_params.set_as_of(as_of);
    let run_id = options
        .run_id
        .clone()
        .unwrap_or_else(|| new_run_id(&run_timestamp));
    let git_commit = options
        .git_commit
        .clone()
        .unwrap_or_else(|| detect_git_commit(&options.root));
    let data_snapshot = options
        .data_snapshot
        .clone()
        .unwrap_or_else(|| compute_data_snapshot(Some(&options.sources), &options.root));

    let executor = DuckDbExecutor::open(
        SandboxConfig::new()
            .with_sources(&options.sources)
            .with_root(&options.root),
    )?;

    let provisional_ids: BTreeSet<String> = match &options.provisional_ids {
        Some(ids) => ids.clone(),
        None => {
            let mut ids = scan.open_note_ids();
            ids.extend(
                wiki.notes
                    .values()
                    .filter(|note| note.ready_blocks().next().is_some())
                    .map(|note| note.id.clone()),
            );
            ids
        }
    };

    let open_decisions: Vec<String> = provisional_ids.iter().cloned().collect();
    let mut queries_by_note: BTreeMap<String, Vec<QueryReport>> = BTreeMap::new();
    let mut proofs_by_note: BTreeMap<String, Vec<ProofReport>> = BTreeMap::new();
    let mut artifacts_by_note: BTreeMap<String, Vec<ArtifactReport>> = BTreeMap::new();
    let mut check_failed: BTreeSet<String> = BTreeSet::new();
    let mut proof_failed: BTreeSet<String> = BTreeSet::new();
    let mut check_failures = 0usize;
    let mut proved = 0usize;
    let mut failed = 0usize;
    let mut stale = 0usize;
    let mut missing = 0usize;
    let mut artifacts = 0usize;
    let mut artifacts_current = 0usize;
    let mut artifacts_stale = 0usize;
    let mut artifacts_unrecorded = 0usize;

    for (note_id, note) in &wiki.notes {
        let mut queries = Vec::new();
        for block in &note.sql_blocks {
            let (status, detail) = match block.kind {
                SqlBlockKind::Check => match executor.run_check(&block.sql, &query_params) {
                    CheckOutcome::Pass => ("PASS".to_string(), None),
                    CheckOutcome::Fail { failure } => {
                        check_failed.insert(note_id.clone());
                        check_failures += 1;
                        let detail = match failure {
                            CheckFailure::ReturnedRows { row_count } => {
                                format!("returned {row_count} row(s)")
                            }
                            CheckFailure::QueryError { message } => {
                                format!("query error: {message}")
                            }
                        };
                        ("FAIL".to_string(), Some(detail))
                    }
                },
                SqlBlockKind::Ready => match executor.run_ready(&block.sql, &query_params) {
                    ReadyOutcome::Ready { row_count } => (
                        "READY".to_string(),
                        Some(format!("returned {row_count} row(s)")),
                    ),
                    ReadyOutcome::Waiting => ("WAITING".to_string(), None),
                    ReadyOutcome::Error { message } => {
                        ("ERROR".to_string(), Some(format!("query error: {message}")))
                    }
                },
            };
            queries.push(QueryReport {
                kind: block.kind.as_str().to_string(),
                name: block.name.clone(),
                status,
                detail,
            });
        }
        queries_by_note.insert(note_id.clone(), queries);

        let mut proofs = Vec::new();
        for block in &note.proof_blocks {
            let (result, detail) =
                proof_lock_file.freshness_with_detail(note_id, block, &proof_root);
            match result {
                ProofResult::Pass => proved += 1,
                ProofResult::Fail => {
                    failed += 1;
                    proof_failed.insert(note_id.clone());
                }
                ProofResult::Stale => {
                    stale += 1;
                    proof_failed.insert(note_id.clone());
                }
                ProofResult::Missing => {
                    missing += 1;
                    proof_failed.insert(note_id.clone());
                }
            }
            proofs.push(ProofReport {
                name: block.name.clone(),
                result,
                detail,
            });
        }
        proofs_by_note.insert(note_id.clone(), proofs);

        let mut artifact_reports = Vec::new();
        for block in &note.artifacts {
            let (result, detail) =
                artifact_lock_file.freshness_with_detail(note_id, block, &note.source, &proof_root);
            artifacts += 1;
            match result {
                ArtifactResult::Current => artifacts_current += 1,
                ArtifactResult::Stale => artifacts_stale += 1,
                ArtifactResult::Unrecorded => artifacts_unrecorded += 1,
            }
            artifact_reports.push(ArtifactReport {
                name: block.name.clone(),
                result,
                detail,
            });
        }
        artifacts_by_note.insert(note_id.clone(), artifact_reports);
    }

    let mut status_graph = StatusGraph::new();
    for note_id in wiki.notes.keys() {
        let mut dependencies: Vec<String> = graph
            .justification_dependencies(note_id)
            .into_iter()
            .map(str::to_owned)
            .collect();
        for dependency in graph.data_flow_dependencies(note_id) {
            let dependency = dependency.to_owned();
            if !dependencies.contains(&dependency) {
                dependencies.push(dependency);
            }
        }
        let accepted = lock_file.record(note_id).map(|record| record.lock.clone());
        let input = DecisionStatusInput::new(current_locks[note_id].clone(), accepted)
            .with_proof_failed(proof_failed.contains(note_id))
            .with_provisional(provisional_ids.contains(note_id))
            .with_check_failed(check_failed.contains(note_id))
            .with_dependencies(dependencies);
        status_graph.insert(note_id.clone(), input);
    }
    let statuses = status_graph.compute_all()?;
    let release_rejected = match enforce_build_mode(options.mode, &statuses) {
        Ok(()) => Vec::new(),
        Err(error) => error.decisions,
    };

    let mut notes = Vec::new();
    let mut ledger_rows = Vec::new();
    for note_id in wiki.notes.keys() {
        let queries = queries_by_note.remove(note_id).unwrap_or_default();
        let proofs = proofs_by_note.remove(note_id).unwrap_or_default();
        let artifacts = artifacts_by_note.remove(note_id).unwrap_or_default();
        let status = statuses.get(note_id).copied().unwrap_or(Status::Unaccepted);
        for query in &queries {
            ledger_rows.push(LedgerRow {
                run_timestamp: run_timestamp.clone(),
                run_id: run_id.clone(),
                note_id: note_id.clone(),
                check_id: query.name.clone(),
                query_kind: query.kind.clone(),
                result_status: query.status.clone(),
                detail: query.detail.clone(),
                decision_status: Some(status.as_str().to_string()),
                git_commit: git_commit.clone(),
                data_snapshot: data_snapshot.clone(),
            });
        }
        notes.push(NoteCheckReport {
            note_id: note_id.clone(),
            status,
            queries,
            proofs,
            artifacts,
        });
    }

    Ledger::new(&options.ledger).append_rows(&ledger_rows)?;

    Ok(CheckReport {
        command: "check".to_string(),
        mode: options.mode,
        wiki_dir: options.wiki_dir.display().to_string(),
        sources: options.sources.display().to_string(),
        ledger: options.ledger.display().to_string(),
        lock_file: options.lock_file.display().to_string(),
        run_timestamp,
        run_id,
        git_commit,
        data_snapshot,
        notes,
        statuses,
        open_decisions,
        release_rejected,
        check_failures,
        proved,
        failed,
        stale,
        missing,
        artifacts,
        artifacts_current,
        artifacts_stale,
        artifacts_unrecorded,
    })
}

/// Options for `wiki accept <id>`.
#[derive(Clone, Debug)]
pub struct AcceptOptions {
    /// Note ID to accept.
    pub note_id: String,
    /// Directory containing Markdown wiki notes.
    pub wiki_dir: PathBuf,
    /// Acceptance lock file path.
    pub lock_file: PathBuf,
    /// Repository/root directory.
    pub root: PathBuf,
    /// Code/manifest values available to lock hashing.
    pub values: QueryParams,
    /// Rust source roots scanned on every accept run (defaults to `root`).
    pub source_roots: Vec<PathBuf>,
    /// Whether to run the fresh Rust source scan (default true).
    pub scan_sources: bool,
    /// Whether to render JSON.
    pub json: bool,
}

/// Result of an explicit acceptance operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptReport {
    /// Accepted note ID.
    pub note_id: String,
    /// Stored acceptance lock.
    pub lock: AcceptanceLock,
    /// Lock file written.
    pub lock_file: String,
    /// Acceptance timestamp.
    pub accepted_at: String,
    /// Acceptance identity.
    pub accepted_by: String,
}

impl AcceptReport {
    /// Render the report as stable pretty JSON.
    pub fn render_json(&self) -> Result<String, serde_json::Error> {
        let mut output = serde_json::to_string_pretty(self)?;
        output.push('\n');
        Ok(output)
    }

    /// Render a deterministic human-readable report.
    #[must_use]
    pub fn render_human(&self) -> String {
        format!(
            "accepted {} {}\nlock_file: {}\naccepted_at: {}\naccepted_by: {}\n",
            self.note_id, self.lock.hash, self.lock_file, self.accepted_at, self.accepted_by
        )
    }
}

/// Explicitly accept one wiki note, recording its current lock in the JSON lock
/// file. This is the only acceptance write path; closing Beads items never
/// calls this automatically.
pub fn execute_accept(options: &AcceptOptions) -> Result<AcceptReport, CheckError> {
    let wiki = Wiki::load_dir(&options.wiki_dir)?;
    let note_id = options.note_id.clone();
    if !wiki.contains(&note_id) {
        return Err(CheckError::UnknownNote(note_id));
    }
    let scan = run_source_scan(
        &options.source_roots,
        &options.root,
        &options.wiki_dir,
        options.scan_sources,
    )?;
    let graph = build_graph_with_scan(&wiki, &scan, &[], &None)?;
    let manifest = Manifest::from_scan(&scan);
    let values = merge_manifest_values(&manifest, &options.values)?;
    let current_locks = compute_current_locks(&wiki, &graph, &values);
    let lock = current_locks
        .get(&note_id)
        .cloned()
        .ok_or_else(|| CheckError::UnknownNote(note_id.clone()))?;
    let mut lock_file = LockFile::load_or_default(&options.lock_file)?;
    let accepted_at = current_utc_timestamp();
    let accepted_by = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "wiki accept".to_string());
    lock_file.accept(
        note_id.clone(),
        lock.clone(),
        AcceptanceMetadata {
            accepted_at: Some(accepted_at.clone()),
            accepted_by: Some(accepted_by.clone()),
        },
    );
    lock_file.save(&options.lock_file)?;
    Ok(AcceptReport {
        note_id,
        lock,
        lock_file: options.lock_file.display().to_string(),
        accepted_at,
        accepted_by,
    })
}

/// Compute current locks for every note, recursively hashing each note's
/// justification and data-flow dependencies' current lock hashes.
#[must_use]
pub fn compute_current_locks(
    wiki: &Wiki,
    graph: &Graph,
    values: &QueryParams,
) -> BTreeMap<String, AcceptanceLock> {
    let mut memo = BTreeMap::new();
    for note_id in wiki.notes.keys() {
        let mut visiting = Vec::new();
        compute_lock_recursive(note_id, wiki, graph, values, &mut memo, &mut visiting);
    }
    memo
}

fn compute_lock_recursive(
    note_id: &str,
    wiki: &Wiki,
    graph: &Graph,
    values: &QueryParams,
    memo: &mut BTreeMap<String, AcceptanceLock>,
    visiting: &mut Vec<String>,
) -> Option<AcceptanceLock> {
    if let Some(lock) = memo.get(note_id) {
        return Some(lock.clone());
    }
    if visiting.iter().any(|entry| entry == note_id) {
        return None;
    }
    let note = wiki.get(note_id)?;
    visiting.push(note_id.to_string());
    let mut dependencies: Vec<String> = graph
        .justification_dependencies(note_id)
        .into_iter()
        .chain(graph.data_flow_dependencies(note_id))
        .map(str::to_owned)
        .collect();
    dependencies.sort();
    dependencies.dedup();

    let mut dependency_hashes = BTreeMap::new();
    for dependency in dependencies {
        if dependency == note_id {
            continue;
        }
        if let Some(lock) = compute_lock_recursive(&dependency, wiki, graph, values, memo, visiting)
        {
            dependency_hashes.insert(dependency, lock.hash);
        }
    }
    visiting.pop();
    let code_value = values
        .value(note_id)
        .map(canonical_code_value)
        .unwrap_or_default();
    let lock = AcceptanceLock::compute(&note.source, &code_value, dependency_hashes);
    memo.insert(note_id.to_string(), lock.clone());
    Some(lock)
}

fn canonical_code_value(value: &SqlValue) -> String {
    match value {
        SqlValue::Null => "NULL".to_string(),
        SqlValue::Bool(value) => value.to_string(),
        SqlValue::Integer(value) => value.to_string(),
        SqlValue::Float(value) => format!("{value:?}"),
        SqlValue::Text(value) => format!("{value:?}"),
        SqlValue::Other(value) => value.clone(),
    }
}

/// Detect the current git commit for `root`, falling back to `HEAD` lookup in
/// the process working directory and then `unknown`.
#[must_use]
pub fn detect_git_commit(root: &Path) -> String {
    for dir in [Some(root), std::env::current_dir().ok().as_deref()]
        .into_iter()
        .flatten()
    {
        if let Ok(output) = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "HEAD"])
            .output()
        {
            if output.status.success() {
                let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !commit.is_empty() {
                    return commit;
                }
            }
        }
    }
    "unknown".to_string()
}
