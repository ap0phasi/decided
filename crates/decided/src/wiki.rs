//! Line-oriented Markdown wiki note parsing.
//!
//! A wiki is a flat directory of `<id>.md` notes. The filename stem is the
//! note ID and must be usable both as a Rust identifier-like ID and as a SQL
//! parameter (ASCII letters, digits, and underscores, not starting with a
//! digit). Note bodies may contain:
//!
//! - `[[x]]` mentions and `![[x]]` justification ("rests on") links;
//! - `{{id}}` prose substitutions that read code values by ID;
//! - named fenced SQL blocks introduced by ```` ```sql check=<name> ```` or
//!   ```` ```sql ready=<name> ````;
//! - `$id` parameters inside SQL blocks (with `$as_of` reserved as the run
//!   timestamp parameter).
//!
//! Notes never carry values of their own. Substitutions and SQL parameters
//! must be note IDs, SQL blocks must be single read-only `SELECT` statements,
//! and path-like or assignment-like parameter/substitution syntax is rejected
//! during parsing.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::graph::{Graph, GraphErrors};

/// A single parsed wiki note.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    /// Note ID derived from the filename stem (or supplied to [`parse_note`]).
    pub id: String,
    /// Optional source path for diagnostics.
    pub path: Option<PathBuf>,
    /// Raw Markdown source of the note.
    pub source: String,
    /// `[[x]]` mentions in source order.
    pub mentions: Vec<Link>,
    /// `![[x]]` justification edges in source order.
    pub justifications: Vec<Link>,
    /// `{{id}}` prose substitutions in source order.
    pub substitutions: Vec<Substitution>,
    /// Named `sql check=` / `sql ready=` fenced blocks in source order.
    pub sql_blocks: Vec<SqlBlock>,
    /// Named `proof check=` fenced blocks in source order.
    pub proof_blocks: Vec<ProofBlock>,
    /// Named `artifact name=` fenced blocks in source order.
    pub artifacts: Vec<ArtifactBlock>,
}

impl Note {
    /// Iterate over `sql check=` blocks.
    pub fn check_blocks(&self) -> impl Iterator<Item = &SqlBlock> {
        self.sql_blocks
            .iter()
            .filter(|block| block.kind == SqlBlockKind::Check)
    }

    /// Iterate over `sql ready=` blocks.
    pub fn ready_blocks(&self) -> impl Iterator<Item = &SqlBlock> {
        self.sql_blocks
            .iter()
            .filter(|block| block.kind == SqlBlockKind::Ready)
    }

    /// Find a named SQL block of either kind.
    pub fn sql_block(&self, name: &str) -> Option<&SqlBlock> {
        self.sql_blocks.iter().find(|block| block.name == name)
    }

    /// Find a named `sql check=` block.
    pub fn check_block(&self, name: &str) -> Option<&SqlBlock> {
        self.check_blocks().find(|block| block.name == name)
    }

    /// Find a named `sql ready=` block.
    pub fn ready_block(&self, name: &str) -> Option<&SqlBlock> {
        self.ready_blocks().find(|block| block.name == name)
    }

    /// Iterate over named `proof check=` blocks.
    pub fn proof_blocks(&self) -> impl Iterator<Item = &ProofBlock> {
        self.proof_blocks.iter()
    }

    /// Find a named `proof check=` block.
    pub fn proof_block(&self, name: &str) -> Option<&ProofBlock> {
        self.proof_blocks.iter().find(|block| block.name == name)
    }

    /// Iterate over named `artifact name=` blocks.
    pub fn artifact_blocks(&self) -> impl Iterator<Item = &ArtifactBlock> {
        self.artifacts.iter()
    }

    /// Find a named `artifact name=` block.
    pub fn artifact_block(&self, name: &str) -> Option<&ArtifactBlock> {
        self.artifacts.iter().find(|block| block.name == name)
    }
}

/// A named fenced artifact block declaring a provenance artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactBlock {
    /// Artifact name from `artifact name=<name>`.
    pub name: String,
    /// Descriptive command text; never executed.
    pub command: String,
    /// Relative source paths covered by the artifact, in declaration order.
    pub sources: Vec<String>,
    /// 1-based line number of the opening fence.
    pub line: usize,
}

/// A named fenced proof block declaring an external proof obligation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofBlock {
    /// Check name from `proof check=<name>`.
    pub name: String,
    /// Component under proof, e.g. a Rust module path.
    pub component: String,
    /// Proof harness entry point.
    pub harness: String,
    /// Relative source paths covered by the proof, in declaration order.
    pub sources: Vec<String>,
    /// Free-form command that runs the proof harness.
    pub command: String,
    /// 1-based line number of the opening fence.
    pub line: usize,
}

/// A mention (`[[x]]`) or justification (`![[x]]`) link target.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    /// Target note ID.
    pub target: String,
    /// 1-based source line number.
    pub line: usize,
    /// 1-based character column of the opening delimiter.
    pub column: usize,
}

/// A prose code-value substitution (`{{id}}`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Substitution {
    /// Note ID whose value is substituted into the prose.
    pub id: String,
    /// 1-based source line number.
    pub line: usize,
    /// 1-based character column of the opening `{{`.
    pub column: usize,
}

/// Kind of named SQL block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SqlBlockKind {
    /// `sql check=<name>` — any returned row is a failure.
    Check,
    /// `sql ready=<name>` — rows mean the open decision has input ready.
    Ready,
}

impl SqlBlockKind {
    /// Lowercase keyword used in note headers.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Ready => "ready",
        }
    }
}

/// A named fenced SQL block and the parameters referenced by its query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlBlock {
    /// Block kind (`check` or `ready`).
    pub kind: SqlBlockKind,
    /// Block name from `check=<name>` / `ready=<name>`.
    pub name: String,
    /// SQL body without the surrounding fences or trailing newline.
    pub sql: String,
    /// 1-based line number of the opening fence.
    pub line: usize,
    /// `$id` parameters referenced by the SQL body, in source order.
    pub parameters: Vec<SqlParameter>,
}

impl SqlBlock {
    /// Iterate over code-value parameters, excluding the built-in `$as_of`.
    pub fn code_parameters(&self) -> impl Iterator<Item = &SqlParameter> {
        self.parameters.iter().filter(|param| param.name != "as_of")
    }
}

/// A `$id` parameter referenced inside a SQL block.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SqlParameter {
    /// Parameter name without the leading `$`.
    pub name: String,
    /// 1-based source line number.
    pub line: usize,
    /// 1-based character column of the `$`.
    pub column: usize,
}

/// A parsed wiki: notes keyed by ID, sorted for deterministic iteration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wiki {
    /// Notes keyed by note ID.
    pub notes: BTreeMap<String, Note>,
}

