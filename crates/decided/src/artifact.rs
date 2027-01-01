//! Artifact provenance input hashing, lock records, and freshness metadata.
//!
//! An artifact lock file records the canonical input hash for each declared
//! `artifact name=` block. Input hashes cover the artifact declaration, the
//! full note content hash, and every declared source path (files directly, and
//! recursively all regular files beneath directories). Commands are purely
//! descriptive and are never executed. Only `wiki artifact record` writes
//! artifact lock files; freshness checks in `wiki check` are read-only.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::lock::{hash_note_content, sha256_digest};
use crate::wiki::ArtifactBlock;

/// Versioned schema identifier written into artifact lock files.
pub const ARTIFACT_LOCK_SCHEMA: &str = "decided.artifact-locks.v1";

/// Versioned schema identifier mixed into artifact input hashes.
pub const ARTIFACT_INPUT_HASH_SCHEMA: &str = "decided.artifact-input-hash.v1";

/// Default artifact lock file name stored beside the acceptance lock file.
pub const DEFAULT_ARTIFACT_LOCK_FILE_NAME: &str = "artifact-locks.json";

const SKIPPED_DIRECTORY_NAMES: &[&str] = &[
    "target",
    "worktrees",
    "plans",
    "vendor",
    "node_modules",
    "dist",
    "out",
];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Return the artifact lock file path beside a given acceptance lock file.
#[must_use]
pub fn artifact_lock_path(acceptance_lock_file: impl AsRef<Path>) -> PathBuf {
    match acceptance_lock_file.as_ref().parent() {
        Some(parent) if !parent.as_os_str().is_empty() && parent != Path::new(".") => {
            parent.join(DEFAULT_ARTIFACT_LOCK_FILE_NAME)
        }
        _ => PathBuf::from(DEFAULT_ARTIFACT_LOCK_FILE_NAME),
    }
}

/// Return the default artifact lock path beside the default acceptance lock
/// file.
#[must_use]
pub fn default_artifact_lock_path() -> PathBuf {
    artifact_lock_path(crate::lock::default_lock_path())
}

/// Freshness result for one declared artifact block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ArtifactResult {
    /// The artifact inputs and note content match the latest record.
    Current,
    /// A record exists, but its inputs or note content changed.
    Stale,
    /// The artifact has never been recorded in the artifact lock file.
    Unrecorded,
}

impl ArtifactResult {
    /// Stable uppercase name used in reports and locks.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Current => "CURRENT",
            Self::Stale => "STALE",
            Self::Unrecorded => "UNRECORDED",
        }
    }

    /// Parse a stable uppercase result name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "CURRENT" => Some(Self::Current),
            "STALE" => Some(Self::Stale),
            "UNRECORDED" => Some(Self::Unrecorded),
            _ => None,
        }
    }
}

impl fmt::Display for ArtifactResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Latest recorded provenance for one note/artifact block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRecord {
    /// Wiki note ID declaring the artifact block.
    pub note_id: String,
    /// Artifact name from `artifact name=<name>`.
    pub artifact_name: String,
    /// Descriptive command text; never executed.
    pub command: String,
    /// Relative source paths covered by the artifact, in declaration order.
    pub sources: Vec<String>,
    /// SHA-256 digest of the full note content at record time.
    pub note_hash: String,
    /// Hash of each hashed source file keyed by root-relative label.
    #[serde(default)]
    pub source_hashes: BTreeMap<String, String>,
    /// Combined scheme-qualified SHA-256 input hash.
    pub input_hash: String,
    /// ISO-8601 UTC timestamp of the recording run.
    pub recorded_at: String,
    /// Identity of the recording command/person.
    pub recorded_by: String,
    /// Git commit at record time (or `unknown`).
    pub git_commit: String,
}

/// Stable map key for one note/artifact record.
#[must_use]
pub fn artifact_record_key(note_id: &str, artifact_name: &str) -> String {
    format!("{note_id}:{artifact_name}")
}

