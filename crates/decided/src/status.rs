//! Decision status computation and draft/release policy.
//!
//! Status precedence is deterministic and matches the specification, with an
//! explicit proof-failure gate evaluated before provisional propagation:
//! proof failure `FAIL`, then `PROVISIONAL`, then `FAIL` (SQL checks), then
//! `UNACCEPTED`, then `SUSPECT`, then `OK`. `PROVISIONAL` propagates from an
//! `open!` value through every dependent decision, while `SUSPECT` propagates
//! transitively from any dependency whose status is not `OK` (including
//! `FAIL`, `UNACCEPTED`, and `SUSPECT`).
//!
//! Draft builds allow provisional values; release builds reject any decision
//! whose computed status is `PROVISIONAL`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::lock::AcceptanceLock;

/// Computed status for one decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Status {
    /// Lock matches and all checks return no rows / dependencies are OK.
    #[serde(rename = "OK")]
    Ok,
    /// A check returned rows or could not run.
    #[serde(rename = "FAIL")]
    Fail,
    /// A dependency rests on something that is not OK.
    #[serde(rename = "SUSPECT")]
    Suspect,
    /// Note, value, or dependency changed since acceptance (or never accepted).
    #[serde(rename = "UNACCEPTED")]
    Unaccepted,
    /// Computed from an `open!` assumed value.
    #[serde(rename = "PROVISIONAL")]
    Provisional,
}

impl Status {
    /// Return the specification spelling (`OK`, `FAIL`, ...).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Fail => "FAIL",
            Self::Suspect => "SUSPECT",
            Self::Unaccepted => "UNACCEPTED",
            Self::Provisional => "PROVISIONAL",
        }
    }

    /// Return true for `OK`.
    #[must_use]
    pub const fn is_ok(self) -> bool {
        matches!(self, Self::Ok)
    }

    /// Return true for `PROVISIONAL`.
    #[must_use]
    pub const fn is_provisional(self) -> bool {
        matches!(self, Self::Provisional)
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Build mode controlling whether provisional values are permitted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildMode {
    /// Draft builds allow provisional values.
    #[default]
    Draft,
    /// Release builds reject provisional values.
    Release,
}

/// Error returned when release-mode enforcement finds provisional decisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvisionalRejected {
    /// Sorted IDs of decisions that are provisional.
    pub decisions: Vec<String>,
}

impl fmt::Display for ProvisionalRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "release build rejects provisional decisions: {}",
            self.decisions.join(", ")
        )
    }
}

impl std::error::Error for ProvisionalRejected {}

impl BuildMode {
    /// Return true if `status` is permitted in this build mode.
    #[must_use]
    pub const fn permits(self, status: Status) -> bool {
        match self {
            Self::Draft => true,
            Self::Release => !matches!(status, Status::Provisional),
        }
    }

    /// Enforce this mode for one decision status.
    pub fn enforce_status(
        self,
        id: impl Into<String>,
        status: Status,
    ) -> Result<(), ProvisionalRejected> {
        if self.permits(status) {
            Ok(())
        } else {
            Err(ProvisionalRejected {
                decisions: vec![id.into()],
            })
        }
    }

    /// Enforce this mode for a collection of `(id, status)` pairs.
    pub fn enforce<'a, I>(self, statuses: I) -> Result<(), ProvisionalRejected>
    where
        I: IntoIterator<Item = (&'a str, Status)>,
    {
        let mut decisions: Vec<String> = statuses
            .into_iter()
            .filter(|(_, status)| !self.permits(*status))
            .map(|(id, _)| id.to_owned())
            .collect();
        decisions.sort();
        decisions.dedup();
        if decisions.is_empty() {
            Ok(())
        } else {
            Err(ProvisionalRejected { decisions })
        }
    }
}

/// Inputs needed to compute status for one decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionStatusInput {
    /// True when the value comes directly from `open!` (or is independently
    /// marked provisional). Dependencies' provisional status also propagates.
    pub provisional: bool,
    /// True when any SQL check for this decision failed or could not run.
    pub check_failed: bool,
    /// True when any proof obligation on this note is not `PASS`. Evaluated
    /// before provisional propagation so proof failures always mark the note
    /// `FAIL`, even when it also carries `open!` or `sql ready` inputs.
    pub proof_failed: bool,
    /// Currently computed lock for the note, code value, and dependency hashes.
    pub current_lock: AcceptanceLock,
    /// Stored accepted lock, or `None` if the decision was never accepted.
    pub accepted_lock: Option<AcceptanceLock>,
    /// Direct dependencies this decision rests on or is computed from.
    pub dependencies: Vec<String>,
}