impl Wiki {
    /// Create an empty wiki.
    pub fn new() -> Self {
        Self::default()
    }

    /// Load and parse every top-level `.md` file in `root`.
    ///
    /// The filename stem is the note ID. Non-Markdown entries and
    /// subdirectories are ignored; invalid IDs and parse errors fail the load.
    pub fn load_dir(root: impl AsRef<Path>) -> Result<Self, WikiError> {
        let root = root.as_ref();
        let entries = fs::read_dir(root).map_err(|err| WikiError::Io {
            path: root.to_path_buf(),
            message: err.to_string(),
        })?;

        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|err| WikiError::Io {
                path: root.to_path_buf(),
                message: err.to_string(),
            })?;
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                paths.push(path);
            }
        }
        paths.sort();

        let mut notes = BTreeMap::new();
        for path in paths {
            let note = parse_note_file(&path)?;
            if let Some(existing) = notes.insert(note.id.clone(), note.clone()) {
                let _ = existing;
                // A flat directory cannot normally contain duplicate stems, but
                // keep the invariant explicit if loading behavior changes.
                return Err(WikiError::Parse {
                    note_id: note.id,
                    path: Some(path),
                    line: 0,
                    message: "duplicate note ID".to_string(),
                });
            }
        }
        Ok(Self { notes })
    }

    /// Alias for [`Wiki::load_dir`].
    pub fn parse_dir(root: impl AsRef<Path>) -> Result<Self, WikiError> {
        Self::load_dir(root)
    }

    /// Look up a note by ID.
    pub fn get(&self, id: &str) -> Option<&Note> {
        self.notes.get(id)
    }

    /// Whether a note with `id` exists.
    pub fn contains(&self, id: &str) -> bool {
        self.notes.contains_key(id)
    }

    /// Iterate over note IDs in sorted order.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.notes.keys().map(String::as_str)
    }

    /// Number of notes in the wiki.
    pub fn len(&self) -> usize {
        self.notes.len()
    }

    /// Whether the wiki contains no notes.
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    /// Validate links and justification cycles and build a graph with no call
    /// sites.
    pub fn build_graph(&self) -> Result<Graph, GraphErrors> {
        Graph::from_wiki(self)
    }
}

/// Parse a note from source text with an explicit ID.
pub fn parse_note(id: &str, source: &str) -> Result<Note, WikiError> {
    parse_note_inner(id, None, source)
}

/// Parse a note from a Markdown file, deriving the ID from its filename stem.
pub fn parse_note_file(path: impl AsRef<Path>) -> Result<Note, WikiError> {
    let path = path.as_ref();
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| WikiError::InvalidNoteId {
            note_id: path.display().to_string(),
            reason: "note filename must be valid UTF-8".to_string(),
        })?;
    let source = fs::read_to_string(path).map_err(|err| WikiError::Io {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    parse_note_inner(stem, Some(path), &source)
}

/// Validate a note ID for use as a filename stem, substitution, link target,
/// SQL parameter, and Rust identifier-like binding.
///
/// IDs are non-empty ASCII strings containing only letters, digits, and
/// underscores, and must not start with a digit.
pub fn validate_note_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("note IDs cannot be empty".to_string());
    }

    let mut chars = id.chars();
    let first = chars.next().expect("non-empty ID checked above");
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(format!(
            "invalid note ID `{id}`: note IDs must start with an ASCII letter or underscore"
        ));
    }
    if let Some(bad) = chars.find(|ch| !(ch.is_ascii_alphanumeric() || *ch == '_')) {
        return Err(format!(
            "invalid note ID `{id}`: character `{bad}` is not allowed; use ASCII letters, digits, and underscores"
        ));
    }
    Ok(())
}

/// Errors produced while loading or parsing wiki notes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WikiError {
    /// Filesystem failure while reading the wiki directory or a note.
    Io {
        /// Path involved in the failure.
        path: PathBuf,
        /// Underlying error message.
        message: String,
    },
    /// Note ID derived from a filename (or passed explicitly) is invalid.
    InvalidNoteId {
        /// Offending ID or filename.
        note_id: String,
        /// Reason the ID was rejected.
        reason: String,
    },
    /// Line-oriented syntax error in a note.
    Parse {
        /// Note ID being parsed.
        note_id: String,
        /// Source path when parsing a file.
        path: Option<PathBuf>,
        /// 1-based line number (0 for file-level errors).
        line: usize,
        /// Human-readable diagnostic.
        message: String,
    },
}

impl WikiError {
    /// The note ID involved, when available.
    pub fn note_id(&self) -> Option<&str> {
        match self {
            Self::Io { .. } => None,
            Self::InvalidNoteId { note_id, .. } => Some(note_id),
            Self::Parse { note_id, .. } => Some(note_id),
        }
    }

    /// The source line involved, when available.
    pub fn line(&self) -> Option<usize> {
        match self {
            Self::Parse { line, .. } if *line > 0 => Some(*line),
            _ => None,
        }
    }
}

impl fmt::Display for WikiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(
                    f,
                    "failed to read wiki path `{}`: {message}",
                    path.display()
                )
            }
            Self::InvalidNoteId { note_id, reason } => {
                write!(f, "invalid note ID `{note_id}`: {reason}")
            }
            Self::Parse {
                note_id,
                path,
                line,
                message,
            } => {
                if let Some(path) = path {
                    write!(f, "note `{note_id}` ({}:{line}): {message}", path.display())
                } else if *line > 0 {
                    write!(f, "note `{note_id}` (line {line}): {message}")
                } else {
                    write!(f, "note `{note_id}`: {message}")
                }
            }
        }
    }
}

impl std::error::Error for WikiError {}

