//! Operator-facing `wiki` CLI.
//!
//! Implements `wiki check`, `wiki accept`, `wiki prove`, `wiki graph`,
//! `wiki manifest`, and `wiki beads sync` on top of the core parser, graph,
//! DuckDB sandbox, acceptance lock, proof lock, status, append-only ledger,
//! source scanner, manifest, and Beads runner modules.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use decided::beads::BdCliAdapter;
use decided::db::QueryParams;
use decided::manifest::{default_artifact_root, default_graph_path, default_manifest_path};
use decided::status::BuildMode;

pub mod artifact_record;
pub mod artifacts;
pub mod beads;
pub mod check;
pub mod prove;

pub use artifact_record::{
    execute_artifact_record, ArtifactRecordError, ArtifactRecordOptions, ArtifactRecordReport,
};
pub use artifacts::{
    execute_graph, execute_manifest, ArtifactError, ArtifactOptions, GraphReport, ManifestReport,
};
pub use beads::{
    execute_beads_sync, issues_from_check_report, BeadsSyncError, BeadsSyncOptions, BeadsSyncReport,
};
pub use check::{
    compute_current_locks, derive_artifact_lock_file, derive_lock_file, derive_proof_lock_file,
    detect_git_commit, execute_accept, execute_check, AcceptOptions, AcceptReport, ArtifactReport,
    CheckError, CheckOptions, CheckReport, NoteCheckReport, ProofReport, QueryReport,
};
pub use prove::{
    execute_prove, proof_execution_root, ProofRunReport, ProveError, ProveOptions, ProveReport,
};

/// Exit code returned for usage errors.
pub const EXIT_USAGE: u8 = 2;

/// Usage text for the `wiki` command.
pub const USAGE: &str = "\
wiki - Decided wiki checks and generated artifacts

Usage:
  wiki check [--json] [--draft|--release] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>] [--lock-file <path>] [--artifact-lock-file <path>]
  wiki graph [--output <path>] [--artifact-root <dir>] [--wiki-dir <dir>] [--scan <path>]... [--require-decided <id>]...
  wiki manifest [--output <path>] [--artifact-root <dir>] [--wiki-dir <dir>] [--scan <path>]... [--require-decided <id>]...
  wiki accept <id> [--json] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>]
  wiki prove [--json] [--wiki-dir <dir>] [--ledger <path>] [--lock-file <path>] [check-name...]
  wiki artifact record <note-id> [--name <name>] [--json] [--wiki-dir <dir>] [--root <dir>] [--ledger <path>] [--lock-file <path>] [--artifact-lock-file <path>] [--recorded-by <name>]
  wiki beads sync [--dry-run] [--json] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>] [--bd <path>]
  wiki --help

Exit codes:
  0  success
  1  check failure, proof failure/error, release-rejected provisional decision, validation/output error, or Beads sync error
  2  usage error

`wiki graph` and `wiki manifest` perform a fresh `syn` source scan on every
run. Outputs default under the artifact root (default
`plans/decided-mvp/build/`, override with `DECIDED_ARTIFACT_ROOT` or
`--artifact-root`) as `graph.json` and `manifest.json`.

`wiki check` defaults to draft mode and stores the acceptance lock file beside
the ledger database as `acceptance-locks.json`. `wiki prove` runs declared proof
blocks from the root containing the wiki directory, appends proof rows to the
DuckDB `decided_proof_ledger` table, and updates `proof-locks.json` beside the
acceptance lock file unless `--lock-file` overrides it. `wiki beads sync` deduplicates
work items by note ID and issue kind and never writes acceptance locks. The CLI
also accepts an optional leading `wiki` token so `cargo run -p decided-cli --
wiki check` and a direct `wiki check` both work.

`wiki artifact record` hashes declared artifact blocks, full note content, and
optional source paths without executing artifact commands. It writes
`artifact-locks.json` beside the acceptance lock file unless
`--artifact-lock-file` overrides it and appends rows to the DuckDB
`decided_artifact_ledger` table. `wiki check` reports artifact freshness but
never lets stale or unrecorded artifacts change decision status or exit code.
";

