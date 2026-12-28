//! Proof obligation input hashing, lock records, and freshness metadata.
//!
//! A proof lock file stores the latest observed result for each declared proof
//! block. Input hashes cover the canonical proof block declaration plus the
//! sorted hashed contents of every declared source path (files directly, and
//! recursively all `.rs` files beneath directories). Only `wiki prove` writes
//! proof lock files; freshness checks in `wiki check` are read-only.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::lock::sha256_digest;
use crate::wiki::ProofBlock;

/// Versioned schema identifier written into proof lock files.
pub const PROOF_LOCK_SCHEMA: &str = "decided.proof-locks.v1";

/// Default proof lock file name stored beside the acceptance lock file.
pub const DEFAULT_PROOF_LOCK_FILE_NAME: &str = "proof-locks.json";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Return the proof lock file path beside a given acceptance lock file.
#[must_use]
pub fn proof_lock_path(acceptance_lock_file: impl AsRef<Path>) -> PathBuf {
    match acceptance_lock_file.as_ref().parent() {
        Some(parent) if !parent.as_os_str().is_empty() && parent != Path::new(".") => {
            parent.join(DEFAULT_PROOF_LOCK_FILE_NAME)
        }
        _ => PathBuf::from(DEFAULT_PROOF_LOCK_FILE_NAME),
    }
}

/// Return the default proof lock path beside the default acceptance lock file.
#[must_use]
pub fn default_proof_lock_path() -> PathBuf {
    proof_lock_path(crate::lock::default_lock_path())
}

/// Stored freshness/result state for one proof check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ProofResult {
    /// The proof command last ran successfully and its inputs still match.
    Pass,
    /// The proof command failed, or could not be run/hashed.
    Fail,
    /// The proof previously passed, but its declaration or inputs changed.
    Stale,
    /// The proof has never been recorded in the proof lock file.
    Missing,
}

impl ProofResult {
    /// Stable uppercase name used in reports, locks, and ledger rows.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Stale => "STALE",
            Self::Missing => "MISSING",
        }
    }

    /// Parse a stable uppercase result name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "PASS" => Some(Self::Pass),
            "FAIL" => Some(Self::Fail),
            "STALE" => Some(Self::Stale),
            "MISSING" => Some(Self::Missing),
            _ => None,
        }
    }
}

impl fmt::Display for ProofResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Latest recorded result for one note/check proof block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofLockRecord {
    /// Wiki note ID declaring the proof block.
    pub note_id: String,
    /// Proof check name from `proof check=<name>`.
    pub check_name: String,
    /// Component under proof.
    pub component: String,
    /// Proof harness entry point.
    pub harness: String,
    /// Command that was executed for the proof.
    pub command: String,
    /// Latest stored result (`PASS` or `FAIL` when written by `wiki prove`).
    pub result: ProofResult,
    /// Combined scheme-qualified SHA-256 input hash.
    pub input_hash: String,
    /// Run identifier that produced this record.
    pub run_id: String,
    /// ISO-8601 UTC timestamp of the run that produced this record.
    pub run_timestamp: String,
    /// Git commit at proof run time.
    pub git_commit: String,
    /// Elapsed command duration in milliseconds.
    pub duration_ms: u64,
    /// Optional bounded output/diagnostic detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Stable map key for one note/check proof record.
#[must_use]
pub fn proof_record_key(note_id: &str, check_name: &str) -> String {
    format!("{note_id}:{check_name}")
}

/// JSON proof lock file containing the latest record per note/check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofLockFile {
    /// Lock file schema identifier.
    pub schema: String,
    /// Proof records keyed by `<note_id>:<check_name>`.
    #[serde(default)]
    pub records: BTreeMap<String, ProofLockRecord>,
}

impl Default for ProofLockFile {
    fn default() -> Self {
        Self {
            schema: PROOF_LOCK_SCHEMA.to_owned(),
            records: BTreeMap::new(),
        }
    }
}

impl ProofLockFile {
    /// Create an empty proof lock file with the current schema.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parse and validate a proof lock JSON document.
    pub fn from_json(json: &str) -> Result<Self, ProofError> {
        let file: Self = serde_json::from_str(json)?;
        file.validate_schema()?;
        Ok(file)
    }

    /// Serialize the proof lock as stable pretty JSON with a trailing newline.
    pub fn to_json(&self) -> Result<String, ProofError> {
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        Ok(json)
    }

    /// Load a proof lock file from `path`.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ProofError> {
        let path = path.as_ref();
        let json = fs::read_to_string(path).map_err(|error| ProofError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        Self::from_json(&json)
    }