fn parse_note_inner(id: &str, path: Option<&Path>, source: &str) -> Result<Note, WikiError> {
    validate_note_id(id).map_err(|reason| WikiError::InvalidNoteId {
        note_id: id.to_string(),
        reason,
    })?;

    let mut note = Note {
        id: id.to_string(),
        path: path.map(Path::to_path_buf),
        source: source.to_string(),
        ..Note::default()
    };

    let source_path = path.map(Path::to_path_buf);
    let mut fence: Option<OpenFence> = None;

    for (index, line) in source.lines().enumerate() {
        let line_no = index + 1;

        if let Some(open) = &mut fence {
            if is_fence_close(line, open.ch, open.count) {
                let finished = fence.take().expect("fence checked above");
                match finished.header {
                    Some(FenceHeader::Sql(sql_header)) => {
                        let sql_lines: Vec<String> = finished
                            .lines
                            .iter()
                            .map(|(_, line)| line.clone())
                            .collect();
                        let line_numbers: Vec<usize> =
                            finished.lines.iter().map(|(line_no, _)| *line_no).collect();
                        let sql = sql_lines.join("\n");
                        let block = parse_sql_block(
                            id,
                            source_path.as_deref(),
                            finished.line,
                            &sql,
                            &line_numbers,
                            sql_header.kind,
                            sql_header.name,
                        )?;
                        if note
                            .sql_blocks
                            .iter()
                            .any(|existing| existing.name == block.name)
                        {
                            return Err(parse_error(
                                id,
                                source_path.as_deref(),
                                finished.line,
                                format!("duplicate SQL block name `{}`", block.name),
                            ));
                        }
                        note.sql_blocks.push(block);
                    }
                    Some(FenceHeader::Proof { name }) => {
                        let block = parse_proof_block(
                            id,
                            source_path.as_deref(),
                            finished.line,
                            name,
                            &finished.lines,
                        )?;
                        if note
                            .proof_blocks
                            .iter()
                            .any(|existing| existing.name == block.name)
                        {
                            return Err(parse_error(
                                id,
                                source_path.as_deref(),
                                finished.line,
                                format!("duplicate proof block name `{}`", block.name),
                            ));
                        }
                        note.proof_blocks.push(block);
                    }
                    Some(FenceHeader::Artifact { name }) => {
                        let block = parse_artifact_block(
                            id,
                            source_path.as_deref(),
                            finished.line,
                            name,
                            &finished.lines,
                        )?;
                        if note
                            .artifacts
                            .iter()
                            .any(|existing| existing.name == block.name)
                        {
                            return Err(parse_error(
                                id,
                                source_path.as_deref(),
                                finished.line,
                                format!("duplicate artifact block name `{}`", block.name),
                            ));
                        }
                        note.artifacts.push(block);
                    }
                    None => {}
                }
                continue;
            }

            open.lines.push((line_no, line.to_string()));
            continue;
        }

        if let Some((ch, count, info)) = parse_fence_open(line) {
            let header = parse_fence_info(id, source_path.as_deref(), line_no, &info)?;
            fence = Some(OpenFence {
                ch,
                count,
                line: line_no,
                header,
                lines: Vec::new(),
            });
            continue;
        }

        scan_prose_line(id, source_path.as_deref(), line_no, line, &mut note)?;
    }

    if let Some(open) = fence {
        let kind = match open.header {
            Some(FenceHeader::Sql(_)) => "SQL ",
            Some(FenceHeader::Proof { .. }) => "proof ",
            Some(FenceHeader::Artifact { .. }) => "artifact ",
            None => "",
        };
        return Err(parse_error(
            id,
            source_path.as_deref(),
            open.line,
            format!("unterminated {kind}fenced block"),
        ));
    }

    Ok(note)
}

struct OpenFence {
    ch: char,
    count: usize,
    line: usize,
    header: Option<FenceHeader>,
    lines: Vec<(usize, String)>,
}

enum FenceHeader {
    Sql(SqlHeader),
    Proof { name: String },
    Artifact { name: String },
}

struct SqlHeader {
    kind: SqlBlockKind,
    name: String,
}

fn parse_error(
    note_id: &str,
    path: Option<&Path>,
    line: usize,
    message: impl Into<String>,
) -> WikiError {
    WikiError::Parse {
        note_id: note_id.to_string(),
        path: path.map(Path::to_path_buf),
        line,
        message: message.into(),
    }
}

fn parse_fence_open(line: &str) -> Option<(char, usize, String)> {
    let trimmed = line.trim_start();
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed
        .chars()
        .take_while(|candidate| *candidate == ch)
        .count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count..].trim().to_string();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch, count, info))
}

fn is_fence_close(line: &str, ch: char, opening_count: usize) -> bool {
    let trimmed = line.trim_start();
    let count = trimmed
        .chars()
        .take_while(|candidate| *candidate == ch)
        .count();
    count >= opening_count && trimmed[count..].trim().is_empty()
}

fn parse_fence_info(
    note_id: &str,
    path: Option<&Path>,
    line: usize,
    info: &str,
) -> Result<Option<FenceHeader>, WikiError> {
    let trimmed = info.trim();
    if trimmed.is_empty() || trimmed == "sql" || trimmed == "proof" || trimmed == "artifact" {
        if trimmed == "sql" {
            return Err(parse_error(
                note_id,
                path,
                line,
                "SQL fenced blocks must be named as `sql check=<name>` or `sql ready=<name>`",
            ));
        }
        if trimmed == "proof" {
            return Err(parse_error(
                note_id,
                path,
                line,
                "proof fenced blocks must be named as `proof check=<name>`",
            ));
        }
        if trimmed == "artifact" {
            return Err(parse_error(
                note_id,
                path,
                line,
                "artifact fenced blocks must be named as `artifact name=<name>`",
            ));
        }
        return Ok(None);
    }

    let mut parts = trimmed.split_whitespace();
    let first = parts.next().unwrap_or_default();
    if first != "sql" && first != "proof" && first != "artifact" {
        return Ok(None);
    }

    if first == "artifact" {
        let declaration = parts.next().ok_or_else(|| {
            parse_error(
                note_id,
                path,
                line,
                "artifact fenced blocks must be named as `artifact name=<name>`",
            )
        })?;
        if parts.next().is_some() {
            return Err(parse_error(
                note_id,
                path,
                line,
                format!("unexpected extra attributes in artifact fenced block header `{trimmed}`"),
            ));
        }
        let raw_name = declaration.strip_prefix("name=").ok_or_else(|| {
            parse_error(
                note_id,
                path,
                line,
                format!("artifact fenced block must declare `name=<name>`, found `{declaration}`"),
            )
        })?;
        validate_artifact_name(raw_name).map_err(|reason| {
            parse_error(
                note_id,
                path,
                line,
                format!("invalid artifact name `{raw_name}`: {reason}"),
            )
        })?;
        return Ok(Some(FenceHeader::Artifact {
            name: raw_name.to_string(),
        }));
    }

    if first == "proof" {
        let declaration = parts.next().ok_or_else(|| {
            parse_error(
                note_id,
                path,
                line,
                "proof fenced blocks must be named as `proof check=<name>`",
            )
        })?;
        if parts.next().is_some() {
            return Err(parse_error(
                note_id,
                path,
                line,
                format!("unexpected extra attributes in proof fenced block header `{trimmed}`"),
            ));
        }
        let raw_name = declaration.strip_prefix("check=").ok_or_else(|| {
            parse_error(
                note_id,
                path,
                line,
                format!("proof fenced block must declare `check=<name>`, found `{declaration}`"),
            )
        })?;
        validate_proof_check_name(raw_name).map_err(|reason| {
            parse_error(
                note_id,
                path,
                line,
                format!("invalid proof check name `{raw_name}`: {reason}"),
            )
        })?;
        return Ok(Some(FenceHeader::Proof {
            name: raw_name.to_string(),
        }));
    }

    let declaration = parts.next().ok_or_else(|| {
        parse_error(
            note_id,
            path,
            line,
            "SQL fenced blocks must be named as `sql check=<name>` or `sql ready=<name>`",
        )
    })?;
    if parts.next().is_some() {
        return Err(parse_error(
            note_id,
            path,
            line,
            format!("unexpected extra attributes in SQL fenced block header `{trimmed}`"),
        ));
    }

    let (kind, raw_name) = if let Some(name) = declaration.strip_prefix("check=") {
        (SqlBlockKind::Check, name)
    } else if let Some(name) = declaration.strip_prefix("ready=") {
        (SqlBlockKind::Ready, name)
    } else {
        return Err(parse_error(
            note_id,
            path,
            line,
            format!(
                "SQL fenced block must declare `check=<name>` or `ready=<name>`, found `{declaration}`"
            ),
        ));
    };

    validate_sql_block_name(raw_name).map_err(|reason| {
        parse_error(
            note_id,
            path,
            line,
            format!("invalid SQL block name `{raw_name}`: {reason}"),
        )
    })?;

    Ok(Some(FenceHeader::Sql(SqlHeader {
        kind,
        name: raw_name.to_string(),
    })))
}

