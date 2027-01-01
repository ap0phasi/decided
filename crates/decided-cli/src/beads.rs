//! `wiki beads sync` orchestration and status-to-Bead issue mapping.
//!
//! The runner computes current wiki check/status output, maps actionable
//! states to stable Bead work items, and reconciles them through the injectable
//! `decided::beads::BdAdapter`. It never edits wiki notes or SQL queries and
//! never writes acceptance locks.

use std::fmt;
use std::fmt::Write as _;
use std::path::PathBuf;

use decided::artifact::ArtifactResult;
use decided::beads::{
    sync_beads, BdAdapter, BeadError, BeadIssue, BeadIssueKind, BeadIssueResult, BeadKey,
    BeadSyncOptions, METADATA_ARTIFACT_RESULT, METADATA_CHECK_NAME, METADATA_PROOF_RESULT,
};
use decided::proof::ProofResult;
use decided::status::Status;
use serde::{Deserialize, Serialize};

use crate::check::{execute_check, CheckError, CheckOptions, CheckReport, QueryReport};

/// Options for `wiki beads sync`.
#[derive(Clone, Debug)]
pub struct BeadsSyncOptions {
    /// Check/status computation options.
    pub check: CheckOptions,
    /// `bd` binary path or name.
    pub bd_binary: PathBuf,
    /// Optional repository root passed to `bd -C`.
    pub root: Option<PathBuf>,
    /// Report planned actions without mutating Beads.
    pub dry_run: bool,
}

/// Machine-readable report returned by `wiki beads sync`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeadsSyncReport {
    /// Command name.
    pub command: String,
    /// Whether this was a dry run.
    pub dry_run: bool,
    /// Wiki directory.
    pub wiki_dir: String,
    /// Source declarations path.
    pub sources: String,
    /// Ledger database path.
    pub ledger: String,
    /// Number of failed checks observed in the computed report.
    pub check_failures: usize,
    /// Per-issue synchronization results in stable key order.
    pub issues: Vec<BeadIssueResult>,
    /// Beads created.
    pub created: usize,
    /// Beads updated.
    pub updated: usize,
    /// Closed Beads reopened.
    pub reopened: usize,
    /// Beads already up to date.
    pub unchanged: usize,
    /// Beads that would be created in dry-run.
    pub would_create: usize,
    /// Beads that would be updated in dry-run.
    pub would_update: usize,
    /// Closed Beads that would be reopened in dry-run.
    pub would_reopen: usize,
    /// Blocking dependencies added.
    pub dependencies_added: usize,
    /// Blocking dependencies already present.
    pub dependencies_already_present: usize,
    /// Blocking dependencies that would be added in dry-run.
    pub dependencies_would_add: usize,
    /// Blocking dependencies skipped to keep provisional work unblocked.
    pub dependencies_skipped_provisional: usize,
}

impl BeadsSyncReport {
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
        let mode = if self.dry_run { "dry-run" } else { "apply" };
        let _ = writeln!(&mut output, "wiki beads sync ({mode})");
        let _ = writeln!(&mut output, "wiki_dir: {}", self.wiki_dir);
        let _ = writeln!(&mut output, "sources: {}", self.sources);
        let _ = writeln!(&mut output, "ledger: {}", self.ledger);
        for issue in &self.issues {
            let bead = issue.bead_id.as_deref().unwrap_or("-");
            let _ = writeln!(
                &mut output,
                "issue {}: {} bead={bead}",
                issue.key,
                issue.action.as_str()
            );
            for dependency in &issue.dependencies {
                let blocker = dependency.blocker_bead_id.as_deref().unwrap_or("-");
                let _ = writeln!(
                    &mut output,
                    "  dependency {} blocked-by {} ({}, bead={blocker})",
                    issue.key,
                    dependency.blocker_key,
                    dependency.action.as_str()
                );
            }
        }
        let _ = writeln!(
            &mut output,
            "summary: issues={} created={} updated={} reopened={} unchanged={} would_create={} would_update={} would_reopen={} dependencies_added={} dependencies_already_present={} dependencies_would_add={} dependencies_skipped_provisional={}",
            self.issues.len(),
            self.created,
            self.updated,
            self.reopened,
            self.unchanged,
            self.would_create,
            self.would_update,
            self.would_reopen,
            self.dependencies_added,
            self.dependencies_already_present,
            self.dependencies_would_add,
            self.dependencies_skipped_provisional
        );
        output
    }
}

