//! `wiki artifact record` orchestration.
//!
//! Artifact blocks declare a descriptive command and optional source paths for
//! an evidence artifact. Recording hashes the artifact declaration, full note
//! content, and declared sources, stores the latest record in
//! `artifact-locks.json`, and appends one row per artifact to the DuckDB
//! `decided_artifact_ledger` table. Declared commands are never executed and
//! acceptance locks are never written.

use std::fmt;
use std::fmt::Write as _;
use std::path::PathBuf;

use decided::artifact::{record_artifact, ArtifactError, ArtifactLockFile, ArtifactRecord};
use decided::ledger::{current_utc_timestamp, new_run_id, ArtifactLedgerRow, Ledger, LedgerError};
use decided::wiki::{ArtifactBlock, Wiki, WikiError};
use serde::{Deserialize, Serialize};

use crate::check::detect_git_commit;

/// Configuration for one `wiki artifact record` invocation.
#[derive(Clone, Debug)]
pub struct ArtifactRecordOptions {
    /// Directory containing Markdown wiki notes.
    pub wiki_dir: PathBuf,
    /// Path to the JSON artifact lock file.
    pub artifact_lock_file: PathBuf,
    /// Path to the append-only DuckDB ledger database.
    pub ledger: PathBuf,
    /// Root directory used to resolve declared source paths.
    pub root: PathBuf,
    /// Note ID declaring the artifact block(s).
    pub note_id: String,
    /// Optional single artifact name; `None` records every block on the note.
    pub artifact_name: Option<String>,
    /// Optional recording identity override.
    pub recorded_by: Option<String>,
    /// Whether to render JSON instead of human-readable text.
    pub json: bool,
    /// Optional override for the detected git commit.
    pub git_commit: Option<String>,
    /// Optional fixed run timestamp (for tests/embedding).
    pub run_timestamp: Option<String>,
    /// Optional fixed run ID (for tests/embedding).
    pub run_id: Option<String>,
}

impl Default for ArtifactRecordOptions {
    fn default() -> Self {
        let ledger = decided::ledger::default_ledger_path();
        let lock_file = decided::lock::default_lock_path();
        let artifact_lock_file = decided::artifact::artifact_lock_path(&lock_file);
        Self {
            wiki_dir: PathBuf::from("wiki"),
            artifact_lock_file,
            ledger,
            root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            note_id: String::new(),
            artifact_name: None,
            recorded_by: None,
            json: false,
            git_commit: None,
            run_timestamp: None,
            run_id: None,
        }
    }
}

/// Stable machine-readable report returned by `wiki artifact record`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRecordReport {
    /// Note ID whose artifacts were recorded.
    pub note_id: String,
    /// Artifact records stored by this run.
    pub recorded: Vec<ArtifactRecord>,
    /// Artifact lock file updated by this run.
    pub artifact_lock_file: String,
    /// Ledger database receiving artifact rows.
    pub ledger: String,
    /// Recording timestamp shared by this invocation's records and rows.
    pub recorded_at: String,
    /// Recording identity shared by this invocation's records and rows.
    pub recorded_by: String,
}

impl ArtifactRecordReport {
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
        let _ = writeln!(&mut output, "wiki artifact record {}", self.note_id);
        let _ = writeln!(
            &mut output,
            "artifact_lock_file: {}",
            self.artifact_lock_file
        );
        let _ = writeln!(&mut output, "ledger: {}", self.ledger);
        let _ = writeln!(&mut output, "recorded_at: {}", self.recorded_at);
        let _ = writeln!(&mut output, "recorded_by: {}", self.recorded_by);
        for record in &self.recorded {
            let _ = writeln!(
                &mut output,
                "artifact {}: {}",
                record.artifact_name, record.input_hash
            );
        }
        let _ = writeln!(&mut output, "summary: recorded={}", self.recorded.len());
        output
    }
}

/// Errors produced while recording artifact provenance.
#[derive(Debug)]
pub enum ArtifactRecordError {
    /// Wiki parse/load error.
    Wiki(WikiError),
    /// Artifact hashing or lock-file error.
    Artifact(ArtifactError),
    /// Artifact ledger persistence error.
    Ledger(LedgerError),
    /// Requested note ID is not in the wiki.
    UnknownNote(String),
    /// Requested artifact name does not exist on the note.
    UnknownArtifact {
        /// Note ID searched.
        note_id: String,
        /// Missing artifact name.
        artifact_name: String,
    },
    /// The note declares no artifact blocks.
    NoArtifacts {
        /// Note ID with no artifact blocks.
        note_id: String,
    },
    /// JSON rendering error.
    Json(serde_json::Error),
}

