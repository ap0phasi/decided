//! Locked-down DuckDB execution module.
//!
//! This module provides the constrained SQL execution sandbox consumed by the
//! `wiki check` runner and downstream Beads/graph features. It implements the
//! requirements for read-only DuckDB execution, locked configuration, resource
//! limits, external-access restriction to `sources.sql` views, parameter
//! substitution (`$as_of` and code values), read-only `SELECT` validation, and
//! check/ready result classification.
//!
//! # Lockdown model
//!
//! Each [`DuckDbExecutor`] creates a private temporary DuckDB database file:
//!
//! 1. A setup connection opens the file read-write and installs only the
//!    `CREATE VIEW` declarations from `sources.sql`. Relative source paths are
//!    resolved to absolute paths and every referenced source path is recorded
//!    for the external-access allowlist.
//! 2. The setup connection is closed and the database is reopened with
//!    [`AccessMode::ReadOnly`].
//! 3. Conservative limits are applied (`256MB` memory, `2` threads, temporary
//!    storage disabled), external access is disabled except for the declared
//!    source paths, and `lock_configuration=true` prevents any later change.
//!
//! User SQL must be a single read-only `SELECT` (optionally `WITH ... SELECT`).
//! Direct file-reading table functions and replacement scans are rejected by
//! validation, and DuckDB's own `enable_external_access=false` plus allowlist
//! provides a second layer that rejects undeclared file access.
//!
//! Check results classify zero rows as passing, any returned row as failing,
//! and query/missing-data/validation errors as failing. `ready` queries use the
//! exact same constrained execution path, reporting returned rows as ready and
//! zero rows as waiting.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use duckdb::types::ValueRef;
use duckdb::{AccessMode, Config, Connection};

/// Conservative default DuckDB memory limit used by the execution sandbox.
pub const DEFAULT_MEMORY_LIMIT: &str = "256MB";

/// Conservative default DuckDB worker thread count used by the sandbox.
pub const DEFAULT_THREADS: i64 = 2;

/// Keywords that are never allowed in a check/ready statement. Shared with
/// the wiki parser so both validation layers reject the same keyword set.
pub(crate) const FORBIDDEN_SQL_KEYWORDS: &[&str] = &[
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
    "TRUNCATE",
    "CREATE",
    "DROP",
    "ALTER",
    "COPY",
    "ATTACH",
    "DETACH",
    "PRAGMA",
    "CALL",
    "INSTALL",
    "LOAD",
    "EXPORT",
    "IMPORT",
    "SET",
    "RESET",
    "VACUUM",
    "CHECKPOINT",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "GRANT",
    "REVOKE",
    "INTO",
];

/// Non-`read_*` table functions that access external state.
const EXTERNAL_NON_READ_FUNCTIONS: &[&str] = &[
    "glob",
    "parquet_scan",
    "csv_scan",
    "json_scan",
    "sqlite_scan",
    "postgres_scan",
    "mysql_scan",
    "iceberg_scan",
    "delta_scan",
];

/// Error returned by the DuckDB execution module.
#[derive(Debug)]
pub enum DbError {
    /// A DuckDB engine error.
    DuckDb(duckdb::Error),
    /// Filesystem error reading `sources.sql` or managing the temp database.
    Io {
        /// Path involved in the failed I/O operation, when available.
        path: Option<PathBuf>,
        /// Underlying I/O error.
        source: std::io::Error,
    },
    /// User SQL violated the single read-only `SELECT` contract.
    InvalidQuery(String),
    /// `sources.sql` contained a statement other than `CREATE VIEW`.
    InvalidSources(String),
    /// A `$name` parameter used by the query was not supplied.
    UnknownParameter(String),
    /// A supplied parameter value could not be formatted safely as SQL.
    InvalidParameterValue {
        /// Parameter name.
        name: String,
        /// Explanation of why the value cannot be substituted.
        message: String,
    },
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuckDb(error) => write!(f, "DuckDB error: {error}"),
            Self::Io { path, source } => match path {
                Some(path) => write!(f, "I/O error for {}: {source}", path.display()),
                None => write!(f, "I/O error: {source}"),
            },
            Self::InvalidQuery(message) => write!(f, "invalid query: {message}"),
            Self::InvalidSources(message) => write!(f, "invalid sources.sql: {message}"),
            Self::UnknownParameter(name) => {
                write!(f, "unknown or missing query parameter `${name}`")
            }
            Self::InvalidParameterValue { name, message } => {
                write!(f, "invalid query parameter `${name}`: {message}")
            }
        }
    }
}

impl std::error::Error for DbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DuckDb(error) => Some(error),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for DbError {
    fn from(error: duckdb::Error) -> Self {
        Self::DuckDb(error)
    }
}

/// A scalar value used in queries, parameters, and query results.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    /// SQL `NULL`.
    Null,
    /// Boolean value.
    Bool(bool),
    /// Signed integer value.
    Integer(i64),
    /// Floating-point value. Must be finite when substituted as a parameter.
    Float(f64),
    /// UTF-8 text value.
    Text(String),
    /// Result-like value rendered from a DuckDB type without a lossless
    /// mapping in this enum. Cannot be used as an input parameter.
    Other(String),
}

impl From<bool> for SqlValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for SqlValue {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}

impl From<i32> for SqlValue {
    fn from(value: i32) -> Self {
        Self::Integer(i64::from(value))
    }
}

impl From<f64> for SqlValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<&str> for SqlValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for SqlValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl SqlValue {
    fn to_sql_literal(&self, name: &str) -> Result<String, DbError> {
        match self {
            Self::Null => Ok("NULL".to_owned()),
            Self::Bool(true) => Ok("TRUE".to_owned()),
            Self::Bool(false) => Ok("FALSE".to_owned()),
            Self::Integer(value) => Ok(value.to_string()),
            Self::Float(value) => {
                if !value.is_finite() {
                    return Err(DbError::InvalidParameterValue {
                        name: name.to_owned(),
                        message: "non-finite floating-point values are not valid SQL".to_owned(),
                    });
                }
                Ok(format!("{value:?}"))
            }
            Self::Text(value) => {
                quote_sql_string(value).ok_or_else(|| DbError::InvalidParameterValue {
                    name: name.to_owned(),
                    message: "text values cannot contain NUL bytes".to_owned(),
                })
            }
            Self::Other(_) => Err(DbError::InvalidParameterValue {
                name: name.to_owned(),
                message: "rendered result values cannot be used as input parameters".to_owned(),
            }),
        }
    }
}

