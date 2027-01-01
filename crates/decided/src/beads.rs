//! Beads integration runner with an injectable `bd` adapter.
//!
//! The runner consumes computed decision status and query results, creates or
//! updates one Bead per stable `(note ID, issue kind)` key, and keeps blocking
//! dependencies out of provisional work. It never edits wiki notes or SQL
//! queries, and it never records acceptance: closing a Bead never accepts a
//! decision. Only the explicit acceptance lock write path does that.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};

/// Metadata key recording the stable deduplication key on a Bead.
pub const METADATA_DEDUP_KEY: &str = "decided.dedup_key";
/// Metadata key recording the wiki note ID on a Bead.
pub const METADATA_NOTE_ID: &str = "decided.note_id";
/// Metadata key recording the issue kind on a Bead.
pub const METADATA_ISSUE_KIND: &str = "decided.issue_kind";
/// Metadata key recording whether a human acceptance gate is required.
pub const METADATA_HUMAN_GATE: &str = "decided.human_acceptance_gate";
/// Metadata key recording the acceptance gate mode (`human` or `none`).
pub const METADATA_ACCEPTANCE_GATE: &str = "decided.acceptance_gate";
/// Metadata key recording whether the work is provisional.
pub const METADATA_PROVISIONAL: &str = "decided.provisional";
/// Metadata key recording the proof check name for `failed-proof` issues.
pub const METADATA_CHECK_NAME: &str = "decided.check_name";
/// Metadata key recording the observed proof freshness result.
pub const METADATA_PROOF_RESULT: &str = "decided.proof_result";
/// Metadata key recording the artifact name for `artifact-provenance` issues.
pub const METADATA_ARTIFACT_NAME: &str = "decided.artifact_name";
/// Metadata key recording the observed artifact freshness result.
pub const METADATA_ARTIFACT_RESULT: &str = "decided.artifact_result";

/// Kind of work item derived from computed decision status and query output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BeadIssueKind {
    /// An open decision that needs a human acceptance gate.
    OpenDecision,
    /// A failed (or unrunnable) SQL check.
    FailedCheck,
    /// A decision whose status is `SUSPECT`.
    SuspectDecision,
    /// A `sql ready` query that returned actionable rows.
    ReadyQuery,
    /// A proof obligation whose stored freshness result is not `PASS`.
    FailedProof,
    /// An artifact block whose recorded provenance freshness is not `CURRENT`.
    ArtifactProvenance,
}

impl BeadIssueKind {
    /// Stable kebab-case name used in titles and metadata.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenDecision => "open-decision",
            Self::FailedCheck => "failed-check",
            Self::SuspectDecision => "suspect-decision",
            Self::ReadyQuery => "ready-query",
            Self::FailedProof => "failed-proof",
            Self::ArtifactProvenance => "artifact-provenance",
        }
    }

    /// Parse a stable issue-kind name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "open-decision" => Some(Self::OpenDecision),
            "failed-check" => Some(Self::FailedCheck),
            "suspect-decision" => Some(Self::SuspectDecision),
            "ready-query" => Some(Self::ReadyQuery),
            "failed-proof" => Some(Self::FailedProof),
            "artifact-provenance" => Some(Self::ArtifactProvenance),
            _ => None,
        }
    }
}

impl fmt::Display for BeadIssueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Stable deduplication key for a Bead work item.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BeadKey {
    /// Wiki note ID this item belongs to.
    pub note_id: String,
    /// Kind of work item.
    pub issue_kind: BeadIssueKind,
    /// Proof check name for `failed-proof` items; `None` for all other kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_name: Option<String>,
    /// Artifact name for `artifact-provenance` items; `None` for all other
    /// kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_name: Option<String>,
}

impl BeadKey {
    /// Construct a key from a note ID and issue kind.
    #[must_use]
    pub fn new(note_id: impl Into<String>, issue_kind: BeadIssueKind) -> Self {
        Self {
            note_id: note_id.into(),
            issue_kind,
            check_name: None,
            artifact_name: None,
        }
    }

    /// Construct a proof-specific key for a `failed-proof` work item.
    #[must_use]
    pub fn for_failed_proof(note_id: impl Into<String>, check_name: impl Into<String>) -> Self {
        Self::new(note_id, BeadIssueKind::FailedProof).with_check_name(check_name)
    }

    /// Attach a proof check name to this key.
    #[must_use]
    pub fn with_check_name(mut self, check_name: impl Into<String>) -> Self {
        self.check_name = Some(check_name.into());
        self
    }

    /// Construct an artifact-specific key for an `artifact-provenance` work
    /// item.
    #[must_use]
    pub fn for_artifact(note_id: impl Into<String>, artifact_name: impl Into<String>) -> Self {
        Self::new(note_id, BeadIssueKind::ArtifactProvenance).with_artifact_name(artifact_name)
    }

    /// Attach an artifact name to this key.
    #[must_use]
    pub fn with_artifact_name(mut self, artifact_name: impl Into<String>) -> Self {
        self.artifact_name = Some(artifact_name.into());
        self
    }

    /// Stable string form (`<note_id>:<issue_kind>` for existing kinds,
    /// `<note_id>:failed-proof:<check_name>` for `failed-proof` items, and
    /// `<note_id>:artifact-provenance:<artifact_name>` for
    /// `artifact-provenance` items).
    #[must_use]
    pub fn dedup_key(&self) -> String {
        match (&self.issue_kind, &self.check_name, &self.artifact_name) {
            (BeadIssueKind::FailedProof, Some(check_name), _) => {
                format!(
                    "{}:{}:{}",
                    self.note_id,
                    self.issue_kind.as_str(),
                    check_name
                )
            }
            (BeadIssueKind::ArtifactProvenance, _, Some(artifact_name)) => {
                format!(
                    "{}:{}:{}",
                    self.note_id,
                    self.issue_kind.as_str(),
                    artifact_name
                )
            }
            _ => format!("{}:{}", self.note_id, self.issue_kind.as_str()),
        }
    }
}