/// Errors produced by `wiki beads sync`.
#[derive(Debug)]
pub enum BeadsSyncError {
    /// Check/status computation failed.
    Check(CheckError),
    /// Beads adapter/runner failed.
    Bead(BeadError),
    /// JSON rendering failed.
    Json(serde_json::Error),
}

impl fmt::Display for BeadsSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Check(error) => write!(f, "{error}"),
            Self::Bead(error) => write!(f, "{error}"),
            Self::Json(error) => write!(f, "JSON error: {error}"),
        }
    }
}

impl std::error::Error for BeadsSyncError {}

impl From<CheckError> for BeadsSyncError {
    fn from(value: CheckError) -> Self {
        Self::Check(value)
    }
}

impl From<BeadError> for BeadsSyncError {
    fn from(value: BeadError) -> Self {
        Self::Bead(value)
    }
}

impl From<serde_json::Error> for BeadsSyncError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Convert a computed check/status report into Bead work items.
#[must_use]
pub fn issues_from_check_report(report: &CheckReport) -> Vec<BeadIssue> {
    let mut issues = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for note_id in &report.open_decisions {
        if !seen.insert(BeadKey::new(note_id.clone(), BeadIssueKind::OpenDecision)) {
            continue;
        }
        let status = report
            .statuses
            .get(note_id)
            .copied()
            .unwrap_or(Status::Provisional);
        let mut description = format!(
            "Open decision `{note_id}` carries a human acceptance gate.\n\nStatus: {status}\n"
        );
        if let Some(note) = report.notes.iter().find(|note| &note.note_id == note_id) {
            append_queries(&mut description, &note.queries);
        }
        description.push_str(
            "\nHuman acceptance gate: a person reviews the decision note and records acceptance with `wiki accept` (or the configured acceptance API). Closing this Bead does not accept the decision.\n",
        );
        let issue = BeadIssue::new(
            BeadKey::new(note_id.clone(), BeadIssueKind::OpenDecision),
            format!("Open decision: {note_id} (human acceptance required)"),
            description,
        )
        .with_issue_type("decision")
        .with_human_acceptance_gate(true)
        .with_provisional(true)
        .with_acceptance(format!(
            "Human reviews decision `{note_id}` and records acceptance explicitly. Closing this Bead does not accept the decision."
        ))
        .with_label("decided");
        issues.push(issue);
    }

    for note in &report.notes {
        let failed: Vec<&QueryReport> = note
            .queries
            .iter()
            .filter(|query| query.kind == "check" && query.status == "FAIL")
            .collect();
        if !failed.is_empty() {
            let key = BeadKey::new(note.note_id.clone(), BeadIssueKind::FailedCheck);
            if seen.insert(key.clone()) {
                let mut description = format!(
                    "SQL check failure for note `{}`.\n\nStatus: {}\n",
                    note.note_id, note.status
                );
                for query in &failed {
                    let detail = query.detail.as_deref().unwrap_or("FAIL");
                    let _ = writeln!(&mut description, "- check `{}`: {detail}", query.name);
                }
                description.push_str(
                    "\nInvestigate the failing check or its data. Do not rewrite or loosen SQL queries to make a check pass; report failures as work items.\n",
                );
                issues.push(
                    BeadIssue::new(key, format!("Failed check: {}", note.note_id), description)
                        .with_issue_type("task")
                        .with_human_acceptance_gate(false)
                        .with_provisional(note.status == Status::Provisional)
                        .with_label("decided"),
                );
            }
        }

        for proof in &note.proofs {
            if proof.result == ProofResult::Pass {
                continue;
            }
            let key = BeadKey::for_failed_proof(note.note_id.clone(), proof.name.clone());
            if seen.insert(key.clone()) {
                let detail = proof.detail.as_deref().unwrap_or("no detail recorded");
                let description = format!(
                    "Proof check `{}` for note `{}` is {} (not PASS).\n\nStatus: {}\n\n- note `{}`\n- check `{}`\n- result `{}`\n- detail: {}\n\nRun `wiki prove` after fixing the underlying issue. Do not loosen or bypass the proof command or its sources; proof failures are reported as work items.\n",
                    proof.name,
                    note.note_id,
                    proof.result,
                    note.status,
                    note.note_id,
                    proof.name,
                    proof.result,
                    detail
                );
                issues.push(
                    BeadIssue::new(
                        key,
                        format!("Failed proof: {} ({})", note.note_id, proof.name),
                        description,
                    )
                    .with_issue_type("task")
                    .with_human_acceptance_gate(false)
                    .with_provisional(note.status == Status::Provisional)
                    .with_label("decided")
                    .with_metadata(METADATA_CHECK_NAME, proof.name.clone())
                    .with_metadata(METADATA_PROOF_RESULT, proof.result.as_str()),
                );
            }
        }

        for artifact in &note.artifacts {
            if artifact.result == ArtifactResult::Current {
                continue;
            }
            let key = BeadKey::for_artifact(note.note_id.clone(), artifact.name.clone());
            if seen.insert(key.clone()) {
                let detail = artifact.detail.as_deref().unwrap_or("no detail recorded");
                let description = format!(
                    "Artifact provenance for `{}` on note `{}` is {} (not CURRENT).\n\nStatus: {}\n\n- note `{}`\n- artifact `{}`\n- result `{}`\n- detail: {}\n\nArtifact freshness is attention only: it does not change decision status or acceptance. Re-record provenance with `wiki artifact record {} --name {}` (or `decided artifact record` for the Blood CLI). Do not hand-edit artifact locks or artifact ledger files; regenerate them through the record command.\n",
                    artifact.name,
                    note.note_id,
                    artifact.result,
                    note.status,
                    note.note_id,
                    artifact.name,
                    artifact.result,
                    detail,
                    note.note_id,
                    artifact.name
                );
                issues.push(
                    BeadIssue::new(
                        key,
                        format!(
                            "Artifact provenance: {} {} ({})",
                            note.note_id,
                            artifact.name,
                            artifact.result.as_str()
                        ),
                        description,
                    )
                    .with_issue_type("task")
                    .with_human_acceptance_gate(false)
                    .with_provisional(note.status == Status::Provisional)
                    .with_label("decided")
                    .with_metadata(METADATA_ARTIFACT_RESULT, artifact.result.as_str()),
                );
            }
        }

        if note.status == Status::Suspect {
            let key = BeadKey::new(note.note_id.clone(), BeadIssueKind::SuspectDecision);
            if seen.insert(key.clone()) {
                let mut description = format!(
                    "Decision `{}` is SUSPECT because something it rests on or is computed from is not OK.\n\nStatus: {}\n",
                    note.note_id, note.status
                );
                append_queries(&mut description, &note.queries);
                description.push_str(
                    "\nReview the dependency chain and either resolve or re-accept the changed decision.\n",
                );
                issues.push(
                    BeadIssue::new(
                        key,
                        format!("Suspect decision: {}", note.note_id),
                        description,
                    )
                    .with_issue_type("task")
                    .with_human_acceptance_gate(false)
                    .with_label("decided"),
                );
            }
        }

        let ready: Vec<&QueryReport> = note
            .queries
            .iter()
            .filter(|query| query.kind == "ready" && query.status == "READY")
            .collect();
        if !ready.is_empty() {
            let key = BeadKey::new(note.note_id.clone(), BeadIssueKind::ReadyQuery);
            if seen.insert(key.clone()) {
                let mut description = format!(
                    "Ready query returned rows for note `{}`; there is input available to make the decision.\n\nStatus: {}\n",
                    note.note_id, note.status
                );
                for query in &ready {
                    let detail = query.detail.as_deref().unwrap_or("READY");
                    let _ = writeln!(&mut description, "- ready `{}`: {detail}", query.name);
                }
                description.push_str(
                    "\nReview the ready query input and decide whether the wiki note should move from open to decided.\n",
                );
                issues.push(
                    BeadIssue::new(key, format!("Ready query: {}", note.note_id), description)
                        .with_issue_type("task")
                        .with_human_acceptance_gate(false)
                        .with_provisional(note.status == Status::Provisional)
                        .with_label("decided"),
                );
            }
        }
    }

    issues.sort_by(|left, right| left.key.cmp(&right.key));
    issues
}