/// Run the CLI with arguments excluding the executable name.
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut args: Vec<String> = args.into_iter().collect();
    if args.first().map(String::as_str) == Some("wiki") {
        args.remove(0);
    }

    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    let command = args[0].as_str();
    let rest = &args[1..];
    match command {
        "check" => run_check(rest),
        "accept" => run_accept(rest),
        "prove" => run_prove(rest),
        "graph" => run_graph(rest),
        "manifest" => run_manifest(rest),
        "artifact" => run_artifact(rest),
        "beads" => run_beads(rest),
        other => usage_error(format!("unknown command `{other}`")),
    }
}

fn usage_error(message: impl AsRef<str>) -> ExitCode {
    eprintln!("wiki: {}\n", message.as_ref());
    eprint!("{USAGE}");
    ExitCode::from(EXIT_USAGE)
}

fn require_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, ExitCode> {
    *index += 1;
    if let Some(value) = args.get(*index) {
        Ok(value.clone())
    } else {
        Err(usage_error(format!("missing value for `{flag}`")))
    }
}

fn run_check(args: &[String]) -> ExitCode {
    let mut options = CheckOptions::default();
    let mut ledger_explicit = false;
    let mut lock_file_explicit = false;
    let mut artifact_lock_file_explicit = false;
    let mut mode_flag: Option<BuildMode> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => options.json = true,
            "--draft" => {
                if mode_flag == Some(BuildMode::Release) {
                    return usage_error("`--draft` and `--release` cannot be combined");
                }
                mode_flag = Some(BuildMode::Draft);
            }
            "--release" => {
                if mode_flag == Some(BuildMode::Draft) {
                    return usage_error("`--draft` and `--release` cannot be combined");
                }
                mode_flag = Some(BuildMode::Release);
            }
            "--wiki-dir" => match require_value(args, &mut index, "--wiki-dir") {
                Ok(value) => options.wiki_dir = PathBuf::from(value),
                Err(code) => return code,
            },
            "--sources" => match require_value(args, &mut index, "--sources") {
                Ok(value) => options.sources = PathBuf::from(value),
                Err(code) => return code,
            },
            "--ledger" => match require_value(args, &mut index, "--ledger") {
                Ok(value) => {
                    options.ledger = PathBuf::from(value);
                    ledger_explicit = true;
                }
                Err(code) => return code,
            },
            "--lock-file" => match require_value(args, &mut index, "--lock-file") {
                Ok(value) => {
                    options.lock_file = PathBuf::from(value);
                    lock_file_explicit = true;
                }
                Err(code) => return code,
            },
            "--artifact-lock-file" => {
                match require_value(args, &mut index, "--artifact-lock-file") {
                    Ok(value) => {
                        options.artifact_lock_file = PathBuf::from(value);
                        artifact_lock_file_explicit = true;
                    }
                    Err(code) => return code,
                }
            }
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => return usage_error(format!("unknown check option `{other}`")),
        }
        index += 1;
    }
    if let Some(mode) = mode_flag {
        options.mode = mode;
    }
    if lock_file_explicit {
        options.proof_lock_file = derive_proof_lock_file(&options.lock_file);
        if !artifact_lock_file_explicit {
            options.artifact_lock_file = derive_artifact_lock_file(&options.lock_file);
        }
    } else if ledger_explicit {
        options.lock_file = derive_lock_file(&options.ledger);
        options.proof_lock_file = derive_proof_lock_file(&options.lock_file);
        if !artifact_lock_file_explicit {
            options.artifact_lock_file = derive_artifact_lock_file(&options.lock_file);
        }
    }
    // Resolve relative source declarations against the directory containing
    // sources.sql, which defaults to the current working directory.
    if let Some(parent) = options.sources.parent() {
        if !parent.as_os_str().is_empty() {
            options.root = parent.to_path_buf();
        }
    }

    match execute_check(&options) {
        Ok(report) => {
            let rendered = if options.json {
                report.render_json().map_err(CheckError::from)
            } else {
                Ok(report.render_human())
            };
            match rendered {
                Ok(output) => {
                    print!("{output}");
                    ExitCode::from(report.exit_code())
                }
                Err(error) => {
                    eprintln!("wiki check: {error}");
                    ExitCode::from(1)
                }
            }
        }
        Err(error) => {
            eprintln!("wiki check: {error}");
            ExitCode::from(1)
        }
    }
}