impl fmt::Display for BeadKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.dedup_key())
    }
}

/// A Bead work item derived from computed status/query output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeadIssue {
    /// Stable deduplication key.
    pub key: BeadKey,
    /// Bead title.
    pub title: String,
    /// Bead description.
    pub description: String,
    /// Bead issue type passed to `bd` (`task`, `decision`, ...).
    pub issue_type: String,
    /// Bead priority (`0`-`4` or `P0`-`P4`).
    pub priority: String,
    /// Optional acceptance criteria text.
    pub acceptance: Option<String>,
    /// Labels applied to the Bead.
    pub labels: Vec<String>,
    /// Whether this work item carries a human acceptance gate.
    pub human_acceptance_gate: bool,
    /// Whether this work stems from provisional/open decision state.
    pub provisional: bool,
    /// Work items that must complete before this item can start. Provisional
    /// items are always left unblocked by the runner regardless of this list.
    pub blocked_by: Vec<BeadKey>,
    /// Additional metadata merged into the runner-managed metadata.
    pub extra_metadata: BTreeMap<String, String>,
}

impl BeadIssue {
    /// Construct an issue with default `task` type, priority `2`, and no
    /// blocking dependencies.
    #[must_use]
    pub fn new(key: BeadKey, title: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            key,
            title: title.into(),
            description: description.into(),
            issue_type: "task".to_string(),
            priority: "2".to_string(),
            acceptance: None,
            labels: Vec::new(),
            human_acceptance_gate: false,
            provisional: false,
            blocked_by: Vec::new(),
            extra_metadata: BTreeMap::new(),
        }
    }

    /// Mark whether this issue carries a human acceptance gate.
    #[must_use]
    pub fn with_human_acceptance_gate(mut self, required: bool) -> Self {
        self.human_acceptance_gate = required;
        self
    }

    /// Mark whether this issue stems from provisional/open state.
    #[must_use]
    pub fn with_provisional(mut self, provisional: bool) -> Self {
        self.provisional = provisional;
        self
    }

    /// Set the Bead issue type.
    #[must_use]
    pub fn with_issue_type(mut self, issue_type: impl Into<String>) -> Self {
        self.issue_type = issue_type.into();
        self
    }

    /// Set the Bead priority.
    #[must_use]
    pub fn with_priority(mut self, priority: impl Into<String>) -> Self {
        self.priority = priority.into();
        self
    }

    /// Set acceptance criteria text.
    #[must_use]
    pub fn with_acceptance(mut self, acceptance: impl Into<String>) -> Self {
        self.acceptance = Some(acceptance.into());
        self
    }

    /// Add a label.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.labels.push(label.into());
        self
    }

    /// Add a blocking dependency key.
    #[must_use]
    pub fn with_blocked_by(mut self, dependency: BeadKey) -> Self {
        self.blocked_by.push(dependency);
        self
    }

    /// Add extra metadata.
    #[must_use]
    pub fn with_metadata(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_metadata.insert(key.into(), value.into());
        self
    }

    /// Full metadata written to the Bead.
    #[must_use]
    pub fn metadata(&self) -> BTreeMap<String, String> {
        let mut metadata = self.extra_metadata.clone();
        metadata.insert(METADATA_NOTE_ID.to_string(), self.key.note_id.clone());
        metadata.insert(
            METADATA_ISSUE_KIND.to_string(),
            self.key.issue_kind.as_str().to_string(),
        );
        metadata.insert(METADATA_DEDUP_KEY.to_string(), self.key.dedup_key());
        metadata.insert(
            METADATA_HUMAN_GATE.to_string(),
            self.human_acceptance_gate.to_string(),
        );
        metadata.insert(
            METADATA_ACCEPTANCE_GATE.to_string(),
            if self.human_acceptance_gate {
                "human".to_string()
            } else {
                "none".to_string()
            },
        );
        metadata.insert(
            METADATA_PROVISIONAL.to_string(),
            self.provisional.to_string(),
        );
        if let Some(check_name) = &self.key.check_name {
            metadata.insert(METADATA_CHECK_NAME.to_string(), check_name.clone());
        }
        if let Some(artifact_name) = &self.key.artifact_name {
            metadata.insert(METADATA_ARTIFACT_NAME.to_string(), artifact_name.clone());
        }
        metadata
    }
}

/// An existing Bead record returned by an adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeadRecord {
    /// Bead ID.
    pub id: String,
    /// Bead status (`open`, `in_progress`, `closed`, ...).
    pub status: String,
    /// Bead title.
    pub title: String,
    /// Bead description.
    pub description: String,
    /// Bead issue type.
    pub issue_type: String,
    /// Bead priority.
    pub priority: String,
    /// Optional acceptance criteria.
    pub acceptance: Option<String>,
    /// Bead labels.
    pub labels: Vec<String>,
    /// Bead metadata.
    pub metadata: BTreeMap<String, String>,
    /// IDs of blocking dependencies (blockers) recorded on this Bead.
    pub dependencies: BTreeSet<String>,
}

impl BeadRecord {
    /// Construct a record with fields copied from an issue and no dependencies.
    #[must_use]
    pub fn from_issue(id: impl Into<String>, issue: &BeadIssue) -> Self {
        Self {
            id: id.into(),
            status: "open".to_string(),
            title: issue.title.clone(),
            description: issue.description.clone(),
            issue_type: issue.issue_type.clone(),
            priority: issue.priority.clone(),
            acceptance: issue.acceptance.clone(),
            labels: issue.labels.clone(),
            metadata: issue.metadata(),
            dependencies: BTreeSet::new(),
        }
    }

