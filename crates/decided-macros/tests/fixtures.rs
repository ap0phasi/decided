use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn workspace_root() -> PathBuf {
    crate_dir()
        .parent()
        .and_then(Path::parent)
        .expect("decided-macros lives under <workspace>/crates")
        .to_path_buf()
}

fn copy_dir_all(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create fixture directory");
    for entry in fs::read_dir(from).expect("read fixture directory") {
        let entry = entry.expect("read fixture entry");
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if source.is_dir() {
            if entry.file_name() == "target" {
                continue;
            }
            copy_dir_all(&source, &destination);
        } else {
            fs::copy(&source, &destination).expect("copy fixture file");
        }
    }
}

fn run_fixture(fixture: &str, subcommand: &str) -> Output {
    let source = crate_dir().join("tests").join("fixtures").join(fixture);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let temp = std::env::temp_dir().join(format!(
        "decided-macro-fixture-{}-{fixture}-{nonce}",
        std::process::id()
    ));
    copy_dir_all(&source, &temp);

    // Rewrite the fixture's relative path dependency so it works outside the
    // repository directory tree.
    let manifest_path = temp.join("Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path).expect("read fixture Cargo.toml");
    let decided_crate = workspace_root().join("crates").join("decided");
    let manifest = manifest.replace(
        "../../../../decided",
        &decided_crate.to_string_lossy().replace('\\', "/"),
    );
    fs::write(&manifest_path, manifest).expect("write fixture Cargo.toml");

    let target_dir = workspace_root().join("target").join("fixture-tests");
    fs::create_dir_all(&target_dir).expect("create fixture target directory");

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let wiki_dir = temp.join("wiki");
    let output = Command::new(cargo)
        .arg(subcommand)
        .arg("--offline")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(&manifest_path)
        .arg("--target-dir")
        .arg(&target_dir)
        .env("DECIDED_WIKI_DIR", &wiki_dir)
        .output()
        .expect("run cargo for macro fixture");

    let _ = fs::remove_dir_all(&temp);
    output
}

fn run_nested_example(cwd: &Path) -> Output {
    let source = crate_dir()
        .join("tests")
        .join("fixtures")
        .join("nested_example");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let temp = std::env::temp_dir().join(format!(
        "decided-macro-fixture-nested-example-{}-{nonce}",
        std::process::id()
    ));
    copy_dir_all(&source, &temp);

    let manifest_path = temp.join("examples/example/Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path).expect("read nested Cargo.toml");
    let decided_crate = workspace_root().join("crates").join("decided");
    let manifest = manifest.replace(
        "../../../../decided",
        &decided_crate.to_string_lossy().replace('\\', "/"),
    );
    fs::write(&manifest_path, manifest).expect("write nested Cargo.toml");

    let target_dir = workspace_root().join("target").join("fixture-tests");
    fs::create_dir_all(&target_dir).expect("create fixture target directory");

    let relative_cwd = if cwd == Path::new(".") {
        temp.clone()
    } else {
        temp.join(cwd)
    };
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let output = Command::new(cargo)
        .arg("run")
        .arg("--offline")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(&manifest_path)
        .arg("--target-dir")
        .arg(&target_dir)
        .current_dir(&relative_cwd)
        .env_remove("DECIDED_WIKI_DIR")
        .output()
        .expect("run cargo for nested macro fixture");

    let _ = fs::remove_dir_all(&temp);
    output
}

#[test]
fn nested_example_resolves_its_own_wiki_from_repo_root_and_example_dir() {
    for cwd in [Path::new("."), Path::new("examples/example")] {
        let output = run_nested_example(cwd);
        assert!(
            output.status.success(),
            "nested example failed from {}:\nstdout:\n{}\nstderr:\n{}",
            cwd.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn successful_macro_use_compiles_and_runs() {
    let output = run_fixture("success", "run");
    assert!(
        output.status.success(),
        "success fixture failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn missing_note_fails_with_clear_diagnostic() {
    let output = run_fixture("missing_note", "check");
    assert!(
        !output.status.success(),
        "missing-note fixture unexpectedly compiled"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("missing wiki note") && stderr.contains("missing_note"),
        "expected missing note diagnostic, got:\n{stderr}"
    );
}

#[test]
fn invalid_note_id_fails_with_clear_diagnostic() {
    let output = run_fixture("invalid_id", "check");
    assert!(
        !output.status.success(),
        "invalid-id fixture unexpectedly compiled"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid note ID") && stderr.contains("not-a-note"),
        "expected invalid ID diagnostic, got:\n{stderr}"
    );
}
