//! Decision graph generation and validation.
//!
//! A [`Graph`] combines parsed wiki notes with wiki links and code call-site
//! records. Graph validation enforces the build-time graph-contract rules:
//!
//! - every mention, justification edge, prose substitution, and SQL code
//!   parameter must name an existing note ID (`$as_of` is a built-in SQL
//!   parameter, not a note);
//! - `![[x]]` justification edges must form a directed acyclic graph, with
//!   diagnostics that include the full cycle path;
//! - code call sites must name existing notes;
//! - a decision note has exactly one `decided!` call site (duplicate sites and
//!   missing sites for explicitly identified decision notes are errors).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use crate::wiki::{Note, Wiki};

/// The kind of wiki-derived edge between notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    /// Prose mention written as `[[x]]`.
    Mention,
    /// Justification dependency written as `![[x]]`.
    Justification,
    /// Prose value substitution written as `{{id}}`.
    Substitution,
    /// SQL code-value parameter written as `$id`.
    SqlParameter,
}

impl EdgeKind {
    /// Human-readable name used in diagnostics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mention => "mention",
            Self::Justification => "justification",
            Self::Substitution => "prose substitution",
            Self::SqlParameter => "SQL parameter",
        }
    }
}

/// A directed wiki edge from one note to another.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GraphEdge {
    /// Source note ID.
    pub from: String,
    /// Target note ID (or `as_of`? built-in params are not emitted as edges).
    pub to: String,
    /// Kind of reference.
    pub kind: EdgeKind,
    /// 1-based source line where the reference appeared.
    pub line: usize,
}

/// The macro family that produced a code call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MacroKind {
    /// `decided!("id", value)`.
    Decided,
    /// `open!("id", assume: value)`.
    Open,
    /// `derive!("id", |...| ...)`.
    Derive,
}

impl MacroKind {
    /// Macro name without the trailing `!`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decided => "decided",
            Self::Open => "open",
            Self::Derive => "derive",
        }
    }

    /// Parse a macro name such as `decided`, `decided!`, `open`, or `derive`.
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.strip_suffix('!').unwrap_or(name);
        match name {
            "decided" => Some(Self::Decided),
            "open" => Some(Self::Open),
            "derive" => Some(Self::Derive),
            _ => None,
        }
    }
}

/// A recorded code call site for a note.
///
/// Source scanning produces these records and passes them to the graph
/// constructors and validation helpers.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CallSite {
    /// Note ID passed as the first macro argument.
    pub note_id: String,
    /// Macro family used at the site.
    pub kind: MacroKind,
    /// Source file containing the call.
    pub file: PathBuf,
    /// 1-based source line.
    pub line: usize,
}

impl CallSite {
    /// Construct a call-site record.
    pub fn new(
        note_id: impl Into<String>,
        kind: MacroKind,
        file: impl Into<PathBuf>,
        line: usize,
    ) -> Self {
        Self {
            note_id: note_id.into(),
            kind,
            file: file.into(),
            line,
        }
    }

    /// Construct a `decided!` call-site record.
    pub fn decided(note_id: impl Into<String>, file: impl Into<PathBuf>, line: usize) -> Self {
        Self::new(note_id, MacroKind::Decided, file, line)
    }

    /// Construct an `open!` call-site record.
    pub fn open(note_id: impl Into<String>, file: impl Into<PathBuf>, line: usize) -> Self {
        Self::new(note_id, MacroKind::Open, file, line)
    }

    /// Construct a `derive!` call-site record.
    pub fn derive(note_id: impl Into<String>, file: impl Into<PathBuf>, line: usize) -> Self {
        Self::new(note_id, MacroKind::Derive, file, line)
    }

    fn location(&self) -> String {
        format!("{}:{}", self.file.display(), self.line)
    }
}

/// A data-flow edge captured from a `derive!` call site.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DataFlowEdge {
    /// Upstream note ID (the value the derived value is computed from).
    pub from: String,
    /// Downstream derived note ID.
    pub to: String,
    /// Source file containing the `derive!` call.
    pub file: PathBuf,
    /// 1-based source line.
    pub line: usize,
}