    /// Stable deduplication key recorded in metadata, if present.
    #[must_use]
    pub fn key(&self) -> Option<BeadKey> {
        let note_id = self.metadata.get(METADATA_NOTE_ID)?;
        let kind = self
            .metadata
            .get(METADATA_ISSUE_KIND)
            .and_then(|value| BeadIssueKind::parse(value))?;
        let mut key = BeadKey::new(note_id.clone(), kind);
        if kind == BeadIssueKind::FailedProof {
            let check_name = self.metadata.get(METADATA_CHECK_NAME).cloned().or_else(|| {
                self.metadata.get(METADATA_DEDUP_KEY).and_then(|dedup| {
                    dedup
                        .strip_prefix(&format!("{note_id}:failed-proof:"))
                        .map(str::to_string)
                })
            });
            if let Some(check_name) = check_name {
                key = key.with_check_name(check_name);
            }
        }
        if kind == BeadIssueKind::ArtifactProvenance {
            let artifact_name = self
                .metadata
                .get(METADATA_ARTIFACT_NAME)
                .cloned()
                .or_else(|| {
                    self.metadata.get(METADATA_DEDUP_KEY).and_then(|dedup| {
                        dedup
                            .strip_prefix(&format!("{note_id}:artifact-provenance:"))
                            .map(str::to_string)
                    })
                });
            if let Some(artifact_name) = artifact_name {
                key = key.with_artifact_name(artifact_name);
            }
        }
        Some(key)
    }

    /// Whether the Bead is closed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        matches!(self.status.as_str(), "closed" | "done")
    }
}

/// Injectable adapter around the `bd` CLI.
///
/// Implementations must only manage Beads issues/dependencies. They must never
/// write acceptance locks or mutate wiki notes or SQL files.
pub trait BdAdapter {
    /// List candidate Beads for synchronization.
    fn list_beads(&mut self) -> Result<Vec<BeadRecord>, BeadError>;
    /// Create a new Bead and return its record.
    fn create_bead(&mut self, issue: &BeadIssue) -> Result<BeadRecord, BeadError>;
    /// Update an existing Bead's title, description, and metadata.
    fn update_bead(&mut self, bead_id: &str, issue: &BeadIssue) -> Result<(), BeadError>;
    /// Reopen a closed Bead because its condition is still present.
    fn reopen_bead(&mut self, bead_id: &str, reason: &str) -> Result<(), BeadError>;
    /// Add a blocking dependency from `blocked_bead_id` to `blocker_bead_id`.
    fn add_dependency(
        &mut self,
        blocked_bead_id: &str,
        blocker_bead_id: &str,
    ) -> Result<(), BeadError>;
    /// Close a Bead. This never records acceptance of a decision.
    fn close_bead(&mut self, bead_id: &str, reason: &str) -> Result<(), BeadError>;
}

/// Errors produced by the Beads runner or its adapters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BeadError {
    /// Adapter/command failure.
    Adapter(String),
    /// A blocking dependency key was not present in the sync batch or adapters.
    UnknownDependency {
        /// Issue that requested the dependency.
        key: Box<BeadKey>,
        /// Missing dependency key.
        dependency: Box<BeadKey>,
    },
}

impl fmt::Display for BeadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Adapter(message) => write!(f, "beads adapter error: {message}"),
            Self::UnknownDependency { key, dependency } => write!(
                f,
                "issue `{key}` depends on unknown Bead key `{dependency}`"
            ),
        }
    }
}

impl std::error::Error for BeadError {}

/// Options for one synchronization pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BeadSyncOptions {
    /// Report planned actions without mutating the Beads store.
    pub dry_run: bool,
}

/// Action taken for one derived issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeadAction {
    /// A new Bead was created.
    Created,
    /// An existing open Bead was updated.
    Updated,
    /// An existing closed Bead was reopened.
    Reopened,
    /// An existing Bead already matched.
    Unchanged,
    /// Dry-run would create a new Bead.
    WouldCreate,
    /// Dry-run would update an existing Bead.
    WouldUpdate,
    /// Dry-run would reopen an existing closed Bead.
    WouldReopen,
}

impl BeadAction {
    /// Stable machine-readable name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Reopened => "reopened",
            Self::Unchanged => "unchanged",
            Self::WouldCreate => "would_create",
            Self::WouldUpdate => "would_update",
            Self::WouldReopen => "would_reopen",
        }
    }
}

/// Action taken for one blocking dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyAction {
    /// Blocking dependency was added.
    Added,
    /// Blocking dependency already existed.
    AlreadyPresent,
    /// Dry-run would add the dependency.
    WouldAdd,
    /// Dependency was deliberately skipped because the issue is provisional.
    SkippedProvisional,
}

impl DependencyAction {
    /// Stable machine-readable name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::AlreadyPresent => "already_present",
            Self::WouldAdd => "would_add",
            Self::SkippedProvisional => "skipped_provisional",
        }
    }
}

/// Result of one dependency operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeadDependencyResult {
    /// Key of the blocking issue.
    pub blocker_key: BeadKey,
    /// Resolved blocking Bead ID, if any.
    pub blocker_bead_id: Option<String>,
    /// What happened to the dependency.
    pub action: DependencyAction,
}

