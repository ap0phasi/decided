//! Append-only DuckDB ledger persistence for `wiki check` results.
//!
//! Each check or ready query result is appended as a row to the
//! [`LEDGER_TABLE`] table in a DuckDB database file. Rows are never updated or
//! deleted by this module; rerunning `wiki check` appends new rows with a new
//! `run_id` and `run_timestamp` while preserving every earlier row.
//!
//! A row records the note and query identifiers, the query kind and result
//! status, the decision status computed for the note, the current git commit,
//! and a content-derived data snapshot identifier.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use duckdb::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::lock::{sha256_digest, DEFAULT_ARTIFACT_ROOT};

/// Name of the append-only ledger table in the DuckDB ledger database.
pub const LEDGER_TABLE: &str = "decided_ledger";

/// Name of the additive append-only proof ledger table.
pub const PROOF_LEDGER_TABLE: &str = "decided_proof_ledger";

/// Name of the additive append-only artifact ledger table.
pub const ARTIFACT_LEDGER_TABLE: &str = "decided_artifact_ledger";

/// Default ledger database file name under the artifact root.
pub const DEFAULT_LEDGER_FILE_NAME: &str = "ledger.duckdb";

static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Return the default ledger database path relative to the repository root.
#[must_use]
pub fn default_ledger_path() -> PathBuf {
    Path::new(DEFAULT_ARTIFACT_ROOT).join(DEFAULT_LEDGER_FILE_NAME)
}

/// Return the ledger database path for an artifact root.
#[must_use]
pub fn ledger_path(artifact_root: impl AsRef<Path>) -> PathBuf {
    artifact_root.as_ref().join(DEFAULT_LEDGER_FILE_NAME)
}

/// Return an ISO-8601 UTC timestamp for the current system time.
#[must_use]
pub fn current_utc_timestamp() -> String {
    format_utc_timestamp(SystemTime::now())
}

/// Format a [`SystemTime`] as an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
#[must_use]
pub fn format_utc_timestamp(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = duration.as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let hour = day_seconds / 3_600;
    let minute = (day_seconds % 3_600) / 60;
    let second = day_seconds % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Generate a unique run identifier for one ledger append batch.
#[must_use]
pub fn new_run_id(run_timestamp: &str) -> String {
    let counter = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{run_timestamp}-{}-{nanos}-{counter}", std::process::id())
}

/// Convert days since 1970-01-01 into a Gregorian `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day)
}

/// One append-only ledger row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerRow {
    /// ISO-8601 UTC timestamp for the run.
    pub run_timestamp: String,
    /// Unique identifier for the run that produced this row.
    pub run_id: String,
    /// Note ID containing the query.
    pub note_id: String,
    /// SQL block name or query identifier.
    pub check_id: String,
    /// Query kind: `check` or `ready`.
    pub query_kind: String,
    /// Query result status: `PASS`, `FAIL`, `READY`, `WAITING`, or `ERROR`.
    pub result_status: String,
    /// Optional diagnostic detail for the query result.
    pub detail: Option<String>,
    /// Decision status computed for `note_id` during the same run.
    pub decision_status: Option<String>,
    /// Current git commit at check time (or `unknown`).
    pub git_commit: String,
    /// Content-derived identifier for the data snapshot checked.
    pub data_snapshot: String,
}

/// One append-only proof run row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofLedgerRow {
    /// ISO-8601 UTC timestamp for the proof run.
    pub run_timestamp: String,
    /// Unique identifier for the proof run.
    pub run_id: String,
    /// Note ID declaring the proof block.
    pub note_id: String,
    /// Proof check name from `proof check=<name>`.
    pub check_name: String,
    /// Proof harness entry point.
    pub harness: String,
    /// Component under proof.
    pub component: String,
    /// Command executed for the proof run.
    pub command: String,
    /// Observed result (`PASS` or `FAIL`).
    pub result: String,
    /// Optional bounded output/diagnostic detail.
    pub detail: Option<String>,
    /// Elapsed command duration in milliseconds.
    pub duration_ms: u64,
    /// Current git commit at proof run time (or `unknown`).
    pub git_commit: String,
    /// Scheme-qualified input hash for the proof declaration and sources.
    pub input_hashes: String,
}