/// A validated decision graph with reusable linked structure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    /// Notes keyed by ID.
    pub notes: BTreeMap<String, Note>,
    /// Directed mention, justification, substitution, and SQL-parameter edges.
    pub edges: Vec<GraphEdge>,
    /// Recorded code call sites.
    pub call_sites: Vec<CallSite>,
    /// Data-flow edges captured from `derive!` call sites.
    pub data_flow_edges: Vec<DataFlowEdge>,
}

impl Graph {
    /// Build and validate a graph from wiki notes with no code call sites.
    pub fn from_wiki(wiki: &Wiki) -> Result<Self, GraphErrors> {
        Self::from_wiki_with_call_sites(wiki, &[])
    }

    /// Build and validate a graph from wiki notes and recorded macro call
    /// sites.
    ///
    /// This validates link targets, justification cycles, call-site note
    /// existence, and duplicate `decided!` sites for notes that have a
    /// `decided!` site. Call [`Graph::validate_decisions`] as well when an
    /// external source (for example a plan or manifest) identifies decision
    /// notes that must each have a `decided!` site even when zero sites were
    /// found in source.
    pub fn from_wiki_with_call_sites(
        wiki: &Wiki,
        call_sites: &[CallSite],
    ) -> Result<Self, GraphErrors> {
        Self::from_wiki_with_call_sites_and_data_flow(wiki, call_sites, &[])
    }

    /// Build and validate a graph from wiki notes, recorded macro call sites,
    /// and data-flow edges captured from `derive!` calls.
    pub fn from_wiki_with_call_sites_and_data_flow(
        wiki: &Wiki,
        call_sites: &[CallSite],
        data_flow_edges: &[DataFlowEdge],
    ) -> Result<Self, GraphErrors> {
        let (graph, errors) = build_graph(wiki, call_sites, data_flow_edges);
        if errors.is_empty() {
            Ok(graph)
        } else {
            Err(GraphErrors(errors))
        }
    }

    /// Enforce exactly one `decided!` call site for each explicitly listed
    /// decision note.
    ///
    /// Use this when a caller (for example the CLI graph pass with a plan or
    /// worklist) knows which notes are decisions, so a missing site can be
    /// detected instead of only duplicate sites.
    pub fn validate_decisions<I>(&self, decision_note_ids: I) -> Result<(), GraphErrors>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let mut errors = Vec::new();
        let decided_sites = grouped_decided_sites(&self.call_sites);
        let decision_ids: BTreeSet<String> = decision_note_ids
            .into_iter()
            .map(|id| id.as_ref().to_string())
            .collect();

        for note_id in decision_ids {
            if !self.notes.contains_key(&note_id) {
                errors.push(GraphError::UnknownDecisionNote {
                    note_id: note_id.clone(),
                });
            }
            let sites = decided_sites
                .get(&note_id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            match sites.len() {
                0 => errors.push(GraphError::MissingDecidedSite { note_id }),
                1 => {}
                _ => errors.push(GraphError::DuplicateDecidedSites {
                    note_id,
                    sites: sites.to_vec(),
                }),
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(GraphErrors(errors))
        }
    }

    /// All justification dependencies of `note_id`.
    pub fn justification_dependencies(&self, note_id: &str) -> Vec<&str> {
        self.edges
            .iter()
            .filter(|edge| edge.from == note_id && edge.kind == EdgeKind::Justification)
            .map(|edge| edge.to.as_str())
            .collect()
    }

    /// All data-flow dependencies of `note_id` captured from `derive!` calls.
    pub fn data_flow_dependencies(&self, note_id: &str) -> Vec<&str> {
        self.data_flow_edges
            .iter()
            .filter(|edge| edge.to == note_id)
            .map(|edge| edge.from.as_str())
            .collect()
    }

    /// All edges whose target is `note_id`.
    pub fn dependents<'a>(&'a self, note_id: &'a str) -> impl Iterator<Item = &'a GraphEdge> + 'a {
        self.edges.iter().filter(move |edge| edge.to == note_id)
    }
}