fn validate_sql_block_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("block name cannot be empty".to_string());
    }
    if let Some(bad) = name
        .chars()
        .find(|ch| !(ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-'))
    {
        return Err(format!(
            "character `{bad}` is not allowed; use ASCII letters, digits, underscores, or hyphens"
        ));
    }
    Ok(())
}

fn validate_proof_check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("check name cannot be empty".to_string());
    }
    if let Some(bad) = name
        .chars()
        .find(|ch| !(ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-'))
    {
        return Err(format!(
            "character `{bad}` is not allowed; use ASCII letters, digits, underscores, or hyphens"
        ));
    }
    Ok(())
}

fn validate_artifact_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("artifact name cannot be empty".to_string());
    }
    if let Some(bad) = name
        .chars()
        .find(|ch| !(ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-'))
    {
        return Err(format!(
            "character `{bad}` is not allowed; use ASCII letters, digits, underscores, or hyphens"
        ));
    }
    Ok(())
}

fn parse_artifact_block(
    note_id: &str,
    path: Option<&Path>,
    opening_line: usize,
    name: String,
    lines: &[(usize, String)],
) -> Result<ArtifactBlock, WikiError> {
    let mut command: Option<String> = None;
    let mut sources: Option<Vec<String>> = None;

    for (line_no, raw) in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((raw_key, raw_value)) = trimmed.split_once('=') else {
            return Err(parse_error(
                note_id,
                path,
                *line_no,
                format!(
                    "malformed artifact block line in `{name}`: expected `key = value`, found `{trimmed}`"
                ),
            ));
        };
        let key = raw_key.trim();
        let value = raw_value.trim();
        if key.is_empty() {
            return Err(parse_error(
                note_id,
                path,
                *line_no,
                format!("malformed artifact block line in `{name}`: missing key before `=`"),
            ));
        }
        if value.is_empty() {
            return Err(parse_error(
                note_id,
                path,
                *line_no,
                format!("artifact block `{name}` key `{key}` must have a non-empty value"),
            ));
        }
        match key {
            "command" => {
                if command.replace(value.to_string()).is_some() {
                    return Err(parse_error(
                        note_id,
                        path,
                        *line_no,
                        format!("duplicate key `command` in artifact block `{name}`"),
                    ));
                }
            }
            "sources" => {
                if sources.is_some() {
                    return Err(parse_error(
                        note_id,
                        path,
                        *line_no,
                        format!("duplicate key `sources` in artifact block `{name}`"),
                    ));
                }
                sources = Some(parse_artifact_sources(
                    note_id, path, *line_no, &name, value,
                )?);
            }
            other => {
                return Err(parse_error(
                    note_id,
                    path,
                    *line_no,
                    format!(
                        "unknown key `{other}` in artifact block `{name}`; expected command or sources"
                    ),
                ));
            }
        }
    }

    let Some(command) = command else {
        return Err(parse_error(
            note_id,
            path,
            opening_line,
            format!("artifact block `{name}` is missing required key `command`"),
        ));
    };

    Ok(ArtifactBlock {
        name,
        command,
        sources: sources.unwrap_or_default(),
        line: opening_line,
    })
}

fn parse_proof_block(
    note_id: &str,
    path: Option<&Path>,
    opening_line: usize,
    name: String,
    lines: &[(usize, String)],
) -> Result<ProofBlock, WikiError> {
    let mut component: Option<String> = None;
    let mut harness: Option<String> = None;
    let mut sources: Option<Vec<String>> = None;
    let mut command: Option<String> = None;

    for (line_no, raw) in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((raw_key, raw_value)) = trimmed.split_once('=') else {
            return Err(parse_error(
                note_id,
                path,
                *line_no,
                format!(
                    "malformed proof block line in `{name}`: expected `key = value`, found `{trimmed}`"
                ),
            ));
        };
        let key = raw_key.trim();
        let value = raw_value.trim();
        if key.is_empty() {
            return Err(parse_error(
                note_id,
                path,
                *line_no,
                format!("malformed proof block line in `{name}`: missing key before `=`"),
            ));
        }
        if value.is_empty() {
            return Err(parse_error(
                note_id,
                path,
                *line_no,
                format!("proof block `{name}` key `{key}` must have a non-empty value"),
            ));
        }
        match key {
            "component" => {
                if component.replace(value.to_string()).is_some() {
                    return Err(parse_error(
                        note_id,
                        path,
                        *line_no,
                        format!("duplicate key `component` in proof block `{name}`"),
                    ));
                }
            }
            "harness" => {
                if harness.replace(value.to_string()).is_some() {
                    return Err(parse_error(
                        note_id,
                        path,
                        *line_no,
                        format!("duplicate key `harness` in proof block `{name}`"),
                    ));
                }
            }
            "sources" => {
                if sources.is_some() {
                    return Err(parse_error(
                        note_id,
                        path,
                        *line_no,
                        format!("duplicate key `sources` in proof block `{name}`"),
                    ));
                }
                sources = Some(parse_proof_sources(note_id, path, *line_no, &name, value)?);
            }
            "command" => {
                if command.replace(value.to_string()).is_some() {
                    return Err(parse_error(
                        note_id,
                        path,
                        *line_no,
                        format!("duplicate key `command` in proof block `{name}`"),
                    ));
                }
            }
            other => {
                return Err(parse_error(
                    note_id,
                    path,
                    *line_no,
                    format!(
                        "unknown key `{other}` in proof block `{name}`; expected component, harness, sources, or command"
                    ),
                ));
            }
        }
    }

    let required = [
        ("component", component.is_none()),
        ("harness", harness.is_none()),
        ("sources", sources.is_none()),
        ("command", command.is_none()),
    ];
    if let Some((missing, _)) = required.iter().find(|(_, missing)| *missing) {
        return Err(parse_error(
            note_id,
            path,
            opening_line,
            format!("proof block `{name}` is missing required key `{missing}`"),
        ));
    }

    Ok(ProofBlock {
        name,
        component: component.expect("required key checked"),
        harness: harness.expect("required key checked"),
        sources: sources.expect("required key checked"),
        command: command.expect("required key checked"),
        line: opening_line,
    })
}

