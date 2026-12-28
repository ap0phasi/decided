use std::env;
use std::path::{Path, PathBuf};

/// Validate that a note ID is usable as a filename stem and as a SQL parameter.
///
/// Note IDs use ASCII letters, digits, and underscores and must not start with
/// a digit. This rejects path traversal, separators, and characters that would
/// be awkward in `$id` parameters or `wiki/<id>.md` paths.
pub(crate) fn validate_note_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("invalid note ID ``: note IDs cannot be empty".to_string());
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

/// Resolve the wiki root.
///
/// `DECIDED_WIKI_DIR` overrides the default `wiki/`. Absolute values are used
/// directly. Relative override values and the default are resolved for
/// nested examples as follows:
///
/// 1. When `DECIDED_WIKI_DIR` is set to a relative path, resolve it against the
///    current directory, then the package manifest directory and its ancestors,
///    preserving the existing override behavior.
/// 2. Otherwise walk up from `CARGO_MANIFEST_DIR` and choose the nearest
///    ancestor containing `wiki/`, so a nested example resolves its own wiki
///    while root crates resolve the workspace wiki.
/// 3. If no candidate exists yet, fall back to the cwd-based candidate (then
///    the manifest directory candidate) so diagnostics point at a concrete
///    expected path.
pub(crate) fn resolve_wiki_root() -> PathBuf {
    let override_dir = env::var_os("DECIDED_WIKI_DIR")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty());
    let explicit_override = override_dir.is_some();
    let raw = override_dir.unwrap_or_else(|| PathBuf::from("wiki"));

    if raw.is_absolute() {
        return raw;
    }

    let manifest_dir = env::var("CARGO_MANIFEST_DIR").ok().map(PathBuf::from);
    let cwd = env::current_dir().ok();

    if explicit_override {
        let mut bases: Vec<PathBuf> = Vec::new();
        if let Some(cwd) = cwd {
            bases.push(cwd);
        }
        if let Some(manifest_dir) = &manifest_dir {
            for ancestor in manifest_dir.ancestors() {
                bases.push(ancestor.to_path_buf());
            }
        }

        let mut first_candidate = None;
        for base in bases {
            let candidate = base.join(&raw);
            if first_candidate.is_none() {
                first_candidate = Some(candidate.clone());
            }
            if candidate.is_dir() {
                return candidate;
            }
        }

        return first_candidate.unwrap_or(raw);
    }

    // Nearest ancestor of the compiling crate containing its own wiki directory.
    if let Some(manifest_dir) = &manifest_dir {
        for ancestor in manifest_dir.ancestors() {
            let candidate = ancestor.join(&raw);
            if candidate.is_dir() {
                return candidate;
            }
        }
    }

    // Existing cwd-based fallback, then manifest-based fallback for diagnostics.
    if let Some(cwd) = &cwd {
        let candidate = cwd.join(&raw);
        if candidate.is_dir() {
            return candidate;
        }
    }

    if let Some(cwd) = cwd {
        return cwd.join(&raw);
    }
    if let Some(manifest_dir) = manifest_dir {
        return manifest_dir.join(&raw);
    }
    raw
}

/// Return the expected note path for `id` under `wiki_root`.
pub(crate) fn note_path(wiki_root: &Path, id: &str) -> PathBuf {
    wiki_root.join(format!("{id}.md"))
}

/// Validate the ID and confirm `<wiki_root>/<id>.md` exists.
pub(crate) fn ensure_note_exists(id: &str) -> Result<PathBuf, String> {
    validate_note_id(id)?;
    let wiki_root = resolve_wiki_root();
    let path = note_path(&wiki_root, id);
    if path.is_file() {
        return Ok(path);
    }

    Err(format!(
        "missing wiki note for unknown note ID `{id}`: expected file `{}` under wiki root `{}` (set DECIDED_WIKI_DIR to override the default `wiki/` directory)",
        path.display(),
        wiki_root.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_underscore_ids() {
        for id in [
            "imu_cutoff",
            "overload_drop_oldest",
            "tank_layout",
            "_private",
            "A1_b2",
        ] {
            assert!(validate_note_id(id).is_ok(), "expected {id} to be valid");
        }
    }

    #[test]
    fn rejects_empty_path_like_and_sql_unsafe_ids() {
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
    fn builds_expected_note_path() {
        let root = Path::new("/tmp/wiki");
        assert_eq!(
            note_path(root, "imu_cutoff"),
            PathBuf::from("/tmp/wiki/imu_cutoff.md")
        );
    }
}
