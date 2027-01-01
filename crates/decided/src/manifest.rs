//! Graph and manifest artifact generation entry point.
//!
//! Generated artifacts are always derived from the parsed wiki plus a fresh
//! `syn` source scan. The manifest records ID, value, unit, and code site for
//! every `decided!`, `open!`, and `derive!` call and exposes the generated
//! values to prose substitutions, SQL `$id` parameters (`QueryParams`), and
//! exports.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::{QueryParams, SqlValue};
use crate::graph::{Graph, MacroKind};
use crate::scan::SourceScan;

/// Schema identifier emitted in generated graph artifacts.
pub const GRAPH_SCHEMA: &str = "decided.graph.v1";
/// Schema identifier emitted in generated manifest artifacts.
pub const MANIFEST_SCHEMA: &str = "decided.manifest.v1";
/// Default artifact root used when `--artifact-root`/`DECIDED_ARTIFACT_ROOT`
/// are not supplied.
pub const DEFAULT_ARTIFACT_ROOT: &str = "plans/decided-mvp/build";
/// Default graph artifact filename under the artifact root.
pub const DEFAULT_GRAPH_FILE: &str = "graph.json";
/// Default manifest artifact filename under the artifact root.
pub const DEFAULT_MANIFEST_FILE: &str = "manifest.json";

/// Return the configured artifact root, defaulting to `plans/decided-mvp/build`.
#[must_use]
pub fn default_artifact_root() -> PathBuf {
    std::env::var_os("DECIDED_ARTIFACT_ROOT")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ARTIFACT_ROOT))
}

/// Default graph output path under `artifact_root`.
#[must_use]
pub fn default_graph_path(artifact_root: impl AsRef<Path>) -> PathBuf {
    artifact_root.as_ref().join(DEFAULT_GRAPH_FILE)
}

/// Default manifest output path under `artifact_root`.
#[must_use]
pub fn default_manifest_path(artifact_root: impl AsRef<Path>) -> PathBuf {
    artifact_root.as_ref().join(DEFAULT_MANIFEST_FILE)
}

/// Source location recorded in manifest and graph artifacts.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CodeSite {
    /// Source file path relative to the scan root.
    pub file: String,
    /// 1-based source line.
    pub line: usize,
    /// 1-based source column.
    pub column: usize,
}

/// One admissible numeric range recorded in graph and manifest artifacts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdmissibleRange {
    /// Unit type name.
    pub unit: String,
    /// Inclusive lower bound.
    pub min: f64,
    /// Inclusive upper bound.
    pub max: f64,
    /// Declaration site of the `impl Admissible` block.
    pub code_site: CodeSite,
}

impl Eq for AdmissibleRange {}

/// One value entry in the generated manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestEntry {
    /// Decided values note ID.
    pub id: String,
    /// Macro kind: `decided`, `open`, or `derive`.
    pub kind: String,
    /// Statically captured JSON value (for `derive!`, the computation expression).
    pub value: serde_json::Value,
    /// Unit constructor name when present, e.g. `Hertz` or `LitresPerSec`.
    pub unit: Option<String>,
    /// Code location of the macro call.
    pub code_site: CodeSite,
    /// Value expression or closure body text.
    pub expression: String,
    /// Captured top-level macro arguments.
    pub arguments: Vec<String>,
    /// Upstream note IDs resolved from `derive!` closure parameters.
    pub upstream: Vec<String>,
}

impl ManifestEntry {
    /// Render the value as prose substitution/export text.
    #[must_use]
    pub fn render_value(&self) -> String {
        match &self.value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }
}

/// Generated manifest of decided, derived, and assumed values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// Schema identifier (`decided.manifest.v1`).
    pub schema: String,
    /// Value entries sorted deterministically by code site and ID.
    pub entries: Vec<ManifestEntry>,
    /// Admissible unit ranges scanned from Rust sources; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admissible_ranges: Vec<AdmissibleRange>,
}

impl Manifest {
    /// Build a manifest from a fresh source scan.
    #[must_use]
    pub fn from_scan(scan: &SourceScan) -> Self {
        let mut entries: Vec<ManifestEntry> = scan
            .sites
            .iter()
            .map(|site| ManifestEntry {
                id: site.note_id.clone(),
                kind: site.kind.as_str().to_string(),
                value: site.value.clone(),
                unit: site.unit.clone(),
                code_site: CodeSite {
                    file: site.file.to_string_lossy().into_owned(),
                    line: site.line,
                    column: site.column,
                },
                expression: site.expression.clone(),
                arguments: site.arguments.clone(),
                upstream: site.upstream_ids.clone(),
            })
            .collect();
        entries
            .sort_by(|left, right| (&left.code_site, &left.id).cmp(&(&right.code_site, &right.id)));
        let admissible_ranges = admissible_ranges_from_scan(scan);
        Self {
            schema: MANIFEST_SCHEMA.to_string(),
            entries,
            admissible_ranges,
        }
    }