/// One append-only artifact recording row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactLedgerRow {
    /// ISO-8601 UTC timestamp for the artifact recording run.
    pub run_timestamp: String,
    /// Unique identifier for the artifact recording run.
    pub run_id: String,
    /// Note ID declaring the artifact block.
    pub note_id: String,
    /// Artifact name from `artifact name=<name>`.
    pub artifact_name: String,
    /// Descriptive command text; never executed.
    pub command: String,
    /// Deterministic JSON array of declared source paths.
    pub sources_json: String,
    /// SHA-256 digest of the full note content at record time.
    pub note_hash: String,
    /// Deterministic JSON object of source hashes keyed by relative label.
    pub source_hashes_json: String,
    /// Scheme-qualified input hash for the artifact declaration and sources.
    pub input_hash: String,
    /// Identity of the recording command/person.
    pub recorded_by: String,
    /// Current git commit at record time (or `unknown`).
    pub git_commit: String,
}

/// Errors produced by ledger persistence.
#[derive(Debug)]
pub enum LedgerError {
    /// DuckDB engine error.
    DuckDb(duckdb::Error),
    /// Filesystem error creating ledger parent directories.
    Io(std::io::Error),
}

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuckDb(error) => write!(f, "ledger DuckDB error: {error}"),
            Self::Io(error) => write!(f, "ledger I/O error: {error}"),
        }
    }
}

impl std::error::Error for LedgerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DuckDb(error) => Some(error),
            Self::Io(error) => Some(error),
        }
    }
}

impl From<duckdb::Error> for LedgerError {
    fn from(value: duckdb::Error) -> Self {
        Self::DuckDb(value)
    }
}

impl From<std::io::Error> for LedgerError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Append-only DuckDB ledger handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ledger {
    path: PathBuf,
}

impl Ledger {
    /// Create a ledger handle for `path`.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Create a ledger handle at the default path under the current directory.
    #[must_use]
    pub fn default_path() -> Self {
        Self::new(default_ledger_path())
    }

    /// Return the ledger database path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Ensure the append-only ledger table exists.
    pub fn ensure_schema(&self) -> Result<(), LedgerError> {
        self.ensure_table(CREATE_TABLE_SQL)
    }

    /// Append a single row to the ledger.
    pub fn append_row(&self, row: &LedgerRow) -> Result<(), LedgerError> {
        self.append_rows(std::slice::from_ref(row))
    }