fn build_graph(
    wiki: &Wiki,
    call_sites: &[CallSite],
    data_flow_edges: &[DataFlowEdge],
) -> (Graph, Vec<GraphError>) {
    let mut errors: Vec<GraphError> = Vec::new();
    let mut edges: Vec<GraphEdge> = Vec::new();

    for (note_id, note) in &wiki.notes {
        for link in &note.mentions {
            edges.push(GraphEdge {
                from: note_id.clone(),
                to: link.target.clone(),
                kind: EdgeKind::Mention,
                line: link.line,
            });
            if !wiki.notes.contains_key(&link.target) {
                errors.push(GraphError::UnknownId {
                    source_note: note_id.clone(),
                    kind: EdgeKind::Mention,
                    target: link.target.clone(),
                    line: link.line,
                });
            }
        }

        for link in &note.justifications {
            edges.push(GraphEdge {
                from: note_id.clone(),
                to: link.target.clone(),
                kind: EdgeKind::Justification,
                line: link.line,
            });
            if !wiki.notes.contains_key(&link.target) {
                errors.push(GraphError::UnknownId {
                    source_note: note_id.clone(),
                    kind: EdgeKind::Justification,
                    target: link.target.clone(),
                    line: link.line,
                });
            }
        }

        for substitution in &note.substitutions {
            edges.push(GraphEdge {
                from: note_id.clone(),
                to: substitution.id.clone(),
                kind: EdgeKind::Substitution,
                line: substitution.line,
            });
            if !wiki.notes.contains_key(&substitution.id) {
                errors.push(GraphError::UnknownId {
                    source_note: note_id.clone(),
                    kind: EdgeKind::Substitution,
                    target: substitution.id.clone(),
                    line: substitution.line,
                });
            }
        }

        for block in &note.sql_blocks {
            for parameter in &block.parameters {
                // `$as_of` is the built-in check timestamp parameter.
                if parameter.name == "as_of" {
                    continue;
                }
                edges.push(GraphEdge {
                    from: note_id.clone(),
                    to: parameter.name.clone(),
                    kind: EdgeKind::SqlParameter,
                    line: parameter.line,
                });
                if !wiki.notes.contains_key(&parameter.name) {
                    errors.push(GraphError::UnknownId {
                        source_note: note_id.clone(),
                        kind: EdgeKind::SqlParameter,
                        target: parameter.name.clone(),
                        line: parameter.line,
                    });
                }
            }
        }
    }

    for cycle in find_justification_cycles(&wiki.notes) {
        errors.push(GraphError::JustificationCycle { path: cycle });
    }

    for site in call_sites {
        if !wiki.notes.contains_key(&site.note_id) {
            errors.push(GraphError::CallSiteUnknownNote {
                note_id: site.note_id.clone(),
                kind: site.kind,
                file: site.file.clone(),
                line: site.line,
            });
        }
    }

    let decided_sites = grouped_decided_sites(call_sites);
    for (note_id, sites) in &decided_sites {
        if sites.len() > 1 {
            errors.push(GraphError::DuplicateDecidedSites {
                note_id: note_id.clone(),
                sites: sites.clone(),
            });
        }
    }

    for edge in data_flow_edges {
        for note_id in [&edge.from, &edge.to] {
            if !wiki.notes.contains_key(note_id) {
                errors.push(GraphError::DataFlowUnknownNote {
                    note_id: note_id.clone(),
                    file: edge.file.clone(),
                    line: edge.line,
                });
            }
        }
    }

    (
        Graph {
            notes: wiki.notes.clone(),
            edges,
            call_sites: call_sites.to_vec(),
            data_flow_edges: data_flow_edges.to_vec(),
        },
        errors,
    )
}

fn grouped_decided_sites(call_sites: &[CallSite]) -> BTreeMap<String, Vec<CallSite>> {
    let mut decided_sites: BTreeMap<String, Vec<CallSite>> = BTreeMap::new();
    for site in call_sites {
        if site.kind == MacroKind::Decided {
            decided_sites
                .entry(site.note_id.clone())
                .or_default()
                .push(site.clone());
        }
    }
    decided_sites
}

