# decided-cli (Blood)

A small Blood CLI over the `decided` Blood core package. It mirrors the
operator-facing parts of the Rust `wiki` CLI: `check`, explicit `accept`,
`manifest`, and `graph`.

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
              [--scan <dir>] [--as-of <timestamp>]
```

Builds `decided.CheckOptions`, calls `decided.check(options)`, and prints
`report.render_human()` or `report.render_json()`. The exit status is
`report.exit_code()` (0 success, 1 check failure or release-rejected
provisional decision).

Paths are resolved relative to `--root` by the core check implementation:

- `--root` defaults to `.`.
- `--wiki-dir` defaults to `wiki` (`<root>/wiki`).
- `--sources` defaults to `sources.sql` (`<root>/sources.sql`).
- `--ledger` defaults to `plans/decided-mvp/build/ledger.jsonl` under root.
- `--lock-file` defaults to `plans/decided-mvp/build/acceptance-locks.json` under root.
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

### `manifest` and `graph`

```sh
decided manifest [--root <dir>] [--wiki-dir <dir>] [--sources <path>]
                 [--scan <dir>] [--output <path>] [--artifact-root <dir>]
decided graph [same options]
```

These load and validate the wiki, scan sources, validate call sites, and write
`decided.manifest.v1` (`manifest.json`) or `decided.graph.v1` (`graph.json`).
They do not load SQL sources or touch the ledger. Output defaults to
`<artifact-root>/manifest.json` or `<artifact-root>/graph.json`, with
`--artifact-root` defaulting to `plans/decided-mvp/build` under root. The
written path is printed to stdout. `--sources` is accepted for parity and
ignored.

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

`decided-cli` depends on the workspace member `decided` by name. The core
package passes through `.Clock`, `.Fs`, and `.Stdio` capabilities from its SQL
dependencies, so the dependency carries
`caps: [.Clock, .Fs, .Stdio]` to satisfy the workspace capability check.