/// Result of one issue synchronization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeadIssueResult {
    /// Stable deduplication key.
    pub key: BeadKey,
    /// Resolved Bead ID, if existing/created.
    pub bead_id: Option<String>,
    /// Action taken for the issue.
    pub action: BeadAction,
    /// Dependency operations for the issue.
    pub dependencies: Vec<BeadDependencyResult>,
}

/// Result of one Beads synchronization pass.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeadSyncReport {
    /// Whether this was a dry run.
    pub dry_run: bool,
    /// Per-issue results in stable key order.
    pub issues: Vec<BeadIssueResult>,
    /// Number of Beads created.
    pub created: usize,
    /// Number of Beads updated.
    pub updated: usize,
    /// Number of closed Beads reopened.
    pub reopened: usize,
    /// Number of Beads already up to date.
    pub unchanged: usize,
    /// Number of Beads that would be created in dry-run.
    pub would_create: usize,
    /// Number of Beads that would be updated in dry-run.
    pub would_update: usize,
    /// Number of closed Beads that would be reopened in dry-run.
    pub would_reopen: usize,
    /// Number of blocking dependencies added.
    pub dependencies_added: usize,
    /// Number of blocking dependencies already present.
    pub dependencies_already_present: usize,
    /// Number of blocking dependencies that would be added in dry-run.
    pub dependencies_would_add: usize,
    /// Number of blocking dependencies skipped for provisional work.
    pub dependencies_skipped_provisional: usize,
}

/// Reconcile derived Bead issues through an injectable adapter.
pub fn sync_beads<A>(
    adapter: &mut A,
    issues: &[BeadIssue],
    options: BeadSyncOptions,
) -> Result<BeadSyncReport, BeadError>
where
    A: BdAdapter + ?Sized,
{
    let mut issue_map: BTreeMap<BeadKey, BeadIssue> = BTreeMap::new();
    for issue in issues {
        issue_map.insert(issue.key.clone(), issue.clone());
    }

    let existing_records = adapter.list_beads()?;
    let mut existing_by_key: BTreeMap<BeadKey, BeadRecord> = BTreeMap::new();
    let mut existing_by_id: BTreeMap<String, BeadRecord> = BTreeMap::new();
    for record in existing_records {
        existing_by_id.insert(record.id.clone(), record.clone());
        if let Some(key) = record.key() {
            existing_by_key.entry(key).or_insert(record);
        }
    }

    let mut report = BeadSyncReport {
        dry_run: options.dry_run,
        ..BeadSyncReport::default()
    };
    let mut resolved_ids: BTreeMap<BeadKey, Option<String>> = BTreeMap::new();
    let mut issue_results: BTreeMap<BeadKey, BeadIssueResult> = BTreeMap::new();

    for (key, issue) in &issue_map {
        let (action, bead_id) = match existing_by_key.get(key) {
            Some(record) => {
                let differs = record_differs(record, issue);
                if record.is_closed() {
                    if options.dry_run {
                        (BeadAction::WouldReopen, Some(record.id.clone()))
                    } else {
                        adapter.reopen_bead(&record.id, "Decided condition is still present")?;
                        if differs {
                            adapter.update_bead(&record.id, issue)?;
                        }
                        (BeadAction::Reopened, Some(record.id.clone()))
                    }
                } else if differs {
                    if options.dry_run {
                        (BeadAction::WouldUpdate, Some(record.id.clone()))
                    } else {
                        adapter.update_bead(&record.id, issue)?;
                        (BeadAction::Updated, Some(record.id.clone()))
                    }
                } else {
                    (BeadAction::Unchanged, Some(record.id.clone()))
                }
            }
            None => {
                if options.dry_run {
                    (BeadAction::WouldCreate, None)
                } else {
                    let created = adapter.create_bead(issue)?;
                    (BeadAction::Created, Some(created.id))
                }
            }
        };

        match action {
            BeadAction::Created => report.created += 1,
            BeadAction::Updated => report.updated += 1,
            BeadAction::Reopened => report.reopened += 1,
            BeadAction::Unchanged => report.unchanged += 1,
            BeadAction::WouldCreate => report.would_create += 1,
            BeadAction::WouldUpdate => report.would_update += 1,
            BeadAction::WouldReopen => report.would_reopen += 1,
        }
        resolved_ids.insert(key.clone(), bead_id.clone());
        issue_results.insert(
            key.clone(),
            BeadIssueResult {
                key: key.clone(),
                bead_id,
                action,
                dependencies: Vec::new(),
            },
        );
    }

    for (key, issue) in &issue_map {
        let blocked_id = resolved_ids.get(key).cloned().flatten();
        let mut dependency_results = Vec::new();
        if issue.provisional {
            for dependency in &issue.blocked_by {
                let blocker_id = resolved_ids
                    .get(dependency)
                    .cloned()
                    .flatten()
                    .or_else(|| existing_by_key.get(dependency).map(|r| r.id.clone()));
                report.dependencies_skipped_provisional += 1;
                dependency_results.push(BeadDependencyResult {
                    blocker_key: dependency.clone(),
                    blocker_bead_id: blocker_id,
                    action: DependencyAction::SkippedProvisional,
                });
            }
        } else {
            for dependency in &issue.blocked_by {
                let blocker_id = resolved_ids
                    .get(dependency)
                    .cloned()
                    .flatten()
                    .or_else(|| existing_by_key.get(dependency).map(|r| r.id.clone()));
                let Some(blocker_id) = blocker_id else {
                    if options.dry_run {
                        report.dependencies_would_add += 1;
                        dependency_results.push(BeadDependencyResult {
                            blocker_key: dependency.clone(),
                            blocker_bead_id: None,
                            action: DependencyAction::WouldAdd,
                        });
                        continue;
                    }
                    return Err(BeadError::UnknownDependency {
                        key: Box::new(key.clone()),
                        dependency: Box::new(dependency.clone()),
                    });
                };
                let already_present = match &blocked_id {
                    Some(id) => existing_by_id
                        .get(id)
                        .map(|record| record.dependencies.contains(&blocker_id))
                        .unwrap_or(false),
                    None => false,
                };
                if already_present {
                    report.dependencies_already_present += 1;
                    dependency_results.push(BeadDependencyResult {
                        blocker_key: dependency.clone(),
                        blocker_bead_id: Some(blocker_id),
                        action: DependencyAction::AlreadyPresent,
                    });
                } else if options.dry_run {
                    report.dependencies_would_add += 1;
                    dependency_results.push(BeadDependencyResult {
                        blocker_key: dependency.clone(),
                        blocker_bead_id: Some(blocker_id),
                        action: DependencyAction::WouldAdd,
                    });
                } else {
                    let Some(blocked_id) = blocked_id.as_deref() else {
                        return Err(BeadError::Adapter(format!(
                            "missing resolved Bead ID for `{key}`"
                        )));
                    };
                    adapter.add_dependency(blocked_id, &blocker_id)?;
                    report.dependencies_added += 1;
                    dependency_results.push(BeadDependencyResult {
                        blocker_key: dependency.clone(),
                        blocker_bead_id: Some(blocker_id),
                        action: DependencyAction::Added,
                    });
                }
            }
        }
        if let Some(result) = issue_results.get_mut(key) {
            result.dependencies = dependency_results;
        }
    }

    report.issues = issue_results.into_values().collect();
    Ok(report)
}

