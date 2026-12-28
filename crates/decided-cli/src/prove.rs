//! `wiki prove` execution, proof lock refresh, and proof ledger appends.
//!
//! Proof commands are arbitrary shell commands declared in wiki `proof`
//! blocks. This module selects declarations, hashes their block plus source
//! inputs, runs each selected command from the root containing the wiki
//! directory, appends one row per run to `decided_proof_ledger`, and updates
//! `proof-locks.json` atomically with the latest results.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use decided::graph::Graph;
use decided::ledger::{current_utc_timestamp, new_run_id, Ledger, LedgerError, ProofLedgerRow};
use decided::proof::{
    compute_proof_input_hash, proof_lock_path, ProofError, ProofLockFile, ProofLockRecord,
    ProofResult,
};
use decided::wiki::{ProofBlock, Wiki, WikiError};
use serde::{Deserialize, Serialize};

use crate::check::detect_git_commit;

/// Maximum captured stdout/stderr detail length stored in records and reports.
pub const MAX_PROOF_DETAIL_BYTES: usize = 2048;

/// Marker recorded when proof inputs could not be hashed.
pub const UNAVAILABLE_INPUT_HASH: &str = "unavailable";

/// Configuration for one `wiki prove` invocation.
#[derive(Clone, Debug)]
pub struct ProveOptions {
    /// Directory containing Markdown wiki notes.
    pub wiki_dir: PathBuf,
    /// Path to the append-only DuckDB ledger database.
    pub ledger: PathBuf,
    /// Path to the JSON proof lock file.
    pub lock_file: PathBuf,
    /// Optional proof check names to run (deduplicated); empty runs all.
    pub check_names: Vec<String>,
    /// Whether to render JSON instead of human-readable text.
    pub json: bool,
    /// Optional fixed run timestamp (for tests/embedding).
    pub run_timestamp: Option<String>,
    /// Optional fixed run ID (for tests/embedding).
    pub run_id: Option<String>,
    /// Optional override for the detected git commit.
    pub git_commit: Option<String>,
}

impl Default for ProveOptions {
    fn default() -> Self {
        let ledger = decided::ledger::default_ledger_path();
        let acceptance_lock = PathBuf::from(decided::lock::DEFAULT_ARTIFACT_ROOT)
            .join(decided::lock::DEFAULT_LOCK_FILE_NAME);
        let lock_file = proof_lock_path(&acceptance_lock);
        Self {
            wiki_dir: PathBuf::from("wiki"),
            ledger,
            lock_file,
            check_names: Vec::new(),
            json: false,
            run_timestamp: None,
            run_id: None,
            git_commit: None,
        }
    }
}

/// One executed proof result in the `wiki prove` report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRunReport {
    /// Wiki note ID declaring the proof block.
    pub note_id: String,
    /// Proof check name.
    pub check_name: String,
    /// Component under proof.
    pub component: String,
    /// Proof harness entry point.
    pub harness: String,
    /// Command executed for this proof.
    pub command: String,
    /// Observed result (`PASS` or `FAIL`).
    pub result: ProofResult,
    /// Scheme-qualified input hash (or `unavailable` on input errors).
    pub input_hash: String,
    /// Elapsed command duration in milliseconds.
    pub duration_ms: u64,
    /// Optional bounded output/diagnostic detail.
    pub detail: Option<String>,
}

/// Stable machine-readable report returned by `wiki prove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProveReport {
    /// Command name (`prove`).
    pub command: String,
    /// Wiki directory used for loading proof blocks.
    pub wiki_dir: String,
    /// Execution root containing the wiki directory.
    pub root: String,
    /// Proof lock file updated by this run.
    pub lock_file: String,
    /// Ledger database receiving proof rows.
    pub ledger: String,
    /// Run timestamp shared by this invocation's proof rows.
    pub run_timestamp: String,
    /// Unique run identifier shared by this invocation's proof rows.
    pub run_id: String,
    /// Git commit recorded with every proof row/record.
    pub git_commit: String,
    /// Per-proof run results in deterministic order.
    pub proofs: Vec<ProofRunReport>,
    /// Number of selected proofs that passed.
    pub passed: usize,
    /// Number of selected proofs that failed or could not run/hash.
    pub failed: usize,
}