    /// Look up the first manifest entry for a note ID.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&ManifestEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// Convert manifest entries into SQL/prose value parameters keyed by ID.
    ///
    /// Duplicate IDs are rejected so a manifest can never silently choose one
    /// code value over another.
    pub fn to_query_params(&self) -> Result<QueryParams, ManifestError> {
        let mut params = QueryParams::new();
        let mut seen = BTreeSet::new();
        for entry in &self.entries {
            if !seen.insert(entry.id.clone()) {
                return Err(ManifestError::DuplicateId {
                    id: entry.id.clone(),
                });
            }
            params.insert_value(entry.id.clone(), json_to_sql_value(&entry.value));
        }
        Ok(params)
    }

    /// Render manifest values as deterministic prose substitution strings.
    pub fn substitution_values(&self) -> Result<BTreeMap<String, String>, ManifestError> {
        let mut values = BTreeMap::new();
        for entry in &self.entries {
            if values
                .insert(entry.id.clone(), entry.render_value())
                .is_some()
            {
                return Err(ManifestError::DuplicateId {
                    id: entry.id.clone(),
                });
            }
        }
        Ok(values)
    }

    /// Render deterministic pretty JSON with a trailing newline.
    pub fn render_json(&self) -> Result<String, serde_json::Error> {
        render_json(self)
    }

    /// Write the manifest to `path`, creating parent directories as needed.
    pub fn write(&self, path: &Path) -> Result<(), ManifestError> {
        write_json_file(path, self)
    }

    /// Load a manifest JSON file.
    pub fn load(path: &Path) -> Result<Self, ManifestError> {
        read_json_file(path)
    }
}

/// One proof obligation attached to a graph node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProofObligation {
    /// Proof check name from `proof check=<name>`.
    pub check: String,
    /// Component under proof.
    pub component: String,
    /// Proof harness entry point.
    pub harness: String,
    /// Relative source paths covered by the proof, in declaration order.
    pub sources: Vec<String>,
    /// Free-form command that runs the proof harness.
    pub command: String,
    /// 1-based line number where the proof block was declared.
    pub line: usize,
}

/// One artifact provenance obligation attached to a graph node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ArtifactObligation {
    /// Artifact name from `artifact name=<name>`.
    pub name: String,
    /// Descriptive command text; never executed.
    pub command: String,
    /// Relative source paths covered by the artifact, in declaration order.
    pub sources: Vec<String>,
    /// 1-based line number where the artifact block was declared.
    pub line: usize,
}

/// One node in the generated graph artifact.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GraphNode {
    /// Note ID.
    pub id: String,
    /// Macro kind when the note has a code value site (`decided`/`open`/`derive`).
    pub value_kind: Option<String>,
    /// Code site of the first value site when present.
    pub code_site: Option<CodeSite>,
    /// Proof obligations declared on the note; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proof_obligations: Vec<ProofObligation>,
    /// Artifact provenance obligations declared on the note; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<ArtifactObligation>,
}

/// One directed edge in the generated graph artifact.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GraphArtifactEdge {
    /// Source note ID.
    pub from: String,
    /// Target note ID.
    pub to: String,
    /// Edge kind (`justification`, `mention`, `prose substitution`,
    /// `SQL parameter`, or `data_flow`).
    pub kind: String,
    /// Origin of the edge: `wiki` or `code`.
    pub origin: String,
    /// Source file for code-derived edges.
    pub file: Option<String>,
    /// 1-based source line where available.
    pub line: Option<usize>,
}

/// Generated decision graph artifact containing wiki and code data-flow edges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphArtifact {
    /// Schema identifier (`decided.graph.v1`).
    pub schema: String,
    /// Notes and code values sorted by ID.
    pub nodes: Vec<GraphNode>,
    /// Directed wiki and data-flow edges sorted deterministically.
    pub edges: Vec<GraphArtifactEdge>,
    /// Admissible unit ranges scanned from Rust sources; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admissible_ranges: Vec<AdmissibleRange>,
}