fn run_prove(args: &[String]) -> ExitCode {
    let mut wiki_dir = PathBuf::from("wiki");
    let mut ledger = decided::ledger::default_ledger_path();
    let mut lock_file: Option<PathBuf> = None;
    let mut check_names = Vec::new();
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => json = true,
            "--wiki-dir" => match require_value(args, &mut index, "--wiki-dir") {
                Ok(value) => wiki_dir = PathBuf::from(value),
                Err(code) => return code,
            },
            "--ledger" => match require_value(args, &mut index, "--ledger") {
                Ok(value) => ledger = PathBuf::from(value),
                Err(code) => return code,
            },
            "--lock-file" => match require_value(args, &mut index, "--lock-file") {
                Ok(value) => lock_file = Some(PathBuf::from(value)),
                Err(code) => return code,
            },
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage_error(format!("unknown prove option `{other}`"));
            }
            other => check_names.push(other.to_string()),
        }
        index += 1;
    }
    let lock_file = lock_file.unwrap_or_else(|| {
        let acceptance_lock = derive_lock_file(&ledger);
        derive_proof_lock_file(&acceptance_lock)
    });
    let options = ProveOptions {
        wiki_dir,
        ledger,
        lock_file,
        check_names,
        json,
        run_timestamp: None,
        run_id: None,
        git_commit: None,
    };
    match execute_prove(&options) {
        Ok(report) => {
            let rendered = if json {
                report.render_json().map_err(ProveError::from)
            } else {
                Ok(report.render_human())
            };
            match rendered {
                Ok(output) => {
                    print!("{output}");
                    ExitCode::from(report.exit_code())
                }
                Err(error) => {
                    eprintln!("wiki prove: {error}");
                    ExitCode::from(1)
                }
            }
        }
        Err(error) => {
            eprintln!("wiki prove: {error}");
            ExitCode::from(1)
        }
    }
}

fn run_accept(args: &[String]) -> ExitCode {
    let mut wiki_dir = PathBuf::from("wiki");
    let mut sources = PathBuf::from("sources.sql");
    let mut ledger = decided::ledger::default_ledger_path();
    let mut ledger_explicit = false;
    let mut json = false;
    let mut note_id: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => json = true,
            "--wiki-dir" => match require_value(args, &mut index, "--wiki-dir") {
                Ok(value) => wiki_dir = PathBuf::from(value),
                Err(code) => return code,
            },
            "--sources" => match require_value(args, &mut index, "--sources") {
                Ok(value) => sources = PathBuf::from(value),
                Err(code) => return code,
            },
            "--ledger" => match require_value(args, &mut index, "--ledger") {
                Ok(value) => {
                    ledger = PathBuf::from(value);
                    ledger_explicit = true;
                }
                Err(code) => return code,
            },
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage_error(format!("unknown accept option `{other}`"));
            }
            other => {
                if note_id.is_some() {
                    return usage_error("`wiki accept` takes exactly one note ID");
                }
                note_id = Some(other.to_string());
            }
        }
        index += 1;
    }
    let Some(note_id) = note_id else {
        return usage_error("`wiki accept` requires a note ID");
    };
    let lock_file = if ledger_explicit {
        derive_lock_file(&ledger)
    } else {
        decided::lock::default_lock_path()
    };
    let root = sources
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let options = AcceptOptions {
        note_id,
        wiki_dir,
        lock_file,
        root,
        values: QueryParams::new(),
        source_roots: Vec::new(),
        scan_sources: true,
        json,
    };
    match execute_accept(&options) {
        Ok(report) => {
            let rendered = if json {
                report.render_json().map_err(CheckError::from)
            } else {
                Ok(report.render_human())
            };
            match rendered {
                Ok(output) => {
                    print!("{output}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("wiki accept: {error}");
                    ExitCode::from(1)
                }
            }
        }
        Err(error) => {
            eprintln!("wiki accept: {error}");
            ExitCode::from(1)
        }
    }
}