impl ProveReport {
    /// Exit code convention: 0 only when every selected proof passed.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        if self.failed == 0 {
            0
        } else {
            1
        }
    }

    /// Render the report as stable pretty JSON with a trailing newline.
    pub fn render_json(&self) -> Result<String, serde_json::Error> {
        let mut output = serde_json::to_string_pretty(self)?;
        output.push('\n');
        Ok(output)
    }

    /// Render a deterministic human-readable report.
    #[must_use]
    pub fn render_human(&self) -> String {
        use std::fmt::Write as _;
        let mut output = String::new();
        let _ = writeln!(&mut output, "wiki prove");
        let _ = writeln!(&mut output, "wiki_dir: {}", self.wiki_dir);
        let _ = writeln!(&mut output, "root: {}", self.root);
        let _ = writeln!(&mut output, "lock_file: {}", self.lock_file);
        let _ = writeln!(&mut output, "ledger: {}", self.ledger);
        let _ = writeln!(&mut output, "run_timestamp: {}", self.run_timestamp);
        let _ = writeln!(&mut output, "run_id: {}", self.run_id);
        let _ = writeln!(&mut output, "git_commit: {}", self.git_commit);
        for proof in &self.proofs {
            match &proof.detail {
                Some(detail) if !detail.is_empty() => {
                    let _ = writeln!(
                        &mut output,
                        "proof {} {}: {} ({} ms) ({detail})",
                        proof.note_id, proof.check_name, proof.result, proof.duration_ms
                    );
                }
                _ => {
                    let _ = writeln!(
                        &mut output,
                        "proof {} {}: {} ({} ms)",
                        proof.note_id, proof.check_name, proof.result, proof.duration_ms
                    );
                }
            }
        }
        let _ = writeln!(
            &mut output,
            "summary: selected={} passed={} failed={}",
            self.proofs.len(),
            self.passed,
            self.failed
        );
        output
    }
}

/// Errors produced while preparing or executing `wiki prove`.
#[derive(Debug)]
pub enum ProveError {
    /// Wiki parse/load error.
    Wiki(WikiError),
    /// Graph validation error.
    Graph(decided::graph::GraphErrors),
    /// Proof hashing or lock-file error.
    Proof(ProofError),
    /// Proof ledger persistence error.
    Ledger(LedgerError),
    /// A requested proof check name does not exist in the wiki.
    UnknownCheck(String),
    /// JSON rendering error.
    Json(serde_json::Error),
}

impl fmt::Display for ProveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wiki(error) => write!(f, "{error}"),
            Self::Graph(error) => write!(f, "{error}"),
            Self::Proof(error) => write!(f, "{error}"),
            Self::Ledger(error) => write!(f, "{error}"),
            Self::UnknownCheck(name) => write!(f, "unknown proof check `{name}`"),
            Self::Json(error) => write!(f, "JSON error: {error}"),
        }
    }
}

impl std::error::Error for ProveError {}

impl From<WikiError> for ProveError {
    fn from(value: WikiError) -> Self {
        Self::Wiki(value)
    }
}

impl From<decided::graph::GraphErrors> for ProveError {
    fn from(value: decided::graph::GraphErrors) -> Self {
        Self::Graph(value)
    }
}

impl From<ProofError> for ProveError {
    fn from(value: ProofError) -> Self {
        Self::Proof(value)
    }
}

impl From<LedgerError> for ProveError {
    fn from(value: LedgerError) -> Self {
        Self::Ledger(value)
    }
}