    /// Load a proof lock file if present, otherwise return an empty default.
    pub fn load_or_default(path: impl AsRef<Path>) -> Result<Self, ProofError> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load(path)
    }

    /// Write the proof lock atomically as stable pretty JSON with a trailing
    /// newline, creating parent directories as needed.
    pub fn save_atomic(&self, path: impl AsRef<Path>) -> Result<(), ProofError> {
        self.validate_schema()?;
        let path = path.as_ref();
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|error| ProofError::Io {
            path: parent.to_path_buf(),
            message: error.to_string(),
        })?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("proof-locks.json");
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
            return Err(ProofError::Io {
                path: temp_path,
                message: error.to_string(),
            });
        }
        if let Err(error) = fs::rename(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(ProofError::Io {
                path: path.to_path_buf(),
                message: error.to_string(),
            });
        }
        Ok(())
    }

    /// Insert or replace the record for a note/check pair.
    pub fn insert_record(&mut self, record: ProofLockRecord) -> Option<ProofLockRecord> {
        let key = proof_record_key(&record.note_id, &record.check_name);
        self.records.insert(key, record)
    }

    /// Look up the stored record for a note/check pair.
    #[must_use]
    pub fn record(&self, note_id: &str, check_name: &str) -> Option<&ProofLockRecord> {
        let key = proof_record_key(note_id, check_name);
        self.records.get(&key)
    }

    /// Compute proof freshness without executing any command.
    ///
    /// Stored failures stay `FAIL`; a stored pass whose inputs cannot be
    /// hashed or whose hash changed becomes `STALE`; no record is `MISSING`.
    #[must_use]
    pub fn freshness(&self, note_id: &str, block: &ProofBlock, root: &Path) -> ProofResult {
        self.freshness_with_detail(note_id, block, root).0
    }

    /// Compute proof freshness together with a human-readable freshness
    /// detail for non-passing or changed inputs. Commands are never executed.
    #[must_use]
    pub fn freshness_with_detail(
        &self,
        note_id: &str,
        block: &ProofBlock,
        root: &Path,
    ) -> (ProofResult, Option<String>) {
        match self.record(note_id, &block.name) {
            None => (ProofResult::Missing, None),
            Some(record) => match record.result {
                ProofResult::Fail => (ProofResult::Fail, record.detail.clone()),
                ProofResult::Pass => match compute_proof_input_hash(block, root) {
                    Ok(hash) if hash == record.input_hash => {
                        (ProofResult::Pass, record.detail.clone())
                    }
                    Ok(_) => (
                        ProofResult::Stale,
                        Some("proof inputs changed since the last recorded pass".to_string()),
                    ),
                    Err(error) => (
                        ProofResult::Stale,
                        Some(format!("proof input error: {error}")),
                    ),
                },
                other => (other, record.detail.clone()),
            },
        }
    }

    fn validate_schema(&self) -> Result<(), ProofError> {
        if self.schema != PROOF_LOCK_SCHEMA {
            return Err(ProofError::UnsupportedSchema {
                found: self.schema.clone(),
            });
        }
        Ok(())
    }
}

/// Compute the canonical scheme-qualified SHA-256 input hash for a proof block.
///
/// The hash covers the block declaration (`check_name`, `component`, `harness`,
/// `command`, and sorted source list) plus sorted path+digest pairs for every
/// declared source path. Files hash their raw bytes; directories recursively
/// include all `.rs` files beneath them, sorted by relative path.
pub fn compute_proof_input_hash(block: &ProofBlock, root: &Path) -> Result<String, ProofError> {
    let mut payload = Vec::new();
    append_field(&mut payload, "schema", b"decided.proof-input-hash.v1");
    append_field(&mut payload, "check_name", block.name.as_bytes());
    append_field(&mut payload, "component", block.component.as_bytes());
    append_field(&mut payload, "harness", block.harness.as_bytes());
    append_field(&mut payload, "command", block.command.as_bytes());
    let mut declared_sources = block.sources.clone();
    declared_sources.sort();
    for source in &declared_sources {
        append_field(&mut payload, "source", source.as_bytes());
    }

    let mut entries: Vec<(String, String)> = Vec::new();
    for source in &block.sources {
        let source_path = root.join(source);
        let metadata = fs::metadata(&source_path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ProofError::MissingSource {
                    source: source.clone(),
                    path: source_path.clone(),
                }
            } else {
                ProofError::UnreadableSource {
                    source: source.clone(),
                    path: source_path.clone(),
                    message: error.to_string(),
                }
            }
        })?;
        if metadata.is_file() {
            let bytes = fs::read(&source_path).map_err(|error| ProofError::UnreadableSource {
                source: source.clone(),
                path: source_path.clone(),
                message: error.to_string(),
            })?;
            let label = relative_label(root, &source_path);
            entries.push((label, sha256_digest(&bytes)));
        } else if metadata.is_dir() {
            let mut files = Vec::new();
            collect_rs_files(&source_path, source, &mut files)?;
            for file in files {
                let bytes = fs::read(&file).map_err(|error| ProofError::UnreadableSource {
                    source: source.clone(),
                    path: file.clone(),
                    message: error.to_string(),
                })?;
                let label = relative_label(root, &file);
                entries.push((label, sha256_digest(&bytes)));
            }
        } else {
            return Err(ProofError::UnreadableSource {
                source: source.clone(),
                path: source_path,
                message: "source path is neither a file nor a directory".to_string(),
            });
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    entries.dedup();
    for (label, digest) in entries {
        append_field(&mut payload, "file_path", label.as_bytes());
        append_field(&mut payload, "file_digest", digest.as_bytes());
    }
    Ok(sha256_digest(&payload))
}