/// JSON artifact lock file containing the latest record per note/artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactLockFile {
    /// Lock file schema identifier.
    pub schema: String,
    /// Artifact records keyed by `<note_id>:<artifact_name>`.
    #[serde(default)]
    pub records: BTreeMap<String, ArtifactRecord>,
}

impl Default for ArtifactLockFile {
    fn default() -> Self {
        Self {
            schema: ARTIFACT_LOCK_SCHEMA.to_owned(),
            records: BTreeMap::new(),
        }
    }
}

impl ArtifactLockFile {
    /// Create an empty artifact lock file with the current schema.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parse and validate an artifact lock JSON document.
    pub fn from_json(json: &str) -> Result<Self, ArtifactError> {
        let file: Self = serde_json::from_str(json)?;
        file.validate_schema()?;
        Ok(file)
    }

    /// Serialize the artifact lock as stable pretty JSON with a trailing
    /// newline.
    pub fn to_json(&self) -> Result<String, ArtifactError> {
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        Ok(json)
    }

    /// Load an artifact lock file from `path`.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ArtifactError> {
        let path = path.as_ref();
        let json = fs::read_to_string(path).map_err(|error| ArtifactError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        Self::from_json(&json)
    }

    /// Load an artifact lock file if present, otherwise return an empty
    /// default.
    pub fn load_or_default(path: impl AsRef<Path>) -> Result<Self, ArtifactError> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load(path)
    }

    /// Write the artifact lock atomically as stable pretty JSON with a
    /// trailing newline, creating parent directories as needed.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ArtifactError> {
        self.validate_schema()?;
        let path = path.as_ref();
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|error| ArtifactError::Io {
            path: parent.to_path_buf(),
            message: error.to_string(),
        })?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(DEFAULT_ARTIFACT_LOCK_FILE_NAME);
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let temp_path = parent.join(format!(
            ".{file_name}.tmp-{}-{nanos}-{counter}",
            std::process::id()
        ));
        let json = self.to_json()?;
        let write_result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(ArtifactError::Io {
                path: temp_path,
                message: error.to_string(),
            });
        }
        if let Err(error) = fs::rename(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(ArtifactError::Io {
                path: path.to_path_buf(),
                message: error.to_string(),
            });
        }
        Ok(())
    }

    /// Insert or replace the record for a note/artifact pair.
    pub fn insert_record(&mut self, record: ArtifactRecord) -> Option<ArtifactRecord> {
        let key = artifact_record_key(&record.note_id, &record.artifact_name);
        self.records.insert(key, record)
    }

    /// Look up the stored record for a note/artifact pair.
    #[must_use]
    pub fn record(&self, note_id: &str, artifact_name: &str) -> Option<&ArtifactRecord> {
        let key = artifact_record_key(note_id, artifact_name);
        self.records.get(&key)
    }

    /// Compute artifact freshness without executing any command.
    #[must_use]
    pub fn freshness(
        &self,
        note_id: &str,
        block: &ArtifactBlock,
        note_source: &str,
        root: &Path,
    ) -> ArtifactResult {
        self.freshness_with_detail(note_id, block, note_source, root)
            .0
    }

    /// Compute artifact freshness together with a human-readable freshness
    /// detail. Commands are never executed.
    #[must_use]
    pub fn freshness_with_detail(
        &self,
        note_id: &str,
        block: &ArtifactBlock,
        note_source: &str,
        root: &Path,
    ) -> (ArtifactResult, Option<String>) {
        match self.record(note_id, &block.name) {
            None => (ArtifactResult::Unrecorded, None),
            Some(record) => match compute_artifact_input_hash(note_id, block, note_source, root) {
                Ok(digest) if digest.input_hash == record.input_hash => {
                    (ArtifactResult::Current, None)
                }
                Ok(_) => (
                    ArtifactResult::Stale,
                    Some("artifact inputs or note changed since recording".to_string()),
                ),
                Err(error) => (
                    ArtifactResult::Stale,
                    Some(format!("artifact source error: {error}")),
                ),
            },
        }
    }

    fn validate_schema(&self) -> Result<(), ArtifactError> {
        if self.schema != ARTIFACT_LOCK_SCHEMA {
            return Err(ArtifactError::UnsupportedSchema {
                found: self.schema.clone(),
            });
        }
        Ok(())
    }
}