struct ArtifactCliOptions {
    wiki_dir: PathBuf,
    scan_roots: Vec<PathBuf>,
    output: Option<PathBuf>,
    artifact_root: PathBuf,
    required_decisions: Vec<String>,
}

enum ArtifactParse {
    Options(ArtifactCliOptions),
    Help,
}

fn parse_artifact_args(args: &[String], command: &str) -> Result<ArtifactParse, ExitCode> {
    let mut wiki_dir = PathBuf::from("wiki");
    let mut scan_roots = Vec::new();
    let mut output = None;
    let mut artifact_root = default_artifact_root();
    let mut required_decisions = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--output" => {
                output = Some(PathBuf::from(require_value(args, &mut index, "--output")?));
            }
            "--artifact-root" => {
                artifact_root = PathBuf::from(require_value(args, &mut index, "--artifact-root")?);
            }
            "--wiki-dir" => {
                wiki_dir = PathBuf::from(require_value(args, &mut index, "--wiki-dir")?);
            }
            "--scan" => {
                scan_roots.push(PathBuf::from(require_value(args, &mut index, "--scan")?));
            }
            "--require-decided" => {
                required_decisions.push(require_value(args, &mut index, "--require-decided")?);
            }
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(ArtifactParse::Help);
            }
            other => return Err(usage_error(format!("unknown {command} option `{other}`"))),
        }
        index += 1;
    }
    if scan_roots.is_empty() {
        scan_roots.push(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    }
    Ok(ArtifactParse::Options(ArtifactCliOptions {
        wiki_dir,
        scan_roots,
        output,
        artifact_root,
        required_decisions,
    }))
}

fn run_artifact(args: &[String]) -> ExitCode {
    if args.is_empty() {
        return usage_error("`wiki artifact` requires the `record` subcommand");
    }
    if args[0] != "record" {
        return usage_error(format!("unknown artifact subcommand `{}`", args[0]));
    }
    run_artifact_record(&args[1..])
}