fn collect_rs_files(dir: &Path, source: &str, out: &mut Vec<PathBuf>) -> Result<(), ProofError> {
    let entries = fs::read_dir(dir).map_err(|error| ProofError::UnreadableSource {
        source: source.to_string(),
        path: dir.to_path_buf(),
        message: error.to_string(),
    })?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| ProofError::UnreadableSource {
            source: source.to_string(),
            path: dir.to_path_buf(),
            message: error.to_string(),
        })?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        let metadata = fs::metadata(&path).map_err(|error| ProofError::UnreadableSource {
            source: source.to_string(),
            path: path.clone(),
            message: error.to_string(),
        })?;
        if metadata.is_dir() {
            collect_rs_files(&path, source, out)?;
        } else if metadata.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("rs")
        {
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

/// Errors produced while hashing proofs or reading/writing proof locks.
#[derive(Debug)]
pub enum ProofError {
    /// A declared proof source path does not exist.
    MissingSource {
        /// Declared source path.
        source: String,
        /// Resolved path checked on disk.
        path: PathBuf,
    },
    /// A declared proof source path exists but cannot be read/hashed.
    UnreadableSource {
        /// Declared source path.
        source: String,
        /// Resolved path that failed.
        path: PathBuf,
        /// Underlying error detail.
        message: String,
    },
    /// Filesystem error reading or writing a proof lock file.
    Io {
        /// Path involved in the operation.
        path: PathBuf,
        /// Underlying error detail.
        message: String,
    },
    /// JSON serialization/deserialization error.
    Json(serde_json::Error),
    /// Proof lock file declared an unsupported schema identifier.
    UnsupportedSchema {
        /// Schema value found in the file.
        found: String,
    },
}

impl fmt::Display for ProofError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSource { source, path } => write!(
                f,
                "proof source `{source}` is missing (resolved to `{}`)",
                path.display()
            ),
            Self::UnreadableSource {
                source,
                path,
                message,
            } => write!(
                f,
                "proof source `{source}` is unreadable at `{}`: {message}",
                path.display()
            ),
            Self::Io { path, message } => {
                write!(f, "proof lock I/O error at `{}`: {message}", path.display())
            }
            Self::Json(error) => write!(f, "proof lock JSON error: {error}"),
            Self::UnsupportedSchema { found } => write!(
                f,
                "unsupported proof lock schema `{found}` (expected `{PROOF_LOCK_SCHEMA}`)"
            ),
        }
    }
}