/// Quote a string as a SQL single-quoted literal.
fn quote_sql_string(value: &str) -> Option<String> {
    if value.contains('\0') {
        return None;
    }
    Some(format!("'{}'", value.replace('\'', "''")))
}

/// Parameters substituted into a query before preparation.
///
/// `$as_of` resolves from [`QueryParams::with_as_of`]. Every other `$<id>`
/// resolves from the value registry populated from the generated manifest/code
/// values. `?` and positional `$1` bind parameters are preserved unchanged.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryParams {
    as_of: Option<String>,
    values: BTreeMap<String, SqlValue>,
}

impl QueryParams {
    /// Create empty parameters.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the `$as_of` timestamp/substitution value.
    #[must_use]
    pub fn with_as_of(mut self, value: impl Into<String>) -> Self {
        self.as_of = Some(value.into());
        self
    }

    /// Set `$as_of` in place.
    pub fn set_as_of(&mut self, value: impl Into<String>) {
        self.as_of = Some(value.into());
    }

    /// Return the configured `$as_of` value.
    #[must_use]
    pub fn as_of(&self) -> Option<&str> {
        self.as_of.as_deref()
    }

    /// Add a named code/manifest value.
    #[must_use]
    pub fn with_value(mut self, id: impl Into<String>, value: impl Into<SqlValue>) -> Self {
        self.insert_value(id, value);
        self
    }

    /// Add a named code/manifest value in place.
    pub fn insert_value(&mut self, id: impl Into<String>, value: impl Into<SqlValue>) {
        self.values.insert(id.into(), value.into());
    }

    /// Look up a named code/manifest value.
    #[must_use]
    pub fn value(&self, id: &str) -> Option<&SqlValue> {
        self.values.get(id)
    }

    /// Iterate over named code/manifest values in deterministic ID order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &SqlValue)> {
        self.values.iter().map(|(id, value)| (id.as_str(), value))
    }

    /// Resolve a `$name` placeholder to a safe SQL literal.
    fn literal_for(&self, name: &str) -> Result<String, DbError> {
        if name == "as_of" {
            if let Some(as_of) = &self.as_of {
                return quote_sql_string(as_of).ok_or_else(|| DbError::InvalidParameterValue {
                    name: name.to_owned(),
                    message: "as_of cannot contain a NUL byte".to_owned(),
                });
            }
        }
        match self.values.get(name) {
            Some(value) => value.to_sql_literal(name),
            None => Err(DbError::UnknownParameter(name.to_owned())),
        }
    }
}

/// Conservative resource limits applied and locked for every execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceLimits {
    /// DuckDB `memory_limit` value, e.g. `"256MB"`.
    pub memory_limit: String,
    /// DuckDB worker `threads` count.
    pub threads: i64,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            memory_limit: DEFAULT_MEMORY_LIMIT.to_owned(),
            threads: DEFAULT_THREADS,
        }
    }
}

/// Configuration for a [`DuckDbExecutor`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SandboxConfig {
    /// Path to `sources.sql`. When `None`, no views are installed.
    pub sources: Option<PathBuf>,
    /// Repository root used to resolve relative paths in `sources.sql`.
    /// Defaults to the parent directory of `sources` when unset.
    pub root: Option<PathBuf>,
    /// Memory/thread limits to apply.
    pub limits: ResourceLimits,
}

impl SandboxConfig {
    /// Create a default configuration (no sources, default limits).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the `sources.sql` path.
    #[must_use]
    pub fn with_sources(mut self, path: impl Into<PathBuf>) -> Self {
        self.sources = Some(path.into());
        self
    }

    /// Set the repository root used for relative source paths.
    #[must_use]
    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = Some(root.into());
        self
    }

    /// Set resource limits.
    #[must_use]
    pub fn with_limits(mut self, limits: ResourceLimits) -> Self {
        self.limits = limits;
        self
    }
}

/// Result rows returned by [`DuckDbExecutor::execute_select`].
#[derive(Debug, Clone, PartialEq)]
pub struct QueryOutput {
    /// Column names in result order.
    pub columns: Vec<String>,
    /// Result rows; each row has one value per column.
    pub rows: Vec<Vec<SqlValue>>,
}

impl QueryOutput {
    /// Number of rows returned.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Whether the query returned no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Reason a wiki check failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckFailure {
    /// The check query executed and returned one or more rows.
    ReturnedRows {
        /// Number of rows returned.
        row_count: usize,
    },
    /// The check query could not be validated or executed (syntax error,
    /// missing relation/data, unavailable source, undeclared parameter, etc.).
    QueryError {
        /// Human-readable error message.
        message: String,
    },
}

/// Classification of a named `sql check` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// Zero rows were returned: the check passes.
    Pass,
    /// Any returned row or execution/validation error is a failure.
    Fail {
        /// Details of the failure.
        failure: CheckFailure,
    },
}

impl CheckOutcome {
    /// Whether the check passed.
    #[must_use]
    pub fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    /// Whether the check failed.
    #[must_use]
    pub fn is_fail(&self) -> bool {
        !self.is_pass()
    }
}

/// Classification of a named `sql ready` query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadyOutcome {
    /// The ready query returned rows: there is something to decide with.
    Ready {
        /// Number of rows returned.
        row_count: usize,
    },
    /// The ready query returned zero rows: the decision is still waiting.
    Waiting,
    /// The ready query could not be validated or executed.
    Error {
        /// Human-readable error message.
        message: String,
    },
}

/// Locked-down DuckDB execution sandbox.
pub struct DuckDbExecutor {
    connection: Connection,
    limits: ResourceLimits,
    // Declared after `connection` so the connection closes before cleanup.
    _database: TempDatabase,
}

