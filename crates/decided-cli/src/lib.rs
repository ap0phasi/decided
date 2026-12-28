//! Operator-facing `wiki` CLI.
//!
//! Implements `wiki check`, `wiki accept`, and `wiki beads sync` on top of the
//! core parser, graph, DuckDB sandbox, acceptance lock, status, ledger, and
//! Beads runner modules. `wiki graph` and `wiki manifest` remain delegated
//! entry points for the graph/manifest workstream.

use std::path::PathBuf;
use std::process::ExitCode;

use decided::beads::BdCliAdapter;
use decided::db::QueryParams;
use decided::status::BuildMode;

pub mod beads;
pub mod check;

pub use beads::{
    execute_beads_sync, issues_from_check_report, BeadsSyncError, BeadsSyncOptions, BeadsSyncReport,
};
pub use check::{
    compute_current_locks, derive_lock_file, detect_git_commit, execute_accept, execute_check,
    AcceptOptions, AcceptReport, CheckError, CheckOptions, CheckReport, NoteCheckReport,
    QueryReport,
};

/// Exit code returned for usage errors.
pub const EXIT_USAGE: u8 = 2;
/// Exit code returned by delegated subcommands whose implementation belongs to
/// a later workstream.
pub const EXIT_NOT_IMPLEMENTED: u8 = 3;

/// Usage text for the `wiki` command.
pub const USAGE: &str = "\
wiki - Decided wiki checks and generated artifacts

Usage:
  wiki check [--json] [--draft|--release] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>]
  wiki graph [--output <path>]
  wiki manifest [--output <path>]
  wiki accept <id> [--json] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>]
  wiki beads sync [--dry-run] [--json] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>] [--bd <path>]
  wiki --help

Exit codes:
  0  success
  1  check failure, release-rejected provisional decision, validation error, or Beads sync error
  2  usage error
  3  delegated command not implemented in this workstream

`wiki check` defaults to draft mode and stores the acceptance lock file beside
the ledger database as `acceptance-locks.json`. `wiki beads sync` deduplicates
work items by note ID and issue kind and never writes acceptance locks. The CLI
also accepts an optional leading `wiki` token so `cargo run -p decided-cli --
wiki check` and a direct `wiki check` both work.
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
        "graph" => run_graph(rest),
        "manifest" => run_manifest(rest),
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
    if ledger_explicit {
        options.lock_file = derive_lock_file(&options.ledger);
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

fn run_accept(args: &[String]) -> ExitCode {
    let mut wiki_dir = PathBuf::from("wiki");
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
                Ok(_) => {}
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
    let options = AcceptOptions {
        note_id,
        wiki_dir,
        lock_file,
        root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        values: QueryParams::new(),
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

fn run_graph(args: &[String]) -> ExitCode {
    if parse_output_only(args, "graph").is_err() {
        return ExitCode::from(EXIT_USAGE);
    }
    eprintln!(
        "wiki graph: graph artifact generation is delegated to the graph/manifest workstream"
    );
    ExitCode::from(EXIT_NOT_IMPLEMENTED)
}

fn run_manifest(args: &[String]) -> ExitCode {
    if parse_output_only(args, "manifest").is_err() {
        return ExitCode::from(EXIT_USAGE);
    }
    eprintln!("wiki manifest: manifest generation is delegated to the graph/manifest workstream");
    ExitCode::from(EXIT_NOT_IMPLEMENTED)
}

fn parse_output_only(args: &[String], command: &str) -> Result<Option<PathBuf>, ()> {
    let mut output: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--output" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    usage_error("missing value for `--output`");
                    return Err(());
                };
                output = Some(PathBuf::from(value));
            }
            "-h" | "--help" => {
                print!("{USAGE}");
                return Err(());
            }
            other => {
                usage_error(format!("unknown {command} option `{other}`"));
                return Err(());
            }
        }
        index += 1;
    }
    Ok(output)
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
    fn delegated_entry_points_are_recognized() {
        assert_eq!(
            run([
                "graph".to_string(),
                "--output".to_string(),
                "g.json".to_string()
            ]),
            ExitCode::from(EXIT_NOT_IMPLEMENTED)
        );
        assert_eq!(
            run(["manifest".to_string()]),
            ExitCode::from(EXIT_NOT_IMPLEMENTED)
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