fn parse_proof_sources(
    note_id: &str,
    path: Option<&Path>,
    line_no: usize,
    block_name: &str,
    raw: &str,
) -> Result<Vec<String>, WikiError> {
    parse_block_sources(note_id, path, line_no, "proof", block_name, raw)
}

fn parse_artifact_sources(
    note_id: &str,
    path: Option<&Path>,
    line_no: usize,
    block_name: &str,
    raw: &str,
) -> Result<Vec<String>, WikiError> {
    parse_block_sources(note_id, path, line_no, "artifact", block_name, raw)
}

fn parse_block_sources(
    note_id: &str,
    path: Option<&Path>,
    line_no: usize,
    block_kind: &str,
    block_name: &str,
    raw: &str,
) -> Result<Vec<String>, WikiError> {
    let mut sources = Vec::new();
    for segment in raw.split(',') {
        let source = segment.trim();
        if source.is_empty() {
            return Err(parse_error(
                note_id,
                path,
                line_no,
                format!("{block_kind} block `{block_name}` has an empty source path"),
            ));
        }
        let source_path = Path::new(source);
        if source_path.is_absolute() || source.starts_with('/') || source.starts_with('\\') {
            return Err(parse_error(
                note_id,
                path,
                line_no,
                format!(
                    "{block_kind} block `{block_name}` source path `{source}` must be relative to the wiki root"
                ),
            ));
        }
        for component in source_path.components() {
            match component {
                std::path::Component::ParentDir => {
                    return Err(parse_error(
                        note_id,
                        path,
                        line_no,
                        format!(
                            "{block_kind} block `{block_name}` source path `{source}` must not contain `..`"
                        ),
                    ));
                }
                std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                    return Err(parse_error(
                        note_id,
                        path,
                        line_no,
                        format!(
                            "{block_kind} block `{block_name}` source path `{source}` must be relative to the wiki root"
                        ),
                    ));
                }
                _ => {}
            }
        }
        sources.push(source.to_string());
    }
    Ok(sources)
}

fn parse_sql_block(
    note_id: &str,
    path: Option<&Path>,
    opening_line: usize,
    sql: &str,
    line_numbers: &[usize],
    kind: SqlBlockKind,
    name: String,
) -> Result<SqlBlock, WikiError> {
    let sql_line_number = |relative_line: usize| -> usize {
        line_numbers
            .get(relative_line)
            .copied()
            .unwrap_or(opening_line + 1 + relative_line)
    };

    validate_readonly_sql(note_id, path, opening_line, &name, sql, &sql_line_number)?;

    let parameters = scan_sql_parameters(note_id, path, sql, &sql_line_number)?;

    Ok(SqlBlock {
        kind,
        name,
        sql: sql.to_string(),
        line: opening_line,
        parameters,
    })
}