/// Canonical digests computed for one artifact block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDigest {
    /// SHA-256 digest of the full note content.
    pub note_hash: String,
    /// Per-file source digests keyed by root-relative label.
    #[serde(default)]
    pub source_hashes: BTreeMap<String, String>,
    /// Combined scheme-qualified input hash.
    pub input_hash: String,
}

/// Compute the canonical scheme-qualified SHA-256 input hash for an artifact
/// block and its declared sources.
///
/// The hash covers the artifact declaration (`note_id`, `artifact_name`,
/// `command`, and sorted declared sources), the full note content hash, and
/// sorted path+digest pairs for every hashed source file. Files hash their raw
/// bytes; directories recursively include every regular file beneath them,
/// sorted by relative path.
pub fn compute_artifact_input_hash(
    note_id: &str,
    block: &ArtifactBlock,
    note_source: &str,
    root: &Path,
) -> Result<ArtifactDigest, ArtifactError> {
    let note_hash = hash_note_content(note_source);
    let mut declared_sources = block.sources.clone();
    declared_sources.sort();

    let mut entries: Vec<(String, String)> = Vec::new();
    for source in &block.sources {
        let source_path = root.join(source);
        let metadata = fs::metadata(&source_path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ArtifactError::MissingSource {
                    source: source.clone(),
                    path: source_path.clone(),
                }
            } else {
                ArtifactError::UnreadableSource {
                    source: source.clone(),
                    path: source_path.clone(),
                    message: error.to_string(),
                }
            }
        })?;
        if metadata.is_file() {
            let bytes =
                fs::read(&source_path).map_err(|error| ArtifactError::UnreadableSource {
                    source: source.clone(),
                    path: source_path.clone(),
                    message: error.to_string(),
                })?;
            let label = relative_label(root, &source_path);
            entries.push((label, sha256_digest(&bytes)));
        } else if metadata.is_dir() {
            let mut files = Vec::new();
            collect_files(&source_path, source, &mut files)?;
            for file in files {
                let bytes = fs::read(&file).map_err(|error| ArtifactError::UnreadableSource {
                    source: source.clone(),
                    path: file.clone(),
                    message: error.to_string(),
                })?;
                let label = relative_label(root, &file);
                entries.push((label, sha256_digest(&bytes)));
            }
        } else {
            return Err(ArtifactError::UnreadableSource {
                source: source.clone(),
                path: source_path,
                message: "source path is neither a file nor a directory".to_string(),
            });
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    entries.dedup();

    let source_hashes: BTreeMap<String, String> = entries.iter().cloned().collect();

    let mut payload = Vec::new();
    append_field(
        &mut payload,
        "schema",
        ARTIFACT_INPUT_HASH_SCHEMA.as_bytes(),
    );
    append_field(&mut payload, "note_id", note_id.as_bytes());
    append_field(&mut payload, "artifact_name", block.name.as_bytes());
    append_field(&mut payload, "command", block.command.as_bytes());
    for source in &declared_sources {
        append_field(&mut payload, "source", source.as_bytes());
    }
    append_field(&mut payload, "note_hash", note_hash.as_bytes());
    for (label, digest) in &entries {
        append_field(&mut payload, "file_path", label.as_bytes());
        append_field(&mut payload, "file_digest", digest.as_bytes());
    }

    Ok(ArtifactDigest {
        note_hash,
        source_hashes,
        input_hash: sha256_digest(&payload),
    })
}