impl DuckDbExecutor {
    /// Create a locked-down executor from `config`.
    ///
    /// `sources.sql` is validated and restricted to `CREATE VIEW` statements.
    /// The temporary database is installed read-write, then reopened read-only
    /// with limits, external-access restrictions, and locked configuration.
    pub fn open(config: SandboxConfig) -> Result<Self, DbError> {
        validate_limits(&config.limits)?;

        let root = effective_root(&config)?;
        let sources_sql = match &config.sources {
            Some(path) => {
                let absolute = absolutize(path)?;
                fs::read_to_string(&absolute).map_err(|source| DbError::Io {
                    path: Some(absolute),
                    source,
                })?
            }
            None => String::new(),
        };

        let prepared_sources = prepare_sources(&sources_sql, root.as_deref())?;

        let (database, db_path) = TempDatabase::new()?;

        // Setup phase: open read-write solely to install declared views.
        {
            let setup_config = Config::default()
                .access_mode(AccessMode::ReadWrite)?
                .enable_autoload_extension(false)?;
            let connection = Connection::open_with_flags(&db_path, setup_config)?;
            if let Some(root) = &root {
                let root_literal = quote_sql_string(&path_to_string(root)?).ok_or_else(|| {
                    DbError::InvalidSources("root path contains a NUL byte".to_owned())
                })?;
                connection.execute_batch(&format!("SET file_search_path = {root_literal}"))?;
            }
            for statement in &prepared_sources.statements {
                connection.execute_batch(statement)?;
            }
        }

        // Locked query phase: reopen read-only with limits and restrictions.
        let read_config = Config::default()
            .access_mode(AccessMode::ReadOnly)?
            .max_memory(&config.limits.memory_limit)?
            .threads(config.limits.threads)?
            .enable_autoload_extension(false)?;
        let connection = Connection::open_with_flags(&db_path, read_config)?;

        let mut setup: Vec<String> = Vec::new();
        // Temporary storage disabled: no temp directory and zero temp budget.
        setup.push("SET temp_directory = ''".to_owned());
        setup.push("SET max_temp_directory_size = '0 bytes'".to_owned());
        if let Some(root) = &root {
            let root_literal = quote_sql_string(&path_to_string(root)?).ok_or_else(|| {
                DbError::InvalidSources("root path contains a NUL byte".to_owned())
            })?;
            setup.push(format!("SET file_search_path = {root_literal}"));
        }
        if !prepared_sources.allowed_paths.is_empty() {
            let mut literals = Vec::with_capacity(prepared_sources.allowed_paths.len());
            for path in &prepared_sources.allowed_paths {
                let literal = quote_sql_string(path).ok_or_else(|| {
                    DbError::InvalidSources("source path contains a NUL byte".to_owned())
                })?;
                literals.push(literal);
            }
            setup.push(format!("SET allowed_paths = [{}]", literals.join(", ")));
        }
        if !prepared_sources.allowed_directories.is_empty() {
            let mut literals = Vec::with_capacity(prepared_sources.allowed_directories.len());
            for path in &prepared_sources.allowed_directories {
                let literal = quote_sql_string(path).ok_or_else(|| {
                    DbError::InvalidSources("source directory contains a NUL byte".to_owned())
                })?;
                literals.push(literal);
            }
            setup.push(format!(
                "SET allowed_directories = [{}]",
                literals.join(", ")
            ));
        }
        // External access is disabled except for explicitly allowed sources.
        setup.push("SET enable_external_access = false".to_owned());
        // Lock every configuration option so queries cannot loosen the sandbox.
        setup.push("SET lock_configuration = true".to_owned());

        for statement in setup {
            connection.execute_batch(&statement)?;
        }

        Ok(Self {
            connection,
            limits: config.limits,
            _database: database,
        })
    }

    /// Convenience constructor using a `sources.sql` path and default limits.
    pub fn open_with_sources(sources: impl AsRef<Path>) -> Result<Self, DbError> {
        Self::open(SandboxConfig::new().with_sources(sources.as_ref()))
    }

    /// Resource limits configured on this sandbox.
    #[must_use]
    pub fn limits(&self) -> &ResourceLimits {
        &self.limits
    }

    /// Validate, substitute parameters, and execute one read-only `SELECT`.
    pub fn execute_select(&self, sql: &str, params: &QueryParams) -> Result<QueryOutput, DbError> {
        let prepared = prepare_query(sql, params)?;
        let mut statement = self.connection.prepare(&prepared)?;
        let mut rows = statement.query([])?;
        let columns = rows
            .as_ref()
            .expect("rows retain their prepared statement")
            .column_names();
        let mut output_rows = Vec::new();
        while let Some(row) = rows.next()? {
            let mut values = Vec::with_capacity(columns.len());
            for index in 0..columns.len() {
                values.push(sql_value_from_ref(row.get_ref(index)?));
            }
            output_rows.push(values);
        }
        Ok(QueryOutput {
            columns,
            rows: output_rows,
        })
    }

    /// Execute a named `sql check` block and classify its result.
    ///
    /// Zero rows pass; any row fails; validation/query/missing-data errors fail.
    #[must_use]
    pub fn run_check(&self, sql: &str, params: &QueryParams) -> CheckOutcome {
        match self.execute_select(sql, params) {
            Ok(output) if output.is_empty() => CheckOutcome::Pass,
            Ok(output) => CheckOutcome::Fail {
                failure: CheckFailure::ReturnedRows {
                    row_count: output.row_count(),
                },
            },
            Err(error) => CheckOutcome::Fail {
                failure: CheckFailure::QueryError {
                    message: error.to_string(),
                },
            },
        }
    }