impl DecisionStatusInput {
    /// Construct an input with no provisional flag, passing checks, and no
    /// dependencies.
    #[must_use]
    pub fn new(current_lock: AcceptanceLock, accepted_lock: Option<AcceptanceLock>) -> Self {
        Self {
            provisional: false,
            check_failed: false,
            proof_failed: false,
            current_lock,
            accepted_lock,
            dependencies: Vec::new(),
        }
    }

    /// Mark this decision as directly provisional (`open!`).
    #[must_use]
    pub fn with_provisional(mut self, provisional: bool) -> Self {
        self.provisional = provisional;
        self
    }

    /// Mark whether any SQL check failed.
    #[must_use]
    pub fn with_check_failed(mut self, check_failed: bool) -> Self {
        self.check_failed = check_failed;
        self
    }

    /// Mark whether any proof obligation on this note failed freshness.
    #[must_use]
    pub fn with_proof_failed(mut self, proof_failed: bool) -> Self {
        self.proof_failed = proof_failed;
        self
    }

    /// Set direct dependencies by ID.
    #[must_use]
    pub fn with_dependencies<I, S>(mut self, dependencies: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.dependencies = dependencies.into_iter().map(Into::into).collect();
        self
    }
}

/// Compute status for a single decision given its dependencies' already
/// computed statuses.
///
/// This is the direct precedence implementation used by [`StatusGraph`]:
/// proof failure, then provisional propagation, then SQL check failure, then
/// own note/value lock mismatch (`UNACCEPTED`), then non-OK dependencies
/// (`SUSPECT`), then stale dependency hashes (`UNACCEPTED`), then `OK`. A dependency-only lock hash
/// change reports `SUSPECT` while the dependency itself is non-OK, matching
/// the SPEC status example where revising `tank_layout` makes
/// `baffle_factor` `SUSPECT`; if the dependency is healthy and only the
/// recorded dependency hash is stale, re-acceptance is still required.
#[must_use]
pub fn compute_status(input: &DecisionStatusInput, dependency_statuses: &[Status]) -> Status {
    let dependency_statuses: Vec<Status> = dependency_statuses.to_vec();
    if input.proof_failed {
        return Status::Fail;
    }
    if input.provisional || dependency_statuses.contains(&Status::Provisional) {
        return Status::Provisional;
    }
    if input.check_failed {
        return Status::Fail;
    }
    let Some(accepted) = &input.accepted_lock else {
        return Status::Unaccepted;
    };
    let diff = accepted.diff(&input.current_lock);
    if diff.note_changed || diff.value_changed {
        return Status::Unaccepted;
    }
    if dependency_statuses
        .iter()
        .any(|status| *status != Status::Ok)
    {
        return Status::Suspect;
    }
    if !diff.dependency_changes.is_empty() || !diff.is_match() {
        return Status::Unaccepted;
    }
    Status::Ok
}

/// A decision graph used to compute statuses with transitive propagation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusGraph {
    decisions: BTreeMap<String, DecisionStatusInput>,
}

impl StatusGraph {
    /// Create an empty status graph.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or replace a decision input.
    pub fn insert(&mut self, id: impl Into<String>, input: DecisionStatusInput) {
        self.decisions.insert(id.into(), input);
    }

    /// Insert or replace a decision input, returning the previous value.
    pub fn insert_returning(
        &mut self,
        id: impl Into<String>,
        input: DecisionStatusInput,
    ) -> Option<DecisionStatusInput> {
        self.decisions.insert(id.into(), input)
    }

