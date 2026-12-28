//! Acceptance lock hashing and JSON persistence.
//!
//! An acceptance lock pins the note content hash, the code value hash, and the
//! hashes of every dependency the decision rests on or is computed from. The
//! combined lock hash is a deterministic SHA-256 digest of those fields in a
//! length-delimited canonical byte representation. Dependency hashes are stored
//! in a sorted map, so the digest is independent of input iteration order.
//!
//! Acceptance records live in a JSON lock file at the stable default path
//! `plans/decided-mvp/build/acceptance-locks.json` (under the configured
//! artifact root). Only an explicit call to [`LockFile::accept`] or
//! [`LockFile::recompute_and_accept`] records acceptance; closing a Beads item
//! never performs acceptance.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Versioned schema identifier written into acceptance lock files.
pub const LOCK_FILE_SCHEMA: &str = "decided.acceptance-locks.v1";

/// File name used for acceptance records in the artifact root.
pub const DEFAULT_LOCK_FILE_NAME: &str = "acceptance-locks.json";

/// Default artifact root documented by the implementation plan.
pub const DEFAULT_ARTIFACT_ROOT: &str = "plans/decided-mvp/build";

/// Scheme prefix used for every SHA-256 digest.
pub const SHA256_SCHEME: &str = "sha256:";

/// Return the default acceptance lock file path relative to the repository root.
#[must_use]
pub fn default_lock_path() -> PathBuf {
    Path::new(DEFAULT_ARTIFACT_ROOT).join(DEFAULT_LOCK_FILE_NAME)
}

/// Return the acceptance lock file path for an artifact root.
#[must_use]
pub fn lock_path(artifact_root: impl AsRef<Path>) -> PathBuf {
    artifact_root.as_ref().join(DEFAULT_LOCK_FILE_NAME)
}

/// Return the lowercase hexadecimal SHA-256 digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(bytes.len() + 72);
    padded.extend_from_slice(bytes);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (i, word) in words.iter_mut().take(16).enumerate() {
            let offset = i * 4;
            *word = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = words[i - 15].rotate_right(7)
                ^ words[i - 15].rotate_right(18)
                ^ (words[i - 15] >> 3);
            let s1 = words[i - 2].rotate_right(17)
                ^ words[i - 2].rotate_right(19)
                ^ (words[i - 2] >> 10);
            words[i] = words[i - 16]
                .wrapping_add(s0)
                .wrapping_add(words[i - 7])
                .wrapping_add(s1);
        }

        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        let mut f = state[5];
        let mut g = state[6];
        let mut h = state[7];

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(choose)
                .wrapping_add(ROUND_CONSTANTS[i])
                .wrapping_add(words[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(majority);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut out = String::with_capacity(64);
    for word in state {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// Return a scheme-qualified SHA-256 digest (`sha256:<hex>`).
#[must_use]
pub fn sha256_digest(bytes: &[u8]) -> String {
    format!("{SHA256_SCHEME}{}", sha256_hex(bytes))
}

/// Hash the raw Markdown content of a note.
#[must_use]
pub fn hash_note_content(note_content: &str) -> String {
    sha256_digest(note_content.as_bytes())
}

/// Hash the canonical string representation of a code value.
#[must_use]
pub fn hash_code_value(code_value: &str) -> String {
    sha256_digest(code_value.as_bytes())
}

/// Hash a serde-serializable code value using deterministic JSON bytes.
///
/// Callers that need a stable representation for maps should serialize a
/// [`BTreeMap`] or another deterministically ordered type.
pub fn hash_serialized_value<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let bytes = serde_json::to_vec(value)?;
    Ok(sha256_digest(&bytes))
}

/// The canonical lock input for one decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceLock {
    /// SHA-256 digest of the decision note content.
    pub note_hash: String,
    /// SHA-256 digest of the code value assigned to the decision.
    pub value_hash: String,
    /// Hash of each dependency, keyed by dependency note ID (sorted by ID).
    #[serde(default)]
    pub dependency_hashes: BTreeMap<String, String>,
    /// Combined deterministic SHA-256 digest of all fields above.
    pub hash: String,
}

impl AcceptanceLock {
    /// Compute a lock from note content, code value, and dependency hashes.
    ///
    /// Dependency entries are sorted by ID before hashing, so the result does
    /// not depend on the input iteration order.
    pub fn compute<I, K, V>(note_content: &str, code_value: &str, dependency_hashes: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let dependency_hashes: BTreeMap<String, String> = dependency_hashes
            .into_iter()
            .map(|(id, hash)| (id.as_ref().to_owned(), hash.as_ref().to_owned()))
            .collect();
        let note_hash = hash_note_content(note_content);
        let value_hash = hash_code_value(code_value);
        let hash = combined_lock_hash(&note_hash, &value_hash, &dependency_hashes);
        Self {
            note_hash,
            value_hash,
            dependency_hashes,
            hash,
        }
    }

    /// Recompute the combined `hash` field from the stored field hashes.
    #[must_use]
    pub fn recomputed_hash(&self) -> String {
        combined_lock_hash(&self.note_hash, &self.value_hash, &self.dependency_hashes)
    }

    /// Return true when this lock matches `current` exactly.
    #[must_use]
    pub fn matches(&self, current: &Self) -> bool {
        self.diff(current).is_match()
    }

    /// Explain which parts changed between this accepted lock and `current`.
    #[must_use]
    pub fn diff(&self, current: &Self) -> LockDiff {
        let ids: std::collections::BTreeSet<&String> = self
            .dependency_hashes
            .keys()
            .chain(current.dependency_hashes.keys())
            .collect();
        let dependency_changes = ids
            .into_iter()
            .filter(|id| self.dependency_hashes.get(*id) != current.dependency_hashes.get(*id))
            .cloned()
            .collect();
        LockDiff {
            note_changed: self.note_hash != current.note_hash,
            value_changed: self.value_hash != current.value_hash,
            dependency_changes,
            combined_hash_changed: self.hash != current.hash,
        }
    }
}

/// Difference between an accepted lock and a currently computed lock.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockDiff {
    /// The note content hash changed.
    pub note_changed: bool,
    /// The code value hash changed.
    pub value_changed: bool,
    /// Dependency IDs added, removed, or whose hash changed.
    pub dependency_changes: Vec<String>,
    /// The combined lock hash changed.
    pub combined_hash_changed: bool,
}