    /// Execute a named `sql ready` query through the same constrained path.
    ///
    /// Returned rows are actionable (`Ready`); zero rows are `Waiting`; any
    /// validation or execution error is reported as `Error`.
    #[must_use]
    pub fn run_ready(&self, sql: &str, params: &QueryParams) -> ReadyOutcome {
        match self.execute_select(sql, params) {
            Ok(output) if output.is_empty() => ReadyOutcome::Waiting,
            Ok(output) => ReadyOutcome::Ready {
                row_count: output.row_count(),
            },
            Err(error) => ReadyOutcome::Error {
                message: error.to_string(),
            },
        }
    }
}

/// Validate `sql` as one read-only `SELECT` and substitute parameters.
///
/// The returned SQL has comments/whitespace outside the statement trimmed and
/// any single trailing semicolon removed.
pub fn prepare_query(sql: &str, params: &QueryParams) -> Result<String, DbError> {
    let tokens = tokenize_sql(sql)?;

    // Allow one optional trailing semicolon; anything else is multi-statement.
    let mut end = tokens.len();
    if matches!(
        tokens.last().map(|token| &token.kind),
        Some(TokenKind::Semicolon)
    ) {
        end -= 1;
    }
    if tokens[..end]
        .iter()
        .any(|token| matches!(token.kind, TokenKind::Semicolon))
    {
        return Err(DbError::InvalidQuery(
            "multiple SQL statements are not allowed".to_owned(),
        ));
    }
    let statement_tokens = &tokens[..end];
    if statement_tokens.is_empty() {
        return Err(DbError::InvalidQuery(
            "query must contain a SELECT statement".to_owned(),
        ));
    }

    validate_select_tokens(statement_tokens)?;

    let first = &statement_tokens[0];
    let last = &statement_tokens[statement_tokens.len() - 1];
    let statement_sql = &sql[first.start..last.end];
    substitute_parameters(statement_sql, params)
}

fn validate_select_tokens(tokens: &[Token]) -> Result<(), DbError> {
    let first_word = match &tokens[0].kind {
        TokenKind::Word(word) => word.to_ascii_lowercase(),
        _ => {
            return Err(DbError::InvalidQuery(
                "query must start with SELECT or WITH".to_owned(),
            ))
        }
    };
    if first_word != "select" && first_word != "with" {
        return Err(DbError::InvalidQuery(format!(
            "only read-only SELECT statements are allowed (found `{first_word}`)"
        )));
    }

    let mut depth: usize = 0;
    let mut top_level_select = false;
    for (index, token) in tokens.iter().enumerate() {
        match &token.kind {
            TokenKind::LParen => depth += 1,
            TokenKind::RParen => depth = depth.saturating_sub(1),
            TokenKind::Word(word) => {
                let lower = word.to_ascii_lowercase();
                let upper = word.to_ascii_uppercase();
                if depth == 0 {
                    if FORBIDDEN_SQL_KEYWORDS.contains(&upper.as_str()) {
                        return Err(DbError::InvalidQuery(format!(
                            "statement keyword `{lower}` is not allowed in a read-only SELECT"
                        )));
                    }
                    if lower == "select" && index > 0 {
                        top_level_select = true;
                    }
                }
                if is_external_access_function(&lower)
                    && matches!(
                        tokens.get(index + 1).map(|next| &next.kind),
                        Some(TokenKind::LParen)
                    )
                {
                    return Err(DbError::InvalidQuery(format!(
                        "external access function `{lower}` is not allowed; declare views in sources.sql"
                    )));
                }
            }
            TokenKind::String(_) => {
                // Reject replacement scans such as `FROM 'file.csv'`.
                let previous = index
                    .checked_sub(1)
                    .and_then(|previous| tokens.get(previous));
                if let Some(Token {
                    kind: TokenKind::Word(word),
                    ..
                }) = previous
                {
                    let lower = word.to_ascii_lowercase();
                    if lower == "from" || lower == "join" {
                        return Err(DbError::InvalidQuery(
                            "direct file access is not allowed; query views declared in sources.sql"
                                .to_owned(),
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    if first_word == "with" && !top_level_select {
        return Err(DbError::InvalidQuery(
            "WITH query must select from its CTEs".to_owned(),
        ));
    }

    Ok(())
}

fn is_external_access_function(name: &str) -> bool {
    name.starts_with("read_") || EXTERNAL_NON_READ_FUNCTIONS.contains(&name)
}

/// Substitute `$as_of` and `$<id>` placeholders outside strings and comments.
fn substitute_parameters(sql: &str, params: &QueryParams) -> Result<String, DbError> {
    let bytes = sql.as_bytes();
    let mut output = String::with_capacity(sql.len());
    let mut index = 0;
    let mut copied_from = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'\'' => {
                index = skip_single_quoted(sql, index);
            }
            b'"' => {
                index = skip_double_quoted(sql, index);
            }
            b'-' if index + 1 < bytes.len() && bytes[index + 1] == b'-' => {
                index = skip_line_comment(sql, index + 2);
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                index = skip_block_comment(sql, index + 2);
            }
            b'$' if index + 1 < bytes.len()
                && (bytes[index + 1].is_ascii_alphabetic() || bytes[index + 1] == b'_') =>
            {
                let name_start = index + 1;
                let mut name_end = name_start + 1;
                while name_end < bytes.len()
                    && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_')
                {
                    name_end += 1;
                }
                let name = &sql[name_start..name_end];
                let literal = params.literal_for(name)?;
                output.push_str(&sql[copied_from..index]);
                output.push_str(&literal);
                copied_from = name_end;
                index = name_end;
            }
            _ => index += 1,
        }
    }

    output.push_str(&sql[copied_from..]);
    Ok(output)
}

fn skip_single_quoted(sql: &str, start: usize) -> usize {
    let bytes = sql.as_bytes();
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            if index + 1 < bytes.len() && bytes[index + 1] == b'\'' {
                index += 2;
                continue;
            }
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_double_quoted(sql: &str, start: usize) -> usize {
    let bytes = sql.as_bytes();
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            if index + 1 < bytes.len() && bytes[index + 1] == b'"' {
                index += 2;
                continue;
            }
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_line_comment(sql: &str, start: usize) -> usize {
    let bytes = sql.as_bytes();
    let mut index = start;
    while index < bytes.len() && bytes[index] != b'\n' {
        index += 1;
    }
    index
}

fn skip_block_comment(sql: &str, start: usize) -> usize {
    let bytes = sql.as_bytes();
    let mut index = start;
    while index + 1 < bytes.len() {
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            return index + 2;
        }
        index += 1;
    }
    bytes.len()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Word(String),
    String(String),
    QuotedIdentifier,
    Semicolon,
    LParen,
    RParen,
    Comma,
    Other(char),
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
}

fn tokenize_sql(sql: &str) -> Result<Vec<Token>, DbError> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;

    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if byte == b'-' && index + 1 < bytes.len() && bytes[index + 1] == b'-' {
            index = skip_line_comment(sql, index + 2);
            continue;
        }
        if byte == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            let end = skip_block_comment(sql, index + 2);
            if end == bytes.len() && !sql[index..].ends_with("*/") {
                return Err(DbError::InvalidQuery(
                    "unterminated block comment".to_owned(),
                ));
            }
            index = end;
            continue;
        }
        if byte == b'\'' {
            let start = index;
            index += 1;
            let mut value = String::new();
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'\'' {
                    if index + 1 < bytes.len() && bytes[index + 1] == b'\'' {
                        value.push('\'');
                        index += 2;
                        continue;
                    }
                    index += 1;
                    closed = true;
                    break;
                }
                // Safe to slice because quotes are ASCII boundaries.
                let ch = sql[index..].chars().next().expect("index in bounds");
                value.push(ch);
                index += ch.len_utf8();
            }
            if !closed {
                return Err(DbError::InvalidQuery(
                    "unterminated string literal".to_owned(),
                ));
            }
            tokens.push(Token {
                kind: TokenKind::String(value),
                start,
                end: index,
            });
            continue;
        }
        if byte == b'"' {
            let start = index;
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'"' {
                    if index + 1 < bytes.len() && bytes[index + 1] == b'"' {
                        index += 2;
                        continue;
                    }
                    index += 1;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                return Err(DbError::InvalidQuery(
                    "unterminated quoted identifier".to_owned(),
                ));
            }
            tokens.push(Token {
                kind: TokenKind::QuotedIdentifier,
                start,
                end: index,
            });
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Word(sql[start..index].to_owned()),
                start,
                end: index,
            });
            continue;
        }
        if byte.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric()
                    || bytes[index] == b'.'
                    || bytes[index] == b'_')
            {
                index += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Other('0'),
                start,
                end: index,
            });
            continue;
        }
        let start = index;
        index += 1;
        let kind = match byte {
            b';' => TokenKind::Semicolon,
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b',' => TokenKind::Comma,
            _ => {
                let ch = sql[start..].chars().next().expect("index in bounds");
                index = start + ch.len_utf8();
                TokenKind::Other(ch)
            }
        };
        tokens.push(Token {
            kind,
            start,
            end: index,
        });
    }

    Ok(tokens)
}