    /// Return the number of decisions in the graph.
    #[must_use]
    pub fn len(&self) -> usize {
        self.decisions.len()
    }

    /// Return true if the graph has no decisions.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.decisions.is_empty()
    }

    /// Return a decision input by ID.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&DecisionStatusInput> {
        self.decisions.get(id)
    }

    /// Compute status for one decision, transitively evaluating dependencies.
    pub fn status(&self, id: &str) -> Result<Status, StatusError> {
        let mut memo = BTreeMap::new();
        let mut visiting = Vec::new();
        self.compute_visit(id, &mut memo, &mut visiting)
    }

    /// Compute statuses for every decision in the graph.
    ///
    /// Results are keyed in sorted ID order. Fails if any dependency is unknown
    /// or if dependency edges contain a cycle.
    pub fn compute_all(&self) -> Result<BTreeMap<String, Status>, StatusError> {
        let mut memo = BTreeMap::new();
        for id in self.decisions.keys() {
            let mut visiting = Vec::new();
            self.compute_visit(id, &mut memo, &mut visiting)?;
        }
        Ok(memo)
    }

    fn compute_visit(
        &self,
        id: &str,
        memo: &mut BTreeMap<String, Status>,
        visiting: &mut Vec<String>,
    ) -> Result<Status, StatusError> {
        if let Some(status) = memo.get(id) {
            return Ok(*status);
        }
        let Some(input) = self.decisions.get(id) else {
            return Err(StatusError::UnknownDecision { id: id.to_owned() });
        };
        if let Some(position) = visiting.iter().position(|entry| entry == id) {
            let mut cycle = visiting[position..].to_vec();
            cycle.push(id.to_owned());
            return Err(StatusError::DependencyCycle(cycle));
        }
        visiting.push(id.to_owned());
        let mut dependency_statuses = Vec::with_capacity(input.dependencies.len());
        for dependency in &input.dependencies {
            if !self.decisions.contains_key(dependency) {
                return Err(StatusError::UnknownDependency {
                    id: id.to_owned(),
                    dependency: dependency.clone(),
                });
            }
            let status = self.compute_visit(dependency, memo, visiting)?;
            dependency_statuses.push(status);
        }
        visiting.pop();
        let status = compute_status(input, &dependency_statuses);
        memo.insert(id.to_owned(), status);
        Ok(status)
    }
}

/// Errors produced while computing graph statuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusError {
    /// Requested decision ID is not present in the graph.
    UnknownDecision {
        /// The missing decision ID.
        id: String,
    },
    /// A decision references a dependency not present in the graph.
    UnknownDependency {
        /// Decision containing the bad dependency edge.
        id: String,
        /// Missing dependency ID.
        dependency: String,
    },
    /// Dependency edges form a cycle.
    DependencyCycle(Vec<String>),
}

impl fmt::Display for StatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownDecision { id } => write!(f, "unknown decision `{id}`"),
            Self::UnknownDependency { id, dependency } => {
                write!(
                    f,
                    "decision `{id}` depends on unknown decision `{dependency}`"
                )
            }
            Self::DependencyCycle(path) => {
                write!(f, "dependency cycle: {}", path.join(" -> "))
            }
        }
    }
}

impl std::error::Error for StatusError {}

/// Enforce draft/release policy over a full status map.
///
/// Draft permits all statuses. Release rejects decisions whose status is
/// `PROVISIONAL`.
pub fn enforce_build_mode(
    mode: BuildMode,
    statuses: &BTreeMap<String, Status>,
) -> Result<(), ProvisionalRejected> {
    mode.enforce(statuses.iter().map(|(id, status)| (id.as_str(), *status)))
}

/// Return the sorted IDs of provisional decisions in a status map.
#[must_use]
pub fn provisional_decisions(statuses: &BTreeMap<String, Status>) -> BTreeSet<String> {
    statuses
        .iter()
        .filter(|(_, status)| status.is_provisional())
        .map(|(id, _)| id.clone())
        .collect()
}