impl LockDiff {
    /// Return true when no field changed.
    #[must_use]
    pub fn is_match(&self) -> bool {
        !self.note_changed
            && !self.value_changed
            && self.dependency_changes.is_empty()
            && !self.combined_hash_changed
    }

    /// Return true when any note, value, or dependency hash differs.
    #[must_use]
    pub fn has_content_change(&self) -> bool {
        self.note_changed || self.value_changed || !self.dependency_changes.is_empty()
    }
}

fn append_field(out: &mut Vec<u8>, name: &str, value: &[u8]) {
    out.extend_from_slice(name.as_bytes());
    out.push(b'=');
    out.extend_from_slice(&(value.len() as u64).to_be_bytes());
    out.push(b':');
    out.extend_from_slice(value);
    out.push(b'\n');
}

fn combined_lock_hash(
    note_hash: &str,
    value_hash: &str,
    dependency_hashes: &BTreeMap<String, String>,
) -> String {
    let mut payload = Vec::new();
    append_field(&mut payload, "schema", b"decided.acceptance-lock.v1");
    append_field(&mut payload, "note_hash", note_hash.as_bytes());
    append_field(&mut payload, "value_hash", value_hash.as_bytes());
    for (id, hash) in dependency_hashes {
        append_field(&mut payload, "dependency_id", id.as_bytes());
        append_field(&mut payload, "dependency_hash", hash.as_bytes());
    }
    sha256_digest(&payload)
}

/// Acceptance metadata stored alongside a lock.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceMetadata {
    /// Optional ISO-8601 timestamp supplied by the accepting command/person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<String>,
    /// Optional identity of the accepting command/person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_by: Option<String>,
}

/// One stored acceptance record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceRecord {
    /// The accepted lock.
    pub lock: AcceptanceLock,
    /// Acceptance metadata.
    #[serde(flatten)]
    pub metadata: AcceptanceMetadata,
}

/// Outcome of checking a current lock against accepted records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AcceptanceState {
    /// The decision has not been accepted yet.
    NotAccepted,
    /// The current lock exactly matches the accepted lock.
    Accepted,
    /// The decision was accepted but its note, value, or dependencies changed.
    Unaccepted(LockDiff),
}

impl AcceptanceState {
    /// Return true only for [`AcceptanceState::Accepted`].
    #[must_use]
    pub fn is_accepted(&self) -> bool {
        matches!(self, Self::Accepted)
    }
}

/// JSON lock file containing all acceptance records keyed by note ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockFile {
    /// Lock file schema identifier.
    pub schema: String,
    /// Acceptance records keyed by note ID.
    #[serde(default)]
    pub records: BTreeMap<String, AcceptanceRecord>,
}