struct PreparedSources {
    statements: Vec<String>,
    allowed_paths: BTreeSet<String>,
    allowed_directories: BTreeSet<String>,
}

fn prepare_sources(sources_sql: &str, root: Option<&Path>) -> Result<PreparedSources, DbError> {
    let raw_statements = split_sql_statements(sources_sql)?;
    let mut statements = Vec::new();
    let mut allowed_paths = BTreeSet::new();
    let mut allowed_directories = BTreeSet::new();

    for raw in raw_statements {
        let tokens =
            tokenize_sql(&raw).map_err(|error| DbError::InvalidSources(error.to_string()))?;
        if tokens.is_empty() {
            continue;
        }
        validate_sources_tokens(&tokens)?;
        let rewritten = rewrite_source_statement(&raw, &tokens, root)?;
        statements.push(rewritten.sql);
        for path in rewritten.allowed_paths {
            allowed_paths.insert(path);
        }
        for directory in rewritten.allowed_directories {
            allowed_directories.insert(directory);
        }
    }

    Ok(PreparedSources {
        statements,
        allowed_paths,
        allowed_directories,
    })
}

/// Split SQL text on semicolons outside strings and comments.
fn split_sql_statements(sql: &str) -> Result<Vec<String>, DbError> {
    let bytes = sql.as_bytes();
    let mut statements = Vec::new();
    let mut statement_start = 0;
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'\'' => {
                let end = skip_single_quoted(sql, index);
                if end == bytes.len() && !sql[index..].ends_with('\'') {
                    return Err(DbError::InvalidSources(
                        "unterminated string literal".to_owned(),
                    ));
                }
                index = end;
            }
            b'"' => {
                let end = skip_double_quoted(sql, index);
                if end == bytes.len() && !sql[index..].ends_with('"') {
                    return Err(DbError::InvalidSources(
                        "unterminated quoted identifier".to_owned(),
                    ));
                }
                index = end;
            }
            b'-' if index + 1 < bytes.len() && bytes[index + 1] == b'-' => {
                index = skip_line_comment(sql, index + 2);
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                let end = skip_block_comment(sql, index + 2);
                if end == bytes.len() && !sql[index..].ends_with("*/") {
                    return Err(DbError::InvalidSources(
                        "unterminated block comment".to_owned(),
                    ));
                }
                index = end;
            }
            b';' => {
                let statement = sql[statement_start..index].trim();
                if !statement.is_empty() {
                    statements.push(statement.to_owned());
                }
                index += 1;
                statement_start = index;
            }
            _ => index += 1,
        }
    }
    let tail = sql[statement_start..].trim();
    if !tail.is_empty() {
        statements.push(tail.to_owned());
    }
    Ok(statements)
}