fn validate_readonly_sql<F>(
    note_id: &str,
    path: Option<&Path>,
    opening_line: usize,
    block_name: &str,
    sql: &str,
    sql_line_number: &F,
) -> Result<(), WikiError>
where
    F: Fn(usize) -> usize,
{
    let chars: Vec<char> = sql.chars().collect();
    let mut stripped = String::with_capacity(sql.len());
    let mut state = SqlLex::Normal;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            if state == SqlLex::LineComment {
                state = SqlLex::Normal;
            }
            stripped.push('\n');
            i += 1;
            continue;
        }

        match state {
            SqlLex::Normal => {
                if ch == '\'' {
                    stripped.push(' ');
                    state = SqlLex::Single;
                    i += 1;
                } else if ch == '"' {
                    stripped.push(' ');
                    state = SqlLex::Double;
                    i += 1;
                } else if ch == '-' && chars.get(i + 1) == Some(&'-') {
                    stripped.push(' ');
                    state = SqlLex::LineComment;
                    i += 2;
                } else if ch == '/' && chars.get(i + 1) == Some(&'*') {
                    stripped.push(' ');
                    state = SqlLex::BlockComment;
                    i += 2;
                } else {
                    stripped.push(ch);
                    i += 1;
                }
            }
            SqlLex::Single => {
                stripped.push(' ');
                if ch == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        stripped.push(' ');
                        i += 2;
                    } else {
                        state = SqlLex::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            SqlLex::Double => {
                stripped.push(' ');
                if ch == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        stripped.push(' ');
                        i += 2;
                    } else {
                        state = SqlLex::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            SqlLex::LineComment => {
                stripped.push(' ');
                if ch == '\n' {
                    state = SqlLex::Normal;
                }
                i += 1;
            }
            SqlLex::BlockComment => {
                stripped.push(' ');
                if ch == '*' && chars.get(i + 1) == Some(&'/') {
                    stripped.push(' ');
                    state = SqlLex::Normal;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
    }

    let code = stripped.trim();
    if code.is_empty() {
        return Err(parse_error(
            note_id,
            path,
            sql_line_number(0),
            format!(
                "SQL block `{block_name}` (opening line {opening_line}) must contain one read-only SELECT statement"
            ),
        ));
    }

    let statements: Vec<&str> = code
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if statements.len() != 1 {
        return Err(parse_error(
            note_id,
            path,
            sql_line_number(0),
            "SQL blocks must contain exactly one read-only SELECT statement; multiple statements are not allowed",
        ));
    }

    let statement = statements[0];
    let first_keyword = statement
        .chars()
        .take_while(|ch| ch.is_ascii_alphabetic() || *ch == '_')
        .collect::<String>()
        .to_ascii_uppercase();
    if first_keyword != "SELECT" && first_keyword != "WITH" {
        return Err(parse_error(
            note_id,
            path,
            sql_line_number(0),
            format!(
                "SQL block must be a read-only SELECT statement, found `{}`; notes cannot assign or mutate values",
                if first_keyword.is_empty() {
                    statement.chars().take(16).collect::<String>()
                } else {
                    first_keyword
                }
            ),
        ));
    }

    // A CTE query starts with WITH; make sure it does not hide a mutating
    // statement after the CTE definitions.
    if first_keyword == "WITH" {
        let mut word = String::new();
        for ch in statement.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                word.push(ch.to_ascii_uppercase());
            } else if !word.is_empty() {
                if is_mutating_sql_keyword(&word) {
                    return Err(parse_error(
                        note_id,
                        path,
                        sql_line_number(0),
                        format!(
                            "SQL block must be a read-only SELECT statement; `{word}` is not allowed"
                        ),
                    ));
                }
                word.clear();
            }
        }
        if is_mutating_sql_keyword(&word) {
            return Err(parse_error(
                note_id,
                path,
                sql_line_number(0),
                format!("SQL block must be a read-only SELECT statement; `{word}` is not allowed"),
            ));
        }
    }

    Ok(())
}

fn is_mutating_sql_keyword(word: &str) -> bool {
    crate::db::FORBIDDEN_SQL_KEYWORDS.contains(&word)
}

fn scan_sql_parameters<F>(
    note_id: &str,
    path: Option<&Path>,
    sql: &str,
    sql_line_number: &F,
) -> Result<Vec<SqlParameter>, WikiError>
where
    F: Fn(usize) -> usize,
{
    let chars: Vec<char> = sql.chars().collect();
    let mut state = SqlLex::Normal;
    let mut i = 0;
    let mut rel_line = 0;
    let mut column = 1;
    let mut parameters = Vec::new();

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            if state == SqlLex::LineComment {
                state = SqlLex::Normal;
            }
            rel_line += 1;
            column = 1;
            i += 1;
            continue;
        }

        match state {
            SqlLex::Normal => {
                if ch == '\'' {
                    state = SqlLex::Single;
                    i += 1;
                    column += 1;
                } else if ch == '"' {
                    state = SqlLex::Double;
                    i += 1;
                    column += 1;
                } else if ch == '-' && chars.get(i + 1) == Some(&'-') {
                    state = SqlLex::LineComment;
                    i += 2;
                    column += 2;
                } else if ch == '/' && chars.get(i + 1) == Some(&'*') {
                    state = SqlLex::BlockComment;
                    i += 2;
                    column += 2;
                } else if ch == '$' {
                    let param_column = column;
                    let param_line = sql_line_number(rel_line);
                    let next = chars.get(i + 1).copied();
                    match next {
                        Some(n) if n.is_ascii_alphabetic() || n == '_' => {
                            let mut j = i + 2;
                            while let Some(c) = chars.get(j).copied() {
                                if c.is_ascii_alphanumeric() || c == '_' {
                                    j += 1;
                                } else {
                                    break;
                                }
                            }
                            let name: String = chars[i + 1..j].iter().collect();
                            let after = chars.get(j).copied();
                            let bad_after = matches!(after, Some('/') | Some('\\') | Some('.'))
                                || (after == Some(':') && chars.get(j + 1) != Some(&':'));
                            if bad_after {
                                return Err(parse_error(
                                    note_id,
                                    path,
                                    param_line,
                                    format!(
                                        "invalid SQL parameter `${name}`: notes cannot name Rust variables or file paths; use underscore note IDs"
                                    ),
                                ));
                            }
                            parameters.push(SqlParameter {
                                name,
                                line: param_line,
                                column: param_column,
                            });
                            column += j - i;
                            i = j;
                        }
                        _ => {
                            let found = next
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "end of block".to_string());
                            return Err(parse_error(
                                note_id,
                                path,
                                param_line,
                                format!(
                                    "invalid SQL parameter after `$` (found {found}); expected `$<note_id>` and notes cannot name Rust variables or file paths"
                                ),
                            ));
                        }
                    }
                } else {
                    i += 1;
                    column += 1;
                }
            }
            SqlLex::Single => {
                if ch == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 2;
                        column += 2;
                    } else {
                        state = SqlLex::Normal;
                        i += 1;
                        column += 1;
                    }
                } else {
                    i += 1;
                    column += 1;
                }
            }
            SqlLex::Double => {
                if ch == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        i += 2;
                        column += 2;
                    } else {
                        state = SqlLex::Normal;
                        i += 1;
                        column += 1;
                    }
                } else {
                    i += 1;
                    column += 1;
                }
            }
            SqlLex::LineComment => {
                i += 1;
                column += 1;
                if ch == '\n' {
                    state = SqlLex::Normal;
                }
            }
            SqlLex::BlockComment => {
                if ch == '*' && chars.get(i + 1) == Some(&'/') {
                    state = SqlLex::Normal;
                    i += 2;
                    column += 2;
                } else {
                    i += 1;
                    column += 1;
                }
            }
        }
    }

    Ok(parameters)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SqlLex {
    Normal,
    Single,
    Double,
    LineComment,
    BlockComment,
}

