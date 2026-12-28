//! Operator-facing `wiki` CLI scaffold.
//!
//! This crate establishes the command entry point and binary layout. The
//! command implementations are supplied by the CLI/ledger workstream.

use std::process::ExitCode;

/// Usage text for the `wiki` command.
pub const USAGE: &str = "\
wiki - Decided wiki checks and generated artifacts

Usage:
  wiki check [--json] [--draft|--release] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>]
  wiki graph [--output <path>]
  wiki manifest [--output <path>]
  wiki accept <id>
  wiki beads sync [--dry-run]
  wiki --help

The CLI also accepts an optional leading `wiki` token so
`cargo run -p decided-cli -- wiki check` and a direct `wiki check` both work.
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
    match command {
        "check" | "graph" | "manifest" | "accept" | "beads" => {
            eprintln!(
                "wiki {command}: command implementation is not part of the workspace scaffold yet"
            );
            ExitCode::from(2)
        }
        other => {
            eprintln!("wiki: unknown command `{other}`\n");
            eprint!("{USAGE}");
            ExitCode::from(2)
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
        let args = ["wiki".to_string(), "check".to_string()];
        assert_eq!(run(args), ExitCode::from(2));
    }

    #[test]
    fn unknown_command_is_usage_error() {
        assert_eq!(run(["nope".to_string()]), ExitCode::from(2));
    }
}