fn collect_files(dir: &Path, source: &str, out: &mut Vec<PathBuf>) -> Result<(), ArtifactError> {
    let entries = fs::read_dir(dir).map_err(|error| ArtifactError::UnreadableSource {
        source: source.to_string(),
        path: dir.to_path_buf(),
        message: error.to_string(),
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| ArtifactError::UnreadableSource {
            source: source.to_string(),
            path: dir.to_path_buf(),
            message: error.to_string(),
        })?;
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| ArtifactError::UnreadableSource {
                source: source.to_string(),
                path: path.clone(),
                message: error.to_string(),
            })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if metadata.is_dir() {
            if name.starts_with('.')
                || SKIPPED_DIRECTORY_NAMES
                    .iter()
                    .any(|skipped| name == *skipped)
            {
                continue;
            }
            collect_files(&path, source, out)?;
        } else if metadata.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn relative_label(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn append_field(out: &mut Vec<u8>, name: &str, value: &[u8]) {
    out.extend_from_slice(name.as_bytes());
    out.push(b'=');
    out.extend_from_slice(&(value.len() as u64).to_be_bytes());
    out.push(b':');
    out.extend_from_slice(value);
    out.push(b'\n');
}

/// Record one artifact block against its current note content and sources.
pub fn record_artifact(
    note_id: &str,
    block: &ArtifactBlock,
    note_source: &str,
    root: &Path,
    recorded_at: impl Into<String>,
    recorded_by: impl Into<String>,
    git_commit: impl Into<String>,
) -> Result<ArtifactRecord, ArtifactError> {
    let digest = compute_artifact_input_hash(note_id, block, note_source, root)?;
    Ok(ArtifactRecord {
        note_id: note_id.to_string(),
        artifact_name: block.name.clone(),
        command: block.command.clone(),
        sources: block.sources.clone(),
        note_hash: digest.note_hash,
        source_hashes: digest.source_hashes,
        input_hash: digest.input_hash,
        recorded_at: recorded_at.into(),
        recorded_by: recorded_by.into(),
        git_commit: git_commit.into(),
    })
}

/// Errors produced while hashing artifacts or reading/writing artifact locks.
#[derive(Debug)]
pub enum ArtifactError {
    /// A declared artifact source path does not exist.
    MissingSource {
        /// Declared source path.
        source: String,
        /// Resolved path checked on disk.
        path: PathBuf,
    },
    /// A declared artifact source path exists but cannot be read/hashed.
    UnreadableSource {
        /// Declared source path.
        source: String,
        /// Resolved path that failed.
        path: PathBuf,
        /// Underlying error detail.
        message: String,
    },
    /// Filesystem error reading or writing an artifact lock file.
    Io {
        /// Path involved in the operation.
        path: PathBuf,
        /// Underlying error detail.
        message: String,
    },
    /// JSON serialization/deserialization error.
    Json(serde_json::Error),
    /// Artifact lock file declared an unsupported schema identifier.
    UnsupportedSchema {
        /// Schema value found in the file.
        found: String,
    },
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSource { source, path } => write!(
                f,
                "artifact source `{source}` is missing (resolved to `{}`)",
                path.display()
            ),
            Self::UnreadableSource {
                source,
                path,
                message,
            } => write!(
                f,
                "artifact source `{source}` is unreadable at `{}`: {message}",
                path.display()
            ),
            Self::Io { path, message } => {
                write!(
                    f,
                    "artifact lock I/O error at `{}`: {message}",
                    path.display()
                )
            }
            Self::Json(error) => write!(f, "artifact lock JSON error: {error}"),
            Self::UnsupportedSchema { found } => write!(
                f,
                "unsupported artifact lock schema `{found}` (expected `{ARTIFACT_LOCK_SCHEMA}`)"
            ),
        }
    }
}