fn append_queries(description: &mut String, queries: &[QueryReport]) {
    for query in queries {
        match &query.detail {
            Some(detail) => {
                let _ = writeln!(
                    description,
                    "- {} `{}`: {} ({detail})",
                    query.kind, query.name, query.status
                );
            }
            None => {
                let _ = writeln!(
                    description,
                    "- {} `{}`: {}",
                    query.kind, query.name, query.status
                );
            }
        }
    }
}

/// Run `wiki beads sync` with an injectable adapter.
pub fn execute_beads_sync<A>(
    options: &BeadsSyncOptions,
    adapter: &mut A,
) -> Result<BeadsSyncReport, BeadsSyncError>
where
    A: BdAdapter + ?Sized,
{
    let check_report = execute_check(&options.check)?;
    let issues = issues_from_check_report(&check_report);
    let sync_report = sync_beads(
        adapter,
        &issues,
        BeadSyncOptions {
            dry_run: options.dry_run,
        },
    )?;
    Ok(BeadsSyncReport {
        command: "beads sync".to_string(),
        dry_run: sync_report.dry_run,
        wiki_dir: check_report.wiki_dir,
        sources: check_report.sources,
        ledger: check_report.ledger,
        check_failures: check_report.check_failures,
        issues: sync_report.issues,
        created: sync_report.created,
        updated: sync_report.updated,
        reopened: sync_report.reopened,
        unchanged: sync_report.unchanged,
        would_create: sync_report.would_create,
        would_update: sync_report.would_update,
        would_reopen: sync_report.would_reopen,
        dependencies_added: sync_report.dependencies_added,
        dependencies_already_present: sync_report.dependencies_already_present,
        dependencies_would_add: sync_report.dependencies_would_add,
        dependencies_skipped_provisional: sync_report.dependencies_skipped_provisional,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{ArtifactReport, NoteCheckReport};
    use decided::beads::{
        METADATA_ARTIFACT_NAME, METADATA_DEDUP_KEY, METADATA_ISSUE_KIND, METADATA_NOTE_ID,
    };
    use decided::status::BuildMode;
    use std::collections::BTreeMap;

    fn artifact(name: &str, result: ArtifactResult, detail: Option<&str>) -> ArtifactReport {
        ArtifactReport {
            name: name.to_string(),
            result,
            detail: detail.map(str::to_string),
        }
    }

    fn report(notes: Vec<NoteCheckReport>) -> CheckReport {
        let statuses: BTreeMap<String, Status> = notes
            .iter()
            .map(|note| (note.note_id.clone(), note.status))
            .collect();
        CheckReport {
            command: "check".to_string(),
            mode: BuildMode::Draft,
            wiki_dir: "wiki".to_string(),
            sources: "sources.sql".to_string(),
            ledger: "ledger.duckdb".to_string(),
            lock_file: "acceptance-locks.json".to_string(),
            run_timestamp: "2027-01-01T00:00:00Z".to_string(),
            run_id: "run-1".to_string(),
            git_commit: "abc123".to_string(),
            data_snapshot: "snapshot-1".to_string(),
            notes,
            statuses,
            open_decisions: Vec::new(),
            release_rejected: Vec::new(),
            check_failures: 0,
            proved: 0,
            failed: 0,
            stale: 0,
            missing: 0,
            artifacts: 0,
            artifacts_current: 0,
            artifacts_stale: 0,
            artifacts_unrecorded: 0,
        }
    }

    #[test]
    fn artifact_provenance_maps_stale_and_unrecorded_and_skips_current() {
        let check = report(vec![
            NoteCheckReport {
                note_id: "evidence".to_string(),
                status: Status::Ok,
                queries: Vec::new(),
                proofs: Vec::new(),
                artifacts: vec![
                    artifact(
                        "chart",
                        ArtifactResult::Stale,
                        Some("artifact inputs or note changed since recording"),
                    ),
                    artifact("fresh", ArtifactResult::Current, None),
                    artifact("diagram", ArtifactResult::Unrecorded, None),
                ],
            },
            NoteCheckReport {
                note_id: "pilot".to_string(),
                status: Status::Provisional,
                queries: Vec::new(),
                proofs: Vec::new(),
                artifacts: vec![artifact("plot", ArtifactResult::Stale, None)],
            },
        ]);

        let issues = issues_from_check_report(&check);
        let keys: Vec<String> = issues.iter().map(|issue| issue.key.dedup_key()).collect();
        assert_eq!(
            keys,
            vec![
                "evidence:artifact-provenance:chart",
                "evidence:artifact-provenance:diagram",
                "pilot:artifact-provenance:plot",
            ]
        );
        assert!(!issues
            .iter()
            .any(|issue| issue.key.artifact_name.as_deref() == Some("fresh")));

        let chart_key = BeadKey::for_artifact("evidence", "chart");
        let chart = issues
            .iter()
            .find(|issue| issue.key == chart_key)
            .expect("stale artifact issue");
        assert_eq!(chart.title, "Artifact provenance: evidence chart (STALE)");
        assert_eq!(chart.issue_type, "task");
        assert!(!chart.human_acceptance_gate);
        assert!(!chart.provisional);
        assert_eq!(chart.labels, vec!["decided".to_string()]);
        let metadata = chart.metadata();
        assert_eq!(
            metadata.get(METADATA_NOTE_ID).map(String::as_str),
            Some("evidence")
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
            metadata.get(METADATA_ARTIFACT_NAME).map(String::as_str),
            Some("chart")
        );
        assert_eq!(
            metadata.get(METADATA_ARTIFACT_RESULT).map(String::as_str),
            Some("STALE")
        );
        assert!(chart.description.contains(
            "Artifact provenance for `chart` on note `evidence` is STALE (not CURRENT)."
        ));
        assert!(chart.description.contains("Status: OK"));
        assert!(chart
            .description
            .contains("detail: artifact inputs or note changed since recording"));
        assert!(chart.description.contains("attention only"));
        assert!(chart
            .description
            .contains("does not change decision status or acceptance"));
        assert!(chart
            .description
            .contains("wiki artifact record evidence --name chart"));
        assert!(chart.description.contains("decided artifact record"));
        assert!(chart
            .description
            .contains("Do not hand-edit artifact locks or artifact ledger files"));

        let diagram = issues
            .iter()
            .find(|issue| issue.key == BeadKey::for_artifact("evidence", "diagram"))
            .expect("unrecorded artifact issue");
        assert_eq!(
            diagram.title,
            "Artifact provenance: evidence diagram (UNRECORDED)"
        );
        assert!(diagram.description.contains("detail: no detail recorded"));
        assert_eq!(
            diagram
                .metadata()
                .get(METADATA_ARTIFACT_RESULT)
                .map(String::as_str),
            Some("UNRECORDED")
        );
        assert!(!diagram.provisional);

        let plot = issues
            .iter()
            .find(|issue| issue.key == BeadKey::for_artifact("pilot", "plot"))
            .expect("provisional artifact issue");
        assert_eq!(plot.title, "Artifact provenance: pilot plot (STALE)");
        assert!(plot.provisional);
        assert!(!plot.human_acceptance_gate);
        assert!(plot.description.contains("Status: PROVISIONAL"));
        assert!(plot.description.contains("detail: no detail recorded"));
        assert!(plot
            .description
            .contains("wiki artifact record pilot --name plot"));
    }
}