impl std::error::Error for ProofError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for ProofError {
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
            "decided-proof-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn block(sources: Vec<&str>) -> ProofBlock {
        ProofBlock {
            name: "claim-holds".to_string(),
            component: "crate::claim".to_string(),
            harness: "claim_holds".to_string(),
            sources: sources.into_iter().map(str::to_string).collect(),
            command: "cargo test claim_holds".to_string(),
            line: 1,
        }
    }

    #[test]
    fn proof_input_hash_is_scheme_qualified_and_order_independent() {
        let root = temp_dir("hash-order");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}\n").unwrap();
        fs::write(root.join("src/b.rs"), "fn b() {}\n").unwrap();

        let first = compute_proof_input_hash(&block(vec!["src/b.rs", "src/a.rs"]), &root).unwrap();
        let second = compute_proof_input_hash(&block(vec!["src/a.rs", "src/b.rs"]), &root).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with("sha256:"));
        assert_eq!(first.len(), "sha256:".len() + 64);

        fs::write(root.join("src/a.rs"), "fn a() { /* changed */ }\n").unwrap();
        let changed =
            compute_proof_input_hash(&block(vec!["src/a.rs", "src/b.rs"]), &root).unwrap();
        assert_ne!(first, changed);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn proof_input_hash_directories_include_only_rs_files_sorted() {
        let root = temp_dir("hash-dir");
        let mirror = temp_dir("hash-dir-mirror");
        for dir in [&root, &mirror] {
            fs::create_dir_all(dir.join("crate/nested")).unwrap();
        }
        // Write files in opposite creation order to prove traversal order is
        // irrelevant.
        fs::write(root.join("crate/lib.rs"), "pub fn x() {}\n").unwrap();
        fs::write(root.join("crate/nested/mod.rs"), "mod x;\n").unwrap();
        fs::write(mirror.join("crate/nested/mod.rs"), "mod x;\n").unwrap();
        fs::write(mirror.join("crate/lib.rs"), "pub fn x() {}\n").unwrap();
        fs::write(root.join("crate/README.md"), "ignored\n").unwrap();

        let dir_hash = compute_proof_input_hash(&block(vec!["crate"]), &root).unwrap();
        let mirror_hash = compute_proof_input_hash(&block(vec!["crate"]), &mirror).unwrap();
        assert_eq!(dir_hash, mirror_hash);

        fs::write(root.join("crate/README.md"), "still ignored\n").unwrap();
        let after_md = compute_proof_input_hash(&block(vec!["crate"]), &root).unwrap();
        assert_eq!(dir_hash, after_md);

        fs::write(root.join("crate/nested/mod.rs"), "mod x; mod y;\n").unwrap();
        let after_rs = compute_proof_input_hash(&block(vec!["crate"]), &root).unwrap();
        assert_ne!(dir_hash, after_rs);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&mirror);
    }

    #[test]
    fn proof_input_hash_diagnoses_missing_and_unreadable_sources() {
        let root = temp_dir("hash-missing");
        let error = compute_proof_input_hash(&block(vec!["src/missing.rs"]), &root).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("missing"), "{message}");
        assert!(message.contains("src/missing.rs"), "{message}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn proof_lock_records_round_trip_and_freshness_transitions() {
        let root = temp_dir("lock-roundtrip");
        fs::write(root.join("lib.rs"), "pub fn a() {}\n").unwrap();
        let proof = block(vec!["lib.rs"]);
        let hash = compute_proof_input_hash(&proof, &root).unwrap();
        let mut lock = ProofLockFile::new();
        lock.insert_record(ProofLockRecord {
            note_id: "claim".to_string(),
            check_name: proof.name.clone(),
            component: proof.component.clone(),
            harness: proof.harness.clone(),
            command: proof.command.clone(),
            result: ProofResult::Pass,
            input_hash: hash.clone(),
            run_id: "run-1".to_string(),
            run_timestamp: "2026-12-28T00:00:00Z".to_string(),
            git_commit: "abc".to_string(),
            duration_ms: 12,
            detail: Some("ok".to_string()),
        });
        assert_eq!(lock.freshness("claim", &proof, &root), ProofResult::Pass);
        let json = lock.to_json().unwrap();
        assert!(json.ends_with('\n'));
        let parsed = ProofLockFile::from_json(&json).unwrap();
        assert_eq!(parsed, lock);

        fs::write(root.join("lib.rs"), "pub fn b() {}\n").unwrap();
        assert_eq!(lock.freshness("claim", &proof, &root), ProofResult::Stale);
        assert_eq!(lock.freshness("other", &proof, &root), ProofResult::Missing);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn proof_lock_save_is_atomic_and_has_stable_newline() {
        let root = temp_dir("lock-save");
        let path = root.join("nested/proof-locks.json");
        let lock = ProofLockFile::new();
        lock.save_atomic(&path).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        assert!(first.ends_with('\n'));
        assert!(first.contains(PROOF_LOCK_SCHEMA));
        lock.save_atomic(&path).unwrap();
        let second = fs::read_to_string(&path).unwrap();
        assert_eq!(first, second);
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn proof_lock_path_sits_beside_acceptance_lock() {
        assert_eq!(
            proof_lock_path("plans/decided-mvp/build/acceptance-locks.json"),
            PathBuf::from("plans/decided-mvp/build/proof-locks.json")
        );
        assert_eq!(
            proof_lock_path("acceptance-locks.json"),
            PathBuf::from("proof-locks.json")
        );
    }
}