fn validate_sources_tokens(tokens: &[Token]) -> Result<(), DbError> {
    let word_at = |index: usize| -> Option<String> {
        match tokens.get(index).map(|token| &token.kind) {
            Some(TokenKind::Word(word)) => Some(word.to_ascii_lowercase()),
            _ => None,
        }
    };

    if word_at(0).as_deref() != Some("create") {
        return Err(DbError::InvalidSources(
            "sources.sql may only contain CREATE VIEW statements".to_owned(),
        ));
    }
    let mut index = 1;
    if word_at(index).as_deref() == Some("or") {
        if word_at(index + 1).as_deref() != Some("replace") {
            return Err(DbError::InvalidSources(
                "expected CREATE OR REPLACE VIEW".to_owned(),
            ));
        }
        index += 2;
    }
    if matches!(word_at(index).as_deref(), Some("temp") | Some("temporary")) {
        index += 1;
    }
    if word_at(index).as_deref() != Some("view") {
        return Err(DbError::InvalidSources(
            "sources.sql may only contain CREATE VIEW statements".to_owned(),
        ));
    }
    index += 1;
    if tokens.len() <= index {
        return Err(DbError::InvalidSources(
            "CREATE VIEW is missing a view name and query".to_owned(),
        ));
    }
    // Require an AS clause with a SELECT body so arbitrary statements cannot
    // hide behind a view declaration.
    let mut found_as = false;
    let mut found_select = false;
    for token in &tokens[index..] {
        if let TokenKind::Word(word) = &token.kind {
            let lower = word.to_ascii_lowercase();
            if lower == "as" && !found_as {
                found_as = true;
            } else if found_as && (lower == "select" || lower == "with") {
                found_select = true;
                break;
            }
        }
    }
    if !found_as || !found_select {
        return Err(DbError::InvalidSources(
            "CREATE VIEW must be defined with `AS SELECT` or `AS WITH`".to_owned(),
        ));
    }
    Ok(())
}

struct RewrittenStatement {
    sql: String,
    allowed_paths: Vec<String>,
    allowed_directories: Vec<String>,
}

#[derive(Debug, Clone)]
struct CallContext {
    open_depth: usize,
    saw_top_level_comma: bool,
}

fn rewrite_source_statement(
    sql: &str,
    tokens: &[Token],
    root: Option<&Path>,
) -> Result<RewrittenStatement, DbError> {
    let mut allow_paths = Vec::new();
    let mut allow_directories = Vec::new();
    let mut rewrites: Vec<(usize, usize, String)> = Vec::new();
    let mut call_stack: Vec<CallContext> = Vec::new();
    let mut depth: usize = 0;

    for (index, token) in tokens.iter().enumerate() {
        match &token.kind {
            TokenKind::LParen => {
                let is_file_call = index > 0
                    && matches!(
                        &tokens[index - 1].kind,
                        TokenKind::Word(word) if is_external_access_function(&word.to_ascii_lowercase())
                    );
                if is_file_call {
                    call_stack.push(CallContext {
                        open_depth: depth,
                        saw_top_level_comma: false,
                    });
                }
                depth += 1;
            }
            TokenKind::RParen => {
                depth = depth.saturating_sub(1);
                if call_stack
                    .last()
                    .is_some_and(|context| context.open_depth == depth)
                {
                    call_stack.pop();
                }
            }
            TokenKind::Comma => {
                if let Some(context) = call_stack.last_mut() {
                    if depth == context.open_depth + 1 {
                        context.saw_top_level_comma = true;
                    }
                }
            }
            TokenKind::String(value) => {
                let in_first_argument = call_stack
                    .last()
                    .is_some_and(|context| !context.saw_top_level_comma)
                    && depth > call_stack.last().map_or(0, |context| context.open_depth);
                let is_replacement_scan = index > 0
                    && matches!(
                        &tokens[index - 1].kind,
                        TokenKind::Word(word) if {
                            let lower = word.to_ascii_lowercase();
                            lower == "from" || lower == "join"
                        }
                    );
                if !in_first_argument && !is_replacement_scan {
                    continue;
                }
                if value.is_empty() || value.contains("://") {
                    continue;
                }
                let raw_path = Path::new(value.as_str());
                let resolved = if raw_path.is_absolute() {
                    raw_path.to_path_buf()
                } else if let Some(root) = root {
                    root.join(raw_path)
                } else {
                    return Err(DbError::InvalidSources(format!(
                        "relative source path `{value}` requires a repository root"
                    )));
                };
                let resolved = absolutize(&resolved)?;
                let resolved_string = path_to_string(&resolved)?;

                if is_glob_pattern(&resolved_string) {
                    let directory = glob_base_directory(&resolved_string);
                    allow_directories.push(path_to_string(&directory)?);
                } else if resolved.is_dir() || value.ends_with('/') {
                    allow_directories.push(resolved_string.clone());
                } else {
                    allow_paths.push(resolved_string.clone());
                }

                let literal = quote_sql_string(&resolved_string).ok_or_else(|| {
                    DbError::InvalidSources("source path contains a NUL byte".to_owned())
                })?;
                rewrites.push((token.start, token.end, literal));
            }
            _ => {}
        }
    }

    let mut rewritten = String::with_capacity(sql.len());
    let mut cursor = 0;
    rewrites.sort_by_key(|(start, _, _)| *start);
    for (start, end, replacement) in rewrites {
        if start < cursor {
            continue;
        }
        rewritten.push_str(&sql[cursor..start]);
        rewritten.push_str(&replacement);
        cursor = end;
    }
    rewritten.push_str(&sql[cursor..]);

    Ok(RewrittenStatement {
        sql: rewritten,
        allowed_paths: allow_paths,
        allowed_directories: allow_directories,
    })
}

fn is_glob_pattern(path: &str) -> bool {
    path.contains('*') || path.contains('?') || path.contains('[')
}

fn glob_base_directory(pattern: &str) -> PathBuf {
    let wildcard = pattern.find(['*', '?', '[']).unwrap_or(pattern.len());
    let prefix = &pattern[..wildcard];
    let base = match prefix.rfind('/') {
        Some(position) => &prefix[..=position],
        None => "",
    };
    PathBuf::from(base)
}

fn effective_root(config: &SandboxConfig) -> Result<Option<PathBuf>, DbError> {
    if let Some(root) = &config.root {
        return Ok(Some(absolutize(root)?));
    }
    if let Some(sources) = &config.sources {
        let absolute_sources = absolutize(sources)?;
        return Ok(absolute_sources.parent().map(Path::to_path_buf));
    }
    Ok(None)
}