impl GraphArtifact {
    /// Build a graph artifact from a validated graph and fresh source scan.
    #[must_use]
    pub fn from_graph(graph: &Graph, scan: &SourceScan) -> Self {
        let mut site_by_note: BTreeMap<&str, &crate::scan::ScannedSite> = BTreeMap::new();
        for site in &scan.sites {
            site_by_note.entry(site.note_id.as_str()).or_insert(site);
        }
        let nodes = graph
            .notes
            .keys()
            .map(|id| {
                let site = site_by_note.get(id.as_str()).copied();
                let proof_obligations = graph
                    .notes
                    .get(id)
                    .map(|note| {
                        note.proof_blocks
                            .iter()
                            .map(|block| ProofObligation {
                                check: block.name.clone(),
                                component: block.component.clone(),
                                harness: block.harness.clone(),
                                sources: block.sources.clone(),
                                command: block.command.clone(),
                                line: block.line,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let artifacts = graph
                    .notes
                    .get(id)
                    .map(|note| {
                        note.artifacts
                            .iter()
                            .map(|block| ArtifactObligation {
                                name: block.name.clone(),
                                command: block.command.clone(),
                                sources: block.sources.clone(),
                                line: block.line,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                GraphNode {
                    id: id.clone(),
                    value_kind: site.map(|site| match site.kind {
                        MacroKind::Decided => "decided".to_string(),
                        MacroKind::Open => "open".to_string(),
                        MacroKind::Derive => "derive".to_string(),
                    }),
                    code_site: site.map(|site| CodeSite {
                        file: site.file.to_string_lossy().into_owned(),
                        line: site.line,
                        column: site.column,
                    }),
                    proof_obligations,
                    artifacts,
                }
            })
            .collect();

        let mut edges: Vec<GraphArtifactEdge> = graph
            .edges
            .iter()
            .map(|edge| GraphArtifactEdge {
                from: edge.from.clone(),
                to: edge.to.clone(),
                kind: edge.kind.as_str().to_string(),
                origin: "wiki".to_string(),
                file: None,
                line: Some(edge.line),
            })
            .collect();
        for edge in &graph.data_flow_edges {
            edges.push(GraphArtifactEdge {
                from: edge.from.clone(),
                to: edge.to.clone(),
                kind: "data_flow".to_string(),
                origin: "code".to_string(),
                file: Some(edge.file.to_string_lossy().into_owned()),
                line: Some(edge.line),
            });
        }
        edges.sort();
        edges.dedup();

        Self {
            schema: GRAPH_SCHEMA.to_string(),
            nodes,
            edges,
            admissible_ranges: admissible_ranges_from_scan(scan),
        }
    }

    /// Render deterministic pretty JSON with a trailing newline.
    pub fn render_json(&self) -> Result<String, serde_json::Error> {
        render_json(self)
    }

    /// Write the graph artifact to `path`, creating parent directories as needed.
    pub fn write(&self, path: &Path) -> Result<(), ManifestError> {
        write_json_file(path, self)
    }

    /// Load a graph artifact JSON file.
    pub fn load(path: &Path) -> Result<Self, ManifestError> {
        read_json_file(path)
    }
}

fn admissible_ranges_from_scan(scan: &SourceScan) -> Vec<AdmissibleRange> {
    let mut ranges: Vec<AdmissibleRange> = scan
        .admissible
        .iter()
        .map(|range| AdmissibleRange {
            unit: range.unit.clone(),
            min: range.min,
            max: range.max,
            code_site: CodeSite {
                file: range.file.to_string_lossy().into_owned(),
                line: range.line,
                column: 1,
            },
        })
        .collect();
    ranges.sort_by(|left, right| {
        (&left.unit, &left.code_site.file, left.code_site.line).cmp(&(
            &right.unit,
            &right.code_site.file,
            right.code_site.line,
        ))
    });
    ranges
}

/// Errors from manifest/graph generation, rendering, or persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// Filesystem error.
    Io {
        /// Path involved.
        path: PathBuf,
        /// I/O message.
        message: String,
    },
    /// JSON serialization/deserialization error.
    Json {
        /// Path involved when reading/writing a file.
        path: Option<PathBuf>,
        /// JSON message.
        message: String,
    },
    /// Two manifest entries claim the same note ID.
    DuplicateId {
        /// Duplicate note ID.
        id: String,
    },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(f, "artifact I/O error for {}: {message}", path.display())
            }
            Self::Json {
                path: Some(path),
                message,
            } => write!(f, "artifact JSON error for {}: {message}", path.display()),
            Self::Json {
                path: None,
                message,
            } => write!(f, "artifact JSON error: {message}"),
            Self::DuplicateId { id } => {
                write!(f, "duplicate code value ID `{id}` in manifest")
            }
        }
    }
}

impl std::error::Error for ManifestError {}

fn render_json<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let mut output = serde_json::to_string_pretty(value)?;
    output.push('\n');
    Ok(output)
}

fn write_json_file<T: Serialize>(path: &Path, value: &T) -> Result<(), ManifestError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| ManifestError::Io {
                path: parent.to_path_buf(),
                message: err.to_string(),
            })?;
        }
    }
    let rendered = render_json(value).map_err(|err| ManifestError::Json {
        path: Some(path.to_path_buf()),
        message: err.to_string(),
    })?;
    fs::write(path, rendered).map_err(|err| ManifestError::Io {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}

fn read_json_file<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, ManifestError> {
    let source = fs::read_to_string(path).map_err(|err| ManifestError::Io {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    serde_json::from_str(&source).map_err(|err| ManifestError::Json {
        path: Some(path.to_path_buf()),
        message: err.to_string(),
    })
}

fn json_to_sql_value(value: &serde_json::Value) -> SqlValue {
    match value {
        serde_json::Value::Null => SqlValue::Null,
        serde_json::Value::Bool(value) => SqlValue::Bool(*value),
        serde_json::Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                SqlValue::Integer(integer)
            } else if let Some(float) = number.as_f64() {
                SqlValue::Float(float)
            } else {
                SqlValue::Other(number.to_string())
            }
        }
        serde_json::Value::String(text) => SqlValue::Text(text.clone()),
        other => SqlValue::Other(other.to_string()),
    }
}