fn record_differs(record: &BeadRecord, issue: &BeadIssue) -> bool {
    if record.title != issue.title
        || record.description != issue.description
        || record.issue_type != issue.issue_type
        || record.priority != issue.priority
        || record.acceptance != issue.acceptance
    {
        return true;
    }
    let record_labels: BTreeSet<&String> = record.labels.iter().collect();
    let issue_labels: BTreeSet<&String> = issue.labels.iter().collect();
    if record_labels != issue_labels {
        return true;
    }
    let expected_metadata = issue.metadata();
    expected_metadata
        .iter()
        .any(|(key, value)| record.metadata.get(key) != Some(value))
}

/// In-memory fake `bd` adapter for tests and dry-run verification.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FakeBdAdapter {
    next_id: usize,
    /// Beads keyed by IDs.
    pub beads: BTreeMap<String, BeadRecord>,
    /// Recorded adapter calls, in order.
    pub calls: Vec<String>,
}

impl FakeBdAdapter {
    /// Create an empty fake adapter.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert an existing Bead record (for deduplication tests).
    pub fn insert_bead(&mut self, record: BeadRecord) {
        self.beads.insert(record.id.clone(), record);
    }

    /// Find a Bead by its stable deduplication key.
    #[must_use]
    pub fn bead_for_key(&self, key: &BeadKey) -> Option<&BeadRecord> {
        self.beads
            .values()
            .find(|record| record.key().as_ref() == Some(key))
    }

    /// Return blocker Bead IDs recorded for a Bead.
    #[must_use]
    pub fn blockers_of(&self, bead_id: &str) -> Vec<String> {
        self.beads
            .get(bead_id)
            .map(|record| record.dependencies.iter().cloned().collect())
            .unwrap_or_default()
    }
}

impl BdAdapter for FakeBdAdapter {
    fn list_beads(&mut self) -> Result<Vec<BeadRecord>, BeadError> {
        self.calls.push("list".to_string());
        Ok(self.beads.values().cloned().collect())
    }

    fn create_bead(&mut self, issue: &BeadIssue) -> Result<BeadRecord, BeadError> {
        self.next_id += 1;
        let id = format!("decided-fake-{}", self.next_id);
        let record = BeadRecord::from_issue(&id, issue);
        self.beads.insert(id.clone(), record.clone());
        self.calls.push(format!("create {id} {}", issue.key));
        Ok(record)
    }

    fn update_bead(&mut self, bead_id: &str, issue: &BeadIssue) -> Result<(), BeadError> {
        let Some(record) = self.beads.get_mut(bead_id) else {
            return Err(BeadError::Adapter(format!("unknown Bead `{bead_id}`")));
        };
        record.title = issue.title.clone();
        record.description = issue.description.clone();
        record.issue_type = issue.issue_type.clone();
        record.priority = issue.priority.clone();
        record.acceptance = issue.acceptance.clone();
        record.labels = issue.labels.clone();
        record.metadata = issue.metadata();
        self.calls.push(format!("update {bead_id} {}", issue.key));
        Ok(())
    }

    fn reopen_bead(&mut self, bead_id: &str, _reason: &str) -> Result<(), BeadError> {
        let Some(record) = self.beads.get_mut(bead_id) else {
            return Err(BeadError::Adapter(format!("unknown Bead `{bead_id}`")));
        };
        record.status = "open".to_string();
        self.calls.push(format!("reopen {bead_id}"));
        Ok(())
    }

    fn add_dependency(
        &mut self,
        blocked_bead_id: &str,
        blocker_bead_id: &str,
    ) -> Result<(), BeadError> {
        let Some(record) = self.beads.get_mut(blocked_bead_id) else {
            return Err(BeadError::Adapter(format!(
                "unknown blocked Bead `{blocked_bead_id}`"
            )));
        };
        record.dependencies.insert(blocker_bead_id.to_string());
        self.calls.push(format!(
            "dep {blocked_bead_id} blocked-by {blocker_bead_id}"
        ));
        Ok(())
    }