    /// Append all rows atomically to the ledger, creating the table if needed.
    ///
    /// This method only ever issues `INSERT` statements; existing rows are
    /// never updated or replaced.
    pub fn append_rows(&self, rows: &[LedgerRow]) -> Result<(), LedgerError> {
        self.ensure_schema()?;
        if rows.is_empty() {
            return Ok(());
        }
        self.with_transaction(|conn| {
            for row in rows {
                conn.execute(
                    INSERT_SQL,
                    params![
                        row.run_timestamp,
                        row.run_id,
                        row.note_id,
                        row.check_id,
                        row.query_kind,
                        row.result_status,
                        row.detail,
                        row.decision_status,
                        row.git_commit,
                        row.data_snapshot,
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Return whether the ledger database file already exists.
    #[must_use]
    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// Read every ledger row in deterministic order.
    ///
    /// A missing ledger returns an empty vector.
    pub fn read_all(&self) -> Result<Vec<LedgerRow>, LedgerError> {
        let mut rows = self.read_table(SELECT_SQL, |row| {
            let detail: Option<String> = row.get(6)?;
            let decision_status: Option<String> = row.get(7)?;
            Ok(LedgerRow {
                run_timestamp: row.get(0)?,
                run_id: row.get(1)?,
                note_id: row.get(2)?,
                check_id: row.get(3)?,
                query_kind: row.get(4)?,
                result_status: row.get(5)?,
                detail,
                decision_status,
                git_commit: row.get(8)?,
                data_snapshot: row.get(9)?,
            })
        })?;
        rows.sort_by(|left, right| {
            (
                &left.run_timestamp,
                &left.run_id,
                &left.note_id,
                &left.check_id,
            )
                .cmp(&(
                    &right.run_timestamp,
                    &right.run_id,
                    &right.note_id,
                    &right.check_id,
                ))
        });
        Ok(rows)
    }

    /// Return the number of rows in the ledger, or zero when it does not exist.
    pub fn row_count(&self) -> Result<usize, LedgerError> {
        self.read_all().map(|rows| rows.len())
    }

    /// Ensure the additive append-only proof ledger table exists.
    pub fn ensure_proof_schema(&self) -> Result<(), LedgerError> {
        self.ensure_table(CREATE_PROOF_TABLE_SQL)
    }

    /// Append a single proof row to `decided_proof_ledger`.
    pub fn append_proof_row(&self, row: &ProofLedgerRow) -> Result<(), LedgerError> {
        self.append_proof_rows(std::slice::from_ref(row))
    }

    /// Append all proof rows atomically to the additive proof ledger table.
    ///
    /// This method only ever issues `INSERT` statements and leaves the
    /// existing `decided_ledger` table/schema untouched.
    pub fn append_proof_rows(&self, rows: &[ProofLedgerRow]) -> Result<(), LedgerError> {
        self.ensure_proof_schema()?;
        if rows.is_empty() {
            return Ok(());
        }
        self.with_transaction(|conn| {
            for row in rows {
                conn.execute(
                    INSERT_PROOF_SQL,
                    params![
                        row.run_timestamp,
                        row.run_id,
                        row.note_id,
                        row.check_name,
                        row.harness,
                        row.component,
                        row.command,
                        row.result,
                        row.detail,
                        row.duration_ms as i64,
                        row.git_commit,
                        row.input_hashes,
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Read every proof ledger row in deterministic order.
    ///
    /// A missing ledger returns an empty vector.
    pub fn read_proof_rows(&self) -> Result<Vec<ProofLedgerRow>, LedgerError> {
        let mut rows = self.read_table(SELECT_PROOF_SQL, |row| {
            let detail: Option<String> = row.get(8)?;
            let duration: i64 = row.get(9)?;
            Ok(ProofLedgerRow {
                run_timestamp: row.get(0)?,
                run_id: row.get(1)?,
                note_id: row.get(2)?,
                check_name: row.get(3)?,
                harness: row.get(4)?,
                component: row.get(5)?,
                command: row.get(6)?,
                result: row.get(7)?,
                detail,
                duration_ms: duration.max(0) as u64,
                git_commit: row.get(10)?,
                input_hashes: row.get(11)?,
            })
        })?;
        rows.sort_by(|left, right| {
            (
                &left.run_timestamp,
                &left.run_id,
                &left.note_id,
                &left.check_name,
            )
                .cmp(&(
                    &right.run_timestamp,
                    &right.run_id,
                    &right.note_id,
                    &right.check_name,
                ))
        });
        Ok(rows)
    }

    /// Return the number of proof ledger rows, or zero when it does not exist.
    pub fn proof_row_count(&self) -> Result<usize, LedgerError> {
        self.read_proof_rows().map(|rows| rows.len())
    }

    /// Ensure the additive append-only artifact ledger table exists.
    pub fn ensure_artifact_schema(&self) -> Result<(), LedgerError> {
        self.ensure_table(CREATE_ARTIFACT_TABLE_SQL)
    }

    /// Append a single artifact row to `decided_artifact_ledger`.
    pub fn append_artifact_row(&self, row: &ArtifactLedgerRow) -> Result<(), LedgerError> {
        self.append_artifact_rows(std::slice::from_ref(row))
    }

    /// Append all artifact rows atomically to the additive artifact ledger
    /// table.
    ///
    /// This method only ever issues `INSERT` statements and leaves the
    /// existing ledger tables/schemas untouched.
    pub fn append_artifact_rows(&self, rows: &[ArtifactLedgerRow]) -> Result<(), LedgerError> {
        self.ensure_artifact_schema()?;
        if rows.is_empty() {
            return Ok(());
        }
        self.with_transaction(|conn| {
            for row in rows {
                conn.execute(
                    INSERT_ARTIFACT_SQL,
                    params![
                        row.run_timestamp,
                        row.run_id,
                        row.note_id,
                        row.artifact_name,
                        row.command,
                        row.sources_json,
                        row.note_hash,
                        row.source_hashes_json,
                        row.input_hash,
                        row.recorded_by,
                        row.git_commit,
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Read every artifact ledger row in deterministic order.
    ///
    /// A missing ledger returns an empty vector.
    pub fn read_artifact_rows(&self) -> Result<Vec<ArtifactLedgerRow>, LedgerError> {
        let mut rows = self.read_table(SELECT_ARTIFACT_SQL, |row| {
            Ok(ArtifactLedgerRow {
                run_timestamp: row.get(0)?,
                run_id: row.get(1)?,
                note_id: row.get(2)?,
                artifact_name: row.get(3)?,
                command: row.get(4)?,
                sources_json: row.get(5)?,
                note_hash: row.get(6)?,
                source_hashes_json: row.get(7)?,
                input_hash: row.get(8)?,
                recorded_by: row.get(9)?,
                git_commit: row.get(10)?,
            })
        })?;
        rows.sort_by(|left, right| {
            (
                &left.run_timestamp,
                &left.run_id,
                &left.note_id,
                &left.artifact_name,
            )
                .cmp(&(
                    &right.run_timestamp,
                    &right.run_id,
                    &right.note_id,
                    &right.artifact_name,
                ))
        });
        Ok(rows)
    }

    /// Return the number of artifact ledger rows, or zero when it does not
    /// exist.
    pub fn artifact_row_count(&self) -> Result<usize, LedgerError> {
        self.read_artifact_rows().map(|rows| rows.len())
    }

    /// Create the ledger parent directory and ensure one table schema exists.
    ///
    /// `decided_ledger` and `decided_proof_ledger` share these mechanics while
    /// keeping their SQL schemas explicit; keep both schemas and row mappers
    /// in sync when adding columns.
    fn ensure_table(&self, create_sql: &str) -> Result<(), LedgerError> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(&self.path)?;
        conn.execute_batch(create_sql)?;
        Ok(())
    }

    /// Run `write` inside one append-only transaction, rolling back on error.
    fn with_transaction<F>(&self, write: F) -> Result<(), LedgerError>
    where
        F: FnOnce(&Connection) -> Result<(), duckdb::Error>,
    {
        let conn = Connection::open(&self.path)?;
        conn.execute_batch("BEGIN TRANSACTION;")?;
        if let Err(error) = write(&conn) {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(LedgerError::DuckDb(error));
        }
        if let Err(error) = conn.execute_batch("COMMIT;") {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(LedgerError::DuckDb(error));
        }
        Ok(())
    }

    /// Read and map all rows from a table, returning empty when the file is absent.
    fn read_table<T, F>(&self, select_sql: &str, map_row: F) -> Result<Vec<T>, LedgerError>
    where
        F: FnMut(&duckdb::Row<'_>) -> Result<T, duckdb::Error>,
    {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let conn = Connection::open(&self.path)?;
        let mut statement = conn.prepare(select_sql)?;
        let mapped = statement.query_map([], map_row)?;
        let mut rows = Vec::new();
        for row in mapped {
            rows.push(row?);
        }
        Ok(rows)
    }
}

const CREATE_TABLE_SQL: &str = "\
CREATE TABLE IF NOT EXISTS decided_ledger (
    run_timestamp VARCHAR NOT NULL,
    run_id VARCHAR NOT NULL,
    note_id VARCHAR NOT NULL,
    check_id VARCHAR NOT NULL,
    query_kind VARCHAR NOT NULL,
    result_status VARCHAR NOT NULL,
    detail VARCHAR,
    decision_status VARCHAR,
    git_commit VARCHAR NOT NULL,
    data_snapshot VARCHAR NOT NULL
);";

const INSERT_SQL: &str = "\
INSERT INTO decided_ledger (
    run_timestamp,
    run_id,
    note_id,
    check_id,
    query_kind,
    result_status,
    detail,
    decision_status,
    git_commit,
    data_snapshot
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?);";

const SELECT_SQL: &str = "\
SELECT
    run_timestamp,
    run_id,
    note_id,
    check_id,
    query_kind,
    result_status,
    detail,
    decision_status,
    git_commit,
    data_snapshot
FROM decided_ledger;";

const CREATE_PROOF_TABLE_SQL: &str = "\
CREATE TABLE IF NOT EXISTS decided_proof_ledger (
    run_timestamp VARCHAR NOT NULL,
    run_id VARCHAR NOT NULL,
    note_id VARCHAR NOT NULL,
    check_name VARCHAR NOT NULL,
    harness VARCHAR NOT NULL,
    component VARCHAR NOT NULL,
    command VARCHAR NOT NULL,
    result VARCHAR NOT NULL,
    detail VARCHAR,
    duration_ms BIGINT NOT NULL,
    git_commit VARCHAR NOT NULL,
    input_hashes VARCHAR NOT NULL
);";

const INSERT_PROOF_SQL: &str = "\
INSERT INTO decided_proof_ledger (
    run_timestamp,
    run_id,
    note_id,
    check_name,
    harness,
    component,
    command,
    result,
    detail,
    duration_ms,
    git_commit,
    input_hashes
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?);";

const SELECT_PROOF_SQL: &str = "\
SELECT
    run_timestamp,
    run_id,
    note_id,
    check_name,
    harness,
    component,
    command,
    result,
    detail,
    duration_ms,
    git_commit,
    input_hashes
FROM decided_proof_ledger;";

const CREATE_ARTIFACT_TABLE_SQL: &str = "\
CREATE TABLE IF NOT EXISTS decided_artifact_ledger (
    run_timestamp VARCHAR NOT NULL,
    run_id VARCHAR NOT NULL,
    note_id VARCHAR NOT NULL,
    artifact_name VARCHAR NOT NULL,
    command VARCHAR NOT NULL,
    sources_json VARCHAR NOT NULL,
    note_hash VARCHAR NOT NULL,
    source_hashes_json VARCHAR NOT NULL,
    input_hash VARCHAR NOT NULL,
    recorded_by VARCHAR NOT NULL,
    git_commit VARCHAR NOT NULL
);";

const INSERT_ARTIFACT_SQL: &str = "\
INSERT INTO decided_artifact_ledger (
    run_timestamp,
    run_id,
    note_id,
    artifact_name,
    command,
    sources_json,
    note_hash,
    source_hashes_json,
    input_hash,
    recorded_by,
    git_commit
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?);";

const SELECT_ARTIFACT_SQL: &str = "\
SELECT
    run_timestamp,
    run_id,
    note_id,
    artifact_name,
    command,
    sources_json,
    note_hash,
    source_hashes_json,
    input_hash,
    recorded_by,
    git_commit
FROM decided_artifact_ledger;";

/// Compute a deterministic data snapshot identifier over `sources.sql` and the
/// local files it declares.
///
/// Single-quoted path literals and glob patterns are extracted from the source
/// declarations, resolved relative to `root`, sorted, and hashed alongside the
/// declaration file itself. Missing declared files are represented by stable
/// markers so adding or removing data changes the snapshot identifier.
#[must_use]
pub fn compute_data_snapshot(sources: Option<&Path>, root: &Path) -> String {
    let mut payload = Vec::new();
    let sources_content = sources.and_then(|path| fs::read_to_string(path).ok());
    match &sources_content {
        Some(content) => append_blob(&mut payload, "sources.sql", content.as_bytes()),
        None => append_blob(&mut payload, "sources.sql", b"<missing-or-empty>"),
    }

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    if let Some(content) = &sources_content {
        for literal in extract_sql_string_literals(content) {
            let trimmed = literal.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("s3://")
                || trimmed.starts_with("gs://")
            {
                continue;
            }
            if trimmed.contains('*') || trimmed.contains('?') {
                let mut matches = Vec::new();
                collect_glob_matches(root, trimmed, &mut matches);
                if matches.is_empty() {
                    entries.push((format!("missing:{trimmed}"), PathBuf::new()));
                } else {
                    for path in matches {
                        entries.push((path_key(root, &path), path));
                    }
                }
            } else {
                let path = root.join(trimmed);
                if path.is_file() {
                    entries.push((trimmed.replace('\\', "/"), path));
                } else {
                    entries.push((format!("missing:{trimmed}"), PathBuf::new()));
                }
            }
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries.dedup_by(|left, right| left.0 == right.0);
    for (label, path) in entries {
        if path.as_os_str().is_empty() {
            append_blob(&mut payload, &label, b"<missing>");
        } else if let Ok(bytes) = fs::read(&path) {
            append_blob(&mut payload, &label, &bytes);
        } else {
            append_blob(&mut payload, &label, b"<unreadable>");
        }
    }
    sha256_digest(&payload)
}

fn append_blob(payload: &mut Vec<u8>, label: &str, bytes: &[u8]) {
    payload.extend_from_slice(&(label.len() as u64).to_be_bytes());
    payload.extend_from_slice(label.as_bytes());
    payload.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    payload.extend_from_slice(bytes);
}

fn extract_sql_string_literals(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut literals = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '-' && chars.get(i + 1) == Some(&'-') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < chars.len() {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if ch == '\'' {
            i += 1;
            let mut literal = String::new();
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        literal.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                literal.push(chars[i]);
                i += 1;
            }
            literals.push(literal);
            continue;
        }
        i += 1;
    }
    literals
}

fn collect_glob_matches(root: &Path, pattern: &str, matches: &mut Vec<PathBuf>) {
    let wildcard = pattern.find(['*', '?']).unwrap_or(pattern.len());
    let prefix = &pattern[..wildcard];
    let base = prefix
        .rfind(['/', '\\'])
        .map(|index| &prefix[..index])
        .unwrap_or("");
    let search_root = if base.is_empty() {
        root.to_path_buf()
    } else {
        root.join(base)
    };
    let mut files = Vec::new();
    collect_files(&search_root, &mut files);
    for file in files {
        if let Ok(relative) = file.strip_prefix(root) {
            let relative = relative.to_string_lossy().replace('\\', "/");
            if glob_match(pattern.as_bytes(), relative.as_bytes()) {
                matches.push(file);
            }
        }
    }
    matches.sort();
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    match pattern[0] {
        b'*' => {
            glob_match(&pattern[1..], text) || (!text.is_empty() && glob_match(pattern, &text[1..]))
        }
        b'?' => !text.is_empty() && glob_match(&pattern[1..], &text[1..]),
        literal => !text.is_empty() && literal == text[0] && glob_match(&pattern[1..], &text[1..]),
    }
}

fn path_key(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(format_utc_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_utc_timestamp(UNIX_EPOCH + std::time::Duration::from_secs(1_798_441_199)),
            "2026-12-28T06:59:59Z"
        );
    }

    #[test]
    fn extracts_literals_while_ignoring_comments() {
        let sql = "-- CREATE VIEW x AS SELECT * FROM 'ignored.csv'\n\
                   CREATE VIEW imu AS SELECT * FROM read_csv_auto('data/imu.csv');\n";
        assert_eq!(extract_sql_string_literals(sql), vec!["data/imu.csv"]);
    }
}