/// Build a validated graph and additionally enforce exactly one `decided!`
/// site for each listed decision note.
pub fn validate_call_sites_with_decisions<I>(
    wiki: &Wiki,
    call_sites: &[CallSite],
    decision_note_ids: I,
) -> Result<Graph, GraphErrors>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    validate_call_sites_with_decisions_and_data_flow(wiki, call_sites, &[], decision_note_ids)
}

/// Build a validated graph with call sites, data-flow edges, and exactly one
/// `decided!` site for each explicitly listed decision note.
pub fn validate_call_sites_with_decisions_and_data_flow<I>(
    wiki: &Wiki,
    call_sites: &[CallSite],
    data_flow_edges: &[DataFlowEdge],
    decision_note_ids: I,
) -> Result<Graph, GraphErrors>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let (graph, mut errors) = build_graph(wiki, call_sites, data_flow_edges);
    if let Err(decision_errors) = graph.validate_decisions(decision_note_ids) {
        for error in decision_errors.into_vec() {
            if !errors.contains(&error) {
                errors.push(error);
            }
        }
    }
    if errors.is_empty() {
        Ok(graph)
    } else {
        Err(GraphErrors(errors))
    }
}

fn find_justification_cycles(notes: &BTreeMap<String, Note>) -> Vec<Vec<String>> {
    let mut colors: BTreeMap<String, u8> = BTreeMap::new();
    let mut stack: Vec<String> = Vec::new();
    let mut cycles: Vec<Vec<String>> = Vec::new();

    for id in notes.keys() {
        if colors.get(id).copied().unwrap_or(0) == 0 {
            visit_justifications(id, notes, &mut colors, &mut stack, &mut cycles);
        }
    }

    cycles
}

fn visit_justifications(
    node: &str,
    notes: &BTreeMap<String, Note>,
    colors: &mut BTreeMap<String, u8>,
    stack: &mut Vec<String>,
    cycles: &mut Vec<Vec<String>>,
) {
    colors.insert(node.to_string(), 1);
    stack.push(node.to_string());

    if let Some(note) = notes.get(node) {
        for link in &note.justifications {
            let target = link.target.as_str();
            if !notes.contains_key(target) {
                continue;
            }
            match colors.get(target).copied().unwrap_or(0) {
                1 => {
                    if let Some(position) = stack.iter().position(|entry| entry == target) {
                        let mut path = stack[position..].to_vec();
                        path.push(target.to_string());
                        if !cycles.contains(&path) {
                            cycles.push(path);
                        }
                    }
                }
                0 => visit_justifications(target, notes, colors, stack, cycles),
                _ => {}
            }
        }
    }

    stack.pop();
    colors.insert(node.to_string(), 2);
}