impl std::error::Error for ArtifactError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for ArtifactError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "decided-artifact-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn block(name: &str, command: &str, sources: Vec<&str>) -> ArtifactBlock {
        ArtifactBlock {
            name: name.to_string(),
            command: command.to_string(),
            sources: sources.into_iter().map(str::to_string).collect(),
            line: 1,
        }
    }

    #[test]
    fn artifact_input_hash_is_stable_and_source_order_independent() {
        let root = temp_dir("hash-order");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.txt"), "alpha\n").unwrap();
        fs::write(root.join("src/b.txt"), "beta\n").unwrap();
        let note_source = "Note with artifact.\n";

        let first = block("report", "render", vec!["src/b.txt", "src/a.txt"]);
        let second = block("report", "render", vec!["src/a.txt", "src/b.txt"]);
        let first_digest =
            compute_artifact_input_hash("evidence", &first, note_source, &root).unwrap();
        let second_digest =
            compute_artifact_input_hash("evidence", &second, note_source, &root).unwrap();
        assert_eq!(first_digest, second_digest);
        assert!(first_digest.note_hash.starts_with("sha256:"));
        assert!(first_digest.input_hash.starts_with("sha256:"));
        assert_eq!(first_digest.input_hash.len(), "sha256:".len() + 64);
        assert_eq!(
            first_digest.source_hashes.len(),
            2,
            "both files should be hashed"
        );
        assert!(first_digest.source_hashes.contains_key("src/a.txt"));
        assert!(first_digest.source_hashes.contains_key("src/b.txt"));
    }

    #[test]
    fn artifact_input_hash_covers_all_files_in_directories() {
        let root = temp_dir("hash-dir");
        let mirror = temp_dir("hash-dir-mirror");
        for dir in [&root, &mirror] {
            fs::create_dir_all(dir.join("out/nested")).unwrap();
            fs::create_dir_all(dir.join("out/target")).unwrap();
            fs::create_dir_all(dir.join("out/.hidden")).unwrap();
        }
        fs::write(root.join("out/main.py"), "print('a')\n").unwrap();
        fs::write(root.join("out/nested/data.csv"), "x\n1\n").unwrap();
        fs::write(mirror.join("out/nested/data.csv"), "x\n1\n").unwrap();
        fs::write(mirror.join("out/main.py"), "print('a')\n").unwrap();
        fs::write(root.join("out/target/ignored.bin"), "ignored\n").unwrap();
        fs::write(root.join("out/.hidden/ignored.bin"), "ignored\n").unwrap();

        let artifact = block("bundle", "make bundle", vec!["out"]);
        let dir_digest = compute_artifact_input_hash("evidence", &artifact, "note", &root).unwrap();
        let mirror_digest =
            compute_artifact_input_hash("evidence", &artifact, "note", &mirror).unwrap();
        assert_eq!(dir_digest, mirror_digest);
        assert_eq!(dir_digest.source_hashes.len(), 2);
        assert!(dir_digest.source_hashes.contains_key("out/main.py"));
        assert!(dir_digest.source_hashes.contains_key("out/nested/data.csv"));

        fs::write(root.join("out/target/ignored.bin"), "changed\n").unwrap();
        let after_ignored =
            compute_artifact_input_hash("evidence", &artifact, "note", &root).unwrap();
        assert_eq!(dir_digest, after_ignored);

        fs::write(root.join("out/nested/data.csv"), "x\n1\n2\n").unwrap();
        let after_change =
            compute_artifact_input_hash("evidence", &artifact, "note", &root).unwrap();
        assert_ne!(dir_digest, after_change);
    }

    #[test]
    fn artifact_freshness_transitions_on_note_and_source_changes() {
        let root = temp_dir("freshness");
        fs::write(root.join("report.md"), "v1\n").unwrap();
        let artifact = block("report", "gen report", vec!["report.md"]);
        let note_source = "Evidence note.\n";

        let mut lock = ArtifactLockFile::new();
        assert_eq!(
            lock.freshness("evidence", &artifact, note_source, &root),
            ArtifactResult::Unrecorded
        );
        assert_eq!(
            lock.freshness_with_detail("evidence", &artifact, note_source, &root),
            (ArtifactResult::Unrecorded, None)
        );

        let record = record_artifact(
            "evidence",
            &artifact,
            note_source,
            &root,
            "2026-12-28T00:00:00Z",
            "tester",
            "abc123",
        )
        .unwrap();
        lock.insert_record(record);
        assert_eq!(
            lock.freshness("evidence", &artifact, note_source, &root),
            ArtifactResult::Current
        );

        let changed_note = "Evidence note changed.\n";
        let (result, detail) =
            lock.freshness_with_detail("evidence", &artifact, changed_note, &root);
        assert_eq!(result, ArtifactResult::Stale);
        assert!(detail
            .as_deref()
            .unwrap_or_default()
            .contains("changed since recording"));

        fs::write(root.join("report.md"), "v2\n").unwrap();
        assert_eq!(
            lock.freshness("evidence", &artifact, note_source, &root),
            ArtifactResult::Stale
        );
        assert_eq!(
            lock.freshness("other_note", &artifact, note_source, &root),
            ArtifactResult::Unrecorded
        );
    }

    #[test]
    fn artifact_missing_source_is_error_and_stale_when_recorded() {
        let root = temp_dir("missing");
        fs::write(root.join("report.md"), "v1\n").unwrap();
        let artifact = block("report", "gen", vec!["report.md"]);
        let mut lock = ArtifactLockFile::new();
        let record = record_artifact(
            "evidence",
            &artifact,
            "note",
            &root,
            "2026-12-28T00:00:00Z",
            "tester",
            "abc123",
        )
        .unwrap();
        lock.insert_record(record);

        fs::remove_file(root.join("report.md")).unwrap();
        let error = compute_artifact_input_hash("evidence", &artifact, "note", &root).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("missing"), "{message}");
        assert!(message.contains("report.md"), "{message}");
        let (result, detail) = lock.freshness_with_detail("evidence", &artifact, "note", &root);
        assert_eq!(result, ArtifactResult::Stale);
        assert!(detail
            .as_deref()
            .unwrap_or_default()
            .contains("artifact source error"));
    }

    #[test]
    fn artifact_lock_round_trips_and_sorts_keys() {
        let root = temp_dir("roundtrip");
        fs::write(root.join("a.txt"), "a\n").unwrap();
        fs::write(root.join("b.txt"), "b\n").unwrap();
        let mut lock = ArtifactLockFile::new();
        for (note_id, name) in [("zeta", "second"), ("alpha", "first")] {
            let artifact = block(name, "cmd", vec!["b.txt", "a.txt"]);
            let record = record_artifact(
                note_id,
                &artifact,
                "note",
                &root,
                "2026-12-28T00:00:00Z",
                "tester",
                "abc123",
            )
            .unwrap();
            lock.insert_record(record);
        }
        assert!(lock.record("zeta", "second").is_some());
        assert!(lock.record("alpha", "first").is_some());
        assert!(lock.record("alpha", "second").is_none());

        let json = lock.to_json().unwrap();
        assert!(json.ends_with('\n'));
        assert!(json.contains(ARTIFACT_LOCK_SCHEMA));
        let alpha_pos = json.find("\"alpha:first\"").unwrap();
        let zeta_pos = json.find("\"zeta:second\"").unwrap();
        assert!(alpha_pos < zeta_pos, "records should be sorted by key");
        let parsed = ArtifactLockFile::from_json(&json).unwrap();
        assert_eq!(parsed, lock);
    }

    #[test]
    fn artifact_lock_save_is_atomic_and_missing_defaults_to_empty() {
        let root = temp_dir("save");
        let path = root.join("nested/artifact-locks.json");
        let missing = ArtifactLockFile::load_or_default(&path).unwrap();
        assert_eq!(missing, ArtifactLockFile::new());
        assert!(!path.exists());

        let lock = ArtifactLockFile::new();
        lock.save(&path).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        assert!(first.ends_with('\n'));
        assert!(first.contains(ARTIFACT_LOCK_SCHEMA));
        lock.save(&path).unwrap();
        let second = fs::read_to_string(&path).unwrap();
        assert_eq!(first, second);
        assert_eq!(ArtifactLockFile::load(&path).unwrap(), lock);
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn artifact_lock_path_sits_beside_acceptance_lock() {
        assert_eq!(
            artifact_lock_path("plans/decided-mvp/build/acceptance-locks.json"),
            PathBuf::from("plans/decided-mvp/build/artifact-locks.json")
        );
        assert_eq!(
            artifact_lock_path("acceptance-locks.json"),
            PathBuf::from("artifact-locks.json")
        );
    }
}