impl Default for LockFile {
    fn default() -> Self {
        Self {
            schema: LOCK_FILE_SCHEMA.to_owned(),
            records: BTreeMap::new(),
        }
    }
}

impl LockFile {
    /// Create an empty lock file with the current schema.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parse and validate a lock file JSON document.
    pub fn from_json(json: &str) -> Result<Self, LockFileError> {
        let file: Self = serde_json::from_str(json)?;
        file.validate_schema()?;
        Ok(file)
    }

    /// Serialize a lock file as stable pretty-printed JSON with a trailing newline.
    pub fn to_json(&self) -> Result<String, LockFileError> {
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        Ok(json)
    }

    /// Load a lock file from `path`.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, LockFileError> {
        let json = fs::read_to_string(path.as_ref())?;
        Self::from_json(&json)
    }

    /// Load a lock file if it exists, otherwise return an empty default file.
    pub fn load_or_default(path: impl AsRef<Path>) -> Result<Self, LockFileError> {
        match Self::load(path) {
            Ok(file) => Ok(file),
            Err(LockFileError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(Self::default())
            }
            Err(err) => Err(err),
        }
    }

    /// Write the lock file to `path`, creating parent directories as needed.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), LockFileError> {
        self.validate_schema()?;
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, self.to_json()?)?;
        Ok(())
    }

    /// Record an already-computed acceptance lock for `id`.
    ///
    /// This explicit acceptance operation is the only mutating path for
    /// acceptance records; closing a Beads item must not call it implicitly.
    pub fn accept(
        &mut self,
        id: impl Into<String>,
        lock: AcceptanceLock,
        metadata: AcceptanceMetadata,
    ) -> &mut AcceptanceRecord {
        let id = id.into();
        self.records
            .insert(id.clone(), AcceptanceRecord { lock, metadata });
        self.records.get_mut(&id).expect("record was just inserted")
    }

    /// Recompute a lock from note/value/dependency hashes and record it for `id`.
    pub fn recompute_and_accept<I, K, V>(
        &mut self,
        id: impl Into<String>,
        note_content: &str,
        code_value: &str,
        dependency_hashes: I,
        metadata: AcceptanceMetadata,
    ) -> AcceptanceLock
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let lock = AcceptanceLock::compute(note_content, code_value, dependency_hashes);
        self.accept(id, lock.clone(), metadata);
        lock
    }

    /// Remove the acceptance record for `id`, if present.
    pub fn revoke(&mut self, id: &str) -> Option<AcceptanceRecord> {
        self.records.remove(id)
    }

    /// Return the acceptance record for `id`, if present.
    #[must_use]
    pub fn record(&self, id: &str) -> Option<&AcceptanceRecord> {
        self.records.get(id)
    }

    /// Check a currently computed lock for `id` against stored acceptance.
    #[must_use]
    pub fn check(&self, id: &str, current: &AcceptanceLock) -> AcceptanceState {
        match self.records.get(id) {
            None => AcceptanceState::NotAccepted,
            Some(record) => {
                let diff = record.lock.diff(current);
                if diff.is_match() {
                    AcceptanceState::Accepted
                } else {
                    AcceptanceState::Unaccepted(diff)
                }
            }
        }
    }

    fn validate_schema(&self) -> Result<(), LockFileError> {
        if self.schema != LOCK_FILE_SCHEMA {
            return Err(LockFileError::UnsupportedSchema {
                found: self.schema.clone(),
            });
        }
        Ok(())
    }
}

/// Errors produced while reading, writing, or parsing acceptance lock files.
#[derive(Debug)]
pub enum LockFileError {
    /// Underlying I/O error.
    Io(std::io::Error),
    /// JSON serialization/deserialization error.
    Json(serde_json::Error),
    /// The lock file declared an unsupported schema identifier.
    UnsupportedSchema {
        /// The schema value found in the file.
        found: String,
    },
}

impl fmt::Display for LockFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "acceptance lock I/O error: {err}"),
            Self::Json(err) => write!(f, "acceptance lock JSON error: {err}"),
            Self::UnsupportedSchema { found } => write!(
                f,
                "unsupported acceptance lock schema `{found}` (expected `{LOCK_FILE_SCHEMA}`)"
            ),
        }
    }
}

impl std::error::Error for LockFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::UnsupportedSchema { .. } => None,
        }
    }
}

impl From<std::io::Error> for LockFileError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for LockFileError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

const ROUND_CONSTANTS: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];