fn scan_prose_line(
    note_id: &str,
    path: Option<&Path>,
    line_no: usize,
    line: &str,
    note: &mut Note,
) -> Result<(), WikiError> {
    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i..].starts_with(b"![[") {
            let start = i + 3;
            let end = find_delimiter(line, start, "]]").ok_or_else(|| {
                parse_error(
                    note_id,
                    path,
                    line_no,
                    "unterminated justification link `![[...`",
                )
            })?;
            let target = &line[start..end];
            validate_note_id(target).map_err(|reason| {
                parse_error(
                    note_id,
                    path,
                    line_no,
                    format!(
                        "invalid justification link target `{target}`: {reason}; notes cannot name Rust variables or file paths"
                    ),
                )
            })?;
            note.justifications.push(Link {
                target: target.to_string(),
                line: line_no,
                column: line[..i].chars().count() + 1,
            });
            i = end + 2;
        } else if bytes[i..].starts_with(b"[[") {
            let start = i + 2;
            let end = find_delimiter(line, start, "]]").ok_or_else(|| {
                parse_error(note_id, path, line_no, "unterminated mention link `[[...`")
            })?;
            let target = &line[start..end];
            validate_note_id(target).map_err(|reason| {
                parse_error(
                    note_id,
                    path,
                    line_no,
                    format!(
                        "invalid mention link target `{target}`: {reason}; notes cannot name Rust variables or file paths"
                    ),
                )
            })?;
            note.mentions.push(Link {
                target: target.to_string(),
                line: line_no,
                column: line[..i].chars().count() + 1,
            });
            i = end + 2;
        } else if bytes[i..].starts_with(b"{{") {
            let start = i + 2;
            let end = find_delimiter(line, start, "}}").ok_or_else(|| {
                parse_error(
                    note_id,
                    path,
                    line_no,
                    "unterminated prose substitution `{{...`",
                )
            })?;
            let raw = &line[start..end];
            if raw != raw.trim() {
                return Err(parse_error(
                    note_id,
                    path,
                    line_no,
                    format!(
                        "invalid prose substitution `{{{{{} }}}}`: whitespace is not allowed around the note ID",
                        raw.trim()
                    ),
                ));
            }
            validate_note_id(raw).map_err(|reason| {
                parse_error(
                    note_id,
                    path,
                    line_no,
                    format!(
                        "invalid prose substitution `{{{{{raw}}}}}`: {reason}; notes cannot name Rust variables, file paths, or assign values"
                    ),
                )
            })?;
            let after = &line[end + 2..];
            let after_trimmed = after.trim_start();
            if after_trimmed.starts_with(":=") {
                return Err(parse_error(
                    note_id,
                    path,
                    line_no,
                    format!(
                        "notes cannot assign values at substitution `{{{{{raw}}}}}`; values are owned by code"
                    ),
                ));
            }
            if let Some(rest) = after_trimmed.strip_prefix('=') {
                if !rest.starts_with('=') {
                    return Err(parse_error(
                        note_id,
                        path,
                        line_no,
                        format!(
                            "notes cannot assign values at substitution `{{{{{raw}}}}}`; values are owned by code"
                        ),
                    ));
                }
            }
            note.substitutions.push(Substitution {
                id: raw.to_string(),
                line: line_no,
                column: line[..i].chars().count() + 1,
            });
            i = end + 2;
        } else if bytes[i] == b'$' {
            let next = bytes.get(i + 1).copied();
            if let Some(n) = next {
                if n.is_ascii_alphabetic() || n == b'_' {
                    let mut j = i + 2;
                    while let Some(c) = bytes.get(j).copied() {
                        if c.is_ascii_alphanumeric() || c == b'_' {
                            j += 1;
                        } else {
                            break;
                        }
                    }
                    let name = &line[i + 1..j];
                    return Err(parse_error(
                        note_id,
                        path,
                        line_no,
                        format!(
                            "prose references `${name}`; use `{{{{{name}}}}}` for code values in prose and reserve `$id` parameters for SQL blocks"
                        ),
                    ));
                }
            }
            i += 1;
        } else {
            i += 1;
        }
    }

    Ok(())
}