fn validate_limits(limits: &ResourceLimits) -> Result<(), DbError> {
    if limits.memory_limit.trim().is_empty() {
        return Err(DbError::InvalidSources(
            "memory_limit must not be empty".to_owned(),
        ));
    }
    if limits.threads <= 0 {
        return Err(DbError::InvalidSources(
            "threads must be a positive integer".to_owned(),
        ));
    }
    Ok(())
}

fn absolutize(path: &Path) -> Result<PathBuf, DbError> {
    std::path::absolute(path).map_err(|source| DbError::Io {
        path: Some(path.to_path_buf()),
        source,
    })
}

fn path_to_string(path: &Path) -> Result<String, DbError> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        DbError::InvalidSources(format!("path is not valid UTF-8: {}", path.display()))
    })
}

fn sql_value_from_ref(value: ValueRef<'_>) -> SqlValue {
    match value {
        ValueRef::Null => SqlValue::Null,
        ValueRef::Boolean(value) => SqlValue::Bool(value),
        ValueRef::TinyInt(value) => SqlValue::Integer(i64::from(value)),
        ValueRef::SmallInt(value) => SqlValue::Integer(i64::from(value)),
        ValueRef::Int(value) => SqlValue::Integer(i64::from(value)),
        ValueRef::BigInt(value) => SqlValue::Integer(value),
        ValueRef::UTinyInt(value) => SqlValue::Integer(i64::from(value)),
        ValueRef::USmallInt(value) => SqlValue::Integer(i64::from(value)),
        ValueRef::UInt(value) => SqlValue::Integer(i64::from(value)),
        ValueRef::UBigInt(value) => i64::try_from(value)
            .map(SqlValue::Integer)
            .unwrap_or_else(|_| SqlValue::Other(value.to_string())),
        ValueRef::Float(value) => SqlValue::Float(f64::from(value)),
        ValueRef::Double(value) => SqlValue::Float(value),
        ValueRef::Text(bytes) => SqlValue::Text(String::from_utf8_lossy(bytes).into_owned()),
        other => SqlValue::Other(format!("{other:?}")),
    }
}

#[derive(Debug)]
struct TempDatabase {
    directory: PathBuf,
}

