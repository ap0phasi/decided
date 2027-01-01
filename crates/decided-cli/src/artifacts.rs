//! `wiki graph` and `wiki manifest` orchestration.
//!
//! Each invocation performs a fresh `syn` source scan and validates the wiki
//! graph against those call sites before writing deterministic JSON outputs.

use std::fmt;
use std::path::PathBuf;

use decided::graph::{validate_call_sites_with_decisions_and_data_flow, Graph, GraphErrors};
use decided::manifest::{GraphArtifact, Manifest, ManifestError};
use decided::scan::{scan_roots_with_wiki, ScanError, SourceScan};
use decided::wiki::{Wiki, WikiError};
use serde::{Deserialize, Serialize};

/// Options for graph and manifest generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactOptions {
    /// Directory containing Markdown wiki notes.
    pub wiki_dir: PathBuf,
    /// Rust source roots scanned on every run.
    pub scan_roots: Vec<PathBuf>,
    /// Output JSON path.
    pub output: PathBuf,
    /// Explicit decision notes that must each have exactly one `decided!` site.
    pub required_decisions: Vec<String>,
}

/// Result report for `wiki graph`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphReport {
    /// Command name.
    pub command: String,
    /// Output path written.
    pub output: String,
    /// Artifact schema identifier.
    pub schema: String,
    /// Number of graph nodes.
    pub nodes: usize,
    /// Number of graph edges.
    pub edges: usize,
}

impl GraphReport {
    /// Deterministic human-readable summary.
    #[must_use]
    pub fn render_human(&self) -> String {
        format!(
            "wiki graph: wrote {} (schema={}, nodes={}, edges={})\n",
            self.output, self.schema, self.nodes, self.edges
        )
    }
}

/// Result report for `wiki manifest`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestReport {
    /// Command name.
    pub command: String,
    /// Output path written.
    pub output: String,
    /// Artifact schema identifier.
    pub schema: String,
    /// Number of manifest entries.
    pub entries: usize,
}

impl ManifestReport {
    /// Deterministic human-readable summary.
    #[must_use]
    pub fn render_human(&self) -> String {
        format!(
            "wiki manifest: wrote {} (schema={}, entries={})\n",
            self.output, self.schema, self.entries
        )
    }
}

/// Errors from graph or manifest generation.
#[derive(Debug)]
pub enum ArtifactError {
    /// Wiki parse/load error.
    Wiki(WikiError),
    /// Graph validation error.
    Graph(GraphErrors),
    /// Source scan error.
    Scan(ScanError),
    /// Artifact generation/persistence error.
    Manifest(ManifestError),
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wiki(error) => write!(f, "{error}"),
            Self::Graph(error) => write!(f, "{error}"),
            Self::Scan(error) => write!(f, "{error}"),
            Self::Manifest(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ArtifactError {}

impl From<WikiError> for ArtifactError {
    fn from(value: WikiError) -> Self {
        Self::Wiki(value)
    }
}

impl From<GraphErrors> for ArtifactError {
    fn from(value: GraphErrors) -> Self {
        Self::Graph(value)
    }
}

impl From<ScanError> for ArtifactError {
    fn from(value: ScanError) -> Self {
        Self::Scan(value)
    }
}

impl From<ManifestError> for ArtifactError {
    fn from(value: ManifestError) -> Self {
        Self::Manifest(value)
    }
}

fn load_validated_graph(
    wiki: &Wiki,
    scan: &SourceScan,
    required_decisions: &[String],
) -> Result<Graph, GraphErrors> {
    if required_decisions.is_empty() {
        Graph::from_wiki_with_call_sites_and_data_flow(
            wiki,
            &scan.call_sites,
            &scan.data_flow_edges,
        )
    } else {
        validate_call_sites_with_decisions_and_data_flow(
            wiki,
            &scan.call_sites,
            &scan.data_flow_edges,
            required_decisions.iter().map(String::as_str),
        )
    }
}

/// Execute `wiki graph`: load wiki, scan sources, validate, and write JSON.
pub fn execute_graph(options: &ArtifactOptions) -> Result<GraphReport, ArtifactError> {
    let wiki = Wiki::load_dir(&options.wiki_dir)?;
    let scan = scan_roots_with_wiki(&options.scan_roots, Some(&options.wiki_dir))?;
    let graph = load_validated_graph(&wiki, &scan, &options.required_decisions)?;
    let artifact = GraphArtifact::from_graph(&graph, &scan);
    artifact.write(&options.output)?;
    Ok(GraphReport {
        command: "graph".to_string(),
        output: options.output.display().to_string(),
        schema: artifact.schema.clone(),
        nodes: artifact.nodes.len(),
        edges: artifact.edges.len(),
    })
}

/// Execute `wiki manifest`: load wiki, scan sources, validate, and write JSON.
pub fn execute_manifest(options: &ArtifactOptions) -> Result<ManifestReport, ArtifactError> {
    let wiki = Wiki::load_dir(&options.wiki_dir)?;
    let scan = scan_roots_with_wiki(&options.scan_roots, Some(&options.wiki_dir))?;
    let graph = load_validated_graph(&wiki, &scan, &options.required_decisions)?;
    let _ = graph;
    let manifest = Manifest::from_scan(&scan);
    // Reject duplicate value IDs before writing a manifest consumed by checks.
    manifest.to_query_params()?;
    manifest.write(&options.output)?;
    Ok(ManifestReport {
        command: "manifest".to_string(),
        output: options.output.display().to_string(),
        schema: manifest.schema.clone(),
        entries: manifest.entries.len(),
    })
}