fn find_delimiter(line: &str, from: usize, delimiter: &str) -> Option<usize> {
    if from > line.len() {
        return None;
    }
    line[from..].find(delimiter).map(|offset| from + offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_underscore_note_ids() {
        for id in ["imu_cutoff", "_private", "A1_b2"] {
            assert!(validate_note_id(id).is_ok(), "expected {id} to be valid");
        }
        for id in [
            "",
            "not-a-note",
            "has space",
            "../escape",
            "has/slash",
            "1leading",
        ] {
            assert!(
                validate_note_id(id).is_err(),
                "expected {id:?} to be invalid"
            );
        }
    }

    #[test]
    fn parses_links_and_substitutions_line_by_line() {
        let note = parse_note(
            "imu_cutoff",
            "I'd rather accept some noise than add lag, so {{imu_cutoff}}.\nRests on ![[imu_sample_rate]]. Related: [[overload_drop_oldest]].\n",
        )
        .expect("note should parse");
        assert_eq!(note.justifications.len(), 1);
        assert_eq!(note.justifications[0].target, "imu_sample_rate");
        assert_eq!(note.substitutions[0].id, "imu_cutoff");
        assert_eq!(note.mentions[0].target, "overload_drop_oldest");
        assert_eq!(note.justifications[0].line, 2);
    }

    #[test]
    fn rejects_bad_substitution_and_path_like_link() {
        let error = parse_note("a", "value {{crate::x}}\n").unwrap_err();
        assert!(error.to_string().contains("invalid prose substitution"));
        let error = parse_note("a", "rests on ![[../secret]]\n").unwrap_err();
        assert!(error
            .to_string()
            .contains("invalid justification link target"));
    }

    #[test]
    fn rejects_non_select_sql_block() {
        let error = parse_note(
            "a",
            "```sql check=no-update\nUPDATE decisions SET value = 1\n```\n",
        )
        .unwrap_err();
        assert!(error.to_string().contains("read-only SELECT"));
    }

    #[test]
    fn shared_forbidden_sql_keywords_rejected_by_wiki_and_db_layers() {
        let params = crate::db::QueryParams::new();
        for keyword in crate::db::FORBIDDEN_SQL_KEYWORDS {
            let lower = keyword.to_ascii_lowercase();
            let wiki_sql = format!("WITH x AS (SELECT 1 AS v {lower}) SELECT * FROM x");
            let line = |_| 1usize;
            assert!(
                validate_readonly_sql(
                    "note",
                    Some(std::path::Path::new("note.md")),
                    1,
                    "check",
                    &wiki_sql,
                    &line,
                )
                .is_err(),
                "wiki validation should reject `{keyword}`"
            );
            let db_sql = format!("SELECT 1 {lower} x");
            assert!(
                crate::db::prepare_query(&db_sql, &params).is_err(),
                "DB validation should reject `{keyword}`"
            );
        }
    }

    #[test]
    fn parses_sql_parameters_ignoring_strings_and_comments() {
        let note = parse_note(
            "imu_cutoff",
            "```sql check=below-nyquist\n-- $ignored\nSELECT '$not_a_param', $imu_cutoff::DOUBLE, $as_of FROM t\nWHERE ts > $as_of::TIMESTAMP\n```\n",
        )
        .expect("note should parse");
        let block = note.check_block("below-nyquist").expect("check block");
        let names: Vec<&str> = block
            .parameters
            .iter()
            .map(|param| param.name.as_str())
            .collect();
        assert_eq!(names, vec!["imu_cutoff", "as_of", "as_of"]);
        assert_eq!(block.code_parameters().count(), 1);
    }

    #[test]
    fn parses_proof_blocks_and_mixes_with_prose_and_sql() {
        let note = parse_note(
            "dispatch",
            "Dispatch never sheds critical load. See [[decision]].\n\n```proof check=dispatch-never-sheds-critical\ncomponent = microgrid_controller::dispatch\nharness = dispatch_never_sheds_critical\nsources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs\ncommand = cargo run -q -p microgrid-proofs -- dispatch_never_sheds_critical\n```\n\n```sql check=shape\nSELECT 1\n```\n",
        )
        .expect("note with proof block should parse");
        assert_eq!(note.mentions[0].target, "decision");
        assert_eq!(note.sql_blocks.len(), 1);
        assert_eq!(note.proof_blocks().count(), 1);
        let proof = note
            .proof_block("dispatch-never-sheds-critical")
            .expect("proof block");
        assert_eq!(proof.component, "microgrid_controller::dispatch");
        assert_eq!(proof.harness, "dispatch_never_sheds_critical");
        assert_eq!(
            proof.sources,
            vec![
                "crates/controller/src/lib.rs".to_string(),
                "crates/proofs/src/lib.rs".to_string()
            ]
        );
        assert_eq!(
            proof.command,
            "cargo run -q -p microgrid-proofs -- dispatch_never_sheds_critical"
        );
        assert_eq!(proof.line, 3);
        assert!(note.proof_block("missing").is_none());
    }

    #[test]
    fn rejects_malformed_and_invalid_proof_blocks() {
        let cases = [
            (
                "```proof check=a\ncomponent = c\nharness = h\nsources = src/lib.rs\nunknown = x\ncommand = check\n```\n",
                "unknown key",
            ),
            (
                "```proof check=a\ncomponent = c\nharness = h\nsources = src/lib.rs\n```\n",
                "missing required key `command`",
            ),
            (
                "```proof check=a\ncomponent = c\nharness = h\nsources = src/lib.rs\ncommand =\n```\n",
                "non-empty value",
            ),
            (
                "```proof check=a\ncomponent = c\ncomponent = c2\nharness = h\nsources = src/lib.rs\ncommand = check\n```\n",
                "duplicate key `component`",
            ),
            (
                "```proof check=a\ncomponent = c\nnot a key value line\nharness = h\nsources = src/lib.rs\ncommand = check\n```\n",
                "malformed proof block line",
            ),
            (
                "```proof check=a\ncomponent = c\nharness = h\nsources = src/lib.rs, , src/other.rs\ncommand = check\n```\n",
                "empty source path",
            ),
            (
                "```proof check=a\ncomponent = c\nharness = h\nsources = /etc/passwd\ncommand = check\n```\n",
                "must be relative",
            ),
            (
                "```proof check=a\ncomponent = c\nharness = h\nsources = ../outside.rs\ncommand = check\n```\n",
                "must not contain `..`",
            ),
            (
                "```proof check=a\ncomponent = c\nharness = h\nsources = src/lib.rs\ncommand = check\n```\n\n```proof check=a\ncomponent = c\nharness = h\nsources = src/lib.rs\ncommand = check\n```\n",
                "duplicate proof block name",
            ),
            (
                "```proof\ncomponent = c\nharness = h\nsources = src/lib.rs\ncommand = check\n```\n",
                "must be named as `proof check=<name>`",
            ),
            (
                "```proof ready=a\ncomponent = c\nharness = h\nsources = src/lib.rs\ncommand = check\n```\n",
                "must declare `check=<name>`",
            ),
        ];
        for (source, expected) in cases {
            let error = parse_note("a", source).expect_err("invalid proof block should fail");
            assert!(
                error.to_string().contains(expected),
                "expected `{expected}` in error: {error}"
            );
            assert!(error.line().is_some(), "error should carry a line: {error}");
        }
    }

    #[test]
    fn parses_artifact_blocks_and_optional_sources() {
        let note = parse_note(
            "evidence",
            "Evidence note.\n\n```artifact name=report\ncommand = cargo run -q -p gen -- report\nsources = docs/report.md, data/out.csv\n```\n\n```artifact name=plain\ncommand = make plain\n```\n\n```sql check=shape\nSELECT 1\n```\n",
        )
        .expect("note with artifact blocks should parse");
        assert_eq!(note.artifacts.len(), 2);
        let report = note.artifact_block("report").expect("report artifact");
        assert_eq!(report.command, "cargo run -q -p gen -- report");
        assert_eq!(
            report.sources,
            vec!["docs/report.md".to_string(), "data/out.csv".to_string()]
        );
        assert_eq!(report.line, 3);
        let plain = note.artifact_block("plain").expect("plain artifact");
        assert!(plain.sources.is_empty());
        assert_eq!(plain.line, 8);
        assert_eq!(note.artifact_blocks().count(), 2);
        assert!(note.artifact_block("missing").is_none());
        assert_eq!(note.sql_blocks.len(), 1);
    }

    #[test]
    fn rejects_malformed_and_invalid_artifact_blocks() {
        let cases = [
            (
                "```artifact name=a\nsources = src/lib.rs\n```\n",
                "missing required key `command`",
            ),
            (
                "```artifact name=a\ncommand = x\nunknown = y\n```\n",
                "unknown key `unknown`",
            ),
            (
                "```artifact name=a\ncommand = x\ncommand = y\n```\n",
                "duplicate key `command`",
            ),
            (
                "```artifact name=a\ncommand = x\nsources = a\nsources = b\n```\n",
                "duplicate key `sources`",
            ),
            ("```artifact name=a\ncommand =\n```\n", "non-empty value"),
            (
                "```artifact name=a\nnot a key value line\ncommand = x\n```\n",
                "malformed artifact block line",
            ),
            (
                "```artifact name=a\ncommand = x\nsources = src/lib.rs, , src/other.rs\n```\n",
                "empty source path",
            ),
            (
                "```artifact name=a\ncommand = x\nsources = /etc/passwd\n```\n",
                "must be relative",
            ),
            (
                "```artifact name=a\ncommand = x\nsources = ../outside.cs\n```\n",
                "must not contain `..`",
            ),
            (
                "```artifact name=a\ncommand = x\n```\n\n```artifact name=a\ncommand = y\n```\n",
                "duplicate artifact block name",
            ),
            (
                "```artifact\ncommand = x\n```\n",
                "artifact fenced blocks must be named as `artifact name=<name>`",
            ),
            (
                "```artifact check=a\ncommand = x\n```\n",
                "must declare `name=<name>`",
            ),
            (
                "```artifact name=a extra\ncommand = x\n```\n",
                "unexpected extra attributes",
            ),
            (
                "```artifact name=bad/name\ncommand = x\n```\n",
                "invalid artifact name",
            ),
            (
                "```artifact name=\ncommand = x\n```\n",
                "invalid artifact name",
            ),
        ];
        for (source, expected) in cases {
            let error = parse_note("a", source).expect_err("invalid artifact block should fail");
            assert!(
                error.to_string().contains(expected),
                "expected `{expected}` in error: {error}"
            );
            assert!(error.line().is_some(), "error should carry a line: {error}");
        }
    }

    #[test]
    fn reports_unterminated_artifact_fence() {
        let error = parse_note("a", "```artifact name=a\ncommand = x\n").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unterminated artifact fenced block"),
            "{error}"
        );
    }
}
