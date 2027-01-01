# decided-cli (Blood)

This repository-local program root holds the `decided_cli.main` entry. It is a
thin wrapper: its only job is to provide `std.sys.Host` and call
`decided.run_cli(std.os.args())`, which lives in the core `decided` package
(`blood/packages/decided/cli.blood`). The CLI mirrors the operator-facing parts
of the Rust `wiki` CLI: `check`, explicit `accept`, explicit `artifact record`,
`manifest`, `graph`, and `beads sync`.

Do not add `decided-cli` as a fetched dependency. Its package name contains a
hyphen (not a valid fetched package name), and fetched Blood packages cannot
provide `std.sys.Host` even through their declared `entry`. Other projects
depend on the fetchable core `decided` package and own a small local `main`
that provides `std.sys.Host` and calls `decided.run_cli`. See
[`docs/blood.md`](../../../docs/blood.md#using-decided-from-another-blood-project)
for the copy-paste consumer recipe.

## Running

From the repository root:

```sh
blood check
blood test
blood run decided_cli.main -- --help
blood run decided_cli.main -- check --root examples/blood/worked --wiki-dir wiki --sources sources.sql
```

You can also build a standalone executable:

```sh
blood build decided_cli.main -o target/decided-cli.exe
target/decided-cli.exe check --root examples/blood/worked --wiki-dir wiki --sources sources.sql
```

Arguments are what `std.os.args()` returns (the program name is excluded).
Options may appear in any order and accept `--flag value` or `--flag=value`.

## Commands

### `check`

```sh
decided check [--draft|--release] [--json] [--root <dir>] [--wiki-dir <dir>]
              [--sources <path>] [--ledger <path>] [--lock-file <path>]
              [--artifact-lock-file <path>] [--scan <dir>] [--as-of <timestamp>]
```

Builds `decided.CheckOptions`, calls `decided.check(options)`, and prints
`report.render_human()` or `report.render_json()`. The exit status is
`report.exit_code()` (0 success, 1 check failure or release-rejected
provisional decision). Artifact freshness (`CURRENT`/`STALE`/`UNRECORDED`) and
summary counts `artifacts`, `artifacts_current`, `artifacts_stale`, and
`artifacts_unrecorded` appear in the report but never change the exit status.

Paths are resolved relative to `--root` by the core check implementation:

- `--root` defaults to `.`.
- `--wiki-dir` defaults to `wiki` (`<root>/wiki`).
- `--sources` defaults to `sources.sql` (`<root>/sources.sql`).
- `--ledger` defaults to `plans/decided-mvp/build/ledger.jsonl` under root.
- `--lock-file` defaults to `plans/decided-mvp/build/acceptance-locks.json` under root.
- `--artifact-lock-file` defaults to `artifact-locks.json` beside the acceptance lock file.
- `--scan` defaults to `--root`.
- `--as-of` fixes the timestamp substituted for SQL `$as_of`.

### `accept`

```sh
decided accept <note-id> [--json] [--root <dir>] [--wiki-dir <dir>]
               [--sources <path>] [--scan <dir>] [--lock-file <path>]
               [--as-of <timestamp>] [--accepted-by <name>]
```

Calls `decided.accept(AcceptOptions { ... })` and prints the human or JSON
acceptance report. This is the only path that writes acceptance locks; it is
the Blood equivalent of `wiki accept`. `--sources` is accepted for CLI parity
and ignored because acceptance only hashes the note, code value, and
dependencies.

### `artifact record`

```sh
decided artifact record <note-id> [--name <name>] [--json] [--root <dir>]
                         [--wiki-dir <dir>] [--ledger <path>]
                         [--lock-file <path>] [--artifact-lock-file <path>]
                         [--recorded-by <name>]
```

Calls `decided.record_artifacts(RecordOptions { ... })` and prints the human or
JSON recording report. `--name` selects one artifact block; the default records
every artifact block on the note. Recording hashes the current note content and
declared sources, updates `artifact-locks.json` (schema
`decided.artifact-locks.v1`), and appends rows to `artifact-ledger.jsonl` beside
`ledger.jsonl` (default `plans/decided-mvp/build/artifact-ledger.jsonl`). It
uses `--recorded-by`, then `USER`/`USERNAME`, then `"decided artifact record"`.
It never executes the declared `command` and never writes acceptance locks; this
is the only Blood path that writes artifact locks and the artifact ledger.

### `manifest` and `graph`

```sh
decided manifest [--root <dir>] [--wiki-dir <dir>] [--sources <path>]
                 [--scan <dir>] [--output <path>] [--artifact-root <dir>]
decided graph [same options]
```

These load and validate the wiki, scan sources, validate call sites, and write
`decided.manifest.v1` (`manifest.json`) or `decided.graph.v1` (`graph.json`).
Graph nodes include additive `artifacts` metadata (`name`, `command`,
`sources`, `line`) for artifact blocks; manifest entries are unchanged.
They do not load SQL sources or touch the ledger. Output defaults to
`<artifact-root>/manifest.json` or `<artifact-root>/graph.json`, with
`--artifact-root` defaulting to `plans/decided-mvp/build` under root. The
written path is printed to stdout. `--sources` is accepted for parity and
ignored.

### `beads sync`

```sh
decided beads sync [--dry-run] [--json] [--root <dir>] [--wiki-dir <dir>]
                   [--sources <path>] [--ledger <path>] [--lock-file <path>]
                   [--artifact-lock-file <path>] [--scan <dir>]
                   [--as-of <timestamp>] [--bd <path>]
```

Computes `decided.check` in draft mode first (appending `ledger.jsonl` rows as
usual), maps the resulting report to Beads work items with the shared six issue
kinds (`open-decision`, `failed-check`, `suspect-decision`, `ready-query`,
`failed-proof`, and `artifact-provenance`), and reconciles them through
`decided.BeadAdapter.Cli`. Artifact blocks with freshness `STALE` or
`UNRECORDED` (never `CURRENT`) produce attention-only `artifact-provenance`
items; they never change decision status or acceptance. Sync never edits wiki
notes or SQL and never writes acceptance locks; closing a Bead never accepts a
decision.

Defaults and options:

- `--root .`, `--wiki-dir wiki`, `--sources sources.sql`, and `--scan` defaulting
  to the root.
- `--ledger` defaults to `plans/decided-mvp/build/ledger.jsonl` and `--lock-file`
  to `plans/decided-mvp/build/acceptance-locks.json` under root;
  `--artifact-lock-file` defaults to `artifact-locks.json` beside the acceptance
  lock file; `--as-of` fixes SQL `$as_of`.
- `--bd <path>` selects the `bd` binary; otherwise `DECIDED_BD_BIN`, else `bd`.
  The root is passed to `bd -C <root>`.
- `--dry-run` still lists existing Beads to plan create/update/reopen actions
  but never creates, updates, reopens, adds dependencies, or closes them.
- `--json` emits the stable `BeadsSyncReport` JSON shape (`command`, `dry_run`,
  `wiki_dir`, `sources`, `ledger`, `check_failures`, per-issue actions and
  dependencies, and summary counts); the default prints the human report.

`beads sync` (including `--dry-run`) requires the external `bd` CLI on `PATH` or
supplied via `--bd`/`DECIDED_BD_BIN`; on Windows the Blood `SystemProcess` path
needs a direct `.exe` (or a shell wrapper) if `bd` is not directly executable.
Check failures are report data rather than sync failures: success exits `0`,
while adapter, core, or usage errors exit `1`/`2`.

### Help and version

```sh
decided --help
decided -h
decided help
decided --version
```

Unknown commands and flags, missing option values, conflicting `--draft` /
`--release`, and missing/extra positionals print usage and exit 2. Core
`decided.Error` values are reported on stderr as `error: <Error.describe(e)>`
with exit status 1.

## Package manifest

`decided-cli` is the repository-local program root depending on the workspace
member `decided` by name. The CLI implementation (including `beads sync`, which
uses `std.sys.Process`) lives in core `cli.blood` and reaches the core SQL
dependencies' forwarded capabilities (`.Clock`, `.Fs`, `.Stdio`), so the
dependency carries `caps: [.Clock, .Env, .Fs, .Process, .Stdio]` to satisfy the
workspace capability check. `main.blood` contains only `decided_cli.main`, which
provides `std.sys.Host` and returns `decided.run_cli(std.os.args())`'s exit
code (or `1` on `IoError`). CLI tests live in the core package's
`cli_tests.blood`.