impl From<serde_json::Error> for ProveError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Return the root containing the configured wiki directory.
#[must_use]
pub fn proof_execution_root(wiki_dir: &Path) -> PathBuf {
    match wiki_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn select_proof_blocks(
    wiki: &Wiki,
    requested_names: &[String],
) -> Result<Vec<(String, ProofBlock)>, ProveError> {
    let mut all: Vec<(String, ProofBlock)> = Vec::new();
    for (note_id, note) in &wiki.notes {
        for block in &note.proof_blocks {
            all.push((note_id.clone(), block.clone()));
        }
    }
    all.sort_by(|left, right| {
        (&left.0, left.1.line, &left.1.name).cmp(&(&right.0, right.1.line, &right.1.name))
    });
    if requested_names.is_empty() {
        return Ok(all);
    }

    let mut seen_names = std::collections::BTreeSet::new();
    let mut selected = Vec::new();
    for name in requested_names {
        if !seen_names.insert(name.as_str()) {
            continue;
        }
        let mut matches: Vec<(String, ProofBlock)> = all
            .iter()
            .filter(|(_, block)| block.name.as_str() == name.as_str())
            .cloned()
            .collect();
        if matches.is_empty() {
            return Err(ProveError::UnknownCheck(name.clone()));
        }
        selected.append(&mut matches);
    }
    selected.sort_by(|left, right| {
        (&left.0, left.1.line, &left.1.name).cmp(&(&right.0, right.1.line, &right.1.name))
    });
    selected.dedup_by(|left, right| left.0 == right.0 && left.1.name == right.1.name);
    Ok(selected)
}

fn truncate_detail(text: String) -> String {
    if text.len() <= MAX_PROOF_DETAIL_BYTES {
        return text;
    }
    let mut end = MAX_PROOF_DETAIL_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...[truncated]", &text[..end])
}

fn capture_detail(output: &std::process::Output) -> Option<String> {
    let mut parts = Vec::new();
    if !output.status.success() {
        match output.status.code() {
            Some(code) => parts.push(format!("exit status: {code}")),
            None => parts.push("terminated by signal".to_string()),
        }
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stdout.trim().is_empty() {
        parts.push(format!("stdout:\n{}", stdout.trim_end()));
    }
    if !stderr.trim().is_empty() {
        parts.push(format!("stderr:\n{}", stderr.trim_end()));
    }
    if parts.is_empty() {
        None
    } else {
        Some(truncate_detail(parts.join("\n")))
    }
}

fn run_proof_command(block: &ProofBlock, root: &Path) -> (ProofResult, u64, Option<String>) {
    let started = Instant::now();
    let result = Command::new("sh")
        .arg("-c")
        .arg(&block.command)
        .current_dir(root)
        .output();
    let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    match result {
        Ok(output) => {
            let status = if output.status.success() {
                ProofResult::Pass
            } else {
                ProofResult::Fail
            };
            (status, duration_ms, capture_detail(&output))
        }
        Err(error) => (
            ProofResult::Fail,
            duration_ms,
            Some(truncate_detail(format!(
                "failed to execute proof command: {error}"
            ))),
        ),
    }
}

/// Execute one `wiki prove` run.
pub fn execute_prove(options: &ProveOptions) -> Result<ProveReport, ProveError> {
    let wiki = Wiki::load_dir(&options.wiki_dir)?;
    let _graph = Graph::from_wiki(&wiki)?;
    let selected = select_proof_blocks(&wiki, &options.check_names)?;
    let root = proof_execution_root(&options.wiki_dir);

    let run_timestamp = options
        .run_timestamp
        .clone()
        .unwrap_or_else(current_utc_timestamp);
    let run_id = options
        .run_id
        .clone()
        .unwrap_or_else(|| new_run_id(&run_timestamp));
    let git_commit = options
        .git_commit
        .clone()
        .unwrap_or_else(|| detect_git_commit(&root));

    let mut lock_file = ProofLockFile::load_or_default(&options.lock_file)?;
    let mut ledger_rows = Vec::new();
    let mut proofs = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;

    for (note_id, block) in &selected {
        let (input_hash, hash_error) = match compute_proof_input_hash(block, &root) {
            Ok(hash) => (hash, None),
            Err(error) => (UNAVAILABLE_INPUT_HASH.to_string(), Some(error)),
        };
        let (result, duration_ms, detail) = if let Some(error) = hash_error {
            (
                ProofResult::Fail,
                0u64,
                Some(truncate_detail(format!("proof input error: {error}"))),
            )
        } else {
            run_proof_command(block, &root)
        };
        if result == ProofResult::Pass {
            passed += 1;
        } else {
            failed += 1;
        }
        lock_file.insert_record(ProofLockRecord {
            note_id: note_id.clone(),
            check_name: block.name.clone(),
            component: block.component.clone(),
            harness: block.harness.clone(),
            command: block.command.clone(),
            result,
            input_hash: input_hash.clone(),
            run_id: run_id.clone(),
            run_timestamp: run_timestamp.clone(),
            git_commit: git_commit.clone(),
            duration_ms,
            detail: detail.clone(),
        });
        ledger_rows.push(ProofLedgerRow {
            run_timestamp: run_timestamp.clone(),
            run_id: run_id.clone(),
            note_id: note_id.clone(),
            check_name: block.name.clone(),
            harness: block.harness.clone(),
            component: block.component.clone(),
            command: block.command.clone(),
            result: result.as_str().to_string(),
            detail: detail.clone(),
            duration_ms,
            git_commit: git_commit.clone(),
            input_hashes: input_hash.clone(),
        });
        proofs.push(ProofRunReport {
            note_id: note_id.clone(),
            check_name: block.name.clone(),
            component: block.component.clone(),
            harness: block.harness.clone(),
            command: block.command.clone(),
            result,
            input_hash,
            duration_ms,
            detail,
        });
    }

    if !ledger_rows.is_empty() {
        Ledger::new(&options.ledger).append_proof_rows(&ledger_rows)?;
    }
    if !selected.is_empty() {
        lock_file.save_atomic(&options.lock_file)?;
    }

    Ok(ProveReport {
        command: "prove".to_string(),
        wiki_dir: options.wiki_dir.display().to_string(),
        root: root.display().to_string(),
        ledger: options.ledger.display().to_string(),
        lock_file: options.lock_file.display().to_string(),
        run_timestamp,
        run_id,
        git_commit,
        proofs,
        passed,
        failed,
    })
}