fn run_artifact_record(args: &[String]) -> ExitCode {
    let mut wiki_dir = PathBuf::from("wiki");
    let mut ledger = decided::ledger::default_ledger_path();
    let mut ledger_explicit = false;
    let mut lock_file: Option<PathBuf> = None;
    let mut artifact_lock_file: Option<PathBuf> = None;
    let mut root: Option<PathBuf> = None;
    let mut artifact_name: Option<String> = None;
    let mut recorded_by: Option<String> = None;
    let mut json = false;
    let mut note_id: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => json = true,
            "--wiki-dir" => match require_value(args, &mut index, "--wiki-dir") {
                Ok(value) => wiki_dir = PathBuf::from(value),
                Err(code) => return code,
            },
            "--root" => match require_value(args, &mut index, "--root") {
                Ok(value) => root = Some(PathBuf::from(value)),
                Err(code) => return code,
            },
            "--ledger" => match require_value(args, &mut index, "--ledger") {
                Ok(value) => {
                    ledger = PathBuf::from(value);
                    ledger_explicit = true;
                }
                Err(code) => return code,
            },
            "--lock-file" => match require_value(args, &mut index, "--lock-file") {
                Ok(value) => lock_file = Some(PathBuf::from(value)),
                Err(code) => return code,
            },
            "--artifact-lock-file" => {
                match require_value(args, &mut index, "--artifact-lock-file") {
                    Ok(value) => artifact_lock_file = Some(PathBuf::from(value)),
                    Err(code) => return code,
                }
            }
            "--name" => match require_value(args, &mut index, "--name") {
                Ok(value) => artifact_name = Some(value),
                Err(code) => return code,
            },
            "--recorded-by" => match require_value(args, &mut index, "--recorded-by") {
                Ok(value) => recorded_by = Some(value),
                Err(code) => return code,
            },
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage_error(format!("unknown artifact record option `{other}`"));
            }
            other => {
                if note_id.is_some() {
                    return usage_error("`wiki artifact record` takes exactly one note ID");
                }
                note_id = Some(other.to_string());
            }
        }
        index += 1;
    }
    let Some(note_id) = note_id else {
        return usage_error("`wiki artifact record` requires a note ID");
    };
    let lock_file = lock_file.unwrap_or_else(|| {
        if ledger_explicit {
            derive_lock_file(&ledger)
        } else {
            decided::lock::default_lock_path()
        }
    });
    let artifact_lock_file =
        artifact_lock_file.unwrap_or_else(|| derive_artifact_lock_file(&lock_file));
    let root = root.unwrap_or_else(|| match wiki_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() && parent != Path::new(".") => {
            parent.to_path_buf()
        }
        _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    });
    let options = ArtifactRecordOptions {
        wiki_dir,
        artifact_lock_file,
        ledger,
        root,
        note_id,
        artifact_name,
        recorded_by,
        json,
        git_commit: None,
        run_timestamp: None,
        run_id: None,
    };
    match execute_artifact_record(&options) {
        Ok(report) => {
            let rendered = if json {
                report.render_json().map_err(ArtifactRecordError::from)
            } else {
                Ok(report.render_human())
            };
            match rendered {
                Ok(output) => {
                    print!("{output}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("wiki artifact record: {error}");
                    ExitCode::from(1)
                }
            }
        }
        Err(error) => {
            eprintln!("wiki artifact record: {error}");
            ExitCode::from(1)
        }
    }
}

fn run_graph(args: &[String]) -> ExitCode {
    let parsed = match parse_artifact_args(args, "graph") {
        Ok(ArtifactParse::Options(options)) => options,
        Ok(ArtifactParse::Help) => return ExitCode::SUCCESS,
        Err(code) => return code,
    };
    let output = parsed
        .output
        .unwrap_or_else(|| default_graph_path(&parsed.artifact_root));
    let options = ArtifactOptions {
        wiki_dir: parsed.wiki_dir,
        scan_roots: parsed.scan_roots,
        output,
        required_decisions: parsed.required_decisions,
    };
    match execute_graph(&options) {
        Ok(report) => {
            print!("{}", report.render_human());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("wiki graph: {error}");
            ExitCode::from(1)
        }
    }
}

fn run_manifest(args: &[String]) -> ExitCode {
    let parsed = match parse_artifact_args(args, "manifest") {
        Ok(ArtifactParse::Options(options)) => options,
        Ok(ArtifactParse::Help) => return ExitCode::SUCCESS,
        Err(code) => return code,
    };
    let output = parsed
        .output
        .unwrap_or_else(|| default_manifest_path(&parsed.artifact_root));
    let options = ArtifactOptions {
        wiki_dir: parsed.wiki_dir,
        scan_roots: parsed.scan_roots,
        output,
        required_decisions: parsed.required_decisions,
    };
    match execute_manifest(&options) {
        Ok(report) => {
            print!("{}", report.render_human());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("wiki manifest: {error}");
            ExitCode::from(1)
        }
    }
}

