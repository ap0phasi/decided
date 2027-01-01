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
  execution, JSONL ledgers, check/accept orchestration, and manifest/graph
  artifacts.
- `packages/decided-cli/` — `decided` CLI (`check`, `accept`, `artifact record`,
  `manifest`, `graph`).
- `packages/decided-tui/` — self-contained terminal UI built on `tui`.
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

blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
blood build decided_ui.main -o decided-ui.exe
```

`blood pkg lock` refreshes the lock file after manifest changes. `blood check`
type-checks the workspace and `blood test` runs the package tests. The CLI
supports `check`, `accept`, `artifact record`, `manifest`, and `graph` with
`--draft`/`--release`, `--json`, and `--root`-relative path options. With the
default path options, the TUI and UI search upward from the current directory
for `examples/blood/worked` (falling back to a standard `wiki/` + `sources.sql`
layout), show artifact freshness lines or badges (attention only, never changing
status or exit code), and expose explicit Reload, Accept, and Quit actions;
accept always goes through `decided.accept`.
Artifact provenance is read-only during checks and is written only by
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
  but not yet enforced in `decided check`, Beads is not ported, and `git_commit`
  currently reports `"unknown"`. Artifact provenance is attention only: checks
  never execute artifact commands or store output bytes/hashes, and artifact
  freshness never changes status or exit codes.
- The Rust gates and `SPEC.md` contract still apply. See
  [`../README.md`](../README.md), [`../AGENTS.md`](../AGENTS.md), and
  [`../SPEC.md`](../SPEC.md).