    fn close_bead(&mut self, bead_id: &str, _reason: &str) -> Result<(), BeadError> {
        let Some(record) = self.beads.get_mut(bead_id) else {
            return Err(BeadError::Adapter(format!("unknown Bead `{bead_id}`")));
        };
        record.status = "closed".to_string();
        self.calls.push(format!("close {bead_id}"));
        Ok(())
    }
}

/// Real `bd` CLI adapter.
#[derive(Clone, Debug)]
pub struct BdCliAdapter {
    binary: PathBuf,
    root: Option<PathBuf>,
}

impl BdCliAdapter {
    /// Create an adapter that invokes `binary` (typically `bd`).
    #[must_use]
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            root: None,
        }
    }

    /// Run `bd` commands against a repository root via `bd -C <root>`.
    #[must_use]
    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = Some(root.into());
        self
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.binary);
        if let Some(root) = &self.root {
            command.arg("-C").arg(root);
        }
        command
    }

    fn run(&self, args: &[String]) -> Result<String, BeadError> {
        let output = self.command().args(args).output().map_err(|error| {
            BeadError::Adapter(format!(
                "failed to run `{}`: {error}",
                self.binary.display()
            ))
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let message = if !stderr.is_empty() { stderr } else { stdout };
            return Err(BeadError::Adapter(format!(
                "`{} {}` failed: {message}",
                self.binary.display(),
                args.join(" ")
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

impl BdAdapter for BdCliAdapter {
    fn list_beads(&mut self) -> Result<Vec<BeadRecord>, BeadError> {
        let args: Vec<String> = [
            "list",
            "--json",
            "--all",
            "--flat",
            "--has-metadata-key",
            METADATA_DEDUP_KEY,
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let output = self.run(&args)?;
        if output.is_empty() {
            return Ok(Vec::new());
        }
        let value: serde_json::Value = serde_json::from_str(&output)
            .map_err(|error| BeadError::Adapter(format!("invalid JSON from bd list: {error}")))?;
        let items: Vec<&serde_json::Value> = match &value {
            serde_json::Value::Array(items) => items.iter().collect(),
            serde_json::Value::Object(object) => object
                .get("issues")
                .and_then(serde_json::Value::as_array)
                .map(|items| items.iter().collect())
                .unwrap_or_else(|| vec![&value]),
            _ => Vec::new(),
        };
        Ok(items.into_iter().filter_map(parse_record_value).collect())
    }

    fn create_bead(&mut self, issue: &BeadIssue) -> Result<BeadRecord, BeadError> {
        let metadata = serde_json::to_string(&issue.metadata())
            .map_err(|error| BeadError::Adapter(format!("metadata JSON error: {error}")))?;
        let mut args = vec![
            "create".to_string(),
            "--json".to_string(),
            "--title".to_string(),
            issue.title.clone(),
            "--description".to_string(),
            issue.description.clone(),
            "--type".to_string(),
            issue.issue_type.clone(),
            "--priority".to_string(),
            issue.priority.clone(),
            "--metadata".to_string(),
            metadata,
        ];
        if let Some(acceptance) = &issue.acceptance {
            args.push("--acceptance".to_string());
            args.push(acceptance.clone());
        }
        if !issue.labels.is_empty() {
            args.push("--labels".to_string());
            args.push(issue.labels.join(","));
        }
        let output = self.run(&args)?;
        let value: serde_json::Value = serde_json::from_str(&output)
            .map_err(|error| BeadError::Adapter(format!("invalid JSON from bd create: {error}")))?;
        let id = value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                value
                    .as_array()
                    .and_then(|items| items.first())
                    .and_then(|item| item.get("id"))
                    .and_then(serde_json::Value::as_str)
            })
            .ok_or_else(|| {
                BeadError::Adapter(format!("bd create did not return an issue id: {output}"))
            })?;
        Ok(BeadRecord::from_issue(id, issue))
    }

    fn update_bead(&mut self, bead_id: &str, issue: &BeadIssue) -> Result<(), BeadError> {
        let mut args = vec![
            "update".to_string(),
            bead_id.to_string(),
            "--json".to_string(),
            "--title".to_string(),
            issue.title.clone(),
            "--description".to_string(),
            issue.description.clone(),
            "--type".to_string(),
            issue.issue_type.clone(),
            "--priority".to_string(),
            issue.priority.clone(),
        ];
        if let Some(acceptance) = &issue.acceptance {
            args.push("--acceptance".to_string());
            args.push(acceptance.clone());
        }
        for (key, value) in issue.metadata() {
            args.push("--set-metadata".to_string());
            args.push(format!("{key}={value}"));
        }
        self.run(&args)?;
        Ok(())
    }

    fn reopen_bead(&mut self, bead_id: &str, reason: &str) -> Result<(), BeadError> {
        let args = vec![
            "reopen".to_string(),
            bead_id.to_string(),
            "--reason".to_string(),
            reason.to_string(),
        ];
        self.run(&args)?;
        Ok(())
    }

    fn add_dependency(
        &mut self,
        blocked_bead_id: &str,
        blocker_bead_id: &str,
    ) -> Result<(), BeadError> {
        let args = vec![
            "dep".to_string(),
            "add".to_string(),
            blocked_bead_id.to_string(),
            blocker_bead_id.to_string(),
        ];
        match self.run(&args) {
            Ok(_) => Ok(()),
            Err(error) => {
                let message = error.to_string().to_lowercase();
                if message.contains("already exists")
                    || message.contains("already depends")
                    || message.contains("duplicate")
                {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    fn close_bead(&mut self, bead_id: &str, reason: &str) -> Result<(), BeadError> {
        let args = vec![
            "close".to_string(),
            bead_id.to_string(),
            "--reason".to_string(),
            reason.to_string(),
        ];
        self.run(&args)?;
        Ok(())
    }
}

fn parse_record_value(value: &serde_json::Value) -> Option<BeadRecord> {
    let object = value.as_object()?;
    let id = object.get("id")?.as_str()?.to_string();
    let status = object
        .get("status")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("open")
        .to_string();
    let title = object
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let description = object
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let issue_type = object
        .get("issue_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("task")
        .to_string();
    let priority = match object.get("priority") {
        Some(serde_json::Value::String(value)) => value.clone(),
        Some(serde_json::Value::Number(value)) => value.to_string(),
        _ => "2".to_string(),
    };
    let acceptance = object
        .get("acceptance_criteria")
        .or_else(|| object.get("acceptance"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let labels = match object.get("labels") {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(serde_json::Value::String(value)) => value
            .split(',')
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let mut metadata = BTreeMap::new();
    match object.get("metadata") {
        Some(serde_json::Value::Object(entries)) => {
            for (key, value) in entries {
                let text = match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                metadata.insert(key.clone(), text);
            }
        }
        Some(serde_json::Value::String(text)) => {
            if let Ok(serde_json::Value::Object(entries)) =
                serde_json::from_str::<serde_json::Value>(text)
            {
                for (key, value) in entries {
                    let text = match value {
                        serde_json::Value::String(text) => text,
                        other => other.to_string(),
                    };
                    metadata.insert(key, text);
                }
            }
        }
        _ => {}
    }
    let mut dependencies = BTreeSet::new();
    if let Some(serde_json::Value::Array(items)) = object.get("dependencies") {
        for item in items {
            let dependency_id = match item {
                serde_json::Value::String(id) => Some(id.as_str()),
                serde_json::Value::Object(entry) => {
                    entry.get("id").and_then(serde_json::Value::as_str)
                }
                _ => None,
            };
            let Some(dependency_id) = dependency_id else {
                continue;
            };
            let dependency_type = item
                .get("dependency_type")
                .or_else(|| item.get("type"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("blocks");
            if matches!(
                dependency_type,
                "blocks" | "blocked-by" | "depends-on" | "depends_on"
            ) {
                dependencies.insert(dependency_id.to_string());
            }
        }
    }
    Some(BeadRecord {
        id,
        status,
        title,
        description,
        issue_type,
        priority,
        acceptance,
        labels,
        metadata,
        dependencies,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record_with_metadata(metadata: BTreeMap<String, String>) -> BeadRecord {
        BeadRecord {
            id: "bd-1".to_string(),
            status: "open".to_string(),
            title: String::new(),
            description: String::new(),
            issue_type: "task".to_string(),
            priority: "2".to_string(),
            acceptance: None,
            labels: Vec::new(),
            metadata,
            dependencies: BTreeSet::new(),
        }
    }

    #[test]
    fn artifact_keys_use_dedup_suffix_and_metadata() {
        let key = BeadKey::for_artifact("evidence", "chart");
        assert_eq!(key.issue_kind, BeadIssueKind::ArtifactProvenance);
        assert_eq!(key.issue_kind.as_str(), "artifact-provenance");
        assert_eq!(
            BeadIssueKind::parse("artifact-provenance"),
            Some(BeadIssueKind::ArtifactProvenance)
        );
        assert_eq!(key.artifact_name.as_deref(), Some("chart"));
        assert_eq!(key.check_name, None);
        assert_eq!(key.dedup_key(), "evidence:artifact-provenance:chart");
        assert_eq!(key.to_string(), "evidence:artifact-provenance:chart");

        let nameless = BeadKey::new("evidence", BeadIssueKind::ArtifactProvenance);
        assert_eq!(nameless.dedup_key(), "evidence:artifact-provenance");

        let issue = BeadIssue::new(key.clone(), "title", "desc")
            .with_metadata(METADATA_ARTIFACT_RESULT, "STALE");
        let metadata = issue.metadata();
        assert_eq!(
            metadata.get(METADATA_ARTIFACT_NAME).map(String::as_str),
            Some("chart")
        );
        assert_eq!(
            metadata.get(METADATA_ARTIFACT_RESULT).map(String::as_str),
            Some("STALE")
        );
        assert_eq!(
            metadata.get(METADATA_ISSUE_KIND).map(String::as_str),
            Some("artifact-provenance")
        );
        assert_eq!(
            metadata.get(METADATA_DEDUP_KEY).map(String::as_str),
            Some("evidence:artifact-provenance:chart")
        );
        assert_eq!(
            metadata.get(METADATA_NOTE_ID).map(String::as_str),
            Some("evidence")
        );

        let record = BeadRecord::from_issue("bd-1", &issue);
        assert_eq!(record.key(), Some(key));
    }

    #[test]
    fn record_key_parses_artifact_name_from_metadata_or_dedup_suffix() {
        let metadata = BTreeMap::from([
            (METADATA_NOTE_ID.to_string(), "evidence".to_string()),
            (
                METADATA_ISSUE_KIND.to_string(),
                "artifact-provenance".to_string(),
            ),
            (
                METADATA_DEDUP_KEY.to_string(),
                "evidence:artifact-provenance:from-dedup".to_string(),
            ),
        ]);
        let record = record_with_metadata(metadata);
        assert_eq!(
            record.key(),
            Some(BeadKey::for_artifact("evidence", "from-dedup"))
        );

        let mut metadata = record.metadata.clone();
        metadata.insert(METADATA_ARTIFACT_NAME.to_string(), "explicit".to_string());
        let explicit = record_with_metadata(metadata);
        assert_eq!(
            explicit.key(),
            Some(BeadKey::for_artifact("evidence", "explicit"))
        );

        let metadata = BTreeMap::from([
            (METADATA_NOTE_ID.to_string(), "evidence".to_string()),
            (
                METADATA_ISSUE_KIND.to_string(),
                "artifact-provenance".to_string(),
            ),
        ]);
        let unnamed = record_with_metadata(metadata);
        assert_eq!(
            unnamed.key(),
            Some(BeadKey::new("evidence", BeadIssueKind::ArtifactProvenance))
        );
    }

    #[test]
    fn failed_proof_key_behavior_is_unchanged() {
        let key = BeadKey::for_failed_proof("verified_claim", "claim-holds");
        assert_eq!(key.issue_kind, BeadIssueKind::FailedProof);
        assert_eq!(key.check_name.as_deref(), Some("claim-holds"));
        assert_eq!(key.artifact_name, None);
        assert_eq!(key.dedup_key(), "verified_claim:failed-proof:claim-holds");
        assert_eq!(key.to_string(), "verified_claim:failed-proof:claim-holds");

        let issue = BeadIssue::new(key.clone(), "title", "desc");
        let metadata = issue.metadata();
        assert_eq!(
            metadata.get(METADATA_CHECK_NAME).map(String::as_str),
            Some("claim-holds")
        );
        assert!(!metadata.contains_key(METADATA_ARTIFACT_NAME));
        let record = BeadRecord::from_issue("bd-1", &issue);
        assert_eq!(record.key(), Some(key));

        let plain = BeadKey::new("base_fact", BeadIssueKind::FailedCheck);
        assert_eq!(plain.dedup_key(), "base_fact:failed-check");
        assert_eq!(plain.to_string(), "base_fact:failed-check");
    }

    #[test]
    fn sync_beads_creates_updates_reopens_and_dedups_artifact_issues() {
        let key = BeadKey::for_artifact("evidence", "chart");
        let issue = BeadIssue::new(
            key.clone(),
            "Artifact provenance: evidence chart (UNRECORDED)",
            "artifact is UNRECORDED",
        )
        .with_label("decided")
        .with_metadata(METADATA_ARTIFACT_RESULT, "UNRECORDED");

        let mut dry = FakeBdAdapter::new();
        let dry_report = sync_beads(
            &mut dry,
            std::slice::from_ref(&issue),
            BeadSyncOptions { dry_run: true },
        )
        .unwrap();
        assert_eq!(dry_report.would_create, 1);
        assert_eq!(dry_report.issues[0].action, BeadAction::WouldCreate);
        assert_eq!(dry_report.issues[0].key, key);
        assert!(dry.beads.is_empty());

        let mut adapter = FakeBdAdapter::new();
        let created = sync_beads(
            &mut adapter,
            std::slice::from_ref(&issue),
            BeadSyncOptions { dry_run: false },
        )
        .unwrap();
        assert_eq!(created.created, 1);
        assert_eq!(created.issues[0].action, BeadAction::Created);
        let record = adapter.bead_for_key(&key).unwrap();
        assert_eq!(
            record
                .metadata
                .get(METADATA_ARTIFACT_NAME)
                .map(String::as_str),
            Some("chart")
        );
        assert_eq!(
            record
                .metadata
                .get(METADATA_ARTIFACT_RESULT)
                .map(String::as_str),
            Some("UNRECORDED")
        );

        let unchanged = sync_beads(
            &mut adapter,
            std::slice::from_ref(&issue),
            BeadSyncOptions { dry_run: false },
        )
        .unwrap();
        assert_eq!(unchanged.unchanged, 1);
        assert_eq!(unchanged.issues[0].action, BeadAction::Unchanged);

        let stale = BeadIssue::new(
            key.clone(),
            "Artifact provenance: evidence chart (STALE)",
            "artifact is STALE",
        )
        .with_label("decided")
        .with_metadata(METADATA_ARTIFACT_RESULT, "STALE");

        let dry_update = sync_beads(
            &mut adapter,
            std::slice::from_ref(&stale),
            BeadSyncOptions { dry_run: true },
        )
        .unwrap();
        assert_eq!(dry_update.would_update, 1);
        assert_eq!(dry_update.issues[0].action, BeadAction::WouldUpdate);

        let updated = sync_beads(
            &mut adapter,
            std::slice::from_ref(&stale),
            BeadSyncOptions { dry_run: false },
        )
        .unwrap();
        assert_eq!(updated.updated, 1);
        assert_eq!(updated.issues[0].action, BeadAction::Updated);
        let bead_id = adapter.bead_for_key(&key).unwrap().id.clone();
        assert_eq!(
            adapter
                .beads
                .get(&bead_id)
                .unwrap()
                .metadata
                .get(METADATA_ARTIFACT_RESULT)
                .map(String::as_str),
            Some("STALE")
        );

        adapter.close_bead(&bead_id, "closed").unwrap();
        let dry_reopen = sync_beads(
            &mut adapter,
            std::slice::from_ref(&stale),
            BeadSyncOptions { dry_run: true },
        )
        .unwrap();
        assert_eq!(dry_reopen.would_reopen, 1);
        assert_eq!(dry_reopen.issues[0].action, BeadAction::WouldReopen);

        let reopened = sync_beads(
            &mut adapter,
            std::slice::from_ref(&stale),
            BeadSyncOptions { dry_run: false },
        )
        .unwrap();
        assert_eq!(reopened.reopened, 1);
        assert_eq!(reopened.issues[0].action, BeadAction::Reopened);
        assert_eq!(
            reopened.issues[0].bead_id.as_deref(),
            Some(bead_id.as_str())
        );
        assert_eq!(adapter.beads.len(), 1);
    }
}