impl fmt::Display for ArtifactRecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wiki(error) => write!(f, "{error}"),
            Self::Artifact(error) => write!(f, "{error}"),
            Self::Ledger(error) => write!(f, "{error}"),
            Self::UnknownNote(note_id) => write!(f, "unknown wiki note `{note_id}`"),
            Self::UnknownArtifact {
                note_id,
                artifact_name,
            } => write!(f, "unknown artifact `{artifact_name}` on note `{note_id}`"),
            Self::NoArtifacts { note_id } => {
                write!(f, "note `{note_id}` has no artifact blocks")
            }
            Self::Json(error) => write!(f, "JSON error: {error}"),
        }
    }
}

impl std::error::Error for ArtifactRecordError {}

impl From<WikiError> for ArtifactRecordError {
    fn from(value: WikiError) -> Self {
        Self::Wiki(value)
    }
}

impl From<ArtifactError> for ArtifactRecordError {
    fn from(value: ArtifactError) -> Self {
        Self::Artifact(value)
    }
}

impl From<LedgerError> for ArtifactRecordError {
    fn from(value: LedgerError) -> Self {
        Self::Ledger(value)
    }
}

impl From<serde_json::Error> for ArtifactRecordError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

fn select_artifact_blocks(
    wiki: &Wiki,
    note_id: &str,
    requested: Option<&str>,
) -> Result<Vec<ArtifactBlock>, ArtifactRecordError> {
    let note = wiki
        .get(note_id)
        .ok_or_else(|| ArtifactRecordError::UnknownNote(note_id.to_string()))?;
    match requested {
        Some(name) => note
            .artifact_block(name)
            .cloned()
            .map(|block| vec![block])
            .ok_or_else(|| ArtifactRecordError::UnknownArtifact {
                note_id: note_id.to_string(),
                artifact_name: name.to_string(),
            }),
        None => {
            if note.artifacts.is_empty() {
                return Err(ArtifactRecordError::NoArtifacts {
                    note_id: note_id.to_string(),
                });
            }
            Ok(note.artifacts.clone())
        }
    }
}

/// Execute one `wiki artifact record` run.
pub fn execute_artifact_record(
    options: &ArtifactRecordOptions,
) -> Result<ArtifactRecordReport, ArtifactRecordError> {
    let wiki = Wiki::load_dir(&options.wiki_dir)?;
    let note = wiki
        .get(&options.note_id)
        .ok_or_else(|| ArtifactRecordError::UnknownNote(options.note_id.clone()))?;
    let note_source = note.source.clone();
    let blocks = select_artifact_blocks(&wiki, &options.note_id, options.artifact_name.as_deref())?;

    let recorded_at = options
        .run_timestamp
        .clone()
        .unwrap_or_else(current_utc_timestamp);
    let recorded_by = options.recorded_by.clone().unwrap_or_else(|| {
        std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "wiki artifact record".to_string())
    });
    let git_commit = options
        .git_commit
        .clone()
        .unwrap_or_else(|| detect_git_commit(&options.root));
    let run_id = options
        .run_id
        .clone()
        .unwrap_or_else(|| new_run_id(&recorded_at));

    let mut lock_file = ArtifactLockFile::load_or_default(&options.artifact_lock_file)?;
    let mut recorded = Vec::new();
    let mut ledger_rows = Vec::new();
    for block in &blocks {
        let record = record_artifact(
            &options.note_id,
            block,
            &note_source,
            &options.root,
            recorded_at.clone(),
            recorded_by.clone(),
            git_commit.clone(),
        )?;
        let mut sorted_sources = record.sources.clone();
        sorted_sources.sort();
        ledger_rows.push(ArtifactLedgerRow {
            run_timestamp: recorded_at.clone(),
            run_id: run_id.clone(),
            note_id: record.note_id.clone(),
            artifact_name: record.artifact_name.clone(),
            command: record.command.clone(),
            sources_json: serde_json::to_string(&sorted_sources)?,
            note_hash: record.note_hash.clone(),
            source_hashes_json: serde_json::to_string(&record.source_hashes)?,
            input_hash: record.input_hash.clone(),
            recorded_by: record.recorded_by.clone(),
            git_commit: record.git_commit.clone(),
        });
        lock_file.insert_record(record.clone());
        recorded.push(record);
    }

    lock_file.save(&options.artifact_lock_file)?;
    if !ledger_rows.is_empty() {
        Ledger::new(&options.ledger).append_artifact_rows(&ledger_rows)?;
    }

    Ok(ArtifactRecordReport {
        note_id: options.note_id.clone(),
        recorded,
        artifact_lock_file: options.artifact_lock_file.display().to_string(),
        ledger: options.ledger.display().to_string(),
        recorded_at,
        recorded_by,
    })
}