/// One graph-validation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphError {
    /// A wiki link/substitution/parameter names an ID without a note.
    UnknownId {
        /// Note containing the reference.
        source_note: String,
        /// Kind of reference.
        kind: EdgeKind,
        /// Unknown note ID.
        target: String,
        /// 1-based line where the reference appeared.
        line: usize,
    },
    /// A cycle in `![[ ]]` justification edges.
    JustificationCycle {
        /// Cycle path including the repeated start/end ID.
        path: Vec<String>,
    },
    /// A macro call site names an ID without a note.
    CallSiteUnknownNote {
        /// Unknown note ID from the macro.
        note_id: String,
        /// Macro used at the call site.
        kind: MacroKind,
        /// Source file containing the call site.
        file: PathBuf,
        /// 1-based line.
        line: usize,
    },
    /// A note has more than one `decided!` site.
    DuplicateDecidedSites {
        /// Offending note ID.
        note_id: String,
        /// Duplicate sites.
        sites: Vec<CallSite>,
    },
    /// An explicit decision note has no `decided!` site.
    MissingDecidedSite {
        /// Decision note ID.
        note_id: String,
    },
    /// An explicitly listed decision note does not exist in the wiki.
    UnknownDecisionNote {
        /// Unknown note ID.
        note_id: String,
    },
    /// A data-flow edge endpoint does not name a wiki note.
    DataFlowUnknownNote {
        /// Unknown note ID.
        note_id: String,
        /// Source file containing the `derive!` call.
        file: PathBuf,
        /// 1-based source line.
        line: usize,
    },
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownId {
                source_note,
                kind,
                target,
                line,
            } => write!(
                f,
                "note `{source_note}` line {line} references unknown ID `{target}` in {}",
                kind.as_str()
            ),
            Self::JustificationCycle { path } => {
                write!(f, "justification cycle: {}", path.join(" -> "))
            }
            Self::CallSiteUnknownNote {
                note_id,
                kind,
                file,
                line,
            } => write!(
                f,
                "{}! at {}:{} references unknown ID `{note_id}`",
                kind.as_str(),
                file.display(),
                line
            ),
            Self::DuplicateDecidedSites { note_id, sites } => {
                let locations = sites
                    .iter()
                    .map(CallSite::location)
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "note `{note_id}` must have exactly one decided! site, found {} ({locations})",
                    sites.len()
                )
            }
            Self::MissingDecidedSite { note_id } => write!(
                f,
                "decision note `{note_id}` must have exactly one decided! site, found none"
            ),
            Self::UnknownDecisionNote { note_id } => {
                write!(f, "decision note `{note_id}` does not exist in the wiki")
            }
            Self::DataFlowUnknownNote {
                note_id,
                file,
                line,
            } => write!(
                f,
                "data-flow edge at {}:{} references unknown ID `{note_id}`",
                file.display(),
                line
            ),
        }
    }
}

impl std::error::Error for GraphError {}

/// A collection of graph-validation errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphErrors(pub Vec<GraphError>);

impl GraphErrors {
    /// Construct from a non-empty error list.
    pub fn new(errors: Vec<GraphError>) -> Self {
        Self(errors)
    }

    /// Borrow the error list.
    pub fn errors(&self) -> &[GraphError] {
        &self.0
    }

    /// Consume the wrapper and return the error list.
    pub fn into_vec(self) -> Vec<GraphError> {
        self.0
    }
}