fn run_beads(args: &[String]) -> ExitCode {
    if args.is_empty() {
        return usage_error("`wiki beads` requires the `sync` subcommand");
    }
    if args[0] != "sync" {
        return usage_error(format!("unknown beads subcommand `{}`", args[0]));
    }
    let mut check = CheckOptions::default();
    let mut dry_run = false;
    let mut json = false;
    let mut ledger_explicit = false;
    let mut bd_binary = std::env::var_os("DECIDED_BD_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("bd"));
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "--wiki-dir" => match require_value(args, &mut index, "--wiki-dir") {
                Ok(value) => check.wiki_dir = PathBuf::from(value),
                Err(code) => return code,
            },
            "--sources" => match require_value(args, &mut index, "--sources") {
                Ok(value) => check.sources = PathBuf::from(value),
                Err(code) => return code,
            },
            "--ledger" => match require_value(args, &mut index, "--ledger") {
                Ok(value) => {
                    check.ledger = PathBuf::from(value);
                    ledger_explicit = true;
                }
                Err(code) => return code,
            },
            "--bd" => match require_value(args, &mut index, "--bd") {
                Ok(value) => bd_binary = PathBuf::from(value),
                Err(code) => return code,
            },
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => return usage_error(format!("unknown beads sync option `{other}`")),
        }
        index += 1;
    }
    if ledger_explicit {
        check.lock_file = derive_lock_file(&check.ledger);
        check.proof_lock_file = derive_proof_lock_file(&check.lock_file);
        check.artifact_lock_file = derive_artifact_lock_file(&check.lock_file);
    }
    if let Some(parent) = check.sources.parent() {
        if !parent.as_os_str().is_empty() {
            check.root = parent.to_path_buf();
        }
    }
    let root = Some(check.root.clone());
    let options = BeadsSyncOptions {
        check,
        bd_binary: bd_binary.clone(),
        root: root.clone(),
        dry_run,
    };
    let mut adapter = BdCliAdapter::new(bd_binary);
    if let Some(root) = root {
        adapter = adapter.with_root(root);
    }
    match execute_beads_sync(&options, &mut adapter) {
        Ok(report) => {
            let rendered = if json {
                report.render_json().map_err(BeadsSyncError::from)
            } else {
                Ok(report.render_human())
            };
            match rendered {
                Ok(output) => {
                    print!("{output}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("wiki beads sync: {error}");
                    ExitCode::from(1)
                }
            }
        }
        Err(error) => {
            eprintln!("wiki beads sync: {error}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_exits_successfully() {
        assert_eq!(run(["--help".to_string()]), ExitCode::SUCCESS);
    }

    #[test]
    fn accepts_optional_leading_wiki_token() {
        assert_eq!(
            run(["wiki".to_string(), "--help".to_string()]),
            ExitCode::SUCCESS
        );
    }

    #[test]
    fn unknown_command_is_usage_error() {
        assert_eq!(run(["nope".to_string()]), ExitCode::from(EXIT_USAGE));
    }

    #[test]
    fn check_rejects_conflicting_modes() {
        assert_eq!(
            run([
                "check".to_string(),
                "--draft".to_string(),
                "--release".to_string()
            ]),
            ExitCode::from(EXIT_USAGE)
        );
    }

    #[test]
    fn graph_manifest_usage_and_beads_delegated() {
        assert_eq!(
            run(["graph".to_string(), "--bogus".to_string()]),
            ExitCode::from(EXIT_USAGE)
        );
        assert_eq!(
            run(["manifest".to_string(), "--output".to_string()]),
            ExitCode::from(EXIT_USAGE)
        );
        assert_eq!(
            run(["manifest".to_string(), "--help".to_string()]),
            ExitCode::SUCCESS
        );
        assert_eq!(run(["beads".to_string()]), ExitCode::from(EXIT_USAGE));
        assert_eq!(
            run(["beads".to_string(), "nope".to_string()]),
            ExitCode::from(EXIT_USAGE)
        );
    }

    #[test]
    fn accept_requires_one_note_id() {
        assert_eq!(run(["accept".to_string()]), ExitCode::from(EXIT_USAGE));
    }
}