impl TempDatabase {
    fn new() -> Result<(Self, PathBuf), DbError> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let directory = std::env::temp_dir().join(format!(
            "decided-duckdb-{}-{}-{}",
            std::process::id(),
            nanos,
            id
        ));
        fs::create_dir_all(&directory).map_err(|source| DbError::Io {
            path: Some(directory.clone()),
            source,
        })?;
        let db_path = directory.join("execution.duckdb");
        Ok((
            Self {
                directory: directory.clone(),
            },
            db_path,
        ))
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_dirs() -> (PathBuf, PathBuf, PathBuf) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let base =
            std::env::temp_dir().join(format!("decided-db-unit-{}-{}", std::process::id(), id));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let csv = data_dir.join("imu.csv");
        fs::write(&csv, "dt_us,noise_rms\n1000,0.01\n1000,0.02\n").unwrap();
        let sources = base.join("sources.sql");
        fs::write(
            &sources,
            "CREATE VIEW imu AS SELECT * FROM read_csv_auto('data/imu.csv');\n",
        )
        .unwrap();
        (base, csv, sources)
    }

    struct FixtureGuard(PathBuf);
    impl Drop for FixtureGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parameter_substitution_handles_as_of_values_and_quotes() {
        let params = QueryParams::new()
            .with_as_of("2026-12-28T00:00:00")
            .with_value("imu_cutoff", SqlValue::Float(40.0))
            .with_value("label", SqlValue::Text("O'Brien".to_owned()))
            .with_value("flag", SqlValue::Bool(true))
            .with_value("nothing", SqlValue::Null);

        let prepared = prepare_query(
            "SELECT $as_of::TIMESTAMP, $imu_cutoff, $label, $flag, $nothing",
            &params,
        )
        .unwrap();
        assert_eq!(
            prepared,
            "SELECT '2026-12-28T00:00:00'::TIMESTAMP, 40.0, 'O''Brien', TRUE, NULL"
        );

        // Placeholders inside string literals and comments are untouched.
        let untouched = prepare_query(
            "SELECT '$imu_cutoff' -- $imu_cutoff\n/* $imu_cutoff */ WHERE $imu_cutoff > 0",
            &params,
        )
        .unwrap();
        assert!(untouched.contains("'$imu_cutoff'"));
        assert!(untouched.contains("-- $imu_cutoff"));
        assert!(untouched.contains("/* $imu_cutoff */"));
        assert!(untouched.contains("WHERE 40.0 > 0"));

        // Positional bind placeholders are preserved.
        let positional = prepare_query("SELECT $1, $2", &params).unwrap();
        assert_eq!(positional, "SELECT $1, $2");

        let missing = prepare_query("SELECT $missing", &params).unwrap_err();
        assert!(missing.to_string().contains("missing"), "{missing}");

        let missing_as_of = prepare_query("SELECT $as_of", &QueryParams::new()).unwrap_err();
        assert!(
            missing_as_of.to_string().contains("as_of"),
            "{missing_as_of}"
        );

        let invalid = prepare_query(
            "SELECT $bad",
            &QueryParams::new().with_value("bad", SqlValue::Float(f64::NAN)),
        )
        .unwrap_err();
        assert!(invalid.to_string().contains("bad"), "{invalid}");
    }

    #[test]
    fn validation_rejects_non_select_and_multi_statement() {
        let params = QueryParams::new();
        for invalid in [
            "DELETE FROM imu",
            "INSERT INTO imu VALUES (1)",
            "CREATE TABLE t(x INT)",
            "DROP TABLE imu",
            "PRAGMA database_list",
            "ATTACH 'x.db' AS x",
            "SET threads = 8",
            "EXPLAIN SELECT 1",
            "",
            "  -- only a comment\n",
            "SELECT 1; SELECT 2",
            "SELECT 1;;",
            "WITH x AS (SELECT 1) DELETE FROM imu",
            "SELECT * FROM read_csv_auto('/etc/passwd')",
            "SELECT * FROM glob('/tmp/*')",
            "SELECT * FROM 'data/imu.csv'",
        ] {
            let result = prepare_query(invalid, &params);
            assert!(result.is_err(), "expected rejection for: {invalid:?}");
        }

        for valid in [
            "SELECT 1",
            "select 1;",
            "SELECT ';' AS semicolon",
            "WITH x AS (SELECT 1 AS v) SELECT * FROM x",
            "SELECT count(*) FROM (SELECT 1)",
            "SELECT 1 -- trailing comment\n",
        ] {
            let result = prepare_query(valid, &params);
            assert!(
                result.is_ok(),
                "expected acceptance for {valid:?}: {result:?}"
            );
        }
    }

    #[test]
    fn sources_sql_requires_create_view_statements() {
        let statement = |sql: &str| prepare_sources(sql, Some(Path::new("/tmp")));

        let ok = statement(
            "-- comment\nCREATE VIEW a AS SELECT 1;\nCREATE OR REPLACE TEMP VIEW b AS SELECT * FROM a;\n",
        )
        .unwrap();
        assert_eq!(ok.statements.len(), 2);

        for invalid in [
            "ATTACH 'other.db' AS other;",
            "CREATE TABLE t (x INT);",
            "COPY (SELECT 1) TO 'out.csv';",
            "PRAGMA enable_profiling;",
            "SET enable_external_access = true;",
            "CREATE VIEW broken;",
        ] {
            assert!(
                statement(invalid).is_err(),
                "expected invalid sources.sql for: {invalid:?}"
            );
        }
    }

    #[test]
    fn lockdown_settings_are_applied_locked_and_read_only() {
        let (base, _csv, sources) = fixture_dirs();
        let _guard = FixtureGuard(base.clone());

        let config = SandboxConfig::new().with_sources(&sources);
        let executor = DuckDbExecutor::open(config).unwrap();

        let read_setting = |name: &str| -> SqlValue {
            let output = executor
                .execute_select(
                    &format!("SELECT current_setting('{name}')"),
                    &QueryParams::new(),
                )
                .unwrap();
            output.rows[0][0].clone()
        };

        assert_eq!(
            read_setting("access_mode"),
            SqlValue::Text("read_only".into())
        );
        assert_eq!(read_setting("threads"), SqlValue::Integer(2));
        assert_eq!(
            read_setting("temp_directory"),
            SqlValue::Text(String::new())
        );
        assert_eq!(
            read_setting("max_temp_directory_size"),
            SqlValue::Text("0 bytes".into())
        );
        assert_eq!(read_setting("lock_configuration"), SqlValue::Bool(true));
        assert_eq!(
            read_setting("enable_external_access"),
            SqlValue::Bool(false)
        );

        // 256MB decimal is reported by DuckDB as roughly 244 MiB.
        let memory_limit = match read_setting("memory_limit") {
            SqlValue::Text(value) => value,
            other => panic!("unexpected memory_limit value: {other:?}"),
        };
        assert!(
            memory_limit.ends_with("MiB") || memory_limit.ends_with("MB"),
            "unexpected memory_limit: {memory_limit}"
        );
        let numeric: f64 = memory_limit
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(numeric > 0.0 && numeric <= 256.0, "limit: {memory_limit}");
        assert_eq!(executor.limits().threads, 2);

        // Configuration cannot be loosened after setup.
        let lock_error = executor
            .connection
            .execute_batch("SET threads = 8")
            .unwrap_err()
            .to_string();
        assert!(
            lock_error.to_ascii_lowercase().contains("locked"),
            "expected locked error, got: {lock_error}"
        );
        let external_error = executor
            .connection
            .execute_batch("SET enable_external_access = true")
            .unwrap_err()
            .to_string();
        assert!(
            external_error.to_ascii_lowercase().contains("locked"),
            "expected locked error, got: {external_error}"
        );

        // The database is genuinely opened read-only.
        let write_error = executor
            .connection
            .execute_batch("CREATE TABLE t (x INT)")
            .unwrap_err()
            .to_string();
        assert!(
            write_error.to_ascii_lowercase().contains("read-only")
                || write_error.to_ascii_lowercase().contains("read_only"),
            "expected read-only error, got: {write_error}"
        );

        // Even bypassing query validation, DuckDB blocks undeclared file access.
        let secret = base.join("secret.csv");
        fs::write(&secret, "a\n9\n").unwrap();
        let direct_error = executor
            .connection
            .execute_batch("SELECT * FROM read_csv_auto('/tmp/definitely-not-declared.csv')");
        if let Err(error) = direct_error {
            let message = error.to_string().to_ascii_lowercase();
            assert!(
                message.contains("disabled") || message.contains("permission"),
                "unexpected direct access error: {error}"
            );
        } else {
            panic!("undeclared external access unexpectedly succeeded");
        }
        // And the declared view still works through the locked connection.
        let count = executor
            .connection
            .query_row("SELECT count(*) FROM imu", [], |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn relative_source_paths_are_resolved_and_allowed() {
        let (base, csv, sources) = fixture_dirs();
        let _guard = FixtureGuard(base.clone());

        let executor = DuckDbExecutor::open(SandboxConfig::new().with_sources(&sources)).unwrap();
        let outcome = executor.run_check("SELECT * FROM imu", &QueryParams::new());
        assert_eq!(
            outcome,
            CheckOutcome::Fail {
                failure: CheckFailure::ReturnedRows { row_count: 2 }
            }
        );

        // The rewritten view uses the absolute path and allowlist contains it.
        let allowed = executor
            .execute_select(
                "SELECT current_setting('allowed_paths')",
                &QueryParams::new(),
            )
            .unwrap();
        let allowed_text = format!("{:?}", allowed.rows[0][0]);
        let csv_string = csv.to_str().unwrap();
        assert!(
            allowed_text.contains(csv_string),
            "expected {csv_string} in {allowed_text}"
        );
    }
}
