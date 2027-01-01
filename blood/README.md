# Blood workspace

The Blood implementation of Decided lives in this directory. The repository is
a monorepo with two implementations of the same specification: the original
Rust workspace under `crates/` and this Blood workspace. Both share the note
grammar, lock/status contract, and repository layout, while differing in
call-site mechanics, SQL dialect, ledger storage, and some optional features.
See [`docs/blood.md`](../docs/blood.md) for the implementation and port guide,
and [`docs/philosophy.md`](../docs/philosophy.md) for the design review.

## Layout

- `../workspace.blood`, `../package.lock` — Blood workspace members and pinned
  external packages (`sql`, `sql.sqlite`, `bsqlite`, `tui`, `terminal`, `ui`,
  `ui.tokens`, and their transitive dependencies).
- `packages/decided/` — core library: values, model, wiki parser, graph
  validation, source scanner, acceptance locks, status propagation, proof
  freshness, artifact provenance/freshness, `sources.sql` loading, SQLite SQL
  execution, JSONL ledgers, check/accept orchestration, manifest/graph
  artifacts, Beads runner/`bd` adapter (`beads.blood`), and the `run_cli` CLI
  runner (`cli.blood`).
- `packages/decided-cli/` — repo-local program root (`decided_cli.main`): only
  provides `std.sys.Host` and delegates to `decided.run_cli` (including
  `beads sync`). Not a fetchable dependency.
- `packages/decided-tui/` — self-contained terminal UI built on `tui`, with a
  read-only Beads state (`--bd`).
- `packages/decided-ui/` — self-contained native desktop UI built on `ui`.
- `../examples/blood/worked/` — worked example with Blood call sites, wiki
  notes (including `evidence_pilot_chart` and `analysis/pilot_chart.py`),
  SQLite `sources.sql`, evidence, and generated artifacts including
  `artifact-locks.json` and `artifact-ledger.jsonl`.

Package details are in the sibling READMEs:

- [`packages/decided/README.md`](packages/decided/README.md)
- [`packages/decided-cli/README.md`](packages/decided-cli/README.md)
- [`packages/decided-tui/README.md`](packages/decided-tui/README.md)
- [`packages/decided-ui/README.md`](packages/decided-ui/README.md)
- [`../examples/blood/worked/README.md`](../examples/blood/worked/README.md)

## Using the Blood package from another project

A fetched package cannot provide `std.sys.Host`, so another project depends on
the core `decided` package and writes its own tiny local `main`:

```sh
blood pkg add github:ap0phasi/decided --branch main --path blood/packages/decided --caps .Clock --caps .Env --caps .Fs --caps .Process --caps .Stdio
blood pkg lock
```

```blood
namespace myapp

pub fn main() -> u8 {
    provide { std.sys.Host } {
        match try { decided.run_cli(std.os.args())? } {
            .Ok(code) => code,
            .Err(_) => 1,
        }
    }
}
```

Do not add `decided-cli` as a dependency: its hyphenated package name is not
fetchable and it is only this repository's program root. The consumer also needs
the transitive grants for `decided`, `sql`, `sql.sqlite`, and `bsqlite`. See
[`docs/blood.md`](../docs/blood.md#using-decided-from-another-blood-project)
for the full copy-paste recipe with `package.blood`, grants, and run/build
commands.

## Commands

Run from the repository root:

```sh
blood pkg lock
blood check
blood test

blood run decided_cli.main -- --help
blood run decided_cli.main -- check --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- accept <note-id> --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- artifact record evidence_pilot_chart --root examples/blood/worked --wiki-dir wiki
blood run decided_cli.main -- manifest --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- graph --root examples/blood/worked --wiki-dir wiki --sources sources.sql
# beads sync / --dry-run require bd on PATH or --bd/DECIDED_BD_BIN:
blood run decided_cli.main -- beads sync --dry-run --root examples/blood/worked --wiki-dir wiki --sources sources.sql

blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
blood build decided_ui.main -o decided-ui.exe
```

`blood pkg lock` refreshes the lock file after manifest changes. `blood check`
type-checks the workspace and `blood test` runs the package tests. The CLI
supports `check`, `accept`, `artifact record`, `manifest`, `graph`, and
`beads sync` with `--draft`/`--release`, `--json`, and `--root`-relative path
options. With the default path options, the TUI and UI search upward from the
current directory for `examples/blood/worked` (falling back to a standard
`wiki/` + `sources.sql` layout), show artifact freshness lines or badges
(attention only, never changing status or exit code), and expose explicit
Reload, Accept, and Quit actions; accept always goes through `decided.accept`.
The TUI also shows a read-only Beads state derived from the current check report
and selected with `--bd`/`DECIDED_BD_BIN`; it has no Beads sync action. Beads
sync (`decided beads sync`) reconciles the same six issue kinds as Rust,
including attention-only `artifact-provenance` items, and requires the external
`bd` CLI on `PATH` or via `--bd`/`DECIDED_BD_BIN` (the root is passed to
`bd -C`). Artifact provenance is read-only during checks and is written only by
`decided artifact record` (`artifact-locks.json` and `artifact-ledger.jsonl`).

## Example

[`../examples/blood/worked/`](../examples/blood/worked/README.md) ports
`examples/worked/src/lib.rs` using `decided.decided`, `decided.open`, and
`decided.derive` call sites (`Hertz { value: 40.0 }`, `Overload.DropOldest`,
`LitresPerSec { value: 100.0 }`, `Minutes { value: 30.0 }`, and derived
`tank_volume`). Its SQLite-compatible wiki notes leave `contact_time` and
`tank_volume` `PROVISIONAL` while the other notes, including
`evidence_pilot_chart`, settle at `OK`; draft check exits `0` and release check
exits `1`. `contact_time` rests on `![[evidence_pilot_chart]]`, an evidence note
with an `artifact name=pilot-chart` block pointing at `analysis/pilot_chart.py`
and `evidence/imu.csv`. Recording it with `decided artifact record` makes
`pilot-chart` report `CURRENT`. Generated
`plans/decided-mvp/build/acceptance-locks.json`, `artifact-locks.json`,
`ledger.jsonl`, and `artifact-ledger.jsonl` are written through `decided
accept`, `decided artifact record`, and `decided check`; never edit them by
hand.

## Notes and limits

- Blood has no Rust-style proc macros here, so call sites are pure functions and
  note existence is enforced by `decided check`/source scan/TUI/UI rather than
  at compile time.
- SQL runs on SQLite, not DuckDB. DuckDB-only functions (`median`,
  `quantile_cont`, etc.) are not available; use the SQLite-compatible subset in
  the Blood worked example.
- The ledger is JSONL (`ledger.jsonl`), artifact provenance history is JSONL
  (`artifact-ledger.jsonl` beside it), proof execution remains Rust `wiki
  prove` (Blood checks proof freshness read-only), admissible ranges are scanned
  but not yet enforced in `decided check`, Beads sync is ported through the
  external `bd` CLI (`decided beads sync`; `--bd`/`DECIDED_BD_BIN` override the
  binary, root passed to `bd -C`, and `--dry-run` still lists existing Beads to
  plan), and `git_commit` currently reports `"unknown"`. Artifact provenance is
  attention only: checks never execute artifact commands or store output
  bytes/hashes, and artifact freshness never changes status or exit codes.
- The Rust gates and `SPEC.md` contract still apply. See
  [`../README.md`](../README.md), [`../AGENTS.md`](../AGENTS.md), and
  [`../SPEC.md`](../SPEC.md).