impl fmt::Display for GraphErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, error) in self.0.iter().enumerate() {
            if index > 0 {
                write!(f, "; ")?;
            }
            write!(f, "{error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for GraphErrors {}

impl IntoIterator for GraphErrors {
    type Item = GraphError;
    type IntoIter = std::vec::IntoIter<GraphError>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl From<Vec<GraphError>> for GraphErrors {
    fn from(errors: Vec<GraphError>) -> Self {
        Self(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiki::parse_note;

    fn wiki_with(notes: &[(&str, &str)]) -> Wiki {
        let mut wiki = Wiki::new();
        for (id, source) in notes {
            let note = parse_note(id, source).expect("test note should parse");
            wiki.notes.insert((*id).to_string(), note);
        }
        wiki
    }

    #[test]
    fn accepts_valid_links_and_links_into_graph_edges() {
        let wiki = wiki_with(&[
            (
                "imu_cutoff",
                "Rests on ![[imu_sample_rate]]. See [[overload_drop_oldest]]. {{imu_cutoff}}\n",
            ),
            ("imu_sample_rate", "Samples at 1 kHz.\n"),
            ("overload_drop_oldest", "Drop old.\n"),
        ]);
        let graph = Graph::from_wiki(&wiki).expect("graph should validate");
        assert_eq!(
            graph.justification_dependencies("imu_cutoff"),
            vec!["imu_sample_rate"]
        );
        assert!(graph
            .edges
            .iter()
            .any(|edge| edge.kind == EdgeKind::Mention && edge.to == "overload_drop_oldest"));
    }

    #[test]
    fn rejects_unknown_ids_in_every_reference_kind() {
        let wiki = wiki_with(&[(
            "a",
            "[[missing_mention]] ![[missing_rest]] {{missing_sub}}\n```sql check=x\nSELECT $missing_param\n```\n",
        )]);
        let errors = Graph::from_wiki(&wiki).unwrap_err();
        let kinds: BTreeSet<EdgeKind> = errors
            .errors()
            .iter()
            .filter_map(|error| match error {
                GraphError::UnknownId { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds,
            BTreeSet::from([
                EdgeKind::Mention,
                EdgeKind::Justification,
                EdgeKind::Substitution,
                EdgeKind::SqlParameter,
            ])
        );
    }

    #[test]
    fn allows_builtin_as_of_sql_parameter() {
        let wiki = wiki_with(&[(
            "a",
            "```sql check=x\nSELECT * FROM t WHERE ts > $as_of::TIMESTAMP\n```\n",
        )]);
        Graph::from_wiki(&wiki).expect("$as_of should be built in");
    }

    #[test]
    fn rejects_justification_cycles_with_path() {
        let wiki = wiki_with(&[
            ("a", "Rests on ![[b]].\n"),
            ("b", "Rests on ![[c]].\n"),
            ("c", "Rests on ![[a]].\n"),
        ]);
        let errors = Graph::from_wiki(&wiki).unwrap_err();
        let error = errors.errors().iter().find_map(|error| match error {
            GraphError::JustificationCycle { path } => Some(path),
            _ => None,
        });
        let path = error.expect("cycle error");
        assert_eq!(path, &vec!["a", "b", "c", "a"]);
    }

    #[test]
    fn rejects_duplicate_and_missing_decided_sites() {
        let wiki = wiki_with(&[("a", "Decision.\n"), ("b", "Other decision.\n")]);
        let call_sites = vec![
            CallSite::decided("a", "src/lib.rs", 10),
            CallSite::decided("a", "src/lib.rs", 20),
            CallSite::open("b", "src/lib.rs", 30),
        ];

        let graph = Graph::from_wiki_with_call_sites(&wiki, &[]).expect("base graph");
        let duplicate_error = graph.validate_decisions(["a"]).unwrap_err();
        assert!(duplicate_error
            .to_string()
            .contains("must have exactly one decided! site, found none"));

        let errors =
            validate_call_sites_with_decisions(&wiki, &call_sites, ["a", "b"]).unwrap_err();
        let messages = errors.to_string();
        assert!(messages.contains("note `a` must have exactly one decided! site, found 2"));
        assert!(
            messages.contains("decision note `b` must have exactly one decided! site, found none")
        );
    }

    #[test]
    fn proof_block_notes_are_ordinary_graph_nodes_without_decided_sites() {
        let wiki = wiki_with(&[
            (
                "verified_claim",
                "Claim. Rests on ![[context]]. See [[other]].\n\n```proof check=claim-holds\ncomponent = c::f\nharness = h\nsources = src/lib.rs\ncommand = cargo test\n```\n",
            ),
            ("context", "Context.\n"),
            ("other", "Other.\n"),
        ]);
        let graph = Graph::from_wiki(&wiki).expect("proof note needs no decided site");
        assert!(graph.notes.contains_key("verified_claim"));
        assert!(graph.edges.iter().any(|edge| edge.from == "verified_claim"
            && edge.to == "context"
            && edge.kind == EdgeKind::Justification));
        assert!(graph.edges.iter().any(|edge| edge.from == "verified_claim"
            && edge.to == "other"
            && edge.kind == EdgeKind::Mention));
        let call_sites = vec![
            CallSite::decided("other", "src/lib.rs", 1),
            CallSite::decided("other", "src/lib.rs", 2),
        ];
        let errors = Graph::from_wiki_with_call_sites(&wiki, &call_sites).unwrap_err();
        assert!(errors
            .to_string()
            .contains("note `other` must have exactly one decided! site, found 2"));
    }

    #[test]
    fn rejects_unknown_call_site_note() {
        let wiki = wiki_with(&[("a", "Decision.\n")]);
        let call_sites = vec![CallSite::decided("missing", "src/lib.rs", 10)];
        let errors = Graph::from_wiki_with_call_sites(&wiki, &call_sites).unwrap_err();
        assert!(errors
            .to_string()
            .contains("references unknown ID `missing`"));
    }
}
